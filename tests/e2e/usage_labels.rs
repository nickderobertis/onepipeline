//! Every GitHub request a run makes is recorded for what drove it: the engine's own, through
//! the `onevcs` and `onetaskgraph` it links, and those of every process it launches, through a
//! `gh` shim — each under the manager session that launched the run.
//!
//! The record is `onevcs-usage`'s, written into a scratch store (`ONEVCS_USAGE_DIR`). The host
//! is `fake-gh`, which writes the debug lines `onevcs` reads a `gh`'s requests from, and the
//! board is the GitHub Projects loopback. Each stand-in for a launched process — the agent, a
//! lifecycle step, the observer, the drafting graph, the reply drafter, a command node's program
//! and a flow's own program — makes one `gh api usage/<who>` through the shim `onevcs usage shim
//! install` wrote ahead of `fake-gh` on its `PATH`, under a harness session id of its own, as a
//! nested agent-harness session exports one. Every command this suite runs carries a manager
//! session, a harness session and a label set of its own in the environment, none of which may
//! reach a record.

// llmlint: ignore-file[e2e_not_mocked] the layer under test is the engine's labelling of its own
// requests and of the environment it hands what it launches, and both are real here: the
// compiled binary drives a real launch, the linked `onevcs` and `onetaskgraph` write the
// records, and the shim is the released `onevcs` binary's. What stands in is GitHub — `fake-gh`
// and the loopback board, because an offline check may not reach the hosted API — and the paid
// agent turn. `harness.rs` carries the same suppression and the full rationale.

#![cfg(unix)]

use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use crate::harness::{agent, double, onevcs_binary, plan_of, posix_script, shell_path, World};

/// The session every command of these worlds is otherwise run under: none may reach a record.
const OTHER_MANAGER: &str = "other-manager";
/// The harness session every command is otherwise run under.
const OTHER_HARNESS: &str = "other-harness";
/// The launcher session a command names where the journey says it names another.
const OTHER_LAUNCHER: &str = "other-launcher";

/// Where the records of `world` are kept, and the shim and the `gh` behind it, ahead of
/// everything else on its commands' `PATH`; and an inherited label set holding a repository's
/// key and a stale engine key.
fn recorded(world: World) -> (World, PathBuf) {
    let store = world.root.join("usage-store");
    let shim = world.root.join("usage-shim");
    let gh = world.root.join("usage-gh");
    std::fs::create_dir_all(&gh).expect("the gh directory");
    std::os::unix::fs::symlink(double("fake-gh"), gh.join("gh")).expect("gh is fake-gh");
    let installed = std::process::Command::new(onevcs_binary())
        .args(["usage", "shim", "install", "--dir"])
        .arg(&shim)
        .env("ONEVCS_HOME", world.onevcs_home())
        .output()
        .expect("onevcs runs");
    assert!(
        installed.status.success(),
        "{}",
        String::from_utf8_lossy(&installed.stderr)
    );
    world.script("gh.debug", "");
    let world = world
        .with_path_ahead(&[shim, gh])
        .with_env(onevcs_usage::DIR_ENV, &store.display().to_string())
        .with_env(onevcs_usage::MANAGER_SESSION_ENV, OTHER_MANAGER)
        .with_env("CLAUDE_CODE_SESSION_ID", OTHER_HARNESS)
        .with_env(
            onevcs_usage::LABELS_ENV,
            &json!({"owner": "ci", "onepipeline.node": "stale"}).to_string(),
        );
    (world, store)
}

/// Every record in `store`.
fn records(store: &Path) -> Vec<Value> {
    let mut all = Vec::new();
    let Ok(days) = std::fs::read_dir(store.join("records")) else {
        return all;
    };
    for day in days {
        for hour in std::fs::read_dir(day.expect("a day").path()).expect("a day reads") {
            let text = std::fs::read_to_string(hour.expect("an hour").path()).expect("an hour");
            all.extend(
                text.lines()
                    .map(|line| serde_json::from_str::<Value>(line).expect("a record")),
            );
        }
    }
    all
}

fn label<'a>(record: &'a Value, key: &str) -> Option<&'a str> {
    record["labels"][key].as_str()
}

/// The one record of `who`'s `gh api usage/<who>`.
fn probe<'a>(all: &'a [Value], who: &str) -> &'a Value {
    let route = format!("/usage/{who}");
    let found: Vec<&Value> = all
        .iter()
        .filter(|record| record["route"] == route)
        .collect();
    assert_eq!(found.len(), 1, "{who} made one recorded call: {all:#?}");
    assert_eq!(found[0]["tool"], "onevcs-gh", "{:#}", found[0]);
    found[0]
}

/// `record` carries exactly `expected` of the engine's keys, the repository's own key, and
/// the manager session `session`.
fn labelled(record: &Value, expected: &[(&str, &str)], session: &str) {
    for key in [
        "onepipeline.run_id",
        "onepipeline.project",
        "onepipeline.scope",
        "onepipeline.node",
        "onepipeline.step",
        "onepipeline.attempt",
        "onepipeline.flow",
    ] {
        let wanted = expected
            .iter()
            .find(|(name, _)| *name == key)
            .map(|(_, v)| *v);
        assert_eq!(label(record, key), wanted, "{key}: {record:#}");
    }
    assert_eq!(label(record, "owner"), Some("ci"), "{record:#}");
    assert_eq!(record["manager_session"], session, "{record:#}");
}

/// A lifecycle node with one declared step.
fn stepped(id: &str) -> Value {
    json!({
        "id": id,
        "repo": "service",
        "title": format!("feat: ship {id}"),
        "steps": [
            {"id": "implement", "persona": "engineer",
             "task": format!("## What\nImplement {id}.\n\n## Acceptance criteria\n- {id} is implemented.")},
        ],
    })
}

/// A run launched in a flow — the flow started with `flow run --session`, the launch under
/// that one manager session — labels every request: the flow's own program's, the engine's own
/// gh calls for its node work, and those of the agent, the lifecycle step, the observer, the
/// drafting graph and a command node's program, each with its run, project, scope, node, step
/// and attempt where it has one, its flow, the repository's inherited key kept and the stale
/// engine key replaced; and every one of them under the launch's manager session, none under
/// the sessions the commands' environments named.
#[test]
fn a_run_in_a_flow_records_every_request_for_what_drove_it_under_its_manager_session() {
    let (world, store) = recorded(World::new("usage-flow"));
    world.write_graphs();
    world.repository("change-open", &[]);
    world.script("harness.work", "the worker wrote this");
    world.script("harness.body", "## What\nRead off the diff.");
    world.script(
        "turn.gh",
        "Do build.\tagent\nImplement service.\tstep\nObserve this run\tobserver\n\
         Read this branch's diff\tdrafter\n",
    );
    let probe_script = posix_script(
        &world.root,
        "probe",
        "CLAUDE_CODE_SESSION_ID=nested-command exec gh api usage/command >/dev/null\n",
    );
    let run = "usageflow";
    let path = world.plan(
        run,
        &plan_of(
            run,
            vec![
                agent("build", &[]),
                stepped("service"),
                json!({"id": "probe", "kind": "command",
                       "command": [probe_script.display().to_string()]}),
            ],
        ),
    );
    let program = posix_script(
        &world.root,
        "flow",
        &format!(
            "CLAUDE_CODE_SESSION_ID=nested-flow gh api usage/flow >/dev/null || exit 70\n\
             ONEPIPELINE_LAUNCHER_SESSION='{session}' \"$ONEPIPELINE_FAKE_CLI_BIN\" start '{path}' \
             --attach --dag-graph '{dag}' --pr-author-graph '{drafting}' || exit 71\n",
            session = world.session,
            dag = world.dag_graph(),
            drafting = world.pr_author_graph(),
        ),
    );
    let mut command = world.agentgraph_cmd(&[
        "flow",
        "run",
        "--name",
        "usage",
        "--session",
        &world.session,
        "--",
        "sh",
        &shell_path(&program),
    ]);
    command.env("ONEPIPELINE_LAUNCHER_SESSION", OTHER_LAUNCHER);
    world.run_on(command, "flow run usage").exited(0);
    assert_eq!(world.changes_opened().len(), 1, "{}", world.dump());

    let all = records(&store);
    let session = world.session.as_str();
    let project = world.run_json(run, "launch.json")["project"]
        .as_str()
        .expect("the run's project")
        .to_owned();
    let of_run = [
        ("onepipeline.run_id", run),
        ("onepipeline.project", project.as_str()),
        ("onepipeline.flow", "usage"),
    ];
    let with = |more: &[(&'static str, &'static str)]| -> Vec<(&str, &str)> {
        of_run.iter().copied().chain(more.iter().copied()).collect()
    };
    labelled(
        probe(&all, "flow"),
        &[("onepipeline.flow", "usage")],
        session,
    );
    labelled(
        probe(&all, "agent"),
        &with(&[
            ("onepipeline.scope", "node"),
            ("onepipeline.node", "build"),
            ("onepipeline.attempt", "1"),
        ]),
        session,
    );
    labelled(
        probe(&all, "step"),
        &with(&[
            ("onepipeline.scope", "node"),
            ("onepipeline.node", "service"),
            ("onepipeline.step", "implement"),
            ("onepipeline.attempt", "1"),
        ]),
        session,
    );
    labelled(
        probe(&all, "observer"),
        &with(&[("onepipeline.scope", "observer")]),
        session,
    );
    labelled(
        probe(&all, "drafter"),
        &with(&[
            ("onepipeline.scope", "pr-author"),
            ("onepipeline.node", "service"),
            ("onepipeline.attempt", "1"),
        ]),
        session,
    );
    labelled(
        probe(&all, "command"),
        &with(&[("onepipeline.node", "probe")]),
        session,
    );

    // The engine's own gh calls, through the onevcs it links: the verb, the run and its flow,
    // and the node its publication was for.
    let own: Vec<&Value> = all
        .iter()
        .filter(|record| {
            record["tool"] == "onevcs" && label(record, "onepipeline.run_id") == Some(run)
        })
        .collect();
    assert!(
        !own.is_empty(),
        "the engine recorded no gh call of its own: {all:#?}"
    );
    for record in &own {
        assert_eq!(
            label(record, "onepipeline.verb"),
            Some("start"),
            "{record:#}"
        );
        assert_eq!(
            label(record, "onepipeline.flow"),
            Some("usage"),
            "{record:#}"
        );
        assert_eq!(record["manager_session"], session, "{record:#}");
    }
    assert!(
        own.iter()
            .any(|record| label(record, "onepipeline.node") == Some("service")),
        "no gh call of the engine's was recorded for the node it published: {own:#?}"
    );

    // Nothing anywhere carries a session the commands' environments named, or the stale key.
    for record in &all {
        for other in [OTHER_MANAGER, OTHER_HARNESS, OTHER_LAUNCHER] {
            assert_ne!(record["manager_session"], other, "{record:#}");
        }
        assert!(
            !record["manager_session"]
                .as_str()
                .unwrap_or_default()
                .starts_with("nested-"),
            "{record:#}"
        );
        assert_ne!(
            label(record, "onepipeline.node"),
            Some("stale"),
            "{record:#}"
        );
    }
}

/// The reply drafter the engine dispatches to answer review comments makes its call under the
/// run, the node whose draft holds the comments, scope `review-reply` and the drafting's own
/// attempt, and under the session that launched the run.
#[test]
fn the_reply_drafter_records_its_request_for_the_node_whose_draft_holds_the_comments() {
    let (world, store) = recorded(crate::stacked_drafts::team_world("usage-reply"));
    world.script("turn.gh", "Draft one terse reply\treply\n");
    let run = "usagereply";
    let (_, host) = crate::review_reply::launched_with_replies(&world, run);
    let left = crate::review_reply::conversation(1301, 1);
    crate::review::add(&host, 1, left.clone());
    crate::review::review(&world, run);
    let envelope = json!({"version": 3, "commands": [{"op": "decline", "id": "a",
        "comments": [crate::review_reply::named(&left)], "reason": "out of scope"}]})
    .to_string();
    let declined = world.run_with_stdin_on(world.agentgraph_cmd(&["reply", run]), &envelope);
    assert_eq!(declined.code, 0, "{}\n{}", declined.stdout, declined.stderr);

    let all = records(&store);
    let recorded_project = world.run_json(run, "launch.json")["project"]
        .as_str()
        .expect("the run's project")
        .to_owned();
    labelled(
        probe(&all, "reply"),
        &[
            ("onepipeline.run_id", run),
            ("onepipeline.project", recorded_project.as_str()),
            ("onepipeline.scope", "review-reply"),
            ("onepipeline.node", "a"),
            ("onepipeline.attempt", "1"),
        ],
        world.session.as_str(),
    );
}
