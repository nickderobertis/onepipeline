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

    let unqualified = outputs(
        &world,
        "outputsrefused",
        &["--template-root", &text(&root)],
    );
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
