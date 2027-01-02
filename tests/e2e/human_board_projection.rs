//! A plan-owned human item filed onto the human-task boards through a real launch: a plan held
//! in its own `plans` source raises the item of its `kind: human` node, and the engine projects
//! that item through the linked store into the configured human-task source — never into the
//! plans source its plan lives in — carrying the repositories its plan's tasks name, so the
//! store's human-task routes classify and place it, and a link back to its plan.
//!
//! Four plans, one per placement: a task of a public repository lands on the public board; one
//! of a private repository on the private board; one spanning both is filed privately with no
//! public tracker issue; and one of an organization's repository follows that organization's
//! route into its tracker, Linear.
//!
//! GitHub is `tests/e2e/github_world.py` and Linear is `tests/e2e/linear_loopback.rs`, each
//! reached by the real plugin the engine links; everything else is the compiled binary, the
//! real linked store, and the real `onevcs` answering what each repository's visibility is.

// llmlint: ignore-file[e2e_not_mocked] `World` substitutes `oneagentgraph` at its subprocess
// boundary and nothing inside the crate under test, which is driven as a real compiled binary.
// GitHub and Linear are the loopbacks beside this file — real HTTP on real sockets, reached by
// the real `github-projects` and `linear` plugins the engine links — because an offline check may
// not reach the hosted APIs. `harness.rs` carries the same suppression and the full rationale.

use serde_json::{json, Map, Value};

use crate::harness::World;
use crate::linear_loopback::Linear;
use crate::linear_writeback::{from_the_launch_directory, KEY_ENV, STATES, STATUSES};
use crate::private_github_home::{described, metadata_of, GitHub};
use crate::review_reply::hours_ago;

const TOKEN_ENV: &str = "ONEPIPELINE_LOOPBACK_BOARD_TOKEN";
/// The host the store's projection authority names, and the one this journey runs as.
const HOST: &str = "projection-host";
/// The board every plan is held on, declared private, and the repository its plans are filed in.
const PLANS_BOARD: u64 = 1;
const PLANS_REPOSITORY: &str = "owner/plans";
/// The public human-task board, the human-task source, and its repository.
const PUBLIC_BOARD: u64 = 2;
const PUBLIC_REPOSITORY: &str = "owner/app";
/// The private human-task board, and its repository.
const PRIVATE_BOARD: u64 = 3;
const PRIVATE_REPOSITORY: &str = "owner/secret";
/// The organization's repository, whose human tasks its route sends to Linear.
const ORG_REPOSITORY: &str = "acme/widget";

/// The four placements: each plan's name, and the repository each of its work tasks names, one
/// task a repository listed.
const CASES: &[(&str, &[&str])] = &[
    ("public-plan", &[PUBLIC_REPOSITORY]),
    ("private-plan", &[PRIVATE_REPOSITORY]),
    // Out of order and with a repository twice: the item carries each once, sorted.
    (
        "mixed-plan",
        &[PRIVATE_REPOSITORY, PUBLIC_REPOSITORY, PUBLIC_REPOSITORY],
    ),
    ("org-plan", &[ORG_REPOSITORY]),
];

/// The plan no run launches.
const UNLAUNCHED: &str = "unlaunched-plan";

fn title_of(name: &str) -> String {
    format!("Approve the {name}")
}

/// The seeded issues: each plan's project and its one human task, and each human board's own
/// project, under which a planless or a plan-owned human task is filed.
fn seeded_issues() -> Vec<Value> {
    let mut issues = vec![
        json!({"id": "public-home", "repository": PUBLIC_REPOSITORY, "title": "Human work",
               "board": PUBLIC_BOARD, "status": "Todo", "parent": null,
               "body": described("## Plan\n- Work for people.", &json!({}))}),
        json!({"id": "private-home", "repository": PRIVATE_REPOSITORY,
               "title": "Private human work", "board": PRIVATE_BOARD, "status": "Todo",
               "parent": null,
               "body": described("## Plan\n- Private work for people.", &json!({}))}),
    ];
    for (name, repositories) in CASES {
        issues.push(json!({
            "id": name, "repository": PLANS_REPOSITORY, "title": name, "board": PLANS_BOARD,
            "status": "Todo", "parent": null,
            "body": described("## Plan\n- Ask a person.", &json!({
                "onetaskgraph.classification": "private",
                "onepipeline.schema_version": onepipeline::plan::PLAN_SCHEMA_VERSION,
                "onepipeline.concurrency": 1,
                "onepipeline.goal": {"text": "Have a person approve it"},
            })),
        }));
        // The human step names no repository, as a human node may not; the plan's work does,
        // one parked task a repository, so nothing dispatches while the step waits.
        issues.push(json!({
            "id": format!("{name}-approve"), "repository": PLANS_REPOSITORY,
            "title": title_of(name), "board": PLANS_BOARD, "status": "Todo", "parent": name,
            "body": described(
                "Approve it, which only a person can do.",
                &json!({"onepipeline.id": "approve", "onepipeline.kind": "human",
                        "onetaskgraph.classification": "private",
                        "onetaskgraph.repositories": []})),
        }));
        for (at, repository) in repositories.iter().enumerate() {
            issues.push(json!({
                "id": format!("{name}-work-{at}"), "repository": repository,
                "title": format!("chore: work {at}"), "board": PLANS_BOARD, "status": "Todo",
                "parent": name,
                "body": described(
                    &format!("## What\nDo work {at}.\n\n## Why\nSo the plan ships.\n\n\
                              ## Acceptance criteria\n- work {at} is done."),
                    &json!({"onepipeline.id": format!("work-{at}"),
                            "onepipeline.persona": "engineer", "onepipeline.parked": true,
                            "onetaskgraph.classification": "private"})),
            }));
        }
    }
    // A plan no run launches, whose one task names the private repository: a human task it
    // owns reads it, once, where no run on the host holds what it reached at launch.
    issues.push(json!({
        "id": UNLAUNCHED, "repository": PLANS_REPOSITORY, "title": UNLAUNCHED,
        "board": PLANS_BOARD, "status": "Todo", "parent": null,
        "body": described("## Plan\n- Nobody launched it.", &json!({
            "onetaskgraph.classification": "private",
            "onepipeline.schema_version": onepipeline::plan::PLAN_SCHEMA_VERSION,
            "onepipeline.goal": {"text": "Stay unlaunched"},
        })),
    }));
    issues.push(json!({
        "id": format!("{UNLAUNCHED}-work"), "repository": PRIVATE_REPOSITORY,
        "title": "chore: unlaunched work", "board": PLANS_BOARD, "status": "Todo",
        "parent": UNLAUNCHED,
        "body": described(
            "## What\nDo it.\n\n## Why\nIt waits.\n\n## Acceptance criteria\n- it is done.",
            &json!({"onepipeline.id": "work", "onepipeline.persona": "engineer",
                    "onetaskgraph.classification": "private"})),
    }));
    // Work the public plan withdrew names the private repository, and decides nothing.
    issues.push(json!({
        "id": "public-plan-withdrawn", "repository": PRIVATE_REPOSITORY,
        "title": "chore: withdrawn", "board": PLANS_BOARD, "status": "Canceled",
        "parent": "public-plan",
        "body": described(
            "## What\nDo withdrawn.\n\n## Why\nIt was.\n\n## Acceptance criteria\n- none.",
            &json!({"onepipeline.id": "withdrawn", "onepipeline.persona": "engineer",
                    "onetaskgraph.classification": "private"})),
    }));
    issues
}

fn board_source(
    github: &GitHub,
    name: &str,
    visibility: &str,
    number: u64,
    repository: &str,
    extra: &str,
) -> String {
    format!(
        "  {name}:\n    plugin: github-projects\n    visibility: {visibility}\n{extra}    config:\n      \
         owner: owner\n      project_number: {number}\n      repository: {repository}\n      \
         token_env: {TOKEN_ENV}\n      endpoint: {}\n      status_mapping:\n        todo: Todo\n        \
         queued: Queued\n        in-progress: In Progress\n        unknown: Needs Attention\n        \
         done: Done\n        cancelled: Canceled\n      priority_mapping:\n        urgent: Urgent\n        \
         high: High\n        medium: Medium\n        low: Low\n",
        github.board(number)
    )
}

/// The store the launch directory configures: the plans board, the public human-task source
/// whose human-task routes send private work to the private board and the organization's work to
/// Linear, and each destination's host-local projection authority.
fn configuration(
    github: &GitHub,
    linear: &Linear,
    intents: &std::path::Path,
    plans_reachable: bool,
) -> String {
    let authority = |project: &str, directory: &str| {
        format!(
            "    task_projection:\n      host: {HOST}\n      directory: {}\n      project: {project}\n",
            intents.join(directory).display()
        )
    };
    let plans_endpoint = github.board(PLANS_BOARD);
    let routes = format!(
        "    routes:\n      - classification: private\n        to: human-private\n        \
         purpose: human-task\n      - repositories: [github.com/acme/*]\n        to: org\n        \
         purpose: human-task\n{}",
        authority("public-home", "public")
    );
    format!(
        "sources:\n{}{}{}  org:\n    plugin: linear\n{}    config:\n      api_key_env: {KEY_ENV}\n      \
         team: {}\n      endpoint: {}\n      status_mapping:\n        backlog:     {{ task: Proposed,        project: Proposal }}\n        \
         draft:       {{ task: Backlog,         project: Idea }}\n        todo:        {{ task: Todo,            project: Planned }}\n        \
         queued:      {{ task: Queued,          project: Accepted }}\n        in-progress: In Progress\n        \
         unknown:     {{ task: Needs Attention, project: Blocked }}\n        done:        {{ task: Done,            project: Completed }}\n        \
         cancelled:   Canceled\n",
        board_source(github, "plans", "private", PLANS_BOARD, PLANS_REPOSITORY, "")
            .replace(
                &github.board(PLANS_BOARD),
                if plans_reachable {
                    &plans_endpoint
                } else {
                    "http://127.0.0.1:9/graphql"
                },
            ),
        board_source(
            github,
            "human-public",
            "public",
            PUBLIC_BOARD,
            PUBLIC_REPOSITORY,
            &routes
        ),
        board_source(
            github,
            "human-private",
            "private",
            PRIVATE_BOARD,
            PRIVATE_REPOSITORY,
            &authority("private-home", "private"),
        ),
        authority(&linear.project_id(), "org"),
        crate::linear_loopback::TEAM,
        linear.endpoint(),
    )
}

/// The issues GitHub holds that no seed put there: what the projections filed, by node id.
fn filed_on(state: &Value) -> Map<String, Value> {
    let seeded: Vec<String> = seeded_issues()
        .iter()
        .map(|issue| issue["id"].as_str().unwrap().to_owned())
        .collect();
    state["issues"]
        .as_object()
        .expect("the model's issues")
        .iter()
        .filter(|(id, _)| !seeded.contains(id))
        .map(|(id, issue)| (id.clone(), issue.clone()))
        .collect()
}

/// The node ids of the issues board `number` holds an item for.
fn on_board(state: &Value, number: u64) -> Vec<String> {
    state["boards"][number.to_string()]["items"]
        .as_array()
        .expect("the board's items")
        .iter()
        .filter_map(|item| state["items"][item.as_str()?]["content"].as_str())
        .map(str::to_owned)
        .collect()
}

/// The one open item plan `name`'s run raised, read from the host's human-item store.
fn item_of(world: &World, launch: &std::path::Path, name: &str) -> Value {
    item_of_key(world, launch, &format!("run:{name}#approve"))
}

/// The one item raised under `dedup_key`, read from the host's human-item store.
fn item_of_key(world: &World, launch: &std::path::Path, dedup_key: &str) -> Value {
    let list = from_the_launch_directory(world, launch, &["human-items", "list", "--json"]);
    let listed = world.run_on(list, "human-items list");
    listed.exited(0).err_lacks("its projection into");
    let all: Vec<Value> = serde_json::from_str(&listed.stdout).expect("a JSON listing");
    let mine: Vec<&Value> = all
        .iter()
        .filter(|view| view["item"]["dedup_key"] == dedup_key)
        .collect();
    assert_eq!(mine.len(), 1, "one item is raised as {dedup_key}: {all:#?}");
    mine[0]["item"].clone()
}

/// Launch every plan from the launch directory, each raising its human node's item, and project
/// each onto the human-task source its plan's repositories route it to.
// llmlint: ignore[expensive_tests_stay_behind_their_own_edge] one journey launching four plans read out of a GitHub board and projecting their human items through the linked `github-projects` and `linear` plugins: it exercises `taskgraph`, `human_items` and `driver` together through the compiled CLI, so the crate is the narrowest edge it can honestly sit behind, as for `private_github_home`; it runs in about three seconds.
#[test]
fn a_plan_owned_human_item_is_filed_on_the_board_its_plan_repositories_route_it_to() {
    let onevcs = crate::harness::onevcs_binary()
        .to_string_lossy()
        .into_owned();
    let world = World::new("human-board-projection")
        .with_env("HOSTNAME", HOST)
        .with_env("ONETASKGRAPH_HOST", HOST)
        .with_env(TOKEN_ENV, "loopback-token")
        .with_env(KEY_ENV, "a-loopback-key")
        .with_env(
            "ONETASKGRAPH_WRITE_POLICY__CHECK_COMMAND",
            &format!("{onevcs},boundary,check,--destination,public,--input,-"),
        )
        .with_env(
            "ONETASKGRAPH_WRITE_POLICY__VISIBILITY_COMMAND",
            &format!("{onevcs},boundary,inspect,--input,-,--json"),
        );
    // What each repository's visibility is, as this host's `onevcs` answers it.
    std::fs::create_dir_all(world.onevcs_home()).expect("the onevcs home");
    std::fs::write(
        world.onevcs_home().join("rules.yml"),
        "version: 4\nrules:\n  - match: {owner: owner, name: app}\n    visibility: public\n  \
         - match: {owner: owner, name: secret}\n    visibility: private\n  \
         - match: {owner: acme}\n    visibility: public\n  \
         - match: {owner: owner}\n    visibility: private\n\
         default:\n  publication: local-direct\n  approvals: none\n",
    )
    .expect("the visibility rules");
    // Every repository a plan's work names is registered on this host, as a launch resolves it.
    world.extra_repository("app");
    world.extra_repository("secret");
    let widget = world.extra_repository("widget").checkout;
    let org_checkout = world.root.join("acme-widget");
    let cloned = std::process::Command::new("git")
        .arg("clone")
        .arg("--quiet")
        .arg(&widget)
        .arg(&org_checkout)
        .status()
        .expect("git runs");
    assert!(cloned.success(), "the organization's checkout is cloned");
    world.register(&org_checkout, Some("https://github.com/acme/widget.git"));
    let host_config = world.root.join("xdg/onepipeline");
    std::fs::create_dir_all(&host_config).expect("the host configuration's directory");
    std::fs::write(
        host_config.join("config.yaml"),
        "human_items:\n  enabled: true\n  task_source: human-public\n",
    )
    .expect("the host's human-item configuration");

    let github = GitHub::serve(
        &world,
        &json!({
            "owner": "owner",
            "repositories": {PLANS_REPOSITORY: "private", PUBLIC_REPOSITORY: "public",
                             PRIVATE_REPOSITORY: "private", ORG_REPOSITORY: "public"},
            "boards": {PLANS_BOARD.to_string(): {"public": false},
                       PUBLIC_BOARD.to_string(): {"public": true, "priority": true},
                       PRIVATE_BOARD.to_string(): {"public": false, "priority": true}},
            "issues": seeded_issues(),
        }),
    );
    let linear = Linear::serve(
        STATES,
        STATUSES,
        "Organization work",
        "Work for acme.",
        "Planned",
    );
    let launch = world.root.join("launch-directory");
    let intents = world.root.join("intents");
    for dir in [&launch, &intents] {
        std::fs::create_dir_all(dir).expect("a directory");
    }
    std::fs::write(
        launch.join("onetaskgraph.yaml"),
        configuration(&github, &linear, &intents, true),
    )
    .expect("the store configuration");

    // The host refuses the record of what was projected — a directory stands where it goes — so
    // every later state of these items is projected from content rebuilt, not recorded.
    let record = world.runs.join("human-items/projected.json");
    std::fs::create_dir_all(&record).expect("a directory where the record goes");
    for (name, _) in CASES {
        let start = from_the_launch_directory(
            &world,
            &launch,
            &["start", &format!("plans:{name}"), "--attach"],
        );
        let started = world.run_on(start, &format!("start {name}"));
        // A refusal is said by the driver and leaves the item unbound: either fails here.
        started
            .exited(0)
            .err_lacks("its projection into")
            .err_has("could not be recorded");
        let item = item_of(&world, &launch, name);
        assert!(
            item["tracker"]["url"]
                .as_str()
                .is_some_and(|url| url.starts_with("http")),
            "the item of {name} is bound to no tracker: {item:#}\nstderr: {}\nunsupported: {}",
            started.stderr,
            github.state()["unsupported"]
        );
    }

    let state = github.state();
    let filed = filed_on(&state);
    let titled = |name: &str| -> Vec<(&String, &Value)> {
        filed
            .iter()
            .filter(|(_, issue)| issue["title"] == title_of(name))
            .collect()
    };
    // Every filed human task links its own plan, by the address its plan's project answers at.
    let links_its_plan = |name: &str, body: &str| {
        let plan_number = state["issues"][name]["number"]
            .as_u64()
            .unwrap_or_else(|| panic!("plan {name} has a number: {:#}", state["issues"][name]));
        let link =
            format!("[plans:{name}](https://github.com/{PLANS_REPOSITORY}/issues/{plan_number})");
        assert!(
            body.contains(&link),
            "{name}'s task does not link {link}:\n{body}"
        );
    };

    // Public: one issue, in the public repository, on the public board alone.
    let public = titled("public-plan");
    assert_eq!(public.len(), 1, "{filed:#?}");
    let (id, issue) = public[0];
    assert_eq!(issue["repository"], PUBLIC_REPOSITORY, "{issue:#}");
    assert!(
        on_board(&state, PUBLIC_BOARD).contains(id),
        "{:#}",
        state["boards"]
    );
    assert!(
        !on_board(&state, PRIVATE_BOARD).contains(id),
        "{:#}",
        state["boards"]
    );
    assert_eq!(issue["parent"], "public-home", "{issue:#}");
    links_its_plan("public-plan", issue["body"].as_str().unwrap());

    // Private, and private and public together: each filed privately, in the private repository
    // on the private board, with no public tracker issue anywhere.
    for name in ["private-plan", "mixed-plan"] {
        let private = titled(name);
        assert_eq!(private.len(), 1, "{name}: {filed:#?}");
        let (id, issue) = private[0];
        assert_eq!(issue["repository"], PRIVATE_REPOSITORY, "{name}: {issue:#}");
        assert!(
            on_board(&state, PRIVATE_BOARD).contains(id),
            "{name}: {:#}",
            state["boards"]
        );
        assert!(
            !on_board(&state, PUBLIC_BOARD).contains(id),
            "{name}: {:#}",
            state["boards"]
        );
        links_its_plan(name, issue["body"].as_str().unwrap());
    }
    // The mixed item carries each repository its plan's work names once, in origin order.
    let (_, mixed) = titled("mixed-plan")[0];
    assert_eq!(
        metadata_of(mixed["body"].as_str().unwrap())["onetaskgraph.repositories"],
        json!(["github.com/owner/app", "github.com/owner/secret"]),
        "{mixed:#}"
    );

    // The organization's: filed in its tracker alone, linking its plan.
    let org = titled("org-plan");
    assert!(
        org.is_empty(),
        "the organization's task reached GitHub: {org:#?}"
    );
    let in_linear: Vec<(String, String, String)> = linear
        .issues()
        .into_iter()
        .filter(|(_, title, _)| *title == title_of("org-plan"))
        .collect();
    assert_eq!(in_linear.len(), 1, "{:#?}", linear.issues());
    links_its_plan("org-plan", &in_linear[0].2);

    // Nothing public carries any private plan's work: the public repository and board hold the
    // public plan's task and the board's own project alone.
    let public_repository: Vec<&String> = filed
        .iter()
        .filter(|(_, issue)| issue["repository"] == PUBLIC_REPOSITORY)
        .map(|(id, _)| id)
        .collect();
    assert_eq!(public_repository, vec![id_of(&public)], "{filed:#?}");
    let mut held = on_board(&state, PUBLIC_BOARD);
    held.sort();
    let mut expected = vec!["public-home".to_owned(), id_of(&public).clone()];
    expected.sort();
    assert_eq!(held, expected, "{:#}", state["boards"]);
    // And nothing was filed into the plans source.
    assert!(
        filed
            .values()
            .all(|issue| issue["repository"] != PLANS_REPOSITORY),
        "a human task was filed among the plans: {filed:#?}"
    );
    let public_id = id_of(&public).clone();
    let filed_count = filed.len();

    // With no record of what it was filed with, completing the public item projects the content
    // its first try kept — its plan's link and repositories as its run read them at launch —
    // which the store's intent accepts only when it is the content first filed, closing that
    // issue rather than filing a second.
    let item = item_of(&world, &launch, "public-plan");
    let complete = from_the_launch_directory(
        &world,
        &launch,
        &["human-items", "complete", item["id"].as_str().unwrap()],
    );
    world
        .run_on(complete, "complete the public item")
        .exited(0)
        .err_lacks("its projection into");
    let state = github.state();
    assert_eq!(
        state["issues"][&public_id]["state"], "CLOSED",
        "{:#}",
        state["issues"][&public_id]
    );
    assert_eq!(filed_on(&state).len(), filed_count, "{:#}", state["issues"]);

    std::fs::remove_dir(&record).expect("the directory where the record goes");

    // A plan no run on the host holds, which cannot be read, is a refusal: the item is held with
    // nothing filed anywhere, and its next write, once the plan reads again, files it where its
    // plan routes it.
    let raised = world.root.join("raised.json");
    std::fs::write(
        &raised,
        json!({
            "schema_version": 1, "dedup_key": "recovered", "kind": "task",
            "title": "Decide recovered", "body": "What recovered needs from a person.",
            "priority": "high",
            "owner": {"session": "mgr", "run": null, "plan": format!("plans:{UNLAUNCHED}")},
            "block": {"scope": "nothing"}, "approval": null,
        })
        .to_string(),
    )
    .expect("the raised item");
    let raise = |reachable: bool| {
        std::fs::write(
            launch.join("onetaskgraph.yaml"),
            configuration(&github, &linear, &intents, reachable),
        )
        .expect("the store configuration");
        let command = from_the_launch_directory(
            &world,
            &launch,
            &["human-items", "raise", "--input", raised.to_str().unwrap()],
        );
        world.run_on(command, "raise a plan-owned item")
    };
    raise(false)
        .exited(0)
        .err_has(&format!("its plan plans:{UNLAUNCHED} could not be read"));
    let state = github.state();
    assert_eq!(filed_on(&state).len(), filed_count, "{:#}", state["issues"]);
    assert!(
        linear
            .issues()
            .iter()
            .all(|(_, title, _)| title != "Decide recovered"),
        "{:#?}",
        linear.issues()
    );
    raise(true).exited(0).err_lacks("its projection into");
    let state = github.state();
    let recovered: Vec<(String, Value)> = filed_on(&state)
        .into_iter()
        .filter(|(_, issue)| issue["title"] == "Decide recovered")
        .collect();
    assert_eq!(recovered.len(), 1, "{:#}", state["issues"]);
    let (id, issue) = &recovered[0];
    assert!(
        on_board(&state, PRIVATE_BOARD).contains(id),
        "{:#}",
        state["boards"]
    );
    assert_eq!(issue["repository"], PRIVATE_REPOSITORY, "{issue:#}");
    let plan_number = state["issues"][UNLAUNCHED]["number"].as_u64().unwrap();
    assert!(
        issue["body"].as_str().unwrap().contains(&format!(
            "[plans:{UNLAUNCHED}](https://github.com/{PLANS_REPOSITORY}/issues/{plan_number})"
        )),
        "{issue:#}"
    );
    let recovered_id = id.clone();

    // Recorded this time: completing the recovered item is projected with the content its
    // record kept, and the store's intent closes the task it filed — with its plan unreadable,
    // so content rebuilt from the plan would be refused rather than projected.
    std::fs::write(
        launch.join("onetaskgraph.yaml"),
        configuration(&github, &linear, &intents, false),
    )
    .expect("the store configuration");
    let recovered_item = item_of_key(&world, &launch, "recovered");
    let complete = from_the_launch_directory(
        &world,
        &launch,
        &[
            "human-items",
            "complete",
            recovered_item["id"].as_str().unwrap(),
        ],
    );
    world
        .run_on(complete, "complete the recovered item")
        .exited(0)
        .err_lacks("its projection into")
        .err_lacks("could not be read");
    let state = github.state();
    assert_eq!(
        state["issues"][&recovered_id]["state"], "CLOSED",
        "{:#}",
        state["issues"][&recovered_id]
    );
    assert_eq!(
        filed_on(&state).len(),
        filed_count + 1,
        "{:#}",
        state["issues"]
    );

    // An owner plan that is no qualified id is refused before anything is read or filed, and
    // the item is held as recorded.
    std::fs::write(
        &raised,
        json!({
            "schema_version": 1, "dedup_key": "unqualified", "kind": "task",
            "title": "Decide unqualified", "body": "What it needs from a person.",
            "priority": "high",
            "owner": {"session": "mgr", "run": null, "plan": "no-source"},
            "block": {"scope": "nothing"}, "approval": null,
        })
        .to_string(),
    )
    .expect("the raised item");
    raise(true)
        .exited(0)
        .err_has("its plan no-source is not one to read");
    let held = item_of_key(&world, &launch, "unqualified");
    assert_eq!(held["state"], "open", "{held:#}");
    assert!(held["tracker"].is_null(), "{held:#}");
    let state = github.state();
    assert_eq!(
        filed_on(&state).len(),
        filed_count + 1,
        "{:#}",
        state["issues"]
    );
    assert!(
        linear
            .issues()
            .iter()
            .all(|(_, title, _)| title != "Decide unqualified"),
        "{:#?}",
        linear.issues()
    );
}

fn id_of<'a>(one: &[(&'a String, &Value)]) -> &'a String {
    one[0].0
}

/// A plan held where its source answers no address — `local-md` answers a path, not a link a
/// reader can follow — is linked from its filed human task by its qualified id instead.
// llmlint: ignore[expensive_tests_stay_behind_their_own_edge] one raise through the compiled CLI, the linked store and the `github-projects` plugin against the loopback, beside the journey above and behind the same edge for the same reason; it runs in about a second.
#[test]
fn a_plan_whose_source_answers_no_address_is_linked_by_its_qualified_id() {
    let onevcs = crate::harness::onevcs_binary()
        .to_string_lossy()
        .into_owned();
    let world = World::new("human-board-unaddressed-plan")
        .with_env("HOSTNAME", HOST)
        .with_env("ONETASKGRAPH_HOST", HOST)
        .with_env(TOKEN_ENV, "loopback-token")
        .with_env(
            "ONETASKGRAPH_WRITE_POLICY__CHECK_COMMAND",
            &format!("{onevcs},boundary,check,--destination,public,--input,-"),
        )
        .with_env(
            "ONETASKGRAPH_WRITE_POLICY__VISIBILITY_COMMAND",
            &format!("{onevcs},boundary,inspect,--input,-,--json"),
        );
    std::fs::create_dir_all(world.onevcs_home()).expect("the onevcs home");
    std::fs::write(
        world.onevcs_home().join("rules.yml"),
        "version: 4\nrules:\n  - match: {owner: owner, name: app}\n    visibility: public\n\
         default:\n  publication: local-direct\n  approvals: none\n",
    )
    .expect("the visibility rules");
    // The repository the plan's work names is registered on this host, so its visibility is
    // what `onevcs` answers.
    world.extra_repository("app");
    let host_config = world.root.join("xdg/onepipeline");
    std::fs::create_dir_all(&host_config).expect("the host configuration's directory");
    std::fs::write(
        host_config.join("config.yaml"),
        "human_items:\n  enabled: true\n  task_source: human-public\n",
    )
    .expect("the host's human-item configuration");

    let plan = world.plan(
        "unaddressed-plan",
        &json!({"name": "unaddressed-plan", "tasks": [
            {"id": "work", "title": "chore: work", "repo": format!("github.com/{PUBLIC_REPOSITORY}")},
        ]}),
    );
    let home = json!({"id": "public-home", "repository": PUBLIC_REPOSITORY,
                      "title": "Human work", "board": PUBLIC_BOARD, "status": "Todo",
                      "parent": null,
                      "body": described("## Plan\n- Work for people.", &json!({}))});
    let github = GitHub::serve(
        &world,
        &json!({
            "owner": "owner",
            "repositories": {PUBLIC_REPOSITORY: "public"},
            "boards": {PUBLIC_BOARD.to_string(): {"public": true, "priority": true}},
            "issues": [home],
        }),
    );
    let launch = world.root.join("launch-directory");
    let intents = world.root.join("intents");
    for dir in [&launch, &intents] {
        std::fs::create_dir_all(dir).expect("a directory");
    }
    let authority = format!(
        "    task_projection:\n      host: {HOST}\n      directory: {}\n      project: public-home\n",
        intents.join("public").display()
    );
    std::fs::write(
        launch.join("onetaskgraph.yaml"),
        format!(
            "sources:\n  plans:\n    plugin: local-md\n    config:\n      root: {}\n{}",
            world.store().display(),
            board_source(
                &github,
                "human-public",
                "public",
                PUBLIC_BOARD,
                PUBLIC_REPOSITORY,
                &authority
            ),
        ),
    )
    .expect("the store configuration");

    let raised = world.root.join("raised.json");
    std::fs::write(
        &raised,
        json!({
            "schema_version": 1, "dedup_key": "unaddressed", "kind": "task",
            "title": "Decide unaddressed", "body": "What the plan needs from a person.",
            "priority": "high",
            "owner": {"session": "mgr", "run": null, "plan": plan},
            "block": {"scope": "nothing"}, "approval": null,
        })
        .to_string(),
    )
    .expect("the raised item");
    let raise = from_the_launch_directory(
        &world,
        &launch,
        &["human-items", "raise", "--input", raised.to_str().unwrap()],
    );
    world
        .run_on(raise, "raise an item of an unaddressed plan")
        .exited(0)
        .err_lacks("its projection into");

    let state = github.state();
    let filed: Vec<&Value> = state["issues"]
        .as_object()
        .expect("the model's issues")
        .values()
        .filter(|issue| issue["title"] == "Decide unaddressed")
        .collect();
    assert_eq!(filed.len(), 1, "{:#}", state["issues"]);
    let issue = filed[0];
    assert_eq!(issue["repository"], PUBLIC_REPOSITORY, "{issue:#}");
    let body = issue["body"].as_str().expect("a body");
    assert!(
        body.contains(&format!(
            "What the plan needs from a person.\n\nPlan: `{plan}`"
        )),
        "the task does not name its plan {plan} by its qualified id:\n{body}"
    );
    assert!(!body.contains(&format!("[{plan}](")), "{body}");
}

/// The variables shortening the recovery pass's interval and an owed task's first backoff.
const RECOVERY_ENV: &str = "ONEPIPELINE_HUMAN_ITEM_RECOVERY_SECONDS";
const RETRY_ENV: &str = "ONEPIPELINE_HUMAN_ITEM_RETRY_SECONDS";
/// An interval, or a backoff, no journey outlasts.
const NEVER: &str = "86400";
/// An interval, or a backoff, that has elapsed by the time any later command runs.
const AT_ONCE: &str = "0.001";
/// Every read of the public human board: the first request of every copy there is one, so
/// refusing these refuses a copy before its create is sent, and a later try may deliver it.
const PUBLIC_READS: &str = "/board/2/graphql query(";
/// The same of the private human board.
const PRIVATE_READS: &str = "/board/3/graphql query(";

/// The requests the store spends on one try of a task whose create it sent and which left
/// nothing on the board: its lookup by origin, and — finding none — its search by the payload
/// digest a create whose deferred field write never landed still carries
/// (`onetaskgraph-core` 0.19.2, `unfinished_matches`). It sends no write.
const EMPTY_TRY: usize = 2;

/// Where the workload journey leaves what it counted, for `budgets.yaml`'s two human-item
/// request budgets (`scripts/human-item-write-quota-budget.mjs`).
pub(crate) const RECORD: &str = "target/budget-records/human-item-write-quota.json";

/// `onevcs` rules declaring `owner/app` public and `owner/secret` private, and each of
/// `declared` — an `owner/<alias>` and its visibility — as it says. Nothing else is declared.
fn rules_declaring(declared: &[(&str, &str)]) -> String {
    let mut rules = "version: 4\nrules:\n  - match: {owner: owner, name: app}\n    visibility: \
                     public\n  - match: {owner: owner, name: secret}\n    visibility: private\n"
        .to_owned();
    for (alias, visibility) in declared {
        rules.push_str(&format!(
            "  - match: {{owner: owner, name: {alias}}}\n    visibility: {visibility}\n"
        ));
    }
    rules.push_str("default:\n  publication: local-direct\n  approvals: none\n");
    rules
}

/// A host for these journeys: plans held on the private plans board — each of `launched`
/// started, so its run holds where its plan reached, and each of `unlaunched` held by no run —
/// the public human-task board, whose route sends private work to the private board, and an
/// `onevcs` whose every `boundary` process the store's own write policy could start is counted.
/// Each human board files a task under a project of its own, as the store requires.
struct Host {
    world: World,
    github: GitHub,
    launch: std::path::PathBuf,
    /// One line for each `onevcs boundary` process started.
    spawned: std::path::PathBuf,
    /// Each launched plan's owner, as its run raised its own human item.
    owners: std::collections::BTreeMap<String, Value>,
    inputs: std::sync::atomic::AtomicUsize,
}

/// A point in a host's history: how many requests, visibility reads and processes it had seen.
struct Mark {
    requests: usize,
    visibility: usize,
    spawned: usize,
}

/// What a host spent between a [`Mark`] and now.
struct Spent {
    requests: Vec<Value>,
    /// The repositories the linked `onevcs` read the visibility of, as `repos/<owner>/<name>`.
    visibility: Vec<String>,
    spawned: Vec<String>,
}

impl Spent {
    fn query(request: &Value) -> &str {
        request["query"].as_str().unwrap_or_default()
    }

    /// Requests to the plans board: every read of a plan's project or its tasks.
    fn plan_reads(&self) -> usize {
        let plans = format!("/board/{PLANS_BOARD}/graphql");
        self.requests
            .iter()
            .filter(|request| request["path"] == plans.as_str())
            .count()
    }

    fn on_human_boards(&self) -> impl Iterator<Item = &Value> {
        let plans = format!("/board/{PLANS_BOARD}/graphql");
        self.requests.iter().filter(move |request| {
            request["path"]
                .as_str()
                .is_some_and(|path| path.starts_with("/board/") && path != plans)
        })
    }

    /// The store's lookups of a pending create's origin on a human board.
    fn lookups(&self) -> usize {
        self.on_human_boards()
            .filter(|request| Self::query(request).contains("$search:String!"))
            .count()
    }

    fn board_writes(&self) -> usize {
        self.on_human_boards()
            .filter(|request| Self::query(request).trim_start().starts_with("mutation"))
            .count()
    }

    /// Reads of a human board's field definitions, alone or beside the repository's ids and the
    /// project issue: the reads selecting `boardFields`.
    fn field_reads(&self) -> usize {
        self.on_human_boards()
            .filter(|request| {
                let query = Self::query(request);
                !query.trim_start().starts_with("mutation") && query.contains("boardFields:")
            })
            .count()
    }

    /// The title of every issue a create asked for.
    fn creates(&self) -> Vec<String> {
        self.requests
            .iter()
            .filter(|request| Self::query(request).contains("createIssue("))
            .map(|request| {
                request["variables"]["input"]["title"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned()
            })
            .collect()
    }

    /// The loopback's REST reads: a repository's visibility, as the store reads one itself.
    fn rest_reads(&self) -> Vec<String> {
        self.requests
            .iter()
            .filter_map(|request| request["path"].as_str())
            .filter(|path| path.starts_with("/repos/"))
            .map(str::to_owned)
            .collect()
    }

    fn step(&self, step: &str, attempted: usize, earlier: usize) -> Value {
        json!({
            "step": step,
            "loopback_requests": self.requests.len(),
            "plan_reads": self.plan_reads(),
            "board_field_reads": self.field_reads(),
            "board_writes": self.board_writes(),
            "lookups": self.lookups(),
            "tasks_attempted": attempted,
            "earlier_failed_attempts": earlier,
            "boundary_processes": self.spawned.len(),
            "visibility_reads": self.visibility,
        })
    }
}

/// The ids of the tasks whose failed try `run` said, in the order it said them.
fn failed_attempts(run: &crate::harness::Run) -> Vec<String> {
    failed_in(&run.stderr)
}

/// [`failed_attempts`], of what processes left running said.
fn failed_in(said: &str) -> Vec<String> {
    said.lines()
        .filter_map(|line| {
            line.strip_prefix("onepipeline: the task ")?
                .split_once(" is recorded and held")
                .map(|(id, _)| id.to_owned())
        })
        .collect()
}

impl Host {
    fn new(
        name: &str,
        rules: &str,
        launched: &[(&str, &[&str])],
        unlaunched: &[(&str, &[&str])],
    ) -> Self {
        let onevcs = crate::harness::onevcs_binary()
            .to_string_lossy()
            .into_owned();
        let world = World::new(name);
        let spawned = world.root.join("onevcs-boundary-processes.log");
        // The store's own write policy names a command it starts for each answer; this one
        // counts each start and is the real `onevcs` after that.
        let counted = world.root.join("counted-onevcs.sh");
        std::fs::write(
            &counted,
            format!(
                "#!/bin/sh\necho \"$*\" >> '{}'\nexec '{onevcs}' \"$@\"\n",
                spawned.display()
            ),
        )
        .expect("the counting onevcs");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&counted, std::fs::Permissions::from_mode(0o755))
                .expect("the counting onevcs is executable");
        }
        let counted = counted.to_string_lossy().into_owned();
        let world = world
            .with_env("HOSTNAME", HOST)
            .with_env("ONETASKGRAPH_HOST", HOST)
            .with_env(TOKEN_ENV, "loopback-token")
            .with_env(
                "ONETASKGRAPH_WRITE_POLICY__CHECK_COMMAND",
                &format!("{counted},boundary,check,--destination,public,--input,-"),
            )
            .with_env(
                "ONETASKGRAPH_WRITE_POLICY__VISIBILITY_COMMAND",
                &format!("{counted},boundary,inspect,--input,-,--json"),
            )
            .with_env(RECOVERY_ENV, NEVER)
            .with_env(RETRY_ENV, AT_ONCE);
        std::fs::create_dir_all(world.onevcs_home()).expect("the onevcs home");
        std::fs::write(world.onevcs_home().join("rules.yml"), rules).expect("the rules");
        // A repository no rule declares is public, as GitHub answers it for `onevcs`.
        world.script("gh.visibility", "public");
        world.extra_repository("app");
        world.extra_repository("secret");
        let mut repositories = json!({PLANS_REPOSITORY: "private", PUBLIC_REPOSITORY: "public",
                                      PRIVATE_REPOSITORY: "private"});
        let mut issues = vec![
            json!({"id": "public-home", "repository": PUBLIC_REPOSITORY, "title": "Human work",
                   "board": PUBLIC_BOARD, "status": "Todo", "parent": null,
                   "body": described("## Plan\n- Work for people.", &json!({}))}),
            json!({"id": "private-home", "repository": PRIVATE_REPOSITORY,
                   "title": "Private human work", "board": PRIVATE_BOARD, "status": "Todo",
                   "parent": null,
                   "body": described("## Plan\n- Private work for people.", &json!({}))}),
        ];
        for (plan, aliases) in launched.iter().chain(unlaunched) {
            issues.extend(plan_issues(plan, aliases));
            for alias in *aliases {
                let repository = format!("owner/{alias}");
                if repositories.get(&repository).is_none() {
                    repositories[&repository] = json!("public");
                    world.extra_repository(alias);
                }
            }
        }
        let host_config = world.root.join("xdg/onepipeline");
        std::fs::create_dir_all(&host_config).expect("the host configuration's directory");
        std::fs::write(
            host_config.join("config.yaml"),
            "human_items:\n  enabled: true\n  task_source: human-public\n",
        )
        .expect("the host's human-item configuration");
        let github = GitHub::serve(
            &world,
            &json!({
                "owner": "owner",
                "repositories": repositories,
                "boards": {PLANS_BOARD.to_string(): {"public": false},
                           PUBLIC_BOARD.to_string(): {"public": true, "priority": true},
                           PRIVATE_BOARD.to_string(): {"public": false, "priority": true}},
                "issues": issues,
            }),
        );
        let launch = world.root.join("launch-directory");
        let intents = world.root.join("intents");
        for dir in [&launch, &intents] {
            std::fs::create_dir_all(dir).expect("a directory");
        }
        let authority = |project: &str, directory: &str| {
            format!(
                "    task_projection:\n      host: {HOST}\n      directory: {}\n      project: {project}\n",
                intents.join(directory).display()
            )
        };
        let routes = format!(
            "    routes:\n      - classification: private\n        to: human-private\n        \
             purpose: human-task\n{}",
            authority("public-home", "public")
        );
        std::fs::write(
            launch.join("onetaskgraph.yaml"),
            format!(
                "sources:\n{}{}{}",
                board_source(
                    &github,
                    "plans",
                    "private",
                    PLANS_BOARD,
                    PLANS_REPOSITORY,
                    ""
                ),
                board_source(
                    &github,
                    "human-public",
                    "public",
                    PUBLIC_BOARD,
                    PUBLIC_REPOSITORY,
                    &routes
                ),
                board_source(
                    &github,
                    "human-private",
                    "private",
                    PRIVATE_BOARD,
                    PRIVATE_REPOSITORY,
                    &authority("private-home", "private"),
                ),
            ),
        )
        .expect("the store configuration");
        let mut host = Self {
            world,
            github,
            launch,
            spawned,
            owners: std::collections::BTreeMap::new(),
            inputs: std::sync::atomic::AtomicUsize::new(0),
        };
        for (plan, _) in launched {
            let start = from_the_launch_directory(
                &host.world,
                &host.launch,
                &["start", &format!("plans:{plan}"), "--attach"],
            );
            host.world
                .run_on(start, &format!("start {plan}"))
                .exited(0)
                .err_lacks("its projection into");
            // Reading it is the host's first human-items command: its first recovery pass,
            // with nothing owed. Every later one waits out the interval its command names.
            let owner = item_of(&host.world, &host.launch, plan)["owner"].clone();
            host.owners.insert((*plan).to_owned(), owner);
        }
        host.quiet();
        host
    }

    /// Wait for the launched drivers to stop writing to the plans board: what they write
    /// once a run waits on its person is said before then, and nothing after it.
    fn quiet(&self) {
        let mut seen = self.requests().len();
        let mut still = 0;
        for _ in 0..240 {
            std::thread::sleep(std::time::Duration::from_millis(250));
            let now = self.requests().len();
            if now == seen {
                still += 1;
                if still == 4 {
                    return;
                }
            } else {
                (seen, still) = (now, 0);
            }
        }
        panic!("the launched drivers never stopped asking GitHub");
    }

    /// `args` run from the launch directory, with `env` beside the host's own.
    fn run(&self, args: &[&str], env: &[(&str, &str)]) -> crate::harness::Run {
        let mut command = from_the_launch_directory(&self.world, &self.launch, args);
        for (key, value) in env {
            command.env(key, value);
        }
        self.world.run_on(command, &args.join(" "))
    }

    /// Raise `input`, with `env` beside the host's own.
    fn raise(&self, input: &Value, env: &[(&str, &str)]) -> crate::harness::Run {
        let at = self
            .inputs
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let path = self.world.root.join(format!("raised-{at}.json"));
        std::fs::write(&path, input.to_string()).expect("the raised item");
        self.run(
            &["human-items", "raise", "--input", path.to_str().unwrap()],
            env,
        )
    }

    /// A command that writes nothing, where this host's recovery pass may run: one is due when
    /// `every` — the interval it runs under, in seconds — has passed since the last.
    fn pass(&self, every: &str, env: &[(&str, &str)]) -> crate::harness::Run {
        let mut all = vec![(RECOVERY_ENV, every)];
        all.extend_from_slice(env);
        let run = self.run(&["human-items", "list", "--json"], &all);
        run.exited(0);
        run
    }

    /// The task `dedup` of plan `plan`'s run, as that run raises one.
    fn task(&self, plan: &str, dedup: &str) -> Value {
        json!({
            "schema_version": 1, "dedup_key": dedup, "kind": "task",
            "title": format!("Decide {dedup}"),
            "body": format!("What {dedup} needs from a person."),
            "priority": "high", "owner": self.owners[plan],
            "block": {"scope": "nothing"}, "approval": null,
        })
    }

    /// Raise `input`, whose copy fails, and answer the id of the one task it said failed.
    fn raise_failing(&self, input: &Value, env: &[(&str, &str)]) -> String {
        let raised = self.raise(input, env);
        raised.exited(0);
        // By its own id: another lane's task may fail while this one does.
        let receipt: Value = serde_json::from_str(raised.stdout.trim()).expect("a receipt");
        let id = receipt["item"]["item"]["id"]
            .as_str()
            .expect("its id")
            .to_owned();
        let tried = failed_attempts(&raised);
        assert_eq!(
            tried.iter().filter(|tried| **tried == id).count(),
            1,
            "one failed copy: {}",
            raised.stderr
        );
        id
    }

    /// The task `dedup` of plan `plan`, which no run holds, raised in `session`'s name.
    fn unheld_task(&self, session_of: &str, plan: &str, dedup: &str) -> Value {
        let mut task = self.task(session_of, dedup);
        task["owner"]["run"] = Value::Null;
        task["owner"]["plan"] = json!(format!("plans:{plan}"));
        task
    }

    /// Raise `input`, a task of a plan no run holds, with every read of the plans board refused:
    /// its copy fails before the store is asked for anything, so a later try may deliver it.
    fn raise_unread(&self, input: &Value) -> String {
        self.refuse_all(&format!("/board/{PLANS_BOARD}/graphql"));
        let mark = self.mark();
        let raised = self.raise(input, &[]);
        raised.exited(0).err_has("could not be read");
        assert!(self.since(&mark).creates().is_empty());
        self.refuse(json!([]));
        let tried = failed_attempts(&raised);
        assert_eq!(tried.len(), 1, "one failed copy: {}", raised.stderr);
        tried[0].clone()
    }

    /// The item raised as `dedup`.
    fn item(&self, dedup: &str) -> Value {
        item_of_key(&self.world, &self.launch, dedup)
    }

    fn post(&self, path: &str, body: &Value) {
        use std::io::{Read, Write};
        let address = self
            .github
            .url
            .strip_prefix("http://")
            .expect("a loopback URL");
        let mut socket = std::net::TcpStream::connect(address).expect("the loopback listens");
        let body = body.to_string();
        write!(
            socket,
            "POST {path} HTTP/1.0\r\nHost: {address}\r\nContent-Type: application/json\r\n\
             Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
        .expect("the request");
        let mut response = String::new();
        socket.read_to_string(&mut response).expect("the answer");
        assert!(response.starts_with("HTTP/1.0 200 "), "{path}: {response}");
    }

    /// Have the loopback refuse what `refusals` names, as `github_world.py`'s `/refusals` does.
    fn refuse(&self, refusals: Value) {
        self.post("/refusals", &json!({ "refusals": refusals }));
    }

    /// Refuse every request of `matching` with a 502 until told otherwise.
    fn refuse_all(&self, matching: &str) {
        self.refuse(json!([{"match": matching, "status": 502, "times": null}]));
    }

    /// Refuse every read of either human board until told otherwise: each copy fails before
    /// its create is sent.
    fn refuse_reads(&self) {
        self.refuse(json!([
            {"match": PUBLIC_READS, "status": 502, "times": null},
            {"match": PRIVATE_READS, "status": 502, "times": null},
        ]));
    }

    fn requests(&self) -> Vec<Value> {
        self.github.state()["requests"]
            .as_array()
            .expect("the request log")
            .clone()
    }

    /// Each repository GitHub was asked the visibility of, once for every time it was.
    fn visibility_reads(&self) -> Vec<String> {
        let mut read = Vec::new();
        for call in self.world.invocations() {
            if call["tool"] != "gh" || !crate::harness::is_visibility_probe(&call) {
                continue;
            }
            match call["args"][1].as_str().expect("the route") {
                "graphql" => {
                    let query = call["args"][3].as_str().expect("the query");
                    for asked in query.split("repository(owner: \"").skip(1) {
                        let (owner, rest) = asked.split_once("\", name: \"").expect("an owner");
                        let (name, _) = rest.split_once('"').expect("a name");
                        read.push(format!("{owner}/{name}"));
                    }
                }
                path => read.push(path.trim_start_matches("repos/").to_owned()),
            }
        }
        read
    }

    /// Have the answer GitHub gave `onevcs` about each `owner/<alias>`, which must be
    /// `visibility`, be one given `hours` ago.
    fn age_visibility(&self, aliases: &[&str], visibility: &str, hours: u64) {
        // llmlint: ignore-block[tests_mirror_real_usage] the age of a kept answer is the condition
        // under test, and `onevcs` takes no clock: the only other way to one hours old is hours.
        let path = self.world.onevcs_home().join("registry.json");
        let mut registry: Value =
            serde_json::from_slice(&std::fs::read(&path).expect("the registry")).expect("JSON");
        for alias in aliases {
            let identity = &mut registry["identities"][format!("github.com/owner/{alias}")];
            assert_eq!(identity["visibility"], visibility, "{identity}");
            assert_eq!(identity["observation"], "host", "{identity}");
            // A field `onevcs` renamed would be missing, and the age set here would be nobody's.
            assert!(identity["observed_at"].is_string(), "{identity}");
            identity["observed_at"] = json!(hours_ago(hours));
        }
        std::fs::write(&path, registry.to_string()).expect("the registry is written");
        // llmlint: ignore-end[tests_mirror_real_usage]
    }

    fn spawned(&self) -> Vec<String> {
        std::fs::read_to_string(&self.spawned)
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    }

    fn mark(&self) -> Mark {
        Mark {
            requests: self.requests().len(),
            visibility: self.visibility_reads().len(),
            spawned: self.spawned().len(),
        }
    }

    fn since(&self, mark: &Mark) -> Spent {
        Spent {
            requests: self.requests()[mark.requests..].to_vec(),
            visibility: self.visibility_reads()[mark.visibility..].to_vec(),
            spawned: self.spawned()[mark.spawned..].to_vec(),
        }
    }

    /// The issues GitHub holds titled `title`.
    fn issues_titled(&self, title: &str) -> Vec<Value> {
        self.github.state()["issues"]
            .as_object()
            .expect("the model's issues")
            .values()
            .filter(|issue| issue["title"] == title)
            .cloned()
            .collect()
    }
}

/// Plan `plan`'s project, its human step, and one parked work task in each `owner/<alias>`.
fn plan_issues(plan: &str, aliases: &[&str]) -> Vec<Value> {
    let mut issues = vec![
        json!({
            "id": plan, "repository": PLANS_REPOSITORY, "title": plan, "board": PLANS_BOARD,
            "status": "Todo", "parent": null,
            "body": described("## Plan\n- Ask a person.", &json!({
                "onetaskgraph.classification": "private",
                "onepipeline.schema_version": onepipeline::plan::PLAN_SCHEMA_VERSION,
                "onepipeline.concurrency": 1,
                "onepipeline.goal": {"text": "Have a person approve it"},
            })),
        }),
        json!({
            "id": format!("{plan}-approve"), "repository": PLANS_REPOSITORY,
            "title": title_of(plan), "board": PLANS_BOARD, "status": "Todo", "parent": plan,
            "body": described(
                "Approve it, which only a person can do.",
                &json!({"onepipeline.id": "approve", "onepipeline.kind": "human",
                        "onetaskgraph.classification": "private",
                        "onetaskgraph.repositories": []})),
        }),
    ];
    for (at, alias) in aliases.iter().enumerate() {
        issues.push(json!({
            "id": format!("{plan}-work-{at}"), "repository": format!("owner/{alias}"),
            "title": format!("chore: work {at}"), "board": PLANS_BOARD, "status": "Todo",
            "parent": plan,
            "body": described(
                &format!("## What\nDo work {at}.\n\n## Why\nSo the plan ships.\n\n\
                          ## Acceptance criteria\n- work {at} is done."),
                &json!({"onepipeline.id": format!("work-{at}"),
                        "onepipeline.persona": "engineer", "onepipeline.parked": true,
                        "onetaskgraph.classification": "private"})),
        }));
    }
    issues
}

/// The repositories a filed issue's metadata names.
fn repositories_of(issue: &Value) -> Value {
    metadata_of(issue["body"].as_str().expect("a body"))["onetaskgraph.repositories"].clone()
}

/// The budgets' workload. A host journal holds 100 plan-owned tasks whose copies the board
/// refused after their create was sent, naming 10 repositories a host rule declares public —
/// seeded through the binary's own writes. A running plan then raises a new task naming three
/// of them, a question is raised and answered and another raised and dismissed, and one
/// recovery pass runs. Every request the loopback answers and every visibility read the linked
/// `onevcs` makes is counted for each step, and written to [`RECORD`] for
/// `scripts/human-item-write-quota-budget.mjs` before anything is asserted; no figure is.
// llmlint: ignore[expensive_tests_stay_behind_their_own_edge] the budgets' workload journey: three launches out of a GitHub board and a hundred seeded writes through the compiled CLI, the linked store and the `github-projects` plugin against the loopback, beside this file's other journeys and behind the same edge for the same reason; the seeding runs on four threads.
#[test]
fn a_write_spends_requests_only_on_the_task_it_wrote_and_a_pass_on_the_tasks_it_takes() {
    let aliases: Vec<String> = (0..10).map(|n| format!("r{n}")).collect();
    let declared: Vec<(&str, &str)> = aliases.iter().map(|a| (a.as_str(), "public")).collect();
    let host = Host::new(
        "hbp-write-quota",
        &rules_declaring(&declared),
        &[
            ("quota-plan", &["r0", "r1", "r2"]),
            ("seed-low", &["r0", "r1", "r2", "r3", "r4"]),
            ("seed-high", &["r5", "r6", "r7", "r8", "r9"]),
        ],
        &[],
    );

    // The 100 earlier-failed tasks: each one's create refused, so the store will not create it
    // again and each later try is the [`EMPTY_TRY`] lookups that find nothing.
    host.refuse_all("createIssue(");
    let failed: Vec<String> = std::thread::scope(|scope| {
        let lanes: Vec<_> = (0..4)
            .map(|lane| {
                let host = &host;
                scope.spawn(move || {
                    (lane..100)
                        .step_by(4)
                        .map(|n| {
                            let plan = if n % 2 == 0 { "seed-low" } else { "seed-high" };
                            host.raise_failing(&host.task(plan, &format!("seeded-{n}")), &[])
                        })
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        lanes
            .into_iter()
            .flat_map(|lane| lane.join().expect("a seeding lane"))
            .collect()
    });
    assert_eq!(failed.len(), 100);
    host.refuse(json!([]));

    // The running plan raises a new task, which the board accepts.
    let mark = host.mark();
    let from = host.world.finishing();
    let raised = host.raise(&host.task("quota-plan", "release"), &[]);
    let (left, _) = host.world.finished_since(from);
    let raise = host.since(&mark);
    let earlier = raise.lookups()
        + raise
            .creates()
            .iter()
            .filter(|title| *title != "Decide release")
            .count();

    // A question raised, answered; another raised, dismissed: each with a recovery pass due,
    // which none of them runs, since a question never touches the board.
    let due = [(RECOVERY_ENV, AT_ONCE)];
    let question = |dedup: &str| {
        json!({
            "schema_version": 1, "dedup_key": dedup, "kind": "question",
            "title": format!("Ask {dedup}"), "body": format!("What {dedup} asks."),
            "priority": "high", "owner": host.owners["quota-plan"],
            "block": {"scope": "nothing"}, "approval": null,
        })
    };
    let mark = host.mark();
    host.raise(&question("which"), &due).exited(0);
    let asked = host.since(&mark);
    let which = host.item("which")["id"].as_str().unwrap().to_owned();
    let mark = host.mark();
    host.run(
        &["human-items", "answer", &which, "--text", "Ship it."],
        &due,
    )
    .exited(0);
    let answered = host.since(&mark);
    let mark = host.mark();
    host.raise(&question("whether"), &due).exited(0);
    let whether = host.item("whether")["id"].as_str().unwrap().to_owned();
    host.run(&["human-items", "dismiss", &whether], &due)
        .exited(0);
    let dismissed = host.since(&mark);

    // One recovery pass, every seeded task due.
    let mark = host.mark();
    let pass = host.pass(AT_ONCE, &[(RETRY_ENV, NEVER)]);
    let retried = host.since(&mark);
    let tried = failed_attempts(&pass);

    let record = json!({
        "schema_version": 1,
        "workload": {"failed_tasks": failed.len(), "repositories": 10, "declared": "public",
                     "raised_repositories": 3},
        "steps": [
            raise.step("raise", 1 + earlier, earlier),
            asked.step("question", 0, 0),
            answered.step("answer", 0, 0),
            retried.step("pass", tried.len(), tried.len()),
        ],
    });
    let directory = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("target/budget-records");
    std::fs::create_dir_all(&directory).expect("the record directory");
    std::fs::write(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(RECORD),
        serde_json::to_string_pretty(&record).expect("the record serializes"),
    )
    .expect("the record is written");

    // The raise copied the new task alone: no plan read, no visibility read of the three
    // repositories it names, and no try of any earlier-failed task.
    raised.exited(0).err_lacks("its projection into");
    assert_eq!(
        left.len(),
        1,
        "a raise leaves one process: {}",
        raised.stderr
    );
    let item = host.item("release");
    assert!(item["tracker"]["url"].is_string(), "{item:#}");
    assert_eq!(raise.creates(), ["Decide release"], "{:#?}", raise.requests);
    assert_eq!(earlier, 0, "{:#?}", raise.requests);
    assert_eq!(raise.plan_reads(), 0, "{:#?}", raise.requests);
    assert!(raise.visibility.is_empty(), "{:?}", raise.visibility);
    assert!(raise.rest_reads().is_empty(), "{:?}", raise.rest_reads());
    let filed = host.issues_titled("Decide release");
    assert_eq!(filed.len(), 1, "{filed:#?}");
    assert_eq!(
        repositories_of(&filed[0]),
        json!([
            "github.com/owner/r0",
            "github.com/owner/r1",
            "github.com/owner/r2"
        ])
    );
    // Questions touch no board, and run no pass.
    for (step, spent) in [
        ("raise a question", &asked),
        ("answer it", &answered),
        ("raise and dismiss another", &dismissed),
    ] {
        assert!(spent.requests.is_empty(), "{step}: {:#?}", spent.requests);
        assert!(
            spent.visibility.is_empty(),
            "{step}: {:?}",
            spent.visibility
        );
    }
    // The pass tried three of the seeded tasks, each with the lookups of an empty try.
    assert_eq!(tried.len(), 3, "{}", pass.stderr);
    assert!(tried.iter().all(|id| failed.contains(id)), "{tried:?}");
    assert_eq!(retried.lookups(), 3 * EMPTY_TRY, "{:#?}", retried.requests);
    assert_eq!(
        retried.requests.len(),
        3 * EMPTY_TRY,
        "{:#?}",
        retried.requests
    );
    assert!(retried.creates().is_empty(), "{:#?}", retried.requests);
    assert_eq!(retried.plan_reads(), 0, "{:#?}", retried.requests);
    assert!(retried.visibility.is_empty(), "{:?}", retried.visibility);
    assert!(host.spawned().is_empty(), "{:?}", host.spawned());
}

/// A new plan-owned task naming one repository, whose copy the board accepts, is the store's
/// deferred create: one read of the board's fields, the repository's ids and the project it is
/// filed under; one `createIssue` filing it on the board and under that project; then a read of
/// the board item GitHub filed and a write of its fields. Nothing else adds it to the board or
/// links it under the project, and its tracker is bound to the issue filed.
// llmlint: ignore[expensive_tests_stay_behind_their_own_edge] one launch and one write through the compiled CLI against the loopback, behind the same edge as this file's other journeys for the same reason.
#[test]
fn a_new_task_is_filed_on_the_board_and_under_its_project_by_its_create() {
    let host = Host::new(
        "hbp-add-shape",
        &rules_declaring(&[("r0", "public")]),
        &[("add-plan", &["r0"])],
        &[],
    );
    let mark = host.mark();
    host.raise(&host.task("add-plan", "added"), &[])
        .exited(0)
        .err_lacks("its projection into");
    let added = host.since(&mark);
    assert_eq!(added.creates(), ["Decide added"], "{:#?}", added.requests);
    assert_eq!(added.plan_reads(), 0, "{:#?}", added.requests);
    // The total is the add budget's, not this test's: this holds which requests, in what order.
    let kinds: Vec<&str> = added
        .on_human_boards()
        .map(|request| {
            let query = Spent::query(request).trim_start();
            if query.contains("createIssue(") {
                "create"
            } else if query.contains("updateProjectV2ItemFieldValue(") {
                "fields"
            } else if query.starts_with("mutation") {
                "other write"
            } else {
                "read"
            }
        })
        .collect();
    let created = kinds.iter().position(|kind| *kind == "create");
    let created = created.unwrap_or_else(|| panic!("no create: {:#?}", added.requests));
    assert_eq!(kinds[..created], ["read"], "{:#?}", added.requests);
    let after = &kinds[created + 1..];
    assert!(
        after.windows(2).any(|pair| pair == ["read", "fields"]),
        "{:#?}",
        added.requests
    );
    assert!(
        !kinds.contains(&"other write")
            && kinds.iter().filter(|kind| **kind == "create").count() == 1,
        "{:#?}",
        added.requests
    );
    let input = &added.on_human_boards().nth(created).expect("the create")["variables"]["input"];
    assert_eq!(
        input["projectV2Ids"],
        json!([format!("PVT_{PUBLIC_BOARD}")]),
        "{input:#}"
    );
    assert_eq!(input["parentIssueId"], "public-home", "{input:#}");
    let everything = serde_json::to_string(&added.requests).expect("the requests serialize");
    for absent in ["addProjectV2ItemById", "addSubIssue"] {
        assert!(
            !everything.contains(absent),
            "{absent}: {:#?}",
            added.requests
        );
    }
    let filed = host.issues_titled("Decide added");
    assert_eq!(filed.len(), 1, "{filed:#?}");
    let number = filed[0]["number"].as_u64().expect("an issue number");
    let item = host.item("added");
    assert!(
        item["tracker"]["url"]
            .as_str()
            .is_some_and(|url| url.ends_with(&format!("/issues/{number}"))),
        "{item:#}"
    );

    // A task naming that plan but no run takes the reach the plan's run kept: no plan read.
    let mark = host.mark();
    host.raise(&host.unheld_task("add-plan", "add-plan", "runless"), &[])
        .exited(0)
        .err_lacks("its projection into");
    let runless = host.since(&mark);
    assert_eq!(
        runless.creates(),
        ["Decide runless"],
        "{:#?}",
        runless.requests
    );
    assert_eq!(runless.plan_reads(), 0, "{:#?}", runless.requests);
    assert!(host.item("runless")["tracker"]["url"].is_string());

    // A kept reach that no longer reads is not taken: the task reads its plan, and is filed.
    let kept: Vec<std::path::PathBuf> = walk(&host.world.runs)
        .into_iter()
        .filter(|path| {
            path.file_name()
                .is_some_and(|name| name == "plan-reach.json")
        })
        .collect();
    assert_eq!(kept.len(), 1, "{kept:?}");
    std::fs::write(&kept[0], "{not json").expect("the kept reach is garbled");
    let mark = host.mark();
    host.raise(&host.task("add-plan", "reread"), &[])
        .exited(0)
        .err_lacks("its projection into");
    let reread = host.since(&mark);
    assert_eq!(
        reread.creates(),
        ["Decide reread"],
        "{:#?}",
        reread.requests
    );
    assert!(reread.plan_reads() > 0, "{:#?}", reread.requests);
    assert!(host.item("reread")["tracker"]["url"].is_string());
}

/// Every file under `dir`, at any depth.
fn walk(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.is_dir() {
            found.extend(walk(&path));
        } else {
            found.push(path);
        }
    }
    found
}

/// Tasks naming two repositories no rule declares read each one's visibility from GitHub
/// once on this host, `public`, however many processes write them — here a launch, two
/// failed raises, and one that writes a third task and whose recovery pass delivers the two
/// owed — through the linked `onevcs`, and never start an `onevcs boundary inspect`.
// llmlint: ignore[expensive_tests_stay_behind_their_own_edge] one launch and a few writes through the compiled CLI, the linked store and onevcs against the loopback, behind the same edge as this file's other journeys for the same reason.
#[test]
fn an_undeclared_public_repository_is_read_once_by_every_process_and_never_by_a_started_one() {
    let host = Host::new(
        "hbp-undeclared",
        &rules_declaring(&[]),
        &[("open-plan", &["u0", "u1"])],
        &[("open-loose", &["u0", "u1"])],
    );
    // Two tasks owed, each failed before the store was asked: their plan's read refused.
    for dedup in ["first", "second"] {
        host.raise_unread(&host.unheld_task("open-plan", "open-loose", dedup));
    }

    // One process, left by the command that wrote a third task: it copies that one, and its
    // recovery pass delivers the two owed.
    let mark = host.mark();
    let from = host.world.finishing();
    host.raise(
        &host.task("open-plan", "third"),
        &[(RECOVERY_ENV, AT_ONCE), (RETRY_ENV, NEVER)],
    )
    .exited(0)
    .err_lacks("its projection into");
    assert_eq!(host.world.finished_since(from).0.len(), 1);
    let spent = host.since(&mark);
    for dedup in ["first", "second", "third"] {
        let item = host.item(dedup);
        assert!(item["tracker"]["url"].is_string(), "{dedup}: {item:#}");
        let filed = host.issues_titled(&format!("Decide {dedup}"));
        assert_eq!(filed.len(), 1, "{dedup}: {filed:#?}");
        assert_eq!(
            repositories_of(&filed[0]),
            json!(["github.com/owner/u0", "github.com/owner/u1"])
        );
    }
    let mut created = spent.creates();
    created.sort();
    assert_eq!(created, ["Decide first", "Decide second", "Decide third"]);
    assert!(spent.visibility.is_empty(), "{:?}", spent.visibility);
    let mut read = host.visibility_reads();
    read.sort();
    assert_eq!(read, ["owner/u0", "owner/u1"]);
    assert!(host.spawned().is_empty(), "{:?}", host.spawned());
}

/// Repositories no rule declares and GitHub answers are private are asked about once. For the
/// day that answer is kept, a task naming them, written by another process, is filed on the
/// private board with no request for their visibility, even where they were made public since.
/// Past the day GitHub is asked again, and what it says then decides.
///
/// The task names two: of a task that names one, the store's `github-projects` plugin asks
/// GitHub itself, past `onevcs`, to choose the repository a private board's issue is filed in.
// llmlint: ignore[expensive_tests_stay_behind_their_own_edge] one launch and three writes through the compiled CLI, the linked store and onevcs against the loopback, behind the same edge as this file's other journeys for the same reason.
#[test]
fn a_kept_private_answer_decides_a_later_write_for_a_day_and_is_not_asked_again() {
    let host = Host::new(
        "hbp-kept-private",
        &rules_declaring(&[("r0", "public")]),
        &[("open-plan", &["r0"])],
        &[("closed-plan", &["u0", "u1"])],
    );
    // Raise a task of the plan naming both, and answer which visibilities `onevcs` and the
    // store asked GitHub for, once the task is filed on `board` alone.
    let filed_on = |dedup: &str, board: u64| {
        let mark = host.mark();
        let from = host.world.finishing();
        host.raise(&host.unheld_task("open-plan", "closed-plan", dedup), &[])
            .exited(0)
            .err_lacks("its projection into");
        assert_eq!(host.world.finished_since(from).0.len(), 1, "{dedup}");
        let filed = host.issues_titled(&format!("Decide {dedup}"));
        assert_eq!(filed.len(), 1, "{dedup}: {filed:#?}");
        assert_eq!(
            repositories_of(&filed[0]),
            json!(["github.com/owner/u0", "github.com/owner/u1"])
        );
        let id = filed[0]["id"].as_str().expect("its id").to_owned();
        let state = host.github.state();
        for one in [PUBLIC_BOARD, PRIVATE_BOARD] {
            assert_eq!(
                on_board(&state, one).contains(&id),
                one == board,
                "{dedup} on board {one}: {:#}",
                state["items"]
            );
        }
        let spent = host.since(&mark);
        let mut asked = spent.visibility.clone();
        // The store asks about the repository it files in, which the task does not name.
        asked.extend(
            spent
                .rest_reads()
                .iter()
                .map(|path| path.trim_start_matches("/repos/").to_owned())
                .filter(|repository| repository != PRIVATE_REPOSITORY),
        );
        asked.sort();
        asked
    };
    let both = ["owner/u0", "owner/u1"];

    host.world.script("gh.visibility", "private");
    assert_eq!(filed_on("first", PRIVATE_BOARD), both);

    host.world.script("gh.visibility", "public");
    host.age_visibility(&["u0", "u1"], "private", 23);
    assert_eq!(filed_on("kept", PRIVATE_BOARD), [""; 0]);

    host.age_visibility(&["u0", "u1"], "private", 25);
    assert_eq!(filed_on("expired", PUBLIC_BOARD), both);
    assert!(host.spawned().is_empty(), "{:?}", host.spawned());
}

/// The recovery pass delivers a task refused before its create was sent — its plan's read
/// refused, where no run holds the plan — once, and binds it only then. A task whose create
/// GitHub filed and whose answer was lost left its issue on the board without its field values:
/// the pass finds it by its content, writes its fields and binds it, with no second create. A
/// task whose backoff has not elapsed is left untried, and a second pass copies nothing.
// llmlint: ignore[expensive_tests_stay_behind_their_own_edge] one launch and a few writes through the compiled CLI against the loopback, behind the same edge as this file's other journeys for the same reason.
#[test]
fn the_recovery_pass_delivers_owed_copies_once_and_leaves_one_not_yet_due() {
    let host = Host::new(
        "hbp-pass-delivers",
        &rules_declaring(&[("r0", "public")]),
        &[("pass-plan", &["r0"])],
        &[("unheld-plan", &["r0"])],
    );
    let refused = host.raise_unread(&host.unheld_task("pass-plan", "unheld-plan", "refused"));
    host.post("/drop-create", &json!({"title": "Decide lost"}));
    let lost = host.raise_failing(&host.task("pass-plan", "lost"), &[]);
    host.refuse(json!([{"match": "createIssue(", "status": 502, "times": 1}]));
    let waiting = host.raise_failing(&host.task("pass-plan", "waiting"), &[(RETRY_ENV, "3600")]);
    // Nothing is bound yet, though the lost create's issue is on GitHub, its fields unwritten.
    for dedup in ["refused", "lost", "waiting"] {
        assert!(host.item(dedup)["tracker"].is_null(), "{dedup}");
    }
    let lost_issue = host.issues_titled("Decide lost");
    assert_eq!(lost_issue.len(), 1, "{lost_issue:#?}");
    let lost_node = lost_issue[0]["id"].as_str().unwrap().to_owned();
    assert!(
        board_item(&host, &lost_node)
            .is_none_or(|held| held["values"][format!("STATUS_{PUBLIC_BOARD}")].is_null()),
        "the lost create's fields were written before the pass"
    );
    assert!(host.issues_titled("Decide refused").is_empty());

    let mark = host.mark();
    let first = host.pass(AT_ONCE, &[(RETRY_ENV, NEVER)]);
    let spent = host.since(&mark);
    assert!(failed_attempts(&first).is_empty(), "{}", first.stderr);
    assert_eq!(spent.creates(), ["Decide refused"], "{:#?}", spent.requests);
    for (dedup, id) in [("refused", &refused), ("lost", &lost)] {
        let filed = host.issues_titled(&format!("Decide {dedup}"));
        assert_eq!(filed.len(), 1, "{dedup}: {filed:#?}");
        let number = filed[0]["number"].as_u64().expect("an issue number");
        let node = filed[0]["id"].as_str().unwrap().to_owned();
        let held = board_item(&host, &node)
            .unwrap_or_else(|| panic!("{dedup}: {node} is on no public board item"));
        assert!(
            held["values"][format!("STATUS_{PUBLIC_BOARD}")].is_string(),
            "{dedup}: {held:#}"
        );
        let item = host.item(dedup);
        assert_eq!(item["id"], id.as_str());
        assert!(
            item["tracker"]["url"]
                .as_str()
                .is_some_and(|url| url.ends_with(&format!("/issues/{number}"))),
            "{dedup}: {item:#}"
        );
    }
    let item = host.item("waiting");
    assert_eq!(item["id"], waiting.as_str());
    assert!(item["tracker"].is_null(), "{item:#}");
    assert_eq!(item["state"], "open", "{item:#}");

    let mark = host.mark();
    let second = host.pass(AT_ONCE, &[(RETRY_ENV, NEVER)]);
    assert!(failed_attempts(&second).is_empty(), "{}", second.stderr);
    let again = host.since(&mark);
    assert!(again.requests.is_empty(), "{:#?}", again.requests);
    assert_eq!(host.issues_titled("Decide refused").len(), 1);
    assert_eq!(host.issues_titled("Decide lost").len(), 1);
    assert!(host.issues_titled("Decide waiting").is_empty());
}

/// The public board's item holding issue `node`, if any.
fn board_item(host: &Host, node: &str) -> Option<Value> {
    host.github.state()["items"]
        .as_object()
        .expect("the board items")
        .values()
        .find(|held| held["content"] == node && held["board"] == PUBLIC_BOARD)
        .cloned()
}

/// A task's later tries read neither its plan nor its tasks, and carry what its first try
/// carried though the plan was edited between: the store binds its intent to the first try's
/// content, and answers every later try with its lookup rather than refusing it as content that
/// differs. A task of a plan no run holds reads that plan at its first try only. No try reads
/// the visibility of a repository a rule declares, public or private.
// llmlint: ignore[expensive_tests_stay_behind_their_own_edge] one launch and a few writes through the compiled CLI against the loopback, behind the same edge as this file's other journeys for the same reason.
#[test]
fn a_retry_reads_no_plan_nor_declared_visibility_and_carries_its_first_content() {
    let host = Host::new(
        "hbp-first-content",
        &rules_declaring(&[("r0", "public"), ("r1", "private")]),
        &[("kept-plan", &["r0", "r1"])],
        &[("loose-plan", &["r0"])],
    );
    let link = |plan: &str| {
        let number = host.github.state()["issues"][plan]["number"]
            .as_u64()
            .expect("the plan's number");
        format!("Plan: [plans:{plan}](https://github.com/{PLANS_REPOSITORY}/issues/{number})")
    };
    let loose = host.unheld_task("kept-plan", "loose-plan", "loose");

    // First tries: each create refused, its content on the wire.
    host.refuse_all("createIssue(");
    let mark = host.mark();
    let kept = host.raise_failing(&host.task("kept-plan", "kept"), &[]);
    let kept_first = host.since(&mark);
    let mark = host.mark();
    let loose_id = host.raise_failing(&loose, &[]);
    let loose_first = host.since(&mark);
    host.refuse(json!([]));
    // The run's task reads no plan: its run read it at launch. The other reads its plan.
    assert_eq!(kept_first.plan_reads(), 0, "{:#?}", kept_first.requests);
    assert!(loose_first.plan_reads() > 0, "{:#?}", loose_first.requests);
    let created = |spent: &Spent| -> Value {
        let creates: Vec<&Value> = spent
            .requests
            .iter()
            .filter(|request| Spent::query(request).contains("createIssue("))
            .collect();
        assert_eq!(creates.len(), 1, "{:#?}", spent.requests);
        creates[0]["variables"]["input"].clone()
    };
    // Where each was filed is what its repositories decided: the private repository makes the
    // run's task private, filed in the private board's repository; the other plan reaches the
    // public repository alone, and is filed there.
    for (spent, plan, repository) in [
        (&kept_first, "kept-plan", "R_owner_secret"),
        (&loose_first, "loose-plan", "R_owner_r0"),
    ] {
        let input = created(spent);
        let body = input["body"].as_str().expect("a body");
        assert!(body.contains(&link(plan)), "{body}");
        assert_eq!(input["repositoryId"], repository, "{input:#}");
    }

    // Both plans are edited: each one's work above is withdrawn, so a plan read now would
    // reach neither repository, and the content it built would differ.
    for issue in ["kept-plan-work-1", "loose-plan-work-0"] {
        host.post("/status", &json!({"issue": issue, "status": "Canceled"}));
    }
    // The run's task written again, then a pass: every later try.
    let mark = host.mark();
    let written = host.raise(&host.task("kept-plan", "kept"), &[]);
    let pass = host.pass(AT_ONCE, &[(RETRY_ENV, NEVER)]);
    let later = host.since(&mark);
    assert_eq!(
        failed_attempts(&written),
        std::slice::from_ref(&kept),
        "{}",
        written.stderr
    );
    let mut retried = failed_attempts(&pass);
    retried.sort();
    let mut both = vec![kept.clone(), loose_id.clone()];
    both.sort();
    assert_eq!(retried, both, "{}", pass.stderr);
    for run in [&written, &pass] {
        // Answered by the lookup the intent the first try bound allows, never refused as content
        // that differs from it.
        run.err_has("pending create has zero or multiple origin matches")
            .err_lacks("persisted intent differs");
    }
    assert_eq!(later.plan_reads(), 0, "{:#?}", later.requests);
    assert!(later.creates().is_empty(), "{:#?}", later.requests);
    assert_eq!(later.lookups(), 3 * EMPTY_TRY, "{:#?}", later.requests);

    for (step, spent) in [
        ("kept first", &kept_first),
        ("loose first", &loose_first),
        ("later", &later),
    ] {
        assert!(
            spent.visibility.is_empty(),
            "{step}: {:?}",
            spent.visibility
        );
    }
    assert!(host.spawned().is_empty(), "{:?}", host.spawned());
}

/// A task whose create was sent and left nothing on the board is tried again by the pass and
/// by its own next write, each a failure naming it, with no second create; it stays open and
/// holding, bound to nothing.
// llmlint: ignore[expensive_tests_stay_behind_their_own_edge] one launch and a few writes through the compiled CLI against the loopback, behind the same edge as this file's other journeys for the same reason.
#[test]
fn a_copy_whose_create_left_nothing_is_tried_again_with_no_second_create_and_stays_held() {
    let host = Host::new(
        "hbp-create-left-nothing",
        &rules_declaring(&[("r0", "public")]),
        &[("stuck-plan", &["r0"])],
        &[],
    );
    let mut task = host.task("stuck-plan", "stuck");
    task["block"] = json!({"scope": "host"});
    host.refuse(json!([{"match": "createIssue(", "status": 502, "times": 1}]));
    let mark = host.mark();
    let id = host.raise_failing(&task, &[]);

    let pass = host.pass(AT_ONCE, &[]);
    assert_eq!(
        failed_attempts(&pass),
        std::slice::from_ref(&id),
        "{}",
        pass.stderr
    );
    pass.err_has("no second create was sent");
    let again = host.raise_failing(&task, &[]);
    assert_eq!(again, id);

    let spent = host.since(&mark);
    assert_eq!(spent.creates(), ["Decide stuck"], "{:#?}", spent.requests);
    assert_eq!(spent.lookups(), 2 * EMPTY_TRY, "{:#?}", spent.requests);
    assert!(host.issues_titled("Decide stuck").is_empty());
    let item = host.item("stuck");
    assert_eq!(item["state"], "open", "{item:#}");
    assert!(item["tracker"].is_null(), "{item:#}");
    assert_eq!(item["block"]["scope"], "host", "{item:#}");
}

/// A new task's copy refused at its field write, after its create was sent: the store takes
/// back the issue it filed, so the task stays open and holding on the host with no tracker
/// bound. Once the board accepts, the recovery pass delivers it — one issue, its fields set,
/// and the tracker bound only then — and a later pass copies nothing.
// llmlint: ignore[expensive_tests_stay_behind_their_own_edge] one launch and a few writes through the compiled CLI against the loopback, behind the same edge as this file's other journeys for the same reason.
#[test]
fn a_copy_refused_at_its_field_write_is_delivered_once_by_the_pass() {
    let host = Host::new(
        "hbp-field-write",
        &rules_declaring(&[("r0", "public")]),
        &[("fields-plan", &["r0"])],
        &[],
    );
    let mut task = host.task("fields-plan", "fielded");
    task["block"] = json!({"scope": "host"});
    host.refuse_all("updateProjectV2ItemFieldValue(");
    let mark = host.mark();
    let id = host.raise_failing(&task, &[]);
    let refused = host.since(&mark);
    assert_eq!(
        refused.creates(),
        ["Decide fielded"],
        "{:#?}",
        refused.requests
    );
    assert!(
        refused
            .requests
            .iter()
            .any(|request| request["refused"] == true
                && Spent::query(request).contains("updateProjectV2ItemFieldValue(")),
        "{:#?}",
        refused.requests
    );
    let item = host.item("fielded");
    assert_eq!(item["id"], id.as_str());
    assert_eq!(item["state"], "open", "{item:#}");
    assert!(item["tracker"].is_null(), "{item:#}");
    assert_eq!(item["block"]["scope"], "host", "{item:#}");

    host.refuse(json!([]));
    let first = host.pass(AT_ONCE, &[(RETRY_ENV, NEVER)]);
    assert!(failed_attempts(&first).is_empty(), "{}", first.stderr);
    let filed = host.issues_titled("Decide fielded");
    assert_eq!(filed.len(), 1, "{filed:#?}");
    let node = filed[0]["id"].as_str().expect("an issue id").to_owned();
    let held =
        board_item(&host, &node).unwrap_or_else(|| panic!("{node} is on no public board item"));
    assert!(
        held["values"][format!("STATUS_{PUBLIC_BOARD}")].is_string(),
        "{held:#}"
    );
    let number = filed[0]["number"].as_u64().expect("an issue number");
    let item = host.item("fielded");
    assert!(
        item["tracker"]["url"]
            .as_str()
            .is_some_and(|url| url.ends_with(&format!("/issues/{number}"))),
        "{item:#}"
    );

    let mark = host.mark();
    let second = host.pass(AT_ONCE, &[(RETRY_ENV, NEVER)]);
    assert!(failed_attempts(&second).is_empty(), "{}", second.stderr);
    let again = host.since(&mark);
    assert!(again.requests.is_empty(), "{:#?}", again.requests);
    assert_eq!(host.issues_titled("Decide fielded").len(), 1);
}

/// A host whose record of owed copies cannot be written says so on the write that failed to
/// keep it, and still keeps the item open and held with no tracker; a pass due meanwhile copies
/// nothing; once the record can be written again, the recovery pass delivers the task once.
// llmlint: ignore[expensive_tests_stay_behind_their_own_edge] one launch and a few writes through the compiled CLI against the loopback, behind the same edge as this file's other journeys for the same reason.
#[test]
fn an_unwritable_retry_record_is_said_and_the_task_is_still_held_and_later_delivered() {
    let host = Host::new(
        "hbp-unwritable-retries",
        &rules_declaring(&[("r0", "public")]),
        &[("kept-plan", &["r0"])],
        &[("loose-plan", &["r0"])],
    );
    // A directory where the record goes: no write of the record can replace it.
    let record = host.world.runs.join("human-items/projection-retries.json");
    if record.is_file() {
        std::fs::remove_file(&record).expect("the record is removed");
    }
    std::fs::create_dir_all(&record).expect("a directory where the record goes");
    // A task of a plan no run holds, its plan's read refused: its copy fails before the store
    // is asked for anything, so a later try may deliver it.
    host.refuse_all(&format!("/board/{PLANS_BOARD}/graphql"));
    let mut task = host.unheld_task("kept-plan", "loose-plan", "unkept");
    task["block"] = json!({"scope": "host"});
    let raised = host.raise(&task, &[]);
    raised
        .exited(0)
        .err_has("projection-retries.json could not be written")
        .err_has("could not be read")
        .err_has("is recorded and held");
    let id = failed_attempts(&raised);
    assert_eq!(id.len(), 1, "{}", raised.stderr);
    // A pass due while the record cannot be written claims nothing it could keep, so it runs
    // no copy: without the claim every process would run one.
    host.refuse(json!([]));
    let mark = host.mark();
    let unkept = host.pass(AT_ONCE, &[(RETRY_ENV, NEVER)]);
    unkept.err_has("could not be written");
    assert!(failed_attempts(&unkept).is_empty(), "{}", unkept.stderr);
    assert!(host.since(&mark).requests.is_empty());
    assert!(host.issues_titled("Decide unkept").is_empty());

    std::fs::remove_dir(&record).expect("the directory is removed");
    host.refuse(json!([]));
    let pass = host.pass(AT_ONCE, &[(RETRY_ENV, NEVER)]);
    pass.err_lacks("could not be written");
    let item = host.item("unkept");
    assert_eq!(item["id"], id[0].as_str());
    assert_eq!(item["state"], "open", "{item:#}");
    assert_eq!(item["block"]["scope"], "host", "{item:#}");
    let filed = host.issues_titled("Decide unkept");
    assert_eq!(filed.len(), 1, "{filed:#?}");
    let number = filed[0]["number"].as_u64().expect("an issue number");
    assert!(
        item["tracker"]["url"]
            .as_str()
            .is_some_and(|url| url.ends_with(&format!("/issues/{number}"))),
        "{item:#}"
    );
    let mark = host.mark();
    host.pass(AT_ONCE, &[(RETRY_ENV, NEVER)]);
    assert!(host.since(&mark).requests.is_empty());
}

/// When `run` said `id`'s next recovery attempt is due, in Unix milliseconds.
fn due_said(run: &crate::harness::Run, id: &str) -> u64 {
    let said = run
        .stderr
        .split_once(&format!("the task {id} "))
        .unwrap_or_else(|| panic!("nothing said of {id}: {}", run.stderr))
        .1;
    let stamp = said
        .split_once("by a recovery pass from ")
        .unwrap_or_else(|| panic!("no due time: {said}"))
        .1;
    let stamp = &stamp[..24];
    // `YYYY-MM-DDTHH:MM:SS.mmmZ`, as the engine writes every stamp.
    let number = |range: std::ops::Range<usize>| -> i64 {
        stamp[range].parse().unwrap_or_else(|_| panic!("{stamp}"))
    };
    let (mut year, month, day) = (number(0..4), number(5..7), number(8..10));
    // Howard Hinnant's days_from_civil.
    year -= i64::from(month <= 2);
    let era = year.div_euclid(400);
    let yoe = year - era * 400;
    let doy = (153 * (month + if month > 2 { -3 } else { 9 }) + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    let seconds = days * 86_400 + number(11..13) * 3_600 + number(14..16) * 60 + number(17..19);
    u64::try_from(seconds * 1_000 + number(20..23)).expect("a stamp after 1970")
}

fn now_ms() -> u64 {
    u64::try_from(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("after 1970")
            .as_millis(),
    )
    .expect("milliseconds")
}

/// A failing task's recovery waits double with each failure to their cap, and its own next
/// write tries it whatever it waits; a pass takes the tasks due longest and the next pass the
/// others; a rate limit ends a pass, and a later one tries what it left.
// llmlint: ignore[expensive_tests_stay_behind_their_own_edge] one launch and some twenty writes through the compiled CLI against the loopback, behind the same edge as this file's other journeys for the same reason.
#[test]
fn owed_copies_back_off_to_a_cap_are_taken_due_longest_and_a_rate_limit_ends_a_pass() {
    let host = Host::new(
        "hbp-backoff",
        &rules_declaring(&[("r0", "public")]),
        &[("slow-plan", &["r0"])],
        &[],
    );
    host.refuse_reads();

    // Ten failing writes of one task, each a try whatever its wait; at a first wait of 1000
    // seconds each wait doubles, to the cap of 144 first waits.
    let first_wait: u64 = 1_000_000;
    let slow = host.task("slow-plan", "slow");
    for (failure, factor) in [1u64, 2, 4, 8, 16, 32, 64, 128, 144, 144]
        .iter()
        .enumerate()
    {
        let before = now_ms();
        let raised = host.raise(&slow, &[(RETRY_ENV, "1000")]);
        let after = now_ms();
        raised.exited(0);
        let tried = failed_attempts(&raised);
        assert_eq!(tried.len(), 1, "write {failure}: {}", raised.stderr);
        let due = due_said(&raised, &tried[0]);
        let wait = factor * first_wait;
        // Which multiple of the first wait it is, never how long the write took: every two
        // multiples are a whole first wait apart, so half of one either side names exactly one,
        // however the host's and the journey's clocks drift against the write.
        let slack = first_wait / 2;
        assert!(
            due + slack >= before + wait && due <= after + wait + slack,
            "write {failure} waits {} ms, not {wait}",
            due.saturating_sub(before)
        );
        if failure == 2 {
            // A pass now leaves it alone: its wait has not elapsed.
            let pass = host.pass(AT_ONCE, &[]);
            assert!(failed_attempts(&pass).is_empty(), "{}", pass.stderr);
        }
    }

    // Five due at once: a pass takes the three due longest, the next pass the other two.
    let due: Vec<String> = (1..=5)
        .map(|n| host.raise_failing(&host.task("slow-plan", &format!("d{n}")), &[]))
        .collect();
    let first = host.pass(AT_ONCE, &[(RETRY_ENV, NEVER)]);
    assert_eq!(failed_attempts(&first), due[..3], "{}", first.stderr);
    let second = host.pass(AT_ONCE, &[(RETRY_ENV, NEVER)]);
    assert_eq!(failed_attempts(&second), due[3..], "{}", second.stderr);

    // A rate limit on the pass's second try ends it: the third is left for a later pass. Each
    // try of these, their creates sent, is the lookups of an empty try.
    let limited: Vec<String> = (1..=3)
        .map(|n| host.raise_failing(&host.task("slow-plan", &format!("e{n}")), &[]))
        .collect();
    host.refuse(json!([
        {"match": PUBLIC_READS, "status": 502, "times": 1},
        {"match": PUBLIC_READS, "status": 429, "times": 1},
    ]));
    let mark = host.mark();
    let ended = host.pass(AT_ONCE, &[(RETRY_ENV, NEVER)]);
    let spent = host.since(&mark);
    assert_eq!(failed_attempts(&ended), limited[..2], "{}", ended.stderr);
    assert_eq!(spent.requests.len(), 2, "{:#?}", spent.requests);
    assert!(host.item("e3")["tracker"].is_null());
    let mark = host.mark();
    let later = host.pass(AT_ONCE, &[(RETRY_ENV, NEVER)]);
    assert_eq!(failed_attempts(&later), limited[2..], "{}", later.stderr);
    assert_eq!(host.since(&mark).lookups(), EMPTY_TRY);
}

/// The recovery pass runs once an interval for the whole host: of processes sharing one
/// journal — three at once, then two after them — exactly one runs a pass, and the first to
/// arrive once the interval has passed runs exactly one more, on other tasks.
// llmlint: ignore[expensive_tests_stay_behind_their_own_edge] one launch and some twenty processes through the compiled CLI against the loopback, waiting out a shortened interval twice, behind the same edge as this file's other journeys for the same reason.
#[test]
fn one_recovery_pass_runs_an_interval_for_the_whole_host() {
    /// The shortened interval, in seconds: longer than the processes of one phase take.
    const EVERY: u64 = 5;
    let every = EVERY.to_string();
    let interval = std::time::Duration::from_secs(EVERY);
    let host = Host::new(
        "hbp-host-wide",
        &rules_declaring(&[("r0", "public")]),
        &[("busy-plan", &["r0"])],
        &[],
    );
    // Every attempt is one refused read of the board, which the loopback counts.
    host.refuse_reads();
    let owed: Vec<String> = (0..12)
        .map(|n| host.raise_failing(&host.task("busy-plan", &format!("t{n}")), &[]))
        .collect();
    // The host's last pass was its first command's; let the interval pass since then.
    std::thread::sleep(interval + std::time::Duration::from_millis(500));

    let env = [(RECOVERY_ENV, every.as_str()), (RETRY_ENV, NEVER)];
    let mark = host.mark();
    let from = host.world.finishing();
    let began = std::time::Instant::now();
    let mut runs: Vec<crate::harness::Run> = std::thread::scope(|scope| {
        let at_once: Vec<_> = (0..3)
            .map(|_| {
                let host = &host;
                let env = &env;
                scope.spawn(move || host.run(&["human-items", "list", "--json"], env))
            })
            .collect();
        at_once
            .into_iter()
            .map(|run| run.join().expect("a process"))
            .collect()
    });
    for _ in 0..2 {
        runs.push(host.run(&["human-items", "list", "--json"], &env));
    }
    assert!(
        began.elapsed() < interval,
        "the processes outlasted the {EVERY}-second interval they share, so they prove nothing"
    );
    let within = host.since(&mark);
    for run in &runs {
        run.exited(0);
    }
    // Read once over what every process left said: one pass's three tasks, each tried once.
    let (_, said) = host.world.finished_since(from);
    let pass = failed_in(&said);
    assert_eq!(pass.len(), 3, "{said}");
    assert_eq!(within.requests.len(), 3, "{:#?}", within.requests);
    assert!(pass.iter().all(|id| owed.contains(id)));

    std::thread::sleep(
        interval.saturating_sub(began.elapsed()) + std::time::Duration::from_millis(500),
    );
    let mark = host.mark();
    let next = host.run(&["human-items", "list", "--json"], &env);
    let after = host.run(&["human-items", "list", "--json"], &env);
    let spent = host.since(&mark);
    let tried = failed_attempts(&next);
    assert_eq!(tried.len(), 3, "{}", next.stderr);
    assert!(tried
        .iter()
        .all(|id| owed.contains(id) && !pass.contains(id)));
    assert!(failed_attempts(&after).is_empty(), "{}", after.stderr);
    assert_eq!(spent.requests.len(), 3, "{:#?}", spent.requests);
}

/// The fields of a projection record entry the build before this one reads, each refused
/// beside any other (`deny_unknown_fields`): what this build may write there.
const RECORD_FIELDS: [&str; 6] = [
    "state",
    "title",
    "body",
    "priority",
    "repositories",
    "reason",
];

/// A projection record the build before this one wrote is read, and nothing it records as
/// projected is copied again; and the record this build writes, with copies owed, holds only
/// what that build reads.
// llmlint: ignore[expensive_tests_stay_behind_their_own_edge] one launch and a few writes through the compiled CLI against the loopback, behind the same edge as this file's other journeys for the same reason.
#[test]
fn a_projection_record_the_build_before_wrote_is_read_and_this_build_writes_only_its_fields() {
    let host = Host::new(
        "hbp-record-shape",
        &rules_declaring(&[("r0", "public")]),
        &[("record-plan", &["r0"])],
        &[],
    );
    host.raise(&host.task("record-plan", "kept"), &[])
        .exited(0)
        .err_lacks("its projection into");
    let plan_number = host.github.state()["issues"]["record-plan"]["number"]
        .as_u64()
        .expect("the plan's number");
    let link = format!(
        "Plan: [plans:record-plan](https://github.com/{PLANS_REPOSITORY}/issues/{plan_number})"
    );
    // The record as the build before this one writes it, for both tasks copied so far — the
    // run's own human item and the task raised — each open and bound.
    let mut earlier = Map::new();
    for (key, body) in [
        (
            "run:record-plan#approve",
            "Approve it, which only a person can do.",
        ),
        ("kept", "What kept needs from a person."),
    ] {
        let item = item_of_key(&host.world, &host.launch, key);
        assert!(item["tracker"]["url"].is_string(), "{item:#}");
        earlier.insert(
            item["id"].as_str().unwrap().to_owned(),
            json!({"state": "open", "title": item["title"], "body": format!("{body}\n\n{link}"),
                   "priority": item["priority"], "repositories": ["github.com/owner/r0"]}),
        );
    }
    let record = host.world.runs.join("human-items/projected.json");
    std::fs::write(&record, Value::Object(earlier.clone()).to_string()).expect("the record");

    let mark = host.mark();
    host.pass(AT_ONCE, &[]).err_lacks("projection record");
    host.raise(&host.task("record-plan", "after"), &[])
        .exited(0)
        .err_lacks("its projection into")
        .err_lacks("projection record");
    let spent = host.since(&mark);
    assert_eq!(spent.creates(), ["Decide after"], "{:#?}", spent.requests);
    assert_eq!(spent.lookups(), 0, "{:#?}", spent.requests);
    assert_eq!(host.issues_titled("Decide kept").len(), 1);

    // Copies owed: what this build writes there is still only what the build before reads.
    host.refuse_reads();
    host.raise_failing(&host.task("record-plan", "owed"), &[]);
    let pass = host.pass(AT_ONCE, &[]);
    assert_eq!(failed_attempts(&pass).len(), 1, "{}", pass.stderr);
    let written: Map<String, Value> =
        serde_json::from_slice(&std::fs::read(&record).expect("the record is written"))
            .expect("the record is a map of tasks");
    for id in earlier.keys() {
        assert!(written.contains_key(id), "{written:#?}");
    }
    let owed = host.item("owed")["id"].as_str().unwrap().to_owned();
    assert!(!written.contains_key(&owed), "{written:#?}");
    for (id, entry) in &written {
        let fields = entry.as_object().unwrap_or_else(|| panic!("{id}: {entry}"));
        assert!(
            fields
                .keys()
                .all(|field| RECORD_FIELDS.contains(&field.as_str())),
            "{id} holds a field the build before refuses: {entry}"
        );
        assert!(
            ["open", "completed", "dismissed"].contains(&fields["state"].as_str().unwrap_or("")),
            "{entry}"
        );
    }
}
