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
    // An unrelated document has ambiguous approvals for both requested kinds. It must
    // never be checked merely because it shares the plan's project.
    let unrelated = linear.add_document("Unrelated", "Not a registered output.");
    for kind in [KIND, "design-approval"] {
        let approval: onetaskgraph_core::attestation::approval_comment::ApprovalComment =
            serde_json::from_value(json!({
                "schema": 1, "kind": kind, "label": kind,
                "content_digest": format!("sha256:{}", "0".repeat(64)),
                "bar": BAR, "board_copy": format!("tracker:{unrelated}"),
                "actor": "user:a-reviewer", "on_behalf_of": null,
                "at": "2026-12-01T09:30:00Z"
            }))
            .unwrap();
        for _ in 0..2 {
            linear.comment_document(
                &unrelated,
                &approval.body("linear"),
                linear_loopback::VIEWER,
            );
        }
    }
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

/// A plan read and a batch check have fixed listing counts across outputs and kinds.
/// Linear 0.20.1 still reads each document's comments separately inside that batch.
#[test]
fn output_and_review_reads_reuse_the_plan_for_one_two_and_three_outputs() {
    use crate::linear_loopback::Operation;
    let mut fixed_reads = std::collections::BTreeMap::new();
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
        let mut one_kind_reads = std::collections::BTreeMap::new();
        for kinds in 1..=2 {
            if kinds == 2 {
                // The design has an additional kind; all outputs already hold plan-review.
                let attested = run_hosted(
                    &world,
                    &hosted.launch,
                    &crate::harness::onetaskgraph_binary(),
                    &[
                        "document",
                        "attest",
                        &hosted.outputs[0],
                        "--kind",
                        "design-approval",
                        "--bar",
                        BAR,
                        "--by",
                        BY,
                        "--json",
                    ],
                );
                attested.exited(0);
            }
            for review in [false, true] {
                let start = hosted.linear.log().len();
                let root = root.display().to_string();
                let result = if review {
                    run(&review_args)
                } else {
                    let mut args = vec![
                        "plan",
                        "outputs",
                        &hosted.project,
                        "--template-root",
                        &root,
                        "--kind",
                        KIND,
                        "--kind",
                        KIND,
                    ];
                    if kinds == 2 {
                        args.extend(["--kind", "design-approval"]);
                    }
                    args.extend(["--bar", BAR, "--json"]);
                    run(&args)
                };
                result.exited(0);
                let log = hosted.linear.log();
                let log = &log[start..];
                let mut all_reads = std::collections::BTreeMap::new();
                for request in log {
                    *all_reads.entry(request.operation).or_insert(0_usize) += 1;
                }
                if kinds == 1 {
                    one_kind_reads.insert(review, all_reads.clone());
                } else {
                    assert_eq!(
                        all_reads, one_kind_reads[&review],
                        "no store operation grows with attestation kinds"
                    );
                }
                let mut fixed = all_reads;
                fixed.remove(&Operation::Document);
                fixed.remove(&Operation::DocumentComments);
                fixed.remove(&Operation::ProjectComments);
                if let Some(expected) = fixed_reads.get(&review) {
                    assert_eq!(
                        &fixed, expected,
                        "only Linear's document/comment fallback grows with outputs"
                    );
                } else {
                    fixed_reads.insert(review, fixed);
                }
                let reads = |op| log.iter().filter(|request| request.operation == op).count();
                let counts = (
                    reads(Operation::Project),
                    reads(Operation::Issues),
                    reads(Operation::Documents),
                    reads(Operation::Document),
                    reads(Operation::DocumentComments),
                    reads(Operation::ProjectComments),
                );
                println!("{} outputs={count} kinds={kinds}: project, tasks, documents, document, comments, project comments = {counts:?}",
                    if review { "review" } else { "outputs" });
                // The comments read answers where its document is filed, so no output's
                // document is read again; the linked plugin keeps a document's comments on
                // both the document and its project, so each output reads both once.
                assert_eq!(counts, (2, 2, 2, 0, count, count), "{log:?}");
                for output in &hosted.outputs {
                    let native = output.split_once(':').expect("qualified output").1;
                    assert_eq!(
                        log.iter()
                            .filter(|request| request.operation == Operation::DocumentComments
                                && request.variables["id"] == native)
                            .count(),
                        1,
                        "one comment read per output across kinds: {log:?}"
                    );
                }
                let report = result.json();
                if review {
                    assert_eq!(report["already_valid"], count + 2);
                } else {
                    let outputs = report["outputs"].as_array().expect("outputs");
                    assert_eq!(outputs.len(), count);
                    for output in outputs {
                        let attestations = output["attestations"].as_array().unwrap();
                        let expected = if kinds == 2 && output["id"] == hosted.outputs[0] {
                            2
                        } else {
                            1
                        };
                        assert_eq!(attestations.len(), expected, "{report}");
                        assert!(
                            attestations.iter().all(|held| held["state"] == "valid"),
                            "{report}"
                        );
                    }
                }
            }
        }
    }
}

/// Unselected ambiguous approvals do not affect output verdicts or the review's bars.
#[test]
fn unrelated_ambiguous_approvals_leave_output_verdicts_and_review_bars_intact() {
    let world = World::new("output-batch-verdicts").with_env(KEY_ENV, "a-loopback-key");
    let root = outputs_root(&world);
    let hosted = hosted_plan(&world, 1);
    let config = config_with_root(&world, &root);
    let binary = crate::harness::binary();
    let run = |args: &[&str]| run_hosted(&world, &hosted.launch, &binary, args);
    let review = |bar: &str| {
        let result = run(&[
            "plan",
            "review",
            &hosted.project,
            "--kind",
            KIND,
            "--bar",
            bar,
            "--by",
            BY,
            "--launch-config",
            &config,
            "--json",
        ]);
        result.exited(0);
        result.json()
    };
    let listed = |state: &str, reason: serde_json::Value| {
        let root = root.display().to_string();
        let result = run(&[
            "plan",
            "outputs",
            &hosted.project,
            "--template-root",
            &root,
            "--kind",
            KIND,
            "--bar",
            BAR,
            "--json",
        ]);
        result.exited(0);
        let report = result.json();
        assert_eq!(
            report["outputs"][0]["attestations"][0]["state"], state,
            "{report}"
        );
        assert_eq!(
            report["outputs"][0]["attestations"][0]["reason"], reason,
            "{report}"
        );
    };
    // With no held or requested kind there is nothing to check. A comment-store
    // failure must remain unobserved until a caller actually requests a kind.
    hosted.linear.fail_next(
        linear_loopback::Operation::DocumentComments,
        linear_loopback::Fault::Refuse,
    );
    let root_flag = root.display().to_string();
    let bare = run(&[
        "plan",
        "outputs",
        &hosted.project,
        "--template-root",
        &root_flag,
        "--json",
    ]);
    bare.exited(0);
    assert_eq!(bare.json()["outputs"][0]["attestations"], json!([]));
    let requested = run(&[
        "plan",
        "outputs",
        &hosted.project,
        "--template-root",
        &root_flag,
        "--kind",
        KIND,
        "--bar",
        BAR,
        "--json",
    ]);
    requested.exited(2);
    assert!(
        requested.stderr.contains("DocumentComments"),
        "{}",
        requested.stderr
    );
    assert_eq!(review(BAR)["records"].as_array().unwrap().len(), 3);
    assert_eq!(review(BAR)["already_valid"], 3);
    listed("valid", serde_json::Value::Null);
    let (id, content) = hosted
        .linear
        .documents()
        .into_iter()
        .find(|(id, _)| hosted.outputs[0] == format!("tracker:{id}"))
        .unwrap();
    hosted
        .linear
        .set_document_content(&id, &format!("An authored change.\n\n{content}"));
    listed("void", json!("content-moved"));
    let issue = hosted.linear.issues()[0].0.clone();
    hosted
        .linear
        .edit_description(&issue, |held| format!("A plan change.\n\n{held}"));
    listed("void", json!("plan-changed"));
    // Both the plain project bar and the plan-bound output bar are stale; each is
    // offered again, then the batch accepts the new plain and bound bars together.
    let changed = review("sha256:another-bar");
    assert_eq!(changed["records"].as_array().unwrap().len(), 3, "{changed}");
    assert_eq!(review("sha256:another-bar")["already_valid"], 3);
    listed("void", json!("bar-moved"));
}
