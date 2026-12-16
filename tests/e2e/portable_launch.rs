//! A plan written and reviewed on one host, launched on another.
//!
//! Every journey here drives the compiled binary as a subprocess over a real `local-md` plan
//! store with a second `board` source, the real `onetaskgraph` binary copying between them,
//! the real `onevcs` linked into the binary with each host's own registry and state root, a
//! real bare origin and real git, and the real human-item store. Host A is [`World`] itself;
//! host B is [`World::on_host`]: an empty runs root, an empty session history, and its own
//! registry holding its own clone of the origin under an alias A has never heard of.
//!
//! The host's review policy and its approvals are the host's, so they live where a host puts
//! them — in a registered check ([`host_check`]) — and the approval authority an item resolves
//! through is the host's configured adapter ([`launch_dir`]).

// llmlint: ignore-file[e2e_not_mocked] `World` substitutes the `oneagentgraph` sibling at its
// subprocess boundary — a real agent turn is a paid one — and nothing inside the crate under
// test, which runs as the compiled binary over real plan, run, human-item and `onevcs` stores
// and real git. The registered check, its review hook and the approval authority are the
// host's own programs, which this crate calls across its documented process boundaries by
// definition; `harness.rs` carries the full rationale.

use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use crate::harness::{git, plan_of, posix_script, shell_path, Repository, Run, World};

/// The identity every node names: portable, where a checkout's path or alias is not.
const IDENTITY: &str = "github.com/owner/service";
const ORIGIN: &str = "https://github.com/owner/service.git";
/// Host A's alias for its checkout, which the plan prefers; host B has none of that name.
const ALIAS_A: &str = "service";
/// Host B's own alias for its clone of the same origin.
const ALIAS_B: &str = "service-b";
/// What the user said in host A's planning session, which the plan quotes.
const SAID: &str = "Ship the export endpoint, and document it beside the API.";
/// The review the host's policy requires of every record.
const KIND: &str = "review";
const BAR: &str = "host-plan-bar";
/// `plan check`'s status for a plan it refuses, and for a check it could not run.
const HAS_REFUSALS: i32 = 1;
const NOT_ANSWERED: i32 = 2;
/// `start`'s status for a launch it refuses.
const REFUSED: i32 = 2;

/// Host A and host B over one origin and one plan store.
struct Hosts {
    a: World,
    b: World,
    repo: Repository,
    /// Host B's own clone, registered under [`ALIAS_B`].
    b_checkout: PathBuf,
}

/// Two hosts. Host B is made before the origin exists, so it clones and registers nothing
/// under host A's alias; it is then handed its own clone under [`ALIAS_B`], host A's rules,
/// and a history store holding nothing.
fn hosts(name: &str) -> Hosts {
    let base = World::new(name);
    let board = base.store_apart("board");
    std::fs::create_dir_all(&board).expect("the board");
    let a = base
        .with_env("ONETASKGRAPH_SOURCES__BOARD__PLUGIN", "local-md")
        .with_env(
            "ONETASKGRAPH_SOURCES__BOARD__CONFIG__ROOT",
            board.to_str().expect("a path"),
        );
    let empty_history = a.root.join("host-b-history");
    std::fs::create_dir_all(&empty_history).expect("an empty history");
    let b = a.on_host("host-b").with_env(
        "ONEHARNESS_HISTORY_DIR",
        empty_history.to_str().expect("a path"),
    );
    let repo = a.repository("local-direct", &[]);
    std::fs::copy(
        a.onevcs_home().join("rules.yml"),
        b.onevcs_home().join("rules.yml"),
    )
    .expect("host B states the same rules");
    let at = a.root.join("hosts").join("host-b");
    git(&a, &at, &["clone", &repo.origin.to_string_lossy(), ALIAS_B]);
    let b_checkout = at.join(ALIAS_B);
    b.register(&b_checkout, Some(ORIGIN));
    a.said(&[SAID]);
    Hosts {
        a,
        b,
        repo,
        b_checkout,
    }
}

/// A lifecycle node of [`IDENTITY`] preferring host A's checkout.
fn node(id: &str, deps: &[&str]) -> Value {
    json!({
        "id": id,
        "repo": IDENTITY,
        "execution_checkout": ALIAS_A,
        "persona": "engineer",
        "title": format!("feat: ship {id}"),
        "task": format!(
            "## What\nShip {id}.\n\n## Why\nUsers need it.\n\n## Acceptance criteria\n- {id} is published."
        ),
        "deps": deps,
    })
}

/// A plan of `nodes` quoting what the user said in host A's session.
fn quoting(world: &World, name: &str, nodes: Vec<Value>) -> Value {
    let mut plan = plan_of(name, nodes);
    plan["user_words"] = json!({"session": world.session, "quotes": [SAID]});
    plan
}

/// A hook passing every record a review offers it, as a reviewer who read it did.
fn passing_hook(world: &World) -> PathBuf {
    posix_script(&world.root, "reviewer-passes", "cat > /dev/null\nexit 0")
}

/// `plan review` of `project` under the host's kind and bar, judged by `hook`.
fn review(world: &World, project: &str, hook: &Path) -> Run {
    world.run(&[
        "plan",
        "review",
        project,
        "--kind",
        KIND,
        "--bar",
        BAR,
        "--by",
        "planner",
        "--plan-edit-hook",
        &hook.to_string_lossy(),
        "--without-outputs",
    ])
}

/// The authority an approval adapter records in: `authority/current` holds the design
/// document's version it would approve, `authority/approved` one `<board_copy> <key>` line
/// per approval it recorded.
fn authority(world: &World) -> PathBuf {
    let dir = world.root.join("authority");
    std::fs::create_dir_all(&dir).expect("the authority");
    dir
}

/// The design document's version is now `version`, as an edit of it makes it.
fn design_at(world: &World, version: &str) {
    std::fs::write(authority(world).join("current"), version).expect("the version");
}

/// Approve `board_copy` at `key` in the authority directly: an approval made elsewhere.
fn approved_elsewhere(world: &World, board_copy: &str, key: &str) {
    let path = authority(world).join("approved");
    let mut held = std::fs::read_to_string(&path).unwrap_or_default();
    held.push_str(&format!("{board_copy} {key}\n"));
    std::fs::write(path, held).expect("the approval");
}

fn approvals(world: &World) -> Vec<String> {
    std::fs::read_to_string(authority(world).join("approved"))
        .unwrap_or_default()
        .lines()
        .map(str::to_owned)
        .collect()
}

/// The host's registered check: its review policy and its design approval, side-effect
/// free, answering on stdout as every registered check does.
///
/// - **Review.** Every open record of the plan holds a valid `review` under the host's bar,
///   as the engine's own attestation check answers it: `plan review` with a hook that refuses
///   whatever it is offered offers only what lacks one, and records nothing when it refuses.
/// - **Approval.** The authority has approved the design document's current version for this
///   project; where it has not, the refusal carries the question to raise, keyed by that
///   version, so an approval of one version never answers for another.
fn host_check(world: &World) -> PathBuf {
    let refuser = posix_script(
        &world.root,
        "reviewer-refuses",
        "cat > /dev/null\necho 'not reviewed under the host bar' >&2\nexit 1",
    );
    let a = shell_path(&authority(world));
    posix_script(
        &world.root,
        "host-check",
        &format!(
            "doc=$(cat)\n\
             project=$(printf '%s' \"$doc\" | grep -o '\"project\":\"[^\"]*\"' | head -1 | sed 's/.*:\"\\(.*\\)\"/\\1/')\n\
             refusals=''\n\
             add() {{ if [ -n \"$refusals\" ]; then refusals=\"$refusals,\"; fi; refusals=\"$refusals$1\"; }}\n\
             if ! '{bin}' plan review \"$project\" --kind {KIND} --bar {BAR} --by host-check \
             --plan-edit-hook '{refuser}' --without-outputs > /dev/null 2>&1; then\n\
             add '{{\"node\":null,\"field\":null,\"reason\":\"a record of the plan holds no valid review under the host bar; review it again before it launches\"}}'\n\
             fi\n\
             current=$(cat '{a}/current' 2>/dev/null || echo v1)\n\
             if ! grep -qx \"$project $current\" '{a}/approved' 2>/dev/null; then\n\
             add \"{{\\\"node\\\":null,\\\"field\\\":null,\\\"reason\\\":\\\"the design document at $current has no recorded approval\\\",\\\"human_item\\\":{{\\\"schema_version\\\":1,\\\"dedup_key\\\":\\\"design-approval:$project:$current\\\",\\\"kind\\\":\\\"question\\\",\\\"title\\\":\\\"Approve the design at $current?\\\",\\\"body\\\":\\\"Read the design document at $current and approve it, or ask for another pass.\\\",\\\"choices\\\":[{{\\\"id\\\":\\\"approve\\\",\\\"title\\\":\\\"Approve\\\",\\\"description\\\":\\\"It is right as written.\\\"}},{{\\\"id\\\":\\\"revise\\\",\\\"title\\\":\\\"Revise\\\",\\\"description\\\":\\\"It needs another pass.\\\"}}],\\\"priority\\\":\\\"high\\\",\\\"owner\\\":{{\\\"session\\\":\\\"$ONEPIPELINE_LAUNCHER_SESSION\\\",\\\"run\\\":null,\\\"plan\\\":\\\"$project\\\"}},\\\"block\\\":{{\\\"scope\\\":\\\"plan\\\",\\\"plan\\\":\\\"$project\\\"}},\\\"approval\\\":{{\\\"board_copy\\\":\\\"$project\\\",\\\"key\\\":\\\"$current\\\"}},\\\"approval_action\\\":{{\\\"adapter\\\":\\\"authority\\\",\\\"choice\\\":\\\"approve\\\"}}}}}}\"\n\
             fi\n\
             printf '{{\"refusals\":[%s]}}' \"$refusals\"",
            bin = shell_path(&crate::harness::binary()),
            refuser = shell_path(&refuser),
        ),
    )
}

/// A launch directory configuring human items and the `authority` adapter: asked to approve
/// the version the authority holds, it records `<board_copy> <key>` once however often it is
/// asked; asked to approve another it records nothing. Either way it answers the version it
/// holds, which is what the item store compares with the one the item quotes.
fn launch_dir(world: &World, name: &str) -> PathBuf {
    let a = shell_path(&authority(world));
    let adapter = posix_script(
        &world.root,
        &format!("{name}-adapter"),
        &format!(
            "request=$(cat)\n\
             key=$(printf '%s' \"$request\" | sed -n 's/.*\"key\":\"\\([^\"]*\\)\".*/\\1/p')\n\
             board=$(printf '%s' \"$request\" | sed -n 's/.*\"board_copy\":\"\\([^\"]*\\)\".*/\\1/p')\n\
             current=$(cat '{a}/current' 2>/dev/null || echo v1)\n\
             if [ \"$key\" = \"$current\" ]; then\n\
             grep -qx \"$board $key\" '{a}/approved' 2>/dev/null || echo \"$board $key\" >> '{a}/approved'\n\
             fi\n\
             printf '{{\"board_copy\":\"%s\",\"key\":\"%s\"}}' \"$board\" \"$current\""
        ),
    );
    let dir = world.root.join(name);
    std::fs::create_dir_all(dir.join(".git")).expect("a launch directory");
    std::fs::create_dir_all(dir.join(".onepipeline")).expect("its configuration");
    std::fs::write(
        dir.join(".onepipeline/config.yaml"),
        format!(
            "human_items:\n  enabled: true\n  approval_adapters:\n    authority:\n      command: [{}]\n",
            serde_json::to_string(&adapter.to_string_lossy()).expect("a path")
        ),
    )
    .expect("the configuration");
    dir
}

/// `plan check <project> --check <check> --json` from `dir`, answered as its one object.
fn checked(world: &World, dir: &Path, project: &str, check: &Path) -> (Run, Value) {
    let run = world.run_from(
        dir,
        &[
            "plan",
            "check",
            project,
            "--check",
            &check.to_string_lossy(),
            "--json",
        ],
    );
    let answer = serde_json::from_str(run.stdout.trim())
        .unwrap_or_else(|why| panic!("plan check printed no object ({why}): {}", run.stdout));
    (run, answer)
}

/// `start <project> --check <check> --attach` from `dir`.
fn start(world: &World, dir: &Path, project: &str, check: &Path) -> Run {
    world.run_from(
        dir,
        &[
            "start",
            project,
            "--check",
            &check.to_string_lossy(),
            "--attach",
        ],
    )
}

/// Every human item the store under `world`'s runs root holds, as `dir` reads it.
fn items(world: &World, dir: &Path) -> Vec<Value> {
    let listed = world.run_from(dir, &["human-items", "list", "--all", "--json"]);
    listed.exited(0);
    serde_json::from_str(listed.stdout.trim()).expect("a list of items")
}

/// How many times the item journal recorded a raise.
fn raised_events(world: &World) -> usize {
    std::fs::read_to_string(world.runs.join("human-items/events.ndjson"))
        .unwrap_or_default()
        .matches("human-item-raised")
        .count()
}

/// The board copy `copied` made, by its qualified id.
fn copy_to_board(world: &World, project: &str) -> String {
    let before = board_projects(world);
    crate::templates::otg(
        world,
        &[
            "project",
            "copy",
            project,
            "--to",
            "board",
            "--documents",
            "--json",
        ],
        None,
    );
    board_projects(world)
        .into_iter()
        .find(|id| !before.contains(id))
        .unwrap_or_else(|| panic!("copying {project} made no project on the board"))
}

fn board_projects(world: &World) -> Vec<String> {
    let listed = world.run_on(
        world.cmd_on(
            &crate::harness::onetaskgraph_binary(),
            &["project", "list", "--source", "board", "--json"],
        ),
        "project list",
    );
    let listed: Value = serde_json::from_str(&listed.stdout).expect("the board's projects");
    listed["items"]
        .as_array()
        .expect("a list")
        .iter()
        .filter_map(|item| item["id"].as_str().map(str::to_owned))
        .collect()
}

/// Create `project`'s design document, carried by every copy of the plan.
fn design_document(world: &World, project: &str) -> String {
    let body = world.root.join("design.md");
    std::fs::write(
        &body,
        "# Export design\n\nThe export endpoint streams NDJSON.\n",
    )
    .expect("the design");
    let native = project.split_once(':').expect("a qualified id").1;
    let made = crate::templates::otg(
        world,
        &[
            "document",
            "create",
            crate::harness::STORE_SOURCE,
            "--project",
            native,
            "--title",
            "Export design",
            "--body-file",
            &body.to_string_lossy(),
            "--no-interactive",
            "--json",
        ],
        None,
    );
    let made: Value = serde_json::from_str(&made.stdout).expect("the document");
    made["items"][0]["id"]
        .as_str()
        .expect("the document's id")
        .to_owned()
}

/// Every run `world`'s runs root holds, by name.
fn runs(world: &World) -> Vec<String> {
    let mut runs: Vec<String> = std::fs::read_dir(&world.runs)
        .map(|entries| {
            entries
                .filter_map(Result::ok)
                .filter(|entry| entry.path().join("launch.json").is_file())
                .map(|entry| entry.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    runs.sort();
    runs
}

/// The one run `world` launched.
fn only_run(world: &World) -> String {
    let runs = runs(world);
    assert_eq!(runs.len(), 1, "not exactly one run: {runs:?}");
    runs[0].clone()
}

/// What a checkout's own state is: its HEAD, its branches, and what its tree holds.
fn checkout_state(world: &World, checkout: &Path) -> (String, String, String) {
    (
        git(world, checkout, &["rev-parse", "HEAD"]),
        git(world, checkout, &["branch", "--list"]),
        git(
            world,
            checkout,
            &["status", "--porcelain", "--untracked-files=all"],
        ),
    )
}

/// The plan host A authors: two nodes, the second depending on the first, quoting the user,
/// with a design document; reviewed, its quotes verified where they were said, its design
/// approved. Answers its project id on host A's source.
fn authored(hosts: &Hosts, name: &str) -> String {
    let a = &hosts.a;
    let project = a.plan(
        name,
        &quoting(a, name, vec![node("api", &[]), node("docs", &["api"])]),
    );
    design_document(a, &project);
    a.run(&["plan", "check", &project, "--verify-user-words"])
        .exited(0);
    review(a, &project, &passing_hook(a)).exited(0);
    design_at(a, "v1");
    project
}

pub(crate) mod board_launch {
    //! Portable board launch journeys.
    use super::*;

    /// **A reviewed board plan launches on another host with nothing of the host that wrote
    /// it.** Host A authors, verifies, reviews and approves the plan, then copies it — both
    /// nodes, their dependency and the design document — to the board. Host B, with an empty
    /// runs root, an empty session history, no stored template answers and its own alias for
    /// the repository, accepts the copy under the host's check and launches it: the launch
    /// names the alias it falls back from and the checkout it clones from, each node is
    /// worked in a per-run clone and lands on the origin, and host B's publication checkout
    /// is exactly as it was.
    #[test]
    fn a_reviewed_board_plan_launches_on_a_host_with_none_of_its_authoring_state() {
        let hosts = hosts("portable-board-launch");
        let project = authored(&hosts, "portable");
        approved_elsewhere(&hosts.a, &project, "v1");
        let copy = copy_to_board(&hosts.a, &project);
        approved_elsewhere(&hosts.a, &copy, "v1");

        let b = &hosts.b;
        let dir = launch_dir(b, "launch-b");
        let check = host_check(b);
        assert_eq!(
            runs(b),
            Vec::<String>::new(),
            "host B's runs root is not empty"
        );
        let (run, answer) = checked(b, &dir, &copy, &check);
        run.exited(0);
        assert_eq!(answer["accepted"], json!(true), "{answer}");

        let publication = checkout_state(b, &hosts.b_checkout);
        b.script("api.work", "the export endpoint\n");
        b.script("docs.work", "the export docs\n");
        let launched = start(b, &dir, &copy, &check);
        launched.exited(0).err_has(&format!(
            "onepipeline: node 'api': execution checkout '{ALIAS_A}' is not registered on this \
             host, so its sessions are cloned from the publication checkout '{ALIAS_B}' at {} \
             instead",
            hosts.b_checkout.display()
        ));
        let result = b.run_json(&only_run(b), "result.json");
        assert_eq!(result["state"], "complete", "{result}");
        for settled in result["nodes"].as_array().expect("its nodes") {
            assert_eq!(settled["status"], "done", "{result}");
        }
        let landed = hosts.repo.base_commits(b);
        assert!(
            landed.contains(&"feat: ship api".to_owned())
                && landed.contains(&"feat: ship docs".to_owned()),
            "the origin's base did not advance by both nodes: {landed:?}"
        );
        // Each node was worked in a worktree its session cut, never in the publication
        // checkout, which the landing only fast-forwarded to the base it published.
        let run = only_run(b);
        for id in ["api", "docs"] {
            let dir = b
                .journal(&run)
                .into_iter()
                .find(|event| {
                    event["source"] == "agentgraph"
                        && event["kind"] == "turn-activity"
                        && event["labels"]["node"] == id
                })
                .and_then(|event| event["payload"]["dir"].as_str().map(str::to_owned))
                .unwrap_or_else(|| panic!("{id} was not dispatched"));
            assert!(
                dir.contains("worktree") && !Path::new(&dir).starts_with(&hosts.b_checkout),
                "{id} was not worked in a session's own worktree: {dir}"
            );
        }
        let (head, branches, tree) = checkout_state(b, &hosts.b_checkout);
        assert_eq!(
            (branches, tree),
            (publication.1, publication.2),
            "host B's publication checkout was worked in"
        );
        assert_eq!(
            head,
            git(b, &hosts.repo.origin, &["rev-parse", "main"]),
            "host B's publication checkout is not the base its landing published"
        );
        assert!(items(b, &dir).is_empty(), "a check result raised an item");
    }

    /// **Each separate change to a reviewed plan is refused on both hosts.** The body of a
    /// task, the repository a task names, the quotes the project claims and a dependency
    /// between tasks, each changed on its own copy of the reviewed plan, void its review:
    /// host A and host B both refuse to launch it under the host's check, and neither starts a
    /// run.
    #[test]
    fn a_changed_body_repository_quote_or_dependency_is_refused_on_both_hosts() {
        let hosts = hosts("portable-board-mutations");
        for (change, mutate) in super::MUTATIONS {
            let project = authored(&hosts, &format!("mutable-{change}"));
            let copy = copy_to_board(&hosts.a, &project);
            approved_elsewhere(&hosts.a, &copy, "v1");
            mutate(&hosts.a, &copy);
            for (host, world) in [("A", &hosts.a), ("B", &hosts.b)] {
                let dir = launch_dir(world, &format!("launch-{change}-{host}"));
                let refused = start(world, &dir, &copy, &host_check(world));
                refused
                    .exited(REFUSED)
                    .err_has("holds no valid review under the host bar");
                assert_eq!(
                    runs(world),
                    Vec::<String>::new(),
                    "a {change} change launched on host {host}"
                );
            }
        }
    }
}

/// Each change a reviewed plan's review seals, made to one copy of it through the store's own
/// command line, as a person editing the board does.
/// One named change, and how it is made to the copy of the plan it names.
type Mutation = (&'static str, fn(&World, &str));

pub(crate) const MUTATIONS: [Mutation; 4] = [
    ("body", |world, project| {
        let body = world.root.join("changed-body.md");
        std::fs::write(
            &body,
            "## What\nShip a different API.\n\n## Acceptance criteria\n- It is published.\n",
        )
        .expect("the new body");
        edit_task(
            world,
            project,
            "api",
            &["--body-file", &body.to_string_lossy()],
        );
    }),
    ("repository", |world, project| {
        edit_task(
            world,
            project,
            "api",
            &["--repository", "github.com/owner/elsewhere"],
        );
    }),
    ("quotes", |world, project| {
        let claim = json!({"session": world.session, "quotes": ["Something the user never said."]});
        crate::templates::otg(
            world,
            &[
                "project",
                "metadata",
                "set",
                project,
                "onepipeline.user_words",
                &claim.to_string(),
            ],
            None,
        );
    }),
    ("dependency", |world, project| {
        edit_task(world, project, "docs", &["--no-depends-on"]);
    }),
];

/// The id of `node`'s task on `project`.
fn task_of(world: &World, project: &str, node: &str) -> String {
    world
        .store_tasks(project)
        .into_iter()
        .find(|task| task["item"]["metadata"]["onepipeline.id"] == node)
        .and_then(|task| task["id"].as_str().map(str::to_owned))
        .unwrap_or_else(|| panic!("{project} holds no task {node}"))
}

/// `onetaskgraph task update` of `node`'s task with `flags`, and nothing else about it.
fn edit_task(world: &World, project: &str, node: &str, flags: &[&str]) {
    let id = task_of(world, project, node);
    let mut args = vec!["task", "update", id.as_str()];
    args.extend(flags);
    crate::templates::otg(world, &args, None);
}
