//! `onepipeline plan outputs`: a plan's outputs beyond its tasks — each document the store files
//! under the plan's project that was rendered from a name the host registers with `plan_output:
//! true` — read with every attestation each records and whether it holds.
//!
//! Each journey drives the compiled binary over a real `local-md` store, the documents rendered
//! into it by the released `onetaskgraph` from what this build's `template resolve --json`
//! states, exactly as a host renders them.

// llmlint: ignore-file[e2e_not_mocked] `World` substitutes `oneagentgraph` at its subprocess
// boundary and nothing inside the crate under test, which is driven as a real compiled binary
// over the real `onetaskgraph` and real folders of Markdown. `harness.rs` carries the full
// rationale.

use std::path::{Path, PathBuf};

use onetaskgraph_core::attestation::{AttestationKind, AttestationLabel};
use onetaskgraph_plugin_api::MetadataRecord;
use serde_json::{json, Value};

use crate::harness::{agent, global, plan_of, World, REFUSED};
use crate::templates::{otg, text, write};

/// A host registration naming two plan outputs and one document that is not one.
pub(crate) const REGISTRATION: &str = "onepipeline_templates: 1\n\
templates:\n  \
design-doc:\n    \
role: document\n    \
description: The plan's design, approved before it is built.\n    \
plan_output: true\n  \
spike-report:\n    \
role: document\n    \
description: What a spike found.\n    \
plan_output: true\n  \
notes:\n    \
role: document\n    \
description: Working notes nobody approves.\n";

/// A host root registering [`REGISTRATION`], each name supplied by a file of its own.
pub(crate) fn outputs_root(world: &World) -> PathBuf {
    let root = world.root.join("output-host");
    write(&root.join("templates.yaml"), REGISTRATION);
    for name in ["design-doc", "spike-report", "notes"] {
        write(
            &root.join(format!("{name}.md.j2")),
            &format!("# {name}\n\nRendered from {name}.\n"),
        );
    }
    root
}

/// The JSON `run` printed.
pub(crate) fn json_of(run: &crate::harness::Run) -> Value {
    serde_json::from_str(&run.stdout).unwrap_or_else(|error| {
        panic!(
            "`{}` printed no JSON ({error}):\n{}\nstderr:\n{}",
            run.args, run.stdout, run.stderr
        )
    })
}

/// What this build's `template resolve <name> --json` states from `root`.
pub(crate) fn resolved(world: &World, root: &Path, name: &str) -> Value {
    json_of(&world.run_from(
        &world.project,
        &[
            "template",
            "resolve",
            name,
            "--json",
            "--template-root",
            &text(root),
        ],
    ))
}

/// A document of `project`, rendered by the released `onetaskgraph` from `name` as `root`
/// resolves it: the created item as the store answered it.
pub(crate) fn rendered(
    world: &World,
    root: &Path,
    project: &str,
    name: &str,
    title: &str,
) -> Value {
    let loader = resolved(world, root, name).to_string();
    let native = project.split_once(':').expect("a qualified id").1;
    let made = otg(
        world,
        &[
            "document",
            "create",
            crate::harness::STORE_SOURCE,
            "--project",
            native,
            "--title",
            title,
            "--template-loader",
            "-",
            "--no-interactive",
            "--json",
        ],
        Some(&loader),
    );
    json_of(&made)["items"][0].clone()
}

/// A document of `project` written as it is, carrying no template provenance.
fn loose(world: &World, project: &str, title: &str) -> Value {
    let body = world.root.join(format!("{title}.md"));
    write(&body, "# Loose\n\nWritten by hand.\n");
    let native = project.split_once(':').expect("a qualified id").1;
    let made = otg(
        world,
        &[
            "document",
            "create",
            crate::harness::STORE_SOURCE,
            "--project",
            native,
            "--title",
            title,
            "--body-file",
            &text(&body),
            "--no-interactive",
            "--json",
        ],
        None,
    );
    json_of(&made)["items"][0].clone()
}

/// Record a `kind` attestation on document `id` under `bar`, through the store, as a host does:
/// the instant the store recorded it at.
fn attest(world: &World, id: &str, kind: &str, bar: &str) -> String {
    let request = onetaskgraph_core::AttestRequest {
        id: global(id),
        kind: AttestationKind::new(kind).expect("a kind"),
        by: AttestationLabel::new("--by", "a-reviewer").expect("a label"),
        bar: AttestationLabel::new("--bar", bar).expect("a label"),
        excludes: Vec::new(),
        note: None,
        if_version: None,
    };
    let attested = world
        .store_call(|engine| async move { engine.attest(MetadataRecord::Document, &request).await })
        .unwrap_or_else(|why| panic!("the store refused the attestation: {why}"));
    attested.record.to_value()["at"]
        .as_str()
        .expect("an instant")
        .to_owned()
}

/// `plan outputs <project>` from the world's project directory, with `extra` arguments.
pub(crate) fn outputs(world: &World, project: &str, extra: &[&str]) -> crate::harness::Run {
    let mut args = vec!["plan", "outputs", project];
    args.extend(extra);
    world.run_from(&world.project, &args)
}

/// Over a host root registering one plan-output name beside a document name that is not one,
/// and a plan holding a document rendered from each, a document carrying no provenance and a
/// task: the listing is the first document alone — its title, its name, the registration's
/// description, the digest `template resolve` states, where the store keeps it and the
/// attestation recorded on it with its state — in JSON and in the human form, and moves to
/// `void` when the document does. A host naming no template root lists none.
#[test]
fn the_outputs_are_the_documents_rendered_from_a_registered_plan_output_name() {
    let world = World::new("plan-outputs-listed");
    let root = outputs_root(&world);
    let project = world.plan(
        "outputslisted",
        &plan_of("outputslisted", vec![agent("build", &[])]),
    );
    let design = rendered(&world, &root, &project, "design-doc", "The design");
    rendered(&world, &root, &project, "notes", "Some notes");
    loose(&world, &project, "Hand written");
    let id = design["id"].as_str().expect("an id").to_owned();
    let at = attest(&world, &id, "approval", "sha256:the-bar");
    let path = design["item"]["location"]["path"].clone();
    assert!(
        path.is_string(),
        "a local-md document is kept in a file: {design}"
    );
    let root_flag = text(&root);

    let listed = outputs(&world, &project, &["--template-root", &root_flag, "--json"]);
    listed.exited(0);
    assert_eq!(
        json_of(&listed),
        json!({
            "project": project,
            "outputs": [{
                "id": id,
                "title": "The design",
                "template": "design-doc",
                "description": "The plan's design, approved before it is built.",
                "template_digest": resolved(&world, &root, "design-doc")["digest"],
                "url": design["item"]["url"],
                "path": path,
                "attestations": [{"kind": "approval", "by": "a-reviewer", "at": at,
                                  "state": "valid", "reason": null}],
            }],
        })
    );
    // Read a page of one document at a time, the listing is the same: every page is read.
    let args = [
        "plan",
        "outputs",
        &project,
        "--template-root",
        &root_flag,
        "--json",
    ];
    let mut paged = world.cmd(&args);
    paged
        .current_dir(&world.project)
        .env("ONETASKGRAPH_PAGE_SIZE", "1");
    let paged = world.run_on(paged, "plan outputs, paged");
    paged.exited(0);
    assert_eq!(json_of(&paged), json_of(&listed));
    assert_eq!(
        outputs(&world, &project, &["--template-root", &root_flag])
            .exited(0)
            .stdout
            .lines()
            .collect::<Vec<_>>(),
        [
            format!("{id}  [design-doc]  The design"),
            "  approval: valid".to_owned()
        ]
    );

    // A person edits the document's file, and the attestation no longer holds.
    let file = PathBuf::from(path.as_str().expect("a path"));
    let held = std::fs::read_to_string(&file).expect("the document's file");
    std::fs::write(&file, format!("{held}\nAn edit nobody reviewed.\n")).expect("edited");
    let listed = json_of(&outputs(
        &world,
        &project,
        &["--template-root", &root_flag, "--json"],
    ));
    assert_eq!(
        listed["outputs"][0]["attestations"][0],
        json!({"kind": "approval", "by": "a-reviewer", "at": at, "state": "void",
               "reason": "content-moved"})
    );
    outputs(&world, &project, &["--template-root", &root_flag])
        .exited(0)
        .out_has("  approval: void (content-moved)");

    // No template root registers no output, and the listing is read and empty.
    let none = outputs(&world, &project, &["--json"]);
    none.exited(0);
    assert_eq!(json_of(&none), json!({"project": project, "outputs": []}));
    assert!(
        outputs(&world, &project, &[])
            .exited(0)
            .stdout
            .trim()
            .is_empty(),
        "an empty listing printed lines"
    );
}

/// A project the store does not hold, a project id naming no source, a registration this build
/// refuses, a kind no attestation can carry, an output whose registered name no layer supplies a
/// template for, and a `--kind` without its `--bar` each exit 2 naming why, printing nothing on
/// stdout.
#[test]
fn an_unreadable_project_or_a_refused_registration_exits_as_not_listed() {
    let world = World::new("plan-outputs-refused");
    let root = outputs_root(&world);
    let project = world.plan(
        "outputsrefused",
        &plan_of("outputsrefused", vec![agent("build", &[])]),
    );
    let missing = format!("{project}-nowhere");
    let gone = outputs(&world, &missing, &["--template-root", &text(&root)]);
    gone.exited(REFUSED).err_has(&missing);
    assert!(gone.stdout.is_empty(), "{}", gone.stdout);

    let bad = world.root.join("bad-host");
    write(
        &bad.join("templates.yaml"),
        "onepipeline_templates: 1\ntemplates:\n  ship:\n    role: task\n    description: d\n    \
         plan_output: true\n",
    );
    let refused = outputs(&world, &project, &["--template-root", &text(&bad)]);
    refused
        .exited(REFUSED)
        .err_has("template `ship`")
        .err_has("plan_output is only for role document");
    assert!(refused.stdout.is_empty(), "{}", refused.stdout);

    let unqualified = outputs(&world, "outputsrefused", &["--template-root", &text(&root)]);
    unqualified.exited(REFUSED).err_has("outputsrefused");
    assert!(unqualified.stdout.is_empty(), "{}", unqualified.stdout);

    let unkindable = outputs(
        &world,
        &project,
        &[
            "--template-root",
            &text(&root),
            "--kind",
            "Not A Kind",
            "--bar",
            "sha256:the-bar",
        ],
    );
    unkindable.exited(REFUSED).err_has("plan outputs:");
    assert!(unkindable.stdout.is_empty(), "{}", unkindable.stdout);

    // A document rendered from `design-doc`, whose template the root then stops supplying: its
    // digest cannot be stated, and nothing is listed.
    rendered(&world, &root, &project, "design-doc", "The design");
    std::fs::remove_file(root.join("design-doc.md.j2")).expect("the template is removed");
    let unresolved = outputs(&world, &project, &["--template-root", &text(&root)]);
    unresolved.exited(REFUSED).err_has("design-doc");
    assert!(unresolved.stdout.is_empty(), "{}", unresolved.stdout);

    let lone = outputs(
        &world,
        &project,
        &["--template-root", &text(&root), "--kind", "plan-review"],
    );
    assert_ne!(lone.code, 0, "--kind was taken without --bar");
    lone.err_has("--bar");
}

/// A command run from `launch`, whose `onetaskgraph.yaml` is the only store configuration it
/// reads: the loopback Linear's.
fn hosted(world: &World, launch: &Path, program: &Path, args: &[&str]) -> crate::harness::Run {
    let mut command = world.cmd_on(program, args);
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
            crate::harness::STORE_SOURCE.to_uppercase()
        ))
        .env_remove(crate::harness::store_root_env());
    world.run_on(command, &args.join(" "))
}

/// An approval comment on the hosted document `id` approving content of digest `digest` under
/// `bar`, as the store writes one: the record a check reads, and the body Linear keeps.
fn approval(
    id: &str,
    digest: &str,
    bar: &str,
) -> onetaskgraph_core::attestation::approval_comment::ApprovalComment {
    serde_json::from_value(json!({
        "schema": 1, "kind": "design-approval", "label": "design-approval",
        "content_digest": digest, "bar": bar, "board_copy": id, "actor": "user:a-reviewer",
        "on_behalf_of": null, "at": "2026-12-01T09:30:00Z",
    }))
    .expect("an approval record")
}

/// On a Linear-hosted plan — the store keeps a document's approval as a comment on it, never in
/// its metadata — an output whose approval only a comment holds lists that approval under
/// `--kind`, with the state the store's own document check answers: `valid` for the content it
/// approved, `void (content-moved)` for content that moved since, and `void (bar-moved)` under
/// another bar. The same block in a comment another user wrote is text. Without `--kind`, a kind
/// held only as a comment is not listed: nothing names it.
#[test]
fn an_approval_a_hosted_output_holds_only_as_a_comment_is_checked_as_the_store_checks_it() {
    use crate::linear_loopback::{described, Linear, VIEWER};
    use crate::linear_writeback::{configuration, KEY_ENV, SOURCE, STATES, STATUSES};
    let name = "outputshosted";
    let world = World::new("plan-outputs-hosted").with_env(KEY_ENV, "a-loopback-key");
    let root = outputs_root(&world);
    let linear = Linear::serve(
        STATES,
        STATUSES,
        name,
        &described(
            "",
            &json!({
                "onepipeline.schema_version": onepipeline::plan::PLAN_SCHEMA_VERSION,
                "onepipeline.concurrency": 1,
                "onepipeline.goal": {"text": format!("Deliver {name}")},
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
    let output = |template: &str, title: &str| {
        let native = linear.add_document(
            title,
            &described(
                &format!("# {template}\n\nRendered from {template}.\n"),
                &json!({"onetaskgraph.template": {"template": format!("onepipeline:{template}")}}),
            ),
        );
        format!("{SOURCE}:{native}")
    };
    let design = output("design-doc", "The design");
    let spike = output("spike-report", "The spike");
    let launch = world.root.join("hosted-launch");
    std::fs::create_dir_all(&launch).expect("a launch directory");
    std::fs::write(launch.join("onetaskgraph.yaml"), configuration(&linear))
        .expect("the launch directory's store configuration");
    let otg = crate::harness::onetaskgraph_binary();

    // The digest the store gives the design as it stands, which its approval names.
    let shown = hosted(
        &world,
        &launch,
        &otg,
        &["document", "show", &design, "--json"],
    );
    shown.exited(0);
    let shown = json_of(&shown);
    let document: onetaskgraph_plugin_api::Document =
        serde_json::from_value(shown["items"][0]["item"].clone())
            .unwrap_or_else(|error| panic!("no document in {shown}: {error}"));
    let digest = onetaskgraph_core::attestation::content_digest(
        &onetaskgraph_core::attestation::Authored {
            title: &document.title,
            content: document.content.as_deref(),
            repositories: &document.repositories,
            metadata: &document.metadata,
            depends_on: Vec::new(),
        },
        &[],
    );
    let approved = approval(&design, digest.as_str(), "sha256:the-bar");
    let native = |id: &str| id.split_once(':').expect("qualified").1.to_owned();
    linear.comment_document(&native(&design), &approved.body("linear"), VIEWER);
    // The spike's approval names content it no longer holds, and another user's copy of the
    // design's block is text.
    let stale = approval(
        &spike,
        &format!("sha256:{}", "0".repeat(64)),
        "sha256:the-bar",
    );
    linear.comment_document(&native(&spike), &stale.body("linear"), VIEWER);
    linear.comment_document(
        &native(&design),
        &approved.body("linear"),
        "user-someone-else",
    );

    let project = format!("{SOURCE}:{}", crate::linear_loopback::PROJECT);
    let root_flag = text(&root);
    let pnp = crate::harness::binary();
    let listed = |bar: &str| {
        let run = hosted(
            &world,
            &launch,
            &pnp,
            &[
                "plan",
                "outputs",
                &project,
                "--template-root",
                &root_flag,
                "--kind",
                "design-approval",
                "--kind",
                "plan-review",
                "--bar",
                bar,
                "--json",
            ],
        );
        run.exited(0);
        json_of(&run)["outputs"]
            .as_array()
            .expect("the outputs")
            .iter()
            .map(|output| (output["id"].clone(), output["attestations"].clone()))
            .collect::<Vec<_>>()
    };
    let at = approved.attestation().to_value()["at"].clone();
    let held = |state: &str, reason: Value| {
        json!([{"kind": "design-approval", "by": "user:a-reviewer", "at": at, "state": state,
                "reason": reason}])
    };
    assert_eq!(
        listed("sha256:the-bar"),
        [
            (json!(design), held("valid", Value::Null)),
            (json!(spike), held("void", json!("content-moved"))),
        ]
    );
    assert_eq!(
        listed("sha256:another-bar"),
        [
            (json!(design), held("void", json!("bar-moved"))),
            (json!(spike), held("void", json!("bar-moved"))),
        ]
    );
    let unnamed = hosted(
        &world,
        &launch,
        &pnp,
        &[
            "plan",
            "outputs",
            &project,
            "--template-root",
            &root_flag,
            "--json",
        ],
    );
    unnamed.exited(0);
    assert_eq!(
        json_of(&unnamed)["outputs"]
            .as_array()
            .expect("the outputs")
            .iter()
            .map(|output| output["attestations"].clone())
            .collect::<Vec<_>>(),
        [json!([]), json!([])]
    );
}
