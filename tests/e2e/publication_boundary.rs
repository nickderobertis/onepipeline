//! The repository publication boundary: a plan spanning a private and a public
//! repository, where private work reaches the public one only through an export edge.
//!
//! Every journey drives the compiled binary over a real plan store and the linked
//! `onevcs` against real origins on disk. Which repository is public is the operator's
//! statement — a version-4 rules file's `visibility:` — because the host's own answer is
//! a GitHub read nothing here may make; the private one is a synthetic `owner/service`,
//! the public one a synthetic `owner/library`.

// llmlint: ignore-file[e2e_not_mocked] the repository side is not substituted at all:
// `onevcs` is the library this crate links, driving real git against bare origins on disk,
// and `gh` stands in at that library's own `ONEVCS_GH` override only so that nothing here
// reaches GitHub. `oneagentgraph` is the one double, because what these journeys are about
// is the engine's scheduling, loading and closeout around a turn, and a real turn is paid.

// llmlint: ignore-file[expensive_tests_stay_behind_their_own_edge] each journey cuts real
// branches through the linked `onevcs` over real git, and what it exercises is `boundary`,
// `graph`, `taskgraph`, `edits`, `engine` and `lifecycle` together, which any change under
// `src/` can move, so a project edged narrower than the crate would drop them out of
// `nx affected` for the very changes they exist to catch.

use serde_json::{json, Value};

use crate::harness::{double, lifecycle, plan_of, Repository, World, REFUSED};
use crate::mixed_world_support::declare_replacement;
pub(crate) use crate::mixed_world_support::{declare_visibility, mixed_world};

/// The contract's own boundary block, which the journeys hold what the engine emits to.
fn contract_block() -> Value {
    let contract = include_str!("../../docs/contract.md");
    let mut inside = false;
    let mut block = String::new();
    for line in contract.lines() {
        if !inside && line.trim_end() == "```json" {
            inside = true;
            block.clear();
        } else if inside && line.trim_end() == "```" {
            inside = false;
            if block.contains("\"boundary_plan\"") {
                return serde_json::from_str(&block).expect("the boundary block is JSON");
            }
        } else if inside {
            block.push_str(line);
            block.push('\n');
        }
    }
    panic!("docs/contract.md has no boundary block")
}

/// The exit code the contract's block gives `validate-envelope`'s `verdict`.
fn exit_for(verdict: &str) -> i32 {
    contract_block()["validate_envelope_exits"][verdict]
        .as_i64()
        .and_then(|code| i32::try_from(code).ok())
        .unwrap_or_else(|| panic!("the contract names no exit for {verdict}"))
}

/// What `plan check` exits with when the plan carries refusals.
const HAS_REFUSALS: i32 = 1;

/// A private producer: a lifecycle node in `service` that keeps its branch.
pub(crate) fn producer(id: &str, deps: &[&str]) -> Value {
    let mut node = lifecycle(id, deps);
    node["publish"] = json!("preserve");
    node
}

/// A public lifecycle node in `library`.
pub(crate) fn public(id: &str, deps: &[&str]) -> Value {
    let mut node = lifecycle(id, deps);
    node["repo"] = json!("library");
    node
}

/// One export edge.
pub(crate) fn edge(from: &str, to: &str) -> Value {
    json!({
        "from": from,
        "to": to,
        "source_directory": "examples/generic",
        "target_directory": "examples",
    })
}

/// A plan of `nodes` carrying `edges`.
pub(crate) fn mixed_plan(name: &str, nodes: Vec<Value>, edges: Vec<Value>) -> Value {
    let mut plan = plan_of(name, nodes);
    if !edges.is_empty() {
        plan["export_edges"] = Value::Array(edges);
    }
    plan
}

/// The one engine refusal `plan check --json` reports for `plan`.
fn refused_by_check(world: &World, name: &str, plan: &Value) -> String {
    let project = world.plan(name, plan);
    let checked = world.run(&["plan", "check", &project, "--json"]);
    checked.exited(HAS_REFUSALS);
    let answered: Value = serde_json::from_str(checked.stdout.trim()).expect("one JSON object");
    let refusals: Vec<&Value> = answered["refusals"]
        .as_array()
        .expect("a refusals list")
        .iter()
        .filter(|refusal| refusal["source"] == json!("engine"))
        .collect();
    assert_eq!(refusals.len(), 1, "{answered}");
    // A boundary refusal is about no node by name: neither its sentence nor the node it
    // reports names one, since the ids it concerns are private or may carry a term.
    assert!(
        refusals[0]["node"].is_null(),
        "a boundary refusal reports the node it is about: {answered}"
    );
    let reason = refusals[0]["reason"].as_str().expect("a reason").to_owned();
    let ids: Vec<&str> = plan["tasks"]
        .as_array()
        .expect("the plan's nodes")
        .iter()
        .filter_map(|node| node["id"].as_str())
        .collect();
    names_none(world, &reason, &ids);
    reason
}

/// Assert `reason` names none of `ids`, beyond the guidance every refusal carries — whose
/// own words name the `generalize` step — and say it again for what it does name.
fn names_none(world: &World, reason: &str, ids: &[&str]) {
    let said = reason.replace(&guidance(world), "");
    for id in ids {
        assert!(
            !mentions(&said, id),
            "a boundary refusal names node {id:?}:\n{reason}"
        );
    }
}

/// The guidance summary, as the host reads it from `onepipeline boundary guidance`.
fn guidance(world: &World) -> String {
    let printed = world.run(&["boundary", "guidance", "--json"]);
    printed.exited(0);
    let guidance: Value = serde_json::from_str(printed.stdout.trim()).expect("one JSON object");
    let steps: Vec<&str> = guidance["steps"]
        .as_array()
        .expect("steps")
        .iter()
        .map(|step| step["step"].as_str().expect("a step name"))
        .collect();
    assert_eq!(steps, ["generalize", "preserve", "export", "consume"]);
    guidance["summary"].as_str().expect("a summary").to_owned()
}

/// What the guidance never advises: switching screening off, or splitting the work into
/// plans that do not depend on each other.
const NEVER_ADVISED: [&str; 7] = [
    "disable",
    "turn off",
    "skip screening",
    "separate plan",
    "disconnected",
    "two plans",
    "classification setting",
];

#[test]
fn the_guidance_coordinates_one_private_plan_by_each_tasks_own_visibility() {
    let world = World::new("boundary-guidance");
    let printed = world.run(&["boundary", "guidance", "--json"]);
    printed.exited(0);
    let guidance: Value = serde_json::from_str(printed.stdout.trim()).expect("one JSON object");
    assert_eq!(
        guidance["schema_version"],
        contract_block()["boundary_guidance_schema_version"]
    );
    let coordination: Vec<&str> = guidance["coordination"]
        .as_array()
        .expect("coordination lines")
        .iter()
        .map(|line| line.as_str().expect("a line"))
        .collect();
    let said = coordination.join("\n");
    // Each task's own visibility, and nothing to set on the plan for it.
    assert!(said.contains("Visibility belongs to each task"), "{said}");
    assert!(said.contains("the plan sets no visibility"), "{said}");
    assert!(said.contains("no setting or metadata key"), "{said}");
    // One private canonical home keeping the whole graph, the export dependency included.
    assert!(
        said.contains("canonical board home stays private"),
        "{said}"
    );
    assert!(said.contains("the export dependency"), "{said}");
    // A neutral projection, with nothing private back.
    assert!(said.contains("no private dependency, backlink"), "{said}");
    assert!(said.contains("Screening stays on"), "{said}");

    // The example: a private preserved producer and a public consumer, synthetic names only,
    // joined by the project's `onepipeline.export_edges` entry with all four of its fields.
    let example = &guidance["example"];
    assert_eq!(
        example["tasks"],
        json!([
            {"id": "generic-example-producer", "visibility": "private", "publish": "preserve"},
            {"id": "generic-example-consumer", "visibility": "public"},
        ])
    );
    let edge = example["export_edges"][0]
        .as_object()
        .expect("an export edge");
    assert_eq!(
        edge.keys()
            .map(String::as_str)
            .collect::<std::collections::BTreeSet<_>>(),
        ["from", "source_directory", "target_directory", "to"].into()
    );
    assert_eq!(
        example["projection"],
        json!({
            "task": "generic-example-consumer",
            "visibility": "public",
            "dependencies": [],
            "backlinks": [],
        })
    );
    let consume = guidance["steps"][3]["text"]
        .as_str()
        .expect("the consume step");
    assert!(
        consume.contains(
            "`onepipeline.export_edges` — `{from, to, source_directory, target_directory}`"
        ),
        "{consume}"
    );
    assert!(
        guidance["producer"][0].as_str().is_some_and(|line| line
            .contains("outside the edge's `source_directory`")
            && line.contains("refuses the export")),
        "{guidance}"
    );

    // The prose says the same, as a person reads it.
    let prose = world.run(&["boundary", "guidance"]);
    prose
        .exited(0)
        .out_has(guidance["summary"].as_str().expect("a summary"))
        .out_has("Coordination:")
        .out_has("One private coordinating plan (synthetic names):")
        .out_has("generic-example-producer   visibility: private   publish: \"preserve\"")
        .out_has("generic-example-consumer   visibility: public")
        .out_has("onepipeline.export_edges:")
        .out_has("source_directory: examples/generic  target_directory: examples")
        .out_has("dependencies: none, backlinks: none")
        .out_has("a change anywhere else refuses the export")
        .out_has("`<host prefix>export/<opaque id>`");
    for text in [prose.stdout.to_lowercase(), printed.stdout.to_lowercase()] {
        for never in NEVER_ADVISED {
            assert!(
                !text.contains(never),
                "the guidance advises {never:?}:\n{text}"
            );
        }
    }
}

#[test]
fn an_ordinary_private_to_public_dependency_is_refused_at_load_carrying_the_hosts_guidance() {
    let (world, _, _) = mixed_world("boundary-load");
    let advice = guidance(&world);
    // The same guidance as prose, as a person reads it: the summary a refusal carries, and
    // what a producer is held to.
    let prose = world.run(&["boundary", "guidance"]);
    prose.exited(0).out_has(&advice).out_has("A producer:");
    assert!(
        prose.stdout.contains("`<host prefix>export/<opaque id>`"),
        "{}",
        prose.stdout
    );

    let reason = refused_by_check(
        &world,
        "ordinary",
        &mixed_plan(
            "ordinary",
            vec![lifecycle("inner", &[]), public("outer", &["inner"])],
            vec![],
        ),
    );
    assert!(reason.contains("ordinary dependency"), "{reason}");
    assert!(
        reason.contains(&advice),
        "the refusal does not carry the guidance the host renders:\n{reason}"
    );
    names_none(&world, &reason, &["inner", "outer"]);
    // A private producer that keeps its work, depended on with no export edge, is the
    // same ordinary dependency, refused in the same neutral words.
    let reason = refused_by_check(
        &world,
        "unexported",
        &mixed_plan(
            "unexported",
            vec![
                producer("generalize", &[]),
                public("examples", &["generalize"]),
            ],
            vec![],
        ),
    );
    assert!(reason.contains("ordinary dependency"), "{reason}");
    names_none(&world, &reason, &["generalize", "examples"]);

    // The same refusal stops a launch before anything is dispatched.
    let project = world.plan(
        "ordinary-start",
        &mixed_plan(
            "ordinary-start",
            vec![lifecycle("inner", &[]), public("outer", &["inner"])],
            vec![],
        ),
    );
    world
        .run(&["start", &project, "--attach"])
        .exited(REFUSED)
        .err_has("ordinary dependency")
        .err_lacks("inner")
        .err_lacks("outer");
    assert!(
        !world
            .runs
            .join("ordinary-start")
            .join("events.jsonl")
            .is_file(),
        "a refused plan started a run"
    );

    // Single-visibility plans of the same shape load exactly as they always did.
    for (name, repo) in [("all-private", "service"), ("all-public", "library")] {
        let mut first = lifecycle("first", &[]);
        first["repo"] = json!(repo);
        let mut second = lifecycle("second", &["first"]);
        second["repo"] = json!(repo);
        let project = world.plan(name, &mixed_plan(name, vec![first, second], vec![]));
        world.run(&["plan", "check", &project]).exited(0);
    }
}

#[test]
fn every_malformed_export_edge_and_alternate_private_context_is_refused_at_load() {
    let (world, _, _) = mixed_world("boundary-edges");
    let advice = guidance(&world);
    let consumer = || public("examples", &["generalize"]);
    let mut pinned = consumer();
    pinned["base_branch"] = json!("topic");
    let cases: Vec<(&str, Vec<Value>, Vec<Value>, &str)> = vec![
        (
            "dangling",
            vec![producer("generalize", &[]), consumer()],
            vec![edge("generalize", "elsewhere")],
            "dangling",
        ),
        (
            "duplicate",
            vec![producer("generalize", &[]), consumer()],
            vec![
                edge("generalize", "examples"),
                edge("generalize", "examples"),
            ],
            "declared twice",
        ),
        (
            "ambiguous",
            vec![
                producer("generalize", &[]),
                producer("second", &[]),
                public("examples", &["generalize", "second"]),
            ],
            vec![edge("generalize", "examples"), edge("second", "examples")],
            "ambiguous",
        ),
        (
            "disagreeing",
            vec![producer("generalize", &[]), public("examples", &[])],
            vec![edge("generalize", "examples")],
            "disagree",
        ),
        (
            "landing-producer",
            vec![lifecycle("generalize", &[]), consumer()],
            vec![edge("generalize", "examples")],
            "export producer must be",
        ),
        (
            "private-consumer",
            vec![
                producer("generalize", &[]),
                lifecycle("examples", &["generalize"]),
            ],
            vec![edge("generalize", "examples")],
            "export consumer must be a public",
        ),
        (
            "alternate-dependency",
            vec![
                producer("generalize", &[]),
                lifecycle("other", &[]),
                public("examples", &["generalize", "other"]),
            ],
            vec![edge("generalize", "examples")],
            "alternate private context",
        ),
        (
            "alternate-base",
            vec![producer("generalize", &[]), pinned],
            vec![edge("generalize", "examples")],
            "alternate private context",
        ),
        (
            "authored-branch",
            vec![producer("generalize", &[]), {
                let mut pinned = consumer();
                pinned["branch"] = json!("topic");
                pinned
            }],
            vec![edge("generalize", "examples")],
            "alternate private context",
        ),
        (
            "authored-resume",
            vec![producer("generalize", &[]), {
                let mut resumed = consumer();
                resumed["resume"] = json!({"branch": "topic"});
                resumed
            }],
            vec![edge("generalize", "examples")],
            "alternate private context",
        ),
        (
            "outside-directory",
            vec![producer("generalize", &[]), consumer()],
            vec![json!({
                "from": "generalize",
                "to": "examples",
                "source_directory": "../elsewhere",
                "target_directory": "examples",
            })],
            "normalized",
        ),
    ];
    for (name, nodes, edges, expected) in cases {
        let ids: Vec<String> = nodes
            .iter()
            .map(|node| node["id"].as_str().expect("an id").to_owned())
            .collect();
        let reason = refused_by_check(&world, name, &mixed_plan(name, nodes, edges));
        assert!(reason.contains(expected), "{name}: {reason}");
        assert!(reason.contains(&advice), "{name}: {reason}");
        names_none(
            &world,
            &reason,
            &ids.iter().map(String::as_str).collect::<Vec<_>>(),
        );
    }

    // And a consumer whose public fields or directories carry a private repository's
    // name is refused by the term check, over the run's own scope — each field on its own.
    let cited = "drawn from owner/service";
    let with = |field: &str, value: Value| {
        let mut named = consumer();
        named[field] = value;
        (named, edge("generalize", "examples"))
    };
    let mut renamed = consumer();
    renamed["id"] = json!("owner/service-examples");
    let mut aimed_from = edge("generalize", "examples");
    aimed_from["source_directory"] = json!("owner/service/generic");
    let mut aimed_to = edge("generalize", "examples");
    aimed_to["target_directory"] = json!("owner/service");
    let mut renamed_edge = edge("generalize", "owner/service-examples");
    renamed_edge["to"] = json!("owner/service-examples");
    for (name, (node, edge)) in [
        (
            "named-title",
            with("title", json!(format!("feat: examples {cited}"))),
        ),
        (
            "named-task",
            with(
                "task",
                json!(format!(
                    "## What\nExamples {cited}.\n\n## Acceptance criteria\n- shipped."
                )),
            ),
        ),
        (
            "named-body",
            with("body", json!(format!("Examples {cited}."))),
        ),
        (
            "named-amendment",
            with("amendment", json!(format!("Examples {cited}."))),
        ),
        (
            "named-context",
            with("context", json!(format!("Examples {cited}."))),
        ),
        ("named-id", (renamed, renamed_edge)),
        ("named-source", (consumer(), aimed_from)),
        ("named-target", (consumer(), aimed_to)),
    ] {
        let reason = refused_by_check(
            &world,
            name,
            &mixed_plan(name, vec![producer("generalize", &[]), node], vec![edge]),
        );
        assert!(reason.contains("must be neutral"), "{name}: {reason}");
        // A refusal repeats nothing it found, the consumer's own id included.
        assert!(
            !reason.contains("owner/service"),
            "{name}: a refusal repeated the private name it found:\n{reason}"
        );
        names_none(&world, &reason, &["generalize", "examples"]);
    }

    // The well-formed edge loads.
    let project = world.plan(
        "well-formed",
        &mixed_plan(
            "well-formed",
            vec![producer("generalize", &[]), consumer()],
            vec![edge("generalize", "examples")],
        ),
    );
    world.run(&["plan", "check", &project]).exited(0);
}

#[test]
fn a_live_edit_adding_an_ordinary_private_to_public_dependency_is_refused_before_it_commits() {
    let (world, _, _) = mixed_world("boundary-edit");
    world.script("inner.work", "private work\n");
    world.script("inner.wait", "hold");
    let project = world.plan(
        "edited",
        &mixed_plan("edited", vec![lifecycle("inner", &[])], vec![]),
    );
    world.run(&["start", &project, "--detach"]).exited(0);
    world.until("the private node to be in flight", |world| {
        !world.events_of("edited", "node-dispatched").is_empty()
    });

    let ordinary = json!({"version": 2, "commands": [
        {"op": "add", "node": public("outer", &["inner"])},
    ]})
    .to_string();
    refused_reply(&world, "edited", &ordinary)
        .err_has("ordinary dependency")
        .err_has("generalize -> preserve -> export -> consume")
        .err_lacks("inner")
        .err_lacks("outer");
    // A public node landing what a private producer kept, with no export edge, is refused
    // in the same neutral words rather than by the rule that names a kept dependency.
    let unexported = json!({"version": 2, "commands": [
        {"op": "add", "node": producer("keeper", &[])},
        {"op": "add", "node": public("lander", &["keeper"])},
    ]})
    .to_string();
    refused_reply(&world, "edited", &unexported)
        .err_has("ordinary dependency")
        .err_lacks("keeper")
        .err_lacks("lander");

    // A node naming no repository inherits the private side, so routing the same
    // dependency through one is refused too.
    let relayed = json!({"version": 2, "commands": [
        {"op": "add", "node": crate::harness::agent("relay", &["inner"])},
        {"op": "add", "node": public("outer", &["relay"])},
    ]})
    .to_string();
    refused_reply(&world, "edited", &relayed)
        .err_has("depends on a private node")
        .err_lacks("relay")
        .err_lacks("inner")
        .err_lacks("outer");
    assert!(
        world.events_of("edited", "edit-committed").is_empty(),
        "a refused edit was committed"
    );

    // A public node with no private dependency is an ordinary edit.
    let unrelated = json!({"version": 2, "commands": [
        {"op": "add", "node": public("outer", &[])},
    ]})
    .to_string();
    let applied = world.run_with_stdin(&["reply", "edited"], &unrelated);
    assert!(
        [0, onepipeline::error::EXIT_QUEUED].contains(&applied.code),
        "an ordinary edit was not taken: {}",
        applied.stderr
    );
    world.release("inner.go");
    world.until("the run to settle", |world| {
        world.run_file("edited", "result.json").is_file()
    });
}

/// The task prose every dispatch of a node was handed, read off the `--task` the
/// sibling's own launch carried — what its worker and its judge both read.
pub(crate) fn tasks_of(world: &World, node: &str) -> Vec<String> {
    let mine = format!("## What\nShip {node}.");
    world
        .invocations()
        .into_iter()
        .filter(|call| call["tool"] == "oneagentgraph")
        .filter_map(|call| crate::harness::task_handed(&call))
        .filter(|task| task.starts_with(&mine))
        .collect()
}

/// `git` in `dir`, answering its stdout trimmed.
pub(crate) fn git_out(world: &World, dir: &std::path::Path, args: &[&str]) -> String {
    crate::harness::git(world, dir, args).trim().to_owned()
}

/// One settled node of a run's `result.json`.
pub(crate) fn settled(world: &World, run: &str, node: &str) -> Value {
    let result = world.run_json(run, "result.json");
    result["nodes"]
        .as_array()
        .expect("nodes")
        .iter()
        .find(|settled| settled["id"] == node)
        .cloned()
        .unwrap_or_else(|| panic!("no node {node} in {result}\n{}", world.dump()))
}

/// A valid mixed plan: `generalize` keeps a generic example under `examples/generic`
/// in the private repository, and the public `examples` builds on its export.
pub(crate) fn exported_plan(name: &str) -> Value {
    mixed_plan(
        name,
        vec![
            producer("generalize", &[]),
            public("examples", &["generalize"]),
        ],
        vec![edge("generalize", "examples")],
    )
}

#[test]
fn malformed_opaque_patterns_refuse_plan_check_and_start_before_dispatch() {
    for (name, patterns) in [
        ("empty", vec![""]),
        ("parent", vec!["../*.jpg"]),
        ("backslash", vec![r"images\*.jpg"]),
        ("compile", vec!["["]),
        ("duplicate", vec!["*.jpg", "*.jpg"]),
    ] {
        let (world, _, _) = mixed_world(&format!("opaque-invalid-{name}"));
        assert!(onevcs::validate_accepted_opaque(
            &patterns
                .iter()
                .map(|value| (*value).to_owned())
                .collect::<Vec<_>>()
        )
        .is_err());
        let mut plan = exported_plan(name);
        plan["export_edges"][0]["accepted_opaque"] = json!(patterns);
        let project = world.plan(name, &plan);
        let checked = world.run(&["plan", "check", &project, "--json"]);
        checked.exited(HAS_REFUSALS);
        assert!(
            checked.stdout.contains("export_edges"),
            "{}",
            checked.stdout
        );
        assert!(
            checked.stdout.contains("export edge 1"),
            "{}",
            checked.stdout
        );
        let started = world.run(&["start", &project, "--attach"]);
        assert_ne!(started.code, 0);
        assert!(
            started.stderr.contains("export edge 1"),
            "{}",
            started.stderr
        );
        assert!(world
            .invocations()
            .iter()
            .all(|call| call["tool"] != "oneagentgraph"));
    }
}

/// Read Git blobs without a text conversion: these assertions cover every byte.
fn export_blob(world: &World, repo: &std::path::Path, revision: &str) -> Vec<u8> {
    let output = onepipeline_testfakes::profile::process::Command::new("git")
        .args(["show", revision])
        .current_dir(repo)
        .env("GIT_CONFIG_GLOBAL", world.gitconfig())
        .output()
        .expect("git reads the blob");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    output.stdout
}

/// All stored bytes, including binary LFS objects, sorted by relative path.
fn stored_bytes(root: &std::path::Path) -> Vec<(std::path::PathBuf, Vec<u8>)> {
    let mut files = Vec::new();
    let mut pending = vec![root.to_path_buf()];
    while let Some(directory) = pending.pop() {
        if !directory.exists() {
            continue;
        }
        for entry in std::fs::read_dir(directory).expect("read fixture store") {
            let entry = entry.expect("store entry");
            if entry.file_type().expect("entry type").is_dir() {
                pending.push(entry.path());
            } else {
                files.push((
                    entry.path().strip_prefix(root).unwrap().to_path_buf(),
                    std::fs::read(entry.path()).expect("read stored bytes"),
                ));
            }
        }
    }
    files.sort();
    files
}

/// Every Git object (packed or loose), ref and local or remote LFS object in
/// the public origin and its registered checkout. No consumer clone exists
/// before export: opening that session is itself forbidden on refusal.
fn public_stores(world: &World, public: &Repository) -> Value {
    json!([
        ([&public.origin, &public.checkout].map(|repo| json!({
            "objects": git_out(world, repo, &["cat-file", "--batch-all-objects", "--batch-check"]),
            "refs": git_out(world, repo, &["for-each-ref"]),
        }))),
        stored_bytes(&public.origin.join("lfs")),
        stored_bytes(&public.checkout.join(".git/lfs")),
    ])
}

/// Seed the producer's real repository with the shared carriers. Its turn adds
/// a separate note, preserving the fixture's bytes including trailing whitespace.
fn seed_export_samples(
    world: &World,
    private: &Repository,
    plant: Option<&onevcs_testing::export_fixtures::Plant>,
) -> Vec<(String, Vec<u8>)> {
    let samples = onevcs_testing::export_fixtures::sample_set(plant);
    let directory = private.checkout.join("examples/generic");
    std::fs::create_dir_all(&directory).unwrap();
    for (name, bytes) in &samples {
        std::fs::write(directory.join(name), bytes).unwrap();
    }
    world.script("generalize.work-at", "examples/generic/producer.md");
    world.script("generalize.work", "Evidence ready for the example.");
    if plant.is_some() {
        // A clean, tracked PNG sorts before every contaminated carrier. Its
        // format and bytes still come solely from the shared fixture module.
        let clean = onevcs_testing::export_fixtures::sample_set(None);
        let (_, bytes) = clean.iter().find(|(name, _)| name == "frame.png").unwrap();
        std::fs::write(directory.join("00-clean.png"), bytes).unwrap();
    }
    git_out(world, &private.checkout, &["add", "."]);
    git_out(
        world,
        &private.checkout,
        &["commit", "-m", "test: seed evidence"],
    );
    git_out(world, &private.checkout, &["push", "origin", "main"]);
    samples
}

fn track_export_samples(world: &World, public: &Repository) {
    std::fs::write(
        public.checkout.join(".gitattributes"),
        onevcs_testing::export_fixtures::lfs_attributes(),
    )
    .unwrap();
    git_out(world, &public.checkout, &["add", ".gitattributes"]);
    git_out(
        world,
        &public.checkout,
        &["commit", "-m", "test: track evidence"],
    );
    git_out(world, &public.checkout, &["push", "origin", "main"]);
    // Git LFS's standalone file transport writes into this fixture's bare
    // origin; the linked library must carry the endpoint into its session.
    git_out(
        world,
        &public.checkout,
        &[
            "config",
            "lfs.url",
            url::Url::from_file_path(&public.origin)
                .expect("the public origin is an absolute path")
                .as_str(),
        ],
    );
}

#[test]
fn an_export_edge_carries_every_sample_byte_without_lfs() {
    full_file_export(false);
}

#[test]
fn an_export_edge_publishes_lfs_pointers_and_their_objects() {
    full_file_export(true);
}

fn full_file_export(lfs: bool) {
    use onevcs_testing::export_fixtures::sample_opaque_patterns;
    use sha2::Digest;
    let (world, private, public) = mixed_world(if lfs { "export-lfs" } else { "export-bytes" });
    let samples = seed_export_samples(&world, &private, None);
    if lfs {
        track_export_samples(&world, &public);
    }
    let base = git_out(&world, &public.origin, &["rev-parse", "main"]);
    let mut plan = exported_plan("files");
    plan["export_edges"][0]["accepted_opaque"] = json!(sample_opaque_patterns());
    world.script("examples.work", "built on the evidence\n");
    world.script("examples.wait", "hold");
    let project = world.plan("files", &plan);
    let run = world.run(&["start", &project, "--detach"]);
    run.exited(0);
    world.until("the consumer to start on the export", |world| {
        !tasks_of(world, "examples").is_empty()
    });
    // The task appearing does not mean the journal holds its session yet: on a slow host the
    // driver's `session-opened` line lands after it.
    let mut opening = None;
    world.until("the consumer's session-opened to be journalled", |world| {
        opening = world
            .events_of("files", "session-opened")
            .into_iter()
            .find(|event| event["labels"]["node"] == "examples");
        opening.is_some()
    });
    let opening = opening.expect("the wait returns only once the consumer session opened");
    let worktree = std::path::PathBuf::from(opening["payload"]["worktree"].as_str().unwrap());
    assert_eq!(
        git_out(&world, &worktree, &["rev-parse", "HEAD"]),
        world.run_json("files", "exports.json")[0]["exported_head"]
            .as_str()
            .unwrap()
    );
    world.release("examples.go");
    world.until("the consumer to publish", |world| {
        world.run_file("files", "result.json").is_file()
    });
    let consumer = settled(&world, "files", "examples");
    assert_eq!(consumer["status"], "done", "{consumer}\n{}", world.dump());
    let record = world.run_json("files", "exports.json");
    assert_eq!(record.as_array().unwrap().len(), 1);
    assert_eq!(
        record[0]["accepted_opaque"],
        json!(sample_opaque_patterns())
    );
    let head = record[0]["exported_head"].as_str().unwrap();
    assert_eq!(
        git_out(
            &world,
            &public.checkout,
            &["rev-parse", &format!("{head}^")]
        ),
        base
    );
    assert_eq!(
        git_out(
            &world,
            &public.checkout,
            &["show", "-s", "--format=%s", head]
        ),
        "Add generic example fixtures"
    );
    let opened = world.events_of("files", "session-opened");
    let opened = opened
        .iter()
        .find(|event| event["labels"]["node"] == "examples")
        .unwrap();
    assert_eq!(opened["payload"]["branch"], record[0]["exported"]);
    for (name, bytes) in samples {
        let expected = if lfs && name != "notes.md" {
            let oid = format!("{:x}", sha2::Sha256::digest(&bytes));
            for store in [
                public.origin.join("lfs/objects"),
                public.checkout.join(".git/lfs/objects"),
            ] {
                let stored = stored_bytes(&store);
                assert!(
                    stored
                        .iter()
                        .any(|(path, content)| path.file_name().unwrap() == oid.as_str()
                            && content == &bytes),
                    "{name}: missing LFS object in {}",
                    store.display()
                );
            }
            format!(
                "version https://git-lfs.github.com/spec/v1\noid sha256:{oid}\nsize {}\n",
                bytes.len()
            )
            .into_bytes()
        } else {
            bytes
        };
        assert_eq!(
            export_blob(&world, &public.checkout, &format!("{head}:examples/{name}")),
            expected,
            "export {name}"
        );
        assert_eq!(
            export_blob(&world, &public.origin, &format!("main:examples/{name}")),
            expected,
            "published {name}"
        );
    }
    let mut surfaces = tasks_of(&world, "examples");
    surfaces.push(consumer.to_string());
    surfaces.extend(
        world
            .journal("files")
            .into_iter()
            .filter(|event| event["labels"]["node"] == "examples")
            .map(|event| event["payload"].to_string()),
    );
    surfaces.push(run.stdout);
    surfaces.push(run.stderr);
    surfaces.extend(
        world
            .store_tasks(&project)
            .into_iter()
            .filter(|task| task["item"]["metadata"]["onepipeline.id"] == "examples")
            .map(|task| task.to_string()),
    );
    surfaces.extend(world.changes_opened().iter().map(Value::to_string));
    for surface in surfaces {
        for pattern in sample_opaque_patterns() {
            assert!(
                !surface.contains(&pattern),
                "pattern {pattern} leaked: {surface}"
            );
        }
    }
}

#[test]
fn contaminated_carriers_refuse_without_writing_any_public_object() {
    use onevcs_testing::export_fixtures::{Carrier, Plant};
    for carrier in [
        Carrier::JpegExif,
        Carrier::ThreeMfMember,
        Carrier::GzipPayload,
    ] {
        refused_full_file_export(
            Some(Plant {
                term: "zephyrine".into(),
                carrier,
            }),
            false,
        );
    }
}

#[test]
fn an_undeclared_opaque_jpeg_refuses_without_writing_any_public_object() {
    refused_full_file_export(None, true);
}

fn refused_full_file_export(
    plant: Option<onevcs_testing::export_fixtures::Plant>,
    omit_jpeg: bool,
) {
    let (world, private, public) = mixed_world("export-files-refused");
    declare_terms(&world, &private, &["zephyrine"]);
    seed_export_samples(&world, &private, plant.as_ref());
    track_export_samples(&world, &public);
    let mut patterns = onevcs_testing::export_fixtures::sample_opaque_patterns();
    if omit_jpeg {
        patterns.retain(|pattern| pattern != "*.jpg");
    }
    let mut plan = exported_plan("refused-files");
    plan["export_edges"][0]["accepted_opaque"] = json!(patterns);
    let project = world.plan("refused-files", &plan);
    let before = public_stores(&world, &public);
    let run = world.run(&["start", &project, "--attach"]);
    assert_ne!(run.code, 0, "{}", world.dump());
    let consumer = settled(&world, "refused-files", "examples");
    assert_eq!(consumer["status"], "failed", "{consumer}");
    assert!(
        consumer.to_string().contains("infrastructure-failure"),
        "{consumer}"
    );
    let detail = detail_of(&world, "refused-files", "examples");
    let refusal = if omit_jpeg {
        "it carries a file whose contents cannot be checked"
    } else {
        "it carries a private term"
    };
    assert!(
        detail.contains(&format!(
            "the export is refused: {refusal}. Nothing was written to the public repository"
        )),
        "{detail}"
    );
    assert_eq!(public_stores(&world, &public), before);
    assert!(tasks_of(&world, "examples").is_empty());
    assert!(world
        .events_of("refused-files", "session-opened")
        .iter()
        .all(|event| event["labels"]["node"] != "examples"));
    let producer = settled(&world, "refused-files", "generalize");
    for output in [&run.stdout, &run.stderr] {
        for secret in ["zephyrine", "owner/service"] {
            assert!(!output.contains(secret), "{secret} leaked: {output}");
        }
    }
    // The private operator stream includes the producer's own settlement;
    // only lines for the public consumer must also omit its producer's branch.
    let mut surfaces = vec![consumer.to_string(), detail];
    surfaces.extend(
        run.stdout
            .lines()
            .chain(run.stderr.lines())
            .filter(|line| line.contains("graph:examples"))
            .map(str::to_owned),
    );
    surfaces.extend(
        world
            .journal("refused-files")
            .iter()
            .filter(|event| event["labels"]["node"] == "examples")
            .map(|event| event["payload"].to_string()),
    );
    for surface in surfaces {
        for secret in [
            "zephyrine",
            "owner/service",
            producer["branch"].as_str().unwrap(),
        ] {
            assert!(!surface.contains(secret), "{secret} leaked: {surface}");
        }
    }
}

#[test]
fn launch_export_declarations_are_refused_in_a_single_visibility_run() {
    let world = World::new("opaque-single-visibility");
    world.script("work.wait", "hold");
    let project = world.plan(
        "single-visibility",
        &plan_of(
            "single-visibility",
            vec![crate::harness::agent("work", &[])],
        ),
    );
    world.run(&["start", &project, "--detach"]).exited(0);
    world.until("the private task to wait", |world| {
        !world
            .events_of("single-visibility", "node-dispatched")
            .is_empty()
    });
    for field in ["export_edges", "accepted_opaque"] {
        let mut command = json!({"op": "amend", "id": "work", "text": "continue"});
        command[field] = json!([]);
        let envelope = json!({"version": 3, "author": "planner", "commands": [command]});
        world
            .run_with_stdin(&["reply", "single-visibility"], &envelope.to_string())
            .exited(REFUSED)
            .err_has("launch plan only");
        validated(&world, "single-visibility", &envelope)
            .exited(exit_for("refuse"))
            .err_has("launch plan only");
    }
    assert!(world
        .events_of("single-visibility", "edit-committed")
        .is_empty());
    world.release("work.go");
    world.until("the single-visibility run to settle", |world| {
        world.run_file("single-visibility", "result.json").is_file()
    });
    assert_eq!(
        settled(&world, "single-visibility", "work")["status"],
        "done"
    );
}

#[test]
fn every_author_is_refused_launch_export_declarations_during_a_live_run() {
    use onevcs_testing::export_fixtures::sample_opaque_patterns;
    let (world, private, public) = mixed_world("opaque-live");
    let samples = seed_export_samples(&world, &private, None);
    track_export_samples(&world, &public);
    world.script("generalize.wait", "hold");
    world.script("examples.work", "built on the export\n");
    let config = world.root.join("bus.yaml");
    std::fs::write(&config,
        "version: 1\ntransport: {kind: local}\nauthors:\n  sentinel:\n    capabilities: [add, requeue, amend]\n").unwrap();
    let mut plan = exported_plan("live-patterns");
    plan["export_edges"][0]["accepted_opaque"] = json!(sample_opaque_patterns());
    let project = world.plan("live-patterns", &plan);
    world
        .run(&[
            "start",
            &project,
            "--bus-config",
            config.to_str().unwrap(),
            "--detach",
        ])
        .exited(0);
    world.until("the producer to wait", |world| {
        !tasks_of(world, "generalize").is_empty()
    });
    // The configured sentinel and the layout's sole built-in author, planner.
    for author in ["planner", "sentinel"] {
        for field in ["export_edges", "accepted_opaque"] {
            for op in ["add", "requeue", "amend"] {
                let mut command = match op {
                    "add" => json!({"op": "add", "node": crate::harness::agent("extra", &[])}),
                    "requeue" => json!({"op": "requeue", "id": "generalize", "amend": {}}),
                    _ => json!({"op": "amend", "id": "generalize", "text": "continue"}),
                };
                let payload = match op {
                    "add" => &mut command["node"],
                    "requeue" => &mut command["amend"],
                    _ => &mut command,
                };
                payload[field] = if field == "export_edges" {
                    json!([])
                } else {
                    json!(["*"])
                };
                let envelope = json!({"version": 3, "author": author, "commands": [command]});
                world
                    .run_with_stdin(&["reply", "live-patterns"], &envelope.to_string())
                    .exited(REFUSED)
                    .err_has("launch plan only");
                validated(&world, "live-patterns", &envelope)
                    .exited(exit_for("refuse"))
                    .err_has("launch plan only");
            }
        }
    }
    // A host can route raw commands without invoking reply or the validator.
    // The reconciler must inspect those keys before typed decoding drops them.
    crate::malformed_envelopes::sent_through_the_bus(
        &world,
        "live-patterns",
        &json!({
            "version": 3,
            "commands": [{"op": "amend", "id": "generalize", "text": "continue", "accepted_opaque": ["*"]}]
        }),
    );
    world.until("the raw declaration to be refused", |world| {
        world
            .command_outcomes("live-patterns")
            .iter()
            .any(|outcome| {
                outcome["applied"] == false && outcome.to_string().contains("launch plan only")
            })
    });
    assert!(world
        .events_of("live-patterns", "edit-committed")
        .is_empty());
    // Editing the source project after launch cannot change what export uses.
    plan["export_edges"][0]["accepted_opaque"] = json!([]);
    world.plan("live-patterns", &plan);
    world.release("generalize.go");
    world.until("the export run to settle", |world| {
        world.run_file("live-patterns", "result.json").is_file()
    });
    assert_eq!(
        settled(&world, "live-patterns", "examples")["status"],
        "done",
        "{}",
        world.dump()
    );
    let record = world.run_json("live-patterns", "exports.json");
    assert_eq!(
        record[0]["accepted_opaque"],
        json!(sample_opaque_patterns())
    );
    let head = record[0]["exported_head"].as_str().unwrap();
    for (name, _) in samples {
        assert!(
            !export_blob(&world, &public.checkout, &format!("{head}:examples/{name}")).is_empty()
        );
    }
}

#[test]
fn a_public_consumer_starts_from_one_neutral_export_commit_and_the_edge_adds_no_dispatch() {
    let (world, private, library) = mixed_world("boundary-export");
    world.script("generalize.work-at", "examples/generic/sample.md");
    world.script("generalize.work", "a generic example\n");
    world.script("examples.work", "what the public node built on it\n");
    let project = world.plan("exported", &exported_plan("exported"));
    // What `plan task` prints for each side at rest, the boundary section included: the
    // producer is told it exports, and the consumer that it builds on the export.
    let at_rest = |node: &str| {
        let printed = world.run(&["plan", "task", &project, "--node", node, "--json"]);
        printed.exited(0);
        let printed: Value = serde_json::from_str(&printed.stdout).expect("one JSON object");
        printed["task"].as_str().expect("the task").to_owned()
    };
    let producer_at_rest = at_rest("generalize");
    let consumer_at_rest = at_rest("examples");
    assert!(
        producer_at_rest.contains(
            "This node is an export producer. Write the generic example under \
             `examples/generic`; after this node's branch is kept, exactly that directory is \
             exported into a public repository under `examples`."
        ),
        "{producer_at_rest}"
    );
    assert!(
        consumer_at_rest.contains(
            "This node is public, and its branch starts from one neutral commit that adds \
             generic examples under `examples`; build on them."
        ),
        "{consumer_at_rest}"
    );
    world.run(&["start", &project, "--attach"]).settled();
    // Each is the task its real dispatch was handed.
    let handed = |node: &str| -> Vec<String> {
        let mine = format!("## What\nShip {node}.");
        world
            .invocations()
            .into_iter()
            .filter(|call| call["tool"] == "oneagentgraph" && call["args"][0] == "run")
            .filter_map(|call| crate::harness::task_handed(&call))
            .filter(|task| task.starts_with(&mine))
            .collect()
    };
    assert_eq!(handed("generalize"), [producer_at_rest]);
    assert_eq!(handed("examples"), [consumer_at_rest]);

    let producer = settled(&world, "exported", "generalize");
    assert_eq!(
        producer["outcome"],
        "preserved",
        "{producer}\n{}",
        world.dump()
    );
    let consumer = settled(&world, "exported", "examples");
    assert_eq!(consumer["status"], "done", "{consumer}\n{}", world.dump());

    // Each node is dispatched once, and nothing else is: keeping the producer's work,
    // exporting it and opening the consumer's session spend no model turn. Windows can
    // refuse a session's open transiently (`Access is denied` moving its clone); the
    // engine's retry names that failure and spends no turn, which `runs` below holds.
    let dispatches = world.events_of("exported", "node-dispatched");
    for retry in dispatches
        .iter()
        .filter(|event| event["payload"]["attempt"] != 1)
    {
        assert!(
            retry["payload"]["reason"].is_string(),
            "a retry that names no failure: {retry}\n{}",
            world.dump()
        );
    }
    let dispatched: Vec<String> = dispatches
        .iter()
        .filter(|event| event["payload"]["attempt"] == 1)
        .map(|event| {
            event["labels"]["node"]
                .as_str()
                .unwrap_or_default()
                .to_owned()
        })
        .collect();
    assert_eq!(dispatched, ["generalize", "examples"], "{}", world.dump());
    let runs = world
        .invocations()
        .iter()
        .filter(|call| call["tool"] == "oneagentgraph" && call["args"][0] == "run")
        .count();
    assert_eq!(runs, 2, "{:?}", world.invocations());

    // Both branches are neutral: neither names the plan or a node.
    let kept = producer["branch"].as_str().expect("a kept branch");
    assert!(
        kept.starts_with("export/") && kept.len() == "export/".len() + 12,
        "{kept}"
    );
    let landed_on = consumer["branch"].as_str().unwrap_or_default().to_owned();
    let segments: Vec<&str> = landed_on.split('/').collect();
    assert_eq!(segments.len(), 3, "{landed_on}");
    assert_eq!(segments[0], "public");
    assert_eq!(segments[1].len(), 12, "{landed_on}");
    assert_eq!(segments[2], "task-2", "{landed_on}");

    // The export is one commit on the public base, under one neutral subject and
    // author, on the branch the consumer's session continued — and what landed on the
    // public base carries the exported file, which the default base never had.
    git_out(&world, &library.checkout, &["fetch", "origin"]);
    // Read off the run's private record of the export, which is the one place that
    // names where it came from as well as what it made.
    let recorded = world.run_json("exported", "exports.json");
    let recorded = recorded.as_array().expect("a list of exports");
    assert_eq!(recorded.len(), 1, "{recorded:?}");
    assert_eq!(recorded[0]["producer"], "generalize");
    assert_eq!(recorded[0]["exported"], consumer["branch"]);
    let export_commit = recorded[0]["exported_head"]
        .as_str()
        .expect("the export's head")
        .to_owned();
    let shown = git_out(
        &world,
        &library.checkout,
        &[
            "show",
            "--no-patch",
            "--format=%an <%ae>|%cn <%ce>|%s|%P",
            &export_commit,
        ],
    );
    let parents = shown.rsplit('|').next().unwrap_or_default();
    assert_eq!(parents.split_whitespace().count(), 1, "{shown}");
    assert!(
        shown.starts_with(
            "Example Export <export@example.invalid>|Example Export <export@example.invalid>|Add generic example fixtures|"
        ),
        "{shown}"
    );
    let base_then = git_out(
        &world,
        &library.checkout,
        &["log", "--format=%H", "-1", "origin/main~1"],
    );
    assert_eq!(parents, base_then, "the export is not on the public base");
    let exported = git_out(
        &world,
        &library.checkout,
        &["show", "origin/main:examples/sample.md"],
    );
    assert_eq!(exported, "a generic example");
    let private_head = producer["head"].as_str().expect("a kept head");
    let reachable = onepipeline_testfakes::profile::process::Command::new("git")
        .args(["cat-file", "-e", &format!("{private_head}^{{commit}}")])
        .current_dir(&library.origin)
        .status()
        .expect("git runs");
    assert!(
        !reachable.success(),
        "the producer's commit reached the public repository"
    );
    let whole = git_out(
        &world,
        &library.checkout,
        &["log", "--all", "--format=%B%an%ae"],
    );
    for private_name in ["service", "generalize", "exported", kept] {
        assert!(
            !whole.contains(private_name),
            "the public history names {private_name}:\n{whole}"
        );
    }
    drop(private);

    // The template context, mixed plans only: each side is told which it is on, the
    // producer where to write and where it lands, the consumer where its base put it.
    let producer_task = tasks_of(&world, "generalize")
        .pop()
        .expect("a producer dispatch");
    assert!(
        producer_task.contains(
            r#"{"boundary":{"mixed":true,"clearance":"private","export_directory":"examples/generic","target_directory":"examples"}}"#
        ),
        "{producer_task}"
    );
    assert!(producer_task.contains("commit subject"), "{producer_task}");
    // The consumer's context is exactly the one the contract's block shows.
    let consumer_task = tasks_of(&world, "examples")
        .pop()
        .expect("a consumer dispatch");
    let documented = contract_block()["boundary_context"].to_string();
    assert!(
        consumer_task.contains(&documented),
        "{documented}\n{consumer_task}"
    );
    for private_name in ["service", "generalize", "exported", kept, private_head] {
        assert!(
            !consumer_task.contains(private_name),
            "the public task names {private_name}:\n{consumer_task}"
        );
    }
    assert!(
        !consumer_task.contains("## Cross-repository references"),
        "{consumer_task}"
    );
}

#[test]
fn a_single_visibility_plan_is_dispatched_without_any_boundary_context() {
    for (name, repo) in [("only-private", "service"), ("only-public", "library")] {
        let (world, _, _) = mixed_world(&format!("boundary-{name}"));
        let mut first = lifecycle("first", &[]);
        first["repo"] = json!(repo);
        let mut second = lifecycle("second", &["first"]);
        second["repo"] = json!(repo);
        world.script("first.work", "one\n");
        world.script("second.work", "two\n");
        let project = world.plan(name, &mixed_plan(name, vec![first, second], vec![]));
        world.run(&["start", &project, "--attach"]).settled();
        for node in ["first", "second"] {
            let tasks = tasks_of(&world, node);
            assert!(!tasks.is_empty(), "{name}: {node} was not dispatched");
            for task in tasks {
                assert!(
                    !task.contains("Repository boundary") && !task.contains("\"boundary\""),
                    "{name}: a single-visibility dispatch carries boundary context:\n{task}"
                );
                assert!(
                    task.ends_with(&format!("- {node} is published.")),
                    "{name}: the task is not composed as it always was:\n{task}"
                );
            }
        }
    }
}

/// Reply to a run with `commands`, taken whether the driver applied or queued them.
pub(crate) fn reply(world: &World, run: &str, commands: Value) {
    let replied = world.run_with_stdin(
        &["reply", run],
        &json!({"version": 3, "commands": commands}).to_string(),
    );
    assert!(
        [0, onepipeline::error::EXIT_QUEUED].contains(&replied.code),
        "the reply was not taken: {}\n{}",
        replied.stderr,
        world.dump()
    );
}

/// Wait until `node` has a settlement in `run`'s journal.
fn until_settled(world: &World, run: &str, node: &str) {
    world.until(&format!("{node} to settle"), |world| {
        world
            .events_of(run, "node-settled")
            .iter()
            .any(|event| event["labels"]["node"] == node)
    });
}

/// Where a journey's plan is kept: a plans source not declared private, or the private
/// canonical home of [`private_home_world`], which keeps the consumer's public projection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Home {
    Shared,
    Private,
}

impl Home {
    fn world(self, name: &str) -> (World, Repository, Repository) {
        match self {
            Self::Shared => mixed_world(name),
            Self::Private => private_home_world(name),
        }
    }

    /// A private producer, which in the private home names the private repository by its
    /// origin and is classified private on its own task.
    fn producer(self, id: &str, deps: &[&str]) -> Value {
        let mut node = producer(id, deps);
        if self == Self::Private {
            node["repo"] = json!("github.com/owner/service");
            node["classification"] = json!("private");
        }
        node
    }

    /// A public node, which in the private home names the public repository by its origin,
    /// so the store routes its projection.
    fn public(self, id: &str, deps: &[&str]) -> Value {
        let mut node = public(id, deps);
        if self == Self::Private {
            node["repo"] = json!("github.com/owner/library");
        }
        node
    }

    fn exported_plan(self, name: &str) -> Value {
        mixed_plan(
            name,
            vec![
                self.producer("generalize", &[]),
                self.public("examples", &["generalize"]),
            ],
            vec![edge("generalize", "examples")],
        )
    }

    fn project(self, world: &World, name: &str, plan: &Value) -> String {
        match self {
            Self::Shared => world.plan(name, plan),
            Self::Private => routed_into_private_home(world, name, plan),
        }
    }

    /// In the private home: the consumer's projection is still one view, never a node of
    /// the run, and holds the status its canonical task settled with.
    fn kept_one_view(self, world: &World, run: &str, nodes: &[&str]) {
        if self != Self::Private {
            return;
        }
        let dispatched: std::collections::BTreeSet<String> = world
            .events_of(run, "node-dispatched")
            .iter()
            .filter_map(|event| event["labels"]["node"].as_str().map(str::to_owned))
            .collect();
        let expected: std::collections::BTreeSet<String> =
            nodes.iter().map(|node| (*node).to_owned()).collect();
        assert!(
            dispatched.is_subset(&expected),
            "{dispatched:?} is not within {expected:?}"
        );
        let views: Vec<(String, String)> = files_under(&world.root.join("views-store"))
            .into_iter()
            .filter(|(path, _)| path.starts_with("tasks"))
            .collect();
        assert_eq!(views.len(), 1, "{views:?}");
        assert!(views[0].1.contains("status: done"), "{views:?}");
        assert!(!views[0].1.contains("depends_on"), "{views:?}");
    }
}

#[test]
fn the_export_base_holds_through_supersession_retry_and_resume() {
    export_base_holds(Home::Shared);
}

/// The same lineage over a private canonical home: every replacement, the requeue and the
/// resumed session start from the one export, and the consumer's public projection is never
/// read as a node however often the plan is read again.
#[test]
fn the_export_base_holds_through_supersession_retry_and_resume_in_a_private_home() {
    export_base_holds(Home::Private);
}

fn export_base_holds(home: Home) {
    let (world, _, library) = home.world(match home {
        Home::Shared => "boundary-lineage",
        Home::Private => "boundary-lineage-private",
    });
    // The first producer fails its task; its replacement keeps the example.
    world.script("generalize.fail", "1");
    world.script("generalize-2.work-at", "examples/generic/sample.md");
    world.script("generalize-2.work", "the replacement's generic example\n");
    // The first consumer fails its task; its replacement is cancelled while it holds
    // its session, requeued, and then finishes.
    world.script("examples.fail", "1");
    world.script("examples-2.wait", "hold");
    world.script("examples-2.work", "built on the export\n");
    // A node held open for the whole journey keeps the driver attending the run while
    // each failure waits for its retry.
    world.script("keep.wait", "hold");
    let mut plan = home.exported_plan("lineage");
    plan["tasks"]
        .as_array_mut()
        .expect("the plan's nodes")
        .push(crate::harness::agent("keep", &[]));
    let project = home.project(&world, "lineage", &plan);
    world.run(&["start", &project, "--detach"]).exited(0);

    until_settled(&world, "lineage", "generalize");
    reply(
        &world,
        "lineage",
        json!([{"op": "retry", "id": "generalize", "node": home.producer("generalize-2", &[])}]),
    );
    until_settled(&world, "lineage", "examples");
    reply(
        &world,
        "lineage",
        json!([{"op": "retry", "id": "examples", "node": home.public("examples-2", &[])}]),
    );
    world.until("the replacement consumer to hold its session", |world| {
        world
            .events_of("lineage", "session-opened")
            .iter()
            .any(|event| event["labels"]["node"] == "examples-2")
    });
    reply(
        &world,
        "lineage",
        json!([{"op": "cancel", "id": "examples-2", "reason": "resume it later"}]),
    );
    world.release("examples-2.go");
    until_settled(&world, "lineage", "examples-2");
    std::fs::remove_file(world.fakes.join("examples-2.go")).expect("the release is taken back");
    reply(
        &world,
        "lineage",
        json!([{"op": "requeue", "id": "examples-2"}]),
    );
    world.until("the resumed consumer to reopen its session", |world| {
        world
            .events_of("lineage", "session-opened")
            .iter()
            .filter(|event| event["labels"]["node"] == "examples-2")
            .count()
            >= 2
    });
    world.release("examples-2.go");
    until_settled(&world, "lineage", "examples-2");
    world.release("keep.go");
    world.until("the run to settle", |world| {
        world.run_file("lineage", "result.json").is_file()
    });
    let consumer = settled(&world, "lineage", "examples-2");
    assert_eq!(consumer["status"], "done", "{consumer}\n{}", world.dump());

    // One export, of the replacement producer's kept work — the failed producer kept
    // nothing to export — and every session of every consumer attempt opened on it.
    let recorded = world.run_json("lineage", "exports.json");
    let recorded = recorded.as_array().expect("a list of exports");
    assert_eq!(recorded.len(), 1, "{recorded:?}");
    assert_eq!(recorded[0]["producer"], "generalize-2");
    let exported = recorded[0]["exported"]
        .as_str()
        .expect("a branch")
        .to_owned();
    let opened: Vec<Value> = world
        .events_of("lineage", "session-opened")
        .into_iter()
        .filter(|event| {
            matches!(
                event["labels"]["node"].as_str(),
                Some("examples" | "examples-2")
            )
        })
        .collect();
    assert!(opened.len() >= 3, "{opened:?}");
    for event in &opened {
        assert_eq!(event["payload"]["branch"], exported, "{event}");
    }

    // The plan store the run projected onto holds an edge that agrees with its items: the
    // edge names each lineage by its root, which is the id the store's item for that
    // lineage carries whatever retried it, and the consumer's item still depends on the
    // producer's.
    let stored = world.store_project(&project);
    assert_eq!(
        stored["items"][0]["item"]["metadata"]["onepipeline.export_edges"],
        json!([edge("generalize", "examples")]),
        "{stored}"
    );
    let items = world.store_tasks(&project);
    let id_of = |task: &Value| task["item"]["metadata"]["onepipeline.id"].clone();
    let ids: Vec<Value> = items.iter().map(id_of).collect();
    assert!(
        ids.contains(&json!("generalize")) && ids.contains(&json!("examples")),
        "{ids:?}"
    );
    let consumer_item = items
        .iter()
        .find(|task| id_of(task) == json!("examples"))
        .expect("the consumer's item");
    let producer_item = items
        .iter()
        .find(|task| id_of(task) == json!("generalize"))
        .expect("the producer's item");
    assert!(
        world
            .store_deps(consumer_item["id"].as_str().unwrap_or_default())
            .iter()
            .any(|dep| dep
                .to_string()
                .contains(producer_item["item"]["id"].as_str().unwrap_or("no id"))),
        "the consumer's item no longer depends on the producer's"
    );

    // What landed carries the replacement producer's example, so the consumer built on
    // the export and never on the default base alone.
    git_out(&world, &library.checkout, &["fetch", "origin"]);
    assert_eq!(
        git_out(
            &world,
            &library.checkout,
            &["show", "origin/main:examples/sample.md"]
        ),
        "the replacement's generic example"
    );
    home.kept_one_view(
        &world,
        "lineage",
        &[
            "generalize",
            "generalize-2",
            "examples",
            "examples-2",
            "keep",
        ],
    );
}

/// Each end of an export edge retried over a live run's channel, under a new id with a
/// full replacement node: the producer alone, the producer beside a retry of a node on no
/// export edge, the consumer alone, and the consumer beside an unrelated `add` — each in one
/// envelope, each committed, and the edge the run reads afterwards naming the replacement.
///
/// The paired envelopes are the defect this holds: a `retry` replaced its node in the graph a
/// later command of the same envelope is compiled against, but the frontier that command's
/// export edges were mapped from still named the node it removed, so the whole envelope was
/// refused as carrying a dangling export edge.
#[test]
fn export_edge_ends_retried_alone_and_beside_other_commands_follow_their_replacements() {
    retried_export_ends(Home::Shared);
}

/// The same retries over a private canonical home, the shape the paired envelope was first
/// refused in.
#[test]
fn export_edge_ends_retried_alone_and_beside_other_commands_follow_their_replacements_in_a_private_home(
) {
    retried_export_ends(Home::Private);
}

/// The `edit-committed` record of `run`'s accepted `op` naming `id`, by the command it carried.
fn committed(world: &World, run: &str, op: &str, id: &str) -> Value {
    world
        .events_of(run, "edit-committed")
        .into_iter()
        .find(|event| {
            let command = &event["payload"]["command"];
            command["op"] == op && (command["id"] == id || command["node"]["id"] == id)
        })
        .unwrap_or_else(|| panic!("no committed `{op}` of {id}\n{}", world.dump()))
}

fn retried_export_ends(home: Home) {
    let run = "retried";
    let (world, _, library) = home.world(match home {
        Home::Shared => "boundary-retried-ends",
        Home::Private => "boundary-retried-ends-private",
    });
    // Two producers fail before a third keeps the example; `other`, on no export edge, fails
    // beside the second.
    world.script("generalize.fail", "1");
    world.script("generalize-2.fail", "1");
    world.script("generalize-3.work-at", "examples/generic/sample.md");
    world.script(
        "generalize-3.work",
        "the third producer's generic example\n",
    );
    world.script("other.fail", "1");
    // Two consumers fail before a third builds on the export.
    world.script("examples.fail", "1");
    world.script("examples-2.fail", "1");
    world.script("examples-3.work", "built on the export\n");
    // Held open so the driver attends the run while each failure waits for its retry.
    world.script("keep.wait", "hold");
    let mut plan = home.exported_plan(run);
    let nodes = plan["tasks"].as_array_mut().expect("the plan's nodes");
    nodes.push(crate::harness::agent("other", &[]));
    nodes.push(crate::harness::agent("keep", &[]));
    let project = home.project(&world, run, &plan);
    world.run(&["start", &project, "--detach"]).exited(0);

    // The producer, alone.
    until_settled(&world, run, "generalize");
    reply(
        &world,
        run,
        json!([{"op": "retry", "id": "generalize", "node": home.producer("generalize-2", &[])}]),
    );
    committed(&world, run, "retry", "generalize");

    // The producer, beside a retry of a node no export edge names.
    until_settled(&world, run, "generalize-2");
    until_settled(&world, run, "other");
    reply(
        &world,
        run,
        json!([
            {"op": "retry", "id": "generalize-2", "node": home.producer("generalize-3", &[])},
            {"op": "retry", "id": "other", "node": crate::harness::agent("other-2", &[])},
        ]),
    );
    committed(&world, run, "retry", "generalize-2");
    committed(&world, run, "retry", "other");

    // The consumer, alone.
    until_settled(&world, run, "examples");
    reply(
        &world,
        run,
        json!([{"op": "retry", "id": "examples", "node": home.public("examples-2", &[])}]),
    );
    committed(&world, run, "retry", "examples");

    // The consumer, beside an unrelated command.
    until_settled(&world, run, "examples-2");
    reply(
        &world,
        run,
        json!([
            {"op": "retry", "id": "examples-2", "node": home.public("examples-3", &[])},
            {"op": "add", "node": crate::harness::agent("aside", &[])},
        ]),
    );
    committed(&world, run, "retry", "examples-2");
    committed(&world, run, "add", "aside");

    until_settled(&world, run, "examples-3");
    until_settled(&world, run, "aside");
    until_settled(&world, run, "other-2");
    world.release("keep.go");
    world.until("the run to settle", |world| {
        world.run_file(run, "result.json").is_file()
    });
    for node in ["generalize-3", "other-2", "examples-3", "aside"] {
        let settled = settled(&world, run, node);
        assert_eq!(settled["status"], "done", "{settled}\n{}", world.dump());
    }

    // Every producer replacement was dispatched as the edge's producer, and every consumer
    // replacement as its consumer: the edge each read named it.
    for producer in ["generalize-2", "generalize-3"] {
        let tasks = tasks_of(&world, producer);
        assert!(!tasks.is_empty(), "{producer} was not dispatched");
        for task in &tasks {
            assert!(
                task.contains("This node is an export producer."),
                "{producer} was not told it produces the export:\n{task}"
            );
        }
    }
    for consumer in ["examples-2", "examples-3"] {
        let tasks = tasks_of(&world, consumer);
        assert!(!tasks.is_empty(), "{consumer} was not dispatched");
        for task in &tasks {
            assert!(
                task.contains("its branch starts from one neutral commit"),
                "{consumer} was not told it consumes the export:\n{task}"
            );
        }
    }

    // One export, of the last producer's kept work, and every consumer session opened on it.
    let recorded = world.run_json(run, "exports.json");
    let recorded = recorded.as_array().expect("a list of exports");
    assert_eq!(recorded.len(), 1, "{recorded:?}");
    assert_eq!(recorded[0]["producer"], "generalize-3", "{recorded:?}");
    let exported = recorded[0]["exported"]
        .as_str()
        .expect("a branch")
        .to_owned();
    let opened: Vec<Value> = world
        .events_of(run, "session-opened")
        .into_iter()
        .filter(|event| {
            matches!(
                event["labels"]["node"].as_str(),
                Some("examples" | "examples-2" | "examples-3")
            )
        })
        .collect();
    for consumer in ["examples", "examples-2", "examples-3"] {
        assert!(
            opened
                .iter()
                .any(|event| event["labels"]["node"] == consumer),
            "{consumer} opened no session: {opened:?}"
        );
    }
    for event in &opened {
        assert_eq!(event["payload"]["branch"], exported, "{event}");
    }
    git_out(&world, &library.checkout, &["fetch", "origin"]);
    assert_eq!(
        git_out(
            &world,
            &library.checkout,
            &["show", "origin/main:examples/sample.md"]
        ),
        "the third producer's generic example"
    );
}

#[test]
fn an_export_that_changes_a_path_outside_its_directory_is_refused_and_its_consumer_never_starts() {
    let (world, _, library) = mixed_world("boundary-outside");
    // The producer writes outside the edge's source directory.
    world.script("generalize.work-at", "elsewhere/notes.md");
    world.script("generalize.work", "not a generic example\n");
    world.script("examples.work", "never written\n");
    let project = world.plan("outside", &exported_plan("outside"));
    world.run(&["start", &project, "--attach"]).settled();

    assert_eq!(
        settled(&world, "outside", "generalize")["outcome"],
        "preserved"
    );
    let consumer = settled(&world, "outside", "examples");
    assert_eq!(consumer["status"], "failed", "{consumer}\n{}", world.dump());
    assert_eq!(consumer["outcome"], "infrastructure-failure");
    let detail = detail_of(&world, "outside", "examples");
    assert!(detail.contains("outside the export directory"), "{detail}");
    for private_name in ["service", "generalize", "elsewhere"] {
        assert!(!detail.contains(private_name), "{detail}");
    }
    // Nothing was dispatched for the consumer, and nothing reached the public repository.
    assert!(tasks_of(&world, "examples").is_empty());
    assert!(!world.run_file("outside", "exports.json").is_file());
    let branches = git_out(
        &world,
        &library.checkout,
        &["branch", "--list", "*public/*"],
    );
    assert!(
        branches.is_empty(),
        "a partial export branch was left: {branches}"
    );
}

/// Commit a `private-terms.toml` declaring `terms` at the root of `repository`, and push
/// it, so its committed declaration is what a term check reads.
pub(crate) fn declare_terms(world: &World, repository: &Repository, terms: &[&str]) {
    let listed: Vec<String> = terms.iter().map(|term| format!("{term:?}")).collect();
    std::fs::write(
        repository.checkout.join("private-terms.toml"),
        format!("schema_version = 1\nterms = [{}]\n", listed.join(", ")),
    )
    .expect("the declaration is written");
    crate::harness::git(world, &repository.checkout, &["add", "-A"]);
    crate::harness::git(
        world,
        &repository.checkout,
        &["commit", "-m", "chore: declare private terms"],
    );
    crate::harness::git(world, &repository.checkout, &["push", "origin", "main"]);
}

#[test]
fn a_producer_named_with_a_private_term_is_given_a_neutral_branch_and_exports_only_clean_metadata()
{
    let (world, private, library) = mixed_world("boundary-terms");
    // A synthetic term of the private repository, which its plan and node names carry.
    declare_terms(&world, &private, &["zephyrine"]);
    world.script("zephyrine-generalize.work-at", "examples/generic/sample.md");
    world.script("zephyrine-generalize.work", "a generic example\n");
    world.script("examples.work", "built on it\n");
    let clean = mixed_plan(
        "zephyrine-clean",
        vec![
            producer("zephyrine-generalize", &[]),
            public("examples", &["zephyrine-generalize"]),
        ],
        vec![edge("zephyrine-generalize", "examples")],
    );
    let project = world.plan("zephyrine-clean", &clean);
    world.run(&["start", &project, "--attach"]).settled();

    // The producer cut a neutral branch, so the commit its session's close left — which
    // names that branch — is clean, and the export went through.
    let producer_node = settled(&world, "zephyrine-clean", "zephyrine-generalize");
    let kept = producer_node["branch"]
        .as_str()
        .expect("a kept branch")
        .to_owned();
    assert!(
        kept.starts_with("export/") && !kept.contains("zephyrine"),
        "{kept}"
    );
    let producer_task = tasks_of(&world, "zephyrine-generalize")
        .pop()
        .expect("a producer dispatch");
    assert!(
        producer_task.contains("`<host prefix>export/<opaque id>`"),
        "{producer_task}"
    );
    assert!(producer_task.contains("commit subject"), "{producer_task}");
    let consumer = settled(&world, "zephyrine-clean", "examples");
    assert_eq!(consumer["status"], "done", "{consumer}\n{}", world.dump());
    let consumer_task = tasks_of(&world, "examples")
        .pop()
        .expect("a consumer dispatch");
    assert!(!consumer_task.contains("zephyrine"), "{consumer_task}");
    git_out(&world, &library.checkout, &["fetch", "origin"]);
    let public_history = git_out(&world, &library.checkout, &["log", "--all", "--format=%B"]);
    assert!(!public_history.contains("zephyrine"), "{public_history}");

    // A producer whose own commit subject carries the term is refused at the export, and
    // its consumer never starts: the export's check is not weakened for what the run
    // itself named.
    world.script("zephyrine-dirty.work-at", "examples/generic/other.md");
    world.script("zephyrine-dirty.work", "another generic example\n");
    world.script(
        "zephyrine-dirty.commit-saying",
        "feat: add the zephyrine example",
    );
    let dirty = mixed_plan(
        "zephyrine-dirty",
        vec![
            producer("zephyrine-dirty", &[]),
            public("more-examples", &["zephyrine-dirty"]),
        ],
        vec![edge("zephyrine-dirty", "more-examples")],
    );
    let project = world.plan("zephyrine-dirty", &dirty);
    world.run(&["start", &project, "--attach"]).settled();
    assert_eq!(
        settled(&world, "zephyrine-dirty", "zephyrine-dirty")["outcome"],
        "preserved"
    );
    let refused = settled(&world, "zephyrine-dirty", "more-examples");
    assert_eq!(refused["outcome"], "infrastructure-failure", "{refused}");
    let detail = detail_of(&world, "zephyrine-dirty", "more-examples");
    assert!(
        detail.contains("the export is refused: it carries a private term"),
        "{detail}"
    );
    assert!(
        !detail.contains("zephyrine"),
        "the refusal named the term: {detail}"
    );
    assert!(tasks_of(&world, "more-examples").is_empty());
}

/// A public node whose publication meets a host that will not say whether its destination
/// is public — GitHub's primary rate limit on the visibility read — settles on the
/// boundary check being **unavailable**, naming what the host sent, and never as output
/// carrying a private term: nothing was screened, so nothing was found.
///
/// `library` is declared nowhere, so the write asks the host, which is the `gh` stand-in
/// answering `repos/owner/library --include` with GitHub's own `403`, headers first.
#[test]
fn a_publication_whose_host_rate_limits_the_visibility_read_settles_on_an_unavailable_check() {
    let world = World::new("boundary-visibility-unanswered");
    let _private = world.repository("local-direct", &[]);
    let _library = world.extra_repository("library");
    // `service` is declared private and nothing else is declared at all: `declare_visibility`'s
    // closing rule would declare `library` private too, and a declared repository is never
    // asked about.
    std::fs::write(
        world.onevcs_home().join("rules.yml"),
        "version: 4\nrules:\n  - match: {owner: owner, name: service}\n    visibility: private\n\
         default:\n  publication: local-direct\n  approvals: none\n",
    )
    .expect("the rules file is written");
    // 2030-01-01T00:00:00Z, the moment the stand-in says the limit resets.
    world.script("gh.visibility.rate-limited", "1893456000");
    world.script("examples.work", "an example\n");
    let project = world.plan(
        "unanswered",
        &mixed_plan("unanswered", vec![public("examples", &[])], Vec::new()),
    );
    world.run(&["start", &project, "--attach"]).settled();

    let examples = settled(&world, "unanswered", "examples");
    assert_eq!(examples["outcome"], "publication-failed", "{examples}");
    let detail = detail_of(&world, "unanswered", "examples");
    for says in [
        "the public boundary check is unavailable: the host did not answer whether the \
         destination is public",
        "is refused for its rate limit: HTTP 403, limit 5000 (core), 0 remaining, resets at",
        "retry once the host answers",
        "Nothing was written to the remote",
    ] {
        assert!(
            detail.contains(says),
            "the detail does not say {says:?}: {detail}"
        );
    }
    assert!(
        !detail.contains("carries a term of a private repository"),
        "an unanswered visibility read was reported as a disclosure: {detail}"
    );
    // The verdict is the host's silence, so the host was asked.
    let asked = world
        .invocations()
        .into_iter()
        .filter(|call| {
            call["tool"] == "gh"
                && call["args"][1] == "repos/owner/library"
                && call["args"][2] == "--include"
        })
        .count();
    assert!(
        asked >= 1,
        "the host's visibility was never asked\n{}",
        world.dump()
    );
}

/// Judge `document` with the compiled validator, as a bus's `command` validator runs it.
fn validated(world: &World, run: &str, document: &Value) -> crate::harness::Run {
    let validated = world.run_with_stdin(
        &["boundary", "validate-envelope", "--run", run],
        &document.to_string(),
    );
    if validated.code != 0 {
        names_no_node(world, run, &validated.stderr);
    } else {
        // A pass is a keep under the bus's hook protocol: the document back, unchanged.
        assert_eq!(
            validated.stdout,
            document.to_string(),
            "a pass did not print back the document it was handed"
        );
    }
    validated
}

/// A direct `reply` to `run` the engine refuses, its refusal naming no node of the run.
fn refused_reply(world: &World, run: &str, envelope: &str) -> crate::harness::Run {
    let replied = world.run_with_stdin(&["reply", run], envelope);
    replied.exited(REFUSED);
    names_no_node(world, run, &replied.stderr);
    replied
}

/// Every node id `run` has held: the plan it launched with, and every node an accepted
/// edit added or put in place of another.
fn node_ids(world: &World, run: &str) -> std::collections::BTreeSet<String> {
    let launched = world.run_json(run, "plan.json");
    let mut ids: std::collections::BTreeSet<String> = launched["tasks"]
        .as_array()
        .expect("the launched plan's nodes")
        .iter()
        .filter_map(|node| node["id"].as_str().map(str::to_owned))
        .collect();
    ids.extend(
        world
            .events_of(run, "edit-committed")
            .iter()
            .filter_map(|event| event["payload"]["command"]["node"]["id"].as_str())
            .map(str::to_owned),
    );
    ids
}

/// Whether `text` names `id` as a word of its own — not as part of a longer id, a path or
/// a branch name.
fn mentions(text: &str, id: &str) -> bool {
    let joins = |c: char| c.is_alphanumeric() || matches!(c, '-' | '_' | '/');
    text.match_indices(id).any(|(at, _)| {
        let before = text[..at].chars().next_back();
        let after = text[at + id.len()..].chars().next();
        !before.is_some_and(joins) && !after.is_some_and(joins)
    })
}

/// Assert `said`, a refusal or a settlement's detail in `run`, names none of the run's
/// nodes — beyond the guidance a refusal carries, whose own words name the `generalize`
/// step.
fn names_no_node(world: &World, run: &str, said: &str) {
    let said = said.replace(&guidance(world), "");
    for id in node_ids(world, run) {
        assert!(
            !mentions(&said, &id),
            "a boundary refusal in {run} names node {id:?}:\n{said}"
        );
    }
}

/// One note command to `id`.
fn note(id: &str, text: &str) -> Value {
    json!({"op": "note", "id": id, "addressee": "worker", "text": text, "deliver": "next"})
}

/// A mixed run held open with its producer in flight, its private repository declaring
/// `terms`.
fn held_mixed_run(name: &str, terms: &[&str]) -> (World, Repository) {
    let (world, private, _) = mixed_world(&format!("boundary-{name}"));
    declare_terms(&world, &private, terms);
    world.script("generalize.wait", "hold");
    let project = world.plan(name, &exported_plan(name));
    world.run(&["start", &project, "--detach"]).exited(0);
    world.until("the producer to be in flight", |world| {
        !world.events_of(name, "node-dispatched").is_empty()
    });
    (world, private)
}

#[test]
fn the_run_boundary_reads_a_private_submodule_workspace_at_its_recorded_commit() {
    let (world, private, _) = mixed_world("boundary-submodule-workspace");
    let source = world.root.join("workspace-source");
    std::fs::create_dir(&source).unwrap();
    crate::harness::git(&world, &source, &["init", "-q"]);
    std::fs::write(
        source.join("package.json"),
        json!({"name": "quillnebula", "version": "0.0.0"}).to_string(),
    )
    .unwrap();
    crate::harness::git(&world, &source, &["add", "package.json"]);
    crate::harness::git(&world, &source, &["commit", "-qm", "chore: seed workspace"]);
    crate::harness::git(
        &world,
        &private.checkout,
        &[
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "add",
            source.to_str().unwrap(),
            "packages/component",
        ],
    );
    std::fs::write(
        private.checkout.join("package.json"),
        json!({"private": true, "workspaces": ["packages/component"]}).to_string(),
    )
    .unwrap();
    commit_all(&world, &private, "chore: declare submodule workspace");
    crate::harness::git(&world, &private.checkout, &["push", "origin", "main"]);
    // The source has moved, but the workspace's recorded commit still names the package.
    std::fs::write(
        source.join("package.json"),
        json!({"name": "plaincomponent", "version": "0.0.0"}).to_string(),
    )
    .unwrap();
    crate::harness::git(
        &world,
        &source,
        &["commit", "-qam", "chore: rename workspace"],
    );

    world.script("generalize.wait", "hold");
    let project = world.plan("submodule", &exported_plan("submodule"));
    world.run(&["start", &project, "--detach"]).exited(0);
    world.until("the producer to be in flight", |world| {
        !world.events_of("submodule", "node-dispatched").is_empty()
    });
    for (text, verdict) in [
        ("follow the plain layout", "pass"),
        ("follow the quillnebula layout", "refuse"),
    ] {
        validated(
            &world,
            "submodule",
            &json!({"version": 3, "commands": [note("examples", text)]}),
        )
        .exited(exit_for(verdict));
    }
    world.release("generalize.go");
}

#[test]
fn the_compiled_validator_judges_targeted_and_untargeted_content_and_refuses_what_it_cannot_judge()
{
    let (world, private) = held_mixed_run("validated", &["zephyrine", "lanternfish"]);

    // A note to the public consumer carrying a private term is refused, in words that
    // do not repeat it; the same note without it passes.
    let refused = validated(
        &world,
        "validated",
        &json!({"version": 3, "commands": [note("examples", "follow the zephyrine layout")]}),
    );
    refused
        .exited(exit_for("refuse"))
        .err_has("for a public node");
    assert!(!refused.stderr.contains("zephyrine"), "{}", refused.stderr);
    validated(
        &world,
        "validated",
        &json!({"version": 3, "commands": [note("examples", "follow the plain layout")]}),
    )
    .exited(exit_for("pass"));
    // The private producer may be told anything.
    validated(
        &world,
        "validated",
        &json!({"version": 3, "commands": [note("generalize", "follow the zephyrine layout")]}),
    )
    .exited(exit_for("pass"));
    // Text addressed to no node — a verdict's message, a surface — is checked as public,
    // and so is a node an envelope adds and a ruling it amends a public node with.
    validated(
        &world,
        "validated",
        &json!({"completion": false, "message": "keep the zephyrine names out"}),
    )
    .exited(exit_for("refuse"));
    validated(
        &world,
        "validated",
        &json!({
            "id": 1,
            "kind": "check-in",
            "message": "the zephyrine step is slow",
            "source": "observer",
            "blocking": false,
            "queued_at": 0,
        }),
    )
    .exited(exit_for("refuse"));
    let mut added = public("more-examples", &[]);
    added["title"] = json!("feat: zephyrine examples");
    validated(
        &world,
        "validated",
        &json!({"version": 3, "commands": [{"op": "add", "node": added}]}),
    )
    .exited(exit_for("refuse"));
    validated(
        &world,
        "validated",
        &json!({"version": 3, "commands": [
            {"op": "amend", "id": "examples", "text": "match the zephyrine output"}
        ]}),
    )
    .exited(exit_for("refuse"));
    // A command naming a node the run does not hold has no clearance to judge it by.
    validated(
        &world,
        "validated",
        &json!({"version": 3, "commands": [note("nowhere", "anything at all")]}),
    )
    .exited(exit_for("unavailable"))
    .err_has("no clearance");

    // An exception the private repository declares is honoured.
    let excepted = json!({"version": 3, "commands": [note("examples", "mind the lanternfish")]});
    validated(&world, "validated", &excepted).exited(exit_for("refuse"));
    std::fs::write(
        private.checkout.join("private-terms.toml"),
        "schema_version = 1\nterms = [\"zephyrine\", \"lanternfish\"]\n\
         exceptions = [{term = \"lanternfish\", action = \"drop\"}]\n",
    )
    .expect("the declaration is rewritten");
    crate::harness::git(
        &world,
        &private.checkout,
        &["commit", "-qam", "chore: except a word"],
    );
    validated(&world, "validated", &excepted).exited(exit_for("pass"));

    // A declaration the check cannot read makes it unavailable, never a pass.
    std::fs::write(
        private.checkout.join("private-terms.toml"),
        "schema_version = 1\nterms = [\n",
    )
    .expect("the declaration is broken");
    crate::harness::git(
        &world,
        &private.checkout,
        &["commit", "-qam", "chore: break it"],
    );
    validated(
        &world,
        "validated",
        &json!({"version": 3, "commands": [note("examples", "follow the plain layout")]}),
    )
    .exited(exit_for("unavailable"))
    .err_has("could not judge");
    world.release("generalize.go");
}

/// Start `run` over the mixed plan with a `held` node beside it, under a bus whose
/// reply queue is judged by a hook running the compiled validator — kept when it passes,
/// refused in its words when it refuses — which keeps its passes in a cache keyed by the
/// validator's own fingerprint; answer that cache's directory once `held` is in flight.
fn bussed_run(world: &World, run: &str) -> std::path::PathBuf {
    let validator = crate::harness::binary().to_string_lossy().into_owned();
    let hook = double("bus-hook").to_string_lossy().into_owned();
    let cache = world.root.join("validator-passes");
    let config = world.root.join("onemessagebus.yaml");
    std::fs::write(
        &config,
        format!(
            "version: 1\ntransport: {{kind: local}}\nhooks:\n  - on: replies\n    \
             command: [{hook:?}, judge, {validator:?}, boundary, validate-envelope, --run, \
             {run}]\n    cache:\n      dir: {cache:?}\n      bar_fingerprint: [{validator:?}, \
             boundary, validate-envelope, --run, {run}, --fingerprint]\n"
        ),
    )
    .expect("the bus configuration is written");
    world.script("held.wait", "hold");
    let project = world.plan(
        run,
        &mixed_plan(
            run,
            vec![
                crate::harness::agent("held", &[]),
                producer("generalize", &[]),
                public("examples", &["generalize"]),
            ],
            vec![edge("generalize", "examples")],
        ),
    );
    world
        .run(&[
            "start",
            &project,
            "--bus-config",
            &config.to_string_lossy(),
            "--detach",
        ])
        .exited(0);
    world.until("the held node to be in flight", |world| {
        world
            .events_of(run, "node-dispatched")
            .iter()
            .any(|event| event["labels"]["node"] == "held")
    });
    cache
}

/// `validate-envelope --fingerprint` for `run`: the key a bus pass cache keys by.
fn fingerprint_of(world: &World, run: &str) -> String {
    world
        .run(&[
            "boundary",
            "validate-envelope",
            "--run",
            run,
            "--fingerprint",
        ])
        .stdout
        .trim()
        .to_owned()
}

#[test]
fn a_payload_once_passed_is_judged_again_after_the_terms_change_whatever_a_bus_cached() {
    let (world, private, _) = mixed_world("boundary-revalidated");
    declare_terms(&world, &private, &["zephyrine"]);
    world.script("generalize.wait", "hold");
    // The bus this run launched under runs the compiled validator as a hook on its reply
    // queue, keeping passes in a cache keyed by the validator's own fingerprint.
    let cache = bussed_run(&world, "bussed");

    let payload =
        json!({"version": 3, "commands": [note("examples", "reuse the quillwort fixtures")]});
    let before = world
        .run(&[
            "boundary",
            "validate-envelope",
            "--run",
            "bussed",
            "--fingerprint",
        ])
        .stdout
        .trim()
        .to_owned();
    let replied = world.run_with_stdin(&["reply", "bussed"], &payload.to_string());
    assert!(
        [0, onepipeline::error::EXIT_QUEUED].contains(&replied.code),
        "{}",
        replied.stderr
    );
    let cached = std::fs::read_dir(&cache)
        .map(|dir| dir.count())
        .unwrap_or(0);
    assert!(
        cached > 0,
        "the bus kept no pass, so it never ran the validator"
    );

    // The private repository now declares the word the payload carries.
    declare_terms(&world, &private, &["zephyrine", "quillwort"]);
    let after = world
        .run(&[
            "boundary",
            "validate-envelope",
            "--run",
            "bussed",
            "--fingerprint",
        ])
        .stdout
        .trim()
        .to_owned();
    assert_ne!(before, after, "the fingerprint did not move with the terms");
    let fingerprint = || {
        world
            .run(&[
                "boundary",
                "validate-envelope",
                "--run",
                "bussed",
                "--fingerprint",
            ])
            .stdout
            .trim()
            .to_owned()
    };
    // It moves with a repository's visibility too, and with a declaration that can no
    // longer be read — each a different key, so nothing cached before it is reused.
    declare_visibility(&world, &[("service", "private"), ("library", "private")]);
    let hidden = fingerprint();
    assert_ne!(
        after, hidden,
        "the fingerprint did not move with a visibility"
    );
    declare_visibility(&world, &[("service", "private"), ("library", "public")]);
    std::fs::write(
        private.checkout.join("private-terms.toml"),
        "schema_version = 1\nterms = [\n",
    )
    .expect("the declaration is broken");
    crate::harness::git(
        &world,
        &private.checkout,
        &["commit", "-qam", "chore: break it"],
    );
    let unreadable = fingerprint();
    assert_ne!(
        after, unreadable,
        "the fingerprint did not move with an unreadable declaration"
    );
    assert_ne!(hidden, unreadable);
    std::fs::write(
        private.checkout.join("private-terms.toml"),
        "schema_version = 1\nterms = [\"zephyrine\", \"quillwort\"]\n",
    )
    .expect("the declaration is restored");
    crate::harness::git(
        &world,
        &private.checkout,
        &["commit", "-qam", "chore: restore it"],
    );
    // The same bytes are judged again, through the bus and directly, and refused.
    refused_reply(&world, "bussed", &payload.to_string()).err_has("for a public node");
    validated(&world, "bussed", &payload).exited(1);
    let committed: Vec<Value> = world.events_of("bussed", "edit-committed");
    let notes = committed
        .iter()
        .filter(|event| event["payload"]["command"]["op"] == "note")
        .count();
    assert!(notes <= 1, "the refused note was committed: {committed:?}");
    world.release("held.go");
    world.release("generalize.go");
}

#[test]
fn a_direct_reply_and_note_meet_the_same_check_without_any_bus() {
    let (world, _) = held_mixed_run("direct", &["zephyrine"]);
    let leaking =
        json!({"version": 3, "commands": [note("examples", "follow the zephyrine layout")]});
    refused_reply(&world, "direct", &leaking.to_string()).err_has("for a public node");
    let unknown = json!({"version": 3, "commands": [note("nowhere", "anything")]});
    refused_reply(&world, "direct", &unknown.to_string());
    assert!(
        world
            .events_of("direct", "edit-committed")
            .iter()
            .all(|event| event["payload"]["command"]["op"] != "note"),
        "a refused note was committed"
    );
    // A surface raised at its own verb is text addressed to no node, so it is checked as
    // public before anything is queued.
    let refused = world.run(&[
        "surface",
        "direct",
        "--kind",
        "check-in",
        "--message",
        "the zephyrine step is slow",
    ]);
    refused.exited(REFUSED);
    names_no_node(&world, "direct", &refused.stderr);
    assert!(
        world
            .events_of("direct", "planner-surface-queued")
            .is_empty(),
        "a refused surface was queued"
    );
    world
        .run(&[
            "surface",
            "direct",
            "--kind",
            "check-in",
            "--message",
            "the examples step is slow",
        ])
        .exited(0);
    assert_eq!(
        world.events_of("direct", "planner-surface-queued").len(),
        1,
        "the clean surface was not queued"
    );
    let clean = json!({"version": 3, "commands": [note("examples", "follow the plain layout")]});
    let replied = world.run_with_stdin(&["reply", "direct"], &clean.to_string());
    assert!(
        [0, onepipeline::error::EXIT_QUEUED].contains(&replied.code),
        "{}",
        replied.stderr
    );
    world.release("generalize.go");
}

/// Commit a root `package.json` naming `package` in `repository`, so the boundary derives
/// that package name as one of its terms.
fn declare_package(world: &World, repository: &Repository, package: &str) {
    std::fs::write(
        repository.checkout.join("package.json"),
        json!({"name": package, "version": "0.0.0"}).to_string(),
    )
    .expect("the manifest is written");
    crate::harness::git(world, &repository.checkout, &["add", "-A"]);
    crate::harness::git(
        world,
        &repository.checkout,
        &["commit", "-m", "chore: declare a package"],
    );
    crate::harness::git(world, &repository.checkout, &["push", "origin", "main"]);
}

fn declare_phrases(world: &World, document: &str) {
    std::fs::write(world.onevcs_home().join("public-phrases.yml"), document)
        .expect("the public phrase file is written");
}

/// A synthetic host public phrase: the private package name `qorv` after a hyphen.
const PHRASES: &str = "version: 1\nphrases:\n  - relay-qorv\n";

fn replied(world: &World, run: &str, envelope: &Value) {
    let replied = world.run_with_stdin(&["reply", run], &envelope.to_string());
    assert!(
        [0, onepipeline::error::EXIT_QUEUED].contains(&replied.code),
        "{}",
        replied.stderr
    );
}

#[test]
fn a_host_public_phrase_passes_a_direct_note_and_the_bare_term_beside_it_is_refused() {
    let (world, private) = held_mixed_run("phrased", &[]);
    declare_package(&world, &private, "qorv");
    let phrased = json!({"version": 3, "commands": [note("examples", "restart relay-qorv")]});
    // Without the phrase file the package name inside the phrase is a hit like any other.
    refused_reply(&world, "phrased", &phrased.to_string()).err_has("for a public node");

    declare_phrases(&world, PHRASES);
    replied(&world, "phrased", &phrased);
    validated(&world, "phrased", &phrased).exited(exit_for("pass"));
    // The phrase exempts only the occurrence inside it: the bare term beside it is refused,
    // in words that do not repeat it.
    let beside = json!({"version": 3, "commands": [
        note("examples", "restart relay-qorv, then qorv itself")
    ]});
    let refused = refused_reply(&world, "phrased", &beside.to_string());
    refused.err_has("for a public node");
    assert!(!refused.stderr.contains("qorv"), "{}", refused.stderr);
    validated(&world, "phrased", &beside).exited(exit_for("refuse"));
    let notes: Vec<String> = world
        .events_of("phrased", "edit-committed")
        .iter()
        .filter(|event| event["payload"]["command"]["op"] == "note")
        .map(|event| event["payload"]["command"]["text"].to_string())
        .collect();
    assert!(
        notes.iter().all(|text| !text.contains("itself")),
        "the refused note was committed: {notes:?}"
    );
    world.release("generalize.go");
}

#[test]
fn a_payload_passed_under_a_host_phrase_is_judged_again_once_the_phrase_is_removed() {
    let (world, private, _) = mixed_world("boundary-rephrased");
    declare_terms(&world, &private, &[]);
    declare_package(&world, &private, "qorv");
    declare_phrases(&world, PHRASES);
    world.script("generalize.wait", "hold");
    let cache = bussed_run(&world, "rephrased");

    let payload = json!({"version": 3, "commands": [note("examples", "restart relay-qorv")]});
    let before = fingerprint_of(&world, "rephrased");
    replied(&world, "rephrased", &payload);
    let cached = std::fs::read_dir(&cache)
        .map(|dir| dir.count())
        .unwrap_or(0);
    assert!(
        cached > 0,
        "the bus kept no pass, so it never ran the validator"
    );

    // Adding a phrase, changing one, and a file that cannot be read are each a new key.
    declare_phrases(
        &world,
        "version: 1\nphrases:\n  - relay-qorv\n  - dock-qorv\n",
    );
    let added = fingerprint_of(&world, "rephrased");
    assert_ne!(
        before, added,
        "the fingerprint did not move with an added phrase"
    );
    declare_phrases(&world, "version: 1\nphrases:\n  - dock-qorv\n");
    let changed = fingerprint_of(&world, "rephrased");
    assert_ne!(
        before, changed,
        "the fingerprint did not move with a changed phrase"
    );
    assert_ne!(added, changed);
    declare_phrases(&world, "version: 1\nphrases: [relay-qorv\n");
    let unreadable = fingerprint_of(&world, "rephrased");
    assert_ne!(
        before, unreadable,
        "the fingerprint did not move with an unreadable phrase file"
    );

    // The phrase the payload rested on is removed: the same bytes are judged again,
    // through the bus and directly, and refused.
    declare_phrases(&world, "version: 1\nphrases: []\n");
    assert_ne!(before, fingerprint_of(&world, "rephrased"));
    refused_reply(&world, "rephrased", &payload.to_string()).err_has("for a public node");
    validated(&world, "rephrased", &payload).exited(exit_for("refuse"));
    let notes = world
        .events_of("rephrased", "edit-committed")
        .iter()
        .filter(|event| event["payload"]["command"]["op"] == "note")
        .count();
    assert!(notes <= 1, "the refused note was committed again");
    world.release("held.go");
    world.release("generalize.go");
}

#[test]
fn a_malformed_host_phrase_file_leaves_a_screened_note_unavailable_never_passed() {
    let (world, private) = held_mixed_run("misphrased", &[]);
    declare_package(&world, &private, "qorv");
    declare_phrases(
        &world,
        "version: 1\nphrases:\n  - relay-qorv\nextra: true\n",
    );
    let phrased = json!({"version": 3, "commands": [note("examples", "restart relay-qorv")]});
    validated(&world, "misphrased", &phrased)
        .exited(exit_for("unavailable"))
        .err_has("could not judge");
    let replied = world.run_with_stdin(&["reply", "misphrased"], &phrased.to_string());
    // It is refused as unjudgeable, naming onevcs's own reason, and quotes no phrase.
    replied.exited(REFUSED).err_has("could not judge");
    assert!(
        replied.stderr.contains("public-phrases"),
        "the refusal does not name the public-phrases reason: {}",
        replied.stderr
    );
    assert!(!replied.stderr.contains("relay-qorv"), "{}", replied.stderr);
    assert!(
        world
            .events_of("misphrased", "edit-committed")
            .iter()
            .all(|event| event["payload"]["command"]["op"] != "note"),
        "a note the boundary could not judge was committed"
    );
    // Repaired, the same note passes.
    declare_phrases(&world, PHRASES);
    validated(&world, "misphrased", &phrased).exited(exit_for("pass"));
    world.release("generalize.go");
}

/// What the reconciler answered each queued envelope with, by envelope id.
#[cfg(unix)]
fn outcome_of(world: &World, run: &str, id: u64) -> Option<Value> {
    world
        .command_outcomes(run)
        .into_iter()
        .find(|outcome| outcome["id"].as_u64() == Some(id))
}

#[cfg(unix)]
#[test]
fn an_envelope_queued_past_every_submission_check_and_one_replayed_by_an_adopter_meet_the_check() {
    let (world, _) = held_mixed_run("replayed", &["zephyrine"]);
    // Queued straight onto the run's own bus, as a host's channel server queues one:
    // no `reply` judged it, so the reconciler is the first to.
    crate::malformed_envelopes::sent_through_the_bus(
        &world,
        "replayed",
        &json!({"version": 3, "commands": [note("examples", "follow the zephyrine layout")]}),
    );
    world.until("the driver to answer the queued envelope", |world| {
        outcome_of(world, "replayed", 0).is_some()
    });
    let answered = outcome_of(&world, "replayed", 0).expect("an outcome");
    assert!(
        answered.to_string().contains("for a public node"),
        "the queued leak was not refused by the boundary: {answered}"
    );

    // With the driver gone, a second one waits in the queue for whoever takes the run
    // over; the adopter replays it through the same check.
    crate::harness::end_driver(&world, "replayed");
    crate::malformed_envelopes::sent_through_the_bus(
        &world,
        "replayed",
        &json!({"version": 3, "commands": [
            {"op": "amend", "id": "examples", "text": "match the zephyrine output"}
        ]}),
    );
    world.run(&["adopt", "replayed", "--detach"]).exited(0);
    world.until("the adopter to answer the replayed envelope", |world| {
        outcome_of(world, "replayed", 1).is_some()
    });
    let answered = outcome_of(&world, "replayed", 1).expect("an outcome");
    assert!(
        answered.to_string().contains("for a public node"),
        "the replayed leak was not refused by the boundary: {answered}"
    );
    assert!(
        world
            .events_of("replayed", "edit-committed")
            .iter()
            .all(|event| !event["payload"].to_string().contains("zephyrine")),
        "a refused leak was committed"
    );
    world.release("generalize.go");
}

/// A world for the run term scope: the private `service` (identity A) and `beta`
/// (identity B), the public `library`, and a plan store whose configuration opts into
/// the public boundary, so every write a run projects onto it is checked.
fn scoped_world(name: &str) -> (World, Repository, Repository, Repository) {
    let (world, a, library) = mixed_world(name);
    let b = world.extra_repository("beta");
    declare_visibility(
        &world,
        &[
            ("service", "private"),
            ("beta", "private"),
            ("library", "public"),
        ],
    );
    let onevcs = crate::harness::onevcs_binary()
        .to_string_lossy()
        .into_owned();
    let world = world
        .with_env(
            "ONETASKGRAPH_WRITE_POLICY__CHECK_COMMAND",
            &json!([
                onevcs,
                "boundary",
                "check",
                "--destination",
                "public",
                "--input",
                "-"
            ])
            .to_string(),
        )
        .with_env(
            "ONETASKGRAPH_WRITE_POLICY__VISIBILITY_COMMAND",
            &format!("{onevcs},boundary,inspect,--input,-,--json"),
        );
    (world, a, b, library)
}

/// A public node in `library` whose work is a file saying `said`.
fn saying(world: &World, id: &str, said: &str) -> Value {
    world.script(&format!("{id}.work"), &format!("{said}\n"));
    public(id, &[])
}

/// The detail a node settled with.
fn detail_of(world: &World, run: &str, node: &str) -> String {
    let detail = world
        .events_of(run, "node-settled")
        .into_iter()
        .rev()
        .find(|event| event["labels"]["node"] == node)
        .map(|event| {
            event["payload"]["detail"]
                .as_str()
                .unwrap_or_default()
                .to_owned()
        })
        .unwrap_or_default();
    names_no_node(world, run, &detail);
    detail
}

/// What the write-back recorded of each attempt to project the run onto its store.
fn projections(world: &World, run: &str) -> String {
    std::fs::read_to_string(world.run_file(run, "writeback-projections.jsonl")).unwrap_or_default()
}

#[test]
fn a_run_naming_a_but_not_b_refuses_as_owner_name_and_passes_bs_through_every_check() {
    let (world, _, _, library) = scoped_world("scope-a-not-b");
    // Two exports: one whose example names A, one whose example names only B.
    world.script("gen-a.work-at", "examples/generic/a.md");
    world.script("gen-a.work", "copied from owner/service\n");
    world.script("gen-b.work-at", "examples/generic/b.md");
    world.script("gen-b.work", "copied from owner/beta\n");
    let mut edge_a = edge("gen-a", "cons-a");
    edge_a["target_directory"] = json!("examples/a");
    let mut edge_b = edge("gen-b", "cons-b");
    edge_b["target_directory"] = json!("examples/b");
    let plan = mixed_plan(
        "scoped",
        vec![
            producer("gen-a", &[]),
            producer("gen-b", &[]),
            public("cons-a", &["gen-a"]),
            public("cons-b", &["gen-b"]),
            // Two publications: one naming A, one naming only B.
            saying(&world, "pub-a", "names owner/service"),
            saying(&world, "pub-b", "names owner/beta"),
        ],
        vec![edge_a, edge_b],
    );
    let project = world.plan("scoped", &plan);
    world.run(&["start", &project, "--attach"]).settled();

    // Export: A's name refused, B's passed.
    assert_eq!(
        settled(&world, "scoped", "cons-a")["outcome"],
        "infrastructure-failure"
    );
    assert!(
        detail_of(&world, "scoped", "cons-a")
            .contains("the export is refused: it carries a private term"),
        "{}",
        detail_of(&world, "scoped", "cons-a")
    );
    assert_eq!(
        settled(&world, "scoped", "cons-b")["status"],
        "done",
        "{}",
        world.dump()
    );
    // Publication: A's name refused, B's passed.
    assert_ne!(settled(&world, "scoped", "pub-a")["status"], "done");
    assert!(
        detail_of(&world, "scoped", "pub-a").contains("public output carries a term"),
        "{}",
        detail_of(&world, "scoped", "pub-a")
    );
    assert_eq!(
        settled(&world, "scoped", "pub-b")["status"],
        "done",
        "{}",
        world.dump()
    );

    // The bus validator, over the same run: A's name refused, B's passed.
    validated(
        &world,
        "scoped",
        &json!({"version": 3, "commands": [note("cons-b", "keep owner/service out")]}),
    )
    .exited(1);
    validated(
        &world,
        "scoped",
        &json!({"version": 3, "commands": [note("cons-b", "owner/beta is fine to name")]}),
    )
    .exited(0);

    // Plan-store writes, in a second run naming A: a node an edit adds is created on the
    // store by the write-back, so its whole task is a write the store checks. One citing
    // only B is created; one citing A is refused before the store is written.
    world.script("gen-c.wait", "hold");
    let leaking = world.plan(
        "leaking",
        &mixed_plan(
            "leaking",
            vec![producer("gen-c", &[]), public("cons-c", &["gen-c"])],
            vec![edge("gen-c", "cons-c")],
        ),
    );
    world.run(&["start", &leaking, "--detach"]).exited(0);
    world.until("the producer to be in flight", |world| {
        !world.events_of("leaking", "node-dispatched").is_empty()
    });
    let citing = |id: &str, cited: &str| {
        let mut node = lifecycle(id, &[]);
        node["parked"] = json!(true);
        node["task"] = json!(format!(
            "## What\nShip {id}.\n\n## Why\nIt cites {cited}.\n\n## Acceptance criteria\n- {id} is published."
        ));
        node
    };
    reply(
        &world,
        "leaking",
        json!([{"op": "add", "node": citing("cites-b", "owner/beta")}]),
    );
    world.until("the node citing B to reach the store", |world| {
        world
            .store_tasks(&leaking)
            .iter()
            .any(|task| task.to_string().contains("It cites owner/beta."))
    });
    reply(
        &world,
        "leaking",
        json!([{"op": "add", "node": citing("cites-a", "owner/service")}]),
    );
    world.until("the write-back to be refused", |world| {
        projections(world, "leaking").contains("boundary-refused")
    });
    let projected = projections(&world, "leaking");
    assert!(
        !projected.contains("owner/service"),
        "the refusal named the term: {projected}"
    );
    assert!(
        world
            .store_tasks(&leaking)
            .iter()
            .all(|task| !task.to_string().contains("It cites owner/service.")),
        "the refused write reached the store"
    );
    world.release("gen-c.go");
    world.until("the second run to settle", |world| {
        world.run_file("leaking", "result.json").is_file()
            || world
                .events_of("leaking", "driver-exited")
                .iter()
                .any(|_| true)
    });

    // Outside any run, the host's registered private identities decide: B is one, so a
    // public branch naming it is refused although no run ever named B.
    crate::harness::git(
        &world,
        &library.checkout,
        &["checkout", "-q", "-b", "notes"],
    );
    std::fs::write(library.checkout.join("NOTES.md"), "see owner/beta\n").expect("a note");
    crate::harness::git(&world, &library.checkout, &["add", "-A"]);
    crate::harness::git(
        &world,
        &library.checkout,
        &["commit", "-qm", "docs: add notes"],
    );
    crate::harness::git(&world, &library.checkout, &["checkout", "-q", "main"]);
    let outside = world.run(&[
        "publish-branch",
        "notes",
        "--repo",
        "library",
        "--title",
        "docs: add notes",
    ]);
    assert_ne!(outside.code, 0, "{}", outside.stdout);
    assert!(
        format!("{}{}", outside.stdout, outside.stderr).contains("public output carries a term"),
        "{}\n{}",
        outside.stdout,
        outside.stderr
    );
}

#[test]
fn a_plan_naming_no_private_repository_derives_no_term_even_where_the_registry_cannot() {
    let (world, a, _, _) = scoped_world("scope-empty");
    // A third registered private identity whose committed declaration cannot be read:
    // every check scoped to the whole registry is unavailable while it stands.
    let c = world.extra_repository("gamma");
    declare_visibility(
        &world,
        &[
            ("service", "private"),
            ("beta", "private"),
            ("gamma", "private"),
            ("library", "public"),
        ],
    );
    std::fs::write(
        c.checkout.join("private-terms.toml"),
        "schema_version = 1\nterms = [\n",
    )
    .expect("a broken declaration");
    crate::harness::git(&world, &c.checkout, &["add", "-A"]);
    crate::harness::git(&world, &c.checkout, &["commit", "-qm", "chore: break it"]);
    let registry_scoped =
        onepipeline_testfakes::profile::process::Command::new(crate::harness::onevcs_binary())
            .args([
                "boundary",
                "check",
                "--destination",
                "public",
                "--input",
                "-",
            ])
            .env("ONEVCS_HOME", world.onevcs_home())
            .env("GIT_CONFIG_GLOBAL", world.gitconfig())
            .env("ONEVCS_GH", crate::harness::double("fake-gh"))
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .and_then(|mut child| {
                use std::io::Write;
                child
                    .stdin
                    .take()
                    .expect("a stdin")
                    .write_all(br#"{"destination":"public","text":["nothing at all"]}"#)?;
                child.wait_with_output()
            })
            .expect("onevcs runs");
    assert!(
        !matches!(registry_scoped.status.code(), Some(0 | 1)),
        "a registry-scoped check decided: {}",
        String::from_utf8_lossy(&registry_scoped.stdout)
    );
    drop(a);

    // An all-public plan: its node's task and its publication name both A and B.
    let mut named = saying(&world, "notes", "names owner/service and owner/beta");
    named["task"] = json!(
        "## What\nShip notes.\n\n## Why\nIt cites owner/service and owner/beta.\n\n\
         ## Acceptance criteria\n- notes is published."
    );
    let project = world.plan(
        "public-only",
        &mixed_plan("public-only", vec![named], vec![]),
    );
    world.run(&["start", &project, "--attach"]).settled();
    assert_eq!(
        settled(&world, "public-only", "notes")["status"],
        "done",
        "{}",
        world.dump()
    );
    let projected = projections(&world, "public-only");
    assert!(
        !projected.contains("boundary"),
        "a plan-store write met the boundary: {projected}"
    );
    let stored = world.store_tasks(&project);
    assert!(
        stored
            .iter()
            .any(|task| task.to_string().contains("owner/service and owner/beta")),
        "the plan store does not hold the run's task: {stored:?}"
    );
    validated(
        &world,
        "public-only",
        &json!({"version": 3, "commands": [note("notes", "owner/service and owner/beta")]}),
    )
    .exited(0);
    // A plan that is not mixed passes without resolving the nodes a command names...
    validated(
        &world,
        "public-only",
        &json!({"version": 3, "commands": [note("nowhere", "owner/service")]}),
    )
    .exited(exit_for("pass"));
    // ...and what is judged is the plan the envelope would leave: one adding a private
    // node makes it mixed, where a node it does not hold has no clearance to judge by.
    let mut hidden = crate::harness::agent("hidden", &[]);
    hidden["classification"] = json!("private");
    validated(
        &world,
        "public-only",
        &json!({"version": 3, "commands": [
            {"op": "add", "node": hidden},
            note("nowhere", "owner/service"),
        ]}),
    )
    .exited(exit_for("unavailable"));
}

#[test]
fn a_live_edit_naming_b_puts_b_in_the_run_scope_for_the_validator_replies_and_store_writes() {
    let (world, _, _, _) = scoped_world("scope-edit");
    world.script("generalize.wait", "hold");
    // The producer's example names B, which the run does not name when it starts.
    world.script("generalize.work-at", "examples/generic/sample.md");
    world.script("generalize.work", "modelled on owner/beta\n");
    let project = world.plan("grown", &exported_plan("grown"));
    world.run(&["start", &project, "--detach"]).exited(0);
    world.until("the producer to be in flight", |world| {
        !world.events_of("grown", "node-dispatched").is_empty()
    });
    world.until("the write-back to project the run", |world| {
        !projections(world, "grown").is_empty()
    });
    assert!(!projections(&world, "grown").contains("boundary"));
    let naming_b = json!({"version": 3, "commands": [note("examples", "cite owner/beta")]});
    validated(&world, "grown", &naming_b).exited(0);

    // A node in B's repository joins the plan.
    let mut in_b = lifecycle("in-beta", &[]);
    in_b["repo"] = json!("beta");
    in_b["parked"] = json!(true);
    reply(&world, "grown", json!([{"op": "add", "node": in_b}]));
    world.until("the edit to commit", |world| {
        world
            .events_of("grown", "edit-committed")
            .iter()
            .any(|event| event["payload"]["command"]["op"] == "add")
    });
    validated(&world, "grown", &naming_b).exited(1);
    refused_reply(&world, "grown", &naming_b.to_string());
    // The write-back's retained store checks over the new scope too: the node it creates
    // names B's repository, which the store, now deriving B's terms, refuses to put on a
    // plans source that is not private.
    world.until("the write-back to meet the new scope", |world| {
        projections(world, "grown").contains("boundary-refused")
    });
    // And the consumer dispatched after the edit exports over the new scope: the example
    // naming B is refused.
    world.release("generalize.go");
    until_settled(&world, "grown", "examples");
    let detail = detail_of(&world, "grown", "examples");
    assert!(
        detail.contains("the export is refused: it carries a private term"),
        "{detail}"
    );
    assert!(tasks_of(&world, "examples").is_empty());
}

/// A world whose plans source is the **private canonical home**: `plans` declared
/// `visibility: private` and routing a task of the public repository to `views`, a source
/// declared public, where the store files that task's neutral public projection; `draft`, a
/// private source a planner authors in; and the store's boundary screening on, through the
/// linked `onevcs`'s own `boundary` commands.
fn private_home_world(name: &str) -> (World, Repository, Repository) {
    let (world, private, library) = mixed_world(name);
    let onevcs = crate::harness::onevcs_binary()
        .to_string_lossy()
        .into_owned();
    let draft = world.root.join("draft-store");
    let views = world.root.join("views-store");
    let world = world
        .with_env("ONETASKGRAPH_SOURCES__PLANS__VISIBILITY", "private")
        .with_env("ONETASKGRAPH_SOURCES__PLANS__ROUTES__0__TO", "views")
        .with_env(
            "ONETASKGRAPH_SOURCES__PLANS__ROUTES__0__REPOSITORIES",
            "github.com/owner/library",
        )
        .with_env("ONETASKGRAPH_SOURCES__DRAFT__PLUGIN", "local-md")
        .with_env("ONETASKGRAPH_SOURCES__DRAFT__VISIBILITY", "private")
        .with_env(
            "ONETASKGRAPH_SOURCES__DRAFT__CONFIG__ROOT",
            &draft.to_string_lossy(),
        )
        .with_env("ONETASKGRAPH_SOURCES__VIEWS__PLUGIN", "local-md")
        .with_env("ONETASKGRAPH_SOURCES__VIEWS__VISIBILITY", "public")
        .with_env(
            "ONETASKGRAPH_SOURCES__VIEWS__CONFIG__ROOT",
            &views.to_string_lossy(),
        )
        .with_env(
            "ONETASKGRAPH_WRITE_POLICY__CHECK_COMMAND",
            &format!("{onevcs},boundary,check,--destination,public,--input,-"),
        )
        .with_env(
            "ONETASKGRAPH_WRITE_POLICY__VISIBILITY_COMMAND",
            &format!("{onevcs},boundary,inspect,--input,-,--json"),
        );
    (world, private, library)
}

/// Run the standalone store's own command line under the world's environment.
fn store_cli(world: &World, args: &[&str]) -> crate::harness::Run {
    let mut command = store_cli_command(world);
    command.args(args);
    world.run_on(command, &format!("onetaskgraph {}", args.join(" ")))
}

/// The standalone store's own command line, under the world's environment.
pub(crate) fn store_cli_command(world: &World) -> onepipeline_testfakes::profile::process::Command {
    let template = world.cmd(&[]);
    let mut command = onepipeline_testfakes::profile::process::Command::new(
        crate::harness::onetaskgraph_binary(),
    );
    for (key, value) in template.get_envs() {
        match value {
            Some(value) => command.env(key, value),
            None => command.env_remove(key),
        };
    }
    if let Some(dir) = template.get_current_dir() {
        command.current_dir(dir);
    }
    command
}

/// Author `plan` in the private `draft` source, then have the store copy it into the private
/// home the way a planner routes one, returning the home project the run launches from.
fn routed_into_private_home(world: &World, name: &str, plan: &Value) -> String {
    let drafted = world.plan_in(&world.root.join("draft-store"), name, plan);
    let identifier = drafted
        .strip_prefix("plans:")
        .expect("a project of the draft root");
    for root in [world.store(), world.root.join("views-store")] {
        std::fs::create_dir_all(root).expect("a source root");
    }
    let copied = store_cli(
        world,
        &[
            "project",
            "copy",
            &format!("draft:{identifier}"),
            "--to",
            "plans",
            "--no-link",
        ],
    );
    copied.exited(0);
    format!("plans:{identifier}")
}

/// Every file under `root`, by its path relative to it, with what it holds.
fn files_under(root: &std::path::Path) -> Vec<(String, String)> {
    let mut found = Vec::new();
    let mut pending = vec![root.to_path_buf()];
    while let Some(dir) = pending.pop() {
        for entry in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.is_dir() {
                pending.push(path);
            } else {
                let relative = path
                    .strip_prefix(root)
                    .expect("under the root")
                    .to_string_lossy()
                    .into_owned();
                found.push((relative, std::fs::read_to_string(&path).unwrap_or_default()));
            }
        }
    }
    found.sort();
    found
}

/// What the drafter of `node` was handed, read off its launches.
fn drafter_inputs(world: &World, node: &str) -> Vec<String> {
    let named = format!("onepipeline.node={node}");
    world
        .invocations()
        .into_iter()
        .filter(|call| {
            call["tool"] == "oneagentgraph"
                && call["args"].as_array().is_some_and(|args| {
                    args.iter()
                        .any(|arg| arg == "onepipeline.persona=pr-author")
                        && args.iter().any(|arg| arg == named.as_str())
                })
        })
        .filter_map(|call| crate::harness::task_handed(&call))
        .collect()
}

/// A private coordinating project holds a private preserved producer and a public consumer,
/// each classified by its own task and nothing set on the plan: it checks, launches and
/// settles, the consumer starting from one neutral export commit, and nothing public names
/// the private side — while the store screens every write and keeps the consumer's public
/// projection, which the run never reads as a node of its own.
#[test]
fn a_private_coordinating_project_runs_its_public_consumer_from_a_screened_export() {
    let (world, private, library) = private_home_world("boundary-private-home");
    declare_terms(&world, &private, &["zephyrine"]);
    // Synthetic private names throughout: the plan, the producer's id and title, and the
    // private repository, each carrying the private term.
    let mut generalize = producer("zephyrine-producer", &[]);
    generalize["title"] = json!("feat: the zephyrine generalizer");
    generalize["repo"] = json!("github.com/owner/service");
    generalize["classification"] = json!("private");
    let mut consumer = public("examples", &["zephyrine-producer"]);
    consumer["repo"] = json!("github.com/owner/library");
    consumer["title"] = json!("feat: add examples");
    world.script("zephyrine-producer.work-at", "examples/generic/sample.md");
    world.script("zephyrine-producer.work", "a generic example\n");
    world.script("examples.work-at", "consumer.md");
    world.script("examples.work", "what the public task built on it\n");
    let plan = mixed_plan(
        "zephyrine-coordination",
        vec![generalize, consumer],
        vec![edge("zephyrine-producer", "examples")],
    );
    let project = routed_into_private_home(&world, "zephyrine-coordination", &plan);
    let identifier = project.strip_prefix("plans:").expect("a plans project");

    // The home is private and holds both tasks canonically; the consumer keeps its own
    // public visibility, and the store made it a neutral projection in `views`.
    let home = std::fs::read_to_string(
        world
            .store()
            .join("projects")
            .join(format!("{identifier}.md")),
    )
    .expect("the private home project");
    assert!(home.contains("classification: private"), "{home}");
    assert!(home.contains("onetaskgraph.public_projections"), "{home}");
    // No classification setting, mode or required key on the plan: only the plan's own
    // fields and what the store records of its copy.
    for word in ["visibility", "mode", "onepipeline.classification"] {
        assert!(
            !home.contains(word),
            "the plan carries a {word} setting:\n{home}"
        );
    }
    let canonical = files_under(&world.store().join("tasks").join(identifier));
    assert_eq!(canonical.len(), 2, "{canonical:?}");
    let views = files_under(&world.root.join("views-store"));
    let view_tasks: Vec<&(String, String)> = views
        .iter()
        .filter(|(path, _)| path.starts_with("tasks"))
        .collect();
    assert_eq!(view_tasks.len(), 1, "{views:?}");

    // It checks as one plan of two nodes, and launches without any setting.
    world.run(&["plan", "check", &project]).exited(0);
    let graph = world.pr_author_graph();
    world.script(
        "pr-author.body",
        "## What\nGeneric examples, and what built on them.\n",
    );
    world
        .run(&["start", &project, "--pr-author-graph", &graph, "--attach"])
        .settled();
    let run = "zephyrine-coordination";

    // The plan of record is the canonical graph: the two tasks the home holds, the
    // projection never a third, each node classified by its own task.
    let launched = world.run_json(run, "plan.json");
    let nodes: Vec<(String, Value)> = launched["tasks"]
        .as_array()
        .expect("the launched nodes")
        .iter()
        .map(|node| {
            (
                node["id"].as_str().unwrap_or_default().to_owned(),
                node["classification"].clone(),
            )
        })
        .collect();
    assert_eq!(
        nodes,
        [
            ("zephyrine-producer".to_owned(), json!("private")),
            ("examples".to_owned(), Value::Null),
        ],
        "{launched}"
    );

    let producer_node = settled(&world, run, "zephyrine-producer");
    assert_eq!(
        producer_node["outcome"],
        "preserved",
        "{producer_node}\n{}",
        world.dump()
    );
    let consumer_node = settled(&world, run, "examples");
    assert_eq!(
        consumer_node["status"],
        "done",
        "{consumer_node}\n{}",
        world.dump()
    );

    // The export is one neutral commit on the public base, which the consumer's work landed
    // on top of: the public base now holds the exported example and the consumer's own file.
    git_out(&world, &library.checkout, &["fetch", "origin"]);
    let recorded = world.run_json(run, "exports.json");
    let recorded = recorded.as_array().expect("a list of exports");
    assert_eq!(recorded.len(), 1, "{recorded:?}");
    let export_commit = recorded[0]["exported_head"]
        .as_str()
        .expect("the export's head")
        .to_owned();
    let shown = git_out(
        &world,
        &library.checkout,
        &[
            "show",
            "--no-patch",
            "--format=%an <%ae>|%s",
            &export_commit,
        ],
    );
    assert_eq!(
        shown,
        "Example Export <export@example.invalid>|Add generic example fixtures"
    );
    assert_eq!(
        git_out(
            &world,
            &library.checkout,
            &["show", "origin/main:examples/sample.md"]
        ),
        "a generic example"
    );
    assert_eq!(
        git_out(
            &world,
            &library.checkout,
            &["show", "origin/main:consumer.md"]
        ),
        "what the public task built on it"
    );

    // Nothing public names the private side: its term, the private repository, the plan,
    // the producer's id, branch and head, or where the private side lives on disk.
    let private_names: Vec<String> = vec![
        "zephyrine".to_owned(),
        "owner/service".to_owned(),
        "zephyrine-producer".to_owned(),
        identifier.to_owned(),
        "draft-store".to_owned(),
        world.store().to_string_lossy().into_owned(),
        private.checkout.to_string_lossy().into_owned(),
        producer_node["branch"]
            .as_str()
            .expect("a kept branch")
            .to_owned(),
        producer_node["head"]
            .as_str()
            .expect("a kept head")
            .to_owned(),
    ];
    let clean = |surface: &str, text: &str| {
        for name in &private_names {
            assert!(
                !text.contains(name.as_str()),
                "{surface} names {name}:\n{text}"
            );
        }
    };
    let tasks = tasks_of(&world, "examples");
    assert!(!tasks.is_empty(), "{}", world.dump());
    for task in &tasks {
        clean("the consumer's task", task);
    }
    let drafts = drafter_inputs(&world, "examples");
    assert!(!drafts.is_empty(), "the consumer was not drafted for");
    for draft in &drafts {
        clean("the consumer's drafter input", draft);
        assert!(draft.contains("$ONEPIPELINE_RUN_ID"), "{draft}");
    }
    clean(
        "the consumer's branch",
        consumer_node["branch"].as_str().unwrap_or_default(),
    );
    clean(
        "the public history and its change descriptions",
        &git_out(
            &world,
            &library.checkout,
            &["log", "--all", "--format=%an %ae %s%n%b"],
        ),
    );
    // The projection is the consumer's own task and status only: no dependency, no link
    // back, no name of the private plan — and the store mirrored its settled status there.
    let views = files_under(&world.root.join("views-store"));
    for (path, held) in &views {
        clean(&format!("the public projection {path}"), held);
        assert!(!held.contains("depends_on"), "{path}:\n{held}");
        assert!(!held.contains("onetaskgraph.origin"), "{path}:\n{held}");
    }
    let (_, view) = views
        .iter()
        .find(|(path, _)| path.starts_with("tasks"))
        .expect("the consumer's projection");
    assert!(view.contains("title: 'feat: add examples'"), "{view}");
    assert!(view.contains("status: done"), "{view}");
}

/// A private coordinating plan homed on a source the default sources leave out reads its
/// home's tasks from that source and its members' from theirs, so it checks and launches with
/// every node. The reader once asked the defaults, which the store narrows to the home's own
/// source — so a home they did not name was dropped, and the plan read as the neutral view of
/// its public task alone, refused as an export edge whose producer is no node of the plan.
#[test]
fn a_private_coordinating_plan_homed_off_the_default_sources_checks_and_launches_every_node() {
    let (world, _, library) = private_home_world("boundary-home-off-defaults");
    // Every source but the home's.
    let world = world.with_env("ONETASKGRAPH_DEFAULT_SOURCES", "draft,views");
    world.script("generalize.work-at", "examples/generic/sample.md");
    world.script("generalize.work", "a generic example\n");
    world.script("examples.work-at", "consumer.md");
    world.script("examples.work", "what the public task built on it\n");
    let run = "off-defaults";
    let project = routed_into_private_home(&world, run, &Home::Private.exported_plan(run));
    assert!(project.starts_with("plans:"), "{project}");

    let checked = world.run(&["plan", "check", &project, "--json"]);
    checked.exited(0);
    let answered: Value = serde_json::from_str(checked.stdout.trim()).expect("one JSON object");
    assert_eq!(answered["accepted"], json!(true), "{answered}");
    assert_eq!(answered["refusals"], json!([]), "{answered}");

    world.run(&["start", &project, "--attach"]).settled();
    let launched = world.run_json(run, "plan.json");
    let ids: Vec<&str> = launched["tasks"]
        .as_array()
        .expect("the launched nodes")
        .iter()
        .filter_map(|node| node["id"].as_str())
        .collect();
    assert_eq!(ids, ["generalize", "examples"], "{launched}");
    let repositories: Vec<&Value> = launched["tasks"]
        .as_array()
        .expect("the launched nodes")
        .iter()
        .map(|node| &node["repo"])
        .collect();
    assert_ne!(repositories[0], repositories[1], "{launched}");

    for node in ["generalize", "examples"] {
        let settled = settled(&world, run, node);
        assert_eq!(settled["status"], "done", "{settled}\n{}", world.dump());
    }
    // Each was dispatched in its own repository: the producer kept its branch in the private
    // one, and the consumer's session opened on the export into the public one.
    let recorded = world.run_json(run, "exports.json");
    let recorded = recorded.as_array().expect("a list of exports");
    assert_eq!(recorded.len(), 1, "{recorded:?}");
    assert_eq!(recorded[0]["producer"], "generalize", "{recorded:?}");
    assert_ne!(recorded[0]["from"], recorded[0]["to"], "{recorded:?}");
    let exported = recorded[0]["exported"]
        .as_str()
        .expect("a branch")
        .to_owned();
    let opened: Vec<Value> = world
        .events_of(run, "session-opened")
        .into_iter()
        .filter(|event| event["labels"]["node"] == "examples")
        .collect();
    assert!(!opened.is_empty(), "{}", world.dump());
    for event in &opened {
        assert_eq!(event["payload"]["branch"], exported, "{event}");
    }
    git_out(&world, &library.checkout, &["fetch", "origin"]);
    assert_eq!(
        git_out(
            &world,
            &library.checkout,
            &["show", "origin/main:consumer.md"]
        ),
        "what the public task built on it"
    );
}

/// A private plan whose public task carries an anchor naming only itself — `<a id="…"></a>`,
/// what a plan-task template writes before a schema-2 budget — and an in-page link to it is
/// copied into the private home through the store this crate links, and the store's public
/// view of that task carries the anchor and the link as written. The store this was written
/// against refused any such tag as a local link, so no mixed plan with a budgeted public task
/// could be copied onto the board.
#[test]
fn a_private_plan_whose_public_task_carries_an_id_anchor_copies_through_the_linked_store() {
    let (world, _, _) = private_home_world("boundary-id-anchor");
    const ANCHOR: &str = "<a id=\"library-copy-seconds\"></a>";
    const LINK: &str = "[the budget](#library-copy-seconds)";
    // A parked private task of the private repository homes the plan privately.
    let mut inner = producer("inner", &[]);
    inner["repo"] = json!("github.com/owner/service");
    inner["classification"] = json!("private");
    inner["parked"] = json!(true);
    let mut budgeted = public("budgeted", &[]);
    budgeted["repo"] = json!("github.com/owner/library");
    budgeted["task"] = json!(format!(
        "## What\nShip budgeted, held to {LINK}.\n\n{ANCHOR}\n\n\
         | Budget | Limit |\n|---|---|\n| library copy seconds | 30 |\n\n\
         ## Acceptance criteria\n- budgeted is published."
    ));
    let plan = mixed_plan("anchored", vec![inner, budgeted], vec![]);
    let drafted = world.plan_in(&world.root.join("draft-store"), "anchored", &plan);
    let identifier = drafted
        .strip_prefix("plans:")
        .expect("a project of the draft root")
        .to_owned();
    for root in [world.store(), world.root.join("views-store")] {
        std::fs::create_dir_all(root).expect("a source root");
    }

    let draft = crate::harness::global(&format!("draft:{identifier}"));
    let report = world.on_onevcs(|| {
        world.store_call(|engine| async move {
            engine
                .copy(&onetaskgraph_core::CopyRequest {
                    items: onetaskgraph_core::CopyItems::new(vec![draft]).expect("one item"),
                    scope: onetaskgraph_core::CopyScope::Projects {
                        tasks: true,
                        documents: false,
                    },
                    destination: onetaskgraph_plugin_api::SourceName::new("plans")
                        .expect("a source name"),
                    status_policy: onetaskgraph_core::StatusPolicy::Source,
                    target_task: None,
                    into: None,
                    match_by: None,
                    recreate: false,
                    create: false,
                    dry_run: false,
                    comments: false,
                    no_link: true,
                    expect: None,
                    statuses: Vec::new(),
                    conditions: onetaskgraph_core::CopyConditions::default(),
                })
                .await
                .unwrap_or_else(|error| {
                    panic!("the linked store copies the plan with its id anchor: {error}")
                })
        })
    });
    assert!(!report.items.is_empty(), "{report:?}");

    // Both tasks are canonical in the private home, and the public one's view carries the
    // anchor and the link whose fragment names it, byte for byte.
    let canonical = files_under(&world.store().join("tasks").join(&identifier));
    assert_eq!(canonical.len(), 2, "{canonical:?}");
    let views: Vec<(String, String)> = files_under(&world.root.join("views-store"))
        .into_iter()
        .filter(|(path, _)| path.starts_with("tasks"))
        .collect();
    assert_eq!(views.len(), 1, "{views:?}");
    let view = &views[0].1;
    assert!(
        view.contains(ANCHOR) && view.contains(LINK),
        "the view lost the anchor or its link:\n{view}"
    );
    assert!(
        !view.contains(&identifier),
        "the view names the private plan:\n{view}"
    );
}

/// In a private canonical home, a public task stays subject to every refusal it always was:
/// the store refuses to project one carrying a private term, the engine refuses it at load and
/// at a live edit in neutral words, and an ordinary dependency or a private repository still
/// keeps private work out of public output. A neutral public task is a live edit like any
/// other, with nothing set on the plan.
#[test]
fn a_private_home_still_refuses_public_tasks_carrying_private_terms_and_private_context() {
    let home = Home::Private;
    let (world, private, _) = home.world("boundary-private-home-refusals");
    declare_terms(&world, &private, &["zephyrine"]);
    let named = |title: &str| {
        let mut consumer = home.public("examples", &["generalize"]);
        consumer["title"] = json!(title);
        mixed_plan(
            "named",
            vec![home.producer("generalize", &[]), consumer],
            vec![edge("generalize", "examples")],
        )
    };

    // The store screens the projection a routed copy would write, and writes no view.
    let drafted = world.plan_in(
        &world.root.join("draft-store"),
        "screened",
        &named("feat: add zephyrine examples"),
    );
    for root in [world.store(), world.root.join("views-store")] {
        std::fs::create_dir_all(root).expect("a source root");
    }
    let copied = store_cli(
        &world,
        &[
            "project",
            "copy",
            &drafted.replacen("plans:", "draft:", 1),
            "--to",
            "plans",
            "--no-link",
        ],
    );
    assert_ne!(copied.code, 0, "{}", copied.stdout);
    assert!(
        copied
            .stderr
            .contains("carries a term of a private repository"),
        "{}",
        copied.stderr
    );
    assert!(
        files_under(&world.root.join("views-store"))
            .iter()
            .all(|(_, held)| !held.contains("zephyrine")),
        "a view carries the private term"
    );

    // Written straight into the private home, the engine refuses it at load, naming nothing.
    let reason = refused_by_check(&world, "named", &named("feat: add zephyrine examples"));
    assert!(reason.contains("must be neutral"), "{reason}");
    names_none(&world, &reason, &["zephyrine"]);
    // An ordinary dependency into the public task, and a consumer naming the private
    // repository, are refused as they always were.
    let reason = refused_by_check(
        &world,
        "ordinary",
        &mixed_plan(
            "ordinary",
            vec![
                home.producer("generalize", &[]),
                home.public("examples", &["generalize"]),
            ],
            vec![],
        ),
    );
    assert!(reason.contains("ordinary dependency"), "{reason}");
    let mut leaking = home.public("examples", &["generalize"]);
    leaking["repo"] = json!("github.com/owner/service");
    let reason = refused_by_check(
        &world,
        "leaking",
        &mixed_plan(
            "leaking",
            vec![home.producer("generalize", &[]), leaking],
            vec![edge("generalize", "examples")],
        ),
    );
    assert!(
        reason.contains("an export consumer must be a public lifecycle node"),
        "{reason}"
    );

    // A live edit: the mixed plan loads with nothing set on it, a public task carrying the
    // term is refused before anything is committed, and a neutral one is taken.
    world.script("keep.wait", "hold");
    let mut plan = home.exported_plan("edited");
    plan["tasks"][1]["parked"] = json!(true);
    plan["tasks"]
        .as_array_mut()
        .expect("the plan's nodes")
        .push(crate::harness::agent("keep", &[]));
    let project = home.project(&world, "edited", &plan);
    world.run(&["start", &project, "--detach"]).exited(0);
    world.until("the keeper to be in flight", |world| {
        world
            .events_of("edited", "node-dispatched")
            .iter()
            .any(|event| event["labels"]["node"] == "keep")
    });
    let mut termed = home.public("more-examples", &[]);
    termed["title"] = json!("feat: more zephyrine examples");
    termed["parked"] = json!(true);
    let refused = world.run_with_stdin(
        &["reply", "edited"],
        &json!({"version": 3, "commands": [{"op": "add", "node": termed}]}).to_string(),
    );
    assert_eq!(refused.code, REFUSED, "{}", refused.stdout);
    assert!(
        refused
            .stderr
            .contains("the publication boundary refused `add` for a public node"),
        "{}",
        refused.stderr
    );
    assert!(!refused.stderr.contains("zephyrine"), "{}", refused.stderr);
    assert!(
        world.events_of("edited", "edit-committed").is_empty(),
        "a refused edit was committed"
    );
    let mut neutral = home.public("more-examples", &[]);
    neutral["parked"] = json!(true);
    reply(&world, "edited", json!([{"op": "add", "node": neutral}]));
    world.until("the neutral edit to commit", |world| {
        !world.events_of("edited", "edit-committed").is_empty()
    });
    world.release("keep.go");
}

/// In a private home, every task the run writes is canonical there and the store owns each
/// public view: a public task the run adds is created in the home with the neutral view the
/// store makes of it, never in the public source itself. What the store refuses about a view
/// reaches the run as a write-back failure in its own words and nothing else about the run
/// changes — a view a person deleted leaves its canonical task's status set and the mirror
/// refused, and an added task whose body links a local path is refused before anything is
/// written.
#[test]
fn a_projection_the_store_refuses_is_a_write_back_failure_and_the_run_goes_on() {
    let home = Home::Private;
    let (world, _, _) = home.world("boundary-projection-refusals");
    world.script("shown.work", "the public task's work\n");
    world.script("keep.wait", "hold");
    let mut shown = home.public("shown", &[]);
    shown["title"] = json!("feat: show the examples");
    // A parked private task of the private repository homes the plan privately.
    let mut inner = home.producer("inner", &[]);
    inner["parked"] = json!(true);
    let plan = mixed_plan(
        "projected",
        vec![inner, shown, crate::harness::agent("keep", &[])],
        vec![],
    );
    let project = home.project(&world, "projected", &plan);
    let identifier = project.strip_prefix("plans:").expect("a plans project");
    // A person deletes the public view before the run starts.
    let views = world.root.join("views-store");
    let view = files_under(&views)
        .into_iter()
        .find(|(path, _)| path.starts_with("tasks"))
        .expect("the public task's view")
        .0;
    std::fs::remove_file(views.join(&view)).expect("the view is deleted");

    world.run(&["start", &project, "--detach"]).exited(0);
    until_settled(&world, "projected", "shown");
    world.until("the mirror's refusal to be recorded", |world| {
        projections(world, "projected").contains("\"kind\":\"projection-not-mirrored\"")
    });
    // The canonical task takes its settled status; only the view the person deleted does not.
    let canonical = world
        .store()
        .join("tasks")
        .join(identifier)
        .join("001-shown.md");
    world.until("the canonical task to be done", |_| {
        std::fs::read_to_string(&canonical).is_ok_and(|held| held.contains("status: done"))
    });
    assert!(
        !views.join(&view).exists(),
        "the store wrote the deleted view back"
    );

    // A public task the run adds is created canonically in the private home, and the store
    // gives it its neutral view: nothing the run writes lands in the public source but that.
    let canonical_tasks = world.store().join("tasks").join(identifier);
    let mut added = home.public("added", &[]);
    added["parked"] = json!(true);
    reply(&world, "projected", json!([{"op": "add", "node": added}]));
    world.until("the added task's canonical item and its view", |_| {
        files_under(&canonical_tasks)
            .iter()
            .any(|(_, held)| held.contains("onepipeline.id: added"))
            && files_under(&views)
                .iter()
                .any(|(_, held)| held.contains("title: 'feat: ship added'"))
    });
    // One whose body links a local path a view could never carry is refused before anything
    // is written, in the store's words.
    let mut linked = home.public("linked", &[]);
    linked["parked"] = json!(true);
    linked["task"] = json!(
        "## What\nShip linked, as [the notes](./notes.md) say.\n\n## Acceptance criteria\n- linked is published."
    );
    reply(&world, "projected", json!([{"op": "add", "node": linked}]));
    world.until("the local link's refusal to be recorded", |world| {
        projections(world, "projected").contains("\"kind\":\"projection-reference\"")
    });
    assert!(
        !files_under(&canonical_tasks)
            .iter()
            .any(|(_, held)| held.contains("onepipeline.id: linked")),
        "the refused creation was written"
    );
    for line in projections(&world, "projected").lines() {
        let record: Value = serde_json::from_str(line).expect("a projection record");
        if record["outcome"] == "failed" {
            assert_eq!(record["class"], "refused", "{record}");
        }
    }
    // Every public item is a neutral view: no engine metadata, no origin, no name of the
    // private plan, and no local path.
    for (path, held) in files_under(&views) {
        for private in [
            "onepipeline.",
            "onetaskgraph.origin",
            identifier,
            "notes.md",
        ] {
            assert!(!held.contains(private), "{path} carries {private}:\n{held}");
        }
    }
    let dispatched: Vec<Value> = world
        .events_of("projected", "node-dispatched")
        .iter()
        .map(|event| event["labels"]["node"].clone())
        .collect();
    assert!(
        dispatched
            .iter()
            .all(|node| node == "shown" || node == "keep"),
        "{dispatched:?}"
    );
    world.release("keep.go");
    world.until("the run to settle", |world| {
        world.run_file("projected", "result.json").is_file()
    });
    assert_eq!(
        settled(&world, "projected", "shown")["status"],
        "done",
        "{}",
        world.dump()
    );
}

/// A projection map of a version the store does not read is refused before a creation the run
/// asks for is written, rather than given a second, unmapped view.
#[test]
fn a_projection_map_of_an_unsupported_version_refuses_the_next_creation() {
    let home = Home::Private;
    let (world, _, _) = home.world("boundary-projection-map");
    world.script("keep.wait", "hold");
    let mut inner = home.producer("inner", &[]);
    inner["parked"] = json!(true);
    let mut shown = home.public("shown", &[]);
    shown["parked"] = json!(true);
    let plan = mixed_plan(
        "mapped-home",
        vec![inner, shown, crate::harness::agent("keep", &[])],
        vec![],
    );
    let project = home.project(&world, "mapped-home", &plan);
    let identifier = project.strip_prefix("plans:").expect("a plans project");
    world.run(&["start", &project, "--detach"]).exited(0);
    world.until("the keeper to be in flight", |world| {
        world
            .events_of("mapped-home", "node-dispatched")
            .iter()
            .any(|event| event["labels"]["node"] == "keep")
    });
    let home_file = world
        .store()
        .join("projects")
        .join(format!("{identifier}.md"));
    let held = std::fs::read_to_string(&home_file).expect("the private home");
    let broken = held.replacen("    schema_version: 1\n", "    schema_version: 9\n", 1);
    assert_ne!(held, broken, "the home records no projection map:\n{held}");
    std::fs::write(&home_file, broken).expect("the map is broken");
    let mut mapped = home.public("mapped", &[]);
    mapped["parked"] = json!(true);
    reply(
        &world,
        "mapped-home",
        json!([{"op": "add", "node": mapped}]),
    );
    world.until("the broken map's refusal to be recorded", |world| {
        projections(world, "mapped-home").contains("\"kind\":\"projections-malformed\"")
    });
    assert!(
        !files_under(&world.root.join("views-store"))
            .iter()
            .any(|(_, held)| held.contains("feat: ship mapped")),
        "a view was written under a map the store cannot read"
    );
    world.release("keep.go");
}

/// One task written through the standalone store's own command line — its configured
/// `write_policy` commands, run as the `onevcs` binary — under the world's environment.
fn store_cli_create(
    world: &World,
    project: &str,
    title: &str,
    body: &str,
    extra: &[&str],
) -> crate::harness::Run {
    let template = world.cmd(&[]);
    let mut command = onepipeline_testfakes::profile::process::Command::new(
        crate::harness::onetaskgraph_binary(),
    );
    for (key, value) in template.get_envs() {
        match value {
            Some(value) => command.env(key, value),
            None => command.env_remove(key),
        };
    }
    if let Some(dir) = template.get_current_dir() {
        command.current_dir(dir);
    }
    // The `onevcs` the policy commands name, linked into place again now: a world this
    // process dropped earlier may have taken the directory its alias was first put in.
    let onevcs = crate::harness::onevcs_binary()
        .to_string_lossy()
        .into_owned();
    command
        .env(
            "ONETASKGRAPH_WRITE_POLICY__CHECK_COMMAND",
            format!("{onevcs},boundary,check,--destination,public,--input,-"),
        )
        .env(
            "ONETASKGRAPH_WRITE_POLICY__VISIBILITY_COMMAND",
            format!("{onevcs},boundary,inspect,--input,-,--json"),
        );
    let body_file = world.root.join(format!("{title}.md"));
    std::fs::write(&body_file, body).expect("the body is written");
    let native = project.strip_prefix("plans:").unwrap_or(project);
    let body_path = body_file.to_string_lossy().into_owned();
    let mut args = vec![
        "task",
        "create",
        "plans",
        "--project",
        native,
        "--title",
        title,
        "--body-file",
        &body_path,
        "--no-interactive",
    ];
    args.extend_from_slice(extra);
    command.args(&args);
    world.run_on(command, &format!("onetaskgraph {}", args.join(" ")))
}

/// Launch `nodes` as a run named `name`, held open by an agent node of its own, so a
/// live edit's projection has a driver to make it.
fn held_run(world: &World, name: &str, nodes: Vec<Value>) -> String {
    let keep = format!("keep-{name}");
    world.script(&format!("{keep}.wait"), "hold");
    let mut nodes = nodes;
    nodes.push(crate::harness::agent(&keep, &[]));
    let project = world.plan(name, &mixed_plan(name, nodes, vec![]));
    world.run(&["start", &project, "--detach"]).exited(0);
    world.until("the run's keeper to be in flight", |world| {
        world
            .events_of(name, "node-dispatched")
            .iter()
            .any(|event| event["labels"]["node"] == keep.as_str())
    });
    project
}

/// A parked node whose task cites `cited`, in `repo`.
fn citing(id: &str, repo: &str, cited: &str) -> Value {
    let mut node = lifecycle(id, &[]);
    node["repo"] = json!(repo);
    node["parked"] = json!(true);
    node["task"] = json!(format!(
        "## What\nShip {id}.\n\n## Why\nIt cites {cited}.\n\n## Acceptance criteria\n- {id} is published."
    ));
    node
}

#[test]
fn the_store_cli_and_the_engine_refuse_and_pass_the_same_writes_in_the_same_words() {
    let (world, _, _, _) = scoped_world("parity");
    let scope = ["--term-scope", "github.com/owner/service"];

    // The engine: a run naming A, projecting nodes its edits add onto the store.
    let anchored = held_run(
        &world,
        "anchored",
        vec![citing("anchor", "service", "nothing")],
    );
    reply(
        &world,
        "anchored",
        json!([{"op": "add", "node": citing("cites-b", "service", "owner/beta")}]),
    );
    world.until("the allowed write to land", |world| {
        world
            .store_tasks(&anchored)
            .iter()
            .any(|task| task.to_string().contains("It cites owner/beta."))
    });
    reply(
        &world,
        "anchored",
        json!([{"op": "add", "node": citing("cites-a", "service", "owner/service")}]),
    );
    world.until("the denied write to be refused", |world| {
        projections(world, "anchored").contains("boundary-refused")
    });
    let engine_denied = projections(&world, "anchored");

    // The store's own command line, over the same scope: the same two decisions, the
    // refusal in the same words, before anything is written.
    let allowed = store_cli_create(
        &world,
        &anchored,
        "cli-cites-b",
        "## Why\nIt cites owner/beta.\n",
        &scope,
    );
    allowed.exited(0);
    let denied = store_cli_create(
        &world,
        &anchored,
        "cli-cites-a",
        "## Why\nIt cites owner/service.\n",
        &scope,
    );
    assert_ne!(denied.code, 0, "{}", denied.stdout);
    let sentence = "it carries a term of a private repository in its text";
    assert!(denied.stderr.contains(sentence), "{}", denied.stderr);
    assert!(engine_denied.contains(sentence), "{engine_denied}");
    let stored = world.store_tasks(&anchored).to_vec();
    assert!(stored
        .iter()
        .any(|task| task.to_string().contains("cli-cites-b")));
    assert!(
        stored
            .iter()
            .all(|task| !task.to_string().contains("It cites owner/service.")),
        "a refused write reached the store: {stored:?}"
    );
    world.release("keep-anchored.go");

    // A repository's visibility decides an item's classification the same way: an item
    // naming A's repository is private, which a store not declared private never takes.
    let named = held_run(&world, "named", vec![citing("plain", "service", "nothing")]);
    reply(
        &world,
        "named",
        json!([{"op": "add", "node": citing("in-a", "github.com/owner/service", "nothing")}]),
    );
    world.until("the private item to be refused", |world| {
        projections(world, "named").contains("not-private-destination")
    });
    let in_a = store_cli_create(
        &world,
        &named,
        "cli-in-a",
        "## Why\nIt cites nothing.\n",
        &[
            "--repository",
            "github.com/owner/service",
            "--term-scope",
            "github.com/owner/service",
        ],
    );
    assert_ne!(in_a.code, 0, "{}", in_a.stdout);
    // One decision on both sides — the item is private, so a destination not verified
    // private never takes it — met by each verb's own first rule: the CLI files it under
    // a public project, the engine's copy reaches a source not declared private.
    let private_sentence = "is private, and ";
    assert!(in_a.stderr.contains(private_sentence), "{}", in_a.stderr);
    assert!(
        in_a.stderr.contains("nothing was written"),
        "{}",
        in_a.stderr
    );
    assert!(projections(&world, "named").contains(private_sentence));
    assert!(
        world
            .store_tasks(&named)
            .iter()
            .all(|task| !task.to_string().contains("cli-in-a") && task["id"] != "in-a"),
        "a private item reached the store"
    );
    world.release("keep-named.go");

    // And a scope whose private identity's committed declaration cannot be read is
    // unavailable on both, which is never a pass.
    let c = world.extra_repository("gamma");
    declare_visibility(
        &world,
        &[
            ("service", "private"),
            ("beta", "private"),
            ("gamma", "private"),
            ("library", "public"),
        ],
    );
    std::fs::write(
        c.checkout.join("private-terms.toml"),
        "schema_version = 1\nterms = [\n",
    )
    .expect("a broken declaration");
    crate::harness::git(&world, &c.checkout, &["add", "-A"]);
    crate::harness::git(&world, &c.checkout, &["commit", "-qm", "chore: break it"]);
    let unregistered = held_run(
        &world,
        "unregistered",
        vec![citing("elsewhere", "gamma", "nothing")],
    );
    reply(
        &world,
        "unregistered",
        json!([{"op": "add", "node": citing("more", "gamma", "nothing")}]),
    );
    world.until("the write to be unavailable", |world| {
        projections(world, "unregistered").contains("boundary-unavailable")
    });
    let cli_unavailable = store_cli_create(
        &world,
        &unregistered,
        "cli-unregistered",
        "## Why\nIt cites nothing.\n",
        &["--term-scope", "github.com/owner/gamma"],
    );
    assert_ne!(cli_unavailable.code, 0, "{}", cli_unavailable.stdout);
    let unavailable = "the public boundary check is unavailable";
    assert!(
        cli_unavailable.stderr.contains(unavailable),
        "{}",
        cli_unavailable.stderr
    );
    assert!(projections(&world, "unregistered").contains(unavailable));
    world.release("keep-unregistered.go");
}

#[test]
fn every_public_surface_of_a_mixed_run_names_nothing_of_its_private_side() {
    let (world, private, library) = mixed_world("boundary-surfaces");
    declare_terms(&world, &private, &["zephyrine"]);
    // Every private identifier the run holds, synthetic: its plan, its producer's id and
    // title, the private repository, and what the producer's branch is kept as.
    let mut generalize = producer("zephyrine-gen", &[]);
    generalize["title"] = json!("feat: the zephyrine generalizer");
    world.script("zephyrine-gen.work-at", "examples/generic/sample.md");
    world.script("zephyrine-gen.work", "a generic example\n");
    world.script("examples.work", "built on it\n");
    let mut consumer = public("examples", &["zephyrine-gen"]);
    // A consumer waiting for its dependencies' releases waits for none across the edge.
    consumer["adoption"] = json!("published");
    let plan = mixed_plan(
        "zephyrine-plan",
        vec![generalize, consumer],
        vec![edge("zephyrine-gen", "examples")],
    );
    let project = world.plan("zephyrine-plan", &plan);
    let graph = world.pr_author_graph();
    world.script(
        "pr-author.body",
        "## What\nGeneric examples, and what built on them.\n",
    );
    world
        .run(&["start", &project, "--pr-author-graph", &graph, "--attach"])
        .settled();
    let producer_node = settled(&world, "zephyrine-plan", "zephyrine-gen");
    let consumer_node = settled(&world, "zephyrine-plan", "examples");
    assert_eq!(
        consumer_node["status"],
        "done",
        "{consumer_node}\n{}",
        world.dump()
    );
    let private_names: Vec<String> = vec![
        "zephyrine".to_owned(),
        "owner/service".to_owned(),
        "zephyrine-plan-board".to_owned(),
        producer_node["branch"]
            .as_str()
            .expect("a kept branch")
            .to_owned(),
        producer_node["head"]
            .as_str()
            .expect("a kept head")
            .to_owned(),
        private.checkout.to_string_lossy().into_owned(),
    ];
    let clean = |surface: &str, text: &str| {
        for name in &private_names {
            assert!(
                !text.contains(name.as_str()),
                "{surface} names {name}:\n{text}"
            );
        }
    };

    // What the consumer's worker and its judge were handed.
    let tasks = tasks_of(&world, "examples");
    assert!(!tasks.is_empty());
    for task in &tasks {
        clean("the consumer's task", task);
        assert!(!task.contains("## Cross-repository references"), "{task}");
        assert!(!task.contains("have arrived"), "{task}");
    }
    // What its drafter was handed: the run is named by its environment, not spelled out.
    let drafts: Vec<String> = world
        .invocations()
        .into_iter()
        .filter(|call| {
            call["tool"] == "oneagentgraph"
                && call["args"].as_array().is_some_and(|args| {
                    args.iter()
                        .any(|arg| arg == "onepipeline.persona=pr-author")
                        && args.iter().any(|arg| arg == "onepipeline.node=examples")
                })
        })
        .filter_map(|call| crate::harness::task_handed(&call))
        .collect();
    assert!(
        !drafts.is_empty(),
        "the consumer was not drafted for: {}",
        world.dump()
    );
    for draft in &drafts {
        clean("the consumer's drafter context", draft);
        assert!(draft.contains("$ONEPIPELINE_RUN_ID"), "{draft}");
        assert!(draft.contains("## Repository boundary"), "{draft}");
    }
    // Its branch, every session event its run relayed, and its settlement.
    clean(
        "the consumer's branch",
        consumer_node["branch"].as_str().unwrap_or_default(),
    );
    for event in world
        .journal("zephyrine-plan")
        .into_iter()
        .filter(|event| event["labels"]["node"] == "examples")
        .filter(|event| event["source"] == "vcs" || event["kind"] == "node-settled")
    {
        let payload = event["payload"].to_string();
        clean("a consumer's session event", &payload);
    }
    // The public repository's whole history.
    git_out(&world, &library.checkout, &["fetch", "origin"]);
    clean(
        "the public history",
        &git_out(
            &world,
            &library.checkout,
            &["log", "--all", "--format=%an %ae %s%n%b"],
        ),
    );
    // The run's own `results` line for the consumer.
    let results = world.run(&["results", "zephyrine-plan"]);
    results.exited(0);
    for line in results
        .stdout
        .lines()
        .filter(|line| line.contains("examples"))
    {
        clean("the consumer's results line", line);
    }
}

#[test]
fn a_stricter_clearance_is_never_downgraded() {
    let (world, _, _) = mixed_world("boundary-strict");
    // A task classified private, in a public repository, is private: a public node may
    // not depend on it, and a retry stating nothing about it keeps it private.
    let mut classified = public("classified", &[]);
    classified["classification"] = json!("private");
    let reason = refused_by_check(
        &world,
        "strict",
        &mixed_plan(
            "strict",
            vec![classified.clone(), public("downstream", &["classified"])],
            vec![],
        ),
    );
    assert!(reason.contains("depends on a private node"), "{reason}");
    names_none(&world, &reason, &["classified", "downstream"]);

    world.script("classified.fail", "1");
    world.script("held.wait", "hold");
    let project = world.plan(
        "retried-strict",
        &mixed_plan(
            "retried-strict",
            vec![classified, crate::harness::agent("held", &[])],
            vec![],
        ),
    );
    world.run(&["start", &project, "--detach"]).exited(0);
    until_settled(&world, "retried-strict", "classified");
    reply(
        &world,
        "retried-strict",
        json!([{"op": "retry", "id": "classified", "node": public("classified-2", &[])}]),
    );
    // The replacement is as private as what it replaced: a public node depending on it
    // is still an ordinary private-to-public dependency.
    refused_reply(
        &world,
        "retried-strict",
        &json!({"version": 3, "commands": [
            {"op": "add", "node": public("downstream", &["classified-2"])}
        ]})
        .to_string(),
    )
    .err_has("depends on a private node")
    .err_lacks("classified");
    // Nor does a requeue's amendment stating it public: a parked private node requeued so
    // is as private as it was.
    let mut parked = public("parked-private", &[]);
    parked["classification"] = json!("private");
    parked["parked"] = json!(true);
    reply(
        &world,
        "retried-strict",
        json!([{"op": "add", "node": parked}]),
    );
    reply(
        &world,
        "retried-strict",
        json!([{"op": "requeue", "id": "parked-private", "amend": {"classification": "public"}}]),
    );
    refused_reply(
        &world,
        "retried-strict",
        &json!({"version": 3, "commands": [
            {"op": "add", "node": public("downstream-2", &["parked-private"])}
        ]})
        .to_string(),
    )
    .err_has("depends on a private node")
    .err_lacks("parked-private");
    world.release("held.go");
}

#[test]
fn a_private_repository_a_task_names_beside_its_own_makes_it_private_and_puts_it_in_scope() {
    let (world, private, _) = mixed_world("boundary-secondary");
    declare_terms(&world, &private, &["zephyrine"]);
    // A node landing in the public repository whose task also names the private one.
    let mut both = public("both", &[]);
    both["repo"] = json!("github.com/owner/library");
    both["parked"] = json!(true);
    let mut downstream = public("downstream", &["both"]);
    downstream["repo"] = json!("github.com/owner/library");
    downstream["parked"] = json!(true);
    let name_both = |world: &World, project: &str| {
        let identifier = project.strip_prefix("plans:").expect("a plans project");
        let tasks = world.store().join("tasks").join(identifier);
        for entry in std::fs::read_dir(&tasks)
            .expect("the plan's tasks")
            .flatten()
        {
            let held = std::fs::read_to_string(entry.path()).expect("a task");
            if held.contains("onepipeline.id: both") {
                let named = held.replacen(
                    "- github.com/owner/library\n",
                    "- github.com/owner/library\n- github.com/owner/service\n",
                    1,
                );
                assert_ne!(held, named, "the task names no repository list");
                std::fs::write(entry.path(), named).expect("the task names both");
            }
        }
    };
    // It is private: a public node may not depend on it.
    let refused = world.plan(
        "secondary",
        &mixed_plan("secondary", vec![both.clone(), downstream], vec![]),
    );
    name_both(&world, &refused);
    let checked = world.run(&["plan", "check", &refused, "--json"]);
    checked.exited(HAS_REFUSALS);
    assert!(
        checked.stdout.contains("depends on a private node"),
        "{}",
        checked.stdout
    );
    assert!(
        !checked.stdout.contains("both"),
        "a boundary refusal names its private node: {}",
        checked.stdout
    );

    // And its private repository is in the run's scope, though no node lands there.
    let mut plain = public("plain", &[]);
    plain["parked"] = json!(true);
    let project = world.plan(
        "scoped-by-record",
        &mixed_plan("scoped-by-record", vec![both, plain], vec![]),
    );
    name_both(&world, &project);
    world.run(&["start", &project, "--detach"]).exited(0);
    world.until("the run to be recorded", |world| {
        !world
            .events_of("scoped-by-record", "run-started")
            .is_empty()
    });
    validated(
        &world,
        "scoped-by-record",
        &json!({"version": 3, "commands": [note("plain", "follow the zephyrine layout")]}),
    )
    .exited(exit_for("refuse"));
    validated(
        &world,
        "scoped-by-record",
        &json!({"version": 3, "commands": [note("plain", "follow the plain layout")]}),
    )
    .exited(exit_for("pass"));
}

/// Every branch a mixed run's public side cuts or exports, as the record names it.
fn branches_of(world: &World, run: &str, node: &str) -> Vec<String> {
    world
        .events_of(run, "session-opened")
        .iter()
        .filter(|event| event["labels"]["node"] == node)
        .filter_map(|event| event["payload"]["branch"].as_str().map(str::to_owned))
        .collect()
}

/// A mixed plan with an export and a public node of its own, cutting its own branch.
fn prefixed_plan(name: &str) -> Value {
    let mut plan = exported_plan(name);
    plan["tasks"]
        .as_array_mut()
        .expect("nodes")
        .push(public("plain", &[]));
    plan
}

#[test]
fn the_host_branch_prefix_leads_every_public_branch_and_is_itself_screened() {
    // The environment's layer: the export's branch, named here, and a public node's,
    // cut by `onevcs`, carry the one prefix — the two resolutions agree.
    let (world, _, _) = mixed_world("boundary-prefix-env");
    let world = world.with_env("ONEVCS_BRANCH_PREFIX", "hostpfx/");
    world.script("generalize.work-at", "examples/generic/sample.md");
    world.script("generalize.work", "a generic example\n");
    world.script("examples.work", "built on it\n");
    world.script("plain.work", "plain work\n");
    let project = world.plan("prefixed", &prefixed_plan("prefixed"));
    world.run(&["start", &project, "--attach"]).settled();
    let exported = settled(&world, "prefixed", "examples");
    assert_eq!(exported["status"], "done", "{}", world.dump());
    assert!(
        exported["branch"]
            .as_str()
            .unwrap_or_default()
            .starts_with("hostpfx/public/"),
        "{exported}"
    );
    for branch in branches_of(&world, "prefixed", "plain") {
        assert!(branch.starts_with("hostpfx/public/"), "{branch}");
    }
    assert!(settled(&world, "prefixed", "generalize")["branch"]
        .as_str()
        .unwrap_or_default()
        .starts_with("hostpfx/export/"));

    // The host's branches file's layer, the same way.
    let (world, private, _) = mixed_world("boundary-prefix-file");
    std::fs::write(
        world.onevcs_home().join("branches.yml"),
        "version: 1\nprefix: filepfx/\n",
    )
    .expect("the branches file is written");
    world.script("generalize.work-at", "examples/generic/sample.md");
    world.script("generalize.work", "a generic example\n");
    world.script("examples.work", "built on it\n");
    world.script("plain.work", "plain work\n");
    let project = world.plan("filed", &prefixed_plan("filed"));
    world.run(&["start", &project, "--attach"]).settled();
    let exported = settled(&world, "filed", "examples");
    assert!(
        exported["branch"]
            .as_str()
            .unwrap_or_default()
            .starts_with("filepfx/public/"),
        "{exported}\n{}",
        world.dump()
    );
    for branch in branches_of(&world, "filed", "plain") {
        assert!(branch.starts_with("filepfx/public/"), "{branch}");
    }

    // A prefix carrying a private term is screened with the rest of the name: the export
    // is refused, and the consumer never starts.
    declare_terms(&world, &private, &["zephyrine"]);
    std::fs::write(
        world.onevcs_home().join("branches.yml"),
        "version: 1\nprefix: zephyrine/\n",
    )
    .expect("the branches file is rewritten");
    world.script("generalize-t.work-at", "examples/generic/other.md");
    world.script("generalize-t.work", "another generic example\n");
    let project = world.plan(
        "termed",
        &mixed_plan(
            "termed",
            vec![
                producer("generalize-t", &[]),
                public("examples-t", &["generalize-t"]),
            ],
            vec![edge("generalize-t", "examples-t")],
        ),
    );
    world.run(&["start", &project, "--attach"]).settled();
    let refused = settled(&world, "termed", "examples-t");
    assert_eq!(refused["outcome"], "infrastructure-failure", "{refused}");
    let detail = detail_of(&world, "termed", "examples-t");
    assert!(
        detail.contains("the export is refused: it carries a private term"),
        "{detail}"
    );
    assert!(!detail.contains("zephyrine"), "{detail}");

    // And a branches file that is there and cannot be read refuses the export rather than
    // naming its branch with no prefix: broken once the producer has cut its own branch,
    // so what it refuses is the export's.
    std::fs::write(
        world.onevcs_home().join("branches.yml"),
        "version: 1\nprefix: filepfx/\n",
    )
    .expect("the branches file is restored");
    world.script("generalize-u.work-at", "examples/generic/third.md");
    world.script("generalize-u.work", "a third generic example\n");
    world.script("generalize-u.wait", "hold");
    let project = world.plan(
        "unread-prefix",
        &mixed_plan(
            "unread-prefix",
            vec![
                producer("generalize-u", &[]),
                public("examples-u", &["generalize-u"]),
            ],
            vec![edge("generalize-u", "examples-u")],
        ),
    );
    world.run(&["start", &project, "--detach"]).exited(0);
    world.until("the producer to hold its session", |world| {
        !branches_of(world, "unread-prefix", "generalize-u").is_empty()
    });
    std::fs::write(world.onevcs_home().join("branches.yml"), "prefix: [\n")
        .expect("the branches file is broken");
    world.release("generalize-u.go");
    world.until("the run to settle", |world| {
        world.run_file("unread-prefix", "result.json").is_file()
    });
    assert_eq!(
        settled(&world, "unread-prefix", "generalize-u")["outcome"],
        "preserved",
        "{}",
        world.dump()
    );
    let detail = detail_of(&world, "unread-prefix", "examples-u");
    assert!(
        detail.contains("branch prefix could not be read"),
        "{detail}"
    );
    assert!(tasks_of(&world, "examples-u").is_empty());
}

#[test]
fn an_export_record_that_cannot_be_read_refuses_the_export_and_is_kept() {
    let (world, _, _) = mixed_world("boundary-record");
    world.script("generalize.wait", "hold");
    world.script("generalize.work-at", "examples/generic/sample.md");
    world.script("generalize.work", "a generic example\n");
    let project = world.plan("recorded", &exported_plan("recorded"));
    world.run(&["start", &project, "--detach"]).exited(0);
    world.until("the producer to be in flight", |world| {
        !world.events_of("recorded", "node-dispatched").is_empty()
    });
    let record = world.run_file("recorded", "exports.json");
    // llmlint: ignore-block[tests_mirror_real_usage] an export record that cannot be read
    // is a damaged durable file, which no interface writes — a torn write or a disk fault
    // leaves it — so it is written here at the real boundary the engine reads it at, as
    // the preserve-stacking journey damages a journal. Nothing of the engine, a session or
    // a repository is substituted, and what is asserted is the compiled binary's refusal.
    std::fs::write(&record, "{ not a record").expect("the record is damaged");
    // llmlint: ignore-end[tests_mirror_real_usage]
    world.release("generalize.go");
    world.until("the run to settle", |world| {
        world.run_file("recorded", "result.json").is_file()
    });
    let consumer = settled(&world, "recorded", "examples");
    assert_eq!(consumer["outcome"], "infrastructure-failure", "{consumer}");
    assert!(
        detail_of(&world, "recorded", "examples")
            .contains("record of its exports could not be read"),
        "{}",
        detail_of(&world, "recorded", "examples")
    );
    assert_eq!(
        std::fs::read_to_string(&record).expect("the record is still there"),
        "{ not a record",
        "the damaged record was overwritten"
    );
    assert!(tasks_of(&world, "examples").is_empty());
}

#[test]
fn a_consumer_pinned_to_a_branch_that_is_not_its_export_never_opens_a_session() {
    let (world, _, _) = mixed_world("boundary-pinned");
    world.script("generalize.work-at", "examples/generic/sample.md");
    world.script("generalize.work", "a generic example\n");
    world.script("examples.fail", "1");
    world.script("held.wait", "hold");
    // One producer exported to two consumers in the same repository and directory: two
    // recorded exports alike in everything but the consumer each was made for.
    let plan = mixed_plan(
        "pinned",
        vec![
            producer("generalize", &[]),
            public("examples", &["generalize"]),
            public("others", &["generalize"]),
            crate::harness::agent("held", &[]),
        ],
        vec![edge("generalize", "examples"), edge("generalize", "others")],
    );
    let project = world.plan("pinned", &plan);
    world.run(&["start", &project, "--detach"]).exited(0);
    until_settled(&world, "pinned", "examples");
    until_settled(&world, "pinned", "others");
    let record: Value = serde_json::from_str(
        &std::fs::read_to_string(world.run_file("pinned", "exports.json"))
            .expect("the run recorded its exports"),
    )
    .expect("the record is JSON");
    let exports = record.as_array().expect("a list of exports");
    assert_eq!(exports.len(), 2, "{record}");
    let theirs = exports
        .iter()
        .find(|export| export["consumer"] == "others")
        .and_then(|export| export["exported"].as_str())
        .expect("the other consumer's export is recorded");
    // Pinned to an export the run did record, and of its own producer — but another
    // consumer's.
    let mut elsewhere = public("examples-2", &[]);
    elsewhere["branch"] = json!(theirs);
    reply(
        &world,
        "pinned",
        json!([{"op": "retry", "id": "examples", "node": elsewhere}]),
    );
    until_settled(&world, "pinned", "examples-2");
    let replacement = world
        .events_of("pinned", "node-settled")
        .into_iter()
        .find(|event| event["labels"]["node"] == "examples-2")
        .expect("the replacement settled");
    assert_eq!(
        replacement["payload"]["outcome"], "infrastructure-failure",
        "{replacement}"
    );
    let detail = detail_of(&world, "pinned", "examples-2");
    assert!(detail.contains("not its export"), "{detail}");
    assert!(
        !detail.contains("generalize"),
        "the refusal names its private producer: {detail}"
    );
    assert!(branches_of(&world, "pinned", "examples-2").is_empty());
    world.release("held.go");
}

#[cfg(unix)]
#[test]
fn a_shutdown_preserves_a_public_branch_over_the_run_scope_and_not_the_whole_registry() {
    let (world, _, _, library) = scoped_world("scope-shutdown");
    // The run names A — a parked node in its repository — and two public nodes hold their
    // sessions while the work in each is committed: one naming only B, which the run does
    // not name, and one naming A.
    world.script("holds-b.wait", "hold");
    world.script("holds-a.wait", "hold");
    let mut keeper = lifecycle("keeper", &[]);
    keeper["parked"] = json!(true);
    let project = world.plan(
        "stopped",
        &mixed_plan(
            "stopped",
            vec![keeper, public("holds-b", &[]), public("holds-a", &[])],
            vec![],
        ),
    );
    world.run(&["start", &project, "--detach"]).exited(0);
    let opened = |world: &World, node: &str| {
        world
            .events_of("stopped", "session-opened")
            .into_iter()
            .find(|event| event["labels"]["node"] == node)
            .map(|event| event["payload"].clone())
    };
    world.until("both sessions to open", |world| {
        opened(world, "holds-b").is_some() && opened(world, "holds-a").is_some()
    });
    let mut branches = std::collections::BTreeMap::new();
    for (node, said) in [
        ("holds-b", "see owner/beta"),
        ("holds-a", "see owner/service"),
    ] {
        let session = opened(&world, node).expect("a session");
        let worktree = std::path::PathBuf::from(
            session["worktree"]
                .as_str()
                .expect("the session's worktree"),
        );
        std::fs::write(worktree.join("NOTES.md"), format!("{said}\n")).expect("the work");
        crate::harness::git(&world, &worktree, &["add", "-A"]);
        crate::harness::git(&world, &worktree, &["commit", "-qm", "docs: add notes"]);
        branches.insert(
            node,
            session["branch"]
                .as_str()
                .expect("the session's branch")
                .to_owned(),
        );
    }
    let shutdown = world.run(&["shutdown", "stopped", "--grace", "1"]);
    let on_origin = |branch: &str| {
        crate::harness::git(
            &world,
            &library.origin,
            &["ls-remote", ".", &format!("refs/heads/{branch}")],
        )
        .trim()
        .to_owned()
    };
    // The branch naming only B was kept on the public origin, carrying that work.
    assert!(
        !on_origin(&branches["holds-b"]).is_empty(),
        "the branch naming only B was not preserved:\n{}\n{}",
        shutdown.stdout,
        shutdown.stderr
    );
    assert_eq!(
        crate::harness::git(
            &world,
            &library.origin,
            &["show", &format!("{}:NOTES.md", branches["holds-b"])],
        )
        .trim(),
        "see owner/beta"
    );
    // The branch naming A was refused, and nothing of it reached the public origin.
    assert!(
        on_origin(&branches["holds-a"]).is_empty(),
        "a branch naming the run's private repository reached the public origin"
    );
    assert!(
        format!("{}{}", shutdown.stdout, shutdown.stderr).contains("public output carries a term"),
        "{}\n{}",
        shutdown.stdout,
        shutdown.stderr
    );
}

#[cfg(unix)]
#[test]
fn publish_branch_and_repo_recover_forward_a_scope_they_are_given() {
    let (world, _, _, library) = scoped_world("scope-forwarded");
    // A branch of the public repository that names B, landed by hand.
    crate::harness::git(
        &world,
        &library.checkout,
        &["checkout", "-q", "-b", "cites-b"],
    );
    std::fs::write(library.checkout.join("NOTES.md"), "see owner/beta\n").expect("a note");
    crate::harness::git(&world, &library.checkout, &["add", "-A"]);
    crate::harness::git(
        &world,
        &library.checkout,
        &["commit", "-qm", "docs: add notes"],
    );
    crate::harness::git(&world, &library.checkout, &["checkout", "-q", "main"]);
    // Left to the registry, B's name is refused; scoped to A alone, it passes.
    let unscoped = world.run(&[
        "publish-branch",
        "cites-b",
        "--repo",
        "library",
        "--title",
        "docs: add notes",
    ]);
    assert_ne!(
        unscoped.code, 0,
        "a registry-scoped publication passed B's name"
    );
    assert!(
        format!("{}{}", unscoped.stdout, unscoped.stderr).contains("public output carries a term"),
        "{}\n{}",
        unscoped.stdout,
        unscoped.stderr
    );
    let scoped = world.run(&[
        "publish-branch",
        "cites-b",
        "--repo",
        "library",
        "--title",
        "docs: add notes",
        "--term-scope",
        "github.com/owner/service",
    ]);
    assert_eq!(scoped.code, 0, "{}\n{}", scoped.stdout, scoped.stderr);

    // A preserved branch naming B, recovered under the same scope. A recovery attests a
    // bar, so the public repository's merge path runs one.
    let hooks = world.root.join("library-hooks");
    std::fs::create_dir_all(&hooks).expect("a hooks directory");
    onepipeline_testfakes::executable(&hooks.join("pre-push"), b"#!/bin/sh\nexit 0\n");
    crate::harness::git(
        &world,
        &library.checkout,
        &["config", "core.hooksPath", &hooks.to_string_lossy()],
    );
    crate::harness::git(
        &world,
        &library.checkout,
        &["checkout", "-q", "-b", "recovered"],
    );
    std::fs::write(library.checkout.join("MORE.md"), "more on owner/beta\n").expect("a note");
    crate::harness::git(&world, &library.checkout, &["add", "-A"]);
    crate::harness::git(
        &world,
        &library.checkout,
        &["commit", "-qm", "docs: add more (incomplete step)"],
    );
    crate::harness::git(&world, &library.checkout, &["checkout", "-q", "main"]);
    let preserved = world
        .cmd_on(
            &crate::harness::onevcs_binary(),
            &[
                "preserve",
                "recovered",
                "--repo",
                "library",
                "--term-scope-empty",
            ],
        )
        .output()
        .expect("onevcs runs");
    assert!(
        preserved.status.success(),
        "{}",
        String::from_utf8_lossy(&preserved.stderr)
    );
    // The registry would refuse B's name, as above; recovered under A's scope it lands.
    let recovered = world.run(&[
        "repo-recover",
        "recovered",
        "--repo",
        "library",
        "--title",
        "docs: add more",
        "--term-scope",
        "github.com/owner/service",
    ]);
    assert_eq!(
        recovered.code, 0,
        "{}\n{}",
        recovered.stdout, recovered.stderr
    );
}

/// A world whose public `library` base carries a line naming the private `owner/beta`,
/// which the host registers and declares private beside `service`.
fn scrubbed_world(name: &str) -> (World, Repository) {
    let (world, _, library) = mixed_world(name);
    world.extra_repository("beta");
    declare_visibility(
        &world,
        &[
            ("service", "private"),
            ("beta", "private"),
            ("library", "public"),
        ],
    );
    std::fs::write(
        library.checkout.join("SOURCES.md"),
        "kept by hand\nsee owner/beta\n",
    )
    .expect("the sources file is written");
    commit_all(&world, &library, "docs: list the sources");
    crate::harness::git(&world, &library.checkout, &["push", "-q", "origin", "main"]);
    (world, library)
}

fn commit_all(world: &World, repository: &Repository, message: &str) {
    crate::harness::git(world, &repository.checkout, &["add", "-A"]);
    crate::harness::git(world, &repository.checkout, &["commit", "-qm", message]);
}

/// The base removes the term-bearing line in its own commit, on the origin.
fn scrub_the_base(world: &World, library: &Repository) {
    crate::harness::git(world, &library.checkout, &["checkout", "-q", "main"]);
    crate::harness::git(world, &library.checkout, &["pull", "-q", "--ff-only"]);
    std::fs::write(library.checkout.join("SOURCES.md"), "kept by hand\n")
        .expect("the sources file is rewritten");
    commit_all(world, library, "docs: drop a source");
    crate::harness::git(world, &library.checkout, &["push", "-q", "origin", "main"]);
}

fn on_origin_base(library: &Repository, path: &str) -> Option<String> {
    let shown = std::process::Command::new("git")
        .args(["show", &format!("main:{path}")])
        .current_dir(&library.origin)
        .output()
        .expect("git runs");
    shown
        .status
        .success()
        .then(|| String::from_utf8_lossy(&shown.stdout).into_owned())
}

fn origin_base(world: &World, library: &Repository) -> String {
    crate::harness::git(world, &library.origin, &["rev-parse", "main"])
        .trim()
        .to_owned()
}

#[test]
fn publish_branch_lands_a_merge_of_a_scrubbed_base_and_still_refuses_an_added_term() {
    let (world, library) = scrubbed_world("scrubbed-publish-branch");
    // A branch cut while the base still names the term; the base then removes the line,
    // and the branch merges the updated base in a merge commit of its own.
    crate::harness::git(
        &world,
        &library.checkout,
        &["checkout", "-q", "-b", "scrubbed"],
    );
    std::fs::write(library.checkout.join("WORK.md"), "the branch's work\n").expect("work");
    commit_all(&world, &library, "docs: add the work");
    scrub_the_base(&world, &library);
    crate::harness::git(&world, &library.checkout, &["checkout", "-q", "scrubbed"]);
    crate::harness::git(
        &world,
        &library.checkout,
        &["merge", "-q", "--no-ff", "--no-edit", "main"],
    );
    crate::harness::git(&world, &library.checkout, &["checkout", "-q", "main"]);
    let merged = world.run(&[
        "publish-branch",
        "scrubbed",
        "--repo",
        "library",
        "--title",
        "docs: add the work",
    ]);
    assert_eq!(merged.code, 0, "{}\n{}", merged.stdout, merged.stderr);
    assert_eq!(
        on_origin_base(&library, "WORK.md").as_deref(),
        Some("the branch's work\n"),
        "the origin's base does not carry the branch's work"
    );
    assert_eq!(
        on_origin_base(&library, "SOURCES.md").as_deref(),
        Some("kept by hand\n")
    );

    // In the same world, a branch adding the term, and one adding it and removing it
    // again in a later commit, are each refused and leave the origin's base where it is.
    crate::harness::git(&world, &library.checkout, &["pull", "-q", "--ff-only"]);
    let adds = |branch: &str, removes_again: bool| {
        crate::harness::git(&world, &library.checkout, &["checkout", "-q", "-b", branch]);
        std::fs::write(library.checkout.join("NOTES.md"), "see owner/beta\n").expect("a note");
        commit_all(&world, &library, "docs: add notes");
        if removes_again {
            std::fs::write(library.checkout.join("NOTES.md"), "see the sources\n").expect("a note");
            commit_all(&world, &library, "docs: reword notes");
        }
        crate::harness::git(&world, &library.checkout, &["checkout", "-q", "main"]);
    };
    adds("adds-term", false);
    adds("adds-then-removes-term", true);
    for branch in ["adds-term", "adds-then-removes-term"] {
        let before = origin_base(&world, &library);
        let refused = world.run(&[
            "publish-branch",
            branch,
            "--repo",
            "library",
            "--title",
            "docs: add notes",
        ]);
        assert_ne!(
            refused.code, 0,
            "{branch} was published: {}",
            refused.stdout
        );
        assert!(
            format!("{}{}", refused.stdout, refused.stderr)
                .contains("public output carries a term"),
            "{branch}:\n{}\n{}",
            refused.stdout,
            refused.stderr
        );
        assert_eq!(
            origin_base(&world, &library),
            before,
            "{branch} moved the base"
        );
    }
}

#[test]
fn a_run_publishes_a_public_branch_that_merged_a_base_scrubbed_after_its_session_was_cut() {
    let (world, _, library) = mixed_world("scrubbed-run");
    // The run names the private `service`, so `owner/service` is a term of its scope, and
    // the public base carries a line naming it.
    std::fs::write(
        library.checkout.join("SOURCES.md"),
        "kept by hand\nsee owner/service\n",
    )
    .expect("the sources file is written");
    commit_all(&world, &library, "docs: list the sources");
    crate::harness::git(&world, &library.checkout, &["push", "-q", "origin", "main"]);
    world.script("scrub.work", "the node's work\n");
    world.script("scrub.merges-base", "main");
    let plan = mixed_plan(
        "scrubbed",
        vec![lifecycle("svc", &[]), public("scrub", &[])],
        Vec::new(),
    );
    let project = world.plan("scrubbed", &plan);
    let session = world.rendezvous("scrub");
    world.run(&["start", &project, "--detach"]).exited(0);
    // The node is inside its turn, so its session was cut from the unscrubbed base.
    let inside = session.arrived();
    scrub_the_base(&world, &library);
    inside.release();
    world.until("the run to settle", |world| {
        world.run_file("scrubbed", "result.json").is_file()
    });

    assert_eq!(
        settled(&world, "scrubbed", "scrub")["status"],
        "done",
        "{}\n{}",
        detail_of(&world, "scrubbed", "scrub"),
        world.dump()
    );
    assert_eq!(
        on_origin_base(&library, "scrub.md").as_deref(),
        Some("the node's work"),
        "the library origin's base does not carry the node's work"
    );
    assert_eq!(
        on_origin_base(&library, "SOURCES.md").as_deref(),
        Some("kept by hand\n")
    );
}

#[test]
fn the_validator_refuses_to_judge_a_malformed_document_and_reads_commands_as_the_engine_does() {
    let (world, _) = held_mixed_run("shaped", &["zephyrine"]);
    // What is not JSON at all is refused before any plan is read, and passes nothing.
    let unparsed = world.run_with_stdin(
        &["boundary", "validate-envelope", "--run", "shaped"],
        "{\"commands\": [",
    );
    unparsed
        .exited(REFUSED)
        .err_has("the envelope on stdin is not JSON");
    assert!(unparsed.stdout.is_empty(), "{}", unparsed.stdout);
    names_no_node(&world, "shaped", &unparsed.stderr);
    // What is not an envelope, a record or a surface is judged by nothing, so it is
    // never passed.
    for (document, said) in [
        (json!(["not", "a", "mapping"]), "not a mapping"),
        (json!({"commands": {"op": "note"}}), "not a list"),
        (json!({"commands": [{"id": "examples"}]}), "names no `op`"),
        (json!({"reply": "not a mapping"}), "not a mapping"),
        (
            json!({"version": 3, "command": [{"op": "note", "id": "examples"}]}),
            "none of a reply envelope",
        ),
        (
            json!({"id": 0, "commands": [], "commmands": [{"op": "note", "id": "examples"}]}),
            "none of a reply envelope",
        ),
        (
            json!({"commands": [{"op": "summon", "id": "examples"}]}),
            "none of a reply envelope",
        ),
        (
            json!({"commands": [{"op": "note", "id": "examples", "addressee": "worker",
                                 "text": "plain", "colour": "blue"}]}),
            "none of a reply envelope",
        ),
    ] {
        validated(&world, "shaped", &document)
            .exited(exit_for("unavailable"))
            .err_has(said);
    }

    // An attestation is about the human node its reference names: one classified private
    // is private, so its reference — a private name — passes.
    // (The plan below adds that node through the engine's own edit.)
    let mut approval = crate::harness::human("zephyrine-approval", &[]);
    approval["task"] = json!("Approve the generalized example.");
    approval["classification"] = json!("private");
    // A parked node in the private repository keeps it named by the run — in its term
    // scope — whatever a retry below does to the producer.
    let mut keeper = lifecycle("keeper", &[]);
    keeper["parked"] = json!(true);
    // Two parked nodes naming no repository: one behind the private keeper, which makes it
    // private, and one behind nothing, which leaves it public.
    let mut relay = crate::harness::agent("relay", &["keeper"]);
    relay["parked"] = json!(true);
    let mut loose = crate::harness::agent("loose", &[]);
    loose["parked"] = json!(true);
    reply(
        &world,
        "shaped",
        json!([
            {"op": "add", "node": approval},
            {"op": "add", "node": keeper},
            {"op": "add", "node": relay},
            {"op": "add", "node": loose},
        ]),
    );
    world.until("the approval to join the graph", |world| {
        world
            .events_of("shaped", "edit-committed")
            .iter()
            .any(|event| event["payload"]["command"]["op"] == "add")
    });
    validated(
        &world,
        "shaped",
        &json!({"version": 3, "commands": [{"op": "attest", "ref": "zephyrine-approval"}]}),
    )
    .exited(exit_for("pass"));
    validated(
        &world,
        "shaped",
        &json!({"version": 3, "commands": [{"op": "attest", "ref": "nowhere"}]}),
    )
    .exited(exit_for("unavailable"));

    // Every edit of an envelope is judged as it would leave the graph: detaching the
    // relay from the private keeper makes it public, so a note to it in the same envelope
    // carrying a private term is refused; reparenting the loose node behind the keeper
    // makes it private, so the same note to it passes.
    let to = |id: &str| note(id, "follow the zephyrine layout");
    validated(
        &world,
        "shaped",
        &json!({"version": 3, "commands": [to("relay")]}),
    )
    .exited(exit_for("pass"));
    validated(
        &world,
        "shaped",
        &json!({"version": 3, "commands": [
            {"op": "drop", "id": "keeper", "dependents": "detach"},
            to("relay"),
        ]}),
    )
    .exited(exit_for("refuse"));
    validated(
        &world,
        "shaped",
        &json!({"version": 3, "commands": [to("loose")]}),
    )
    .exited(exit_for("refuse"));
    validated(
        &world,
        "shaped",
        &json!({"version": 3, "commands": [
            {"op": "reparent", "id": "loose", "deps": ["keeper"]},
            to("loose"),
        ]}),
    )
    .exited(exit_for("pass"));

    // A node an envelope drops is judged by the clearance it had: dropping the public
    // loose node with a reason naming a private term is refused.
    validated(
        &world,
        "shaped",
        &json!({"version": 3, "commands": [
            {"op": "drop", "id": "loose", "dependents": "detach",
             "reason": "the zephyrine copy replaces it"},
        ]}),
    )
    .exited(exit_for("refuse"));
    validated(
        &world,
        "shaped",
        &json!({"version": 3, "commands": [
            {"op": "drop", "id": "loose", "dependents": "detach", "reason": "not needed"},
        ]}),
    )
    .exited(exit_for("pass"));

    // So is a requeue's amendment: amended into the public repository, the parked keeper
    // is public, and the same note to it is refused.
    validated(
        &world,
        "shaped",
        &json!({"version": 3, "commands": [to("keeper")]}),
    )
    .exited(exit_for("pass"));
    validated(
        &world,
        "shaped",
        &json!({"version": 3, "commands": [
            {"op": "requeue", "id": "keeper", "amend": {"repo": "library"}},
            to("keeper"),
        ]}),
    )
    .exited(exit_for("refuse"));

    // A routed reply — the record the bus routes a reply into, wrapping it — is judged as
    // the envelope it carries: its commands and its text addressed to no node.
    validated(
        &world,
        "shaped",
        &json!({"id": 0, "at": 0, "reply": {"version": 3, "commands": [to("examples")]}}),
    )
    .exited(exit_for("refuse"));
    validated(
        &world,
        "shaped",
        &json!({"id": 0, "at": 0, "reply": {"completion": false, "message": "a zephyrine aside"}}),
    )
    .exited(exit_for("refuse"));
    validated(
        &world,
        "shaped",
        &json!({"id": 0, "at": 0, "reply": {"completion": false, "message": "a plain aside"}}),
    )
    .exited(exit_for("pass"));

    // A command naming no node is judged as public text over its own payload: a
    // completion whose reason names a private term is refused.
    validated(
        &world,
        "shaped",
        &json!({"version": 3, "commands": [
            {"op": "complete", "reason": "the zephyrine example shipped"},
        ]}),
    )
    .exited(exit_for("refuse"));
    validated(
        &world,
        "shaped",
        &json!({"version": 3, "commands": [{"op": "complete", "reason": "all shipped"}]}),
    )
    .exited(exit_for("pass"));

    // A retry is judged by the replacement it would put in: retried into the public
    // repository, the producer's replacement is public and its private term refused;
    // retried where it was, it stays private and passes.
    let mut into_public = public("generalize-2", &[]);
    into_public["task"] =
        json!("## What\nShip the zephyrine example.\n\n## Acceptance criteria\n- it is published.");
    validated(
        &world,
        "shaped",
        &json!({"version": 3, "commands": [{"op": "retry", "id": "generalize", "node": into_public}]}),
    )
    .exited(exit_for("refuse"));
    let mut in_place = producer("generalize-2", &[]);
    in_place["task"] =
        json!("## What\nShip the zephyrine example.\n\n## Acceptance criteria\n- it is published.");
    validated(
        &world,
        "shaped",
        &json!({"version": 3, "commands": [{"op": "retry", "id": "generalize", "node": in_place}]}),
    )
    .exited(exit_for("pass"));

    // A live edit giving the consumer an alternate base is refused, and not committed: it
    // is parked, then requeued with an amendment naming one.
    reply(
        &world,
        "shaped",
        json!([{"op": "cancel", "id": "examples", "reason": "hold it while the export waits"}]),
    );
    refused_reply(
        &world,
        "shaped",
        &json!({"version": 3, "commands": [
            {"op": "requeue", "id": "examples", "amend": {"base_branch": "topic"}},
        ]})
        .to_string(),
    )
    .err_has("alternate private context");
    assert!(
        world
            .events_of("shaped", "edit-committed")
            .iter()
            .all(|event| event["payload"]["command"]["op"] != "requeue"),
        "the refused requeue was committed"
    );
    world.release("generalize.go");
}

#[test]
fn a_consumer_whose_neutrality_cannot_be_checked_is_refused_at_load() {
    let (world, private, _) = mixed_world("boundary-unchecked");
    // The private repository's committed declaration cannot be read, so no term check
    // over the run's scope can decide.
    std::fs::write(
        private.checkout.join("private-terms.toml"),
        "schema_version = 1\nterms = [\n",
    )
    .expect("a broken declaration");
    crate::harness::git(&world, &private.checkout, &["add", "-A"]);
    crate::harness::git(
        &world,
        &private.checkout,
        &["commit", "-qm", "chore: break it"],
    );
    let reason = refused_by_check(&world, "unchecked", &exported_plan("unchecked"));
    assert!(reason.contains("must be neutral"), "{reason}");
    assert!(
        reason.contains("the public boundary check is unavailable"),
        "{reason}"
    );
}

#[cfg(unix)]
#[test]
fn an_export_producer_recorded_done_with_no_kept_branch_never_starts_its_consumer() {
    let (world, _, _) = mixed_world("boundary-unkept");
    world.script("generalize.work-at", "examples/generic/sample.md");
    world.script("generalize.work", "a generic example\n");
    world.script("gate.wait", "hold");
    let mut plan = exported_plan("unkept");
    plan["tasks"]
        .as_array_mut()
        .expect("nodes")
        .push(crate::harness::agent("gate", &[]));
    plan["tasks"][1]["deps"] = json!(["generalize", "gate"]);
    let project = world.plan("unkept", &plan);
    world.run(&["start", &project, "--detach"]).exited(0);
    until_settled(&world, "unkept", "generalize");
    crate::harness::end_driver(&world, "unkept");
    // llmlint: ignore-block[tests_mirror_real_usage] a producer settled `done` with no
    // kept branch is a state no current preservation writes — every one carries its
    // branch — so it is the older or damaged durable record an adopting driver meets at
    // the real adoption boundary, as the preserve-stacking journey models it. The
    // compiled binary must refuse the consumer's dispatch rather than start it from the
    // default base; no engine, session or repository operation is substituted.
    let mut events = world.journal("unkept");
    for event in &mut events {
        if event["labels"]["node"] == "generalize" && event["kind"] == "node-settled" {
            if let Some(payload) = event["payload"].as_object_mut() {
                payload.remove("branch");
            }
        }
    }
    let contents: String = events.iter().map(|event| format!("{event}\n")).collect();
    std::fs::write(world.run_file("unkept", "events.jsonl"), contents).expect("the record");
    let checkpoint = world.run_file("unkept", "checkpoint.json");
    if checkpoint.exists() {
        std::fs::remove_file(checkpoint).expect("the checkpoint is dropped");
    }
    // llmlint: ignore-end[tests_mirror_real_usage]
    world.run(&["adopt", "unkept", "--detach"]).exited(0);
    world.release("gate.go");
    until_settled(&world, "unkept", "examples");
    let detail = detail_of(&world, "unkept", "examples");
    assert!(detail.contains("settled with no kept branch"), "{detail}");
    assert!(tasks_of(&world, "examples").is_empty());
    assert!(!world.run_file("unkept", "exports.json").is_file());
}

#[test]
fn a_change_request_description_is_written_over_the_run_scope() {
    let (world, _, _, _) = scoped_world("scope-described");
    // The public repository opens change requests, which its worker opens as a draft.
    std::fs::write(
        world.onevcs_home().join("rules.yml"),
        "version: 4\nrules:\n  - match: {owner: owner, name: library}\n    publication: \
         change-open\n    visibility: public\n  - match: {owner: owner}\n    visibility: \
         private\ndefault:\n  publication: local-direct\n  approvals: none\n",
    )
    .expect("the rules file is written");
    let drafting = world.pr_author_graph();
    let launch = |name: &str, body: &str| {
        world.script("pr-author.body", body);
        let node = format!("described-{name}");
        world.script(&format!("{node}.work"), "the worker wrote this\n");
        world.script(&format!("{node}.drafts"), "wip: the worker's title");
        world.script(
            &format!("{node}.drafts-body"),
            "## What\nThe worker's own words.\n",
        );
        let mut keeper = lifecycle(&format!("keeper-{name}"), &[]);
        keeper["parked"] = json!(true);
        let project = world.plan(
            name,
            &mixed_plan(name, vec![keeper, public(&node, &[])], vec![]),
        );
        world
            .run(&[
                "start",
                &project,
                "--attach",
                "--pr-author-graph",
                &drafting,
            ])
            .settled();
    };
    // A description naming only B, which the run does not name, is written.
    launch("cites-b", "## What\nBuilt like owner/beta does it.\n");
    assert_eq!(
        world.events_of("cites-b", "change-described").len(),
        1,
        "{}",
        world.dump()
    );
    // One naming A is refused before the host is written, and the worker's stands.
    launch("cites-a", "## What\nBuilt like owner/service does it.\n");
    assert!(
        world.events_of("cites-a", "change-described").is_empty(),
        "a description naming the run's private repository was written"
    );
    let detail = detail_of(&world, "cites-a", "described-cites-a");
    assert!(detail.contains("was not written onto"), "{detail}");
    assert!(!detail.contains("owner/service"), "{detail}");
}

#[cfg(unix)]
#[test]
fn an_adopting_driver_resumes_a_consumer_from_the_export_its_predecessor_recorded() {
    adopted_from_the_recorded_export(Home::Shared);
}

/// The same takeover over a private canonical home: the adopter reads the canonical graph,
/// never the consumer's projection, and resumes from the export the record holds.
#[test]
fn an_adopting_driver_resumes_a_consumer_from_the_recorded_export_in_a_private_home() {
    adopted_from_the_recorded_export(Home::Private);
}

fn adopted_from_the_recorded_export(home: Home) {
    let (world, _, library) = home.world(match home {
        Home::Shared => "boundary-adopted",
        Home::Private => "boundary-adopted-private",
    });
    world.script("generalize.work-at", "examples/generic/sample.md");
    world.script("generalize.work", "a generic example\n");
    world.script("examples.work", "built on it\n");
    world.script("examples.wait", "hold");
    let project = home.project(&world, "adopted", &home.exported_plan("adopted"));
    world.run(&["start", &project, "--detach"]).exited(0);
    world.until("the consumer to hold its session", |world| {
        !branches_of(world, "adopted", "examples").is_empty()
    });
    let exported = world.run_json("adopted", "exports.json")[0]["exported"]
        .as_str()
        .expect("the recorded export")
        .to_owned();
    // The driver goes away with the consumer mid-dispatch; another takes the run over.
    crate::harness::end_driver(&world, "adopted");
    world.release("examples.go");
    world.run(&["adopt", "adopted", "--attach"]).settled();

    let consumer = settled(&world, "adopted", "examples");
    assert_eq!(consumer["status"], "done", "{consumer}\n{}", world.dump());
    // Every session the consumer opened, under either driver, is the one recorded export;
    // the record holds that one export and no other.
    let opened = branches_of(&world, "adopted", "examples");
    assert!(!opened.is_empty());
    for branch in &opened {
        assert_eq!(branch, &exported);
    }
    let recorded = world.run_json("adopted", "exports.json");
    assert_eq!(recorded.as_array().map(Vec::len), Some(1), "{recorded}");
    git_out(&world, &library.checkout, &["fetch", "origin"]);
    assert_eq!(
        git_out(
            &world,
            &library.checkout,
            &["show", "origin/main:examples/sample.md"]
        ),
        "a generic example"
    );
    home.kept_one_view(&world, "adopted", &["generalize", "examples"]);
}

#[test]
fn a_ticket_of_a_private_source_is_never_named_on_a_plan_store_that_is_not_private() {
    // A second source, declared private, holds the ticket a node delivers; the plans
    // source is not declared private. Declaring a visibility opts the store into the
    // boundary, so the engine supplies its policy.
    let world = World::new("boundary-private-ticket");
    let root = world.root.join("private-tickets");
    std::fs::create_dir_all(root.join("projects")).expect("a projects directory");
    std::fs::create_dir_all(root.join("tasks").join("board")).expect("a tasks directory");
    std::fs::write(
        root.join("projects").join("board.md"),
        "---\ntitle: \"Board\"\n---\n",
    )
    .expect("the board");
    std::fs::write(
        root.join("tasks").join("board").join("t1.md"),
        "---\ntitle: \"Ticket t1\"\nproject: board\nstatus: todo\n---\n",
    )
    .expect("the ticket");
    let world = world
        .with_env("ONETASKGRAPH_SOURCES__TICKETS__PLUGIN", "local-md")
        .with_env(
            "ONETASKGRAPH_SOURCES__TICKETS__CONFIG__ROOT",
            &root.to_string_lossy(),
        )
        .with_env("ONETASKGRAPH_SOURCES__TICKETS__VISIBILITY", "private");
    world.script("keep.wait", "hold");
    let project = world.plan(
        "ticketed",
        &plan_of("ticketed", vec![crate::harness::agent("keep", &[])]),
    );
    world.run(&["start", &project, "--detach"]).exited(0);
    world.until("the keeper to be in flight", |world| {
        !world.events_of("ticketed", "node-dispatched").is_empty()
    });
    // A node delivering the private ticket joins the plan, and the write-back creates its
    // item on the plans source: the store withholds the reference to an item of a source
    // declared private, on a source that is not, so the item is written naming none.
    let mut ship = crate::harness::agent("ship", &[]);
    ship["delivers"] = json!(["tickets:board/t1"]);
    ship["parked"] = json!(true);
    reply(&world, "ticketed", json!([{"op": "add", "node": ship}]));
    world.until("the write-back to create the node's item", |world| {
        world
            .store_tasks(&project)
            .iter()
            .any(|task| task["item"]["metadata"]["onepipeline.id"] == "ship")
    });
    let created = world
        .store_tasks(&project)
        .into_iter()
        .find(|task| task["item"]["metadata"]["onepipeline.id"] == "ship")
        .expect("the node's item");
    assert!(
        !created.to_string().contains("tickets:board/t1"),
        "the plans source names the private ticket: {created}"
    );
    world.release("keep.go");
}

#[test]
fn every_side_of_a_mixed_plan_is_told_which_it_is_on() {
    let (world, _, _) = mixed_world("boundary-sides");
    world.script("generalize.work-at", "examples/generic/sample.md");
    world.script("generalize.work", "a generic example\n");
    world.script("examples.work", "built on it\n");
    world.script("inner.work", "private work\n");
    let mut plan = exported_plan("sides");
    let nodes = plan["tasks"].as_array_mut().expect("nodes");
    // A private node that produces nothing, and a direct node naming no repository.
    nodes.push(lifecycle("inner", &[]));
    nodes.push(crate::harness::agent("notes", &[]));
    let project = world.plan("sides", &plan);
    world.run(&["start", &project, "--attach"]).settled();
    let task_of = |opening: &str| {
        world
            .invocations()
            .into_iter()
            .filter(|call| call["tool"] == "oneagentgraph")
            .filter_map(|call| crate::harness::task_handed(&call))
            .find(|task| task.starts_with(opening))
            .unwrap_or_else(|| panic!("no dispatch opened {opening:?}"))
    };
    // The private node that produces nothing is told it is private and how private work
    // reaches a public node.
    let inner = task_of("## What\nShip inner.");
    assert!(
        inner.contains(r#"{"boundary":{"mixed":true,"clearance":"private"}}"#),
        "{inner}"
    );
    assert!(inner.contains("This node is private."), "{inner}");
    assert!(
        inner.contains("generalize -> preserve -> export -> consume"),
        "{inner}"
    );
    // The direct node naming no repository and depending on nothing is public, and told
    // so, with no branch to cut.
    let notes = task_of("## What\nDo notes.");
    assert!(
        notes.contains(r#"{"boundary":{"mixed":true,"clearance":"public"}}"#),
        "{notes}"
    );
    assert!(notes.contains("This node is public."), "{notes}");
    assert!(notes.contains("Everything it writes is public"), "{notes}");
}

#[test]
fn a_public_branch_a_node_keeps_is_preserved_over_the_run_scope_and_not_the_whole_registry() {
    let (world, _, _, library) = scoped_world("scope-kept");
    // The run names A (a parked node in its repository) and keeps two branches of the
    // public repository: one naming only B, which it does not name, and one naming A.
    let kept = |id: &str, said: &str| {
        world.script(&format!("{id}.work"), &format!("{said}\n"));
        let mut node = public(id, &[]);
        node["publish"] = json!("preserve");
        node
    };
    let mut keeper = lifecycle("keeper", &[]);
    keeper["parked"] = json!(true);
    let project = world.plan(
        "kept-public",
        &mixed_plan(
            "kept-public",
            vec![
                keeper,
                kept("cites-b", "see owner/beta"),
                kept("cites-a", "see owner/service"),
            ],
            vec![],
        ),
    );
    world.run(&["start", &project, "--detach"]).exited(0);
    for node in ["cites-b", "cites-a"] {
        until_settled(&world, "kept-public", node);
    }
    let settlement = |node: &str| {
        world
            .events_of("kept-public", "node-settled")
            .into_iter()
            .find(|event| event["labels"]["node"] == node)
            .expect("a settlement")["payload"]
            .clone()
    };
    let b = settlement("cites-b");
    assert_eq!(b["outcome"], "preserved", "{b}\n{}", world.dump());
    let pushed = crate::harness::git(
        &world,
        &library.origin,
        &[
            "ls-remote",
            ".",
            &format!("refs/heads/{}", b["branch"].as_str().unwrap_or("x")),
        ],
    );
    assert!(
        !pushed.trim().is_empty(),
        "the branch naming only B was not kept"
    );
    let a = settlement("cites-a");
    assert_eq!(a["outcome"], "infrastructure-failure", "{a}");
    names_no_node(
        &world,
        "kept-public",
        a["detail"].as_str().unwrap_or_default(),
    );
    assert!(
        a["detail"]
            .as_str()
            .unwrap_or_default()
            .contains("public output carries a term"),
        "{a}"
    );
}

#[test]
fn an_unknown_an_unregistered_and_a_local_only_repository_are_each_private() {
    let (world, _, _) = mixed_world("boundary-unknowns");
    // A hosted repository the host is never asked about and no rule declares — unknown —
    // a local checkout with no origin, and a repository the host never registered.
    let gamma = world.extra_repository("gamma");
    // Local-only: its origin is a repository on this disk, which no host can be asked
    // about.
    let local_origin = world.root.join("local-only.git");
    std::fs::create_dir_all(&local_origin).expect("a scratch directory");
    crate::harness::git(
        &world,
        &local_origin,
        &["init", "-q", "--bare", "--initial-branch=main"],
    );
    crate::harness::git(
        &world,
        &world.root,
        &["clone", "-q", &local_origin.to_string_lossy(), "local-only"],
    );
    let local = world.root.join("local-only");
    std::fs::write(local.join("README.md"), "local\n").expect("a file");
    crate::harness::git(&world, &local, &["add", "-A"]);
    crate::harness::git(&world, &local, &["commit", "-qm", "chore: seed"]);
    crate::harness::git(&world, &local, &["push", "-q", "-u", "origin", "main"]);
    world.register(&local, None);
    std::fs::write(
        world.onevcs_home().join("rules.yml"),
        "version: 4\nrules:\n  - match: {owner: owner, name: service}\n    visibility: \
         private\n  - match: {owner: owner, name: library}\n    visibility: public\n\
         default:\n  publication: local-direct\n  approvals: none\n",
    )
    .expect("the rules file is written");
    drop(gamma);
    for (name, repo) in [
        ("unknown", "gamma".to_owned()),
        ("local-only", local.to_string_lossy().into_owned()),
        ("unregistered", "github.com/owner/ghost".to_owned()),
    ] {
        let mut upstream = lifecycle("upstream", &[]);
        upstream["repo"] = json!(repo);
        upstream["parked"] = json!(true);
        let reason = refused_by_check(
            &world,
            name,
            &mixed_plan(name, vec![upstream, public("after", &["upstream"])], vec![]),
        );
        assert!(
            reason.contains("depends on a private node"),
            "{name}: {reason}"
        );
        names_none(&world, &reason, &["upstream", "after"]);
    }

    // An unregistered repository in a run's scope makes its checks unavailable, never a
    // pass: named beside a public node's own repository, it is in scope though nothing
    // can be opened there.
    let mut both = public("both", &[]);
    both["repo"] = json!("github.com/owner/library");
    both["parked"] = json!(true);
    let mut plain = public("plain", &[]);
    plain["parked"] = json!(true);
    let project = world.plan("ghosted", &mixed_plan("ghosted", vec![both, plain], vec![]));
    let identifier = project.strip_prefix("plans:").expect("a plans project");
    for entry in std::fs::read_dir(world.store().join("tasks").join(identifier))
        .expect("the plan's tasks")
        .flatten()
    {
        let held = std::fs::read_to_string(entry.path()).expect("a task");
        if held.contains("onepipeline.id: both") {
            let named = held.replacen(
                "- github.com/owner/library\n",
                "- github.com/owner/library\n- github.com/owner/ghost\n",
                1,
            );
            assert_ne!(held, named, "the task names no repository list");
            std::fs::write(entry.path(), named).expect("the task names both");
        }
    }
    world.run(&["start", &project, "--detach"]).exited(0);
    world.until("the run to be recorded", |world| {
        !world.events_of("ghosted", "run-started").is_empty()
    });
    validated(
        &world,
        "ghosted",
        &json!({"version": 3, "commands": [note("plain", "a plain note")]}),
    )
    .exited(exit_for("unavailable"))
    .err_has("could not judge");
}

#[test]
fn a_private_node_written_back_is_private_on_the_store_s_own_field() {
    // A plans source declared private, which takes private items.
    let world = World::new("boundary-written-private")
        .with_env("ONETASKGRAPH_SOURCES__PLANS__VISIBILITY", "private");
    world.script("keep.wait", "hold");
    let project = world.plan(
        "classified",
        &plan_of("classified", vec![crate::harness::agent("keep", &[])]),
    );
    // A private source can hold public projects too. Classify this board private
    // explicitly: member copies preserve the destination project's classification.
    let file = world
        .store()
        .join("projects")
        .join(format!("{}.md", crate::harness::project_id("classified")));
    let held = std::fs::read_to_string(&file).expect("the project document");
    let classified = held.replacen("---\n", "---\nclassification: private\n", 1);
    assert_ne!(held, classified, "the project document has no front matter");
    std::fs::write(&file, classified).expect("the project is classified private");
    world.run(&["start", &project, "--detach"]).exited(0);
    world.until("the keeper to be in flight", |world| {
        !world.events_of("classified", "node-dispatched").is_empty()
    });
    let mut secret = crate::harness::agent("secret", &[]);
    secret["classification"] = json!("private");
    secret["parked"] = json!(true);
    reply(&world, "classified", json!([{"op": "add", "node": secret}]));
    world.until("the write-back to create the node's item", |world| {
        world
            .store_tasks(&project)
            .iter()
            .any(|task| task["item"]["metadata"]["onepipeline.id"] == "secret")
    });
    let created = world
        .store_tasks(&project)
        .into_iter()
        .find(|task| task["item"]["metadata"]["onepipeline.id"] == "secret")
        .expect("the node's item");
    assert_eq!(created["item"]["classification"], "private", "{created}");
    assert!(
        created["item"]["metadata"]
            .get("onepipeline.classification")
            .is_none(),
        "the classification was written as a reserved key: {created}"
    );
    world.release("keep.go");
}

#[test]
fn settlement_writebacks_leave_a_stored_term_for_the_sweep_and_refuse_a_private_item() {
    for level in ["repository", "ancestor", "reject", "private-item"] {
        let (world, private, _, _) = scoped_world(&format!("sanitize-body-{level}"));
        let world = world.with_env("ONETASKGRAPH_SOURCES__PLANS__VISIBILITY", "public");
        if level == "repository" {
            declare_replacement(&world, &private);
        } else if level == "ancestor" {
            std::fs::write(private.checkout.parent().unwrap().join("private-terms.toml"),
                "schema_version = 2\nterms = [\"velvetquasar\"]\nreplacements = [{term = \"velvetquasar\", with = \"sample\"}]\n"
            ).unwrap();
        }
        if level != "private-item" {
            world.script("work.work", "a neutral example\n");
        }
        let held = world.rendezvous("work");
        let mut node = if level == "private-item" {
            crate::harness::agent("work", &[])
        } else {
            lifecycle("work", &[])
        };
        if level != "private-item" {
            node["task"] = json!(format!(
                "{}\nAn operator's velvetquasar body.\n",
                node["task"].as_str().unwrap()
            ));
        }
        let project = world.plan("sanitized", &plan_of("sanitized", vec![node]));
        world.run(&["start", &project, "--detach"]).exited(0);
        let worker = held.arrived_within_a_step(&world, "work to start");
        world.until_store("the dispatch's status write to land", |world| {
            world.store_tasks(&project).iter().any(|task| {
                task["item"]["status"]["category"] == "in-progress"
                    && (level == "private-item"
                        || task["item"]["metadata"]["onepipeline.dispatch"]["branch"].is_string())
            })
        });
        let task = world.store_tasks(&project).remove(0);
        let native = task["id"].as_str().unwrap().strip_prefix("plans:").unwrap();
        let path = world.store().join("tasks").join(format!("{native}.md"));
        let before = std::fs::read_to_string(&path).unwrap();
        if level == "reject" {
            declare_terms(&world, &private, &["velvetquasar"]);
        }
        let poisoned = if level == "private-item" {
            // A person editing the public Markdown board adds a private repository to the item.
            let rest = before.strip_prefix("---\n").expect("front matter");
            let (front, body) = rest.split_once("---\n").expect("closed front matter");
            let mut front: serde_json::Map<String, Value> =
                onepipeline_testfakes::yaml::from_str(front).unwrap();
            front.insert("repositories".into(), json!(["github.com/owner/service"]));
            format!(
                "---\n{}---\n{body}",
                onepipeline_testfakes::yaml::to_string(&front).unwrap()
            )
        } else {
            // Restore the stored spelling after the dispatch's write: a term a person put back
            // on the item, which the settlement's narrow write neither reads for nor rewrites.
            let held = before.replace(
                "An operator's sample body.",
                "An operator's velvetquasar body.",
            );
            assert!(held.contains("An operator's velvetquasar body."), "{held}");
            held
        };
        std::fs::write(&path, &poisoned).unwrap();
        worker.release();
        until_settled(&world, "sanitized", "work");
        if level == "private-item" {
            world.until("the settlement write to be refused", |world| {
                projections(world, "sanitized").contains("not-private-destination")
            });
            assert_eq!(
                std::fs::read_to_string(&path).unwrap(),
                poisoned,
                "a refused write mutated the item"
            );
            let record = projections(&world, "sanitized");
            assert!(
                record.contains("The item's `repositories` already named a private repository"),
                "{record}"
            );
        } else {
            world.until_store("the settlement to be stored", |world| {
                world.store_tasks(&project).iter().any(|task| {
                    task["item"]["metadata"]["onepipeline.settlement"]["status"] == "done"
                })
            });
            let written = std::fs::read_to_string(&path).unwrap();
            assert!(
                written.contains("An operator's velvetquasar body."),
                "the settlement's narrow write rewrote what it did not write: {written}"
            );
            let record = projections(&world, "sanitized");
            assert!(!record.contains("boundary-refused"), "{record}");
        }
    }
}

#[test]
fn settlement_locator_refusals_and_unavailable_answers_never_repeat_the_native_id() {
    for unavailable in [false, true] {
        let (world, private, _, _) = scoped_world(&format!("sanitize-locator-{unavailable}"));
        let world = world.with_env("ONETASKGRAPH_SOURCES__PLANS__VISIBILITY", "public");
        let nodes = if unavailable {
            // A direct agent settles without a repository publication fence, so the broken
            // level is met by its settlement write. The parked node supplies the private scope.
            let mut anchor = lifecycle("anchor", &[]);
            anchor["parked"] = json!(true);
            vec![crate::harness::agent("work", &[]), anchor]
        } else {
            world.script("work.work", "a neutral example\n");
            vec![lifecycle("work", &[])]
        };
        let held = world.rendezvous("work");
        let project = world.plan("screened", &plan_of("screened", nodes));
        let folder = world
            .store()
            .join("tasks")
            .join(crate::harness::project_id("screened"));
        let path = folder.join("000-velvetquasar.md");
        std::fs::rename(folder.join("000-work.md"), &path).unwrap();
        world.run(&["start", &project, "--detach"]).exited(0);
        let worker = held.arrived_within_a_step(&world, "work to start");
        world.until_store(
            "the dispatch write to land before the declaration changes",
            |world| {
                world.store_tasks(&project).iter().any(|task| {
                    task["item"]["status"]["category"] == "in-progress"
                        && (unavailable
                            || task["item"]["metadata"]["onepipeline.dispatch"]["branch"]
                                .is_string())
                })
            },
        );
        let before = std::fs::read_to_string(&path).unwrap();
        if unavailable {
            std::fs::write(
                private
                    .checkout
                    .parent()
                    .unwrap()
                    .join("private-terms.toml"),
                [0xff],
            )
            .unwrap();
        } else {
            declare_replacement(&world, &private);
        }
        worker.release();
        until_settled(&world, "screened", "work");
        let kind = if unavailable {
            "boundary-unavailable"
        } else {
            "boundary-refused"
        };
        world.until("the settlement refusal to be journaled", |world| {
            world
                .events_of("screened", "planner-surface-queued")
                .iter()
                .any(|event| {
                    event["payload"]["message"]
                        .as_str()
                        .is_some_and(|message| message.contains(kind))
                })
        });
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            before,
            "a refused write mutated the item"
        );
        let records = projections(&world, "screened");
        let refusal: Value = records
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .find(|record| record["kind"] == kind)
            .expect("a refused projection");
        assert_eq!(refusal["items"], json!(["work"]), "{refusal}");
        let reason = refusal["reason"].as_str().expect("the store's refusal");
        // The unavailable fallback redacts the source first, then the item in that list.
        let locator = if unavailable {
            "<redacted item 2>"
        } else {
            "<redacted item 1>"
        };
        assert!(reason.contains(locator), "{reason}");
        if unavailable {
            assert!(reason.contains("<redacted source 1>"), "{reason}");
        } else {
            assert!(reason.contains("source plans"), "{reason}");
        }
        let log = std::fs::read_to_string(world.run_file("screened", "driver.log")).unwrap();
        let stderr = log
            .lines()
            .filter(|line| line.contains("onetaskgraph write-back failed"))
            .collect::<Vec<_>>()
            .join("\n");
        let journal = world
            .events_of("screened", "planner-surface-queued")
            .iter()
            .filter_map(|event| event["payload"]["message"].as_str())
            .filter(|message| message.contains(kind))
            .collect::<Vec<_>>()
            .join("\n");
        for sink in [&stderr, reason, &journal] {
            assert!(
                sink.contains(locator),
                "the screened locator is missing: {sink}"
            );
            assert!(
                !sink.to_lowercase().contains("velvetquasar"),
                "a refusal repeated the private spelling: {sink}"
            );
        }
        assert!(
            !records.to_lowercase().contains("velvetquasar"),
            "{records}"
        );
    }
}

#[test]
fn replacements_do_not_relax_publication_checks_or_public_id_derivation() {
    for replacement in [false, true] {
        for surface in ["branch", "commit", "title"] {
            let (world, private, library) =
                mixed_world(&format!("sanitize-reject-{replacement}-{surface}"));
            if replacement {
                declare_replacement(&world, &private);
            } else {
                declare_terms(&world, &private, &["velvetquasar"]);
            }
            let world = if surface == "branch" {
                world.with_env("ONEVCS_BRANCH_PREFIX", "velvetquasar/")
            } else {
                world
            };
            let mut anchor = lifecycle("anchor", &[]);
            anchor["parked"] = json!(true);
            let mut work = public("work", &[]);
            world.script("work.work", "a neutral example\n");
            if surface == "commit" {
                world.script("work.commit-saying", "feat: add velvetquasar example");
            }
            if surface == "title" {
                work["title"] = json!("feat: add velvetquasar example");
            }
            let run = format!("velvetquasar-{surface}");
            let project = world.plan(&run, &mixed_plan(&run, vec![anchor, work], vec![]));
            let before = git_out(&world, &library.origin, &["rev-parse", "main"]);
            world.run(&["start", &project, "--detach"]).exited(0);
            until_settled(&world, &run, "work");
            let refused = world
                .events_of(&run, "node-settled")
                .into_iter()
                .find(|event| event["labels"]["node"] == "work")
                .unwrap()["payload"]
                .clone();
            assert_ne!(refused["status"], "done", "{refused}");
            let detail = refused["detail"].as_str().expect("a publication refusal");
            assert!(
                detail.contains("public output carries a term"),
                "{surface}: {refused}"
            );
            assert!(!detail.to_lowercase().contains("velvetquasar"), "{detail}");
            assert_eq!(
                git_out(&world, &library.origin, &["rev-parse", "main"]),
                before
            );
            let launched = world.run_json(&run, "launch.json");
            let id = launched["public_id"].as_str().expect("a public id");
            assert!(
                id.starts_with("run-") && !id.contains("velvetquasar"),
                "{launched}"
            );
            assert_eq!(launched["name_withheld"], true, "{launched}");
        }
    }
}

/// An item a person resolves wakes a mixed run's watch without carrying what its public
/// node may not be shown: a title or text naming a private term becomes a surface naming
/// only the item, the action and the actor, and a clean one is carried whole.
#[test]
fn a_human_item_surface_on_a_mixed_run_withholds_what_the_boundary_refuses() {
    let (world, _) = held_mixed_run("item-surface", &["zephyrine"]);
    let config = world.root.join("xdg/onepipeline");
    std::fs::create_dir_all(&config).unwrap();
    std::fs::write(
        config.join("config.yaml"),
        "human_items:\n  enabled: true\n",
    )
    .unwrap();
    let raised_kind = |key: &str, title: &str, kind: &str| {
        let input = world.root.join(format!("{key}.json"));
        std::fs::write(
            &input,
            json!({
                "schema_version": 1,
                "dedup_key": key,
                "kind": kind,
                "title": title,
                "body": "What it needs from a person.",
                "priority": "high",
                "owner": {"session": "mgr", "run": "item-surface", "plan": null},
                "block": {"scope": "nothing"},
                "approval": null
            })
            .to_string(),
        )
        .unwrap();
        let raised = world.run(&["human-items", "raise", "--input", input.to_str().unwrap()]);
        raised.exited(0);
        raised.json()["item"]["item"]["id"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let raised_as = |key: &str, title: &str| raised_kind(key, title, "task");
    let item_surface = |id: &str| -> String {
        std::fs::read_to_string(world.run_file("item-surface", "channel/surfaces.jsonl"))
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .rfind(|record| {
                record["kind"] == "human-item" && record["message"].as_str().unwrap().contains(id)
            })
            .unwrap_or_else(|| panic!("{id} reached no surface"))["message"]
            .as_str()
            .unwrap()
            .to_owned()
    };

    let private = raised_as("private", "Tidy the zephyrine layout");
    world.run(&["human-items", "complete", &private]).exited(0);
    let withheld = item_surface(&private);
    assert!(!withheld.contains("zephyrine"), "{withheld}");
    assert!(withheld.starts_with("human-item-completed: "), "{withheld}");
    assert!(withheld.contains("withheld"), "{withheld}");

    let clean = raised_as("clean", "Tidy the plain layout");
    world.run(&["human-items", "complete", &clean]).exited(0);
    let carried = item_surface(&clean);
    assert!(carried.contains("Tidy the plain layout"), "{carried}");

    // What a person says afterwards is judged as well: a note's text and a reason.
    world
        .run(&[
            "human-items",
            "note",
            &clean,
            "--text",
            "Matches the zephyrine one.",
        ])
        .exited(0);
    let noted = item_surface(&clean);
    assert!(noted.starts_with("human-item-noted: "), "{noted}");
    assert!(
        !noted.contains("zephyrine") && noted.contains("withheld"),
        "{noted}"
    );
    let reasoned = raised_as("reasoned", "Tidy the other layout");
    world
        .run(&[
            "human-items",
            "dismiss",
            &reasoned,
            "--reason",
            "A zephyrine concern.",
        ])
        .exited(0);
    let dismissed = item_surface(&reasoned);
    assert!(
        dismissed.starts_with("human-item-dismissed: "),
        "{dismissed}"
    );
    assert!(
        !dismissed.contains("zephyrine") && dismissed.contains("withheld"),
        "{dismissed}"
    );

    // An answer is judged too, and one batch's surface is neutral whole: its ids only.
    let single = raised_kind("single", "Pick the layout", "question");
    world
        .run(&[
            "human-items",
            "answer",
            &single,
            "--text",
            "The zephyrine one.",
        ])
        .exited(0);
    let answered = item_surface(&single);
    assert!(answered.starts_with("human-item-answered: "), "{answered}");
    assert!(
        !answered.contains("zephyrine") && answered.contains("withheld"),
        "{answered}"
    );
    let one = raised_kind("batch-one", "Pick the first layout", "question");
    let two = raised_kind("batch-two", "Pick the second layout", "question");
    let file = world.root.join("batch.json");
    std::fs::write(
        &file,
        json!({"answers": [
            {"id": one, "text": "The zephyrine one."},
            {"id": two, "text": "The plain one."},
        ]})
        .to_string(),
    )
    .unwrap();
    let batch = world.run(&[
        "human-items",
        "answer-batch",
        "--input",
        file.to_str().unwrap(),
    ]);
    batch.exited(0);
    let id = batch.json()["batch"].as_str().unwrap().to_owned();
    let neutral = item_surface(&one);
    assert_eq!(item_surface(&two), neutral);
    assert!(neutral.starts_with("human-item-answered: "), "{neutral}");
    for named in [id.as_str(), one.as_str(), two.as_str(), "withheld"] {
        assert!(neutral.contains(named), "{named}: {neutral}");
    }
    for hidden in ["zephyrine", "Pick the", "plain one"] {
        assert!(!neutral.contains(hidden), "{hidden}: {neutral}");
    }
    world.release("generalize.go");
}

/// An answer kept for a project nobody had launched is judged by the run that takes it: one
/// whose boundary refuses the text is handed the item, the action and the actor alone.
#[test]
fn a_kept_answer_a_mixed_run_takes_withholds_what_the_boundary_refuses() {
    let (world, private, _) = mixed_world("boundary-kept-item");
    declare_terms(&world, &private, &["zephyrine"]);
    let config = world.root.join("xdg/onepipeline");
    std::fs::create_dir_all(&config).unwrap();
    std::fs::write(
        config.join("config.yaml"),
        "human_items:\n  enabled: true\n",
    )
    .unwrap();
    let name = "kept-item";
    let project = world.plan(name, &exported_plan(name));
    let input = world.root.join("question.json");
    std::fs::write(
        &input,
        json!({
            "schema_version": 1,
            "dedup_key": "layout",
            "kind": "question",
            "title": "Pick the layout",
            "body": "What it needs from a person.",
            "priority": "high",
            "owner": {"session": "mgr", "run": null, "plan": project},
            "block": {"scope": "nothing"},
            "approval": null
        })
        .to_string(),
    )
    .unwrap();
    let raised = world.run(&["human-items", "raise", "--input", input.to_str().unwrap()]);
    raised.exited(0);
    let id = raised.json()["item"]["item"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    world
        .run(&["human-items", "answer", &id, "--text", "The zephyrine one."])
        .exited(0);

    world.script("generalize.wait", "hold");
    world.run(&["start", &project, "--detach"]).exited(0);
    world.until("the producer to be in flight", |world| {
        !world.events_of(name, "node-dispatched").is_empty()
    });
    let log = std::fs::read_to_string(world.run_file(name, "channel/surfaces.jsonl")).unwrap();
    assert!(!log.contains("zephyrine"), "{log}");
    let told: Vec<String> = log
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .filter(|record| record["kind"] == "human-item")
        .map(|record| record["message"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(told.len(), 1, "{told:?}");
    assert!(
        told[0].starts_with(&format!("human-item-answered: {id} by ")),
        "{told:?}"
    );
    assert!(
        told[0].contains("withheld") && !told[0].contains("Pick the layout"),
        "{told:?}"
    );
    world.release("generalize.go");
}

/// The plan-edit hook is shown a public consumer's task as its dispatch is given it: the
/// `## Repository boundary` section included, while the producer it waits on is still running
/// — and byte for byte the task that consumer is dispatched with once the export is made.
#[test]
fn the_plan_edit_hook_is_shown_the_boundary_section_the_consumers_dispatch_is_told() {
    let (world, _private, _public) = mixed_world("boundary-edit-hook");
    world.script("generalize.work-at", "examples/generic/sample.md");
    world.script("generalize.work", "a generic example\n");
    world.script("examples.work", "what the public node built on it\n");
    world.script("generalize.wait", "hold");
    let hook = crate::harness::recording_edit_hook(&world);
    let name = "hookedboundary";
    let project = world.plan(name, &exported_plan(name));
    world
        .run(&[
            "start",
            &project,
            "--detach",
            "--plan-edit-hook",
            &hook.display().to_string(),
        ])
        .exited(0);
    world.until("the producer to be in flight", |world| {
        !world.events_of(name, "node-dispatched").is_empty()
    });
    let ruling = "Keep each example to one screen of code.";
    world
        .run_with_stdin(
            &["reply", name],
            &json!({"version": 2, "commands": [
                {"op": "amend", "id": "examples", "text": ruling}]})
            .to_string(),
        )
        .exited(0);
    let body = crate::harness::edit_hook_body(&world, "examples");
    assert!(body.contains("## Repository boundary"), "{body}");
    assert!(body.contains(ruling), "{body}");

    world.release("generalize.go");
    world.until("the consumer to be dispatched", |world| {
        !tasks_of(world, "examples").is_empty()
    });
    assert_eq!(
        tasks_of(&world, "examples")[0],
        body,
        "the hook was shown a task other than the one the consumer was dispatched with"
    );
}

/// A declined ruling is text addressed to the manager, which a public node may
/// yet be shown, so `decline-ruling` meets the boundary as `surface` does: a
/// reason carrying a private term is refused, naming no node, with nothing
/// queued, and the same decline in clean words is queued.
#[test]
fn a_decline_carrying_a_private_term_is_refused_before_anything_is_queued() {
    let (world, _) = held_mixed_run("declined", &["zephyrine"]);
    let replied = world.run_with_stdin(
        &["reply", "declined"],
        &json!({"version": 4, "commands": [{"op": "amend", "id": "examples",
            "text": "Keep the examples short."}]})
        .to_string(),
    );
    assert!(
        [0, onepipeline::error::EXIT_QUEUED].contains(&replied.code),
        "{}",
        replied.stderr
    );
    let id = replied.json()["reply"].as_u64().expect("the envelope's id");
    world.until("the amendment to be committed", |world| {
        world
            .events_of("declined", "edit-committed")
            .iter()
            .any(|event| event["payload"]["envelope"] == json!(id))
    });
    let reference = format!("c{id}.0");
    let refused = world.run_with_stdin(
        &["decline-ruling", "declined", "--ruling", &reference],
        "the zephyrine layout needs the long form",
    );
    refused.exited(REFUSED);
    assert!(!refused.stderr.contains("zephyrine"), "{}", refused.stderr);
    names_no_node(&world, "declined", &refused.stderr);
    assert!(
        world
            .events_of("declined", "planner-surface-queued")
            .iter()
            .all(|event| event["payload"]["kind"] != "declined-ruling"),
        "a refused decline was queued"
    );
    world
        .run_with_stdin(
            &["decline-ruling", "declined", "--ruling", &reference],
            "the plain layout needs the long form",
        )
        .exited(0)
        .out_has("\"queued\"");
    assert_eq!(
        world
            .events_of("declined", "planner-surface-queued")
            .iter()
            .filter(|event| event["payload"]["kind"] == "declined-ruling")
            .count(),
        1,
        "the clean decline was not queued"
    );
    world.release("generalize.go");
}
