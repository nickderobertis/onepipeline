//! Where a plan comes from: one project of a real `onetaskgraph` store.
//!
//! Every journey in this suite launches from a store, so what is held here is
//! the seam itself — the mapping from a project to the graph a run executes, and
//! the store that mapping is read through. Both are driven for real: the store
//! is a folder of Markdown on this host with no remote system in it, read by the
//! `onetaskgraph` library the binary under test links, configured the way an
//! operator configures it.
//!
//! What an offline store cannot be made to do — refuse, rate-limit, be
//! unreachable, or answer slowly — is arranged at the store's own plugin
//! boundary, by `scripted-source`: a real source serving the same folder through
//! the real `local-md` plugin, answering the one call a journey scripts with the
//! source error a hosted destination answers with.

// llmlint: ignore-file[e2e_not_mocked] `World` substitutes `oneagentgraph` at its subprocess
// boundary and nothing inside the crate under test, which is driven as a real compiled binary.
// `onetaskgraph` is not substituted: every plan below is read out of the real store library
// the binary links, against a real folder of Markdown, and `scripted-source` is a real source
// of that store serving the same folder. `harness.rs` carries the same suppression and the
// full rationale.

use crate::harness::{
    agent, double, lifecycle, plan_of, project_id, renamed, World, REFUSED, RENDEZVOUS_SECONDS_ENV,
};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant};

/// A run launches from a local Markdown project, with no remote system in it at
/// all, and executes the graph that project holds.
///
/// The flow the store exists for: author the plan where you already keep your
/// work, read it back, and run it. `local-md` is not a lesser source here —
/// nothing special-cases a remote one — so a project id of that source launches
/// directly, with no copy into a backend first.
#[test]
fn a_run_launches_from_a_local_markdown_project_and_executes_the_graph_it_holds() {
    let world = World::new("store-localmd");
    let project = world.plan(
        "localmd",
        &json!({
            "schema_version": 3,
            "name": "localmd",
            "concurrency": 4,
            "goal": {"text": "Deliver it from a folder of Markdown"},
            "tasks": [
                {"id": "design", "persona": "engineer", "title": "feat: design it",
                 "task": "## What\nDesign it.\n\n## Acceptance criteria\n- It is done."},
                {"id": "build", "persona": "engineer", "title": "feat: build it",
                 "task": "## What\nBuild it.\n\n## Acceptance criteria\n- It is done.", "deps": ["design"]},
            ],
        }),
    );
    assert_eq!(
        project, "plans:localmd-board",
        "the project id a person types"
    );

    world.run(&["start", &project, "--detach"]).exited(0);
    world.until("the run to settle", |world| {
        world.run_file("localmd", "result.json").is_file()
    });

    // The graph that executed is the project's: both nodes ran, and the one that
    // depends on the other ran after it.
    let result = world.run_json("localmd", "result.json");
    let status = |id: &str| {
        result["nodes"]
            .as_array()
            .expect("nodes")
            .iter()
            .find(|node| node["id"] == id)
            .unwrap_or_else(|| panic!("{id} is missing from {result}"))["status"]
            .clone()
    };
    assert_eq!(status("design"), "done", "{result}");
    assert_eq!(status("build"), "done", "{result}");

    let dispatched: Vec<String> = world
        .events_of("localmd", "node-dispatched")
        .into_iter()
        .filter_map(|event| event["labels"]["node"].as_str().map(ToOwned::to_owned))
        .collect();
    assert_eq!(
        dispatched,
        ["design", "build"],
        "the dependency edge the project drew did not order the dispatches"
    );

    // And the goal the project stated is the run's, read back through the view a
    // planner reads it in.
    world
        .run(&["goals", "localmd"])
        .exited(0)
        .out_has("Deliver it from a folder of Markdown");
}

/// A launch on a host with **no** `onetaskgraph` executable reads its plan, runs it, and
/// projects every settlement onto its board: the store is linked, so nothing is looked up.
///
/// Nothing on the `PATH` answers to `onetaskgraph` — every directory holding one is taken
/// off it — and `ONETASKGRAPH_BIN` names a program that records that it was run and then
/// fails, which is the one way a launch that still spawned a store executable could not go
/// unnoticed: an engine that ran it would fail or leave the record behind, and one that
/// looked it up on the `PATH` would find nothing there to run.
#[cfg(unix)]
#[test]
fn a_launch_with_no_onetaskgraph_executable_reads_runs_and_projects_through_the_linked_store() {
    let world = World::new("store-no-executable");
    let ran = world.root.join("onetaskgraph-was-run");
    let refusing = world.root.join("bin-that-fails").join("onetaskgraph");
    std::fs::create_dir_all(refusing.parent().expect("a directory")).expect("a bin directory");
    onepipeline_testfakes::executable(
        &refusing,
        format!("#!/bin/sh\n: > '{}'\nexit 1\n", ran.display()),
    );
    let name = "no-executable";
    let project = world.plan(
        name,
        &plan_of(
            name,
            vec![agent("design", &[]), agent("build", &["design"])],
        ),
    );

    let mut start = world.cmd(&["start", &project, "--detach"]);
    let path: Vec<std::path::PathBuf> = std::env::split_paths(
        start
            .get_envs()
            .find(|(key, _)| *key == "PATH")
            .and_then(|(_, value)| value)
            .expect("the world states a PATH"),
    )
    .filter(|dir| !dir.join("onetaskgraph").exists() && !dir.join("onetaskgraph.exe").exists())
    .collect();
    start
        .env("PATH", std::env::join_paths(path).expect("a PATH"))
        .env("ONETASKGRAPH_BIN", &refusing);
    world.run_on(start, "start --detach").exited(0);
    world.until("the run to settle", |world| {
        world.run_file(name, "result.json").is_file()
    });

    let result = world.run_json(name, "result.json");
    assert_eq!(result["state"], "complete", "{result}");
    world.until_store("both settlements to reach the board", |world| {
        let tasks = world.store_tasks(&project);
        tasks.len() == 2
            && tasks.iter().all(|task| {
                task["item"]["status"]["category"] == "done"
                    && task["item"]["metadata"]["onepipeline.settlement"].is_object()
            })
    });
    let records =
        std::fs::read_to_string(world.run_file(name, onepipeline::cli::WRITEBACK_PROJECTIONS_FILE))
            .expect("the projection record");
    assert!(
        records
            .lines()
            .all(|line| line.contains("\"outcome\":\"projected\"")),
        "a projection did not land:\n{records}"
    );
    assert!(
        !ran.exists(),
        "the launch ran the program ONETASKGRAPH_BIN names"
    );
}

/// A command whose store is configured by an `onetaskgraph.yaml` alone, run from `dir`: every
/// setting this world's commands carry for their plans source is taken away, so what the
/// command reads its store through is the document it discovers.
fn configured_by_document(
    world: &World,
    dir: &std::path::Path,
    args: &[&str],
) -> onepipeline_testfakes::profile::process::Command {
    let mut command = world.cmd(args);
    command
        .current_dir(dir)
        .env_remove("ONETASKGRAPH_DEFAULT_SOURCES")
        .env_remove(format!(
            "ONETASKGRAPH_SOURCES__{}__PLUGIN",
            crate::harness::STORE_SOURCE.to_uppercase()
        ))
        .env_remove(crate::harness::store_root_env());
    command
}

/// The store is configured where an operator configures it: the plan is read through the
/// `onetaskgraph.yaml` discovered from the directory a launch runs in, and every write-back
/// after it — the release a `stop` makes, and the claim an adopted driver projects — through
/// the one discovered from the directory the launch record names, whichever directory the
/// verb that makes it was run from. That configuration is read afresh for every attempt, so
/// one that stops loading refuses the projection it was read for, and one put right is what
/// the next attempt reads.
///
/// The directory `stop` and `adopt` run from holds no configuration at all, and no command
/// here carries a store setting in its environment, so a write-back that looked anywhere but
/// the launch record's directory would find no source to write to.
#[test]
fn the_store_is_discovered_from_the_launch_directory_by_the_read_and_by_every_write_back() {
    let world = World::new("store-discovered");
    world.script("work.wait", "hold");
    let name = "discovered";
    let project = world.plan(
        name,
        &plan_of(name, vec![agent("work", &[]), agent("later", &["work"])]),
    );
    let launch = world.root.join("launch-directory");
    std::fs::create_dir_all(&launch).expect("a launch directory");
    std::fs::write(
        launch.join("onetaskgraph.yaml"),
        format!(
            "sources:\n  {}:\n    plugin: local-md\n    config:\n      root: {:?}\n",
            crate::harness::STORE_SOURCE,
            world.store()
        ),
    )
    .expect("the launch directory's store configuration");
    let elsewhere = world.root.join("somewhere-else");
    std::fs::create_dir_all(&elsewhere).expect("a directory with no configuration");

    let start = configured_by_document(&world, &launch, &["start", &project, "--detach"]);
    world.run_on(start, "start --detach").exited(0);
    world.until_store(
        "the claim and the running node to reach the board",
        |world| {
            let words = projected_words(world, &project);
            words.get("work").is_some_and(|word| word == "in progress")
                && words.get("later").is_some_and(|word| word == "queued")
        },
    );

    let stop = configured_by_document(&world, &elsewhere, &["stop", name]);
    world
        .run_on(stop, "stop")
        .exited(0)
        .out_has("\"stopped\":true");
    assert_eq!(
        projected_words(&world, &project)
            .get("later")
            .map(String::as_str),
        Some("todo"),
        "the stop's release did not reach the store the launch directory configures"
    );

    let adopt = configured_by_document(&world, &elsewhere, &["adopt", name, "--detach"]);
    world.run_on(adopt, "adopt --detach").exited(0);
    world.until_store("the adopted driver's claim to reach the board", |world| {
        projected_words(world, &project)
            .get("later")
            .is_some_and(|word| word == "queued")
    });

    // The launch directory's configuration stops loading: the next projection is refused by
    // the store's own reading of it — a document it cannot parse, which no retry changes —
    // and reported once. Put right, the next change to the graph projects again.
    // Each way the store will not run on it: a document it cannot read, one it cannot parse,
    // and a setting it refuses — each its own kind, and none of them retried on a timer.
    let document = launch.join("onetaskgraph.yaml");
    let configured = std::fs::read_to_string(&document).expect("the configuration reads");
    let log = |world: &World| {
        std::fs::read_to_string(world.run_file(name, "driver.log")).unwrap_or_default()
    };
    for (kind, broken) in [
        ("config-read", None),
        ("config-syntax", Some("sources: [this is not a mapping\n")),
        ("config-setting", Some("page_size: never\n")),
    ] {
        match broken {
            Some(text) => std::fs::write(&document, text).expect("the configuration is broken"),
            // A directory where the document is: there, and not a document the store can read.
            None => {
                std::fs::remove_file(&document).expect("the configuration is taken away");
                std::fs::create_dir(&document).expect("a directory stands in its place");
            }
        }
        let reported = log(&world)
            .matches("onetaskgraph write-back failed")
            .count();
        noted(
            &world,
            name,
            "later",
            &format!("projected through a {kind} failure"),
        );
        world.until(&format!("the {kind} failure to be reported"), |world| {
            log(world).matches("onetaskgraph write-back failed").count() > reported
        });
        let said = log(&world)
            .lines()
            .rfind(|line| line.contains("onetaskgraph write-back failed"))
            .unwrap_or_default()
            .to_owned();
        assert!(
            said.contains("the store's configuration cannot be read")
                && said.contains(&format!("class: refused, kind: {kind}"))
                && said.contains("attempted again when the run's graph next changes"),
            "the line does not report the configuration the store refused: {said}"
        );
        if broken.is_none() {
            std::fs::remove_dir(&document).expect("the directory is taken away");
        }
        std::fs::write(&document, &configured).expect("the configuration is put right");
        let recovered = log(&world)
            .matches("onetaskgraph write-back recovered")
            .count();
        let repaired = format!("projected once the {kind} failure was put right");
        noted(&world, name, "later", &repaired);
        world.until("the projection to recover", |world| {
            log(world)
                .matches("onetaskgraph write-back recovered")
                .count()
                > recovered
        });
        world.until_store("the change after the repair to reach the board", |world| {
            world.store_tasks(&project).iter().any(|task| {
                task["item"]["metadata"]["onepipeline.id"] == "later"
                    && crate::harness::carries_latest(
                        &task["item"]["metadata"]["onepipeline.context"],
                        repaired.as_str(),
                    )
            })
        });
    }
    world.release("work.go");
    world.until("the run to settle", |world| {
        world.run_file(name, "result.json").is_file()
    });
    world.until_store("the settlement to reach the board", |world| {
        let words = projected_words(world, &project);
        words.get("work").is_some_and(|word| word == "done")
            && words.get("later").is_some_and(|word| word == "done")
    });
}

/// A source's credential is read from the variable its own configuration names — out of the
/// engine's own environment, or out of the `secrets.env` that environment names — and handed
/// to the source, exactly as the store's own CLI read it. A launch where nothing defines it
/// is refused as a store that cannot be read, before any run exists.
///
/// The plans source here is reached through `scripted-source` as a `subprocess` source whose
/// configuration names a credential; the variable is named in the `onetaskgraph.yaml` the
/// launch directory holds, beside the settings this world's environment carries, and what
/// the source was handed is read off its own record of the handshake — the name, and a
/// digest of the value it carried.
#[test]
fn a_sources_credential_is_read_from_the_engines_environment_or_its_secrets_file() {
    const TOKEN: &str = "ONEPIPELINE_PLAN_STORE_TOKEN";
    let world = World::new("store-credential").through_scripted_source();
    let launch = world.root.join("launch-directory");
    std::fs::create_dir_all(&launch).expect("a launch directory");
    std::fs::write(
        launch.join("onetaskgraph.yaml"),
        format!(
            "sources:\n  {}:\n    config:\n      secrets: [{TOKEN}]\n",
            crate::harness::STORE_SOURCE
        ),
    )
    .expect("the configuration naming the credential");
    // How many handshakes handed the source the credential holding `value`: read off the
    // source's own record of each handshake, which names each credential beside a digest of
    // the value it arrived with.
    let handed = |world: &World, value: &str| {
        use sha2::Digest;
        let carried = format!("{TOKEN}={:x}", sha2::Sha256::digest(value.as_bytes()));
        world
            .store_calls()
            .iter()
            .filter(|call| call[0] == "initialize")
            .filter(|call| {
                call.get(1)
                    .is_some_and(|handed| handed.split(',').any(|one| one == carried))
            })
            .count()
    };
    // Nothing defines it: the store cannot be built, and the launch says which variable.
    let project = world.plan("unset", &plan_of("unset", vec![agent("work", &[])]));
    let mut start = world.cmd(&["start", &project, "--detach"]);
    start.current_dir(&launch).env_remove(TOKEN);
    world
        .run_on(start, "start --detach")
        .exited(REFUSED)
        .err_has(TOKEN);
    assert!(
        !world.runs.join("unset").exists(),
        "a launch whose store could not be read left a run behind"
    );

    // Defined in the `secrets.env` the engine's environment names.
    let secrets = world.root.join("secrets.env");
    std::fs::write(&secrets, format!("{TOKEN}=from-the-file\n")).expect("a secrets file");
    let project = world.plan("filed", &plan_of("filed", vec![agent("work", &[])]));
    let mut start = world.cmd(&["start", &project, "--detach"]);
    start
        .current_dir(&launch)
        .env_remove(TOKEN)
        .env("ONETASKGRAPH_SECRETS_FILE", &secrets);
    world.run_on(start, "start --detach").exited(0);
    world.until("the run whose token is filed to settle", |world| {
        world.run_file("filed", "result.json").is_file()
    });
    world.until_store("its settlement to reach the board", |world| {
        world
            .store_tasks(&project)
            .iter()
            .all(|task| task["item"]["metadata"]["onepipeline.settlement"].is_object())
    });
    assert!(
        handed(&world, "from-the-file") > 0,
        "the source was never handed the credential the secrets file holds"
    );

    // Exported in the engine's own environment.
    let project = world.plan("exported", &plan_of("exported", vec![agent("work", &[])]));
    let mut start = world.cmd(&["start", &project, "--detach"]);
    start
        .current_dir(&launch)
        .env(TOKEN, "from-the-environment");
    world.run_on(start, "start --detach").exited(0);
    world.until("the run whose token is exported to settle", |world| {
        world.run_file("exported", "result.json").is_file()
    });
    world.until_store("its settlement to reach the board", |world| {
        world
            .store_tasks(&project)
            .iter()
            .all(|task| task["item"]["metadata"]["onepipeline.settlement"].is_object())
    });
    assert!(
        handed(&world, "from-the-environment") > 0,
        "the source was never handed the credential the engine's environment exports"
    );
}

/// A host's user layer refining a source no layer read here defines leaves that source
/// unconfigured, and every plan of the sources that are configured still loads.
///
/// The shape a host keeps an organization's routing in: its user layer carries only the
/// `routes` of a source whose `plugin` one checkout's tracked `onetaskgraph.yaml` declares.
/// Anywhere else nothing declares it, and the store reads that entry as a refinement with
/// nothing to refine — so `plan check` and `start` of a project in this world's own source
/// go ahead, and only a project id naming the refined source is refused, saying it is not
/// configured here.
#[test]
fn a_user_layer_refining_a_source_no_layer_defines_leaves_it_unconfigured_and_plans_load() {
    let world = World::new("store-refined-undefined");
    let layer = world
        .root
        .join("xdg")
        .join("onetaskgraph")
        .join("config.yaml");
    std::fs::create_dir_all(layer.parent().expect("a directory")).expect("the user layer's home");
    std::fs::write(
        &layer,
        format!(
            "sources:\n  partner:\n    routes:\n      - repositories: [\"github.com/example-org/*\"]\n        \
             to: {}\n",
            crate::harness::STORE_SOURCE
        ),
    )
    .expect("a user layer refining a source it does not declare");
    let name = "refined";
    let project = world.plan(
        name,
        &plan_of(
            name,
            vec![agent("design", &[]), agent("build", &["design"])],
        ),
    );

    world.run(&["plan", "check", &project]).exited(0);
    world
        .run(&["plan", "check", "partner:board"])
        .exited(REFUSED)
        .err_has("source \"partner\" is not configured here")
        .err_has("no configuration layer declares its plugin");

    world.run(&["start", &project, "--detach"]).exited(0);
    world.until("the run to settle", |world| {
        world.run_file(name, "result.json").is_file()
    });
    assert_eq!(
        world.run_json(name, "result.json")["state"],
        "complete",
        "the plan read beside the refined source did not run to completion"
    );
}

/// A host's user layer whose project-scoped Linear source says `new_projects: reuse` is read,
/// not refused, and the plans of every configured source still check.
///
/// The shape a host files follow-ups into one Linear project with: its user layer declares a
/// Linear source scoped to that project and says a write needing a new project reuses it.
/// Before onetaskgraph 0.18.5 the store's layer schema had no `new_projects`, so every read of
/// such a layer — each `plan check` and each launch — was refused as an unknown property.
/// The field is read, not merely tolerated: the same layer saying `reuse` with no `project`
/// still loads, and a plan check reaching that source is refused for naming no project to
/// reuse, in the Linear plugin's own words.
#[test]
fn a_user_layer_whose_linear_source_reuses_its_project_is_read_and_plans_check() {
    const KEY: &str = "ONEPIPELINE_TEST_REUSE_LINEAR_KEY";
    let world = World::new("store-linear-reuse").with_env(KEY, "a-key-no-request-sends");
    let layer = world
        .root
        .join("xdg")
        .join("onetaskgraph")
        .join("config.yaml");
    std::fs::create_dir_all(layer.parent().expect("a directory")).expect("the user layer's home");
    let linear_layer = |project: &str| {
        format!(
            "sources:\n  followups:\n    plugin: linear\n    config:\n      api_key_env: {KEY}\n      \
             team: ENG\n{project}      new_projects: reuse\n      endpoint: http://127.0.0.1:9/graphql\n"
        )
    };
    let name = "reused";
    let project = world.plan(
        name,
        &plan_of(
            name,
            vec![agent("design", &[]), agent("build", &["design"])],
        ),
    );

    std::fs::write(
        &layer,
        linear_layer("      project: 986a467e-775a-4f8f-80dd-aca405063cf4\n"),
    )
    .expect("a user layer whose Linear source reuses its project");
    world.run(&["plan", "check", &project]).exited(0);

    std::fs::write(&layer, linear_layer("")).expect("a user layer reusing no project");
    world.run(&["plan", "check", &project]).exited(0);
    world
        .run(&["plan", "check", "followups:board"])
        .exited(REFUSED)
        .err_has("`new_projects: reuse` needs `project`");
}

/// A plan whose tasks are all in a public source loads while a source declared private
/// cannot be authenticated, and no node is dispatched as if that source held no prerequisite
/// of it: each is held under `source`, naming the source and why it did not answer, until a
/// read of its edges asks every source — and then the run goes on with no relaunch.
///
/// The private source is a real `scripted-source` serving an empty folder through the real
/// `local-md` plugin, declared `visibility: private`, answering every task query with the
/// authentication failure a hosted tracker answers a reader without its credential with.
/// Each public task is one an earlier release's copy landed — the only kind whose edges a
/// private source may still keep — so the store asks it about each, and every node's read
/// names it.
///
/// While the holds stand: an unchanged wait is surfaced again on its cadence; a held node an
/// edit drops holds nothing and is surfaced no more; a re-read the store fails outright is
/// said on the driver's log and leaves every hold standing; and a driver stopped and adopted
/// takes the holds up from the record rather than dispatching what the launch held.
#[test]
fn a_private_source_that_cannot_authenticate_holds_each_node_until_it_answers() {
    let world = with_private_vault(World::new("store-private-unanswered"))
        .with_env("ONEPIPELINE_RELEASE_SURFACE_SECONDS", "1");
    let refusal = "vault.query_tasks.refuse";
    world.script(
        refusal,
        &json!({"kind": "auth", "message": "VAULT_TOKEN is missing or empty"}).to_string(),
    );
    let name = "unanswered";
    let project = world.plan(
        name,
        &plan_of(
            name,
            vec![
                agent("design", &[]),
                agent("build", &["design"]),
                agent("spare", &[]),
            ],
        ),
    );
    landed_by_an_earlier_copy(&world, &project);

    world
        .run(&["plan", "check", &project])
        .exited(0)
        .err_has("source 'vault', declared private, could not authenticate and could not be asked")
        .err_has("VAULT_TOKEN is missing or empty")
        .err_has("'build', 'design', 'spare'");

    world
        .run(&["start", &project, "--detach"])
        .exited(0)
        .err_has("source 'vault', declared private");
    world.until("the held design node's wait to be surfaced", |world| {
        world
            .events_of(name, "planner-surface-queued")
            .iter()
            .any(|event| {
                event["payload"]["kind"] == "source-wait"
                    && event["labels"]["node"] == "design"
                    && event["payload"]["message"]
                        .as_str()
                        .is_some_and(|said| said.contains("source 'vault'"))
            })
    });
    // Read again on its pace, and held across every read while the source refuses.
    let vault_asked = |world: &World| {
        world
            .invocations()
            .iter()
            .filter(|call| call["tool"] == "vault" && call["args"][0] == "query_tasks")
            .count()
    };
    let asked = vault_asked(&world);
    world.until("the held nodes' edges to be read again twice", |world| {
        vault_asked(world) >= asked + 2
    });
    assert!(
        world.events_of(name, "node-dispatched").is_empty(),
        "a node was dispatched while the private source could not be asked about it"
    );
    let held = world.events_of(name, "node-held");
    assert!(
        held.iter().any(|event| {
            event["labels"]["node"] == "design"
                && event["payload"]["reasons"]
                    .as_array()
                    .is_some_and(|reasons| {
                        reasons.iter().any(|reason| {
                            reason["kind"] == "source"
                                && reason["unanswered"][0]["source"] == "vault"
                        })
                    })
        }),
        "design was not held naming the source: {held:?}"
    );
    world
        .run(&["status", name])
        .exited(0)
        .out_has("design: held — source 'vault', declared private");

    // An unchanged wait is said again on the release wait's cadence, once the planner has
    // read the last one.
    let waits = |world: &World, node: &str| {
        world
            .events_of(name, "planner-surface-queued")
            .into_iter()
            .filter(|event| {
                event["payload"]["kind"] == "source-wait" && event["labels"]["node"] == node
            })
            .count()
    };
    world.until("design's unchanged wait to be surfaced again", |world| {
        world.run(&["next", name]);
        waits(world, "design") >= 2
    });

    // A held node an edit drops holds nothing, and its wait is not said again.
    world
        .run_with_stdin(
            &["reply", name],
            &json!({
                "version": 2,
                "commands": [{"op": "drop", "id": "spare", "dependents": "detach"}]
            })
            .to_string(),
        )
        .exited(0)
        .out_has("\"applied\"");
    world.until("the dropped node's hold to clear", |world| {
        world
            .events_of(name, "node-unheld")
            .iter()
            .any(|event| event["labels"]["node"] == "spare")
    });
    let spare_waits = waits(&world, "spare");

    // A read the store fails outright says so and changes no hold.
    world.script(
        refusal,
        &json!({"kind": "refused", "message": "the vault refused this read"}).to_string(),
    );
    world.until("the failed re-read to be said", |world| {
        std::fs::read_to_string(world.run_file(name, "driver.log")).is_ok_and(|log| {
            log.contains("cannot read again the dependencies")
                && log.contains("the vault refused this read")
        })
    });
    assert!(
        world.events_of(name, "node-dispatched").is_empty(),
        "a node was dispatched on a read the store failed"
    );

    // A driver stopped and adopted holds what the record says is held.
    world.script(
        refusal,
        &json!({"kind": "auth", "message": "VAULT_TOKEN is missing or empty"}).to_string(),
    );
    world.run(&["stop", name]).exited(0);
    world.run(&["adopt", name, "--detach"]).exited(0);
    let asked = vault_asked(&world);
    world.until("the adopted driver to read the held edges again", |world| {
        vault_asked(world) >= asked + 2
    });
    assert!(
        world.events_of(name, "node-dispatched").is_empty(),
        "the adopted driver dispatched a node the launch held"
    );
    assert_eq!(
        waits(&world, "spare"),
        spare_waits,
        "the dropped node's wait was said again"
    );

    // The credential arrives: the next read asks every source, the holds lift, and the run
    // completes in the order its edges give.
    world.unscript(refusal);
    world.until("the run to settle", |world| {
        world.run_file(name, "result.json").is_file()
    });
    let result = world.run_json(name, "result.json");
    assert_eq!(result["state"], "complete", "{result}");
    let dispatched: Vec<String> = world
        .events_of(name, "node-dispatched")
        .into_iter()
        .filter_map(|event| event["labels"]["node"].as_str().map(ToOwned::to_owned))
        .collect();
    assert_eq!(dispatched, ["design", "build"]);
    assert!(
        world
            .events_of(name, "node-unheld")
            .iter()
            .any(|event| event["labels"]["node"] == "design"),
        "design's hold never cleared on the record"
    );
}

/// A held node the private source, once it answers, records a prerequisite of that the run's
/// graph does not give it stays held, naming that prerequisite — and is dispatched once an
/// edit gives it the edge, after the prerequisite.
///
/// The private source's own task is a copy of the plan's `review` node — it carries that
/// node id — and records `build` as depending on it, which is how a private task holds its
/// edges into a public source. Nothing in the public source draws that edge, so a dispatch
/// on the edges it holds would start `build` before `review`.
#[test]
fn a_prerequisite_the_private_source_records_holds_its_node_until_the_graph_has_it() {
    let world = with_private_vault(World::new("store-private-prerequisite"));
    world.script("review.wait", "hold");
    let refusal = "vault.query_tasks.refuse";
    world.script(
        refusal,
        &json!({"kind": "auth", "message": "VAULT_TOKEN is missing or empty"}).to_string(),
    );
    let name = "prerequisite";
    let project = world.plan(
        name,
        &plan_of(
            name,
            vec![
                agent("design", &[]),
                agent("review", &[]),
                agent("build", &["design"]),
            ],
        ),
    );
    landed_by_an_earlier_copy(&world, &project);
    let build = world
        .store_tasks(&project)
        .into_iter()
        .find(|task| task["item"]["metadata"]["onepipeline.id"] == "build")
        .and_then(|task| task["id"].as_str().map(ToOwned::to_owned))
        .expect("the build task's qualified id");
    world.write_item(
        &world
            .root
            .join("vault")
            .join("tasks")
            .join("copy-of-review.md"),
        &[
            ("title", json!("chore: review, kept privately")),
            (
                "metadata",
                json!({
                    "onepipeline.id": "review",
                    "onetaskgraph.depended_on_by": {build.as_str(): {"id": build, "kind": "task"}},
                }),
            ),
        ],
        "",
    );

    world.run(&["start", &project, "--detach"]).exited(0);
    world.until("build to be held", |world| {
        held_for_source(world, name, "build").is_some()
    });
    // A watch that runs out says what holds each node, in the hold's own word.
    let watched = world.run(&[
        "watch",
        name,
        "--until",
        "node=build",
        "--timeout",
        "3",
        "--tick-interval",
        "1",
    ]);
    watched
        .exited(crate::harness::WATCH_ELAPSED)
        .err_has("design on source")
        .out_has("\"reason\":\"source\"");
    // The source answers: what it records is read, and `build` is held for it while the
    // nodes it does not hold anything of start.
    world.unscript(refusal);
    world.until(
        "build to be held for the prerequisite the store records",
        |world| {
            held_for_source(world, name, "build")
                .is_some_and(|reason| reason["missing"] == json!(["review"]))
        },
    );
    world.until("design to settle", |world| {
        world
            .events_of(name, "node-settled")
            .iter()
            .any(|event| event["labels"]["node"] == "design")
    });
    assert!(
        dispatched(&world, name).iter().all(|node| node != "build"),
        "build was dispatched without the prerequisite the private source records"
    );
    world.until("build's wait to name the prerequisite", |world| {
        world
            .events_of(name, "planner-surface-queued")
            .iter()
            .any(|event| {
                event["payload"]["kind"] == "source-wait"
                    && event["labels"]["node"] == "build"
                    && event["payload"]["message"]
                        .as_str()
                        .is_some_and(|said| said.contains("depending on 'review'"))
            })
    });

    // The planner gives build the edge: the next read finds nothing missing, and build
    // starts once review has settled.
    world
        .run_with_stdin(
            &["reply", name],
            &json!({
                "version": 2,
                "commands": [{"op": "reparent", "id": "build", "deps": ["design", "review"]}]
            })
            .to_string(),
        )
        .exited(0)
        .out_has("\"applied\"");
    // Still held by `review` itself, which has not settled, and no longer by the source.
    world.until("build's source hold to clear", |world| {
        held_for_source(world, name, "build").is_none()
    });
    world.release("review.go");
    world.until("the run to settle", |world| {
        world.run_file(name, "result.json").is_file()
    });
    assert_eq!(world.run_json(name, "result.json")["state"], "complete");
    let journal = world.journal(name);
    let at = |kind: &str, node: &str| {
        journal
            .iter()
            .position(|event| event["kind"] == kind && event["labels"]["node"] == node)
    };
    let (settled, started) = (at("node-settled", "review"), at("node-dispatched", "build"));
    assert!(
        settled.is_some() && started > settled,
        "build did not wait for the prerequisite the private source records: review settled \
         at {settled:?}, build dispatched at {started:?}"
    );
}

/// A private source slow to answer a re-read holds nothing else up: the re-read runs off the
/// driver's loop, so an edit the planner sends while it is held open is applied, and the
/// held node dispatches once the read answers.
#[test]
fn a_reread_the_private_source_is_slow_to_answer_leaves_the_driver_answering() {
    let world = with_private_vault(World::new("store-private-slow"));
    let refusal = "vault.query_tasks.refuse";
    world.script(
        refusal,
        &json!({"kind": "auth", "message": "VAULT_TOKEN is missing or empty"}).to_string(),
    );
    let name = "slow";
    let project = world.plan(
        name,
        &plan_of(name, vec![agent("design", &[]), agent("spare", &[])]),
    );
    landed_by_an_earlier_copy(&world, &project);
    world.run(&["start", &project, "--detach"]).exited(0);
    world.until("both nodes to be held", |world| {
        held_for_source(world, name, "design").is_some()
            && held_for_source(world, name, "spare").is_some()
    });

    // The source answers, slowly: the next re-read is held inside its first task query.
    let slow = world.rendezvous("vault.query_tasks");
    world.unscript(refusal);
    let inside = slow.arrived();
    world.unscript("vault.query_tasks.rendezvous");
    world
        .run_with_stdin(
            &["reply", name],
            &json!({
                "version": 2,
                "commands": [{"op": "drop", "id": "spare", "dependents": "detach"}]
            })
            .to_string(),
        )
        .exited(0)
        .out_has("\"applied\"");
    world.until("the drop to be taken up while the read is held", |world| {
        world
            .events_of(name, "node-unheld")
            .iter()
            .any(|event| event["labels"]["node"] == "spare")
    });
    assert!(
        world.events_of(name, "node-dispatched").is_empty(),
        "a node was dispatched while its re-read was still under way"
    );

    inside.release();
    world.until("the run to settle", |world| {
        world.run_file(name, "result.json").is_file()
    });
    assert_eq!(world.run_json(name, "result.json")["state"], "complete");
    assert_eq!(dispatched(&world, name), ["design"]);
}

/// A node whose dependency read walks several pages, while two sources declared private
/// refuse it, is held naming each of them once, in name order rather than the order the
/// store reported them in.
///
/// The store's page size is turned down to one, so the edges of `build` — two of them —
/// really are read a page at a time.
#[test]
fn a_dependency_read_across_pages_names_each_unanswering_private_source_once_in_name_order() {
    let world = with_private_source(
        with_private_source(World::new("store-private-paged"), "vault"),
        "archive",
    )
    .with_env("ONETASKGRAPH_PAGE_SIZE", "1");
    for source in ["vault", "archive"] {
        world.script(
            &format!("{source}.query_tasks.refuse"),
            &json!({"kind": "auth", "message": format!("{source} credential is missing")})
                .to_string(),
        );
    }
    let name = "paged-unanswered";
    let project = world.plan(
        name,
        &plan_of(
            name,
            vec![
                agent("design", &[]),
                agent("review", &[]),
                agent("build", &["design", "review"]),
            ],
        ),
    );
    landed_by_an_earlier_copy(&world, &project);

    world.run(&["start", &project, "--detach"]).exited(0);
    world.until("build to be held under its sources", |world| {
        held_for_source(world, name, "build").is_some()
    });
    let held = held_for_source(&world, name, "build").expect("build is held");
    let sources: Vec<&str> = held["unanswered"]
        .as_array()
        .expect("a source hold names what did not answer")
        .iter()
        .filter_map(|source| source["source"].as_str())
        .collect();
    assert_eq!(sources, ["archive", "vault"], "{held}");
    assert!(
        world.events_of(name, "node-dispatched").is_empty(),
        "a node was dispatched while the private sources could not be asked about it"
    );
    world.run(&["stop", name]).exited(0);
}

/// This world, with a second source `vault`: a real `scripted-source` serving its own
/// folder of Markdown through `local-md`, declared `visibility: private`, and every held
/// node's backoff starting at one second.
fn with_private_vault(world: World) -> World {
    with_private_source(world, "vault").with_env("ONEPIPELINE_SOURCE_POLL_SECONDS", "1")
}

/// This world, with a source `name` declared `visibility: private`: a real
/// `scripted-source` serving its own folder through `local-md`, scripted under `name`.
fn with_private_source(world: World, name: &str) -> World {
    let root = world.root.join(name);
    std::fs::create_dir_all(&root).expect("the private source's folder");
    let fakes = world.fakes.display().to_string();
    let prefix = format!("ONETASKGRAPH_SOURCES__{}", name.to_uppercase());
    world
        .with_env(&format!("{prefix}__PLUGIN"), "subprocess")
        .with_env(&format!("{prefix}__VISIBILITY"), "private")
        .with_env(
            &format!("{prefix}__CONFIG__COMMAND"),
            &double("scripted-source").display().to_string(),
        )
        .with_env(
            &format!("{prefix}__CONFIG__SETTINGS__ROOT"),
            &root.display().to_string(),
        )
        .with_env(&format!("{prefix}__CONFIG__SETTINGS__SCRIPT"), &fakes)
        .with_env(&format!("{prefix}__CONFIG__SETTINGS__KEY"), name)
}

/// Mark every task of `project` as one an earlier release's copy landed: it carries the
/// store's [`COPIED_DESTINATION_VERSION_KEY`] and not its [`EDGES_ON_RECORD_KEY`], which is
/// every task a copy landed before the store began marking the second. A dependency read asks
/// a source declared private what it records of such a task, and of no other, because only a
/// copy that did not mark it can have kept one of its edges on the private side.
///
/// [`COPIED_DESTINATION_VERSION_KEY`]: onetaskgraph_plugin_api::MetadataKey::COPIED_DESTINATION_VERSION_KEY
/// [`EDGES_ON_RECORD_KEY`]: onetaskgraph_plugin_api::MetadataKey::EDGES_ON_RECORD_KEY
fn landed_by_an_earlier_copy(world: &World, project: &str) {
    use onetaskgraph_plugin_api::MetadataKey;
    let identifier = project.strip_prefix("plans:").expect("a plans project");
    let tasks = world.store().join("tasks").join(identifier);
    for entry in std::fs::read_dir(&tasks)
        .expect("the plan's tasks")
        .flatten()
    {
        let held = std::fs::read_to_string(entry.path()).expect("a task");
        // llmlint: ignore[tests_mirror_real_usage, contracts_have_one_source_or_a_drift_gate] the state is one no copy of the linked release can make: a 0.12 copy onto a source not declared private marks every task whose edges it kept with `edges_on_record`, and leaves it off only by withholding an edge to an item outside the plan, which would give each journey's node a prerequisite no edit could ever add. It is the state every board an earlier release copied is in, so it is written as that board holds it; the key is the store's own public constant rather than a restatement, and the store reads only whether it is there, never the digest.
        let copied = held.replacen(
            "\nmetadata:\n",
            &format!(
                "\nmetadata:\n  {}: sha256:{}\n",
                MetadataKey::COPIED_DESTINATION_VERSION_KEY,
                "0".repeat(64)
            ),
            1,
        );
        assert_ne!(held, copied, "the task carries no metadata: {held}");
        assert!(
            !copied.contains(MetadataKey::EDGES_ON_RECORD_KEY),
            "{copied}"
        );
        std::fs::write(entry.path(), copied).expect("the task is marked copied");
    }
}

/// The `source` reason `node` of `run` is held under now, on the run's own record.
fn held_for_source(world: &World, run: &str, node: &str) -> Option<Value> {
    let mut held = None;
    for event in world
        .journal(run)
        .into_iter()
        .filter(|event| event["labels"]["node"] == node)
    {
        match event["kind"].as_str() {
            Some("node-held") => {
                held = event["payload"]["reasons"]
                    .as_array()
                    .and_then(|reasons| reasons.iter().find(|reason| reason["kind"] == "source"))
                    .cloned();
            }
            Some("node-unheld" | "node-dispatched") => held = None,
            _ => {}
        }
    }
    held
}

/// The `public_alias` a world's private source `name` declares: the name every host's
/// configuration of that tracker gives it, which an opaque edge's designator is built from.
fn alias_of(name: &str) -> String {
    format!("{name}-tracker-alias")
}

/// The designator an opaque edge into the private source `name` is recorded under.
fn designator_of(name: &str) -> String {
    format!("alias/{}", alias_of(name))
}

/// This world, with a source `name` declared private that declares a `public_alias`, so an
/// opaque edge's designator resolves to it, and each source's backoff starting at one second.
fn with_tracker(world: World, name: &str) -> World {
    let prefix = format!("ONETASKGRAPH_SOURCES__{}", name.to_uppercase());
    with_private_source(world, name)
        .with_env(&format!("{prefix}__PUBLIC_ALIAS"), &alias_of(name))
        .with_env("ONEPIPELINE_SOURCE_POLL_SECONDS", "1")
}

/// An agent node whose task records an opaque edge to `item`, an item of the private source
/// `source`: what a copy onto a public board leaves of an edge into a private tracker.
fn edged(id: &str, deps: &[&str], source: &str, item: &str) -> Value {
    let mut node = agent(id, deps);
    node["opaque_deps"] = json!([{"designator": designator_of(source), "id": item}]);
    node
}

/// The private source `source`'s item `item`: a private copy of the plan's node `node`, which
/// is what the far end of an opaque edge resolves to once that source answers.
fn private_item(world: &World, source: &str, item: &str, node: &str) {
    world.write_item(
        &world
            .root
            .join(source)
            .join("tasks")
            .join(format!("{item}.md")),
        &[
            ("title", json!(format!("chore: {node}, kept privately"))),
            ("metadata", json!({"onepipeline.id": node})),
        ],
        "",
    );
}

/// Script the private source `source` to answer every item read rate limited, naming
/// `reset_at_ms` as its reset — or no reset, where it is `None` — as a provider whose quota
/// is spent does.
fn rate_limit(world: &World, source: &str, reset_at_ms: Option<u64>) {
    world.script(
        &format!("{source}.get_task.rate-limited"),
        &json!({"reset_at_ms": reset_at_ms}).to_string(),
    );
}

/// Every request that reached the private source `source`, in arrival order.
fn received(world: &World, source: &str) -> Vec<Value> {
    std::fs::read_to_string(world.fakes.join(format!("{source}.received.jsonl")))
        .map(|text| {
            text.lines()
                .map(|line| serde_json::from_str(line).expect("a received line is JSON"))
                .collect()
        })
        .unwrap_or_default()
}

/// The arrival instants of the item reads that reached `source`.
fn item_reads(world: &World, source: &str) -> Vec<u64> {
    received(world, source)
        .iter()
        .filter(|call| call["method"] == "get_task")
        .filter_map(|call| call["at_ms"].as_u64())
        .collect()
}

/// The store operations `run` asked for re-reading a node held on `source`.
fn rereads_of(world: &World, run: &str, source: &str) -> Vec<Value> {
    world
        .store_operations(run)
        .into_iter()
        .filter(|operation| {
            operation["phase"] == "re-read"
                && operation["held_on"]
                    .as_array()
                    .is_some_and(|held| held.iter().any(|on| on == source))
        })
        .collect()
}

/// The `source` reason the first `node-held` of `node` in `run` carried: the launch's own.
fn first_held_for_source(world: &World, run: &str, node: &str) -> Option<Value> {
    world
        .events_of(run, "node-held")
        .into_iter()
        .filter(|event| event["labels"]["node"] == node)
        .find_map(|event| {
            event["payload"]["reasons"]
                .as_array()?
                .iter()
                .find(|reason| reason["kind"] == "source")
                .cloned()
        })
}

/// The schedule `run`'s driver recorded for `source` beside the run's record, or `null` where
/// it has recorded none yet.
fn source_schedule(world: &World, run: &str, source: &str) -> Value {
    std::fs::read_to_string(world.run_file(run, "source-schedule.json"))
        .ok()
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .map_or(Value::Null, |file| file["sources"][source].clone())
}

/// The schedule `run`'s driver recorded for every held source, by source: `null` where it has
/// recorded none.
fn source_schedules(world: &World, run: &str) -> Value {
    std::fs::read_to_string(world.run_file(run, "source-schedule.json"))
        .ok()
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .map_or(Value::Null, |file| file["sources"].clone())
}

/// Move `world`'s journey clock to each read `run`'s driver schedules, the earliest first, and
/// wait for the driver to take that read up, until `done` holds: the re-reads come when the
/// schedule says, at once on the host's clock. Hands back each schedule the driver recorded
/// before the clock was moved to it — what [`assert_scheduled`] holds each re-read to.
fn read_on_schedule(world: &World, run: &str, done: impl Fn(&World) -> bool) -> Vec<Value> {
    let clock = world.clock();
    let mut recorded = Vec::new();
    loop {
        let mut schedule = Value::Null;
        let mut next = None;
        world.until(
            "the driver to schedule a read, or the journey's end",
            |world| {
                schedule = source_schedules(world, run);
                next = schedule
                    .as_object()
                    .into_iter()
                    .flat_map(|sources| sources.values())
                    .filter_map(|due| due["next_read_ms"].as_u64())
                    .filter(|at| *at > clock.now_ms())
                    .min();
                done(world) || next.is_some()
            },
        );
        if done(world) {
            return recorded;
        }
        recorded.push(schedule.clone());
        clock.advance_to(next.expect("a read is scheduled"));
        world.until("the driver to take the scheduled read up", |world| {
            done(world) || source_schedules(world, run) != schedule
        });
    }
}

/// The schedules [`read_on_schedule`] recorded, as each named `source`'s, each change once.
fn schedules_of(recorded: &[Value], source: &str) -> Vec<Value> {
    let mut of_source: Vec<Value> = Vec::new();
    for schedule in recorded {
        let due = &schedule[source];
        if !due.is_null() && of_source.last() != Some(due) {
            of_source.push(due.clone());
        }
    }
    of_source
}

/// The epoch milliseconds now, as the engine and the scripted source stamp them.
fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("the clock is after the epoch")
        .as_millis()
        .try_into()
        .expect("milliseconds fit")
}

/// A node whose task carries an opaque edge into a private source answering rate limited is
/// held on that source alone, recording why and the reset it named; the source is asked
/// nothing before that reset and a second, is read again then, and the node is released and
/// dispatched once it answers — while a node beside it naming no private item is dispatched
/// at once, never held.
#[test]
fn a_node_edged_into_a_rate_limited_source_is_read_again_only_after_the_reset_it_named() {
    let world = with_tracker(World::new("store-hold-reset"), "vault");
    private_item(&world, "vault", "vault-design", "design");
    let name = "reset";
    let project = world.plan(
        name,
        &plan_of(
            name,
            vec![
                agent("design", &[]),
                edged("changelog", &["design"], "vault", "vault-design"),
                agent("service-fix", &[]),
            ],
        ),
    );
    let reset_at = now_ms() + 6_000;
    rate_limit(&world, "vault", Some(reset_at));

    world.run(&["start", &project, "--detach"]).exited(0);
    world.until("changelog to be held", |world| {
        held_for_source(world, name, "changelog").is_some()
    });
    // The launch's own record of the hold.
    let held = first_held_for_source(&world, name, "changelog").expect("changelog is held");
    let unanswered = held["unanswered"]
        .as_array()
        .expect("a source hold names its sources");
    assert_eq!(unanswered.len(), 1, "{held}");
    assert_eq!(unanswered[0]["source"], "vault", "{held}");
    assert_eq!(unanswered[0]["cause"], "rate-limited", "{held}");
    let retry_at = unanswered[0]["retry_at_ms"]
        .as_u64()
        .unwrap_or_else(|| panic!("a reset the source named is recorded: {held}"));
    // The source names its reset in whole seconds, rounded up, so the instant recorded is
    // the reset to the second.
    assert!(
        (reset_at..reset_at + 1_000).contains(&retry_at),
        "retry_at_ms {retry_at} is not the reset {reset_at} the source answered, to the second"
    );
    for free in ["design", "service-fix"] {
        assert!(
            held_for_source(&world, name, free).is_none(),
            "{free}, whose task names no private item, was held"
        );
    }
    let launch_reads = item_reads(&world, "vault").len();
    assert_eq!(
        launch_reads, 1,
        "the launch's read asked the source more than once"
    );

    // Inside the reset: nothing reaches the source, and the free nodes run.
    world.until("service-fix to settle", |world| {
        world
            .events_of(name, "node-settled")
            .iter()
            .any(|event| event["labels"]["node"] == "service-fix")
    });
    // The provider's quota returns at its reset.
    world.until_within(Duration::from_secs(30), "the reset to pass", |_| {
        now_ms() >= reset_at
    });
    world.unscript("vault.get_task.rate-limited");
    world.until("changelog to be released", |world| {
        world
            .events_of(name, "node-unheld")
            .iter()
            .any(|event| event["labels"]["node"] == "changelog")
    });
    let reads = item_reads(&world, "vault");
    let rereads = rereads_of(&world, name, "vault");
    assert_eq!(
        reads[launch_reads..]
            .iter()
            .filter(|at| **at < retry_at + 1_000)
            .count(),
        0,
        "the source was asked before its reset and a second: {reads:?}, reset {retry_at}"
    );
    assert_eq!(
        rereads
            .iter()
            .filter(|op| op["operation"] == "task-dependencies")
            .count(),
        1,
        "one dependency re-read, at the reset, released the node: {rereads:?}"
    );
    let first = rereads[0]["at_ms"]
        .as_u64()
        .expect("an operation's instant");
    assert!(
        (retry_at + 1_000..retry_at + 10_000).contains(&first),
        "the re-read at {first} was not the reset {retry_at} and a second"
    );
    world.until("the run to settle", |world| {
        world.run_file(name, "result.json").is_file()
    });
    assert_eq!(world.run_json(name, "result.json")["state"], "complete");
}

/// A plan whose tasks name no private item launches holding nothing, and runs to completion,
/// while a source declared private is configured and answering rate limited: no task's read
/// consults it, so it is asked nothing — not at launch, and not after.
#[test]
fn a_plan_naming_no_private_item_launches_holding_nothing_and_asks_the_private_source_nothing() {
    let world = with_tracker(World::new("store-hold-none"), "vault");
    rate_limit(&world, "vault", None);
    world.script(
        "vault.query_tasks.rate-limited",
        &json!({"reset_at_ms": null}).to_string(),
    );
    let name = "public-only";
    let project = world.plan(
        name,
        &plan_of(
            name,
            vec![agent("api-tests", &[]), agent("docs-refresh", &[])],
        ),
    );

    let launched = world.run(&["start", &project, "--detach"]);
    launched.exited(0);
    assert!(
        !launched.stderr.contains("declared private"),
        "the launch said a node was held: {}",
        launched.stderr
    );
    world.until("the run to settle", |world| {
        world.run_file(name, "result.json").is_file()
    });
    assert_eq!(world.run_json(name, "result.json")["state"], "complete");
    assert!(
        world.events_of(name, "node-held").iter().all(|event| {
            event["payload"]["reasons"]
                .as_array()
                .is_none_or(|reasons| reasons.iter().all(|reason| reason["kind"] != "source"))
        }),
        "a node was held on a source its read never named"
    );
    assert!(
        world
            .events_of(name, "planner-surface-queued")
            .iter()
            .all(|event| event["payload"]["kind"] != "source-wait"),
        "a source wait was surfaced for a plan naming no private item"
    );
    assert_eq!(
        received(&world, "vault"),
        Vec::<Value>::new(),
        "the private source was asked something"
    );
    assert_eq!(
        world
            .store_operations(name)
            .iter()
            .filter(|operation| operation["phase"] == "re-read")
            .count(),
        0,
        "a node was read again"
    );
}

/// This world, with a source `authoring`: a folder of Markdown a plan is written in before
/// it is copied to the board, declared `visibility` where one is given.
pub(crate) fn with_authoring(world: World, visibility: Option<&str>) -> World {
    let root = world.root.join("authoring");
    std::fs::create_dir_all(&root).expect("the authoring folder");
    let world = world
        .with_env("ONETASKGRAPH_SOURCES__AUTHORING__PLUGIN", "local-md")
        .with_env(
            "ONETASKGRAPH_SOURCES__AUTHORING__CONFIG__ROOT",
            &root.display().to_string(),
        );
    match visibility {
        Some(word) => world.with_env("ONETASKGRAPH_SOURCES__AUTHORING__VISIBILITY", word),
        None => world,
    }
}

/// A plan of `nodes` written in the authoring folder and copied to the board by the plan
/// store's own command line: the authored project's id, and its copy's.
pub(crate) fn authored_and_copied(
    world: &World,
    name: &str,
    nodes: Vec<Value>,
) -> (String, String) {
    world.plan_in(&world.root.join("authoring"), name, &plan_of(name, nodes));
    let authored = format!("authoring:{}", project_id(name));
    std::fs::create_dir_all(world.store()).expect("the board's folder");
    let onevcs = crate::harness::onevcs_binary().display().to_string();
    let mut command = crate::publication_boundary::store_cli_command(world);
    command
        .env(
            "ONETASKGRAPH_WRITE_POLICY__CHECK_COMMAND",
            format!("{onevcs},boundary,check,--destination,public,--input,-"),
        )
        .env(
            "ONETASKGRAPH_WRITE_POLICY__VISIBILITY_COMMAND",
            format!("{onevcs},boundary,inspect,--input,-,--json"),
        )
        .args(["project", "copy", &authored, "--to", "plans"]);
    world.run_on(command, "onetaskgraph project copy").exited(0);
    (authored, format!("plans:{}", project_id(name)))
}

/// Every file under `dir` and what it holds.
fn texts_under(dir: &std::path::Path) -> Vec<(std::path::PathBuf, String)> {
    std::fs::read_dir(dir)
        .expect("a directory")
        .flatten()
        .flat_map(|entry| {
            let path = entry.path();
            if path.is_dir() {
                texts_under(&path)
            } else {
                let text = std::fs::read(&path).expect("a file");
                vec![(path, String::from_utf8_lossy(&text).into_owned())]
            }
        })
        .collect()
}

/// A run launched from a copy is listed beside the runs of the project it was copied from,
/// whichever side recorded the link: a copy out of a folder declared private records no
/// origin, so the launch finds the original by the folder's own link, and one out of a
/// folder declaring nothing records it. Found that way, the original's id
/// is named on no file of the board and to no agent.
#[test]
fn a_run_of_a_copy_is_listed_under_the_project_it_was_copied_from() {
    for visibility in [Some("private"), None] {
        let world = with_authoring(World::new("store-copy-origin"), visibility);
        let (authored, copy) = authored_and_copied(&world, "shipped", vec![agent("build", &[])]);
        let held = world.store_project(&copy);
        assert_eq!(
            held["items"][0]["item"]["metadata"]
                .get("onetaskgraph.origin")
                .is_some(),
            visibility.is_none(),
            "{held}"
        );
        world.run(&["start", &copy, "--attach"]).exited(0);
        assert_eq!(
            world.run_json("shipped", "launch.json")["project_origin"],
            json!(authored)
        );
        assert_eq!(
            world
                .store_operations("shipped")
                .iter()
                .any(|operation| operation["operation"] == "projects"),
            visibility.is_some(),
            "only a copy recording no origin is looked up, and each look is counted"
        );

        let planning = world.plan("planning", &plan_of("planning", vec![agent("plan", &[])]));
        world
            .run(&["start", &planning, "--attach", "--group", &authored])
            .exited(0);
        let listed = world.run(&["runs"]);
        listed.exited(0).out_has(&format!("== {authored} "));
        assert_eq!(listed.stdout.matches("== ").count(), 1, "{}", listed.stdout);

        if visibility.is_some() {
            for (path, text) in texts_under(&world.store()) {
                assert!(!text.contains(&authored), "{}: {text}", path.display());
            }
            let handed = world.invocations();
            assert!(!handed.is_empty(), "no agent was dispatched");
            assert!(
                handed
                    .iter()
                    .all(|call| !call.to_string().contains(&authored)),
                "{handed:?}"
            );
        }
    }
}

/// A copy whose original cannot be told is listed under itself and launches all the same:
/// one no project links to, one two projects link to, and one whose private folder cannot
/// be read, which the launch says. Only private folders are asked, so another private
/// source is sent nothing, and `--group` decides the group whatever was found.
#[test]
fn a_copy_whose_original_cannot_be_told_launches_under_its_own_project() {
    let world = with_tracker(
        with_authoring(World::new("store-copy-unknown"), Some("private")),
        "vault",
    )
    // So the second project linking to one copy is on a page of its own.
    .with_env("ONETASKGRAPH_PAGE_SIZE", "1");
    let launched = |project: &str, run: &str, extra: &[&str]| {
        let mut args = vec!["start", project, "--attach"];
        args.extend_from_slice(extra);
        let started = world.run(&args);
        started.exited(0);
        let record = world.run_json(run, "launch.json");
        (started, record)
    };

    world.plan_in(
        &world.root.join("authoring"),
        "unrelated",
        &plan_of("unrelated", vec![]),
    );
    let unlinked = world.plan("unlinked", &plan_of("unlinked", vec![agent("one", &[])]));
    let (started, record) = launched(&unlinked, "unlinked", &[]);
    assert!(record.get("project_origin").is_none(), "{record}");
    started.err_lacks("copied from");

    let (authored, copy) = authored_and_copied(&world, "twice", vec![agent("two", &[])]);
    let (_, record) = launched(&copy, "twice", &["--group", "plans:chosen"]);
    assert_eq!(record["project_origin"], json!(authored));
    world
        .run(&["runs"])
        .exited(0)
        .out_has("== plans:chosen ")
        .out_lacks(&authored);
    let projects = world.root.join("authoring/projects");
    std::fs::copy(
        projects.join(format!("{}.md", project_id("twice"))),
        projects.join("second.md"),
    )
    .expect("a second project linking to the copy");
    let (started, record) = launched(&copy, "twice-2", &[]);
    assert!(record.get("project_origin").is_none(), "{record}");
    started.err_lacks("copied from");

    std::fs::write(projects.join("second.md"), "no front matter\n").expect("an unreadable one");
    let (started, record) = launched(&copy, "twice-3", &[]);
    assert!(record.get("project_origin").is_none(), "{record}");
    started.err_has("copied from").err_has("authoring");

    assert_eq!(received(&world, "vault"), Vec::<Value>::new());
}

/// The instants of the dependency reads each re-read pass over `source` asked for: one per
/// pass while the source refuses, since a pass stops asking it at its first refusal.
fn passes_over(world: &World, run: &str, source: &str) -> Vec<u64> {
    let mut passes: Vec<u64> = Vec::new();
    for operation in rereads_of(world, run, source) {
        if operation["operation"] != "task-dependencies" {
            continue;
        }
        let at = operation["at_ms"].as_u64().expect("an operation's instant");
        // Two reads of one pass are milliseconds apart; two passes at least an interval.
        if passes.last().is_none_or(|last| at > last + 500) {
            passes.push(at);
        }
    }
    passes
}

/// Each re-read after the first in `passes` held to the read the driver's schedule chose after
/// the one before it, as `schedules` sampled it from `source-schedule.json` while the run went
/// on: that schedule chose the wait `expected` names, counted it from no sooner than the
/// source's last answer to that pass, one of `answers`, and the pass came no sooner than that
/// read and no later than the loop's own latency beyond it.
///
/// The schedule counts its wait from the driver taking up the source's answer, which is never
/// before the answer, so the lower bound is the answer's arrival; what a busy host stretches
/// is that pickup, which the bound leaves to the schedule rather than to the gap.
fn assert_scheduled(passes: &[u64], answers: &[u64], schedules: &[Value], expected: &[u64]) {
    assert!(
        passes.len() > expected.len(),
        "{} re-reads, where {} waits were due between them: {passes:?}",
        passes.len(),
        expected.len()
    );
    for (pair, wait) in passes.windows(2).zip(expected) {
        let answered = answers
            .iter()
            .copied()
            .filter(|at| (pair[0]..pair[1]).contains(at))
            .max()
            .unwrap_or_else(|| panic!("the source was asked nothing in the pass at {}", pair[0]));
        // The read the driver scheduled after this pass: the last it recorded before the next.
        let chosen = schedules
            .iter()
            .rfind(|schedule| {
                schedule["next_read_ms"]
                    .as_u64()
                    .is_some_and(|at| (answered..=pair[1]).contains(&at))
            })
            .unwrap_or_else(|| {
                panic!(
                    "no read was scheduled between the answer at {answered} and the re-read at \
                     {}, where {wait} intervals were due: {schedules:?}",
                    pair[1]
                )
            });
        let at = chosen["next_read_ms"].as_u64().expect("a next read");
        assert_eq!(
            chosen["wait_seconds"],
            json!(wait),
            "the schedule chose {chosen} after the answer at {answered}, where {wait} intervals \
             were due"
        );
        assert!(
            at >= answered + wait * 1_000,
            "the schedule chose a read at {at}, sooner than {wait} intervals after the answer at \
             {answered}"
        );
        assert!(
            (at..at + 3_000).contains(&pair[1]),
            "the re-read at {} was not the read scheduled at {at}, where {wait} intervals were \
             due: {passes:?}",
            pair[1]
        );
    }
}

/// The interval a source's backoff starts at where its host sets none, in seconds: the
/// suite's copy of `unanswered::DEFAULT_POLL_SECONDS`, whose module is private. The journey
/// below holds a real build to it at the shipped time scale, so a copy that drifted from the
/// build fails there.
const SHIPPED_SOURCE_POLL_SECONDS: u64 = 60;

/// A source held for naming no reset, on a host that sets no interval of its own, is first
/// scheduled one shipped interval out at the world's time scale — and, at the shipped time
/// scale, one shipped minute out: the schedule the driver records beside the run, which is
/// the wait it then sits out, read straight after the hold is taken up and waited out by
/// neither world.
#[test]
fn a_source_hold_on_a_host_naming_no_interval_is_scheduled_one_shipped_interval_out() {
    for (name, world) in [
        ("scaled", World::new("store-hold-default")),
        (
            "shipped",
            World::new("store-hold-default-shipped").at_shipped_time(),
        ),
    ] {
        let prefix = "ONETASKGRAPH_SOURCES__VAULT";
        let world = with_private_source(world, "vault")
            .with_env(&format!("{prefix}__PUBLIC_ALIAS"), &alias_of("vault"));
        private_item(&world, "vault", "vault-alpha", "design");
        let run = format!("default{name}");
        let project = world.plan(
            &run,
            &plan_of(
                &run,
                vec![
                    agent("design", &[]),
                    edged("alpha", &["design"], "vault", "vault-alpha"),
                ],
            ),
        );
        rate_limit(&world, "vault", None);
        world.run(&["start", &project, "--detach"]).exited(0);
        world.until("the hold's first schedule to be recorded", |world| {
            source_schedule(world, &run, "vault")["wait_seconds"].is_u64()
        });
        let scheduled = source_schedule(&world, &run, "vault");
        assert_eq!(
            scheduled["wait_seconds"],
            json!(world.scaled_secs(SHIPPED_SOURCE_POLL_SECONDS)),
            "the {name} world's first wait is not one shipped interval at its scale: {scheduled}"
        );
        world.run(&["stop", &run]).exited(0);
    }
}

/// A source that answers rate limited naming no reset is read again on a backoff: one
/// interval after the driver takes the hold up, then re-reads 1, 2, 4, 8 and 16 intervals
/// apart, then 30 and 30 — the cap — and never more often; each pass asks it once however
/// many nodes it holds; and once it answers a read, its backoff starts again from one
/// interval for the node it still holds.
// llmlint: ignore[expensive_tests_stay_behind_their_own_edge] this ~95s journey (91 intervals)
// is the task's own placement: the task names this file of the e2e binary, run by
// `onepipeline-e2e`'s `test` target, as where the hold loop's journeys live. What it drives is the compiled `onepipeline` binary, whose inputs are the
// whole crate, so no narrower edge reaches what it tests; its wait is the schedule under test
// at a one-second interval, not a cost a smaller workload could shed.
#[test]
fn a_source_naming_no_reset_is_read_again_on_a_doubling_backoff_capped_at_thirty_intervals() {
    let world = with_tracker(World::new("store-hold-backoff").on_journey_clock(), "vault");
    private_item(&world, "vault", "vault-alpha", "design");
    private_item(&world, "vault", "vault-beta", "design");
    let name = "backoff";
    let project = world.plan(
        name,
        &plan_of(
            name,
            vec![
                agent("design", &[]),
                edged("alpha", &["design"], "vault", "vault-alpha"),
                edged("beta", &["design"], "vault", "vault-beta"),
            ],
        ),
    );
    rate_limit(&world, "vault", None);
    let clock = world.clock();
    let launched_at = clock.now_ms();
    world.run(&["start", &project, "--detach"]).exited(0);
    let held = first_held_for_source(&world, name, "alpha").expect("alpha is held");
    assert_eq!(held["unanswered"][0]["cause"], "rate-limited", "{held}");
    assert_eq!(held["unanswered"][0].get("retry_at_ms"), None, "{held}");

    // Eight re-reads, the first an interval after the driver took the hold up and the rest
    // 1, 2, 4, 8, 16, 30 and 30 intervals apart: each on the schedule the driver recorded,
    // which the journey's clock is moved to rather than waited for.
    let recorded = read_on_schedule(&world, name, |world| {
        passes_over(world, name, "vault").len() >= 8
    });
    let passes = passes_over(&world, name, "vault");
    let launch_read = world
        .store_operations(name)
        .iter()
        .filter(|operation| operation["phase"] == "launch")
        .filter_map(|operation| operation["at_ms"].as_u64())
        .max()
        .expect("the launch read the plan");
    assert!(launch_read >= launched_at, "the launch's read predates it");
    let schedules = schedules_of(&recorded, "vault");
    assert_eq!(
        schedules[0]["wait_seconds"], 1,
        "the hold was not first scheduled an interval out: {schedules:?}"
    );
    assert!(
        passes[0] >= launch_read + 1_000
            && passes[0] >= schedules[0]["next_read_ms"].as_u64().expect("a next read"),
        "the first re-read came before the read scheduled an interval after the launch: \
         {passes:?}, {schedules:?}"
    );
    assert_scheduled(
        &passes[..8],
        &item_reads(&world, "vault"),
        &schedules[1..],
        &[1, 2, 4, 8, 16, 30, 30],
    );
    // Each pass asked the source once, for the first node it holds, and passed over the other.
    let rereads = rereads_of(&world, name, "vault");
    for pass in &passes[..8] {
        let inside: Vec<&Value> = rereads
            .iter()
            .filter(|op| (pass - 1..pass + 500).contains(&op["at_ms"].as_u64().unwrap_or(0)))
            .collect();
        assert_eq!(
            inside.len(),
            1,
            "a pass asked for more than one read: {inside:?}"
        );
        assert_eq!(inside[0]["node"], "alpha", "{inside:?}");
    }
    let reads = item_reads(&world, "vault");
    for window in passes[..8].windows(2) {
        assert_eq!(
            reads
                .iter()
                .filter(|at| (window[0]..window[1]).contains(at))
                .count(),
            1,
            "the source was asked other than once between the re-reads at {window:?}: {reads:?}"
        );
    }
    // With the backoff at its cap, `status` names the read the driver scheduled after the
    // eighth refusal — thirty intervals out — and not the backoff's first interval.
    world.until("the eighth refusal's schedule to be recorded", |world| {
        source_schedule(world, name, "vault")["backoffs"] == 8
    });
    let scheduled = source_schedule(&world, name, "vault");
    assert_eq!(scheduled["wait_seconds"], 30, "{scheduled}");
    let next_read = scheduled["next_read_ms"].as_u64().expect("a next read");
    assert!(
        (passes[7] + 30_000..passes[7] + 32_500).contains(&next_read),
        "the next read {next_read} is not thirty intervals after the eighth re-read {}",
        passes[7]
    );
    let status = world.run(&["status", name, "--no-providers"]);
    status.exited(0);
    assert_eq!(
        line_of(&status.stdout, "alpha: held"),
        format!(
            "alpha: held — source 'vault', declared private, is rate limited, so it could not be \
             asked what it records of this task: the source rate-limited the request: the \
             provider's quota for this token is spent; no reset time was given, so it is read \
             again at {}, 30s after it last did not answer, the wait doubling each time it still \
             does not answer, up to 30s (30 poll intervals); nothing times this out",
            utc(next_read)
        )
    );

    // The source answers for alpha's item, and still refuses beta's: alpha is released, and the
    // backoff for beta starts again from one interval.
    world.script(
        "vault.get_task@vault-beta.rate-limited",
        &json!({"reset_at_ms": null}).to_string(),
    );
    world.unscript("vault.get_task.rate-limited");
    let after_answer = read_on_schedule(&world, name, |world| {
        passes_over(world, name, "vault").len() >= 11
    });
    assert!(
        world
            .events_of(name, "node-unheld")
            .iter()
            .any(|event| event["labels"]["node"] == "alpha"),
        "alpha was not released once the source answered for its item"
    );
    let passes = passes_over(&world, name, "vault");
    let mut schedules = vec![scheduled];
    schedules.extend(schedules_of(&after_answer, "vault"));
    assert_scheduled(
        &passes[7..11],
        &item_reads(&world, "vault"),
        &schedules,
        &[30, 1, 2],
    );
    assert!(
        held_for_source(&world, name, "beta").is_some(),
        "beta was released while the source still refused its item"
    );
    world.unscript("vault.get_task@vault-beta.rate-limited");
    read_on_schedule(&world, name, |world| {
        world.run_file(name, "result.json").is_file()
    });
    assert_eq!(world.run_json(name, "result.json")["state"], "complete");
}

/// Two private sources on different schedules — one that named a reset, one backing off —
/// are each read again when their own schedule falls due: the backing-off one is read before
/// the other's reset, the reset one not before it, and once the backing-off source answers its
/// node is released while the other's stays held.
#[test]
fn two_private_sources_are_each_read_again_on_their_own_schedule() {
    let world = with_tracker(
        with_tracker(World::new("store-hold-two").on_journey_clock(), "vault"),
        "archive",
    );
    private_item(&world, "vault", "vault-design", "design");
    private_item(&world, "archive", "archive-design", "design");
    let name = "two-sources";
    let project = world.plan(
        name,
        &plan_of(
            name,
            vec![
                agent("design", &[]),
                edged("by-vault", &["design"], "vault", "vault-design"),
                edged("by-archive", &["design"], "archive", "archive-design"),
            ],
        ),
    );
    let reset_at = world.clock().now_ms() + 10_000;
    rate_limit(&world, "vault", Some(reset_at));
    rate_limit(&world, "archive", None);
    world.run(&["start", &project, "--detach"]).exited(0);
    let retry_at = first_held_for_source(&world, name, "by-vault").expect("by-vault is held")
        ["unanswered"][0]["retry_at_ms"]
        .as_u64()
        .expect("vault named its reset");
    assert!(
        first_held_for_source(&world, name, "by-archive").is_some(),
        "by-archive was not held"
    );

    // archive backs off — 1, then 2 intervals — while vault waits out its reset: the clock is
    // moved to each read the driver scheduled, the earliest first.
    let recorded = read_on_schedule(&world, name, |world| {
        passes_over(world, name, "archive").len() >= 2
    });
    assert_eq!(
        schedules_of(&recorded, "archive")
            .iter()
            .map(|due| due["wait_seconds"].clone())
            .collect::<Vec<_>>(),
        [json!(1), json!(1)],
        "archive was not scheduled on its own backoff: {recorded:?}"
    );
    assert!(
        schedules_of(&recorded, "vault")
            .iter()
            .all(|due| due["next_read_ms"] == json!(retry_at + 1_000)),
        "vault was scheduled other than at its reset and a second: {recorded:?}"
    );
    assert_eq!(
        rereads_of(&world, name, "vault").len(),
        0,
        "vault was read again before its reset, alongside archive"
    );
    // archive answers: its node is released, vault's stays held, and vault is still asked
    // nothing before its reset.
    world.unscript("archive.get_task.rate-limited");
    read_on_schedule(&world, name, |world| {
        world
            .events_of(name, "node-unheld")
            .iter()
            .any(|event| event["labels"]["node"] == "by-archive")
    });
    assert!(
        held_for_source(&world, name, "by-vault").is_some(),
        "by-vault was released while vault was still inside its reset"
    );
    assert!(
        item_reads(&world, "vault")[1..]
            .iter()
            .all(|at| *at >= retry_at + 1_000),
        "vault was asked inside its reset"
    );
    // vault's own reset falls due and is read then, whatever archive did.
    read_on_schedule(&world, name, |world| {
        !rereads_of(world, name, "vault").is_empty()
    });
    let first = rereads_of(&world, name, "vault")[0]["at_ms"]
        .as_u64()
        .expect("an instant");
    assert!(
        (retry_at + 1_000..retry_at + 10_000).contains(&first),
        "vault was read again at {first}, not at its reset {retry_at} and a second"
    );
    world.run(&["stop", name]).exited(0);
}

/// A driver that adopts a run holding a node on a source that named its reset honours the
/// reset the record carries: the adopted driver asks that source nothing before it and a
/// second, and reads it again then.
#[test]
fn an_adopted_run_honours_the_journalled_reset() {
    let world = with_tracker(World::new("store-hold-adopted"), "vault");
    private_item(&world, "vault", "vault-design", "design");
    let name = "adopted-reset";
    let project = world.plan(
        name,
        &plan_of(
            name,
            vec![
                agent("design", &[]),
                edged("changelog", &["design"], "vault", "vault-design"),
            ],
        ),
    );
    rate_limit(&world, "vault", Some(now_ms() + 8_000));
    world.run(&["start", &project, "--detach"]).exited(0);
    let retry_at = first_held_for_source(&world, name, "changelog").expect("changelog is held")
        ["unanswered"][0]["retry_at_ms"]
        .as_u64()
        .expect("the reset is recorded");
    world.run(&["stop", name]).exited(0);
    world.run(&["adopt", name, "--detach"]).exited(0);
    world.until_within(
        Duration::from_secs(30),
        "the adopted driver to read again",
        |world| !rereads_of(world, name, "vault").is_empty(),
    );
    let first = rereads_of(&world, name, "vault")[0]["at_ms"]
        .as_u64()
        .expect("an instant");
    assert!(
        (retry_at + 1_000..retry_at + 10_000).contains(&first),
        "the adopted driver read again at {first}, not at the journalled reset {retry_at} and a \
         second"
    );
    assert_eq!(
        item_reads(&world, "vault")
            .iter()
            .filter(|at| **at > item_reads(&world, "vault")[0] && **at < retry_at + 1_000)
            .count(),
        0,
        "the source was asked inside the journalled reset"
    );
    world.run(&["stop", name]).exited(0);
}

/// Where the store-operation budgets' telemetry is written: one record per budget, read by
/// `scripts/store-operations-budget.mjs`.
const STORE_OPERATIONS_RECORDS: &str = "target/budget-records/store-operations";

/// Write `budget`'s record whole, over the last run's: the reporter judges the latest
/// journey's figure, never an older one beside it.
fn record_store_operations(budget: &str, record: &Value) {
    let directory = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(STORE_OPERATIONS_RECORDS);
    std::fs::create_dir_all(&directory).expect("the budget records directory");
    std::fs::write(
        directory.join(format!("{budget}.json")),
        serde_json::to_string_pretty(record).expect("a record serialises"),
    )
    .expect("the budget's record is written");
}

/// Operations by kind, as the budgets' detail reports them: the store API's own operations,
/// never a backend's requests.
fn by_kind<'a>(operations: impl IntoIterator<Item = &'a Value>) -> BTreeMap<String, u64> {
    let mut kinds: BTreeMap<String, u64> = BTreeMap::new();
    for operation in operations {
        let kind = operation["operation"]
            .as_str()
            .unwrap_or("unknown")
            .to_owned();
        *kinds.entry(kind).or_default() += 1;
    }
    kinds
}

/// The hour the `source-hold-store-operations-per-hour` budget states, compressed by a
/// one-second poll interval into sixty seconds: a 20-task plan, 3 tasks each with an opaque
/// edge into a private source and 17 with none; the source answers rate limited throughout,
/// naming a reset 30 intervals out during the first half and none during the second. The
/// source is read again once at its reset and then on its backoff — 1, 3, 7 and 15 intervals
/// later — each pass asking it once for the three nodes it holds; the next falls after the
/// hour. What it asked for is the budget's telemetry.
// llmlint: ignore[expensive_tests_stay_behind_their_own_edge] this ~60s compressed hour
// is the task's own placement: its journeys live in this e2e binary, run by
// `onepipeline-e2e`'s `test` target, whose outputs the root `budgets` target reads as this
// budget's telemetry. What it drives is the compiled `onepipeline` binary, whose inputs are the
// whole crate, so no narrower edge reaches what it tests; its wait is the schedule under test
// at a one-second interval, not a cost a smaller workload could shed.
#[test]
fn a_held_hour_asks_the_store_what_its_reset_and_backoff_schedule_and_nothing_more() {
    // At the shipped time scale: `source-hold-store-operations-per-hour` reads what this
    // records, at the workload its description states — the hour compressed by the poll
    // interval this journey names, and every other wait as an operator's driver runs it.
    let world = with_tracker(
        World::new("store-hold-hour")
            .at_shipped_time()
            .on_journey_clock(),
        "vault",
    );
    let held = ["held-1", "held-2", "held-3"];
    let mut nodes: Vec<Value> = (1..=17)
        .map(|i| agent(&format!("task-{i:02}"), &[]))
        .collect();
    for node in held {
        let item = format!("vault-{node}");
        private_item(&world, "vault", &item, "task-01");
        nodes.push(edged(node, &["task-01"], "vault", &item));
    }
    let name = "held-hour";
    let project = world.plan(name, &plan_of(name, nodes));
    let launched_at = world.clock().now_ms();
    // A reset 30 intervals out: half the hour.
    let reset_at = launched_at + 30_000;
    rate_limit(&world, "vault", Some(reset_at));
    world.run(&["start", &project, "--detach"]).exited(0);
    let launch_end = world
        .store_operations(name)
        .iter()
        .filter(|operation| operation["phase"] == "launch")
        .filter_map(|operation| operation["at_ms"].as_u64())
        .max()
        .expect("the launch read the plan");
    let retry_at = first_held_for_source(&world, name, "held-1").expect("held-1 is held")
        ["unanswered"][0]["retry_at_ms"]
        .as_u64()
        .expect("the reset is recorded");
    for node in held {
        assert!(
            first_held_for_source(&world, name, node).is_some(),
            "{node} was not held"
        );
    }
    let hour_end = launched_at + 60_000;
    // The sixth pass is the first after the hour: 15 + 16 intervals after the reset. The hour
    // passes on the journey's clock, moved to each read the driver schedules; what it recorded
    // of the source's next read before each is what the passes are held to.
    let recorded = read_on_schedule(&world, name, |world| {
        passes_over(world, name, "vault").len() >= 6
    });
    let schedules = schedules_of(&recorded, "vault");
    let passes = passes_over(&world, name, "vault");
    let inside: Vec<u64> = passes
        .iter()
        .copied()
        .filter(|at| (launch_end..=hour_end).contains(at))
        .collect();
    // How many fall inside the hour is the budget's figure, judged by its checker and never
    // here; what is held here is that the schedule never reads sooner than it chose, so no
    // more than its five can, and that the next falls after the hour.
    assert!(
        (1..=5).contains(&inside.len()),
        "re-reads inside the hour: {passes:?}"
    );
    assert!(
        passes[inside.len()] > hour_end,
        "a re-read past the schedule's fell inside the hour: {passes:?}"
    );
    assert!(
        (retry_at + 1_000..retry_at + 10_000).contains(&passes[0]),
        "the first re-read at {} was not the reset {retry_at} and a second",
        passes[0]
    );
    // The waits the schedule chose after each pass: the backoff from one interval after the
    // reset's own re-read, which `assert_scheduled` holds each gap to.
    let waits = [1, 2, 4, 8, 16];
    assert_scheduled(
        &passes[..=inside.len()],
        &item_reads(&world, "vault"),
        &schedules,
        &waits[..inside.len()],
    );
    let operations: Vec<Value> = rereads_of(&world, name, "vault")
        .into_iter()
        .filter(|operation| {
            operation["at_ms"]
                .as_u64()
                .is_some_and(|at| (launch_end..=hour_end).contains(&at))
        })
        .collect();
    let reads = item_reads(&world, "vault");
    let mut record_passes = Vec::new();
    for (index, pass) in inside.iter().enumerate() {
        let of_pass: Vec<&Value> = operations
            .iter()
            .filter(|op| (pass - 1..pass + 500).contains(&op["at_ms"].as_u64().unwrap_or(0)))
            .collect();
        assert_eq!(
            of_pass.len(),
            1,
            "a pass asked for more than one operation: {of_pass:?}"
        );
        let next = passes[index + 1];
        assert_eq!(
            reads.iter().filter(|at| (*pass..next).contains(at)).count(),
            1,
            "the source was asked other than once in the pass at {pass}: {reads:?}"
        );
        record_passes.push(json!({
            "at_ms": pass,
            "after_launch_ms": pass - launched_at,
            "operations": by_kind(of_pass.iter().copied()),
            "nodes": of_pass.iter().map(|op| op["node"].clone()).collect::<Vec<_>>(),
            "by": if index == 0 { "reset" } else { "backoff" },
            "wait_intervals": waits[index],
            "gap_ms": next - pass,
        }));
    }
    let mut per_node: BTreeMap<String, u64> =
        held.iter().map(|node| ((*node).to_owned(), 0)).collect();
    for operation in &operations {
        if let Some(node) = operation["node"].as_str() {
            *per_node.entry(node.to_owned()).or_default() += 1;
        }
    }
    record_store_operations(
        "source-hold-store-operations-per-hour",
        &json!({
            "schema_version": 1,
            "budget": "source-hold-store-operations-per-hour",
            "workload": {
                "tasks": 20,
                "held_nodes": held.len(),
                "private_sources": 1,
                "poll_seconds": 1,
                "hour_intervals": 60,
                "reset_after_intervals": 30,
            },
            "launched_at_ms": launched_at,
            "window": {"from_ms": launch_end, "to_ms": hour_end},
            "retry_at_ms": retry_at,
            "passes": record_passes,
            "operations": by_kind(operations.iter()),
            "per_source": {"vault": operations.len()},
            "per_node": per_node,
            "first_after_hour_ms": passes[inside.len()],
            "fixed_interval": {
                "basis": "arithmetic",
                "interval_s": 1,
                "passes": 60,
                "held_nodes": held.len(),
                "operations": 60 * held.len(),
            },
            "total": operations.len(),
        }),
    );
    world.run(&["stop", name]).exited(0);
}

/// A 20-task plan with no holds, run to completion through the real write-back worker: every
/// store operation each dispatch and each settlement asked for is recorded as the
/// `store-operations-per-dispatch` and `store-operations-per-settlement` budgets' telemetry,
/// by kind, with what each write-back attempt spent beside its items. Recorded, never judged
/// here.
#[test]
fn each_dispatch_and_settlement_of_a_twenty_task_run_records_the_store_operations_it_asked_for() {
    // At the shipped time scale: `store-operations-per-dispatch` and
    // `store-operations-per-settlement` read what this records, at the workload their
    // descriptions state.
    let world = World::new("store-operations-twenty").at_shipped_time();
    let name = "twenty";
    let nodes: Vec<Value> = (1..=20)
        .map(|i| agent(&format!("task-{i:02}"), &[]))
        .collect();
    let project = world.plan(name, &plan_of(name, nodes));
    world.run(&["start", &project, "--detach"]).exited(0);
    world.until("the run to settle", |world| {
        world.run_file(name, "result.json").is_file()
    });
    assert_eq!(world.run_json(name, "result.json")["state"], "complete");
    world.until("the run's last projection to be recorded", |world| {
        world
            .store_operations(name)
            .iter()
            .any(|operation| operation["operation"] == "project-status-set")
    });
    let operations = world.store_operations(name);
    // Every node is ready from the run's start, having no dependency.
    let ready = millis(
        world.events_of(name, "run-started")[0]["ts"]
            .as_str()
            .expect("the run's start is stamped"),
    );
    // Anything asked of the store outside the launch's read and the write-back's projections:
    // what readying or starting a node would ask, if it asked anything.
    let preparing = |from: u64, to: u64| -> Vec<&Value> {
        operations
            .iter()
            .filter(|op| {
                !matches!(
                    op["phase"].as_str(),
                    Some("launch" | "write-back" | "release")
                )
            })
            .filter(|op| (from..=to).contains(&op["at_ms"].as_u64().unwrap_or(0)))
            .collect()
    };
    let mut dispatches = Vec::new();
    let mut settlements = Vec::new();
    // What the run's first projection wrote of each node before any was dispatched: the claim
    // that every node is queued, the run's at launch and no one dispatch's.
    let mut launch_claim: Vec<&Value> = Vec::new();
    for i in 1..=20 {
        let node = format!("task-{i:02}");
        let written = write_back_of(&world, name, &operations, &node);
        launch_claim.extend(written.launch_claim);
        // From readiness to its process starting: what preparing it asked, and its write-back
        // projection — the node's status moved to running.
        let mut dispatch_operations = preparing(ready, written.dispatched);
        dispatch_operations.extend(written.dispatch);
        let (settled, settlement_projection) = (written.settled, written.settlement);
        dispatches.push(json!({
            "node": node,
            "operations": by_kind(dispatch_operations.iter().copied()),
            "total": dispatch_operations.len(),
        }));
        settlements.push((
            settled,
            json!({
                "node": node,
                "operations": by_kind(settlement_projection.iter().copied()),
                "total": settlement_projection.len(),
            }),
        ));
    }
    settlements.sort_by_key(|(settled, _)| *settled);
    // Each write-back attempt, and what it asked for that belongs to no one item.
    let mut attempts: BTreeMap<String, (BTreeSet<String>, Vec<&Value>)> = BTreeMap::new();
    for operation in operations.iter().filter(|op| op["phase"] == "write-back") {
        let at = operation["projection_at"].as_str().unwrap_or("").to_owned();
        let attempt = attempts.entry(at).or_default();
        match operation["item"].as_str() {
            Some(item) => {
                attempt.0.insert(item.to_owned());
            }
            None => attempt.1.push(operation),
        }
    }
    let attempts: Vec<Value> = attempts
        .into_iter()
        .map(|(at, (items, shared))| {
            json!({"projection_at": at, "items": items.len(), "shared": by_kind(shared)})
        })
        .collect();
    let launch = by_kind(operations.iter().filter(|op| op["phase"] == "launch"));
    let workload = json!({"tasks": 20, "holds": 0, "concurrency": 4});
    record_store_operations(
        "store-operations-per-dispatch",
        &json!({
            "schema_version": 1,
            "budget": "store-operations-per-dispatch",
            "workload": workload,
            "dispatches": dispatches,
            "attempts": attempts,
            "launch": launch,
            "launch_claim": by_kind(launch_claim.iter().copied()),
        }),
    );
    record_store_operations(
        "store-operations-per-settlement",
        &json!({
            "schema_version": 1,
            "budget": "store-operations-per-settlement",
            "workload": workload,
            "settlements": settlements
                .into_iter()
                .take(5)
                .enumerate()
                .map(|(ordinal, (_, settlement))| {
                    let mut settlement = settlement;
                    settlement["ordinal"] = json!(ordinal + 1);
                    settlement
                })
                .collect::<Vec<_>>(),
            "attempts": attempts,
        }),
    );
}

/// What the write-back asked the store for about one node's item, by the moment of the run each
/// operation served: the run's first projection, its dispatch, and its settlement.
struct WriteBackOf<'a> {
    /// When the node was dispatched and settled, as the journal stamps them.
    dispatched: u64,
    settled: u64,
    /// Before its dispatch: the run's first projection, claiming every node queued.
    launch_claim: Vec<&'a Value>,
    /// Its status moved to running, from the snapshot the record of its dispatch is folded into.
    dispatch: Vec<&'a Value>,
    /// Its settlement written back, and anything later projected of it.
    settlement: Vec<&'a Value>,
}

/// Each of `node`'s write-back operations, read off the run's `store-operations.jsonl`, sorted
/// into the moment of the run it served — which is what the per-dispatch and per-settlement
/// budgets count.
///
/// The settlement's are the operations whose attempt projected a snapshot carrying it, as each
/// line says, and never those that merely reached the store after the journal recorded it: an
/// attempt that took the dispatch's snapshot is still writing it when the node settles, and its
/// update lands after the settlement. The run's first projection is the launch's, which the
/// loop waits on before it dispatches anything.
fn write_back_of<'a>(
    world: &World,
    run: &str,
    operations: &'a [Value],
    node: &str,
) -> WriteBackOf<'a> {
    let stamp = |kind: &str| -> u64 {
        let journal = world.events_of(run, kind);
        let event = journal
            .iter()
            .find(|event| event["labels"]["node"] == node)
            .unwrap_or_else(|| panic!("{node} has no {kind}"));
        millis(event["ts"].as_str().expect("an event's stamp"))
    };
    let (dispatched, settled) = (stamp("node-dispatched"), stamp("node-settled"));
    let item_ops = |settlement: bool, from: u64, to: u64| -> Vec<&'a Value> {
        operations
            .iter()
            .filter(|op| op["phase"] == "write-back" && op["item"] == node)
            .filter(|op| (op["settled"] == true) == settlement)
            .filter(|op| (from..to).contains(&op["at_ms"].as_u64().unwrap_or(0)))
            .collect()
    };
    WriteBackOf {
        dispatched,
        settled,
        launch_claim: item_ops(false, 0, dispatched),
        dispatch: item_ops(false, dispatched, u64::MAX),
        settlement: item_ops(true, 0, u64::MAX),
    }
}

/// A dispatch's projection that reaches the store only after its node has settled is still that
/// dispatch's: held at the write-back with `solo` running and unsettled until `solo` has settled,
/// its one task update lands after the settlement, and the settlement's own write-back follows.
/// Each is counted once, against the moment it served — the dispatch one update, the settlement
/// one — which is the ordering that read one settlement as two in the per-settlement budget.
#[test]
fn a_dispatch_projection_landing_after_its_node_settled_is_counted_against_the_dispatch() {
    let projecting = crate::harness::Rendezvous::failpoint();
    let world = World::new("store-operations-late-dispatch")
        .with_env("ONEPIPELINE_TEST_PROJECTION_DISPATCHED_NODE", "solo")
        .with_env(
            "ONEPIPELINE_TEST_PROJECTION_DISPATCHED_GATE",
            &projecting.address(),
        );
    let agent_held = world.rendezvous("solo");
    let name = "late";
    let project = world.plan(name, &plan_of(name, vec![agent("solo", &[])]));
    world.run(&["start", &project, "--detach"]).exited(0);
    // The write-back has taken the snapshot with `solo` running and holds it off the store; the
    // agent is held too, so that snapshot is taken before anything settles.
    let projection = projecting.arrived_within_a_step(&world, "solo's dispatch to be projecting");
    agent_held
        .arrived_within_a_step(&world, "solo's agent to start")
        .release();
    world.until("solo to settle", |world| {
        !world.events_of(name, "node-settled").is_empty()
    });
    projection.release();
    world.until("the run to settle", |world| {
        world.run_file(name, "result.json").is_file()
    });
    assert_eq!(world.run_json(name, "result.json")["state"], "complete");
    world.until("the run's last projection to be recorded", |world| {
        world
            .store_operations(name)
            .iter()
            .any(|operation| operation["operation"] == "project-status-set")
    });
    let operations = world.store_operations(name);
    let written = write_back_of(&world, name, &operations, "solo");
    let updates = |ops: &[&Value]| -> Vec<String> {
        ops.iter()
            .map(|op| op["operation"].as_str().unwrap_or_default().to_owned())
            .collect()
    };
    // The ordering this journey exists for was driven: both of `solo`'s updates — the held
    // dispatch's and the settlement's — reached the store after its settlement was recorded.
    assert_eq!(
        operations
            .iter()
            .filter(|op| op["item"] == "solo")
            .filter(|op| op["at_ms"].as_u64().unwrap_or(0) >= written.settled)
            .count(),
        2,
        "solo's dispatch projection was not held past its settlement: {operations:#?}"
    );
    assert_eq!(
        updates(&written.settlement),
        ["task-update"],
        "the settlement's write-back, counted: {operations:#?}"
    );
    assert_eq!(
        updates(&written.dispatch),
        ["task-update"],
        "the dispatch's write-back, counted: {operations:#?}"
    );
}

/// An RFC 3339 UTC stamp, `YYYY-MM-DDThh:mm:ss.sssZ`, as epoch milliseconds.
fn millis(stamp: &str) -> u64 {
    let field = |range: std::ops::Range<usize>| -> i64 {
        stamp[range]
            .parse()
            .unwrap_or_else(|_| panic!("{stamp} is not an RFC 3339 stamp"))
    };
    let (year, month, day) = (field(0..4), field(5..7), field(8..10));
    let (hour, minute, second, milli) =
        (field(11..13), field(14..16), field(17..19), field(20..23));
    // Howard Hinnant's days_from_civil.
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    let ms = ((days * 86_400 + hour * 3_600 + minute * 60 + second) * 1_000) + milli;
    u64::try_from(ms).expect("after the epoch")
}

/// Epoch milliseconds as the hold's views print an instant: `2026-05-04 11:50:00 UTC`.
fn utc(at_ms: u64) -> String {
    let secs = i64::try_from(at_ms / 1_000).expect("in range");
    let (days, of_day) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    // Howard Hinnant's civil_from_days.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02} {:02}:{:02}:{:02} UTC",
        of_day / 3_600,
        (of_day % 3_600) / 60,
        of_day % 60
    )
}

/// The spike's workload: two tasks, only `changelog` carrying an edge into `vault`, which is
/// configured, declared private, and refusing as `refuse` scripts it — at the shipped minute
/// interval, as a manager meets it.
///
/// At the shipped time scale: the words these journeys hold are the operator's, stating the
/// shipped minute and half hour, and they wait out none of it.
fn spike_world(label: &str) -> (World, String, String) {
    let world = with_private_source(World::new(label).at_shipped_time(), "vault").with_env(
        "ONETASKGRAPH_SOURCES__VAULT__PUBLIC_ALIAS",
        &alias_of("vault"),
    );
    private_item(&world, "vault", "vault-design", "service-fix");
    let name = "vault-edge".to_owned();
    let project = world.plan(
        &name,
        &plan_of(
            &name,
            vec![
                agent("service-fix", &[]),
                edged("changelog", &["service-fix"], "vault", "vault-design"),
            ],
        ),
    );
    (world, name, project)
}

/// The line of a view that starts with `prefix`, without the indentation the view nests it
/// under, so a journey asserts the words whole.
fn line_of<'a>(text: &'a str, prefix: &str) -> &'a str {
    text.lines()
        .map(str::trim)
        .find(|line| line.starts_with(prefix))
        .unwrap_or_else(|| panic!("no line starts {prefix:?} in:\n{text}"))
}

/// The `source-wait` surface `next` hands over for `node` of `run`, with the event view left
/// empty so the surface is what is read.
fn source_wait(world: &World, run: &str, node: &str) -> String {
    world.until("the source wait to be surfaced", |world| {
        world
            .events_of(run, "planner-surface-queued")
            .iter()
            .any(|event| {
                event["payload"]["kind"] == "source-wait" && event["labels"]["node"] == node
            })
    });
    let next = world.run(&["next", run, "--filter", r#"{"include":[{"kind":"none"}]}"#]);
    next.exited(0);
    let answer: Value = serde_json::from_str(next.stdout.trim()).expect("next answers JSON");
    assert_eq!(answer["surface"]["kind"], "source-wait", "{answer}");
    answer["surface"]["message"]
        .as_str()
        .expect("a surface carries its message")
        .to_owned()
}

/// What the spike's views say, as the engine prints them: the launch notice, the held line
/// `status` prints and the `source-wait` surface each name the source, why it could not answer
/// and when it is read again — the provider's reset as a UTC time, or the backoff's next read
/// in seconds — and that nothing times the hold out. A rate-limited hold gives no credential
/// advice. The edge-free task is dispatched, and nothing is surfaced for it.
#[test]
fn the_launch_status_and_source_wait_name_the_source_its_cause_and_its_next_read() {
    let reason = "the source rate-limited the request: the provider's quota for this token is \
                  spent";
    // A provider that gave a reset half an hour out.
    let (world, name, project) = spike_world("store-hold-words-reset");
    rate_limit(&world, "vault", Some(now_ms() + 1_800_000));
    let launched = world.run(&["start", &project, "--detach"]);
    launched.exited(0);
    let retry_at = first_held_for_source(&world, &name, "changelog").expect("changelog is held")
        ["unanswered"][0]["retry_at_ms"]
        .as_u64()
        .expect("the reset is recorded");
    let reset = utc(retry_at);
    let notice = line_of(&launched.stderr, "onepipeline: source 'vault'");
    assert_eq!(
        notice,
        format!(
            "onepipeline: source 'vault', declared private, is rate limited and could not be \
             asked about the tasks whose reads name it, 'changelog': {reason} — the plan \
             loads, and each of those nodes is held, never dispatched; it is read again at \
             {reset}, the reset the provider gave. Nothing times this out."
        )
    );
    assert!(
        !notice.contains("  "),
        "the notice carries a run of spaces: {notice:?}"
    );
    world.until("service-fix to settle", |world| {
        world
            .events_of(&name, "node-settled")
            .iter()
            .any(|event| event["labels"]["node"] == "service-fix")
    });
    let status = world.run(&["status", &name, "--no-providers"]);
    status.exited(0);
    assert_eq!(
        line_of(&status.stdout, "changelog: held"),
        format!(
            "changelog: held — source 'vault', declared private, is rate limited, so it could \
             not be asked what it records of this task: {reason}; it is read again at {reset}, \
             the reset the provider gave; nothing times this out"
        )
    );
    assert_eq!(
        source_wait(&world, &name, "changelog"),
        format!(
            "node 'changelog' is held: source 'vault', declared private, is rate limited, so it \
             could not be asked what it records of this task: {reason}, so it may have a \
             prerequisite this run cannot see. It is read again at {reset}, the reset the \
             provider gave; it dispatches the pass a read of its edges is answered and finds \
             nothing missing. Nothing times this out and nothing will fail the node; or stop \
             the run."
        )
    );
    assert!(
        world
            .events_of(&name, "planner-surface-queued")
            .iter()
            .all(|event| event["labels"]["node"] != "service-fix"
                || event["payload"]["kind"] != "source-wait"),
        "the edge-free task's wait was surfaced"
    );
    world.run(&["stop", &name]).exited(0);

    // A provider that gave no reset: the backoff's next read, in seconds.
    let (world, name, project) = spike_world("store-hold-words-backoff");
    rate_limit(&world, "vault", None);
    let launched = world.run(&["start", &project, "--detach"]);
    launched.exited(0);
    let backoff = "no reset time was given, so it is read again in 60s, the wait doubling each \
                   time it still does not answer, up to 1800s (30 poll intervals)";
    assert_eq!(
        line_of(&launched.stderr, "onepipeline: source 'vault'"),
        format!(
            "onepipeline: source 'vault', declared private, is rate limited and could not be \
             asked about the tasks whose reads name it, 'changelog': {reason} — the plan \
             loads, and each of those nodes is held, never dispatched; {backoff}. Nothing times \
             this out."
        )
    );
    let message = source_wait(&world, &name, "changelog");
    assert_eq!(
        message,
        format!(
            "node 'changelog' is held: source 'vault', declared private, is rate limited, so it \
             could not be asked what it records of this task: {reason}, so it may have a \
             prerequisite this run cannot see. No reset time was given, so it is read again in \
             60s, the wait doubling each time it still does not answer, up to 1800s (30 poll \
             intervals); it dispatches the pass a read of its edges is answered and finds \
             nothing missing. Nothing times this out and nothing will fail the node; or stop \
             the run."
        )
    );
    assert!(!message.contains("credential"), "{message}");
    // The driver's first read of the hold, an interval after it took it up, as it recorded it.
    let next_read = source_schedule(&world, &name, "vault")["next_read_ms"]
        .as_u64()
        .expect("the driver recorded the source's next read");
    let status = world.run(&["status", &name, "--no-providers"]);
    status.exited(0);
    assert_eq!(
        line_of(&status.stdout, "changelog: held"),
        format!(
            "changelog: held — source 'vault', declared private, is rate limited, so it could \
             not be asked what it records of this task: {reason}; no reset time was given, so it \
             is read again at {}, 60s after it last did not answer, the wait doubling each time \
             it still does not answer, up to 1800s (30 poll intervals); nothing times this out",
            utc(next_read)
        )
    );
    world.until("service-fix to be dispatched", |world| {
        dispatched(world, &name)
            .iter()
            .any(|node| node == "service-fix")
    });
    world.run(&["stop", &name]).exited(0);

    // A refused credential is remedied with the credential.
    let (world, name, project) = spike_world("store-hold-words-auth");
    world.script(
        "vault.get_task.refuse",
        &json!({"kind": "auth", "message": "VAULT_TOKEN is missing or empty"}).to_string(),
    );
    world.run(&["start", &project, "--detach"]).exited(0);
    assert_eq!(
        source_wait(&world, &name, "changelog"),
        "node 'changelog' is held: source 'vault', declared private, could not authenticate, so \
         it could not be asked what it records of this task: authentication for this source \
         failed: VAULT_TOKEN is missing or empty, so it may have a prerequisite this run cannot \
         see. Supply the credential 'vault' needs in the secrets file the store reads, or \
         correct its configuration — both are read again for every read, while a variable \
         exported now never reaches a driver already running. It is read again in 60s, the \
         wait doubling each time it still does not answer, up to 1800s (30 poll intervals); it \
         dispatches the pass a read of its edges is answered and finds nothing missing. Nothing \
         times this out and nothing will fail the node; or stop the run."
    );
    world.run(&["stop", &name]).exited(0);
}

/// A run a build before the hold's cause recorded — checked in at
/// `tests/recorded/run-root/source-hold-before-cause`, exactly as that build wrote it, its
/// `source` entries carrying no `cause` and no `retry_at_ms` — reads as it did: `status` names
/// the node it held, in the words it said then.
#[test]
fn a_hold_journalled_before_its_cause_reads_as_it_did() {
    let world = World::new("store-hold-recorded");
    let run = "source-hold-before-cause";
    let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/recorded/run-root")
        .join(run);
    let dir = world.runs.join(run);
    std::fs::create_dir_all(&dir).expect("the run's directory");
    for file in ["launch.json", "plan.json", "events.jsonl", "summary.json"] {
        std::fs::copy(fixture.join(file), dir.join(file)).expect("a recorded file copies");
    }
    assert!(
        world
            .events_of(run, "node-held")
            .iter()
            .flat_map(|event| event["payload"]["reasons"]
                .as_array()
                .cloned()
                .unwrap_or_default())
            .filter(|reason| reason["kind"] == "source")
            .flat_map(|reason| reason["unanswered"].as_array().cloned().unwrap_or_default())
            .all(|unasked| unasked.get("cause").is_none() && unasked.get("retry_at_ms").is_none()),
        "the fixture is not a record written before the hold's cause"
    );
    let status = world.run(&["status", run, "--no-providers"]);
    status.exited(0);
    assert_eq!(
        line_of(&status.stdout, "design: held"),
        "design: held — source 'vault', declared private, could not be asked what it records \
         of its task: authentication for this source failed: VAULT_TOKEN is missing or empty"
    );
}

/// A run whose store-operation telemetry cannot be written runs as it would: what it asks the
/// store for is still asked and answered, and the settlement it writes back lands — the count
/// is telemetry, and never fails what it counts.
#[test]
fn a_run_whose_store_operations_cannot_be_recorded_runs_and_writes_back_as_it_would() {
    let world = World::new("store-operations-unrecorded");
    world.script("design.wait", "hold");
    let name = "unrecorded";
    let project = world.plan(name, &plan_of(name, vec![agent("design", &[])]));
    world.run(&["start", &project, "--detach"]).exited(0);
    world.until("design to be dispatched", |world| {
        dispatched(world, name).iter().any(|node| node == "design")
    });
    // llmlint: ignore-block[tests_mirror_real_usage] what a user meets here is a run directory whose telemetry file cannot be appended — a full disk, a permission change, a file locked away — and no interface of this crate makes one; a directory in its place is the portable way to put the real binary in that state, and everything after it — the dispatch, the settlement, its write-back — is the real binary's, asserted from what it wrote.
    // The file's name taken by a directory, which no append opens.
    // Taken until it holds: the live run appends by creating the file, so an append between
    // the removal and the directory puts the file back first.
    let telemetry = world.run_file(name, "store-operations.jsonl");
    world.until("a directory where the telemetry goes", |_| {
        let _ = std::fs::remove_file(&telemetry);
        std::fs::create_dir_all(&telemetry).is_ok()
    });
    // llmlint: ignore-end[tests_mirror_real_usage]
    world.release("design.go");
    world.until("the run to settle", |world| {
        world.run_file(name, "result.json").is_file()
    });
    assert_eq!(world.run_json(name, "result.json")["state"], "complete");
    assert!(telemetry.is_dir(), "a line was written over the directory");
    world.until("the settlement to be written back", |world| {
        std::fs::read_to_string(world.run_file(name, "writeback-projections.jsonl")).is_ok_and(
            |records| {
                records.lines().any(|line| {
                    serde_json::from_str::<Value>(line).is_ok_and(|record| {
                        record["outcome"] == "projected"
                            && record["updated_fields"]["status"].as_u64().is_some()
                            && record["items"] == json!(["design"])
                    })
                })
            },
        )
    });
}

/// The world, plan and project of `run`: a node `design`, and each of `held` edged into the
/// item `<source>-design` of each private source it names, each declared a tracker here.
fn held_world(world: World, run: &str, held: &[(&str, &[&str])]) -> (World, String) {
    let mut sources: Vec<&str> = held.iter().flat_map(|(_, on)| on.iter().copied()).collect();
    sources.sort_unstable();
    sources.dedup();
    let world = sources
        .iter()
        .fold(world, |world, source| with_tracker(world, source));
    for source in &sources {
        private_item(&world, source, &format!("{source}-design"), "design");
    }
    let mut nodes = vec![agent("design", &[])];
    for (id, on) in held {
        let mut node = agent(id, &["design"]);
        node["opaque_deps"] = on
            .iter()
            .map(|source| json!({"designator": designator_of(source), "id": format!("{source}-design")}))
            .collect();
        nodes.push(node);
    }
    let project = world.plan(run, &plan_of(run, nodes));
    (world, project)
}

/// The world, plan and project of a node `joint` edged into the private sources `vault` and
/// `archive` both.
fn joint_world(label: &str) -> (World, String) {
    held_world(
        World::new(label).on_journey_clock(),
        "joint",
        &[("joint", &["vault", "archive"])],
    )
}

/// The instants `run` re-read `node`'s dependencies at.
fn node_rereads(world: &World, run: &str, node: &str) -> Vec<u64> {
    world
        .store_operations(run)
        .into_iter()
        .filter(|operation| {
            operation["phase"] == "re-read"
                && operation["node"] == node
                && operation["operation"] == "task-dependencies"
        })
        .filter_map(|operation| operation["at_ms"].as_u64())
        .collect()
}

/// The reset `node`'s launch hold recorded for `source`.
fn reset_of(world: &World, run: &str, node: &str, source: &str) -> u64 {
    let held = first_held_for_source(world, run, node).expect("the node is held");
    held["unanswered"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|unasked| unasked["source"] == source)
        .and_then(|unasked| unasked["retry_at_ms"].as_u64())
        .unwrap_or_else(|| panic!("{source} named no reset: {held}"))
}

// llmlint: ignore-block[expensive_tests_stay_behind_their_own_edge] what these four wait on
// is the re-read schedule itself — a provider's reset served in full, and backoffs that grow.
// Three move a journey's clock to each read the driver schedules; the fourth, reading a node
// beside one waiting out a reset, still sits two one-second backoffs out. The task this change belongs
// to places the hold journeys here, in `tests/e2e/store.rs` under `onepipeline-e2e`, beside the
// hold journeys they extend; they drive the compiled binary against the store double exactly as
// those do, so a project of their own would declare the same dependency and skip nothing.
/// A node held on a private source waiting out its provider's reset and on one backing off is
/// read again at that reset alone: the store reads every edge of a task in one operation, so
/// the backing-off source's schedule cannot ask the node without asking the other before its
/// reset. Neither is asked between the launch and the reset, and the read at the reset asks
/// each once.
#[test]
fn a_node_held_on_a_reset_and_a_backoff_is_read_again_at_the_reset_alone() {
    let (world, project) = joint_world("store-hold-joint");
    let name = "joint";
    let clock = world.clock();
    rate_limit(&world, "vault", Some(clock.now_ms() + 15_000));
    rate_limit(&world, "archive", None);
    world.run(&["start", &project, "--detach"]).exited(0);
    let held = first_held_for_source(&world, name, "joint").expect("joint is held");
    let sources: Vec<&str> = held["unanswered"]
        .as_array()
        .expect("a source hold names its sources")
        .iter()
        .filter_map(|unasked| unasked["source"].as_str())
        .collect();
    assert_eq!(sources, ["archive", "vault"], "{held}");
    let retry_at = held["unanswered"][1]["retry_at_ms"]
        .as_u64()
        .unwrap_or_else(|| panic!("vault named no reset: {held}"));
    assert_eq!(held["unanswered"][0].get("retry_at_ms"), None, "{held}");

    // archive's backoff falls due inside vault's reset, and the schedule puts it off to the
    // reset: the clock is moved to each read the driver scheduled, and joint is read at the
    // reset alone.
    let recorded = read_on_schedule(&world, name, |world| {
        passes_over(world, name, "archive").len() >= 2
    });
    assert!(
        schedules_of(&recorded, "archive")
            .iter()
            .any(|due| due["next_read_ms"] == json!(retry_at + 1_000)),
        "archive's read was never put off to vault's reset: {recorded:?}"
    );
    let passes = passes_over(&world, name, "archive");
    assert!(
        passes[0] >= retry_at + 1_000,
        "joint was read again at {}, inside vault's reset {retry_at}, on archive's backoff",
        passes[0]
    );
    for source in ["archive", "vault"] {
        let reads = item_reads(&world, source);
        assert_eq!(
            reads.iter().filter(|at| **at < retry_at + 1_000).count(),
            1,
            "{source} was asked other than once — at the launch — before the reset: {reads:?}"
        );
        assert_eq!(
            reads
                .iter()
                .filter(|at| (passes[0]..passes[1]).contains(*at))
                .count(),
            1,
            "the read at the reset asked {source} other than once: {reads:?}"
        );
    }
    world.unscript("vault.get_task.rate-limited");
    world.unscript("archive.get_task.rate-limited");
    read_on_schedule(&world, name, |world| {
        world.run_file(name, "result.json").is_file()
    });
    assert_eq!(world.run_json(name, "result.json")["state"], "complete");
}

/// Two private sources holding one node, both backing off with no reset named, are each read
/// on their own schedule: a source that starts refusing after the other's backoff has grown
/// has the node read again one interval later, not when the other's longer wait ends.
#[test]
fn nodes_held_on_two_sources_backing_off_are_read_on_each_ones_own_schedule() {
    let (world, project) = joint_world("store-hold-backoffs");
    let name = "joint";
    rate_limit(&world, "vault", None);
    world.run(&["start", &project, "--detach"]).exited(0);
    let held = first_held_for_source(&world, name, "joint").expect("joint is held");
    assert_eq!(held["unanswered"][0]["source"], "vault", "{held}");
    assert_eq!(
        held["unanswered"].as_array().map(Vec::len),
        Some(1),
        "{held}"
    );
    // vault's backoff grows past one interval: 1, 2, 4 seconds.
    read_on_schedule(&world, name, |world| {
        passes_over(world, name, "vault").len() >= 3
    });
    rate_limit(&world, "archive", None);
    let recorded = read_on_schedule(&world, name, |world| {
        !passes_over(world, name, "archive").is_empty()
    });
    // The pass that met archive's first refusal scheduled it its own first interval, ahead of
    // vault's doubled wait, and archive was read again at that read rather than at vault's.
    let both = recorded
        .iter()
        .rfind(|schedule| !schedule["archive"].is_null())
        .unwrap_or_else(|| panic!("archive was never scheduled: {recorded:?}"));
    assert_eq!(both["archive"]["wait_seconds"], 1, "{both}");
    let (archive_due, vault_due) = (
        both["archive"]["next_read_ms"]
            .as_u64()
            .expect("a next read"),
        both["vault"]["next_read_ms"].as_u64().expect("a next read"),
    );
    assert!(
        both["vault"]["wait_seconds"].as_u64() > Some(1) && archive_due < vault_due,
        "archive was not scheduled on its own first interval ahead of vault's doubled \
         backoff: {both}"
    );
    let archive = passes_over(&world, name, "archive")[0];
    assert!(
        (archive_due..vault_due).contains(&archive),
        "archive was read again at {archive}, not at its own read {archive_due} ahead of \
         vault's at {vault_due}"
    );
    world.unscript("vault.get_task.rate-limited");
    world.unscript("archive.get_task.rate-limited");
    read_on_schedule(&world, name, |world| {
        world.run_file(name, "result.json").is_file()
    });
    assert_eq!(world.run_json(name, "result.json")["state"], "complete");
}

/// A backing-off source whose every node also waits out another source's reset is read with
/// them at the earliest of those resets, and a node waiting out two resets is read at the
/// later: neither reset source is asked before its own reset.
#[test]
fn a_source_held_behind_resets_is_read_at_the_earliest_and_each_node_at_its_latest() {
    let run = "resets";
    let (world, project) = held_world(
        World::new("store-hold-resets").on_journey_clock(),
        run,
        &[
            ("beta", &["archive", "vault"]),
            ("gamma", &["archive", "vault", "ledger"]),
        ],
    );
    let clock = world.clock();
    rate_limit(&world, "archive", None);
    rate_limit(&world, "vault", Some(clock.now_ms() + 12_000));
    rate_limit(&world, "ledger", Some(clock.now_ms() + 24_000));
    world.run(&["start", &project, "--detach"]).exited(0);
    // Each node's launch read met vault's refusal at its own instant, so the two record the one
    // reset a few milliseconds apart; the driver schedules it by one of them.
    let (beta_vault, gamma_vault) = (
        reset_of(&world, run, "beta", "vault"),
        reset_of(&world, run, "gamma", "vault"),
    );
    let vault = beta_vault.min(gamma_vault);
    let vault_put_off = vault + 1_000..=beta_vault.max(gamma_vault) + 1_000;
    let ledger = reset_of(&world, run, "gamma", "ledger");
    let at_launch = item_reads(&world, "ledger").len();
    // archive falls due on its backoff with both its nodes waiting out a reset, and is put off
    // to the earlier of them, vault's — what `status` then says of its next read. The clock is
    // moved to each read the driver schedules, until gamma's.
    let recorded = read_on_schedule(&world, run, |world| {
        !node_rereads(world, run, "gamma").is_empty()
    });
    let put_off = schedules_of(&recorded, "archive")
        .iter()
        .filter_map(|due| due["next_read_ms"].as_u64())
        .find(|at| *at > vault);
    assert!(
        put_off.is_some_and(|at| vault_put_off.contains(&at)),
        "archive was put off to {put_off:?}, not a second after vault's reset {vault_put_off:?} \
         (ledger's is {ledger})"
    );
    let beta = node_rereads(&world, run, "beta")[0];
    let gamma = node_rereads(&world, run, "gamma")[0];
    assert!(
        (vault + 1_000..ledger).contains(&beta),
        "beta was read again at {beta}, not between vault's reset {vault} and ledger's {ledger}"
    );
    assert!(
        gamma >= ledger + 1_000,
        "gamma was read again at {gamma}, inside ledger's reset {ledger}"
    );
    let ledger_reads = item_reads(&world, "ledger");
    assert_eq!(
        ledger_reads
            .iter()
            .filter(|at| **at < ledger + 1_000)
            .count(),
        at_launch,
        "ledger was asked between the launch and its reset: {ledger_reads:?}"
    );
    for source in ["archive", "vault", "ledger"] {
        world.unscript(&format!("{source}.get_task.rate-limited"));
    }
    read_on_schedule(&world, run, |world| {
        world.run_file(run, "result.json").is_file()
    });
    assert_eq!(world.run_json(run, "result.json")["state"], "complete");
}

/// A backing-off source holding one node it can read and one that waits out another source's
/// reset reads the first on its own schedule: the waiting node neither postpones it nor is
/// read, so the source waiting out its reset is asked nothing.
#[test]
fn a_source_shared_with_a_node_waiting_out_a_reset_reads_its_other_node_on_schedule() {
    let run = "shared";
    let (world, project) = held_world(
        World::new("store-hold-shared"),
        run,
        &[("alpha", &["archive"]), ("beta", &["archive", "vault"])],
    );
    rate_limit(&world, "archive", None);
    rate_limit(&world, "vault", Some(now_ms() + 600_000));
    world.run(&["start", &project, "--detach"]).exited(0);
    let vault = reset_of(&world, run, "beta", "vault");
    let at_launch = item_reads(&world, "vault").len();
    // What the driver records of archive's next read, sampled while it reads alpha: never put
    // off to the reset beta waits out.
    let mut recorded: Vec<Value> = Vec::new();
    world.until_within(
        Duration::from_secs(30),
        "alpha to be read again twice",
        |world| {
            recorded.push(source_schedule(world, run, "archive")["next_read_ms"].clone());
            node_rereads(world, run, "alpha").len() >= 2
        },
    );
    assert!(
        !recorded.contains(&json!(vault + 1_000)),
        "archive was put off to vault's reset: {recorded:?}"
    );
    assert!(node_rereads(&world, run, "alpha")[0] < vault);
    assert_eq!(node_rereads(&world, run, "beta"), Vec::<u64>::new());
    assert_eq!(
        item_reads(&world, "vault").len(),
        at_launch,
        "vault was asked before its reset"
    );
    world.run(&["stop", run]).exited(0);
}

// llmlint: ignore-end[expensive_tests_stay_behind_their_own_edge]

/// A private source that cannot be reached holds the node edged into it saying so, and asks
/// for it to be reachable — no credential, no wait — and the node is released once it is.
#[test]
fn a_source_that_cannot_be_reached_is_said_so_and_its_node_released_once_it_is() {
    let world = with_tracker(World::new("store-hold-unreached"), "vault");
    private_item(&world, "vault", "vault-design", "design");
    let name = "unreached";
    let project = world.plan(
        name,
        &plan_of(
            name,
            vec![
                agent("design", &[]),
                edged("changelog", &["design"], "vault", "vault-design"),
            ],
        ),
    );
    world.script(
        "vault.get_task.refuse",
        &json!({"kind": "unavailable", "message": "connection refused"}).to_string(),
    );
    world.run(&["start", &project, "--detach"]).exited(0);
    let held = first_held_for_source(&world, name, "changelog").expect("changelog is held");
    assert_eq!(held["unanswered"][0]["cause"], "unavailable", "{held}");
    let message = source_wait(&world, name, "changelog");
    assert!(
        message.starts_with(
            "node 'changelog' is held: source 'vault', declared private, could not be reached, \
             so it could not be asked what it records of this task: the source could not be \
             reached: connection refused, so it may have a prerequisite this run cannot see. \
             Check that 'vault' can be reached, or correct its configuration. It is read again \
             in 1s,"
        ) && message
            .ends_with("Nothing times this out and nothing will fail the node; or stop the run."),
        "{message}"
    );
    assert!(!message.contains("credential"), "{message}");
    world.unscript("vault.get_task.refuse");
    world.until("the run to settle", |world| {
        world.run_file(name, "result.json").is_file()
    });
    assert_eq!(world.run_json(name, "result.json")["state"], "complete");
    // The run is over and its driver ends of itself — which is when a profiled driver writes
    // the `wait:source-poll` span that
    // `profiling::a_profiled_journeys_waits_are_recorded_under_what_they_waited_on` reads;
    // `result.json` is written before that, and teardown would otherwise end the driver first.
    world.until_driver_exited(name);
}

/// An opaque edge recorded under a designator no source configured here is holds its node on
/// that tracker, `unconfigured`, naming it by its designator and asking that it be configured;
/// once a configuration layer declares a source as that tracker, the next read resolves the
/// edge through it and the node is released — with no relaunch.
#[test]
fn an_edge_into_a_tracker_configured_nowhere_holds_its_node_until_it_is_configured() {
    let world = with_private_source(
        with_tracker(World::new("store-hold-unconfigured"), "vault"),
        "elsewhere",
    );
    private_item(&world, "elsewhere", "elsewhere-design", "design");
    let name = "unconfigured";
    let project = world.plan(
        name,
        &plan_of(
            name,
            vec![
                agent("design", &[]),
                edged("changelog", &["design"], "elsewhere", "elsewhere-design"),
            ],
        ),
    );
    world.run(&["start", &project, "--detach"]).exited(0);
    let held = first_held_for_source(&world, name, "changelog").expect("changelog is held");
    let designator = designator_of("elsewhere");
    assert_eq!(
        held["unanswered"],
        json!([{
            "source": designator,
            "reason": "not configured on this host",
            "cause": "unconfigured",
        }]),
        "{held}"
    );
    let message = source_wait(&world, name, "changelog");
    assert!(
        message.starts_with(&format!(
            "node 'changelog' is held: tracker '{designator}', which no source configured here \
             is, could not be asked about the item this task's edge names there: not configured \
             on this host, so it may have a prerequisite this run cannot see. Configure the \
             tracker '{designator}' names on this host"
        )),
        "{message}"
    );
    assert_eq!(received(&world, "elsewhere"), Vec::<Value>::new());

    // The host's user layer declares `elsewhere` as that tracker.
    let layer = world
        .root
        .join("xdg")
        .join("onetaskgraph")
        .join("config.yaml");
    std::fs::create_dir_all(layer.parent().expect("a directory")).expect("the user layer's home");
    std::fs::write(
        &layer,
        format!(
            "sources:\n  elsewhere:\n    public_alias: \"{}\"\n",
            alias_of("elsewhere")
        ),
    )
    .expect("a user layer naming the tracker");
    world.until_within(Duration::from_secs(30), "the run to settle", |world| {
        world.run_file(name, "result.json").is_file()
    });
    assert_eq!(world.run_json(name, "result.json")["state"], "complete");
    assert!(
        !item_reads(&world, "elsewhere").is_empty(),
        "the resolved edge was never read through the source it names"
    );
}

/// A schedule the driver cannot keep beside the record changes nothing about the hold: while
/// its file cannot be written or read, the driver goes on reading the source again on its
/// backoff and `status` says the backoff's first interval; once the file can be written again,
/// the driver writes the schedule it holds and `status` names the next read.
#[test]
fn a_schedule_that_cannot_be_kept_beside_the_record_leaves_the_hold_and_its_reads_as_they_were() {
    let world = with_tracker(World::new("store-hold-unkept"), "vault");
    private_item(&world, "vault", "vault-design", "design");
    let name = "unkept";
    let project = world.plan(
        name,
        &plan_of(
            name,
            vec![
                agent("design", &[]),
                edged("changelog", &["design"], "vault", "vault-design"),
            ],
        ),
    );
    rate_limit(&world, "vault", None);
    world.run(&["start", &project, "--detach"]).exited(0);
    world.until("the driver to record the schedule", |world| {
        source_schedule(world, name, "vault").is_object()
    });
    // llmlint: ignore[tests_mirror_real_usage] what a user meets here is a run directory whose schedule file can be neither written nor read — a full disk, a permission change — and no interface of this crate makes one; a directory in its place is the portable way to put the real driver in that state, and its re-reads and `status` after it, and once the file is freed, are the real binary's.
    // The file's name taken by a directory: nothing can write it, nor read it as a file.
    let file = world.run_file(name, "source-schedule.json");
    std::fs::remove_file(&file).expect("the schedule is removed");
    std::fs::create_dir(&file).expect("a directory where the schedule goes");
    let before = passes_over(&world, name, "vault").len();
    world.until_within(Duration::from_secs(30), "two more re-reads", |world| {
        passes_over(world, name, "vault").len() >= before + 2
    });
    assert!(file.is_dir(), "the schedule was written over the directory");
    let status = world.run(&["status", name, "--no-providers"]);
    status.exited(0);
    assert!(
        line_of(&status.stdout, "changelog: held")
            .contains("no reset time was given, so it is read again on a backoff starting at 1s,"),
        "{}",
        status.stdout
    );
    // Freed, the next change of schedule is written, and status names the read it schedules.
    std::fs::remove_dir(&file).expect("the directory is removed");
    world.until_within(
        Duration::from_secs(30),
        "the schedule to be written again",
        |world| source_schedule(world, name, "vault").is_object(),
    );
    // Read around the status call, so a pass rescheduling the source meanwhile is not taken
    // for status naming another read than the one the driver recorded.
    let (held, next_read) = loop {
        let before = source_schedule(&world, name, "vault");
        let status = world.run(&["status", name, "--no-providers"]);
        status.exited(0);
        if source_schedule(&world, name, "vault") == before {
            let next_read = before["next_read_ms"].as_u64().expect("a next read");
            break (
                line_of(&status.stdout, "changelog: held").to_owned(),
                next_read,
            );
        }
    };
    assert!(
        held.contains(&format!("so it is read again at {},", utc(next_read))),
        "{held}"
    );
    world.run(&["stop", name]).exited(0);
}

/// Write-back owns exactly what the plan document declares, and preserves everything the
/// plan does not model. Drive that rule through the installed CLI and a real local-md
/// store: a settlement must arrive without renaming the project, without changing a
/// present project body or an absent one, and without dropping a label from the project or
/// from any task in it.
///
/// The destination here is deliberately one where a project's **title is not its native
/// identifier**. On a store where those two coincide, writing the identifier as the title
/// is byte-identical to preserving it, and no assertion could tell a right answer from a
/// wrong one — which is how the rename shipped.
#[test]
fn settlement_preserves_everything_the_plan_does_not_declare() {
    let world = World::new("store-project-content");
    for (name, body) in [
        ("project-with-content", "A person's project description.\n"),
        ("project-without-content", "\n"),
    ] {
        let project = world.plan(
            name,
            &plan_of(name, vec![crate::harness::agent("work", &[])]),
        );
        // The title a person gave the board, which is not the identifier the store holds
        // it under and is not derivable from it.
        let titled = format!("Ship {name}, as a person titled it");
        let identifier = crate::harness::project_id(name);
        let path = world
            .store()
            .join("projects")
            .join(format!("{identifier}.md"));
        amend(&path, |front| {
            front.insert("title".to_owned(), json!(titled));
            front.insert("labels".to_owned(), json!(["planning", "q3"]));
            front
                .get_mut("metadata")
                .and_then(Value::as_object_mut)
                .expect("the fixture's project metadata")
                .insert("authored.note".to_owned(), json!("keep this value"));
        });
        let written = std::fs::read_to_string(&path).expect("the authored project document");
        let (front, _) = written
            .strip_prefix("---\n")
            .and_then(|rest| rest.split_once("---\n"))
            .expect("the fixture's front matter delimiters");
        std::fs::write(&path, format!("---\n{front}---\n{body}"))
            .expect("the project body is authored");
        let authored_document = std::fs::read_to_string(&path).expect("the authored document");
        // And a label on the plan's own task, which is the label an operator adds to one
        // issue and which a projection that wrote none would silently delete.
        let task = world
            .store()
            .join("tasks")
            .join(&identifier)
            .join("000-work.md");
        amend(&task, |front| {
            front.insert("labels".to_owned(), json!(["needs-review"]));
        });

        let before = world.store_project(&project)["items"][0]["item"].clone();
        let labels_before = world.store_task_labels(&project);
        let tasks_before = preserved_tasks(&world, &project);
        assert_eq!(
            before["title"], titled,
            "the fixture did not author a title of its own for {project}"
        );
        assert_ne!(
            before["title"], name,
            "the fixture's title is the project's own identifier, which proves nothing"
        );
        assert_eq!(
            before["labels"],
            json!([
                {"id": "planning", "name": "planning", "color": null},
                {"id": "q3", "name": "q3", "color": null},
            ]),
            "the fixture did not author the project's labels for {project}"
        );
        assert_eq!(
            labels_before,
            std::collections::BTreeMap::from([(
                "work".to_owned(),
                json!([{"id": "needs-review", "name": "needs-review", "color": null}])
            )]),
            "the fixture did not author the task's labels for {project}"
        );

        world.run(&["start", &project, "--attach"]).settled();
        world.until_store("the settlement to reach the project", |world| {
            world
                .store_tasks(&project)
                .iter()
                .any(|task| task["item"]["metadata"]["onepipeline.settlement"].is_object())
        });

        let after = world.store_project(&project)["items"][0]["item"].clone();
        assert_eq!(
            after["title"], before["title"],
            "settlement renamed the project for {project}"
        );
        assert_eq!(
            after["labels"], before["labels"],
            "settlement changed the project's labels for {project}"
        );
        assert_eq!(
            world.store_task_labels(&project),
            labels_before,
            "settlement changed a task's labels for {project}"
        );
        assert_eq!(
            after["content"], before["content"],
            "settlement changed authored content for {project}"
        );
        // The complement, as one value: everything the writer does not own, held against
        // what the destination held before it wrote. "Did the new thing arrive?" and "did
        // anything else leave?" are different questions, and a field-by-field presence
        // assertion only ever asked the first.
        assert_eq!(
            preserved(&after),
            preserved(&before),
            "settlement changed something the plan does not declare for {project}"
        );
        assert_eq!(
            preserved_tasks(&world, &project),
            tasks_before,
            "settlement changed something a task's plan does not declare for {project}"
        );
        // And that assertion has teeth: a destination one unowned field lighter has to
        // fail it, or it could never have failed on a deletion.
        assert_ne!(
            preserved(&after),
            preserved(&without(&before, "authored.note")),
            "the complement assertion cannot fail on a deleted field, so it proves nothing"
        );
        let settled_document =
            std::fs::read_to_string(&path).expect("the settled project document");
        let authored_body = authored_document
            .split_once("\n---\n")
            .expect("the authored front matter closes")
            .1;
        let settled_body = settled_document
            .split_once("\n---\n")
            .expect("the settled front matter closes")
            .1;
        assert_eq!(
            settled_body, authored_body,
            "settlement changed the source document body for {project}"
        );
    }
}

/// A destination that **refuses** a write whose labels differ from the ones it holds still
/// accepts this projection, run after run.
///
/// That refusal is the shipped `github-projects` rule — *"GitHub issue labels differ from
/// the labels being written"* — and it is why a dropped label is a defect rather than an
/// untidiness: an operator who puts one label on a plan's issue would otherwise stop every
/// later settlement from ever reaching that board, silently, because a failed projection
/// reaches only the driver's own log.
///
/// Nothing offline can reach GitHub, so the destination here is a **real** `onetaskgraph`
/// source carrying that rule: `label-strict-source` speaks the product's own stdio plugin
/// protocol, serves every read and write out of the real `local-md` plugin — hosted in its
/// own process, by the `onetaskgraph-core` reference host it links — and adds the refusal.
/// The run drives it as its plan's own project, so the projection this build produces is
/// the one that destination judges — and the only executable this chain resolves is the
/// one cargo built for this suite.
#[test]
fn a_label_strict_destination_accepts_the_settlement_projection() {
    let world = World::new("store-writeback-label-strict");
    let store = world.store();
    let world = world
        .with_env("ONETASKGRAPH_SOURCES__STRICT__PLUGIN", "subprocess")
        .with_env(
            "ONETASKGRAPH_SOURCES__STRICT__CONFIG__COMMAND",
            &double("label-strict-source").to_string_lossy(),
        )
        .with_env(
            "ONETASKGRAPH_SOURCES__STRICT__CONFIG__SETTINGS__ROOT",
            &store.to_string_lossy(),
        );

    let name = "label-strict";
    world.plan(
        name,
        &plan_of(
            name,
            vec![
                crate::harness::agent("work", &[]),
                crate::harness::agent("later", &["work"]),
            ],
        ),
    );
    label(
        &world
            .store()
            .join("projects")
            .join(format!("{}.md", crate::harness::project_id(name))),
        &["roadmap"],
    );
    for file in ["000-work.md", "001-later.md"] {
        label(
            &world
                .store()
                .join("tasks")
                .join(crate::harness::project_id(name))
                .join(file),
            &["needs-review"],
        );
    }
    // The same folder of Markdown, reached through the strict destination rather than
    // directly, which is the project this run launches from.
    let project = format!("strict:{}", crate::harness::project_id(name));
    let before = world.store_project(&project)["items"][0]["item"].clone();
    let labels_before = world.store_task_labels(&project);
    assert_eq!(
        labels_before.len(),
        2,
        "the strict destination did not serve the plan's own tasks"
    );

    // Detached, so the projection's own reports are on the driver's log where this
    // journey can read them — which is exactly where a refusal would have gone unread.
    world.run(&["start", &project, "--detach"]).exited(0);
    world.until("the run to settle", |world| {
        world.run_file(name, "result.json").is_file()
    });
    world.until_store(
        "both settlements to reach the strict destination",
        |world| {
            let tasks = world.store_tasks(&project);
            tasks.len() == 2
                && tasks
                    .iter()
                    .all(|task| task["item"]["metadata"]["onepipeline.settlement"].is_object())
        },
    );

    // The destination never refused, so the run's own log carries no projection failure at
    // all — the failure mode this journey exists for is a projection that stops arriving.
    let log = std::fs::read_to_string(world.run_file(name, "driver.log"))
        .expect("the driver log is readable");
    assert!(
        !log.contains("onetaskgraph write-back failed"),
        "the strict destination refused a projection: {log}"
    );
    let after = world.store_project(&project)["items"][0]["item"].clone();
    assert_eq!(
        after["labels"], before["labels"],
        "settlement changed the strict destination project's labels"
    );
    assert_eq!(
        after["title"], before["title"],
        "settlement renamed the strict destination project"
    );
    assert_eq!(
        world.store_task_labels(&project),
        labels_before,
        "settlement changed a strict destination task's labels"
    );

    // And the acceptance above means something only if this destination would have
    // refused. A projection of the shape this build used to write — the same project, onto
    // the same destination item, carrying no labels — is one an operator can state as a
    // project of their own and copy across with the shipped verb, and this destination
    // refuses it.
    let dropped = world.root.join("a-projection-that-dropped-them");
    std::fs::create_dir_all(dropped.join("projects")).expect("a folder for the projection");
    std::fs::write(
        dropped.join("projects").join("board.md"),
        format!("---\ntitle: {name}\nmetadata:\n  onetaskgraph.origin: {project}\n---\n"),
    )
    .expect("the projection is authored");
    let root = dropped.to_string_lossy().into_owned();
    let refused = world.store_call_with(
        &[
            ("ONETASKGRAPH_SOURCES__A_PROJECTION__PLUGIN", "local-md"),
            ("ONETASKGRAPH_SOURCES__A_PROJECTION__CONFIG__ROOT", &root),
        ],
        |engine| async move {
            engine
                .copy(&onetaskgraph_core::CopyRequest {
                    items: onetaskgraph_core::CopyItems::new(vec![crate::harness::global(
                        "a-projection:board",
                    )])
                    .expect("one item"),
                    scope: onetaskgraph_core::CopyScope::Projects {
                        tasks: false,
                        documents: false,
                    },
                    destination: onetaskgraph_plugin_api::SourceName::new("strict")
                        .expect("a source name"),
                    status_policy: onetaskgraph_core::StatusPolicy::Source,
                    target_task: None,
                    into: None,
                    match_by: None,
                    recreate: false,
                    create: false,
                    dry_run: false,
                    comments: false,
                    no_link: false,
                    expect: None,
                    statuses: Vec::new(),
                    conditions: onetaskgraph_core::CopyConditions::default(),
                })
                .await
        },
    );
    let said = match refused {
        Ok(report) => panic!(
            "the destination accepted a projection that dropped its labels, so this journey \
             could not have told a right answer from a wrong one: {report:?}"
        ),
        Err(error) => error.to_string(),
    };
    assert!(
        said.contains("labels differ from the labels being written"),
        "the destination refused the projection for another reason: {said}"
    );
}

/// A plan still reads back after a run of it has settled, and after several.
///
/// Asserted as **which record each node is** and the edges that record holds,
/// both against what the store answered with before the run — not as how many of
/// either there are, which is what the journeys above ask and what cannot tell a
/// record that moved from one that stayed. Two ways a projection loses the
/// destination, and neither shows up as a count: an edge whose far end names the
/// run's own scratch, which no reader of the plan can resolve, and a record
/// written beside the operator's rather than onto it.
///
/// Twice over, because a projection that damaged the destination once would have
/// a second run of the same plan to damage further. The destination's own
/// `onetaskgraph.origin` is out of reach here and divergence 59 says why.
#[test]
fn a_settled_plan_reads_back_holding_the_dependency_edges_it_was_authored_with() {
    let world = World::new("store-settled-readback");
    let project = world.plan(
        "readback",
        &plan_of(
            "readback",
            vec![agent("first", &[]), agent("second", &["first"])],
        ),
    );
    // Keyed by node id and never by the record's own id, so a second record for a
    // node is a changed value here rather than a key nothing compares against.
    let records = |world: &World| -> BTreeMap<String, (String, Vec<Value>)> {
        let tasks = world.store_tasks(&project);
        let held: BTreeMap<String, (String, Vec<Value>)> = tasks
            .iter()
            .map(|task| {
                let id = task["id"]
                    .as_str()
                    .expect("a task has a qualified id")
                    .to_owned();
                let deps = world.store_deps(&id);
                (
                    task["item"]["metadata"]["onepipeline.id"]
                        .as_str()
                        .expect("a task of this plan names its node")
                        .to_owned(),
                    (id, deps),
                )
            })
            .collect();
        assert_eq!(
            held.len(),
            tasks.len(),
            "the plan holds more than one record for a node of it, so a projection wrote \
             beside the operator's records rather than onto them: {tasks:?}"
        );
        held
    };
    let authored = records(&world);
    assert_eq!(
        authored.get("second").map(|(_, deps)| deps.len()),
        Some(1),
        "the fixture authored no dependency edge, so this journey could not tell a \
         preserved one from a rewritten one: {authored:?}"
    );

    for run in ["readback", "readback-2"] {
        world.run(&["start", &project, "--attach"]).exited(0);
        world.until_store(
            "the settlement to reach the plan it was launched from",
            |world| {
                world
                    .store_tasks(&project)
                    .iter()
                    .filter(|task| task["item"]["metadata"]["onepipeline.settlement"].is_object())
                    .count()
                    == 2
            },
        );
        assert_eq!(
            world.run_json(run, "result.json")["state"],
            "complete",
            "the run this readback is about did not settle"
        );

        assert_eq!(
            records(&world),
            authored,
            "settlement rewrote the plan's own records or the edges between them after {run}"
        );
        // Through the engine's own loader, which is how every command that reads a
        // plan reaches one and is not what the store queries above go through.
        world.run(&["plan", "check", &project]).exited(0);
    }
}

/// The reserved keys the write-back owns and overwrites on a projected item.
///
/// Everything else is the complement — what a total replacement has to carry
/// through unchanged — and [`preserved`] is that complement read off a
/// destination item.
fn owned(key: &str) -> bool {
    key.starts_with("onepipeline.") || key.starts_with("onetaskgraph.")
}

/// Everything on a destination item that the writer does **not** own.
fn preserved(item: &Value) -> Value {
    let metadata: serde_json::Map<String, Value> = item["metadata"]
        .as_object()
        .expect("a destination item carries metadata")
        .iter()
        .filter(|(key, _)| !owned(key))
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect();
    json!({
        "title": item["title"],
        "content": item["content"],
        "labels": item["labels"],
        "metadata": metadata,
    })
}

/// The same complement over every task of a project, by node id.
fn preserved_tasks(world: &World, project: &str) -> std::collections::BTreeMap<String, Value> {
    world
        .store_tasks(project)
        .into_iter()
        .map(|task| {
            let metadata: serde_json::Map<String, Value> = task["item"]["metadata"]
                .as_object()
                .expect("a projected task carries metadata")
                .iter()
                .filter(|(key, _)| !owned(key))
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect();
            (
                task["item"]["metadata"]["onepipeline.id"]
                    .as_str()
                    .expect("a projected task names its node")
                    .to_owned(),
                json!({"labels": task["item"]["labels"], "metadata": metadata}),
            )
        })
        .collect()
}

/// The same item with one metadata key deleted: the mutant a complement
/// assertion has to fail on.
fn without(item: &Value, key: &str) -> Value {
    let mut lighter = item.clone();
    lighter["metadata"]
        .as_object_mut()
        .expect("a destination item carries metadata")
        .remove(key)
        .unwrap_or_else(|| panic!("the fixture authored no {key} to delete"));
    lighter
}

fn label(path: &std::path::Path, labels: &[&str]) {
    amend(path, |front| {
        front.insert("labels".to_owned(), json!(labels));
    });
}

fn amend(path: &std::path::Path, edit: impl FnOnce(&mut serde_json::Map<String, Value>)) {
    let document = std::fs::read_to_string(path)
        .unwrap_or_else(|error| panic!("{} is readable: {error}", path.display()));
    let (front, body) = document
        .strip_prefix("---\n")
        .expect("a store document opens its front matter")
        .split_once("---\n")
        .expect("a store document closes its front matter");
    let mut parsed: serde_json::Map<String, Value> =
        onepipeline_testfakes::yaml::from_str(front).expect("the front matter is YAML");
    edit(&mut parsed);
    let rendered =
        onepipeline_testfakes::yaml::to_string(&parsed).expect("the front matter renders");
    std::fs::write(path, format!("---\n{rendered}---\n{body}")).expect("the document is written");
}

/// Losing the store is a projection failure, never an execution failure. The worker reports
/// it off the reconcile loop, and catches the board up on the next change to the graph once
/// the store is back.
///
/// What it does *not* do is ask again on a timer, and that is the store's call rather than
/// this crate's: `onetaskgraph` classes a `local-md` source whose root has gone as a `config`
/// failure, which is `refused`. So the store's return alone attempts nothing, and a terminal
/// projection it refused is not attempted again inside closeout.
#[test]
fn an_unreachable_store_is_reported_and_attempted_again_on_the_next_change_while_the_run_completes_unaffected(
) {
    let world = World::new("store-writeback-retry");
    world.script("work.wait", "hold");
    let project = world.plan(
        "writeback-retry",
        &plan_of(
            "writeback-retry",
            vec![
                crate::harness::agent("work", &[]),
                crate::harness::agent("later", &["work"]),
            ],
        ),
    );
    world.run(&["start", &project, "--detach"]).exited(0);
    world.until("the running state to reach the store", |world| {
        world.store_tasks(&project).iter().any(|task| {
            task["item"]["metadata"]["onepipeline.id"] == "work"
                && task["item"]["status"]["category"] == "in-progress"
        })
    });

    let unavailable = world.root.join("plan-store-unavailable");
    renamed(
        &world.store(),
        &unavailable,
        "the store becomes unreachable",
    );
    world
        .run_with_stdin(
            &["reply", "writeback-retry"],
            &json!({
                "version": 2,
                "commands": [{"op": "note", "id": "later", "addressee": "worker",
                              "text": "retry this projection", "deliver": "next"}]
            })
            .to_string(),
        )
        .exited(0);
    world.until("write-back refusal to be reported", |world| {
        std::fs::read_to_string(world.run_file("writeback-retry", "driver.log")).is_ok_and(|log| {
            log.contains("onetaskgraph write-back failed") && log.contains("the store refused it")
        })
    });
    renamed(&unavailable, &world.store(), "the store returns");
    noted(
        &world,
        "writeback-retry",
        "later",
        "project this now the store is back",
    );
    world.until("write-back recovery to be reported", |world| {
        std::fs::read_to_string(world.run_file("writeback-retry", "driver.log"))
            .is_ok_and(|log| log.contains("onetaskgraph write-back recovered"))
    });
    world.until("the next edit to reach the store", |world| {
        world.store_tasks(&project).iter().any(|task| {
            task["item"]["metadata"]["onepipeline.id"] == "later"
                && crate::harness::carries_latest(
                    &task["item"]["metadata"]["onepipeline.context"],
                    "project this now the store is back",
                )
        })
    });
    // Both notes carried to `later`, together and in carry order: the one sent
    // while the store was away is projected beside the one after it, not lost.
    assert!(
        world.store_tasks(&project).iter().any(|task| {
            task["item"]["metadata"]["onepipeline.id"] == "later"
                && task["item"]["metadata"]["onepipeline.context"]
                    == "retry this projection\n\nproject this now the store is back"
        }),
        "the store does not carry both of later's carried notes in carry order"
    );

    // Take it away again for terminal settlement. It remains unreachable until
    // the journal says the graph is complete and the terminal publication has
    // failed, then returns while that failed publication is retryable.
    renamed(
        &world.store(),
        &unavailable,
        "the store becomes unreachable again",
    );

    // The engine remains live and its own journal, not a read from the missing
    // store, still decides what executes. Both nodes settle while the store is
    // absent, which is the graph-completion boundary the terminal projection
    // cannot influence.
    assert_eq!(
        world.events_of("writeback-retry", "node-dispatched").len(),
        1
    );
    world.release("work.go");
    world.until(
        "the graph to settle while the store is unreachable",
        |world| world.events_of("writeback-retry", "node-settled").len() == 2,
    );
    world.until("terminal write-back failure to be reported", |world| {
        std::fs::read_to_string(world.run_file("writeback-retry", "driver.log"))
            .is_ok_and(|log| log.matches("onetaskgraph write-back failed").count() >= 2)
    });
    assert!(
        !world.store().exists(),
        "the terminal failure was only observed after the store became reachable"
    );
    assert_eq!(
        world.events_of("writeback-retry", "node-dispatched").len(),
        2,
        "the outage kept the dependent node from dispatching"
    );

    // The terminal projection was refused, so closeout has nothing to wait on and nothing
    // attempts it again: the run settles while the store is still gone, and a settled run's
    // graph does not change again, so the board stays behind what the run recorded.
    world.until("the run to write its result", |world| {
        world.run_file("writeback-retry", "result.json").is_file()
    });
    assert!(
        !world.store().exists(),
        "the run only settled after the store became reachable"
    );
    renamed(
        &unavailable,
        &world.store(),
        "the store returns after settlement",
    );
    let log = std::fs::read_to_string(world.run_file("writeback-retry", "driver.log"))
        .expect("the driver log is readable");
    assert_eq!(
        log.matches("onetaskgraph write-back recovered").count(),
        1,
        "a refused terminal projection was attempted again at closeout:\n{log}"
    );
    assert!(
        world
            .store_tasks(&project)
            .iter()
            .any(|task| task["item"]["status"]["category"] != "done"),
        "the refused terminal settlement reached the store"
    );
    let result = world.run_json("writeback-retry", "result.json");
    assert_eq!(result["state"], "complete", "{result}");
    assert!(
        result["nodes"]
            .as_array()
            .expect("result nodes")
            .iter()
            .all(|node| node["status"] == "done"),
        "the outage changed a node's settlement: {result}"
    );
    assert_eq!(
        world.events_of("writeback-retry", "node-dispatched").len(),
        2,
        "recovering terminal write-back changed execution"
    );

    // Each outage reached the planner **once**, not once per retry: the worker retries
    // until the store returns, and a surface for every attempt would bury the first. Held
    // against the driver's own report of the same episodes rather than against a number,
    // so an outage this journey did not arrange still has to agree.
    let log = std::fs::read_to_string(world.run_file("writeback-retry", "driver.log"))
        .expect("the driver log is readable");
    let episodes = log.matches("onetaskgraph write-back failed").count();
    let raised = world
        .events_of("writeback-retry", "planner-surface-queued")
        .into_iter()
        .filter(|event| {
            event["payload"]["message"]
                .as_str()
                .is_some_and(|said| said.contains("did not take this run's projection"))
        })
        .count();
    assert!(
        episodes >= 2,
        "the journey arranged no second outage:\n{log}"
    );
    assert_eq!(
        raised, episodes,
        "the planner heard {raised} times about {episodes} outages:\n{log}"
    );
}

/// A targeted update the destination could not take is reported — a source that could not be
/// reached, which a wait can change — retried, and the snapshot published when the store
/// accepts the next update.
#[test]
fn a_targeted_update_refusal_is_reported_retried_and_recovers() {
    let world = World::new("store-writeback-copy-retry");
    world.script("work.wait", "hold");
    let project = world.plan(
        "writeback-copy-retry",
        &plan_of(
            "writeback-copy-retry",
            vec![crate::harness::agent("work", &[])],
        ),
    );
    world.store_refuses_once(
        "update_task",
        &json!({"kind": "unavailable", "message": "the destination refused this update once"}),
    );
    let world = world.through_scripted_source();

    world.run(&["start", &project, "--detach"]).exited(0);
    world.until("the copy refusal and recovery to be reported", |world| {
        std::fs::read_to_string(world.run_file("writeback-copy-retry", "driver.log")).is_ok_and(
            |log| {
                log.contains("the destination refused this update once")
                    && log.contains("onetaskgraph write-back recovered")
            },
        )
    });
    world.until_store("the retried snapshot to reach the real store", |world| {
        world.store_tasks(&project).iter().any(|task| {
            task["item"]["metadata"]["onepipeline.id"] == "work"
                && task["item"]["status"]["category"] == "in-progress"
        })
    });

    world.release("work.go");
    world.until("the run to settle after copy recovery", |world| {
        world
            .run_file("writeback-copy-retry", "result.json")
            .is_file()
    });
}

// The failures a hosted destination answers with and an offline store cannot be made to have,
// each in the store's own `SourceError` shape: what `scripted-source` answers the one call a
// journey scripts it to fail, while every other call is the real `local-md` store's own.

/// A source that declined the request: what `github-projects` answers for a status it has
/// disabled.
fn source_refused() -> Value {
    json!({"kind": "refused", "message": "status unknown is disabled for source plans"})
}

/// A source that rate-limited the request, in GitHub's own words, naming no wait: GitHub's
/// secondary limiter is reported by nothing a caller can poll, so the schedule decides.
fn rate_limited() -> Value {
    json!({"kind": "rate-limited", "retry_after_seconds": null, "message": RATE_LIMITED})
}

/// The same, naming how long the source asked to be left alone.
fn rate_limited_for(seconds: u64) -> Value {
    json!({"kind": "rate-limited", "retry_after_seconds": seconds, "message": RATE_LIMITED})
}

/// A source that could not be reached at all.
fn source_unreachable() -> Value {
    json!({"kind": "unavailable", "message": UNREACHABLE})
}

/// What an unreachable source says, carried through to the line an operator reads.
const UNREACHABLE: &str = "connection reset by the destination";

/// Give a run something new to project: a note for one node, which changes the graph the
/// write-back worker is handed.
fn noted(world: &World, run: &str, node: &str, text: &str) {
    world
        .run_with_stdin(
            &["reply", run],
            &json!({
                "version": 2,
                "commands": [{"op": "note", "id": node, "addressee": "worker",
                              "text": text, "deliver": "next"}]
            })
            .to_string(),
        )
        .exited(0);
}

/// The one line the driver printed about a failing projection, which has to be the only one.
fn the_line_reported(world: &World, run: &str) -> String {
    let log = std::fs::read_to_string(world.run_file(run, "driver.log"))
        .expect("the driver log is readable");
    let said = failures_said(&log);
    assert_eq!(
        said.len(),
        1,
        "one failing projection was reported {} times:\n{log}",
        said.len()
    );
    said[0].to_owned()
}

/// The surfaces that told the planner a projection failed, by their text.
fn surfaces_raised(world: &World, run: &str) -> Vec<String> {
    world
        .events_of(run, "planner-surface-queued")
        .into_iter()
        .filter_map(|event| event["payload"]["message"].as_str().map(str::to_owned))
        .filter(|said| said.contains("did not take this run's projection"))
        .collect()
}

/// How long a refused projection is watched for another attempt. The schedule every failure
/// used to get asks again a quarter of a second after it, then a second after that, then four,
/// so across this window it would have asked three more times.
const REFUSAL_WINDOW: Duration = Duration::from_secs(8);

/// Nothing asks the store again for `run` across `window`, read off the command every
/// attempt ends. `midway` runs halfway through, for a journey that puts the store right
/// while it watches.
///
/// Two halves, each watched for its whole span from where it began, with `midway` between
/// them: so `midway` runs however long one look takes, and the store is watched for half
/// the window after it. A single loop that ran `midway` when it next saw the halfway mark
/// skipped it outright when one look straddled both marks — a test thread descheduled for
/// four seconds on a loaded runner — and the journey went on to wait for a store that was
/// never put right.
fn asked_nothing_more(world: &World, run: &str, window: Duration, midway: impl FnOnce()) {
    let asked = attempts_asked(world);
    unasked_across(world, run, asked, window / 2);
    midway();
    unasked_across(world, run, asked, window - window / 2);
}

/// Nothing asks the store again for `run` while the journey's clock is moved on through
/// `window`: the driver scheduled no retry for the refusal it met, and none comes due however
/// far the clock is moved, which is what a timer the refusal left running would do.
fn asked_nothing_more_on_the_clock(world: &World, run: &str, window: Duration) {
    let clock = world.clock();
    let retries: Vec<_> = clock
        .waits()
        .into_iter()
        .filter(|wait| wait.wait == "wait:write-back-retry" || wait.wait == "wait:store-asked")
        .collect();
    assert_eq!(
        retries,
        Vec::new(),
        "{run}'s refused projection was scheduled a retry"
    );
    let asked = attempts_asked(world);
    clock.advance(window);
    clock.settle();
    assert_eq!(
        attempts_asked(world),
        asked,
        "the store was asked again once the clock had moved {window:?} past the refusal of \
         {run}'s projection"
    );
}

/// The store has been asked by `asked` attempts and no more, from now until `span` has passed —
/// looked at once more after the span ends, so the last stretch of it is watched too.
fn unasked_across(world: &World, run: &str, asked: usize, span: Duration) {
    let watched = Instant::now();
    loop {
        assert_eq!(
            attempts_asked(world),
            asked,
            "the store was asked again {:?} after it refused {run}'s projection",
            watched.elapsed()
        );
        if watched.elapsed() >= span {
            return;
        }
        onepipeline_testfakes::profile::thread::sleep(Duration::from_millis(50));
    }
}

// llmlint: ignore-block[expensive_tests_stay_behind_their_own_edge] what these ten wait on
// is the schedule and its absence — a refused projection not being asked again across a window
// the old schedule retried in, a transient one being asked at intervals that grow, a rate
// limit's own wait being served in full, and a run settling over refusals — which cannot be
// observed in less time than the schedule takes, except where a journey moves its clock
// through it, as the retry timer's and the stop's journeys do. The edge they need is the crate under test:
// they drive the compiled `onepipeline` binary against its own write-back worker and the real
// store, nine of them through the store double, exactly as the six schedule journeys below do,
// so a project of their own would declare the same dependency and skip nothing. The reason
// those six record for staying in this binary is these ten's too.
/// A projection the store **refuses** is reported once and is not asked again on a timer: the
/// store would refuse the same projection the same way, and against a hosted destination every
/// attempt spends its allowance for nothing. It is attempted again when the run's graph next
/// changes, and lands then once what the store refused has been put right — and not when the
/// store is put right alone, which nothing here polls.
#[test]
fn a_projection_the_store_refuses_is_reported_once_and_attempted_again_when_the_graph_changes() {
    let run = "writeback-refused";
    let (world, project) =
        a_run_whose_destination_can_start_refusing("store-writeback-refused", run);

    world.script("store.update_task.absent", "");
    noted(
        &world,
        run,
        "later",
        "project this onto a board that is not there",
    );
    world.until("the refusal to be reported", |world| {
        streaks_reported(world, run) >= 1
    });

    let said = the_line_reported(&world, run);
    for expected in [
        project.as_str(),
        "no task with the id",
        "class: refused, kind: no-such-item",
        "attempted again when the run's graph next changes",
    ] {
        assert!(
            said.contains(expected),
            "the line an operator reads does not say `{expected}`: {said}"
        );
    }
    assert!(
        !said.contains("retrying"),
        "the line an operator reads says a refused projection is being retried: {said}"
    );

    asked_nothing_more(&world, run, REFUSAL_WINDOW, || stops_refusing(&world));

    let raised = surfaces_raised(&world, run);
    assert_eq!(
        raised.len(),
        1,
        "the planner heard {} times about one refusal: {raised:?}",
        raised.len()
    );
    assert!(
        raised[0]
            .lines()
            .any(|line| line == "class: refused, kind: no-such-item"),
        "the surface does not carry the store's class and kind: {}",
        raised[0]
    );
    assert!(
        raised[0].contains("attempted again when the run's graph next changes")
            && !raised[0].contains("retrying"),
        "the surface does not say when the projection is attempted again: {}",
        raised[0]
    );

    noted(
        &world,
        run,
        "later",
        "project this onto the board that came back",
    );
    world.until("the projection to land once the graph changed", |world| {
        std::fs::read_to_string(world.run_file(run, "driver.log"))
            .is_ok_and(|log| log.contains("onetaskgraph write-back recovered"))
    });
    world.until_store("the changed graph to reach the board", |world| {
        world.store_tasks(&project).iter().any(|task| {
            task["item"]["metadata"]["onepipeline.id"] == "later"
                && crate::harness::carries_latest(
                    &task["item"]["metadata"]["onepipeline.context"],
                    "project this onto the board that came back",
                )
        })
    });
    assert_eq!(
        streaks_reported(&world, run),
        1,
        "the attempt that landed was reported as a failure"
    );

    world.release("work.go");
    world.until("the run to write its result", |world| {
        world.run_file(run, "result.json").is_file()
    });
    assert_eq!(
        world.run_json(run, "result.json")["state"],
        "complete",
        "the refusal changed how the run settled"
    );
    assert_eq!(
        dispatched(&world, run),
        ["work", "later"],
        "the refusal changed what executed"
    );
}

/// An attempt is refused whichever of the calls it makes the store refuses: the targeted update
/// of an item that exists — refused, or answered with nothing because the item is gone — and,
/// for an attempt creating an added node, the copy. Each is reported once under the store's own kind,
/// and none is asked again on a timer. No projection reads a page of the project's tasks.
#[test]
fn a_refusal_of_any_call_an_attempt_makes_stops_the_retry_timer() {
    for (scenario, method, error, kind, adds) in [
        (
            "task-update",
            "update_task",
            Some(source_refused()),
            "class: refused, kind: refused",
            false,
        ),
        // The item is not there any more: the update answers nothing, with no failure beside
        // it, which is the store's own reading of an item that is gone.
        (
            "item-gone",
            "update_task",
            None,
            "class: refused, kind: no-such-item",
            false,
        ),
        (
            "project-copy",
            "write_task",
            Some(source_refused()),
            "class: refused, kind: refused",
            true,
        ),
    ] {
        let run = format!("writeback-refused-{scenario}");
        let (world, _project) = a_run_whose_destination_can_start_refusing_in(
            World::new(&format!("store-writeback-refused-{scenario}")).on_journey_clock(),
            &run,
        );
        match &error {
            Some(error) => world.store_refuses(method, error),
            None => world.script(&format!("store.{method}.absent"), ""),
        }
        if adds {
            world
                .run_with_stdin(
                    &["reply", &run],
                    &json!({"version": 2, "commands": [
                        {"op": "add", "node": agent("extra", &["work"])}
                    ]})
                    .to_string(),
                )
                .exited(0);
        } else {
            noted(&world, &run, "later", &format!("refuse this at {scenario}"));
        }
        world.until(&format!("the {scenario} refusal to be reported"), |world| {
            streaks_reported(world, &run) >= 1
        });

        let line = the_line_reported(&world, &run);
        assert!(
            line.contains(kind) && line.contains("the store refused it"),
            "{scenario}: the line does not report the store's refusal as `{kind}`: {line}"
        );
        // The old schedule asked again a quarter of a second in, and a second after that: the
        // journey's clock is moved through that window rather than waiting it out.
        asked_nothing_more_on_the_clock(&world, &run, REFUSAL_WINDOW / 2);
        assert_eq!(
            surfaces_raised(&world, &run).len(),
            1,
            "{scenario}: the planner was not told exactly once"
        );
        assert_eq!(
            dispatched(&world, &run),
            ["work"],
            "{scenario}: the refusal changed what executed"
        );
    }
}

/// A create the destination stored and then answered malformed is reported as the copy
/// failure it is: the destination may hold an item the copy never learned the id of. The
/// line an operator reads and the surface the planner is told by name the destination, the
/// plugin method whose answer was malformed and the residue to inspect for — the store's
/// own words — under the class it refuses, so no timer asks again and lands a second item
/// beside the one the destination kept.
#[test]
fn a_create_the_destination_stored_and_answered_malformed_names_the_destination_and_its_residue() {
    let run = "writeback-uncertain-create";
    let (world, project) =
        a_run_whose_destination_can_start_refusing("store-writeback-uncertain-create", run);
    world.script(
        &format!("{}.write_task.malformed", crate::harness::SCRIPTED_KEY),
        "",
    );
    world
        .run_with_stdin(
            &["reply", run],
            &json!({"version": 2, "commands": [
                {"op": "add", "node": agent("extra", &["work"])}
            ]})
            .to_string(),
        )
        .exited(0);
    world.until("the uncertain create to be reported", |world| {
        streaks_reported(world, run) >= 1
    });

    let destination = crate::harness::STORE_SOURCE;
    let said = [
        format!("{destination} may hold an item it could not take back"),
        format!("{destination}'s answer to write_task was malformed"),
        format!("inspect {destination} for an item this copy may have created"),
        "class: refused, kind: malformed".to_owned(),
    ];
    let line = the_line_reported(&world, run);
    for words in &said {
        assert!(
            line.contains(words.as_str()),
            "the line does not say {words:?}: {line}"
        );
    }
    asked_nothing_more(&world, run, REFUSAL_WINDOW / 2, || {});
    let surfaces = surfaces_raised(&world, run);
    assert_eq!(
        surfaces.len(),
        1,
        "the planner was not told exactly once: {surfaces:?}"
    );
    for words in &said {
        assert!(
            surfaces[0].contains(words.as_str()),
            "the surface does not say {words:?}: {}",
            surfaces[0]
        );
    }
    // The residue the failure warns of is real: the destination kept the one item it was
    // asked to create, and nothing created a second.
    let extra = world
        .store_tasks(&project)
        .into_iter()
        .filter(|task| task["item"]["metadata"]["onepipeline.id"] == "extra")
        .count();
    assert_eq!(
        extra, 1,
        "the destination does not hold exactly the one item it stored"
    );
    assert_eq!(
        dispatched(&world, run),
        ["work"],
        "the failure changed what executed"
    );
}

/// A failure the store does not refuse keeps today's schedule exactly: a rate limit, and a
/// source that could not be reached — each a failure the store classes `transient`, arrived
/// as its own typed error at the source's own boundary. Completed projection records show
/// that each retry waits out its scheduled interval, and the one line and one surface say
/// it is being retried.
#[test]
fn a_failure_the_store_does_not_refuse_is_retried_on_the_schedule() {
    for (scenario, error, words, kind) in [
        (
            "rate-limited",
            rate_limited(),
            RATE_LIMITED,
            "class: transient, kind: rate-limited",
        ),
        (
            "unreachable",
            source_unreachable(),
            UNREACHABLE,
            "class: transient, kind: unavailable",
        ),
    ] {
        let run = format!("writeback-{scenario}");
        let (world, _project) = a_run_whose_destination_can_start_refusing(
            &format!("store-writeback-{scenario}"),
            &run,
        );

        let outage = starts_refusing_with(&world, &run, &format!("retry this {scenario}"), &error);
        // Observe completed attempts, not the instants this test happens to poll them.
        // A loaded runner can finish several retries between polls, and store work adds
        // unrelated time to the gaps between their completions.
        let failed = |world: &World| {
            crate::linear_writeback::projection_records(world, &run)
                .into_iter()
                .filter(|record| record["outcome"] == "failed")
                .collect::<Vec<_>>()
        };
        world.until_within(
            Duration::from_secs(60),
            "three completed store retries",
            |world| failed(world).len() >= 4,
        );
        outage.replied();

        let records = failed(&world);
        // The shipped schedule at the world's time scale, which is the one the binary applies.
        let schedule = [250, 1_000, 4_000].map(|shipped| {
            u64::try_from(world.scaled(Duration::from_millis(shipped)).as_millis())
                .expect("a schedule step's milliseconds")
        });
        for (pair, scheduled_ms) in records.windows(2).take(3).zip(schedule) {
            let started =
                |record: &Value| millis(record["at"].as_str().expect("attempt timestamp"));
            let ended =
                started(&pair[0]) + pair[0]["duration_ms"].as_u64().expect("attempt duration");
            let waited_ms = started(&pair[1])
                .checked_sub(ended)
                .expect("the retry starts after the failed attempt ends");
            // Both fields have millisecond precision. There is no upper wall-clock bound:
            // a ready worker can be descheduled, but it must never ask before it is due.
            assert!(
                waited_ms + 1 >= scheduled_ms,
                "{scenario}: retry waited {waited_ms}ms, less than its {scheduled_ms}ms schedule: {records:?}"
            );
        }
        let line = the_line_reported(&world, &run);
        assert!(
            line.contains("retrying") && line.contains(words),
            "{scenario}: the line does not report a retried failure: {line}"
        );
        assert!(
            line.contains(kind),
            "{scenario}: the line does not carry the store's `{kind}`: {line}"
        );
        assert_eq!(
            surfaces_raised(&world, &run).len(),
            1,
            "{scenario}: one streak raised other than one surface"
        );
    }
}

/// A rate limit that names a wait is waited out in full: from the attempt it failed until that
/// wait has passed the store is handed no call of any kind — not on the schedule, whose first
/// retry is a quarter of a second in, and not for the graph changing inside the wait — and then
/// the projection is attempted again and lands, carrying what changed while it waited. The line
/// an operator reads says how long the store asked for.
#[test]
fn a_rate_limit_naming_a_wait_is_waited_out_with_no_store_call_inside_it() {
    let wait = Duration::from_secs(6);
    let run = "writeback-rate-limit-wait";
    let (world, project) =
        a_run_whose_destination_can_start_refusing("store-writeback-rate-limit-wait", run);
    world.until("every attempt so far to be recorded", |world| {
        world.run_file(run, "writeback-projections.jsonl").is_file()
            && !world.store_calls().is_empty()
    });

    let before = streaks_reported(&world, run);
    world.store_refuses_once("update_task", &rate_limited_for(wait.as_secs()));
    noted(&world, run, "later", "projected once the limiter lets go");
    world.until("the rate-limited attempt to be reported", |world| {
        streaks_reported(world, run) > before
    });
    let failed_at = Instant::now();
    let calls = world.store_calls().len();
    let line = the_line_reported(&world, run);
    assert!(
        line.contains(&format!(
            "the store asked to be left alone for {} seconds",
            wait.as_secs()
        )) && line.contains("kind: rate-limited"),
        "the line does not say how long the store asked for: {line}"
    );

    // The graph changes inside the wait, which publishes a snapshot the worker does not take.
    noted(
        &world,
        run,
        "work",
        "changed while the limiter was refusing",
    );
    while failed_at.elapsed() + Duration::from_millis(500) < wait {
        assert_eq!(
            world.store_calls().len(),
            calls,
            "the store was handed a call {:?} into a {wait:?} wait it asked for: {:?}",
            failed_at.elapsed(),
            &world.store_calls()[calls..]
        );
        onepipeline_testfakes::profile::thread::sleep(Duration::from_millis(50));
    }

    world.until_store("both changes to reach the board", |world| {
        let tasks = world.store_tasks(&project);
        let noted_on = |node: &str, text: &str| {
            tasks.iter().any(|task| {
                task["item"]["metadata"]["onepipeline.id"] == node
                    && task["item"]["metadata"]["onepipeline.context"]
                        .as_str()
                        .is_some_and(|said| said.contains(text))
            })
        };
        noted_on("later", "projected once the limiter lets go")
            && noted_on("work", "changed while the limiter was refusing")
    });
    assert!(
        failed_at.elapsed() >= wait - Duration::from_millis(500),
        "the projection landed {:?} after a failure that asked for {wait:?}",
        failed_at.elapsed()
    );
    // The attempt after the wait carried what had not landed — the change the limited attempt
    // lost and the one made while it waited — and nothing more. Its line is appended once the
    // copy has landed, so it is waited for rather than read the moment the board moves.
    let recorded = |world: &World| -> Vec<Value> {
        std::fs::read_to_string(world.run_file(run, "writeback-projections.jsonl"))
            .expect("the projection record reads")
            .lines()
            .map(|line| serde_json::from_str(line).expect("a record line"))
            .collect()
    };
    world.until("the attempt after the wait to be recorded", |world| {
        let lines = recorded(world);
        lines
            .iter()
            .rposition(|line| line["kind"] == "rate-limited")
            .is_some_and(|limited| lines.len() > limited + 1)
    });
    let lines = recorded(&world);
    let limited = lines
        .iter()
        .rposition(|line| line["kind"] == "rate-limited")
        .expect("the limited attempt was recorded");
    assert_eq!(
        lines[limited]["items"],
        json!(["later"]),
        "{}",
        lines[limited]
    );
    let after = &lines[limited + 1];
    assert_eq!(after["outcome"], "projected", "{after}");
    assert_eq!(after["scope"], "members", "{after}");
    assert_eq!(after["items"], json!(["later", "work"]), "{after}");
    assert_eq!(
        dispatched(&world, run),
        ["work"],
        "the rate limit changed what executed"
    );
}

/// A closeout that falls inside a wait the store asked for asks the store nothing: the run
/// settles on time, and the terminal projection is not attempted inside the window the
/// limiter named, which a closeout suspending the retry schedule would otherwise do.
#[test]
fn a_closeout_inside_a_rate_limit_wait_asks_the_store_nothing() {
    let wait = Duration::from_secs(30);
    let run = "writeback-rate-limit-closeout";
    let (world, _project) =
        a_run_whose_destination_can_start_refusing("store-writeback-rate-limit-closeout", run);
    world.until("every attempt so far to be recorded", |world| {
        world.run_file(run, "writeback-projections.jsonl").is_file()
            && !world.store_calls().is_empty()
    });
    let before = streaks_reported(&world, run);
    world.store_refuses_once("update_task", &rate_limited_for(wait.as_secs()));
    noted(&world, run, "later", "limited before the run ends");
    world.until("the rate-limited attempt to be reported", |world| {
        streaks_reported(world, run) > before
    });
    let failed_at = Instant::now();
    let calls = world.store_calls().len();

    world.release("work.go");
    world.until("the run to write its result", |world| {
        world.run_file(run, "result.json").is_file()
    });
    assert!(
        failed_at.elapsed() < wait,
        "the run took {:?} to settle, outlasting the {wait:?} it was meant to settle inside",
        failed_at.elapsed()
    );
    let result = world.run_json(run, "result.json");
    assert_eq!(result["state"], "complete", "{result}");
    // The driver has ended by now, closeout included; a little longer still asks nothing.
    onepipeline_testfakes::profile::thread::sleep(Duration::from_secs(3));
    assert_eq!(
        world.store_calls().len(),
        calls,
        "the store was handed a call inside the {wait:?} it asked for: {:?}",
        &world.store_calls()[calls..]
    );
    assert_eq!(
        dispatched(&world, run),
        ["work", "later"],
        "the rate limit changed what executed"
    );
}

/// A `stop` that lands inside a rate limit's wait the driver was serving honours it from the
/// stopping process: the stop's release asks the store nothing until the wait the store named
/// has passed — the wait is kept in the run's directory, since the stopping process cannot see
/// the driver's memory — and then releases what the run never started. A wait longer than the
/// release may hold a stop leaves the claim standing, says so, and asks the store nothing; and
/// the driver an adoption then starts asks it nothing either while the wait lasts. A kept wait
/// that cannot be read may still be a wait that has not passed, so both fail closed on it: the
/// stop says why and leaves the claim standing, the adopted driver says why and asks the store
/// nothing, and only once the file is repaired does the adopted driver reach the store.
#[test]
fn a_stop_inside_a_rate_limit_wait_releases_only_once_the_wait_has_passed() {
    for (scenario, wait, released) in [
        ("inside", Duration::from_secs(6), true),
        ("past-the-release", Duration::from_secs(600), false),
        // A kept wait this build cannot read is said, and no store call is made on it.
        ("unreadable", Duration::from_secs(600), false),
    ] {
        let run = format!("writeback-stop-limited-{scenario}");
        let (world, project) = a_run_whose_destination_can_start_refusing_in(
            World::new(&format!("store-writeback-stop-limited-{scenario}")).on_journey_clock(),
            &run,
        );
        let clock = world.clock();
        world.until("every attempt so far to be recorded", |world| {
            world
                .run_file(&run, "writeback-projections.jsonl")
                .is_file()
                && !world.store_calls().is_empty()
        });
        let before = streaks_reported(&world, &run);
        world.store_refuses_once("update_task", &rate_limited_for(wait.as_secs()));
        noted(&world, &run, "later", "limited before the stop");
        world.until("the rate-limited attempt to be reported", |world| {
            streaks_reported(world, &run) > before
        });
        let calls = world.store_calls().len();
        assert!(
            world.run_file(&run, "writeback-wait.json").is_file(),
            "{scenario}: the wait was not kept where another process can read it"
        );
        // The moment before which the store is asked nothing, on the journey's clock, as kept.
        let not_before = world.run_json(&run, "writeback-wait.json")["not_before_unix_ms"]
            .as_u64()
            .expect("the kept wait names its end");
        let unreadable = scenario == "unreadable";
        if unreadable {
            // llmlint: ignore-block[tests_mirror_real_usage] a kept wait this build cannot read
            // is one nothing this build writes, so the file is edited as a hand or another tool
            // would.
            std::fs::write(world.run_file(&run, "writeback-wait.json"), "not a wait")
                .expect("the kept wait is overwritten");
            // llmlint: ignore-end[tests_mirror_real_usage]
        }

        let stop = world
            .cmd(&["stop", &run])
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .expect("the stop starts");
        let stopping = u64::from(stop.id());
        let stops_waits = |clock: &crate::harness::JourneyClock| -> Vec<_> {
            clock
                .waits()
                .into_iter()
                .filter(|wait| wait.pid == stopping)
                .collect()
        };
        if released && !unreadable {
            // The stop schedules what is left of the kept wait, ending no sooner than it, and
            // asks the store nothing while it stands: the journey's clock is moved to its end.
            let mut scheduled = Vec::new();
            world.until(
                &format!("{scenario}: the stop to schedule the kept wait"),
                |_| {
                    scheduled = stops_waits(&clock);
                    !scheduled.is_empty()
                },
            );
            assert_eq!(scheduled.len(), 1, "{scenario}: {scheduled:?}");
            let served = &scheduled[0];
            assert_eq!(served.wait, "wait:store-asked", "{scenario}: {served:?}");
            assert!(
                served.due_ms() >= not_before && served.ms <= wait.as_millis() as u64,
                "{scenario}: the stop scheduled {served:?}, not what is left of the wait kept \
                 until {not_before}"
            );
            clock.settle();
            assert_eq!(
                world.store_calls().len(),
                calls,
                "{scenario}: the store was handed a call inside a {wait:?} wait: {:?}",
                &world.store_calls()[calls..]
            );
            clock.advance_to(served.due_ms());
        }
        let stopped = stop.wait_with_output().expect("the stop ends");
        assert!(stopped.status.success(), "{scenario}: {stopped:?}");
        let said = String::from_utf8_lossy(&stopped.stderr).into_owned();
        let later_word = || {
            world.store_tasks(&project).iter().find_map(|task| {
                (task["item"]["metadata"]["onepipeline.id"] == "later")
                    .then(|| task["item"]["status"]["name"].clone())
            })
        };
        if unreadable {
            let path = world.run_file(&run, "writeback-wait.json");
            assert!(
                said.contains("did not release")
                    && said.contains(&format!("cannot read {}", path.display()))
                    && said.contains("repaired"),
                "{scenario}: the stop did not say it could not read the kept wait: {said}"
            );
            assert_eq!(
                world.store_calls().len(),
                calls,
                "{scenario}: the stop called the store on a wait it could not read: {:?}",
                &world.store_calls()[calls..]
            );
            assert_eq!(later_word(), Some(json!("queued")), "{scenario}");
            // The driver an adoption starts fails closed on it too: it schedules a look again
            // at the file rather than a store call, and still calls nothing once the journey's
            // clock has been moved through several of those looks.
            let before_adoption = clock.waits().len();
            world.run(&["adopt", &run, "--detach"]).exited(0);
            world.until(
                &format!("{scenario}: the adopted driver to look again later"),
                |_| {
                    clock.waits()[before_adoption..]
                        .iter()
                        .any(|wait| wait.wait == "wait:store-asked" && wait.ms == 2_000)
                },
            );
            clock.advance(Duration::from_secs(5));
            clock.settle();
            assert_eq!(
                world.store_calls().len(),
                calls,
                "{scenario}: the adopted driver called the store on a wait it could not read: \
                 {:?}",
                &world.store_calls()[calls..]
            );
            world.until_run_file_holds(
                &run,
                "driver.log",
                &format!("cannot read {}", path.display()),
            );
            // Repaired — here, taken away, which is what an operator clearing it does — the
            // adopted driver reaches the store.
            // llmlint: ignore-block[tests_mirror_real_usage] the operator's repair of a file
            // this build cannot read is removing it; no verb of this build does that.
            std::fs::remove_file(&path).expect("the kept wait is removed");
            // llmlint: ignore-end[tests_mirror_real_usage]
            // Its next look, two seconds on, finds nothing kept.
            clock.advance(Duration::from_secs(2));
            world.until(
                "the adopted driver to reach the store once repaired",
                |world| world.store_calls().len() > calls,
            );
        } else if released {
            assert!(
                world.store_calls().len() > calls,
                "{scenario}: the stop released nothing once the wait had passed"
            );
            assert_eq!(later_word(), Some(json!("todo")), "{scenario}");
        } else {
            assert!(
                said.contains("did not release") && said.contains("left alone"),
                "{scenario}: the stop did not say it left the claim standing: {said}"
            );
            assert_eq!(
                stops_waits(&clock),
                Vec::new(),
                "{scenario}: the stop scheduled a wait it could not serve"
            );
            assert_eq!(
                world.store_calls().len(),
                calls,
                "{scenario}: the store was handed a call inside a {wait:?} wait: {:?}",
                &world.store_calls()[calls..]
            );
            assert_eq!(later_word(), Some(json!("queued")), "{scenario}");
            // And the driver an adoption starts honours the same wait: its first projection
            // schedules what is left of it rather than a store call, and asks the store nothing
            // once the journey's clock has been moved a while into it.
            let before_adoption = clock.waits().len();
            world.run(&["adopt", &run, "--detach"]).exited(0);
            let mut honoured = None;
            world.until(
                &format!("{scenario}: the adopted driver to honour the wait"),
                |_| {
                    honoured = clock.waits()[before_adoption..]
                        .iter()
                        .find(|wait| wait.wait == "wait:store-asked")
                        .cloned();
                    honoured.is_some()
                },
            );
            let honoured = honoured.expect("a wait");
            assert!(
                honoured.due_ms() >= not_before,
                "{scenario}: the adopted driver scheduled {honoured:?}, ending before the wait \
                 kept until {not_before}"
            );
            clock.advance(Duration::from_secs(5));
            clock.settle();
            assert_eq!(
                world.store_calls().len(),
                calls,
                "{scenario}: the adopted driver asked the store into a {wait:?} wait: {:?}",
                &world.store_calls()[calls..]
            );
        }
    }
}

/// A store that is rate-limited for the whole run, asking each time to be left alone for longer
/// than the run lasts, changes nothing about the run: it dispatches, settles and closes out on
/// time, and every settlement is the one the same plan settles with against a healthy store.
/// The write-back stays best effort and off the reconcile loop, and the wait it honours is its
/// own.
#[test]
fn a_run_whose_store_is_rate_limited_throughout_settles_as_it_does_against_a_healthy_one() {
    let settle = |name: &str, limited: bool| -> (Value, Duration) {
        let world = World::new(&format!("store-writeback-{name}"));
        world.script("work.wait", "hold");
        let project = world.plan(
            name,
            &plan_of(name, vec![agent("work", &[]), agent("later", &["work"])]),
        );
        if limited {
            // Every targeted update is refused for a rate limit asking for a minute.
            world.store_refuses("update_task", &rate_limited_for(60));
        }
        let world = world
            .through_scripted_source()
            .with_env(RENDEZVOUS_SECONDS_ENV, "600");
        let started = Instant::now();
        world.run(&["start", &project, "--detach"]).exited(0);
        world.until("the held node to be dispatched", |world| {
            dispatched(world, name) == ["work"]
        });
        world.release("work.go");
        world.until("the run to write its result", |world| {
            world.run_file(name, "result.json").is_file()
        });
        let took = started.elapsed();
        if limited {
            let log = std::fs::read_to_string(world.run_file(name, "driver.log"))
                .expect("the driver log is readable");
            assert!(
                log.contains("kind: rate-limited"),
                "the store was never rate-limited, so this proves nothing:\n{log}"
            );
        }
        assert_eq!(dispatched(&world, name), ["work", "later"]);
        let result = world.run_json(name, "result.json");
        let settled: BTreeMap<String, Value> = result["nodes"]
            .as_array()
            .expect("result nodes")
            .iter()
            .map(|node| {
                (
                    node["id"].as_str().expect("a node id").to_owned(),
                    json!({"status": node["status"], "outcome": node["outcome"]}),
                )
            })
            .collect();
        (json!({"state": result["state"], "nodes": settled}), took)
    };
    let (healthy, _) = settle("writeback-healthy-throughout", false);
    let (limited, took) = settle("writeback-limited-throughout", true);
    assert_eq!(healthy["state"], "complete", "{healthy}");
    assert_eq!(
        limited, healthy,
        "a rate-limited store changed how the run settled"
    );
    assert!(
        took < Duration::from_secs(60),
        "the run took {took:?}, which is the store's wait rather than the run's own time"
    );
}

/// Closeout attempts a terminal snapshot published after a refusal, because it is a different
/// snapshot, and never asks the store about a refused one again; and a run whose projections
/// the store keeps refusing settles without its closeout waiting on any of them.
#[test]
fn closeout_attempts_what_changed_after_a_refusal_and_never_a_refused_snapshot_again() {
    let run = "writeback-refused-then-put-right";
    let (world, project) =
        a_run_whose_destination_can_start_refusing("store-writeback-refused-then-put-right", run);
    world.script("store.update_task.absent", "");
    noted(&world, run, "later", "refused before the run ends");
    world.until("the refusal to be reported", |world| {
        streaks_reported(world, run) >= 1
    });
    stops_refusing(&world);
    world.release("work.go");
    world.until("the run to write its result", |world| {
        world.run_file(run, "result.json").is_file()
    });
    world.until_store("the terminal settlement to reach the board", |world| {
        world.store_tasks(&project).iter().all(|task| {
            task["item"]["status"]["category"] == "done"
                && task["item"]["metadata"]["onepipeline.settlement"].is_object()
        })
    });
    assert_eq!(
        world.run_json(run, "result.json")["state"],
        "complete",
        "the run did not settle complete"
    );

    let run = "writeback-refused-to-the-end";
    let (world, _project) =
        a_run_whose_destination_can_start_refusing("store-writeback-refused-to-the-end", run);
    let asked_before = attempts_asked(&world);
    world.script("store.update_task.absent", "");
    noted(&world, run, "later", "refused until the run ends");
    world.until("the refusal to be reported", |world| {
        streaks_reported(world, run) >= 1
    });
    let released = Instant::now();
    world.release("work.go");
    world.until("the run to write its result", |world| {
        world.run_file(run, "result.json").is_file()
    });
    assert!(
        released.elapsed() < Duration::from_secs(15),
        "a run whose projections were refused took {:?} to settle",
        released.elapsed()
    );
    let result = world.run_json(run, "result.json");
    assert_eq!(result["state"], "complete", "{result}");
    assert_eq!(
        dispatched(&world, run),
        ["work", "later"],
        "the refusals changed what executed"
    );
    // Every attempt since the store began refusing was a snapshot of its own, reported once:
    // one asked again — on a timer, or inside closeout, where the old schedule asked as fast as
    // the store refused — is an attempt with no line of its own.
    let attempts = attempts_asked(&world) - asked_before;
    let reported = streaks_reported(&world, run);
    assert!(
        attempts <= reported,
        "the store was asked {attempts} times for {reported} refused snapshots, so a refused \
         one was asked about again"
    );
}

/// The same refusal, answered by the real store with nothing in front of it: the item the run
/// projects a change onto is taken out of the store, so the targeted update of it answers that
/// there is no such task — which the store's own reading, and so this engine's, classes
/// `refused` under `no-such-item`.
#[test]
fn a_projection_the_real_store_refuses_is_not_asked_again_until_the_graph_changes() {
    let run = "writeback-refused-real";
    let world = World::new("store-writeback-refused-real");
    world.script("work.wait", "hold");
    let project = world.plan(
        run,
        &plan_of(run, vec![agent("work", &[]), agent("later", &["work"])]),
    );
    world.run(&["start", &project, "--detach"]).exited(0);
    world.until_store("the running state to reach the store", |world| {
        world.store_tasks(&project).iter().any(|task| {
            task["item"]["metadata"]["onepipeline.id"] == "work"
                && task["item"]["status"]["category"] == "in-progress"
        })
    });

    // llmlint: ignore-block[tests_mirror_real_usage] a `local-md` source *is* its folder of
    // Markdown — the file is the interface an operator authors and removes a project through,
    // and `onetaskgraph` has no verb that deletes or creates one (`project` offers list, show,
    // deps and copy). This suite authors every project the same way (`World::plan` writes the
    // file) and takes stores away the same way; the refusal that results is the real binary's.
    let board = world
        .store()
        .join("tasks")
        .join(project_id(run))
        .join("001-later.md");
    let aside = world.root.join("refused-item.md");
    renamed(
        &board,
        &aside,
        "the item the run projects onto is taken out of the store",
    );
    // llmlint: ignore-end[tests_mirror_real_usage]
    noted(
        &world,
        run,
        "later",
        "project this onto a board that is not there",
    );
    world.until("the refusal to be reported", |world| {
        streaks_reported(world, run) >= 1
    });

    let said = the_line_reported(&world, run);
    for expected in [
        project.as_str(),
        "class: refused, kind: no-such-item",
        "attempted again when the run's graph next changes",
    ] {
        assert!(
            said.contains(expected),
            "the line an operator reads does not say `{expected}`: {said}"
        );
    }
    assert!(
        !said.contains("retrying"),
        "the line an operator reads says a refused projection is being retried: {said}"
    );

    // Read where an operator reads it: the driver reports every refused attempt with a line of
    // its own and every projection that lands as a recovery, so a store asked again inside the
    // window — on a timer, or because it was put right halfway through — is a second failure
    // line, or a recovery before the graph has changed.
    let watched = Instant::now();
    let mut put_back = false;
    while watched.elapsed() < REFUSAL_WINDOW {
        if !put_back && watched.elapsed() >= REFUSAL_WINDOW / 2 {
            // llmlint: ignore[tests_mirror_real_usage] putting the project back is the same
            // authoring of a `local-md` source's Markdown the block above records the reason for.
            renamed(&aside, &board, "the item is put back");
            put_back = true;
        }
        let log = std::fs::read_to_string(world.run_file(run, "driver.log"))
            .expect("the driver log is readable");
        assert!(
            log.matches("onetaskgraph write-back failed").count() == 1
                && !log.contains("onetaskgraph write-back recovered"),
            "the store was asked again {:?} after it refused the projection:\n{log}",
            watched.elapsed()
        );
        onepipeline_testfakes::profile::thread::sleep(Duration::from_millis(50));
    }
    assert!(put_back, "the item was never put back");

    let raised = surfaces_raised(&world, run);
    assert_eq!(
        raised.len(),
        1,
        "the planner heard {} times about one refusal: {raised:?}",
        raised.len()
    );
    assert!(
        raised[0]
            .lines()
            .any(|line| line == "class: refused, kind: no-such-item"),
        "the surface does not carry the store's class and kind: {}",
        raised[0]
    );

    noted(
        &world,
        run,
        "later",
        "project this onto the board that came back",
    );
    world.until("the projection to land once the graph changed", |world| {
        std::fs::read_to_string(world.run_file(run, "driver.log"))
            .is_ok_and(|log| log.contains("onetaskgraph write-back recovered"))
    });
    world.until_store("the changed graph to reach the board", |world| {
        world.store_tasks(&project).iter().any(|task| {
            task["item"]["metadata"]["onepipeline.id"] == "later"
                && crate::harness::carries_latest(
                    &task["item"]["metadata"]["onepipeline.context"],
                    "project this onto the board that came back",
                )
        })
    });

    world.release("work.go");
    world.until("the run to write its result", |world| {
        world.run_file(run, "result.json").is_file()
    });
    assert_eq!(
        world.run_json(run, "result.json")["state"],
        "complete",
        "the refusal changed how the run settled"
    );
}
// llmlint: ignore-end[expensive_tests_stay_behind_their_own_edge]

/// A complete one-pixel PNG, including non-UTF-8 bytes, to prove binary transport.
const DIAGRAM_PNG: &[u8] = b"\x89\x50\x4e\x47\x0d\x0a\x1a\x0a\x00\x00\x00\x0d\x49\x48\x44\x52\x00\x00\x00\x01\x00\x00\x00\x01\x08\x04\x00\x00\x00\xb5\x1c\x0c\x02\x00\x00\x00\x0b\x49\x44\x41\x54\x78\xda\x63\xfc\xff\x1f\x00\x03\x03\x02\x00\xef\xa3\x91\x99\x00\x00\x00\x00\x49\x45\x4e\x44\xae\x42\x60\x82";

/// Put an image on an authoring task in a second real local-md store through its write API.
fn image_author(world: World) -> (World, String) {
    let root = world.store_apart("images");
    world.plan_in(
        &root,
        "author",
        &plan_of("author", vec![agent("author", &[])]),
    );
    hold_diagram(&root, "author-board/000-author");
    let world = world
        .with_env("ONETASKGRAPH_SOURCES__IMAGES__PLUGIN", "local-md")
        .with_env(
            "ONETASKGRAPH_SOURCES__IMAGES__CONFIG__ROOT",
            &root.to_string_lossy(),
        );
    (world, "images:author-board/000-author".into())
}

fn hold_diagram(root: &std::path::Path, native: &str) {
    hold_images(root, native, &[("diagram.png", DIAGRAM_PNG)]);
}

fn hold_images(root: &std::path::Path, native: &str, images: &[(&str, &[u8])]) {
    use onetaskgraph_plugin_api::{AssetPayload, AssetWrite, ItemWrite, TaskSource};
    let config = serde_json::from_value(json!({"root": root})).unwrap();
    let source = onetaskgraph_local_md::LocalMdSource::new(config).unwrap();
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            let target = native.into();
            let mut item = source.get_task(&target).await.unwrap().unwrap();
            item.content = Some(format!(
                "{}\n\n{}",
                item.content.unwrap_or_default(),
                images
                    .iter()
                    .map(|(name, _)| format!("![flow](./{name})"))
                    .collect::<Vec<_>>()
                    .join("\n")
            ));
            let edges = source
                .task_dependencies(
                    &target,
                    onetaskgraph_plugin_api::Direction::DependsOn,
                    &onetaskgraph_plugin_api::PageRequest {
                        cursor: None,
                        limit: 200,
                    },
                )
                .await
                .unwrap();
            assert!(
                edges.next.is_none(),
                "the fixture fits in one dependency page"
            );
            source
                .write_task_with_assets(
                    &ItemWrite {
                        target: Some(target),
                        item,
                        depends_on: edges.items,
                    },
                    None,
                    &AssetWrite {
                        assets: images
                            .iter()
                            .map(|(name, bytes)| {
                                AssetPayload::of(
                                    onetaskgraph_plugin_api::AssetName::new(*name).unwrap(),
                                    bytes.to_vec(),
                                )
                            })
                            .collect(),
                        recorded_assets: None,
                    },
                )
                .await
                .unwrap();
        });
}

fn assert_diagram(world: &World, project: &str, node: &str) {
    let tasks = world.store_tasks(project);
    let task = tasks
        .iter()
        .find(|t| t["item"]["metadata"]["onepipeline.id"] == node)
        .unwrap();
    let id: onetaskgraph_core::GlobalId = task["id"].as_str().unwrap().parse().unwrap();
    let held = world.store_call(|engine| async move { engine.task_assets(&id).await.unwrap() });
    assert!(task["item"]["content"]
        .as_str()
        .unwrap()
        .contains("![flow](./diagram.png)"));
    assert_eq!(held.len(), 1);
    assert_eq!(held[0].name.as_str(), "diagram.png");
    assert_eq!(held[0].bytes, DIAGRAM_PNG);
    assert!(!task["item"]["metadata"]
        .as_object()
        .unwrap()
        .contains_key("onepipeline.assets_from"));
}

/// Whether `node`'s task is on the board holding its images. The store writes a task's file
/// before its asset directory, so a task present without its images is one still landing.
fn holds_its_images(world: &World, project: &str, node: &str) -> bool {
    let Some(task) = world
        .store_tasks(project)
        .into_iter()
        .find(|t| t["item"]["metadata"]["onepipeline.id"] == node)
    else {
        return false;
    };
    let id: onetaskgraph_core::GlobalId = task["id"].as_str().unwrap().parse().unwrap();
    !world
        .store_call(|engine| async move { engine.task_assets(&id).await.unwrap() })
        .is_empty()
}

// llmlint: ignore-block[tests_mirror_real_usage] the code this proves is the journey's own:
// `holds_its_images` is the condition the lost-author journey waits on, and it was that wait,
// not the engine, that let the journey read a task whose images had not landed. The gap it
// passed is the store's own write order, which no run of the binary holds open on demand; this
// stages exactly that state in the real local-md store and reads it through the real engine.
/// A task whose file has landed and whose images have not — the gap a slow filesystem holds
/// open on Windows — is not yet on the board holding them; once its images land, it is.
#[test]
fn a_task_whose_images_are_still_landing_does_not_hold_them_yet() {
    let run = "assets-landing";
    let world = World::new(run);
    let mut drawn = agent("drawn", &[]);
    drawn["task"] = json!(format!(
        "{}\n\n![flow](./diagram.png)",
        drawn["task"].as_str().unwrap()
    ));
    let project = world.plan(run, &plan_of(run, vec![drawn]));
    assert!(!holds_its_images(&world, &project, "drawn"));
    hold_diagram(&world.store(), &format!("{}/000-drawn", project_id(run)));
    assert!(holds_its_images(&world, &project, "drawn"));
}
// llmlint: ignore-end[tests_mirror_real_usage]

/// Adding a member never reads or writes the destination project a person edited.
#[test]
fn a_live_add_leaves_the_edited_board_project_untouched() {
    let run = "member-only";
    let world = World::new(run).through_scripted_source();
    world.script("work.wait", "hold");
    let author = world.root.join("author");
    world.plan_in(&author, run, &plan_of(run, vec![agent("work", &[])]));
    std::fs::create_dir_all(world.store()).unwrap();
    let root = author.to_string_lossy().into_owned();
    let report = world.store_call_with(
        &[
            ("ONETASKGRAPH_SOURCES__AUTHOR__PLUGIN", "local-md"),
            ("ONETASKGRAPH_SOURCES__AUTHOR__CONFIG__ROOT", &root),
        ],
        |engine| async move {
            engine
                .copy(&onetaskgraph_core::CopyRequest {
                    status_policy: onetaskgraph_core::StatusPolicy::Source,
                    target_task: None,
                    into: None,
                    items: onetaskgraph_core::CopyItems::new(vec![crate::harness::global(
                        &format!("author:{}", project_id(run)),
                    )])
                    .unwrap(),
                    scope: onetaskgraph_core::CopyScope::Projects {
                        tasks: true,
                        documents: false,
                    },
                    destination: onetaskgraph_plugin_api::SourceName::new(
                        crate::harness::STORE_SOURCE,
                    )
                    .unwrap(),
                    match_by: None,
                    recreate: false,
                    create: false,
                    dry_run: false,
                    comments: false,
                    no_link: false,
                    expect: None,
                    statuses: Vec::new(),
                    conditions: onetaskgraph_core::CopyConditions::default(),
                })
                .await
                .unwrap()
        },
    );
    let project = report.items[0].action.destination().unwrap().to_string();
    world.run(&["start", &project, "--detach"]).exited(0);
    world.until_store("the running state to land", |world| {
        world
            .store_tasks(&project)
            .iter()
            .any(|task| task["item"]["status"]["category"] == "in-progress")
    });
    world.until("the initial projection to complete", |world| {
        world
            .store_calls()
            .last()
            .is_some_and(|call| call[0] == "end_command")
    });
    let path = world
        .store()
        .join("projects")
        .join(format!("{}.md", crate::harness::global(&project).native));
    amend(&path, |front| {
        front.insert("title".into(), json!("A person's edited board"));
        front.insert("labels".into(), json!(["reviewed"]));
        front["metadata"]
            .as_object_mut()
            .unwrap()
            .insert("authored.note".into(), json!("keep me"));
    });
    let text = std::fs::read_to_string(&path).unwrap();
    let (front, _) = text
        .strip_prefix("---\n")
        .unwrap()
        .split_once("---\n")
        .unwrap();
    std::fs::write(&path, format!("---\n{front}---\nA person's edited body.\n")).unwrap();
    let edited = std::fs::read(&path).unwrap();
    let before = world.store_calls().len();
    world
        .run_with_stdin(
            &["reply", run],
            &json!({"version": 3, "commands": [
                {"op": "add", "node": agent("extra", &["work"])}
            ]})
            .to_string(),
        )
        .exited(0);
    world.until_store("the new member to land", |world| {
        world
            .store_tasks(&project)
            .iter()
            .any(|task| task["item"]["metadata"]["onepipeline.id"] == "extra")
    });
    world.until("the member copy to complete", |world| {
        world
            .store_calls()
            .last()
            .is_some_and(|call| call[0] == "end_command")
    });
    let calls = world.store_calls();
    for call in &calls[before..] {
        assert!(
            ![
                "get_project",
                "write_project",
                "update_project",
                "set_project_metadata",
                "set_project_status"
            ]
            .contains(&call[0].as_str()),
            "member creation touched the project: {call:?}"
        );
    }
    assert_eq!(std::fs::read(&path).unwrap(), edited);
    world.release("work.go");
    world.until("the run to finish", |world| {
        world.run_file(run, "result.json").is_file()
    });
    assert_eq!(world.run_json(run, "result.json")["state"], "complete");
}

/// Live adds and retry replacements carry author images through the channel and shadow copy.
#[test]
fn live_added_and_retried_tasks_carry_their_authoring_images() {
    for retry in [false, true] {
        let run = if retry { "assets-retry" } else { "assets-add" };
        let (world, author) = image_author(World::new(run));
        world.script("work.wait", "hold");
        let project = world.plan(run, &plan_of(run, vec![agent("work", &[])]));
        world.run(&["start", &project, "--detach"]).exited(0);
        let mut drawn = agent("drawn", &["work"]);
        drawn["task"] = json!(format!(
            "{}\n\n![flow](./diagram.png)",
            drawn["task"].as_str().unwrap()
        ));
        drawn["assets_from"] = json!(author);
        let mut commands = vec![];
        if retry {
            commands.push(json!({"op": "add", "node": agent("first", &["work"])}));
            commands.push(json!({"op": "settle", "id": "first", "outcome": "failed", "evidence": "The planner superseded this draft before dispatch."}));
            commands.push(json!({"op": "retry", "id": "first", "node": drawn}));
        } else {
            commands.push(json!({"op": "add", "node": drawn}));
        }
        // An old-style add in the same envelope still creates normally.
        commands.push(json!({"op": "add", "node": agent("plain", &["work"])}));
        world
            .run_with_stdin(
                &["reply", run],
                &json!({"version": 3, "commands": commands}).to_string(),
            )
            .exited(0);
        let root = if retry { "first" } else { "drawn" };
        world.until_store("both added tasks to reach the board", |world| {
            let tasks = world.store_tasks(&project);
            [root, "plain"].iter().all(|id| {
                tasks
                    .iter()
                    .any(|t| t["item"]["metadata"]["onepipeline.id"] == *id)
            })
        });
        assert_diagram(&world, &project, root);
        // The author's images read twice, each counted: once as the edit naming them is
        // checked, and once as the write-back carries them onto the shadow it copies from.
        for phase in ["edit", "write-back"] {
            assert!(
                world.store_operations(run).iter().any(|operation| {
                    operation["operation"] == "task-assets" && operation["phase"] == phase
                }),
                "no task-assets operation was counted in the {phase} phase"
            );
        }
        let plain = world
            .store_tasks(&project)
            .into_iter()
            .find(|task| task["item"]["metadata"]["onepipeline.id"] == "plain")
            .unwrap();
        assert_eq!(plain["item"]["content"], agent("plain", &["work"])["task"]);
        let plain_id = plain["id"].as_str().unwrap().parse().unwrap();
        assert!(world
            .store_call(|engine| async move { engine.task_assets(&plain_id).await.unwrap() })
            .is_empty());
        world.release("work.go");
        world.until("the run to finish", |world| {
            world.run_file(run, "result.json").is_file()
        });
        assert_eq!(world.run_json(run, "result.json")["state"], "complete");
    }
}

/// A retry keeps the stored root's image on the lineage's one existing board item.
#[test]
fn a_stored_roots_retry_keeps_its_images_without_assets_from() {
    let run = "assets-stored-retry";
    let world = World::new(run);
    world.script("work.wait", "hold");
    let mut root = agent("drawn", &["work"]);
    root["parked"] = json!(true);
    let project = world.plan(run, &plan_of(run, vec![agent("work", &[]), root]));
    hold_diagram(&world.store(), &format!("{}/001-drawn", project_id(run)));
    world.run(&["start", &project, "--detach"]).exited(0);
    let before = world
        .store_tasks(&project)
        .into_iter()
        .find(|t| t["item"]["metadata"]["onepipeline.id"] == "drawn")
        .unwrap()["id"]
        .clone();
    let mut replacement = agent("replacement", &["work"]);
    replacement["task"] = json!(format!(
        "{}\n\n![flow](./diagram.png)",
        replacement["task"].as_str().unwrap()
    ));
    world.run_with_stdin(&["reply", run], &json!({"version": 3, "commands": [{"op": "settle", "id": "drawn", "outcome": "failed", "evidence": "The planner superseded the parked draft."}, {"op": "retry", "id": "drawn", "node": replacement}]}).to_string()).exited(0);
    world.until_store("the retry to reach the root item", |world| {
        world
            .store_tasks(&project)
            .iter()
            .any(|t| t["item"]["metadata"]["onepipeline.node"] == "replacement")
    });
    assert_diagram(&world, &project, "drawn");
    let after = world
        .store_tasks(&project)
        .into_iter()
        .find(|t| t["item"]["metadata"]["onepipeline.id"] == "drawn")
        .unwrap()["id"]
        .clone();
    assert_eq!(before, after);
    world.release("work.go");
    world.until("the run to finish", |world| {
        world.run_file(run, "result.json").is_file()
    });
    assert_eq!(world.run_json(run, "result.json")["state"], "complete");
}

/// The documented existing-item limit: a stated author neither replaces a held image
/// nor adds one. That retry still updates the same board item and its task text.
#[test]
fn a_retry_with_assets_from_keeps_an_existing_items_images_without_adding_any() {
    let run = "assets-existing-retry";
    let (world, author) = image_author(World::new(run));
    let mut other_diagram = DIAGRAM_PNG.to_vec();
    other_diagram.push(0);
    hold_images(
        &world.store_apart("images"),
        "author-board/000-author",
        &[
            ("diagram.png", &other_diagram),
            ("author-only.png", DIAGRAM_PNG),
        ],
    );
    world.script("work.wait", "hold");
    let mut root = agent("drawn", &["work"]);
    root["parked"] = json!(true);
    let project = world.plan(run, &plan_of(run, vec![agent("work", &[]), root]));
    hold_diagram(&world.store(), &format!("{}/001-drawn", project_id(run)));
    world.run(&["start", &project, "--detach"]).exited(0);
    let before = world
        .store_tasks(&project)
        .into_iter()
        .find(|task| task["item"]["metadata"]["onepipeline.id"] == "drawn")
        .unwrap()["id"]
        .clone();
    let author_id = author.parse().unwrap();
    let held_by_author =
        world.store_call(|engine| async move { engine.task_assets(&author_id).await.unwrap() });
    assert_eq!(held_by_author.len(), 2);
    assert_ne!(
        held_by_author
            .iter()
            .find(|asset| asset.name.as_str() == "diagram.png")
            .unwrap()
            .bytes,
        DIAGRAM_PNG
    );
    let mut replacement = agent("replacement", &["work"]);
    replacement["assets_from"] = json!(author);
    replacement["task"] = json!(format!(
        "{}\n\n![flow](./diagram.png)\n![author](./author-only.png)",
        replacement["task"].as_str().unwrap()
    ));
    world.run_with_stdin(&["reply", run], &json!({"version": 3, "commands": [
        {"op": "settle", "id": "drawn", "outcome": "failed", "evidence": "The planner replaced the parked draft."},
        {"op": "retry", "id": "drawn", "node": replacement},
    ]}).to_string()).exited(0);
    world.until_store("the retry to update the existing item", |world| {
        world
            .store_tasks(&project)
            .iter()
            .any(|task| task["item"]["metadata"]["onepipeline.node"] == "replacement")
    });
    assert_diagram(&world, &project, "drawn");
    let after = world
        .store_tasks(&project)
        .into_iter()
        .find(|task| task["item"]["metadata"]["onepipeline.id"] == "drawn")
        .unwrap();
    assert_eq!(after["id"], before);
    assert!(after["item"]["content"]
        .as_str()
        .unwrap()
        .contains("![author](./author-only.png)"));
    world.release("work.go");
    world.until("the run to finish", |world| {
        world.run_file(run, "result.json").is_file()
    });
    assert_eq!(world.run_json(run, "result.json")["state"], "complete");
}

#[test]
fn an_unreadable_assets_from_is_refused_before_any_edit_is_journalled() {
    let run = "assets-unreadable";
    let world = World::new(run);
    world.script("work.wait", "hold");
    let project = world.plan(run, &plan_of(run, vec![agent("work", &[])]));
    world.run(&["start", &project, "--detach"]).exited(0);
    let mut drawn = agent("drawn", &["work"]);
    drawn["assets_from"] = json!("plans:absent/task");
    let refused = world.run_with_stdin(
        &["reply", run],
        &json!({"version": 3, "commands": [{"op": "add", "node": drawn}]}).to_string(),
    );
    refused.exited(REFUSED);
    assert!(
        refused.stderr.contains("plans:absent/task")
            && refused
                .stderr
                .contains("no task with the id plans:absent/task"),
        "{}",
        refused.stderr
    );
    assert!(world.events_of(run, "edit-committed").is_empty());
    for record in world.journal(run) {
        let wire = record.to_string();
        assert!(
            !wire.contains("plans:absent/task") && !wire.contains("\"drawn\""),
            "the refused edit entered the journal: {record}"
        );
    }
    world.release("work.go");
    world.until("the run to finish", |world| {
        world.run_file(run, "result.json").is_file()
    });
}

#[test]
fn a_requeue_cannot_introduce_assets_from() {
    let run = "assets-requeue-refused";
    let world = World::new(run);
    world.script("work.wait", "hold");
    let mut held = agent("held", &["work"]);
    held["parked"] = json!(true);
    let project = world.plan(run, &plan_of(run, vec![agent("work", &[]), held]));
    world.run(&["start", &project, "--detach"]).exited(0);
    let refused = world.run_with_stdin(&["reply", run], &json!({"version": 3, "commands": [{"op": "requeue", "id": "held", "amend": {"assets_from": "plans:author/task"}}]}).to_string());
    refused.exited(REFUSED);
    assert!(
        refused.stderr.contains("cannot amend `assets_from`"),
        "{}",
        refused.stderr
    );
    assert!(world.events_of(run, "edit-committed").is_empty());
    world.run(&["stop", run]).exited(0);
}

#[test]
fn assets_from_in_plan_metadata_is_refused_as_not_a_node_field() {
    let world = World::new("assets-plan-refused");
    let mut task = agent("work", &[]);
    task["assets_from"] = json!("plans:author/task");
    let project = world.plan(
        "assets-plan-refused",
        &plan_of("assets-plan-refused", vec![task]),
    );
    let refused = world.run(&["plan", "check", &project]);
    refused.exited(1);
    assert!(
        refused.stdout.contains("assets_from") && refused.stdout.contains("not a node field"),
        "{}",
        refused.stdout
    );
}

#[test]
fn an_assetless_destination_refuses_image_creation_and_reports_the_store_kind() {
    let run = "assets-unsupported";
    let (world, author) = image_author(World::new(run));
    world.script("store.assets-unsupported", "");
    let world = world.through_scripted_source();
    world.script("work.wait", "hold");
    let project = world.plan(run, &plan_of(run, vec![agent("work", &[])]));
    world.run(&["start", &project, "--detach"]).exited(0);
    let mut node = agent("drawn", &["work"]);
    node["assets_from"] = json!(author);
    node["task"] = json!(format!(
        "{}\n\n![flow](./diagram.png)",
        node["task"].as_str().unwrap()
    ));
    world
        .run_with_stdin(
            &["reply", run],
            &json!({"version": 3, "commands": [{"op": "add", "node": node}]}).to_string(),
        )
        .exited(0);
    world.until("the unsupported assets refusal", |world| {
        streaks_reported(world, run) >= 1
    });
    let said = the_line_reported(&world, run);
    assert!(
        said.contains("class: refused, kind: assets-unsupported"),
        "{said}"
    );
    assert!(!world
        .store_tasks(&project)
        .iter()
        .any(|task| task["item"]["metadata"]["onepipeline.id"] == "drawn"));
    world.until("the planner to be told", |world| {
        !surfaces_raised(world, run).is_empty()
    });
    assert!(surfaces_raised(&world, run)
        .iter()
        .any(|surface| surface.contains("class: refused, kind: assets-unsupported")));
    world.release("work.go");
    world.until("the run to finish", |world| {
        world.run_file(run, "result.json").is_file()
    });
    assert_eq!(world.run_json(run, "result.json")["state"], "complete");
}

/// Hold the real creating write-back after edit compilation and before its author read.
fn a_creation_paused_before_reading_its_author(
    world: &World,
    run: &str,
    author: &str,
    image: bool,
    gate: &crate::harness::Rendezvous,
) -> (
    crate::harness::Arrival,
    onepipeline_testfakes::profile::process::Child,
) {
    use std::io::Write;
    use std::process::Stdio;
    let mut node = agent("drawn", &["work"]);
    node["assets_from"] = json!(author);
    if image {
        node["task"] = json!(format!(
            "{}\n\n![flow](./diagram.png)",
            node["task"].as_str().unwrap()
        ));
    }
    let mut reply = world
        .cmd(&["reply", run])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    reply
        .stdin
        .take()
        .unwrap()
        .write_all(
            json!({"version": 3, "commands": [{"op": "add", "node": node}]})
                .to_string()
                .as_bytes(),
        )
        .unwrap();
    let held = gate.arrived();
    assert_eq!(world.events_of(run, "edit-committed").len(), 1);
    (held, reply)
}

#[test]
fn an_authoring_task_lost_after_compilation_refuses_and_recovers_after_repair() {
    let run = "assets-author-repair";
    let (world, author) = image_author(World::new(run));
    let gate = crate::harness::Rendezvous::failpoint();
    let world = world
        .through_scripted_source()
        .with_env("ONEPIPELINE_TEST_PROJECTION_AUTHOR_GATE", &gate.address());
    world.script("work.wait", "hold");
    let project = world.plan(run, &plan_of(run, vec![agent("work", &[])]));
    world.run(&["start", &project, "--detach"]).exited(0);
    world.until_store("the initial projection", |world| {
        projected_words(world, &project)
            .get("work")
            .is_some_and(|word| word == "in progress")
    });
    let (held, reply) =
        a_creation_paused_before_reading_its_author(&world, run, &author, true, &gate);
    drop(gate);
    let path = world
        .store_apart("images")
        .join("tasks/author-board/000-author.md");
    let saved = world.root.join("paused-author.md");
    std::fs::rename(&path, &saved).unwrap();
    held.release();
    let answer = reply.wait_with_output().unwrap();
    assert!(
        answer.status.success(),
        "{}",
        String::from_utf8_lossy(&answer.stderr)
    );
    world.until("the missing author refusal", |world| {
        streaks_reported(world, run) >= 1
    });
    let said = the_line_reported(&world, run);
    assert!(
        said.contains(&author) && said.contains("class: refused, kind: no-such-item"),
        "{said}"
    );
    assert!(!world
        .store_tasks(&project)
        .iter()
        .any(|task| task["item"]["metadata"]["onepipeline.id"] == "drawn"));
    std::fs::rename(saved, path).unwrap();
    noted(&world, run, "drawn", "the authoring task is readable again");
    world.until_store("the repaired author image to reach the board", |world| {
        holds_its_images(world, &project, "drawn")
    });
    assert_diagram(&world, &project, "drawn");
    world.release("work.go");
    world.until("the run to finish", |world| {
        world.run_file(run, "result.json").is_file()
    });
}

/// An authoring read held past the floor is cancelled at it — measured on a journey's clock the
/// journey moves past the floor — without spending another deadline on the cancelled store's
/// end, and a rebuilt store then makes the progress the held one cannot.
#[test]
fn an_authoring_read_past_the_floor_is_cancelled_and_its_store_is_rebuilt() {
    let run = "assets-read-timeout";
    let world = World::new(run).on_journey_clock_with_backstops();
    let images = world.store_apart("images");
    world.plan_in(
        &images,
        "author",
        &plan_of("author", vec![agent("author", &[])]),
    );
    let fakes = world.fakes.display().to_string();
    let gate = crate::harness::Rendezvous::failpoint();
    let world = world
        .through_scripted_source()
        .with_env("ONEPIPELINE_TEST_PROJECTION_AUTHOR_GATE", &gate.address())
        .with_env(RENDEZVOUS_SECONDS_ENV, "600")
        .with_env("ONETASKGRAPH_SOURCES__IMAGES__PLUGIN", "subprocess")
        .with_env(
            "ONETASKGRAPH_SOURCES__IMAGES__CONFIG__COMMAND",
            &double("scripted-source").display().to_string(),
        )
        .with_env(
            "ONETASKGRAPH_SOURCES__IMAGES__CONFIG__DEADLINE_MS",
            "180000",
        )
        .with_env(
            "ONETASKGRAPH_SOURCES__IMAGES__CONFIG__SETTINGS__ROOT",
            &images.display().to_string(),
        )
        .with_env(
            "ONETASKGRAPH_SOURCES__IMAGES__CONFIG__SETTINGS__SCRIPT",
            &fakes,
        )
        .with_env(
            "ONETASKGRAPH_SOURCES__IMAGES__CONFIG__SETTINGS__KEY",
            "images",
        );
    world.script("work.wait", "hold");
    let project = world.plan(run, &plan_of(run, vec![agent("work", &[])]));
    world.run(&["start", &project, "--detach"]).exited(0);
    world.until_store("the initial projection", |world| {
        projected_words(world, &project)
            .get("work")
            .is_some_and(|word| word == "in progress")
    });
    let (held, reply) = a_creation_paused_before_reading_its_author(
        &world,
        run,
        "images:author-board/000-author",
        false,
        &gate,
    );
    drop(gate);
    let reading = world.rendezvous("images.get_task.first");
    held.release();
    let source = reading.arrived();
    let answer = reply.wait_with_output().unwrap();
    assert!(
        answer.status.success(),
        "{}",
        String::from_utf8_lossy(&answer.stderr)
    );
    // The shipped floor at the world's time scale, which is the floor the binary applies, is
    // the deadline the driver scheduled the held read; the clock is moved past it.
    let floor = world.scaled_secs(onepipeline::cli::WRITEBACK_COMMAND_FLOOR_SECONDS) * 1_000;
    let clock = world.clock();
    let deadline = clock.last_for("deadline:task-assets");
    assert_eq!(deadline.ms, floor, "{deadline:?}");
    clock.advance_to(deadline.due_ms());
    let timed_out = "reading assets_from images:author-board/000-author timed out";
    world.until_run_file_holds(run, "driver.log", timed_out);
    // The cancelled attempt's record: it took the floor on the clock its deadlines are on, and
    // not another deadline for the cancelled store's end.
    let mut cancelled = Value::Null;
    world.until("the cancelled attempt to be recorded", |world| {
        cancelled = std::fs::read_to_string(world.run_file(run, "writeback-projections.jsonl"))
            .unwrap_or_default()
            .lines()
            .filter_map(|line| serde_json::from_str::<Value>(line).ok())
            .find(|record| {
                record["reason"]
                    .as_str()
                    .is_some_and(|why| why.contains(timed_out))
            })
            .unwrap_or(Value::Null);
        !cancelled.is_null()
    });
    let took = cancelled["duration_ms"].as_u64().expect("a duration");
    assert!(took >= floor, "{cancelled}");
    assert!(
        took < floor + floor / 2,
        "the cancelled store waited for end_command too: {cancelled}"
    );
    world.unscript("images.get_task.first.rendezvous");
    // Keep the original process held: only a rebuilt store can now make progress.
    world.until_store("a fresh store to create the task", |world| {
        world
            .store_tasks(&project)
            .iter()
            .any(|task| task["item"]["metadata"]["onepipeline.id"] == "drawn")
    });
    source.release();
    world.release("work.go");
    world.until("the run to finish", |world| {
        world.run_file(run, "result.json").is_file()
    });
}

/// A node added live whose task references an image asset — `![…](./diagram.png)`, the
/// store's convention for one a record holds — is refused by the real store when the
/// write-back's copy creates it: its author holds diagram.png, but not missing.png, so
/// the copy refuses it as `asset-not-held`. The refusal is reported with the store's own class
/// and kind, nothing is created on the board, and the run settles as it would have.
#[test]
fn a_live_add_referencing_an_asset_its_task_does_not_hold_is_refused_as_asset_not_held() {
    let run = "writeback-asset-not-held";
    let (world, author) = image_author(World::new("store-writeback-asset-not-held"));
    world.script("work.wait", "hold");
    let project = world.plan(run, &plan_of(run, vec![agent("work", &[])]));
    world.run(&["start", &project, "--detach"]).exited(0);
    world.until_store("the running state to reach the store", |world| {
        world.store_tasks(&project).iter().any(|task| {
            task["item"]["metadata"]["onepipeline.id"] == "work"
                && task["item"]["status"]["category"] == "in-progress"
        })
    });

    let mut drawn = agent("drawn", &["work"]);
    drawn["task"] = json!(
        "## What\nShip the flow below.\n\n![the flow](./diagram.png)\n\n\
         ## Why\nSo the run can settle.\n\n## Acceptance criteria\n- drawn is done."
    );
    drawn["assets_from"] = json!(author);
    drawn["task"] = json!(drawn["task"]
        .as_str()
        .unwrap()
        .replace("diagram.png", "missing.png"));
    world
        .run_with_stdin(
            &["reply", run],
            &json!({"version": 2, "commands": [{"op": "add", "node": drawn}]}).to_string(),
        )
        .exited(0);
    world.until("the refusal to be reported", |world| {
        streaks_reported(world, run) >= 1
    });

    let said = the_line_reported(&world, run);
    for expected in [
        project.as_str(),
        "class: refused, kind: asset-not-held",
        "the store refused it",
    ] {
        assert!(
            said.contains(expected),
            "the line an operator reads does not say `{expected}`: {said}"
        );
    }
    world.until("the planner to be told", |world| {
        !surfaces_raised(world, run).is_empty()
    });
    let raised = surfaces_raised(&world, run);
    assert_eq!(raised.len(), 1, "{raised:?}");
    assert!(
        raised[0]
            .lines()
            .any(|line| line == "class: refused, kind: asset-not-held"),
        "the surface does not carry the store's class and kind: {}",
        raised[0]
    );
    assert!(
        !world
            .store_tasks(&project)
            .iter()
            .any(|task| task["item"]["metadata"]["onepipeline.id"] == "drawn"),
        "the refused task was created on the board anyway"
    );

    world.release("work.go");
    world.until("the run to write its result", |world| {
        world.run_file(run, "result.json").is_file()
    });
    assert_eq!(
        world.run_json(run, "result.json")["state"],
        "complete",
        "the refusal changed how the run settled"
    );
}

/// What a hosted destination says when it is refusing for a rate limit, and what this
/// suite's scripted source is made to say. The words are GitHub's own: that limiter is the
/// one the retry schedule below exists for, and the driver's line has to carry the
/// destination's reason through unchanged for an operator to know which refusal it is.
const RATE_LIMITED: &str = "You have exceeded a secondary rate limit";

/// A detached run whose store is reached through `scripted-source`, in front of the real
/// `local-md` store.
///
/// The source answers every call from the real store until [`starts_refusing`] makes it
/// refuse, which is how a destination that begins rate-limiting part-way through a run is
/// arranged — and, because every call the run makes is one this source records, how the
/// intervals the worker actually waits become observable at the destination rather than in
/// the shape of the code.
fn a_run_whose_destination_can_start_refusing(world: &str, run: &str) -> (World, String) {
    a_run_whose_destination_can_start_refusing_in(World::new(world), run)
}

/// [`a_run_whose_destination_can_start_refusing`], in `world`: for a journey on a journey's
/// clock.
fn a_run_whose_destination_can_start_refusing_in(world: World, run: &str) -> (World, String) {
    world.script("work.wait", "hold");
    let project = world.plan(
        run,
        &plan_of(run, vec![agent("work", &[]), agent("later", &["work"])]),
    );
    let world = world
        .through_scripted_source()
        // A hold has to outlast the thing the journey is measuring, and what these measure
        // is a schedule in minutes: the default is written to outlast `World::until`'s
        // two-minute deadline, which is shorter than the interval a refusing destination is
        // eventually asked at. Nextest's own `terminate-after` is still the backstop, so a
        // rendezvous nobody releases is ended rather than waited out for ten minutes.
        .with_env(RENDEZVOUS_SECONDS_ENV, "600");
    world.run(&["start", &project, "--detach"]).exited(0);
    world.until("the running state to reach the store", |world| {
        world.store_tasks(&project).iter().any(|task| {
            task["item"]["metadata"]["onepipeline.id"] == "work"
                && task["item"]["status"]["category"] == "in-progress"
        })
    });
    // The write lands before the attempt that made it ends its command, so a journey that
    // counts attempts from here waits for that end first.
    world.until("the landing attempt to end its command", |world| {
        world
            .store_calls()
            .last()
            .is_some_and(|call| call[0] == "end_command")
    });
    (world, project)
}

/// How many write-back attempts have asked the store anything: the write-back keeps one store
/// for the run and ends each such attempt's command on it, refused or not, so each is one
/// `end_command`. The launch's own plan read ends none. Every journey here reads a difference
/// taken after its launch, so what the difference counts is attempts.
fn attempts_asked(world: &World) -> usize {
    world.store_asked("end_command")
}

/// Which of the plan's nodes have run, in the order they first were dispatched.
///
/// The dispatches counted would say the same thing, until a held node outlives its
/// rendezvous and is re-asked — which is the double's business rather than the
/// projection's. What these journeys claim is that a refusing destination changed neither
/// which work ran nor what it waited for.
fn dispatched(world: &World, run: &str) -> Vec<String> {
    let mut ran: Vec<String> = Vec::new();
    for event in world.events_of(run, "node-dispatched") {
        if let Some(node) = event["labels"]["node"].as_str() {
            if !ran.iter().any(|already| already == node) {
                ran.push(node.to_owned());
            }
        }
    }
    ran
}

/// An outage this journey arranged: what the driver had already reported before it began,
/// and the reply that gives the worker a snapshot to fail on.
struct Outage {
    /// Read before the destination started refusing, because the streak can begin — and
    /// the line an operator reads can be printed — before the reply that publishes for it
    /// has even exited. A count taken afterwards would be waiting for a second streak that
    /// this outage is never going to produce.
    streaks_before: usize,
    reply: onepipeline_testfakes::profile::process::Child,
}

impl Outage {
    /// The reply that gave the worker something to project, ended.
    ///
    /// Checked rather than dropped: a journey whose reply was refused would be timing a
    /// schedule nothing had been queued for.
    fn replied(mut self) {
        let status = self.reply.wait().expect("the reply ends");
        assert!(
            status.success(),
            "the reply that gave the worker something to project exited {status}"
        );
    }
}

/// The destination starts refusing every targeted update for a rate limit, the way a hosted store does
/// when a limiter takes against it, and the run is given something to project.
///
/// The reply is launched rather than waited for. It is what publishes the snapshot the
/// streak fails on, and the failure it leads to is the moment every interval below is
/// measured from — so a caller that waited here would start observing somewhere after the
/// thing it means to time.
fn starts_refusing(world: &World, run: &str, note: &str) -> Outage {
    starts_refusing_with(world, run, note, &rate_limited())
}

/// The same, refusing with `error`.
fn starts_refusing_with(world: &World, run: &str, note: &str, error: &Value) -> Outage {
    let streaks_before = streaks_reported(world, run);
    world.store_refuses("update_task", error);
    let mut reply = world
        .cmd(&["reply", run])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .expect("the reply starts");
    let envelope = json!({
        "version": 2,
        "commands": [{"op": "note", "id": "later", "addressee": "worker",
                      "text": note, "deliver": "next"}]
    })
    .to_string();
    let mut stdin = reply.stdin.take().expect("the reply's stdin is piped");
    std::io::Write::write_all(&mut stdin, envelope.as_bytes()).expect("the envelope is written");
    drop(stdin);
    Outage {
        streaks_before,
        reply,
    }
}

/// The destination answers again: whatever [`starts_refusing`] or an absent item scripted on
/// the targeted update every changed item is sent is taken away.
fn stops_refusing(world: &World) {
    let mut stopped = false;
    for script in ["store.update_task.refuse", "store.update_task.absent"] {
        if world.fakes.join(script).is_file() {
            world.unscript(script);
            stopped = true;
        }
    }
    assert!(stopped, "the destination was not refusing");
}

/// How many outages reached the planner, in the words the driver raises them in.
fn outages_raised(world: &World, run: &str) -> usize {
    world
        .events_of(run, "planner-surface-queued")
        .into_iter()
        .filter(|event| {
            event["payload"]["message"]
                .as_str()
                .is_some_and(|said| said.contains("did not take this run's projection"))
        })
        .count()
}

fn streaks_reported(world: &World, run: &str) -> usize {
    std::fs::read_to_string(world.run_file(run, "driver.log"))
        .map(|log| failures_said(&log).len())
        .unwrap_or_default()
}

/// The lines of a driver's log that say a projection failed — the **whole** lines, each
/// read once its newline is there.
///
/// The driver's stderr is unbuffered, so one line reaches its log as several writes, and a
/// read between two of them finds `onetaskgraph write-back failed for '` and nothing after
/// it. That is a line still being said rather than one said short, so it is not counted
/// until it ends: a loaded runner read one at exactly that point and failed a journey on
/// the half of a sentence the driver was still writing.
fn failures_said(log: &str) -> Vec<&str> {
    log.split_inclusive('\n')
        .filter(|line| line.ends_with('\n'))
        .map(str::trim_end)
        .filter(|line| line.contains("onetaskgraph write-back failed"))
        .collect()
}

/// The intervals the worker waited before each of the next `count` retries of a projection
/// that has started failing.
///
/// Both ends of every interval are read off something the destination or its operator can
/// see, rather than off the shape of the code: the streak's start is the moment the driver
/// printed the line an operator reads, and each retry is the destination's own record of
/// being asked again — the command every attempt ends once it has asked what it asks.
fn retry_intervals(
    world: &World,
    run: &str,
    outage: &Outage,
    count: usize,
    budget: Duration,
) -> Vec<Duration> {
    let deadline = Instant::now() + budget;
    let mut at: Vec<Instant> = Vec::new();
    while streaks_reported(world, run) == outage.streaks_before {
        assert!(
            Instant::now() < deadline,
            "no failing projection was reported within {budget:?}"
        );
        onepipeline_testfakes::profile::thread::sleep(Duration::from_millis(5));
    }
    at.push(Instant::now());
    // Seeded at the failure rather than before it, so whatever the attempt that failed had
    // already asked for is behind us and the next thing counted is the retry.
    let mut asked = attempts_asked(world);
    while at.len() <= count {
        assert!(
            Instant::now() < deadline,
            "the destination was asked {} more times in {budget:?}, not the {count} retries \
             this journey reads its intervals off",
            at.len() - 1
        );
        onepipeline_testfakes::profile::thread::sleep(Duration::from_millis(10));
        let now = attempts_asked(world);
        if now > asked {
            assert_eq!(
                now,
                asked + 1,
                "{} retries landed inside one observation, so the intervals read off them \
                 are not the ones that were waited",
                now - asked
            );
            asked = now;
            at.push(Instant::now());
        }
    }
    at.windows(2).map(|pair| pair[1] - pair[0]).collect()
}

// llmlint: ignore-block[expensive_tests_stay_behind_their_own_edge] what these six wait on
// is the schedule itself — a minute-long interval cannot be observed in less than a minute
// — and the edge they need is the crate under test: they drive the compiled `onepipeline`
// binary against its own write-back worker, so a project of their own would declare the
// same dependency and skip nothing. Every e2e journey in this repository lives in this one
// binary for that reason; the single project that was split out,
// `onepipeline-note-journeys`, was split for a test binary it needs rather than a narrower
// edge. Splitting these six would invent a per-topic test project, which is a change to how
// this repository's graph and gate are shaped rather than to what this change does.
/// A destination that keeps refusing is asked further and further apart, rather than four
/// times a second for as long as the run lasts.
///
/// The refusal this schedule exists for is a rate limiter, which every further attempt
/// extends — so retrying at one fixed short interval answers a destination that is already
/// saying no by asking it harder. The first retry stays where it was, though: a projection
/// that fails once and then succeeds still lands without a delay an operator notices.
#[test]
fn a_projection_that_keeps_failing_is_retried_further_and_further_apart() {
    let run = "writeback-backoff";
    // On a journey's clock, which records each retry the worker schedules: the schedule is read
    // from those, never from the gaps a loaded host stretches between the attempts.
    let (world, project) = a_run_whose_destination_can_start_refusing_in(
        World::new("store-writeback-backoff").on_journey_clock(),
        run,
    );

    let clock = world.clock();
    let before = clock.waits_for("wait:write-back-retry").len();
    let outage = starts_refusing(&world, run, "project this through a rate limit");
    retry_intervals(&world, run, &outage, 4, Duration::from_secs(90));
    outage.replied();
    let waited: Vec<Duration> = clock.waits_for("wait:write-back-retry")[before..]
        .iter()
        .take(4)
        .map(|wait| Duration::from_millis(wait.ms))
        .collect();
    assert_eq!(
        waited.len(),
        4,
        "four retries were not scheduled: {waited:?}"
    );

    assert!(
        waited[0] < Duration::from_secs(1),
        "the first retry of a streak was scheduled {:?} after the failure, which is a delay an \
         operator watching the board would notice",
        waited[0]
    );
    for pair in waited.windows(2) {
        assert!(
            pair[1] > pair[0],
            "the destination was scheduled to be asked again after {:?} and then after {:?}, \
             which is not a schedule that grows: {waited:?}",
            pair[0],
            pair[1]
        );
    }
    // Half the shipped fourth step at the world's time scale, which the binary applies — and
    // short of the shipped sixteen-second step, which a schedule the scale did not reach would
    // have chosen.
    assert!(
        waited[3] >= world.scaled(Duration::from_secs(8)),
        "four failures in, the destination is still scheduled every {:?}: {waited:?}",
        waited[3]
    );
    assert!(
        waited[3] < Duration::from_secs(16),
        "four failures in, the worker scheduled {:?}, the shipped step rather than the one the \
         binary applies at the world's time scale: {waited:?}",
        waited[3]
    );

    let log = std::fs::read_to_string(world.run_file(run, "driver.log"))
        .expect("the driver log is readable");
    let said = failures_said(&log);
    assert_eq!(
        said.len(),
        1,
        "a streak of failures was reported {} times: {log}",
        said.len()
    );
    let said = said[0];
    assert!(
        said.contains(&project) && said.contains(RATE_LIMITED),
        "the line an operator reads names neither the project nor the reason: {said}"
    );
    assert!(
        said.contains("spacing"),
        "the line an operator reads does not say the attempts are being spaced: {said}"
    );

    assert_eq!(
        dispatched(&world, run),
        ["work"],
        "the outage changed what executed"
    );
}

/// A streak that ends resets the schedule: the projection after a recovery is retried as
/// promptly as the very first one was.
///
/// Without this a run that met one outage would carry a minute-long interval for the rest
/// of its life, so a later isolated failure — the case the quarter-second start is for —
/// would leave the board stale for a minute over a failure that lasted a moment.
#[test]
fn a_projection_that_recovered_is_retried_as_promptly_as_ever_when_it_next_fails() {
    let run = "writeback-backoff-reset";
    // On a journey's clock, which records each retry the worker schedules: both streaks are
    // read from those, never from the gaps a loaded host stretches between the attempts.
    let (world, project) = a_run_whose_destination_can_start_refusing_in(
        World::new("store-writeback-backoff-reset").on_journey_clock(),
        run,
    );
    let clock = world.clock();
    let scheduled_since = |before: usize, count: usize| -> Vec<Duration> {
        clock.waits_for("wait:write-back-retry")[before..]
            .iter()
            .take(count)
            .map(|wait| Duration::from_millis(wait.ms))
            .collect()
    };

    let before = clock.waits_for("wait:write-back-retry").len();
    let outage = starts_refusing(&world, run, "the first outage");
    retry_intervals(&world, run, &outage, 2, Duration::from_secs(60));
    outage.replied();
    let waited = scheduled_since(before, 2);
    assert_eq!(
        waited.len(),
        2,
        "two retries were not scheduled: {waited:?}"
    );
    assert!(
        waited[1] > waited[0],
        "the first streak did not grow: {waited:?}"
    );

    stops_refusing(&world);
    world.until("write-back recovery to be reported", |world| {
        std::fs::read_to_string(world.run_file(run, "driver.log"))
            .is_ok_and(|log| log.contains("onetaskgraph write-back recovered"))
    });
    world.until_store("the projection to catch the board up", |world| {
        world.store_tasks(&project).iter().any(|task| {
            task["item"]["metadata"]["onepipeline.id"] == "later"
                && crate::harness::carries_latest(
                    &task["item"]["metadata"]["onepipeline.context"],
                    "the first outage",
                )
        })
    });

    let before = clock.waits_for("wait:write-back-retry").len();
    let outage = starts_refusing(&world, run, "the second outage");
    retry_intervals(&world, run, &outage, 1, Duration::from_secs(60));
    outage.replied();
    let again = scheduled_since(before, 1);
    assert_eq!(
        again.len(),
        1,
        "no retry of the second streak was scheduled"
    );
    assert!(
        again[0] < Duration::from_secs(1),
        "the streak that ended left the next one starting {:?} apart, where the first \
         started {:?} apart",
        again[0],
        waited[0]
    );
}

/// Settlement never waits on the store, whatever the schedule is doing: a run whose
/// projection is part-way through a long interval settles exactly like one whose
/// projection lands, and the stop that ends the run is honoured rather than waited out.
#[test]
fn a_run_settles_on_time_while_its_projection_is_waiting_out_a_long_interval() {
    let run = "writeback-backoff-settles";
    let (world, _project) =
        a_run_whose_destination_can_start_refusing("store-writeback-backoff-settles", run);

    let outage = starts_refusing(&world, run, "settle without me");
    // Four retries in, the next attempt is a long way off — which is the state this journey
    // needs the graph to complete in.
    let waited = retry_intervals(&world, run, &outage, 4, Duration::from_secs(90));
    outage.replied();
    assert!(
        waited[3] >= world.scaled(Duration::from_secs(8)),
        "the outstanding interval is only {:?}, so a run settling inside it proves nothing",
        waited[3]
    );

    world.release("work.go");
    world.until("the graph to settle", |world| {
        world.events_of(run, "node-settled").len() == 2
    });
    let settled = Instant::now();
    world.until("the run to write its result", |world| {
        world.run_file(run, "result.json").is_file()
    });
    assert!(
        settled.elapsed() < waited[3],
        "settlement waited {:?} on a projection whose next attempt was {:?} away",
        settled.elapsed(),
        waited[3]
    );

    let result = world.run_json(run, "result.json");
    assert_eq!(result["state"], "complete", "{result}");
    assert!(
        result["nodes"]
            .as_array()
            .expect("result nodes")
            .iter()
            .all(|node| node["status"] == "done"),
        "the refusing destination changed a node's settlement: {result}"
    );
    assert_eq!(
        dispatched(&world, run),
        ["work", "later"],
        "the refusing destination changed what executed"
    );

    // And the planner was told, which is what makes a projection nobody took something
    // anyone can fix. A run that settles under an outage is exactly the run whose record a
    // reader trusts, so the outage reaches the planner from inside the schedule rather than
    // being dropped when the run ends part-way through an interval.
    assert_eq!(
        outages_raised(&world, run),
        1,
        "the planner was told {} times about the outage this run settled under",
        outages_raised(&world, run)
    );
}

/// A closing run's terminal snapshot is projected inside its closeout window, rather than
/// on a schedule written for a run that is still going.
///
/// The spacing exists to stop a refusing destination being asked again and again while a
/// run lasts, and a run that is ending is the opposite case: the window it has left is
/// bounded whatever the store does, so the schedule is suspended inside it. A terminal
/// snapshot left to sit out a minute-long interval inside a two-second window is a board
/// that stays wrong for good, which is the record an operator reads to see what became of
/// their plan.
#[test]
fn a_terminal_projection_is_attempted_at_closeout_rather_than_left_to_a_long_interval() {
    let run = "writeback-backoff-closeout";
    let (world, project) =
        a_run_whose_destination_can_start_refusing("store-writeback-backoff-closeout", run);

    let outage = starts_refusing(&world, run, "come back for the last one");
    let waited = retry_intervals(&world, run, &outage, 4, Duration::from_secs(90));
    outage.replied();

    // The destination returns while the worker is part-way through an interval at least as
    // long as the last one it waited out, so nothing it has already scheduled can reach the
    // store before this run ends.
    stops_refusing(&world);
    world.release("work.go");
    world.until("the graph to settle", |world| {
        world.events_of(run, "node-settled").len() == 2
    });
    let settled = Instant::now();
    world.until_store("the terminal settlement to reach the board", |world| {
        world.store_tasks(&project).iter().all(|task| {
            task["item"]["status"]["category"] == "done"
                && task["item"]["metadata"]["onepipeline.settlement"].is_object()
        })
    });
    assert!(
        settled.elapsed() < waited[3],
        "the terminal projection took {:?} to reach the board, which is the interval the \
         worker was part-way through rather than the closeout window",
        settled.elapsed()
    );
    // The nodes settling is not the run settling: the driver writes its result
    // after them, so the document this reads is written strictly later than the
    // wait above returned. Timed before this, so what the interval bound above
    // measures is unchanged.
    world.until("the run to write its result", |world| {
        world.run_file(run, "result.json").is_file()
    });
    assert_eq!(
        world.run_json(run, "result.json")["state"],
        "complete",
        "the projection that landed was not a settled run's"
    );
}

/// A stop asked for while a projection is waiting out a long interval answers on the
/// operator's own timescale, not the schedule's, and the destination is asked nothing more
/// for the run that was stopped.
///
/// What this cannot see is the worker's own half of it: `stop` signals the whole process
/// tree, so the driver holding that worker is gone whatever the worker would have done
/// with the request. That half — a worker leaving a wait it was part-way through, watched
/// after its stop was asked for — is
/// `writeback::tests::a_stop_reaches_a_worker_that_is_waiting_out_a_retry_interval`, which
/// holds its process open across the stop precisely because a journey cannot.
#[test]
fn a_stop_during_a_long_retry_interval_is_not_made_to_wait_it_out() {
    let run = "writeback-backoff-stop";
    let (world, _project) =
        a_run_whose_destination_can_start_refusing("store-writeback-backoff-stop", run);

    let outage = starts_refusing(&world, run, "stop me instead");
    let waited = retry_intervals(&world, run, &outage, 4, Duration::from_secs(90));
    outage.replied();

    let stop_requested_at = Instant::now();
    world.run(&["stop", run]).exited(0);
    assert!(
        stop_requested_at.elapsed() < waited[3],
        "the stop took {:?}, which is the schedule's timescale rather than the operator's: \
         the outstanding interval was longer than {:?}",
        stop_requested_at.elapsed(),
        waited[3]
    );
    assert_eq!(world.events_of(run, "run-stopped").len(), 1);

    // A worker woken out of a wait by the stop leaves rather than taking its turn at the
    // destination: the run that was asking is over, so nothing more is asked for it.
    let asked_by_the_stopped_run = attempts_asked(&world);
    let watched = Instant::now();
    while watched.elapsed() < Duration::from_secs(3) {
        onepipeline_testfakes::profile::thread::sleep(Duration::from_millis(20));
        assert_eq!(
            attempts_asked(&world),
            asked_by_the_stopped_run,
            "the destination was asked again {:?} after the run was stopped",
            watched.elapsed()
        );
    }
    world.release("work.go");
}
// llmlint: ignore-end[expensive_tests_stay_behind_their_own_edge]

/// Losing the worker's own shadow store is handled by the same best-effort boundary as
/// losing the destination: the committed graph keeps running, and the projection catches up
/// after the filesystem recovers.
///
/// The shadow store is the folder under the run every attempt opens a source over, and writes
/// the items a copy creates into; a file standing where it belongs is a path no platform will
/// make a folder of, and a failure no store classed, so it is retried on the schedule.
#[test]
fn an_unwritable_shadow_store_is_reported_retried_and_recovered() {
    let world = World::new("store-writeback-capture-retry");
    world.script("work.wait", "hold");
    let project = world.plan(
        "writeback-capture-retry",
        &plan_of(
            "writeback-capture-retry",
            vec![
                crate::harness::agent("work", &[]),
                crate::harness::agent("later", &["work"]),
            ],
        ),
    );
    world.run(&["start", &project, "--detach"]).exited(0);
    world.until("the initial projection to finish", |world| {
        world.store_tasks(&project).iter().any(|task| {
            task["item"]["metadata"]["onepipeline.id"] == "work"
                && task["item"]["status"]["category"] == "in-progress"
        })
    });

    // llmlint: ignore-block[tests_mirror_real_usage] a shadow store the worker cannot write is
    // a state a host produces on its own — a full disk, a permission change — and not one any
    // verb of this CLI can be asked to make; the journey's subject is what the run does when
    // its own local writes fail, and every claim afterwards is read off the CLI and the board.
    // The folder every attempt opens its store's shadow source over.
    let shadow = world.run_file("writeback-capture-retry", "writeback");
    std::fs::remove_dir_all(&shadow).expect("the shadow store is taken away");
    std::fs::write(&shadow, "not a folder").expect("a file makes the shadow store unwritable");
    // llmlint: ignore-end[tests_mirror_real_usage]
    world
        .run_with_stdin(
            &["reply", "writeback-capture-retry"],
            &json!({
                "version": 2,
                "commands": [{"op": "note", "id": "later", "addressee": "worker",
                              "text": "capture recovered", "deliver": "next"}]
            })
            .to_string(),
        )
        .exited(0);
    world.until("the shadow store failure to be reported", |world| {
        std::fs::read_to_string(world.run_file("writeback-capture-retry", "driver.log")).is_ok_and(
            |log| log.contains("onetaskgraph write-back failed") && log.contains("retrying"),
        )
    });

    std::fs::remove_file(&shadow).expect("the shadow store becomes writable again");
    world.until("capture recovery to be reported", |world| {
        std::fs::read_to_string(world.run_file("writeback-capture-retry", "driver.log"))
            .is_ok_and(|log| log.contains("onetaskgraph write-back recovered"))
    });
    world.until_store("the committed edit to reach the recovered store", |world| {
        world.store_tasks(&project).iter().any(|task| {
            task["item"]["metadata"]["onepipeline.id"] == "later"
                && crate::harness::carries_latest(
                    &task["item"]["metadata"]["onepipeline.context"],
                    "capture recovered",
                )
        })
    });

    assert_eq!(
        world
            .events_of("writeback-capture-retry", "edit-committed")
            .len(),
        1,
        "capture failure changed edit validation or journal commitment"
    );
    assert_eq!(
        world
            .events_of("writeback-capture-retry", "node-dispatched")
            .len(),
        1,
        "capture failure changed scheduling"
    );
    world.release("work.go");
    world.until("the unaffected run to complete", |world| {
        world
            .run_file("writeback-capture-retry", "result.json")
            .is_file()
    });
    assert_eq!(
        world.run_json("writeback-capture-retry", "result.json")["state"],
        "complete"
    );
}

/// A snapshot the store refused while it was unavailable never reaches the board once it
/// returns, when the graph has since gone back to what the board already holds.
///
/// The store classes a source whose root has gone as `refused`, so the two-edge snapshot is
/// not queued to be asked about again, and the revert publishes the graph last projected,
/// which leaves nothing to attempt. The next change to the graph — `spare` settling — is what
/// projects the graph as it then stands.
///
/// The root goes only once the worker has made an attempt, so the store it keeps for the run
/// was built while the root was there, and the outage is that store being asked about tasks
/// whose files have gone. A store built while the root is gone is a separate case, which
/// `writeback::tests::a_store_holding_a_source_it_could_not_build_is_rebuilt_once_the_source_returns`
/// holds: which of the two a journey reaches depends on when the worker's first attempt runs.
#[test]
fn a_reverted_edit_supersedes_the_refused_projection_before_store_recovery() {
    let world = World::new("store-writeback-reverted-edit");
    world.script("work.wait", "hold");
    world.script("spare.wait", "hold");
    let project = world.plan(
        "writeback-reverted-edit",
        &plan_of(
            "writeback-reverted-edit",
            vec![
                crate::harness::agent("work", &[]),
                crate::harness::agent("spare", &[]),
                crate::harness::agent("later", &["work"]),
            ],
        ),
    );
    world.run(&["start", &project, "--detach"]).exited(0);
    world.until_store("the original edge to reach the store", |world| {
        world
            .store_tasks(&project)
            .into_iter()
            .find(|task| task["item"]["metadata"]["onepipeline.id"] == "later")
            .is_some_and(|task| {
                world
                    .store_deps(task["id"].as_str().expect("later has a qualified id"))
                    .len()
                    == 1
            })
    });

    world.until("the write-back to have kept a store for the run", |world| {
        world
            .run_file("writeback-reverted-edit", "writeback-projections.jsonl")
            .is_file()
    });
    let unavailable = world.root.join("plan-store-reverted-edit-unavailable");
    renamed(
        &world.store(),
        &unavailable,
        "the store becomes unreachable",
    );
    let reparent = |deps: &[&str]| {
        world
            .run_with_stdin(
                &["reply", "writeback-reverted-edit"],
                &json!({
                    "version": 2,
                    "commands": [{"op": "reparent", "id": "later", "deps": deps}]
                })
                .to_string(),
            )
            .exited(0)
            .out_has("\"applied\"");
    };
    reparent(&["work", "spare"]);
    world.until("the changed projection to be refused", |world| {
        std::fs::read_to_string(world.run_file("writeback-reverted-edit", "driver.log")).is_ok_and(
            |log| {
                log.contains("onetaskgraph write-back failed")
                    && log.contains("the store refused it")
            },
        )
    });
    reparent(&["work"]);
    world.until("both edits to be committed before recovery", |world| {
        world
            .events_of("writeback-reverted-edit", "edit-committed")
            .len()
            == 2
    });

    renamed(&unavailable, &world.store(), "the store recovers");
    world.release("spare.go");
    world.until("write-back to report recovery", |world| {
        std::fs::read_to_string(world.run_file("writeback-reverted-edit", "driver.log"))
            .is_ok_and(|log| log.contains("onetaskgraph write-back recovered"))
    });
    let recovered_later = world
        .store_tasks(&project)
        .into_iter()
        .find(|task| task["item"]["metadata"]["onepipeline.id"] == "later")
        .expect("the recovered store still has later");
    assert_eq!(
        world
            .store_deps(
                recovered_later["id"]
                    .as_str()
                    .expect("later has a qualified id")
            )
            .len(),
        1,
        "recovery published the superseded two-edge snapshot after its one-edge replacement was committed"
    );
    world.until_store("the reverted edge to supersede the failed edit", |world| {
        world
            .store_tasks(&project)
            .into_iter()
            .find(|task| task["item"]["metadata"]["onepipeline.id"] == "later")
            .is_some_and(|task| {
                world
                    .store_deps(task["id"].as_str().expect("later has a qualified id"))
                    .len()
                    == 1
            })
    });

    world.release("work.go");
    world.until("the unchanged run to settle", |world| {
        world
            .run_file("writeback-reverted-edit", "result.json")
            .is_file()
    });
    assert_eq!(
        world.run_json("writeback-reverted-edit", "result.json")["state"],
        "complete"
    );
}

/// A store that remains unavailable cannot hold terminal run settlement past the write-back
/// closeout bound. This drives the installed CLI and real local-md sibling, then observes the
/// user's result file while the store is still absent.
#[test]
fn a_terminal_writeback_outage_expires_without_holding_run_settlement() {
    let world = World::new("store-writeback-closeout-expiry");
    world.script("work.wait", "hold");
    let project = world.plan(
        "writeback-closeout-expiry",
        &plan_of(
            "writeback-closeout-expiry",
            vec![crate::harness::agent("work", &[])],
        ),
    );
    world.run(&["start", &project, "--detach"]).exited(0);
    world.until("the work to be dispatched", |world| {
        world
            .events_of("writeback-closeout-expiry", "node-dispatched")
            .len()
            == 1
    });

    let unavailable = world.root.join("plan-store-unavailable-through-closeout");
    renamed(
        &world.store(),
        &unavailable,
        "the store becomes unreachable",
    );
    let released = std::time::Instant::now();
    world.release("work.go");
    world.until(
        "the run to settle after write-back closeout expires",
        |world| {
            world
                .run_file("writeback-closeout-expiry", "result.json")
                .is_file()
        },
    );

    assert!(
        released.elapsed() < std::time::Duration::from_secs(15),
        "the unavailable store held closeout for {:?}",
        released.elapsed()
    );
    assert!(
        !world.store().exists(),
        "the run only settled after the store became reachable"
    );
    let result = world.run_json("writeback-closeout-expiry", "result.json");
    assert_eq!(result["state"], "complete", "{result}");
    assert_eq!(result["nodes"][0]["status"], "done", "{result}");
    let log = std::fs::read_to_string(world.run_file("writeback-closeout-expiry", "driver.log"))
        .expect("the driver log is readable");
    assert!(
        log.contains("onetaskgraph write-back failed") && log.contains("the store refused it"),
        "the run settled without reporting the store's refusal: {log}"
    );
}

/// A project a run settled launches again from another runs root over the same store,
/// reading past every key the run projected — and, since entry 119, **continues** what it
/// settled rather than running it again: the node is journalled `continued` from the store
/// and nothing is dispatched.
#[test]
fn a_settled_project_launches_again_continuing_what_it_projected() {
    let first = World::new("store-writeback-relaunch-first");
    let project = first.plan(
        "writeback-relaunch",
        &plan_of(
            "writeback-relaunch",
            vec![crate::harness::agent("work", &[])],
        ),
    );
    first.run(&["start", &project, "--attach"]).settled();
    first.until("the settlement to reach the project", |world| {
        world
            .store_tasks(&project)
            .iter()
            .any(|task| task["item"]["metadata"]["onepipeline.settlement"].is_object())
    });

    let second = World::new("store-writeback-relaunch-second").with_env(
        "ONETASKGRAPH_SOURCES__PLANS__CONFIG__ROOT",
        &first.store().to_string_lossy(),
    );
    second.run(&["start", &project, "--attach"]).settled();
    assert_eq!(
        second.run_json("writeback-relaunch", "result.json")["state"],
        "complete"
    );
    assert!(
        second
            .events_of("writeback-relaunch", "node-dispatched")
            .is_empty(),
        "a settled node was dispatched again"
    );
    let continued = second.events_of("writeback-relaunch", "node-settled");
    assert_eq!(continued.len(), 1, "{continued:?}");
    assert_eq!(
        continued[0]["payload"]["continued"],
        json!({"source": "store", "run": "writeback-relaunch"}),
        "{continued:?}"
    );
}

/// A project a run retried a node of launches again, reading the lineage head's
/// definition under the root's id — its dependents' edges included — and continuing the
/// head's settlement under that same id, by the ruling entry 119 records.
///
/// The one item a lineage has carries `onepipeline.node` and `onepipeline.supersedes`
/// beside its settlement — and where the plan's own store is the destination, so does the
/// plan's task. Those are the write-back's keys and no node field answers to them, so the
/// reader skips them the way it skips the settlement; before it did, every relaunch of a
/// project a run had written to was refused for a field named `node` nobody authored. A
/// dependent of the retried node keeps its edge onto the lineage's one item, since that is
/// the item its dependency's root holds, and relaunches depending on the root's id.
#[test]
fn a_retried_project_launches_again_reading_the_lineage_head_under_the_roots_id() {
    let first = World::new("store-writeback-relaunch-retried-first");
    first.script("work.fail", "1");
    let run = "writeback-retried";
    let project = first.plan(
        run,
        &plan_of(
            run,
            vec![
                crate::harness::agent("work", &[]),
                crate::harness::agent("ship", &["work"]),
            ],
        ),
    );
    let item_of = |world: &World, node: &str| -> Value {
        world
            .store_tasks(&project)
            .into_iter()
            .find(|task| task["item"]["metadata"]["onepipeline.id"] == node)
            .unwrap_or_else(|| panic!("the board holds no item for {node}"))
    };
    let edge_onto = |world: &World, dependent: &str| -> Vec<String> {
        world
            .store_deps(
                item_of(world, dependent)["id"]
                    .as_str()
                    .expect("an item id"),
            )
            .iter()
            .map(|edge| {
                edge["to"]["id"]
                    .as_str()
                    .expect("an edge target")
                    .to_owned()
            })
            .collect()
    };
    let held_before = |world: &World| -> (String, Vec<String>) {
        (
            item_of(world, "work")["id"]
                .as_str()
                .expect("an item id")
                .to_owned(),
            edge_onto(world, "ship"),
        )
    };
    let (work_item, ship_edges) = held_before(&first);
    assert_eq!(
        ship_edges,
        vec![work_item.clone()],
        "the fixture authored no edge"
    );
    first.run(&["start", &project, "--attach"]).settled();
    first
        .run_with_stdin(
            &["reply", run],
            &json!({"version": 2, "commands": [{"op": "retry", "id": "work", "node": {
                "id": "work-2", "persona": "engineer", "task": "## What\nRedo it.\n\n## Acceptance criteria\n- It is done."
            }}]})
            .to_string(),
        )
        .exited(0);
    first.run(&["adopt", run]).settled();
    first.until(
        "the lineage's head and its dependent to reach the project",
        |world| {
            let tasks = world.store_tasks(&project);
            let settled = |node: &str, head: &str| {
                tasks.iter().any(|task| {
                    task["item"]["metadata"]["onepipeline.id"] == node
                        && task["item"]["metadata"]["onepipeline.node"] == head
                        && task["item"]["metadata"]["onepipeline.settlement"]["status"] == "done"
                })
            };
            settled("work", "work-2") && settled("ship", "ship")
        },
    );
    let tasks = first.store_tasks(&project);
    assert_eq!(
        tasks.len(),
        2,
        "the lineage holds other than one item beside its dependent: {tasks:?}"
    );
    let work = item_of(&first, "work");
    assert_eq!(
        work["id"],
        json!(work_item),
        "the retry moved the lineage's item"
    );
    assert_eq!(
        work["item"]["metadata"]["onepipeline.supersedes"],
        json!(["work"]),
        "{tasks:?}"
    );
    assert_eq!(
        edge_onto(&first, "ship"),
        vec![work_item],
        "the dependent's edge no longer names the lineage's one item"
    );
    assert_eq!(
        item_of(&first, "ship")["item"]["metadata"]["onepipeline.settlement"]["status"],
        "done",
        "the dependent did not run behind the replacement: {tasks:?}"
    );

    let second = World::new("store-writeback-relaunch-retried-second").with_env(
        "ONETASKGRAPH_SOURCES__PLANS__CONFIG__ROOT",
        &first.store().to_string_lossy(),
    );
    second.run(&["start", &project, "--attach"]).settled();
    assert_eq!(second.run_json(run, "result.json")["state"], "complete");
    // Both lineages settled `done`, so both are continued and neither is dispatched: the
    // retried one under the root's id, carrying the head's own settlement.
    assert!(
        second.events_of(run, "node-dispatched").is_empty(),
        "a settled lineage was dispatched again"
    );
    let head = first
        .events_of(run, "node-settled")
        .into_iter()
        .rfind(|event| event["labels"]["node"] == "work-2")
        .expect("the head settled");
    let continued = second
        .events_of(run, "node-settled")
        .into_iter()
        .find(|event| event["labels"]["node"] == "work")
        .expect("the lineage was continued under the root's id");
    assert_eq!(
        continued["payload"]["continued"]["source"], "store",
        "{continued}"
    );
    let mut carried = continued["payload"].clone();
    carried
        .as_object_mut()
        .expect("a payload")
        .remove("continued");
    assert_eq!(
        carried, head["payload"],
        "the continued settlement is not the head's"
    );
    // What it launched is the head's definition under the root's id: the retried node,
    // named as the plan authored it and titled by that name, carrying the task the retry
    // stated, and its dependent still depending on it by that name.
    let launched = second.run_json(run, "checkpoint.json")["state"]["graph"]["nodes"].clone();
    assert_eq!(
        launched,
        json!([
            {"id": "work", "title": "work", "task": "## What\nRedo it.\n\n## Acceptance criteria\n- It is done.", "persona": "engineer",
             "task_record": {"id": "writeback-retried-board/000-work", "title": "work"}},
            {"id": "ship", "title": "ship", "task": "## What\nDo ship.\n\n## Why\nSo the run can settle.\n\n## Acceptance criteria\n- ship is done.", "persona": "engineer", "deps": ["work"],
             "task_record": {"id": "writeback-retried-board/001-ship", "title": "ship"}},
        ]),
        "{launched}"
    );
}

/// A state a node *derives* rather than settles into reaches the board under the same
/// vocabulary a settlement does.
///
/// Held beside `every_settlement_reaches_the_board_under_its_own_word`, which drives the
/// five settlements: these are the states nothing dispatched — a node a failed dependency
/// made unsafe, a node the plan declared parked, a ready human action, and the node it
/// holds — and the words for them must be as distinct as the settled ones. `todo` and
/// `in progress` are still onetaskgraph's own categories, so those are asserted as
/// categories; the rest are names that vocabulary has none of.
#[test]
fn derived_waiting_failed_and_parked_states_reach_the_board_under_their_own_words() {
    let world = World::new("store-writeback-categories");
    let local = world.repository("local-direct", &[]);
    let local = local.checkout.to_string_lossy().into_owned();
    world.script("fails.fail", "1");
    let project = world.plan(
        "writeback-categories",
        &json!({
            "schema_version": 3,
            "name": "writeback-categories",
            "concurrency": 2,
            "goal": {"text": "Keep the board current"},
            "tasks": [
                {"id": "fails", "persona": "engineer", "task": "## What\nFail.\n\n## Acceptance criteria\n- It is done."},
                {"id": "skipped", "persona": "engineer", "task": "## What\nWait.\n\n## Acceptance criteria\n- It is done.", "deps": ["fails"]},
                {"id": "parked", "persona": "engineer", "task": "## What\nWait.\n\n## Acceptance criteria\n- It is done.", "parked": true},
                {"id": "approve", "kind": "human", "task": "Approve it."},
                {"id": "blocked", "persona": "engineer", "task": "## What\nWait.\n\n## Acceptance criteria\n- It is done.", "deps": ["approve"]},
                {"id": "cross", "persona": "engineer", "task": "## What\nWait.\n\n## Acceptance criteria\n- It is done.", "parked": true, "deps": ["run:missing#up"]},
                {"id": "hosted", "persona": "engineer", "task": "## What\nWait.\n\nKeep this body.\n\n## Acceptance criteria\n- It is done.", "parked": true, "repo": "github.com/owner/service", "title": "test: hosted", "max_turns": 7, "context": "carry this note"},
                {"id": "local", "persona": "engineer", "task": "## What\nWait.\n\n## Acceptance criteria\n- It is done.", "parked": true, "repo": local, "title": "test: local"}
            ]
        }),
    );
    let original_ids: std::collections::BTreeMap<String, String> = world
        .store_tasks(&project)
        .into_iter()
        .filter_map(|task| {
            Some((
                task["item"]["metadata"]["onepipeline.id"]
                    .as_str()?
                    .to_owned(),
                task["id"].as_str()?.to_owned(),
            ))
        })
        .collect();
    world.run(&["start", &project, "--detach"]).exited(0);
    world.until("every derived state to reach the store", |world| {
        let words = projected_words(world, &project);
        let says = |node: &str, word: &str| words.get(node).is_some_and(|held| held == word);
        let tasks = world.store_tasks(&project);
        // A node that failed is not `done`: that word used to cover both, and the run
        // reading it could not tell work that merged from work that was thrown away.
        says("fails", "failed")
            && says("parked", "parked")
            && says("skipped", "skipped")
            && says("approve", "todo")
            && says("blocked", "todo")
            && tasks.iter().all(|task| {
                task["item"]["metadata"]["onepipeline.id"] != "approve"
                    || task["item"]["status"]["category"] == "todo"
            })
            && tasks.iter().any(|task| {
                task["item"]["metadata"]["onepipeline.id"] == "cross"
                    && task["item"]["metadata"]["onepipeline.deps"] == json!(["run:missing#up"])
            })
            && tasks.iter().any(|task| {
                task["item"]["metadata"]["onepipeline.id"] == "hosted"
                    && task["item"]["repositories"] == json!(["github.com/owner/service"])
                    && task["id"] == original_ids["hosted"]
                    && task["item"]["title"] == "test: hosted"
                    && task["item"]["content"]
                        .as_str()
                        .is_some_and(|body| body.contains("Keep this body."))
                    && task["item"]["metadata"]["onepipeline.persona"] == "engineer"
                    && task["item"]["metadata"]["onepipeline.max_turns"] == 7
                    && crate::harness::carries_latest(
                        &task["item"]["metadata"]["onepipeline.context"],
                        "carry this note",
                    )
            })
            && tasks.iter().any(|task| {
                task["item"]["metadata"]["onepipeline.id"] == "local"
                    && task["item"]["metadata"]["onepipeline.repo"] == local
            })
            && {
                let project = world.store_project(&project);
                project["items"][0]["item"]["metadata"]["onepipeline.schema_version"] == 3
                    && project["items"][0]["item"]["metadata"]["onepipeline.concurrency"] == 2
                    && project["items"][0]["item"]["metadata"]["onepipeline.goal"]["text"]
                        == "Keep the board current"
                    // `name` supplied the native project title; it was not authored as
                    // metadata, so write-back must not materialise a second copy.
                    && project["items"][0]["item"]["metadata"]["onepipeline.name"].is_null()
            }
    });
}

/// A project produces the same graph a plan document of the same content
/// produced.
///
/// Field by field, against the run's own record of the plan it is executing: the
/// node fields, the dependency edges, the plan-level settings, and the lifecycle
/// node's title. The node is `parked`, so the graph is complete and nothing is
/// dispatched — what this journey is about is the mapping, not the work.
#[test]
fn a_project_reads_as_the_plan_document_of_the_same_content() {
    let world = World::new("store-mapping");
    // A real identity for the lifecycle node to name, registered the way an
    // operator registers one: `onevcs` is asked about a repository's live
    // holders before a run is minted, so a node naming an identity this host
    // does not have never reaches the mapping at all.
    world.repository("local-direct", &[]);
    let document = json!({
        "schema_version": 3,
        "name": "mapping",
        "concurrency": 2,
        "goal": {"text": "Prove the mapping"},
        "tasks": [
            {
                "id": "publish",
                "repo": "github.com/owner/service",
                "repo_type": "team",
                "workflow": "remote",
                "merge_policy": "change-auto",
                "base_branch": "main",
                "branch": "topic/publish",
                "title": "feat: publish it",
                "body": "## What\nIt publishes.",
                "draft": true,
                "persona": "engineer",
                "task": "## What\nPublish it.\n\n## Why\nUsers need it.\n\n## Acceptance criteria\n- It is done.",
                "max_turns": 12,
                "context": "the fixture moved",
                "executor": "local",
                "parked": true,
            },
            {
                "id": "audit",
                "kind": "human",
                "task": "Approve the publication.\n\n## Acceptance criteria\n- It is done.",
                "deps": ["publish"],
                "parked": true,
            },
        ],
    });
    let project = world.plan("mapping", &document);
    let task = world.store().join("tasks/mapping-board/000-publish.md");
    let held = std::fs::read_to_string(&task).expect("the task document");
    let held = held.replacen(
        "- github.com/owner/service\n",
        "- github.com/owner/service\n- github.com/owner/ignored\n",
        1,
    );
    assert!(
        held.contains("github.com/owner/ignored"),
        "the multi-repository fixture was not installed"
    );
    std::fs::write(&task, held).expect("the task names a second repository");
    world.run(&["start", &project, "--detach"]).exited(0);
    world.until("the run to settle", |world| {
        world.run_file("mapping", "result.json").is_file()
    });

    // The nodes come back in the store's own order rather than the order a
    // document listed them in, which is no difference at all: the schema says
    // the nodes are in no particular order and `deps` is what orders them. So
    // both sides are read by id before they are compared.
    let by_id = |plan: &Value| {
        let mut plan = plan.clone();
        plan["tasks"]
            .as_array_mut()
            .expect("nodes")
            .sort_by_key(|node| node["id"].as_str().unwrap_or_default().to_owned());
        plan
    };
    // Beside what the document states, each node carries the record of the task it
    // was read out of — which no document can state, because it is the task itself:
    // its native id and its title, and no key, since `local-md` has none.
    let mut read = world.run_json("mapping", "plan.json");
    for node in read["tasks"].as_array_mut().expect("nodes") {
        let record = node
            .as_object_mut()
            .expect("a node")
            .remove("task_record")
            .unwrap_or_else(|| panic!("{node} carries no task record"));
        let file = match node["id"].as_str() {
            Some("publish") => "000-publish",
            Some("audit") => "001-audit",
            other => panic!("an unexpected node {other:?}"),
        };
        let mut expected = json!({
            "id": format!("mapping-board/{file}"),
            "title": node["title"].as_str().unwrap_or_default(),
        });
        // Every repository a task names beyond its `repo` is on its record, where the
        // publication boundary reads it: the work lands in the first alone.
        if file == "000-publish" {
            expected["repositories"] =
                json!(["github.com/owner/service", "github.com/owner/ignored"]);
        }
        assert_eq!(record, expected, "{node}");
    }
    assert_eq!(
        by_id(&read),
        by_id(&document),
        "the project read as a different plan than the document of the same content"
    );
    // And what the run projected back onto the task — the lineage it names — leaves every
    // repository the task named where the store keeps them.
    assert!(
        world.store_tasks(&project).iter().any(|task| {
            let task = task.to_string();
            task.contains("\"onepipeline.id\":\"publish\"")
                && task.contains("\"onepipeline.node\":\"publish\"")
                && task.contains("github.com/owner/service")
                && task.contains("github.com/owner/ignored")
        }),
        "the write-back lost a repository the task named: {:?}",
        world.store_tasks(&project)
    );
}

/// A project bigger than one page of the store is read to its end.
///
/// A store pages, and a plan is the whole graph or it is not a plan: a launch
/// that read the first page alone would execute a prefix of the project and
/// never say which nodes it left out. The world's own `page_size` is turned down
/// so the linked store really does hand back continuation tokens — three pages of
/// tasks, and a page of edges behind each of them — rather than fitting the
/// project into one response by accident.
#[test]
fn a_project_larger_than_one_page_is_read_to_its_end() {
    let world = World::new("store-paged").with_env("ONETASKGRAPH_PAGE_SIZE", "2");
    let nodes: Vec<Value> = (0..5)
        .map(|nth| {
            let id = format!("node-{nth}");
            // A chain, so every node also has an edge to page through, and so
            // the last of them can only run if the first four were read.
            let deps: Vec<String> = (nth > 0)
                .then(|| format!("node-{}", nth - 1))
                .into_iter()
                .collect();
            json!({
                "id": id,
                "persona": "engineer",
                "title": format!("feat: ship {id}"),
                "task": format!("## What\nShip {id}.\n\n## Acceptance criteria\n- {id} ships."),
                "deps": deps,
            })
        })
        .collect();
    let project = world.plan("paged", &plan_of("paged", nodes));

    world.run(&["start", &project, "--detach"]).exited(0);
    world.until("the run to settle", |world| {
        world.run_file("paged", "result.json").is_file()
    });

    let result = world.run_json("paged", "result.json");
    let settled: Vec<String> = result["nodes"]
        .as_array()
        .expect("nodes")
        .iter()
        .filter(|node| node["status"] == "done")
        .filter_map(|node| node["id"].as_str().map(ToOwned::to_owned))
        .collect();
    assert_eq!(
        settled.len(),
        5,
        "the pages past the first did not reach the graph that executed: {result}"
    );
    // The chain the edges drew survived the paging too: every node ran after the
    // one it depends on.
    let dispatched: Vec<String> = world
        .events_of("paged", "node-dispatched")
        .into_iter()
        .filter_map(|event| event["labels"]["node"].as_str().map(ToOwned::to_owned))
        .collect();
    assert_eq!(
        dispatched,
        (0..5).map(|nth| format!("node-{nth}")).collect::<Vec<_>>(),
        "a dependency edge on a later page did not order its node"
    );
}

/// A launch whose read of the project's tasks came back partial — the store answered
/// the first page of them and failed the next — is refused before anything is
/// dispatched, and the refusal names the query that came back partial.
///
/// The page size is turned down to one so the store really does walk the tasks a page at
/// a time, and the plans source answers the first `query_tasks` call from the real store
/// and fails every later one: one answer beside one failure. A launch that ran on the
/// pages that did answer would execute a prefix of the project and never say which nodes
/// it left out.
#[test]
fn a_launch_whose_task_query_came_back_partial_is_refused_naming_the_query() {
    let world = World::new("store-partial-tasks")
        .with_env("ONETASKGRAPH_PAGE_SIZE", "1")
        .through_scripted_source();
    let project = world.plan(
        "partial",
        &plan_of(
            "partial",
            vec![
                agent("first", &[]),
                agent("second", &[]),
                agent("third", &[]),
            ],
        ),
    );
    world.store_refuses_after_first("query_tasks", &source_unreachable());

    world
        .run(&["start", &project, "--detach"])
        .exited(REFUSED)
        .err_has(&format!("`task list` of '{project}' answered in part"))
        .err_has(UNREACHABLE);
    assert_eq!(
        world.store_asked("query_tasks"),
        2,
        "the refusal did not come from a read whose first page answered and whose next \
         failed: {:?}",
        world.store_calls()
    );
    refused_before_dispatch(&world, "partial");
}

/// A launch whose read of one task's dependencies came back partial is refused before
/// anything is dispatched, naming that task's dependency query.
///
/// The first task the plan read walks the edges of depends on two others, and the page size
/// is one, so its dependencies arrive a page at a time: the plans source answers the first
/// page from the real store and fails the next. A launch that kept the edge that answered
/// would run that node before a prerequisite it never read.
#[test]
fn a_launch_whose_dependency_query_came_back_partial_is_refused_naming_the_query() {
    let world = World::new("store-partial-deps")
        .with_env("ONETASKGRAPH_PAGE_SIZE", "1")
        .through_scripted_source();
    let project = world.plan(
        "partial",
        &plan_of(
            "partial",
            vec![
                agent("first", &["second", "third"]),
                agent("second", &[]),
                agent("third", &[]),
            ],
        ),
    );
    world.store_refuses_after_first("task_dependencies", &source_unreachable());

    let first = format!("{project}/000-first");
    world
        .run(&["start", &project, "--detach"])
        .exited(REFUSED)
        .err_has(&format!("`task deps` of '{first}' answered in part"))
        .err_has(UNREACHABLE);
    let asked: Vec<Vec<String>> = world
        .store_calls()
        .into_iter()
        .filter(|call| call[0] == "task_dependencies")
        .collect();
    assert_eq!(
        asked.len(),
        2,
        "the refusal did not come from a dependency read whose first page answered and \
         whose next failed: {asked:?}"
    );
    assert!(
        asked.iter().all(|call| first.ends_with(&call[1])),
        "the two pages were not one task's dependencies: {asked:?}"
    );
    refused_before_dispatch(&world, "partial");
}

/// A refused launch left nothing behind: no run, and no dispatch of any node.
fn refused_before_dispatch(world: &World, run: &str) {
    assert!(
        !world.runs.join(run).exists(),
        "a launch whose plan could not be read left a run behind"
    );
    let dispatched: Vec<Value> = world
        .invocations()
        .into_iter()
        .filter(|call| call["tool"] != crate::harness::SCRIPTED_KEY)
        .collect();
    assert!(
        dispatched.is_empty(),
        "a launch whose plan could not be read dispatched work: {dispatched:?}"
    );
}

/// A launch that names something that is not a qualified project id is refused,
/// and told what one looks like.
///
/// A bare id names nothing a store can answer for — a store may hold several
/// sources and a native id is only unique within one — so it is refused where a
/// person typed it, before the binary is asked anything.
#[test]
fn a_project_id_that_is_not_qualified_is_refused_and_told_what_one_looks_like() {
    let world = World::new("store-unqualified");
    for typed in [
        "ship-the-widget",
        ":ship",
        "plans:",
        "Plan Store:ship",
        "plan_store:ship",
    ] {
        world
            .run(&["start", typed, "--detach"])
            .exited(REFUSED)
            .err_has(typed)
            .err_has("<source>:<native>");
    }
    assert!(
        world.runs.read_dir().expect("a runs root").next().is_none(),
        "a launch refused for its project id left a run directory behind"
    );
}

/// A launch names the project it came from, and the run's journal is still this
/// crate's.
///
/// The store holds the plan's **definition**; what the run executes is the graph
/// projected from its own journal. So the launch record names where the plan came
/// from and the run's state is read from the ledger, exactly as it was.
#[test]
fn the_launch_record_names_the_project_and_the_run_still_projects_from_its_journal() {
    let world = World::new("store-record");
    let project = world.plan(
        "record",
        &plan_of("record", vec![crate::harness::agent("build", &[])]),
    );
    world.run(&["start", &project, "--detach"]).exited(0);
    world.until("the run to settle", |world| {
        world.run_file("record", "result.json").is_file()
    });

    assert_eq!(
        world.run_json("record", "launch.json")["project"],
        project,
        "the launch record does not name the project the plan came from"
    );
    // The journal is untouched by any of this: the run's own store still carries
    // the records the engine wrote, and `status` folds them.
    assert!(
        world.run_file("record", "events.jsonl").is_file(),
        "the run journal moved"
    );
    world.run(&["status", "record"]).exited(0).out_has("record");
}

/// Related links are visible in the store but are not plan ordering edges.
#[test]
fn a_related_task_link_does_not_become_a_plan_dependency() {
    let world = World::new("store-related-edge");
    let project = world.plan(
        "related",
        &json!({
            "schema_version": 3,
            "name": "related",
            "tasks": [
                crate::harness::agent("first", &[]),
                crate::harness::agent("second", &[]),
            ],
        }),
    );
    let first = world.store().join("tasks/related-board/000-first.md");
    let held = std::fs::read_to_string(&first).expect("the first task");
    let held = held.replace(
        "project: related-board",
        "project: related-board\ndepends_on:\n  - id: 001-second\n    kind: related",
    );
    std::fs::write(first, held).expect("the real task carries a related edge");

    world.run(&["start", &project, "--detach"]).exited(0);
    let plan = world.run_json("related", "plan.json");
    let first = plan["tasks"]
        .as_array()
        .expect("tasks")
        .iter()
        .find(|node| node["id"] == "first")
        .expect("first node");
    assert!(
        first.get("deps").is_none(),
        "the related link became a plan dependency: {first}"
    );
}

/// With no reserved or usable project name, the native project id names the run.
#[test]
fn a_project_without_a_usable_name_mints_the_run_id_from_its_native_id() {
    let world = World::new("store-native-run-id");
    let project = world.plan(
        "native-run",
        &serde_json::json!({
            "schema_version": 3,
            "name": "",
            "tasks": [crate::harness::agent("build", &[])],
        }),
    );
    world.run(&["start", &project, "--detach"]).exited(0);
    assert!(
        world.runs.join("native-run-board").is_dir(),
        "the project's native id did not name the run"
    );
}

/// Every settlement reaches the board under a word of its own.
///
/// The reading this replaces. A **failed** node was projected `done` — the same word a
/// merged node gets, with only a nested `outcome: task-failed` to disagree — so a manager
/// reviewing a board saw one word for work that merged and work that was thrown away. And
/// `cancelled` covered a park as well as a stop, though only one of the two is coming
/// back.
///
/// So five settlements are driven through one run and read back off the real store, and
/// the assertion is that no two of them share a word. That is a property a mapping which
/// collapsed any pair could not have, and it is what the previous one could not state:
/// `done` for both a merge and a failure passed every assertion anybody had written.
///
/// The `cancelled` word is a **drop**'s. A node a `retry` superseded settles `cancelled`
/// too, but has no item of its own since entry 80 of `docs/contract-divergences.md`: its
/// lineage's one item reads the replacement's word under the superseded node's id, which
/// is held here beside the five.
#[test]
fn every_settlement_reaches_the_board_under_its_own_word() {
    let world = World::new("store-settlement-words");
    // A task its agent failed, and a dispatch its provider killed. Both settle the same
    // status and mean opposite things, which is the pair the nested outcome used to be the
    // only record of.
    world.script("broke.fail", "1");
    world.script(
        "abandoned.died-as",
        "provider-failure quota the subscription behind this member is exhausted",
    );
    // Held open, so a planner can supersede one and drop the other while each is still
    // the run's to act on.
    world.script("superseded.wait", "hold");
    world.script("dropped.wait", "hold");

    let name = "settlement-words";
    let project = world.plan(
        name,
        &json!({
            "schema_version": 3,
            "name": name,
            "concurrency": 4,
            "goal": {"text": "Deliver settlement-words"},
            "tasks": [
                {"id": "finished", "persona": "engineer", "task": "## What\nFinish.\n\n## Acceptance criteria\n- It is done."},
                {"id": "broke", "persona": "engineer", "task": "## What\nFail.\n\n## Acceptance criteria\n- It is done."},
                {"id": "abandoned", "persona": "engineer", "task": "## What\nLose the provider.\n\n## Acceptance criteria\n- It is done."},
                {"id": "superseded", "persona": "engineer", "task": "## What\nBe retried.\n\n## Acceptance criteria\n- It is done."},
                {"id": "dropped", "persona": "engineer", "task": "## What\nBe dropped.\n\n## Acceptance criteria\n- It is done."},
                // The planner's own idle, declared rather than raced for: a node nothing
                // dispatches, which is not the same fact as a node something stopped.
                {"id": "idled", "persona": "engineer", "task": "## What\nWait.\n\n## Acceptance criteria\n- It is done.", "parked": true},
            ],
        }),
    );
    world.run(&["start", &project, "--detach"]).exited(0);
    world.until("the held nodes to be dispatched", |world| {
        let dispatched = world.events_of(name, "node-dispatched");
        ["superseded", "dropped"].iter().all(|node| {
            dispatched
                .iter()
                .any(|event| event["labels"]["node"] == *node)
        })
    });

    // A drop takes a node out of the graph for good, and what became of it is a
    // **cancel**. That is the word a park must not share: a parked node is coming back,
    // and this one is not. A retry takes the superseded node out in the same edit that
    // puts its replacement in, and the replacement is written onto the item the superseded
    // node held.
    world
        .run_with_stdin(
            &["reply", name],
            &json!({
                "version": 2,
                "commands": [
                    {"op": "drop", "id": "dropped", "dependents": "detach"},
                    {"op": "retry", "id": "superseded", "node": {
                        "id": "replacement", "persona": "engineer", "task": "## What\nRetry it.\n\n## Acceptance criteria\n- It is done."
                    }},
                ],
            })
            .to_string(),
        )
        .exited(0);
    world.release("superseded.go");
    world.release("dropped.go");
    world.until("the run to settle", |world| {
        world.run_file(name, "result.json").is_file()
    });

    let expected = BTreeMap::from([
        ("finished", "done"),
        ("broke", "failed"),
        ("abandoned", "provider-failed"),
        ("dropped", "cancelled"),
        ("idled", "parked"),
    ]);
    world.until_store("every settlement to reach the board", |world| {
        let projected = projected_words(world, &project);
        expected
            .iter()
            .all(|(node, word)| projected.get(*node).map(String::as_str) == Some(*word))
            && projected.get("superseded").map(String::as_str) == Some("done")
    });
    let projected = projected_words(&world, &project);
    // The superseded node's lineage has one item, at its own id, saying what its
    // replacement settled — and none the replacement's id names.
    let tasks = world.store_tasks(&project);
    let lineage: Vec<&Value> = tasks
        .iter()
        .filter(|task| task["item"]["metadata"]["onepipeline.id"] == "superseded")
        .collect();
    assert_eq!(lineage.len(), 1, "{tasks:?}");
    assert_eq!(
        lineage[0]["item"]["metadata"]["onepipeline.node"], "replacement",
        "{tasks:?}"
    );
    assert!(
        !tasks
            .iter()
            .any(|task| task["item"]["metadata"]["onepipeline.id"] == "replacement"),
        "the replacement reached the board as an item of its own: {tasks:?}"
    );

    // The run's own record, so the board is being held against what actually happened
    // rather than against a second statement of the same guess.
    let result = world.run_json(name, "result.json");
    let settled = |node: &str| {
        result["nodes"]
            .as_array()
            .expect("result nodes")
            .iter()
            .find(|entry| entry["id"] == node)
            .unwrap_or_else(|| panic!("{node} is missing from {result}"))
            .clone()
    };
    assert_eq!(settled("finished")["status"], "done", "{result}");
    assert_eq!(settled("broke")["status"], "failed", "{result}");
    assert_eq!(settled("abandoned")["status"], "failed", "{result}");
    assert_eq!(
        settled("abandoned")["outcome"],
        "provider-failed",
        "{result}"
    );
    assert_eq!(settled("superseded")["status"], "cancelled", "{result}");
    assert_eq!(settled("idled")["status"], "parked", "{result}");
    // A dropped node is out of the graph, so the result names it nowhere; the journal is
    // where the run says what became of it.
    assert!(
        !result["nodes"]
            .as_array()
            .expect("result nodes")
            .iter()
            .any(|entry| entry["id"] == "dropped"),
        "{result}"
    );
    assert!(
        world
            .events_of(name, "node-settled")
            .iter()
            .any(|event| event["labels"]["node"] == "dropped"
                && event["payload"]["status"] == "cancelled"),
        "the drop settled its node under other than cancelled: {}",
        world.dump()
    );

    for (node, word) in &expected {
        assert_eq!(
            projected.get(*node).map(String::as_str),
            Some(*word),
            "the board says {node} is {:?}, and the run says it is {word}",
            projected.get(*node)
        );
    }
    // And no two of them share one, which is the assertion the old projection failed.
    let mut words: Vec<&String> = expected
        .keys()
        .filter_map(|node| projected.get(*node))
        .collect();
    words.sort();
    words.dedup();
    assert_eq!(
        words.len(),
        expected.len(),
        "two settlements reached the board as one word: {projected:?}"
    );
}

/// The word each node reached the board under, by node id, read back through the real
/// store binary: the status **name** rather than its normalised category.
fn projected_words(world: &World, project: &str) -> BTreeMap<String, String> {
    world
        .store_tasks(project)
        .into_iter()
        .filter_map(|task| {
            Some((
                task["item"]["metadata"]["onepipeline.id"]
                    .as_str()?
                    .to_owned(),
                task["item"]["status"]["name"].as_str()?.to_owned(),
            ))
        })
        .collect()
}

/// A node that published a change is settled on the board, and says what settled it —
/// whether that change landed or is still open for a person.
///
/// A change that landed reads `done`; one left open for review reads `in review`, the word a
/// board with a review column shows a review stop under (entry 168). Either way the item
/// names the change: the commit a merge landed at, and the URL an open change is read in —
/// and beside them a node with no change of its own, which claims neither.
#[test]
fn a_published_node_is_closed_carrying_the_change_that_closed_it_landed_or_not() {
    for (policy, landing, key, word, category) in [
        (
            "local-direct",
            "landed",
            "onepipeline.landing_commit",
            "done",
            "done",
        ),
        (
            "change-open",
            "unlanded",
            "onepipeline.change_url",
            "in review",
            "in-review",
        ),
    ] {
        let world = World::new(&format!("store-landing-{policy}"));
        let repo = world.repository(policy, &[]);
        world.script("service.work", "the worker wrote this\n");
        if policy == "change-open" {
            world.script("gh.opened", "");
        } else {
            world.script("gh.merged", "");
        }

        let name = "landing";
        let project = world.plan(
            name,
            // Two nodes, and deliberately of different shapes: one publishes a change and
            // one has none of its own to publish. A fixture holding only the first could
            // not tell "records what closed it" from "records this on everything".
            &plan_of(name, vec![lifecycle("service", &[]), agent("note", &[])]),
        );
        world.run(&["start", &project, "--attach"]).settled();
        world.until_store("the settlement to reach the board", |world| {
            projected_words(world, &project)
                .get("service")
                .is_some_and(|projected: &String| projected == word)
        });

        let task = |node: &str| {
            world
                .store_tasks(&project)
                .into_iter()
                .find(|task| task["item"]["metadata"]["onepipeline.id"] == node)
                .unwrap_or_else(|| panic!("{node} did not reach the board"))
        };
        let service = task("service");
        // Settled, in the store's own normalised vocabulary — which is what a board filters
        // and reports on, and what a `todo` left standing would have contradicted.
        assert_eq!(
            service["item"]["status"]["category"], category,
            "a node that settled reads otherwise on the board: {service}"
        );
        assert_eq!(
            service["item"]["metadata"]["onepipeline.landing"], landing,
            "the board does not say whether the change reached its base: {service}"
        );
        let recorded = service["item"]["metadata"][key]
            .as_str()
            .unwrap_or_else(|| {
                panic!("the board names no {key} for the change that closed it: {service}")
            })
            .to_owned();
        let result = world.run_json(name, "result.json");
        let node = result["nodes"]
            .as_array()
            .expect("result nodes")
            .iter()
            .find(|entry| entry["id"] == "service")
            .expect("the lifecycle node settled")
            .clone();
        assert_eq!(node["landing"], landing, "{result}");
        match key {
            // The commit the change reached its base at, held against the origin the merge
            // actually reached rather than against the run's own second statement of it.
            "onepipeline.landing_commit" => assert_eq!(
                recorded,
                crate::harness::git(&world, &repo.checkout, &["rev-parse", "origin/main"]).trim(),
                "the commit the board names is not the one the base branch is at"
            ),
            _ => assert_eq!(
                recorded,
                node["change_url"].as_str().unwrap_or_default(),
                "the change the board names is not the one the run recorded"
            ),
        }

        // And the node with no change of its own claims none, rather than an empty value a
        // reader would have to interpret.
        let note = task("note");
        for absent in [
            "onepipeline.landing",
            "onepipeline.landing_commit",
            "onepipeline.change_url",
        ] {
            assert_eq!(
                note["item"]["metadata"].get(absent),
                None,
                "a node with no change of its own was recorded as having {absent}: {note}"
            );
        }
    }
}

/// A projection that fails reaches the planner, and changes nothing about the run.
///
/// Both halves, because either one alone is the defect: a surface naming the project, the
/// items and the reason, and a run whose settlement is exactly what it would have been.
#[test]
fn a_projection_that_fails_raises_a_planner_surface_and_settles_the_run_unchanged() {
    let world = World::new("store-writeback-surface");
    world.script("work.wait", "hold");
    let name = "writeback-surface";
    let project = world.plan(
        name,
        &plan_of(name, vec![agent("work", &[]), agent("later", &["work"])]),
    );
    world.run(&["start", &project, "--detach"]).exited(0);
    world.until("the running state to reach the store", |world| {
        projected_words(world, &project)
            .get("work")
            .is_some_and(|word| word == "in progress")
    });

    // The store goes, and stays gone through settlement: this is the run whose *terminal*
    // projection fails, which is exactly the run a person then reads as the record.
    let unavailable = world.root.join("plan-store-gone");
    renamed(
        &world.store(),
        &unavailable,
        "the store becomes unreachable",
    );
    world.release("work.go");
    world.until("the run to settle without its store", |world| {
        world.run_file(name, "result.json").is_file()
    });

    let raised: Vec<Value> = world
        .events_of(name, "planner-surface-queued")
        .into_iter()
        .filter(|event| {
            event["payload"]["message"]
                .as_str()
                .is_some_and(|said| said.contains("did not take this run's projection"))
        })
        .collect();
    let said = raised.first().unwrap_or_else(|| {
        panic!(
            "a projection that failed outright reached nobody but the driver's log:\n{}",
            std::fs::read_to_string(world.run_file(name, "driver.log")).unwrap_or_default()
        )
    })["payload"]
        .clone();
    assert_eq!(said["kind"], "finding", "{said}");
    assert_eq!(
        said["blocking"],
        json!(false),
        "a board that is behind held the run's frontier back: {said}"
    );
    let message = said["message"].as_str().expect("a surface carries text");
    assert!(
        message.contains(&project),
        "the surface does not name the project: {message}"
    );
    for item in ["work", "later"] {
        assert!(
            message.contains(item),
            "the surface does not name the item {item}: {message}"
        );
    }
    // The reason, on **one** line, carrying what the store said of the source that could not
    // answer: the whole message is five lines, one of them the reason, and the next the class
    // and kind the store gave it. A store's failure can run to several lines of its own, and
    // they are closed up onto that one rather than read as this surface's own advice. The
    // write-back's store was built while the source's root was there and is kept for the run,
    // so a root that goes after it holds no task the update names: the store's `no-such-item`
    // failure, which it classes `refused`.
    let reason = message
        .lines()
        .find_map(|line| line.strip_prefix("reason: "))
        .unwrap_or_else(|| panic!("the surface names no reason: {message}"));
    assert_eq!(
        message.lines().count(),
        5,
        "a multi-line refusal was carried onto the surface as it was spelled: {message}"
    );
    assert!(
        reason.contains("task-update failed") && reason.contains("no task with the id"),
        "the surface dropped what the store said rather than carrying it on one line: {reason}"
    );
    assert!(
        message
            .lines()
            .any(|line| line == "class: refused, kind: no-such-item"),
        "the surface does not carry the store's class and kind: {message}"
    );
    assert!(
        message.contains("attempted again when the run's graph next changes")
            && !message.contains("retrying"),
        "the surface does not say a refused projection waits for the graph to change: {message}"
    );

    // And it is on the queue the planner actually reads, not only in the journal.
    world
        .run(&["next", name])
        .exited(0)
        .out_has("did not take this run's projection");

    // The run itself is untouched: nothing was settled, scheduled or failed on this.
    let result = world.run_json(name, "result.json");
    assert_eq!(result["state"], "complete", "{result}");
    assert!(
        result["nodes"]
            .as_array()
            .expect("result nodes")
            .iter()
            .all(|node| node["status"] == "done"),
        "the failed projection changed a node's settlement: {result}"
    );
    assert_eq!(
        world.events_of(name, "node-dispatched").len(),
        2,
        "the failed projection changed scheduling"
    );
}

/// The rule every store fixture in this suite is built to, held against fixtures that
/// break it.
///
/// A check that passed a one-project, id-equals-title fixture would be the thing it exists
/// to prevent, so each degenerate shape is stated here and the check has to name it.
// llmlint: ignore-block[tests_mirror_real_usage] there is no user-facing command behind
// this and deliberately so: what it holds is the rule the *fixtures* of this suite are
// built to, and the only way to prove that rule can fail is to hand it a fixture that
// breaks it. Driving the CLI here would exercise the projection this rule exists to make
// checkable, which every journey above already does.
#[test]
fn a_store_fixture_that_could_not_tell_a_right_answer_from_a_wrong_one_is_refused() {
    let world = World::new("store-fixture-rule");
    // Every store this suite builds, built the way every journey builds one.
    world.plan("sound", &plan_of("sound", vec![agent("work", &[])]));
    assert_eq!(
        crate::harness::undiscriminating(&world.store()),
        None,
        "the store fixture every journey here is built from does not meet its own rule"
    );
    // And the store this repository ships, which a run launches from byte for byte.
    assert_eq!(
        crate::harness::undiscriminating(&crate::harness::repo_file("examples/plan-store")),
        None,
        "the shipped example store could not tell a right answer from a wrong one"
    );

    let named = |store: &std::path::Path, fixture: &str, property: &str| {
        let said = crate::harness::undiscriminating(store).unwrap_or_else(|| {
            panic!("a fixture whose {property} could prove nothing was accepted")
        });
        assert!(
            said.contains(&format!("fixture '{fixture}'")),
            "the refusal does not name the fixture: {said}"
        );
        assert!(
            said.contains(property),
            "the refusal does not name the missing property: {said}"
        );
    };

    // One project, so an ignored project filter is indistinguishable from an honoured one.
    let lone = world.root.join("one-project-store");
    author_project(&lone, "board", "A person's own board");
    named(&lone, "one-project-store", "holds 1 project");

    // Two projects, one of which is titled with the identifier the store holds it under.
    let identical = world.root.join("id-equals-title-store");
    author_project(&identical, "board", "board");
    author_project(
        &identical,
        "another-board",
        "A board this run must not touch",
    );
    named(&identical, "board", "identifier is its own title");

    // Not a store at all.
    named(
        &world.root.join("nothing-here"),
        "nothing-here",
        "its projects directory could not be read",
    );
}

// llmlint: ignore-end[tests_mirror_real_usage]

/// The rule reads a store **live runs are writing to**, and a document caught between
/// the two halves of a replacement is not a fixture that could prove nothing.
///
/// A run projects its nodes back onto the store it launched from by handing
/// `onetaskgraph` a `project copy`, and that store's writer replaces a document in
/// place — `fs::write`, which truncates the file and then writes it again. Every
/// journey here that launches a second run against a store an earlier run of the same
/// journey is still settling therefore reads its project documents while something
/// else is halfway through rewriting one, and read once, that lands as
/// `has no front matter` against a fixture that is perfectly sound.
///
/// So the writer's own two halves are what this drives: a thread that alternates the
/// empty file the truncate leaves behind with the whole document that follows it,
/// while the rule is asked over and over. The rule has to answer for the document,
/// not for the instant it was asked in.
///
/// **The writer rests between replacements for as long as the last one took**, so the
/// document is whole for at least half of every cycle however slow the host makes the
/// truncate. A store replaces a document once per projection and moves on; a writer
/// that truncates again the instant it has written is harsher than any store, and on a
/// loaded runner it kept the document empty for longer than the rule is patient.
// llmlint: ignore-block[tests_mirror_real_usage] the subject is the fixture rule itself
// and the only way to show it can be asked mid-write is to write underneath it. The
// projection this stands in for is driven for real by the journeys above.
#[test]
fn a_project_document_being_rewritten_underneath_the_rule_is_not_a_fixture_defect() {
    let world = World::new("store-fixture-rule-mid-write");
    world.plan("sound", &plan_of("sound", vec![agent("work", &[])]));
    let store = world.store();

    // The document an earlier run of the same journey is projecting onto, and the two
    // states the store's writer leaves it in: empty, then whole.
    let rewritten = store.join("projects").join("sound-board.md");
    let whole = std::fs::read_to_string(&rewritten).expect("the fixture project is readable");
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let writing = {
        let (rewritten, whole, stop) = (rewritten.clone(), whole.clone(), stop.clone());
        std::thread::spawn(move || {
            while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                let replacing = std::time::Instant::now();
                std::fs::write(&rewritten, "").expect("the truncate half of a replacement");
                std::fs::write(&rewritten, &whole).expect("the write half of a replacement");
                // Whole for at least as long as it was not; see above.
                onepipeline_testfakes::profile::thread::sleep(replacing.elapsed());
            }
        })
    };

    let asked: Vec<String> = (0..200)
        .filter_map(|_| crate::harness::undiscriminating(&store))
        .collect();
    stop.store(true, std::sync::atomic::Ordering::Relaxed);
    writing.join().expect("the writer ends");

    // The count and the distinct reasons: 200 copies of one reason says nothing 1 does
    // not, and the failure is read in a CI log.
    let distinct: std::collections::BTreeSet<&String> = asked.iter().collect();
    assert!(
        asked.is_empty(),
        "a sound fixture was called a defect {} of 200 times because its store was \
         mid-write: {distinct:?}",
        asked.len()
    );
    // And the rule still has its teeth over the store it was just asked about.
    assert_eq!(
        crate::harness::undiscriminating(&store),
        None,
        "the store did not survive being rewritten"
    );
}

// llmlint: ignore-end[tests_mirror_real_usage]

/// A board a **stopped** run left mid-write is the product's state, and the next
/// fixture this world writes is not refused over it.
///
/// `stop` signals the whole tree, and nothing in it handles the signal — so a `project
/// copy` ended between the truncate and the rewrite of one `fs::write` leaves the earlier
/// run's board empty, and no wait settles it. [`World::plan`] once asked the fixture rule
/// of every board in the store, and on the gate it read exactly that board while standing
/// up the journey's *second* run: 5.5 s of asking, then `has no front matter` against a
/// fixture that was sound. So the rule `plan` asks is of what it wrote, and the state is
/// induced here by hand, because a signal landing inside one syscall's window is not a
/// thing to wait for.
// llmlint: ignore-block[tests_mirror_real_usage] the subject is the fixture rule's scope,
// and the state that motivates it cannot be produced on demand: it is a signal landing
// between two halves of one write. The stop is driven through the real binary; the
// half-written board is what that stop leaves when it lands there.
#[test]
fn a_board_a_stopped_run_left_mid_write_is_not_the_next_fixtures_defect() {
    let world = World::new("store-fixture-rule-stopped");
    world.script("work.wait", "hold");
    let project = world.plan("first", &plan_of("first", vec![agent("work", &[])]));
    world.run(&["start", &project, "--detach"]).exited(0);
    world.until("the run to dispatch something", |world| {
        !world.events_of("first", "node-dispatched").is_empty()
    });
    world.run(&["stop", "first"]).exited(0);
    let board = world.store().join("projects").join("first-board.md");
    std::fs::write(&board, "").expect("the half a killed copy leaves behind");

    // The next fixture stands up on the rule it is held to, and no other board's.
    world.plan("second", &plan_of("second", vec![agent("work", &[])]));

    // And the rule over the whole store still has its teeth, so a hand-authored store
    // holding that same document is still refused by name.
    let said = crate::harness::undiscriminating(&world.store())
        .unwrap_or_else(|| panic!("an empty project document was accepted as a fixture"));
    assert!(
        said.contains("fixture 'first-board'") && said.contains("has no front matter"),
        "the refusal does not name the empty board: {said}"
    );
    world.release("work.go");
}

// llmlint: ignore-end[tests_mirror_real_usage]

/// One project document, written straight rather than through [`World::plan`]: what is
/// being checked here is the rule, so the fixture has to be able to break it.
fn author_project(store: &std::path::Path, identifier: &str, title: &str) {
    let projects = store.join("projects");
    std::fs::create_dir_all(&projects).expect("a store fixture directory");
    std::fs::write(
        projects.join(format!("{identifier}.md")),
        format!("---\ntitle: {}\n---\n\n", json!(title)),
    )
    .expect("the fixture project is authored");
}

/// Two distinct carried notes that the planner context writes alike — one whose
/// paragraphs a blank line divides, one whose paragraphs a line holding a space
/// divides — with a third carried between them: withdrawing either takes out that
/// note and leaves the other two where they were carried, on the board as the
/// withdrawing driver projects it, on the board again once an adopting driver has
/// replayed the journal, and in the next dispatch that adopter composes.
#[test]
fn a_withdrawn_note_written_alike_to_another_leaves_the_other_in_carry_order() {
    let blank = "the fixture moved\n\nto fixtures/v6";
    let spaced = "the fixture moved\n \nto fixtures/v6";
    let between = "keep the loader as it is";
    // Both read as this entry in a planner context.
    let entry = "the fixture moved\n \nto fixtures/v6";
    for (case, withdrawn, left) in [
        ("blank", 0, [between, entry]),
        ("spaced", 2, [entry, between]),
    ] {
        let world = World::new(&format!("store-withdraw-alike-{case}"));
        world.script("work.wait", "hold");
        let name = format!("withdrawalike{case}");
        let project = world.plan(
            &name,
            &plan_of(
                &name,
                vec![
                    crate::harness::agent("work", &[]),
                    crate::harness::agent("later", &["work"]),
                ],
            ),
        );
        world.run(&["start", &project, "--detach"]).exited(0);
        world.until_store("work's running state to reach the store", |world| {
            projected_words(world, &project)
                .get("work")
                .is_some_and(|word| word == "in progress")
        });
        for text in [blank, between, spaced] {
            noted(&world, &name, "later", text);
        }
        let sent: Vec<u64> =
            std::fs::read_to_string(world.run_file(&name, "channel/commands.jsonl"))
                .expect("the command queue")
                .lines()
                .filter_map(|line| serde_json::from_str::<Value>(line).ok())
                .filter(|record| record["commands"][0]["op"] == "note")
                .filter_map(|record| record["id"].as_u64())
                .collect();
        assert_eq!(sent.len(), 3, "{case}: {sent:?}");
        world
            .run_with_stdin(
                &["reply", &name],
                &json!({"version": 2, "commands": [{"op": "withdraw-note",
                    "envelope": sent[withdrawn].to_string(), "index": 0,
                    "reason": "the fixture moved back"}]})
                .to_string(),
            )
            .exited(0);
        let expected = left.join("\n\n");
        let later_context = |world: &World| {
            world
                .store_tasks(&project)
                .into_iter()
                .find(|task| task["item"]["metadata"]["onepipeline.id"] == "later")
                .map(|task| task["item"]["metadata"]["onepipeline.context"].clone())
        };
        world.until_store(
            &format!("{case}: the withdrawal to reach the board"),
            |world| later_context(world) == Some(json!(expected)),
        );

        crate::harness::end_driver(&world, &name);
        let projected = |world: &World| {
            std::fs::read_to_string(world.run_file(&name, "writeback-projections.jsonl"))
                .map_or(0, |log| log.lines().count())
        };
        let before = projected(&world);
        world.run(&["adopt", &name, "--detach"]).exited(0);
        world.until_store("the adopted driver to project what it replayed", |world| {
            projected(world) > before
        });
        assert_eq!(
            later_context(&world),
            Some(json!(expected)),
            "{case}: the replayed run projected the notes left out of carry order"
        );
        world.release("work.go");
        world.until("later to be dispatched by the adopted driver", |world| {
            world.journal(&name).iter().any(|event| {
                event["labels"]["node"] == "later"
                    && event["kind"] == "turn-activity"
                    && event["payload"]["task"].is_string()
            })
        });
        let task = world
            .journal(&name)
            .into_iter()
            .find(|event| event["labels"]["node"] == "later" && event["kind"] == "turn-activity")
            .and_then(|event| event["payload"]["task"].as_str().map(str::to_owned))
            .expect("later's task");
        let notes = task
            .split_once("## Planner context")
            .and_then(|(_, context)| context.trim().split_once("\n\n"))
            .map(|(_, notes)| unattributed(notes.trim()))
            .unwrap_or_else(|| panic!("later's dispatch has no planner context:\n{task}"));
        assert_eq!(
            notes, expected,
            "{case}: the replayed run did not compose later with the notes left in carry order"
        );
    }
}

/// Three notes carried to one node — A, then B, then A again — and the first A
/// withdrawn: the board's `onepipeline.context` reads B then A as the driver that
/// applied the withdrawal projects it, and again once a driver that adopts the
/// run has replayed its journal, and the node's next dispatch, composed by that
/// adopter, is handed B then A as its planner context.
#[test]
fn a_withdrawn_carried_note_leaves_its_twin_after_the_note_between_live_and_after_replay() {
    let world = World::new("store-withdraw-twin");
    world.script("work.wait", "hold");
    let name = "withdrawtwin";
    let project = world.plan(
        name,
        &plan_of(
            name,
            vec![
                crate::harness::agent("work", &[]),
                crate::harness::agent("later", &["work"]),
            ],
        ),
    );
    world.run(&["start", &project, "--detach"]).exited(0);
    world.until_store("work's running state to reach the store", |world| {
        projected_words(world, &project)
            .get("work")
            .is_some_and(|word| word == "in progress")
    });
    let (twin, between) = (
        "the fixture moved to fixtures/v5",
        "keep the loader as it is",
    );
    for text in [twin, between, twin] {
        noted(&world, name, "later", text);
    }
    let first = std::fs::read_to_string(world.run_file(name, "channel/commands.jsonl"))
        .expect("the command queue")
        .lines()
        .find(|line| line.contains(twin))
        .and_then(|line| serde_json::from_str::<Value>(line).ok())
        .and_then(|record| record["id"].as_u64())
        .expect("the first note's envelope is queued");
    world
        .run_with_stdin(
            &["reply", name],
            &json!({"version": 2, "commands": [{"op": "withdraw-note",
                "envelope": first.to_string(), "index": 0,
                "reason": "the fixture moved back"}]})
            .to_string(),
        )
        .exited(0);
    let expected = format!("{between}\n\n{twin}");
    let later_context = |world: &World| {
        world
            .store_tasks(&project)
            .into_iter()
            .find(|task| task["item"]["metadata"]["onepipeline.id"] == "later")
            .map(|task| task["item"]["metadata"]["onepipeline.context"].clone())
    };
    world.until_store("the withdrawal to reach the board", |world| {
        later_context(world) == Some(json!(expected))
    });
    // The board holds each ruling's own words, never the attribution this run
    // composes it under — the carried notes above, and an amendment alike — so a
    // run launched from the board later inherits no reference of this one's.
    let ruling = "Keep the loader's public signature.";
    world
        .run_with_stdin(
            &["reply", name],
            &json!({"version": 4, "commands": [{"op": "amend", "id": "later", "text": ruling}]})
                .to_string(),
        )
        .exited(0);
    world.until_store("the amendment to reach the board", |world| {
        world
            .store_tasks(&project)
            .into_iter()
            .find(|task| task["item"]["metadata"]["onepipeline.id"] == "later")
            .is_some_and(|task| task["item"]["metadata"]["onepipeline.amendment"] == json!(ruling))
    });
    assert!(
        !world
            .store_tasks(&project)
            .iter()
            .any(|task| task.to_string().contains("Ruling from the")),
        "an attribution reached the board"
    );

    // Replayed: a driver taking the run over folds the journal, withdrawal and all,
    // and projects what it folded.
    crate::harness::end_driver(&world, name);
    let projected = |world: &World| {
        std::fs::read_to_string(world.run_file(name, "writeback-projections.jsonl"))
            .map_or(0, |log| log.lines().count())
    };
    let before = projected(&world);
    world.run(&["adopt", name, "--detach"]).exited(0);
    world.until_store("the adopted driver to project what it replayed", |world| {
        projected(world) > before
    });
    assert_eq!(
        later_context(&world),
        Some(json!(expected)),
        "the replayed run projected a different planner context onto the board"
    );
    world.release("work.go");
    world.until("later to be dispatched by the adopted driver", |world| {
        world.journal(name).iter().any(|event| {
            event["labels"]["node"] == "later"
                && event["kind"] == "turn-activity"
                && event["payload"]["task"].is_string()
        })
    });
    let task = world
        .journal(name)
        .into_iter()
        .find(|event| event["labels"]["node"] == "later" && event["kind"] == "turn-activity")
        .and_then(|event| event["payload"]["task"].as_str().map(str::to_owned))
        .expect("later's task");
    let notes = task
        .split_once("## Planner context")
        .and_then(|(_, context)| context.trim().split_once("\n\n"))
        .map(|(_, notes)| unattributed(notes.trim()))
        .unwrap_or_else(|| panic!("later's dispatch has no planner context:\n{task}"));
    assert_eq!(
        notes, expected,
        "the replayed run did not compose later with B then A"
    );
}

/// The carried notes of a planner context, each entry's attribution line taken
/// off once it is held to be the manager's, declinable by a reference: what the
/// notes themselves say, in the order they were composed.
fn unattributed(notes: &str) -> String {
    notes
        .split("\n\n")
        .map(|entry| {
            let (attribution, note) = entry
                .split_once('\n')
                .unwrap_or_else(|| panic!("a carried note with no attribution: {entry:?}"));
            assert!(
                attribution.starts_with("Ruling from the manager (ruling reference `c"),
                "a carried note is not under the manager's attribution: {entry:?}"
            );
            note
        })
        .collect::<Vec<_>>()
        .join("\n\n")
}

/// No assertion in these journeys is a bare presence assertion over metadata the writer
/// added: a presence assertion passes whatever the projection wrote, so it cannot fail on
/// a deletion.
///
/// Waiting for a projection to arrive is a different thing and stays allowed — a predicate
/// handed to `until_store` is a condition to wait on, and the assertions follow it — so
/// what is checked is the assertion macros alone.
// llmlint: ignore-block[tests_mirror_real_usage] the subject here is this file's own
// assertions, which is the only place the defect lives: an assertion that passes whatever
// the projection wrote cannot be caught by running anything, because it passes. Nothing
// about the crate under test is asserted, and nothing about it could be.
#[test]
fn no_write_back_assertion_is_a_bare_presence_check_over_projected_metadata() {
    // Both files that assert against a projection, so a journey moved between them is
    // still read.
    let bare: Vec<String> = [include_str!("store.rs"), include_str!("live_edit.rs")]
        .into_iter()
        .flat_map(bare_presence_assertions)
        .collect();
    assert!(
        bare.is_empty(),
        "these assertions pass whatever the projection wrote, so they cannot fail on a \
         deletion: {bare:#?}"
    );

    // And the reading has teeth: a planted one has to be found, or an empty answer above
    // means nothing. Assembled rather than written out, because this file is one of the
    // two the reading above is over — a literal one here would be found there.
    let planted = bare_presence_assertions(&format!(
        "{macro_name}(\n    task[\"metadata\"][\"onepipeline.settlement\"].is_object(),\n    \
         \"it arrived\"\n);",
        macro_name = ["assert", "!"].concat(),
    ));
    assert_eq!(
        planted.len(),
        1,
        "the reading does not find a bare presence assertion, so it proves nothing: \
         {planted:#?}"
    );
}

/// Every assertion in one source that asks only whether metadata the writer added is
/// *there*.
fn bare_presence_assertions(source: &str) -> Vec<String> {
    assertions(source)
        .into_iter()
        .filter(|invocation| {
            invocation.contains("onepipeline.")
                && ["is_object()", "is_string()", "is_array()", "is_some()"]
                    .iter()
                    .any(|shape| invocation.contains(shape))
        })
        .map(|invocation| invocation.split_whitespace().collect::<Vec<_>>().join(" "))
        .collect()
}

/// Every `assert` macro invocation in a source file, as its own text.
///
/// Braces and parentheses are matched rather than lines counted: an assertion over a
/// projection spans several lines, and a line-at-a-time reading would miss the one this
/// exists to find.
fn assertions(source: &str) -> Vec<String> {
    let bytes: Vec<char> = source.chars().collect();
    let mut found = Vec::new();
    let mut at = 0;
    while at < bytes.len() {
        let rest: String = bytes[at..].iter().take(12).collect();
        let opened = ["assert!(", "assert_eq!(", "assert_ne!("]
            .iter()
            .find(|macro_name| rest.starts_with(**macro_name))
            .copied();
        let Some(opened) = opened else {
            at += 1;
            continue;
        };
        let mut depth = 0usize;
        let mut end = at + opened.len() - 1;
        while end < bytes.len() {
            match bytes[end] {
                '(' => depth += 1,
                ')' => {
                    depth -= 1;
                    if depth == 0 {
                        break;
                    }
                }
                _ => {}
            }
            end += 1;
        }
        found.push(bytes[at..=end.min(bytes.len() - 1)].iter().collect());
        at = end + 1;
    }
    found
}
// llmlint: ignore-end[tests_mirror_real_usage]

/// Enabling the source cache changes neither unpinned plan reads — a project read by
/// `plan check` and by the launch — nor settlement projections, including a failed
/// settlement followed by recovery.
#[test]
fn a_cache_enabled_github_store_reads_and_writes_like_an_uncached_store() {
    use crate::linear_writeback::{
        from_the_launch_directory, projection_completed_after, projection_records, GitHubEndpoint,
    };

    use std::io::Write;
    use std::process::Stdio;

    let journey = |enabled: bool| {
        let world = World::new(&format!("store-github-cache-{enabled}"))
            .with_env("ONEPIPELINE_LOOPBACK_BOARD_TOKEN", "loopback-token");
        let idle = world.rendezvous("projection-idle");
        let address = std::fs::read_to_string(world.fakes.join("projection-idle.rendezvous"))
            .expect("the idle gate address");
        // llmlint: ignore-block[tests_mirror_real_usage] the dispatch requires a held step to
        // force the projection race. The real worker is held completed/idle so each cache mode
        // enters the same mutation and close-out state; actual HTTP costs remain exactly compared.
        let world = world.with_env("ONEPIPELINE_TEST_PROJECTION_IDLE_GATE", &address);
        // llmlint: ignore-end[tests_mirror_real_usage]
        world.script("anchor.wait", "hold");
        let served = GitHubEndpoint::serve(&world, &json!({}));
        let launch = world.root.join("launch");
        std::fs::create_dir_all(&launch).expect("launch directory");
        std::fs::write(launch.join("onetaskgraph.yaml"), format!(
            "sources:\n  board:\n    plugin: github-projects\n    cache:\n      enabled: {enabled}\n      dir: cache\n    config:\n      owner: generic\n      project_number: 1\n      token_env: ONEPIPELINE_LOOPBACK_BOARD_TOKEN\n      endpoint: {}/graphql\n      status_mapping:\n        todo: Todo\n        queued: Queued\n        in-progress: In Progress\n        unknown: Needs Attention\n        done: Done\n        cancelled: Canceled\n",
            served.url
        )).expect("store configuration");
        // One project read through the engine's own plan loader, twice: an unpinned read
        // is never answered from the cache, so the second costs what the first did.
        let project_reads: Vec<_> = (0..2)
            .map(|_| {
                let before = served.state()["requests"]
                    .as_array()
                    .expect("requests")
                    .len();
                let checked = from_the_launch_directory(
                    &world,
                    &launch,
                    &["plan", "check", "board:plan", "--json"],
                )
                .output()
                .expect("plan check runs");
                assert_eq!(
                    checked.status.code(),
                    Some(0),
                    "{}",
                    String::from_utf8_lossy(&checked.stderr)
                );
                let report: Value =
                    serde_json::from_slice(&checked.stdout).expect("plan check --json is JSON");
                let state = served.state();
                let requests = state["requests"].as_array().expect("requests")[before..]
                    .iter()
                    .map(|request| request["query"].clone())
                    .collect::<Vec<_>>();
                assert!(!requests.is_empty(), "the project read reached the board");
                (report, requests)
            })
            .collect();
        let start =
            from_the_launch_directory(&world, &launch, &["start", "board:plan", "--detach"]);
        world.run_on(start, "start --detach").exited(0);
        // The claim completes first; the launch's dispatch projection follows.
        // llmlint: ignore-block[tests_mirror_real_usage] task-required ordering of the actual
        // claim and dispatch projections: these handshakes establish the same idle starting state
        // before comparing real requests in cached and uncached runs.
        idle.arrived().release();
        let mut completed = Some(idle.arrived());
        // llmlint: ignore-end[tests_mirror_real_usage]
        let run = "github-edits";
        world.until("the launch projection", |_| {
            served.state()["issues"]["anchor"]["status"] == "In Progress"
        });
        world.until("the launch projection record", |world| {
            projection_completed_after(world, run, 0, "anchor")
        });
        let mut costs = Vec::new();
        for (ordinal, (id, status, evidence, projected)) in [
            ("work", "failed", "failed cache journey", "Needs Attention"),
            ("work", "done", "recovered cache journey", "Done"),
            ("other", "done", "other cache journey", "Done"),
        ]
        .into_iter()
        .enumerate()
        {
            let projected_before = projection_records(&world, run).len();
            let before = served.state()["requests"]
                .as_array()
                .expect("requests")
                .len();
            let envelope = json!({"version": 2, "commands": [{"op": "settle", "id": id,
                "outcome": status, "evidence": evidence}]})
            .to_string();
            let mut replying = world
                .cmd(&["reply", run])
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .expect("the reply starts");
            replying
                .stdin
                .take()
                .expect("the reply's stdin")
                .write_all(envelope.as_bytes())
                .expect("the settlement envelope");
            world.until("this settlement to enter the durable queue", |world| {
                std::fs::read_to_string(world.run_file(run, "channel/commands.jsonl")).is_ok_and(
                    |text| {
                        text.split_inclusive('\n')
                            .filter(|line| line.ends_with('\n'))
                            .count()
                            > ordinal
                    },
                )
            });
            // llmlint: ignore-block[tests_mirror_real_usage] the required held-step seam releases
            // the real worker only after this mutation is on the actual durable command queue.
            completed
                .take()
                .expect("the previous projection is held idle")
                .release();
            // llmlint: ignore-end[tests_mirror_real_usage]
            let replied = replying.wait_with_output().expect("the reply is answered");
            assert_eq!(
                replied.status.code(),
                Some(0),
                "{}",
                String::from_utf8_lossy(&replied.stderr)
            );
            // llmlint: ignore-block[tests_mirror_real_usage] the next real projection must finish
            // and reach idle before its requests are counted; this is the required ordering proof.
            completed = Some(idle.arrived());
            // llmlint: ignore-end[tests_mirror_real_usage]
            world.until("the settlement projection", |_| {
                let state = served.state();
                state["issues"][id]["status"] == projected
                    && state["issues"][id]["body"]
                        .as_str()
                        .is_some_and(|body| body.contains(evidence))
            });
            world.until("this settlement's projection record", |world| {
                projection_completed_after(world, run, projected_before, id)
            });
            let state = served.state();
            costs.push(
                state["requests"].as_array().expect("requests")[before..]
                    .iter()
                    .map(|request| request["query"].clone())
                    .collect::<Vec<_>>(),
            );
        }
        world.release("anchor.go");
        // llmlint: ignore-block[tests_mirror_real_usage] the required idle-boundary seam orders
        // the terminal projection and claim release after the final edit; no request-count or
        // result assertion is suppressed or changed by these controls.
        completed
            .take()
            .expect("the final edit projection is held idle")
            .release();
        // Terminal status and released claim each finish before the run exits.
        idle.arrived().release();
        idle.arrived().release();
        // llmlint: ignore-end[tests_mirror_real_usage]
        world.until("the run settlement", |world| {
            world.run_file(run, "result.json").is_file()
        });
        let result = world.run_json(run, "result.json");
        assert_eq!(result["state"], "complete", "{result}");
        let mut state = served.state();
        // Retained claims differ by launch even when caching changes no store behavior.
        // Verify those coordinates before normalizing only them for the cross-run comparison.
        let claim = world.run_json(run, "writeback-landed.json")["project_metadata"]
            ["onepipeline.driver"]
            .clone();
        let launch = world.run_json(run, "launch.json");
        assert_eq!(claim["pid"], launch["pid"], "{claim}");
        assert_eq!(claim["session"], world.session, "{claim}");
        assert_eq!(claim["record_version"], 1, "{claim}");
        assert_eq!(claim["released"], true, "{claim}");
        claim["claimed_at"]
            .as_str()
            .expect("claim instant")
            .parse::<onevcs::host_query::Timestamp>()
            .expect("the claim records an instant");
        let mut comparable = claim.clone();
        comparable["pid"] = json!(0);
        comparable["session"] = json!("launch-session");
        comparable["claimed_at"] = json!("launch-instant");
        let body = state["issues"]["plan"]["body"]
            .as_str()
            .expect("project body");
        assert!(body.contains(&claim.to_string()), "{body}");
        state["issues"]["plan"]["body"] =
            json!(body.replace(&claim.to_string(), &comparable.to_string()));
        (
            project_reads,
            state["issues"].clone(),
            state["requests"].as_array().expect("requests").len(),
            costs,
        )
    };
    let uncached = journey(false);
    let cached = journey(true);
    assert_eq!(
        cached, uncached,
        "unpinned reads and projections must retain their results and request costs"
    );
}
