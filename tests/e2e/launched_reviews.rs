//! A run launched over reviews an earlier `onetaskgraph` recorded, before a review bound the
//! bytes of the images its document shows.
//!
//! Such a review — `digest_version` 2 or 3 — cannot say which image it approved, so the linked
//! store answers it `void`, `images-unbound`, and `plan outputs` reports that. A run already
//! launched over one is not refused anything for it: it keeps driving, takes live edits, and is
//! adopted and finished by this build.

// llmlint: ignore-file[e2e_not_mocked] `World` substitutes `oneagentgraph` at its subprocess
// boundary and nothing inside the crate under test, which is driven as a real compiled binary
// over the real `onetaskgraph` and real folders of Markdown. The plan-edit hook is the host's
// own command, and this suite supplies a real one. `harness.rs` carries the full rationale.

use std::path::PathBuf;

use onetaskgraph_core::attestation::{
    digest_at, record_of, AttestationKind, Authored, AuthoredEdge, FarEnd, CANONICAL_DIGEST,
    VISIBLE_GRAPH_DIGEST,
};
use onetaskgraph_plugin_api::{DependencyKind, ItemKind, Location};
use serde_json::{json, Value};

use crate::harness::{end_driver, global, plan_of, World, STORE_SOURCE};
use crate::plan_outputs::{json_of, outputs, outputs_root, rendered, resolved};
use crate::plan_review::{config_with_root, review, reviewed_outputs, task_id, titled, BAR, KIND};
use crate::templates::{otg, text, write};

/// Rewrite the review the item kept at `location` holds as an earlier release recorded it for the
/// same content: `version`, and the digest that version's own algorithm answers.
fn record_at(location: Option<&Location>, version: u32, authored: &Authored<'_>) {
    let Some(Location::Path(file)) = location else {
        panic!("a local-md item is kept in a file, not {location:?}");
    };
    let kind = AttestationKind::new(KIND).expect("a kind");
    let record = record_of(authored.metadata, &kind).expect("the review attested it");
    let digest = digest_at(version, authored, &record.excludes).expect("a released version");
    let held = std::fs::read_to_string(file).expect("the item's file");
    let spelled = |version: u32| format!("\"digest_version\":{version},");
    assert_eq!(
        held.matches(&spelled(record.digest_version)).count(),
        1,
        "{file} holds not one record to rewrite:\n{held}"
    );
    let earlier = held
        .replace(record.content_digest.as_str(), digest.as_str())
        .replace(&spelled(record.digest_version), &spelled(version));
    // llmlint: ignore[tests_mirror_real_usage] the state under test is a record an *earlier* store release wrote, which no interface of the linked one can produce; everything after it is the user's own verbs.
    std::fs::write(file, earlier).expect("the earlier record is written");
}

/// A design document of `project` whose body shows the image `wireframe.png` stored beside it.
fn illustrated(world: &World, root: &std::path::Path, project: &str) -> String {
    write(
        &root.join("design-doc.md.j2"),
        "# Design\n\n![The page as it will look](./wireframe.png)\n",
    );
    let image = world.root.join("wireframe.png");
    // The PNG signature alone: what a review binds is an image's bytes, never its picture.
    std::fs::write(&image, b"\x89PNG\r\n\x1a\n").expect("the image is written");
    let native = project.split_once(':').expect("a qualified id").1;
    let made = otg(
        world,
        &[
            "document",
            "create",
            STORE_SOURCE,
            "--project",
            native,
            "--title",
            "The design",
            "--asset",
            &text(&image),
            "--template-loader",
            "-",
            "--no-interactive",
            "--json",
        ],
        Some(&resolved(world, root, "design-doc").to_string()),
    );
    json_of(&made)["items"][0]["id"]
        .as_str()
        .expect("an id")
        .to_owned()
}

/// Every review of the plan — its two tasks', its project's and its two outputs' — rewritten as
/// an earlier release recorded it at `version`.
fn recorded_at(world: &World, project: &str, outputs: &[String], version: u32) {
    let (held, later) = (
        global(&task_id(world, project, "held")),
        global(&task_id(world, project, "later")),
    );
    // `later`'s one edge, as each version spells the far end of a task copied from nowhere.
    let edge = AuthoredEdge {
        kind: DependencyKind::Blocks,
        far: ItemKind::Task,
        end: match version {
            CANONICAL_DIGEST => FarEnd::Lineage(held.clone()),
            _ => FarEnd::Id(held.to_string()),
        },
    };
    for (id, depends_on) in [(held, Vec::new()), (later, vec![edge])] {
        let read = world
            .store_call(|engine| async move { engine.task(&id).await })
            .expect("the store reads the task");
        let task = &read.items[0].item;
        record_at(
            task.location.as_ref(),
            version,
            &Authored {
                title: &task.title,
                content: task.content.as_deref(),
                repositories: &task.repositories,
                metadata: &task.metadata,
                depends_on,
            },
        );
    }
    let id = global(project);
    let read = world
        .store_call(|engine| async move { engine.project(&id).await })
        .expect("the store reads the project");
    let held = &read.items[0].item;
    record_at(
        held.location.as_ref(),
        version,
        &Authored {
            title: &held.title,
            content: held.content.as_deref(),
            repositories: &held.repositories,
            metadata: &held.metadata,
            depends_on: Vec::new(),
        },
    );
    for output in outputs {
        let id = global(output);
        let read = world
            .store_call(|engine| async move { engine.document(&id).await })
            .expect("the store reads the document");
        let document = &read.items[0].item;
        record_at(
            document.location.as_ref(),
            version,
            &Authored {
                title: &document.title,
                content: document.content.as_deref(),
                repositories: &document.repositories,
                metadata: &document.metadata,
                depends_on: Vec::new(),
            },
        );
    }
}

/// Rule on `later` through `reply`, a live edit the plan-edit hook judges, and wait for the
/// driver to commit it as the run's `nth`.
fn amended(world: &World, run: &str, ruling: &str, nth: usize) {
    world
        .run_with_stdin(
            &["reply", run],
            &json!({"version": 2, "commands": [{"op": "amend", "id": "later", "text": ruling}]})
                .to_string(),
        )
        .exited(0)
        .out_has("\"applied\"");
    world.until("the live edit to commit", |world| {
        world.events_of(run, "edit-committed").len() == nth
    });
}

/// Drive a run launched over reviews recorded at `version` through a live edit, its driver's
/// death, an adoption, a second live edit and its end, the listing answering the illustrated
/// design's review `images-unbound` throughout, as
/// JSON and as text.
fn a_run_over_reviews_at(version: u32) {
    let run = &format!("launchedv{version}");
    let world = World::new(run);
    let root: PathBuf = outputs_root(&world);
    let project = world.plan(
        run,
        &plan_of(run, vec![titled("held", &[]), titled("later", &["held"])]),
    );
    let design = illustrated(&world, &root, &project);
    let spike = rendered(&world, &root, &project, "spike-report", "The spike")["id"]
        .as_str()
        .expect("an id")
        .to_owned();
    let launch = config_with_root(&world, &root);
    review(&world, &project, &["--launch-config", &launch]).exited(0);
    recorded_at(&world, &project, &[design.clone(), spike.clone()], version);

    // The spike shows no image, so its review, rewritten the same way, still holds: what voids
    // the design's is its image alone.
    let mut expected = vec![
        (design, json!("void"), json!("images-unbound")),
        (spike, json!("valid"), Value::Null),
    ];
    expected.sort_by(|a, b| a.0.cmp(&b.0));
    let reported = |when: &str| {
        for asked in [&[][..], &["--kind", KIND, "--bar", BAR][..]] {
            assert_eq!(
                reviewed_outputs(&world, &project, &root, asked),
                expected,
                "{when}, asked {asked:?}"
            );
        }
        // The listing a person reads words each state and reason exactly as the JSON does.
        let read = outputs(&world, &project, &["--template-root", &text(&root)]);
        read.exited(0);
        let worded: Vec<&str> = read
            .stdout
            .lines()
            .filter(|line| line.starts_with("  "))
            .collect();
        let spelled: Vec<String> = expected
            .iter()
            .map(
                |(_, state, reason)| match (state.as_str(), reason.as_str()) {
                    (Some(state), Some(reason)) => format!("  {KIND}: {state} ({reason})"),
                    (Some(state), None) => format!("  {KIND}: {state}"),
                    (None, _) => panic!("no state in {expected:?}"),
                },
            )
            .collect();
        assert_eq!(worded, spelled, "{when}, read as text");
    };
    reported("before the launch");
    let checked = otg(
        &world,
        &[
            "project",
            "attestation",
            "check",
            &project,
            "--kind",
            KIND,
            "--bar",
            BAR,
            "--tasks",
            "--json",
        ],
        None,
    );
    let checked = json_of(&checked);
    let states: Vec<&Value> = checked["tasks"]
        .as_array()
        .unwrap_or_else(|| panic!("the check names no tasks: {checked}"))
        .iter()
        .map(|task| &task["state"])
        .collect();
    assert_eq!(states, ["valid", "valid"], "{checked}");

    world.script("held.wait", "hold");
    world
        .run(&["start", &project, "--launch-config", &launch, "--detach"])
        .exited(0);
    let dispatches = |world: &World, node: &str| {
        world
            .events_of(run, "node-dispatched")
            .iter()
            .filter(|event| event["labels"]["node"] == node)
            .count()
    };
    world.until("the launched run to dispatch", |world| {
        dispatches(world, "held") == 1
    });
    amended(&world, run, "Keep the header as it is.", 1);
    reported("after a live edit");

    end_driver(&world, run);
    world.run(&["adopt", run, "--detach"]).exited(0);
    world.until("the adopted run to dispatch again", |world| {
        dispatches(world, "held") == 2
    });
    assert_eq!(world.events_of(run, "driver-adopted").len(), 1);
    amended(&world, run, "Move the header after all.", 2);
    reported("after the adoption and a second live edit");

    world.release("held.go");
    world.until("the adopted run to settle", |world| {
        world.run_file(run, "result.json").is_file()
    });
    world
        .run(&["status", run])
        .exited(0)
        .out_has(&format!("{run}  SETTLED  2/2 done"));
    reported("after the run settled");
}

#[test]
fn a_run_launched_over_version_2_reviews_drives_adopts_and_takes_live_edits() {
    a_run_over_reviews_at(CANONICAL_DIGEST);
}

#[test]
fn a_run_launched_over_version_3_reviews_drives_adopts_and_takes_live_edits() {
    a_run_over_reviews_at(VISIBLE_GRAPH_DIGEST);
}
