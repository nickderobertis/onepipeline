//! Read counts of the compiled plan-output check and review over the real Linear plugin.
//! This binary reuses the e2e world and tracker, with its own scoped Nx test inputs.

#[path = "../e2e/harness.rs"]
mod harness;
// This journey uses only the shared tracker API for plan reads.
#[allow(dead_code)]
#[path = "../e2e/linear_loopback.rs"]
mod linear_loopback;

use harness::{posix_script, World};
use linear_loopback::{described, Linear, PROJECT, TEAM};
use serde_json::json;
use std::path::{Path, PathBuf};

const KEY_ENV: &str = "ONEPIPELINE_LOOPBACK_LINEAR_KEY";
const KIND: &str = "plan-review";
const BAR: &str = "sha256:the-bar";
const BY: &str = "review-plan";

struct Hosted {
    linear: Linear,
    launch: PathBuf,
    project: String,
    outputs: Vec<String>,
}

fn outputs_root(world: &World) -> PathBuf {
    let root = world.root.join("output-host");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("templates.yaml"),
        "onepipeline_templates: 1\ntemplates:\n  design-doc:\n    role: document\n    description: The design.\n    plan_output: true\n").unwrap();
    std::fs::write(root.join("design-doc.md.j2"), "# Design\n").unwrap();
    root
}

fn config_with_root(world: &World, root: &Path) -> String {
    let hook = posix_script(&world.root, "review-hook", "cat > /dev/null\nexit 0");
    let path = world.root.join("review-launch.json");
    std::fs::write(
        &path,
        json!({"schema_version": 14,
        "plan_edit_hook": {"command": [hook.display().to_string()], "timeout_seconds": 60},
        "template_root": root.display().to_string()})
        .to_string(),
    )
    .unwrap();
    path.display().to_string()
}

fn hosted_plan(world: &World, count: usize) -> Hosted {
    let linear = Linear::serve(
        &[("Todo", "unstarted")],
        &[("Planned", "planned")],
        "readcounts",
        &described(
            "",
            &json!({
                "onepipeline.schema_version": onepipeline::plan::PLAN_SCHEMA_VERSION,
                "onepipeline.concurrency": 1,
                "onepipeline.goal": {"text": "Deliver readcounts"}
            }),
        ),
        "Planned",
    );
    linear.file(
        "chore: build",
        &described(
            "## What\nBuild it.\n\n## Acceptance criteria\n- It is built.",
            &json!({"onepipeline.id": "build", "onepipeline.persona": "engineer"}),
        ),
        "Todo",
    );
    let outputs = (0..count)
        .map(|index| {
            let id = linear.add_document(
                &format!("Design {index}"),
                &described(
                    "# Design\n",
                    &json!({"onetaskgraph.template": {"template": "onepipeline:design-doc"}}),
                ),
            );
            format!("tracker:{id}")
        })
        .collect();
    let launch = world.root.join("hosted-launch");
    std::fs::create_dir_all(&launch).unwrap();
    std::fs::write(launch.join("onetaskgraph.yaml"), format!(
        "sources:\n  tracker:\n    plugin: linear\n    config:\n      api_key_env: {KEY_ENV}\n      team: {TEAM}\n      endpoint: {}\n      status_mapping:\n        todo: {{ task: Todo, project: Planned }}\n", linear.endpoint())).unwrap();
    Hosted {
        linear,
        launch,
        outputs,
        project: format!("tracker:{PROJECT}"),
    }
}

fn run_hosted(world: &World, launch: &Path, binary: &Path, args: &[&str]) -> harness::Run {
    let mut command = world.cmd_on(binary, args);
    for (key, _) in std::env::vars_os() {
        if key.to_string_lossy().starts_with("ONETASKGRAPH_") {
            command.env_remove(key);
        }
    }
    command
        .current_dir(launch)
        .env_remove("ONETASKGRAPH_DEFAULT_SOURCES")
        .env_remove(format!(
            "ONETASKGRAPH_SOURCES__{}__PLUGIN",
            harness::STORE_SOURCE.to_uppercase()
        ))
        .env_remove(harness::store_root_env());
    world.run_on(command, &args.join(" "))
}

/// The real engine over a read-counting tracker: a bound output check reuses the listing's
/// project, and a review reuses its loaded plan when listing outputs. Duplicate requested
/// kinds do not repeat checks; each hosted comment check still goes through onetaskgraph.
#[test]
fn output_and_review_reads_reuse_the_plan_for_one_two_and_three_outputs() {
    use crate::linear_loopback::Operation;
    let mut observed = Vec::new();
    for count in 1..=3 {
        let world =
            World::new(&format!("output-read-counts-{count}")).with_env(KEY_ENV, "a-loopback-key");
        let root = outputs_root(&world);
        let hosted = hosted_plan(&world, count);
        let config = config_with_root(&world, &root);
        let binary = crate::harness::binary();
        let run = |args: &[&str]| run_hosted(&world, &hosted.launch, &binary, args);
        let review_args = [
            "plan",
            "review",
            &hosted.project,
            "--kind",
            KIND,
            "--bar",
            BAR,
            "--by",
            BY,
            "--launch-config",
            &config,
            "--json",
        ];
        run(&review_args).exited(0);
        for review in [false, true] {
            let start = hosted.linear.log().len();
            let root = root.display().to_string();
            let result = if review {
                run(&review_args)
            } else {
                run(&[
                    "plan",
                    "outputs",
                    &hosted.project,
                    "--template-root",
                    &root,
                    "--kind",
                    KIND,
                    "--kind",
                    KIND,
                    "--kind",
                    "design-approval",
                    "--bar",
                    BAR,
                    "--json",
                ])
            };
            result.exited(0);
            let log = hosted.linear.log();
            let log = &log[start..];
            let reads = |op| log.iter().filter(|request| request.operation == op).count();
            let kinds = if review { 1 } else { 2 };
            let counts = (
                reads(Operation::Project),
                reads(Operation::Issues),
                reads(Operation::Documents),
                reads(Operation::Document),
                reads(Operation::DocumentComments),
            );
            println!(
                "{} outputs={count}: project, tasks, documents, document, comments = {counts:?}",
                if review { "review" } else { "outputs" }
            );
            // A review also checks the project's own attestation once, independently of loading
            // the plan; output listing has no project-attestation check.
            observed.push((review, count, counts, kinds));
            for output in &hosted.outputs {
                let native = output.split_once(':').expect("qualified output").1;
                for op in [Operation::Document, Operation::DocumentComments] {
                    assert_eq!(
                        log.iter()
                            .filter(|request| request.operation == op
                                && request.variables["id"] == native)
                            .count(),
                        kinds * if op == Operation::Document { 2 } else { 1 },
                        "{op:?} for {output}: {log:?}"
                    );
                }
            }
            let report = result.json();
            if review {
                assert_eq!(report["already_valid"], count + 2);
            } else {
                assert_eq!(report["outputs"].as_array().expect("outputs").len(), count);
                assert!(
                    report["outputs"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .all(|output| output["attestations"][0]["state"] == "valid"),
                    "{report}"
                );
            }
        }
    }
    for (review, count, counts, kinds) in observed {
        assert_eq!(
            counts,
            (
                if review { 2 } else { 1 },
                1,
                1,
                2 * count * kinds,
                count * kinds
            )
        );
    }
}
