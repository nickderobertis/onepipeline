//! The committed contract drives the public types.
//!
//! Every fixture here is read out of `docs/contract.md` at compile time rather
//! than copied beside it, so the document and this crate's wire shapes cannot
//! drift: edit one without the other and this suite fails.
//!
//! The contract's Rust block is an interface sketch, not compilable source, so
//! it is used the way the document uses it — as the naming authority. Each test
//! below builds the real value with the compiler proving the fields exist, then
//! asserts the document still names them.

// The e2e harness's world, shared through `#[path]` as the note and smoke binaries
// share it: the reply-export property drives a real run through the binary, and its
// own self-tests stay with the e2e binary that owns the file.
#[path = "e2e/harness.rs"]
mod harness;
#[path = "contract/reply_export.rs"]
mod reply_export;

use std::collections::BTreeSet;
use std::num::{NonZeroU32, NonZeroU64};
use std::path::{Path, PathBuf};

use clap::{CommandFactory, Parser};
use oneagentgraph::config::{ConfigRef, GraphConfig, JudgeSide, Member};
use oneagentgraph::persona::{merge, Persona};
use onepipeline::channel::{
    allows, Author, Command as Edit, Dependents, Reply, Surface, SurfaceKind,
};
use onepipeline::cli::{
    Cli, Command, DAG_GRAPH_OFF, DEFAULT_DISPATCH_ENV_HOOK_TIMEOUT_SECONDS,
    DEFAULT_HOOK_TIMEOUT_SECONDS, DEFAULT_WRITEBACK_ITEM_BUDGET_SECONDS,
    WRITEBACK_CLASSIFIED_COMMANDS, WRITEBACK_COMMAND_FLOOR_SECONDS, WRITEBACK_ITEM_BUDGET_ENV,
    WRITEBACK_MEMBER_READ, WRITEBACK_PROJECTIONS_FILE, WRITEBACK_REFUSED_CLASS,
    WRITEBACK_TARGETED_WRITES,
};
use onepipeline::controls::NodeControls;
use onepipeline::error::{
    EXIT_NODE_SETTLED, EXIT_NOTHING_DRIVING, EXIT_QUEUED, EXIT_REFUSED, EXIT_RUN_CHANGED,
    EXIT_SUCCESS, EXIT_SURFACE_WAITING, EXIT_WATCH_ELAPSED,
};
use onepipeline::event::{
    ArtifactId, ArtifactRef, Envelope, EventKind, Labels, Phase, PipelineKind, Source,
    ENVELOPE_VERSION, ENVELOPE_VERSIONS_READ, PIPELINE_KINDS,
};
use onepipeline::executor::{
    CancelMode, CancellationToken, Capabilities, CapacityReport, DispatchRequest, Executor,
    LocalExecutor, WorkspaceSpec,
};
use onepipeline::filter::{
    EventFilter, Filters, LaunchConfig, Matcher, LAUNCH_CONFIG_SCHEMA_VERSION,
    LAUNCH_CONFIG_SCHEMA_VERSIONS_READ,
};
use onepipeline::note::{Addressee, Delivered, Note, Party, Reached};
use onepipeline::plan::{
    adoption_instructions, arrival_note, CrossRepoReference, Node, NodeKind, Plan, Publish,
    RepoType, Resume, Step, TaskRecord, Workflow, ADOPTION_INSTRUCTION_VARIABLES,
    AMENDMENT_HEADING, AMENDMENT_PRECEDENCE, CROSS_REPO_REFERENCES_HEADING,
    DEFAULT_ADOPTION_INSTRUCTION, MERGE_RESOLUTION_CRITERION, MERGE_RESOLUTION_HEADING,
    MERGE_RESOLUTION_PREAMBLE, OBSERVED_STATE, PLANNER_CONTEXT_HEADING, PLAN_SCHEMA_VERSION,
    PLAN_SCHEMA_VERSIONS_READ,
};
use onepipeline::report::{
    retain, ACCEPTED_REPORT_FILE, MAX_REPORT_BYTES, MEMBER_SETTLED, REPORT_PATH,
};
use onepipeline::rules::{ExecutorKind, ExecutorRules, Predicate};
use onepipeline::telemetry::{
    ChangeTelemetry, GateName, GateVerdict, Segment, Stamp, CHANGE_TELEMETRY_SCHEMA_VERSION,
};
use onepipeline::verbs;
use onepipeline::views::{
    FailureClass, LaunchedBy, Listing, NodeLanding, NodePreserved, ProjectGroup, ProjectionActions,
    ProjectionCalls, ProjectionEnded, ProjectionFailure, ProjectionRecord, ProjectionScope,
    Projects, RunPaths, RunSummary, RunTelemetry, StoreCall, UpdatedField, WholeBecause,
    GROUP_HEADER, NO_PROJECT, SUMMARY_SCHEMA_VERSION,
};
use onevcs::{Adoption, MergePolicy, SessionRequest};
use serde_json::{json, Value};

/// The approved contract itself.
const CONTRACT: &str = include_str!("../docs/contract.md");

/// The repository root, so a test can open the shipped content the contract
/// names. `CARGO_MANIFEST_DIR` is the crate root, which here is the repo root.
fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

/// The fenced blocks in the contract carrying the given info string.
///
/// The scanner tracks whether it is *inside* a block rather than matching the
/// opening fence, so a closing fence never reads as an unlabelled opening one.
fn fenced_blocks(language: &str) -> Vec<String> {
    let mut blocks = Vec::new();
    let mut open: Option<String> = None;
    let mut body = String::new();
    for line in CONTRACT.lines() {
        match &open {
            Some(info) => {
                if line.trim_end() == "```" {
                    if info == language {
                        blocks.push(std::mem::take(&mut body));
                    }
                    body.clear();
                    open = None;
                } else {
                    body.push_str(line);
                    body.push('\n');
                }
            }
            None => {
                if let Some(info) = line.trim_end().strip_prefix("```") {
                    open = Some(info.trim().to_string());
                    body.clear();
                }
            }
        }
    }
    assert!(open.is_none(), "unterminated ``` block in docs/contract.md");
    blocks
}

/// The one fenced block of that language whose body names `needle`.
///
/// The contract carries more than one example in a given language, so a fixture
/// says which of them it is about by naming a key only that one has — rather
/// than by an index, which a block inserted above it would silently shift onto
/// the wrong example.
fn fenced_block_naming(language: &str, needle: &str) -> String {
    let mut matching: Vec<String> = fenced_blocks(language)
        .into_iter()
        .filter(|body| body.contains(needle))
        .collect();
    assert_eq!(
        matching.len(),
        1,
        "expected exactly one ```{language} block naming {needle:?} in docs/contract.md, found {}",
        matching.len()
    );
    matching.pop().expect("one block")
}

/// Every `` `backticked` `` token in the contract.
fn backticked() -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let mut rest = CONTRACT;
    while let Some(open) = rest.find('`') {
        rest = &rest[open + 1..];
        let Some(close) = rest.find('`') else { break };
        out.insert(rest[..close].to_string());
        rest = &rest[close + 1..];
    }
    out
}

/// Assert the contract names each of these, so a document edit that drops one
/// fails here rather than leaving the surface unproven.
fn assert_contract_names(what: &str, names: &[&str]) {
    for name in names {
        assert!(
            CONTRACT.contains(name),
            "docs/contract.md no longer names the {what} `{name}`"
        );
    }
}

#[test]
fn the_contracts_rules_example_parses_and_round_trips() {
    let yaml = fenced_block_naming("yaml", "executors:");
    let rules: ExecutorRules =
        onepipeline_testfakes::yaml::from_str(&yaml).expect("the rules example parses");

    assert_eq!(
        rules.executors.len(),
        1,
        "the example declares one executor"
    );
    let local = &rules.executors[0];
    assert_eq!(local.name, "local");
    assert_eq!(local.kind, ExecutorKind::Local);
    assert_eq!(local.max_load1, Some(8.0));
    assert_eq!(
        local.min_free_mem.as_deref(),
        Some("2GiB"),
        "the size is carried as the contract writes it"
    );

    assert_eq!(
        rules.rules.len(),
        2,
        "the example declares two ordered rules"
    );
    assert_eq!(
        rules.rules[0].when,
        Some(Predicate {
            executor_has_capacity: Some("local".into()),
            ..Predicate::default()
        }),
        "the first rule tests capacity"
    );
    assert_eq!(rules.rules[0].use_executor, "local");
    assert_eq!(
        rules.rules[1].when, None,
        "the last rule is the unconditional fallback"
    );
    assert_eq!(rules.rules[1].use_executor, "local");

    let round_tripped: ExecutorRules = onepipeline_testfakes::yaml::from_str(
        &onepipeline_testfakes::yaml::to_string(&rules).expect("serializes"),
    )
    .expect("re-parses");
    assert_eq!(round_tripped, rules);
}

#[test]
fn the_contract_states_both_predicate_families_and_what_each_matches_on() {
    let prose = CONTRACT.split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(
        prose.contains("`executor_has_capacity: NAME` matches on **capacity**"),
        "the contract no longer says what the capacity family matches on"
    );
    assert!(
        prose.contains("`node_label: {KEY: VALUE, ...}` matches on the **node's labels**"),
        "the contract no longer says what the label family matches on"
    );
    assert!(
        prose.contains("Several conditions in one `when` conjoin"),
        "the contract no longer says how two conditions in one `when` combine"
    );

    // The keys the contract lists are the keys the grammar accepts. Both halves
    // of that sentence are gated: a key the code accepts and the contract does
    // not name is undocumented surface, and the other way round is a promise
    // nothing keeps.
    for key in onepipeline::rules::SELECTABLE_LABELS {
        assert!(
            prose.contains(&format!("`{key}`")),
            "the contract does not name the selectable label `{key}`"
        );
    }
    let rules: ExecutorRules = onepipeline_testfakes::yaml::from_str(
        "executors: [{name: local, type: local}]\n\
         rules: [{when: {node_label: {step: implement}}, use: local}]\n",
    )
    .expect("it parses");
    let err = rules
        .validate()
        .expect_err("`step` is not a key the contract lists");
    assert!(err.to_string().contains("step"), "{err}");
}

#[test]
fn an_unknown_rules_key_is_refused_at_the_boundary() {
    let bad = "executors:\n  - {name: local, type: local, mx_load1: 8.0}\nrules:\n  - use: local\n";
    let err = onepipeline_testfakes::yaml::from_str::<ExecutorRules>(bad)
        .expect_err("a mistyped key is rejected, not silently dropped");
    assert!(
        err.to_string().contains("mx_load1"),
        "the error names the offending key: {err}"
    );
}

#[test]
fn the_shipped_rules_example_is_the_contracts_own() {
    let shipped = std::fs::read_to_string(repo_root().join("examples/executors.yaml"))
        .expect("examples/executors.yaml ships");
    let shipped: ExecutorRules =
        onepipeline_testfakes::yaml::from_str(&shipped).expect("it parses");
    let documented: ExecutorRules =
        onepipeline_testfakes::yaml::from_str(&fenced_block_naming("yaml", "executors:"))
            .expect("the contract's example parses");
    assert_eq!(
        shipped, documented,
        "the shipped executor-rules example must be the contract's own"
    );
}

#[test]
fn the_dispatch_request_carries_every_field_the_contract_declares() {
    let request = DispatchRequest {
        graph: ConfigRef("./graphs/node-scope.yaml".into()),
        task: "## What\nDo the thing.\n\n## Acceptance criteria\n- the thing is done.".into(),
        labels: Labels {
            run_id: Some("run-1".into()),
            round: Some(2),
            node: Some("service".into()),
            step: Some("implement".into()),
            persona: Some("engineer".into()),
            ..Labels::default()
        },
        controls: NodeControls {
            max_turns: NonZeroU32::new(24),
            skills: vec!["run-e2e".into()],
        },
        workspace: WorkspaceSpec::VcsSession(SessionRequest {
            placement: Default::default(),
            resume_bundle: None,
            repo: "nickderobertis/some-service".into(),
            branch: None,
            branch_name: None,
            branch_prefix: None,
            base: None,
            execution_checkout: None,
            pool: None,
            overflow: None,
            labels: Default::default(),
            refuse_conflicts: false,
            caller_merges_base: false,
            worktree_of: None,
        }),
        cancel: CancellationToken::new(),
        attempt: NonZeroU32::new(2).expect("two is an attempt"),
    };

    assert_contract_names(
        "DispatchRequest field",
        &[
            "graph",
            "task",
            "labels",
            "controls",
            "workspace",
            "cancel",
            "attempt",
        ],
    );
    assert_eq!(
        request.attempt.get(),
        2,
        "the request carries which attempt of the node it is"
    );
    assert_eq!(
        request.controls.max_turns,
        NonZeroU32::new(24),
        "the request carries the node's own controls, not only its labels"
    );
    assert_contract_names(
        "reserved label",
        &["run_id", "round", "node", "step", "persona"],
    );
    assert_contract_names(
        "WorkspaceSpec variant",
        &["Path(PathBuf)", "VcsSession(SessionRequest"],
    );

    // The contract's `WorkspaceSpec::VcsSession` means the machine running the
    // dispatch opens the session, so the request carries the *ask*, never an
    // already-opened session.
    match &request.workspace {
        WorkspaceSpec::VcsSession(session) => {
            assert_eq!(session.repo, "nickderobertis/some-service");
        }
        WorkspaceSpec::Path(path) => panic!("built a VcsSession, got a path: {}", path.display()),
    }

    let local = WorkspaceSpec::Path(Path::new("/tmp/work").to_path_buf());
    assert_ne!(local, request.workspace);
}

#[test]
fn the_local_executor_is_the_one_v1_ships_and_takes_both_workspaces() {
    let local = LocalExecutor;
    assert_eq!(local.name(), "local");
    assert_eq!(
        local.capabilities(),
        Capabilities { vcs_sessions: true },
        "the contract says LocalExecutor supports both WorkspaceSpec variants"
    );
    assert!(CONTRACT.contains("v1 ships `LocalExecutor` only (supports both variants)"));
}

#[test]
fn the_local_executors_capacity_reports_the_three_numbers_the_contract_names() {
    // A rules file selects on these, so each has to be a number a predicate can
    // compare. Every unreadable input resolves toward "has capacity" rather than
    // toward a zero that would stall a healthy host.
    let report = LocalExecutor.capacity();
    assert!(
        report.load1.is_finite() && report.load1 >= 0.0,
        "{report:?}"
    );
    assert!(report.mem_free_bytes > 0, "{report:?}");
    assert_ne!(report, CapacityReport::default(), "nothing was probed");
    assert_contract_names(
        "CapacityReport field",
        &["slots_free", "load1", "mem_free_bytes"],
    );
}

/// Serialises every test below that sets one of the process-global variables the
/// `oneagentgraph` seam reads — `ONEPIPELINE_ONEAGENTGRAPH_BIN`, which names the
/// executable, and `ONEAGENTGRAPH_STATE_DIR`, which names where its runs are
/// recorded.
///
/// nextest — the runner this repository uses — gives each test its own process,
/// so under it neither variable reaches anything else. Plain `cargo test` runs a
/// binary's tests as *threads of one process*, and under that runner one test's
/// value decides another's assertion:
/// `dispatching_goes_through_the_oneagentgraph_seam_and_says_so_when_it_cannot`
/// points the seam at an executable that does not exist, and
/// `a_dispatch_built_outside_a_run_still_carries_its_controls_into_the_launch`
/// then launches *that* instead of the real sibling and is refused for the wrong
/// reason. Observed, one run in three. The lock costs nothing under nextest and
/// makes both runners say the same thing.
static SEAM_ENV: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Held for the length of a test that sets one of those variables. A poisoned
/// lock is recovered rather than propagated: the test that panicked holding it
/// has already failed, and refusing to run the next one would report a second
/// failure belonging to nobody.
fn seam_env_lock() -> std::sync::MutexGuard<'static, ()> {
    SEAM_ENV
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

#[test]
fn dispatching_goes_through_the_oneagentgraph_seam_and_says_so_when_it_cannot() {
    // The seam is a subprocess boundary: this crate composes `oneagentgraph`
    // rather than reimplementing it. Pointed at an executable that does not
    // exist, the failure names that sibling instead of reading as a node the
    // agent failed.
    //
    // The seam is *named* rather than left to `PATH`: `oneagentgraph` is a
    // published CLI, so a host that has it installed would otherwise make this
    // assertion depend on whose machine it ran on. The variable is this whole
    // process's, so it is set under [`seam_env_lock`] and removed again — a
    // sibling test launches the real executable through it.
    let _seam = seam_env_lock();
    std::env::set_var(
        "ONEPIPELINE_ONEAGENTGRAPH_BIN",
        "oneagentgraph-that-is-not-installed",
    );
    // `Box<dyn DispatchHandle>` is not `Debug`, so the success arm is destructured
    // rather than unwrapped.
    let Err(err) = LocalExecutor.dispatch(DispatchRequest {
        graph: ConfigRef("./graphs/node-scope.yaml".into()),
        task: "## What\nanything\n\n## Acceptance criteria\n- anything holds".into(),
        labels: Labels::default(),
        controls: NodeControls::default(),
        workspace: WorkspaceSpec::Path(PathBuf::from(".")),
        cancel: CancellationToken::new(),
        attempt: NonZeroU32::MIN,
    }) else {
        panic!("no `oneagentgraph` is installed here, so the dispatch cannot start");
    };
    let message = err.to_string();
    assert!(
        message.contains("oneagentgraph"),
        "the seam is unnamed: {message}"
    );
    // Put back what this test pointed at an executable that is not there, so it
    // decides nothing but its own assertion.
    std::env::remove_var("ONEPIPELINE_ONEAGENTGRAPH_BIN");
}

/// The contract's graph override example must be the Node, Command, and
/// LaunchConfig wire shapes this build publishes.
#[test]
fn the_contracts_graph_override_shapes_match_the_public_types() {
    let block = fenced_block_naming("json", "\"graph_overrides\"");
    let document: serde_json::Value = serde_json::from_str(&block).expect("contract JSON parses");
    let overrides = &document["graph_overrides"];
    let node: Node = serde_json::from_value(overrides["node"].clone()).expect("node parses");
    assert_eq!(
        serde_json::to_value(&node).expect("node serializes"),
        overrides["node"]
    );
    let commands: Vec<onepipeline::channel::Command> =
        serde_json::from_value(overrides["commands"].clone()).expect("commands parse");
    assert_eq!(
        serde_json::to_value(&commands).expect("commands serialize"),
        overrides["commands"]
    );
    // The word the journal and the channel's replies name each command by is
    // written a second time in `channel::op_of`; the serialized tag is its source.
    for command in &commands {
        let tag = serde_json::to_value(command).expect("command serializes")["op"].clone();
        assert_eq!(onepipeline::channel::op_of(command), tag, "{tag}");
        assert_eq!(op_of(command), tag, "{tag}");
    }
    let launch: LaunchConfig =
        serde_json::from_value(overrides["launch_config"].clone()).expect("launch parses");
    assert_eq!(
        serde_json::to_value(&launch).expect("launch serializes"),
        overrides["launch_config"]
    );
    // The version the override lists arrived at, which a later version still reads.
    assert_eq!(launch.schema_version, 10);
    assert!(LAUNCH_CONFIG_SCHEMA_VERSIONS_READ.contains(&launch.schema_version));
    assert_eq!(node.sets.len(), 2);
    let mut empty = node;
    empty.sets.clear();
    assert!(serde_json::to_value(empty)
        .expect("empty node serializes")
        .get("sets")
        .is_none());
}

#[test]
fn the_contracts_launch_config_example_parses_and_round_trips() {
    let yaml = fenced_block_naming("yaml", "schema_version: 2");
    let config: LaunchConfig =
        onepipeline_testfakes::yaml::from_str(&yaml).expect("the launch config parses");
    // A version this build **reads**, which is what the contract's committed
    // example is: the document is approved verbatim and is never edited to
    // follow the schema, so a later version having been written since does not
    // stop the example being a config an operator still has on disk.
    assert!(
        LAUNCH_CONFIG_SCHEMA_VERSIONS_READ.contains(&config.schema_version),
        "the contract's example declares a version this build does not read: {}",
        config.schema_version
    );
    assert_eq!(
        config.pr_author_graph.as_deref(),
        Some("./graphs/pr-author.yaml"),
        "the contract's example declares the launch's other decision and this build \
         does not read it"
    );
    let filters = config.filters;

    let agentgraph = filters
        .agentgraph
        .as_ref()
        .expect("it names a source filter");
    assert_eq!(agentgraph.include, Vec::new(), "an absent include is empty");
    assert_eq!(agentgraph.exclude.len(), 1);
    assert_eq!(agentgraph.exclude[0].kind.as_deref(), Some("turn-activity"));
    let vcs = filters.vcs.as_ref().expect("it names a vcs filter");
    assert_eq!(vcs.include.len(), 2);
    assert_eq!(vcs.include[0].kind.as_deref(), Some("gate-*"));

    // The two shipped profiles, exactly as the contract states them: an
    // override that changed either would be a run whose default view is not the
    // documented one.
    assert_eq!(
        filters.profiles["planner"],
        EventFilter {
            include: vec![Matcher {
                source: Some(Source::Pipeline),
                ..Matcher::default()
            }],
            exclude: Vec::new(),
        }
    );
    assert_eq!(filters.profiles["detailed"], EventFilter::default());

    let round_tripped: Filters =
        serde_json::from_str(&serde_json::to_string(&filters).expect("serializes"))
            .expect("re-parses");
    assert_eq!(round_tripped, filters);

    // The checked-in golden **is** the contract's own example in every
    // respect but one name. Two documents that both claim to pin the launch
    // config's shape and could disagree would be two sources; this is the one
    // place they are held to being one. The one name: the golden is a recording,
    // written when the unfiltered profile shipped as `monitor`, and a recording
    // is never renamed — so it declares its unfiltered override under that
    // retired name, where the contract's example declares it under `detailed`.
    // Same filter, same shape, the operator's own name for it in each.
    let golden: LaunchConfig = serde_json::from_str(
        &std::fs::read_to_string(repo_root().join("tests/golden/launch-config-v2.json"))
            .expect("the golden ships"),
    )
    .expect("the golden parses");
    let mut recorded = golden.filters.clone();
    let retired = recorded
        .profiles
        .remove("monitor")
        .expect("the golden records an override under the name the profile shipped as then");
    assert_eq!(retired, EventFilter::default());
    let mut stated = filters.clone();
    let detailed = stated
        .profiles
        .remove("detailed")
        .expect("the contract's example overrides the shipped `detailed` profile");
    assert_eq!(detailed, EventFilter::default());
    assert_eq!(
        (golden.schema_version, recorded, golden.pr_author_graph),
        (config.schema_version, stated, config.pr_author_graph),
        "tests/golden/launch-config-v2.json and the contract's own example are \
         different documents beyond the recorded override's name"
    );

    // The version before it is still a document this build reads, and it ships
    // as its own golden: the bump is additive, and that promise is to every
    // config already written beside a plan.
    let earlier: LaunchConfig = serde_json::from_str(
        &std::fs::read_to_string(repo_root().join("tests/golden/launch-config-v1.json"))
            .expect("the earlier golden ships"),
    )
    .expect("the earlier golden parses");
    assert_eq!(earlier.schema_version, 1);
    assert_eq!(
        earlier.pr_author_graph, None,
        "the earlier golden carries a key that version never had"
    );
    assert!(
        CONTRACT.contains("a version-1 config is a complete document this build still reads"),
        "the contract no longer says an earlier launch config still reads"
    );
}

/// A launch config declaring only its version is a launch that says nothing.
///
/// The contract's promise to a document written before the block existed, and to
/// one that never wanted it: the block is optional, an empty one is omitted from
/// what this crate writes, and neither is an error.
#[test]
fn the_contracts_launch_config_omits_an_empty_block_and_still_reads() {
    for version in LAUNCH_CONFIG_SCHEMA_VERSIONS_READ {
        let bare: LaunchConfig =
            onepipeline_testfakes::yaml::from_str(&format!("schema_version: {version}\n"))
                .expect("a config may declare only a version");
        assert!(bare.filters.is_empty());
        assert_eq!(bare.pr_author_graph, None);
        assert_eq!(bare.node_validator, None);
    }
    // And what this crate *writes* for one is the version alone: every optional
    // key is omitted, so a launch that declared none is a document an earlier
    // reader accepts.
    assert_eq!(
        serde_json::to_string(&LaunchConfig::default()).expect("serializes"),
        format!(r#"{{"schema_version":{LAUNCH_CONFIG_SCHEMA_VERSION}}}"#),
        "an empty filters block, an absent drafting graph, or an absent node \
         validator was written out"
    );
    assert_contract_names(
        "launch config surface",
        &["--launch-config FILE", "schema_version: 2"],
    );
}

/// The shipped defaults are the contract's, and both are overridable by name.
#[test]
fn the_shipped_profiles_are_the_contracts_own_and_are_overridable() {
    let empty = Filters::default();
    let stamped = |source: Source, significance: onepipeline::vocabulary::Significance| Matcher {
        source: Some(source),
        fields: onepipeline::vocabulary::MatchFields {
            significance: Some(significance),
            ..onepipeline::vocabulary::MatchFields::default()
        },
        ..Matcher::default()
    };
    let planner = EventFilter {
        include: vec![
            Matcher {
                source: Some(Source::Pipeline),
                ..Matcher::default()
            },
            stamped(
                Source::Vcs,
                onepipeline::vocabulary::Significance::Milestone,
            ),
            stamped(Source::Vcs, onepipeline::vocabulary::Significance::Blocker),
        ],
        exclude: vec![stamped(
            Source::Pipeline,
            onepipeline::vocabulary::Significance::Progress,
        )],
    };
    // What the contract spells, and what entry 146 adds to it: the shipped profile
    // also admits a `vcs` event stamped `attention`.
    let added: Matcher =
        serde_json::from_value(divergence_block("146.")["planner_profile_adds"].clone())
            .expect("entry 146 names the matcher it adds");
    assert_eq!(
        added,
        stamped(
            Source::Vcs,
            onepipeline::vocabulary::Significance::Attention
        )
    );
    let contract_planner = planner.clone();
    let mut planner = planner;
    planner.include.push(added);
    assert_eq!(empty.profile("planner").expect("planner ships"), planner);
    let planner = contract_planner;
    // And it is the profile the read-time profiles paragraph spells, read through
    // the grammar the paragraph's own spelling is in.
    let spelled = CONTRACT
        .split_once("Shipped: `planner` is `")
        .and_then(|(_, rest)| rest.split_once('`'))
        .map(|(spec, _)| spec)
        .expect("the contract spells the shipped planner profile");
    assert_eq!(
        EventFilter::parse(&format!("{{{spelled}}}")).expect("the spelling is a filter"),
        planner,
        "docs/contract.md spells a planner profile this build does not ship"
    );
    // And it is the profile entry 123 records, read through the grammar.
    assert_eq!(
        serde_json::from_value::<EventFilter>(divergence_block("123.")["planner_profile"].clone())
            .expect("entry 123's profile is a filter"),
        planner
    );
    assert_eq!(
        empty.profile("detailed").expect("detailed ships"),
        EventFilter::default(),
        "the shipped detailed profile is unfiltered"
    );
    // The name the profile shipped under before it was `detailed` is no alias
    // of it: a launch that declares no profile of that name has none.
    let retired = empty
        .profile("monitor")
        .expect_err("the retired profile name is not an alias")
        .to_string();
    assert!(
        retired.contains("'monitor' is not a filter profile") && retired.contains("detailed"),
        "{retired}"
    );

    let mine = EventFilter::parse(r#"{"include": [{"kind": "node-*"}]}"#).expect("a filter");
    let overridden = Filters {
        profiles: [
            ("planner".to_string(), mine.clone()),
            ("detailed".to_string(), mine.clone()),
        ]
        .into_iter()
        .collect(),
        ..Filters::default()
    };
    assert_eq!(overridden.profile("planner").expect("overridden"), mine);
    assert_eq!(overridden.profile("detailed").expect("overridden"), mine);

    let unknown = empty
        .profile("planer")
        .expect_err("a profile this run does not have is refused");
    let said = unknown.to_string();
    assert!(said.contains("planer"), "{said}");
    assert!(
        said.contains("planner") && said.contains("detailed"),
        "{said}"
    );
}

/// The grammar's refusal semantics, at the boundary a spec crosses.
#[test]
fn a_filter_spec_is_refused_by_the_shared_grammars_own_rules() {
    let unknown_field = EventFilter::parse(r#"{"include": [{"role": "agent"}]}"#)
        .expect_err("a matcher field the grammar does not have is refused");
    let said = unknown_field.to_string();
    assert!(said.contains("role"), "the refusal names the field: {said}");
    // The bus reads a spec through its YAML reader, so where is the position in the spec.
    assert!(
        said.contains("at line 1, column 14"),
        "the refusal says where in the spec: {said}"
    );

    let stray = EventFilter::parse(r#"{"includes": []}"#)
        .expect_err("a filter names include and exclude and nothing else");
    assert!(stray.to_string().contains("includes"), "{stray}");

    // `round` is a reserved label the approved matcher list does not name, so it
    // is refused here like any other non-field rather than quietly accepted.
    let deprecated = EventFilter::parse(r#"{"include": [{"round": "1"}]}"#)
        .expect_err("`round` is not in the grammar");
    assert!(deprecated.to_string().contains("round"), "{deprecated}");

    // Both refusals are at the one boundary: a spec reaches this crate from a
    // command line, from a file, and from the launch record every later read
    // opens, and a filter checked only where an operator typed it would be a
    // record that could be edited into a matcher this build says it will not
    // honour — and then honoured.
    let empty_matcher = EventFilter::parse(r#"{"exclude": [{}]}"#)
        .expect_err("a matcher naming no field matches everything");
    assert!(
        empty_matcher.to_string().contains("exclude[0]"),
        "the refusal names which list and which position in it: {empty_matcher}"
    );

    let empty_field = EventFilter::parse(r#"{"include": [{"kind": ""}]}"#)
        .expect_err("nothing on the stream carries an empty kind");
    assert!(empty_field.to_string().contains("kind"), "{empty_field}");

    // The launch record is that boundary too, and it is the one an operator
    // never typed at: a block edited into a matcher naming nothing is refused
    // where the record is read.
    let record = serde_json::from_str::<Filters>(r#"{"vcs": {"exclude": [{}]}}"#)
        .expect_err("a launch record carrying an unusable filter is refused");
    assert!(record.to_string().contains("exclude"), "{record}");
}

/// Every property a JSON Schema document declares for its object, following the
/// `$ref`s and `allOf`s a flattened field is composed through.
fn property_names(node: &Value, root: &Value) -> BTreeSet<String> {
    let mut names = BTreeSet::new();
    if let Some(properties) = node.get("properties").and_then(Value::as_object) {
        names.extend(properties.keys().cloned());
    }
    if let Some(target) = node
        .get("$ref")
        .and_then(Value::as_str)
        .and_then(|reference| reference.strip_prefix('#'))
        .and_then(|pointer| root.pointer(pointer))
    {
        names.extend(property_names(target, root));
    }
    if let Some(parts) = node.get("allOf").and_then(Value::as_array) {
        for part in parts {
            names.extend(property_names(part, root));
        }
    }
    names
}

/// Every `` `backticked` `` token in one passage of the contract.
fn backticked_in(passage: &str) -> BTreeSet<String> {
    passage
        .split('`')
        .skip(1)
        .step_by(2)
        .map(str::to_owned)
        .collect()
}

/// The contract's envelope-shape and grammar paragraphs are a **marked copy**
/// of `onemessagebus`'s contract, so they are reconciled against the released
/// core itself, not only against fixtures written here: a core release that adds
/// a matcher field, or a lock that moves to a release the copy was not decided
/// against, fails this gate instead of leaving the copy stale in silence.
///
/// The **words** the paragraphs name are this crate's own, so the sources below
/// are held to `onepipeline::vocabulary` rather than to anything the core
/// declares.
#[test]
fn the_marked_copy_of_the_bus_contract_is_reconciled_against_the_released_bus() {
    // The release the copy was decided against is the one this build links.
    let decided = CONTRACT
        .split_once("decided against `onemessagebus` ")
        .and_then(|(_, rest)| {
            rest.split(|c: char| !(c.is_ascii_digit() || c == '.'))
                .next()
        })
        .map(|version| version.trim_end_matches('.'))
        .filter(|version| !version.is_empty())
        .expect("the contract names the bus release its marked copy was decided against");
    let lock = std::fs::read_to_string(repo_root().join("Cargo.lock")).expect("the lock ships");
    // One core, and exactly one copy of it: `onemessagebus-agent` is gone from
    // the graph, so the package this asks about is the only bus left. That the
    // lock carries it once rather than twice is the other half of what makes the
    // copy reconcilable at all — a graph with two would have two grammars —
    // which is why the resolutions are compared as a list.
    let bus = "onemessagebus";
    let resolved: Vec<&str> = lock
        .split("[[package]]")
        .filter(|package| {
            package
                .lines()
                .any(|line| line == format!("name = \"{bus}\""))
        })
        .filter_map(|package| {
            package
                .lines()
                .find_map(|line| line.strip_prefix("version = \""))
                .map(|version| version.trim_end_matches('"'))
        })
        .collect();
    assert_eq!(
        resolved,
        vec![decided],
        "docs/contract.md's copy was decided against `onemessagebus` {decided}, and the lock \
         resolves {bus} at {resolved:?}: re-decide the copy against the linked release"
    );
    assert!(
        !lock.contains("name = \"onemessagebus-agent\""),
        "the lock still carries `onemessagebus-agent`, whose vocabulary this crate now declares"
    );

    // The matcher fields the grammar paragraph names are exactly the fields the
    // bus's own matcher document declares.
    let grammar = CONTRACT
        .lines()
        .find(|line| line.starts_with("**Filtering is owned by the stream's source.**"))
        .expect("the contract states the filter grammar");
    let fields = grammar
        .split_once("A matcher's fields are all optional")
        .and_then(|(_, rest)| rest.split_once("An absent or empty"))
        .map(|(clause, _)| clause)
        .expect("the grammar paragraph lists the matcher's fields");
    let named: BTreeSet<String> = backticked_in(fields)
        .into_iter()
        .filter(|token| token.chars().all(|c| c.is_ascii_lowercase() || c == '_'))
        // The clause names `onevcs` as the producer that stamps `phase`; it is
        // the one lowercase token in it that is not a field.
        .filter(|token| token != "onevcs")
        .collect();
    let document = serde_json::to_value(schemars::schema_for!(Matcher))
        .expect("the matcher document serializes");
    assert_eq!(
        named,
        property_names(&document, &document),
        "the grammar paragraph's matcher fields are not the ones this crate's vocabulary declares"
    );

    // And the sources the merged-stream paragraph names are the bus's own set.
    let sources = CONTRACT
        .split_once("interleaving the three sources ")
        .and_then(|(_, rest)| rest.split_once('.'))
        .map(|(list, _)| backticked_in(list))
        .expect("the contract names the merged stream's sources");
    assert_eq!(
        sources,
        Source::every()
            .iter()
            .map(|source| source.as_str().to_owned())
            .collect::<BTreeSet<_>>(),
        "the contract's sources are not the ones this crate's vocabulary declares"
    );
}

/// The contract's statement of a chain-stopping death names the linked
/// producer's own words for the rule and both causes, so a variant renamed
/// there fails here rather than leaving the paragraph describing a word nothing
/// publishes. `tests/e2e/boundary.rs` drives both causes through the binary.
#[test]
fn the_contract_names_the_producers_words_for_a_chain_that_stopped() {
    use oneagentgraph::event::Cause;
    let passage = CONTRACT
        .split_once("**A chain that stopped raises a finding.**")
        .and_then(|(_, rest)| rest.split_once("\n\n"))
        .map(|(passage, _)| passage)
        .expect("the contract states which death is a chain that stopped");
    let named = backticked_in(passage);
    for word in [
        oneagentgraph::member::Rule::ProviderFailure.as_str(),
        Cause::Unclassified.as_str(),
        Cause::FallbackChainExhausted.as_str(),
        "finding",
        "proposal",
    ] {
        assert!(
            named.contains(word),
            "the chain-stopping paragraph does not name `{word}`: {passage}"
        );
    }
}

/// Every way `committed` departs from the compiled-in registry, one line each:
/// an id [`events_bundle_ids`] lists or a pipeline kind registers that it does
/// not carry, an id it carries that neither names, ids out of
/// [`events_bundle_ids`]'s order, and a document other than the one
/// `onepipeline::payload::registry` holds for its id. Empty when the two agree
/// on every id and every document.
///
/// [`events_bundle_ids`]: onepipeline::vocabulary::events_bundle_ids
fn events_bundle_departures(committed: &str) -> Vec<String> {
    use onepipeline::event::PIPELINE_KINDS;
    use onepipeline::payload::{registry, schema_of};
    use onepipeline::vocabulary::events_bundle_ids;
    let bundle = match onemessagebus::SchemaBundle::from_json(committed) {
        Ok(bundle) => bundle,
        Err(why) => return vec![format!("the bus does not read the document: {why}")],
    };
    let registry = registry();
    let expected: Vec<String> = events_bundle_ids()
        .iter()
        .map(ToString::to_string)
        .collect();
    let pipeline: Vec<String> = PIPELINE_KINDS
        .iter()
        .map(|kind| schema_of(*kind).to_string())
        .filter(|id| !expected.contains(id))
        .collect();
    let carried: Vec<String> = bundle
        .schemas()
        .iter()
        .map(|document| document.id.to_string())
        .collect();
    let mut found = Vec::new();
    for id in expected.iter().chain(&pipeline) {
        if !carried.contains(id) {
            found.push(format!("{id} is registered but not published"));
        }
    }
    for id in &carried {
        if !expected.contains(id) {
            found.push(format!(
                "{id} is published but is not one of the bundle's ids"
            ));
        }
    }
    if found.is_empty() && carried != expected {
        found.push(format!(
            "the bundle lists its ids out of order: {carried:?}, not {expected:?}"
        ));
    }
    for document in bundle.schemas() {
        match registry.schema(&document.id) {
            Some(held) if *held == document.schema => {}
            Some(_) => found.push(format!(
                "{} is published under a document the registry does not hold for it",
                document.id
            )),
            None => found.push(format!(
                "{} is not in the compiled-in registry",
                document.id
            )),
        }
    }
    found
}

/// The committed event bundle is the one this build generates from its
/// compiled-in registry, through the bus's own bundle type: it carries the five
/// event-vocabulary ids and every registered pipeline payload, each under the
/// document the registry holds for it, so a change to a type that is not
/// regenerated here fails, and so does a hand edit.
///
/// `ONEPIPELINE_WRITE_EVENTS_BUNDLE=1` writes the generated document in place of
/// the committed one instead — how it is regenerated, and never set by a check.
#[test]
fn the_committed_events_bundle_is_the_compiled_in_vocabulary() {
    use onepipeline::vocabulary::{
        events_bundle_ids, events_bundle_json, EVENTS_BUNDLE_PATH, EVENTS_BUNDLE_VERSION,
    };
    let path = repo_root().join(EVENTS_BUNDLE_PATH);
    let generated = events_bundle_json();
    match std::env::var("ONEPIPELINE_WRITE_EVENTS_BUNDLE") {
        Ok(value) if value == "1" => {
            std::fs::write(&path, &generated).expect("the bundle is written");
        }
        Ok(value) => panic!("ONEPIPELINE_WRITE_EVENTS_BUNDLE must be 1, got {value:?}"),
        Err(std::env::VarError::NotPresent) => {}
        Err(std::env::VarError::NotUnicode(_)) => {
            panic!("ONEPIPELINE_WRITE_EVENTS_BUNDLE must be UTF-8 value 1")
        }
    }
    let committed = std::fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("{EVENTS_BUNDLE_PATH} is committed: {error}"));
    let regenerate = "If the vocabulary changed on purpose, raise `EVENTS_BUNDLE_VERSION` and \
         regenerate it with `ONEPIPELINE_WRITE_EVENTS_BUNDLE=1 cargo test --test contract \
         the_committed_events_bundle_is_the_compiled_in_vocabulary`; never edit it by hand.";
    let departures = events_bundle_departures(&committed);
    assert!(
        departures.is_empty(),
        "{EVENTS_BUNDLE_PATH} departs from the compiled-in registry:\n{}\n{regenerate}",
        departures.join("\n")
    );
    assert!(
        committed == generated,
        "{EVENTS_BUNDLE_PATH} is not what the compiled-in vocabulary generates. \
         {regenerate}\n--- committed\n{committed}\n--- generated\n{generated}"
    );

    let bundle =
        onemessagebus::SchemaBundle::from_json(&committed).expect("the bus reads the document");
    assert_eq!(bundle.version().to_string(), EVENTS_BUNDLE_VERSION);
    assert_eq!(
        divergence_block("198.")["bundle_versions"]["events"],
        EVENTS_BUNDLE_VERSION,
        "the events bundle version must be the one the newest entry raising it records"
    );
    let carried: Vec<String> = bundle
        .schemas()
        .iter()
        .map(|document| document.id.to_string())
        .collect();
    let vocabulary = [
        "agent.event-envelope@1",
        "agent.event-envelope@2",
        "agent.event-filter@1",
        "agent.artifact-ref@1",
        "agent.labels@1",
    ];
    assert_eq!(
        carried[..vocabulary.len()],
        vocabulary,
        "the bundle no longer leads with exactly the five vocabulary ids this crate owns"
    );
    assert_eq!(
        carried[vocabulary.len()..].len(),
        onepipeline::event::PIPELINE_KINDS.len(),
        "the bundle does not publish one payload per pipeline kind"
    );
    assert!(
        carried[vocabulary.len()..]
            .iter()
            .all(|id| id.starts_with("agent.pipeline.") && id.ends_with("@2")),
        "a pipeline payload is published outside `agent.pipeline.<kind>@2`: {carried:?}"
    );
    assert_eq!(
        carried,
        events_bundle_ids()
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
    );

    let passage = CONTRACT
        .split_once("**The event vocabulary is published as a document.**")
        .and_then(|(_, rest)| rest.split_once("\n\n"))
        .map(|(passage, _)| passage)
        .expect("the contract states the published event bundle");
    let named = backticked_in(passage);
    for word in [
        EVENTS_BUNDLE_PATH,
        "1.1.0",
        "SchemaBundle",
        "onepipeline::vocabulary",
        "PIPELINE_KINDS",
        "agent.pipeline.<kind>@2",
        "onepipeline::payload::registry",
        "onepipeline::payload::schema_of",
    ]
    .into_iter()
    .chain(vocabulary)
    {
        assert!(
            named.contains(word),
            "the event-bundle paragraph does not name `{word}`: {passage}"
        );
    }
    assert!(
        passage.contains("compiled-in registry is its one source"),
        "the paragraph does not say where the bundle comes from: {passage}"
    );

    // `schemas/planner-channel.json` is a different bundle and does not carry
    // these, which is what makes the two statements separable.
    assert!(
        !onepipeline::channel::layout::bundle_json().contains("\"agent.event-envelope@2\""),
        "the planner-channel bundle now publishes the event ids too"
    );
}

/// The drift gate's comparison refuses the committed bundle with one pipeline
/// payload's entry taken out, with a vocabulary entry taken out, and with one
/// entry's document edited, naming the id each time.
#[test]
fn the_events_bundle_gate_refuses_a_missing_or_edited_pipeline_payload() {
    use onepipeline::vocabulary::EVENTS_BUNDLE_PATH;
    let committed = std::fs::read_to_string(repo_root().join(EVENTS_BUNDLE_PATH))
        .expect("the bundle is committed");
    let document: serde_json::Value = serde_json::from_str(&committed).expect("JSON");
    let deferred = "agent.pipeline.concurrent-deferred@2";
    let position = document["schemas"]
        .as_array()
        .expect("a schema list")
        .iter()
        .position(|entry| entry["id"] == deferred)
        .expect("the committed bundle publishes concurrent-deferred");

    let mut removed = document.clone();
    removed["schemas"]
        .as_array_mut()
        .expect("a schema list")
        .remove(position);
    let departures = events_bundle_departures(&removed.to_string());
    assert!(
        departures
            .iter()
            .any(|line| *line == format!("{deferred} is registered but not published")),
        "a missing {deferred} entry was not refused: {departures:?}"
    );

    let mut unlabelled = document.clone();
    unlabelled["schemas"]
        .as_array_mut()
        .expect("a schema list")
        .retain(|entry| entry["id"] != "agent.labels@1");
    assert_eq!(
        events_bundle_departures(&unlabelled.to_string()),
        ["agent.labels@1 is registered but not published"],
        "a missing vocabulary entry was not refused"
    );

    let mut edited = document;
    edited["schemas"][position]["schema"]["required"] = serde_json::json!(["launching"]);
    let departures = events_bundle_departures(&edited.to_string());
    assert_eq!(
        departures,
        [format!(
            "{deferred} is published under a document the registry does not hold for it"
        )],
        "an edited {deferred} document was not refused alone"
    );
}

#[test]
fn an_invalid_bundle_write_switch_refuses_without_rewriting_the_file() {
    let path = repo_root().join(onepipeline::vocabulary::EVENTS_BUNDLE_PATH);
    let before = std::fs::read(&path).expect("the bundle is committed");
    let output = std::process::Command::new(std::env::current_exe().expect("test binary"))
        .args([
            "--exact",
            "the_committed_events_bundle_is_the_compiled_in_vocabulary",
            "--nocapture",
        ])
        .env("ONEPIPELINE_WRITE_EVENTS_BUNDLE", "0")
        .output()
        .expect("the contract test runs as a subprocess");
    assert!(
        !output.status.success(),
        "0 must not enable a tracked-file write"
    );
    assert!(
        String::from_utf8_lossy(&output.stderr)
            .contains("ONEPIPELINE_WRITE_EVENTS_BUNDLE must be 1"),
        "the refusal did not name the invalid switch: {output:?}"
    );
    assert_eq!(std::fs::read(path).expect("the bundle remains"), before);
}

/// The committed planner-channel document is the one this build generates
/// from its compiled-in layout, through the bus's own document types: a change
/// to the layout that is not regenerated here fails, and so does a hand edit.
///
/// `ONEPIPELINE_WRITE_LAYOUT_DOCUMENT=1` writes the generated document in place
/// of the committed one instead — how it is regenerated, and never set by a
/// check.
#[test]
fn the_committed_planner_channel_document_is_the_compiled_in_layout() {
    use onepipeline::channel::layout::{bundle_json, DOCUMENT_PATH};
    let path = repo_root().join(DOCUMENT_PATH);
    let generated = bundle_json();
    if std::env::var_os("ONEPIPELINE_WRITE_LAYOUT_DOCUMENT").is_some() {
        std::fs::write(&path, &generated).expect("the document is written");
    }
    let committed = std::fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("{DOCUMENT_PATH} is committed: {error}"));
    assert!(
        committed == generated,
        "{DOCUMENT_PATH} is not what the compiled-in layout generates. If the layout \
         changed on purpose, raise `DOCUMENT_VERSION` and regenerate it with \
         `ONEPIPELINE_WRITE_LAYOUT_DOCUMENT=1 cargo test --test contract \
         the_committed_planner_channel_document_is_the_compiled_in_layout`; never edit it \
         by hand.\n--- committed\n{committed}\n--- generated\n{generated}"
    );
}

/// The contract states where the document is, the version it declares and
/// that the compiled-in layout is its source — and each of those is true of the
/// committed document, read back through the bus's own bundle type.
#[test]
fn the_contract_states_the_planner_channel_documents_path_version_and_source() {
    use onepipeline::channel::layout::{document, DOCUMENT_PATH, DOCUMENT_VERSION};
    let passage = CONTRACT
        .split_once("**The planner-channel layout is published as a document.**")
        .and_then(|(_, rest)| rest.split_once("\n\n"))
        .map(|(passage, _)| passage)
        .expect("the contract states the published layout document");
    let named = backticked_in(passage);
    for word in [DOCUMENT_PATH, "1.1.0", "LayoutDocument", "SchemaBundle"] {
        assert!(
            named.contains(word),
            "the layout-document paragraph does not name `{word}`: {passage}"
        );
    }
    assert!(
        passage.contains("compiled-in layout is its one source"),
        "the paragraph does not say where the document comes from: {passage}"
    );
    let committed = std::fs::read_to_string(repo_root().join(DOCUMENT_PATH))
        .expect("the document is committed");
    let bundle =
        onemessagebus::SchemaBundle::from_json(&committed).expect("the bus reads the document");
    assert_eq!(bundle.version().to_string(), DOCUMENT_VERSION);
    assert_eq!(
        divergence_block("204.")["bundle_versions"]["planner_channel"],
        DOCUMENT_VERSION,
        "the planner-channel version must be the one the newest entry raising it records"
    );
    assert_eq!(bundle.layouts(), [document()]);
}

/// `exclude` wins, an absent `include` admits everything, and a glob is `*`.
#[test]
fn the_grammar_matches_the_way_the_contract_says_it_does() {
    let envelope = |source: Source, kind: &str, labels: Labels| Envelope {
        v: ENVELOPE_VERSION,
        ts: "2026-08-15T00:00:00.000Z".into(),
        stream: "s".into(),
        seq: 0,
        source,
        kind: EventKind(kind.into()),
        dimensions: Default::default(),
        labels,
        payload: Default::default(),
        artifacts: Vec::new(),
    };
    let plain = envelope(Source::Agentgraph, "turn-activity", Labels::default());

    assert!(
        EventFilter::default().matches(&plain),
        "an absent include admits everything"
    );
    let excluded = EventFilter::parse(r#"{"exclude": [{"kind": "turn-*"}]}"#).expect("a filter");
    assert!(!excluded.matches(&plain), "a glob matches the wire string");
    let both = EventFilter::parse(
        r#"{"include": [{"source": "agentgraph"}], "exclude": [{"kind": "turn-activity"}]}"#,
    )
    .expect("a filter");
    assert!(!both.matches(&plain), "exclude wins over include");

    // A label the envelope never stamped is not a wildcard.
    let asks_node = EventFilter::parse(r#"{"include": [{"node": "build"}]}"#).expect("a filter");
    assert!(
        !asks_node.matches(&plain),
        "an unstamped label never matches"
    );
    assert!(asks_node.matches(&envelope(
        Source::Pipeline,
        "node-settled",
        Labels {
            node: Some("build".into()),
            ..Labels::default()
        }
    )));

    // `member` has no typed slot on this crate's labels, so it is read out of
    // the extras a relayed envelope stamps it in.
    let asks_member =
        EventFilter::parse(r#"{"include": [{"member": "worker"}]}"#).expect("a filter");
    let mut relayed = plain.clone();
    relayed
        .labels
        .extra
        .insert("member".into(), json!("worker"));
    assert!(asks_member.matches(&relayed));
    assert!(!asks_member.matches(&plain));
}

#[test]
fn a_dispatch_is_cancelled_the_two_ways_the_contract_names() {
    assert_ne!(CancelMode::Cooperative, CancelMode::Kill);
    assert_contract_names("CancelMode variant", &["Cooperative | Kill"]);
}

#[test]
fn the_contract_declares_the_seams_traits_and_methods() {
    let sketch = fenced_block_naming("rust", "pub trait Executor");
    for item in [
        "pub trait Executor",
        "fn name(",
        "fn capabilities(",
        "fn capacity(",
        "fn dispatch(",
        "pub struct DispatchRequest",
        "pub trait DispatchHandle",
        "fn events(",
        "fn wait(",
        "fn cancel(",
    ] {
        assert!(
            sketch.contains(item),
            "the contract's Rust block no longer declares `{item}`"
        );
    }
}

/// The host-shutdown seam the contract spells, held to the types the crate
/// publishes.
///
/// The block is a **sketch** — the contract writes the seam as a consumer reads
/// it — so what is held here is that every item it names exists under that name,
/// and the signatures are held by the coercions in
/// `the_contract_names_every_post_launch_verb_the_sdk_publishes_and_no_other`,
/// which is the drift gate this file uses everywhere. A type added to the block
/// and not to `verbs` fails to compile here before the document can promise it.
#[test]
fn the_contract_declares_the_host_shutdown_seam_this_crate_publishes() {
    use onepipeline::verbs::{
        BranchPreserved, DispatchEnding, DispatchStopped, Preserved, RunShutdown, Shutdown,
        ShutdownRequest, ShutdownScope, StopTeardown,
    };
    let sketch = fenced_block_naming("rust", "pub enum ShutdownScope");
    for item in [
        "pub enum ShutdownScope { Run(String), Mine, Host }",
        "pub struct ShutdownRequest",
        "pub enum DispatchEnding { Graceful, Killed, StillRunning }",
        "pub enum Preserved { Pushed, AlreadyOnOrigin, NoRemote, Refused }",
        "pub struct DispatchStopped",
        "pub struct BranchPreserved",
        "pub struct RunShutdown",
        "pub struct Shutdown",
        "pub fn shutdown(root: &Path, request: ShutdownRequest) -> Result<Shutdown>;",
        "pub fn render_shutdown(shutdown: &Shutdown) -> String;",
        "impl Shutdown { pub fn exit_code(&self) -> i32; }",
        "pub not_pushed: Vec<(String, String)>",
        "pub not_pushed_unread: Option<String>",
    ] {
        assert!(
            sketch.contains(item),
            "the contract's shutdown block no longer declares `{item}`"
        );
    }

    // Every field the block spells, with its type, is exactly the set the
    // exhaustive literals below name — so a field the document adds, drops,
    // renames or retypes fails here, and one the crate adds or drops fails
    // those literals to compile.
    for (name, fields) in [
        (
            "ShutdownRequest",
            &[
                ("scope", "ShutdownScope"),
                ("session", "String"),
                ("grace", "Duration"),
                ("force", "bool"),
            ][..],
        ),
        (
            "DispatchStopped",
            &[
                ("node", "String"),
                ("pid", "u32"),
                ("interrupt", "String"),
                ("detail", "String"),
                ("ended", "DispatchEnding"),
                ("waited", "Duration"),
            ][..],
        ),
        (
            "BranchPreserved",
            &[
                ("identity", "String"),
                ("branch", "String"),
                ("outcome", "Preserved"),
                ("remote", "Option<String>"),
                ("commit", "Option<String>"),
                ("detail", "String"),
            ][..],
        ),
        (
            "RunShutdown",
            &[
                ("run", "String"),
                ("owner", "String"),
                ("forced_over_owner", "bool"),
                ("dispatches", "Vec<DispatchStopped>"),
                ("teardown", "journal::StopTeardown"),
                ("branches", "Vec<BranchPreserved>"),
            ][..],
        ),
        (
            "Shutdown",
            &[
                ("root", "PathBuf"),
                ("scope", "ShutdownScope"),
                ("grace", "Duration"),
                ("forced", "bool"),
                ("runs", "Vec<RunShutdown>"),
                ("not_pushed", "Vec<(String, String)>"),
                ("not_pushed_unread", "Option<String>"),
            ][..],
        ),
    ] {
        let expected: Vec<(String, String)> = fields
            .iter()
            .map(|(field, ty)| ((*field).to_string(), (*ty).to_string()))
            .collect();
        assert_eq!(
            sketch_struct_fields(&sketch, name),
            expected,
            "the contract's `{name}` fields have drifted from the type this crate publishes"
        );
    }

    // The values the block names, built here so a variant renamed or dropped
    // fails to compile rather than leaving the document promising it.
    let stopped = DispatchStopped {
        node: "build".into(),
        pid: 4_242,
        interrupt: "delivered".into(),
        detail: "the running turn took the redirection".into(),
        ended: DispatchEnding::Graceful,
        waited: std::time::Duration::from_secs(3),
    };
    let preserved = BranchPreserved {
        identity: "github.com/owner/service".into(),
        branch: "feat/thing".into(),
        outcome: Preserved::Pushed,
        remote: Some("https://github.com/owner/service.git".into()),
        commit: Some("abc1234".into()),
        detail: String::new(),
    };
    let run = RunShutdown {
        run: "run-1".into(),
        owner: "[mine]".into(),
        forced_over_owner: false,
        dispatches: vec![stopped],
        teardown: StopTeardown::Signalled,
        branches: vec![preserved],
    };
    let shutdown = Shutdown {
        root: PathBuf::from("/runs"),
        scope: ShutdownScope::Host,
        grace: std::time::Duration::from_secs(600),
        forced: false,
        runs: vec![run],
        not_pushed: vec![("github.com/owner/other".into(), "feat/left".into())],
        not_pushed_unread: None,
    };
    // Everything went as it was asked to, so this is exit 0 — and the report
    // still names the branch nobody pushed, which is a fact rather than a
    // failure.
    assert_eq!(shutdown.exit_code(), 0);
    let report = onepipeline::verbs::render_shutdown(&shutdown);
    assert!(report.contains("/runs"), "{report}");
    assert!(
        report.contains("github.com/owner/other@feat/left"),
        "{report}"
    );
    assert!(report.contains("on its origin unproven"), "{report}");

    // And a dispatch the deadline reaped is the refusal the contract assigns.
    let killed = Shutdown {
        runs: vec![RunShutdown {
            dispatches: vec![DispatchStopped {
                ended: DispatchEnding::Killed,
                ..shutdown.runs[0].dispatches[0].clone()
            }],
            ..shutdown.runs[0].clone()
        }],
        ..shutdown
    };
    assert_eq!(killed.exit_code(), EXIT_REFUSED);

    // The three scopes and the default grace are the document's own.
    assert_ne!(ShutdownScope::Mine, ShutdownScope::Host);
    let _: ShutdownRequest = ShutdownRequest {
        scope: ShutdownScope::Run("run-1".into()),
        session: "s".into(),
        grace: std::time::Duration::from_secs(onepipeline::cli::DEFAULT_SHUTDOWN_GRACE_SECONDS),
        force: false,
    };
    assert_eq!(onepipeline::cli::DEFAULT_SHUTDOWN_GRACE_SECONDS, 600);
    assert_contract_names(
        "shutdown paragraph's",
        &[
            "`onepipeline shutdown [RUN] [--mine] [--host] [--grace SECONDS] [--force]`",
            "**default 600**",
            "A shutdown journals no `run-stopped` and fires no run-end hook",
            "on its origin *unproven*",
        ],
    );
}

/// The `pub name: Type` fields a sketched `pub struct` spells, in order, with
/// each type's whitespace collapsed and the block's doc comments left out.
fn sketch_struct_fields(sketch: &str, name: &str) -> Vec<(String, String)> {
    let code: String = sketch
        .lines()
        .filter(|line| !line.trim_start().starts_with("///"))
        .collect::<Vec<_>>()
        .join("\n");
    let open = format!("pub struct {name} {{");
    let start = code
        .find(&open)
        .unwrap_or_else(|| panic!("the contract's shutdown block declares no `{open}`"))
        + open.len();
    // The body ends at the brace that closes it; a field type such as
    // `Vec<(String, String)>` nests parentheses and angles but never braces.
    let body = &code[start..start + code[start..].find('}').expect("the struct closes")];
    let mut fields = Vec::new();
    let mut depth = 0_i32;
    let mut field = String::new();
    for ch in body.chars().chain(std::iter::once(',')) {
        match ch {
            '<' | '(' => depth += 1,
            '>' | ')' => depth -= 1,
            _ => {}
        }
        if ch == ',' && depth == 0 {
            let spelled = field.split_whitespace().collect::<Vec<_>>().join(" ");
            if let Some(rest) = spelled.strip_prefix("pub ") {
                let (field_name, ty) = rest.split_once(':').expect("a field has a type");
                fields.push((field_name.trim().to_string(), ty.trim().to_string()));
            }
            field.clear();
        } else {
            field.push(ch);
        }
    }
    fields
}

/// A plan exercising every node shape the contract names.
fn every_node_shape() -> Value {
    json!({
        "schema_version": PLAN_SCHEMA_VERSION,
        "name": "every-shape",
        "concurrency": 3,
        "goal": {"text": "prove the schema"},
        "tasks": [
            {
                "id": "direct",
                "persona": "engineer",
                "task": "## What\nx\n\n## Why\ny\n\n## Acceptance criteria\n- z",
                "max_turns": 24,
                "expects_no_diff": true,
                "context": "the earlier round already landed the schema",
                "executor": "local",
                "agent_graph": "./graphs/node-scope.yaml",
                "deps": ["run:other-run#upstream"]
            },
            {
                "id": "approval",
                "kind": "human",
                "task": "Approve the design.",
                "deps": ["direct"]
            },
            {
                "id": "lifecycle",
                "repo": "nickderobertis/some-service",
                "repo_type": "team",
                "workflow": "remote",
                "merge_policy": "change-auto",
                "base_branch": "main",
                "branch": "feat/thing",
                "title": "feat: thing",
                "execution_checkout": "isolated",
                "parked": true,
                "resume": {
                    "branch": "feat/thing",
                    "checkpoint": "abc1234",
                    "completed_steps": ["implement"]
                },
                "deps": ["approval"],
                "steps": [
                    {
                        "id": "implement",
                        "persona": "engineer",
                        "task": "## What\nx\n\n## Acceptance criteria\n- x holds",
                        "max_turns": 32,
                        "expects_no_diff": false,
                        "executor": "local",
                        "agent_graph": "./graphs/node-scope.yaml"
                    },
                    {
                        "id": "sign-off",
                        "kind": "human",
                        "task": "Exercise staging and approve.",
                        "deps": ["implement"]
                    }
                ]
            }
        ]
    })
}

#[test]
fn the_plan_schema_carries_every_node_shape_the_contract_names() {
    let plan: Plan = serde_json::from_value(every_node_shape()).expect("the plan parses");

    assert_eq!(plan.schema_version, PLAN_SCHEMA_VERSION);
    assert_eq!(plan.concurrency, 3);
    assert_eq!(plan.goal.as_ref().expect("a goal").text, "prove the schema");
    assert_eq!(plan.tasks.len(), 3);

    let direct = &plan.tasks[0];
    assert_eq!(direct.kind, NodeKind::Agent, "`agent` is the default kind");
    assert!(direct.expects_no_diff);
    assert_eq!(
        direct.max_turns,
        Some(24),
        "a turn budget is a node-level control the schema keeps"
    );
    assert_eq!(direct.executor.as_deref(), Some("local"));
    assert_eq!(
        direct.agent_graph,
        Some(ConfigRef("./graphs/node-scope.yaml".into())),
        "`agent_graph` is an oneagentgraph config reference"
    );
    assert_eq!(
        direct.context.as_deref(),
        Some("the earlier round already landed the schema")
    );
    assert_eq!(
        direct.deps,
        vec!["run:other-run#upstream"],
        "a cross-DAG reference is a dependency like any other"
    );

    assert_eq!(plan.tasks[1].kind, NodeKind::Human);

    let lifecycle = &plan.tasks[2];
    assert_eq!(
        lifecycle.repo.as_deref(),
        Some("nickderobertis/some-service")
    );
    assert_eq!(lifecycle.repo_type, Some(RepoType::Team));
    assert_eq!(lifecycle.workflow, Some(Workflow::Remote));
    assert_eq!(lifecycle.merge_policy, Some(MergePolicy::ChangeAuto));
    assert!(lifecycle.parked);
    assert_eq!(
        lifecycle.resume,
        Some(Resume {
            branch: "feat/thing".into(),
            checkpoint: Some("abc1234".into()),
            completed_steps: vec!["implement".into()],
        })
    );
    let steps = lifecycle
        .steps
        .as_ref()
        .expect("nested steps on one branch");
    assert_eq!(steps.len(), 2);
    assert_eq!(steps[0].kind, NodeKind::Agent);
    assert_eq!(steps[1].kind, NodeKind::Human);
    assert_eq!(
        steps[0].max_turns,
        Some(32),
        "a step carries its own turn budget"
    );

    assert_contract_names(
        "node shape",
        &[
            "`agent` direct",
            "lifecycle with `repo`",
            "`kind: human`",
            "nested `steps` on one branch",
            "`expects_no_diff`",
            "`context`",
            "cross-DAG `run:<id>#<node>` refs",
            "per-node `max_turns`",
            "`executor: NAME`",
            "`agent_graph: REF`",
        ],
    );
}

/// The contract's schema version and this crate's are the same number, and every
/// version the document says this build reads, it reads.
///
/// The plan schema is a serialized contract: a document says which version it
/// was written at, and a reader decides by that. So the number the document
/// states and the number the code writes are gated against each other here — and
/// so is the set below it, because "an earlier plan still runs" is a promise to
/// every plan already written on a host and there is nothing else holding it.
#[test]
fn the_contracts_plan_schema_version_is_the_one_this_crate_writes() {
    assert!(
        CONTRACT.contains(&format!("Plan schema v{PLAN_SCHEMA_VERSION} =")),
        "the contract states a different plan schema version than this crate writes \
         ({PLAN_SCHEMA_VERSION})"
    );
    assert!(
        CONTRACT.contains("this build reads **3, 2, and 1**"),
        "the contract no longer names the versions this build reads"
    );
    assert_eq!(
        PLAN_SCHEMA_VERSIONS_READ,
        [3, 2, 1],
        "this crate reads a different set of versions than the contract states"
    );

    // Every version the contract names, as a document an operator wrote: each
    // one reads, and each keeps the version it declares — a reader decides by
    // that number, so a schema that normalized it would answer for a document
    // nobody wrote. That a *project* declaring each one executes is driven
    // through the binary and a real store, in `tests/e2e/plan.rs`, and all the
    // way to a publication in `tests/e2e/lifecycle.rs`, because that is where a
    // planner meets either answer.
    for version in PLAN_SCHEMA_VERSIONS_READ {
        let plan: Plan = serde_json::from_value(json!({
            "schema_version": version,
            "tasks": [{"id": "a", "persona": "engineer", "task": "## What\nDo it.\n\n## Acceptance criteria\n- it is done"}],
        }))
        .unwrap_or_else(|why| panic!("a version {version} plan is a readable document: {why}"));
        assert_eq!(plan.schema_version, version);
    }

    // What this crate *writes* carries the current number, whatever it read.
    let earlier: Plan = serde_json::from_value(json!({
        "schema_version": 1,
        "tasks": [{"id": "a", "persona": "engineer", "task": "## What\nDo it.\n\n## Acceptance criteria\n- it is done"}],
    }))
    .expect("it still reads");
    let current = Plan {
        schema_version: PLAN_SCHEMA_VERSION,
        ..earlier
    };
    let written = serde_json::to_value(&current).expect("it serialises");
    assert_eq!(written["schema_version"], PLAN_SCHEMA_VERSION);
}

/// Every field the contract says a task carries under `onepipeline.<field>` is
/// a field of this schema.
///
/// The mapping itself is behind the surface — a plan is read out of the store by
/// the private engine, and `tests/e2e/plan.rs` drives it through the real binary
/// against a real project. What this holds is the half a document can drift on
/// alone: the contract names each reserved key in writing, and a key naming no
/// field of `Plan` or `Node` would be a promise nothing could keep.
#[test]
fn every_reserved_metadata_key_the_contract_names_is_a_field_of_this_schema() {
    let plan = serde_json::to_value(Plan {
        schema_version: PLAN_SCHEMA_VERSION,
        goal: Some(onepipeline::plan::Goal { text: "why".into() }),
        name: Some("named".into()),
        concurrency: 2,
        tasks: Vec::new(),
        export_edges: vec![onepipeline::plan::ExportEdge {
            from: "producer".into(),
            to: "consumer".into(),
            source_directory: "examples/generic".into(),
            target_directory: "examples".into(),
            accepted_opaque: Vec::new(),
        }],
    })
    .expect("a plan serialises");
    // Every optional field set, so the serialized shape names all of them: an
    // omitted one would read here as a field the schema does not have.
    let node = serde_json::to_value(Node {
        human_item: Some(onepipeline::human_items::HumanItemMetadata {
            kind: onepipeline::human_items::HumanItemKind::Task,
            priority: onepipeline::human_items::Priority::Low,
            title: "Review".into(),
            body: "Confirm.".into(),
            choices: Vec::new(),
            expiry: Vec::new(),
            approval: None,
        }),
        id: "n".into(),
        kind: NodeKind::Human,
        command: Some(vec!["./scripts/step.sh".into()]),
        timeout_seconds: std::num::NonZeroU64::new(600),
        guard: Some(vec!["./scripts/needed.sh".into()]),
        guard_timeout_seconds: std::num::NonZeroU64::new(60),
        task: Some("t".into()),
        persona: Some("engineer".into()),
        deps: vec!["other".into()],
        max_turns: Some(1),
        sets: vec!["members.worker.agent.model=example".into()],
        skills: vec!["run-e2e".into()],
        expects_no_diff: true,
        context: Some("note".into()),
        parked: true,
        executor: Some("local".into()),
        agent_graph: Some(ConfigRef("g".into())),
        repo: Some("github.com/owner/name".into()),
        repo_type: Some(RepoType::Team),
        workflow: Some(Workflow::Remote),
        merge_policy: Some(MergePolicy::ChangeAuto),
        base_branch: Some("main".into()),
        branch: Some("topic".into()),
        title: Some("feat: x".into()),
        body: Some("why".into()),
        draft: true,
        publish: Publish::Preserve,
        execution_checkout: Some("checkout".into()),
        pool: Some(1),
        overflow: Some(onevcs::Bound::Bounded(2)),
        steps: Some(Vec::new()),
        resume: Some(Resume {
            branch: "topic".into(),
            checkpoint: None,
            completed_steps: Vec::new(),
        }),
        adoption: Some(Adoption::Published),
        amendment: Some("changed requirements".into()),
        consumes: std::collections::BTreeMap::new(),
        delivers: vec!["tickets:t-1".into()],
        task_record: Some(TaskRecord {
            id: "t-1".into(),
            key: Some("ENG-1".into()),
            title: "feat: x".into(),
            source: None,
            repositories: vec![
                "github.com/owner/name".into(),
                "github.com/owner/other".into(),
            ],
            priority: None,
        }),
        assets_from: Some("plans:author".parse().expect("a qualified task")),
        classification: onetaskgraph_plugin_api::Classification::Private,
    })
    .expect("a node serialises");
    let fields: BTreeSet<String> = plan
        .as_object()
        .expect("a mapping")
        .keys()
        .chain(node.as_object().expect("a mapping").keys())
        .cloned()
        .collect();

    // The run-history paragraph names a second `onepipeline.`-prefixed
    // namespace — the labels the engine stamps on a oneharness session — which
    // is the `oneharness_history` block's and not plan metadata at all, so what
    // that block names is left out of this inventory.
    let history: Value = serde_json::from_str(&fenced_block_naming("json", "oneharness_history"))
        .expect("the run-history block is JSON");
    let history = &history["oneharness_history"];
    let stamped: BTreeSet<String> = history["labels"]
        .as_object()
        .expect("the block names its labels")
        .values()
        .filter_map(Value::as_str)
        .map(ToOwned::to_owned)
        .chain(history["label_prefix"].as_str().map(ToOwned::to_owned))
        .collect();
    // The user's-words amendment names the plan author's claim — read off the
    // project's and each task's metadata verbatim, never mapped onto a plan field —
    // and the labels an answer turn carries in a oneharness session, which are no
    // plan metadata at all; what its block names is left out too.
    let words: Value =
        serde_json::from_str(&fenced_block_naming("json", "\"onepipeline.user_words\""))
            .expect("the user's words block is JSON");
    let authored: BTreeSet<&str> = words
        .as_object()
        .expect("the block is an object")
        .keys()
        .map(String::as_str)
        .chain(
            words["answer_labels"]
                .as_object()
                .expect("the block names its labels")
                .keys()
                .map(String::as_str),
        )
        .filter(|key| key.starts_with("onepipeline."))
        .collect();
    let claimed_or_labelled =
        |token: &str| authored.contains(token.split('=').next().unwrap_or(token));
    // Settlement provenance is engine output on the board, not authorable plan
    // input. The taskgraph and writeback tests exercise these private keys; keep
    // their documented classification explicit without adding public fields.
    let projection_keys = ["onepipeline.settlement", "onepipeline.projected_status"];
    for key in projection_keys {
        assert!(CONTRACT.contains(&format!("`{key}`")));
    }
    assert!(CONTRACT.contains("projection-only"));
    // What `plan writeback-keys` prints is every key the write-back owns, as the binary
    // answers it; one of those the contract names is a store record, and a plan field only
    // where the plan schema says so, which the loop below holds of every other key.
    let owned: BTreeSet<String> = writeback_keys()
        .into_iter()
        .filter(|key| !fields.contains(key.trim_start_matches("onepipeline.")))
        .collect();
    let named: BTreeSet<String> = backticked()
        .iter()
        .filter(|token| {
            !stamped.contains(*token)
                && !claimed_or_labelled(token)
                && !projection_keys.contains(&token.as_str())
                && !owned.contains(*token)
        })
        .filter_map(|token| token.strip_prefix("onepipeline.").map(ToOwned::to_owned))
        .filter(|field| field != "<field>")
        .collect();
    assert!(
        !named.is_empty(),
        "the contract names no reserved metadata key at all"
    );
    for field in &named {
        assert!(
            fields.contains(field),
            "the contract reserves `onepipeline.{field}`, which is not a field of the plan schema"
        );
    }
    // The four the contract calls the plan's own sit on the **project** rather
    // than on a task, and it names them in one sentence rather than one key at a
    // time — so that sentence is what is held, and each of the four is a field
    // of the plan.
    assert!(
        CONTRACT.contains(
            "The plan-level fields — `schema_version`, `goal`, `name`, `concurrency`, \
             `export_edges` — are reserved metadata keys `onepipeline.<field>` on the **project**"
        ),
        "the contract no longer states which fields the project carries"
    );
    for field in [
        "schema_version",
        "goal",
        "name",
        "concurrency",
        "export_edges",
    ] {
        assert!(
            plan.as_object().expect("a mapping").contains_key(field),
            "the contract reserves `{field}` on the project, which is not a plan field"
        );
    }
}

/// The retired field, refused **by name** at every boundary a plan crosses.
///
/// `deny_unknown_fields` would answer a plan still carrying it with a bare
/// `unknown field`, which tells a planner that a field does not exist and not
/// where the review bar they wrote belongs. Every plan written before this schema
/// change carries one, so the refusal has to say where the bar goes instead.
///
/// Two halves. Here: the field is not in the schema at any version this build
/// reads, which is what makes the named refusal the only answer there can be.
/// In `tests/e2e/plan.rs`: a real project carrying `onepipeline.done_when` is
/// refused **by that name**, through the binary, with the bar's new home in the
/// message — which is where a planner meets it.
#[test]
fn a_plan_still_carrying_done_when_is_refused_by_name_and_told_where_the_bar_goes() {
    assert!(
        CONTRACT.contains("A plan still carrying `done_when` is refused **by name**"),
        "the contract no longer states the refusal"
    );
    assert!(
        CONTRACT.contains(
            "A retired field is refused by its own name here exactly as it is in a \
                           plan document"
        ),
        "the contract no longer carries the refusal into the store"
    );
    for version in PLAN_SCHEMA_VERSIONS_READ {
        for field in ["done_when", "verify_via_ci"] {
            let refused = serde_json::from_value::<Plan>(json!({
                "schema_version": version,
                "tasks": [{"id": "contract", "persona": "engineer", "task": "## What\nt\n\n## Acceptance criteria\n- t holds", field: true}],
            }))
            .expect_err("a retired field is not a field of this schema");
            assert!(
                refused.to_string().contains(field),
                "the schema's own refusal does not name the field: {refused}"
            );
        }
    }
    // A step carries the same fields and is held to the same schema.
    for field in ["done_when", "verify_via_ci"] {
        serde_json::from_value::<Step>(json!({"id": "implement", field: true}))
            .expect_err("a retired field is not a field of a step either");
    }
    // And a plan that carries none reads, with what it did declare intact.
    let plan: Plan = serde_json::from_value(json!({
        "schema_version": PLAN_SCHEMA_VERSION,
        "tasks": [{"id": "contract", "persona": "engineer", "task": "## What\nt\n\n## Acceptance criteria\n- t holds", "max_turns": 45}],
    }))
    .expect("a plan without the retired field reads");
    assert_eq!(plan.tasks[0].max_turns, Some(45));
}

/// A dispatch an external caller builds carries its node's controls into the
/// launch, and a control the graph has no field for refuses that launch.
///
/// Through the public seam, with no `run_id`: nothing here reads a launch record,
/// so what reaches `oneagentgraph` is the request's own `controls` or nothing at
/// all. The sibling checks an override against the same schema it reads the graph
/// with, so a `max_turns` addressed to a single-sided member — which has no such
/// field — is refused by name. That refusal is only reachable if the control was
/// transmitted; a dispatch that dropped it would launch the graph happily.
#[test]
fn a_dispatch_built_outside_a_run_still_carries_its_controls_into_the_launch() {
    // Both of these are the whole process's: the root is keyed on this test
    // rather than on the process it runs in, and the variable naming it is set
    // under the lock a sibling test setting the seam's own variables also holds.
    let _seam = seam_env_lock();
    let root = scratch("seam");
    std::env::set_var("ONEAGENTGRAPH_STATE_DIR", root.join("state"));
    let graph = root.join("single-sided.yaml");
    std::fs::write(
        &graph,
        "version: 1\nname: single-sided\nmembers:\n  worker:\n    kind: oneharness\n    \
         oneharness_config: ./nothing.toml\n",
    )
    .expect("the graph is written");

    let request = |controls| DispatchRequest {
        graph: ConfigRef(graph.display().to_string()),
        task: "## What\nDo the thing.\n\n## Acceptance criteria\n- the thing is done.".into(),
        labels: Labels::default(),
        controls,
        workspace: WorkspaceSpec::Path(root.clone()),
        cancel: CancellationToken::new(),
        attempt: NonZeroU32::MIN,
    };

    let Err(refused) = LocalExecutor.dispatch(request(NodeControls {
        max_turns: NonZeroU32::new(45),
        ..NodeControls::default()
    })) else {
        panic!("a single-sided member has no `max_turns`, so the launch cannot start");
    };
    let refused = refused.to_string();
    assert!(
        refused.contains("max_turns"),
        "the control never reached the launch: {refused}"
    );

    // Without one, nothing addresses that field at all, and the launch fails
    // further in — on the config this graph names and this test never wrote.
    let Err(other) = LocalExecutor.dispatch(request(NodeControls::default())) else {
        panic!("the graph names a config that does not exist");
    };
    assert!(
        !other.to_string().contains("max_turns"),
        "a control nobody declared was sent anyway: {other}"
    );
    std::env::remove_var("ONEAGENTGRAPH_STATE_DIR");
    std::fs::remove_dir_all(&root).ok();
}

/// A node's turn budget reaches the graph that runs it, read off the effective
/// configuration rather than off the code path that composed it.
///
/// The overrides this crate renders are applied to the **shipped** node-scope
/// graph by `oneagentgraph`'s own applier — the same call its `run` makes before
/// it builds a member — and the worker is read out of the result. A budget the
/// overrides never carried cannot survive that, and neither can one addressed to
/// a member or a field the sibling does not have.
#[test]
fn a_declared_turn_budget_reaches_the_effective_configuration_of_the_worker() {
    assert!(
        CONTRACT.contains("`max_turns` is the worker member's own turn ceiling"),
        "the contract no longer says where a turn budget lands"
    );
    let text = std::fs::read_to_string(repo_root().join("graphs/node-scope.yaml"))
        .expect("the node-scope graph ships");

    let effective = |controls: NodeControls| -> GraphConfig {
        let overrides: Vec<_> = controls
            .overrides()
            .expect("a declared budget is appliable")
            .iter()
            .map(|set| oneagentgraph::run::parse_set(set).expect("the sibling parses the override"))
            .collect();
        let mut document: Value =
            onepipeline_testfakes::yaml::from_str(&text).expect("the graph parses");
        oneagentgraph::run::apply_overrides(&mut document, &overrides)
            .expect("the sibling applies the override");
        serde_json::from_value(document)
            .expect("the overridden graph is still a valid graph config")
    };

    let turns_of = |graph: &GraphConfig| match graph.members.get("worker") {
        Some(Member::Onejudge(worker)) => worker.max_turns,
        other => panic!("the node-scope worker is a two-party member: {other:?}"),
    };

    assert_eq!(
        turns_of(&effective(NodeControls::default())),
        None,
        "the shipped graph must state no budget, or this proves nothing"
    );
    assert_eq!(
        turns_of(&effective(NodeControls {
            max_turns: NonZeroU32::new(45),
            ..NodeControls::default()
        })),
        Some(45),
        "the node's turn budget did not reach the member that runs its work"
    );

    // And the node's skills, by the same route: one override carrying the whole
    // list, which the shipped graph has to declare a schema that admits.
    assert!(
        CONTRACT.contains("`skills` is the worker member's own `required_skills`"),
        "the contract no longer says where a node's skills land"
    );
    let skills_of = |graph: &GraphConfig| match graph.members.get("worker") {
        Some(Member::Onejudge(worker)) => worker.required_skills.clone(),
        other => panic!("the node-scope worker is a two-party member: {other:?}"),
    };
    assert_eq!(
        skills_of(&effective(NodeControls::default())),
        Vec::<String>::new(),
        "the shipped graph must require no skill, or this proves nothing"
    );
    let skilled = effective(NodeControls {
        skills: vec!["run-e2e".into(), "migrate".into()],
        ..NodeControls::default()
    });
    assert_eq!(
        skills_of(&skilled),
        ["run-e2e", "migrate"],
        "the node's skills did not reach the member that runs its work, in its order"
    );
    oneagentgraph::config::validate(&skilled)
        .expect("the shipped graph declares a schema whose worker may require skills");
}

#[test]
fn resume_carries_what_the_contract_says_a_preserved_branch_needs() {
    let prose = CONTRACT.split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(
        prose.contains("`{branch, checkpoint?, completed_steps?}`"),
        "the contract no longer states the `resume` shape"
    );
    assert!(
        prose.contains("`completed_steps` names the steps that branch already carries"),
        "the contract no longer says what `completed_steps` means"
    );
    assert!(
        prose.contains("`checkpoint` must be a commit reachable on the remote"),
        "the contract no longer says what a checkpoint is"
    );

    // The shape the contract states is the shape the schema reads, including a
    // continuation that names no steps at all.
    let full: Resume = serde_json::from_value(json!({
        "branch": "feat/thing",
        "checkpoint": "abc1234",
        "completed_steps": ["implement", "review"]
    }))
    .expect("the stated shape parses");
    assert_eq!(full.completed_steps, ["implement", "review"]);

    let minimal: Resume =
        serde_json::from_value(json!({"branch": "feat/thing"})).expect("branch alone is a resume");
    assert!(
        minimal.completed_steps.is_empty(),
        "an absent list re-runs the whole workstream"
    );
    // And an empty list is omitted again, so an old consumer sees no new field.
    assert_eq!(
        serde_json::to_value(&minimal).expect("serializes"),
        json!({"branch": "feat/thing"})
    );
}

#[test]
fn a_plan_round_trips_without_losing_a_field() {
    let plan: Plan = serde_json::from_value(every_node_shape()).expect("parses");
    let again: Plan = serde_json::from_value(serde_json::to_value(&plan).expect("serializes"))
        .expect("re-parses");
    assert_eq!(again, plan);
}

#[test]
fn a_mistyped_node_key_is_refused_at_the_boundary() {
    let err = serde_json::from_value::<Plan>(json!({
        "schema_version": PLAN_SCHEMA_VERSION,
        "tasks": [{"id": "x", "persna": "engineer"}]
    }))
    .expect_err("a mistyped key is rejected, not silently dropped");
    assert!(
        err.to_string().contains("persna"),
        "the error names it: {err}"
    );
}

#[test]
fn a_node_and_a_step_default_to_the_shapes_the_contract_states() {
    let node = Node {
        id: "x".into(),
        ..Node::default()
    };
    assert_eq!(node.kind, NodeKind::Agent);
    assert!(!node.expects_no_diff);
    assert!(!node.parked);
    assert!(node.deps.is_empty());

    let step = Step {
        id: "s".into(),
        ..Step::default()
    };
    assert_eq!(step.kind, NodeKind::Agent);
    assert!(!step.expects_no_diff);

    // An unset optional is omitted, so an old consumer never sees a null it did
    // not have before.
    let rendered = serde_json::to_value(&node).expect("serializes");
    assert_eq!(
        rendered,
        json!({"id": "x"}),
        "the default kind is omitted, so an old consumer sees no field it did not have"
    );
}

/// The shipped example store holds one project per example plan, and each
/// declares the version this crate writes.
///
/// The documents themselves rather than the graph they read as: what they read
/// as is `tests/e2e/shipped.rs`'s, which drives them through the real
/// `onetaskgraph` store the binary links and executes one. What is held here is that the store
/// the contract names is on disk, in the shape the mapping needs — a project per
/// plan, a task per node, and the reserved key that carries the schema version.
#[test]
fn the_shipped_example_store_holds_a_project_per_example_plan() {
    let store = repo_root().join("examples").join("plan-store");
    assert!(
        store.join("onetaskgraph.yaml").is_file(),
        "the example store configures no source, so nothing can read it"
    );
    for name in ["single-node", "tracked-release"] {
        let project = store.join("projects").join(format!("{name}.md"));
        let text = std::fs::read_to_string(&project)
            .unwrap_or_else(|e| panic!("the {name} project ships: {e}"));
        assert!(
            text.contains(&format!(
                "\"onepipeline.schema_version\": {PLAN_SCHEMA_VERSION}"
            )),
            "the {name} project does not declare the schema version this crate writes:\n{text}"
        );
        let tasks = store.join("tasks").join(name);
        assert!(
            std::fs::read_dir(&tasks)
                .unwrap_or_else(|e| panic!("the {name} project has tasks: {e}"))
                .count()
                > 0,
            "the {name} project holds no task, so its plan has no node"
        );
    }
}

/// The `op` a [`Edit`] serializes as.
///
/// The match has no wildcard, so a tenth variant stops this suite compiling
/// until the contract, [`OPS`], and the round-trip below all name it. That is
/// the half of "exactly the ops this crate accepts" a hand-written list cannot
/// prove.
fn op_of(command: &Edit) -> &'static str {
    match command {
        Edit::SetNodeSets { .. } => "set-node-sets",
        Edit::SetRunNodeSets { .. } => "set-run-node-sets",
        Edit::Add { .. } => "add",
        Edit::Drop { .. } => "drop",
        Edit::Reparent { .. } => "reparent",
        Edit::Retry { .. } => "retry",
        Edit::Cancel { .. } => "cancel",
        Edit::Settle { .. } => "settle",
        Edit::Requeue { .. } => "requeue",
        Edit::Attest { .. } => "attest",
        Edit::Complete { .. } => "complete",
        Edit::Amend { .. } => "amend",
        Edit::Note { .. } => "note",
        Edit::WithdrawNote { .. } => "withdraw-note",
        Edit::Finding { .. } => "finding",
        Edit::Rework { .. } => "rework",
        Edit::Retitle { .. } => "retitle",
        Edit::Review { .. } => "review",
        Edit::Readjust { .. } => "readjust",
        Edit::Decline { .. } => "decline",
        Edit::MigrateHook { .. } => "migrate-hook",
    }
}

/// The ops the contract lists, in the order it lists them.
const OPS: &[&str] = &[
    "add", "drop", "reparent", "retry", "cancel", "requeue", "attest", "complete", "context",
];

/// The ops the contract lists that this build **no longer accepts**, per
/// divergence entry 60.
///
/// The only *subtraction* from the contract's own list, and it is a subtraction
/// rather than a divergence beyond it: `context` was collapsed into `note`, so an
/// envelope naming it is refused at the wire. Held here so that every place [`OPS`]
/// is used says which of the two it means, and so that a second removal cannot
/// arrive without a line in the record.
const REMOVED_OPS: &[&str] = &["context"];

/// The contract's op list, less what entry 60 removed: exactly what this build
/// accepts of it.
fn contract_ops_this_build_accepts() -> Vec<&'static str> {
    OPS.iter()
        .copied()
        .filter(|op| !REMOVED_OPS.contains(op))
        .collect()
}

/// The contract's op list, less the one entry 60 removed, is exactly what this
/// crate accepts of it.
///
/// The contract is committed as approved and still names `context`, so the
/// subtraction lives in the divergence record and is asserted from there rather
/// than by editing the document to match the code.
#[test]
fn the_contract_lists_exactly_the_ops_this_crate_accepts() {
    let listed = "`add | drop | reparent | retry | cancel | requeue | attest | complete | context`";
    assert!(
        CONTRACT.contains(listed),
        "the contract's op list moved; update OPS with it"
    );
    assert_eq!(OPS.len(), 9);

    let removed: Vec<String> = serde_json::from_value(divergence_block("60.")["removed"].clone())
        .expect("entry 60 names what it removes");
    assert_eq!(
        removed,
        REMOVED_OPS
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>(),
        "the record and this suite disagree about which of the contract's ops are gone"
    );
    for op in REMOVED_OPS {
        let err = serde_json::from_value::<Edit>(json!({"op": op, "id": "x", "note": "hello"}))
            .expect_err("an op the contract lists and this build removed is refused");
        assert!(
            err.to_string().contains(op),
            "the refusal does not name `{op}`: {err}"
        );
    }

    assert_eq!(
        op_of(&Edit::Cancel {
            id: "x".into(),
            reason: None
        }),
        "cancel",
        "the exhaustive match above is what proves the variant set, and it runs"
    );
}

/// One divergence entry's fenced JSON block, by the number it opens with.
fn divergence_block(number: &str) -> Value {
    let record = std::fs::read_to_string(repo_root().join("docs/contract-divergences.md"))
        .expect("the divergence record reads");
    let entry = record
        .split("\n## ")
        .find(|entry| entry.starts_with(number))
        .unwrap_or_else(|| panic!("the divergence record still carries entry {number}"));
    let block = entry
        .split("```json")
        .nth(1)
        .and_then(|rest| rest.split("```").next())
        .unwrap_or_else(|| panic!("entry {number} carries the json block this test drives"));
    serde_json::from_str(block).unwrap_or_else(|e| panic!("entry {number}'s block is JSON: {e}"))
}

/// The `writeback` example entry 168 writes is a launch config this build loads as the entry
/// says: at the schema version that added the block, a source's own `author_draft` winning for a
/// plan homed in that source, and every other source reading the launch-wide setting — loaded
/// through `LaunchConfig::load`, the boundary an operator's file is read at.
#[test]
fn the_review_stop_setting_is_what_the_divergence_record_names() {
    use onepipeline::filter::AuthorDraft;
    let record = std::fs::read_to_string(repo_root().join("docs/contract-divergences.md"))
        .expect("the divergence record reads");
    let entry = record
        .split("\n## ")
        .find(|entry| entry.starts_with("168."))
        .expect("the divergence record still carries entry 168");
    let example = entry
        .split("```yaml")
        .map(|rest| rest.split("```").next().unwrap_or_default())
        .find(|block| block.contains("writeback:"))
        .expect("entry 168 carries the writeback example this test loads");
    let dir = std::env::temp_dir().join(format!(
        "onepipeline-contract-review-stop-{}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).expect("a scratch directory");
    let path = dir.join("launch.yaml");
    std::fs::write(&path, example).expect("the example is written");
    let loaded = LaunchConfig::load(&path);
    std::fs::remove_dir_all(&dir).expect("the scratch directory is removed");
    let config = loaded.expect("entry 168's example loads");
    // The version that added the block, which every later version still reads.
    assert_eq!(config.schema_version, 16);
    assert_eq!(
        config.writeback.author_draft_for("<source>"),
        AuthorDraft::InProgress
    );
    assert_eq!(
        config.writeback.author_draft_for("another-source"),
        AuthorDraft::InReview
    );
}

/// The launch config entry 171 writes is one this build loads at its current schema version,
/// carrying the threshold a redone draft's continued conversation is compacted above — loaded
/// through `LaunchConfig::load`, the boundary an operator's file is read at — and a threshold
/// that is not a positive whole number is refused naming the key.
#[test]
fn the_compaction_threshold_is_what_the_divergence_record_names() {
    let record = std::fs::read_to_string(repo_root().join("docs/contract-divergences.md"))
        .expect("the divergence record reads");
    let entry = record
        .split("\n## ")
        .find(|entry| entry.starts_with("171."))
        .expect("the divergence record carries entry 171");
    let example = entry
        .split("```yaml")
        .skip(1)
        .map(|rest| rest.split("```").next().unwrap_or_default())
        .find(|block| block.contains("resume_compact_above_tokens"))
        .expect("entry 171 carries the launch config example this test loads");
    let dir = std::env::temp_dir().join(format!(
        "onepipeline-contract-compaction-{}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).expect("a scratch directory");
    let path = dir.join("launch.yaml");
    std::fs::write(&path, example).expect("the example is written");
    let loaded = LaunchConfig::load(&path);
    std::fs::write(
        &path,
        format!("schema_version: {LAUNCH_CONFIG_SCHEMA_VERSION}\nresume_compact_above_tokens: 0\n"),
    )
    .expect("the refused example is written");
    let refused = LaunchConfig::load(&path);
    std::fs::remove_dir_all(&dir).expect("the scratch directory is removed");
    let config = loaded.expect("entry 171's example loads");
    assert_eq!(config.schema_version, LAUNCH_CONFIG_SCHEMA_VERSION);
    assert_eq!(
        config
            .resume_compact_above_tokens
            .map(std::num::NonZeroU64::get),
        Some(120_000)
    );
    let refused = refused
        .expect_err("a zero threshold is refused")
        .to_string();
    assert!(refused.contains("resume_compact_above_tokens"), "{refused}");
}

/// The stacked settlement entry 115 proposes is what this build registers for
/// `node-settled`: the record its block writes — `base`, `head`, and a `stack` of
/// parents with a stack base — is admitted by the published document, a stack parent
/// missing its head or a stack whose parents are not a list is refused at its own
/// pointer, and a settlement carrying none of the three keys still reads.
#[test]
fn the_stacked_settlement_is_what_the_divergence_record_names() {
    use onepipeline::event::PipelineKind;
    use onepipeline::payload::{registry, schema_of};
    let block = divergence_block("115.");
    let id = schema_of(PipelineKind::NodeSettled);
    let registry = registry();
    let settlement = block["settlement"].clone();
    registry
        .check(&id, &settlement)
        .unwrap_or_else(|why| panic!("entry 115's settlement is refused: {why}"));
    assert_eq!(
        settlement["base"], settlement["stack"]["stack_base"],
        "the entry's node is placed on its stack base"
    );
    let mut headless = settlement.clone();
    headless["stack"]["parents"][0]
        .as_object_mut()
        .expect("a parent")
        .remove("head");
    assert!(
        registry.check(&id, &headless).is_err(),
        "a stack parent with no head was admitted"
    );
    let mut flat = settlement.clone();
    flat["stack"]["parents"] = Value::String("me/a".into());
    assert!(
        registry.check(&id, &flat).is_err(),
        "a stack with no parent list was admitted"
    );
    let mut parentless = settlement.clone();
    parentless["stack"]["parents"] = serde_json::json!([]);
    assert!(
        registry.check(&id, &parentless).is_err(),
        "a stack with no parents was admitted"
    );
    let mut earlier = settlement.as_object().expect("a settlement").clone();
    for key in ["base", "head", "stack"] {
        earlier.remove(key);
    }
    registry
        .check(&id, &Value::Object(earlier))
        .expect("a settlement written before the three keys still reads");
    assert_eq!(
        block["block_markers"],
        serde_json::json!(["<!-- onepipeline:stack -->", "<!-- /onepipeline:stack -->"])
    );
}

/// The record entry 132 proposes is the one this build declares for `landing-closures`:
/// both of its examples — a projected landing and a failed one outside a run — are admitted by
/// the published document, a record missing a member every writer writes with a value, or
/// naming an outcome or class nobody declared, is refused, and the kind is the vocabulary's
/// own. `node`, `class` and `reason` may be `null`, which the vocabulary's documents leave
/// optional as they do every such key.
#[test]
fn the_landing_closures_record_is_what_the_divergence_record_names() {
    use onepipeline::event::PipelineKind;
    use onepipeline::payload::{registry, schema_of};
    let block = divergence_block("132.");
    assert_eq!(block["kind"], PipelineKind::LandingClosures.as_str());
    let id = schema_of(PipelineKind::LandingClosures);
    let registry = registry();
    for example in ["record", "failed"] {
        registry
            .check(&id, &block[example])
            .unwrap_or_else(|why| panic!("entry 132's {example} is refused: {why}"));
    }
    for member in ["commit", "closes", "outcome", "items", "unsupported"] {
        let mut short = block["record"].clone();
        short.as_object_mut().expect("a record").remove(member);
        assert!(
            registry.check(&id, &short).is_err(),
            "a landing-closures record without {member} was admitted"
        );
    }
    for (member, word) in [("outcome", "landed"), ("class", "slow")] {
        let mut unknown = block["failed"].clone();
        unknown[member] = Value::String(word.into());
        assert!(
            registry.check(&id, &unknown).is_err(),
            "a landing-closures record whose {member} is {word:?} was admitted"
        );
    }
}

/// The record entry 134 proposes is the one this build declares for `home-status`: both of its
/// examples — a home written and a home the store refused — are admitted by the published
/// document, a record missing a member every writer writes with a value, or naming an outcome
/// or class nobody declared, is refused, and the kind is the vocabulary's own.
#[test]
fn the_home_status_record_is_what_the_divergence_record_names() {
    use onepipeline::event::PipelineKind;
    use onepipeline::payload::{registry, schema_of};
    let block = divergence_block("134.");
    assert_eq!(block["kind"], PipelineKind::HomeStatus.as_str());
    let id = schema_of(PipelineKind::HomeStatus);
    let registry = registry();
    for example in ["record", "failed"] {
        registry
            .check(&id, &block[example])
            .unwrap_or_else(|why| panic!("entry 134's {example} is refused: {why}"));
    }
    for member in ["project", "outcome"] {
        let mut short = block["record"].clone();
        short.as_object_mut().expect("a record").remove(member);
        assert!(
            registry.check(&id, &short).is_err(),
            "a home-status record without {member} was admitted"
        );
    }
    for (member, word) in [("outcome", "projected"), ("class", "slow")] {
        let mut unknown = block["failed"].clone();
        unknown[member] = Value::String(word.into());
        assert!(
            registry.check(&id, &unknown).is_err(),
            "a home-status record whose {member} is {word:?} was admitted"
        );
    }
    let mut unknown = block["record"].clone();
    unknown["status"]["category"] = Value::String("finished".into());
    assert!(
        registry.check(&id, &unknown).is_err(),
        "a home-status record whose status is in no category was admitted"
    );
}

/// The rework surface entry 121 proposes is this build's own: its two ops
/// round-trip through the public command type and are granted to the planner
/// alone, its four kinds are kinds this build emits whose records the registered
/// documents admit — and refuse with an unknown word in a closed field — and its
/// surface kind is the one this build raises.
#[test]
fn the_rework_surface_is_what_the_divergence_record_names() {
    use onepipeline::payload::{registry, schema_of};
    let block = divergence_block("121.");

    let fixtures: Vec<Value> =
        serde_json::from_value(block["ops"].clone()).expect("entry 121 names its ops");
    let monitor_may: BTreeSet<String> = serde_json::from_value(block["monitor_may_issue"].clone())
        .expect("entry 121 says which of them the monitor may issue");
    assert!(monitor_may.is_empty(), "{block}");
    let named: Vec<&str> = fixtures
        .iter()
        .map(|fixture| fixture["op"].as_str().expect("the fixture names its op"))
        .collect();
    assert_eq!(named, ["rework", "retitle"]);
    for fixture in &fixtures {
        let op = fixture["op"].as_str().expect("the fixture names its op");
        assert!(!OPS.contains(&op), "`{op}` is on the contract's own list");
        let edit: Edit = serde_json::from_value(fixture.clone())
            .unwrap_or_else(|e| panic!("`{op}` deserializes: {e}"));
        assert_eq!(op_of(&edit), op, "`{op}` deserialized into another variant");
        assert_eq!(onepipeline::channel::op_of(&edit), op);
        assert_eq!(
            &serde_json::to_value(&edit).expect("serializes"),
            fixture,
            "`{op}` round-trips unchanged"
        );
        allows(Author::planner(), &edit)
            .unwrap_or_else(|e| panic!("the planner was refused `{op}`: {e}"));
        let refused = allows(Author::from("monitor"), &edit)
            .expect_err("an author other than the planner is granted it");
        assert!(refused.to_string().contains(op), "{refused}");
    }
    // The compiled-in allowlist declares no author but the planner, so no default
    // grant names another.
    let allowlist = onepipeline::channel::layout::allowlist();
    assert_eq!(
        allowlist
            .authors()
            .iter()
            .map(|author| author.as_str().to_owned())
            .collect::<Vec<_>>(),
        ["planner"]
    );
    // A command missing what the op requires is refused at the wire.
    for missing in ["reason", "instruction"] {
        let mut partial = fixtures[0].clone();
        partial.as_object_mut().expect("an object").remove(missing);
        assert!(
            serde_json::from_value::<Edit>(partial).is_err(),
            "a rework with no `{missing}` was read"
        );
    }

    let kinds: Vec<String> =
        serde_json::from_value(block["event_kinds"].clone()).expect("entry 121 names its kinds");
    let registry = registry();
    for kind in &kinds {
        let emitted = PipelineKind::from_wire(&EventKind(kind.clone()))
            .unwrap_or_else(|| panic!("{kind} is not a kind this build emits"));
        assert!(PIPELINE_KINDS.contains(&emitted));
        let record = block["records"][kind.as_str()].clone();
        registry
            .check(&schema_of(emitted), &record)
            .unwrap_or_else(|why| panic!("entry 121's {kind} is refused: {why}"));
    }
    let retitled = schema_of(PipelineKind::ChangeRetitled);
    let mut record = block["records"]["change-retitled"].clone();
    for by in block["retitled_by"]
        .as_array()
        .expect("entry 121 names who retitles")
    {
        record["by"] = by.clone();
        registry
            .check(&retitled, &record)
            .expect("a retitler the entry names");
    }
    record["by"] = json!("someone");
    assert!(registry.check(&retitled, &record).is_err());
    let started = schema_of(PipelineKind::NodeRestackStarted);
    let mut record = block["records"]["node-restack-started"].clone();
    for cause in block["restack_causes"]
        .as_array()
        .expect("entry 121 names the causes")
    {
        record["cause"] = cause.clone();
        registry
            .check(&started, &record)
            .expect("a cause the entry names");
    }
    record["cause"] = json!("whim");
    assert!(registry.check(&started, &record).is_err());
    record["cause"] = json!("rework");
    record["onto"] = json!([]);
    assert!(
        registry.check(&started, &record).is_err(),
        "a restack onto nothing was admitted"
    );

    assert_eq!(block["surface_kind"], SurfaceKind::TITLE_UNVERIFIED);
    assert_eq!(block["rework_metadata_key"], "onepipeline.rework");
}

/// Entry 119's continuation is this build's own: its two kinds are spelled by
/// `PipelineKind`, the settlement it journals with `continued` and the claim both kinds
/// carry are admitted by the registered documents — and a claim missing a key it always
/// carries is refused — its two flags are `start`'s, and `ProjectDriven` refuses with the
/// prefix it names, at exit 2.
#[test]
fn the_continuation_is_what_the_divergence_record_names() {
    use onepipeline::event::PipelineKind;
    use onepipeline::payload::{registry, schema_of};
    let block = divergence_block("119.");
    let kinds: Vec<String> =
        serde_json::from_value(block["event_kinds"].clone()).expect("entry 119 names its kinds");
    assert_eq!(
        kinds,
        [
            PipelineKind::DriverTakenOver,
            PipelineKind::DriverSuperseded
        ]
        .map(|kind| kind.as_str().to_owned())
    );
    let registry = registry();
    registry
        .check(&schema_of(PipelineKind::NodeSettled), &block["settlement"])
        .unwrap_or_else(|why| panic!("entry 119's settlement is refused: {why}"));
    let mut unsourced = block["settlement"].clone();
    unsourced["continued"]
        .as_object_mut()
        .expect("a continuation")
        .remove("source");
    assert!(
        registry
            .check(&schema_of(PipelineKind::NodeSettled), &unsourced)
            .is_err(),
        "a continuation naming no source was admitted"
    );
    let claim = block["driver"].clone();
    for (kind, key) in [
        (PipelineKind::DriverTakenOver, "previous"),
        (PipelineKind::DriverSuperseded, "by"),
    ] {
        let id = schema_of(kind);
        registry
            .check(&id, &serde_json::json!({ key: claim }))
            .unwrap_or_else(|why| panic!("entry 119's claim is refused as {kind}: {why}"));
        let mut pidless = claim.clone();
        pidless.as_object_mut().expect("a claim").remove("pid");
        assert!(
            registry
                .check(&id, &serde_json::json!({ key: pidless }))
                .is_err(),
            "a {kind} claim with no pid was admitted"
        );
    }
    let start = Cli::command();
    let start = start
        .find_subcommand("start")
        .expect("`start` is a verb of the binary");
    let flags: BTreeSet<String> = start
        .get_arguments()
        .filter_map(|argument| argument.get_long())
        .map(|flag| format!("--{flag}"))
        .collect();
    for flag in block["start_flags"]
        .as_array()
        .expect("entry 119 names its flags")
    {
        let flag = flag.as_str().expect("a flag");
        assert!(flags.contains(flag), "`start` takes no {flag}");
    }
    let refused = onepipeline::error::Error::ProjectDriven {
        run: claim["run"].as_str().expect("a run").to_owned(),
        host: claim["host"].as_str().expect("a host").to_owned(),
        claimed_at: claim["claimed_at"].as_str().expect("a time").to_owned(),
        command: "onepipeline start drafts:plan --take-over".to_owned(),
    };
    assert_eq!(refused.exit_code(), EXIT_REFUSED);
    assert!(
        refused
            .to_string()
            .starts_with(block["refusal_prefix"].as_str().expect("a prefix")),
        "{refused}"
    );
    assert_eq!(block["idle_claim_check_seconds"], serde_json::json!(600));
}

/// The release-adoption surface this build carries **beyond** the contract is
/// exactly what the divergence record proposes.
///
/// The contract is committed as approved and names none of it, so entry 40 is the
/// only place it is written down — and a divergence nothing gates quietly stops
/// being true. The entry's own block is the source: what parses here is what a
/// planner would write in a plan.
#[test]
fn the_release_adoption_surface_is_what_the_divergence_record_names() {
    let block = divergence_block("40.");

    // The node shape, exactly as the entry writes it.
    let written = block["node"].clone();
    let node: Node = serde_json::from_value(written.clone()).expect("entry 40's node parses");
    assert_eq!(
        serde_json::to_value(&node).expect("serializes"),
        written,
        "entry 40's node does not round-trip as written"
    );
    assert_eq!(
        node.adoption,
        Some(Adoption::Published),
        "`adoption` is the node rung of the chain"
    );
    assert_eq!(
        node.consumes
            .get("engine")
            .map(std::string::ToString::to_string),
        Some("crate".to_string()),
        "`consumes` is keyed by dependency node id"
    );
    // At schema 3, and optional: a plan naming neither field is the plan it
    // always was, and round-trips without either appearing.
    let plain = json!({"id": "solo", "persona": "engineer", "task": "## What\nx\n\n## Acceptance criteria\n- x holds"});
    let bare: Node = serde_json::from_value(plain.clone()).expect("a node naming neither parses");
    assert_eq!(bare.adoption, None);
    assert!(bare.consumes.is_empty());
    assert_eq!(
        serde_json::to_value(&bare).expect("serializes"),
        plain,
        "a node naming neither field gained one on the way out"
    );
    // The event kinds, held against the enum itself and against the contract.
    let kinds: Vec<String> =
        serde_json::from_value(block["event_kinds"].clone()).expect("entry 40 names its kinds");
    assert!(!kinds.is_empty());
    for kind in &kinds {
        assert!(
            PipelineKind::from_wire(&EventKind(kind.clone())).is_some(),
            "`{kind}` is not a kind this crate emits"
        );
    }

    // The heading, which is a published constant so a reader finds the block by
    // name rather than by matching prose.
    assert_eq!(
        block["heading"].as_str(),
        Some(CROSS_REPO_REFERENCES_HEADING),
        "entry 40 names a different heading than this crate publishes"
    );
    assert_ne!(CROSS_REPO_REFERENCES_HEADING, PLANNER_CONTEXT_HEADING);

    // The wait surface and the rule that withholds a stale one: the kind is one
    // the entry's own kinds carry, what fixes its epoch is a field every surface
    // carries, and each record named as ending a hold is a kind this crate
    // emits. The rule itself is driven through the binary by the adoption
    // journey the entry names; what is held here is that the entry's words and
    // the types cannot drift apart.
    let wait = &block["wait_surface"];
    assert_eq!(wait["kind"].as_str(), Some("release-wait"));
    assert!(kinds.contains(&"release-wait".to_string()));
    assert_eq!(wait["epoch"].as_str(), Some("queued_at"));
    let queued = serde_json::to_value(Surface {
        domain: None,
        id: 1,
        kind: "release-wait".into(),
        message: "held".into(),
        source: "proposal".into(),
        blocking: false,
        queued_at: 7,
        abandoned: false,
        asker: None,
        workstream: Some("consumer".into()),
        correlation: None,
        declined_ruling: None,
    })
    .expect("a surface serializes");
    assert_eq!(
        queued["queued_at"],
        json!(7),
        "the field the entry says fixes a wait's epoch is not one a surface carries"
    );
    // Which kinds they are is reconciled against the set `wait_outlived` reads
    // by `src/release.rs`'s own test of this block, since that set is private.
    let ending: Vec<String> = serde_json::from_value(wait["withheld_after"].clone())
        .expect("entry 40 names the records that end a hold");
    assert!(
        !ending.is_empty(),
        "entry 40 names no record that ends a hold"
    );
    for kind in &ending {
        assert!(
            PipelineKind::from_wire(&EventKind(kind.clone())).is_some(),
            "`{kind}` is not a kind this crate emits"
        );
    }
    let record = std::fs::read_to_string(repo_root().join("docs/contract-divergences.md"))
        .expect("the divergence record ships");
    let prose = record.split_whitespace().collect::<Vec<_>>().join(" ");
    for said in [
        "fixed by the instant it was queued",
        "at or after that instant",
        "is **withheld**, never handed out",
        "recorded neither as `planner-surfaced`",
    ] {
        assert!(
            prose.contains(said),
            "entry 40 no longer states the rule that withholds a stale wait: {said:?}"
        );
    }
}

/// The placement overrides, the hold, the surface and the requeue this build
/// carries are exactly what entry 82 records and the amended contract names.
///
/// The node half is driven through the public type: the entry's node parses,
/// round-trips as written, carries the sibling's own `Bound`, and a node naming
/// neither field is the node it always was. The kind is held against the enum.
/// The hold entry's shape is private vocabulary and is held by `pool::tests`
/// against the same block.
#[test]
fn the_workspace_placement_surface_is_what_the_divergence_record_names() {
    let block = divergence_block("82.");

    let written = block["node"].clone();
    let node: Node = serde_json::from_value(written.clone()).expect("entry 82's node parses");
    assert_eq!(
        serde_json::to_value(&node).expect("serializes"),
        written,
        "entry 82's node does not round-trip as written"
    );
    assert_eq!(node.pool, Some(1));
    assert_eq!(node.overflow, Some(onevcs::Bound::Bounded(0)));
    // The word, as the sibling spells it, both ways.
    let unlimited: Node = serde_json::from_value(json!({
        "id": "n", "persona": "engineer", "task": "## What\nx\n\n## Acceptance criteria\n- x holds", "overflow": "unlimited"
    }))
    .expect("the sibling's word parses");
    assert_eq!(unlimited.overflow, Some(onevcs::Bound::Unlimited));
    assert_eq!(
        serde_json::to_value(&unlimited).expect("serializes")["overflow"],
        json!("unlimited")
    );
    // At schema 3, and optional: a plan naming neither field round-trips
    // without either appearing.
    let plain = json!({"id": "solo", "persona": "engineer", "task": "## What\nx\n\n## Acceptance criteria\n- x holds"});
    let bare: Node = serde_json::from_value(plain.clone()).expect("a node naming neither parses");
    assert_eq!(bare.pool, None);
    assert_eq!(bare.overflow, None);
    assert_eq!(
        serde_json::to_value(&bare).expect("serializes"),
        plain,
        "a node naming neither field gained one on the way out"
    );
    assert_eq!(
        block["refused_below_schema"].as_u64(),
        Some(u64::from(PLAN_SCHEMA_VERSION))
    );

    // The requeue is a kind this crate emits and the contract lists, and the
    // contract names the fields a pinned re-dispatch's carries beside the two
    // every requeue does — on any attempt, settling nothing.
    let kind = block["requeue"]["kind"].as_str().expect("a kind");
    assert_eq!(
        PipelineKind::from_wire(&EventKind(kind.to_owned())),
        Some(PipelineKind::NodeRequeued)
    );
    assert_eq!(block["requeue"]["fields"], json!(["reason", "detail"]));
    assert_eq!(
        block["requeue"]["pinned_fields"],
        json!(["branch", "attempt"])
    );
    for names in [
        "`pool: u32` and `overflow: N|unlimited`",
        "**held under `workspace`**",
        "`workspace-wait` surface",
        "`reason: workspace-exhausted`",
        "neither settled nor `awaiting-planner`",
        "on **any attempt of any node** — no pool-exhausted refusal writes a settlement or \
         spends a boundary attempt",
        "**keeps that pin through the queue**: its `node-requeued` also carries the `branch`",
        "A `retry` is never what continues a node the host was merely too busy for",
    ] {
        assert!(
            CONTRACT.contains(names),
            "the contract no longer states {names}"
        );
    }
}

/// The pool-maintenance schedule this build takes is exactly what entry 83 records
/// and the amended contract names.
///
/// The block is the source: the flag is asked of the parser, the key of the launch
/// config at the version the block states and at none before it, the schedule of
/// the public type — parsed through the sibling's own span and match, and
/// round-tripping as written — the kind of the enum, and every environment name of
/// the contract's own tokens. `tests/e2e/maintenance.rs` drives the schedule through
/// the real binary and the real sibling.
#[test]
fn the_pool_maintenance_schedule_is_what_the_divergence_record_names() {
    use onepipeline::maintenance::{
        MaintenanceConfig, DEFAULT_PACE_SECONDS, FLAG, KEY, PACE_ENV, SCHEDULE_VERSION,
    };
    let block = divergence_block("83.");
    assert_eq!(block["flag"].as_str(), Some(FLAG));
    assert_eq!(block["config_key"].as_str(), Some(KEY));
    assert!(
        CONTRACT.contains("[--maintenance-config FILE]"),
        "the driver invocation no longer names the maintenance flag"
    );

    // The flag, and `adopt` not taking it.
    let Command::Start(started) = Cli::try_parse_from([
        "onepipeline",
        "start",
        "plans:demo",
        FLAG,
        "./maintenance.yml",
    ])
    .expect("the flag the block names is one `start` takes")
    .command
    else {
        panic!("that is not a start")
    };
    assert_eq!(
        started.maintenance_config.as_deref(),
        Some("./maintenance.yml")
    );
    let Command::Start(unset) = Cli::try_parse_from(["onepipeline", "start", "plans:demo"])
        .expect("it parses")
        .command
    else {
        panic!("that is not a start")
    };
    assert_eq!(unset.maintenance_config, None);
    let refused = Cli::try_parse_from(["onepipeline", "adopt", "demo", FLAG, "x"])
        .expect_err("adopt takes no maintenance flag");
    assert!(refused.to_string().contains(FLAG), "{refused}");

    // The key, at the version the block states and refused by name before it.
    let at = u32::try_from(
        block["config_schema_version"]
            .as_u64()
            .expect("the block states the version the key arrived at"),
    )
    .expect("a version fits");
    assert_eq!(at, 9, "maintenance_config retains its arrival version");
    assert!(LAUNCH_CONFIG_SCHEMA_VERSIONS_READ.contains(&at));
    let named: LaunchConfig = serde_json::from_value(json!({
        "schema_version": at,
        KEY: "./maintenance.yml",
    }))
    .expect("a config naming the schedule parses");
    assert_eq!(
        named.maintenance_config.as_deref(),
        Some("./maintenance.yml")
    );
    let example = fenced_block_naming("yaml", "maintenance_config:");
    let example: LaunchConfig = onepipeline_testfakes::yaml::from_str(&example)
        .expect("the contract's launch example parses");
    assert_eq!(example.schema_version, at);
    assert_eq!(
        example.maintenance_config.as_deref(),
        Some("./maintenance.yml")
    );
    let dir = std::env::temp_dir().join(format!(
        "onepipeline-contract-maintenance-{}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).expect("a scratch directory");
    for version in LAUNCH_CONFIG_SCHEMA_VERSIONS_READ
        .into_iter()
        .filter(|version| *version < at)
    {
        let path = dir.join(format!("{version}.yaml"));
        std::fs::write(
            &path,
            format!("schema_version: {version}\n{KEY}: ./maintenance.yml\n"),
        )
        .expect("the config is written");
        let refused = LaunchConfig::load(&path)
            .expect_err("a version that never had the key refuses it")
            .to_string();
        assert!(
            refused.contains(&format!("`{KEY}`")) && refused.contains(&format!("schema {at} key")),
            "schema {version} did not refuse `{KEY}` by its name: {refused}"
        );
    }

    // The schedule, through the public type and the sibling's own grammar.
    let written = block["schedule"].clone();
    let schedule: MaintenanceConfig =
        serde_json::from_value(written.clone()).expect("entry 83's schedule parses");
    assert_eq!(schedule.version, SCHEDULE_VERSION);
    assert_eq!(
        block["schedule_version"].as_u64(),
        Some(u64::from(SCHEDULE_VERSION))
    );
    assert_eq!(schedule.default.every.to_string(), "7d");
    assert_eq!(schedule.rules.len(), 1);
    assert_eq!(schedule.rules[0].every.to_string(), "3d");
    assert_eq!(schedule.rules[0].r#match.name.as_deref(), Some("onevcs"));
    assert_eq!(
        serde_json::to_value(&schedule).expect("serializes"),
        written,
        "entry 83's schedule does not round-trip as written"
    );
    // The contract's own schedule block is the same document.
    let contract_schedule: MaintenanceConfig =
        onepipeline_testfakes::yaml::from_str(&fenced_block_naming("yaml", "every: 7d"))
            .expect("the contract's schedule example parses");
    assert_eq!(contract_schedule, schedule);
    // Loaded off disk, each refusal the block lists names its key.
    let schedule_path = dir.join("schedule.yml");
    for (document, names) in [
        (
            "version: 1\ndefault:\n  every: 7d\nat: \"03:00\"\n",
            "unknown field `at`",
        ),
        ("version: 2\ndefault:\n  every: 7d\n", "`version` is 2"),
        (
            "version: 1\ndefault:\n  every: 7d\nrules:\n  - match: {}\n    every: 1d\n",
            "`match` names no field",
        ),
        ("version: 1\ndefault:\n  every: 7x\n", "`every`"),
    ] {
        std::fs::write(&schedule_path, document).expect("the schedule is written");
        let refused = MaintenanceConfig::load(FLAG, &schedule_path)
            .expect_err("the document is refused")
            .to_string();
        assert!(
            refused.contains(names),
            "{document:?} was refused as: {refused}"
        );
    }
    assert_eq!(
        block["refused"].as_array().map(Vec::len),
        Some(4),
        "the block lists a different number of refusals than the test drives"
    );
    let _ = std::fs::remove_dir_all(&dir);

    // The kind, the pace and the load: the enum's, the constants', and the
    // contract's own tokens.
    let kinds: Vec<String> =
        serde_json::from_value(block["event_kinds"].clone()).expect("entry 83 names its kind");
    assert_eq!(kinds, ["pool-maintenance"]);
    assert_eq!(
        PipelineKind::from_wire(&EventKind(kinds[0].clone())),
        Some(PipelineKind::PoolMaintenance)
    );
    assert_eq!(block["pace_env"].as_str(), Some(PACE_ENV));
    assert_eq!(
        block["default_pace_seconds"].as_u64(),
        Some(DEFAULT_PACE_SECONDS)
    );
    assert_eq!(
        block["load_env"].as_str(),
        Some(onepipeline::executor::LOAD1_ENV)
    );
    let tokens = backticked();
    for token in [KEY, PACE_ENV, "pool-maintenance", "schema_version: 9"] {
        assert!(
            tokens.contains(token),
            "the contract no longer names `{token}`"
        );
    }
    assert!(
        tokens.contains(&format!("{FLAG} FILE")),
        "the contract no longer names `{FLAG} FILE`"
    );
    for names in [
        "the flag beats the config, and a blank value, flag or key, is this launch saying it has none",
        "`every` is the **only** key a rule or the default carries",
        "a slot is due when `last_maintained < now − every`, and the sibling decides it",
        "only when some slot ran, is `unavailable` or is `broken`, or some identity was `claimed` or failed",
        "nothing is written when every identity answered `no-maintain-command` or `no-slots`, or every slot it reported was `not-due` or `in-use`",
        "A launch naming no schedule runs no maintenance, spawns no thread, and behaves exactly as before",
    ] {
        assert!(CONTRACT.contains(names), "the contract no longer states {names}");
    }
}

/// C6b, as the amended contract states it, is what the public check answers.
///
/// The criteria-groups amendment's block, through the public reader and constants.
///
/// Every heading, label, rule, instruction and the `Check:` line are the ones
/// `onepipeline::plan` publishes, each spelled in the prose too; every example reads back
/// into the criteria or the rule the block names; and the base's entry schema admits exactly
/// the entry keys the block names for each verifier. `tests/e2e/criteria_groups.rs` drives
/// every load path, edit and the read verb the block names through the binary.
#[test]
fn criteria_groups_are_what_the_contract_names() {
    use onepipeline::plan::{
        check_line, read_criteria, CriteriaGroupRule, Verifier, JUDGE_VERIFIED_HEADING,
        JUDGE_VERIFIED_INSTRUCTION, JUDGE_VERIFIED_LABEL, MERGE_PATH_VERIFIED_HEADING,
        MERGE_PATH_VERIFIED_INSTRUCTION, MERGE_PATH_VERIFIED_LABEL, PRE_PUSH, RULE_GROUPS_IN_NOTE,
    };
    let block: Value = serde_json::from_str(&fenced_block_naming("json", "\"criteria_groups\": {"))
        .expect("the criteria-groups block is JSON");
    let block = &block["criteria_groups"];
    assert_eq!(
        block["variable"].as_str(),
        Some(onepipeline::templates::CRITERIA_VARIABLE)
    );
    for (key, constant) in [
        (&block["headings"]["judge"], JUDGE_VERIFIED_HEADING),
        (
            &block["headings"]["merge_path"],
            MERGE_PATH_VERIFIED_HEADING,
        ),
        (&block["amendment_labels"]["judge"], JUDGE_VERIFIED_LABEL),
        (
            &block["amendment_labels"]["merge_path"],
            MERGE_PATH_VERIFIED_LABEL,
        ),
        (&block["pre_push"], PRE_PUSH),
        (&block["note_rule"], RULE_GROUPS_IN_NOTE),
        (&block["instructions"]["judge"], JUDGE_VERIFIED_INSTRUCTION),
        (
            &block["instructions"]["merge_path"],
            MERGE_PATH_VERIFIED_INSTRUCTION,
        ),
    ] {
        assert_eq!(key.as_str(), Some(constant));
    }
    for spelled in [
        JUDGE_VERIFIED_HEADING,
        MERGE_PATH_VERIFIED_HEADING,
        JUDGE_VERIFIED_LABEL,
        MERGE_PATH_VERIFIED_LABEL,
        RULE_GROUPS_IN_NOTE,
        "JUDGE_VERIFIED_INSTRUCTION",
        "MERGE_PATH_VERIFIED_INSTRUCTION",
    ] {
        assert!(
            backticked().contains(spelled),
            "the contract's prose no longer spells `{spelled}`"
        );
    }
    assert_eq!(
        block["check_line"].as_str(),
        Some(check_line("<check>", "<merge_path>").as_str())
    );
    let rules = block["rules"].as_object().expect("the rules are a mapping");
    let every = [
        ("NoCheck", CriteriaGroupRule::NoCheck),
        ("Repeated", CriteriaGroupRule::Repeated),
    ];
    assert_eq!(rules.len(), every.len(), "{rules:?}");
    for (name, rule) in every {
        assert_eq!(rules[name].as_str(), Some(rule.as_str()), "{name}");
        assert_eq!(rule.to_string(), rule.as_str());
        assert!(
            backticked().contains(rule.as_str()),
            "the contract's prose no longer spells `{rule}`"
        );
    }
    for example in block["examples"]
        .as_array()
        .expect("the examples are a list")
    {
        let task = example["task"].as_str().expect("an example states a task");
        match example["rule"].as_str() {
            Some(name) => {
                let rule = every
                    .iter()
                    .find(|(named, _)| *named == name)
                    .unwrap_or_else(|| panic!("the block names a rule `{name}` the type lacks"))
                    .1;
                assert_eq!(read_criteria(task), Err(rule), "{task:?}");
            }
            None => {
                let read: Vec<Value> = read_criteria(task)
                    .unwrap_or_else(|rule| panic!("{task:?} reads: {rule}"))
                    .into_iter()
                    .map(|criterion| match criterion.verifier {
                        Verifier::Judge => {
                            json!({"criterion": criterion.criterion, "verifier": "judge"})
                        }
                        Verifier::MergePath { check, merge_path } => json!({
                            "criterion": criterion.criterion, "verifier": "merge-path",
                            "check": check.as_str(), "merge_path": merge_path.as_str()
                        }),
                    })
                    .collect();
                assert_eq!(json!(read), example["criteria"], "{task:?}");
            }
        }
    }
    // The refusals render as C6b's do, and the read verb parses as the block spells it.
    let c6b: Value = serde_json::from_str(&fenced_block_naming("json", "\"criteria_rule\": {"))
        .expect("the C6b block is JSON");
    assert_eq!(block["refusal"], c6b["criteria_rule"]["refusal"]);
    assert_eq!(block["step_refusal"], c6b["criteria_rule"]["step_refusal"]);
    let verb = block["read_verb"].as_str().expect("the read verb");
    assert!(
        backticked().contains(verb),
        "the prose no longer spells `{verb}`"
    );
    let whole: Vec<String> = verb
        .replace(['[', ']'], "")
        .replace("<PLAN>", "plans:plan")
        .replace("<ID>", "node")
        .split(' ')
        .map(str::to_owned)
        .collect();
    let bare: Vec<String> = verb
        .split(" [")
        .next()
        .expect("the verb's required part")
        .replace("<PLAN>", "plans:plan")
        .replace("<ID>", "node")
        .split(' ')
        .map(str::to_owned)
        .collect();
    for argv in [&whole, &bare] {
        Cli::try_parse_from(argv).unwrap_or_else(|error| panic!("{argv:?} parses: {error}"));
    }
    // The base's entry schema admits, for each verifier, exactly the keys the block names.
    let base = onetaskgraph_core::LoaderDocument::new(
        "onepipeline:plan-task",
        onepipeline::templates::BASE,
    )
    .and_then(|document| {
        document.with_template(
            onepipeline::templates::BASE,
            onepipeline::templates::BASE_SOURCE,
        )
    })
    .and_then(|document| document.load())
    .expect("the base loads");
    let [declared] = base.variables() else {
        panic!("the base declares exactly one variable")
    };
    let kinds = declared.schema().expect("the base declares a schema")["items"]["oneOf"]
        .as_array()
        .expect("the entry kinds")
        .clone();
    let verifiers: Vec<&str> = block["verifiers"]
        .as_array()
        .expect("the verifiers")
        .iter()
        .filter_map(Value::as_str)
        .collect();
    for verifier in &verifiers {
        let object = kinds
            .iter()
            .find(|kind| kind["properties"]["verifier"]["const"] == json!(verifier))
            .unwrap_or_else(|| panic!("the base admits no `{verifier}` object"));
        let keys: BTreeSet<&str> = object["properties"]
            .as_object()
            .expect("its properties")
            .keys()
            .map(String::as_str)
            .collect();
        let named: BTreeSet<&str> = block["entry_keys"][*verifier]
            .as_array()
            .expect("its keys")
            .iter()
            .filter_map(Value::as_str)
            .collect();
        assert_eq!(keys, named, "{verifier}");
        assert_eq!(object["additionalProperties"], json!(false));
    }
}

/// Each example in the block is driven through `onepipeline::plan::check_criteria`
/// and answers the rule the block names, spelled as the block spells it; the
/// three rule words are the whole of `CriteriaRule`. `tests/e2e/criteria_rule.rs`
/// drives every load path and every edit the block names through the binary.
#[test]
fn c6b_is_what_the_contract_names() {
    use onepipeline::plan::{check_criteria, CriteriaRule};
    let block: Value = serde_json::from_str(&fenced_block_naming("json", "\"criteria_rule\": {"))
        .expect("the C6b block is JSON");
    let block = &block["criteria_rule"];
    let rules = block["rules"].as_object().expect("the rules are a mapping");
    let every = [
        ("NoSection", CriteriaRule::NoSection),
        ("Repeated", CriteriaRule::Repeated),
        ("NoneListed", CriteriaRule::NoneListed),
    ];
    assert_eq!(rules.len(), every.len(), "{rules:?}");
    let rule_named = |name: &str| {
        every
            .iter()
            .find(|(named, _)| *named == name)
            .unwrap_or_else(|| panic!("the block names a rule `{name}` the type does not carry"))
            .1
    };
    for (name, rule) in every {
        assert_eq!(rules[name].as_str(), Some(rule.as_str()), "{name}");
        assert_eq!(rule.to_string(), rule.as_str());
        assert!(
            backticked().contains(rule.as_str()),
            "the contract's prose no longer spells `{rule}`"
        );
    }
    let examples = block["examples"]
        .as_array()
        .expect("the examples are a list");
    for name in rules.keys() {
        assert!(
            examples
                .iter()
                .any(|example| example["rule"].as_str() == Some(name)),
            "no example is refused as {name}"
        );
    }
    assert!(examples.iter().any(|example| example["rule"].is_null()));
    for example in examples {
        let task = example["task"]
            .as_str()
            .expect("an example states its task");
        let expected = example["rule"].as_str().map(rule_named);
        assert_eq!(check_criteria(task).err(), expected, "{task:?}");
    }
    let heading = block["heading"]
        .as_str()
        .expect("the block states the heading");
    let ends = block["section_ends_at"]
        .as_str()
        .expect("the block states where a section ends");
    // The heading is the one line the check opens a section at: exactly it, and
    // not a deeper heading of the same words.
    assert_eq!(check_criteria(&format!("{heading}\n- It builds.")), Ok(()));
    assert_eq!(
        check_criteria(&format!("#{heading}\n- It builds.")),
        Err(CriteriaRule::NoSection)
    );
    // A section ends at the next line opening with `ends`, and at nothing deeper.
    assert_eq!(
        check_criteria(&format!("{heading}\n{ends}Next\n- after")),
        Err(CriteriaRule::NoneListed)
    );
    assert_eq!(
        check_criteria(&format!("{heading}\n#{ends}Deeper\n- inside")),
        Ok(())
    );
    // The markers the block lists are exactly the ones the check counts, out of
    // every marker a Markdown list may open with.
    let markers: BTreeSet<&str> = block["list_markers"]
        .as_array()
        .expect("a list")
        .iter()
        .map(|marker| marker.as_str().expect("a marker"))
        .collect();
    for marker in ["- ", "* ", "+ ", "N. ", "N) "] {
        let item = marker.replace('N', "1");
        let counted = check_criteria(&format!("{heading}\n{item}It builds.")).is_ok();
        assert_eq!(
            counted,
            markers.contains(marker),
            "the block and the check disagree about `{marker}`"
        );
        if markers.contains(marker) {
            assert!(
                backticked().contains(marker),
                "the prose no longer names `{marker}`"
            );
        }
    }
    assert_eq!(
        block["exempt_kind"],
        serde_json::to_value(onepipeline::plan::NodeKind::Human).expect("a kind serializes")
    );
    assert!(backticked().contains("kind: human"));
    assert_eq!(
        block["adopt_skips_status"].as_str(),
        Some(onepipeline::channel::SettleOutcome::Done.as_str())
    );
    // Every entry point the rule is checked at, and no other: the two verbs a plan
    // is loaded through and the adoption, by the command line that parses them, and
    // the three edits that state task text, by the channel command that carries them.
    let checked: Vec<&str> = block["checked_at"]
        .as_array()
        .expect("a list")
        .iter()
        .map(|op| op.as_str().expect("a word"))
        .collect();
    assert_eq!(
        checked,
        ["start", "plan check", "adopt", "add", "retry", "requeue"]
    );
    for verb in [
        &["start", "plans:demo"][..],
        &["plan", "check", "plans:demo"],
        &["adopt", "demo"],
    ] {
        let argv: Vec<&str> = std::iter::once("onepipeline")
            .chain(verb.iter().copied())
            .collect();
        Cli::try_parse_from(&argv)
            .unwrap_or_else(|e| panic!("`{}` is not a verb: {e}", verb.join(" ")));
    }
    let node = json!({"id": "n", "persona": "e", "task": "## What\nt\n\n## Acceptance criteria\n- t holds"});
    for command in [
        json!({"op": "add", "node": node}),
        json!({"op": "retry", "id": "n", "node": node}),
        json!({"op": "requeue", "id": "n", "amend": {"task": "## What\nt\n\n## Acceptance criteria\n- t holds"}}),
    ] {
        let parsed: onepipeline::channel::Command =
            serde_json::from_value(command.clone()).expect("an op the block names parses");
        assert_eq!(
            serde_json::to_value(&parsed).expect("serializes")["op"],
            command["op"]
        );
    }
    for op in &checked {
        assert!(
            backticked().contains(*op),
            "the prose no longer names `{op}`"
        );
    }
    // The refusal shapes are held to the emitted refusals by
    // `tests/e2e/criteria_rule.rs`, which renders every refusal it expects from them.
    for key in ["refusal", "step_refusal"] {
        let shape = block[key].as_str().expect("a string");
        assert!(
            backticked().contains(shape),
            "the prose no longer states `{shape}`"
        );
    }
    assert!(
        backticked()
            .contains("onepipeline::plan::check_criteria(task: &str) -> Result<(), CriteriaRule>"),
        "the prose no longer names the public check"
    );
}

/// The branch-name template this build takes is exactly what the amended contract
/// names.
///
/// The block is the source: the flag is asked of the parser, the key of the launch
/// config at the version the block states and at none before it, the default and the
/// variable namespace of the public renderer — the default rendered over the block's
/// own variables, with a key and without one — the task record of the public node
/// type, and the field a name is handed to `onevcs` in of the sibling's own request.
/// `tests/e2e/branch_template.rs` drives each through the real binary and the real
/// sibling.
#[test]
fn the_branch_name_template_is_what_the_contract_names() {
    use onepipeline::branchname::{
        render, CONFIG_SCHEMA_VERSION, DEFAULT_TEMPLATE, ENVIRONMENT, FLAG, KEY,
    };
    let block: Value = serde_json::from_str(&fenced_block_naming("json", "\"branch_template\": {"))
        .expect("the branch-name block is JSON");
    let block = &block["branch_template"];
    assert_eq!(block["flag"].as_str(), Some(FLAG));
    assert_eq!(block["environment"].as_str(), Some(ENVIRONMENT));
    assert_eq!(block["config_key"].as_str(), Some(KEY));
    assert_eq!(block["launch_record_key"].as_str(), Some(KEY));

    let Command::Start(started) =
        Cli::try_parse_from(["onepipeline", "start", "plans:demo", FLAG, "{{ node.id }}"])
            .expect("the flag the block names is one `start` takes")
            .command
    else {
        panic!("that is not a start")
    };
    assert_eq!(started.branch_template.as_deref(), Some("{{ node.id }}"));
    let refused = Cli::try_parse_from(["onepipeline", "adopt", "demo", FLAG, "x"])
        .expect_err("adopt takes no template");
    assert!(refused.to_string().contains(FLAG), "{refused}");

    let at = u32::try_from(
        block["config_schema_version"]
            .as_u64()
            .expect("the block states the version the key arrived at"),
    )
    .expect("a version fits");
    assert_eq!(at, CONFIG_SCHEMA_VERSION);
    assert!(at <= LAUNCH_CONFIG_SCHEMA_VERSION);
    let example: LaunchConfig =
        onepipeline_testfakes::yaml::from_str(&fenced_block_naming("yaml", "branch_template:"))
            .expect("the contract's launch example parses");
    assert_eq!(example.schema_version, at);
    assert_eq!(
        example.branch_template.as_deref(),
        Some("{{ task.key }}/{{ node.id }}")
    );
    let dir = std::env::temp_dir().join(format!(
        "onepipeline-contract-branch-template-{}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).expect("a scratch directory");
    for version in LAUNCH_CONFIG_SCHEMA_VERSIONS_READ
        .into_iter()
        .filter(|version| *version < at)
    {
        let path = dir.join(format!("{version}.yaml"));
        std::fs::write(&path, format!("schema_version: {version}\n{KEY}: x\n"))
            .expect("the config is written");
        let refused = LaunchConfig::load(&path)
            .expect_err("a version that never had the key refuses it")
            .to_string();
        assert!(
            refused.contains(&format!("`{KEY}` is a schema {at} key")),
            "schema {version} did not refuse `{KEY}` by its name: {refused}"
        );
    }
    let _ = std::fs::remove_dir_all(&dir);

    assert_eq!(block["default"].as_str(), Some(DEFAULT_TEMPLATE));
    let variables = block["variables"].clone();
    let names = |value: &Value| -> BTreeSet<String> {
        value
            .as_object()
            .expect("a namespace is a mapping")
            .keys()
            .cloned()
            .collect()
    };
    assert_eq!(
        names(&variables),
        BTreeSet::from(["task", "plan", "node", "run"].map(String::from))
    );
    assert_eq!(
        names(&variables["task"]),
        BTreeSet::from(["key", "id", "title", "delivers"].map(String::from))
    );
    assert_eq!(
        names(&variables["plan"]),
        BTreeSet::from(["name", "id"].map(String::from))
    );
    assert_eq!(names(&variables["node"]), BTreeSet::from(["id".to_owned()]));
    assert_eq!(
        render(DEFAULT_TEMPLATE, &variables).as_deref(),
        Ok(block["rendered"]
            .as_str()
            .expect("the block names what it renders"))
    );
    let mut keyless = variables.clone();
    keyless["task"]
        .as_object_mut()
        .expect("a task")
        .remove("key");
    assert_eq!(
        render(DEFAULT_TEMPLATE, &keyless).as_deref(),
        Ok(block["rendered_without_key"]
            .as_str()
            .expect("the block names what a keyless task renders"))
    );
    for (path, value) in [
        ("task.key", "ENG-123"),
        ("task.id", "demo-board/000-build"),
        ("task.title", "feat: build it"),
        ("task.delivers[0]", "tickets:board/ENG-123"),
        ("plan.name", "demo"),
        ("plan.id", "plans:demo-board"),
        ("node.id", "build"),
        ("run", "demo"),
    ] {
        assert_eq!(
            render(&format!("{{{{ {path} }}}}"), &variables).as_deref(),
            Ok(value),
            "{path}"
        );
    }
    // Printing a key a task does not have is a failure, not an empty segment.
    assert!(render("{{ task.key }}", &keyless).is_err());

    let record: TaskRecord =
        serde_json::from_value(block["task_record"].clone()).expect("the task record parses");
    assert_eq!(
        serde_json::to_value(&record).expect("serializes"),
        block["task_record"]
    );
    assert_eq!(record.key.as_deref(), variables["task"]["key"].as_str());
    assert_eq!(record.id, variables["task"]["id"].as_str().expect("an id"));
    let request = serde_json::to_value(SessionRequest {
        placement: Default::default(),
        resume_bundle: None,
        repo: "owner/repo".into(),
        branch: None,
        branch_name: Some("ENG-123/build".into()),
        branch_prefix: None,
        base: None,
        execution_checkout: None,
        pool: None,
        overflow: None,
        labels: Default::default(),
        refuse_conflicts: false,
        caller_merges_base: false,
        worktree_of: None,
    })
    .expect("a request serializes");
    let field = block["session_request_field"]
        .as_str()
        .expect("the block names the field");
    assert_eq!(request[field], "ENG-123/build");

    // The outcome word is the engine's own and private, so it is held to the
    // contract's own closed list rather than imported.
    let outcome = block["refusal_outcome"].as_str().expect("an outcome word");
    assert_eq!(outcome, "infrastructure-failure");
    let tokens = backticked();
    assert!(tokens.contains(outcome));
    for token in [KEY, ENVIRONMENT, "schema_version: 11", "task_record"] {
        assert!(
            tokens.contains(token),
            "the contract no longer names `{token}`"
        );
    }
    assert!(tokens.contains(&format!("{FLAG} TEMPLATE")));

    // The two places that restate the surface for a reader — the flag's own help and
    // the README — carry the contract's default literal and name the three layers in
    // the order the contract resolves them.
    let help = Cli::command()
        .find_subcommand("start")
        .expect("`start` is a verb")
        .get_arguments()
        .find(|argument| argument.get_long() == FLAG.strip_prefix("--"))
        .and_then(|argument| argument.get_long_help().or(argument.get_help()))
        .map(ToString::to_string)
        .expect("the flag carries help");
    let readme = std::fs::read_to_string(repo_root().join("README.md")).expect("the README");
    for (restatement, text) in [("--help", help.as_str()), ("README.md", readme.as_str())] {
        let flattened = text.split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(
            flattened.contains(DEFAULT_TEMPLATE),
            "{restatement} does not carry the contract's default template"
        );
        let at = |name: &str| {
            flattened
                .find(name)
                .unwrap_or_else(|| panic!("{restatement} does not name {name}"))
        };
        let flag_at = if restatement == "--help" { 0 } else { at(FLAG) };
        assert!(
            flag_at <= at(ENVIRONMENT) && at(ENVIRONMENT) < at(&format!("`{KEY}`")),
            "{restatement} names the layers in another order than the contract resolves them"
        );
    }
    for names in [
        "**The template applies only when a branch is cut.**",
        "set only where the request sets no `branch`",
        "no sanitization, no prefix, no suffix, no existence check",
        "and no run is minted",
        "with no session opened and no branch cut",
    ] {
        assert!(
            CONTRACT.contains(names),
            "the contract no longer states {names}"
        );
    }
}

/// Every field a summary document carries, taken off a value built through the
/// type with every absence filled in.
///
/// Built rather than listed: a field added to `RunSummary` does not compile here
/// until it is given a value, and an optional one left absent would not reach the
/// wire — so what this answers is the whole inventory a consumer can read.
fn summary_fields() -> BTreeSet<String> {
    let document = RunSummary {
        labels: Default::default(),
        group: None,
        launched_by: Some(LaunchedBy {
            run_id: "parent".into(),
            node_id: Some("spikes".into()),
        }),
        schema_version: SUMMARY_SCHEMA_VERSION,
        run_id: "gated".into(),
        last_write_at: Some(1_786_000_000_000),
        last_event_kind: Some("node-settled".into()),
        event_count: 11,
        node_counts: [("done".to_string(), 1)].into_iter().collect(),
        stop_recorded: true,
        graph_complete: true,
        decisions_pending: 1,
        surfaces_queued: 1,
        surfaces_read: 1,
        awaiting_human_action: true,
        project: "plans:gated".into(),
        name: Some("Gated".into()),
        launcher: "claude-code".into(),
        session: "a-session".into(),
        started_at: Some("2026-01-01T00:00:00.000Z".into()),
        pid: NonZeroU32::new(4_242),
        host: Some("a-host".into()),
        started: Some("linux-proc-stat:1".into()),
        // Read rather than built: the claim's type is the engine's, and what this
        // inventory counts is the key it is written under.
        let_go_by: serde_json::from_value(json!({"host": "a-host", "pid": 4242}))
            .expect("a driver claim reads"),
        owed_until_closed: true,
        completion_requested: true,
        reopened_at: Some(1_786_000_000_000),
        timing: serde_json::from_str::<RunTelemetry>(include_str!("golden/telemetry-v2.json"))
            .expect("the telemetry golden reads back into the types"),
        parked: vec!["idle".into()],
        waiting: vec!["approve".into()],
        judge_rejected: vec!["publish".into()],
        landings: [(
            "publish".to_string(),
            NodeLanding {
                landing: "unlanded".into(),
                branch: Some("onepipeline/gated".into()),
                repo: Some("nickderobertis/onepipeline".into()),
                drafted: false,
            },
        )]
        .into_iter()
        .collect(),
        preserved: [("spike".to_string(), preserved_inputs())]
            .into_iter()
            .collect(),
        oneharness_sessions: Some("/runs/gated/oneharness-sessions.jsonl".into()),
        journal_len: 8_192,
        journal_mtime_ms: 1_786_000_000_100,
    };
    serde_json::to_value(&document)
        .expect("a summary is an object")
        .as_object()
        .expect("a summary is an object")
        .keys()
        .cloned()
        .collect()
}

/// Every field one node's landing inputs carry, on the same terms.
///
/// A second inventory because the document grew a **nested** type, and a field
/// added inside one is exactly as unreadable to a consumer nobody told as a field
/// added beside it.
fn landing_fields() -> BTreeSet<String> {
    let landing = NodeLanding {
        landing: "unlanded".into(),
        branch: Some("onepipeline/gated".into()),
        repo: Some("nickderobertis/onepipeline".into()),
        drafted: true,
    };
    serde_json::to_value(&landing)
        .expect("a landing is an object")
        .as_object()
        .expect("a landing is an object")
        .keys()
        .cloned()
        .collect()
}

/// One kept branch, with every field filled in so each reaches the wire.
fn preserved_inputs() -> NodePreserved {
    NodePreserved {
        outcome: "preserved".into(),
        branch: Some("onepipeline/spike".into()),
        head: Some("0123456789abcdef0123456789abcdef01234567".into()),
        remote: Some("pushed".into()),
    }
}

/// Every field one kept branch's entry carries, on the terms
/// [`landing_fields`] counts a landing's.
fn preserved_fields() -> BTreeSet<String> {
    serde_json::to_value(preserved_inputs())
        .expect("a kept branch is an object")
        .as_object()
        .expect("a kept branch is an object")
        .keys()
        .cloned()
        .collect()
}

/// The summary document's schema version and field inventory are the type's own.
///
/// The contract names neither, so entry 56 is the only place the document a
/// consumer parses is written down — and a divergence nothing gates quietly stops
/// being true. Both directions, as entries 39 to 41 already hold their own: a
/// field the type grows and the entry does not name fails here, and so does a name
/// the entry keeps after the type dropped it.
#[test]
fn the_summary_document_is_what_the_divergence_record_names() {
    let block = divergence_block("56.");
    assert_eq!(
        block["schema_version"].as_u64(),
        Some(u64::from(SUMMARY_SCHEMA_VERSION)),
        "entry 56 states a schema version this build does not write"
    );
    let named: BTreeSet<String> = serde_json::from_value(block["fields"].clone())
        .expect("entry 56 names the document's fields");
    assert_eq!(
        named,
        summary_fields(),
        "entry 56's inventory is not the document this build writes"
    );
    let landings: BTreeSet<String> = serde_json::from_value(block["landing_fields"].clone())
        .expect("entry 56 names the landing inputs' fields");
    assert_eq!(
        landings,
        landing_fields(),
        "entry 56's landing inventory is not what this build writes"
    );
    let preserved: BTreeSet<String> = serde_json::from_value(block["preserved_fields"].clone())
        .expect("entry 56 names a kept branch's fields");
    assert_eq!(
        preserved,
        preserved_fields(),
        "entry 56's kept-branch inventory is not what this build writes"
    );
}

/// The amendment lever and the node-validator hook this build carries **beyond**
/// the contract are exactly what the divergence record proposes.
///
/// The contract is committed as approved and names neither, so entry 41 is the
/// only place they are written down — and a divergence nothing gates quietly
/// stops being true. The entry's own block is the source: what parses here is
/// what a planner would type and what an operator would write in a config.
#[test]
fn the_amendment_and_validator_surface_is_what_the_divergence_record_names() {
    let block = divergence_block("41.");

    // The op, as the wire carries it.
    let fixtures: Vec<Value> =
        serde_json::from_value(block["ops"].clone()).expect("entry 41 names the op it adds");
    let monitor_may: BTreeSet<String> = serde_json::from_value(block["monitor_may_issue"].clone())
        .expect("entry 41 says which of them the monitor may issue");
    assert!(!fixtures.is_empty(), "{block}");
    for fixture in &fixtures {
        let op = fixture["op"].as_str().expect("the fixture names its op");
        assert!(
            !OPS.contains(&op),
            "`{op}` is on the contract's own list, so it is no divergence"
        );
        let edit: Edit = serde_json::from_value(fixture.clone())
            .unwrap_or_else(|e| panic!("`{op}` deserializes: {e}"));
        assert_eq!(op_of(&edit), op, "`{op}` deserialized into another variant");
        assert_eq!(
            &serde_json::to_value(&edit).expect("serializes"),
            fixture,
            "`{op}` round-trips unchanged"
        );
        allows(Author::planner(), &edit)
            .unwrap_or_else(|e| panic!("the planner was refused `{op}`: {e}"));
        let verdict = allows(Author::from("monitor"), &edit);
        if monitor_may.contains(op) {
            verdict.unwrap_or_else(|e| panic!("the monitor was refused `{op}`: {e}"));
            continue;
        }
        // Refused, and the refusal names the op — an observer told only "no"
        // has nothing to act on.
        let refusal = verdict
            .expect_err(&format!("the monitor was allowed `{op}`"))
            .to_string();
        assert!(
            refusal.contains(op) && refusal.contains("Surface it to the planner"),
            "the refusal does not name `{op}` and what to do instead: {refusal}"
        );
    }

    // The node field, at schema 3 and optional, exactly as the entry writes it.
    let written = block["node"].clone();
    let node: Node = serde_json::from_value(written.clone()).expect("entry 41's node parses");
    assert_eq!(
        serde_json::to_value(&node).expect("serializes"),
        written,
        "entry 41's node does not round-trip as written"
    );
    let text = node.amendment.clone().expect("the node carries one");
    let plain = json!({"id": "solo", "persona": "engineer", "task": "## What\nx\n\n## Acceptance criteria\n- x holds"});
    let bare: Node = serde_json::from_value(plain.clone()).expect("a node naming none parses");
    assert_eq!(bare.amendment, None);
    assert_eq!(
        serde_json::to_value(&bare).expect("serializes"),
        plain,
        "a node naming no amendment gained one on the way out"
    );

    // The heading and the precedence sentence, which are published constants,
    // and the rendering they open: the amendment's clauses are criteria of the
    // one section the entry names, above the notes, opening with the sentence
    // that states their precedence over the whole task — and never a section of
    // their own beside the criteria they override.
    assert_eq!(
        block["heading"].as_str(),
        Some(AMENDMENT_HEADING),
        "entry 41 names a different heading than this crate publishes"
    );
    assert_eq!(
        block["precedence"].as_str(),
        Some(AMENDMENT_PRECEDENCE),
        "entry 41 states a different precedence sentence than this crate publishes"
    );
    assert_ne!(AMENDMENT_HEADING, PLANNER_CONTEXT_HEADING);
    let section = block["rendered_into"]
        .as_str()
        .expect("entry 41 names the section the amendment is rendered into");
    assert!(
        section.starts_with("## ") && AMENDMENT_HEADING.starts_with("### "),
        "the amendment's heading is not a sub-heading of the section it is rendered into"
    );
    for task in [
        // A task stating the section: the amendment joins it, above the notes.
        "## What\nship it\n\n## Acceptance criteria\n\n- it ships\n\n## Additional info\n\nrun the gate.\n",
        // A task stating none: one is opened for it, above the notes.
        "## What\nship it\n\n## Additional info\n\nrun the gate.\n",
    ] {
        let rendered = Node {
            task: Some(task.into()),
            ..node.clone()
        }
        .rendered_task();
        let at = |needle: &str| {
            rendered
                .find(needle)
                .unwrap_or_else(|| panic!("{needle} is not rendered: {rendered}"))
        };
        assert!(
            at(section) < at(AMENDMENT_HEADING) && at(AMENDMENT_HEADING) < at("## Additional info"),
            "the amendment is not inside the criteria and above the notes: {rendered}"
        );
        assert_eq!(
            rendered.matches(section).count(),
            1,
            "the amendment made a second acceptance section: {rendered}"
        );
        assert!(
            !rendered.contains("\n## Amendment"),
            "the amendment is a section of its own beside the criteria: {rendered}"
        );
        assert!(
            rendered.contains(&format!("{AMENDMENT_HEADING}\n{AMENDMENT_PRECEDENCE}\n\n- {text}\n")),
            "the amendment's clause is not a criterion under the sentence stating its \
             precedence: {rendered}"
        );
        assert!(
            AMENDMENT_PRECEDENCE.contains("takes precedence over the whole task"),
            "the amendment does not state its precedence over the whole task"
        );
    }

    // The validator, named three ways, with the config key at the version the
    // entry states.
    let validator = &block["validator"];
    assert_eq!(validator["config_key"].as_str(), Some("node_validator"));
    let at = validator["config_schema_version"]
        .as_u64()
        .expect("entry 41 states the version the key arrived at");
    // The version the key **arrived** at, which stays where it is when a later
    // key moves the schema on: each key is refused by its own arrival version
    // rather than by the schema's current number, so what has to hold here is
    // that a document declaring it is still one this build reads.
    let arrived = u32::try_from(at).expect("a version fits");
    assert!(
        LAUNCH_CONFIG_SCHEMA_VERSIONS_READ.contains(&arrived)
            && arrived <= LAUNCH_CONFIG_SCHEMA_VERSION,
        "entry 41 states the validator key arrived at schema {arrived}, which is not a          version this build reads"
    );
    let named: LaunchConfig = serde_json::from_value(json!({
        "schema_version": at,
        "node_validator": "./scripts/check-node.sh",
    }))
    .expect("a launch config naming a validator parses");
    assert_eq!(
        named.node_validator.as_deref(),
        Some("./scripts/check-node.sh")
    );
    // The flag is the one `start` actually takes, asked of the parser rather
    // than of a list beside it.
    let flag = validator["flag"].as_str().expect("entry 41 names the flag");
    let parsed = Cli::try_parse_from(["onepipeline", "start", "plan.json", flag, "check-node"])
        .expect("the flag entry 41 names is one `start` takes");
    let Command::Start(started) = parsed.command else {
        panic!("that is not a start")
    };
    assert_eq!(started.node_validator.as_deref(), Some("check-node"));
    // And the ops it is offered, which the journeys drive.
    let offered: BTreeSet<String> = serde_json::from_value(validator["ops_offered"].clone())
        .expect("entry 41 names the ops a validator is offered");
    assert_eq!(
        offered,
        ["add", "amend", "requeue", "retry"]
            .into_iter()
            .map(str::to_string)
            .collect::<BTreeSet<String>>()
    );

    // The README is a **second copy** of all of this, in the prose an operator
    // meets it in, and nothing compiles that. So the entry is held against it
    // here: every name and every op above has to appear there, and the two
    // headings the guidance turns on have to be the constants this crate
    // publishes rather than prose that drifted away from them.
    let readme = std::fs::read_to_string(repo_root().join("README.md")).expect("the README ships");
    let prose = readme.split_whitespace().collect::<Vec<_>>().join(" ");
    let precedence: Vec<String> = serde_json::from_value(validator["precedence"].clone())
        .expect("entry 41 states the order it proposes");
    let mut at: Vec<usize> = Vec::new();
    for named in &precedence {
        let spelling = validator[named.as_str()]
            .as_str()
            .expect("entry 41 names it");
        let found = prose.find(spelling).unwrap_or_else(|| {
            panic!("the README does not name the validator's {named}, `{spelling}`")
        });
        at.push(found);
    }
    // And in the order the entry proposes: a README listing them the other way
    // round would read as a different rule while naming the same three things.
    assert!(
        at.windows(2).all(|pair| pair[0] < pair[1]),
        "the README names the three spellings in an order entry 41 does not propose: \
         {precedence:?} at {at:?}"
    );
    for op in offered.iter().chain(std::iter::once(&"note".to_string())) {
        assert!(
            prose.contains(&format!("`{op}`")),
            "the README's live-edit guidance does not name `{op}`"
        );
    }
    for heading in [AMENDMENT_HEADING, PLANNER_CONTEXT_HEADING] {
        assert!(
            prose.contains(heading),
            "the README does not name `{heading}`, which is where this crate renders one of \
             the two levers"
        );
    }
    // And the distinction itself, which is the whole reason both exist: the
    // README has to say which one moves the bar and which one only steers.
    assert!(
        prose.contains("adds no acceptance criteria")
            && prose.contains("the worker and the judge reviewing it read the same ruling"),
        "the README no longer states which lever changes what a node is judged against \
         and which one only steers its worker"
    );
    // And *when* it binds, which is where the two levers differ in practice and
    // where a paraphrase drifts: the journeys establish that a turn already in
    // flight is not reached, so both copies have to say so.
    let record = std::fs::read_to_string(repo_root().join("docs/contract-divergences.md"))
        .expect("the divergence record ships");
    for (which, copy) in [
        ("the README", prose.clone()),
        (
            "divergence entry 41",
            record.split_whitespace().collect::<Vec<_>>().join(" "),
        ),
    ] {
        assert!(
            copy.contains("on the dispatch that follows")
                && copy.contains("A turn already in flight is not reached"),
            "{which} no longer says which dispatch an amendment binds; the journeys \
             establish that a turn already running is not reached"
        );
    }
    // The refusal it promises for a rejected edit, and the default it promises
    // for a launch that names none.
    assert!(
        prose.contains("exit `1` refuses it with the command's own stderr as the reason")
            && prose.contains("naming none is the default and runs no validator at all"),
        "the README no longer states what a validator's answers mean"
    );
}

/// The criterion the engine writes into a dispatch whose session opened with its
/// base's merge unfinished is exactly what the contract publishes.
///
/// `ai-orchestrator`'s drift gate quotes the three constants, so the contract's
/// block and this crate's constants are one statement: the sub-heading the
/// criterion sits under, the sentence saying the engine added it — which is not
/// the amendment's precedence, because nobody amended the bar — and the template
/// filled in per dispatch.
#[test]
fn the_merge_resolution_criterion_is_what_the_contract_publishes() {
    let block: Value =
        serde_json::from_str(&fenced_block_naming("json", "\"merge_resolution\": {"))
            .expect("the merge-resolution block is JSON");
    let stated = &block["merge_resolution"];
    assert_eq!(stated["heading"].as_str(), Some(MERGE_RESOLUTION_HEADING));
    assert_eq!(stated["preamble"].as_str(), Some(MERGE_RESOLUTION_PREAMBLE));
    assert_eq!(
        stated["criterion"].as_str(),
        Some(MERGE_RESOLUTION_CRITERION)
    );

    // A sub-heading of the criteria section, as the amendment's is, and never
    // the amendment's own heading or authority.
    assert!(MERGE_RESOLUTION_HEADING.starts_with("### "));
    assert_ne!(MERGE_RESOLUTION_HEADING, AMENDMENT_HEADING);
    assert_ne!(MERGE_RESOLUTION_PREAMBLE, AMENDMENT_PRECEDENCE);
    assert!(
        !MERGE_RESOLUTION_PREAMBLE.contains("manager"),
        "the preamble claims a manager's authority: {MERGE_RESOLUTION_PREAMBLE}"
    );
    assert_eq!(
        MERGE_RESOLUTION_PREAMBLE.matches(". ").count(),
        0,
        "the preamble is more than one sentence: {MERGE_RESOLUTION_PREAMBLE}"
    );
    for variable in ["{base_commit}", "{branch}", "{paths}"] {
        assert!(
            MERGE_RESOLUTION_CRITERION.contains(variable),
            "the criterion template names no {variable}"
        );
    }
}

/// The envelope reviewer this build carries **beyond** the contract.
///
/// The contract is committed as approved and names none of it, so entry 45 is
/// the only place it is written down — and a divergence nothing gates quietly
/// stops being true. The entry's own block is the source: what parses here is
/// what an operator would write in a config and what a host would read on the
/// hook's stdin.
#[test]
fn the_envelope_reviewer_surface_is_what_the_divergence_record_names() {
    let block = divergence_block("45.");
    let reviewer = &block["reviewer"];

    // Named three ways, with the config key at the version the entry states.
    assert_eq!(reviewer["config_key"].as_str(), Some("envelope_reviewer"));
    let at = reviewer["config_schema_version"]
        .as_u64()
        .expect("entry 45 states the version the key arrived at");
    let arrived = u32::try_from(at).expect("a version fits");
    assert!(
        LAUNCH_CONFIG_SCHEMA_VERSIONS_READ.contains(&arrived)
            && arrived <= LAUNCH_CONFIG_SCHEMA_VERSION,
        "entry 45 states the reviewer key arrived at schema {arrived}, which is not a          version this build reads"
    );
    let named: LaunchConfig = serde_json::from_value(json!({
        "schema_version": at,
        "envelope_reviewer": "./scripts/review-envelope.sh",
    }))
    .expect("a launch config naming a reviewer parses");
    assert_eq!(
        named.envelope_reviewer.as_deref(),
        Some("./scripts/review-envelope.sh")
    );
    // And every version below it is still one this build reads, so a config
    // written before this hook existed still loads.
    for version in LAUNCH_CONFIG_SCHEMA_VERSIONS_READ {
        let earlier: LaunchConfig =
            serde_json::from_value(json!({"schema_version": version})).expect("it parses");
        assert_eq!(earlier.envelope_reviewer, None);
    }

    // The flag is the one `start` actually takes, asked of the parser rather
    // than of a list beside it.
    let flag = reviewer["flag"].as_str().expect("entry 45 names the flag");
    let parsed = Cli::try_parse_from(["onepipeline", "start", "plan.json", flag, "review-edit"])
        .expect("the flag entry 45 names is one `start` takes");
    let Command::Start(started) = parsed.command else {
        panic!("that is not a start")
    };
    assert_eq!(started.envelope_reviewer.as_deref(), Some("review-edit"));

    // The document, built out of this crate's own published shapes: a host
    // reading it reads a plan `Node` and a `Plan`, not a shape of this hook's
    // own.
    let document = &reviewer["document"];
    let listed: BTreeSet<String> =
        serde_json::from_value(reviewer["ops_listed_as_changes"].clone())
            .expect("entry 45 names the ops it lists as changes");
    let known: BTreeSet<String> = OPS
        .iter()
        .map(|op| (*op).to_string())
        .chain(std::iter::once("amend".to_string()))
        .collect();
    assert!(
        listed.is_subset(&known),
        "entry 45 lists an op this build has no such thing as: {listed:?}"
    );
    let changes = document["changes"]
        .as_array()
        .expect("the document carries a changes list");
    assert!(!changes.is_empty(), "{document}");
    for change in changes {
        let op = change["op"].as_str().expect("each change names its op");
        assert!(
            listed.contains(op),
            "entry 45's document carries a change under `{op}`, which it does not list"
        );
        let written = change["node"].clone();
        let node: Node = serde_json::from_value(written.clone())
            .unwrap_or_else(|e| panic!("a changed node is a plan node: {e}"));
        assert_eq!(
            serde_json::to_value(&node).expect("serializes"),
            written,
            "a changed node does not round-trip as the entry writes it"
        );
    }
    let written = document["plan"].clone();
    let plan: Plan =
        serde_json::from_value(written.clone()).expect("the plan under review is a plan");
    assert_eq!(plan.schema_version, PLAN_SCHEMA_VERSION);
    assert_eq!(
        serde_json::to_value(&plan).expect("serializes"),
        written,
        "the plan under review does not round-trip as the entry writes it"
    );
    // The goal is hoisted out of the plan it is also part of, and says the same
    // thing in both places — a document whose two copies disagreed would leave a
    // reviewer judging the edit against a goal the run is not being run for.
    assert_eq!(
        document["goal"].as_str(),
        plan.goal.as_ref().map(|goal| goal.text.as_str()),
        "{document}"
    );

    // Offered once per accepted envelope, which is the property this hook does
    // **not** inherit from the per-node validator's two offers.
    assert_eq!(
        reviewer["offers_per_accepted_envelope"].as_u64(),
        Some(1),
        "entry 45 no longer states how many times an accepted envelope is offered"
    );

    // The README is a **second copy** of all of this, in the prose an operator
    // meets it in, and nothing compiles that. So the entry is held against it
    // here: every spelling, in the order the entry proposes, and the four
    // promises a host is relying on.
    let readme = std::fs::read_to_string(repo_root().join("README.md")).expect("the README ships");
    let prose = readme.split_whitespace().collect::<Vec<_>>().join(" ");
    let precedence: Vec<String> = serde_json::from_value(reviewer["precedence"].clone())
        .expect("entry 45 states the order it proposes");
    let mut at: Vec<usize> = Vec::new();
    for spelling in &precedence {
        let named = reviewer[spelling.as_str()]
            .as_str()
            .expect("entry 45 names it");
        at.push(prose.find(named).unwrap_or_else(|| {
            panic!("the README does not name the reviewer's {spelling}, `{named}`")
        }));
    }
    assert!(
        at.windows(2).all(|pair| pair[0] < pair[1]),
        "the README names the three spellings in an order entry 45 does not propose: \
         {precedence:?} at {at:?}"
    );
    for promise in [
        "refuses the whole envelope",
        "once per envelope",
        "reviewed by nothing",
        "reported as having declared none",
        "naming none is the default and runs no reviewer at all",
    ] {
        assert!(
            prose.contains(promise),
            "the README no longer states that the envelope reviewer {promise}"
        );
    }
    // And the line a reviewer declares the node it objected to on, which a host
    // writing one reads out of the README rather than out of this record.
    let prefix = reviewer["objection_prefix"]
        .as_str()
        .expect("entry 45 states the line a reviewer declares its objection on");
    assert!(
        prose.contains(prefix),
        "the README does not state the `{prefix}` line a reviewer declares on"
    );
}

/// The write-back item budget this build carries **beyond** the contract.
///
/// The contract is committed as approved and names none of it, so entry 71 is
/// the only place it is written down — and a divergence nothing gates quietly
/// stops being true. The entry's own block is the source: what parses here is
/// what an operator would type, export, or write in a config, and the two
/// numbers beneath the three spellings are the constants the code carries.
#[test]
fn the_writeback_budget_surface_is_what_the_divergence_record_names() {
    let block = divergence_block("71.");
    let budget = &block["budget"];

    assert_eq!(budget["config_key"].as_str(), Some("writeback_item_budget"));
    let at = budget["config_schema_version"]
        .as_u64()
        .expect("entry 71 states the version the key arrived at");
    let arrived = u32::try_from(at).expect("a version fits");
    assert!(
        LAUNCH_CONFIG_SCHEMA_VERSIONS_READ.contains(&arrived)
            && arrived <= LAUNCH_CONFIG_SCHEMA_VERSION,
        "entry 71 states the budget key arrived at schema {arrived}, which is not a \
         version this build reads"
    );
    let named: LaunchConfig = serde_json::from_value(json!({
        "schema_version": at,
        "writeback_item_budget": 12,
    }))
    .expect("a launch config naming a budget parses");
    assert_eq!(named.writeback_item_budget, NonZeroU64::new(12));
    // At **no** earlier version this build reads: the key is refused by its own
    // name there, and a config written before the setting existed still loads
    // and says nothing about it.
    for version in LAUNCH_CONFIG_SCHEMA_VERSIONS_READ {
        let earlier: LaunchConfig =
            serde_json::from_value(json!({"schema_version": version})).expect("it parses");
        assert_eq!(earlier.writeback_item_budget, None);
        if version < arrived {
            let dir = std::env::temp_dir().join(format!(
                "onepipeline-contract-budget-{}-{version}",
                std::process::id()
            ));
            std::fs::create_dir_all(&dir).expect("a scratch directory");
            let path = dir.join("launch.yaml");
            std::fs::write(
                &path,
                format!("schema_version: {version}\nwriteback_item_budget: 12\n"),
            )
            .expect("the config is written");
            let refused = LaunchConfig::load(&path)
                .expect_err("a version that never had the key refuses it")
                .to_string();
            assert!(
                refused.contains("`writeback_item_budget`")
                    && refused.contains(&format!("schema {arrived} key")),
                "schema {version} did not refuse the key by its name: {refused}"
            );
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    // The flag is the one `start` actually takes, asked of the parser rather
    // than of a list beside it.
    let flag = budget["flag"].as_str().expect("entry 71 names the flag");
    let parsed = Cli::try_parse_from(["onepipeline", "start", "plan.json", flag, "12"])
        .expect("the flag entry 71 names is one `start` takes");
    let Command::Start(started) = parsed.command else {
        panic!("that is not a start")
    };
    assert_eq!(started.writeback_item_budget, Some(12));
    // And naming none leaves the flag unset, so the rungs beneath it are consulted.
    let parsed = Cli::try_parse_from(["onepipeline", "start", "plan.json"]).expect("it parses");
    let Command::Start(unset) = parsed.command else {
        panic!("that is not a start")
    };
    assert_eq!(unset.writeback_item_budget, None);

    // The environment name is the constant the engine reads, and the precedence
    // is the order the driver resolves in — the same order the two hooks take.
    assert_eq!(
        budget["environment"].as_str(),
        Some(WRITEBACK_ITEM_BUDGET_ENV),
        "entry 71 names a different variable than the engine reads"
    );
    let precedence: Vec<String> = serde_json::from_value(budget["precedence"].clone())
        .expect("entry 71 states the order it proposes");
    assert_eq!(precedence, ["flag", "environment", "config_key"]);

    // The two numbers beneath the spellings are the constants the code carries.
    assert_eq!(
        budget["default_seconds"].as_u64(),
        Some(DEFAULT_WRITEBACK_ITEM_BUDGET_SECONDS.get()),
        "entry 71 states a different shipped default than the code carries"
    );
    assert_eq!(
        budget["floor_seconds"].as_u64(),
        Some(WRITEBACK_COMMAND_FLOOR_SECONDS),
        "entry 71 states a different floor than the code carries"
    );
    // A shipped default of zero would be no budget at all, so it is held against
    // the block's own number rather than asserted constant.
    assert!(
        budget["default_seconds"]
            .as_u64()
            .is_some_and(|seconds| seconds > 0),
        "entry 71 states a shipped default of zero"
    );
    // The formula the entry states is the one each example below is computed by
    // — the floor plus the product — so a block whose formula and examples
    // disagreed would fail here rather than read as two truths.
    assert_eq!(
        budget["deadline"].as_str(),
        Some("floor_seconds + budget × items"),
        "entry 71 states a deadline other than the arithmetic its examples are held to"
    );
    // And each worked example is that arithmetic, computed from those two
    // constants, with the refusal naming the one that governed.
    let examples = budget["examples"]
        .as_array()
        .expect("entry 71 works an example");
    assert!(!examples.is_empty(), "{budget}");
    for example in examples {
        let items = example["items"].as_u64().expect("an item count");
        let per_item = example["budget_seconds"].as_u64().expect("a budget");
        let deadline = example["deadline_seconds"].as_u64().expect("a deadline");
        assert_eq!(
            deadline,
            WRITEBACK_COMMAND_FLOOR_SECONDS + per_item * items,
            "entry 71's example is not the arithmetic it states: {example}"
        );
        let refusal = example["refusal"].as_str().expect("the refusal");
        let item_word = if items == 1 { "item" } else { "items" };
        let second_word = if per_item == 1 { "second" } else { "seconds" };
        assert_eq!(
            refusal,
            format!(
                "project-copy exceeded {deadline} seconds (the \
                 {WRITEBACK_COMMAND_FLOOR_SECONDS} second floor + {items} {item_word} × \
                 {per_item} {second_word} per item)"
            ),
            "entry 71's refusal does not name what it computed: {refusal}"
        );
    }

    // The README is a **second copy** of all of this, in the prose an operator
    // meets it in, and nothing compiles that. So the entry is held against it
    // here: every spelling, in the order the entry proposes, and the default.
    let readme = std::fs::read_to_string(repo_root().join("README.md")).expect("the README ships");
    let passage = readme
        .split_once("**write-back item budget**")
        .expect("the README documents the write-back budget")
        .1
        .split("\n\n")
        .next()
        .expect("the budget passage");
    let example = passage
        .split('`')
        .skip(1)
        .step_by(2)
        .find(|code| code.starts_with("adopt RUN "))
        .expect("the budget passage shows an adoption command");
    let words =
        std::iter::once("onepipeline").chain(example.split_whitespace().map(|word| match word {
            "RUN" => "budgeted-run",
            "SECONDS" => "30",
            word => word,
        }));
    let parsed = Cli::try_parse_from(words).unwrap_or_else(|error| {
        panic!("the README's adoption `{example}` does not parse: {error}")
    });
    let Command::Adopt(adopted) = parsed.command else {
        panic!("the README's budget example is not an adoption: {example}")
    };
    assert_eq!(adopted.writeback_item_budget, Some(30));

    let prose = readme.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut found: Vec<usize> = Vec::new();
    for spelling in &precedence {
        let named = budget[spelling.as_str()]
            .as_str()
            .expect("entry 71 names it");
        found.push(prose.find(named).unwrap_or_else(|| {
            panic!("the README does not name the budget's {spelling}, `{named}`")
        }));
    }
    assert!(
        found.windows(2).all(|pair| pair[0] < pair[1]),
        "the README names the three spellings in an order entry 71 does not propose: \
         {precedence:?} at {found:?}"
    );
    for promise in [
        "allowed the sixty-second floor every other store call is bounded by plus that budget",
        "allowed the floor plus that budget multiplied by the number of items it creates",
        "zero is refused",
        "naming none takes twelve seconds per item",
    ] {
        assert!(
            prose.contains(promise),
            "the README no longer states that the write-back budget is {promise}"
        );
    }
}

/// The run-end hooks, as the contract's own block names them, are what this
/// build takes, reads and emits.
///
/// The block is the source: the flags are asked of the parser, the keys of the
/// launch config at the version the block states and at none before it, the
/// default of the constant a launch resolves to, and the kinds of the enum that
/// emits them. What a hook is handed and what `results` renders are driven
/// against the real binary by `tests/e2e/run_end_hooks.rs`, out of this same
/// block.
#[test]
fn the_run_end_hooks_surface_is_what_the_contract_names() {
    let block: Value = serde_json::from_str(&fenced_block_naming("json", "run_end_hooks"))
        .expect("the run-end hooks block is JSON");
    let hooks = &block["run_end_hooks"];
    let spelled = |group: &str, which: &str| -> String {
        hooks[group][which]
            .as_str()
            .unwrap_or_else(|| panic!("the block names no {group}.{which}"))
            .to_string()
    };

    assert!(
        CONTRACT
            .contains("[--success-hook COMMAND] [--failure-hook COMMAND] [--hook-timeout SECONDS]"),
        "the driver invocation no longer names the run-end hook flags"
    );
    let parsed = Cli::try_parse_from([
        "onepipeline".to_string(),
        "start".to_string(),
        "plans:demo".to_string(),
        spelled("flags", "success"),
        "./follow-up.sh".to_string(),
        spelled("flags", "failure"),
        "./report-failure.sh".to_string(),
        spelled("flags", "timeout"),
        "30".to_string(),
    ])
    .expect("the flags the block names are ones `start` takes");
    let Command::Start(started) = parsed.command else {
        panic!("that is not a start")
    };
    assert_eq!(started.success_hook.as_deref(), Some("./follow-up.sh"));
    assert_eq!(started.failure_hook.as_deref(), Some("./report-failure.sh"));
    assert_eq!(started.hook_timeout, NonZeroU64::new(30));
    let Command::Start(unset) = Cli::try_parse_from(["onepipeline", "start", "plans:demo"])
        .expect("it parses")
        .command
    else {
        panic!("that is not a start")
    };
    assert_eq!(
        (unset.success_hook, unset.failure_hook, unset.hook_timeout),
        (None, None, None),
        "a launch naming no hook named one"
    );

    // The keys, at the version the block states and refused by name before it.
    let at = hooks["config_schema_version"]
        .as_u64()
        .expect("the block states the version the keys arrived at");
    let arrived = u32::try_from(at).expect("a version fits");
    assert!(
        LAUNCH_CONFIG_SCHEMA_VERSIONS_READ.contains(&arrived)
            && arrived <= LAUNCH_CONFIG_SCHEMA_VERSION,
        "the block states the hook keys arrived at schema {arrived}, which this build does not read"
    );
    let keys = [
        (spelled("config_keys", "success"), json!("./follow-up.sh")),
        (
            spelled("config_keys", "failure"),
            json!("./report-failure.sh"),
        ),
        (spelled("config_keys", "timeout"), json!(45)),
    ];
    let mut document = serde_json::Map::new();
    document.insert("schema_version".into(), json!(at));
    for (key, value) in &keys {
        document.insert(key.clone(), value.clone());
    }
    let named: LaunchConfig =
        serde_json::from_value(Value::Object(document)).expect("a config naming both hooks parses");
    assert_eq!(named.success_hook.as_deref(), Some("./follow-up.sh"));
    assert_eq!(named.failure_hook.as_deref(), Some("./report-failure.sh"));
    assert_eq!(named.hook_timeout, NonZeroU64::new(45));
    let dir =
        std::env::temp_dir().join(format!("onepipeline-contract-hooks-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("a scratch directory");
    for version in LAUNCH_CONFIG_SCHEMA_VERSIONS_READ
        .into_iter()
        .filter(|version| *version < arrived)
    {
        for (key, value) in &keys {
            let path = dir.join(format!("{version}-{key}.yaml"));
            std::fs::write(
                &path,
                format!("schema_version: {version}\n{key}: {value}\n"),
            )
            .expect("the config is written");
            let refused = LaunchConfig::load(&path)
                .expect_err("a version that never had the key refuses it")
                .to_string();
            assert!(
                refused.contains(&format!("`{key}`"))
                    && refused.contains(&format!("schema {arrived} key")),
                "schema {version} did not refuse `{key}` by its name: {refused}"
            );
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
    let mut zero = serde_json::Map::new();
    zero.insert("schema_version".into(), json!(at));
    zero.insert(spelled("config_keys", "timeout"), json!(0));
    let refused = serde_json::from_value::<LaunchConfig>(Value::Object(zero))
        .expect_err("a timeout of zero is refused")
        .to_string();
    assert!(refused.contains("zero"), "{refused}");
    assert_eq!(
        hooks["default_timeout_seconds"].as_u64(),
        Some(DEFAULT_HOOK_TIMEOUT_SECONDS.get()),
        "the block states a different shipped timeout than the code carries"
    );

    // The kinds are the enum's own and the contract's list names each.
    let payloads = hooks["payloads"]
        .as_object()
        .expect("the block names the payloads");
    let tokens = backticked();
    assert_eq!(payloads.len(), 3, "{payloads:?}");
    for kind in payloads.keys() {
        assert!(
            PipelineKind::from_wire(&EventKind(kind.clone())).is_some(),
            "`{kind}` is not a kind this build emits"
        );
        assert!(
            tokens.contains(kind),
            "the contract's kind list does not name `{kind}`"
        );
    }

    // And the block agrees with itself: the reason a hook is handed is the one its
    // firing records, in one of the kinds it states, over nodes of one shape.
    let endings: Vec<String> =
        serde_json::from_value(hooks["endings"].clone()).expect("the block names the endings");
    let reason_kinds: Vec<String> = serde_json::from_value(hooks["reason_kinds"].clone())
        .expect("the block names the reason kinds");
    assert!(endings.contains(
        &payloads["run-hook-finished"]["ending"]
            .as_str()
            .expect("an ending")
            .to_string()
    ));
    assert_eq!(hooks["stdin"]["success"]["reason"], Value::Null);
    let failure = &hooks["stdin"]["failure"]["reason"];
    assert!(reason_kinds.contains(&failure["kind"].as_str().expect("a kind").to_string()));
    assert_eq!(failure, &payloads["run-hook-fired"]["reason"]);
    for node in failure["nodes"].as_array().expect("the reason lists nodes") {
        let fields: BTreeSet<&str> = node
            .as_object()
            .expect("a node is an object")
            .keys()
            .map(String::as_str)
            .collect();
        assert_eq!(fields, BTreeSet::from(["id", "status", "outcome"]));
    }

    // The README is a **second copy** of the operator-facing half, in the prose an
    // operator meets it in, and nothing compiles that. So it is held to the block
    // here: every spelling the block names, where a hook's output is kept, the
    // shipped timeout, and the promises that make the two hooks safe to wire.
    let readme = std::fs::read_to_string(repo_root().join("README.md")).expect("the README ships");
    let prose = readme.split_whitespace().collect::<Vec<_>>().join(" ");
    for group in ["flags", "config_keys"] {
        for which in ["success", "failure", "timeout"] {
            let named = spelled(group, which);
            assert!(
                prose.contains(&named),
                "the README does not name the run-end hooks' {group} `{named}`"
            );
        }
    }
    let environment: Vec<String> = serde_json::from_value(hooks["environment"].clone())
        .expect("the block names a hook's environment");
    for variable in &environment {
        assert!(
            prose.contains(variable.as_str()),
            "the README does not name `{variable}`, which a hook is given"
        );
    }
    let log = hooks["log"].as_str().expect("the block names the log");
    assert!(
        prose.contains(log),
        "the README does not say a hook's output is kept in `{log}`"
    );
    assert_eq!(
        DEFAULT_HOOK_TIMEOUT_SECONDS.get(),
        600,
        "the README's shipped timeout is written in words; move them with the constant"
    );
    for promise in [
        "six hundred seconds when unnamed, zero refused",
        "has not ended and fires neither",
        "a hook never changes how the run settled",
    ] {
        assert!(
            prose.contains(promise),
            "the README no longer states that {promise}"
        );
    }

    // The **epoch** half of that copy is held to the contract as well as stated,
    // because it is the half a reader acts on — which endings fire a hook — and a
    // README that drifted from it would tell an operator to expect a hook the
    // engine never fires. Each phrase is one sentence both documents carry word for
    // word, so rewording the rule fails here until both move together. The three
    // promises above are older paraphrases the two documents never shared; widening
    // this to them would be a rewrite of the contract's prose rather than a gate.
    let contract = CONTRACT.split_whitespace().collect::<Vec<_>>().join(" ");
    for promise in [
        "at most once per ending",
        "judged by what the edit left behind, not by which operation it carried",
        "a run recovered from a failure still fires the hook it then reaches",
        "a settle that carries a failed ending to a complete one",
    ] {
        assert!(
            contract.contains(promise),
            "the contract no longer states that {promise}"
        );
        assert!(
            prose.contains(promise),
            "the README states the epoch rule differently from the contract: {promise}"
        );
    }
}

/// The labels a node's `onevcs` session is opened with: the three keys are the
/// block's and the crate's constants are held to them in both directions, and the
/// event labels they mirror are reserved keys the dispatch really carries.
#[test]
fn the_session_labels_are_what_the_contract_names() {
    use onepipeline::executor::{SESSION_LAUNCHER_LABEL, SESSION_NODE_LABEL, SESSION_RUN_LABEL};

    let block: Value = serde_json::from_str(&fenced_block_naming("json", "onevcs_session_labels"))
        .expect("the session-labels block is JSON");
    let labels = &block["onevcs_session_labels"];
    let keys = labels["keys"].as_object().expect("keys is an object");
    let constants = [
        ("run", SESSION_RUN_LABEL),
        ("node", SESSION_NODE_LABEL),
        ("launcher", SESSION_LAUNCHER_LABEL),
    ];
    assert_eq!(
        keys.keys().map(String::as_str).collect::<BTreeSet<_>>(),
        constants
            .iter()
            .map(|(role, _)| *role)
            .collect::<BTreeSet<_>>(),
        "the block and the crate name different session labels"
    );
    for (role, constant) in constants {
        assert_eq!(keys[role], constant, "keys.{role}");
    }
    // What each mirrors is a reserved event label a dispatch is stamped with.
    let stamped = serde_json::to_value(Labels {
        run_id: Some("demo-1".into()),
        node: Some("service".into()),
        ..Labels::default()
    })
    .expect("labels serialise");
    for (role, event_label) in labels["mirrors"].as_object().expect("mirrors is an object") {
        let event_label = event_label.as_str().expect("a mirrored label is named");
        assert_eq!(
            labels["attributed"][keys[role].as_str().expect("a key")],
            stamped[event_label],
            "{role} does not carry the dispatch's {event_label}"
        );
    }
    // The launcher is the one key a launch may not have, and it is omitted then.
    let unattributed = labels["unattributed"].as_object().expect("an object");
    assert!(!unattributed.contains_key(SESSION_LAUNCHER_LABEL));
    assert!(labels["attributed"][SESSION_LAUNCHER_LABEL].is_string());
}

/// The dispatch-env hook, as the contract's own block names it, is what this
/// build takes and reads.
///
/// The block is the source, on the run-end hooks' terms: the flags are asked of
/// the parser, the keys of the launch config at the version the block states and
/// at none before it, the default of the constant a launch resolves to, the
/// document of the reader that reads a hook's stdout — driven through the real
/// binary by `tests/e2e/dispatch_env_hook.rs`, where every environment name, the
/// log, each ending and the refusal outcome are read out of this same block —
/// and the README's copy of the operator-facing half to every spelling here.
/// The run-history surface: the environment the engine overlays, the key names,
/// the scope words, the pointer file's name and the merge rule are the block's,
/// and the crate's constants are held to it — both directions, so a word the
/// crate renames fails here and so does one the block keeps after the crate
/// dropped it. The CLI takes the two spellings the paragraph states and
/// refuses the one it does not.
#[test]
fn the_run_history_surface_is_what_the_contract_names() {
    use onepipeline::agents;

    let block: Value = serde_json::from_str(&fenced_block_naming("json", "oneharness_history"))
        .expect("the run-history block is JSON");
    let history = &block["oneharness_history"];
    let spelled = |path: &[&str]| -> String {
        path.iter()
            .fold(history, |value, key| &value[*key])
            .as_str()
            .unwrap_or_else(|| panic!("the block names no {}", path.join(".")))
            .to_string()
    };

    assert_eq!(spelled(&["environment", "history"]), agents::HISTORY_ENV);
    assert_eq!(
        spelled(&["environment", "pointer_file"]),
        agents::POINTER_FILE_ENV
    );
    assert_eq!(spelled(&["environment", "labels"]), agents::LABELS_ENV);
    assert_eq!(spelled(&["never_set"]), agents::HISTORY_DIR_ENV);
    assert_eq!(spelled(&["pointer_file"]), agents::SESSIONS_FILE);
    assert_eq!(
        RunPaths::under(Path::new("/runs"), "demo")
            .oneharness_sessions()
            .file_name()
            .and_then(|name| name.to_str()),
        Some(agents::SESSIONS_FILE)
    );
    assert_eq!(spelled(&["label_prefix"]), agents::LABEL_PREFIX);
    let keys = [
        ("run_id", agents::RUN_ID_LABEL),
        ("project", agents::PROJECT_LABEL),
        ("scope", agents::SCOPE_LABEL),
        ("node", agents::NODE_LABEL),
        ("step", agents::STEP_LABEL),
        ("attempt", agents::ATTEMPT_LABEL),
    ];
    for (name, constant) in keys {
        assert_eq!(spelled(&["labels", name]), constant, "labels.{name}");
        assert!(
            constant.starts_with(agents::LABEL_PREFIX),
            "{constant} is not under the engine's prefix"
        );
    }
    let named_keys: BTreeSet<String> = history["labels"]
        .as_object()
        .expect("labels is an object")
        .keys()
        .cloned()
        .collect();
    assert_eq!(
        named_keys,
        keys.iter().map(|(name, _)| (*name).to_string()).collect(),
        "the block names a key the crate does not, or the crate one the block does not"
    );
    let scopes: std::collections::BTreeMap<String, String> =
        serde_json::from_value(history["scopes"].clone()).expect("the scopes are words");
    // The contract's three, and the reply drafter's that entry 130 proposes.
    let proposed = divergence_block("130.")["history_scope"]
        .as_str()
        .expect("entry 130 names the reply drafter's scope")
        .to_owned();
    assert_eq!(
        scopes
            .values()
            .cloned()
            .chain(std::iter::once(proposed))
            .collect::<BTreeSet<_>>(),
        agents::Scope::ALL
            .iter()
            .map(|scope| scope.as_str().to_string())
            .collect(),
        "the scope words are not the crate's"
    );

    // The merge rule, on the block's own example: the inherited repository key
    // survives, the stale engine key is replaced, and the wire is key-ordered.
    let stamp = &history["stamp"];
    let attempt =
        u32::try_from(stamp["attempt"].as_u64().expect("an attempt")).expect("an attempt fits");
    let attempt = NonZeroU32::new(attempt).expect("an attempt counts from one");
    let node = stamp["node"].as_str().expect("the example names a node");
    let launched = match spelled(&["stamp", "scope"]).as_str() {
        "node" => agents::Launched::Node {
            node,
            step: stamp["step"].as_str(),
            attempt,
        },
        "pr-author" => agents::Launched::PrAuthor { node, attempt },
        "observer" => agents::Launched::Observer,
        other => panic!("the example's scope `{other}` is not one of the words"),
    };
    assert_eq!(
        launched.scope().as_str(),
        spelled(&["stamp", "scope"]),
        "the launch's scope word is not the example's"
    );
    let composed = agents::compose_labels(
        Some(&spelled(&["inherited"])),
        &agents::Stamp {
            run: &spelled(&["stamp", "run_id"]),
            project: stamp["project"].as_str(),
            launched,
        },
    )
    .expect("the block's example composes");
    assert_eq!(composed, spelled(&["composed"]));

    let at = history["summary_schema_version"]
        .as_u64()
        .expect("the block states the summary version the field arrived at");
    assert!(
        u64::from(SUMMARY_SCHEMA_VERSION) >= at,
        "the summary schema predates the history field's introduction"
    );
    assert!(
        CONTRACT.contains(&spelled(&["opt_out"])),
        "the paragraph no longer states the opt-out"
    );

    // The CLI: a run with or without a node, a project, and never both.
    for args in [
        vec!["onepipeline", "agents", "demo"],
        vec!["onepipeline", "agents", "demo", "service"],
        vec!["onepipeline", "agents", "--project", "plans:demo"],
    ] {
        let parsed = Cli::try_parse_from(args.clone())
            .unwrap_or_else(|error| panic!("{args:?} is not a spelling `agents` takes: {error}"));
        assert!(
            matches!(parsed.command, Command::Agents(_)),
            "{args:?} parsed as something else"
        );
    }
    for args in [
        vec!["onepipeline", "agents"],
        vec!["onepipeline", "agents", "demo", "--project", "plans:demo"],
    ] {
        Cli::try_parse_from(args.clone())
            .err()
            .unwrap_or_else(|| panic!("{args:?} is a spelling `agents` refuses"));
    }
    assert_contract_names(
        "agents verb",
        &[
            "onepipeline agents RUN [NODE]",
            "onepipeline agents --project PROJECT",
            "verbs::agents(&RunPaths, AgentScope::Run | AgentScope::Node(NODE)) -> Agents",
            "verbs::project_agents(root, PROJECT) -> Agents",
            "RunPaths::oneharness_sessions()",
            "RunSummary.oneharness_sessions",
            "DispatchRequest.attempt",
        ],
    );
}

#[test]
fn the_dispatch_env_hook_surface_is_what_the_contract_names() {
    let block: Value = serde_json::from_str(&fenced_block_naming("json", "dispatch_env_hook"))
        .expect("the dispatch-env hook block is JSON");
    let hook = &block["dispatch_env_hook"];
    let spelled = |group: &str, which: &str| -> String {
        hook[group][which]
            .as_str()
            .unwrap_or_else(|| panic!("the block names no {group}.{which}"))
            .to_string()
    };

    assert!(
        CONTRACT.contains("[--dispatch-env-hook COMMAND] [--dispatch-env-hook-timeout SECONDS]"),
        "the driver invocation no longer names the dispatch-env hook flags"
    );
    let parsed = Cli::try_parse_from([
        "onepipeline".to_string(),
        "start".to_string(),
        "plans:demo".to_string(),
        spelled("flags", "command"),
        "./dispatch-env.sh".to_string(),
        spelled("flags", "timeout"),
        "30".to_string(),
    ])
    .expect("the flags the block names are ones `start` takes");
    let Command::Start(started) = parsed.command else {
        panic!("that is not a start")
    };
    assert_eq!(
        started.dispatch_env_hook.as_deref(),
        Some("./dispatch-env.sh")
    );
    assert_eq!(started.dispatch_env_hook_timeout, NonZeroU64::new(30));
    let Command::Start(unset) = Cli::try_parse_from(["onepipeline", "start", "plans:demo"])
        .expect("it parses")
        .command
    else {
        panic!("that is not a start")
    };
    assert_eq!(
        (unset.dispatch_env_hook, unset.dispatch_env_hook_timeout),
        (None, None),
        "a launch naming no hook named one"
    );
    // `adopt` takes neither flag.
    for flag in ["command", "timeout"] {
        let refused = Cli::try_parse_from([
            "onepipeline".to_string(),
            "adopt".to_string(),
            "demo".to_string(),
            spelled("flags", flag),
            "x".to_string(),
        ])
        .expect_err("adopt takes no dispatch-env hook flag");
        assert!(
            refused.to_string().contains(&spelled("flags", flag)),
            "{refused}"
        );
    }

    // The keys, at the version the block states and refused by name before it.
    let at = hook["config_schema_version"]
        .as_u64()
        .expect("the block states the version the keys arrived at");
    let arrived = u32::try_from(at).expect("a version fits");
    assert!(
        LAUNCH_CONFIG_SCHEMA_VERSIONS_READ.contains(&arrived)
            && arrived <= LAUNCH_CONFIG_SCHEMA_VERSION,
        "the block states the hook keys arrived at schema {arrived}, which this build does not read"
    );
    let keys = [
        (
            spelled("config_keys", "command"),
            json!("./dispatch-env.sh"),
        ),
        (spelled("config_keys", "timeout"), json!(45)),
    ];
    let mut document = serde_json::Map::new();
    document.insert("schema_version".into(), json!(at));
    for (key, value) in &keys {
        document.insert(key.clone(), value.clone());
    }
    let named: LaunchConfig =
        serde_json::from_value(Value::Object(document)).expect("a config naming the hook parses");
    assert_eq!(
        named.dispatch_env_hook.as_deref(),
        Some("./dispatch-env.sh")
    );
    assert_eq!(named.dispatch_env_hook_timeout, NonZeroU64::new(45));
    let dir = std::env::temp_dir().join(format!(
        "onepipeline-contract-dispatch-env-{}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).expect("a scratch directory");
    for version in LAUNCH_CONFIG_SCHEMA_VERSIONS_READ
        .into_iter()
        .filter(|version| *version < arrived)
    {
        for (key, value) in &keys {
            let path = dir.join(format!("{version}-{key}.yaml"));
            std::fs::write(
                &path,
                format!("schema_version: {version}\n{key}: {value}\n"),
            )
            .expect("the config is written");
            let refused = LaunchConfig::load(&path)
                .expect_err("a version that never had the key refuses it")
                .to_string();
            assert!(
                refused.contains(&format!("`{key}`"))
                    && refused.contains(&format!("schema {arrived} key")),
                "schema {version} did not refuse `{key}` by its name: {refused}"
            );
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
    let mut zero = serde_json::Map::new();
    zero.insert("schema_version".into(), json!(at));
    zero.insert(spelled("config_keys", "timeout"), json!(0));
    let refused = serde_json::from_value::<LaunchConfig>(Value::Object(zero))
        .expect_err("a timeout of zero is refused")
        .to_string();
    assert!(refused.contains("zero"), "{refused}");
    assert_eq!(
        hook["default_timeout_seconds"].as_u64(),
        Some(DEFAULT_DISPATCH_ENV_HOOK_TIMEOUT_SECONDS.get()),
        "the block states a different shipped timeout than the code carries"
    );

    // The block agrees with itself and with the prose: the document it shows is
    // the one the prose states, the hook's name is what `ONEPIPELINE_HOOK` says
    // and the stem of its log, and the outcome a refusal settles under is one
    // the contract already names.
    let stdout = &hook["stdout"];
    assert_eq!(stdout["version"], json!(1));
    let fields: BTreeSet<&str> = stdout
        .as_object()
        .expect("the document is an object")
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(fields, BTreeSet::from(["version", "env"]));
    for (name, value) in stdout["env"].as_object().expect("`env` is an object") {
        assert!(
            value.is_string(),
            "`env.{name}` is not a string in the block"
        );
    }
    let name = hook["hook"].as_str().expect("the block names the hook");
    assert_eq!(
        hook["log"].as_str(),
        Some(format!("hooks/{name}.log").as_str())
    );
    assert!(
        CONTRACT.contains(&format!("`ONEPIPELINE_HOOK={name}`")),
        "the prose does not say what ONEPIPELINE_HOOK says"
    );
    let environment: Vec<String> = serde_json::from_value(hook["environment"].clone())
        .expect("the block names the hook's environment");
    let tokens = backticked();
    for variable in &environment {
        assert!(
            tokens.contains(variable),
            "the contract's prose does not name `{variable}`, which the block says a hook is given"
        );
    }
    let endings: Vec<String> =
        serde_json::from_value(hook["endings"].clone()).expect("the block names the endings");
    assert_eq!(endings, ["exit", "timeout", "could-not-start", "malformed"]);
    // The outcome word is the engine's own and private, so it is held to the
    // contract's own closed list of them rather than imported: the prose that
    // names every outcome a node settles under names this one already.
    let outcome = hook["refusal_outcome"]
        .as_str()
        .expect("the block names the outcome a refused launch settles under");
    assert_eq!(outcome, "infrastructure-failure");
    assert!(
        tokens.contains(outcome),
        "a refused launch settles under a word the contract does not already name"
    );

    // The README is a **second copy** of the operator-facing half, held to the
    // block as the run-end hooks' is.
    let readme = std::fs::read_to_string(repo_root().join("README.md")).expect("the README ships");
    let prose = readme.split_whitespace().collect::<Vec<_>>().join(" ");
    for group in ["flags", "config_keys"] {
        for which in ["command", "timeout"] {
            let named = spelled(group, which);
            assert!(
                prose.contains(&named),
                "the README does not name the dispatch-env hook's {group} `{named}`"
            );
        }
    }
    for variable in &environment {
        assert!(
            prose.contains(variable.as_str()),
            "the README does not name `{variable}`, which the hook is given"
        );
    }
    let log = hook["log"].as_str().expect("the block names the log");
    assert!(
        prose.contains(log),
        "the README does not say the hook's stderr is kept in `{log}`"
    );
    assert_eq!(
        DEFAULT_DISPATCH_ENV_HOOK_TIMEOUT_SECONDS.get(),
        60,
        "the README's shipped timeout is written in words; move them with the constant"
    );
    for promise in [
        "sixty seconds when unnamed, zero refused",
        "for that one child launch only",
        "no value it prints is written anywhere the run keeps",
        "Naming no hook dispatches exactly as before",
    ] {
        assert!(
            prose.contains(promise),
            "the README no longer states that {promise}"
        );
    }
}

/// The write-back's refusal rule this build carries **beyond** the contract.
///
/// The contract says write-back is "retried off the reconcile loop" and nothing
/// narrower, so entry 72 is the only place the narrowing is written down — and a
/// divergence nothing gates quietly stops being true. The entry's own block is the
/// source: the class that stops the timer and the calls whose failures it classifies
/// are each the constant the code carries, and the classifier it names is the store's
/// own, which `writeback::tests` holds the worker to. The contract's own sentence is
/// held too, because it is approved as written and this entry is a proposal against it
/// rather than an edit of it.
#[test]
fn the_writeback_refusal_rule_is_what_the_divergence_record_names() {
    let block = divergence_block("72.");
    let rule = &block["failure"];
    assert_eq!(
        rule["stops_the_timer"].as_str(),
        Some(WRITEBACK_REFUSED_CLASS),
        "entry 72 names a different class than the one that stops the retry timer"
    );
    assert_eq!(
        rule["commands"],
        json!(WRITEBACK_CLASSIFIED_COMMANDS),
        "entry 72 names different calls than the worker classifies"
    );
    assert_eq!(
        rule["targeted_writes"],
        json!(WRITEBACK_TARGETED_WRITES),
        "entry 72 names different targeted writes than the worker classifies"
    );
    for write in WRITEBACK_TARGETED_WRITES {
        assert_eq!(
            serde_json::to_value(write)
                .ok()
                .and_then(|word| serde_json::from_value::<StoreCall>(word).ok())
                .map(|call| serde_json::to_value(call).expect("a call serializes")),
            Some(json!(write)),
            "entry 72's targeted write '{write}' is not a store call the record counts"
        );
    }
    assert_eq!(
        rule["classified_by"].as_str(),
        Some("onetaskgraph_core::classify"),
        "entry 72 names a classifier other than the store's own"
    );
    assert_eq!(
        rule["empty_show"]["class"].as_str(),
        Some(WRITEBACK_REFUSED_CLASS),
        "entry 72 classes an empty show otherwise than the worker does"
    );
    for answer in ["partial_answer", "delivered"] {
        assert_eq!(
            rule[answer]["refused_when"].as_str(),
            Some("every"),
            "entry 72 states a {answer} is refused on something other than every entry"
        );
    }

    let contract =
        std::fs::read_to_string(repo_root().join("docs/contract.md")).expect("the contract reads");
    assert!(
        contract.contains("Write-back is best effort and retried off the reconcile loop"),
        "the sentence entry 72 proposes to narrow is no longer the contract's"
    );
}

/// The JSON type one written value is, in the words entry 73's `fields` use.
fn json_type(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(number) if number.is_u64() || number.is_i64() => "integer",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

/// A count of calls, which the record never names as zero.
fn count(calls: u64) -> std::num::NonZeroU64 {
    std::num::NonZeroU64::new(calls).expect("a count the record names is not zero")
}

/// The write-back's projection record and member copy this build carries **beyond** the
/// contract.
///
/// The contract says every accepted edit updates the project's tasks and names no record of
/// it, so entry 73 is the only place either is written down — and a divergence nothing gates
/// quietly stops being true. The entry's own block is the source: the two paths and the release
/// are the constants the worker writes and compares by, the member projection's reads are the
/// commands it runs, and every field, type and admitted value of the record is held against the
/// record type on each shape of line it writes, with the entry's example read and written back
/// unchanged.
#[test]
fn the_writeback_projection_record_is_what_the_divergence_record_names() {
    let block = divergence_block("73.");
    let projection = &block["projection"];
    let member = &block["member_projection"];

    assert_eq!(
        projection["record"].as_str(),
        Some(format!("<run dir>/{WRITEBACK_PROJECTIONS_FILE}").as_str()),
        "entry 73 names a different record than the worker appends to"
    );
    // The store record an engine that drove the binary kept is neither read nor written.
    assert_eq!(block["retired"]["read"], json!(false));
    assert_eq!(block["retired"]["written"], json!(false));
    assert_eq!(
        member["reads"],
        json!([WRITEBACK_CLASSIFIED_COMMANDS[0], WRITEBACK_MEMBER_READ]),
        "entry 73 names other reads for a member projection than the worker runs"
    );
    assert_eq!(
        member["never_reads"],
        json!([serde_json::to_value(StoreCall::TaskList).expect("a call serializes")]),
        "entry 73 no longer says a member projection runs no page of tasks"
    );
    let call = |named: StoreCall| serde_json::to_value(named).expect("a call serializes");
    assert_eq!(
        member["existing_item"]["call"],
        call(StoreCall::TaskUpdate),
        "entry 73 names another call for a change to an existing item"
    );
    assert_eq!(
        member["created_item"]["call"],
        call(StoreCall::ProjectCopy),
        "entry 73 names another call for creating an item"
    );
    assert_eq!(
        member["project_keys"]["call"],
        call(StoreCall::ProjectMetadataSet),
        "entry 73 names another call for an engine-owned project key"
    );
    assert_eq!(
        json!([
            call(StoreCall::TaskUpdate),
            call(StoreCall::ProjectMetadataSet)
        ]),
        json!(WRITEBACK_TARGETED_WRITES),
        "the targeted writes the worker classifies are not the calls the record counts"
    );
    assert!(
        !WRITEBACK_CLASSIFIED_COMMANDS.contains(&"task-list"),
        "the worker still names a page of tasks among the calls an attempt makes"
    );

    // The example is one line of the record, and written back it is the same line.
    let example = &projection["example"];
    let record: ProjectionRecord = serde_json::from_value(example.clone())
        .unwrap_or_else(|error| panic!("entry 73's example is not a record: {error}"));
    assert_eq!(
        serde_json::to_value(&record).expect("a record serializes"),
        *example,
        "entry 73's example does not write back as itself"
    );

    // Every shape of line the worker writes: a member copy that landed, a whole one that failed
    // with the store's class, and one that landed with no report read.
    let lines = [
        record.clone(),
        ProjectionRecord {
            scope: ProjectionScope::Whole(WholeBecause::AfterFailure),
            ended: ProjectionEnded::Failed {
                classified: Some(ProjectionFailure {
                    class: FailureClass::Refused,
                    kind: "stale-origin".to_owned(),
                }),
                reason: "copy exited 1: the store's own words".to_owned(),
            },
            ..record.clone()
        },
        ProjectionRecord {
            scope: ProjectionScope::Whole(WholeBecause::First),
            ended: ProjectionEnded::Projected {
                actions: None,
                spent: None,
            },
            ..record.clone()
        },
        ProjectionRecord {
            scope: ProjectionScope::Whole(WholeBecause::StoreLacksMembers),
            ended: ProjectionEnded::Failed {
                classified: None,
                reason: "project-copy exceeded 60 seconds".to_owned(),
            },
            ..record.clone()
        },
        // A partial copy: the deliverer's own write landed and a ticket it delivers did not.
        ProjectionRecord {
            scope: ProjectionScope::Whole(WholeBecause::First),
            ended: ProjectionEnded::Failed {
                classified: Some(ProjectionFailure {
                    class: FailureClass::Transient,
                    kind: "unavailable".to_owned(),
                }),
                reason: "the copy landed, but the store could not keep every delivered ticket \
                         in step"
                    .to_owned(),
            },
            delivered: vec![json!({
                "ticket": "tickets:t/one", "deliverer": "plans:p/a", "outcome": "failed",
                "from": "queued",
                "failure": {"class": "transient", "kind": "unavailable", "source": "tickets",
                            "message": "cannot write", "retry_after_seconds": null}
            })
            .as_object()
            .cloned()
            .expect("a delivered entry is an object")],
            ..record.clone()
        },
        // A line counting targeted updates beside the copy creating an item:
        // `updated_fields` beside the `task-update` calls that wrote them.
        ProjectionRecord {
            calls: Some(
                ProjectionCalls::new(
                    std::collections::BTreeMap::from([
                        (StoreCall::TaskUpdate, count(2)),
                        (StoreCall::ProjectCopy, count(1)),
                    ]),
                    Some(std::collections::BTreeMap::from([
                        (UpdatedField::Status, count(2)),
                        (UpdatedField::Metadata, count(1)),
                    ])),
                )
                .expect("fields beside the task-update calls that wrote them"),
            ),
            ..record.clone()
        },
    ];
    let fields = projection["fields"]
        .as_object()
        .expect("entry 73 names the record's fields");
    // A field the entry says a line leaves off under a condition is the one kind of key a line
    // may lack; every other key is on every line.
    let always: BTreeSet<&String> = fields
        .iter()
        .filter(|(_, field)| field["omitted_when"].is_null())
        .map(|(name, _)| name)
        .collect();
    let mut written_keys: BTreeSet<String> = BTreeSet::new();
    let mut written_words: std::collections::BTreeMap<String, BTreeSet<String>> =
        std::collections::BTreeMap::new();
    for line in &lines {
        let written = serde_json::to_value(line).expect("a record serializes");
        let written = written.as_object().expect("a record is one object");
        let keys: BTreeSet<&String> = written.keys().collect();
        assert!(
            always.is_subset(&keys) && keys.iter().all(|key| fields.contains_key(*key)),
            "the record writes other keys than entry 73 names: {keys:?}"
        );
        written_keys.extend(written.keys().cloned());
        if line.delivered.is_empty() {
            assert!(
                !written.contains_key("delivered"),
                "a line that reached no ticket wrote `delivered`: {written:?}"
            );
        }
        for (name, field) in fields {
            let Some(value) = written.get(name) else {
                continue;
            };
            let types: Vec<&str> = match &field["type"] {
                Value::String(one) => vec![one.as_str()],
                Value::Array(several) => several.iter().filter_map(Value::as_str).collect(),
                other => panic!("entry 73 types `{name}` as {other}"),
            };
            assert!(
                types.contains(&json_type(value)),
                "`{name}` is written as {} where entry 73 types it {types:?}: {value}",
                json_type(value)
            );
            if let (Some(admitted), Some(word)) = (field["values"].as_array(), value.as_str()) {
                assert!(
                    admitted.contains(&json!(word)),
                    "`{name}` is written as `{word}`, which entry 73 does not admit"
                );
                written_words
                    .entry(name.clone())
                    .or_default()
                    .insert(word.to_owned());
            }
            if let (Some(members), Some(object)) = (field["members"].as_array(), value.as_object())
            {
                assert_eq!(
                    object.keys().map(String::as_str).collect::<BTreeSet<_>>(),
                    members
                        .iter()
                        .filter_map(Value::as_str)
                        .collect::<BTreeSet<_>>(),
                    "`{name}` is written with other members than entry 73 names"
                );
            }
        }
    }
    assert_eq!(
        written_keys.iter().collect::<BTreeSet<_>>(),
        fields.keys().collect::<BTreeSet<_>>(),
        "a key entry 73 names is written on no shape of line"
    );
    // And every word entry 73 admits for the scope, the outcome and the reasons is one the
    // record writes — asked of the serializer rather than restated.
    for name in ["scope", "outcome"] {
        let admitted: BTreeSet<String> = serde_json::from_value(fields[name]["values"].clone())
            .expect("entry 73 lists the words");
        assert_eq!(
            written_words.get(name),
            Some(&admitted),
            "entry 73 admits other `{name}` words than the record writes"
        );
    }
    let because: BTreeSet<String> = [
        WholeBecause::First,
        WholeBecause::AfterFailure,
        WholeBecause::StoreLacksMembers,
    ]
    .into_iter()
    .map(|reason| {
        serde_json::to_value(reason)
            .ok()
            .and_then(|word| word.as_str().map(str::to_owned))
            .expect("a reason is a word")
    })
    .collect();
    assert_eq!(
        serde_json::from_value::<BTreeSet<String>>(fields["whole_because"]["values"].clone())
            .expect("entry 73 lists the reasons"),
        because
    );
    let classes: BTreeSet<String> = [FailureClass::Refused, FailureClass::Transient]
        .into_iter()
        .map(|class| {
            serde_json::to_value(class)
                .ok()
                .and_then(|word| word.as_str().map(str::to_owned))
                .expect("a class is a word")
        })
        .collect();
    assert_eq!(
        serde_json::from_value::<BTreeSet<String>>(fields["class"]["values"].clone())
            .expect("entry 73 lists the classes"),
        classes
    );
    assert_eq!(
        fields["actions"]["members"],
        json!(serde_json::to_value(ProjectionActions::default())
            .expect("counts serialize")
            .as_object()
            .expect("an object")
            .keys()
            .collect::<Vec<_>>())
    );

    // A line saying a contradiction, or naming a key the entry does not, is refused.
    for (contradiction, patch) in [
        (
            "a member copy with a reason to be whole",
            json!({"whole_because": "first"}),
        ),
        ("a whole copy with no reason", json!({"scope": "whole"})),
        (
            "a landed attempt with a failure's reason",
            json!({"reason": "it failed"}),
        ),
        (
            "a failed attempt with a copy report",
            json!({"outcome": "failed", "reason": "it failed"}),
        ),
        (
            "a failed attempt with no reason",
            json!({"outcome": "failed", "actions": null, "spent": null}),
        ),
        (
            "a class without its kind",
            json!({"outcome": "failed", "reason": "it failed", "actions": null, "spent": null,
                   "class": "refused"}),
        ),
        ("a key the entry does not name", json!({"cost": 94})),
        ("a start that is not a time", json!({"at": "yesterday"})),
        (
            "a start that is not UTC",
            json!({"at": "2026-09-13T12:00:00+02:00"}),
        ),
        (
            "a project that is not a qualified id",
            json!({"project": "writeback-quota-plan"}),
        ),
        ("an item with no node id", json!({"items": [""]})),
    ] {
        let mut line = example.clone();
        for (key, value) in patch.as_object().expect("a patch") {
            line[key] = value.clone();
        }
        assert!(
            serde_json::from_value::<ProjectionRecord>(line.clone()).is_err(),
            "{contradiction} was read as a record: {line}"
        );
    }

    // The record's schema version: the constant the worker writes is the one the entry names,
    // and both golden lines are written at it.
    let schema = &projection["schema"];
    let current = onepipeline::cli::WRITEBACK_PROJECTIONS_SCHEMA_VERSION;
    assert_eq!(
        schema["current"].as_u64(),
        Some(u64::from(current)),
        "entry 73 names a different current schema version than the worker writes"
    );
    assert_eq!(schema["read"], json!([1, 2, 3, current]));
    assert_eq!(schema["absent_means"], json!(1));
    assert_eq!(schema["added_at_2"], json!(["delivered"]));
    assert_eq!(schema["added_at_3"], json!(["actions.reopened"]));
    assert_eq!(schema["added_at_4"], json!(["calls", "updated_fields"]));
    assert_eq!(schema["earlier_written_back_at"], json!(3));
    // The closed sets `calls` and `updated_fields` are keyed by are the record's own words.
    let words = |values: Vec<Value>| -> BTreeSet<String> {
        values
            .into_iter()
            .map(|word| word.as_str().expect("a word").to_owned())
            .collect()
    };
    assert_eq!(
        serde_json::from_value::<BTreeSet<String>>(fields["calls"]["keys"].clone())
            .expect("entry 73 names the calls"),
        words(
            [
                StoreCall::ProjectShow,
                StoreCall::TaskList,
                StoreCall::TaskShow,
                StoreCall::ProjectCopy,
                StoreCall::TaskUpdate,
                StoreCall::ProjectMetadataSet,
            ]
            .into_iter()
            .map(|call| serde_json::to_value(call).expect("a call serializes"))
            .collect()
        )
    );
    assert_eq!(
        serde_json::from_value::<BTreeSet<String>>(fields["updated_fields"]["keys"].clone())
            .expect("entry 73 names the fields"),
        words(
            [
                UpdatedField::Title,
                UpdatedField::Content,
                UpdatedField::Status,
                UpdatedField::Priority,
                UpdatedField::Metadata,
                UpdatedField::Delivers,
                UpdatedField::DependsOn,
            ]
            .into_iter()
            .map(|field| serde_json::to_value(field).expect("a field serializes"))
            .collect()
        )
    );
    // Fields no update wrote cannot be built, as they cannot be read.
    assert!(
        ProjectionCalls::new(
            std::collections::BTreeMap::from([(StoreCall::ProjectCopy, count(1))]),
            Some(std::collections::BTreeMap::from([(
                UpdatedField::Status,
                count(1)
            )])),
        )
        .is_err(),
        "a record could say fields were written by no task-update call"
    );
    assert!(
        ProjectionCalls::new(
            std::collections::BTreeMap::from([(StoreCall::TaskUpdate, count(1))]),
            None,
        )
        .is_err(),
        "a record could say a task-update was made and not what it wrote"
    );
    // Every golden line is `members` and counts its calls, and none reads a page of tasks.
    for golden in [example, &projection["example_delivered"]] {
        assert_eq!(golden["scope"], "members", "{golden}");
        assert!(golden["calls"].is_object(), "{golden}");
        assert!(golden["calls"].get("task-list").is_none(), "{golden}");
    }
    let delivered_example = &projection["example_delivered"];
    for golden in [example, delivered_example] {
        assert_eq!(
            golden["schema_version"].as_u64(),
            Some(u64::from(current)),
            "a golden line of entry 73 is not at the current schema version: {golden}"
        );
    }

    // `delivered` round-trips verbatim — every member the store wrote, one this build never
    // names included — and a line that reached no ticket writes no `delivered` key at all.
    assert!(
        delivered_example["delivered"][0].get("pruned").is_some(),
        "the golden entry carries no member this build never names, so verbatim proves nothing"
    );
    let with_tickets: ProjectionRecord = serde_json::from_value(delivered_example.clone())
        .unwrap_or_else(|error| panic!("entry 73's delivered example is not a record: {error}"));
    assert_eq!(
        json!(with_tickets.delivered),
        delivered_example["delivered"],
        "the delivered entries were not kept verbatim"
    );
    assert_eq!(
        serde_json::to_value(&with_tickets).expect("a record serializes"),
        *delivered_example,
        "entry 73's delivered example does not write back as itself"
    );
    assert!(
        record.delivered.is_empty() && example.get("delivered").is_none(),
        "the plain golden line was meant to name no ticket"
    );
    assert!(
        serde_json::to_value(&record)
            .expect("a record serializes")
            .get("delivered")
            .is_none(),
        "a line that reached no ticket wrote a `delivered` key"
    );

    // The golden that reopened an item says so, or `reopened` on a golden proves nothing.
    assert_eq!(
        delivered_example["actions"]["reopened"],
        json!(1),
        "entry 73's delivered example counts no reopen, so the key's round trip is untested"
    );
    assert_eq!(example["actions"]["reopened"], json!(0));

    // A line an earlier build wrote names no version, no `delivered`, no `actions.reopened`
    // and no `calls`: it still reads, as version 1, and is written back at version 3 — the last
    // that counted no calls — with `reopened` read as zero. Version 2 and 3 lines — `delivered`
    // allowed, `reopened` at 3, still no `calls` — read the same way.
    let mut older_actions = example["actions"].clone();
    older_actions
        .as_object_mut()
        .expect("actions is an object")
        .remove("reopened");
    let without_calls = |line: &Value| {
        let mut line = line.clone();
        let object = line.as_object_mut().expect("a line is an object");
        object.remove("calls");
        object.remove("updated_fields");
        line
    };
    let mut unversioned = without_calls(example);
    unversioned
        .as_object_mut()
        .expect("a line is an object")
        .remove("schema_version");
    unversioned["actions"] = older_actions.clone();
    let older: ProjectionRecord = serde_json::from_value(unversioned)
        .unwrap_or_else(|error| panic!("a version 1 line did not read: {error}"));
    let mut expected = without_calls(example);
    expected["schema_version"] = json!(3);
    assert_eq!(
        serde_json::to_value(&older).expect("a record serializes"),
        expected,
        "a version 1 line was not written back at version 3"
    );
    let mut second = without_calls(delivered_example);
    second["schema_version"] = json!(2);
    second["actions"] = delivered_example["actions"].clone();
    second["actions"]
        .as_object_mut()
        .expect("actions is an object")
        .remove("reopened");
    let second: ProjectionRecord = serde_json::from_value(second)
        .unwrap_or_else(|error| panic!("a version 2 line did not read: {error}"));
    let mut expected = without_calls(delivered_example);
    expected["schema_version"] = json!(3);
    expected["actions"]["reopened"] = json!(0);
    assert_eq!(
        serde_json::to_value(&second).expect("a record serializes"),
        expected,
        "a version 2 line was not written back at version 3 with `reopened` zero"
    );
    // A version 3 line — what the build before this one wrote, a whole copy included — reads
    // and writes back as itself.
    let mut third = without_calls(delivered_example);
    third["schema_version"] = json!(3);
    third["scope"] = json!("whole");
    third["whole_because"] = json!("after-failure");
    let read_third: ProjectionRecord = serde_json::from_value(third.clone())
        .unwrap_or_else(|error| panic!("a version 3 line did not read: {error}"));
    assert_eq!(
        serde_json::to_value(&read_third).expect("a record serializes"),
        third,
        "a version 3 line did not write back as itself"
    );
    for (refused, patch) in [
        (
            "a version 1 line naming `delivered`",
            json!({"schema_version": 1, "actions": older_actions, "calls": null,
                   "delivered": delivered_example["delivered"]}),
        ),
        // Refused by the key's own name rather than by what it holds: a line that names it
        // empty is still a version 1 line naming a key version 2 added, and reading it as
        // one that left the key off would let that shape through the boundary unremarked.
        (
            "a version 1 line naming an empty `delivered`",
            json!({"schema_version": 1, "actions": older_actions, "calls": null,
                   "delivered": []}),
        ),
        // The same, for the key version 3 added: named as zero is still named.
        (
            "a version 1 line naming `actions.reopened`",
            json!({"schema_version": 1, "calls": null}),
        ),
        (
            "a version 2 line naming `actions.reopened`",
            json!({"schema_version": 2, "calls": null}),
        ),
        (
            "a version 4 line naming `actions` without `reopened`",
            json!({"actions": older_actions}),
        ),
        (
            "a version 3 line naming `actions` without `reopened`",
            json!({"schema_version": 3, "actions": older_actions, "calls": null}),
        ),
        // The key version 4 added, named on an earlier line, is refused by its name.
        (
            "a version 3 line naming `calls`",
            json!({"schema_version": 3}),
        ),
        (
            "a version 3 line naming an empty `calls`",
            json!({"schema_version": 3, "calls": {}}),
        ),
        ("a version 4 line naming no `calls`", json!({"calls": null})),
        (
            "a version 4 line naming `updated_fields` without a `task-update` call",
            json!({"updated_fields": {"status": 1}}),
        ),
        (
            "a call the record does not name",
            json!({"calls": {"task-delete": 1}}),
        ),
        // An operation not called is left off, never counted zero.
        (
            "a task-update call beside no `updated_fields`",
            json!({"calls": {"task-update": 1}}),
        ),
        (
            "a call counted zero times",
            json!({"calls": {"project-show": 0}}),
        ),
        (
            "a field written on no item",
            json!({"calls": {"task-update": 1}, "updated_fields": {"status": 0}}),
        ),
        (
            "a version this build has never written",
            json!({"schema_version": current + 1}),
        ),
        ("version 0", json!({"schema_version": 0})),
    ] {
        // A `calls` patched to `null` is a line that leaves the key off; every other key is
        // written as the patch says. Each is patched onto a line that made no targeted update,
        // so a patch naming `updated_fields` is the only place it comes from.
        let mut line = without_calls(example);
        line["calls"] = json!({"project-copy": 1});
        for (key, value) in patch.as_object().expect("a patch") {
            if key == "calls" && value.is_null() {
                line.as_object_mut()
                    .expect("a line is an object")
                    .remove(key);
            } else {
                line[key] = value.clone();
            }
        }
        assert!(
            serde_json::from_value::<ProjectionRecord>(line.clone()).is_err(),
            "{refused} was read as a record: {line}"
        );
    }
    // A key version 4 added, named as `null`, is still named: refused on an earlier line by
    // its name, and refused on a version 4 line, which names `calls` as an object.
    for (refused, version, key) in [
        ("a version 3 line naming `calls` as null", 3, "calls"),
        ("a version 1 line naming `calls` as null", 1, "calls"),
        (
            "a version 3 line naming `updated_fields` as null",
            3,
            "updated_fields",
        ),
        ("a version 4 line naming `calls` as null", 4, "calls"),
        (
            "a version 4 line naming `updated_fields` as null",
            4,
            "updated_fields",
        ),
    ] {
        let mut line = without_calls(delivered_example);
        line["schema_version"] = json!(version);
        if version < 3 {
            line["actions"] = older_actions.clone();
            line.as_object_mut()
                .expect("a line is an object")
                .remove("delivered");
        }
        if version == 4 && key != "calls" {
            line["calls"] = json!({"project-show": 1});
        }
        line[key] = Value::Null;
        assert!(
            serde_json::from_value::<ProjectionRecord>(line.clone()).is_err(),
            "{refused} was read as a record: {line}"
        );
    }
}

/// The criterion check this build carries **beyond** the contract is exactly what
/// the divergence record proposes.
///
/// The contract is committed as approved and names none of it, so entry 47 is the
/// only place it is written down — and a divergence nothing gates quietly stops
/// being true. The kind is held against the enum that emits it — whose every kind the
/// contract's own list names since entry 159 — and the surface a mismatch is raised under against the
/// kinds this build parses: a check that started reporting under a kind no
/// reader recognises would be a finding nobody is handed.
#[test]
fn the_criterion_check_is_what_the_divergence_record_names() {
    let block = divergence_block("47.");

    let kinds: Vec<String> =
        serde_json::from_value(block["event_kinds"].clone()).expect("entry 47 names its kinds");
    assert!(!kinds.is_empty());
    for kind in &kinds {
        assert!(
            PipelineKind::from_wire(&EventKind(kind.clone())).is_some(),
            "`{kind}` is not a kind this crate emits"
        );
    }

    // A mismatch is a finding and not a kind of its own: the planner already has
    // one word for "something a watcher saw and decided you should know", and a
    // second would be a queue a reader has to learn to read.
    let raised = block["surface_kind"]
        .as_str()
        .expect("entry 47 names the surface a mismatch is raised under");
    let parsed: SurfaceKind = serde_json::from_value(json!(raised))
        .unwrap_or_else(|e| panic!("`{raised}` is a kind this build parses: {e}"));
    assert_eq!(parsed, SurfaceKind::finding());

    // Three answers, kept apart. The words themselves are private vocabulary and
    // are held against the enum that spells them by the module's own test; what
    // is checkable from out here is that the entry proposes three distinct ones
    // rather than folding "could not read it" into "it disagreed".
    let answers: BTreeSet<String> =
        serde_json::from_value(block["answers"].clone()).expect("entry 47 names its answers");
    assert_eq!(
        answers,
        ["match", "mismatch", "unread"]
            .into_iter()
            .map(str::to_string)
            .collect::<BTreeSet<String>>(),
        "entry 47 no longer keeps a file it could not read apart from one that disagreed"
    );
}

#[test]
fn every_op_deserializes_with_the_fields_the_protocol_requires() {
    let envelopes: Vec<(&str, Value)> = vec![
        ("add", json!({"op": "add", "node": {"id": "new"}})),
        (
            "drop",
            json!({"op": "drop", "id": "slow", "dependents": "detach"}),
        ),
        (
            "reparent",
            json!({"op": "reparent", "id": "pending", "deps": ["slow"]}),
        ),
        (
            "retry",
            json!({"op": "retry", "id": "failed", "node": {"id": "retry"}}),
        ),
        ("cancel", json!({"op": "cancel", "id": "sweep"})),
        (
            "requeue",
            json!({"op": "requeue", "id": "sweep", "amend": {"max_turns": 32}}),
        ),
        ("attest", json!({"op": "attest", "ref": "approve"})),
        (
            "complete",
            json!({"op": "complete", "reason": "closeout verified"}),
        ),
    ];
    let seen: Vec<&str> = envelopes.iter().map(|(op, _)| *op).collect();
    assert_eq!(
        seen,
        contract_ops_this_build_accepts(),
        "every op the contract lists and this build still accepts is exercised, in order"
    );

    for (op, value) in &envelopes {
        let edit: Edit = serde_json::from_value(value.clone())
            .unwrap_or_else(|e| panic!("`{op}` deserializes: {e}"));
        assert_eq!(
            &op_of(&edit),
            op,
            "`{op}` deserialized into another variant"
        );
        let again = serde_json::to_value(&edit).expect("serializes");
        assert_eq!(&again, value, "`{op}` round-trips unchanged");
    }
}

/// The two axes the survivor carries, the defaults it omits, and the third
/// delivery value that is gone — as divergence entry 60 declares them.
///
/// The contract is committed as approved and still describes `context` with
/// `deliver: auto|live|next`; entry 60 is the proposal that replaces that
/// paragraph, so what this build does is asserted from the entry rather than by
/// editing the document to match the code. Both directions: a build that grows a
/// field or a value the entry does not name fails here as loudly as one that
/// drops one it does.
#[test]
fn a_note_carries_two_axes_and_the_defaults_entry_60_declares() {
    let prose = CONTRACT.split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(
        prose.contains("`deliver: auto|live|next`, defaulting to `auto`"),
        "the contract's `context` paragraph moved; entry 60 names the sentence it replaces"
    );

    let block = divergence_block("60.");
    let deliver = &block["deliver"];
    let values: Vec<String> =
        serde_json::from_value(deliver["values"].clone()).expect("entry 60 names them");
    let default = deliver["default"]
        .as_str()
        .expect("entry 60 names the default");
    let gone = deliver["gone"]
        .as_str()
        .expect("entry 60 names what is gone");
    let persists = block["persist"]["default"]
        .as_bool()
        .expect("entry 60 names `persist`'s default");

    let note = |extra: Value| {
        let mut value =
            json!({"op": "note", "id": "slow", "addressee": "worker", "text": "the fix landed"});
        for (key, field) in extra.as_object().expect("an object") {
            value[key] = field.clone();
        }
        serde_json::from_value::<Edit>(value).expect("the note parses")
    };

    // Every value the entry names is one the wire accepts, and each is a
    // different command from the others.
    let spelled: Vec<Edit> = values
        .iter()
        .map(|value| note(json!({"deliver": value})))
        .collect();
    assert_eq!(spelled.len(), 2, "entry 60 names two delivery values");
    assert_ne!(spelled[0], spelled[1]);

    // The defaults a caller gets by omitting both fields are the ones the entry
    // names, and they are omitted again when the note is re-serialized.
    let bare = note(json!({}));
    assert_eq!(
        bare,
        note(json!({"deliver": default, "persist": persists})),
        "a note that says nothing about either axis is not the declared default"
    );
    assert_eq!(
        serde_json::to_value(&bare).expect("serializes"),
        json!({"op": "note", "id": "slow", "addressee": "worker", "text": "the fix landed"}),
        "a note carrying the defaults writes them out"
    );
    // And the non-defaults are written, so a re-serialized note says what it is.
    let other = values
        .iter()
        .find(|value| value.as_str() != default)
        .expect("entry 60 names a second value");
    assert_eq!(
        serde_json::to_value(note(json!({"deliver": other, "persist": !persists})))
            .expect("serializes"),
        json!({
            "op": "note", "id": "slow", "addressee": "worker", "text": "the fix landed",
            "deliver": other, "persist": !persists
        })
    );

    // The value that named a combination of both axes is gone, refused by the
    // same rule any other unknown value is — and its meaning has an exact
    // spelling in the two fields.
    let err = serde_json::from_value::<Edit>(
        json!({"op": "note", "id": "slow", "addressee": "worker", "text": "n", "deliver": gone}),
    )
    .expect_err("the removed delivery value is refused");
    assert!(err.to_string().contains(gone), "the error names it: {err}");
    let was_auto = block["combinations"]
        .as_array()
        .expect("entry 60 names the four combinations")
        .iter()
        .find(|one| one["default"] == json!(true))
        .expect("one of them is the default");
    assert_eq!(
        note(json!({"deliver": was_auto["deliver"], "persist": was_auto["persist"]})),
        bare,
        "the combination entry 60 calls the default is not what a bare note carries"
    );
    assert_eq!(block["combinations"].as_array().expect("an array").len(), 4);
}

#[test]
fn drop_must_state_the_dependents_fate() {
    let err = serde_json::from_value::<Edit>(json!({"op": "drop", "id": "slow"}))
        .expect_err("`dependents` is required");
    assert!(
        err.to_string().contains("dependents"),
        "the error names it: {err}"
    );

    assert_ne!(Dependents::Drop, Dependents::Detach);
    assert!(CONTRACT.contains("drop"));
}

#[test]
fn an_unknown_op_is_refused_rather_than_ignored() {
    let err = serde_json::from_value::<Edit>(json!({"op": "rewrite", "id": "x"}))
        .expect_err("an op outside the protocol is refused");
    assert!(
        err.to_string().contains("rewrite"),
        "the error names it: {err}"
    );
}

#[test]
fn a_command_only_envelope_and_a_verdict_envelope_are_both_replies() {
    let commands_only: Reply = serde_json::from_value(json!({
        "version": 1,
        "commands": [{"op": "attest", "ref": "approve"}]
    }))
    .expect("a command-only envelope parses");
    assert_eq!(commands_only.version, Some(1));
    assert_eq!(commands_only.commands.len(), 1);
    assert_eq!(commands_only.completion, None);

    let both: Reply = serde_json::from_value(json!({
        "completion": false,
        "message": "apply the replacement and continue",
        "reason": "the failed node is retryable",
        "version": 1,
        "commands": [{"op": "retry", "id": "failed", "node": {"id": "retry", "expects_no_diff": true}}]
    }))
    .expect("commands may accompany a legacy verdict");
    assert_eq!(both.completion, Some(false));
    assert_eq!(both.commands.len(), 1);

    let legacy: Reply = serde_json::from_value(json!({"completion": true, "reason": "done"}))
        .expect("a legacy verdict alone parses");
    assert!(legacy.commands.is_empty());

    assert!(CONTRACT.contains(r#"{"version": 1, "commands": [...]}"#));
}

/// The halves the contract routes a reply by, as the wire shape declares them.
///
/// A pending surface is answered by a **verdict half** and nothing else, so the
/// three fields it is spelled with are what tells the two readers' envelopes
/// apart — and a commands-only envelope declares none of them. No addressing
/// field was minted for this: the discrimination is already in the wire shape,
/// which is what this asserts, alongside the routing the document states.
#[test]
fn a_reply_declares_the_halves_the_contract_routes_it_by() {
    let read = |value: Value| serde_json::from_value::<Reply>(value).expect("the envelope parses");

    let commands_only = read(json!({
        "version": 1,
        "commands": [
            {"op": "note", "id": "plan", "addressee": "worker", "text": "the scope changed"}
        ]
    }));
    assert_eq!(commands_only.completion, None);
    assert_eq!(commands_only.message, None);
    assert_eq!(commands_only.reason, None);
    assert_eq!(commands_only.commands.len(), 1);

    for (half, value) in [
        ("completion", json!({"completion": false})),
        ("message", json!({"message": "keep going"})),
        ("reason", json!({"reason": "keep going"})),
    ] {
        let alone = read(value);
        assert!(
            alone.completion.is_some() || alone.message.is_some() || alone.reason.is_some(),
            "`{half}` alone declares no verdict half"
        );
        assert!(
            alone.commands.is_empty(),
            "`{half}` alone declares a commands half"
        );
    }

    let both = read(json!({
        "completion": false,
        "reason": "retry it",
        "version": 1,
        "commands": [{"op": "cancel", "id": "slow"}]
    }));
    assert_eq!(both.reason.as_deref(), Some("retry it"));
    assert_eq!(both.commands.len(), 1);

    assert!(
        CONTRACT.contains(
            "**A reply is routed by the halves it carries, never by which reader reaches the \
             queue first.**"
        ),
        "the contract no longer states that a reply is routed by its halves"
    );
    assert!(
        CONTRACT.contains(
            "It answers a pending surface only when it carries a **verdict half** — \
             `completion`, `message`, or `reason`"
        ),
        "the contract no longer says which half answers a pending surface"
    );
    assert!(
        CONTRACT.contains(
            "belongs to the command path alone: it leaves the pending surface, and any reader \
             waiting there for a verdict, untouched"
        ),
        "the contract no longer says where a commands-only envelope goes"
    );
    assert!(
        CONTRACT.contains("One carrying both is delivered to both"),
        "the contract no longer says what an envelope carrying both halves does"
    );
    assert!(
        CONTRACT.contains("Neither reader advances the other's cursor"),
        "the contract no longer promises the two cursors stay apart"
    );
}

/// A reconciler finding that asks for a graph edit is answered by that edit.
///
/// The rule the channel paragraph adds beside "a graph edit answers no
/// question": a commands-only envelope still answers no *question*, and it
/// answers the finding whose text asked for it. Held here, beside the routing
/// rules it qualifies, and driven through the field it uses — `correlation`, on
/// the public surface record, which is where a stable key for a finding goes and
/// is why no wire shape moved for this.
#[test]
fn a_reconciler_finding_that_asks_for_an_edit_is_answered_by_that_edit() {
    for states in [
        "**A graph edit answers no *question*, and it answers the reconciler finding that asked \
         for it.**",
        "carries a **stable correlation**, derived from the finding's kind and the node it \
         concerns",
        "the run records against that correlation the op and the target node the finding asked \
         for, in its own state and not on the surface",
        "whether the reply carrying it was bound with `--correlation C` or bound to nothing, the \
         engine appends an answer for that correlation",
        "the finding leaves both what is waiting and what is pending",
        "A committed edit that is not the one the finding asked for answers nothing",
        "a finding an earlier reply already answered is not answered twice",
        "A question an **earlier** reply answered is still not one a verdict can name",
        "The one reply that is not refused for naming an answered question is the reply that \
         answered it",
        "a verdict carrying none of them, or one whose edit was turned away, is refused \
         exactly as it was, as is a correlation no question ever carried.",
    ] {
        assert!(
            CONTRACT.contains(states),
            "the contract no longer states: {states}"
        );
    }

    // And the entry that describes the finding kind says what the rule means for
    // the one finding the reconciler raises under it. Read with its wrapping
    // collapsed, so a reflowed paragraph is still the same statement.
    let record = std::fs::read_to_string(repo_root().join("docs/contract-divergences.md"))
        .expect("the divergence record ships");
    let record = record.split_whitespace().collect::<Vec<_>>().join(" ");
    for states in [
        "**Beside it, and not a divergence: a finding that asks for an edit is answered by that edit.**",
        "The op and target node it asked for are recorded against that correlation in the run's own directory",
        "from the attempt as well, for a kind that can recur per attempt, which this one is not",
        "the commit of that edit appends the answer — on either writer of the graph, bound by `--correlation` or not",
        "A graph edit still answers no *question*: what it answers is the finding that asked for it",
    ] {
        assert!(
            record.contains(states),
            "the divergence record no longer states: {states}"
        );
    }

    // The key a finding is raised under is a value of the field the surface
    // record already declares, written and read as the correlation it is — and a
    // surface raised without one still serialises without the field.
    let raised = json!({
        "id": 4,
        "kind": "finding",
        "message": "node 'service' did not converge on its conflict with the base: the worker was dispatched into the conflict with the base 3 times, handed the unmerged merge to conclude each time, and did not conclude it before the node's publication budget was spent.\nUnmerged paths on the last attempt: `service.md`. Branch: onevcs/service.\nonevcs: sync conflict: service.md still unmerged\nDecide how the node goes on: answer this with a `retry` of 'service', with an amended task where the resolution needs direction the worker did not have — the replacement continues the same branch and is dispatched into the conflict again.",
        "source": "reconciler",
        "blocking": true,
        "queued_at": 1,
        "workstream": "service",
        "correlation": "finding.session-conflict.service.0a1b2c3d4e5f",
    });
    let finding: Surface = serde_json::from_value(raised.clone()).expect("the finding parses");
    assert_eq!(
        finding
            .correlation
            .as_ref()
            .map(std::string::ToString::to_string)
            .as_deref(),
        Some("finding.session-conflict.service.0a1b2c3d4e5f")
    );
    assert_eq!(
        serde_json::to_value(&finding).expect("it serialises"),
        raised,
        "a finding raised under a stable key did not round-trip unchanged"
    );

    let mut reported = finding;
    reported.correlation = None;
    assert!(
        !serde_json::to_value(&reported)
            .expect("it serialises")
            .as_object()
            .expect("a surface is an object")
            .contains_key("correlation"),
        "a surface raised under no key writes the field anyway"
    );
}

/// The six endings the verbs paragraph names for a watch are this build's
/// `WatchEnding`, each exiting the status the paragraph pairs it with, and the
/// default `until` it names is the one the binary gives a caller who names none.
///
/// Divergence 99 adopted the sentence; a variant added, dropped or renumbered in
/// the code and left standing in the contract fails here.
#[test]
fn the_watch_endings_the_contract_names_are_the_ones_this_build_returns() {
    use onepipeline::cli::{WatchUntil, DEFAULT_WATCH_UNTIL};
    use onepipeline::verbs::WatchEnding;

    let contract = CONTRACT.split_whitespace().collect::<Vec<_>>().join(" ");
    let endings = [
        ("Settled", WatchEnding::Settled),
        ("NothingDriving", WatchEnding::NothingDriving),
        ("SurfaceWaiting", WatchEnding::SurfaceWaiting),
        ("Elapsed", WatchEnding::Elapsed),
        ("NodeSettled(node)", WatchEnding::NodeSettled("node".into())),
        ("RunChanged", WatchEnding::RunChanged),
    ];
    let named = endings
        .iter()
        .map(|(name, _)| format!("`{name}`"))
        .collect::<Vec<_>>();
    let codes = endings
        .iter()
        .map(|(_, ending)| format!("`{}`", ending.exit_code()))
        .collect::<Vec<_>>();
    let sentence = format!(
        "a `WatchEnding` is {} or {}, exiting {} and {}",
        named[..named.len() - 1].join(", "),
        named[named.len() - 1],
        codes[..codes.len() - 1].join(", "),
        codes[codes.len() - 1]
    );
    assert!(
        contract.contains(&sentence),
        "the contract does not state the endings this build returns: {sentence}"
    );
    assert_eq!(WatchEnding::RunChanged.exit_code(), EXIT_RUN_CHANGED);
    // Every variant is in the list above: a match with no wildcard arm is what
    // makes a variant added to the code fail to compile here.
    for (_, ending) in &endings {
        match ending {
            WatchEnding::Settled
            | WatchEnding::NothingDriving
            | WatchEnding::SurfaceWaiting
            | WatchEnding::Elapsed
            | WatchEnding::NodeSettled(_)
            | WatchEnding::RunChanged => {}
        }
    }
    assert_eq!(
        DEFAULT_WATCH_UNTIL,
        [WatchUntil::Surface, WatchUntil::NodeSettled]
    );
    assert!(contract.contains("an empty `until` is the default set, `surface` and `node-settled`"));
}

/// A decision about a node a committed edit took out of the graph is
/// discharged by that edit.
///
/// The Channel paragraph's sentence divergence 96 adopted, and the entry's own
/// account of the two rulings behind it, held beside the finding rule it
/// extends. Nothing on the wire moves for it: the answer is a reply bound to the
/// surface's correlation and the mark is the `abandoned` flag the surface record
/// already declares, which this round-trips.
#[test]
fn a_decision_about_a_removed_node_is_discharged_by_that_edit() {
    let contract = CONTRACT.split_whitespace().collect::<Vec<_>>().join(" ");
    for states in [
        "**A decision about a node a committed edit removed is discharged by that edit.**",
        "When a committed `retry` supersedes, or a `drop` removes, the node a standing blocking \
         surface names as its `workstream`, the same commit discharges that surface",
        "carrying that correlation and a `reason` naming the edit that removed the node",
        "one raised under no correlation is marked abandoned by its own id",
        "`status` no longer reports it and `watch --until surface` does not end on it once \
         `next` has consumed it",
        "a surface about a node still in the graph is never discharged this way",
        "its verdict is appended beside that answer rather than refused",
    ] {
        assert!(
            contract.contains(states),
            "the contract no longer states: {states}"
        );
    }

    let record = std::fs::read_to_string(repo_root().join("docs/contract-divergences.md"))
        .expect("the divergence record ships");
    let record = record.split_whitespace().collect::<Vec<_>>().join(" ");
    for states in [
        "## 96. A decision about a node a committed edit removed stayed pending for the life of \
         the run — RESOLVED",
        "**Ruling: when a committed edit drops or supersedes the node a pending decision surface \
         is about, the engine answers that surface",
        "**A second ruling, for the surface with no correlation**",
        "no correlation is minted for blocking findings to get there",
    ] {
        assert!(
            record.contains(states),
            "the divergence record no longer states: {states}"
        );
    }

    // The mark a surface raised under no correlation is discharged with is a
    // field the published surface record already carries.
    let marked = json!({
        "id": 7,
        "kind": "finding",
        "message": "build is writing to the wrong table",
        "source": "proposal",
        "blocking": true,
        "queued_at": 1,
        "workstream": "build",
        "abandoned": true,
    });
    let surface: Surface = serde_json::from_value(marked.clone()).expect("the surface parses");
    assert!(surface.abandoned && surface.correlation.is_none());
    assert_eq!(
        serde_json::to_value(&surface).expect("it serialises"),
        marked,
        "a discharged surface did not round-trip unchanged"
    );
}

/// A closing driver stops its maintenance sweep at an identity boundary rather
/// than joining it, and the contract and entry 97 state the stop and the
/// `cut_short` key alike. The key's document is held by `src/payload.rs`'s unit
/// tests, because the payload registry is private; the behaviour is driven by
/// `tests/e2e/maintenance.rs` and `tests/e2e/retirement.rs`.
#[test]
fn a_closing_driver_stops_its_sweep_at_an_identity_boundary() {
    let contract = CONTRACT.split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(
        !contract.contains("a driver closing out joins it"),
        "the contract still says a closing driver joins its sweep"
    );
    for states in [
        "**a driver closing out stops it at the next identity boundary**",
        "begins no retirement pass at all once its maintenance was cut short",
        "the identity in progress runs to completion",
        "Nothing outlives the driver to finish the pass",
        "A pass cut short carries the optional key `cut_short`, `{\"reason\": \"driver-closing\", \"unreached\": [...]}`",
        "`unreached` is the non-empty list of identity keys that pass never began",
        "The identity in progress when the stop arrived is an ordinary entry and never one of `unreached`",
        "a pass cut short writes its record even where it would otherwise write nothing",
        "a pass that visited every identity, or whose identities could not be enumerated, carries no `cut_short`",
        "where it was cut short says so and names the identities it did not reach",
    ] {
        assert!(
            contract.contains(states),
            "the contract no longer states: {states}"
        );
    }

    let record = std::fs::read_to_string(repo_root().join("docs/contract-divergences.md"))
        .expect("the divergence record ships");
    let record = record.split_whitespace().collect::<Vec<_>>().join(" ");
    for states in [
        "## 97. A closing driver waited for its whole maintenance sweep, so a settled run \
         returned late — RESOLVED",
        "**Ruling: a driver closing out stops its idle-maintenance sweep at the next identity \
         boundary",
        "Nothing is handed to a detached process that outlives the run",
        "no event kind is added",
        "`reason` the closed word `driver-closing`",
    ] {
        assert!(
            record.contains(states),
            "the divergence record no longer states: {states}"
        );
    }

    // The README's operator prose is a second copy of the stop and the key.
    let readme = std::fs::read_to_string(repo_root().join("README.md")).expect("the README ships");
    let readme = readme.split_whitespace().collect::<Vec<_>>().join(" ");
    for states in [
        "A driver closing out mid-sweep finishes the identity in progress and begins no other",
        "its records carry `cut_short` naming the identities it did not reach",
    ] {
        assert!(
            readme.contains(states),
            "the README no longer states: {states}"
        );
    }
}

#[test]
fn the_contract_declares_an_open_surface_kind_vocabulary() {
    let check_in: SurfaceKind = serde_json::from_value(json!("check-in")).expect("parses");
    assert_eq!(check_in, SurfaceKind::check_in());
    let host_kind: SurfaceKind = serde_json::from_value(json!("host-defined")).expect("parses");
    assert_eq!(host_kind.as_str(), "host-defined");
    assert!(CONTRACT.contains("--kind KIND"));
    assert!(CONTRACT.contains("^[a-z][a-z0-9-]{0,63}$"));
    // The one kind the engine raises of its own, stated with its source and its
    // message.
    assert!(CONTRACT.contains("`edit-applied`, queued non-blocking"));
    assert!(CONTRACT.contains("`<author> applied an edit: <command>`"));
}

/// The refusals the contract lists for an author granted nothing are the
/// linked bus's own words, op by op and for the legacy verdict.
///
/// The block is the contract's; each entry is driven through the same `allows`
/// and `allows_completion` the channel refuses with, under the profile's own
/// allowlist — which grants an author the launch configuration never declared
/// nothing, exactly as a declared author granted nothing is refused. The author
/// is a word nothing built in knows.
#[test]
fn the_refusals_the_contract_lists_are_the_channels_own_words() {
    let examples: Vec<Value> = serde_json::from_str(&fenced_block_naming("json", "\"refused\""))
        .expect("the block is JSON");
    assert!(examples.len() >= 8, "{examples:?}");
    for example in &examples {
        let author = Author::from(example["author"].as_str().expect("an author word"));
        assert_ne!(author.as_str(), "planner", "{example}");
        let refused = example["refused"].as_str().expect("a refusal");
        let answered = if example.get("verdict").is_some() {
            onepipeline::channel::allows_completion(author, Some(true))
        } else {
            let edit: Edit = serde_json::from_value(example["command"].clone())
                .unwrap_or_else(|e| panic!("the example's command parses: {e}: {example}"));
            allows(author, &edit)
        }
        .expect_err("an author granted nothing is refused")
        .to_string();
        assert_eq!(
            answered,
            format!("refused: {refused}"),
            "the channel refuses in different words than the contract states"
        );
    }
}

#[test]
fn the_contracts_open_author_grammar_is_the_channels_complete_boundary() {
    assert!(CONTRACT.contains("Channel authors are open words"));
    assert!(CONTRACT.contains("^[a-z][a-z0-9-]{0,63}$"));

    for word in ["planner", "monitor", "sentinel", "a", &"a".repeat(64)] {
        let author: Author = serde_json::from_value(json!(word))
            .unwrap_or_else(|error| panic!("the documented author `{word}` parses: {error}"));
        assert_eq!(author.as_str(), word);
        assert_eq!(
            serde_json::to_value(author).expect("serializes"),
            json!(word)
        );
    }
    for word in ["", "Monitor", "two_words", "-leading", &"a".repeat(65)] {
        let error = serde_json::from_value::<Author>(json!(word))
            .expect_err(&format!("the undocumented author `{word}` was accepted"));
        assert!(
            error.to_string().contains("^[a-z][a-z0-9-]{0,63}$"),
            "the refusal does not name the contract grammar: {error}"
        );
    }
}

#[test]
fn the_reply_exit_codes_are_the_ones_the_contract_assigns() {
    // The contract's own sentence, verbatim, and the constants it assigns — both
    // unchanged. What `reply` answers for an *accepted and still queued*
    // envelope is `0` rather than the `1` this sentence gives it, which is
    // divergence 67 and is stated there: `1` is still this build's constant and
    // still what an unfinished run and a refused plan check exit at.
    assert!(CONTRACT.contains(
        "reply exit 0 = applied, 1 = accepted-not-yet-reconciled, 2 = refused/malformed"
    ));
    assert_eq!(EXIT_SUCCESS, 0);
    assert_eq!(EXIT_QUEUED, 1);
    assert_eq!(EXIT_REFUSED, 2);

    assert!(CONTRACT.contains("exit 3 = nothing is driving the run"));
    assert_eq!(EXIT_NOTHING_DRIVING, 3);

    // Each code means one thing: a caller that reads the status must not have
    // to guess which of two verdicts it got.
    let spent = [
        EXIT_SUCCESS,
        EXIT_QUEUED,
        EXIT_REFUSED,
        EXIT_NOTHING_DRIVING,
    ];
    let mut unique = spent.to_vec();
    unique.sort_unstable();
    unique.dedup();
    assert_eq!(unique.len(), spent.len(), "two verdicts share an exit code");
}

/// The two version numbers entry 65 declares are the constants this build
/// publishes.
///
/// A consumer in another repository decides what a record may contain from that
/// entry, and the merged stream's version is the whole of what tells a v1
/// `edit-committed` from a v2 one. An entry naming a version this build does not
/// write, or a read set it does not honour, is a document describing a build that
/// does not exist.
#[test]
fn the_divergence_record_names_the_envelope_version_this_build_writes_and_reads() {
    let block = divergence_block("65.");

    assert_eq!(
        block["journal_envelope_version"],
        json!(ENVELOPE_VERSION),
        "entry 65 names an envelope version this build does not write"
    );
    assert_eq!(
        serde_json::from_value::<Vec<u32>>(block["journal_envelope_versions_read"].clone())
            .expect("entry 65 names the versions this build reads"),
        ENVELOPE_VERSIONS_READ,
        "entry 65 names a different read set from the one this build honours"
    );
    // The move is additive, which is what makes reading the older one whole a
    // promise rather than a hope: the version this build writes is ahead of every
    // other one it reads, and the one before it is still in the set.
    assert!(
        ENVELOPE_VERSIONS_READ.contains(&ENVELOPE_VERSION)
            && ENVELOPE_VERSIONS_READ.contains(&1)
            && ENVELOPE_VERSIONS_READ
                .iter()
                .all(|version| *version <= ENVELOPE_VERSION),
        "the read set is not the versions up to the one this build writes: \
         {ENVELOPE_VERSIONS_READ:?}"
    );

    // And it is not the *reply* envelope's version line, which entries 57 and 60
    // move on their own cadence. Two documents, two numbers, and a consumer that
    // took one for the other would refuse every edit envelope it was sent.
    assert!(
        block.get("envelope_version").is_none(),
        "entry 65 spells its version under the key entries 57 and 60 use for the reply \
         envelope's, which a consumer reads as that one"
    );
}

/// What entry 66 says a delivered surface's record carries is what this build
/// writes on it.
///
/// The contract names the kind and says nothing about its payload, so that entry
/// is the only place the shape a consumer reads is written down.
#[test]
fn the_delivered_surfaces_instant_is_what_the_divergence_record_names() {
    let block = divergence_block("66.");

    let kind = block["delivery_kind"]
        .as_str()
        .expect("entry 66 names the kind that delivers a surface");
    assert!(
        PIPELINE_KINDS
            .iter()
            .any(|carried| carried.as_str() == kind),
        "entry 66 names `{kind}`, which is not a kind this build emits"
    );
    assert_eq!(
        block["queued_at_units"], "epoch-milliseconds",
        "entry 66 spells the instant in units this crate does not record in"
    );
    assert_eq!(
        serde_json::from_value::<Vec<String>>(block["carried_beside"].clone())
            .expect("entry 66 names the fields the instant joins"),
        ["kind", "message", "source", "blocking"]
    );
    let field = block["queued_at_field"]
        .as_str()
        .expect("entry 66 names the field");
    let verbs = std::fs::read_to_string(repo_root().join("src/verbs.rs")).expect("the verbs ship");
    assert!(
        verbs.contains(&format!("(\"{field}\", json!(surface.{field}))")),
        "entry 66 names a field the hand-out does not write: {field}"
    );
    let journeys = std::fs::read_to_string(repo_root().join("tests/e2e/channel.rs"))
        .expect("the channel journeys ship");
    assert!(
        journeys.contains("fn a_delivered_surface_is_recorded_with_the_instant_it_was_queued("),
        "entry 66 names a journey the channel suite does not run"
    );
}

/// The statuses entry 67 declares a reply exits at are this build's constants.
///
/// The contract fixes three codes for this verb and the code no longer writes
/// one of them, so that entry is where the mapping a caller branches on lives.
#[test]
fn the_replys_exit_statuses_are_what_the_divergence_record_names() {
    let block = divergence_block("67.");

    assert_eq!(
        block["reply_applied_exit"],
        json!(EXIT_SUCCESS),
        "entry 67 names a status this build does not exit at for an applied edit"
    );
    assert_eq!(
        block["reply_queued_exit"],
        json!(EXIT_SUCCESS),
        "entry 67 names a status this build does not exit at for a queued edit"
    );
    assert_eq!(
        block["reply_refused_exit"],
        json!(EXIT_REFUSED),
        "entry 67 names a status this build does not exit at for a refused edit"
    );
    assert_eq!(
        block["reply_queued_exit"], block["reply_applied_exit"],
        "entry 67 has a queued envelope answering with a status of its own again"
    );
    assert_ne!(
        block["reply_queued_exit"],
        json!(EXIT_QUEUED),
        "entry 67 has a queued reply answering with the unfinished-run status again"
    );
    let verbs = std::fs::read_to_string(repo_root().join("src/verbs.rs")).expect("the verbs ship");
    assert!(
        verbs.contains("durable command queue")
            && verbs.contains("has to drive the run for them to")
            && verbs.contains("They are not to be sent"),
        "the reply no longer says what a queued envelope is waiting for"
    );
}

#[test]
fn an_envelope_round_trips_through_the_merged_streams_shape() {
    let wire = json!({
        "v": ENVELOPE_VERSION,
        "ts": "2026-08-07T12:00:00.000Z",
        "stream": "onepipeline-7f3a",
        "seq": 42,
        "source": "pipeline",
        "kind": "node-settled",
        "labels": {"run_id": "run-1", "round": 2, "node": "service", "attempt": 1},
        "payload": {"status": "done"},
        "artifacts": [{"id": "gate-log", "kind": "log", "bytes": 8192}]
    });

    let envelope: Envelope = serde_json::from_value(wire.clone()).expect("the envelope parses");
    assert_eq!(envelope.source, Source::Pipeline);
    assert_eq!(envelope.kind, EventKind("node-settled".into()));
    assert_eq!(envelope.labels.run_id.as_deref(), Some("run-1"));
    assert_eq!(envelope.labels.round, Some(2));
    assert_eq!(
        envelope.labels.extra.get("attempt"),
        Some(&json!(1)),
        "a label outside the reserved keys rides in `extra`"
    );
    assert_eq!(
        envelope.artifacts,
        vec![ArtifactRef {
            id: "gate-log".into(),
            kind: "log".into(),
            bytes: 8192
        }]
    );

    assert_eq!(serde_json::to_value(&envelope).expect("serializes"), wire);
}

/// Every item `onepipeline::event` and `onepipeline::filter` published still
/// resolves at the same path, and each is what this crate's own vocabulary or
/// the bus core declares it to be.
///
/// A type named twice is proven one type by handing both names to a function
/// that takes one: a copy, however faithful, does not compile here.
#[test]
fn the_wire_types_resolve_where_they_did_and_are_the_vocabularys_own() {
    fn one_type<T>(_: std::marker::PhantomData<T>, _: std::marker::PhantomData<T>) {}
    use onepipeline::vocabulary;
    use std::marker::PhantomData as Named;
    one_type(Named::<Envelope>, Named::<vocabulary::Envelope>);
    one_type(Named::<Labels>, Named::<vocabulary::Labels>);
    one_type(Named::<Source>, Named::<vocabulary::Source>);
    one_type(Named::<EventFilter>, Named::<vocabulary::EventFilter>);
    one_type(Named::<Matcher>, Named::<vocabulary::Matcher>);
    one_type(Named::<ArtifactRef>, Named::<onemessagebus::ArtifactRef>);
    one_type(Named::<EventKind>, Named::<onemessagebus::Kind>);
    // `Phase` is the producer that classifies its own kinds into it, not a
    // second enum here: `onevcs` stamps it and this crate relays it.
    one_type(Named::<Phase>, Named::<onevcs::Phase>);

    // The rest of what the two modules published, at the same paths.
    assert_eq!(ENVELOPE_VERSIONS_READ.first(), Some(&ENVELOPE_VERSION));
    assert_eq!(onepipeline::event::MAX_PAYLOAD_TEXT_BYTES, 4096);
    assert_eq!(
        PipelineKind::from_wire(&EventKind::from("run-started")),
        PIPELINE_KINDS.first().copied()
    );
    assert_eq!(ArtifactId("gate-log".into()).0, "gate-log");
    assert_eq!(onepipeline::filter::DEFAULT_PROFILE, "planner");
    assert_eq!(onepipeline::filter::DETAILED_PROFILE, "detailed");
    assert_eq!(
        LAUNCH_CONFIG_SCHEMA_VERSIONS_READ.first(),
        Some(&LAUNCH_CONFIG_SCHEMA_VERSION)
    );
    assert_eq!(LaunchConfig::default().filters, Filters::default());
}

/// The drift gate for the vocabulary each producer now declares for itself.
///
/// Every producer in the stack declares its own words over the one
/// `onemessagebus` core — `onevcs` its `Phase` and the word `vcs`,
/// `oneagentgraph` the word `agentgraph`, this crate the closed `Source` naming
/// all three — so nothing makes them agree by construction any more. This is
/// what makes them agree by check, and it lives here because `onepipeline` is
/// the one crate that links every producer.
///
/// Four properties, and **exactly** four — the whole envelope is not crossed
/// here, because the crossing itself is `src/vcs.rs`'s and `src/agentgraph.rs`'s
/// and each is driven against its own producer where it lives. What this holds
/// is the four pieces of *vocabulary* a crossing has nothing to fall back on:
///
/// 1. **A producer's reserved labels cross whole.** A sibling's `Labels` with
///    every reserved key set serializes to bytes this crate's `Labels` reads back
///    with **no extras**, and re-serializes to the same bytes — a reserved key
///    that fell among the extras is a key this crate would write in the wrong
///    slot, which is exactly the drift
///    `tests/recorded/bus/onepipeline-relayed-drift.jsonl` recorded.
/// 2. **The source words are the same words.** A relayed envelope is attributed
///    by the word its producer stamped; a word each side spells its own copy of
///    is a word they can come apart on.
/// 3. **The phases are one set.** `onevcs` stamps them and this crate relays and
///    filters on them, so the set here is that producer's own rather than a
///    second enum beside it.
/// 4. **A producer's matcher fields cross whole.** A filter is handed *to* a
///    sibling rather than read from one, so this is the crossing the other way:
///    a sibling's `MatchFields` with every field named reads back here naming
///    the same ones, and re-serializes to the same bytes. A field one of them
///    grows and the other has not would make a spec a caller wrote against one
///    grammar mean something narrower to the other.
#[test]
fn a_siblings_reserved_labels_source_word_phases_and_matcher_fields_are_this_crates() {
    // 1. Each sibling's reserved keys, all six set, through the wire.
    let vcs = onevcs::Labels {
        run_id: Some("R".into()),
        round: Some(2),
        node: Some("build".into()),
        step: Some("implement".into()),
        member: Some("worker".into()),
        persona: Some("engineer".into()),
        extra: serde_json::Map::new(),
    };
    let graph = oneagentgraph::event::Labels {
        run_id: Some("R".into()),
        round: Some(2),
        node: Some("build".into()),
        step: Some("implement".into()),
        member: Some("worker".into()),
        persona: Some("engineer".into()),
        extra: serde_json::Map::new(),
    };
    let produced = [
        ("onevcs", serde_json::to_string(&vcs).expect("serializes")),
        (
            "oneagentgraph",
            serde_json::to_string(&graph).expect("serializes"),
        ),
    ];
    for (producer, line) in &produced {
        let crossed: Labels = serde_json::from_str(line)
            .unwrap_or_else(|e| panic!("{producer}'s labels do not cross: {e}"));
        assert!(
            crossed.extra.is_empty(),
            "{producer} stamped a reserved key this crate carries among the extras: {:?}",
            crossed.extra
        );
        assert_eq!(crossed.run_id.as_deref(), Some("R"), "{producer}");
        assert_eq!(crossed.round, Some(2), "{producer}");
        assert_eq!(crossed.node.as_deref(), Some("build"), "{producer}");
        assert_eq!(crossed.step.as_deref(), Some("implement"), "{producer}");
        assert_eq!(crossed.member.as_deref(), Some("worker"), "{producer}");
        assert_eq!(crossed.persona.as_deref(), Some("engineer"), "{producer}");
        assert_eq!(
            serde_json::to_string(&crossed).expect("serializes"),
            *line,
            "{producer}'s labels do not come back out as the bytes it wrote"
        );
    }

    // 2. The word each producer stamps is the word this crate attributes it by.
    assert_eq!(onevcs::SOURCE_WORD, Source::Vcs.as_str());
    assert_eq!(
        oneagentgraph::event::SOURCE_WORD,
        Source::Agentgraph.as_str()
    );

    // 3. The phases are the producer's own set, not a second one beside it.
    assert_eq!(Phase::every(), onevcs::Phase::every());

    // 4. Every matcher field, through the wire, in both directions.
    let vcs = onevcs::MatchFields {
        phase: Some(onevcs::Phase::Development),
        run_id: Some("R".into()),
        node: Some("build".into()),
        step: Some("implement".into()),
        member: Some("worker".into()),
        persona: Some("engineer".into()),
        // onevcs's own significance stamp, which neither this crate's matcher nor the
        // graph's carries; unset, it is not written, so the two shapes still cross.
        significance: None,
    };
    let graph = oneagentgraph::event::MatchFields {
        // The graph links no `onevcs`, so its phase is an open word. A filter it
        // accepts naming one still crosses into the closed `Phase` here.
        phase: Some(oneagentgraph::event::Phase::from(
            onevcs::Phase::Development.as_str(),
        )),
        run_id: Some("R".into()),
        node: Some("build".into()),
        step: Some("implement".into()),
        member: Some("worker".into()),
        persona: Some("engineer".into()),
    };
    let matching = [
        ("onevcs", serde_json::to_string(&vcs).expect("serializes")),
        (
            "oneagentgraph",
            serde_json::to_string(&graph).expect("serializes"),
        ),
    ];
    for (producer, line) in &matching {
        // `MatchFields` denies an unknown field, so a field this crate does not
        // have is a refusal naming it rather than a value dropped.
        let crossed: onepipeline::vocabulary::MatchFields = serde_json::from_str(line)
            .unwrap_or_else(|e| panic!("{producer}'s matcher fields do not cross: {e}"));
        assert_eq!(crossed.phase, Some(Phase::Development), "{producer}");
        assert_eq!(crossed.run_id.as_deref(), Some("R"), "{producer}");
        assert_eq!(crossed.node.as_deref(), Some("build"), "{producer}");
        assert_eq!(crossed.step.as_deref(), Some("implement"), "{producer}");
        assert_eq!(crossed.member.as_deref(), Some("worker"), "{producer}");
        assert_eq!(crossed.persona.as_deref(), Some("engineer"), "{producer}");
        assert_eq!(
            serde_json::to_string(&crossed).expect("serializes"),
            *line,
            "{producer}'s matcher fields do not come back out as the bytes it wrote"
        );
        // And the other way, which is the direction a filter actually travels:
        // `sibling_filter` hands this crate's spec to the producer at its JSON
        // form, so a field this crate grows and the producer has not is a
        // refusal at the seam rather than a narrower filter nobody asked for.
        let back = serde_json::to_string(&crossed).expect("serializes");
        match *producer {
            "onevcs" => {
                serde_json::from_str::<onevcs::MatchFields>(&back)
                    .unwrap_or_else(|e| panic!("onevcs refuses this crate's matcher: {e}"));
            }
            _ => {
                serde_json::from_str::<oneagentgraph::event::MatchFields>(&back)
                    .unwrap_or_else(|e| panic!("oneagentgraph refuses this crate's matcher: {e}"));
            }
        }
    }
}

/// A producer moving its write version must move the merged vocabulary's table
/// with it. Historical recorded streams cannot detect a future version bump.
#[test]
fn the_merged_vocabulary_writes_each_producers_current_version() {
    assert_eq!(
        <onepipeline::vocabulary::Agent as onemessagebus::Vocabulary>::DEFAULT_SOURCE,
        Source::Pipeline.as_str()
    );
    let vcs_source = onevcs::Source::from(onevcs::SOURCE_WORD);
    assert_eq!(
        Source::Vcs.write_version(),
        <onevcs::VcsEvents as onemessagebus::Vocabulary>::write_version(&vcs_source)
    );
    let graph_source = oneagentgraph::event::Source::from(oneagentgraph::event::SOURCE_WORD);
    assert_eq!(
        Source::Agentgraph.write_version(),
        <oneagentgraph::event::Agentgraph as onemessagebus::Vocabulary>::write_version(
            &graph_source
        )
    );
}

#[test]
fn the_three_merged_streams_are_the_three_libraries_the_contract_composes() {
    assert!(CONTRACT.contains("merges the three event streams"));
    for (library, source) in [
        ("oneagentgraph", Source::Agentgraph),
        ("onevcs", Source::Vcs),
        ("onepipeline", Source::Pipeline),
    ] {
        assert!(
            CONTRACT.contains(library),
            "the contract no longer names `{library}` as a composed library"
        );
        let _ = source;
    }
    assert_eq!(
        serde_json::to_value(Source::Agentgraph).expect("serializes"),
        json!("agentgraph")
    );
    assert_eq!(
        serde_json::to_value(Source::Vcs).expect("serializes"),
        json!("vcs")
    );
    assert_eq!(
        serde_json::to_value(Source::Pipeline).expect("serializes"),
        json!("pipeline")
    );

    // A fourth source is not a stream this crate merges.
    serde_json::from_value::<Source>(json!("harness")).expect_err("an unknown source is refused");
}

/// Entry 92's proposal is this build's own: its kinds are spelled by `PipelineKind`,
/// which is what emits them, and its verb and flags are the binary's parser's, with
/// the exit statuses the SDK answers.
#[test]
fn the_retirement_proposal_names_exactly_this_builds_kinds_and_verb() {
    let block = divergence_block("92.");
    let kinds: Vec<String> =
        serde_json::from_value(block["event_kinds"].clone()).expect("entry 92 names its kinds");
    assert_eq!(
        kinds,
        [
            PipelineKind::BranchesSuperseded,
            PipelineKind::BranchesRetired
        ]
        .map(|kind| kind.as_str().to_owned())
    );
    for kind in &kinds {
        assert!(
            PipelineKind::from_wire(&EventKind(kind.clone())).is_some(),
            "{kind} is not a kind this build emits"
        );
    }

    let command = Cli::command();
    let verb = block["verb"].as_str().expect("entry 92 names its verb");
    let parsed = command
        .find_subcommand(verb)
        .unwrap_or_else(|| panic!("`{verb}` is not a verb of the binary"));
    let proposed: BTreeSet<String> = serde_json::from_value(block["verb_flags"].clone())
        .expect("entry 92 names its flags as a list");
    let parsed_flags: BTreeSet<String> = parsed
        .get_arguments()
        .filter_map(|argument| argument.get_long())
        .map(|flag| format!("--{flag}"))
        .collect();
    assert_eq!(proposed, parsed_flags, "`{verb}`'s flags");
    assert_eq!(
        block["verb_exits"]["answered_or_recorded"],
        json!(EXIT_SUCCESS)
    );
    assert_eq!(block["verb_exits"]["onevcs_refused"], json!(EXIT_QUEUED));
    assert_eq!(
        block["verb_exits"]["refused_invocation"],
        json!(EXIT_REFUSED)
    );
}

/// `skills-linked`'s payload is `onepipeline::skills::SkillsLinked` exactly: the example the
/// contract documents reads into that type and writes back byte for byte, the registry's
/// document — the one `schemas/events.json` publishes — admits it, the type refuses a member
/// the contract does not state, and no plan write-back key carries the record, because the
/// repository it links may be private.
#[test]
fn a_dispatch_requiring_skills_records_the_payload_the_contract_documents() {
    use onepipeline::payload::{registry, schema_of};
    use onepipeline::skills::SkillsLinked;
    let kind = PipelineKind::SkillsLinked;
    assert_eq!(kind.as_str(), "skills-linked");
    let block: Value = serde_json::from_str(&fenced_block_naming("json", "\"skills-linked\""))
        .expect("the skills-linked block is JSON");
    assert_eq!(block["kind"], kind.as_str());
    let payload = block["payload"].clone();
    let record: SkillsLinked =
        serde_json::from_value(payload.clone()).expect("the documented payload is a SkillsLinked");
    assert_eq!(record.attempt.get(), 2);
    assert_eq!(
        record
            .skills
            .iter()
            .map(|skill| skill.name.as_str())
            .collect::<Vec<_>>(),
        ["run-e2e", "write-migration"]
    );
    assert!(matches!(
        record.skills[0].link,
        onevcs::FileLink::Linked { .. }
    ));
    assert_eq!(
        record.skills[1].link,
        onevcs::FileLink::Unlinked {
            reason: onevcs::UnlinkedReason::NotOnHost,
            path: Some(".claude/skills/write-migration/SKILL.md".to_owned()),
        }
    );
    assert_eq!(
        serde_json::to_value(&record).expect("it serializes"),
        payload,
        "SkillsLinked does not write the payload the contract documents"
    );

    let id = schema_of(kind);
    assert_eq!(id.to_string(), "agent.pipeline.skills-linked@2");
    registry()
        .check(&id, &payload)
        .unwrap_or_else(|refusal| panic!("the registry refuses the documented payload: {refusal}"));
    let bundle: Value = serde_json::from_str(
        &std::fs::read_to_string(repo_root().join(onepipeline::vocabulary::EVENTS_BUNDLE_PATH))
            .expect("the events bundle is committed"),
    )
    .expect("the events bundle is JSON");
    let published = bundle["schemas"]
        .as_array()
        .expect("the bundle lists its schemas")
        .iter()
        .find(|schema| schema["id"] == id.to_string())
        .unwrap_or_else(|| panic!("the committed events bundle carries no {id}"));
    assert_eq!(
        Some(&published["schema"]),
        registry().schema(&id),
        "the bundle publishes another document for {id}"
    );

    let mut widened = payload;
    widened["skills"][0]["sha256"] = json!("not a stated member");
    assert!(
        serde_json::from_value::<SkillsLinked>(widened).is_err(),
        "SkillsLinked admitted a member the contract does not state"
    );

    let passage = CONTRACT
        .split_once("**A dispatch records the skill files its worker received.**")
        .and_then(|(_, rest)| rest.split_once("\n\n"))
        .map(|(passage, _)| passage)
        .expect("the contract states the skills-linked record");
    let named = backticked_in(passage);
    for word in [
        "skills-linked",
        "agent.pipeline.skills-linked@2",
        "onepipeline::skills::SkillsLinked",
        "onepipeline::skills::LinkedSkill",
        "onevcs::FileLink",
        "node-dispatched",
    ] {
        assert!(
            named.contains(word),
            "the skills-linked paragraph does not name `{word}`: {passage}"
        );
    }

    let keys = writeback_keys();
    assert!(!keys.is_empty(), "the write-back owns no key at all");
    for key in &keys {
        assert!(
            !key.contains("link"),
            "the write-back owns `{key}`, which carries a skill's link to a plan store"
        );
    }
}

#[test]
fn the_contract_enumerates_exactly_this_librarys_own_event_kinds() {
    // Both directions. A kind the crate emits and the contract does not list is
    // undocumented wire; a kind the contract lists and the enum does not carry is
    // a promise nothing keeps. `PIPELINE_KINDS` is what `Journal::emit` accepts,
    // so this is the emitted set and not a second copy of it.
    assert_eq!(PIPELINE_KINDS.len(), 78, "the closed set changed size");
    // The paragraph's closed list is the enum's, kind for kind and in its order — entry
    // 159 brought it up to date, and this keeps it there.
    let paragraph = CONTRACT
        .split("This library's **own** kinds are a closed set")
        .nth(1)
        .and_then(|rest| rest.split("**`driver-exited`**").next())
        .expect("the contract states this library's own kinds");
    let listed: Vec<String> = paragraph
        .split('`')
        .skip(1)
        .step_by(2)
        .filter(|token| token.chars().all(|c| c.is_ascii_lowercase() || c == '-'))
        .map(str::to_owned)
        .collect();
    let emitted: Vec<String> = PIPELINE_KINDS
        .iter()
        .map(|kind| kind.as_str().to_string())
        .collect();
    assert_eq!(
        listed, emitted,
        "docs/contract.md's list of this library's own kinds is not `PIPELINE_KINDS`"
    );

    // The newest kind is last in the list above; what it carries is held by
    // `a_record_of_a_hold_carries_only_the_closed_words_the_contract_states`.
    assert_eq!(listed.last().map(String::as_str), Some("send-held"));

    // A kind is carried everywhere the vocabulary is held: the list above, the payload
    // document, the committed bundle and the recorded envelope per kind. This one's
    // document is generated from the store's own report, so its members are that report's.
    let unanswered = PipelineKind::StoreRequestUnanswered;
    assert_eq!(unanswered.as_str(), "store-request-unanswered");
    let id = onepipeline::payload::schema_of(unanswered);
    let document = onepipeline::payload::registry()
        .schema(&id)
        .cloned()
        .unwrap_or_else(|| panic!("the registry holds no document for {id}"));
    let members: Vec<&str> = document["$defs"]["RequestReport"]["properties"]
        .as_object()
        .expect("the document names its members")
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(
        members,
        [
            "source",
            "sent_at",
            "operation",
            "kind",
            "attempt",
            "request_bytes",
            "response_bytes",
            "idle_ms",
            "elapsed_ms",
            "outcome",
            "http_status",
            "error"
        ]
    );
    let bundle: Value = serde_json::from_str(
        &std::fs::read_to_string(repo_root().join(onepipeline::vocabulary::EVENTS_BUNDLE_PATH))
            .expect("the events bundle is committed"),
    )
    .expect("the events bundle is JSON");
    assert!(
        bundle["schemas"]
            .as_array()
            .expect("the bundle lists its schemas")
            .iter()
            .any(|schema| schema["id"] == id.to_string()),
        "the committed events bundle carries no {id}"
    );
    let recorded = std::fs::read_to_string(repo_root().join("tests/recorded/pipeline-kinds.jsonl"))
        .expect("the recorded envelopes are committed");
    let outcomes: Vec<Value> = recorded
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).expect("a recorded envelope is JSON"))
        .filter(|envelope| envelope["kind"] == unanswered.as_str())
        .map(|envelope| envelope["payload"]["outcome"].clone())
        .collect();
    assert_eq!(
        outcomes,
        [
            json!("refused"),
            json!("transport-error"),
            json!("rate-limited")
        ],
        "the recorded envelopes of {unanswered}"
    );

    // The wire spelling is the enum's, not a string beside it.
    assert_eq!(PipelineKind::RunStarted.as_str(), "run-started");
    assert_eq!(
        PipelineKind::from_wire(&EventKind("node-settled".into())),
        Some(PipelineKind::NodeSettled)
    );
    // A sibling's kind stays a wire string: the enum declines it rather than
    // rejecting the envelope.
    assert_eq!(
        PipelineKind::from_wire(&EventKind("gate-finished".into())),
        None
    );
}

/// The envelope's `phase` is the **sibling's** vocabulary, spelled the same way
/// on both sides of the relay, and every one of it.
///
/// The one field on the merged envelope that neither this crate nor
/// `docs/contract.md` owns: `onevcs` classifies what an event of its own belongs
/// to and this crate carries the classification rather than making one. So the
/// gate is exhaustive in both directions and over that library's own list — a
/// phase it adds fails here rather than arriving as a value every reader
/// silently declines, and one this copy grew alone fails here too.
///
/// `docs/contract-divergences.md` entry 40 is where the field is proposed to the
/// planner who owns the contract; this is what holds it to the sibling's while
/// it is a proposal.
#[test]
fn the_envelopes_phase_is_the_siblings_own_vocabulary_and_all_of_it() {
    // Spelled by a match rather than by a list, so a variant added to this
    // copy has to be spelled here as well as there.
    let spelled = |phase: Phase| match phase {
        Phase::Development => "development",
        Phase::Integrate => "integrate",
        Phase::Review => "review",
        Phase::Release => "release",
    };
    let theirs = onevcs::Phase::every();
    assert_eq!(
        theirs.len(),
        4,
        "the sibling's phase vocabulary changed size"
    );
    for phase in theirs {
        let wire = serde_json::to_value(phase).expect("the sibling's phase serializes");
        let mine: Phase = serde_json::from_value(wire.clone())
            .unwrap_or_else(|e| panic!("this copy does not read the sibling's {wire}: {e}"));
        assert_eq!(json!(spelled(mine)), wire, "the two copies spell it apart");
        // And back, so neither side carries a phase the other cannot read.
        let round: onevcs::Phase = serde_json::from_value(json!(spelled(mine)))
            .expect("the sibling reads what this copy writes");
        assert_eq!(round, phase);
    }

    // On the wire it is optional and omitted when absent: a store written before
    // there was a phase round-trips as its writer wrote it, and one written with
    // a phase keeps it.
    let without = json!({
        "v": ENVELOPE_VERSION,
        "ts": "2026-08-07T12:00:01.500Z",
        "stream": "onevcs-1a2b",
        "seq": 3,
        "source": "vcs",
        "kind": "session-opened",
        "labels": {},
        "payload": {},
        "artifacts": []
    });
    let envelope: Envelope = serde_json::from_value(without.clone()).expect("parses");
    assert_eq!(envelope.dimensions.phase, None);
    assert_eq!(
        serde_json::to_value(&envelope).expect("serializes"),
        without
    );

    let mut with = without.clone();
    with["phase"] = json!("release");
    let envelope: Envelope = serde_json::from_value(with.clone()).expect("parses");
    assert_eq!(envelope.dimensions.phase, Some(Phase::Release));
    assert_eq!(serde_json::to_value(&envelope).expect("serializes"), with);
}

#[test]
fn a_relayed_envelope_keeps_its_producers_own_kind() {
    // onepipeline merges rather than rewrites, so an envelope a sibling produced
    // survives the trip through this crate's shape unchanged.
    let wire = json!({
        "v": ENVELOPE_VERSION,
        "ts": "2026-08-07T12:00:01.500Z",
        "stream": "onevcs-1a2b",
        "seq": 3,
        "source": "vcs",
        "kind": "gate-finished",
        "labels": {},
        "payload": {},
        "artifacts": []
    });
    let envelope: Envelope = serde_json::from_value(wire.clone()).expect("parses");
    assert_eq!(envelope.source, Source::Vcs);
    assert_eq!(envelope.kind, EventKind("gate-finished".into()));
    assert_eq!(serde_json::to_value(&envelope).expect("serializes"), wire);
}

/// A scratch root for one test, removed when it ends.
///
/// The retention path writes to a real filesystem, so these journeys need
/// somewhere to hold a consumer's own runs root beside a producing process's own
/// scratch — which is the whole distinction the path is about.
fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "onepipeline-contract-{name}-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("a scratch root");
    dir
}

/// The `member-settled` a producing process wrote to its own stdout, as the wire
/// line it arrives as.
///
/// Built out of the published constants rather than a second spelling of them:
/// what a consumer has to be able to compose is exactly this envelope, and the
/// crate's own words are what it composes it from.
fn member_settled(stream: &str, seq: u64, named: &Path) -> Envelope {
    let mut wire = json!({
        "v": ENVELOPE_VERSION,
        "ts": "2026-08-18T09:00:00.000Z",
        "stream": stream,
        "seq": seq,
        "source": "agentgraph",
        "kind": MEMBER_SETTLED,
        "labels": {"node": "build", "member": "worker"},
        "payload": {},
        // The artifact names the stream and not the seq, which is why the copy
        // is derivable from this envelope and never from the id alone.
        "artifacts": [{"id": format!("report-{stream}"), "kind": "report", "bytes": 0}]
    });
    wire["payload"][REPORT_PATH] = json!(named.display().to_string());
    serde_json::from_value(wire).expect("the settlement parses")
}

/// The whole published path, driven the way a consumer downstream of this crate
/// drives it: mint the run's paths, ingest the settlement a producing process
/// wrote, and read the report back from the path `report_for` derives.
///
/// The stream carries characters the sanitiser rewrites, so what is proved is
/// the *derived* name rather than a passthrough one — and the consumer obtains
/// it by calling, never by restating the rule behind it.
#[test]
fn a_consumer_retains_a_report_and_reads_it_back_from_the_path_it_derives() {
    let root = scratch("retention-journey");
    // The producing library's own scratch: a directory this crate neither
    // chooses nor can attest.
    let produced = root.join("producer");
    std::fs::create_dir_all(&produced).expect("a producer scratch");
    let named = produced.join(ACCEPTED_REPORT_FILE);
    let body = r#"{"results":[{"harness":"claude-code","text":"Ran the gate."}]}"#;
    std::fs::write(&named, body).expect("the report the producer wrote");

    let runs = root.join("runs");
    let paths = RunPaths::under(&runs, "demo");
    assert_eq!(paths.run, "demo");
    assert_eq!(paths.dir, runs.join("demo"));
    assert!(paths.reports_dir().starts_with(&paths.dir));

    let stream = "node-scope/1786925518098 3163646";
    retain(&paths, &member_settled(stream, 7, &named));

    let kept = paths.report_for(stream, 7);
    assert_eq!(
        std::fs::read_to_string(&kept).expect("this run's own copy of the report"),
        body,
        "the copy at the derived path is not the report the producer wrote"
    );

    // One segment under the run's own storage, whatever the producer's stream id
    // said — the sanitiser is reached only through this call.
    let leaf = kept
        .strip_prefix(paths.reports_dir())
        .expect("the copy is under the run's own reports directory");
    assert_eq!(
        leaf.components().count(),
        1,
        "the derived name is not a single segment: {leaf:?}"
    );

    // Copied, not referenced: the producer's own file going away costs the run
    // nothing, which is what makes the derived path the one a reader opens.
    std::fs::remove_file(&named).expect("the producer's own copy goes away");
    assert!(std::fs::read_to_string(&kept).is_ok());

    std::fs::remove_dir_all(&root).ok();
}

/// A producer's stream id is a string; the path it derives is a name.
///
/// The seq is part of that name because the settlement is what identifies the
/// report — the artifact id names the stream alone — so two settlements of one
/// stream never resolve to one file.
#[test]
fn a_derived_report_path_is_one_segment_under_the_runs_own_storage() {
    let paths = RunPaths::under(Path::new("/nowhere"), "demo");
    for stream in [
        "oneagentgraph-1",
        "../../elsewhere",
        "..",
        "",
        "node scope:1786925518098/3163646",
    ] {
        let kept = paths.report_for(stream, 3);
        let leaf = kept
            .strip_prefix(paths.reports_dir())
            .unwrap_or_else(|_| panic!("'{stream}' derived a path outside the run: {kept:?}"));
        assert_eq!(
            leaf.components().count(),
            1,
            "'{stream}' derived more than one segment: {leaf:?}"
        );
        assert_ne!(
            kept,
            paths.report_for(stream, 4),
            "'{stream}' resolves two settlements to one file"
        );
    }
}

/// Every refusal the writer makes, met the way a consumer meets it: nothing is
/// at the path `report_for` derives, so no reader of this run's store finds one.
#[test]
fn the_published_writer_refuses_anything_that_is_not_the_producers_own_plain_file() {
    let root = scratch("retention-refusals");
    let paths = RunPaths::under(&root.join("runs"), "demo");
    let secret = root.join("secret.json");
    std::fs::write(&secret, r#"{"transcript":{"messages":[]}}"#)
        .expect("a file the producing library never wrote");

    let planted = root.join("planted");
    std::fs::create_dir_all(&planted).expect("somewhere to plant a link");
    let link = planted.join(ACCEPTED_REPORT_FILE);
    #[cfg(unix)]
    std::os::unix::fs::symlink(&secret, &link).expect("a symlink");
    #[cfg(windows)]
    std::os::windows::fs::symlink_file(&secret, &link).expect("a symlink");

    let directory = root.join("as-a-directory").join(ACCEPTED_REPORT_FILE);
    std::fs::create_dir_all(&directory).expect("a directory wearing the accepted name");

    for (seq, (case, named)) in [
        ("a base name the producing library never writes", secret),
        ("a symlink wearing the accepted name", link),
        ("a directory wearing the accepted name", directory),
        (
            "nothing at all",
            root.join("gone").join(ACCEPTED_REPORT_FILE),
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let seq = seq as u64;
        retain(&paths, &member_settled("oneagentgraph-1", seq, &named));
        let kept = paths.report_for("oneagentgraph-1", seq);
        assert!(
            std::fs::symlink_metadata(&kept).is_err(),
            "{case}: '{}' reached the run's own storage at {kept:?}",
            named.display()
        );
    }
    std::fs::remove_dir_all(&root).ok();
}

/// The bound is the writer's, and it is published so a caller knows what will be
/// refused rather than discovering it.
#[test]
fn the_published_writer_refuses_a_report_past_the_bound_it_publishes() {
    let root = scratch("retention-oversize");
    let paths = RunPaths::under(&root.join("runs"), "demo");
    let produced = root.join("producer");
    std::fs::create_dir_all(&produced).expect("a producer scratch");
    let named = produced.join(ACCEPTED_REPORT_FILE);
    // Claimed rather than written: the bound is on the size the filesystem
    // reports, and a real 32MiB fixture would be a slow way to say so.
    let file = std::fs::File::create(&named).expect("the stored report");
    file.set_len(MAX_REPORT_BYTES + 1)
        .expect("a report past the bound");
    drop(file);

    retain(&paths, &member_settled("oneagentgraph-1", 4, &named));
    let kept = paths.report_for("oneagentgraph-1", 4);
    assert!(
        std::fs::symlink_metadata(&kept).is_err(),
        "a report past {MAX_REPORT_BYTES} bytes reached the run's own storage"
    );
    std::fs::remove_dir_all(&root).ok();
}

/// The writer ingests a settlement of the producing library's, and nothing else
/// of the same shape.
#[test]
fn the_published_writer_ingests_only_an_oneagentgraph_settlement() {
    let root = scratch("retention-kinds");
    let paths = RunPaths::under(&root.join("runs"), "demo");
    let produced = root.join("producer");
    std::fs::create_dir_all(&produced).expect("a producer scratch");
    let named = produced.join(ACCEPTED_REPORT_FILE);
    std::fs::write(&named, "{}").expect("the report the producer wrote");

    // This library's own event, of the very same shape.
    let mut ours = member_settled("onepipeline-1", 1, &named);
    ours.source = Source::Pipeline;
    retain(&paths, &ours);

    // And a kind of the producing library's that settles nothing.
    let mut other = member_settled("oneagentgraph-1", 2, &named);
    other.kind = EventKind("turn-completed".into());
    retain(&paths, &other);

    assert!(
        !paths.reports_dir().exists(),
        "an envelope that is not an agentgraph {MEMBER_SETTLED} was ingested as a report"
    );
    std::fs::remove_dir_all(&root).ok();
}

/// The document names every item the retention path is promised through, and the
/// release a consumer links it as.
#[test]
fn the_contract_names_the_retention_path_and_the_release_it_ships_in() {
    // The package's own version, read from the manifest rather than from a
    // second spelling of it: the whole point of publishing it is that a host
    // pinning this engine and a reader of its run store can prove they are one
    // release.
    let manifest =
        std::fs::read_to_string(repo_root().join("Cargo.toml")).expect("the manifest ships");
    let declared = manifest
        .split_once("\n[package]")
        .expect("the manifest declares this package")
        .1
        .lines()
        .find_map(|line| line.trim().strip_prefix("version = \"")?.strip_suffix('"'))
        .expect("the package declares a version");
    assert_eq!(
        onepipeline::VERSION,
        declared,
        "`VERSION` is not this crate's own package version"
    );

    assert_contract_names(
        "published retention path",
        &[
            "views::RunPaths",
            "the run id `run` and the run's own directory `dir`",
            "RunPaths::new",
            "RunPaths::under",
            "reports_dir()",
            "report_for(STREAM, SEQ)",
            "reports/<sanitised stream>-<seq>.json",
            "report::retain(&RunPaths, &Envelope)",
            "report::MEMBER_SETTLED",
            "report::REPORT_PATH",
            "report::ACCEPTED_REPORT_FILE",
            "report::MAX_REPORT_BYTES",
            "onepipeline::VERSION",
        ],
    );
    // The precondition rides with the function: publishing it did not widen when
    // it is safe to call, and a document that dropped this leaves a caller free
    // to hand it a path it has no authority for.
    assert!(
        CONTRACT.contains("the caller holds the producing process's authority for the path"),
        "docs/contract.md no longer states `retain`'s precondition"
    );
    assert!(
        CONTRACT.contains("the sanitiser is not public"),
        "docs/contract.md no longer says the sanitiser is unreachable"
    );
}

#[test]
fn the_driver_contracts_invocation_parses_exactly_as_written() {
    let documented = "onepipeline start PROJECT [--label KEY=VALUE]... [--group SOURCE:PROJECT] [--attach|--detach] \
                      [--dag-graph off|REF] [--pr-author-graph REF] \
                      [--heartbeat-interval 1800] \
                      [--set PATH=VALUE]... [--node-set PATH=VALUE]... \
                      [--acknowledge-concurrent]";
    assert!(CONTRACT.contains(documented), "the driver invocation moved");

    let cli = Cli::try_parse_from([
        "onepipeline",
        "start",
        "otg:plan-store",
        "--detach",
        "--dag-graph",
        "graphs/dag-scope.yaml",
        "--pr-author-graph",
        "graphs/pr-author.yaml",
        "--set",
        "members.monitor.agent.model=dag one",
        "--set=members.check-in.model=dag=two",
        "--node-set",
        "members.worker.agent.model=node one",
        "--node-set=members.worker.judge.model=node=two",
        "--acknowledge-concurrent",
    ])
    .expect("the documented invocation parses");
    let Command::Start(args) = cli.command else {
        panic!("expected `start`");
    };
    assert_eq!(args.project, "otg:plan-store");
    assert!(args.detach);
    assert!(!args.attach);
    assert_eq!(args.dag_graph, "graphs/dag-scope.yaml");
    assert_eq!(
        args.pr_author_graph.as_deref(),
        Some("graphs/pr-author.yaml")
    );
    assert!(args.acknowledge_concurrent);
    assert_eq!(
        args.dag_sets,
        [
            "members.monitor.agent.model=dag one",
            "members.check-in.model=dag=two"
        ]
    );
    assert_eq!(
        args.node_sets,
        [
            "members.worker.agent.model=node one",
            "members.worker.judge.model=node=two"
        ]
    );

    // The one form the document names that `start` no longer takes: divergence 151.
    assert!(
        Cli::try_parse_from([
            "onepipeline",
            "start",
            "plans:demo",
            "--heartbeat-interval",
            "1800"
        ])
        .is_err(),
        "`start` took the flag divergence 151 records as removed"
    );
    assert!(
        CONTRACT.contains("`--dag-graph` defaults to `off`"),
        "the contract no longer states the shipped default"
    );
    let defaulted = Cli::try_parse_from(["onepipeline", "start", "plans:demo"]).expect("parses");
    let Command::Start(args) = defaulted.command else {
        panic!("expected `start`");
    };
    assert_eq!(
        args.dag_graph, DAG_GRAPH_OFF,
        "a plan runs with no agent graph unless one is asked for"
    );
    assert_eq!(
        args.pr_author_graph, None,
        "a change request is drafted by no graph unless one is asked for"
    );
}

/// The verbs an agent used to drive the engine with, which no longer exist.
///
/// Refused rather than merely absent: a caller that still spells one is told, by
/// clap, that there is no such command — and this is what stops them being
/// reintroduced by habit.
#[test]
fn the_round_verbs_are_gone_from_the_command_surface() {
    for retired in [
        vec!["round", "run", "run-1"],
        vec!["round", "next", "run-1"],
    ] {
        Cli::try_parse_from(std::iter::once("onepipeline").chain(retired.iter().copied()))
            .expect_err("a round verb still parses");
    }
    Cli::try_parse_from(["onepipeline", "start", "p.json", "--round-budget", "10"])
        .expect_err("--round-budget still parses");
    assert!(
        !CONTRACT.contains("round run") && !CONTRACT.contains("--round-budget"),
        "the contract still names a retired verb or flag"
    );
}

#[test]
fn attach_and_detach_are_the_alternatives_the_contract_writes_them_as() {
    Cli::try_parse_from(["onepipeline", "start", "p.json", "--attach"]).expect("attach parses");
    Cli::try_parse_from(["onepipeline", "start", "p.json", "--attach", "--detach"])
        .expect_err("`--attach|--detach` are alternatives, not a pair");
}

#[test]
fn every_command_the_contract_names_parses() {
    let invocations: &[(&str, &[&str])] = &[
        ("start", &["start", "plans:demo"]),
        ("adopt", &["adopt", "run-1"]),
        ("next", &["next", "run-1"]),
        ("reply", &["reply", "run-1"]),
        ("reply FILE", &["reply", "run-1", "edits.json"]),
        (
            "surface",
            &[
                "surface",
                "run-1",
                "--kind",
                "check-in",
                "--message",
                "all clear",
            ],
        ),
        (
            "decline-ruling",
            &["decline-ruling", "run-1", "--ruling", "c1.0"],
        ),
        (
            "decline-ruling FILE",
            &["decline-ruling", "run-1", "--ruling", "c1.0", "why.md"],
        ),
        (
            "decline-ruling --reason TEXT",
            &[
                "decline-ruling",
                "run-1",
                "--ruling",
                "c1.0",
                "--reason",
                "the user said otherwise",
            ],
        ),
        ("attest", &["attest", "run-1", "approve"]),
        ("stop", &["stop", "run-1"]),
        ("stop --force", &["stop", "run-1", "--force"]),
        ("shutdown RUN", &["shutdown", "run-1"]),
        ("shutdown --mine", &["shutdown", "--mine"]),
        ("shutdown --host", &["shutdown", "--host"]),
        (
            "shutdown --host --grace",
            &["shutdown", "--host", "--grace", "60"],
        ),
        (
            "shutdown --mine --force",
            &["shutdown", "--mine", "--force"],
        ),
        ("runs", &["runs"]),
        ("runs --mine", &["runs", "--mine"]),
        ("status", &["status"]),
        ("host", &["host"]),
        ("monitor", &["monitor", "run-1"]),
        ("results", &["results", "run-1"]),
        ("goals", &["goals"]),
        ("transcript", &["transcript", "run-1"]),
        ("transcript NODE", &["transcript", "run-1", "build"]),
        ("telemetry", &["telemetry"]),
        ("telemetry --breakdown", &["telemetry", "--breakdown"]),
        (
            "telemetry RUN --changes",
            &["telemetry", "run-1", "--changes"],
        ),
        (
            "telemetry RUN --changes --json",
            &["telemetry", "run-1", "--changes", "--json"],
        ),
    ];

    for (name, args) in invocations {
        let argv: Vec<&str> = std::iter::once("onepipeline")
            .chain(args.iter().copied())
            .collect();
        Cli::try_parse_from(&argv).unwrap_or_else(|e| panic!("`{name}` does not parse: {e}"));
    }
}

#[test]
fn the_contract_names_every_command_and_view_this_crate_offers() {
    assert_contract_names(
        "channel command",
        &[
            "`onepipeline next RUN [--filter NAME|SPEC] [--all]`",
            "reply RUN [FILE]",
            "surface RUN --kind KIND --message TEXT",
            "decline-ruling RUN --ruling REF [--reason TEXT] [FILE]",
            "attest RUN REF",
            "stop RUN",
        ],
    );
    assert_contract_names("driver verb", &["onepipeline adopt RUN"]);

    // The views, as the contract lists them.
    let tokens = backticked();
    for view in ["runs", "status", "host", "results", "goals"] {
        assert!(
            tokens.contains(view),
            "the contract no longer lists the `{view}` view"
        );
    }
    assert!(tokens.contains("monitor RUN [--filter NAME|SPEC] [--all]"));
    assert!(tokens.contains("telemetry [--breakdown]"));
    assert!(tokens.contains("telemetry RUN --changes [--json]"));
    assert!(tokens.contains("transcript RUN [NODE]"));
    assert!(tokens.contains("runs --mine"));
}

/// The words the telemetry document writes, gated against the contract that
/// names them.
///
/// Read out of the source rather than through the types: `telemetry` is behind
/// the contract's surface — the document reaches a consumer through the CLI —
/// so this suite cannot build a `BucketName` to ask it what it spells.
#[test]
fn the_contract_names_every_bucket_and_every_usage_party_the_document_writes() {
    let source = std::fs::read_to_string(repo_root().join("src/telemetry.rs"))
        .expect("the telemetry view ships");
    let tokens = backticked();

    for (what, list) in [
        ("bucket", "pub const ALL: [Self; 8]"),
        ("party", "pub const ALL: [Self; 4]"),
    ] {
        let declared: Vec<String> = source
            .split_once(list)
            .unwrap_or_else(|| panic!("telemetry declares its {what} list"))
            .1
            .split_once("];")
            .expect("the list is closed")
            .0
            .split(',')
            .filter_map(|entry| entry.trim().strip_prefix("Self::"))
            .map(wire_word)
            .collect();
        assert!(!declared.is_empty(), "the {what} list is empty");
        for name in declared {
            assert!(
                tokens.contains(&name),
                "the contract does not name the `{name}` {what}"
            );
        }
    }

    // And the fields a party's usage carries, each one a number an operator
    // budgets against.
    for field in ["input", "output", "cache_read", "cache_write", "cost_usd"] {
        assert!(
            tokens.contains(field),
            "the contract does not name the `{field}` usage field"
        );
    }
}

/// One `CamelCase` variant as the wire spells it: `snake_case`.
fn wire_word(variant: &str) -> String {
    let mut out = String::new();
    for (at, letter) in variant.char_indices() {
        if letter.is_uppercase() && at > 0 {
            out.push('_');
        }
        out.extend(letter.to_lowercase());
    }
    out
}

/// Every key `plan writeback-keys --json` prints, in both scopes, as the binary answers it.
fn writeback_keys() -> BTreeSet<String> {
    let printed = std::process::Command::new(env!("CARGO_BIN_EXE_onepipeline"))
        .args(["plan", "writeback-keys", "--json"])
        .output()
        .expect("the binary runs");
    assert!(printed.status.success(), "{printed:?}");
    let keys: Value = serde_json::from_slice(&printed.stdout).expect("one JSON object");
    let scopes: BTreeSet<&str> = keys
        .as_object()
        .expect("an object")
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(scopes, BTreeSet::from(["project", "task"]), "{keys}");
    ["task", "project"]
        .iter()
        .flat_map(|scope| {
            let listed: Vec<String> = keys[*scope]
                .as_array()
                .unwrap_or_else(|| panic!("no {scope} array: {keys}"))
                .iter()
                .map(|key| key.as_str().expect("a key").to_owned())
                .collect();
            let mut sorted = listed.clone();
            sorted.sort();
            sorted.dedup();
            assert_eq!(listed, sorted, "{scope} is not sorted and once: {keys}");
            listed
        })
        .collect()
}

/// The contract's write-back paragraph names exactly the keys `plan writeback-keys` prints,
/// so the vocabulary a host leaves out cannot drift from what the binary states.
#[test]
fn the_writeback_keys_paragraph_names_exactly_what_the_verb_prints() {
    let paragraph = CONTRACT
        .split("\n\n")
        .find(|paragraph| paragraph.starts_with("**What the write-back owns on the store.**"))
        .expect("the contract states what the write-back owns");
    let printed = writeback_keys();
    let tokens = backticked_in(paragraph);
    // Each key it names whole is one the verb prints.
    let whole: BTreeSet<String> = tokens
        .iter()
        .filter(|token| token.starts_with("onepipeline.") && *token != "onepipeline.<field>")
        .cloned()
        .collect();
    assert!(whole.is_subset(&printed), "{whole:?} beyond {printed:?}");
    // A live-edit field is named bare, as the field `onepipeline.<field>` renders.
    let fields = tokens
        .iter()
        .map(|token| format!("onepipeline.{token}"))
        .filter(|key| printed.contains(key));
    let named: BTreeSet<String> = whole.iter().cloned().chain(fields).collect();
    assert_eq!(named, printed);
    assert!(paragraph.contains(r#"`{"task": [<key>...], "project": [<key>...]}`"#));
}

#[test]
fn a_command_outside_the_surface_is_refused() {
    Cli::try_parse_from(["onepipeline", "publish", "run-1"])
        .expect_err("the surface is exactly what the contract names");
}

/// Entry 155 is accepted with the contract left verbatim, so it is where the
/// approved text describing the removed reset is named as superseded: the
/// channel contract's `reset-timer` paragraph and the driver contract's
/// resettable-cron `check-in`, each at the line the entry points at.
#[test]
fn the_removed_reset_names_every_approved_passage_it_supersedes() {
    let record = std::fs::read_to_string(repo_root().join("docs/contract-divergences.md"))
        .expect("the divergence record ships");
    let entry = record
        .split("\n## ")
        .find(|entry| entry.starts_with("155."))
        .expect("the divergence record carries entry 155");
    assert!(entry
        .lines()
        .next()
        .is_some_and(|heading| heading.ends_with("— ACCEPTED")));
    let lines: Vec<&str> = CONTRACT.lines().collect();
    for (line, superseded) in [
        (550, "`oneagentgraph reset-timer RUN MEMBER` for each"),
        (550, "That is the whole check-in reset contract."),
        (296, "beside a resettable-cron `check-in` member"),
    ] {
        assert!(
            lines[line - 1].contains(superseded),
            "docs/contract.md:{line} no longer carries `{superseded}`"
        );
        assert!(
            entry.contains(&format!("`docs/contract.md:{line}`")),
            "entry 155 does not name docs/contract.md:{line}, which says `{superseded}`"
        );
    }
}

#[test]
fn the_dag_scope_graph_is_a_monitor_plus_a_check_in() {
    // The contract's word for the `check-in` member's clock is not held here: the
    // shipped graph restarts it through `reset_on`, because the linked
    // `oneagentgraph` has no other reset (`docs/contract-divergences.md` entry
    // 155). The rest of the sentence holds.
    assert!(CONTRACT
        .contains("the shipped example, `graphs/dag-scope.yaml`, is an observer member beside a"));
    assert!(CONTRACT
        .contains("a host copies it or brings its own, and the engine names no member of it"));

    let text = std::fs::read_to_string(repo_root().join("graphs/dag-scope.yaml"))
        .expect("the dag-scope graph ships");
    // It parses as oneagentgraph's own schema — the library that launches it.
    let graph: GraphConfig =
        onepipeline_testfakes::yaml::from_str(&text).expect("it is a valid graph config");
    assert_eq!(graph.name, "dag-scope");

    let monitor = graph.members.get("monitor").expect("a monitor member");
    let Member::Onejudge(monitor) = monitor else {
        panic!("the monitor is a two-party member");
    };
    match &monitor.judge[..] {
        [JudgeSide::Command(judge)] => assert_eq!(
            judge.command,
            [
                "onemessagebus",
                "serve",
                "--codec",
                "onejudge",
                "--transport-dir",
                "${ONEPIPELINE_RUNS_DIR}/${ONEPIPELINE_RUN_ID}/channel",
                "surfaces",
            ],
            "the monitor's judge side is exactly the adopted bus server command"
        ),
        other => panic!("the contract makes the judge side one command provider, not {other:?}"),
    }

    let check_in = graph.members.get("check-in").expect("a check-in member");
    let Member::Oneharness(check_in) = check_in else {
        panic!("the pacemaker is a single-sided member");
    };
    let schedule = check_in.schedule.clone().expect("it is a cron member");
    let reset_on = serde_json::to_value(
        schedule
            .reset_on
            .clone()
            .expect("a planner's reading restarts the check-in"),
    )
    .expect("the filter serialises");
    assert!(
        reset_on["include"]
            .as_array()
            .is_some_and(|matchers| matchers
                .iter()
                .any(|matcher| matcher["source"] == "pipeline"
                    && matcher["kind"] == "planner-surfaced")),
        "the check-in does not restart on a planner's reading: {reset_on}"
    );
    assert_eq!(
        schedule.every, 1_800,
        "its period is the half hour the shipped graph declares"
    );
}

/// The engine names no member of the observer graph a host runs.
///
/// The words that named one host's members — `monitor`, the observer, and
/// `pacemaker`, its clock — are gone from `src/` and `docs/`: identifiers,
/// comments, help text, messages and documentation describe the observer graph,
/// a scheduled member, an author other than the planner, and the check-in clock
/// instead. What the shipped example graph and personas under `graphs/` and
/// `personas/` call their members is theirs, as examples a host may copy, and the
/// engine reads none of them at runtime.
///
/// **The one allowance, by name, is the `onepipeline monitor` view verb**: it
/// means "watch a run" and names no member. An occurrence is that verb when it
/// is spelled as its invocation (`onepipeline monitor`); as its bare name in
/// backticks in prose (`` `monitor` ``) — provided the next word is not a
/// member, an author, a persona, a profile or a graph, which are the things a
/// member word would name — or with its arguments (`` `monitor RUN``,
/// `` `monitor --all``); as a string on a line that also spells its invocation
/// (the key beside `onepipeline monitor {run}`) or reads clap's name for it
/// (`get_name()`, `find_subcommand(`); or as the verb's own identifiers in code
/// (`Verb::Monitor(..)`, `fn monitor(..)` and calls of it). Every other
/// occurrence fails, named by file and line — a `"monitor"` author or member in
/// a fixture among them. `MonitorArgs` and `monitor_of`-style identifiers are
/// not whole words and are not asked about.
///
/// `CHANGELOG.md` and `docs/contract-divergences.md` are records of what was and
/// are exempt; so are recordings and fixtures under `tests/`, which this walk
/// never enters.
#[test]
fn no_member_word_names_the_observer_graph_in_the_engine_or_its_docs() {
    const VERB: &str = "monitor";
    const NAMED_THINGS: [&str; 7] = [
        "member", "author", "persona", "profile", "graph", "op", "role",
    ];
    fn walk(dir: &Path, into: &mut Vec<PathBuf>) {
        for entry in std::fs::read_dir(dir).expect("a directory to walk") {
            let path = entry.expect("an entry").path();
            if path.is_dir() {
                walk(&path, into);
            } else if path
                .extension()
                .is_some_and(|ext| ext == "rs" || ext == "md")
            {
                into.push(path);
            }
        }
    }
    let is_word = |c: char| c.is_alphanumeric() || c == '_';
    // Whether the whole word at `at` in `line` (lowercased) is the view verb.
    let names_the_verb = |line: &str, lower: &str, at: usize| -> bool {
        let before = &line[..at];
        let after = &line[at + VERB.len()..];
        let spelled = &line[at..at + VERB.len()];
        // `onepipeline monitor`: the verb invoked.
        if before.ends_with("onepipeline ") {
            return true;
        }
        // `Verb::Monitor(..)`, `fn monitor(..)`, `views::monitor(..)`.
        if after.starts_with('(') && (spelled == "monitor" || spelled == "Monitor") {
            return true;
        }
        if spelled != VERB {
            return false;
        }
        // The bare name in backticks, or the name with its arguments.
        if before.ends_with('`') && after.starts_with('`') {
            let rest = after[1..].trim_start_matches(|c: char| !c.is_alphanumeric());
            let next_word: String = rest.chars().take_while(|c| c.is_alphanumeric()).collect();
            return !NAMED_THINGS.contains(&next_word.as_str());
        }
        if before.ends_with('`')
            && (after.starts_with(" RUN")
                || after.starts_with(" <RUN>")
                || after.starts_with(" --"))
        {
            return true;
        }
        // The name as a string: only beside its invocation, or as the name
        // clap gives the verb.
        if before.ends_with('"') && after.starts_with('"') {
            return lower.contains("onepipeline monitor")
                || line.contains("get_name()")
                || line.contains("find_subcommand(");
        }
        false
    };

    let mut files = Vec::new();
    walk(&repo_root().join("src"), &mut files);
    walk(&repo_root().join("docs"), &mut files);
    files.sort();
    let mut offences = Vec::new();
    for path in files {
        if path.ends_with("docs/contract-divergences.md") {
            continue;
        }
        let text = std::fs::read_to_string(&path).expect("a source or document reads");
        for (number, line) in text.lines().enumerate() {
            let lower = line.to_lowercase();
            for word in [VERB, "pacemaker"] {
                let mut from = 0;
                while let Some(found) = lower[from..].find(word) {
                    let at = from + found;
                    from = at + word.len();
                    let whole = !line[..at].chars().next_back().is_some_and(is_word)
                        && !line[at + word.len()..].chars().next().is_some_and(is_word);
                    if !whole || (word == VERB && names_the_verb(line, &lower, at)) {
                        continue;
                    }
                    offences.push(format!(
                        "{}:{}: `{}` names a member of one host's observer graph: {}",
                        path.strip_prefix(repo_root()).unwrap_or(&path).display(),
                        number + 1,
                        &line[at..at + word.len()],
                        line.trim()
                    ));
                }
            }
        }
    }
    assert!(
        offences.is_empty(),
        "the engine names a member of the observer graph; the only allowance is the \
         `onepipeline monitor` view verb:\n{}",
        offences.join("\n")
    );
}

#[test]
fn the_default_node_scope_graph_is_a_worker_and_a_judge() {
    assert!(CONTRACT.contains("a default node-scope config (worker+judge)"));
    let text = std::fs::read_to_string(repo_root().join("graphs/node-scope.yaml"))
        .expect("the node-scope graph ships");
    let graph: GraphConfig =
        onepipeline_testfakes::yaml::from_str(&text).expect("it is a valid graph config");
    assert_eq!(graph.name, "node-scope");

    let worker = graph.members.get("worker").expect("a worker member");
    let Member::Onejudge(worker) = worker else {
        panic!("worker+judge is a two-party member");
    };
    assert!(
        matches!(worker.judge[..], [JudgeSide::Harness(_)]),
        "the node-scope judge is one harness-backed side, not a panel: {:?}",
        worker.judge
    );
    assert_eq!(
        graph.members.len(),
        1,
        "worker+judge is one onejudge member"
    );
}

/// The shipped persona files, and the role each one carries.
///
/// The monitor's file keeps the `orchestrator.yaml` name it shipped under: the
/// orchestrator persona was **rewritten** into the observer, not replaced by a
/// file beside it, so the path a consumer already names keeps resolving. The
/// role is what changed, and the role is what the contract, the graph member,
/// and the channel's author allowlist all spell `monitor`.
const SHIPPED_PERSONAS: [(&str, &str); 3] = [
    ("orchestrator", "monitor"),
    ("check-in", "check-in"),
    ("pr-author", "pr-author"),
];

#[test]
fn every_persona_the_contract_ships_is_present_and_has_both_sides() {
    assert!(CONTRACT.contains(
        "example personas — an observer (at `personas/orchestrator.yaml`, the shipped file \
         the orchestrator persona was rewritten into), `check-in`, `pr-author`"
    ));
    assert!(
        CONTRACT
            .contains("The files under `graphs/` and `personas/` are **examples a host may copy**"),
        "the contract no longer says the shipped graph and personas are examples"
    );
    for (file, role) in SHIPPED_PERSONAS {
        let path = repo_root().join("personas").join(format!("{file}.yaml"));
        let text =
            std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{file} persona ships: {e}"));
        // Through the sibling's own reader, which is the trust boundary a member
        // resolving this file crosses: a persona in a shape it refuses ships
        // broken, and asserting on the YAML alone would not notice.
        let persona = Persona::parse(&text, &format!("personas/{file}.yaml"))
            .unwrap_or_else(|e| panic!("{file} is not a persona oneagentgraph loads: {e}"));
        assert_eq!(
            persona.label(),
            Some(role),
            "personas/{file}.yaml carries the {role} role"
        );
        // What it layers onto a base, read off the merge rather than off the
        // file: that is the config the member is actually launched with.
        let effective = merge("{}\n", "an empty base config", &persona)
            .unwrap_or_else(|e| panic!("{file} does not layer onto a base config: {e}"));
        assert!(
            effective.pointer("/system_prompt").is_some(),
            "{file} states the agent's role"
        );
        assert!(
            effective.pointer("/user/persona").is_some(),
            "{file} states the supervisor's review bar"
        );
    }
}

/// The monitor persona's own account of its allowlist is the allowlist.
///
/// The persona is the only thing the member ever reads, so a persona naming an
/// op the channel refuses sends it to be refused every run, and one silent about
/// an op the channel allows leaves that op unreachable however carefully it was
/// wired. Both directions, off the same `allows` the channel enforces with.

#[test]
fn the_pr_author_never_blocks_publication() {
    assert!(
        CONTRACT.contains("Drafting is never on the publication path."),
        "the contract no longer keeps the drafting dispatch off the publication path"
    );
    assert!(
        CONTRACT.contains(
            "the change request opens with no body and the node settles on its \
                           publication as before"
        ),
        "the contract no longer says what a drafting dispatch that ended badly costs"
    );
    let text = std::fs::read_to_string(repo_root().join("personas/pr-author.yaml"))
        .expect("the pr-author persona ships");
    // The persona is wrapped prose, so match on its words rather than its line
    // breaks.
    let flattened = text.split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(
        flattened.contains("not on the publication path"),
        "the persona itself says the dispatch is not on the publication path"
    );
}

/// Every divergence the record raises, and the name its ruling adopted.
///
/// A divergence is closed by the contract *saying* the thing, so each entry
/// gates both halves: the record marks the item resolved, and the contract names
/// what was ruled. An entry that quietly loses its ruling, or a contract that
/// stops naming it, fails here.
const RULINGS: &[(&str, &str)] = &[
    ("1.", "ConfigRef"),
    ("2.", "SessionRequest"),
    ("3.", "DispatchOutcome"),
    ("4.", "node_label"),
    ("5.", "min_free_mem"),
    ("6.", "PipelineKind"),
    ("7.", "completed_steps"),
    ("8.", "cross-dag-satisfied"),
    ("9.", "publication_wait"),
    ("23.", "drive GRAPH"),
    ("24.", "NodeControls"),
    ("25.", "drive-run RUN"),
    ("26.", "nothing else able to move"),
    // Narrowed by entry 107: the taking-over stands for an undriven run, and a
    // `PARKED` one is refused.
    (
        "27.",
        "ending a driver a recorded stop names that is still winding down politely",
    ),
    ("28.", "`attempt`, `attempts`"),
    ("29.", "inherits both"),
    ("30.", "--launch-config FILE"),
    ("31.", "shaped event view beside the surface"),
    ("32.", "any run of characters including none"),
    ("34.", "body-not-drafted"),
    ("43.", "`ONETASKGRAPH_BIN` names nothing"),
    ("44.", "links the store, it does not drive a binary"),
    ("63.", "--correlation C"),
    ("74.", "holds any node that is not `done`"),
    (
        "75.",
        "`onemessagebus`'s own `docs/contract.md` is the one source of that shape",
    ),
    ("77.", "The planner channel runs on `onemessagebus`"),
    ("78.", "Surface kinds are an open vocabulary"),
    ("79.", "edit-applied"),
    ("81.", "the CLI is argument parsing over them"),
    ("82.", "held under `workspace`"),
    ("83.", "pool-maintenance"),
    ("89.", "some slot ran, is `unavailable` or is `broken`"),
    (
        "90.",
        "`branch_template` is a key of launch-config `schema_version: 11`",
    ),
    (
        "91.",
        "onepipeline::plan::check_criteria(task: &str) -> Result<(), CriteriaRule>",
    ),
    (
        "94.",
        "`template_root` and `require_rendered` are keys of launch-config `schema_version: 12`",
    ),
    (
        "96.",
        "A decision about a node a committed edit removed is discharged by that edit.",
    ),
    (
        "97.",
        "a driver closing out stops it at the next identity boundary",
    ),
    (
        "99.",
        "a `WatchEnding` is `Settled`, `NothingDriving`, `SurfaceWaiting`, `Elapsed`, \
         `NodeSettled(node)` or `RunChanged`, exiting `0`, `3`, `4`, `5`, `6` and `7`",
    ),
    (
        "100.",
        "**`change-review-draft`**: status `done`, the checks green and the change request \
         **kept as a draft for its user's review**",
    ),
    // The channel paragraph's named binding, which the ruling holds on a settled
    // run as on a live one, and never as the run's own completion request.
    (
        "101.",
        "`--correlation C` binds it to the question `C` names",
    ),
    (
        "103.",
        "A run nothing drives reads as ended, paused, or left with work it could move",
    ),
    // The channel paragraph's claim-time refusal: a record the reconciler cannot
    // decode is answered by name rather than discarded.
    (
        "104.",
        "**Every envelope the reconciler claims is answered.**",
    ),
    (
        "102.",
        "**the absence of a `driver-exited` after the last `driver-adopted`, on a driver proved \
         over, is how a crash reads**",
    ),
    // The run-end hooks paragraph's adoption epoch, with both of its conditions.
    (
        "105.",
        "**Adopting a live graph starts a new epoch when the hook it carries was fired over a \
         live graph**",
    ),
    // Where a plan lives, when it spans sources: a home project and its members.
    (
        "106.",
        "**A plan spanning sources is a home project plus the member projects its \
         `onetaskgraph.members` names**",
    ),
    // onepipeline#528: a live driver gone quiet is still driving the run.
    ("107.", "**`PARKED` is a live driver, and is driven.**"),
    // onepipeline#320: only what names a node an envelope awaiting a live note's
    // answer names waits for that answer.
    (
        "108.",
        "**An envelope claimed behind one awaiting a live note's answer is held, in claim \
         order, only when it names a node the envelope awaiting the answer names, or a node \
         an envelope already held behind it names; any other envelope is judged and applied \
         on the pass that claims it.**",
    ),
    // onepipeline#561: a died dispatch's guidance names its landing or its retirement
    // before it offers a branch as recoverable.
    (
        "109.",
        "**say where the work stands, in exactly one of three forms: landed, retired, or a \
         branch that may carry finished work**",
    ),
    // ai-orchestrator#1508: a lifecycle node's work kept on a branch rather than landed.
    (
        "110.",
        "`\"preserve\"`, which keeps the node's work rather than landing it",
    ),
    // ai-orchestrator#1508: a preserve node's session starts from a kept branch it depends on.
    (
        "112.",
        "several select the candidate whose stacking chain contains every other candidate",
    ),
    // The repository publication boundary: the manager's rulings on what this build
    // decided beyond the approved interface, stated by the contract's own paragraph.
    (
        "116.",
        "every write-back write a store whose configuration opts into the boundary makes",
    ),
    // engine-links-onevcs: a timed-out check wait `onevcs` left armed is re-read, not
    // re-dispatched.
    (
        "117.",
        "An **armed** `checks-unsettled` is recovered the same way",
    ),
    // op-link-linear-store: every run has a public id, which `status --json` carries.
    (
        "135.",
        "`public_id` is what the run is named by wherever the destination is not private",
    ),
    ("137.", "onepipeline.projected_status"),
    // The store owns task visibility: a node's classification is its task's own, never its
    // project's, and the guidance coordinates one private plan.
    (
        "140.",
        "never its project's: a public task of a private coordinating project is public",
    ),
    // op-journal-scaling: the bus's byte-offset cursor adds two files to the channel layout.
    ("143.", "`replies-cursor.json.offset`"),
    // The 0.9.5 link: the marked bus copy is re-decided against it, wording kept.
    ("147.", "decided against `onemessagebus`"),
    ("149.", "planner-surface-dropped"),
    // The 0.11.1 link: validators are gone from the bus, and the contract says so.
    ("153.", "`onemessagebus` 0.11.1 has no validators"),
    // The heads read heads a writers'-form line of an unparsed kind by its opening, even
    // where the complete reader refuses its middle.
    ("156.", "which is headed by its opening"),
    // The loader gains a third refusal source, carrying onevcs's verdict rather than a rule
    // of the engine's own.
    (
        "158.",
        "Release adoptions onevcs says can never complete are refused at load",
    ),
    // The reader records, plan-node choices and step outputs its node's task directed.
    ("159.", "Step outputs and the items that quote them"),
    // The 0.11.2 link: the marked bus copy was re-decided against it, wording kept. Entry 203
    // re-decides it against 0.11.3, the release linked now.
    ("167.", "decided against `onemessagebus`"),
    ("188.", "close_change_request"),
    ("192.", "**`reparent` takes an optional `consumes`**"),
    (
        "193.",
        "and `images-unbound` when the document references a local image",
    ),
    ("196.", "finds a task's change request **open**"),
    ("197.", "**A body the engine wrote passes.**"),
    // The 0.11.3 link: the marked bus copy is re-decided against it, wording kept.
    ("203.", "decided against `onemessagebus` 0.11.3"),
];

/// A plan spanning sources, as the contract's block states it: the store's own two member
/// keys, and the task record a loaded node carries — the home's naming no source, a member's
/// naming its own — parsed by this crate's `TaskRecord` and written back as the block spells
/// it, so the documented field and the serialized one cannot drift apart.
#[test]
fn a_member_tasks_record_names_its_source_as_the_contract_spells_it() {
    let block: Value = serde_json::from_str(&fenced_block_naming("json", "\"multi_source_plan\""))
        .expect("the multi-source block is JSON");
    let block = &block["multi_source_plan"];
    assert_eq!(
        block["members_key"],
        onetaskgraph_plugin_api::MetadataKey::MEMBERS_KEY
    );
    assert_eq!(
        block["member_of_key"],
        onetaskgraph_plugin_api::MetadataKey::MEMBER_OF_KEY
    );
    let launched = block["launched"].as_str().expect("a launched id");
    let (home_source, _) = launched.split_once(':').expect("a qualified id");
    let member_source = block["members"][0]
        .as_str()
        .and_then(|member| member.split_once(':'))
        .map(|(source, _)| source)
        .expect("a qualified member");
    assert_ne!(home_source, member_source, "a member is in another source");

    let parsed = |key: &str| -> TaskRecord {
        let record: TaskRecord =
            serde_json::from_value(block[key].clone()).expect("the task record parses");
        assert_eq!(
            serde_json::to_value(&record).expect("serializes"),
            block[key],
            "{key} is written back otherwise than the contract spells it"
        );
        record
    };
    assert_eq!(parsed("home_task_record").source, None);
    assert_eq!(
        parsed("member_task_record")
            .source
            .as_ref()
            .map(onetaskgraph_plugin_api::SourceName::as_str),
        Some(member_source)
    );
    let tokens = backticked();
    for token in ["source", "task_record", "TaskRequest.include_members"] {
        assert!(
            tokens.contains(token),
            "the contract no longer names `{token}`"
        );
    }
}

#[test]
fn every_recorded_divergence_is_ruled_on_or_states_the_proposal_it_waits_on() {
    let divergences = std::fs::read_to_string(repo_root().join("docs/contract-divergences.md"))
        .expect("the divergence record ships");

    let sections: Vec<&str> = divergences.split("\n## ").skip(1).collect();
    assert!(sections.len() >= RULINGS.len(), "{sections:?}");
    let section_of = |number: &str| {
        sections
            .iter()
            .find(|section| section.starts_with(number))
            .unwrap_or_else(|| panic!("the record has no divergence {number}"))
    };

    // Every entry a ruling has not closed is a proposal the planner who owns the
    // contract has not answered. It is recorded and marked, never resolved from
    // this repository — which is the whole point of the file. Matched by the
    // entry's own number rather than by its position, so a later ruling does not
    // have to be renumbered into the leading block to be recognised.
    for section in &sections {
        let heading = section.lines().next().expect("a heading");
        if RULINGS
            .iter()
            .any(|(number, _)| heading.starts_with(number))
        {
            continue;
        }
        // Or superseded by a later entry, which is the third state an unruled
        // divergence can be in: the proposal was answered by a *better* proposal
        // from this repository, not by a ruling. It stays for its history and
        // says where its shape went, and the entry it names has to be one the
        // record still carries and still open — a pointer at a resolved or
        // missing entry is a shape nobody is holding.
        if let Some((_, superseder)) = heading.split_once("— SUPERSEDED BY ") {
            let superseder = format!("{}.", superseder.trim());
            let later = sections
                .iter()
                .find(|section| section.starts_with(&superseder))
                .unwrap_or_else(|| {
                    panic!("`{heading}` names entry {superseder}, which the record does not have")
                });
            assert!(
                later.lines().next().expect("a heading").ends_with("— OPEN"),
                "`{heading}` is superseded by an entry that is not itself open"
            );
            assert!(
                section.contains("Superseded by entry"),
                "divergence `{heading}` is marked superseded and its prose does not say so"
            );
            continue;
        }
        // Or accepted with the contract left verbatim: the planner ruled the
        // proposal in and directed that `docs/contract.md` stay unedited, so the
        // entry is where the superseded approved text is named. It records the
        // ruling and points at each passage by line, and every line it points at
        // is one the contract has, so a pointer cannot outlive the text it names.
        if heading.ends_with("— ACCEPTED") {
            assert!(
                section.contains("**Ruling:"),
                "divergence `{heading}` is marked accepted but records no ruling"
            );
            let lines: Vec<usize> = section
                .split("`docs/contract.md:")
                .skip(1)
                .map(|rest| {
                    rest.split('`')
                        .next()
                        .and_then(|number| number.parse().ok())
                        .unwrap_or_else(|| panic!("`{heading}` names a contract line oddly"))
                })
                .collect();
            assert!(
                !lines.is_empty(),
                "divergence `{heading}` is accepted and names no contract passage it supersedes"
            );
            for line in lines {
                assert!(
                    (1..=CONTRACT.lines().count()).contains(&line),
                    "`{heading}` names docs/contract.md:{line}, which the contract does not have"
                );
            }
            continue;
        }
        assert!(
            heading.ends_with("— OPEN"),
            "an unruled divergence is not marked open: {heading}"
        );
        assert!(
            section.contains("**Proposal"),
            "divergence `{heading}` is open and states no proposal"
        );
    }

    for (number, named) in RULINGS {
        let section = section_of(number);
        let heading = section.lines().next().expect("a heading");
        assert!(
            heading.ends_with("— RESOLVED"),
            "divergence {number} is not marked resolved: {heading}"
        );
        assert!(
            section.contains("**Ruling:"),
            "divergence {number} is marked resolved but records no ruling"
        );
        // `executor_has_capacity` is the one name the record and the contract
        // shared before any ruling; every other is what a ruling adopted.
        assert!(
            CONTRACT.contains(named),
            "the contract does not name `{named}`, which divergence {number} was ruled onto it"
        );
    }
    assert!(CONTRACT.contains("executor_has_capacity"));
}

/// The `draft` field and the two environment names entry 69 proposes are what
/// this build carries, at the surfaces this file can reach.
///
/// The field: named in the contract's own reserved-key list, and a field of the
/// plan schema that round-trips as `body` does — omitted when false, carried when
/// true. The names: what the README documents a dispatch's environment as, since
/// the constants themselves are engine vocabulary `src/lifecycle.rs` holds to the
/// same block. Both directions, so a field or a name this build grows without a
/// line in that entry fails here as loudly as one the entry names that this build
/// dropped.
#[test]
fn the_draft_closeout_is_what_the_divergence_record_names() {
    let block = divergence_block("69.");
    let fields: Vec<String> =
        serde_json::from_value(block["node_fields"].clone()).expect("entry 69 names its fields");
    assert_eq!(fields, vec!["draft".to_string()]);
    for field in &fields {
        assert!(
            CONTRACT.contains(&format!("`{field}`")),
            "the contract's reserved-key list does not name `{field}`"
        );
    }
    let written = serde_json::to_value(Node {
        id: "held".into(),
        repo: Some("github.com/owner/name".into()),
        title: Some("feat: hold it".into()),
        draft: true,
        ..Node::default()
    })
    .expect("a node serialises");
    assert_eq!(written["draft"], json!(true));
    let read: Node = serde_json::from_value(written).expect("it re-reads");
    assert!(read.draft);
    let omitted = serde_json::to_value(Node::default()).expect("a node serialises");
    assert!(
        omitted.get("draft").is_none(),
        "`draft` is written when false, so a plan no longer round-trips as the file wrote it"
    );

    let environment: Vec<String> =
        serde_json::from_value(block["environment"].clone()).expect("entry 69 names the names");
    assert_eq!(
        environment,
        vec![
            "ONEVCS_SESSION".to_string(),
            "ONEPIPELINE_RUNS_DIR".to_string()
        ]
    );
    let readme = std::fs::read_to_string(repo_root().join("README.md")).expect("the README ships");
    for name in &environment {
        assert!(
            readme.contains(name),
            "the README does not document `{name}`, which entry 69 says every dispatch carries"
        );
    }
    // The opening sentence is the one the approved contract's drafter has always
    // been given, and the entry says so byte for byte.
    assert_eq!(
        block["drafting_task"]["opening"].as_str(),
        Some(
            "Read this branch's diff and write the change request's body, following the \
             repository's own template. The task this branch delivered:"
        )
    );
}

/// The `publish` field and the `preserved` settlement entry 110 records are what
/// this build carries, at the surfaces this file can reach.
///
/// The field: named by the contract under its own name and its reserved metadata
/// key, read for each value the entry names and written back as the entry says —
/// the default omitted, `preserve` as the bare word — and any other value refused.
/// The settlement: the outcome and every word `remote` can carry named by the
/// contract, the words held to the sibling's own spelling of `Preservation`, and
/// the settlement's fields to what a kept branch's summary entry carries. The
/// outcome constant itself is engine vocabulary, which `engine::tests` holds to the
/// same block.
#[test]
fn the_preserve_closeout_is_what_the_divergence_record_names() {
    let block = divergence_block("110.");
    let fields: Vec<String> =
        serde_json::from_value(block["node_fields"].clone()).expect("entry 110 names its field");
    assert_eq!(fields, vec!["publish".to_string()]);
    let tokens = backticked();
    let key = block["metadata_key"]
        .as_str()
        .expect("entry 110 names the key");
    assert_eq!(key, format!("onepipeline.{}", fields[0]));
    for named in [fields[0].as_str(), key] {
        assert!(
            tokens.contains(named),
            "the contract does not name `{named}`"
        );
    }

    let values: Vec<String> =
        serde_json::from_value(block["values"].clone()).expect("entry 110 names the values");
    let read: Vec<Publish> = values
        .iter()
        .map(|value| {
            serde_json::from_value::<Node>(json!({"id": "spike", "publish": value}))
                .unwrap_or_else(|error| panic!("`publish: {value}` does not read: {error}"))
                .publish
        })
        .collect();
    assert_eq!(read, vec![Publish::Land, Publish::Preserve]);
    for (value, publish) in values.iter().zip(&read) {
        assert_eq!(publish.as_str(), value);
        assert!(
            CONTRACT.contains(&format!("`\"{value}\"`")),
            "the contract does not state `\"{value}\"`"
        );
    }
    assert_eq!(block["default"], json!(Publish::default().as_str()));
    let written = serde_json::to_value(Node {
        id: "spike".into(),
        publish: Publish::Preserve,
        ..Node::default()
    })
    .expect("a node serialises");
    assert_eq!(written["publish"], json!("preserve"));
    let omitted = serde_json::to_value(Node::default()).expect("a node serialises");
    assert!(
        omitted.get("publish").is_none(),
        "`publish` is written at its default, so a plan no longer round-trips as written"
    );
    let refused = serde_json::from_value::<Node>(json!({"id": "spike", "publish": "keep"}))
        .expect_err("a value that is neither word is refused");
    assert!(
        refused
            .to_string()
            .contains("`publish` is `land` or `preserve`"),
        "{refused}"
    );

    let outcomes: Vec<String> =
        serde_json::from_value(block["outcomes"].clone()).expect("entry 110 names the outcome");
    assert_eq!(outcomes, vec!["preserved".to_string()]);
    assert_eq!(block["status"], json!("done"));
    let remotes: Vec<String> =
        serde_json::from_value(block["remote"].clone()).expect("entry 110 names the remote words");
    let spelled: Vec<Value> = [
        onevcs::Preservation::Pushed,
        onevcs::Preservation::AlreadyOnOrigin,
        onevcs::Preservation::NoRemote,
    ]
    .iter()
    .map(|outcome| serde_json::to_value(outcome).expect("a preservation serialises"))
    .collect();
    assert_eq!(
        remotes.iter().map(|word| json!(word)).collect::<Vec<_>>(),
        spelled,
        "entry 110's remote words are not the sibling's own"
    );
    for word in outcomes.iter().chain(&remotes) {
        assert!(tokens.contains(word), "the contract does not name `{word}`");
    }

    let settled: BTreeSet<String> = serde_json::from_value(block["settlement_fields"].clone())
        .expect("entry 110 names the settlement's fields");
    let mut carried = preserved_fields();
    carried.remove("outcome");
    assert_eq!(
        settled, carried,
        "a kept branch's summary entry does not carry the settlement entry 110 names"
    );
    for field in &settled {
        assert!(
            tokens.contains(field),
            "the contract does not name `{field}`"
        );
    }
}

/// The sentence entry 54 proposes to amend is one the contract still carries.
///
/// The entry is open, so the contract says nothing about what a live edit does to
/// a node's `consumes` and there is no fenced block to drive. What can drift is
/// the entry's *citation*: an amendment that reworded the `retry` paragraph would
/// leave the register naming a sentence nobody can find, and an open proposal
/// nothing gates quietly stops being true.
#[test]
fn the_consumes_divergence_quotes_a_sentence_the_contract_still_carries() {
    let record = std::fs::read_to_string(repo_root().join("docs/contract-divergences.md"))
        .expect("the divergence record ships");
    let entry = record
        .split("\n## ")
        .find(|entry| entry.starts_with("54."))
        .expect("the divergence record carries entry 54");
    let quoted = entry
        .lines()
        .skip_while(|line| !line.starts_with("> "))
        .take_while(|line| line.starts_with("> "))
        .map(|line| line.trim_start_matches("> "))
        .collect::<Vec<_>>()
        .join(" ");
    assert!(
        !quoted.is_empty(),
        "entry 54 quotes no sentence of the contract"
    );
    let contract = CONTRACT.split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(
        contract.contains(&quoted),
        "entry 54 names a sentence the contract no longer carries: {quoted}"
    );
    assert!(
        !contract.contains("consumes` with it"),
        "the contract now states what an edit does to `consumes`; entry 54 has been ruled on"
    );
}

/// The templated adoption instruction this build renders is exactly what the
/// divergence record proposes, at both sites and inside the frame.
///
/// The contract is committed as approved and names none of it, so entry 53 is the
/// only place it is written down — and a divergence nothing gates quietly stops
/// being true. The entry's own block is the source: the template written there is
/// one a producer could declare, and what it renders to is what a worker reads.
#[test]
fn the_templated_adoption_instruction_is_what_the_divergence_record_names() {
    let block = divergence_block("53.");

    // The three sentences the entry names are this crate's own constants, so a
    // build that reworded one fails here rather than leaving the record wrong.
    assert_eq!(
        block["default_instruction"].as_str(),
        Some(DEFAULT_ADOPTION_INSTRUCTION),
        "entry 53 names a different default instruction than this crate publishes"
    );
    assert_eq!(
        block["observed_state"].as_str(),
        Some(OBSERVED_STATE),
        "entry 53 names a different observed-state frame than this crate publishes"
    );
    assert_eq!(
        block["heading"].as_str(),
        Some(CROSS_REPO_REFERENCES_HEADING),
    );
    let variables: Vec<String> =
        serde_json::from_value(block["variables"].clone()).expect("entry 53 names its variables");
    assert_eq!(
        variables, ADOPTION_INSTRUCTION_VARIABLES,
        "entry 53 names a different variable set than this crate publishes"
    );

    // The row, and the producer's own template on it. Both are the entry's.
    let row = &block["row"];
    let field = |key: &str| {
        row[key]
            .as_str()
            .unwrap_or_else(|| panic!("entry 53's row states `{key}`"))
            .to_owned()
    };
    let reference = CrossRepoReference {
        dependency: field("dependency"),
        repository: field("repository"),
        branch: field("branch"),
        commit: field("commit"),
        release_target: field("release_target"),
        version: field("version"),
        adoption_instructions: Some(
            block["adoption_instructions"]
                .as_str()
                .expect("entry 53 states the template")
                .parse()
                .expect("the template entry 53 states is one `onevcs` accepts"),
        ),
    };
    let rendered = block["rendered"]
        .as_str()
        .expect("entry 53 states what its template renders to");
    assert_eq!(
        reference.instruction(),
        rendered,
        "the template entry 53 states does not render what it says it does"
    );

    // Both sites, through this crate's own API rather than through a dispatch:
    // the block a node's task carries, and the note its arrival is delivered as.
    let node = Node {
        id: "consumer".into(),
        persona: Some("engineer".into()),
        task: Some(
            "## What\nbuild against the released engine\n\n## Acceptance criteria\n- it builds"
                .into(),
        ),
        ..Node::default()
    };
    let references = [reference];
    let calls: Vec<String> =
        serde_json::from_value(block["api"]["calls"].clone()).expect("entry 53 names its calls");
    assert_eq!(calls, ["adoption_instructions", "arrival_note"]);
    assert_eq!(block["api"]["module"].as_str(), Some("onepipeline::plan"));

    for (site, text) in [
        ("the reference block", node.rendered_task_with(&references)),
        ("the arrival note", arrival_note(&references)),
    ] {
        assert!(
            text.contains(rendered),
            "{site} does not carry the producer's own instruction:\n{text}"
        );
        // And it is enclosed by the frame, so a worker cannot read it as a bar.
        let opened = text
            .find(OBSERVED_STATE)
            .unwrap_or_else(|| panic!("{site} states no observed-state frame:\n{text}"));
        assert!(
            opened < text.find(rendered).expect("the instruction is there"),
            "{site} renders the instruction ahead of the frame that holds it:\n{text}"
        );
    }
    // The one rendering both sites share, reachable on its own.
    assert!(adoption_instructions(&references).contains(rendered));
    assert!(adoption_instructions(&[]).is_empty());

    // A producer that declares none is unaffected: the same call, the engine's
    // own default, and no template anywhere in it.
    let undeclared = CrossRepoReference {
        adoption_instructions: None,
        ..references[0].clone()
    };
    assert!(adoption_instructions(&[undeclared]).contains(DEFAULT_ADOPTION_INSTRUCTION));
}

/// The adoption flags are the one CLI extension the contract has not yet
/// approved, so entry 42 and the parser gate each other until the planner rules.
#[test]
fn the_adoption_flags_are_exactly_the_open_divergence_the_record_names() {
    let divergences = std::fs::read_to_string(repo_root().join("docs/contract-divergences.md"))
        .expect("the divergence record ships");
    let entry = divergences
        .split("\n## ")
        .find(|section| section.starts_with("42."))
        .expect("the divergence record carries entry 42");
    assert!(entry
        .lines()
        .next()
        .is_some_and(|line| line.ends_with("— OPEN")));
    assert!(entry.contains("`onepipeline adopt RUN [--attach|--detach]`"));
    assert!(CONTRACT.contains("`onepipeline adopt RUN` attaches"));
    assert!(!CONTRACT.contains("adopt RUN [--attach|--detach]"));
    let readme = std::fs::read_to_string(repo_root().join("README.md")).expect("the README ships");
    assert!(readme.contains("the same `--attach`/`--detach` pair `start` does"));

    Cli::try_parse_from(["onepipeline", "adopt", "run-1", "--attach"])
        .expect("the proposed attached form parses");
    Cli::try_parse_from(["onepipeline", "adopt", "run-1", "--detach"])
        .expect("the proposed detached form parses");
    Cli::try_parse_from(["onepipeline", "adopt", "run-1", "--attach", "--detach"])
        .expect_err("the proposed alternatives refuse each other");
}

/// The verb a consumer checks a plan with, and the flags the contract spells.
///
/// A test about the *surface* rather than about the loader: the journeys in
/// `tests/e2e/plan_check.rs` drive what it does. This is the gate that stops the
/// document and the argument parser drifting — a flag renamed here without the
/// contract saying so is interface drift, and a consumer pins to the spelling.
#[test]
fn the_plan_check_verb_is_the_one_the_contract_spells() {
    let contract = CONTRACT.split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(
        contract.contains("`onepipeline plan check <SOURCE:PROJECT> [--check <PATH>]... [--json]`"),
        "the contract no longer states the `plan check` command line"
    );
    for claim in [
        "first the engine's own plan loader",
        "`ONEPIPELINE_PLAN_CHECK_SCHEMA=1` in its environment",
        "the registered checks do **not** run",
        "carry `\"source\": \"engine\"`",
    ] {
        assert!(
            contract.contains(claim),
            "the contract no longer states '{claim}'"
        );
    }

    let plan = Cli::command()
        .get_subcommands()
        .find(|sub| sub.get_name() == "plan")
        .expect("the binary offers `plan`")
        .clone();
    let check = plan
        .get_subcommands()
        .find(|sub| sub.get_name() == "check")
        .expect("`plan` offers `check`")
        .clone();
    let flags: BTreeSet<String> = check
        .get_arguments()
        .filter_map(|arg| arg.get_long().map(str::to_string))
        .collect();
    assert!(
        flags.contains("check") && flags.contains("json"),
        "{flags:?}"
    );

    // And it parses the way the contract writes it: repeatable `--check`, in the
    // order the flags were given.
    let parsed = Cli::parse_from([
        "onepipeline",
        "plan",
        "check",
        "otg:plan-store",
        "--check",
        "./first",
        "--check",
        "./second",
        "--json",
    ]);
    let Command::Plan(onepipeline::cli::PlanCommand::Check(args)) = parsed.command else {
        panic!("`plan check` did not parse as itself");
    };
    assert_eq!(args.project, "otg:plan-store");
    assert!(args.json);
    assert_eq!(
        args.checks,
        vec![PathBuf::from("./first"), PathBuf::from("./second")]
    );
}

/// A registered check's refusal may carry the item a refused `start` raises, and
/// that item is the very `HumanItemInput` `human-items raise --input` takes: the
/// contract's example decodes and validates as one, survives a round trip, and its
/// keys are exactly the four the amendment names. The same amendment's switch,
/// `--verify-user-words`, is one the parser offers, absent by default.
#[test]
fn a_check_refusal_carries_a_raisable_human_item() {
    use onepipeline::human_items::HumanItemInput;
    let answer: serde_json::Value = serde_json::from_str(&fenced_block_naming(
        "json plan-check-human-item",
        "human_item",
    ))
    .expect("the example is JSON");
    let refusals = answer["refusals"]
        .as_array()
        .expect("an answer carries refusals");
    let mut carried = 0;
    for refusal in refusals {
        let keys: BTreeSet<&str> = refusal
            .as_object()
            .expect("a refusal is an object")
            .keys()
            .map(String::as_str)
            .collect();
        assert!(
            keys.is_subset(&BTreeSet::from(["node", "field", "reason", "human_item"])),
            "{keys:?}"
        );
        let Some(item) = refusal.get("human_item") else {
            continue;
        };
        let decoded: HumanItemInput =
            serde_json::from_value(item.clone()).expect("the item is a raisable HumanItemInput");
        assert_eq!(serde_json::to_value(&decoded).expect("it encodes"), *item);
        carried += 1;
    }
    assert_eq!(
        carried, 1,
        "the example shows one refusal with and one without"
    );
    assert_eq!(refusals.len(), 2);

    let mut stale = refusals[0]["human_item"].clone();
    stale["schema_version"] = serde_json::json!(2);
    assert!(serde_json::from_value::<HumanItemInput>(stale).is_err());

    let contract = CONTRACT.split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(
        contract.contains("`plan check` gains `--verify-user-words`, a switch absent by default")
    );
    let parse = |extra: &[&str]| {
        let argv = [
            &["onepipeline", "plan", "check", "otg:plan-store"][..],
            extra,
        ]
        .concat();
        let Command::Plan(onepipeline::cli::PlanCommand::Check(args)) =
            Cli::parse_from(argv).command
        else {
            panic!("`plan check` did not parse as itself");
        };
        args.verify_user_words
    };
    assert!(!parse(&[]));
    assert!(parse(&["--verify-user-words"]));
}

/// The README's own copy of the `plan check` interface, reconciled clause by
/// clause with the contract it copies.
///
/// The README states the wire and the exit codes in an operator's prose, which
/// is a second copy of the contract — and a consumer writes a check against
/// whichever of the two it read. A gate that sampled a few phrases out of that
/// passage would let the copy drift in everything it did not sample, so this
/// reconciles the **whole** passage: every backticked token it writes has to be
/// one the contract's own plan-check paragraph writes, every claim it makes in
/// prose is paired with the contract clause that licenses it, the exit codes are
/// asserted against the constants the binary exits with **and** against the
/// contract, the flags against the argument parser that offers them, and the
/// example it shows against the parser that has to accept it.
///
/// The contract side is that paragraph and the amendment that changed what the
/// verb gathers and offers, rather than the whole document: a token this passage
/// uses is only licensed by the passages it is a copy of.
#[test]
fn the_readmes_plan_check_passage_is_a_gated_copy_of_the_contract() {
    let raw = std::fs::read_to_string(repo_root().join("README.md")).expect("the README ships");
    // Wrapped prose on both sides, so match on words rather than line breaks.
    let readme = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    let paragraph = |opening: &str| {
        CONTRACT
            .lines()
            .find(|line| line.contains(opening))
            .unwrap_or_else(|| panic!("the contract has a paragraph opening {opening:?}"))
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
    };
    let contract = format!(
        "{} {}",
        paragraph("**A plan is checkable without launching it"),
        paragraph(
            "**A plan launches on any host, and its preflight reports every defect at once.**"
        )
    );
    let passage = readme
        .split_once("A plan is checkable before it is launched")
        .expect("the README has a plan-check passage")
        .1
        .split_once("The run's own record does not move")
        .expect("that passage ends where the README says it does")
        .0
        .to_string();

    // The invocation the passage shows is one the binary accepts, taken out of
    // the prose so a fence marker is not read as one of its tokens. A README
    // that showed a command the parser refuses is the drift a reader meets
    // first.
    let (before, rest) = passage
        .split_once("```bash ")
        .expect("the passage shows an example invocation");
    let (example, after) = rest
        .split_once(" ```")
        .expect("that example's fence closes");
    let parsed = Cli::try_parse_from(example.split_whitespace()).unwrap_or_else(|error| {
        panic!("the README shows `{example}`, which does not parse: {error}")
    });
    assert!(
        matches!(
            parsed.command,
            Command::Plan(onepipeline::cli::PlanCommand::Check(_))
        ),
        "the README's example is not a `plan check`: {example}"
    );
    let prose = format!("{before}{after}");

    // The wire, mechanically: every backticked run in the passage is one the
    // contract's own paragraph writes. No hand-picked list, so a field, a key, a
    // flag, or a literal added to the README without the contract stating it
    // fails here. A run the README elides with `...` is reconciled by the parts
    // it did write, because an elision is a shortening of the contract's shape
    // rather than a claim of its own.
    for token in backticked_runs(&prose) {
        for part in token
            .split("...")
            .map(str::trim)
            .filter(|part| !part.is_empty())
        {
            assert!(
                contract.contains(part),
                "the README's plan-check passage writes `{token}`, and the contract's \
                 plan-check paragraph does not state '{part}'"
            );
        }
    }

    // And the prose, clause by clause: each claim the passage makes, paired with
    // the contract clause it is a copy of. The two are worded for different
    // readers, so each side is asserted against its own document — and either
    // one rewritten without the other fails this.
    for (stated, licensed) in [
        (
            "every refusal `start` makes before it dispatches anything, and no other rule",
            "every refusal `onepipeline start` would make before dispatching anything, and no other rule",
        ),
        (
            "Each repeatable `--check <PATH>` names an executable, resolved against the directory the verb ran in",
            "a repeatable `--check <PATH>` flag naming an executable, resolved against the working directory `plan check` was run from",
        ),
        (
            "handed the **loaded** plan as one JSON document on its stdin",
            "spawned with the loaded plan as a single JSON document on its **stdin**",
        ),
        ("every default resolved", "with every default already resolved"),
        (
            "each node carrying its task's own metadata map verbatim",
            "the store's own metadata map for that task, verbatim",
        ),
        (
            "`ONEPIPELINE_PLAN_CHECK_SCHEMA=1` in its environment",
            "`ONEPIPELINE_PLAN_CHECK_SCHEMA=1` in its environment",
        ),
        (
            "answers on stdout with `{\"refusals\": [...]}`",
            "On **stdout** a check answers with one JSON object, `{\"refusals\":",
        ),
        ("and exit 0", "A check that ran answers with exit status **0**"),
        (
            "`node` and `field` present on each and null where it is about neither",
            "`node` and `field` are always present and may be null",
        ),
        (
            "Engine refusals come first and carry `\"source\": \"engine\"`",
            "Engine refusals come first and carry `\"source\": \"engine\"`",
        ),
        (
            "each check's follow in the order its flags were given, under the path as it was given",
            "each check's refusals follow in flag order and carry `\"source\": \"<the path as given>\"`",
        ),
        (
            "`--json` prints them as one object carrying `project`, `accepted`, `refusals` and `unrunnable`, always all four",
            "`{\"project\": <string>, \"accepted\": <bool>, \"refusals\": [{\"source\",\"node\",\"field\",\"reason\"}, ...], \"unrunnable\":",
        ),
        (
            "reported separately from a refusal",
            "which is reported separately from a refusal",
        ),
        ("never read as an accept", "is never read as an accept"),
        (
            "Only a plan the store cannot load short-circuits: there is no loaded plan to hand a check, so each is reported as not run",
            "Only a plan the store refuses to load leaves the registered checks not run, each reported so",
        ),
        (
            "every other refusal is gathered beside the checks' own in the one answer",
            "it gathers, without stopping at the first, every refusal",
        ),
        (
            "A registered check's refusal may carry `human_item`, the item a refused `start` raises once per dedup key",
            "A registered check's refusal may carry `human_item`",
        ),
        (
            "the item a refused `start` raises once per dedup key",
            "A refused `start` raises each supplied item",
        ),
        ("`plan check` raises nothing", "`plan check` raises nothing"),
        (
            "claims are checked for shape alone",
            "refuses a claim not of the stated shape and reads no session history",
        ),
        (
            "unless `--verify-user-words` holds each to the session it names",
            "only with it is each quote of the plan's claims held to the user turns of the session it names",
        ),
    ] {
        assert!(
            prose.contains(stated),
            "the README's plan-check passage no longer states '{stated}'"
        );
        assert!(
            contract.contains(licensed),
            "the README states '{stated}', and the contract's plan-check paragraph \
             no longer states '{licensed}'"
        );
    }

    // The exit codes, which are the binary's: the README names the numbers this
    // build actually exits with, and the contract names the same three.
    for (code, meaning, stated) in [
        (
            EXIT_SUCCESS,
            "the loader and every check accepting",
            "**0** — the loader and every check accepted",
        ),
        (
            EXIT_QUEUED,
            "at least one refusal from either source",
            "**1** — at least one refusal, from either source",
        ),
        (
            EXIT_REFUSED,
            "a project that could not be read",
            "**2** — the project could not be read at all, or a registered check could not be run",
        ),
    ] {
        assert!(
            prose.contains(&format!("`{code}` is {meaning}")),
            "the README's plan-check passage no longer maps exit {code} to {meaning}"
        );
        assert!(
            contract.contains(stated),
            "the contract's plan-check paragraph no longer states '{stated}'"
        );
    }

    // And the flags, which are the parser's.
    let check = Cli::command()
        .get_subcommands()
        .find(|sub| sub.get_name() == "plan")
        .expect("the binary offers `plan`")
        .clone()
        .get_subcommands()
        .find(|sub| sub.get_name() == "check")
        .expect("`plan` offers `check`")
        .clone();
    for flag in check
        .get_arguments()
        .filter_map(|arg| arg.get_long().map(str::to_string))
    {
        // Either alone or with the value it takes, which is how the passage
        // writes the one that has a value.
        assert!(
            prose.contains(&format!("`--{flag}`")) || prose.contains(&format!("`--{flag} ")),
            "the README's plan-check passage does not name `--{flag}`, which the verb takes"
        );
    }
}

/// Every backticked run in one piece of prose, in the order it wrote them.
///
/// An unterminated backtick ends the scan: what follows it is not a run, and
/// reading to the end of the text as though it were would let any prose past
/// this gate.
fn backticked_runs(prose: &str) -> Vec<String> {
    let mut runs = Vec::new();
    let mut rest = prose;
    while let Some((_, after)) = rest.split_once('`') {
        let Some((run, tail)) = after.split_once('`') else {
            break;
        };
        if !run.trim().is_empty() {
            runs.push(run.to_string());
        }
        rest = tail;
    }
    runs
}

#[test]
fn the_smoke_scripts_command_list_is_the_binarys_whole_surface() {
    // The published-artifact smoke checks `--help` against a hand-written word
    // list. Without this gate a command added to the contract could be missing
    // from every published binary and the smoke would still pass.
    let script = std::fs::read_to_string(repo_root().join("scripts/smoke-published.sh"))
        .expect("the smoke script ships");
    let listed = script
        .lines()
        .find_map(|line| {
            line.trim()
                .strip_prefix("for command in ")?
                .strip_suffix("; do")
        })
        .expect("the smoke script iterates a `for command in ...; do` list")
        .split_whitespace()
        .map(str::to_string)
        .collect::<BTreeSet<String>>();

    let (documented, hidden): (BTreeSet<String>, BTreeSet<String>) = Cli::command()
        .get_subcommands()
        .map(|sub| (sub.get_name().to_string(), sub.is_hide_set()))
        .fold(
            Default::default(),
            |(mut shown, mut hidden), (name, hide)| {
                if hide {
                    hidden.insert(name);
                } else {
                    shown.insert(name);
                }
                (shown, hidden)
            },
        );

    assert_eq!(
        listed, documented,
        "scripts/smoke-published.sh checks a different command set than the CLI offers"
    );

    // A hidden verb is not on `--help`, so the loop above has nothing to find it
    // in — and it is exactly the kind a published artifact could lack without
    // anything noticing, because no user types it. `drive` is what `start
    // --detach` spawns of *itself*, so a build without it cannot launch a
    // detached run at all. The script reaches each one directly instead.
    for command in &hidden {
        assert!(
            script.contains(&format!("onepipeline {command} ")),
            "scripts/smoke-published.sh never runs the hidden `{command}` command, which \
             `--help` does not list for it to check"
        );
    }
}

#[test]
fn the_readmes_interface_claims_match_the_code_they_describe() {
    // The README restates numbers that live in the code. Each copy is gated
    // here, so a change to the code fails the suite instead of leaving the
    // README quietly wrong.
    let raw = std::fs::read_to_string(repo_root().join("README.md")).expect("the README ships");
    // Wrapped prose, so match on its words rather than its line breaks.
    let readme = raw.split_whitespace().collect::<Vec<_>>().join(" ");

    assert!(
        readme.contains(&format!(
            "exit `{EXIT_NOTHING_DRIVING}` means nothing is driving"
        )),
        "the README states a different code for an undriven run than the crate uses"
    );
    assert!(
        readme.contains(&format!(
            "exits `{EXIT_SUCCESS}` when the reconciler applied it, `{EXIT_SUCCESS}` when it is \
             accepted and still queued"
        )) && readme.contains(&format!("and `{EXIT_REFUSED}` when it was refused")),
        "the README's reply exit-code mapping no longer matches the crate's constants"
    );
    assert!(
        !readme.contains(&format!("`{EXIT_QUEUED}` when it is queued")),
        "the README still maps a queued reply to a non-zero status"
    );

    // Every view the README lists is a command the binary actually offers.
    let surface = Cli::command()
        .get_subcommands()
        .map(|sub| sub.get_name().to_string())
        .collect::<BTreeSet<String>>();
    let views = readme
        .split_once("Read-only views")
        .expect("the README has a read-only views paragraph")
        .1
        .split_once("without touching a run")
        .expect("that paragraph ends where the README says it does")
        .0
        .to_string();
    for view in [
        "runs",
        "status",
        "host",
        "monitor",
        "results",
        "goals",
        "transcript",
        "agents",
        "telemetry",
    ] {
        assert!(
            views.contains(&format!("`{view}`")),
            "the README's view list omits `{view}`"
        );
        assert!(
            surface.contains(view),
            "`{view}` is not a command the binary offers"
        );
    }

    // The run-history passage restates, in prose, what `onepipeline::agents`
    // holds as constants and the contract's `oneharness_history` block spells:
    // the pointer file's name, the one variable the engine never sets, the
    // label prefix, the scope words, the opt-out, and the two shapes of the
    // verb. Each spelling is read out of the code or the contract here, so a
    // renamed file or scope word fails the suite rather than leaving a reader
    // looking for a file the run no longer writes.
    {
        use onepipeline::agents;
        let passage = readme
            .split_once("**Every agent a run launches is visible, automatically")
            .expect("the README documents the run's agent visibility")
            .1
            .split_once("**A listing groups its runs by project.**")
            .expect("that passage ends where the README's next one begins")
            .0
            .to_string();
        assert!(
            passage.contains(&format!("`<run root>/{}`", agents::SESSIONS_FILE)),
            "the README's pointer file is not the one the run writes"
        );
        assert!(
            passage.contains(&format!("never sets `{}`", agents::HISTORY_DIR_ENV)),
            "the README does not name the store variable the engine leaves alone"
        );
        assert!(
            passage.contains(&format!("under the `{}` prefix", agents::LABEL_PREFIX)),
            "the README's label prefix is not the engine's"
        );
        let scopes = agents::Scope::ALL
            .iter()
            .map(|scope| format!("`{}`", scope.as_str()))
            .collect::<Vec<_>>();
        assert!(
            passage.contains(&format!("({}, {} or {})", scopes[0], scopes[1], scopes[2])),
            "the README's scope words are not the crate's"
        );
        let block: Value = serde_json::from_str(&fenced_block_naming("json", "oneharness_history"))
            .expect("the run-history block is JSON");
        let opt_out = block["oneharness_history"]["opt_out"]
            .as_str()
            .expect("the contract spells the opt-out");
        assert!(
            passage.contains(&format!("with `{opt_out}` writes no line")),
            "the README's opt-out is not the contract's"
        );
        for usage in [
            "`onepipeline agents RUN [NODE]`",
            "`onepipeline agents --project PROJECT`",
        ] {
            assert!(
                passage.contains(usage),
                "the README's run-history passage does not show {usage}"
            );
        }
        let agents_verb = Cli::command()
            .get_subcommands()
            .find(|sub| sub.get_name() == "agents")
            .expect("the binary offers `agents`")
            .clone();
        assert!(
            agents_verb
                .get_arguments()
                .any(|arg| arg.get_long() == Some("project")),
            "`agents` takes no `--project`, which the README shows"
        );
    }

    // `watch` is documented in a passage of its own, and the two things it
    // restates that a caller writes code against are read out of the code here:
    // the flags are clap's, and the terminal statuses are the exit-code
    // constants. A status moved in the crate and left in the README fails the
    // suite rather than sending a supervisor to branch on one the binary no
    // longer returns. The same passage's event set and NDJSON record schema are
    // reconciled against `MEANINGFUL` and `Record`, which are private to the
    // module, by that module's own `the_readme_passage_...` unit test.
    assert!(
        surface.contains("watch"),
        "`watch` is not a command the binary offers"
    );
    let passage = readme
        .split_once("`onepipeline watch RUN` is the bounded wait")
        .expect("the README documents the watch verb")
        .1
        .split_once("## Human items")
        .expect("that passage ends where the README's next heading begins")
        .0
        .to_string();
    let watch = Cli::command()
        .get_subcommands()
        .find(|sub| sub.get_name() == "watch")
        .expect("the binary offers `watch`")
        .clone();
    for flag in watch
        .get_arguments()
        .filter_map(|arg| arg.get_long().map(str::to_string))
    {
        assert!(
            passage.contains(&format!("`--{flag}`")) || passage.contains(&format!("`--{flag} ")),
            "the README's watch passage does not name `--{flag}`, which the verb takes"
        );
    }
    // The `--until` vocabulary, both ways, out of the constant a caller's
    // condition is parsed against. A condition this build accepts and the README
    // never mentions is one nobody was told they could ask for — and the wait it
    // ends is the one that may now have no bound at all — while a condition the
    // README keeps past the code sends a supervisor to spell something this
    // binary refuses.
    for condition in onepipeline::cli::watch_conditions() {
        assert!(
            passage.contains(&format!("`--until {condition}`")),
            "the README's watch passage does not name `--until {condition}`, which the verb \
             accepts"
        );
    }
    for named in passage
        .split('`')
        .skip(1)
        .step_by(2)
        .filter_map(|span| span.strip_prefix("--until "))
    {
        assert!(
            onepipeline::cli::watch_conditions().contains(&named),
            "the README's watch passage names `--until {named}`, which the verb does not accept"
        );
    }

    for (what, stated) in [
        (
            "the run settling",
            format!("exit `{EXIT_SUCCESS}` when the run settled complete"),
        ),
        (
            "nothing driving the run",
            format!("`{EXIT_NOTHING_DRIVING}` when nothing is driving it"),
        ),
        (
            "a planner surface waiting",
            format!("`{EXIT_SURFACE_WAITING}` when a planner surface is waiting"),
        ),
        (
            "the wait elapsing",
            format!("`{EXIT_WATCH_ELAPSED}` when the"),
        ),
        (
            "a node the wait named settling",
            format!("`{EXIT_NODE_SETTLED}` when a node the wait was told to return on settled"),
        ),
        (
            "a run nothing was driving moving",
            format!("`{EXIT_RUN_CHANGED}` when the run changed, `run-changed`"),
        ),
    ] {
        assert!(
            passage.contains(&stated),
            "the README's watch passage states a different status than the crate does for \
             {what}: it should say '{stated}'"
        );
    }

    // And the other way, which the loops above cannot see. Everything so far
    // fails on a claim the README is *missing*; a claim it has kept past the code
    // would pass all of it, and a stale one is the worse failure — a supervisor
    // reading it writes a script against a flag or a status this binary does not
    // have, which is the prose-matching the verb exists to end.
    let offered: BTreeSet<String> = watch
        .get_arguments()
        .filter_map(|arg| arg.get_long().map(str::to_string))
        .collect();
    for mentioned in passage
        .split('`')
        .skip(1)
        .step_by(2)
        .filter_map(|span| span.split_whitespace().next())
        .filter_map(|word| word.strip_prefix("--"))
    {
        assert!(
            offered.contains(mentioned),
            "the README's watch passage names `--{mentioned}`, which the verb does not take"
        );
    }
    let returned: BTreeSet<String> = [
        EXIT_SUCCESS,
        EXIT_NOTHING_DRIVING,
        EXIT_SURFACE_WAITING,
        EXIT_WATCH_ELAPSED,
        EXIT_NODE_SETTLED,
        EXIT_RUN_CHANGED,
        // `watch --flow`'s own two, which the same passage states.
        onepipeline::error::EXIT_RUN_JOINED,
        onepipeline::error::EXIT_FLOW_FAILED,
    ]
    .iter()
    .map(i32::to_string)
    .collect();
    for mentioned in passage
        .split('`')
        .skip(1)
        .step_by(2)
        .filter(|span| span.parse::<i32>().is_ok())
    {
        assert!(
            returned.contains(mentioned),
            "the README's watch passage states exit status `{mentioned}`, which this verb \
             never returns"
        );
    }
}

/// The one manager-note op this build carries where the contract names two is
/// exactly what the divergence record proposes.
///
/// The contract is committed as approved: it lists `context` and names no `note`,
/// so entry 60 is the only place the survivor's shape is written down — and a
/// divergence nothing gates quietly stops being true. The entry's own block is the
/// source: what parses here is what a manager would type, and the refusals are what
/// a manager would be told.
#[test]
fn the_note_delivery_surface_is_what_the_divergence_record_names() {
    let block = divergence_block("60.");

    // The envelope this op travels in declares the version the entry names, and
    // the contract's own sentence still names the one it was cut from — which is
    // what makes this a recorded divergence rather than a document edited to
    // match the code.
    let version = block["envelope_version"]
        .as_u64()
        .expect("entry 60 names the envelope version") as u32;
    assert!(
        onepipeline::channel::REPLY_ENVELOPE_VERSIONS_READ.contains(&version),
        "the build no longer reads the envelope version entry 60 declares"
    );
    assert!(
        onepipeline::channel::REPLY_ENVELOPE_VERSION >= version,
        "the build writes an envelope version older than the one entry 60 moved it to"
    );
    assert!(
        CONTRACT.contains(r#"{"version": 1, "commands": [...]}"#),
        "the contract's envelope sentence moved; entry 60 names the version it replaces"
    );

    // The op, as the wire carries it, and the authors it is for.
    let fixtures: Vec<Value> =
        serde_json::from_value(block["ops"].clone()).expect("entry 60 names the op it adds");
    let monitor_may: BTreeSet<String> = serde_json::from_value(block["monitor_may_issue"].clone())
        .expect("entry 60 says which of them the monitor may issue");
    assert!(!fixtures.is_empty(), "{block}");
    for fixture in &fixtures {
        let op = fixture["op"].as_str().expect("the fixture names its op");
        assert!(
            !OPS.contains(&op),
            "`{op}` is on the contract's own list, so it is no divergence"
        );
        let edit: Edit = serde_json::from_value(fixture.clone())
            .unwrap_or_else(|e| panic!("`{op}` deserializes: {e}"));
        assert_eq!(op_of(&edit), op, "`{op}` deserialized into another variant");
        assert_eq!(
            &serde_json::to_value(&edit).expect("serializes"),
            fixture,
            "`{op}` round-trips unchanged"
        );
        allows(Author::planner(), &edit)
            .unwrap_or_else(|e| panic!("the planner was refused `{op}`: {e}"));
        let verdict = allows(Author::from("monitor"), &edit);
        if monitor_may.contains(op) {
            verdict.unwrap_or_else(|e| panic!("the monitor was refused `{op}`: {e}"));
            continue;
        }
        // Refused, and the refusal names the op and what to do instead — an
        // observer told only "no" has nothing to act on.
        let refusal = verdict
            .expect_err(&format!("the monitor was allowed `{op}`"))
            .to_string();
        assert!(
            refusal.contains(op) && refusal.contains("Surface it to the planner"),
            "the refusal does not name `{op}` and what to do instead: {refusal}"
        );
    }

    // The whole envelope a manager sends, parsed as one: a `note` is an edit like
    // any other and travels the same way.
    let envelope: Reply =
        serde_json::from_value(json!({"version": version, "commands": block["ops"].clone()}))
            .expect("entry 60's ops travel in a reply envelope");
    assert_eq!(envelope.commands.len(), fixtures.len());

    // The whole field set, and nothing outside it. Every field the entry names is
    // carried by one of its fixtures and every key a fixture carries is one it
    // names, so the set is proven from both ends — a field added to the op
    // without a line in the record fails here. No single fixture can carry all
    // six, because the two defaults are omitted from what a note serializes and
    // the one combination that writes both out is the one the run refuses.
    let fields: BTreeSet<String> =
        serde_json::from_value(block["fields"].clone()).expect("entry 60 names the field set");
    let carried_keys: BTreeSet<String> = fixtures
        .iter()
        .flat_map(|fixture| fixture.as_object().expect("an object").keys().cloned())
        .filter(|key| key != "op")
        .collect();
    assert_eq!(
        carried_keys, fields,
        "entry 60's fixtures and its own field set disagree about what a note carries"
    );

    // The fields an envelope refuses to do without, each dropped on its own so
    // the refusal is about that field rather than about the note being empty.
    let required: Vec<String> =
        serde_json::from_value(block["required"].clone()).expect("entry 60 names them");
    for field in &required {
        for fixture in &fixtures {
            let mut without = fixture.clone();
            without
                .as_object_mut()
                .expect("an object")
                .remove(field.as_str());
            let err = serde_json::from_value::<Edit>(without)
                .expect_err(&format!("a note without `{field}` is refused"));
            assert!(
                err.to_string().contains(field),
                "the refusal does not name `{field}`: {err}"
            );
        }
    }

    // Every addressee the seam has, spelled as the entry writes them — and the
    // spelling is the seam's own rather than a second one this crate keeps.
    let addressees: Vec<String> =
        serde_json::from_value(block["addressees"].clone()).expect("entry 60 names the addressees");
    for named in &addressees {
        let parsed: Addressee = serde_json::from_value(json!(named))
            .unwrap_or_else(|e| panic!("`{named}` is an addressee: {e}"));
        assert_eq!(parsed.as_str(), named, "`{named}` round-trips");
    }
    assert!(addressees.contains(&"worker".to_string()));

    // And every disposition, likewise: what a delivery can answer is the set the
    // record carries, so a party added upstream — or a disposition this crate
    // composes itself — cannot land here unnamed.
    let reached: Vec<String> =
        serde_json::from_value(block["reached"].clone()).expect("entry 60 names the dispositions");
    let carried = [
        Reached::Queued,
        Reached::Worker { turn: None },
        Reached::Supervisor { turn: None },
        Reached::JudgedWith {
            completion_reason: "the work is done".into(),
        },
        Reached::Carried { reason: None },
    ];
    assert_eq!(
        carried
            .iter()
            .map(|one| one.as_str().to_string())
            .collect::<Vec<_>>(),
        reached,
        "entry 60 names dispositions this build does not carry, or the other way round"
    );
    for one in &carried {
        let written = serde_json::to_value(one).expect("a disposition serializes");
        let read: Reached = serde_json::from_value(written.clone()).expect("and reads back");
        assert_eq!(&read, one, "{written} did not round-trip");
    }

    // And what each disposition confirms at the acknowledgement and what it
    // only routes onward, as entry 70 tabulates them — the two facts a reader
    // of the record no longer has to tell apart by inference. Keyed by the
    // disposition's own word, and exhaustive both ways: a disposition a table
    // does not name, or a row naming no disposition, fails here.
    let tabulated_by = divergence_block("70.");
    let words = |party: &Party| -> String {
        serde_json::to_value(party)
            .expect("a party serializes")
            .as_str()
            .expect("a party is a word")
            .to_string()
    };
    for (table, answer) in [
        (
            "shown_at_delivery",
            Reached::shown_at_delivery as fn(&Reached) -> &'static [Party],
        ),
        (
            "routed_to",
            Reached::routed_to as fn(&Reached) -> &'static [Party],
        ),
    ] {
        let tabulated: std::collections::BTreeMap<String, Vec<String>> =
            serde_json::from_value(tabulated_by[table].clone())
                .unwrap_or_else(|e| panic!("entry 70 tabulates `{table}` per disposition: {e}"));
        assert_eq!(
            tabulated.keys().cloned().collect::<Vec<_>>(),
            {
                let mut named = reached.clone();
                named.sort();
                named
            },
            "entry 70's `{table}` table and entry 60's dispositions are not one set"
        );
        for one in &carried {
            assert_eq!(
                &answer(one).iter().map(words).collect::<Vec<_>>(),
                &tabulated[one.as_str()],
                "`{}`'s `{table}` is not what entry 70 says",
                one.as_str()
            );
        }
    }

    // The boundary: an envelope this seam cannot act on is refused where it
    // arrives, by serde and by the seam's own newtypes, rather than somewhere
    // later. The removed op is in this list, so its refusal is proven by the
    // same rule that proves a malformed note's.
    let refused: Vec<Value> =
        serde_json::from_value(block["refused"].clone()).expect("entry 60 names what is refused");
    let removed: Vec<String> =
        serde_json::from_value(block["removed"].clone()).expect("entry 60 names what it removes");
    for fixture in &refused {
        let read = serde_json::from_value::<Edit>(fixture.clone());
        let err = read
            .err()
            .unwrap_or_else(|| {
                panic!("the envelope's boundary accepted a note it cannot deliver: {fixture}")
            })
            .to_string();
        let op = fixture["op"].as_str().expect("the fixture names its op");
        if removed.contains(&op.to_string()) {
            assert!(
                err.contains(op),
                "the removed op was refused without being named: {err}"
            );
        }
    }
    assert!(
        refused.iter().any(
            |fixture| removed.contains(&fixture["op"].as_str().unwrap_or_default().to_string())
        ),
        "entry 60 removes an op and drives no envelope carrying it"
    );

    // The same delivery on this crate's own surface, named as the entry names it.
    // A note carrying an unusable criterion is unrepresentable here too, so the
    // two spellings refuse the same things.
    let api = &block["api"];
    assert_eq!(api["module"].as_str(), Some("onepipeline::note"));
    let note = Note::to(Addressee::Worker, "stop editing src/old.rs");
    assert!(!note.binds());
    assert_eq!(note.addressee, Addressee::Worker);
    let bound = note
        .clone()
        .binding("`version.txt` holds `v: 2`")
        .expect("a criterion the seam accepts");
    assert!(bound.binds());
    assert!(
        Note::new(Addressee::Worker, "  ").is_err(),
        "a blank note is not a note"
    );
    // The two answers, by the names the entry proposes.
    let answers: Vec<String> =
        serde_json::from_value(api["answers"].clone()).expect("entry 60 names what it answers");
    let spelled = [
        format!("{:?}", Delivered::To(Reached::Worker { turn: None })),
        format!("{:?}", Delivered::Queued),
    ];
    for (answer, spelled) in answers.iter().zip(spelled.iter()) {
        assert!(
            spelled.starts_with(answer),
            "entry 60 names `{answer}`, which this build spells `{spelled}`"
        );
    }
    assert_eq!(answers.len(), spelled.len());
    // The calls themselves are the ones the entry names, asked of the compiler
    // rather than of a list beside it: the one that takes the defaults, and the
    // one that names both axes.
    assert_eq!(api["call"].as_str(), Some("deliver"));
    assert_eq!(api["with"].as_str(), Some("deliver_with"));
    let _: fn(&RunPaths, &str, &Note) -> onepipeline::Result<Delivered> =
        onepipeline::note::deliver;
    let _: fn(
        &RunPaths,
        &str,
        &Note,
        onepipeline::channel::Deliver,
        bool,
    ) -> onepipeline::Result<Delivered> = onepipeline::note::deliver_with;
}

/// The paragraph of the contract that states the post-launch verbs.
fn verbs_paragraph() -> &'static str {
    CONTRACT
        .split("\n\n")
        .find(|paragraph| {
            paragraph.starts_with(
                "**The post-launch verbs are the SDK, and the CLI is argument parsing over them.**",
            )
        })
        .expect("docs/contract.md states the post-launch verbs")
}

/// Every function `src/verbs.rs` publishes.
fn verb_functions_in_source() -> BTreeSet<String> {
    std::fs::read_to_string(repo_root().join("src/verbs.rs"))
        .expect("the verbs ship")
        .lines()
        .filter_map(|line| line.strip_prefix("pub fn "))
        .map(|rest| {
            rest.chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                .collect::<String>()
        })
        .collect()
}

/// Every function the contract's verbs paragraph names.
///
/// A verb is written as its signature — `` `name(args) -> Type` `` — and a
/// renderer as its bare name or its own signature: what is read here is every
/// backticked span that opens with an identifier and either carries `->` or is a
/// `render_` name. A method a result type answers (`pending()`, `refusal()`)
/// carries neither, and belongs to its type rather than to this list.
fn verb_functions_in_contract() -> BTreeSet<String> {
    backticked_in(verbs_paragraph())
        .into_iter()
        .chain(backticked_in(
            CONTRACT
                .split("\n\n")
                .find(|paragraph| paragraph.contains("The SDK exposes\n`verbs::label("))
                .expect("the label SDK declaration")
                .split("`verbs::{")
                .next()
                .expect("the functions precede their supporting types"),
        ))
        .chain(backticked_in(
            include_str!("../docs/contract-divergences.md")
                .split("## 123.")
                .nth(1)
                .expect("scratch proposal"),
        ))
        .filter_map(|span| {
            let span = span.strip_prefix("verbs::").unwrap_or(&span);
            let name: String = span
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                .collect();
            let rest = &span[name.len()..];
            let signature = rest.starts_with('(') && span.contains("->");
            let renderer =
                name.starts_with("render_") && (rest.is_empty() || rest.starts_with('('));
            (!name.is_empty() && (signature || renderer)).then_some(name)
        })
        .collect()
}

/// The contract's list of verb functions and `src/verbs.rs` agree, in both
/// directions: a function published there and not named here is surface the
/// contract does not promise, and a name here the source dropped is a promise
/// to nobody.
///
/// The names are held by reading the two; the **signatures** are held by the
/// compiler, which is the drift gate this file uses everywhere: each verb and
/// renderer below is coerced to a function pointer of the signature the contract
/// spells, so a parameter or a result type that moves fails to compile here
/// before the document can go on stating the old one.
#[test]
fn the_contract_names_every_post_launch_verb_the_sdk_publishes_and_no_other() {
    use onemessagebus::Correlation;
    use onepipeline::channel::SurfaceKind;
    use onepipeline::filter::EventFilter;
    use onepipeline::verbs::{
        AcknowledgeRequest, Adopt, Adopted, ChannelQueue, Goals, Grouping, Host, Monitored, Next,
        Receipt, Results, Retained, Shutdown, ShutdownRequest, Status, StopRequest, Stopped,
        Surfaced, Transcript, Unpublished, UnpublishedAcknowledged, UnpublishedRequest, Unwatched,
        WatchFrame, WatchLines, WatchOutcome, WatchRequest,
    };
    use onepipeline::views::{DriverLiveness, Projects};
    use onepipeline::Result;

    let _: fn(&Path, &str, bool) -> Projects = verbs::runs;
    let _: fn(&Projects, Grouping, &str) -> String = verbs::render_runs;
    let _: fn(&Path, Option<&str>) -> Result<Status> = verbs::status;
    let _: fn(&Status) -> String = verbs::render_status;
    // The selective read the contract's first-screen paragraph names, at its signatures.
    let _: fn(
        &std::path::Path,
        &onepipeline::journal::Selection<'_>,
    ) -> onepipeline::journal::SelectedRecords = onepipeline::journal::read_selected;
    let _: fn(&mut [onepipeline::event::Envelope]) = onepipeline::journal::merge_order;
    let _: fn(
        &onepipeline::views::RunPaths,
        Vec<onepipeline::event::Envelope>,
    ) -> onepipeline::Result<onepipeline::views::RunView> =
        onepipeline::views::RunView::over_selected;
    // The heads read and the fetch beside it, at their signatures, and every field each
    // answer carries at its type: a head's fields are `Envelope`'s of the same names.
    let _: fn(&onepipeline::views::RunPaths) -> onepipeline::Result<onepipeline::views::RunHeads> =
        onepipeline::views::RunView::heads;
    let _: fn(
        &std::path::Path,
        &[onepipeline::journal::RecordHandle],
    ) -> onepipeline::Result<Vec<onepipeline::event::Envelope>> = onepipeline::journal::fetch;
    let _ = |heads: onepipeline::views::RunHeads| {
        let onepipeline::views::RunHeads {
            view,
            heads,
            store_len,
            last_seq,
        } = heads;
        let _: (onepipeline::views::RunView, usize, u64) = (view, store_len, last_seq);
        let _: Vec<onepipeline::journal::RecordHead> = heads;
    };
    let _ = |head: onepipeline::journal::RecordHead, record: onepipeline::event::Envelope| {
        let onepipeline::journal::RecordHead {
            ts,
            stream,
            seq,
            source,
            kind,
            phase,
            labels,
            evidence,
            place,
            handle,
        } = head;
        let mut record = record;
        (record.ts, record.stream, record.seq) = (ts, stream, seq);
        (
            record.source,
            record.kind,
            record.dimensions.phase,
            record.labels,
        ) = (source, kind, phase, labels);
        let _: (bool, Option<usize>) = (evidence, place);
        let _: onepipeline::journal::RecordHandle = handle.clone();
        let _ = (handle == handle.clone(), format!("{handle:?}"));
        let _: std::collections::HashSet<onepipeline::journal::RecordHandle> = [handle].into();
    };
    let _ = |error: onepipeline::Error| {
        if let onepipeline::Error::RecordMoved {
            path,
            offset,
            stream,
            seq,
        } = error
        {
            let _: (std::path::PathBuf, u64, String, u64) = (path, offset, stream, seq);
        }
    };
    let _: fn(&Path) -> Host = verbs::host;
    let _: fn(&Host) -> String = verbs::render_host;
    let _: fn(&Path, Option<&str>) -> Result<Goals> = verbs::goals;
    let _: fn(&Goals) -> String = verbs::render_goals;
    let _: fn(&Path, &str) -> Result<verbs::ScratchDiscard> = verbs::scratch_discard;
    let _: fn(&verbs::ScratchDiscard) -> String = verbs::render_scratch_discard;
    let _: fn(&verbs::ScratchDiscard) -> String = verbs::render_scratch_discard_errors;
    let _: fn(&RunPaths) -> Result<Results> = verbs::results;
    let _: fn(&Results) -> String = verbs::render_results;
    let _: fn(&RunPaths, Option<&str>) -> Result<Transcript> = verbs::transcript;
    let _: fn(&Transcript) -> String = verbs::render_transcript;
    let _: fn(&Path, Option<&str>) -> Result<Vec<RunTelemetry>> = verbs::telemetry;
    let _: fn(&[RunTelemetry], bool) -> Result<String> = verbs::render_telemetry;
    let _: fn(&RunTelemetry) -> String = verbs::render_telemetry_breakdown;
    let _: fn(&RunPaths, &[Envelope]) -> RunTelemetry = onepipeline::telemetry::of_run;
    let _: fn(&Path, &str) -> Result<ChangeTelemetry> = verbs::change_telemetry;
    let _: fn(&ChangeTelemetry, bool) -> Result<String> = verbs::render_change_telemetry;
    let _: fn(&RunPaths, &[Envelope]) -> ChangeTelemetry = onepipeline::telemetry::changes_of_run;
    let _: fn(&ChangeTelemetry) -> String = onepipeline::telemetry::render_changes;
    let _: fn(&RunPaths, &EventFilter, Option<&str>) -> Result<Monitored> = verbs::monitor;
    let _: fn(&Monitored) -> String = verbs::render_monitor;
    let _: fn(&RunPaths, &EventFilter) -> Result<Next> = verbs::next;
    let _: fn(&Next) -> String = verbs::render_next;
    let _: fn(&RunPaths) -> Result<ChannelQueue> = verbs::channel;
    let _: fn(&ChannelQueue) -> Result<String> = verbs::render_channel;
    /// The sink a watch hands its frames to, as the contract spells it.
    type WatchSink<'a> = &'a mut dyn FnMut(WatchFrame<'_>) -> Result<()>;
    let _: fn(&RunPaths, &WatchRequest, WatchSink<'_>) -> Result<WatchOutcome> = verbs::watch;
    let _: fn(&WatchFrame<'_>) -> Result<WatchLines> = verbs::render_watch_frame;
    let _: fn(&Path, &str) -> Result<Unwatched> = verbs::unwatched;
    let _: fn(&Unwatched) -> String = verbs::render_unwatched;
    let _: fn(&UnpublishedRequest) -> Result<Unpublished> = verbs::unpublished;
    let _: fn(&Unpublished) -> String = verbs::render_unpublished;
    let _: fn(&AcknowledgeRequest, Option<PathBuf>) -> Result<UnpublishedAcknowledged> =
        verbs::acknowledge_unpublished;
    let _: fn(&UnpublishedAcknowledged) -> String = verbs::render_unpublished_acknowledged;
    let _: fn(&RunPaths, Option<&Correlation>, &str) -> Result<Receipt> = verbs::reply;
    let _: fn(&Receipt) -> Result<String> = verbs::render_receipt;
    let _: fn(&RunPaths, &str) -> Result<Receipt> = verbs::attest;
    let _: fn(&RunPaths, SurfaceKind, String) -> Result<Surfaced> = verbs::surface;
    let _: fn(&Surfaced) -> String = verbs::render_surfaced;
    let _: fn(&RunPaths, verbs::LabelRequest<'_>) -> Result<verbs::LabelOverlay> = verbs::label;
    let _: fn(&verbs::LabelOverlay) -> String = verbs::render_labelled;
    let _: fn(&RunPaths, StopRequest<'_>) -> Result<Stopped> = verbs::stop;
    let _: fn(&Stopped) -> String = verbs::render_stopped;
    let _: fn(&Path, ShutdownRequest) -> Result<Shutdown> = verbs::shutdown;
    let _: fn(&Shutdown) -> String = verbs::render_shutdown;
    let _: fn(&RunPaths, Adopt) -> Result<Adopted> = verbs::adopt;
    let _: fn(&Adopted) -> String = verbs::render_adopted;
    let _: fn(&RunPaths, Retained) -> Result<i32> = verbs::drive_run;
    {
        use onepipeline::templates::{
            ResolvedTemplate, TemplateCheck, TemplateChecked, TemplateList, TemplateOptions,
        };
        let _: fn(&TemplateOptions) -> Result<TemplateList> = verbs::template_list;
        let _: fn(&TemplateList, bool) -> Result<String> = verbs::render_template_list;
        let _: fn(&str, &TemplateOptions) -> Result<ResolvedTemplate> = verbs::template_resolve;
        let _: fn(&ResolvedTemplate, bool) -> Result<String> = verbs::render_template_resolved;
        let _: fn(&str, &TemplateOptions, &TemplateCheck) -> Result<TemplateChecked> =
            verbs::template_check;
        let _: fn(&TemplateChecked) -> String = verbs::render_template_checked;
    }
    let _: fn(&RunSummary) -> DriverLiveness = onepipeline::views::liveness_of;
    let _: fn(&RunPaths) -> Result<Plan> = onepipeline::views::plan_of;

    let in_source = verb_functions_in_source();
    let mut in_contract = verb_functions_in_contract();
    let adoption_verbs: Vec<String> =
        serde_json::from_value(divergence_block("71.")["sdk_verbs"].clone())
            .expect("entry 71 names its SDK verbs");
    in_contract.extend(adoption_verbs);
    let _: fn(&RunPaths, Adopt, Option<u64>) -> Result<Adopted> =
        verbs::adopt_with_writeback_item_budget;
    let review_verbs: Vec<String> =
        serde_json::from_value(divergence_block("122.")["sdk_verbs"].clone())
            .expect("entry 122 names its SDK verbs");
    in_contract.extend(review_verbs);
    let readjust_verbs: Vec<String> =
        serde_json::from_value(divergence_block("126.")["sdk_verbs"].clone())
            .expect("entry 126 names its SDK verbs");
    in_contract.extend(readjust_verbs);
    let output_verbs: Vec<String> =
        serde_json::from_value(divergence_block("187.")["sdk_verbs"].clone())
            .expect("entry 187 names its SDK verbs");
    in_contract.extend(output_verbs);
    let _: fn(&RunPaths, &str, std::time::Duration) -> Result<verbs::ReadjustReceipt> =
        verbs::readjust;
    let _: fn(&verbs::ReadjustReceipt, bool) -> Result<String> = verbs::render_readjust;
    let _: fn(&RunPaths, &str, std::time::Duration) -> Result<verbs::ReviewReceipt> = verbs::review;
    let _: fn(&verbs::ReviewReceipt, bool) -> Result<String> = verbs::render_review;
    let _: fn(&Results) -> Result<String> = verbs::render_results_json;
    assert_eq!(
        in_contract, in_source,
        "the verbs paragraph and src/verbs.rs disagree\n  named and not published: {:?}\n  published and not named: {:?}",
        in_contract.difference(&in_source).collect::<Vec<_>>(),
        in_source.difference(&in_contract).collect::<Vec<_>>()
    );
    // Each of the verbs the plan fixed, by name, so the list cannot quietly lose
    // one and still agree with a source that lost it too.
    for verb in [
        "next",
        "reply",
        "surface",
        "attest",
        "stop",
        "shutdown",
        "render_shutdown",
        "adopt",
        "drive_run",
        "watch",
        "unwatched",
        "runs",
        "status",
        "host",
        "monitor",
        "channel",
        "results",
        "goals",
        "transcript",
        "telemetry",
    ] {
        assert!(
            in_source.contains(verb),
            "src/verbs.rs publishes no `{verb}`"
        );
    }
    assert_contract_names(
        "verbs paragraph's",
        &[
            "`onepipeline::verbs`",
            "`tests/parity.rs`",
            "`telemetry::of_run`",
            "`views::liveness_of(&RunSummary) -> DriverLiveness`",
            "`views::plan_of(&RunPaths) -> Plan`",
            "`channel::{Surface, QueuedReply, QueuedCommands, CommandOutcome, CommandResult, CommandVerdict}`",
            "`channel queue RUN`",
        ],
    );
}

/// The grouped listing is what the contract states, and the types it names are
/// the ones this build carries: groups keyed by project, ordered newest activity
/// first and then by project id, the no-project group an ordinary group, and the
/// header marker one no run line can start with.
#[test]
fn the_grouped_listing_is_what_the_contract_states() {
    assert_contract_names(
        "grouped listing's",
        &[
            "`views::Projects { root, groups: Vec<ProjectGroup>, skipped }`",
            "`ProjectGroup { project: Option<String>, name: Option<String>, last_write_at: Option<u64>, runs: Vec<RunSummary> }`",
            "`Projects::of(&Listing)`",
            "`Projects::flat()`",
            "`views::GROUP_HEADER`",
            "`runs --flat`",
            "(no project)",
        ],
    );
    assert_eq!(NO_PROJECT, "(no project)");
    assert!(
        GROUP_HEADER
            .starts_with(|c: char| !c.is_alphanumeric() && c != '.' && c != '_' && c != '-'),
        "a group header must open with something no run id can: {GROUP_HEADER:?}"
    );

    // Rows over the checked-in golden document, so a row here is a document this
    // build reads rather than one assembled by hand.
    let golden: RunSummary = serde_json::from_str(include_str!("golden/run-summary-v11.json"))
        .expect("the golden reads");
    let row = |run: &str, project: &str, name: Option<&str>, at: Option<u64>| RunSummary {
        run_id: run.into(),
        project: project.into(),
        group: (!project.is_empty()).then(|| project.to_owned()),
        name: name.map(str::to_owned),
        last_write_at: at,
        ..golden.clone()
    };
    let listing = Listing {
        root: PathBuf::from("/runs"),
        summaries: vec![
            row("newer-b", "plans:b", Some("B"), Some(300)),
            row("orphan", "", None, Some(250)),
            row("older-b", "plans:b", None, Some(200)),
            row("only-a", "plans:a", Some("A"), Some(100)),
            row("undated", "plans:c", None, None),
        ],
        skipped: Vec::new(),
    };
    let projects = Projects::of(&listing);
    assert_eq!(projects.root, listing.root);
    /// One group as this test reads it: its project, its name, its recency, and
    /// its runs in order.
    type Shape<'a> = (Option<&'a str>, Option<&'a str>, Option<u64>, Vec<&'a str>);
    let shape: Vec<Shape<'_>> = projects
        .groups
        .iter()
        .map(|group| {
            (
                group.project.as_deref(),
                group.name.as_deref(),
                group.last_write_at,
                group.runs.iter().map(|run| run.run_id.as_str()).collect(),
            )
        })
        .collect();
    assert_eq!(
        shape,
        vec![
            (
                Some("plans:b"),
                Some("B"),
                Some(300),
                vec!["newer-b", "older-b"]
            ),
            (None, None, Some(250), vec!["orphan"]),
            (Some("plans:a"), Some("A"), Some(100), vec!["only-a"]),
            (Some("plans:c"), Some("c"), None, vec!["undated"]),
        ]
    );
    assert_eq!(
        projects
            .flat()
            .iter()
            .map(|run| run.run_id.as_str())
            .collect::<Vec<_>>(),
        vec!["newer-b", "orphan", "older-b", "only-a", "undated"],
        "the flat list is the listing's own order"
    );
    let orphans: &ProjectGroup = &projects.groups[1];
    assert_eq!(orphans.header(), format!("{GROUP_HEADER}{NO_PROJECT}\n"));
    assert_eq!(
        projects.groups[0].header(),
        format!("{GROUP_HEADER}plans:b — B\n")
    );
}

/// The paragraph that says this crate owns the `planner-channel` layout names
/// what the layout at `onepipeline::channel::layout` declares — its queues, the
/// asker variable, the ids it registers and the schema documents behind the
/// reply envelope — and the three rulings it states are what the layout does.
#[test]
fn the_planner_channel_layout_is_this_crates_and_is_what_the_contract_states() {
    use onemessagebus::{Layout as _, LocalTransport, Transport};
    use onepipeline::channel::layout::{
        self, source, Channel, PlannerChannel, Surface, ASKER_ENV, COMMANDS, PLANNER_CHANNEL,
        REPLIES, REPLY_ENVELOPE_FAMILY, REPLY_ENVELOPE_VERSION, REPLY_ENVELOPE_VERSIONS_READ,
    };

    let passage = CONTRACT
        .lines()
        .find(|line| line.starts_with("**The planner channel runs on `onemessagebus`"))
        .expect("the contract states who owns the planner-channel layout");
    let named = backticked_in(passage);
    assert!(named.contains("onepipeline::channel::layout"));
    assert_eq!(PlannerChannel.name(), PLANNER_CHANNEL);
    assert!(named.contains(PLANNER_CHANNEL) && named.contains(ASKER_ENV));
    for file in layout::FILES {
        assert!(
            named.contains(file),
            "the contract does not name the layout's file `{file}`"
        );
    }
    for spec in layout::queues() {
        assert!(
            named.contains(&spec.name.to_string()),
            "the contract does not name the layout's queue `{}`",
            spec.name
        );
    }

    // The ids it registers, and the reply envelope's documents.
    let registry = layout::registry();
    for id in [
        layout::SURFACE_SCHEMA,
        layout::QUEUED_REPLY_SCHEMA,
        layout::QUEUED_COMMANDS_SCHEMA,
        layout::COMMAND_OUTCOME_SCHEMA,
    ] {
        assert!(registry.schema(&id).is_some(), "{id} is not registered");
        assert!(
            named.contains(&id.to_string()),
            "the contract does not name {id}"
        );
    }
    assert!(named.contains(REPLY_ENVELOPE_FAMILY));
    for version in REPLY_ENVELOPE_VERSIONS_READ {
        let id = onemessagebus::SchemaId::literal("agent", "reply-envelope", *version);
        assert!(registry.schema(&id).is_some(), "{id} is not registered");
        let document = format!("schemas/reply-envelope-v{version}.schema.json");
        assert!(
            named.contains(&document),
            "the contract does not name {document}"
        );
        assert!(
            repo_root().join(&document).is_file(),
            "{document} does not ship"
        );
    }

    // An edit envelope requires version 4, refused in the contract's words.
    let replies: onemessagebus::QueueName = REPLIES.parse().expect("a queue name");
    let grants = PlannerChannel.allowlist();
    let refused = PlannerChannel
        .prepare(
            &replies,
            json!({"version": 1, "commands": [{"op": "finding", "message": "m"}]}),
            &grants,
        )
        .expect_err("an edit envelope at version 1");
    assert!(
        named.contains(&refused),
        "the contract does not quote `{refused}`"
    );
    assert_eq!(REPLY_ENVELOPE_VERSION, 4);

    // A bare reply is routed by its halves.
    let routed = |envelope: Value| -> Vec<String> {
        PlannerChannel
            .prepare(&replies, envelope, &grants)
            .expect("the planner's reply is routed")
            .into_iter()
            .map(|(queue, _)| queue.to_string())
            .collect()
    };
    let edit = json!([{"op": "finding", "message": "m"}]);
    assert_eq!(
        routed(json!({"version": 3, "message": "go on", "completion": false, "commands": edit})),
        vec![COMMANDS, REPLIES]
    );
    assert_eq!(
        routed(json!({"version": 3, "commands": edit})),
        vec![COMMANDS]
    );
    assert_eq!(routed(json!({"message": "carry on"})), vec![REPLIES]);

    // A waiting surface is superseded on `source == check-in`, not on `kind`.
    assert!(named.contains("source == check-in"));
    let dir = std::env::temp_dir().join(format!(
        "onepipeline-contract-layout-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    let transport: std::sync::Arc<dyn Transport> =
        std::sync::Arc::new(LocalTransport::open(&dir).expect("the transport opens"));
    let channel = Channel::open(&transport).expect("the channel opens");
    let surface = |message: &str, from: &str| Surface {
        domain: None,
        id: 0,
        kind: "check-in".to_owned(),
        message: message.to_owned(),
        source: from.to_owned(),
        blocking: false,
        queued_at: 1,
        workstream: None,
        abandoned: false,
        asker: None,
        correlation: None,
        declined_ruling: None,
    };
    for (message, from) in [
        ("an observer's first", source::PROPOSAL),
        ("an observer's second", source::PROPOSAL),
        ("a pacemaker's first", source::CHECK_IN),
        ("a pacemaker's second", source::CHECK_IN),
    ] {
        channel.push(&surface(message, from)).expect("queued");
    }
    let mut handed = Vec::new();
    while let Some(next) = channel.claim().expect("a claim") {
        handed.push(next.message);
    }
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(
        handed,
        vec![
            "an observer's first",
            "an observer's second",
            "a pacemaker's second"
        ]
    );
}

/// The contract's best-effort reading of an older record's bus configuration
/// names exactly the codec fields the linked bus requires, and quotes the
/// refusals that bus's `serve` gives a codec whose fields were read empty.
#[test]
fn an_older_records_bus_config_is_read_best_effort_as_the_contract_states() {
    let passage = CONTRACT
        .split("**A launch record's bus configuration is read best-effort.**")
        .nth(1)
        .and_then(|rest| rest.split("**").next())
        .expect("the contract states how an older record's bus configuration is read");
    let named = backticked_in(passage);

    // The fields it names are the ones the linked bus's codec requires.
    let schema = schemars::schema_for!(onemessagebus::CodecConfig).to_value();
    let required: BTreeSet<String> = schema["required"]
        .as_array()
        .expect("the codec schema requires fields")
        .iter()
        .map(|field| field.as_str().expect("a field name").to_owned())
        .collect();
    assert_eq!(
        required,
        BTreeSet::from(["select".to_owned(), "frames".to_owned()])
    );
    for field in &required {
        assert!(
            named.contains(field),
            "the contract does not name `{field}`"
        );
    }

    // A real older record's codec, with those fields read empty, is refused by
    // the bus's own serve resolution in the contract's words, one field at a time.
    let older: Value = serde_json::from_str(
        &std::fs::read_to_string(
            repo_root().join("tests/recorded/launch/otg-closed-state-writes-status.json"),
        )
        .expect("the older record ships"),
    )
    .expect("the older record is JSON");
    let (name, codec) = older["bus_config"]["codecs"]
        .as_object()
        .and_then(|codecs| codecs.iter().next())
        .expect("the older record names a codec");
    let mut emptied = codec.clone();
    emptied["select"] = json!("");
    emptied["frames"] = json!({});
    let refusal = |codec: Value| {
        onemessagebus::ConfiguredCodec::new(
            name.parse().expect("a codec name"),
            serde_json::from_value(codec).expect("a codec configuration"),
        )
        .expect_err("a codec with an empty field")
        .replace(&format!("codecs.{name}."), "codecs.<name>.")
    };
    assert!(named.contains(&refusal(emptied.clone())));
    emptied["select"] = json!("op");
    assert!(named.contains(&refusal(emptied)));
}

/// C4, C6a, C7 and C8: the task-template block, reconciled against the public constants,
/// the verbs' answers, the command line and the launch config — and the loader document
/// `template resolve --json` states, read back through `onetaskgraph`'s own reader.
///
/// `tests/e2e/templates.rs` drives every one of these through the real binary and the
/// released `onetaskgraph`.
#[test]
fn the_task_templates_are_what_the_contract_names() {
    use onepipeline::templates::{
        Layer, Role, TemplateCheck, TemplateOptions, BASE, BASE_SOURCE, BUILT_IN,
        CONFIG_SCHEMA_VERSION, CRITERIA_VARIABLE, EXTENSION, REFERENCE_PREFIX, REGISTRATION_FILE,
        REGISTRATION_KEY, REGISTRATION_VERSION, REPOSITORY_DIR, REQUIRE_RENDERED_ENVIRONMENT,
        REQUIRE_RENDERED_FLAG, REQUIRE_RENDERED_KEY, ROOT_ENVIRONMENT, ROOT_FLAG, ROOT_KEY,
        RULE_BODY_CHANGED, RULE_CRITERIA_TYPE, RULE_FOREIGN, RULE_NOT_EXTENDED, RULE_NO_PROVENANCE,
        RULE_TEMPLATE_CHANGED,
    };
    let block: Value = serde_json::from_str(&fenced_block_naming("json", "\"task_templates\": {"))
        .expect("the task-template block is JSON");
    let block = &block["task_templates"];
    assert_eq!(block["built_in"].as_str(), Some(BUILT_IN));
    assert_eq!(block["base"].as_str(), Some(BASE));
    assert_eq!(block["repository_dir"].as_str(), Some(REPOSITORY_DIR));
    assert_eq!(block["extension"].as_str(), Some(EXTENSION));
    assert_eq!(block["reference_prefix"].as_str(), Some(REFERENCE_PREFIX));
    let registration = &block["registration"];
    assert_eq!(registration["file"].as_str(), Some(REGISTRATION_FILE));
    assert_eq!(registration["version_key"].as_str(), Some(REGISTRATION_KEY));
    assert_eq!(registration["version"], json!(REGISTRATION_VERSION));
    assert_eq!(
        registration["roles"],
        json!([Role::Task, Role::Document, Role::Project]),
        "the roles the block names are the type's"
    );
    for (rung, flag, environment, key) in [
        ("host_root", ROOT_FLAG, ROOT_ENVIRONMENT, ROOT_KEY),
        (
            "require_rendered",
            REQUIRE_RENDERED_FLAG,
            REQUIRE_RENDERED_ENVIRONMENT,
            REQUIRE_RENDERED_KEY,
        ),
    ] {
        let rung = &block[rung];
        assert_eq!(rung["flag"].as_str(), Some(flag));
        assert_eq!(rung["environment"].as_str(), Some(environment));
        assert_eq!(rung["config_key"].as_str(), Some(key));
        assert_eq!(rung["launch_record_key"].as_str(), Some(key));
        assert_eq!(rung["config_schema_version"], json!(CONFIG_SCHEMA_VERSION));
    }
    // The version the template keys arrived at, which every later one still reads.
    const { assert!(CONFIG_SCHEMA_VERSION <= LAUNCH_CONFIG_SCHEMA_VERSION) };
    assert!(
        onepipeline::filter::LAUNCH_CONFIG_SCHEMA_VERSIONS_READ.contains(&CONFIG_SCHEMA_VERSION)
    );
    assert_eq!(
        block["layers"],
        json!([
            Layer::Explicit,
            Layer::Repository,
            Layer::Host,
            Layer::BuiltIn
        ])
    );
    let rules = &block["rules"];
    assert_eq!(
        block["require_rendered"]["default"],
        json!(onepipeline::templates::REQUIRE_RENDERED_DEFAULT)
    );
    for (name, rule) in [
        (
            "not_registered",
            onepipeline::templates::RULE_NOT_REGISTERED,
        ),
        ("no_layer", onepipeline::templates::RULE_NO_LAYER),
        ("not_extended", RULE_NOT_EXTENDED),
        ("criteria_type", RULE_CRITERIA_TYPE),
        ("no_provenance", RULE_NO_PROVENANCE),
        ("foreign", RULE_FOREIGN),
        ("template_changed", RULE_TEMPLATE_CHANGED),
        ("body_changed", RULE_BODY_CHANGED),
    ] {
        assert_eq!(rules[name].as_str(), Some(rule), "{name}");
        assert!(
            backticked().iter().any(|spelled| spelled.starts_with(rule)),
            "the contract's prose no longer spells `{rule}`"
        );
    }
    assert!(backticked().contains(block["remedy"].as_str().expect("the remedy")));
    // The remedy every C7 refusal is built from is the block's, character for character.
    assert_eq!(
        block["remedy"].as_str(),
        Some(onepipeline::templates::REMEDY)
    );

    // The name pattern: the block's is the constant's, and what a registration accepts is
    // what that pattern — read as the `^[first][rest]*$` it is — admits, probed at every
    // class boundary.
    let pattern = block["registration"]["name_pattern"]
        .as_str()
        .expect("the block states the name pattern");
    assert_eq!(pattern, onepipeline::templates::NAME_PATTERN);
    let classes: Vec<Vec<(char, char)>> = pattern
        .split('[')
        .skip(1)
        .map(|class| {
            let class: Vec<char> = class.split(']').next().expect("a class").chars().collect();
            let mut ranges = Vec::new();
            let mut at = 0;
            while at < class.len() {
                if at + 2 < class.len() && class[at + 1] == '-' {
                    ranges.push((class[at], class[at + 2]));
                    at += 3;
                } else {
                    ranges.push((class[at], class[at]));
                    at += 1;
                }
            }
            ranges
        })
        .collect();
    let [first, rest] = classes.as_slice() else {
        panic!("the pattern is `^[first][rest]*$`: {pattern}")
    };
    assert!(
        pattern.starts_with('^') && pattern.ends_with("]*$"),
        "{pattern}"
    );
    let admits =
        |ranges: &[(char, char)], c: char| ranges.iter().any(|(lo, hi)| (*lo..=*hi).contains(&c));
    let matches = |name: &str| {
        let mut chars = name.chars();
        chars.next().is_some_and(|c| admits(first, c)) && chars.all(|c| admits(rest, c))
    };
    let probe_root = std::env::temp_dir().join(format!(
        "onepipeline-contract-template-names-{}",
        std::process::id()
    ));
    std::fs::create_dir_all(&probe_root).expect("a probe root");
    for name in [
        "a", "z", "a-b", "a9", "z-0-y", "A", "0a", "-a", "a_b", "a.b", "aB", "a b", "é",
    ] {
        std::fs::write(
            probe_root.join(REGISTRATION_FILE),
            format!(
                "{REGISTRATION_KEY}: 1\ntemplates:\n  \"{name}\":\n    role: task\n    \
                 description: probe\n"
            ),
        )
        .expect("the probe registration is written");
        let accepted = onepipeline::verbs::template_list(&TemplateOptions {
            template_root: Some(probe_root.clone()),
            working_dir: probe_root.clone(),
            ..TemplateOptions::default()
        })
        .is_ok();
        assert_eq!(accepted, matches(name), "the name {name:?}");
    }
    // Each entry key the block names is required, and no other is read.
    let entry_keys: Vec<&str> = registration["entry_keys"]
        .as_array()
        .expect("the block names the entry keys")
        .iter()
        .map(|key| key.as_str().expect("a key"))
        .collect();
    let entry = |keys: &[&str]| {
        let body: String = keys
            .iter()
            .map(|key| match *key {
                "role" => "    role: task\n".to_owned(),
                other => format!("    {other}: probe\n"),
            })
            .collect();
        std::fs::write(
            probe_root.join(REGISTRATION_FILE),
            format!("{REGISTRATION_KEY}: 1\ntemplates:\n  probe:\n{body}"),
        )
        .expect("the probe registration is written");
        onepipeline::verbs::template_list(&TemplateOptions {
            template_root: Some(probe_root.clone()),
            working_dir: probe_root.clone(),
            ..TemplateOptions::default()
        })
    };
    assert!(
        entry(&entry_keys).is_ok(),
        "every entry key the block names"
    );
    for missing in &entry_keys {
        let rest: Vec<&str> = entry_keys
            .iter()
            .copied()
            .filter(|key| key != missing)
            .collect();
        let refused = entry(&rest).expect_err("an entry key is required");
        assert!(
            refused
                .to_string()
                .contains(&format!("missing field `{missing}`")),
            "{refused}"
        );
    }
    let mut extra = entry_keys.clone();
    extra.push("colour");
    let refused = entry(&extra).expect_err("no other key is read");
    assert!(
        refused.to_string().contains("unknown field `colour`"),
        "{refused}"
    );
    let _ = std::fs::remove_dir_all(&probe_root);

    // The base declares exactly what the block says, read by onetaskgraph's own loader.
    let base = onetaskgraph_core::LoaderDocument::new("onepipeline:plan-task", BASE)
        .and_then(|document| document.with_template(BASE, BASE_SOURCE))
        .and_then(|document| document.load())
        .expect("the base loads");
    let [declared] = base.variables() else {
        panic!("the base declares exactly one variable")
    };
    let stated = &block["criteria_variable"];
    assert_eq!(stated["name"].as_str(), Some(CRITERIA_VARIABLE));
    assert_eq!(declared.name(), CRITERIA_VARIABLE);
    assert_eq!(stated["type"].as_str(), Some(declared.kind().as_str()));
    assert_eq!(
        stated["items"].as_str(),
        declared.items().map(onetaskgraph_core::ItemType::as_str)
    );
    assert_eq!(stated["required"], json!(declared.required()));
    assert_eq!(stated["description"].as_str(), Some(declared.description()));
    assert_eq!(Some(&stated["schema"]), declared.schema());

    // The registration example, registered by a root of its own, and each answer's keys.
    let root = std::env::temp_dir().join(format!(
        "onepipeline-contract-templates-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("a scratch root");
    std::fs::write(
        root.join(REGISTRATION_FILE),
        fenced_block_naming("yaml", "onepipeline_templates:"),
    )
    .expect("the registration is written");
    let options = TemplateOptions {
        template_root: Some(root.clone()),
        working_dir: root.clone(),
        ..TemplateOptions::default()
    };
    let listed = onepipeline::verbs::template_list(&options).expect("the example registers");
    let named: Vec<(&str, Role)> = listed
        .templates
        .iter()
        .map(|listed| (listed.name.as_str(), listed.role))
        .collect();
    assert_eq!(
        named,
        [
            (BUILT_IN, Role::Task),
            ("design-doc", Role::Document),
            ("follow-up", Role::Task),
            ("plan-description", Role::Project)
        ]
    );
    let keys = |value: Value| -> Value {
        json!(value
            .as_object()
            .expect("an object")
            .keys()
            .cloned()
            .collect::<Vec<_>>())
    };
    let listed = serde_json::to_value(&listed).expect("the list serialises");
    assert_eq!(keys(listed.clone()), block["list_keys"]);
    assert_eq!(keys(listed["templates"][0].clone()), block["listed_keys"]);

    let resolved = onepipeline::verbs::template_resolve(BUILT_IN, &options)
        .expect("plan-task resolves to the built-in");
    assert_eq!(resolved.layer, Layer::BuiltIn);
    let stated = serde_json::to_value(&resolved).expect("the document serialises");
    assert_eq!(keys(stated.clone()), block["resolved_keys"]);
    // C8's `chain`: the built-in loads the base alone, stated as the base entry C8 spells.
    assert_eq!(
        stated["chain"],
        json!([{"name": block["base"], "layer": "built-in", "path": null}])
    );
    assert_eq!(
        block["loader_document_keys"],
        json!(onetaskgraph_core::LoaderDocument::KEYS),
        "the loader document is onetaskgraph's own"
    );
    assert_eq!(
        stated["reference"].as_str(),
        Some(format!("{REFERENCE_PREFIX}{BUILT_IN}").as_str())
    );
    let read = onetaskgraph_core::LoaderDocument::from_json(&stated.to_string())
        .expect("onetaskgraph reads what resolve --json prints");
    assert_eq!(
        read.load().expect("its digest is the one stated").digest(),
        resolved.digest
    );

    let checked = onepipeline::verbs::template_check(BUILT_IN, &options, &TemplateCheck::Template)
        .expect("the built-in passes C6a");
    assert_eq!(
        keys(serde_json::to_value(&checked).expect("it serialises")),
        block["checked_keys"]
    );

    // The command line the block names.
    let verbs: Vec<String> = Cli::command()
        .find_subcommand("template")
        .expect("the binary has a template group")
        .get_subcommands()
        .map(|verb| verb.get_name().to_owned())
        .collect();
    assert_eq!(json!(verbs), block["verbs"]);
    let Command::Start(started) = Cli::try_parse_from([
        "onepipeline",
        "start",
        "plans:demo",
        ROOT_FLAG,
        "templates",
        REQUIRE_RENDERED_FLAG,
        "true",
    ])
    .expect("start takes both flags")
    .command
    else {
        panic!("that is not a start")
    };
    assert_eq!(
        started.template_root.as_deref(),
        Some(Path::new("templates"))
    );
    assert_eq!(started.require_rendered, Some(true));
    Cli::try_parse_from([
        "onepipeline",
        "plan",
        "check",
        "plans:demo",
        ROOT_FLAG,
        "templates",
        REQUIRE_RENDERED_FLAG,
        "false",
    ])
    .expect("plan check takes both flags");
    Cli::try_parse_from(["onepipeline", "adopt", "demo", ROOT_FLAG, "x"])
        .expect_err("adopt replays the launch record's root and takes none");

    // And the launch config's two keys, at the version the block names.
    let path = root.join("launch.yaml");
    std::fs::write(
        &path,
        format!(
            "schema_version: {CONFIG_SCHEMA_VERSION}\n{ROOT_KEY}: ./templates\n\
             {REQUIRE_RENDERED_KEY}: true\n"
        ),
    )
    .expect("the config is written");
    let config = LaunchConfig::load(&path).expect("schema 12 carries both keys");
    assert_eq!(config.template_root.as_deref(), Some("./templates"));
    assert_eq!(config.require_rendered, Some(true));
    let _ = std::fs::remove_dir_all(&root);
}

/// The README's template paragraph restates the contract's C4 and C8: every backticked run
/// in it is one `docs/contract.md` writes, and its example is a command line this binary
/// parses piped into the loader-document flag the contract names.
#[test]
fn the_readmes_template_passage_is_a_gated_copy_of_the_contract() {
    let readme = std::fs::read_to_string(repo_root().join("README.md")).expect("the README");
    let passage = readme
        .split_once("A task's shape is a template its host owns.")
        .expect("the README has a template passage")
        .1
        .split_once("## What it does")
        .expect("that passage ends at the next section")
        .0;
    let (prose, example) = passage
        .split_once("```bash\n")
        .expect("the passage shows an example");
    for token in backticked_runs(prose) {
        assert!(
            CONTRACT.contains(&token),
            "the README's template passage writes `{token}`, which the contract does not"
        );
    }
    let example = example
        .split_once("\n```")
        .expect("the example's fence closes")
        .0
        .replace("\\\n", " ");
    let (ours, theirs) = example
        .split_once(" | ")
        .expect("the example pipes this binary into onetaskgraph");
    let parsed = Cli::try_parse_from(ours.split_whitespace())
        .unwrap_or_else(|error| panic!("the README shows `{ours}`, which does not parse: {error}"));
    assert!(
        matches!(
            parsed.command,
            Command::Template(onepipeline::cli::TemplateCommand::Resolve(ref resolve))
                if resolve.json
        ),
        "the README's example is not a `template resolve --json`: {ours}"
    );
    assert!(
        theirs.contains("--template-loader -") && CONTRACT.contains("--template-loader -"),
        "the README's example does not hand the loader document on stdin: {theirs}"
    );
}

/// The flags a supervisor's two most frequent reads take — `status`'s pair over
/// the provider report and `watch --log PATH` — and the library renderers beside
/// the first are what divergence entry 95 proposes and what the README states.
///
/// Held both ways against clap, because entry 95 is the only place this surface
/// is written down for the planner who owns the contract, and the README is what
/// a supervisor writes their allowlist against: a flag either kept past the code
/// is a command an allowlist approves and the binary refuses. `watch`'s whole
/// flag set is reconciled against entry 58 and the README's watch passage
/// elsewhere; what this adds is `status`'s, and entry 95's own statement of both.
#[test]
fn the_supervision_flags_are_what_divergence_95_and_the_readme_name() {
    let longs = |verb: &str| -> BTreeSet<String> {
        Cli::command()
            .get_subcommands()
            .find(|sub| sub.get_name() == verb)
            .unwrap_or_else(|| panic!("the binary offers `{verb}`"))
            .get_arguments()
            .filter_map(|arg| arg.get_long().map(str::to_string))
            .collect()
    };
    let flags_after = |text: &str, opening: &str| -> BTreeSet<String> {
        text.split_once(opening)
            .unwrap_or_else(|| panic!("the document states `{opening}`"))
            .1
            .split_once('`')
            .expect("the synopsis is one fenced span")
            .0
            .split_whitespace()
            .filter_map(|word| {
                word.trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '-')
                    .strip_prefix("--")
                    .map(str::to_string)
            })
            .collect()
    };

    let block = std::fs::read_to_string(repo_root().join("docs/contract-divergences.md"))
        .expect("the divergence record ships");
    let entry = block
        .split("\n## ")
        .find(|section| section.starts_with("95."))
        .expect("the record carries entry 95");
    let readme = std::fs::read_to_string(repo_root().join("README.md")).expect("the README ships");

    let status = longs("status");
    assert_eq!(
        flags_after(entry, "the views line reads `status"),
        status,
        "entry 95 proposes other `status` flags than this build offers"
    );
    assert_eq!(
        flags_after(&readme, "`status [RUN]"),
        status,
        "the README states other `status` flags than this build offers"
    );
    assert!(
        entry.contains("`watch` takes `--log PATH`") && longs("watch").contains("log"),
        "entry 95 and this build disagree on `watch --log`"
    );

    // The renderer the entry names, at the signature it is called with.
    assert!(entry.contains("`Status::render_without_providers`"));
    let _: fn(&verbs::Status) -> String = verbs::Status::render_without_providers;
    assert!(entry.contains("`Status::render_with_providers`"));
    let _: fn(&verbs::Status) -> String = verbs::Status::render_with_providers;

    // The statuses the entry says a logged watch keeps, and the one it refuses
    // with, are the ones this build returns.
    for code in [
        EXIT_SUCCESS,
        EXIT_NOTHING_DRIVING,
        EXIT_SURFACE_WAITING,
        EXIT_WATCH_ELAPSED,
        EXIT_NODE_SETTLED,
        EXIT_REFUSED,
    ] {
        assert!(
            entry.contains(&format!("`{code}`")),
            "entry 95 does not state exit `{code}`"
        );
    }
}

/// The reading `host --json` prints is the
/// document `schemas/host-reading.schema.json` states, generated from
/// `views::HostReading` and held to it exactly as the run reading is — and its
/// keys are the version-1 keys the plan's contract lists, every one required.
#[test]
fn the_host_reading_is_the_committed_schema_with_the_version_1_keys() {
    use onepipeline::views::{HostReading, HOST_READING_SCHEMA_VERSION};

    let generated = schemars::generate::SchemaSettings::draft2020_12()
        .for_serialize()
        .into_generator()
        .into_root_schema_for::<HostReading>()
        .to_value();
    let committed: Value = serde_json::from_str(
        &std::fs::read_to_string(repo_root().join("schemas/host-reading.schema.json"))
            .expect("schemas/host-reading.schema.json ships"),
    )
    .expect("the committed schema is JSON");
    assert_eq!(
        committed,
        generated,
        "schemas/host-reading.schema.json is not the schema of views::HostReading; if the \
         document changed deliberately, regenerate it from the type:\n{}",
        serde_json::to_string_pretty(&generated).expect("a schema renders")
    );
    assert_eq!(HOST_READING_SCHEMA_VERSION, 1);
    let keys = |schema: &Value| -> BTreeSet<String> {
        serde_json::from_value(schema["required"].clone()).expect("the schema states its keys")
    };
    let defs = &generated["$defs"];
    for (schema, expected) in [
        (
            &generated,
            &[
                "schema_version",
                "host",
                "root",
                "root_error",
                "free_space",
                "dispatches",
                "gone",
                "skipped",
            ][..],
        ),
        (
            &defs["FreeSpace"],
            &["roots", "free_bytes", "total_bytes", "error"][..],
        ),
        (&defs["FreeSpaceRoot"], &["role", "path", "measured_at"][..]),
        (
            &defs["DispatchRow"],
            &["run", "node", "launcher", "age_ms", "proof", "unproven"][..],
        ),
        (&defs["Gone"], &["run", "node", "reason"][..]),
        (&defs["SkippedRoot"], &["path", "reason"][..]),
    ] {
        assert_eq!(
            keys(schema),
            expected.iter().map(|k| (*k).to_owned()).collect()
        );
    }
    let words = |def: &str| generated["$defs"][def].to_string();
    for word in ["\"held\"", "\"unproven\""] {
        assert!(words("ProofWord").contains(word), "ProofWord lacks {word}");
    }
    for word in ["\"runs-root\"", "\"workspaces\""] {
        assert!(words("Role").contains(word), "Role lacks {word}");
    }

    // And `docs/contract-divergences.md` entry 118, which proposes the reading,
    // names exactly these keys and the proof's two words: a key the type gains or
    // loses and the proposal does not fails here.
    let record = std::fs::read_to_string(repo_root().join("docs/contract-divergences.md"))
        .expect("the divergences record");
    let entry = record
        .split("\n## 118. ")
        .nth(1)
        .and_then(|entry| entry.split("\n## ").next())
        .expect("entry 118 proposes the host reading");
    let bullet = entry
        .split("\n- `onepipeline host --json` prints")
        .nth(1)
        .and_then(|bullet| bullet.split("\n- ").next())
        .expect("entry 118 lists the reading's keys");
    let named: BTreeSet<String> = bullet
        .split('`')
        .skip(1)
        .step_by(2)
        .filter(|token| {
            token
                .chars()
                .all(|character| character.is_ascii_lowercase() || character == '_')
        })
        .map(str::to_owned)
        .collect();
    let mut stated: BTreeSet<String> = ["held", "unproven"].map(str::to_owned).into();
    for schema in [
        &generated,
        &defs["FreeSpace"],
        &defs["FreeSpaceRoot"],
        &defs["DispatchRow"],
        &defs["Gone"],
        &defs["SkippedRoot"],
    ] {
        stated.extend(keys(schema));
    }
    assert_eq!(
        named, stated,
        "docs/contract-divergences.md entry 118 names other keys than the reading has"
    );
}

/// The run reading `status <RUN> --json` prints is the document
/// `schemas/run-reading.schema.json` states, and the contract names it and the
/// SDK items behind it.
///
/// The committed schema is held equal to the one generated from
/// `views::RunReading` itself, so a field, a word or an invariant the type gains
/// or loses and the file does not fails here — and the contract's own example is
/// held to the type's fields and to the schema's words.
#[test]
fn the_run_reading_is_the_committed_schema_and_what_the_contract_names() {
    use onepipeline::views::{
        AwaitedRelease, EndedNode, Ending, EndingKind, Paused, Provenance, ReadingNode, RunReading,
        RunView, SettledIn,
    };

    // For serialization: the document is what the type writes, so a field it
    // always writes is required, and an `Option` is written as `null`.
    let generated = schemars::generate::SchemaSettings::draft2020_12()
        .for_serialize()
        .into_generator()
        .into_root_schema_for::<RunReading>()
        .to_value();
    let committed: Value = serde_json::from_str(
        &std::fs::read_to_string(repo_root().join("schemas/run-reading.schema.json"))
            .expect("schemas/run-reading.schema.json ships"),
    )
    .expect("the committed schema is JSON");
    assert_eq!(
        committed,
        generated,
        "schemas/run-reading.schema.json is not the schema of views::RunReading; if the \
         document changed deliberately, regenerate it from the type:\n{}",
        serde_json::to_string_pretty(&generated).expect("a schema renders")
    );

    // The contract's example has exactly the type's fields, and every word it
    // uses is one the schema allows.
    let example: Value = serde_json::from_str(&fenced_block_naming("json", "\"liveness\""))
        .expect("the contract's run reading example is JSON");
    assert_eq!(
        example["schema_version"], committed["properties"]["schema_version"]["const"],
        "the contract's example states a schema version the committed schema does not"
    );
    let reading = RunReading {
        labels: Default::default(),
        group: None,
        schema_version: 5,
        run_id: "demo-1".into(),
        public_id: "demo-1".into(),
        word: "ENDED failed",
        liveness: "DRIVER DEAD",
        driven: false,
        ending: Some(Ending {
            kind: EndingKind::Failed,
            nodes: vec![EndedNode {
                id: "sign-off".into(),
                status: "failed",
                outcome: Some("settled-from-evidence".into()),
            }],
        }),
        paused: None,
        nodes: vec![
            ReadingNode {
                domain: None,
                id: "build".into(),
                status: "done",
                outcome: Some("merged".into()),
                detail: None,
                awaiting: None,
                provenance: Some(Provenance {
                    settled: SettledIn::Run,
                    run: Some("demo-1".into()),
                }),
                changed_dependencies: Vec::new(),
            },
            ReadingNode {
                domain: None,
                id: "sign-off".into(),
                status: "failed",
                outcome: Some("settled-from-evidence".into()),
                detail: Some("the release notes were never signed".into()),
                awaiting: None,
                provenance: Some(Provenance {
                    settled: SettledIn::Run,
                    run: Some("demo-1".into()),
                }),
                changed_dependencies: vec!["build".into()],
            },
        ],
        unanswered: Vec::new(),
        inbox: Vec::new(),
        answered_notes: Vec::new(),
    };
    assert_eq!(
        example,
        serde_json::to_value(&reading).expect("a reading serialises"),
        "the contract's example is not what the type writes"
    );
    // A node held for its releases carries what it awaits, as the contract's
    // second example spells it; every other node omits the key.
    let held: Value = serde_json::from_str(&fenced_block_naming("json", "\"awaiting\": [{"))
        .expect("the contract's held node example is JSON");
    assert_eq!(
        held,
        serde_json::to_value(ReadingNode {
            domain: None,
            id: "consumer".into(),
            status: "complete-but-held",
            outcome: Some("held-for-release".into()),
            detail: Some(
                "complete, and held unlanded: awaiting the crate release of \
                 github.com/owner/engine, kept on feat/consumer at 4f2c9e1 (pushed); it lands \
                 when that release arrives"
                    .into()
            ),
            awaiting: Some(vec![AwaitedRelease {
                producer: "github.com/owner/engine".into(),
                target: "crate".into(),
            }]),
            provenance: Some(Provenance {
                settled: SettledIn::Run,
                run: Some("demo-2".into()),
            }),
            changed_dependencies: Vec::new(),
        })
        .expect("a node serialises"),
        "the contract's held node example is not what the type writes"
    );
    // Where each node's settlement was made, and which dependencies changed for it, as the
    // contract's provenance example spells them: a node continued from the store, and one this
    // run redid over a dependency that changed.
    let provenance: Value =
        serde_json::from_str(&fenced_block_naming("json", "\"settled\": \"store\""))
            .expect("the contract's provenance example is JSON");
    assert_eq!(
        provenance,
        json!([
            serde_json::to_value(ReadingNode {
                domain: None,
                id: "spike-b".into(),
                status: "done",
                outcome: Some("preserved".into()),
                detail: None,
                awaiting: None,
                provenance: Some(Provenance {
                    settled: SettledIn::Store,
                    run: Some("plan-1".into()),
                }),
                changed_dependencies: Vec::new(),
            })
            .expect("a node serialises"),
            serde_json::to_value(ReadingNode {
                domain: None,
                id: "finalize".into(),
                status: "running",
                outcome: None,
                detail: None,
                awaiting: None,
                provenance: None,
                changed_dependencies: vec!["spike-a".into()],
            })
            .expect("a node serialises"),
        ]),
        "the contract's provenance example is not what the type writes"
    );
    let paused = serde_json::to_value(Paused {
        human_actions: vec!["approve".into()],
        blocking_surface: false,
    })
    .expect("a pause serialises");
    assert_eq!(
        paused,
        json!({"human_actions": ["approve"], "blocking_surface": false})
    );
    let words = |field: &str| -> BTreeSet<String> {
        serde_json::from_value(generated["properties"][field]["enum"].clone())
            .unwrap_or_else(|_| panic!("the schema states the words `{field}` takes"))
    };
    let liveness: BTreeSet<String> = ["ACTIVE", "PARKED", "DRIVER DEAD", "UNDRIVEN"]
        .map(str::to_owned)
        .into();
    assert_eq!(words("liveness"), liveness);
    let mut word = liveness;
    word.extend(
        [
            "SETTLED",
            "ENDED failed",
            "ENDED unfinished",
            "ENDED stopped",
            "PAUSED",
        ]
        .map(str::to_owned),
    );
    assert_eq!(words("word"), word);
    for kind in [
        EndingKind::Complete,
        EndingKind::Failed,
        EndingKind::Unfinished,
        EndingKind::Stopped,
    ] {
        let wire = serde_json::to_value(kind).expect("a kind serialises");
        assert!(
            generated.to_string().contains(&wire.to_string()),
            "the schema does not name the ending `{wire}`"
        );
    }

    let _: fn(&RunView) -> RunReading = onepipeline::views::reading;
    let _: fn(&RunSummary) -> &'static str = onepipeline::views::standing_word_of;
    assert_contract_names(
        "run reading's",
        &[
            "`onepipeline status <RUN> --json`",
            "`schemas/run-reading.schema.json`",
            "`RunReading`",
            "`EndingKind { Complete, Failed, Unfinished, Stopped }`",
            "`Ending { kind, nodes: Vec<EndedNode> }`",
            "`EndedNode { id, status, outcome }`",
            "`ReadingNode { id, status, outcome, detail, awaiting, provenance, changed_dependencies }`",
            "`AwaitedRelease { producer, target }`",
            "`Provenance { settled: SettledIn, run: Option<String> }`",
            "`SettledIn { Run, Store }`",
            "`onepipeline.inputs`",
            "`onepipeline status \"$ONEPIPELINE_RUN_ID\" --json`",
            "`Paused { human_actions: Vec<String>, blocking_surface: bool }`",
            "`reading(&RunView) -> RunReading`",
            "`standing_word_of(&RunSummary) -> &'static str`",
            "`views::liveness_word`",
            "`SETTLED`",
            "`ENDED failed`",
            "`ENDED unfinished`",
            "`ENDED stopped`",
            "`PAUSED`",
        ],
    );
}

/// The `telemetry RUN --changes --json` document the contract states is the one
/// the public types read and write: every field, each word, and the exact sum.
#[test]
fn the_change_telemetry_document_in_the_contract_is_the_one_the_types_read_and_write() {
    let block: Value =
        serde_json::from_str(&fenced_block_naming("json", "\"publication_attempts\""))
            .expect("the contract's change telemetry document is JSON");
    let document: ChangeTelemetry = serde_json::from_value(block.clone())
        .expect("the contract's document reads into the types");
    assert_eq!(document.schema_version, CHANGE_TELEMETRY_SCHEMA_VERSION);
    assert_eq!(
        serde_json::to_value(&document).expect("it serialises"),
        block,
        "the types write back exactly the document the contract states"
    );

    let change = &document.changes[0];
    assert_eq!(change.lineage.last(), Some(&change.node));
    assert_eq!(
        change
            .gate_runs
            .iter()
            .map(|run| (run.gate, run.verdict))
            .collect::<Vec<_>>(),
        [
            (GateName::PrePush, GateVerdict::Failed),
            (GateName::PrePush, GateVerdict::Passed)
        ]
    );
    let ms = |seconds: f64| (seconds * 1_000.0).round() as i64;
    let gates: i64 = change.gate_runs.iter().map(|run| ms(run.seconds)).sum();
    assert_eq!(ms(change.gate_seconds), gates);
    let segments: i64 = Segment::ALL
        .iter()
        .map(|segment| ms(change.segments.get(*segment)))
        .sum();
    assert_eq!(
        Some(segments),
        change.cycle_seconds.map(ms),
        "the contract's own example sums exactly to its cycle"
    );
    // Every segment word the contract shows is one the type names.
    let mut shown: Vec<&str> = block["changes"][0]["segments"]
        .as_object()
        .expect("segments are an object")
        .keys()
        .map(String::as_str)
        .collect();
    shown.sort_unstable();
    let mut named: Vec<&str> = Segment::ALL
        .iter()
        .map(|segment| segment.as_str())
        .collect();
    named.sort_unstable();
    assert_eq!(shown, named);

    // Each word the prose says the document carries is one the types write.
    for word in ["no-verdict", "passed-with-skipped", "required-checks"] {
        assert!(
            CONTRACT.contains(word),
            "the contract no longer names {word}"
        );
        let read: Result<GateVerdict, _> = serde_json::from_value(json!(word));
        let gate: Result<GateName, _> = serde_json::from_value(json!(word));
        assert!(
            read.is_ok() || gate.is_ok(),
            "{word} is not a word the types read"
        );
    }
    for segment in Segment::ALL {
        let written = serde_json::to_value(segment).expect("a segment serialises");
        assert_eq!(written, json!(segment.as_str()));
    }
    let mut later = block.clone();
    later["schema_version"] = json!(2);
    assert!(serde_json::from_value::<ChangeTelemetry>(later).is_err());

    // Every time is a UTC millisecond stamp, and a document carrying another
    // shape is refused where it is read.
    assert_eq!(change.dispatched_at.as_str(), "2026-10-05T03:00:00.000Z");
    assert!(serde_json::from_value::<Stamp>(json!("2026-10-05T03:00:00Z")).is_err());
    let mut unstamped = block.clone();
    unstamped["changes"][0]["landed_at"] = json!("yesterday");
    assert!(serde_json::from_value::<ChangeTelemetry>(unstamped).is_err());
    // A gate run holds together: it does not end before it starts, and its
    // seconds are its stamps' difference.
    let mut backwards = block.clone();
    backwards["changes"][0]["gate_runs"][0]["ended_at"] = json!("2026-10-05T03:29:00.000Z");
    assert!(serde_json::from_value::<ChangeTelemetry>(backwards).is_err());
    let mut inconsistent = block.clone();
    inconsistent["changes"][0]["gate_runs"][0]["seconds"] = json!(1.0);
    assert!(serde_json::from_value::<ChangeTelemetry>(inconsistent).is_err());

    // A change holds together: its cycle is its landing's distance from its
    // dispatch and present exactly when it landed, its gate seconds are its gate
    // runs', its segments divide its cycle, and each is whole milliseconds.
    for (path, value) in [
        ("/changes/0/cycle_seconds", json!(9876.0)),
        ("/changes/0/cycle_seconds", Value::Null),
        ("/changes/0/landed_at", Value::Null),
        ("/changes/0/landing", Value::Null),
        ("/changes/0/landed_at", json!("2026-10-05T02:00:00.000Z")),
        ("/changes/0/gate_seconds", json!(2788.0)),
        ("/changes/0/segments/other", json!(1.0)),
        ("/changes/0/segments/scheduling", json!(-600.0)),
        ("/changes/0/segments/agent", json!(5399.9995)),
    ] {
        let mut broken = block.clone();
        *broken
            .pointer_mut(path)
            .expect("a field of the contract's document") = value;
        assert!(
            serde_json::from_value::<ChangeTelemetry>(broken).is_err(),
            "{path} was read back although the change no longer holds together"
        );
    }

    // A field the contract does not name is refused at every level of the
    // document — a consumer's typo fails loudly instead of being dropped.
    for path in [
        "",
        "/changes/0",
        "/changes/0/gate_runs/0",
        "/changes/0/segments",
    ] {
        let mut stray = block.clone();
        stray
            .pointer_mut(path)
            .and_then(Value::as_object_mut)
            .unwrap_or_else(|| panic!("{path} is an object in the contract's document"))
            .insert("not_a_field".into(), json!(true));
        let refused = serde_json::from_value::<ChangeTelemetry>(stray)
            .expect_err("an unknown field is refused");
        assert!(
            refused.to_string().contains("not_a_field"),
            "{path}: {refused}"
        );
    }
}

#[test]
fn preserve_stacking_amends_the_closeout_without_changing_its_schema() {
    let block = divergence_block("112.");
    assert_eq!(block["amends"], 110);
    assert_eq!(block["schema_version"], PLAN_SCHEMA_VERSION);
    let dependent: Node = serde_json::from_value(block["accepted"].clone()).unwrap();
    let dependency: Node = serde_json::from_value(block["dependency"].clone()).unwrap();
    assert_eq!(dependent.publish, Publish::Preserve);
    assert_eq!(dependency.publish, Publish::Preserve);
    assert_eq!(dependent.deps, vec![dependency.id]);
    assert_eq!(dependent.repo, dependency.repo);
    for value in block["landing_values"].as_array().unwrap() {
        let mut node = block["accepted"].clone();
        if value.is_null() {
            node.as_object_mut().unwrap().remove("publish");
        } else {
            node["publish"] = value.clone();
        }
        let node: Node = serde_json::from_value(node).unwrap();
        assert_eq!(node.publish, Publish::Land);
    }
    assert_eq!(block["fan_in_candidates"], json!(["H", "A"]));
    let source = include_str!("../src/plan.rs");
    for field in ["fan_in_reason", "base_conflict_reason"] {
        assert!(source.contains(block[field].as_str().unwrap()));
    }
}

#[test]
fn preserve_stacking_prose_is_the_contract_at_every_documented_surface() {
    fn passage(source: &str) -> String {
        let normalized = source
            .lines()
            .map(|line| line.trim().strip_prefix("///").unwrap_or(line).trim())
            .collect::<Vec<_>>()
            .join(" ")
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        let start = normalized
            .find("A preserve node may depend on any number of preserve nodes;")
            .unwrap();
        let ending = "the dependent fails as `infrastructure-failure` before dispatch.";
        let end = start + normalized[start..].find(ending).unwrap() + ending.len();
        normalized[start..end].to_owned()
    }
    let canonical = passage(include_str!("../docs/contract.md"));
    for (name, source) in [
        ("README", include_str!("../README.md")),
        (
            "divergence record",
            include_str!("../docs/contract-divergences.md"),
        ),
        ("publish docs", include_str!("../src/plan.rs")),
    ] {
        assert_eq!(
            passage(source),
            canonical,
            "{name} drifted from the approved contract"
        );
    }
}

/// The publication boundary's block is the plan schema's own: its plan parses through
/// the public types into the export edges, the classification and the record's
/// repositories it shows, and writes back as it reads; its context is the shape a mixed
/// dispatch carries; and its guidance steps are the ones the binary prints.
#[test]
fn the_publication_boundary_block_is_the_schema_and_the_guidance_the_binary_prints() {
    let block: Value = serde_json::from_str(&fenced_block_naming("json", "boundary_plan"))
        .expect("the boundary block is JSON");
    let plan: Plan = serde_json::from_value(block["boundary_plan"].clone())
        .expect("the boundary plan is a plan of this schema");
    assert_eq!(plan.export_edges.len(), 1);
    assert!(plan.export_edges[0].accepted_opaque.is_empty());
    let mut with_patterns = block["boundary_plan"].clone();
    with_patterns["export_edges"][0]["accepted_opaque"] = block["boundary_accepted_opaque"].clone();
    let golden: Value =
        serde_json::from_str(include_str!("golden/boundary-plan-accepted-opaque-v3.json"))
            .expect("the accepted opaque launch plan golden reads");
    assert_eq!(with_patterns, golden);
    let accepted: Plan = serde_json::from_value(with_patterns.clone())
        .expect("the launch plan accepts opaque patterns");
    assert_eq!(serde_json::to_value(accepted).unwrap(), with_patterns);

    let edge = &plan.export_edges[0];
    assert_eq!(
        (
            edge.from.as_str(),
            edge.to.as_str(),
            edge.source_directory.as_str(),
            edge.target_directory.as_str()
        ),
        ("generalize", "examples", "examples/generic", "examples")
    );
    let producer = plan
        .tasks
        .iter()
        .find(|node| node.id == "generalize")
        .expect("the producer");
    assert_eq!(
        producer.classification,
        onetaskgraph_plugin_api::Classification::Private
    );
    assert_eq!(
        producer
            .task_record
            .as_ref()
            .map(|record| record.repositories.len()),
        Some(2)
    );
    assert_eq!(
        serde_json::to_value(&plan).expect("a plan serializes"),
        block["boundary_plan"],
        "the boundary plan does not round-trip as the contract writes it"
    );
    let context = &block["boundary_context"]["boundary"];
    assert_eq!(context["mixed"], json!(true));
    assert!(["public", "private"].contains(&context["clearance"].as_str().unwrap_or_default()));

    let printed = std::process::Command::new(env!("CARGO_BIN_EXE_onepipeline"))
        .args(["boundary", "guidance", "--json"])
        .output()
        .expect("the binary runs");
    assert!(printed.status.success());
    let guidance: Value = serde_json::from_slice(&printed.stdout).expect("one JSON object");
    let steps: Vec<Value> = guidance["steps"]
        .as_array()
        .expect("steps")
        .iter()
        .map(|step| step["step"].clone())
        .collect();
    assert_eq!(Value::Array(steps), block["boundary_guidance_steps"]);
    // The version and the synthetic coordinating plan are the binary's own, field for field:
    // a private preserved producer and a public consumer, each with its own visibility, the
    // `onepipeline.export_edges` entry joining them, and a projection carrying nothing private.
    assert_eq!(
        guidance["schema_version"],
        block["boundary_guidance_schema_version"]
    );
    assert_eq!(guidance["example"], block["boundary_guidance_example"]);
    let example: Plan = serde_json::from_value(json!({
        "schema_version": 3,
        "name": "generic-example",
        "tasks": block["boundary_guidance_example"]["tasks"]
            .as_array()
            .expect("the example's tasks")
            .iter()
            .map(|task| json!({"id": task["id"], "classification": task["visibility"]}))
            .collect::<Vec<_>>(),
        "export_edges": block["boundary_guidance_example"]["export_edges"],
    }))
    .expect("the example's tasks and edge are a plan of this schema");
    assert_eq!(
        example
            .tasks
            .iter()
            .map(|node| node.classification)
            .collect::<Vec<_>>(),
        [
            onetaskgraph_plugin_api::Classification::Private,
            onetaskgraph_plugin_api::Classification::Public
        ]
    );
    assert_contract_names(
        "the publication boundary",
        &[
            "onepipeline.export_edges",
            "onepipeline boundary validate-envelope --run RUN",
            "onepipeline boundary guidance [--json]",
            "## Repository boundary",
            "<host prefix>public/<opaque id>/task-<ordinal>",
            "never its project's: a public task of a private coordinating project is public",
            "the `coordination` lines",
        ],
    );
}

/// Scratch reclamation is the additive event vocabulary the manager approved.
#[test]
fn dispatch_scratch_lifetime_is_the_divergence_surface() {
    use clap::Parser;
    use onepipeline::cli::{Cli, Command, ScratchCommand};
    use onepipeline::event::{EventKind, PipelineKind};
    let contract = divergence_block("127.");
    // The events bundle that first carried the scratch kinds; entry 128's claim
    // lease and entry 130's reply surface raised the compiled-in one since, which
    // entry 130's own test pins.
    assert_eq!(contract["bundle_versions"]["events"], "1.5.0");
    assert!(
        matches!(Cli::try_parse_from(["onepipeline", "scratch", "discard", "example"]).unwrap().command, Command::Scratch(ScratchCommand::Discard { run }) if run == "example")
    );
    for (word, kind) in [
        ("scratch-removed", PipelineKind::ScratchRemoved),
        ("scratch-retained", PipelineKind::ScratchRetained),
    ] {
        assert_eq!(PipelineKind::from_wire(&EventKind(word.into())), Some(kind));
        assert_eq!(kind.as_str(), word);
        onepipeline::payload::registry()
            .check(&onepipeline::payload::schema_of(kind), &contract[word])
            .expect("the approved scratch payload validates against its registered document");
    }
}

#[test]
fn scratch_payloads_reject_relative_paths_and_empty_errors_at_the_registered_boundary() {
    use onepipeline::event::PipelineKind;
    use onepipeline::payload::{registry, schema_of};
    let registry = registry();
    for path in [
        "/absolute/scratch/dispatch",
        r"C:\scratch\dispatch",
        r"\\server\share\dispatch",
    ] {
        let retained =
            json!({"ending":"failed", "dirs":[{"path":path,"bytes":4096}], "total_bytes":4096});
        registry
            .check(&schema_of(PipelineKind::ScratchRetained), &retained)
            .unwrap();
    }
    for path in [
        "relative/dispatch",
        r"\\\server\share",
        r"\\server\\share",
        r"\\server\",
    ] {
        let invalid =
            json!({"ending":"failed", "dirs":[{"path":path,"bytes":4096}], "total_bytes":4096});
        assert!(
            registry
                .check(&schema_of(PipelineKind::ScratchRetained), &invalid)
                .is_err(),
            "accepted {path:?}"
        );
    }
    for failure in [
        json!({"path":"relative/dispatch","error":"denied"}),
        json!({"path":"/absolute/dispatch","error":""}),
    ] {
        let removed = json!({"trigger":"discard", "dirs":0, "bytes":0, "failed":[failure]});
        assert!(registry
            .check(&schema_of(PipelineKind::ScratchRemoved), &removed)
            .is_err());
    }
}

#[test]
fn review_discovery_is_the_recorded_contract_and_registered_payload() {
    use onepipeline::{
        channel::{Command, SurfaceKind},
        event::PipelineKind,
    };
    let block = divergence_block("122.");
    let batched = divergence_block("124.");
    assert_eq!(batched["verb"], block["verb"]);
    assert_eq!(batched["discovery_read"], "review_standings");
    assert_eq!(batched["view_read"], "review_comments");
    assert_eq!(batched["record_kind"], block["record_kind"]);
    assert_eq!(batched["record_shape_changed"], false);
    assert_eq!(block["verb"], "review");
    assert_eq!(
        serde_json::to_value(Command::Review {}).unwrap(),
        json!({"op": "review"})
    );
    assert_eq!(
        block["surface_kind"],
        "review-comment".parse::<SurfaceKind>().unwrap().as_str()
    );
    assert_eq!(
        block["record_kind"],
        PipelineKind::ReviewCommentsRead.as_str()
    );
    let registry = onepipeline::payload::registry();
    let id = onepipeline::payload::schema_of(PipelineKind::ReviewCommentsRead);
    registry.check(&id, &json!({"node":"reader", "change_url":"https://github.com/owner/service/pull/1", "marker":"opaque", "unchanged":false,"cost":{"graphql_points":1,"rest_requests":0},"comments":[]})).unwrap();
    assert!(registry.check(&id, &json!({"node":"reader"})).is_err());
    assert_eq!(block["store_review_keys"], json!([]));
    assert_eq!(block["results_schema_version"], 1);
    let golden: Value = serde_json::from_str(
        &std::fs::read_to_string(repo_root().join(block["results_golden"].as_str().unwrap()))
            .unwrap(),
    )
    .unwrap();
    assert_eq!(golden["schema_version"], block["results_schema_version"]);
    assert!(serde_json::from_value::<Command>(json!({"op":"review","typo":true})).is_err());
    // Exhaustive destructuring and the return signature hold both the field
    // set and widths to the sibling type, even if a future field is omitted at
    // its default by serde.
    fn producer_cost(value: onevcs::ReadCost) -> (u32, u32) {
        let onevcs::ReadCost {
            graphql_points,
            rest_requests,
        } = value;
        (graphql_points, rest_requests)
    }
    let maximum = onevcs::ReadCost {
        graphql_points: u32::MAX,
        rest_requests: u32::MAX,
    };
    assert_eq!(producer_cost(maximum), (u32::MAX, u32::MAX));
    let serialized = serde_json::to_value(maximum).unwrap();
    let producer_fields: BTreeSet<_> = serialized.as_object().unwrap().keys().collect();
    let schema = &registry.schema(&id).unwrap()["properties"]["cost"];
    let declared_fields: BTreeSet<_> = schema["properties"].as_object().unwrap().keys().collect();
    assert_eq!(declared_fields, producer_fields);
    let required: BTreeSet<String> = serde_json::from_value(schema["required"].clone()).unwrap();
    assert_eq!(required, producer_fields.into_iter().cloned().collect());

    let mut read = json!({"node":"reader", "change_url":"https://github.com/owner/service/pull/1", "marker":"opaque", "unchanged":false,"cost":serialized,"comments":[]});
    registry.check(&id, &read).unwrap();
    read["cost"] = serde_json::to_value(onevcs::ReadCost::default()).unwrap();
    registry.check(&id, &read).unwrap();
    for field in ["graphql_points", "rest_requests"] {
        for invalid in [json!(-1), json!(u64::from(u32::MAX) + 1), json!(1.5)] {
            read["cost"][field] = invalid;
            assert!(registry.check(&id, &read).is_err(), "{field}: {read}");
        }
        read["cost"][field] = json!(0);
    }
    for receipt in [
        onepipeline::verbs::ReviewReceipt::Performed {
            error: None,
            outstanding: Vec::new(),
        },
        onepipeline::verbs::ReviewReceipt::Requested { request: 4 },
        onepipeline::verbs::ReviewReceipt::Performed {
            error: Some("host failed".into()),
            outstanding: vec!["b".into()],
        },
    ] {
        let rendered = onepipeline::verbs::render_review(&receipt, true).unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(&rendered).unwrap(),
            serde_json::to_value(&receipt).unwrap()
        );
    }
}

#[test]
fn deferred_review_republication_is_the_recorded_outcome() {
    use onepipeline::event::PipelineKind;
    let block = divergence_block("125.");
    assert_eq!(block["deferred_outcome"], "change-review-draft-unchecked");
    assert_eq!(block["status"], "done");
    assert_eq!(block["landing"], "unlanded");
    assert_eq!(
        block["republication"],
        json!({"defer_checks":true,"adopt":true})
    );
    assert_eq!(block["fallback_refusal"], "UnrecordedChangeHead");
    assert_eq!(block["fallback"], "watched");
    assert_eq!(block["branch_mismatch"], "refused");
    onepipeline::payload::registry().check(
        &onepipeline::payload::schema_of(PipelineKind::NodeSettled),
        &json!({"node":"draft", "status":"done", "outcome":block["deferred_outcome"], "landing":block["landing"]}),
    ).unwrap();
}

/// Entry 126's readjustment is this build's own: `readjust` is an op the planner may
/// issue and nobody else, deserialized into its own variant and round-tripping
/// unchanged; each of its eight kinds is spelled by `PipelineKind` and its record is
/// admitted by the registered document, every closed word the entry names is admitted
/// and an unnamed one refused; each surface kind is a surface kind; the receipts render
/// as the entry shows them, `outstanding` left off when empty, and exit as the `review`
/// verb's do; and both bundles are at the versions it names.
#[test]
fn the_readjustment_is_what_the_divergence_record_names() {
    use onepipeline::event::{EventKind, PipelineKind, PIPELINE_KINDS};
    use onepipeline::payload::{registry, schema_of};
    use onepipeline::verbs::{render_readjust, render_review, ReadjustReceipt, ReviewReceipt};
    let block = divergence_block("126.");

    let op = block["verb"]["op"]
        .as_str()
        .expect("entry 126 names its op");
    assert!(!OPS.contains(&op), "`{op}` is on the contract's own list");
    let edit: Edit = serde_json::from_value(json!({"op": op})).expect("the op deserializes");
    assert_eq!(op_of(&edit), op);
    assert_eq!(onepipeline::channel::op_of(&edit), op);
    assert_eq!(serde_json::to_value(&edit).unwrap(), json!({"op": op}));
    allows(Author::planner(), &edit).expect("the planner may readjust");
    assert!(allows(Author::from("monitor"), &edit).is_err());
    assert!(serde_json::from_value::<Edit>(json!({"op": op, "typo": true})).is_err());
    let parsed = onepipeline::cli::Cli::try_parse_from([
        "onepipeline",
        block["verb"]["name"].as_str().expect("the verb"),
        "run",
        block["verb"]["json_flag"].as_str().expect("the flag"),
    ])
    .expect("the verb parses");
    assert!(
        format!("{parsed:?}").contains("Readjust(ReadjustArgs { run: \"run\", json: true })"),
        "{parsed:?}"
    );

    let kinds: Vec<String> =
        serde_json::from_value(block["event_kinds"].clone()).expect("entry 126 names its kinds");
    let registry = registry();
    for kind in &kinds {
        let emitted = PipelineKind::from_wire(&EventKind(kind.clone()))
            .unwrap_or_else(|| panic!("{kind} is not a kind this build emits"));
        assert!(PIPELINE_KINDS.contains(&emitted));
        registry
            .check(&schema_of(emitted), &block["records"][kind.as_str()])
            .unwrap_or_else(|why| panic!("entry 126's {kind} is refused: {why}"));
    }
    let landed = schema_of(PipelineKind::NodeLanded);
    registry
        .check(&landed, &block["absorbed_landing"])
        .expect("an absorbed node's landing");
    // Every closed word the entry names is admitted at its key, and one it does not
    // name is refused there.
    for (kind, key, words) in [
        ("node-landed", "detected_by", "detected_by"),
        ("node-landed", "trigger", "triggers"),
        ("node-readjusted", "retarget", "retarget"),
        ("node-readjusted", "content", "content"),
        ("node-checks-read", "verdict", "verdicts"),
    ] {
        let id = schema_of(PipelineKind::from_wire(&EventKind(kind.into())).expect("a kind"));
        let mut record = block["records"][kind].clone();
        for word in block[words].as_array().expect("entry 126 names the words") {
            record[key] = word.clone();
            registry
                .check(&id, &record)
                .unwrap_or_else(|why| panic!("{kind}'s {key} {word} is refused: {why}"));
        }
        record[key] = json!("whim");
        assert!(
            registry.check(&id, &record).is_err(),
            "{kind} took a {key} of whim"
        );
    }
    let started = schema_of(PipelineKind::NodeRestackStarted);
    registry
        .check(
            &started,
            &json!({"node": "b", "onto": [{"branch": "main", "head": "1f2e3d4c5b6a79881726354453627180918a7b6c"}], "cause": block["restack_cause"]}),
        )
        .expect("a restack a readjustment starts");
    for outcome in block["outcomes"]
        .as_array()
        .expect("entry 126 names its outcomes")
    {
        registry
            .check(
                &schema_of(PipelineKind::NodeSettled),
                &json!({"status": "done", "outcome": outcome}),
            )
            .unwrap_or_else(|why| panic!("{outcome} is refused: {why}"));
    }
    for kind in block["surfaces"]
        .as_object()
        .expect("entry 126 names its surfaces")
        .keys()
    {
        kind.parse::<SurfaceKind>()
            .unwrap_or_else(|why| panic!("{kind} is not a surface kind: {why}"));
    }

    let performed = ReadjustReceipt::Performed {
        error: block["receipts"]["performed"]["error"]
            .as_str()
            .map(str::to_owned),
        outstanding: vec!["b".into()],
    };
    let quiet = ReadjustReceipt::Performed {
        error: None,
        outstanding: Vec::new(),
    };
    let requested = ReadjustReceipt::Requested { request: 7 };
    for (receipt, shown, code) in [
        (&performed, "performed", 1),
        (&quiet, "quiet", 0),
        (&requested, "requested", 0),
    ] {
        let rendered: Value =
            serde_json::from_str(&render_readjust(receipt, true).unwrap()).unwrap();
        assert_eq!(rendered, block["receipts"][shown], "{shown}");
        assert_eq!(receipt.exit_code(), code, "{shown}");
    }
    assert!(render_readjust(&performed, false)
        .unwrap()
        .contains("check verdict outstanding: b"));
    let review = ReviewReceipt::Performed {
        error: None,
        outstanding: Vec::new(),
    };
    assert_eq!(
        serde_json::from_str::<Value>(&render_review(&review, true).unwrap()).unwrap(),
        json!({"state": "performed"})
    );

    // The versions the readjustment raised both bundles to; entries 127 and 128 raised
    // the events bundle since, and entry 130 both.
    assert_eq!(
        block["bundle_versions"],
        json!({"events": "1.4.0", "planner_channel": "1.4.0"})
    );
    assert!(
        onepipeline::channel::layout::bundle_json().contains(&format!("\"{op}\"")),
        "the planner-channel bundle does not carry `{op}`"
    );
}

/// Entry 123's manager landings are this build's own: its six kinds are spelled by
/// `PipelineKind`, each registered payload document admits the transition the
/// block records and refuses one missing what it always carries, its three verbs
/// are the binary's, `landing-progress` is a condition `--until` reads, and every
/// significance word it names is `onevcs`'s own.
#[test]
fn the_manager_landing_contract_is_what_the_divergence_record_names() {
    use onepipeline::cli::{watch_conditions, WatchUntil};
    use onepipeline::event::PipelineKind;
    use onepipeline::payload::{registry, schema_of};
    let block = divergence_block("123.");
    let landing = [
        PipelineKind::LandingRegistered,
        PipelineKind::LandingDrafting,
        PipelineKind::LandingStarted,
        PipelineKind::LandingFinished,
        PipelineKind::LandingRefused,
        PipelineKind::LandingDied,
    ];
    let kinds: Vec<String> =
        serde_json::from_value(block["event_kinds"].clone()).expect("entry 123 names its kinds");
    assert_eq!(kinds, landing.map(|kind| kind.as_str().to_owned()));
    let terminal: Vec<String> = serde_json::from_value(block["terminal_kinds"].clone())
        .expect("entry 123 names its terminal kinds");
    let registry = registry();
    for kind in landing {
        let id = schema_of(kind);
        let carries_status = matches!(
            kind,
            PipelineKind::LandingFinished | PipelineKind::LandingRefused
        );
        let example = if carries_status {
            &block["terminal"]
        } else {
            &block["transition"]
        };
        registry
            .check(&id, example)
            .unwrap_or_else(|why| panic!("entry 123's payload is refused as {kind}: {why}"));
        if carries_status {
            assert!(terminal.contains(&kind.as_str().to_owned()), "{kind}");
            let mut unstated = example.clone();
            unstated
                .as_object_mut()
                .expect("a payload")
                .remove("status");
            assert!(
                registry.check(&id, &unstated).is_err(),
                "a {kind} carrying no status was admitted"
            );
        }
        for key in ["landing_id", "flow_id", "operation", "subjects", "message"] {
            let mut partial = example.clone();
            partial.as_object_mut().expect("a payload").remove(key);
            assert!(
                registry.check(&id, &partial).is_err(),
                "a {kind} with no {key} was admitted"
            );
        }
        let mut unknown = example.clone();
        unknown["operation"] = json!("rebase");
        assert!(
            registry.check(&id, &unknown).is_err(),
            "a {kind} naming an operation no verb is was admitted"
        );
    }
    let verbs: Vec<String> =
        serde_json::from_value(block["verbs"].clone()).expect("entry 123 names its verbs");
    let command = Cli::command();
    for verb in &verbs {
        assert!(
            command.find_subcommand(verb).is_some(),
            "the binary offers no `{verb}`"
        );
    }
    let condition = block["watch_condition"].as_str().expect("a condition");
    assert_eq!(
        condition.parse::<WatchUntil>(),
        Ok(WatchUntil::LandingProgress)
    );
    assert!(watch_conditions().contains(&condition));
    for (kind, word) in block["significance"]
        .as_object()
        .expect("entry 123 maps each kind to its significance")
    {
        assert!(kinds.contains(kind), "{kind}");
        serde_json::from_value::<onepipeline::vocabulary::Significance>(word.clone())
            .unwrap_or_else(|why| panic!("{kind}'s word {word} is not onevcs's: {why}"));
    }
    // The bundle that first carried the landings; later entries raised it, and
    // entry 151 raised its major, so the compiled-in bundle is that one or later.
    let release = |text: &str| -> (u64, u64, u64) {
        let parts: Vec<u64> = text
            .split('.')
            .map(|part| part.parse().expect("a numeric version part"))
            .collect();
        (parts[0], parts[1], parts[2])
    };
    let carried = release(
        block["bundle_versions"]["events"]
            .as_str()
            .expect("entry 123 names its events bundle"),
    );
    let compiled = release(onepipeline::vocabulary::EVENTS_BUNDLE_VERSION);
    assert_eq!(carried, (1, 4, 0));
    assert!(carried <= compiled, "{compiled:?}");
}

/// Entry 130's reply surface is this build's own: the flag is `start`'s and the key
/// the launch config's, at the schema version the entry names; the history scope is
/// the agents module's; `decline` deserializes into its own variant, round-trips, is
/// the planner's to issue and no other author's by default; both kinds are spelled by
/// `PipelineKind` and their records admitted by the registered documents, each closed
/// word admitted and an unnamed one refused; `decline-applied` is admitted inside an
/// `edit-committed`; each refusal is a `channel::Refusal` carried on a command's
/// outcome under the field the entry names, and omitted where there is none; the
/// results golden is at the version it names; no plan-store key for replies is added;
/// and both bundles are at its versions and carry the op and the kinds.
#[test]
fn the_review_reply_surface_is_what_the_divergence_record_names() {
    use onepipeline::channel::layout::{CommandOutcome, Op};
    use onepipeline::channel::{Author, Command, CommandResult, CommandVerdict, Refusal};
    use onepipeline::payload::{registry, schema_of};
    let block = divergence_block("130.");

    let start = Cli::command();
    let start = start
        .find_subcommand("start")
        .expect("`start` is a verb of the binary");
    let flag = block["launch"]["flag"].as_str().expect("the flag");
    assert!(
        start.get_arguments().any(|argument| argument
            .get_long()
            .map(|long| format!("--{long}"))
            .as_deref()
            == Some(flag)),
        "`start` takes no {flag}"
    );
    // The version that added the key, which later versions go on reading.
    let added = block["launch"]["config_schema_version"]
        .as_u64()
        .expect("the version the key arrived at");
    assert_eq!(added, 13);
    assert!(onepipeline::filter::LAUNCH_CONFIG_SCHEMA_VERSIONS_READ
        .iter()
        .any(|read| u64::from(*read) == added));
    assert!(u64::from(LAUNCH_CONFIG_SCHEMA_VERSION) >= added);
    let key = block["launch"]["config_key"].as_str().expect("the key");
    assert_eq!(block["launch"]["launch_record_key"], key);
    let named = LaunchConfig {
        review_reply_graph: Some("./graphs/review-reply.yaml".to_owned()),
        ..LaunchConfig::default()
    };
    let written = serde_json::to_value(&named).expect("a launch config serializes");
    assert_eq!(written[key], "./graphs/review-reply.yaml");
    assert!(serde_json::to_value(LaunchConfig::default())
        .expect("a launch config serializes")
        .get(key)
        .is_none());
    assert_eq!(
        block["history_scope"],
        onepipeline::agents::Scope::ReviewReply.as_str()
    );
    assert_eq!(block["persona"], block["history_scope"]);

    let op: Command = serde_json::from_value(block["op"].clone()).expect("the op deserializes");
    assert!(matches!(op, Command::Decline { .. }), "{op:?}");
    assert_eq!(
        serde_json::to_value(&op).expect("it serializes"),
        block["op"]
    );
    assert_eq!(onepipeline::channel::op_of(&op), "decline");
    assert_eq!(Op::of_word("decline"), Some(Op::Decline));
    onepipeline::channel::allows(Author::planner(), &op).expect("the planner may decline");
    let allowlist = onepipeline::channel::layout::allowlist();
    assert_eq!(
        allowlist.authors().len(),
        1,
        "the compiled-in allowlist declares an author beside the planner"
    );
    let mut typo = block["op"].clone();
    typo["typo"] = json!(true);
    assert!(serde_json::from_value::<Command>(typo).is_err());

    let registry = registry();
    let kinds: Vec<String> =
        serde_json::from_value(block["event_kinds"].clone()).expect("the kinds");
    assert_eq!(
        kinds,
        [
            PipelineKind::ReviewReplyPosted,
            PipelineKind::ReviewReplyNotDrafted
        ]
        .map(|kind| kind.as_str().to_owned())
    );
    for (kind, record) in block["records"].as_object().expect("the records") {
        let kind = PipelineKind::from_wire(&EventKind(kind.clone()))
            .unwrap_or_else(|| panic!("{kind} is not a kind this build emits"));
        registry
            .check(&schema_of(kind), record)
            .unwrap_or_else(|why| panic!("{kind}: {why:?}"));
        let mut missing = record.clone();
        missing.as_object_mut().unwrap().remove("node");
        assert!(
            registry.check(&schema_of(kind), &missing).is_err(),
            "{kind}"
        );
    }
    let posted = schema_of(PipelineKind::ReviewReplyPosted);
    for word in block["dispositions"].as_array().expect("the dispositions") {
        let mut record = block["records"]["review-reply-posted"].clone();
        record["disposition"] = word.clone();
        registry
            .check(&posted, &record)
            .expect("a disposition the entry names");
    }
    let mut unnamed = block["records"]["review-reply-posted"].clone();
    unnamed["disposition"] = json!("ignored");
    assert!(registry.check(&posted, &unnamed).is_err());
    let undrafted = schema_of(PipelineKind::ReviewReplyNotDrafted);
    for word in block["endings"].as_array().expect("the endings") {
        let mut record = block["records"]["review-reply-not-drafted"].clone();
        record["ending"] = word.clone();
        registry
            .check(&undrafted, &record)
            .expect("an ending the entry names");
    }
    let mut unnamed = block["records"]["review-reply-not-drafted"].clone();
    unnamed["ending"] = json!("forgotten");
    assert!(registry.check(&undrafted, &unnamed).is_err());
    let mut applied = block["decline_applied"].clone();
    applied["kind"] = json!(block["operation_kinds"][0]);
    registry
        .check(
            &schema_of(PipelineKind::EditCommitted),
            &json!({"author": "planner", "command": block["op"], "operations": [applied],
                    "operation_kinds": block["operation_kinds"]}),
        )
        .expect("an edit-committed carrying decline-applied");
    assert_eq!(
        block["surface_kind"],
        onepipeline::channel::SurfaceKind::REVIEW_REPLY_PENDING
    );
    assert!(block["surface_kind"]
        .as_str()
        .unwrap()
        .parse::<onepipeline::channel::SurfaceKind>()
        .is_ok());

    let field = block["command_result_refusal_field"]
        .as_str()
        .expect("the field");
    for refusal in block["refusals"].as_array().expect("the refusals") {
        let typed: Refusal = serde_json::from_value(refusal.clone())
            .unwrap_or_else(|why| panic!("{refusal} is not a refusal: {why}"));
        assert_eq!(&serde_json::to_value(&typed).unwrap(), refusal);
        assert!(typed
            .to_string()
            .contains(refusal["node"].as_str().unwrap()));
        let result = CommandResult {
            index: 0,
            op: "decline".to_owned(),
            outcome: CommandVerdict::Refused,
            reason: Some(typed.to_string()),
            refusal: Some(typed.clone()),
            turn: None,
        };
        let wire = serde_json::to_value(&result).unwrap();
        assert_eq!(&wire[field], refusal);
        let outcome = CommandOutcome {
            id: 1,
            applied: false,
            reason: result.reason.clone(),
            results: vec![result],
        };
        let read: CommandOutcome =
            serde_json::from_value(serde_json::to_value(&outcome).unwrap()).unwrap();
        assert_eq!(read, outcome);
        assert_eq!(
            onepipeline::error::Error::from(typed).exit_code(),
            EXIT_REFUSED
        );
    }
    let bare = serde_json::to_value(CommandResult {
        index: 0,
        op: "decline".to_owned(),
        outcome: CommandVerdict::Applied,
        reason: None,
        refusal: None,
        turn: None,
    })
    .unwrap();
    assert!(bare.get(field).is_none(), "{bare}");

    let golden: Value = serde_json::from_str(
        &std::fs::read_to_string(repo_root().join(block["results_golden"].as_str().unwrap()))
            .unwrap(),
    )
    .unwrap();
    assert_eq!(golden["schema_version"], block["results_schema_version"]);
    assert_eq!(block["store_review_keys"], json!([]));
    // The versions this entry raised both bundles to; entry 132 raised the events
    // bundle since, and entry 133 the planner channel's.
    assert_eq!(
        block["bundle_versions"],
        json!({"events": "1.7.0", "planner_channel": "1.5.0"})
    );
    assert!(onepipeline::channel::layout::bundle_json().contains("\"decline\""));
    let events = onepipeline::vocabulary::events_bundle_json();
    for kind in &kinds {
        assert!(
            events.contains(&format!("agent.pipeline.{kind}@")),
            "{kind}"
        );
    }
}

/// The interrupting-note surface entry 133 proposes is what this build declares:
/// `deliver`'s three values and default, a note carrying a deadline, a
/// `withdraw-note` that refuses a field it does not declare, the `turn` a
/// delivered note and its command result carry — and an outcome or record
/// written before either had one still reads, and writes back without it.
#[test]
fn the_interrupting_note_surface_is_what_entry_133_names() {
    use onepipeline::channel::{CommandResult, CommandVerdict, Deliver};
    use onepipeline::note::NoteTurn;
    let block = divergence_block("133.");
    let values = |schema: Value| -> Vec<Value> {
        schema["oneOf"]
            .as_array()
            .expect("one schema per value")
            .iter()
            .map(|value| value["const"].clone())
            .collect()
    };
    assert_eq!(
        values(serde_json::to_value(schemars::schema_for!(Deliver)).unwrap()),
        block["deliver"].as_array().unwrap().clone(),
        "`deliver`'s values are not the ones entry 133 names"
    );
    assert_eq!(json!(Deliver::default()), block["default_deliver"]);
    assert_eq!(
        values(serde_json::to_value(schemars::schema_for!(NoteTurn)).unwrap()),
        block["turn"].as_array().unwrap().clone(),
        "a delivered note's `turn` values are not the ones entry 133 names"
    );

    let note: Edit = serde_json::from_value(block["note"].clone()).expect("the note reads");
    let Edit::Note {
        deliver,
        delivery_timeout_seconds,
        ..
    } = &note
    else {
        panic!("entry 133's note is not a note: {note:?}");
    };
    assert_eq!(
        (*deliver, *delivery_timeout_seconds),
        (Deliver::TurnEnd, Some(2))
    );
    assert_eq!(serde_json::to_value(&note).unwrap(), block["note"]);
    // The largest value the field can carry is a deadline the surface accepts.
    let largest: Edit =
        serde_json::from_value(block["accepted_largest"].clone()).expect("the largest reads");
    assert!(
        matches!(
            &largest,
            Edit::Note {
                delivery_timeout_seconds: Some(u64::MAX),
                ..
            }
        ),
        "{largest:?}"
    );
    // Each envelope-time refusal is a command the wire reads, so it is the
    // reconciler's rule that refuses it, naming the field.
    for refused in block["refused_at_the_envelope"].as_array().unwrap() {
        let command: Edit =
            serde_json::from_value(refused["command"].clone()).expect("the command reads");
        assert!(matches!(command, Edit::Note { .. }), "{command:?}");
    }

    let withdraw: Edit =
        serde_json::from_value(block["withdraw_note"].clone()).expect("the withdrawal reads");
    assert_eq!(op_of(&withdraw), "withdraw-note");
    assert_eq!(
        serde_json::to_value(&withdraw).unwrap(),
        block["withdraw_note"]
    );
    let mut stray = block["withdraw_note"].clone();
    stray["text"] = json!("a field it does not declare");
    assert!(
        serde_json::from_value::<Edit>(stray)
            .unwrap_err()
            .to_string()
            .contains("unknown field `text`"),
        "a withdrawal carrying a field it does not declare was read"
    );

    let reached: Reached = serde_json::from_value(block["delivered"].clone()).expect("it reads");
    assert_eq!(
        reached,
        Reached::Worker {
            turn: Some(NoteTurn::Interrupted)
        }
    );
    let before: Reached =
        serde_json::from_value(block["delivered_before"].clone()).expect("a record before reads");
    assert_eq!(before, Reached::Worker { turn: None });
    assert!(serde_json::to_value(&before).unwrap().get("turn").is_none());
    let carried: Reached =
        serde_json::from_value(block["carried_expired"].clone()).expect("a carried note reads");
    assert!(
        matches!(&carried, Reached::Carried { reason: Some(reason) } if reason.contains("delivery_timeout_seconds")),
        "{carried:?}"
    );

    let result: CommandResult = serde_json::from_value(block["result"].clone()).expect("reads");
    assert_eq!(
        (result.outcome, result.turn),
        (CommandVerdict::Applied, Some(NoteTurn::Interrupted))
    );
    assert_eq!(serde_json::to_value(&result).unwrap(), block["result"]);
    let earlier: CommandResult =
        serde_json::from_value(block["result_before"].clone()).expect("an earlier result reads");
    assert_eq!(earlier.turn, None);
    assert_eq!(
        serde_json::to_value(&earlier).unwrap(),
        block["result_before"]
    );

    // The planner-channel document states both: the outcome's `turn`, and the op.
    let bundle = onepipeline::channel::layout::bundle_json();
    for word in ["\"withdraw-note\"", "\"NoteTurn\"", "\"turn-end\""] {
        assert!(
            bundle.contains(word),
            "the planner-channel document does not state {word}"
        );
    }
    // And the run reading states the `delivering` reading's `deadline`.
    let reading: Value = serde_json::from_str(
        &std::fs::read_to_string(repo_root().join("schemas/run-reading.schema.json")).unwrap(),
    )
    .unwrap();
    let delivering = reading["$defs"]["Delivery"]["oneOf"]
        .as_array()
        .unwrap()
        .iter()
        .find(|variant| variant["properties"]["state"]["const"] == "delivering")
        .expect("the reading states a delivering delivery");
    for field in block["delivering"].as_object().unwrap().keys() {
        assert!(
            field == "envelope" || delivering["properties"].get(field).is_some(),
            "the run reading's `delivering` does not state `{field}`"
        );
    }
}

/// The contract's `launched_by` examples are the public type's document, and the version it
/// states for a summary carrying one is the version of the golden this build reads.
#[test]
fn what_started_a_run_is_the_contract_document() {
    let block: Value =
        serde_json::from_str(&fenced_block_naming("json", "\"from_a_hook\"")).unwrap();
    for (example, node_id) in [("from_a_node", Some("spikes")), ("from_a_hook", None)] {
        let read: LaunchedBy =
            serde_json::from_value(block["launched_by"][example].clone()).unwrap();
        assert_eq!(read.node_id.as_deref(), node_id, "{example}");
        assert_eq!(
            serde_json::to_value(&read).unwrap(),
            block["launched_by"][example]
        );
    }
    let golden: RunSummary =
        serde_json::from_str(include_str!("golden/run-summary-v13.json")).unwrap();
    assert_eq!(block["summary_schema_version"], golden.schema_version);
    assert_eq!(
        serde_json::to_value(&golden.launched_by).unwrap(),
        block["launched_by"]["from_a_node"]
    );
}

/// The overlay example is the public SDK's document, including absent versus null grouping.
#[test]
fn the_label_overlay_is_the_contract_document() {
    use onepipeline::verbs::{LabelGroup, LabelKey, LabelOverlay, LabelValue, RunGroup};
    assert_eq!(SUMMARY_SCHEMA_VERSION, 11);
    assert!(CONTRACT.contains("11 (one after 10)"));
    let example: Value = serde_json::from_str(&fenced_block_naming("json", "\"set_by\"")).unwrap();
    let overlay: LabelOverlay = serde_json::from_value(example.clone()).unwrap();
    assert_eq!(serde_json::to_value(&overlay).unwrap(), example);
    assert_eq!(
        overlay.labels[&LabelKey::try_from("kind".to_owned()).unwrap()].as_str(),
        "spikes"
    );
    assert_eq!(
        overlay.group,
        LabelGroup::Set(RunGroup::try_from("authoring:example".to_owned()).unwrap())
    );
    let mut absent = example.clone();
    absent.as_object_mut().unwrap().remove("group");
    let kept: LabelOverlay = serde_json::from_value(absent.clone()).unwrap();
    assert_eq!(kept.group, LabelGroup::Keep);
    assert_eq!(serde_json::to_value(kept).unwrap(), absent);
    let mut cleared = example.clone();
    cleared["group"] = Value::Null;
    let clear: LabelOverlay = serde_json::from_value(cleared.clone()).unwrap();
    assert_eq!(clear.group, LabelGroup::Clear);
    assert_eq!(serde_json::to_value(clear).unwrap(), cleared);
    assert!(LabelKey::try_from("Kind".to_owned()).is_err());
    assert!(LabelValue::try_from("two\nlines".to_owned()).is_err());
    // Entry 170: a value is as long as the longest run id, the bound the amendment names.
    assert!(CONTRACT.contains("one line of 1 to **255** Unicode characters"));
    assert!(LabelValue::try_from("é".repeat(255)).is_ok());
    let refused = LabelValue::try_from("é".repeat(256)).unwrap_err();
    assert!(CONTRACT.contains(&format!("`{refused}`")), "{refused}");
    assert!(CONTRACT.contains("`labels.json` is at `schema_version` **2**"));
    assert!(CONTRACT.contains("summary schema version 11 while every label value"));
    assert!(CONTRACT.contains("and at **12** where one is longer"));
    assert!(CONTRACT.contains("declares `\"schema_version\": 2`"));
    assert!(CONTRACT.contains("`unsupported launch schema_version N: this build reads 2 and 1`"));
    let mut v2 = example.clone();
    v2["schema_version"] = json!(2);
    v2["labels"] = json!({"parent": "r".repeat(255)});
    let v2: LabelOverlay = serde_json::from_value(v2.clone()).unwrap();
    assert_eq!(v2.schema_version, 2);
    assert!(RunGroup::try_from("unqualified".to_owned()).is_err());
    let mut bad_time = example.clone();
    bad_time["set_at"] = json!("not-a-time");
    assert!(serde_json::from_value::<LabelOverlay>(bad_time).is_err());
    let mut typo = example;
    typo["lables"] = json!({});
    assert!(serde_json::from_value::<LabelOverlay>(typo).is_err());
}

/// Entry 136 names every word of `CommandVerdict`, the `queued` word among them, and
/// the published layout document and the run reading carry what that entry's ruling
/// adds: `queued` in the channel's outcome vocabulary, and a `queued` delivery beside
/// `RunReading`'s `inbox`.
#[test]
fn the_command_verdict_words_are_what_entry_136_names() {
    use onepipeline::channel::CommandVerdict;
    let block = divergence_block("136.");
    let stated: Vec<String> =
        serde_json::from_value(block["command_verdict"].clone()).expect("a list of words");
    let every = [
        CommandVerdict::Applied,
        CommandVerdict::Validated,
        CommandVerdict::Delivered,
        CommandVerdict::Refused,
        CommandVerdict::Queued,
    ];
    // Exhaustive, so a word the type gains fails to compile here until the entry
    // and this list name it.
    for verdict in every {
        match verdict {
            CommandVerdict::Applied
            | CommandVerdict::Validated
            | CommandVerdict::Delivered
            | CommandVerdict::Refused
            | CommandVerdict::Queued => {}
        }
    }
    let words: Vec<String> = every
        .iter()
        .map(|verdict| {
            serde_json::to_value(verdict)
                .expect("a verdict serialises")
                .as_str()
                .expect("a verdict is a word")
                .to_owned()
        })
        .collect();
    assert_eq!(
        words, stated,
        "entry 136 does not name CommandVerdict's words"
    );
    for word in &stated {
        let read: CommandVerdict =
            serde_json::from_value(json!(word)).expect("each stated word reads back");
        assert_eq!(json!(read), json!(word));
    }

    let bundle: Value =
        serde_json::from_str(&onepipeline::channel::layout::bundle_json()).expect("JSON");
    let outcome = bundle["schemas"]
        .as_array()
        .expect("the bundle's schemas")
        .iter()
        .find(|schema| schema["id"] == "agent.command-outcome@1")
        .expect("the bundle carries the command outcome");
    assert_eq!(
        outcome["schema"]["$defs"]["CommandVerdict"]["oneOf"]
            .as_array()
            .map(Vec::len),
        Some(stated.len()),
        "the layout document's CommandVerdict is not one schema per word"
    );
    let document = outcome["schema"]["$defs"]["CommandVerdict"].to_string();
    for word in &stated {
        assert!(
            document.contains(&format!("\"{word}\"")),
            "the planner-channel document's CommandVerdict does not state `{word}`"
        );
    }

    let reading: Value = serde_json::from_str(
        &std::fs::read_to_string(repo_root().join("schemas/run-reading.schema.json")).unwrap(),
    )
    .unwrap();
    assert!(
        reading["properties"]["inbox"].is_object(),
        "the run reading does not state `inbox`"
    );
    assert!(
        reading["$defs"]["Delivery"]["oneOf"]
            .as_array()
            .is_some_and(|variants| variants
                .iter()
                .any(|variant| variant["properties"]["state"]["const"] == "queued")),
        "the run reading does not state a `queued` delivery"
    );
}

#[test]
fn retained_run_views_publish_the_contracts_refresh_outcomes() {
    use onepipeline::views::{Refreshed, RunView};
    let _: fn(&mut RunView) -> onepipeline::Result<Refreshed> = RunView::refresh;
    let outcomes = [
        Refreshed::Unchanged,
        Refreshed::Appended { first: 7 },
        Refreshed::Reread,
    ];
    let offsets: Vec<_> = outcomes
        .into_iter()
        .map(|outcome| match outcome {
            Refreshed::Unchanged => None,
            Refreshed::Appended { first } => Some(first),
            Refreshed::Reread => None,
        })
        .collect();
    assert_eq!(offsets, [None, Some(7), None]);
    assert_contract_names(
        "retained view refresh",
        &[
            "`views::RunView::refresh(&mut self) -> crate::Result<views::Refreshed>`",
            "`views::Refreshed { Unchanged, Appended { first: usize }, Reread }`",
        ],
    );
}

/// The transcript resolver is the surface the contract states — its signature,
/// its answers and their spelling, its bound — and the `watch` machine record's
/// `transcript` object in both its forms is what those types render.
#[test]
fn the_transcript_resolver_and_the_watch_record_it_feeds_are_what_the_contract_states() {
    use onepipeline::views::transcript::{
        self, Resolved, Text, TranscriptRef, Unresolved, Why, DESCRIPTION_MAX_CHARS,
    };
    let _: fn(&TranscriptRef) -> std::result::Result<Resolved, Unresolved> = transcript::resolve;
    type OfPayload<T> =
        fn(&str, &serde_json::Map<String, Value>) -> Option<std::result::Result<T, Unresolved>>;
    let _: OfPayload<TranscriptRef> = TranscriptRef::of;
    let _: OfPayload<Resolved> = transcript::of_record;
    assert_eq!(DESCRIPTION_MAX_CHARS, 120);
    assert_contract_names(
        "transcript resolver's",
        &[
            "`views::transcript::resolve(&TranscriptRef) -> Result<Resolved, Unresolved>`",
            "`TranscriptRef::of(kind, payload)`",
            "`views::transcript::of_record(kind, payload)`",
            "`TranscriptRef::Instruction`",
            "`TranscriptRef::Message`",
            "`TranscriptRef::Decision`",
            "`parse_supervisor`",
            "`TranscriptRef::Activity`",
            "`TranscriptRef::Copy { text, cut }`",
            "`Text::Tool { kind, name, input, output }`",
            "`Text::FileChanges { summary, patch }`",
            "`oneharness_core::domain::file_changes::FilesChanged`",
            "`DESCRIPTION_MAX_CHARS` (120)",
            "`io::history::find_session_path`",
            "`transcript unavailable: <path>: <why>`",
            "`onepipeline scratch discard`",
            "`started_at` and `completed_at`",
        ],
    );
    for why in [Why::MissingFile, Why::MissingEntry, Why::Unreadable] {
        assert_contract_names("transcript resolver's", &[&format!("`{}`", why.as_str())]);
        assert_eq!(
            serde_json::to_value(why).expect("a reason serializes"),
            json!(why.as_str())
        );
    }
    let copy = TranscriptRef::Copy {
        text: Text::Instruction("## What".into()),
        cut: true,
    };
    assert!(!copy.is_reference());

    let blocks = fenced_blocks("json watch-transcript");
    let [block] = &blocks[..] else {
        panic!(
            "expected exactly one ```json watch-transcript block, found {}",
            blocks.len()
        );
    };
    let records: Vec<Value> =
        serde_json::from_str(block).expect("the watch-transcript example parses");
    let (mut resolved, mut unavailable) = (0, 0);
    for record in &records {
        assert_eq!(record["watch"], "event", "{record}");
        let object = record["transcript"]
            .as_object()
            .unwrap_or_else(|| panic!("the example carries no transcript object: {record}"));
        if let Some(line) = object.get("unavailable") {
            unavailable += 1;
            let why: Why = serde_json::from_value(object["why"].clone())
                .unwrap_or_else(|error| panic!("{error}: {record}"));
            let rendered = Unresolved {
                path: object["path"].as_str().expect("a path").into(),
                why,
            }
            .to_string();
            assert_eq!(line, &json!(rendered), "{record}");
            assert_eq!(object.len(), 3, "{record}");
        } else {
            resolved += 1;
            let description = object["description"].as_str().expect("a description");
            assert!(
                !description.contains('\n') && description.chars().count() <= DESCRIPTION_MAX_CHARS,
                "{record}"
            );
            let texts: Vec<&str> = ["instruction", "message", "reasoning"]
                .into_iter()
                .filter(|key| object.contains_key(*key))
                .collect();
            let tool = object.contains_key("input") && object.contains_key("output");
            assert!(
                texts.len() + usize::from(tool) == 1 && object.len() == 2 + usize::from(tool),
                "the example's text is not under exactly one field naming what it is: {record}"
            );
        }
    }
    assert!(
        resolved >= 1 && unavailable >= 1,
        "the example shows {resolved} resolved and {unavailable} unavailable forms, not both"
    );

    let blocks = fenced_blocks("json watch-file-change");
    let [block] = &blocks[..] else {
        panic!("expected exactly one ```json watch-file-change block: {blocks:?}");
    };
    let record: Value = serde_json::from_str(block).expect("the file-change example parses");
    let change = &record["transcript"];
    let text = Text::FileChanges {
        summary: serde_json::from_value(change["summary"].clone()).expect("a summary"),
        patch: change["patch"].as_str().map(str::to_owned),
    };
    let Text::FileChanges { summary, patch } = &text else {
        unreachable!("built above");
    };
    assert_eq!(
        *change,
        json!({"description": "+1 -1 src/a.rs", "summary": summary, "patch": patch})
    );
}

/// The four priority definitions and the authoring guidance are stated once, in the
/// engine, and the contract, the README and every shipped human node carry them.
#[test]
fn human_item_priorities_and_guidance_read_as_the_engine_states_them() {
    use onepipeline::human_items::{
        priority_label, Priority, AUTHORING_GUIDANCE, PRIORITY_DEFINITIONS,
    };
    let readme = include_str!("../README.md");
    let labels: Vec<&str> = PRIORITY_DEFINITIONS
        .iter()
        .map(|(label, _)| *label)
        .collect();
    assert_eq!(
        labels,
        [
            Priority::Urgent,
            Priority::High,
            Priority::Medium,
            Priority::Low
        ]
        .map(priority_label)
    );
    for (label, meaning) in PRIORITY_DEFINITIONS {
        let sentence = if label == "Low" {
            format!("Low means {meaning}.")
        } else if label == "Medium" {
            format!("Medium means {meaning};")
        } else {
            format!("{label} means {meaning}.")
        };
        let flat = |text: &str| text.split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(
            flat(CONTRACT).contains(&sentence),
            "the contract lacks {sentence:?}"
        );
        assert!(
            flat(readme).contains(&sentence),
            "the README lacks {sentence:?}"
        );
    }
    let flat = |text: &str| text.split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(flat(CONTRACT).contains(AUTHORING_GUIDANCE));
    assert!(flat(readme).contains(AUTHORING_GUIDANCE));
    // The question rule is stated in each document's Human items section, not merely
    // somewhere in it.
    for (name, document) in [("contract", CONTRACT), ("README", readme)] {
        assert!(
            human_items_section(document)
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
                .contains(onepipeline::human_items::QUESTION_GUIDANCE),
            "the {name}'s Human items section lacks QUESTION_GUIDANCE"
        );
    }
    // The shipped example plan states every human node's item, priority included.
    let tasks = repo_root().join("examples/plan-store/tasks/tracked-release");
    for entry in std::fs::read_dir(tasks).unwrap() {
        let text = std::fs::read_to_string(entry.unwrap().path()).unwrap();
        if text.contains("\"onepipeline.kind\": \"human\"") {
            assert!(text.contains("\"onepipeline.human_item\""), "{text}");
            assert!(text.contains("\"priority\":"), "{text}");
        }
    }
}

/// Choices, a resolution's choice and an event's batch are declared once: the decoder and
/// the published schema agree on every shape, and refuse each way of getting one wrong.
#[test]
fn human_item_choices_and_batches_reconcile_with_the_published_schema() {
    use onepipeline::human_items::*;
    let schema = schemas();
    let sample: Value = serde_json::from_str(include_str!("fixtures/human-items.json")).unwrap();
    let mut answered = sample["items"][1]["item"].clone();
    assert_eq!(answered["choices"][0]["id"], "gradual");
    answered["state"] = json!("answered");
    answered["resolution"] = json!({"actor": "manager", "on_behalf_of": "operator",
        "text": "Start on Monday.", "choice": "gradual", "reason": null});
    let check = |name: &str, value: &Value, valid: bool, decoded: bool| {
        assert_eq!(
            jsonschema::validator_for(&schema[name])
                .unwrap()
                .is_valid(value),
            valid,
            "{name} schema on {value}"
        );
        let parsed = match name {
            "HumanItem" => serde_json::from_value::<HumanItem>(value.clone())
                .map(|v| serde_json::to_value(v).unwrap()),
            "HumanItemEventPayload" => {
                serde_json::from_value::<HumanItemEventPayload>(value.clone())
                    .map(|v| serde_json::to_value(v).unwrap())
            }
            _ => unreachable!(),
        };
        assert_eq!(parsed.is_ok(), decoded, "{name} decoder on {value}");
        if decoded {
            assert_eq!(&parsed.unwrap(), value);
        }
    };
    check("HumanItem", &answered, true, true);
    let mut choice_only = answered.clone();
    choice_only["resolution"]["text"] = Value::Null;
    check("HumanItem", &choice_only, true, true);
    // A second copy of a choice id is outside what a JSON schema can say, so only the
    // decoder holds it.
    let mut repeated = answered.clone();
    repeated["choices"][1]["id"] = json!("gradual");
    check("HumanItem", &repeated, true, false);
    let bad: Vec<(&str, Value)> = vec![
        ("/choices/0/id", json!("Upper")),
        ("/choices/0/id", json!("-lead")),
        ("/choices/0/id", json!("a".repeat(65))),
        ("/choices/0/title", json!("two\nlines")),
        ("/choices/0/title", json!(" ")),
        ("/choices/0/title", json!("t".repeat(81))),
        ("/choices/0/description", json!("  ")),
        ("/choices", json!(vec![answered["choices"][0].clone(); 7])),
    ];
    for (pointer, wrong) in bad {
        let mut value = answered.clone();
        *value.pointer_mut(pointer).unwrap() = wrong;
        check("HumanItem", &value, false, false);
    }
    // A task offers no choices.
    let mut task = sample["items"][0]["item"].clone();
    task["choices"] = answered["choices"].clone();
    check("HumanItem", &task, false, false);
    // An answer holds a choice or text, and only an answered question holds a choice.
    let mut neither = answered.clone();
    neither["resolution"]["text"] = Value::Null;
    neither["resolution"]
        .as_object_mut()
        .unwrap()
        .remove("choice");
    check("HumanItem", &neither, false, false);
    let mut unknown = answered.clone();
    unknown["resolution"]["choice"] = json!("nope");
    check("HumanItem", &unknown, true, false);
    let mut dismissed = answered.clone();
    dismissed["state"] = json!("dismissed");
    dismissed["resolution"]["text"] = Value::Null;
    dismissed["resolution"]["reason"] = json!("Moot");
    check("HumanItem", &dismissed, false, false);

    let event = json!({
        "schema_version": 1,
        "item_id": answered["id"],
        "owner": answered["owner"],
        "action": "human-item-answered",
        "item": answered,
        "resolution": answered["resolution"],
        "batch": {"id": "hb-1", "size": 4},
    });
    check("HumanItemEventPayload", &event, true, true);
    let mut single = event.clone();
    single.as_object_mut().unwrap().remove("batch");
    check("HumanItemEventPayload", &single, true, true);
    let mut empty = event.clone();
    empty["batch"]["size"] = json!(0);
    check("HumanItemEventPayload", &empty, false, false);
    let mut raised = event.clone();
    raised["action"] = json!("human-item-raised");
    raised["item"]["state"] = json!("open");
    raised["item"]["resolution"] = Value::Null;
    raised["resolution"] = Value::Null;
    check("HumanItemEventPayload", &raised, false, false);

    let receipt: Value = json!({
        "batch": "hb-1",
        "answered": [{"item": {
            "item": answered,
            "blocked": {"total": 0, "plans": []},
            "reopen": {"available": false, "reason": "an answered question cannot be reopened"},
        }, "event_id": "human-items:7"}],
        "refused": [{"id": "gone", "refusal": {"kind": "conflict", "reason": "no such human item gone"}}],
    });
    let parsed: HumanItemBatchReceipt = serde_json::from_value(receipt.clone()).unwrap();
    assert_eq!(serde_json::to_value(&parsed).unwrap(), receipt);
    jsonschema::validator_for(&schema["HumanItemBatchReceipt"])
        .unwrap()
        .validate(&receipt)
        .unwrap();
    let nothing = HumanItemBatchReceipt {
        batch: None,
        answered: vec![],
        refused: vec![],
    };
    assert_eq!(
        serde_json::to_value(&nothing).unwrap(),
        json!({"answered": [], "refused": []}),
        "a batch that accepted nothing has no id"
    );
}

/// Records written by the engine before choices and batches existed are read and written
/// back byte for byte: a journal's every line and a sample bundle, both produced by that
/// earlier build and checked against the schema this build publishes.
#[test]
fn records_written_before_choices_and_batches_round_trip_byte_identically() {
    use onepipeline::human_items::{HumanItemEventPayload, HumanItemSample};
    let schema = onepipeline::human_items::schemas();
    let events = jsonschema::validator_for(&schema["HumanItemEventPayload"]).unwrap();
    let journal = include_str!("fixtures/human-items-pre-choices.ndjson");
    let mut actions = std::collections::BTreeSet::new();
    for line in journal.lines() {
        // `preserve_order` keeps this envelope's keys as the engine wrote them.
        let mut envelope: Value = serde_json::from_str(line).unwrap();
        events.validate(&envelope["payload"]).unwrap();
        let payload: HumanItemEventPayload =
            serde_json::from_value(envelope["payload"].clone()).unwrap();
        actions.insert(envelope["kind"].as_str().unwrap().to_owned());
        envelope["payload"] = serde_json::to_value(&payload).unwrap();
        assert_eq!(serde_json::to_string(&envelope).unwrap(), line);
        let written = serde_json::to_string(&payload).unwrap();
        assert!(line.contains(&written), "{written} is not in {line}");
    }
    assert_eq!(
        actions.into_iter().collect::<Vec<_>>(),
        [
            "human-item-answered",
            "human-item-completed",
            "human-item-dismissed",
            "human-item-noted",
            "human-item-raised",
            "human-item-reopened"
        ],
        "the fixture covers every kind a person writes"
    );
    let bundle = include_str!("fixtures/human-items-pre-choices-sample.json");
    let value: Value = serde_json::from_str(bundle).unwrap();
    jsonschema::validator_for(&schema["HumanItemSample"])
        .unwrap()
        .validate(&value)
        .unwrap();
    let sample: HumanItemSample = serde_json::from_str(bundle).unwrap();
    assert_eq!(serde_json::to_string_pretty(&sample).unwrap(), bundle);
    for field in ["choices", "\"choice\"", "\"batch\""] {
        assert!(
            !journal.contains(field) && !bundle.contains(field),
            "the fixture predates {field}"
        );
    }
}

/// The plan-owned approval amendment is the public types' own: the metadata it shows
/// decodes and satisfies the schema, the item and its replacement decode,
/// round-trip and satisfy the schema, the replacement keeps what the amendment says it
/// keeps, every combination it refuses is refused by the decoder and the schema alike, a
/// record written before the binding reads and writes unchanged, and the adapter's
/// standard input and output are the fields **Approval** states.
#[test]
fn the_documented_plan_approval_contract_is_the_public_types_and_schema() {
    use onepipeline::human_items::*;
    let schema = schemas();
    let valid = |name: &str, value: &Value| {
        jsonschema::validator_for(&schema[name])
            .unwrap()
            .is_valid(value)
    };
    let block: Value = serde_json::from_str(&fenced_blocks("human-items-plan-approval-json")[0])
        .expect("the block");

    // Each metadata is what a plan node carries: it decodes, writes back as written and
    // satisfies the schema. What the loader refuses of one, naming its node, is
    // `tests/e2e/human_item_approval.rs`'s to drive through `plan check` and `start`.
    for shown in ["question", "task"] {
        let metadata = &block[shown];
        let parsed: HumanItemMetadata = serde_json::from_value(metadata.clone())
            .unwrap_or_else(|error| panic!("{shown}: {error}"));
        assert_eq!(&serde_json::to_value(&parsed).unwrap(), metadata, "{shown}");
        assert!(valid("HumanItemMetadata", metadata), "{shown}");
    }
    let question = &block["question"]["approval"];
    assert_eq!(
        block["question"]["choices"][0]["id"], question["choice"],
        "the bound choice is one the question offers"
    );
    assert!(block["task"]["approval"].get("choice").is_none());
    for blank in ["adapter", "board_copy", "key"] {
        let mut metadata = block["question"].clone();
        metadata["approval"][blank] = json!(" ");
        assert!(!valid("HumanItemMetadata", &metadata), "a blank {blank}");
    }
    // A command is never a plan's to name: the shape admits no other field.
    let mut commanded = block["question"].clone();
    commanded["approval"]["command"] = json!(["sh", "-c", "true"]);
    assert!(serde_json::from_value::<HumanItemMetadata>(commanded.clone()).is_err());
    assert!(!valid("HumanItemMetadata", &commanded));

    // The raised item and its replacement are items, and the replacement keeps what the
    // amendment says it keeps under the key it says it takes.
    for shown in ["item", "replacement"] {
        let item = &block[shown];
        let parsed: HumanItem =
            serde_json::from_value(item.clone()).unwrap_or_else(|error| panic!("{shown}: {error}"));
        assert_eq!(&serde_json::to_value(&parsed).unwrap(), item, "{shown}");
        assert!(valid("HumanItem", item), "{shown}");
    }
    let (item, replacement) = (&block["item"], &block["replacement"]);
    for kept in [
        "kind",
        "title",
        "body",
        "choices",
        "priority",
        "owner",
        "block",
        "approval_action",
    ] {
        assert_eq!(item[kept], replacement[kept], "{kept}");
    }
    assert_eq!(
        replacement["dedup_key"],
        format!(
            "{}:{}",
            item["dedup_key"].as_str().unwrap(),
            replacement["approval"]["key"].as_str().unwrap()
        )
    );
    assert_eq!(item["approval_action"]["choice"], question["choice"]);
    assert_eq!(item["approval_action"]["adapter"], question["adapter"]);
    assert!(human_items_section(CONTRACT).contains(REREAD));

    // Every combination the amendment refuses, the decoder and the schema refuse alike.
    let broken = |edit: &dyn Fn(&mut Value)| {
        let mut value = item.clone();
        edit(&mut value);
        value
    };
    for (what, value) in [
        (
            "a question's approval with no binding",
            broken(&|v| {
                v.as_object_mut().unwrap().remove("approval_action");
            }),
        ),
        (
            "a binding with no approval",
            broken(&|v| v["approval"] = Value::Null),
        ),
        (
            "a question's binding naming no choice",
            broken(&|v| {
                v["approval_action"]
                    .as_object_mut()
                    .unwrap()
                    .remove("choice");
            }),
        ),
        (
            "a binding naming a command",
            broken(&|v| v["approval_action"]["command"] = json!(["true"])),
        ),
        (
            "a task's binding naming a choice",
            broken(&|v| {
                v["kind"] = json!("task");
                v["choices"] = json!([]);
            }),
        ),
    ] {
        assert!(
            serde_json::from_value::<HumanItem>(value.clone()).is_err(),
            "{what}"
        );
        assert!(!valid("HumanItem", &value), "{what}");
    }
    // Refused by the types alone, which know the item's own choices and what blank means.
    for (what, value) in [
        (
            "a choice the item does not offer",
            broken(&|v| v["approval_action"]["choice"] = json!("accept")),
        ),
        (
            "a blank adapter",
            broken(&|v| v["approval_action"]["adapter"] = json!(" ")),
        ),
    ] {
        assert!(
            serde_json::from_value::<HumanItem>(value).is_err(),
            "{what}"
        );
    }
    // A task's binding names its adapter alone.
    let mut signed = item.clone();
    signed["kind"] = json!("task");
    signed.as_object_mut().unwrap().remove("choices");
    signed["approval_action"] = json!({"adapter": "authority"});
    let parsed: HumanItem = serde_json::from_value(signed.clone()).expect("a task's binding");
    assert_eq!(serde_json::to_value(&parsed).unwrap(), signed);
    assert!(valid("HumanItem", &signed));

    // A record written before the binding existed — a phase's task holding its reference
    // alone — reads as it did and is written back without the field.
    let mut before = signed.clone();
    before.as_object_mut().unwrap().remove("approval_action");
    before["dedup_key"] = json!("phase:reviewed:doc");
    before["block"] = json!({"scope": "nothing"});
    let parsed: HumanItem = serde_json::from_value(before.clone()).expect("an older record");
    assert_eq!(parsed.approval_action, None);
    assert_eq!(serde_json::to_value(&parsed).unwrap(), before);
    assert!(valid("HumanItem", &before));
    let plain: HumanItemMetadata = serde_json::from_value(
        json!({"kind": "task", "priority": "low", "title": "T", "body": "B"}),
    )
    .expect("metadata with no approval");
    assert_eq!(plain.approval, None);
    assert!(serde_json::to_value(&plain)
        .unwrap()
        .get("approval")
        .is_none());

    // The adapter's protocol is the four fields in and the two out, and nothing more.
    let keys =
        |value: &Value| -> Vec<String> { value.as_object().unwrap().keys().cloned().collect() };
    assert_eq!(
        keys(&block["adapter_input"]),
        ["board_copy", "key", "actor", "on_behalf_of"]
    );
    assert_eq!(keys(&block["adapter_output"]), ["board_copy", "key"]);
    assert_eq!(block["adapter_input"]["key"], item["approval"]["key"]);
    assert_eq!(block["adapter_output"], item["approval"]);
}

/// A document's `## Human items` section.
fn human_items_section(document: &str) -> &str {
    let start = document.find("## Human items").expect("the section");
    let end = document[start + 2..]
        .find("\n## ")
        .map_or(document.len(), |at| start + 2 + at);
    &document[start..end]
}

/// The expiry amendment is the public types' own: its example block's every condition is
/// one a raise reads and the schema accepts, the variants it shows are the schema's, its
/// expired view and check statuses decode and round-trip, each malformed condition is
/// refused by the decoder and the schema alike, and the words and bounds it states are the
/// ones the types and schema carry.
#[test]
fn the_documented_expiry_contract_is_the_public_types_and_schema() {
    use onepipeline::human_items::*;
    let schema = schemas();
    let valid = |name: &str, value: &Value| {
        jsonschema::validator_for(&schema[name])
            .unwrap()
            .is_valid(value)
    };
    let block: Value =
        serde_json::from_str(&fenced_blocks("human-items-expiry-json")[0]).expect("the block");
    let base = json!({
        "schema_version": 1, "dedup_key": "disk", "kind": "question", "title": "Free space?",
        "body": "The disk is full.", "priority": "high",
        "owner": {"session": "s", "run": null, "plan": null},
        "block": {"scope": "nothing"}, "approval": null
    });
    let with = |conditions: Value| {
        let mut input = base.clone();
        input["expiry"] = conditions;
        input
    };
    let conditions = block["conditions"].as_array().unwrap();
    for condition in conditions {
        let input = with(json!([condition]));
        let parsed: HumanItemInput =
            serde_json::from_value(input.clone()).unwrap_or_else(|e| panic!("{condition}: {e}"));
        assert_eq!(serde_json::to_value(&parsed).unwrap(), input);
        assert!(valid("HumanItemInput", &input), "{condition}");
        let metadata = json!({"kind": "task", "priority": "low", "title": "T", "body": "B",
            "expiry": [condition]});
        let parsed: HumanItemMetadata = serde_json::from_value(metadata.clone()).unwrap();
        assert_eq!(serde_json::to_value(&parsed).unwrap(), metadata);
        assert!(valid("HumanItemMetadata", &metadata));
    }
    // The variants the block shows are exactly the schema's.
    let shown: BTreeSet<&str> = conditions
        .iter()
        .map(|c| c["when"].as_str().unwrap())
        .collect();
    let variants = schema["HumanItemInput"]["$defs"]["HumanItemExpiryCondition"]["oneOf"]
        .as_array()
        .unwrap();
    let declared: BTreeSet<&str> = variants
        .iter()
        .map(|v| v["properties"]["when"]["const"].as_str().unwrap())
        .collect();
    assert_eq!(shown, declared);
    // A check's absolute `cwd` reads the same to the types and the schema on every host the
    // engine ships for: a Windows engine reads a POSIX root, and a POSIX one a drive root.
    for (cwd, absolute) in [
        ("/srv/build", true),
        (r"C:\build", true),
        ("C:/build", true),
        (r"\\host\share", true),
        ("srv/build", false),
        ("C:build", false),
        ("", false),
    ] {
        let input = with(json!([{"when": "check", "command": ["true"], "cwd": cwd}]));
        assert_eq!(
            serde_json::from_value::<HumanItemInput>(input.clone()).is_ok(),
            absolute,
            "the types read {cwd:?}"
        );
        assert_eq!(
            valid("HumanItemInput", &input),
            absolute,
            "the schema reads {cwd:?}"
        );
    }
    // Every bound and word the amendment states is the schema's and the types'.
    let section = human_items_section(CONTRACT);
    let check = &variants[3]["properties"];
    assert_eq!(
        (
            &check["timeout_seconds"]["minimum"],
            &check["timeout_seconds"]["maximum"]
        ),
        (&json!(1), &json!(60))
    );
    assert_eq!(
        (
            &check["interval_seconds"]["minimum"],
            &check["interval_seconds"]["maximum"]
        ),
        (&json!(10), &json!(86400))
    );
    for stated in [
        "<1..=60>",
        "<10..=86400>",
        "defaulting to the raising process's working directory",
        "`ONEPIPELINE_HUMAN_ITEM_ID`",
        "1 to 8 conditions",
        "64 KiB",
    ] {
        assert!(section.contains(stated), "the amendment states {stated}");
    }
    for kind in EVENT_KINDS {
        assert!(section.contains(kind), "{kind}");
    }
    assert_eq!(EVENT_KINDS.len(), 8);
    for outcome in [
        HumanItemCheckOutcome::Holds,
        HumanItemCheckOutcome::NotYet,
        HumanItemCheckOutcome::Failed,
    ] {
        let word = serde_json::to_value(outcome).unwrap();
        assert!(section.contains(&format!("`{}`", word.as_str().unwrap())));
    }
    assert_eq!(
        serde_json::to_value(HumanItemState::Expired).unwrap(),
        json!("expired")
    );

    // The expired view: decoded, round-tripped and valid, and never blocking.
    let view = &block["view"];
    let parsed: HumanItemView = serde_json::from_value(view.clone()).unwrap();
    assert_eq!(serde_json::to_value(&parsed).unwrap(), *view);
    assert!(valid("HumanItemView", view));
    assert!(!parsed.item.is_blocking());
    let mut open = view.clone();
    open["item"]["state"] = json!("open");
    open["item"]["resolution"] = Value::Null;
    open["checks"] = json!([block["failed"]]);
    open["reopen"] =
        json!({"available": false, "reason": "the item is open, so there is nothing to reopen"});
    let parsed: HumanItemView = serde_json::from_value(open.clone()).unwrap();
    assert_eq!(serde_json::to_value(&parsed).unwrap(), open);
    assert!(valid("HumanItemView", &open));
    let sweep: HumanItemExpirySweep = serde_json::from_value(block["sweep"].clone()).unwrap();
    assert_eq!(serde_json::to_value(&sweep).unwrap(), block["sweep"]);

    // An expired item's resolution is the engine's, naming a condition it stores.
    let item = &view["item"];
    for (pointer, wrong) in [
        ("/resolution/actor", json!("user:someone")),
        ("/resolution/text", json!("Freed it")),
        ("/resolution/reason", Value::Null),
        ("/resolution/on_behalf_of", json!("user:someone")),
    ] {
        let mut value = item.clone();
        *value.pointer_mut(pointer).unwrap() = wrong;
        assert!(
            serde_json::from_value::<HumanItem>(value.clone()).is_err(),
            "{pointer}"
        );
        assert!(!valid("HumanItem", &value), "{pointer}");
    }
    let mut unstored = item.clone();
    unstored["resolution"]["condition"] = json!({"when": "time", "at": "2030-01-01T00:00:00Z"});
    assert!(serde_json::from_value::<HumanItem>(unstored).is_err());
    let mut uncited = item.clone();
    uncited["resolution"]
        .as_object_mut()
        .unwrap()
        .remove("condition");
    assert!(serde_json::from_value::<HumanItem>(uncited.clone()).is_err());
    assert!(!valid("HumanItem", &uncited));
    let mut cited = block["view"]["item"].clone();
    cited["state"] = json!("dismissed");
    assert!(
        serde_json::from_value::<HumanItem>(cited.clone()).is_err(),
        "only an expired item names a condition"
    );
    assert!(!valid("HumanItem", &cited));
    // A stored item holds every time resolved and every check's cwd.
    for unresolved in [
        json!({"when": "time", "after_seconds": 60}),
        json!({"when": "check", "command": ["true"]}),
    ] {
        let mut value = open["item"].clone();
        value["expiry"] = json!([unresolved]);
        assert!(serde_json::from_value::<HumanItem>(value.clone()).is_err());
        assert!(!valid("HumanItem", &value), "{unresolved}");
    }
    // A status naming no check, or a detail on an outcome that is not a failure.
    for checks in [
        json!([{"condition": 0, "last_run_at": "2026-11-20T09:05:00.000Z", "outcome": "holds", "detail": null}]),
        json!([{"condition": 1, "last_run_at": "2026-11-20T09:05:00.000Z", "outcome": "not-yet", "detail": "no"}]),
        json!([{"condition": 1, "last_run_at": "2026-11-20T09:05:00.000Z", "outcome": "failed", "detail": null}]),
    ] {
        let mut value = open.clone();
        value["checks"] = checks;
        assert!(serde_json::from_value::<HumanItemView>(value).is_err());
    }

    // Each malformed condition is refused by the decoder and by the schema.
    let check = |extra: Value| {
        let mut c = json!({"when": "check", "command": ["true"]});
        c.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        c
    };
    for bad in [
        json!({"when": "time", "at": "2026-11-20T12:00:00Z", "after_seconds": 5}),
        json!({"when": "time"}),
        json!({"when": "time", "after_seconds": 0}),
        json!({"when": "time", "at": "tomorrow"}),
        json!({"when": "time", "at": "2026-11-20T12:00:00Z", "reason": " "}),
        json!({"when": "run", "run": "r", "on": "done"}),
        json!({"when": "node", "run": "r"}),
        json!({"when": "disk", "path": "/"}),
        json!({"when": "check", "command": []}),
        json!({"when": "check", "command": [" "]}),
        check(json!({"cwd": "relative/dir"})),
        check(json!({"timeout_seconds": 0})),
        check(json!({"timeout_seconds": 61})),
        check(json!({"interval_seconds": 9})),
        check(json!({"interval_seconds": 86401})),
        check(json!({"shell": true})),
    ] {
        let input = with(json!([bad]));
        assert!(
            serde_json::from_value::<HumanItemInput>(input.clone()).is_err(),
            "decoder took {bad}"
        );
        // The schema's `date-time` format is an annotation, so only the decoder refuses a
        // moment that is not one.
        if bad["at"] != json!("tomorrow") {
            assert!(!valid("HumanItemInput", &input), "schema took {bad}");
        }
    }
    let nine = with(json!(vec![conditions[0].clone(); 9]));
    assert!(serde_json::from_value::<HumanItemInput>(nine.clone()).is_err());
    assert!(!valid("HumanItemInput", &nine));
}

/// The configuration shape the contract documents is the public types' own: every
/// key of `HumanItemsConfig` and of a hook is named where the contract states the
/// `human_items` mapping, and nothing else is.
#[test]
fn the_documented_human_items_configuration_is_the_public_shape() {
    use onepipeline::human_items::config::{HumanItemHook, HumanItemsConfig};
    let flat = CONTRACT.split_whitespace().collect::<Vec<_>>().join(" ");
    let start = flat
        .find("Each holds one `human_items` mapping:")
        .expect("the mapping is stated");
    let stated = &flat[start..start + flat[start..].find("Hooks are validated").expect("its end")];
    let keys = |schema: schemars::Schema| -> Vec<String> {
        schema.as_value()["properties"]
            .as_object()
            .unwrap()
            .keys()
            .cloned()
            .collect()
    };
    let config = keys(schemars::schema_for!(HumanItemsConfig));
    assert_eq!(
        config,
        ["enabled", "task_source", "hooks", "approval_adapters"]
    );
    for key in &config {
        assert!(
            stated.contains(&format!("`{key}:")) || stated.contains(&format!(" {key}:")),
            "{key}: {stated}"
        );
    }
    let hook_start = stated.find("`hooks: [{").expect("the hook shape");
    let hook = &stated[hook_start..hook_start + stated[hook_start..].find("}]`").unwrap()];
    for key in keys(schemars::schema_for!(HumanItemHook)) {
        assert!(hook.contains(&key), "the hook shape lacks {key}: {hook}");
    }
}

#[test]
fn human_items_engine_schema_matches_the_published_copy_and_detects_drift() {
    let exported = onepipeline::human_items::schemas();
    let published: Value =
        serde_json::from_str(include_str!("../schemas/human-items.schema.json")).unwrap();
    assert!(
        exported == published,
        "regenerate with cargo run --example human_items_schema"
    );
    let mut drifted = published.clone();
    drifted["HumanItem"]["properties"]["priority"]["enum"] = json!(["P1"]);
    assert_ne!(exported, drifted, "a copied schema must not hide drift");
    assert!(CONTRACT.contains("src/human_items.rs"));
    assert!(CONTRACT.contains("human-items --sample FILE"));
    assert!(CONTRACT.contains("detail.nodes is grouped by blocked.plans in that order"));
}

/// The published phase context carries a ticket's optional `title` and an
/// optional, ungated `schema_version`: a context declaring one with titles and
/// one written before either existed both validate against the exported schema
/// and round-trip unchanged, a title is accepted whatever number the context
/// declares or with none, and a blank title is refused by both the schema and
/// the reader.
#[test]
fn the_published_phase_context_carries_an_optional_ticket_title() {
    use onepipeline::human_items::phases::PhaseContext;
    let schema = onepipeline::human_items::schemas();
    let validator = jsonschema::validator_for(&schema["PhaseContext"]).unwrap();
    let fixtures: Vec<Value> =
        serde_json::from_str(include_str!("fixtures/human-items-phase-context.json")).unwrap();
    assert_eq!(fixtures.len(), 2);
    assert!(fixtures[0]["tickets"][0]["title"].is_string());
    assert!(fixtures[1]["tickets"][0].get("title").is_none());
    assert_eq!(fixtures[0]["schema_version"], 1);
    assert!(fixtures[1].get("schema_version").is_none());
    for fixture in &fixtures {
        validator.validate(fixture).unwrap();
        let parsed: PhaseContext = serde_json::from_value(fixture.clone()).unwrap();
        let written = serde_json::to_value(&parsed).unwrap();
        // An absent title and an absent version stay absent on the wire, so an
        // older reader is unaffected.
        assert_eq!(written["tickets"], fixture["tickets"], "{written}");
        assert_eq!(written["owner"], fixture["owner"]);
        assert_eq!(
            written.get("schema_version"),
            fixture.get("schema_version"),
            "{written}"
        );
    }
    // A title is accepted with no version and with any declared number, and the
    // number is written back as given.
    for version in [None, Some(2), Some(7)] {
        let mut titled = fixtures[0].clone();
        match version {
            None => titled.as_object_mut().unwrap().remove("schema_version"),
            Some(v) => titled
                .as_object_mut()
                .unwrap()
                .insert("schema_version".into(), json!(v)),
        };
        validator.validate(&titled).unwrap();
        let parsed: PhaseContext = serde_json::from_value(titled.clone()).unwrap();
        assert_eq!(parsed.schema_version, version);
        assert!(parsed.tickets[0].title.is_some());
        let written = serde_json::to_value(&parsed).unwrap();
        assert_eq!(written.get("schema_version"), titled.get("schema_version"));
        assert_eq!(written["tickets"], titled["tickets"]);
    }
    let mut blank = fixtures[0].clone();
    blank["tickets"][0]["title"] = json!(" ");
    assert!(serde_json::from_value::<PhaseContext>(blank.clone()).is_err());
    assert!(
        !validator.is_valid(&blank),
        "the schema accepted a blank title"
    );
    let mut unknown = fixtures[1].clone();
    unknown["tickets"][0]["name"] = json!("not a field");
    assert!(serde_json::from_value::<PhaseContext>(unknown.clone()).is_err());
    assert!(!validator.is_valid(&unknown));
}

/// The README's paragraph on how `list` and `report` read names exactly the
/// flags those two verbs take for it: each flag it names is one both verbs
/// take, and `--full`, `--all` and `--json`, the three it explains, are named.
#[test]
fn the_readmes_human_items_reading_paragraph_names_the_verbs_flags() {
    let raw = std::fs::read_to_string(repo_root().join("README.md")).expect("the README ships");
    let readme = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    let passage = readme
        .split_once("`list` and `report` print each item as one compact entry")
        .expect("the README says how `list` and `report` print an item")
        .1
        .split_once("Priorities read Critical")
        .expect("that paragraph ends where the priorities begin")
        .0;
    let human_items = Cli::command()
        .find_subcommand("human-items")
        .expect("the binary offers `human-items`")
        .clone();
    let named: BTreeSet<&str> = passage
        .split('`')
        .skip(1)
        .step_by(2)
        .filter_map(|span| span.strip_prefix("--"))
        .collect();
    for verb in ["list", "report"] {
        let taken: BTreeSet<String> = human_items
            .find_subcommand(verb)
            .unwrap_or_else(|| panic!("`human-items` offers `{verb}`"))
            .get_arguments()
            .filter_map(|arg| arg.get_long().map(str::to_string))
            .collect();
        for flag in &named {
            assert!(
                taken.contains(*flag),
                "the README names `--{flag}`, which `human-items {verb}` does not take"
            );
        }
    }
    for flag in ["full", "all", "json"] {
        assert!(
            named.contains(flag),
            "the README does not explain `--{flag}`"
        );
    }
}

/// A ticket built in process, which no decoder checked, is held to the same
/// rule: `expand` refuses a blank title before anything is raised, and links a
/// titled ticket by that title.
#[test]
fn expanding_a_phase_built_in_process_refuses_a_blank_ticket_title() {
    use onepipeline::human_items::config::{EffectiveConfig, HumanItemsConfig};
    use onepipeline::human_items::phases::{expand, Expanded, PhaseContext, Ticket};
    let config = EffectiveConfig {
        human_items: serde_json::from_value::<HumanItemsConfig>(json!({
            "enabled": true,
            "hooks": [{
                "phase": "ticket-review", "kind": "task",
                "title": "Review the tickets", "body": "Triage the tickets below.",
                "priority": "low", "block": {"scope": "nothing"},
                "aggregate": "ticket_review"
            }]
        }))
        .unwrap(),
        sources: Vec::new(),
    };
    let mut context: PhaseContext = serde_json::from_value(json!({
        "owner": {"session": "mgr", "run": null, "plan": "plans:alpha"},
        "dedup_key": "in-process",
        "tickets": [{"id": "board-1", "url": "https://github.com/acme/widgets/issues/9"}]
    }))
    .unwrap();
    context.tickets[0].title = Some("Ship the widget".into());
    let Ok(Expanded::Raise { item, .. }) = expand(&config, "ticket-review", &context) else {
        panic!("a titled ticket did not expand to a raise");
    };
    assert!(
        item.body
            .contains("- [Ship the widget](https://github.com/acme/widgets/issues/9)\n"),
        "{}",
        item.body
    );
    context.tickets.push(Ticket {
        id: "board-2".into(),
        url: "https://github.com/acme/widgets/issues/10".into(),
        priority: None,
        title: Some(" \t ".into()),
    });
    assert_eq!(
        expand(&config, "ticket-review", &context).err().as_deref(),
        Some("a ticket's title, when given, is not blank")
    );
}

#[test]
fn human_items_contract_fixture_round_trips_and_refuses_malformed_combinations() {
    use onepipeline::human_items::*;
    let schema = schemas();
    assert_eq!(
        schema["priority_labels"],
        json!({"urgent":"Critical","high":"High","medium":"Medium","low":"Low"})
    );
    let fixture = fenced_blocks("human-items-json");
    assert_eq!(fixture.len(), 1);
    let sample: Value = serde_json::from_str(&fixture[0]).unwrap();
    assert_eq!(
        sample,
        serde_json::from_str::<Value>(include_str!("fixtures/human-items.json")).unwrap(),
        "CLI fixture drifted from the contract"
    );
    let parsed: HumanItemSample = serde_json::from_value(sample.clone()).unwrap();
    assert_eq!(serde_json::to_value(&parsed).unwrap(), sample);
    jsonschema::validator_for(&schema["HumanItemSample"])
        .unwrap()
        .validate(&sample)
        .unwrap();
    let item = sample["items"][0]["item"].clone();
    for priority in ["urgent", "high", "medium", "low"] {
        let mut value = item.clone();
        value["priority"] = json!(priority);
        let parsed: HumanItem = serde_json::from_value(value.clone()).unwrap();
        assert_eq!(serde_json::to_value(parsed).unwrap(), value);
        jsonschema::validator_for(&schema["HumanItem"])
            .unwrap()
            .validate(&value)
            .unwrap();
    }
    for (field, bad) in [
        ("priority", json!("none")),
        ("priority", json!("Critical")),
        ("priority", json!("P1")),
        ("title", json!(" ")),
        ("body", json!("")),
        ("schema_version", json!(2)),
        ("state", json!("answered")),
        ("owner_ended", json!(true)),
    ] {
        let mut value = item.clone();
        value[field] = bad;
        assert!(
            serde_json::from_value::<HumanItem>(value.clone()).is_err(),
            "{field}: {value}"
        );
        assert!(
            !jsonschema::validator_for(&schema["HumanItem"])
                .unwrap()
                .is_valid(&value),
            "schema accepted {value}"
        );
    }
    let mut input = item.clone();
    for field in [
        "id",
        "state",
        "resolution",
        "tracker",
        "created_at",
        "updated_at",
    ] {
        input.as_object_mut().unwrap().remove(field);
    }
    let parsed_input: HumanItemInput = serde_json::from_value(input.clone()).unwrap();
    assert_eq!(serde_json::to_value(&parsed_input).unwrap(), input);
    jsonschema::validator_for(&schema["HumanItemInput"])
        .unwrap()
        .validate(&input)
        .unwrap();
    let mut raise = input.clone();
    raise["action"] = json!("raise");
    let mut actions = vec![
        raise,
        json!({"action":"answer","id":"q","text":"Yes","actor":"manager","on_behalf_of":"user"}),
        json!({"action":"answer","id":"q","choice":"gradual","actor":"manager","on_behalf_of":"user"}),
        json!({"action":"answer-batch","answers":[{"id":"q","choice":"gradual","text":"Monday"},{"id":"r","text":"No"}],"actor":"manager","on_behalf_of":"user"}),
        json!({"action":"complete","id":"t","actor":"user","on_behalf_of":null}),
    ];
    for reason in [
        None,
        Some(Value::Null),
        Some(json!("")),
        Some(json!("Later")),
    ] {
        let mut dismiss = json!({"action":"dismiss","id":"t","actor":"user","on_behalf_of":null});
        if let Some(reason) = reason {
            dismiss["reason"] = reason;
        }
        actions.push(dismiss);
    }
    for value in actions {
        let parsed: HumanItemAction = serde_json::from_value(value.clone()).unwrap();
        let roundtrip = serde_json::to_value(parsed).unwrap();
        let _: HumanItemAction = serde_json::from_value(roundtrip.clone()).unwrap();
        jsonschema::validator_for(&schema["HumanItemAction"])
            .unwrap()
            .validate(&value)
            .unwrap();
        jsonschema::validator_for(&schema["HumanItemAction"])
            .unwrap()
            .validate(&roundtrip)
            .unwrap();
    }
    for value in [
        json!({"action":"approve","id":"t"}),
        // A blank or absent answer decodes, so the store can refuse it as a Conflict
        // naming why; a field outside the declared shape never does.
        json!({"action":"answer","id":"q","text":"Yes","extra":1,"actor":"user","on_behalf_of":null}),
        json!({"action":"answer-batch","answers":[{"id":"q","note":"x"}],"actor":"user","on_behalf_of":null}),
        json!({"action":"complete","id":"t","actor":"user","on_behalf_of":null,"key":"untrusted"}),
    ] {
        assert!(serde_json::from_value::<HumanItemAction>(value.clone()).is_err());
        assert!(!jsonschema::validator_for(&schema["HumanItemAction"])
            .unwrap()
            .is_valid(&value));
    }
    for kind in EVENT_KINDS {
        let mut event_item = if kind == "human-item-answered" || kind == "human-item-auto-resolved"
        {
            sample["items"][1]["item"].clone()
        } else {
            item.clone()
        };
        let state = match kind {
            "human-item-raised" | "human-item-reopened" => "open",
            "human-item-answered" => "answered",
            "human-item-completed" | "human-item-noted" => "completed",
            "human-item-expired" => "expired",
            _ => "dismissed",
        };
        let says_who = matches!(kind, "human-item-reopened" | "human-item-noted");
        event_item["state"] = json!(state);
        event_item["resolution"] = if state == "open" {
            Value::Null
        } else if state == "expired" {
            // The engine's own retirement, naming the stored condition that held.
            let held =
                json!({"when":"time","at":"2026-11-20T00:00:00Z","reason":"Past its moment"});
            event_item["expiry"] = json!([held]);
            json!({"actor":"engine","on_behalf_of":null,"text":null,"reason":"Past its moment","condition":held})
        } else {
            json!({"actor":"user","on_behalf_of":null,"text":if state == "answered" { json!("Yes") } else { Value::Null },"reason":if state == "dismissed" { json!("the run ended") } else { Value::Null }})
        };
        let payload = json!({"schema_version":1,"item_id":event_item["id"],"owner":event_item["owner"],"action":kind,"item":event_item,"resolution":event_item["resolution"]});
        let mut payload = payload;
        // Only a reopen and a note say who acted, and every other kind serializes
        // without the field: each way of getting that wrong is refused.
        let by = json!({"actor":"user:someone","on_behalf_of":null});
        let mut misattributed = payload.clone();
        if says_who {
            payload["by"] = by;
        } else {
            misattributed["by"] = by;
        }
        assert!(
            serde_json::from_value::<HumanItemEventPayload>(misattributed.clone()).is_err(),
            "{kind}"
        );
        assert!(!jsonschema::validator_for(&schema["HumanItemEventPayload"])
            .unwrap()
            .is_valid(&misattributed));
        for field in ["item_id", "owner", "resolution"] {
            let mut inconsistent = payload.clone();
            inconsistent[field] = match field {
                "item_id" => json!("another-item"),
                "owner" => json!({"session":"another-session","run":null,"plan":null}),
                _ => {
                    if state == "open" {
                        json!({"actor":"other","on_behalf_of":null,"text":null,"reason":null})
                    } else {
                        Value::Null
                    }
                }
            };
            assert!(serde_json::from_value::<HumanItemEventPayload>(inconsistent).is_err());
        }
        let mut wrong_action = payload.clone();
        wrong_action["action"] = json!(if state == "open" {
            "human-item-completed"
        } else {
            "human-item-raised"
        });
        assert!(serde_json::from_value::<HumanItemEventPayload>(wrong_action.clone()).is_err());
        assert!(!jsonschema::validator_for(&schema["HumanItemEventPayload"])
            .unwrap()
            .is_valid(&wrong_action));
        let mut invalid = payload.clone();
        invalid["action"] = json!("human-item-unknown");
        assert!(serde_json::from_value::<HumanItemEventPayload>(invalid.clone()).is_err());
        assert!(!jsonschema::validator_for(&schema["HumanItemEventPayload"])
            .unwrap()
            .is_valid(&invalid));
        let parsed: HumanItemEventPayload = serde_json::from_value(payload.clone()).unwrap();
        assert_eq!(serde_json::to_value(parsed).unwrap(), payload);
        jsonschema::validator_for(&schema["HumanItemEventPayload"])
            .unwrap()
            .validate(&payload)
            .unwrap();
        // The bus transports these as generic kind/payload, without new bus types.
        let envelope = json!({"v":ENVELOPE_VERSION,"ts":"2026-10-29T00:00:00Z","stream":"human-sample","seq":1,"source":"pipeline","kind":kind,"payload":payload,"labels":{},"artifacts":[]});
        let transported: Envelope = serde_json::from_value(envelope.clone()).unwrap();
        assert_eq!(serde_json::to_value(transported).unwrap(), envelope);
    }
    let host = parsed
        .items
        .iter()
        .find(|d| d.item.block == HumanItemBlock::Host)
        .unwrap();
    assert!(host.item.is_blocking());
    assert!(!parsed
        .query(&HumanItemFilter {
            blocking: Some(false),
            ..Default::default()
        })
        .iter()
        .any(|v| v.item.id == host.item.id));
    let filter = json!({"kind":"task","blocking":true,"priority":"urgent","state":"open","session":"manager","run":"run-1","plan":"plan-1","host":true});
    let parsed_filter: HumanItemFilter = serde_json::from_value(filter.clone()).unwrap();
    assert_eq!(serde_json::to_value(parsed_filter).unwrap(), filter);
    jsonschema::validator_for(&schema["HumanItemFilter"])
        .unwrap()
        .validate(&filter)
        .unwrap();
    for value in [
        json!({"scope":"host"}),
        json!({"owner_ended":true}),
        json!({"priority":"none"}),
    ] {
        assert!(serde_json::from_value::<HumanItemFilter>(value.clone()).is_err());
        assert!(!jsonschema::validator_for(&schema["HumanItemFilter"])
            .unwrap()
            .is_valid(&value));
    }
}

/// The provisioning surface, section and `results` entry are named in the contract
/// by the word the engine queues, and the kind is one `SurfaceKind` admits.
#[test]
fn the_provisioning_failure_names_are_what_the_contract_documents() {
    let doc = std::fs::read_to_string("docs/contract.md").expect("the contract is readable");
    for named in [
        "kind `provisioning-failed`",
        "## Worktree provisioning failed",
        "`provisioning_failures`",
    ] {
        assert!(
            doc.contains(named),
            "docs/contract.md does not name {named}"
        );
    }
    let kind: SurfaceKind = SurfaceKind::PROVISIONING_FAILED
        .parse()
        .expect("the kind is a valid word");
    assert_eq!(kind.as_str(), "provisioning-failed");
}

/// The three generic primitives, as the contract's `generic_primitives` block states them,
/// driven through the public types: a command node reads and round-trips and its fields are
/// the reserved keys the block names (the loader's rules over it are `plan check`'s, held by
/// `tests/e2e/command_step.rs`), a schema-14 launch config carrying both keys reads and an earlier
/// one carrying them is refused by name, the flags are `start`'s, the journal kinds are in
/// the closed set, and the published versions are the ones this build writes.
#[test]
fn the_generic_primitives_block_is_what_this_build_reads() {
    let block: Value = serde_json::from_str(&fenced_block_naming("json", "generic_primitives"))
        .expect("the block is JSON");
    let block = &block["generic_primitives"];

    let node: Node =
        serde_json::from_value(block["command_node"].clone()).expect("a command node reads");
    assert_eq!(node.kind, NodeKind::Command);
    assert_eq!(
        node.command.as_deref(),
        Some(
            [
                "./scripts/publish-notes.sh".to_owned(),
                "--quiet".to_owned()
            ]
            .as_slice()
        )
    );
    assert_eq!(node.timeout_seconds, NonZeroU64::new(300));
    let written = serde_json::to_value(&node).expect("a node writes");
    assert_eq!(
        written, block["command_node"],
        "a command node does not round-trip"
    );
    for key in block["metadata_keys"].as_array().expect("the keys") {
        let field = key
            .as_str()
            .and_then(|key| key.strip_prefix("onepipeline."))
            .expect("a reserved key");
        assert!(
            written.get(field).is_some(),
            "`{field}` is not a node field"
        );
    }

    let dir = std::env::temp_dir().join(format!("generic-primitives-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("scratch");
    let path = dir.join("launch.json");
    std::fs::write(&path, block["launch_config"].to_string()).expect("written");
    let config = LaunchConfig::load(&path).expect("a schema-14 launch config reads");
    // The version the amendment was recorded at: a later key raising the schema leaves this
    // approved text as it was, so it names one this build still reads.
    assert_eq!(block["launch_config"]["schema_version"], json!(14));
    assert!(onepipeline::filter::LAUNCH_CONFIG_SCHEMA_VERSIONS_READ.contains(&14));
    assert_eq!(config.checks.len(), 2);
    assert_eq!(config.checks[1].program(), "python3");
    assert_eq!(config.checks[1].arguments(), ["./scripts/check-budget.py"]);
    assert!(onepipeline::filter::Argv::new(Vec::new()).is_err());
    let hook = config.plan_edit_hook.expect("the hook is named");
    assert_eq!(hook.program(), "./scripts/judge-edit.sh");
    assert!(hook.arguments().is_empty());
    assert_eq!(hook.timeout_seconds().get(), 120);
    assert!(onepipeline::filter::PlanEditHook::new(Vec::new(), hook.timeout_seconds()).is_err());
    assert!(
        onepipeline::filter::PlanEditHook::new(vec![" ".into()], hook.timeout_seconds()).is_err()
    );
    assert_eq!(
        block["plan_edit_hook_default_timeout_seconds"],
        json!(onepipeline::filter::DEFAULT_PLAN_EDIT_HOOK_TIMEOUT_SECONDS.get())
    );
    for key in ["checks", "plan_edit_hook"] {
        let mut earlier = json!({"schema_version": 13});
        earlier[key] = block["launch_config"][key].clone();
        std::fs::write(&path, earlier.to_string()).expect("written");
        let refused = LaunchConfig::load(&path).expect_err("an earlier schema cannot carry it");
        assert!(
            refused.to_string().contains(&format!("`{key}`")),
            "{refused}"
        );
    }
    let _ = std::fs::remove_dir_all(&dir);

    let start = Cli::command();
    let start = start.find_subcommand("start").expect("`start` is a verb");
    for flag in block["start_flags"].as_array().expect("the flags") {
        assert!(
            start.get_arguments().any(|argument| argument
                .get_long()
                .map(|long| format!("--{long}"))
                .as_deref()
                == flag.as_str()),
            "`start` takes no {flag}"
        );
    }
    for kind in block["journal_kinds"].as_array().expect("the kinds") {
        let kind = kind.as_str().expect("a kind");
        assert!(
            PipelineKind::from_wire(&EventKind(kind.to_owned())).is_some(),
            "{kind} is not a kind this build emits"
        );
    }
    // The bundle the amendment was recorded at, which carries its two kinds: a later
    // amendment raising the bundle leaves this approved text as it was, so the version it
    // names is at or below the one this build publishes, never above it.
    assert!(
        bundle_at_or_below(
            block["events_bundle_version"].as_str().expect("a version"),
            onepipeline::vocabulary::EVENTS_BUNDLE_VERSION
        ),
        "the generic primitives name a bundle newer than this build publishes"
    );
}

/// The plan-edit hook's documents and ops, and `plan review`'s flags, as the
/// `generic_primitives` block states them, held to the engine's own declarations: each example
/// document — a live `amend`'s and a `review`'s — carries exactly the fields
/// `plan_edit_hook_document_fields()` serializes from the types a hook is handed, at every level
/// (a `metadata` map is the record's own, so its keys are the example's), less the `replaces` a
/// `retry`'s document alone carries — its example naming the node it replaces and leaving that
/// node's task out of its context — the two op lists are
/// `PLAN_EDIT_HOOK_OPS` and `PLAN_EDIT_HOOK_REVIEW_OPS`, and every flag is `plan review`'s. What
/// the engine hands a hook is held to the same block by `tests/e2e/plan_edit_hook.rs` and
/// `tests/e2e/plan_review.rs`.
#[test]
fn the_plan_edit_hook_documents_and_ops_are_what_the_engine_declares() {
    let block: Value = serde_json::from_str(&fenced_block_naming("json", "generic_primitives"))
        .expect("the block is JSON");
    let block = &block["generic_primitives"];
    let declared = onepipeline::filter::plan_edit_hook_document_fields();
    // A `retry`'s document alone names the node it replaces: every other carries the declared
    // fields less those, and the retry's carries them all.
    let retry_only: Vec<&str> = block["plan_edit_hook_retry_fields"]
        .as_array()
        .expect("the retry's own fields")
        .iter()
        .map(|field| field.as_str().expect("a field"))
        .collect();
    assert_eq!(retry_only, ["replaces"]);
    let mut not_retry = declared.clone();
    for field in &retry_only {
        assert!(
            not_retry
                .as_object_mut()
                .expect("a document")
                .remove(*field)
                .is_some(),
            "the engine declares no `{field}`"
        );
    }
    for key in ["plan_edit_hook_document", "plan_edit_hook_review_document"] {
        same_fields(&block[key], &not_retry, key);
    }
    let retry = &block["plan_edit_hook_retry_document"];
    same_fields(retry, &declared, "plan_edit_hook_retry_document");
    assert_eq!(retry["op"], json!("retry"));
    // It names the node it replaces, which is not its own, and its context lists every task of
    // the plan but that node's.
    let replaced = retry["replaces"].as_str().expect("the replaced node's id");
    assert_ne!(retry["node"]["id"], json!(replaced));
    let tasks = retry["context"]["tasks"].as_array().expect("the tasks");
    assert!(
        tasks.iter().all(|task| task["node"] != json!(replaced)),
        "the retry's context lists the task it replaces"
    );
    assert!(
        !retry["context"]
            .to_string()
            .contains(&format!("/{replaced}\"")),
        "the retry's context still names the replaced task in an edge"
    );
    assert_eq!(
        block["plan_edit_hook_ops"],
        json!(onepipeline::filter::PLAN_EDIT_HOOK_OPS)
    );
    assert_eq!(
        block["plan_edit_hook_review_ops"],
        json!(onepipeline::filter::PLAN_EDIT_HOOK_REVIEW_OPS)
    );
    assert_eq!(block["plan_edit_hook_document"]["op"], json!("amend"));
    assert_eq!(
        block["plan_edit_hook_review_document"]["op"],
        json!(onepipeline::filter::PLAN_EDIT_HOOK_REVIEW_OPS[0])
    );
    assert_eq!(block["plan_edit_hook_review_document"]["run"], Value::Null);

    let cli = Cli::command();
    let review = cli
        .find_subcommand("plan")
        .and_then(|plan| plan.find_subcommand("review"))
        .expect("`plan review` is a verb");
    for flag in block["plan_review_flags"].as_array().expect("the flags") {
        assert!(
            review.get_arguments().any(|argument| argument
                .get_long()
                .map(|long| format!("--{long}"))
                .as_deref()
                == flag.as_str()),
            "`plan review` takes no {flag}"
        );
    }
}

/// Hold `stated` to `declared` field by field: the same keys in every object, each list's
/// entries against the declared list's one entry, and a `metadata` map left to the example.
fn same_fields(stated: &Value, declared: &Value, at: &str) {
    match (stated, declared) {
        (Value::Object(stated), Value::Object(declared)) => {
            let names = |map: &serde_json::Map<String, Value>| {
                map.keys().cloned().collect::<BTreeSet<String>>()
            };
            assert_eq!(
                names(stated),
                names(declared),
                "{at}: the contract's fields are not the ones the engine declares"
            );
            for (key, value) in stated {
                if key != "metadata" {
                    same_fields(value, &declared[key], &format!("{at}.{key}"));
                }
            }
        }
        (Value::Array(stated), Value::Array(declared)) => {
            let entry = declared.first().expect("a declared list holds one entry");
            for (index, value) in stated.iter().enumerate() {
                same_fields(value, entry, &format!("{at}[{index}]"));
            }
        }
        (Value::Object(_) | Value::Array(_), _) => {
            panic!("{at}: the contract states {stated} where the engine declares {declared}")
        }
        _ => {}
    }
}

/// Whether bundle version `stated` is at or below `current`, both `major.minor.patch`.
fn bundle_at_or_below(stated: &str, current: &str) -> bool {
    let parts = |version: &str| -> Vec<u64> {
        version
            .split('.')
            .map(|part| part.parse().expect("a bundle version is numeric"))
            .collect()
    };
    parts(stated) <= parts(current)
}

/// The guard amendment, as the contract's `guards` block states it, driven through the
/// public types: a guarded node reads, round-trips and is the node it states, its fields are
/// the reserved keys the block names, a node without them writes neither, the kinds a guard
/// applies to are node kinds, its journal kinds are in the closed set and the bundle is the
/// one this build publishes. What the engine does with a guard — the exits, outcomes,
/// endings, log, environment, deadline and rendering the block names — is held to the same
/// block by `tests/e2e/guard.rs`, which reads it as its source.
#[test]
fn the_guards_block_is_what_this_build_reads() {
    let block: Value = serde_json::from_str(&fenced_block_naming("json", "\"guarded_node\""))
        .expect("the block is JSON");
    let block = &block["guards"];

    let node: Node =
        serde_json::from_value(block["guarded_node"].clone()).expect("a guarded node reads");
    assert_eq!(node.kind, NodeKind::Agent);
    assert_eq!(
        node.guard.as_deref(),
        Some(
            [
                "./scripts/has-spikes.sh".to_owned(),
                "--plan".to_owned(),
                "release-notes".to_owned()
            ]
            .as_slice()
        )
    );
    assert_eq!(node.guard_timeout_seconds, NonZeroU64::new(60));
    let written = serde_json::to_value(&node).expect("a node writes");
    assert_eq!(
        written, block["guarded_node"],
        "a guarded node does not round-trip"
    );
    for key in block["metadata_keys"].as_array().expect("the keys") {
        let field = key
            .as_str()
            .and_then(|key| key.strip_prefix("onepipeline."))
            .expect("a reserved key");
        assert!(
            written.get(field).is_some(),
            "`{field}` is not a node field"
        );
    }
    // Absent, both are omitted: a node without a guard writes exactly what it wrote before.
    let unguarded = Node {
        guard: None,
        guard_timeout_seconds: None,
        ..node.clone()
    };
    let unguarded = serde_json::to_value(&unguarded).expect("a node writes");
    for key in ["guard", "guard_timeout_seconds"] {
        assert!(unguarded.get(key).is_none(), "{key} written while absent");
    }
    // Zero, negative and fractional deadlines are no deadline the type can hold.
    for refused in [json!(0), json!(-5), json!(1.5)] {
        let mut stated = block["guarded_node"].clone();
        stated["guard_timeout_seconds"] = refused.clone();
        assert!(
            serde_json::from_value::<Node>(stated).is_err(),
            "a guard_timeout_seconds of {refused} read"
        );
    }

    for kind in block["kinds"].as_array().expect("the kinds") {
        serde_json::from_value::<NodeKind>(kind.clone())
            .unwrap_or_else(|error| panic!("{kind} is not a node kind: {error}"));
    }
    for kind in block["journal_kinds"].as_array().expect("the kinds") {
        let kind = kind.as_str().expect("a kind");
        assert!(
            PipelineKind::from_wire(&EventKind(kind.to_owned()))
                .is_some_and(|known| PIPELINE_KINDS.contains(&known)),
            "{kind} is not a kind this build emits"
        );
    }
    // The bundle the amendment was recorded at: a later amendment raising the bundle leaves
    // this approved text as it was, so it names one at or below what this build publishes.
    assert!(
        bundle_at_or_below(
            block["events_bundle_version"].as_str().expect("a version"),
            onepipeline::vocabulary::EVENTS_BUNDLE_VERSION
        ),
        "the guards amendment names a bundle newer than this build publishes"
    );
}

/// The refused-edit amendment, as the contract's `refusal_records` block states it, driven
/// through the published documents: `edit-rejected` declares the four fields it names and
/// `planner-surface-queued` the one, each optional so a record written before them still
/// validates, a record carrying them validates and one carrying a field in another shape is
/// refused; and the bundle the block names is at or below the one this build publishes. What
/// the engine writes into those fields is held to the same block by
/// `tests/e2e/plan_edit_hook.rs`.
#[test]
fn the_refusal_records_block_is_what_the_published_documents_declare() {
    use onepipeline::event::PipelineKind;
    use onepipeline::payload::{registry, schema_of};
    let block: Value = serde_json::from_str(&fenced_block_naming("json", "\"refusal_records\""))
        .expect("the block is JSON");
    let block = &block["refusal_records"];
    let registry = registry();

    let rejected = schema_of(PipelineKind::EditRejected);
    let older = json!({
        "author": "planner",
        "command": {"op": "amend", "id": "build", "text": "smaller"},
        "reason": "refused: amend: the plan-edit hook refused node 'build'",
    });
    registry.check(&rejected, &older).unwrap_or_else(|why| {
        panic!("an edit-rejected written before the fields is refused: {why}")
    });
    let fields = block["edit_rejected_fields"]
        .as_array()
        .expect("the fields");
    let written = json!({
        "summary": "amend of node 'build': the bar names a procedure",
        "full_reason": "/runs/r/reports/edit-rejected-full-reason-host-4242-17.json",
        "full_reason_truncated": false,
        "node": "build",
    });
    assert_eq!(
        fields.len(),
        written.as_object().expect("an object").len(),
        "the block names fields this test does not write"
    );
    let mut current = older.clone();
    for field in fields {
        let field = field.as_str().expect("a field");
        current[field] = written[field].clone();
        let mut wrong = older.clone();
        wrong[field] = json!([field]);
        assert!(
            registry.check(&rejected, &wrong).is_err(),
            "an edit-rejected whose {field} is a list was admitted"
        );
    }
    registry
        .check(&rejected, &current)
        .unwrap_or_else(|why| panic!("an edit-rejected carrying the fields is refused: {why}"));

    let queued = schema_of(PipelineKind::PlannerSurfaceQueued);
    let surface = json!({
        "surface": 3, "correlation": null, "kind": "edit-rejected",
        "message": "reconciler: rejected — refused: …", "source": "reconciler", "blocking": false,
    });
    registry
        .check(&queued, &surface)
        .unwrap_or_else(|why| panic!("a surface written before `rejection` is refused: {why}"));
    let field = block["surface_field"].as_str().expect("the field");
    let mut linked = surface.clone();
    linked[field] = block["surface_rejection"].clone();
    registry
        .check(&queued, &linked)
        .unwrap_or_else(|why| panic!("a surface naming its rejection is refused: {why}"));
    for broken in [
        json!({"stream": "host-4242"}),
        json!({"stream": "host-4242", "seq": "17"}),
    ] {
        let mut wrong = surface.clone();
        wrong[field] = broken.clone();
        assert!(
            registry.check(&queued, &wrong).is_err(),
            "a surface naming its rejection as {broken} was admitted"
        );
    }
    // The bundle the amendment was recorded at: a later amendment raising the bundle leaves
    // this approved text as it was, so it names one at or below what this build publishes.
    assert!(
        bundle_at_or_below(
            block["events_bundle_version"].as_str().expect("a version"),
            onepipeline::vocabulary::EVENTS_BUNDLE_VERSION
        ),
        "the refusal records amendment names a bundle newer than this build publishes"
    );
}

/// The contract's paragraph on rulings is what the public types are: the
/// `Provenance` words and default, the envelope version and the versions read,
/// the two verbs, the surface kind, the `RulingKind` words, both precedence
/// sentences, and the `DeclinedRuling` record field for field — so the
/// paragraph a reader restates the record from cannot drift from the type.
#[test]
fn the_rulings_paragraph_is_what_the_provenance_and_declined_ruling_types_are() {
    use onepipeline::channel::{
        DeclinedRuling, RulingKind, SurfaceKind, REPLY_ENVELOPE_VERSION,
        REPLY_ENVELOPE_VERSIONS_READ,
    };
    use onepipeline::provenance::Provenance;
    let passage = CONTRACT
        .split("\n\n")
        .find(|paragraph| paragraph.starts_with("**Whose words a ruling is.**"))
        .expect("the contract states whose words a ruling is");
    let named = backticked_in(passage);
    for word in [
        "onepipeline::provenance::Provenance",
        "Manager",
        "User",
        "channel::Reply",
        "channel::layout::ReplyEnvelope",
        "REPLY_ENVELOPE_VERSION",
        "REPLY_ENVELOPE_VERSIONS_READ",
        "verbs::reply_as",
        "verbs::reply",
        "reply RUN [FILE] [--as manager|user]",
        "onepipeline decline-ruling",
        "onepipeline decline-ruling RUN --ruling REF [--reason TEXT] [FILE]",
        "plan::AMENDMENT_PRECEDENCE",
        "plan::USER_AMENDMENT_PRECEDENCE",
        "## Planner context",
        "### Amendment",
        "## Manager notes",
        "edit-committed",
        "planner-replied",
        "note-delivered",
        "task-amended",
    ] {
        assert!(
            named.contains(word),
            "the rulings paragraph does not name `{word}`"
        );
    }
    for (provenance, word) in [(Provenance::Manager, "manager"), (Provenance::User, "user")] {
        assert_eq!(serde_json::to_value(provenance).unwrap(), json!(word));
        assert!(
            named.contains(&format!("\"{word}\"")),
            "`\"{word}\"` is not named"
        );
    }
    assert_eq!(Provenance::default(), Provenance::Manager);
    assert!(passage.contains("defaulting to `Manager`"));
    assert_eq!(REPLY_ENVELOPE_VERSION, 4);
    assert!(passage.contains("`REPLY_ENVELOPE_VERSION` is 4"));
    assert!(named.contains(&format!("{REPLY_ENVELOPE_VERSIONS_READ:?}")));
    assert_eq!(SurfaceKind::DECLINED_RULING, "declined-ruling");
    assert!(named.contains(SurfaceKind::DECLINED_RULING));
    for (kind, word) in [
        (RulingKind::Note, "note"),
        (RulingKind::Amendment, "amendment"),
        (RulingKind::Answer, "answer"),
    ] {
        assert_eq!(serde_json::to_value(kind).unwrap(), json!(word));
        assert!(
            named.contains(word),
            "`{word}` is not named as a ruling kind"
        );
    }
    // The record, field for field and type for type, as the paragraph spells it.
    let spelled = named
        .iter()
        .find(|span| span.starts_with("channel::DeclinedRuling {"))
        .expect("the paragraph spells the declined-ruling record");
    let fields: Vec<(String, String)> = spelled
        .trim_start_matches("channel::DeclinedRuling {")
        .trim_end_matches('}')
        .split(',')
        .map(|field| {
            let (name, ty) = field.split_once(':').expect("a field and its type");
            (name.trim().to_owned(), ty.trim().to_owned())
        })
        .collect();
    let record = DeclinedRuling {
        node: "build".into(),
        ruling: "c3.0".into(),
        provenance: Provenance::Manager,
        kind: RulingKind::Note,
        reply: 3,
        text: "Keep the diff small.".into(),
        reason: "The user said otherwise.".into(),
    };
    let written = serde_json::to_value(&record).unwrap();
    let keys: Vec<&String> = written.as_object().unwrap().keys().collect();
    assert_eq!(
        keys,
        fields.iter().map(|(name, _)| name).collect::<Vec<_>>(),
        "the record's fields are not the ones the paragraph spells"
    );
    for (name, ty) in &fields {
        let value = &written[name.as_str()];
        let matches = match ty.as_str() {
            "String" => value.is_string(),
            "u64" => value.is_u64(),
            "Provenance" | "RulingKind" => value.is_string(),
            other => {
                panic!("the paragraph spells `{name}` as `{other}`, a type this test does not know")
            }
        };
        assert!(matches, "`{name}` is spelled `{ty}` and written as {value}");
    }
    let read: DeclinedRuling = serde_json::from_value(written.clone()).unwrap();
    assert_eq!(read, record);
    let mut stray = written.clone();
    stray["stray"] = json!(true);
    assert!(serde_json::from_value::<DeclinedRuling>(stray).is_err());
    // No decline produces a user's record or a blank reason, node or reference,
    // so none is read.
    for (field, value) in [
        ("provenance", json!("user")),
        ("reason", json!("  ")),
        ("node", json!("")),
        ("ruling", json!("")),
    ] {
        let mut refused = written.clone();
        refused[field] = value;
        assert!(
            serde_json::from_value::<DeclinedRuling>(refused).is_err(),
            "a declined ruling with that `{field}` was read"
        );
    }
    assert!(passage.contains("never from the surface's `message`"));
}

/// The discard verb is published exactly as its paragraphs state it: the signature and every
/// field and outcome the verbs paragraph names are the SDK's own, and the lines, the dry run's
/// words and the statuses the amendment states are what its rendering and status answer.
#[test]
fn the_discard_verb_is_the_shape_its_paragraphs_state() {
    use onepipeline::verbs::{
        DiscardOutcome, DiscardRequest, UnpublishedDiscarded, UnpublishedDiscardedBranch,
        EXIT_COUNTED, EXIT_NOTHING_COUNTED, EXIT_UNANSWERED,
    };
    let doc =
        std::fs::read_to_string(repo_root().join("docs/contract.md")).expect("the contract reads");
    for named in [
        "`discard_unpublished(&DiscardRequest) -> UnpublishedDiscarded { project, dry_run, branches, unresolved }`",
        "`UnpublishedDiscardedBranch { identity, branch, run, outcome }`",
        "`Discarded`, `WouldDiscard`, `Kept(refusal)` or `WouldKeep(refusal)`",
        "`onepipeline unpublished --project <QUALIFIED-ID> --discard [--dry-run]`",
        "`onepipeline unpublished --project <QUALIFIED-ID> --discard [--label <KEY=VALUE>]... [--dry-run]`",
        "`labels: BTreeMap<LabelKey, LabelValue>`",
    ] {
        assert!(doc.contains(named), "the contract does not state {named}");
    }
    let _ = DiscardRequest {
        project: "plans:board".to_owned(),
        labels: std::collections::BTreeMap::<verbs::LabelKey, verbs::LabelValue>::new(),
        dry_run: true,
        runs_root: std::path::PathBuf::from("runs"),
        acknowledgements: std::path::PathBuf::from("acknowledged"),
    };
    let branch = |outcome: DiscardOutcome| UnpublishedDiscardedBranch {
        identity: "github.com/owner/service".to_owned(),
        branch: "work/a".to_owned(),
        run: "board".to_owned(),
        outcome,
    };
    let discarded =
        |branches: Vec<UnpublishedDiscardedBranch>, unresolved: Vec<String>| UnpublishedDiscarded {
            project: "plans:board".to_owned(),
            dry_run: false,
            branches,
            unresolved,
        };
    let named = "work/a [github.com/owner/service] (run board)";
    let reclaim = "`onevcs reclaim work/a --repo github.com/owner/service --discard` discards it";
    assert_eq!(
        branch(DiscardOutcome::Discarded).line(),
        format!("discarded {named}")
    );
    assert_eq!(
        branch(DiscardOutcome::WouldDiscard).line(),
        format!("would discard {named}")
    );
    assert_eq!(
        branch(DiscardOutcome::Kept("refused".to_owned())).line(),
        format!("kept {named}: refused; once that is resolved, {reclaim}")
    );
    assert_eq!(
        branch(DiscardOutcome::WouldKeep("refused".to_owned())).line(),
        format!("would keep {named}: refused; once that is resolved, {reclaim}")
    );
    // `0` when every listed branch is discarded or none is, `7` when any is kept, and `1` when
    // the listing could not be read and nothing listed was kept.
    assert_eq!(
        discarded(vec![branch(DiscardOutcome::Discarded)], Vec::new()).exit_code(),
        EXIT_NOTHING_COUNTED
    );
    assert_eq!(
        discarded(Vec::new(), Vec::new()).exit_code(),
        EXIT_NOTHING_COUNTED
    );
    assert_eq!(
        discarded(
            vec![
                branch(DiscardOutcome::Discarded),
                branch(DiscardOutcome::Kept("refused".to_owned()))
            ],
            vec!["unread".to_owned()]
        )
        .exit_code(),
        EXIT_COUNTED
    );
    assert_eq!(
        discarded(Vec::new(), vec!["unread".to_owned()]).exit_code(),
        EXIT_UNANSWERED
    );
    assert_eq!(
        (EXIT_NOTHING_COUNTED, EXIT_COUNTED, EXIT_UNANSWERED),
        (0, 7, 1)
    );
    assert!(doc.contains("exits `0` when every listed branch is discarded or none is listed"));
    assert!(doc.contains("and `7` when any is kept; a host listing that could not be read is `1`"));
}

/// The contract's amendment on the user's words is what this build and the linked
/// oneharness answer: the flag parses and refuses a node beside it, the explanation a
/// run with no launching session prints names the hook events and the command the
/// block states, the answer labels are ones oneharness records, the claim's key is no
/// write-back key, and the claim example is the shape the prose states.
#[test]
fn the_user_words_amendment_is_what_the_binary_and_oneharness_answer() {
    let passage = CONTRACT
        .split("\n\n")
        .find(|paragraph| {
            paragraph.starts_with("**The user's words, from the session they said them in.**")
        })
        .expect("the contract states the user's words amendment");
    let named = backticked_in(passage);
    let block: Value =
        serde_json::from_str(&fenced_block_naming("json", "\"onepipeline.user_words\""))
            .expect("the user's words block is JSON");

    for word in [
        "onepipeline transcript <RUN> --launching-session",
        "onepipeline.user_words",
        "plan writeback-keys",
        "on_behalf_of",
        "ONEPIPELINE_LAUNCHER_SESSION",
        "verbs::reply",
        "verbs::reply_as",
    ] {
        assert!(named.contains(word), "the amendment does not name `{word}`");
    }
    Cli::try_parse_from(["onepipeline", "transcript", "r", "--launching-session"])
        .expect("`transcript RUN --launching-session` parses");
    assert!(
        Cli::try_parse_from(["onepipeline", "transcript", "r", "n", "--launching-session"])
            .is_err(),
        "`--launching-session` conflicts with a node"
    );

    // The claim example is the stated shape: a non-blank session and a non-empty list
    // of non-blank quotes, and nothing else.
    let claim = block["onepipeline.user_words"]
        .as_object()
        .expect("a claim is an object");
    assert_eq!(
        claim.keys().map(String::as_str).collect::<BTreeSet<_>>(),
        BTreeSet::from(["quotes", "session"])
    );
    assert!(claim["session"]
        .as_str()
        .is_some_and(|session| !session.trim().is_empty()));
    let quotes = claim["quotes"].as_array().expect("quotes are a list");
    assert!(!quotes.is_empty());
    assert!(quotes
        .iter()
        .all(|quote| quote.as_str().is_some_and(|quote| !quote.trim().is_empty())));
    assert!(
        !writeback_keys().contains("onepipeline.user_words"),
        "the plan author's claim is no write-back key"
    );

    // The labels the block names are the ones an answer turn is written with: held to
    // what the library writes by `tests/user_words_ui.rs`, which reads this same block.
    assert!(named.contains("onepipeline.answer=text|choice"));

    // What the binary prints for a run recording no launching session names every
    // hook event and the command the block states.
    let root = std::env::temp_dir().join(format!("contract-user-words-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("unattributed")).expect("a run directory");
    std::fs::write(
        root.join("unattributed/launch.json"),
        json!({"run_id": "unattributed", "plan": "plan.json", "launcher": "unknown",
            "session": "unknown", "pid": 1, "host": "contract",
            "started_at": "2026-11-30T00:00:00Z", "heartbeat_interval": 1800})
        .to_string(),
    )
    .expect("a launch record");
    let printed = std::process::Command::new(env!("CARGO_BIN_EXE_onepipeline"))
        .args(["transcript", "unattributed", "--launching-session"])
        .env("ONEPIPELINE_RUNS_DIR", &root)
        .output()
        .expect("the binary runs");
    let _ = std::fs::remove_dir_all(&root);
    assert!(printed.status.success(), "{printed:?}");
    let said = String::from_utf8(printed.stdout).expect("UTF-8");
    let run = block["hook_run"].as_str().expect("the hook's command");
    assert!(said.contains(&format!("`{run}`")), "{said}");
    assert!(named.contains(run));
    for event in block["hook_events"].as_array().expect("the hook events") {
        let event = event.as_str().expect("an event");
        assert!(said.contains(&format!("`{event}`")), "{event}: {said}");
        assert!(named.contains(event), "the prose does not name `{event}`");
    }
}

/// `drive`'s two task forms are the ones the contract's grammar spells, read out
/// of that grammar and driven through the real parser into `DriveArgs`.
///
/// The usage line is the source: each alternative of its `(--a X | --b Y)` group
/// is a flag `drive` takes alone, filling the one field the contract names for it,
/// and the two together, or neither, are refused — so a flag renamed on either
/// side, or a group the parser stops enforcing, fails here.
#[test]
fn drives_task_forms_are_the_contracts_grammar() {
    let usage = backticked()
        .into_iter()
        .find(|code| code.starts_with("onepipeline drive GRAPH"))
        .expect("the contract states drive's grammar");
    let group = usage
        .split_once('(')
        .and_then(|(_, rest)| rest.split_once(')'))
        .map(|(group, _)| group)
        .unwrap_or_else(|| panic!("drive's grammar names its task forms as a group: {usage}"));
    let forms: Vec<&str> = group
        .split('|')
        .map(|form| {
            form.split_whitespace()
                .next()
                .expect("a form names its flag")
        })
        .collect();
    // Inline first and the file second, as the grammar orders them; the flags
    // themselves are the parser's to accept below.
    assert_eq!(forms.len(), 2, "{usage}");
    // The fields the contract names, held to their types by this pattern.
    for field in ["task: Option<String>", "task_file: Option<PathBuf>"] {
        assert!(
            CONTRACT.contains(field),
            "the contract no longer names {field}"
        );
    }

    let parse = |extra: &[&str]| {
        let mut argv = vec!["onepipeline", "drive", "graph.yaml", "--dir", "."];
        argv.extend_from_slice(extra);
        Cli::try_parse_from(argv).map(|cli| match cli.command {
            Command::Drive(args) => args,
            other => panic!("that is not a drive: {other:?}"),
        })
    };
    let onepipeline::cli::DriveArgs {
        task, task_file, ..
    } = parse(&[forms[0], "Do it."]).expect("the inline form parses alone");
    assert_eq!((task.as_deref(), task_file), (Some("Do it."), None));
    let onepipeline::cli::DriveArgs {
        task, task_file, ..
    } = parse(&[forms[1], "task.md"]).expect("the file form parses alone");
    assert_eq!((task, task_file), (None, Some(PathBuf::from("task.md"))));
    parse(&[forms[0], "Do it.", forms[1], "task.md"]).expect_err("both forms at once");
    parse(&[]).expect_err("neither form");
}

/// The sealed-node section's blocks are the public types' own documents, each
/// round-tripping unchanged and refusing a field the type does not have.
#[test]
fn the_sealed_node_documents_are_the_public_types() {
    use onepipeline::sealed::{BranchExport, RelayRequest, RelayResponse};
    fn holds<T: serde::de::DeserializeOwned + serde::Serialize>(block: &str) {
        let written: Value = serde_json::from_str(block).expect("the block is JSON");
        let read: T = serde_json::from_value(written.clone()).expect("the type reads the block");
        assert_eq!(serde_json::to_value(read).expect("it writes back"), written);
        let mut extra = written;
        extra["unknown"] = json!(true);
        assert!(
            serde_json::from_value::<T>(extra).is_err(),
            "an unknown field was read"
        );
    }
    holds::<BranchExport>(&fenced_blocks("json sealed-branch-export")[0]);
    holds::<RelayRequest>(&fenced_blocks("json sealed-relay-request")[0]);
    holds::<RelayResponse>(&fenced_blocks("json sealed-relay-response")[0]);
    holds::<RelayRequest>(&fenced_blocks("json sealed-relay-follow-up-draft")[0]);
    let exports = fenced_blocks("json sealed-reply-export");
    assert_eq!(exports.len(), 2, "an envelope's export and an action's");
    for block in &exports {
        holds::<onepipeline::sealed::ReplyExport>(block);
    }
    // Each shape is the type it names: the envelope a reply parses into, the
    // action a human-item write applies, and an `answer-batch`'s answers.
    let envelope: Value = serde_json::from_str(&exports[0]).expect("JSON");
    let parsed: onepipeline::channel::Reply =
        serde_json::from_value(envelope["envelope"].clone()).expect("a reply envelope");
    assert_eq!(serde_json::to_value(parsed).unwrap(), envelope["envelope"]);
    let action: Value = serde_json::from_str(&exports[1]).expect("JSON");
    let parsed: onepipeline::human_items::HumanItemAction =
        serde_json::from_value(action["action"].clone()).expect("a human-item action");
    assert_eq!(serde_json::to_value(parsed).unwrap(), action["action"]);
    let batch = json!({"actions": [action["action"].clone()]});
    let read: onepipeline::sealed::ReplyExport =
        serde_json::from_value(batch.clone()).expect("an answer-batch's export");
    assert_eq!(serde_json::to_value(read).unwrap(), batch);
    // The two optional halves of the other exports are omitted when absent.
    let question = onepipeline::sealed::QuestionExport {
        text: "which table?".into(),
        about: None,
    };
    assert_eq!(
        serde_json::to_value(&question).unwrap(),
        json!({"text": "which table?"})
    );
    let proposal = onepipeline::sealed::ProposalExport {
        title: None,
        text: "split it".into(),
    };
    assert_eq!(
        serde_json::to_value(&proposal).unwrap(),
        json!({"text": "split it"})
    );
}

/// The text-free item's title and body are the ones the section states, the body
/// naming only the node, its domain, the kind, the verdict and the history ids.
#[test]
fn the_sealed_item_is_the_one_the_contract_states() {
    use onepipeline::sealed::export::{Kind, Refusal, Verdict};
    use onepipeline::sealed::item;
    assert!(CONTRACT.contains(&format!("title `{}`", item::TITLE)));
    let body = item::body(
        "vaulted",
        "vault",
        Kind::Branch,
        &Verdict::Fail(Some(Refusal::BinaryUnscreened)),
        &["01a25de9-1cb9-7423-8124-a2a4d03fd21b".to_owned()],
    );
    // The verdict words the contract states, and the types that are all of them.
    assert_eq!(Verdict::Pass.word(), "pass");
    assert_eq!(Verdict::Fail(None).word(), "fail");
    let named = backticked();
    for name in [
        "sealed::export::Kind",
        "sealed::export::Verdict",
        "sealed::export::Refusal",
    ] {
        assert!(named.contains(name), "the contract never names `{name}`");
    }
    assert_eq!(
        format!("{body}\n"),
        fenced_blocks("text sealed-item-body")[0]
    );
}

/// The held settlement and the `send-held` the section states are each one its kind's
/// document admits, and each document refuses any word, field or text the closed sets do
/// not name.
#[test]
fn a_record_of_a_hold_carries_only_the_closed_words_the_contract_states() {
    use onepipeline::event::PipelineKind;
    use onepipeline::payload::{registry, schema_of};
    let registry = registry();
    let stated = |fence: &str| -> Value { serde_json::from_str(&fenced_blocks(fence)[0]).unwrap() };
    let settled = (
        schema_of(PipelineKind::NodeSettled),
        stated("json sealed-held-by"),
    );
    let sent = (
        schema_of(PipelineKind::SendHeld),
        stated("json sealed-send-held"),
    );
    assert_eq!(sent.0.to_string(), "agent.pipeline.send-held@2");
    for (id, stated) in [&settled, &sent] {
        registry
            .check(id, stated)
            .unwrap_or_else(|why| panic!("the stated {id} is refused: {why}"));
    }
    let commanded = stated("json sealed-command-held-by");
    for ending in ["failed", "timed-out", "not-started", "misconfigured"] {
        let mut held = commanded.clone();
        held["held_by"][0]["ending"] = json!(ending);
        registry
            .check(&settled.0, &held)
            .unwrap_or_else(|why| panic!("the stated ending {ending} is refused: {why}"));
        assert!(backticked().contains(ending), "{ending} is not stated");
    }
    for (field, value) in [
        ("ending", json!("Orlaith Quenby")),
        ("said", json!("Orlaith Quenby")),
    ] {
        let mut wrong = commanded.clone();
        wrong["held_by"][0][field] = value;
        assert!(registry.check(&settled.0, &wrong).is_err(), "{wrong}");
    }
    let mut elsewhere = sent.1.clone();
    elsewhere["export"] = json!("Orlaith Quenby");
    assert!(registry.check(&sent.0, &elsewhere).is_err());
    for (at, value) in [
        ("/held_by/0/kinds/0/kind", json!("Orlaith Quenby")),
        ("/held_by/0/kinds/0/count", json!("912-55-0147")),
        ("/held_by/1/decision", json!("it names Orlaith Quenby")),
        ("/held_by/1/category", json!("Orlaith Quenby")),
        ("/held_by/0/check", json!("Orlaith Quenby")),
        (
            "/held_by/0/kinds/0",
            json!({"kind": "SSN", "count": 1, "value": "912-55-0147"}),
        ),
        (
            "/held_by/1",
            json!({"check": "export-judge", "decision": "protected", "category": "date", "reason": "x"}),
        ),
    ] {
        for (id, stated) in [&settled, &sent] {
            let mut wrong = stated.clone();
            *wrong.pointer_mut(at).expect("a field the block states") = value.clone();
            assert!(
                registry.check(id, &wrong).is_err(),
                "{id} admitted at {at}: {wrong}"
            );
        }
    }
}

/// Every word and name the section gives the engine's sealed surface is the code's.
#[test]
fn the_sealed_vocabulary_is_the_codes() {
    use onepipeline::sealed;
    let named = backticked();
    for word in [
        sealed::DOMAIN_CHANGE,
        sealed::EXPORT_HELD,
        sealed::export::BINARY_UNSCREENED,
        sealed::RELAY_SPOOL_ENV,
    ] {
        assert!(named.contains(word), "the contract never names `{word}`");
    }
    assert_eq!(
        sealed::EXPORT_KINDS,
        ["branch", "question", "proposal", "reply"]
    );
    for kind in sealed::EXPORT_KINDS {
        assert!(
            named.contains(kind),
            "the contract never names export kind `{kind}`"
        );
    }
    assert_eq!(
        sealed::RELAY_VERBS,
        ["ask", "surface", "decline-ruling", "reply"]
    );
    // A live area's id: the first 16 lowercase hex characters of its key's sha256.
    let key = sealed::live_key("run", "node", 1);
    assert_eq!(key, "run/node/1");
    assert_eq!(sealed::live_id(&key), "d866ef4f97e6ecca");
    assert!(CONTRACT.contains("`domain-change: <node> <old|none> -> <new|none>`"));
    // A sealed send's refusals are the words the section states.
    assert!(named.contains(sealed::send::SURFACE_KIND_UNKNOWN));
    assert_eq!(sealed::send::SURFACE_KIND_UNKNOWN, "surface-kind-unknown");
    // A refused `reply` export names its kind and verdict and nothing it carried.
    use sealed::export::{Refusal, Verdict};
    assert!(named.contains("reply export <verdict>: nothing was appended"));
    assert!(named.contains("sealed::send::reply_refusal"));
    for (verdict, word) in [
        (Verdict::Fail(None), "fail"),
        (Verdict::Fail(Some(Refusal::NoCheck)), "fail (no-check)"),
        (
            Verdict::Fail(Some(Refusal::DomainError)),
            "fail (domain-error)",
        ),
    ] {
        assert!(named.contains(word), "the contract never names `{word}`");
        assert_eq!(
            sealed::send::reply_refusal(&verdict),
            format!("reply export {word}: nothing was appended")
        );
    }
    // The follow-up draft the relay runs, and the words it is configured and
    // refused by.
    for (word, spelled) in [
        (
            sealed::RELAY_FOLLOW_UP_DRAFT_ENV,
            "ONEPIPELINE_RELAY_FOLLOW_UP_DRAFT",
        ),
        (
            sealed::FOLLOW_UP_DRAFT_UNCONFIGURED,
            "follow-up-draft-unconfigured",
        ),
    ] {
        assert_eq!(word, spelled);
        assert!(named.contains(word), "the contract never names `{word}`");
    }
    assert_eq!(sealed::RELAYED_ENV, "ONEPIPELINE_RELAYED");
    assert!(named.contains(&format!("{}=1", sealed::RELAYED_ENV)));
    for name in [
        "sealed::RELAY_FOLLOW_UP_DRAFT_ENV",
        "sealed::RELAYED_ENV",
        "sealed::FOLLOW_UP_DRAFT_UNCONFIGURED",
        "sealed::RelayVerb::FollowUpDraft",
        "sealed::ReplyExport",
    ] {
        assert!(named.contains(name), "the contract never names `{name}`");
    }
    assert_eq!(
        sealed::RelayVerb::named("follow-up-draft"),
        Some(sealed::RelayVerb::FollowUpDraft)
    );
    assert!(sealed::relay::admits("follow-up-draft"));
    // The relay admits exactly the verbs it names, and the human-item verbs.
    for verb in sealed::RELAY_VERBS.iter().copied().chain(["human-items"]) {
        assert!(sealed::relay::admits(verb), "the relay refuses `{verb}`");
        assert_eq!(
            sealed::RelayVerb::named(verb).map(sealed::RelayVerb::as_str),
            Some(verb),
            "`sealed::RelayVerb` does not spell `{verb}` as the contract does"
        );
    }
    assert_eq!(sealed::relay::MAX_REQUEST_BYTES, 4 * 1024 * 1024);
    assert_eq!(sealed::relay::MAX_IN_FLIGHT, 8);
    for name in [
        "sealed::relay::MAX_REQUEST_BYTES",
        "sealed::relay::MAX_IN_FLIGHT",
        "human-items watch",
    ] {
        assert!(named.contains(name), "the contract never names `{name}`");
    }
    assert!(
        named.contains("sealed::RelayVerb"),
        "the contract never names `sealed::RelayVerb`"
    );
    for verb in ["start", "status", "transcript", "agents", "relay"] {
        assert!(!sealed::relay::admits(verb), "the relay admits `{verb}`");
    }
    // The spool layout: requests under `in/`, answers under `out/`, each by rename,
    // the engine's own spool under `<live area>/relay`.
    for spelling in [
        "`<dir>/in/<id>.json`",
        "`<dir>/out/<id>.json`",
        "`<live area>/relay`",
        "`onepipeline relay --spool <dir> -- <command...>`",
    ] {
        assert!(
            CONTRACT.contains(spelling),
            "the contract never spells {spelling}"
        );
    }
    // A held branch waits on its item, and its completion requeues it as this word.
    for word in ["waiting", "node-requeued", "export-released"] {
        assert!(named.contains(word), "the contract never names `{word}`");
    }
}

/// What a domain-carrying human-item write appends is what its `reply` export
/// carried, driven through the binary: a check that records every export it is
/// given passes each write, and every caller-supplied string of the write — each
/// value its arguments name, each key and value of its input file, and the session
/// and login its environment carries — that a record the write appended holds is
/// one its exported content holds; the content is `{action}` or, for an
/// `answer-batch`, `{actions}`.
#[test]
fn a_domain_carrying_write_appends_nothing_its_reply_export_did_not_carry() {
    let root = std::env::temp_dir().join(format!("contract-reply-export-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let (runs, checks) = (root.join("runs"), root.join("checks"));
    std::fs::create_dir_all(root.join("xdg/onepipeline")).expect("a configuration directory");
    std::fs::create_dir_all(&checks).expect("a checks directory");
    std::fs::write(
        root.join("xdg/onepipeline/config.yaml"),
        "human_items:\n  enabled: true\n",
    )
    .expect("human items are enabled");
    let check = root.join("check.py");
    std::fs::write(
        &check,
        "import os, sys\nd = sys.argv[1]\nopen(os.path.join(d, '%d.json' % len(os.listdir(d))), 'w').write(sys.stdin.read())\n",
    )
    .expect("the check");
    let config = root.join("oneharness.toml");
    let declared = format!(
        "[domains.vault]\nroot = {:?}\nkey = {{ file = {:?} }}\nbilling = \"api-key\"\n\n\
         [[domains.vault.export.reply]]\nname = \"recorded\"\ncommand = [\"python3\", {:?}, {:?}]\n",
        root.join("vault").display().to_string(),
        root.join("vault.key").display().to_string(),
        check.display().to_string(),
        checks.display().to_string(),
    );
    std::fs::write(&config, &declared).expect("the domain");
    let mut parsed = oneharness_core::domain::config::parse(&declared).expect("it parses");
    parsed.domain = Some("vault".to_owned());
    oneharness_core::io::confidentiality::Domain::from_config(&parsed)
        .expect("declared")
        .expect("named")
        .init()
        .expect("initialised");
    // The session and login every write runs as, which the engine records as its
    // actor and on whose behalf it acted.
    let identity = ["sent-session", "sent-login"];
    let run = |args: &[&str], domain: bool| {
        let mut command = std::process::Command::new(env!("CARGO_BIN_EXE_onepipeline"));
        command
            .args(args)
            .current_dir(&root)
            .env("ONEPIPELINE_RUNS_DIR", &runs)
            .env("XDG_CONFIG_HOME", root.join("xdg"))
            .env("ONEPIPELINE_LAUNCHER_SESSION", identity[0])
            .env("USER", identity[1])
            .env_remove("ONEHARNESS_DOMAIN")
            .env_remove("ONEPIPELINE_RELAY_SPOOL");
        if domain {
            command
                .env("ONEHARNESS_DOMAIN", "vault")
                .env("ONEPIPELINE_SEALED_CONFIG", &config);
        }
        let output = command.output().expect("the binary runs");
        assert!(output.status.success(), "{args:?}: {output:?}");
        String::from_utf8(output.stdout).expect("UTF-8")
    };
    // A raise's input, every string in it the caller's.
    let input_of = |dedup: &str, kind: &str| {
        let mut input = json!({"schema_version": 1, "dedup_key": dedup, "kind": kind,
            "title": format!("{dedup}-title"), "body": format!("{dedup}-body"),
            "priority": "low",
            "owner": {"session": format!("{dedup}-owner"), "run": null, "plan": null},
            "block": {"scope": "nothing"}, "approval": null});
        if kind == "question" {
            input["choices"] = json!([{"id": format!("{dedup}-choice"),
                "title": format!("{dedup}-choice-title"),
                "description": format!("{dedup}-choice-description")}]);
        }
        let path = root.join(format!("{dedup}.json"));
        std::fs::write(&path, input.to_string()).expect("the input");
        (path.display().to_string(), input)
    };
    let raise = |dedup: &str, kind: &str| {
        let (input, _) = input_of(dedup, kind);
        let said: Value =
            serde_json::from_str(&run(&["human-items", "raise", "--input", &input], false))
                .expect("the receipt");
        said["item"]["item"]["id"]
            .as_str()
            .expect("its id")
            .to_owned()
    };
    let (answered, chosen, batched, dismissed, completed) = (
        raise("sent-asked", "question"),
        raise("sent-chosen", "question"),
        raise("sent-batched", "question"),
        raise("sent-dismissed", "question"),
        raise("sent-completed", "task"),
    );
    let batch = root.join("batch.json");
    let batched_input = json!({"answers": [{"id": batched, "text": "sent-batch-text"}]});
    std::fs::write(&batch, batched_input.to_string()).expect("the batch");
    let batch = batch.display().to_string();
    let (raised, raised_input) = input_of("sent-raised", "question");
    let null = Value::Null;
    // Each write, and the input file it reads, whose every key and value is the
    // caller's too.
    let writes: Vec<(Vec<&str>, &Value)> = vec![
        (
            vec!["human-items", "raise", "--input", &raised],
            &raised_input,
        ),
        (
            vec![
                "human-items",
                "answer",
                &answered,
                "--text",
                "sent-answer-text",
            ],
            &null,
        ),
        (
            vec![
                "human-items",
                "answer",
                &chosen,
                "--choice",
                "sent-chosen-choice",
            ],
            &null,
        ),
        (
            vec!["human-items", "answer-batch", "--input", &batch],
            &batched_input,
        ),
        (
            vec![
                "human-items",
                "dismiss",
                &dismissed,
                "--reason",
                "sent-dismiss-reason",
            ],
            &null,
        ),
        (
            vec![
                "human-items",
                "note",
                &dismissed,
                "--text",
                "sent-note-text",
            ],
            &null,
        ),
        (vec!["human-items", "complete", &completed], &null),
        (vec!["human-items", "reopen", &completed], &null),
    ];
    for (n, (args, input)) in writes.iter().enumerate() {
        let before = reply_export::stores(std::slice::from_ref(&runs));
        run(args, true);
        let after = reply_export::stores(std::slice::from_ref(&runs));
        let exported: Value = serde_json::from_str(
            &std::fs::read_to_string(checks.join(format!("{n}.json")))
                .expect("the write was checked"),
        )
        .expect("the export request");
        assert_eq!(exported["kind"], "reply", "{exported}");
        let content = &exported["content"];
        let shape = if args[1] == "answer-batch" {
            "actions"
        } else {
            "action"
        };
        assert!(content.get(shape).is_some(), "{args:?} exported {content}");
        // Every caller-supplied string: the values its arguments name (the verb
        // and the flags' own names are the command line's grammar, which no
        // value carries), its input file's keys and values, and its identity.
        let mut caller = reply_export::strings(input);
        caller.extend(
            args[2..]
                .iter()
                .filter(|arg| !arg.starts_with("--"))
                .map(|arg| (*arg).to_owned()),
        );
        caller.extend(identity.map(str::to_owned));
        // The input file's path is where the caller's value was read from, not a
        // value of it.
        if !input.is_null() {
            caller.remove(args[3]);
        }
        let written = reply_export::written(&before, &after);
        assert!(!written.is_empty(), "{args:?} appended nothing");
        let escaped = reply_export::uncarried(&caller, content, &written);
        assert!(
            escaped.is_empty(),
            "{args:?} appended caller-supplied strings its export never carried: {escaped:?}"
        );
        // And by its marked tokens, which a value split across a stored record's
        // lines still shows: every one the write brought into the store, its
        // export carried.
        let carried = reply_export::tokens(&content.to_string());
        let held: BTreeSet<String> = reply_export::appended(&before, &after)
            .into_keys()
            .collect();
        assert!(
            held.is_subset(&carried),
            "{args:?} appended {:?}, which its export never carried",
            held.difference(&carried).collect::<Vec<_>>()
        );
    }
    let _ = std::fs::remove_dir_all(&root);
}

/// A plan's outputs: the `plan_outputs` block reconciled against the registration's key and
/// refusal, the `plan outputs` and `plan review` command lines, the record kinds the library
/// declares, the SDK's functions, and its public types — every key the block's example names a
/// member they carry under that name.
///
/// `tests/e2e/plan_outputs.rs` and `tests/e2e/plan_review.rs` drive the verbs through the real
/// binary over a real store.
#[test]
fn the_plan_outputs_are_what_the_contract_names() {
    use onepipeline::templates::{
        PlanOutputState, PlanOutputVoidReason, PlanOutputs, Role, TemplateOptions, PLAN_OUTPUT_KEY,
        REFERENCE_PREFIX, REGISTRATION_FILE, REGISTRATION_KEY, RULE_PLAN_OUTPUT_ROLE,
    };
    let block: Value = serde_json::from_str(&fenced_block_naming(
        "json",
        "\"registration_key\": \"plan_output\"",
    ))
    .expect("the plan-outputs block is JSON");
    let block = &block["plan_outputs"];
    assert_eq!(block["registration_key"].as_str(), Some(PLAN_OUTPUT_KEY));
    assert_eq!(block["refusal"].as_str(), Some(RULE_PLAN_OUTPUT_ROLE));
    assert_eq!(block["admitted_role"], json!(Role::Document));
    assert_eq!(block["reference_prefix"].as_str(), Some(REFERENCE_PREFIX));
    for spelled in [RULE_PLAN_OUTPUT_ROLE, "plan-changed", "document"] {
        assert!(
            backticked().contains(spelled),
            "the contract's prose no longer spells `{spelled}`"
        );
    }

    // The registration: the key is optional and `false` where left out, admitted on a
    // role-`document` name and refused by name on every other role.
    let templates: Value =
        serde_json::from_str(&fenced_block_naming("json", "\"task_templates\": {"))
            .expect("the task-template block is JSON");
    assert_eq!(
        templates["task_templates"]["registration"]["optional_entry_keys"],
        json!({PLAN_OUTPUT_KEY: block["registration_default"]})
    );
    let root = std::env::temp_dir().join(format!(
        "onepipeline-contract-plan-outputs-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("a scratch root");
    let options = TemplateOptions {
        template_root: Some(root.clone()),
        working_dir: root.clone(),
        ..TemplateOptions::default()
    };
    let registered = |role: &str, marked: Option<bool>| {
        let key = marked.map_or(String::new(), |marked| {
            format!("    {PLAN_OUTPUT_KEY}: {marked}\n")
        });
        std::fs::write(
            root.join(REGISTRATION_FILE),
            format!(
                "{REGISTRATION_KEY}: 1\ntemplates:\n  probe:\n    role: {role}\n    \
                 description: probe\n{key}"
            ),
        )
        .expect("the probe registration is written");
        onepipeline::verbs::template_list(&options)
    };
    for (marked, listed) in [
        (None, block["registration_default"].clone()),
        (Some(true), json!(true)),
    ] {
        let list = registered("document", marked).expect("a document may be a plan output");
        assert_eq!(json!(list.templates[1].plan_output), listed, "{marked:?}");
    }
    for role in [Role::Task, Role::Project] {
        let refused = registered(role.as_str(), Some(true))
            .expect_err("only a document may be a plan output");
        assert!(
            refused.to_string().contains("template `probe`")
                && refused.to_string().contains(RULE_PLAN_OUTPUT_ROLE),
            "{refused}"
        );
    }
    // A host registering no output answers an empty listing, the store never asked.
    let listed = onepipeline::verbs::plan_outputs("plans:anything", &TemplateOptions::default())
        .expect("no root registers no output");
    assert_eq!(
        serde_json::to_value(&listed).expect("it serialises"),
        json!({"project": "plans:anything", "outputs": []})
    );
    let _ = std::fs::remove_dir_all(&root);

    // The SDK's two functions, as the contract types them.
    let _: fn(&str, &TemplateOptions) -> onepipeline::error::Result<PlanOutputs> =
        onepipeline::verbs::plan_outputs;
    let _: fn(&str, &TemplateOptions, &[&str], &str) -> onepipeline::error::Result<PlanOutputs> =
        onepipeline::verbs::plan_outputs_under;
    assert_eq!(
        block["sdk"]["functions"],
        json!(["plan_outputs", "plan_outputs_under"])
    );
    // The module and the types the block names are the ones the SDK returns.
    let types = [
        std::any::type_name::<PlanOutputs>(),
        std::any::type_name::<onepipeline::templates::PlanOutput>(),
        std::any::type_name::<onepipeline::templates::PlanOutputAttestation>(),
        std::any::type_name::<PlanOutputState>(),
        std::any::type_name::<PlanOutputVoidReason>(),
    ];
    let module = block["sdk"]["module"].as_str().expect("the module");
    let named: Vec<String> = types
        .iter()
        .map(|path| {
            path.strip_prefix(module)
                .and_then(|rest| rest.strip_prefix("::"))
                .unwrap_or_else(|| panic!("{path} is not in {module}"))
                .to_owned()
        })
        .collect();
    assert_eq!(json!(named), block["sdk"]["types"]);
    // A bar is held to at least one kind: the SDK's list may not be empty, as the verb's
    // `--bar` may not come without a `--kind`.
    let kindless = onepipeline::verbs::plan_outputs_under(
        "plans:anything",
        &TemplateOptions::default(),
        &[],
        "sha256:the-bar",
    )
    .expect_err("a bar with no kind is refused");
    assert!(kindless.to_string().contains("--kind"), "{kindless}");

    // The JSON: the example's keys at every level are the block's, and each is a member the
    // public types carry under that name — they serialise every member under its own name, the
    // binding below naming each one and nothing else. `tests/e2e/plan_outputs.rs` holds the
    // binary's whole answer over a real store to exactly these keys.
    let example = &block["example"];
    let keys = |value: &Value| -> Value {
        json!(value
            .as_object()
            .expect("an object")
            .keys()
            .cloned()
            .collect::<Vec<_>>())
    };
    assert_eq!(keys(example), block["keys"]);
    assert_eq!(keys(&example["outputs"][0]), block["output_keys"]);
    assert_eq!(
        keys(&example["outputs"][0]["attestations"][0]),
        block["attestation_keys"]
    );
    assert_eq!(
        keys(&serde_json::to_value(&listed).expect("it serialises")),
        block["keys"]
    );
    // Every member, bound by name: a member renamed or removed fails to compile here.
    let PlanOutputs {
        project, outputs, ..
    } = &listed;
    for onepipeline::templates::PlanOutput {
        id,
        title,
        template,
        description,
        template_digest,
        url,
        path,
        attestations,
        ..
    } in outputs
    {
        for onepipeline::templates::PlanOutputAttestation {
            kind,
            by,
            at,
            state,
            reason,
            ..
        } in attestations
        {
            let _ = (kind, by, at, state, reason);
        }
        let _ = (id, title, template, description, template_digest, url, path);
    }
    let _ = project;
    let members = [
        "project",
        "outputs",
        "id",
        "title",
        "template",
        "description",
        "template_digest",
        "url",
        "path",
        "attestations",
        "kind",
        "by",
        "at",
        "state",
        "reason",
    ];
    let named: Vec<Value> = [
        &block["keys"],
        &block["output_keys"],
        &block["attestation_keys"],
    ]
    .into_iter()
    .flat_map(|keys| keys.as_array().expect("keys").clone())
    .collect();
    assert_eq!(json!(named), json!(members));
    assert_eq!(
        block["states"],
        json!([PlanOutputState::Valid, PlanOutputState::Void])
    );
    assert_eq!(
        block["reasons"],
        json!([
            PlanOutputVoidReason::ContentMoved,
            PlanOutputVoidReason::BarMoved,
            PlanOutputVoidReason::PlanChanged,
            PlanOutputVoidReason::ImagesUnbound
        ])
    );
    assert_eq!(
        block["exits"],
        json!({"listed": EXIT_SUCCESS, "not_read": EXIT_REFUSED})
    );

    // The command lines: `plan outputs` takes exactly the block's flags, `--kind` and `--bar`
    // together or not at all, and `plan review` takes `--without-outputs`.
    let cli = Cli::command();
    let plan = cli.find_subcommand("plan").expect("`plan` is a verb");
    let outputs = plan
        .find_subcommand("outputs")
        .expect("`plan outputs` is a verb");
    let flags: BTreeSet<String> = outputs
        .get_arguments()
        .filter_map(|argument| argument.get_long().map(|long| format!("--{long}")))
        .filter(|flag| flag != "--help")
        .collect();
    let stated: BTreeSet<String> = block["flags"]
        .as_array()
        .expect("the flags")
        .iter()
        .map(|flag| flag.as_str().expect("a flag").to_owned())
        .collect();
    assert_eq!(flags, stated);
    for lone in [["--kind", "plan-review"], ["--bar", "sha256:the-bar"]] {
        let mut args = vec!["onepipeline", "plan", "outputs", "plans:notes"];
        args.extend(lone);
        assert!(
            Cli::try_parse_from(&args).is_err(),
            "{lone:?} is taken without its pair"
        );
    }
    // `--kind` repeats, so one listing checks several kinds.
    let repeated = Cli::try_parse_from([
        "onepipeline",
        "plan",
        "outputs",
        "plans:notes",
        "--kind",
        "plan-review",
        "--kind",
        "design-approval",
        "--bar",
        "sha256:the-bar",
    ]);
    assert!(repeated.is_ok(), "{repeated:?}");
    assert!(
        block["verb"]
            .as_str()
            .is_some_and(|verb| verb.contains("--kind <KIND>...")),
        "the contract does not say `--kind` repeats"
    );
    let review = plan
        .find_subcommand("review")
        .expect("`plan review` is a verb");
    assert!(
        review.get_arguments().any(|argument| argument
            .get_long()
            .map(|long| format!("--{long}"))
            .as_deref()
            == block["review_flag"].as_str()),
        "`plan review` takes no {}",
        block["review_flag"]
    );

    // The record kinds a review names, as the library declares them, in both blocks.
    assert_eq!(
        block["review_record_kinds"],
        json!(onepipeline::filter::PLAN_EDIT_HOOK_RECORD_KINDS)
    );
    let generic: Value = serde_json::from_str(&fenced_block_naming("json", "generic_primitives"))
        .expect("the block is JSON");
    assert_eq!(
        generic["generic_primitives"]["plan_edit_hook_record_kinds"],
        block["review_record_kinds"]
    );
}

#[test]
fn drop_closure_is_an_optional_boolean_defaulting_to_publication_preservation() {
    assert!(CONTRACT.contains("`close_change_request` defaults to false and is omitted when false"));
    assert!(CONTRACT.contains(
        "An engine older than this release refuses an envelope naming `close_change_request`"
    ));
    assert_eq!(
        divergence_block("188.")["drop"]["close_change_request"]["default"],
        false
    );
    let schema: Value =
        serde_json::from_str(include_str!("../schemas/reply-envelope-v4.schema.json"))
            .expect("v4 schema");
    let field = &schema["$defs"]["Command"]["properties"]["close_change_request"];
    assert_eq!(field["type"], "boolean");
    assert_eq!(
        field["default"],
        divergence_block("188.")["drop"]["close_change_request"]["default"]
    );
    let bare = json!({"op": "drop", "id": "draft", "dependents": "detach"});
    for close in [None, Some(false), Some(true)] {
        let mut wire = bare.clone();
        if let Some(close) = close {
            wire["close_change_request"] = json!(close);
        }
        let command: Edit = serde_json::from_value(wire.clone()).expect("a drop");
        assert!(
            matches!(command, Edit::Drop { close_change_request, .. } if close_change_request == close.unwrap_or(false))
        );
        if close != Some(true) {
            wire = bare.clone();
        }
        assert_eq!(serde_json::to_value(command).expect("round trip"), wire);
    }
    for invalid in [json!(null), json!("true"), json!(1)] {
        let mut wire = bare.clone();
        wire["close_change_request"] = invalid;
        assert!(serde_json::from_value::<Edit>(wire).is_err());
    }
}

/// The retained driver record supplements the approved legacy example without changing it.
#[test]
fn the_retained_driver_record_is_admitted_by_the_journal_contract() {
    let entry = divergence_block("190.");
    let previous = entry["driver"].clone();
    let payload = serde_json::json!({"previous": previous});
    onepipeline::payload::registry()
        .check(
            &onepipeline::payload::schema_of(onepipeline::event::PipelineKind::DriverTakenOver),
            &payload,
        )
        .expect("the released identity is a journal claim");
    assert_eq!(entry["driver"]["record_version"], 1);
    assert_eq!(entry["driver"]["released"], true);
}

#[test]
fn reparent_consumes_is_an_optional_target_map_omitted_when_empty() {
    assert!(CONTRACT.contains("**`reparent` takes an optional `consumes`**"));
    assert!(CONTRACT.contains("defaulting to empty and omitted when empty"));
    let ruled = divergence_block("192.");
    assert_eq!(ruled["reparent"]["consumes"]["default"], json!({}));
    for schema in [
        include_str!("../schemas/reply-envelope-v4.schema.json"),
        include_str!("../schemas/planner-channel.json"),
    ] {
        let schema: Value = serde_json::from_str(schema).expect("a schema");
        let v4 = schema["schemas"]
            .as_array()
            .and_then(|schemas| {
                schemas
                    .iter()
                    .find(|entry| entry["id"] == "agent.reply-envelope@4")
            })
            .map_or(&schema, |entry| &entry["schema"]);
        let field = &v4["$defs"]["Command"]["properties"]["consumes"];
        assert_eq!(field["type"], "object", "{v4}");
        assert_eq!(field["additionalProperties"]["type"], "string", "{v4}");
        assert!(
            !v4["$defs"]["Command"]["required"]
                .as_array()
                .expect("required")
                .contains(&json!("consumes")),
            "consumes must stay optional"
        );
    }
    // The layout's registered v4 document admits an envelope with it and one without.
    let registry = onepipeline::channel::layout::registry();
    let v4 = onemessagebus::SchemaId::literal("agent", "reply-envelope", 4);
    for command in [
        json!({"op": "reparent", "id": "held", "deps": ["gate"]}),
        json!({"op": "reparent", "id": "held", "deps": ["gate", "repair"],
            "consumes": ruled["reparent"]["consumes"]["example"]}),
    ] {
        registry
            .check(&v4, &json!({"version": 4, "commands": [command]}))
            .unwrap_or_else(|why| panic!("{command} is refused by the v4 document: {why}"));
    }
    // Absent, it reads as empty and is written back absent: the reparent it always was.
    let bare = json!({"op": "reparent", "id": "held", "deps": ["gate"]});
    let command: Edit = serde_json::from_value(bare.clone()).expect("a reparent");
    assert!(matches!(&command, Edit::Reparent { consumes, .. } if consumes.is_empty()));
    assert_eq!(serde_json::to_value(command).expect("round trip"), bare);
    // Stated, it round-trips as the node's own `consumes` shape.
    let stated = json!({"op": "reparent", "id": "held", "deps": ["gate", "repair"],
        "consumes": ruled["reparent"]["consumes"]["example"]});
    let command: Edit = serde_json::from_value(stated.clone()).expect("a reparent");
    assert!(matches!(&command, Edit::Reparent { consumes, .. }
        if consumes.get("repair").map(ToString::to_string).as_deref() == Some("crate")));
    assert_eq!(serde_json::to_value(command).expect("round trip"), stated);
    for invalid in [json!(null), json!(["crate"]), json!({"repair": 1})] {
        let mut wire = bare.clone();
        wire["consumes"] = invalid;
        assert!(serde_json::from_value::<Edit>(wire).is_err());
    }
}
