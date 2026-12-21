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

use crate::harness::{
    agent, double, lifecycle, onevcs_binary, plan_of, posix_script, shell_path, World,
};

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
             --attach --dag-graph '{dag}' --pr-author-graph '{drafting}' || exit 71\n\
             ONEPIPELINE_LAUNCHER_SESSION='{session}' \"$ONEPIPELINE_FAKE_CLI_BIN\" flow run -- \
             sh -c 'CLAUDE_CODE_SESSION_ID=nested-joined gh api usage/joined >/dev/null' \
             || exit 72\n",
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
    // A `flow run` inside the flow's program joins it rather than registering another, and its
    // program is the flow's too, under the session the joined flow's record holds.
    labelled(
        probe(&all, "joined"),
        &[("onepipeline.flow", "usage")],
        session,
    );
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
        // The driver's own scope, never the observer's it exports for that graph.
        assert_eq!(
            label(record, "onepipeline.scope"),
            Some("driver"),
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

/// The reply drafter the engine dispatches to answer review comments, for a run launched in a
/// flow, makes its call under the run, the node whose draft holds the comments, scope
/// `review-reply`, the drafting's own attempt and the run's flow, and under the session that
/// launched the run.
#[test]
fn the_reply_drafter_records_its_request_for_the_node_whose_draft_holds_the_comments() {
    let (world, store) = recorded(crate::stacked_drafts::team_world("usage-reply"));
    world.script("turn.gh", "Draft one terse reply\treply\n");
    world.script("a.work", "first draft\n");
    world.script("b.work", "second draft\n");
    let run = "usagereply";
    let mut plan = plan_of(run, vec![lifecycle("a", &[]), lifecycle("b", &[])]);
    plan["concurrency"] = json!(1);
    let path = world.plan(run, &plan);
    let program = posix_script(
        &world.root,
        "reply-flow",
        &format!(
            "\"$ONEPIPELINE_FAKE_CLI_BIN\" start '{path}' --attach --review-reply-graph \
             '{graph}' >/dev/null || exit 70\n",
            graph = world.review_reply_graph(),
        ),
    );
    let mut started = world.cmd(&[
        "flow",
        "run",
        "--name",
        "replies",
        "--session",
        &world.session,
        "--",
        "sh",
        &shell_path(&program),
    ]);
    started.current_dir(&world.project);
    world.run_on(started, "flow run replies").exited(0);
    assert_eq!(
        world.run_json(run, "launch.json")["flow"],
        "replies",
        "{}",
        world.dump()
    );
    let host = crate::review::host(&world, run, &["a", "b"]);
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
            ("onepipeline.flow", "replies"),
        ],
        world.session.as_str(),
    );
    // The `review` and `reply` verbs drive nothing, and their own gh calls name the run they
    // resolved.
    let resolved: Vec<&Value> = all
        .iter()
        .filter(|record| {
            matches!(label(record, "onepipeline.verb"), Some("review" | "reply"))
                && record["tool"] == "onevcs"
        })
        .collect();
    assert!(
        !resolved.is_empty(),
        "review and reply made no gh call: {all:#?}"
    );
    for record in resolved {
        assert_eq!(label(record, "onepipeline.run_id"), Some(run), "{record:#}");
    }
}

/// A launch that recorded no session sets none: what it launches is recorded under the
/// session `onevcs-usage` resolves from its own environment, as any process is. And an
/// inherited label set that is not one is passed over, by the driver and by what it launches.
#[test]
fn a_launch_that_recorded_no_session_leaves_the_session_to_the_environment() {
    let (world, store) = recorded(World::new("usage-unowned"));
    world.write_graphs();
    world.script("turn.gh", "Do solo.\tagent\n");
    let run = "unowned";
    let path = world.plan(run, &plan_of(run, vec![agent("solo", &[])]));
    let mut command = world.agentgraph_cmd(&["start", &path, "--attach"]);
    command
        .env_remove("ONEPIPELINE_LAUNCHER_SESSION")
        .env(onevcs_usage::LABELS_ENV, "not a label set");
    world.run_on(command, "start unowned").exited(0);
    let recorded = world.run_json(run, "launch.json")["session"].clone();
    assert!(
        recorded == "" || recorded == "unknown",
        "the launch recorded a session: {recorded}"
    );
    let all = records(&store);
    let agent = probe(&all, "agent");
    assert_eq!(agent["manager_session"], OTHER_MANAGER, "{agent:#}");
    assert_eq!(label(agent, "onepipeline.node"), Some("solo"), "{agent:#}");
    assert_eq!(label(agent, "owner"), None, "{agent:#}");
}

/// A run launched in a flow under one manager session, with its plan on a GitHub Projects
/// board, whose driver is killed while it still has a node to dispatch, and which a fresh
/// `drive-run` drives on from a process whose launcher, harness and manager sessions each name
/// another: that process's own gh and board requests, and the agent it dispatches, are all
/// recorded under the session the run's launch recorded — and its board requests carry the
/// verb, the run and the flow beside the source that sent them.
#[test]
fn a_run_driven_on_by_another_process_records_under_the_session_its_launch_recorded() {
    use crate::github_world_support::{described, GitHub};
    const TOKEN_ENV: &str = "ONEPIPELINE_LOOPBACK_BOARD_TOKEN";
    let name = "usage-drive";
    let onevcs = onevcs_binary().to_string_lossy().into_owned();
    let world = World::new(name)
        .with_env(TOKEN_ENV, "loopback-token")
        .with_env(
            "ONETASKGRAPH_WRITE_POLICY__CHECK_COMMAND",
            &format!("{onevcs},boundary,check,--destination,public,--input,-"),
        )
        .with_env(
            "ONETASKGRAPH_WRITE_POLICY__VISIBILITY_COMMAND",
            &format!("{onevcs},boundary,inspect,--input,-,--json"),
        );
    let (world, store) = recorded(world);
    world.write_graphs();
    world.repository("change-open", &[]);
    world.script("harness.work", "the worker wrote this");
    world.script("harness.body", "## What\nRead off the diff.");
    world.script("turn.hold", "");
    world.script("turn.hold-what", "Do anchor.");
    world.script("turn.gh", "Do after.\tagent\n");
    let task = |id: &str| {
        format!("## What\nDo {id}.\n\n## Why\nSo the run can settle.\n\n## Acceptance criteria\n- {id} is done.")
    };
    let github = GitHub::serve(
        &world,
        &json!({
            "owner": "owner",
            "repositories": {"owner/service": "private"},
            "boards": {"1": {"public": false}},
            "issues": [
                {"id": "plan", "repository": "owner/service", "title": name, "board": 1,
                 "status": "Todo", "parent": null,
                 "body": described("## Plan\n- Drive it on.", &json!({
                     "onetaskgraph.classification": "private",
                     "onepipeline.schema_version": onepipeline::plan::PLAN_SCHEMA_VERSION,
                     "onepipeline.concurrency": 1,
                     "onepipeline.goal": {"text": "Deliver the plan"},
                 }))},
                {"id": "anchor", "repository": "owner/service", "title": "chore: anchor",
                 "board": 1, "status": "Todo", "parent": "plan",
                 "body": described(&task("anchor"), &json!({"onepipeline.id": "anchor",
                     "onepipeline.persona": "engineer",
                     "onetaskgraph.classification": "private"}))},
                {"id": "after", "repository": "owner/service", "title": "feat: after",
                 "board": 1, "status": "Todo", "parent": "plan",
                 "body": described(&task("after"), &json!({"onepipeline.id": "after",
                     "onepipeline.persona": "engineer",
                     "onetaskgraph.classification": "private"}))},
            ],
        }),
    );
    let launch = world.root.join("launch-directory");
    std::fs::create_dir_all(&launch).expect("the launch directory");
    std::fs::write(
        launch.join("onetaskgraph.yaml"),
        format!(
            "sources:\n  board:\n    plugin: github-projects\n    visibility: private\n    \
             config:\n      owner: owner\n      project_number: 1\n      \
             repository: owner/service\n      token_env: {TOKEN_ENV}\n      endpoint: {}\n      \
             status_mapping:\n        todo: Todo\n        queued: Queued\n        \
             in-progress: In Progress\n        unknown: Needs Attention\n        \
             done: Done\n        cancelled: Canceled\n",
            github.board(1),
        ),
    )
    .expect("the store configuration");
    let from_launch = |args: &[&str]| {
        let mut command = world.agentgraph_cmd(args);
        for (key, _) in std::env::vars_os() {
            if key.to_string_lossy().starts_with("ONETASKGRAPH_") {
                command.env_remove(key);
            }
        }
        command
            .current_dir(&launch)
            .env_remove("ONETASKGRAPH_DEFAULT_SOURCES")
            .env_remove(format!(
                "ONETASKGRAPH_SOURCES__{}__PLUGIN",
                crate::harness::STORE_SOURCE.to_uppercase()
            ))
            .env_remove(crate::harness::store_root_env());
        command
    };
    let program = posix_script(
        &world.root,
        "drive-flow",
        "\"$ONEPIPELINE_FAKE_CLI_BIN\" start board:plan --detach >/dev/null || exit 71\n",
    );
    let started = from_launch(&[
        "flow",
        "run",
        "--name",
        "driven",
        "--session",
        &world.session,
        "--",
        "sh",
        &shell_path(&program),
    ]);
    world.run_on(started, "flow run driven").exited(0);
    world.until("anchor to dispatch", |world| {
        !world.events_of(name, "node-dispatched").is_empty()
    });
    let launched = world.run_json(name, "launch.json");
    assert_eq!(launched["flow"], "driven", "{launched:#}");
    assert_eq!(launched["session"], world.session.as_str(), "{launched:#}");
    let driver = launched["pid"]
        .as_u64()
        .and_then(|pid| u32::try_from(pid).ok())
        .expect("the run names its driver");
    crate::harness::end_process(driver);
    let before = records(&store).len();

    // Driven on by a process every session variable of which names another session.
    let mut driving = from_launch(&["drive-run", name, "--adopt"]);
    driving.env("ONEPIPELINE_LAUNCHER_SESSION", OTHER_LAUNCHER);
    let mut driving = world.spawn_owned(&mut driving).expect("drive-run starts");
    world.release("turn.go");
    world.release("turn.settle");
    // Until the driver has made each request this journey reads — its agent's, its own gh
    // call for the node it publishes, and a board request — rather than until it lets the run
    // go, which waits out the write-back's floor for nothing this journey reads.
    let made = |all: &[Value], tool: &str, node: Option<&str>| {
        all[before..].iter().any(|record| {
            record["tool"] == tool
                && label(record, "onepipeline.verb") == Some("drive-run")
                && node.is_none_or(|node| label(record, "onepipeline.node") == Some(node))
        })
    };
    world.until("the driver's requests to be recorded", |_| {
        let all = records(&store);
        all.iter().any(|record| record["route"] == "/usage/agent")
            && made(&all, "onevcs", Some("after"))
            && made(&all, "onetaskgraph", None)
    });
    let _ = driving.kill();
    let _ = driving.wait();

    let all = records(&store);
    let driven: Vec<&Value> = all[before..]
        .iter()
        .filter(|record| {
            label(record, "onepipeline.run_id") == Some(name)
                && label(record, "onepipeline.verb") == Some("drive-run")
        })
        .collect();
    for (tool, what) in [("onevcs", "gh call"), ("onetaskgraph", "board request")] {
        let own: Vec<&&Value> = driven
            .iter()
            .filter(|record| record["tool"] == tool)
            .collect();
        assert!(
            !own.is_empty(),
            "the driving process recorded no {what}: {all:#?}"
        );
        for record in own {
            assert_eq!(
                record["manager_session"],
                world.session.as_str(),
                "{record:#}"
            );
            assert_eq!(
                label(record, "onepipeline.flow"),
                Some("driven"),
                "{record:#}"
            );
            assert_eq!(
                label(record, "onepipeline.scope"),
                Some("driver"),
                "{record:#}"
            );
            assert_ne!(
                label(record, "onepipeline.node"),
                Some("stale"),
                "{record:#}"
            );
        }
    }
    assert!(
        driven.iter().any(|record| record["tool"] == "onetaskgraph"
            && label(record, "onetaskgraph.source") == Some("board")),
        "{driven:#?}"
    );
    assert!(
        driven.iter().any(|record| record["tool"] == "onevcs"
            && label(record, "onepipeline.node") == Some("after")),
        "no gh call of the driver's was recorded for the node it published: {driven:#?}"
    );
    let agent = probe(&all, "agent");
    assert_eq!(
        agent["manager_session"],
        world.session.as_str(),
        "{agent:#}"
    );
    assert_eq!(label(agent, "onepipeline.node"), Some("after"), "{agent:#}");
    assert_eq!(
        label(agent, "onepipeline.flow"),
        Some("driven"),
        "{agent:#}"
    );
    for record in &all {
        for other in [OTHER_MANAGER, OTHER_HARNESS, OTHER_LAUNCHER] {
            assert_ne!(record["manager_session"], other, "{record:#}");
        }
    }
}
