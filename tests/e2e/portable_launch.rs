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
        .lines()
        .filter(|line| line.contains("\"kind\":\"human-item-raised\""))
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
/// with a design document; reviewed, its quotes verified where they were said, and its
/// design at `v1`, which each journey approves where it needs to. Answers its project id
/// on host A's source.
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
    /// keeps its branches and a clean tree, its head only fast-forwarded to what landed.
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

pub(crate) mod quote_verification {
    //! Plan quote verification and board review journeys.
    use super::*;
    use crate::harness::agent;

    /// A plan of two agent nodes quoting the user, written on host A.
    fn quoted(hosts: &Hosts, name: &str) -> String {
        hosts.a.plan(
            name,
            &quoting(
                &hosts.a,
                name,
                vec![agent("build", &[]), agent("verify", &["build"])],
            ),
        )
    }

    /// **Only the planning check reads a session's history.** Host A, whose session heard the
    /// user, verifies the plan's quotes; host B, which never saw that session, checks and
    /// launches the same plan without reading any history, and refuses it only when asked to
    /// verify the quotes itself — naming the quote it does not hold. A quote changed after
    /// planning is refused by the planning check on host A, naming the changed quote, while
    /// an ordinary check still reads only its shape.
    #[test]
    fn ordinary_checks_and_starts_read_no_history_and_the_planning_check_verifies_quotes() {
        let hosts = hosts("portable-quotes");
        let project = quoted(&hosts, "quoted");
        let (a, b) = (&hosts.a, &hosts.b);
        a.run(&["plan", "check", &project, "--verify-user-words"])
            .exited(0);
        b.run(&["plan", "check", &project]).exited(0);
        b.run(&["plan", "check", &project, "--verify-user-words"])
            .exited(HAS_REFUSALS)
            .out_has(&format!(
                "session {}'s recorded user turns hold no verbatim excerpt matching {SAID:?}",
                a.session
            ));

        let changed = "Ship the export endpoint, and document it in the README.";
        crate::templates::otg(
            a,
            &[
                "project",
                "metadata",
                "set",
                &project,
                "onepipeline.user_words",
                &json!({"session": a.session, "quotes": [changed]}).to_string(),
            ],
            None,
        );
        a.run(&["plan", "check", &project, "--verify-user-words"])
            .exited(HAS_REFUSALS)
            .out_has(&format!("{changed:?}"))
            .out_lacks(&format!("{SAID:?}"));
        a.run(&["plan", "check", &project]).exited(0);

        b.run(&["start", &project, "--attach"]).exited(0);
        assert_eq!(runs(b).len(), 1, "host B did not launch the plan");
    }

    /// **What is recorded as the user's words live is still held to the acting session.** On
    /// host B, whose history never heard them, a reply `--as user` quoting what the user said
    /// on host A and an item answer `--as user` with that text are both refused, nothing
    /// appended and the item left open; on host A, whose session holds them, the same answer
    /// is recorded.
    #[test]
    fn live_reply_and_item_answer_attribution_is_still_held_to_the_acting_session() {
        let hosts = hosts("portable-live-words");
        let (a, b) = (&hosts.a, &hosts.b);
        b.script("slow.turn-open", "");
        b.script("slow.wait", "hold");
        let project = b.plan(
            "heldrun",
            &plan_of(
                "heldrun",
                vec![agent("slow", &[]), agent("later", &["slow"])],
            ),
        );
        b.run(&["start", &project, "--detach"]).exited(0);
        let run = only_run(b);
        b.until("the held node to be running", |world| {
            world
                .run(&["status", &run])
                .stdout
                .contains("slow: running")
        });
        let replies = b.run_file(&run, "channel/replies.jsonl");
        let before = std::fs::read_to_string(&replies).unwrap_or_default();
        b.run_with_stdin(
            &["reply", &run, "--as", "user"],
            &json!({"completion": false, "message": SAID}).to_string(),
        )
        .exited(REFUSED)
        .err_has(SAID);
        assert_eq!(
            std::fs::read_to_string(&replies).unwrap_or_default(),
            before,
            "a reply the acting session does not hold was appended"
        );

        let config = a.root.join("xdg/onepipeline");
        std::fs::create_dir_all(&config).expect("the configuration");
        std::fs::write(
            config.join("config.yaml"),
            "human_items:\n  enabled: true\n",
        )
        .expect("human items are on");
        for (world, held) in [(b, false), (a, true)] {
            let input = world.root.join(format!("question-{held}.json"));
            std::fs::write(
                &input,
                json!({
                    "schema_version": 1, "dedup_key": format!("words-{held}"), "kind": "question",
                    "title": "Which endpoint ships first?", "body": "Pick one.",
                    "priority": "high", "approval": null,
                    "owner": {"session": world.session, "run": null, "plan": null},
                    "block": {"scope": "nothing"},
                    "choices": [
                        {"id": "export", "title": "Export", "description": "The export endpoint."},
                        {"id": "import", "title": "Import", "description": "The import endpoint."}
                    ]
                })
                .to_string(),
            )
            .expect("the question");
            let raised = world.run(&["human-items", "raise", "--input", &input.to_string_lossy()]);
            raised.exited(0);
            let id = raised.json()["item"]["item"]["id"]
                .as_str()
                .expect("an id")
                .to_owned();
            let answered =
                world.run(&["human-items", "answer", &id, "--text", SAID, "--as", "user"]);
            let shown = world.run(&["human-items", "show", &id, "--json"]);
            shown.exited(0);
            if held {
                answered.exited(0);
                assert_ne!(shown.json()["item"]["state"], "open", "{}", shown.stdout);
            } else {
                answered.exited(REFUSED).err_has(SAID);
                assert_eq!(shown.json()["item"]["state"], "open", "{}", shown.stdout);
            }
        }
    }

    /// **A legacy board plan is reviewed afresh and launched with no authoring state.** A plan
    /// copied to the board with no review, no template answers and no run behind it is refused
    /// by host B's check for its missing review; host B reviews it directly, and it launches.
    #[test]
    fn a_legacy_board_plan_is_freshly_reviewed_and_launched_without_authoring_answers() {
        let hosts = hosts("portable-legacy");
        let (a, b) = (&hosts.a, &hosts.b);
        let project = quoted(&hosts, "legacy");
        let copy = copy_to_board(a, &project);
        design_at(a, "v1");
        approved_elsewhere(a, &copy, "v1");
        let dir = launch_dir(b, "launch-legacy");
        let check = host_check(b);
        let (run, answer) = checked(b, &dir, &copy, &check);
        run.exited(HAS_REFUSALS);
        assert_eq!(
            answer["refusals"]
                .as_array()
                .expect("refusals")
                .iter()
                .map(|refusal| refusal["reason"].as_str().unwrap_or_default())
                .collect::<Vec<_>>(),
            vec![
                "a record of the plan holds no valid review under the host bar; review it again \
                 before it launches"
            ],
            "{answer}"
        );
        start(b, &dir, &copy, &check).exited(REFUSED);
        assert_eq!(runs(b), Vec::<String>::new(), "an unreviewed plan launched");

        review(b, &copy, &passing_hook(b)).exited(0);
        checked(b, &dir, &copy, &check).0.exited(0);
        start(b, &dir, &copy, &check).exited(0);
        assert_eq!(runs(b).len(), 1, "the reviewed legacy plan did not launch");
    }
}

pub(crate) mod aggregated_refusal {
    //! Registered check approval and aggregated refusal journeys.
    use super::*;
    use crate::harness::agent;

    /// A registered check refusing `node` for the host's own reason, with no item.
    fn budget_check(world: &World) -> PathBuf {
        posix_script(
            &world.root,
            "budget-check",
            "cat > /dev/null\nprintf '{\"refusals\":[{\"node\":\"api\",\"field\":\"task\",\"reason\":\"api is over the host budget\"}]}'",
        )
    }

    /// A registered check that cannot answer.
    fn broken_check(world: &World) -> PathBuf {
        posix_script(
            &world.root,
            "broken-check",
            "cat > /dev/null\necho 'the budget ledger is unreachable' >&2\nexit 3",
        )
    }

    /// `args` from `dir`, each `--check` named.
    fn with_checks(world: &World, dir: &Path, verb: &[&str], checks: &[&Path]) -> Run {
        let mut args: Vec<String> = verb.iter().map(|word| (*word).to_owned()).collect();
        for check in checks {
            args.push("--check".to_owned());
            args.push(check.to_string_lossy().into_owned());
        }
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        world.run_from(dir, &args)
    }

    /// **Every independent defect is reported together, and a check raises nothing.** An
    /// unreviewed plan whose design has no approval, one of whose nodes names a repository
    /// this host never registered, under a check refusing it for the host's budget and one
    /// that cannot answer: `plan check` reports every one of them in one answer, the
    /// approval refusal carrying its item, and raises nothing. A refused `start` reports the
    /// same, raises the item once, and a second refused `start` asks nothing again.
    #[test]
    fn every_independent_defect_is_reported_together_and_only_a_refused_start_raises() {
        let hosts = hosts("portable-aggregate");
        let a = &hosts.a;
        let mut absent = node("absent", &[]);
        absent["repo"] = json!("https://github.com/owner/absent.git");
        absent["execution_checkout"] = Value::Null;
        let project = a.plan(
            "aggregate",
            &plan_of("aggregate", vec![node("api", &[]), absent]),
        );
        design_at(a, "v1");
        let dir = launch_dir(a, "launch-aggregate");
        let checks = [host_check(a), budget_check(a), broken_check(a)];
        let checks: Vec<&Path> = checks.iter().map(PathBuf::as_path).collect();

        let checked = with_checks(a, &dir, &["plan", "check", &project, "--json"], &checks);
        checked.exited(NOT_ANSWERED);
        let answer: Value = serde_json::from_str(checked.stdout.trim()).expect("one object");
        let refusals = answer["refusals"].as_array().expect("refusals");
        let reasons: Vec<&str> = refusals
            .iter()
            .map(|refusal| refusal["reason"].as_str().unwrap_or_default())
            .collect();
        for said in [
            "repository 'github.com/owner/absent' is not registered on this host",
            "holds no valid review under the host bar",
            "the design document at v1 has no recorded approval",
            "api is over the host budget",
        ] {
            assert!(
                reasons.iter().any(|reason| reason.contains(said)),
                "{said:?} is not among {reasons:?}"
            );
        }
        let with_items: Vec<&Value> = refusals
            .iter()
            .filter(|refusal| refusal.get("human_item").is_some())
            .collect();
        assert_eq!(with_items.len(), 1, "{answer}");
        assert_eq!(
            with_items[0]["human_item"]["dedup_key"],
            json!(format!("design-approval:{project}:v1")),
            "{answer}"
        );
        let unrunnable = answer["unrunnable"].as_array().expect("unrunnable");
        assert_eq!(unrunnable.len(), 1, "{answer}");
        assert_eq!(unrunnable[0]["exit_code"], json!(3), "{answer}");
        assert!(items(a, &dir).is_empty(), "plan check raised an item");
        assert_eq!(raised_events(a), 0, "plan check raised an item");

        for attempt in 0..2 {
            let refused = with_checks(a, &dir, &["start", &project, "--attach"], &checks);
            refused
                .exited(REFUSED)
                .err_has("was refused before any run was started")
                .err_has("repository 'github.com/owner/absent' is not registered on this host")
                .err_has("holds no valid review under the host bar")
                .err_has("api is over the host budget")
                .err_has("could not be run (exit 3): the budget ledger is unreachable")
                .err_has(&format!(
                    "('design-approval:{project}:v1'): Approve the design at v1?"
                ));
            assert_eq!(runs(a), Vec::<String>::new(), "attempt {attempt} launched");
            let raised = items(a, &dir);
            assert_eq!(raised.len(), 1, "attempt {attempt}: {raised:?}");
            assert_eq!(
                raised_events(a),
                1,
                "attempt {attempt} raised the question again"
            );
        }
    }

    /// **An approval recorded through the host's adapter lets the retry launch, and only for
    /// the version it approved.** Host A's refused starts raise a question for each version of
    /// the design they met; host B's raises its own for the version it meets, and does not
    /// raise it twice. An answer to a question about an edited-away version is refused and
    /// approves nothing, the question dismissed for the document it no longer reads; host B's
    /// answer for the current version is recorded by the authority, and host B's retry
    /// launches. Host A's own question for that version stays open until it is answered, and
    /// then approves what is already approved and records nothing more.
    #[test]
    fn an_adapter_approval_lets_the_retry_launch_and_a_stale_question_cannot_approve() {
        let hosts = hosts("portable-approval");
        let (a, b) = (&hosts.a, &hosts.b);
        let project = a.plan(
            "approval",
            &plan_of(
                "approval",
                vec![agent("build", &[]), agent("verify", &["build"])],
            ),
        );
        review(a, &project, &passing_hook(a)).exited(0);
        let copy = copy_to_board(a, &project);
        let (dir_a, dir_b) = (launch_dir(a, "launch-a"), launch_dir(b, "launch-b"));
        let (check_a, check_b) = (host_check(a), host_check(b));
        let question = |world: &World, dir: &Path, version: &str| -> String {
            let key = format!("design-approval:{copy}:{version}");
            items(world, dir)
                .into_iter()
                .find(|item| item["item"]["dedup_key"] == key.as_str())
                .and_then(|item| item["item"]["id"].as_str().map(str::to_owned))
                .unwrap_or_else(|| panic!("no question for {version}"))
        };
        let shown = |world: &World, dir: &Path, id: &str| -> Value {
            let shown = world.run_from(dir, &["human-items", "show", id, "--json"]);
            shown.exited(0);
            shown.json()["item"].clone()
        };

        design_at(a, "v1");
        start(a, &dir_a, &copy, &check_a).exited(REFUSED);
        let a_v1 = question(a, &dir_a, "v1");
        design_at(a, "v2");
        start(a, &dir_a, &copy, &check_a).exited(REFUSED);
        let a_v2 = question(a, &dir_a, "v2");
        for _ in 0..2 {
            start(b, &dir_b, &copy, &check_b)
                .exited(REFUSED)
                .err_has("the design document at v2 has no recorded approval");
        }
        assert_eq!(items(b, &dir_b).len(), 1, "host B asked twice");
        assert_eq!(raised_events(b), 1, "host B raised its question twice");
        let b_v2 = question(b, &dir_b, "v2");

        a.run_from(
            &dir_a,
            &["human-items", "answer", &a_v1, "--choice", "approve"],
        )
        .exited(REFUSED)
        .err_has(onepipeline::human_items::REREAD);
        // The existing approval machinery's answer to a moved document: nothing approved, and
        // the stale question dismissed for the document it no longer reads.
        let stale = shown(a, &dir_a, &a_v1);
        assert_eq!(stale["state"], "dismissed", "{stale}");
        assert_eq!(
            stale["resolution"]["reason"],
            onepipeline::human_items::REREAD,
            "{stale}"
        );
        assert_eq!(
            approvals(a),
            Vec::<String>::new(),
            "a stale question approved"
        );

        b.run_from(
            &dir_b,
            &["human-items", "answer", &b_v2, "--choice", "approve"],
        )
        .exited(0);
        assert_eq!(approvals(b), vec![format!("{copy} v2")]);
        start(b, &dir_b, &copy, &check_b).exited(0);
        assert_eq!(runs(b).len(), 1, "host B's retry did not launch");
        // Host A's question for the version host B approved was never answered, and stays
        // open until somebody answers it.
        assert_eq!(shown(a, &dir_a, &a_v2)["state"], "open");

        a.run_from(
            &dir_a,
            &["human-items", "answer", &a_v2, "--choice", "approve"],
        )
        .exited(0);
        assert_eq!(
            approvals(a),
            vec![format!("{copy} v2")],
            "a second answer for the same version recorded another approval"
        );
        assert_ne!(shown(a, &dir_a, &a_v2)["state"], "open");
    }

    /// **One key is raised once per answer, from its first refusal, and an engine key is
    /// refused beside the defects.** A check refusing the plan three times — twice supplying
    /// items under one dedup key, worded differently, and once under the engine's own `host:`
    /// prefix — makes a refused `start` raise the first wording alone and say the engine key
    /// could not be raised, with no item under it and no run started.
    #[test]
    fn a_repeated_key_raises_its_first_item_and_an_engine_key_is_refused() {
        let hosts = hosts("portable-keys");
        let a = &hosts.a;
        let project = a.plan("keys", &plan_of("keys", vec![node("api", &[])]));
        let item = |key: &str, title: &str| {
            json!({
                "schema_version": 1, "dedup_key": key, "kind": "task", "title": title,
                "body": "Settle it before the plan launches.", "priority": "high",
                "owner": {"session": "s", "run": null, "plan": project}, "block": {"scope": "nothing"},
                "approval": null,
            })
        };
        let answer = json!({"refusals": [
            {"node": null, "field": null, "reason": "first", "human_item": item("budget:api", "the first wording")},
            {"node": null, "field": null, "reason": "second", "human_item": item("budget:api", "the second wording")},
            {"node": null, "field": null, "reason": "third", "human_item": item("host:disk", "the engine's wording")},
        ]});
        let written = a.root.join("keys-answer.json");
        std::fs::write(&written, answer.to_string()).expect("the check's answer");
        let check = posix_script(
            &a.root,
            "keys-check",
            &format!("cat > /dev/null\ncat '{}'", shell_path(&written)),
        );
        let dir = launch_dir(a, "launch-keys");
        start(a, &dir, &project, &check)
            .exited(REFUSED)
            .err_has("('budget:api'): the first wording")
            .err_lacks("the second wording")
            .err_has(
                "human item 'host:disk' could not be raised: dedup keys beginning \"host:\" are \
                 the engine's own; raise under another key",
            );
        let titles: Vec<Value> = items(a, &dir)
            .iter()
            .map(|item| item["item"]["title"].clone())
            .collect();
        assert_eq!(titles, vec![json!("the first wording")]);
        assert_eq!(runs(a), Vec::<String>::new(), "a refused plan launched");
    }

    /// **An item that could not be raised is said, and the launch stays refused.** Where the
    /// launch directory has no human items configured, the refusal names every defect and
    /// says the item could not be raised, and no run starts.
    #[test]
    fn an_item_that_cannot_be_raised_is_said_and_the_launch_stays_refused() {
        let hosts = hosts("portable-unraised");
        let a = &hosts.a;
        let project = a.plan("unraised", &plan_of("unraised", vec![agent("build", &[])]));
        review(a, &project, &passing_hook(a)).exited(0);
        design_at(a, "v1");
        let plain = a.root.join("unconfigured");
        std::fs::create_dir_all(&plain).expect("a launch directory");
        start(a, &plain, &project, &host_check(a))
            .exited(REFUSED)
            .err_has("the design document at v1 has no recorded approval")
            .err_has(&format!(
                "human item 'design-approval:{project}:v1' could not be raised: human-items \
                 unavailable against live state"
            ));
        assert_eq!(runs(a), Vec::<String>::new(), "a launch went ahead");
        assert_eq!(raised_events(a), 0);
    }
}

pub(crate) mod checkout_preflight {
    //! Portable checkout preflight journeys.
    use super::*;

    /// **An alias registered for the node's own repository is used as it is, and one this host
    /// does not have is named with the checkout it falls back to.** Host A, whose alias the
    /// plan prefers, checks and launches it saying nothing of a fallback; host B's check names
    /// the alias it lacks and the publication checkout its sessions clone from instead.
    #[test]
    fn a_matching_alias_is_used_and_a_missing_one_names_its_fallback() {
        let hosts = hosts("portable-alias");
        let (a, b) = (&hosts.a, &hosts.b);
        let project = a.plan("alias", &plan_of("alias", vec![node("api", &[])]));
        let fallback = format!(
            "onepipeline: node 'api': execution checkout '{ALIAS_A}' is not registered on this \
             host, so its sessions are cloned from the publication checkout '{ALIAS_B}' at {} \
             instead",
            hosts.b_checkout.display()
        );
        b.run(&["plan", "check", &project])
            .exited(0)
            .err_has(&fallback);
        a.run(&["plan", "check", &project])
            .exited(0)
            .err_lacks("is not registered on this host");
        a.script("api.work", "the export endpoint\n");
        a.run(&["start", &project, "--attach"])
            .exited(0)
            .err_lacks("is not registered on this host");
        let result = a.run_json(&only_run(a), "result.json");
        assert_eq!(result["nodes"][0]["status"], "done", "{result}");
    }

    /// **An alias of another repository refuses, and so does a repository this host never
    /// registered, each beside every other defect.** A node preferring a checkout this host
    /// registered for another identity, a node naming an unregistered repository, and a
    /// registered check answering as checks did before items existed are all reported in one
    /// answer and one refused launch; the check's refusal carries no `human_item`.
    #[test]
    fn a_wrong_identity_alias_and_an_unregistered_repository_are_refused_beside_each_other() {
        let hosts = hosts("portable-wrong-alias");
        let a = &hosts.a;
        a.extra_repository("other");
        let mut api = node("api", &[]);
        api["execution_checkout"] = json!("other");
        let mut absent = node("absent", &[]);
        absent["repo"] = json!("github.com/owner/absent");
        absent["execution_checkout"] = Value::Null;
        let project = a.plan("wrongalias", &plan_of("wrongalias", vec![api, absent]));
        let legacy = posix_script(
            &a.root,
            "legacy-check",
            "cat > /dev/null\nprintf '{\"refusals\":[{\"node\":null,\"field\":null,\"reason\":\"the plan names no owner\"}]}'",
        );
        let (run, answer) = checked(a, &a.project, &project, &legacy);
        run.exited(HAS_REFUSALS);
        assert_eq!(
            answer["refusals"],
            json!([
                {
                    "source": "engine", "node": null, "field": "repo",
                    "reason": format!(
                        "repository 'github.com/owner/absent' is not registered on this host, so \
                         no session can be cloned for it: register a local checkout of it with \
                         `onevcs register <PATH>` (invalid input: \"github.com/owner/absent\" is \
                         not a registered repository; register it with `onevcs register PATH`. \
                         Known checkouts: other, service)"
                    ),
                },
                {
                    "source": "engine", "node": "api", "field": "execution_checkout",
                    "reason": format!(
                        "node 'api': execution checkout 'other' is registered on this host for \
                         repository 'github.com/owner/other', not for '{IDENTITY}': name a \
                         checkout of '{IDENTITY}' or none"
                    ),
                },
                {
                    "source": legacy.to_string_lossy(), "node": null, "field": null,
                    "reason": "the plan names no owner",
                },
            ]),
            "{answer}"
        );
        start(a, &a.project, &project, &legacy)
            .exited(REFUSED)
            .err_has("repository 'github.com/owner/absent' is not registered on this host")
            .err_has("execution checkout 'other' is registered on this host for repository")
            .err_has("the plan names no owner");
        assert_eq!(runs(a), Vec::<String>::new(), "a refused plan launched");
    }

    /// **A registered repository `onevcs` cannot resolve is never called unregistered.** Nodes
    /// name a repository this host registered whose own declaration cannot be read — by its
    /// identity, its checkout's alias, its checkout's path and a path that only names the
    /// checkout once resolved — and another node one this host never registered: only the last
    /// is refused as unregistered with the registration step, and the others are left to
    /// `onevcs`'s own reason, which the run already refuses their nodes on before dispatch.
    #[test]
    fn a_registered_repository_that_cannot_be_resolved_is_not_refused_as_unregistered() {
        let hosts = hosts("portable-unresolvable");
        let a = &hosts.a;
        let broken = a.extra_repository("broken");
        std::fs::write(
            broken.checkout.join("onevcs.toml"),
            "schema_version = 2\n\n[policy]\npublication = \"sideways\"\n",
        )
        .expect("the declaration is written");
        let checkout = broken.checkout.to_string_lossy().into_owned();
        let unresolved = broken
            .checkout
            .join("..")
            .join("broken")
            .to_string_lossy()
            .into_owned();
        let spellings = [
            "github.com/owner/broken",
            "broken",
            checkout.as_str(),
            unresolved.as_str(),
            "github.com/owner/absent",
        ];
        let nodes = spellings
            .iter()
            .enumerate()
            .map(|(index, spelling)| {
                let mut spelled = node(&format!("spelled-{index}"), &[]);
                spelled["repo"] = json!(spelling);
                spelled["execution_checkout"] = Value::Null;
                spelled
            })
            .collect();
        let project = a.plan("unresolvable", &plan_of("unresolvable", nodes));
        let run = a.run(&["plan", "check", &project, "--json"]);
        run.exited(HAS_REFUSALS);
        let answer: Value = serde_json::from_str(run.stdout.trim()).expect("one object");
        let unregistered: Vec<&str> = answer["refusals"]
            .as_array()
            .expect("refusals")
            .iter()
            .filter(|refusal| refusal["field"] == "repo")
            .filter_map(|refusal| refusal["reason"].as_str())
            .collect();
        assert_eq!(unregistered.len(), 1, "{answer}");
        assert!(
            unregistered[0]
                .starts_with("repository 'github.com/owner/absent' is not registered on this host")
                && unregistered[0].contains("`onevcs register <PATH>`"),
            "{answer}"
        );
        a.run(&["start", &project, "--attach"])
            .exited(REFUSED)
            .err_has("repository 'github.com/owner/absent' is not registered on this host")
            .err_lacks("repository 'github.com/owner/broken' is not registered")
            .err_lacks("repository 'broken' is not registered")
            .err_lacks(&format!("repository '{checkout}' is not registered"))
            .err_lacks(&format!("repository '{unresolved}' is not registered"));
        assert_eq!(runs(a), Vec::<String>::new(), "a refused plan launched");
    }

    /// **An unregistered repository is named by the identity `onevcs` registers it under.**
    /// Each spelling of one hosted origin a plan may write is refused, while unregistered, by
    /// the identity this crate names it with; once a checkout of that origin is registered,
    /// the same nodes are resolved by `onevcs` itself, and the identity it answers for each —
    /// which their alias of another repository is refused against — is the one named before.
    /// So the name the refusal gives is the identity `onevcs register` keys, never one this
    /// crate's own reading of an origin has drifted to.
    #[test]
    fn an_unregistered_repository_is_named_by_the_identity_onevcs_registers_it_under() {
        const SPELLINGS: [&str; 4] = [
            "https://github.com/owner/later.git",
            "git@github.com:owner/later.git",
            "ssh://git@github.com/owner/later",
            "github.com/owner/later",
        ];
        let hosts = hosts("portable-identity");
        let a = &hosts.a;
        let nodes = SPELLINGS
            .iter()
            .enumerate()
            .map(|(index, spelling)| {
                let mut spelled = node(&format!("spelled-{index}"), &[]);
                spelled["repo"] = json!(spelling);
                spelled
            })
            .collect();
        let project = a.plan("identity", &plan_of("identity", nodes));
        let named = |field: &str, before: &str, after: &str| -> Vec<String> {
            let run = a.run(&["plan", "check", &project, "--json"]);
            run.exited(HAS_REFUSALS);
            let answer: Value = serde_json::from_str(run.stdout.trim()).expect("one object");
            answer["refusals"]
                .as_array()
                .expect("refusals")
                .iter()
                .filter(|refusal| refusal["field"] == field)
                .map(|refusal| {
                    let reason = refusal["reason"].as_str().expect("a reason");
                    let (_, rest) = reason.split_once(before).expect("the identity is named");
                    rest.split_once(after).expect("and closed").0.to_owned()
                })
                .collect()
        };

        let ours = named("repo", "repository '", "' is not registered on this host");
        a.extra_repository("later");
        let theirs = named("execution_checkout", ", not for '", "': name a checkout");
        assert_eq!(ours.len(), SPELLINGS.len(), "{ours:?}");
        assert_eq!(ours, theirs);
    }

    /// **A registry this host cannot read is a check that could not be run, never a missing
    /// repository.** With the host's `onevcs` registry unreadable, `plan check` of a node that
    /// prefers no execution checkout answers that
    /// the repositories could not be checked — naming the registry — rather than refusing
    /// them as unregistered, and `start` is refused with no run.
    #[test]
    fn an_unreadable_registry_leaves_the_repositories_unchecked() {
        let hosts = hosts("portable-registry");
        let a = &hosts.a;
        // No preferred checkout, so nothing but the repository itself asks the registry.
        let mut api = node("api", &[]);
        api["execution_checkout"] = Value::Null;
        let project = a.plan("registry", &plan_of("registry", vec![api]));
        std::fs::write(a.onevcs_home().join("registry.json"), "not a registry")
            .expect("the registry is overwritten");
        let run = a.run(&["plan", "check", &project, "--json"]);
        run.exited(NOT_ANSWERED)
            .err_lacks("is not registered on this host");
        let answer: Value = serde_json::from_str(run.stdout.trim()).expect("one object");
        let unrunnable = answer["unrunnable"].as_array().expect("unrunnable");
        assert!(
            unrunnable.iter().any(|check| check["check"] == "onevcs"
                && check["stderr"].as_str().is_some_and(|said| {
                    said.starts_with("this host's onevcs registry could not be listed: ")
                        && said.contains("registry.json")
                })),
            "{answer}"
        );
        assert!(
            answer["refusals"]
                .as_array()
                .expect("refusals")
                .iter()
                .all(|refusal| refusal["field"] != "repo"),
            "{answer}"
        );
        a.run(&["start", &project, "--attach"])
            .exited(REFUSED)
            .err_has("this host's onevcs registry could not be listed");
        assert_eq!(runs(a), Vec::<String>::new(), "a launch went ahead");
    }

    /// **An item no raise would take makes the check's answer unreadable.** A check
    /// supplying an item with a blank title, a blank dedup key, a blank owning session or a
    /// plan block naming no plan could not be raised, so each whole answer is one this build
    /// cannot read, and the check is reported as one that could not be run.
    #[test]
    fn a_check_supplying_an_item_no_raise_takes_could_not_be_read() {
        let hosts = hosts("portable-bad-item");
        let a = &hosts.a;
        let project = a.plan("baditem", &plan_of("baditem", vec![node("api", &[])]));
        let item = json!({
            "schema_version": 1, "dedup_key": "k", "kind": "task", "title": "t", "body": "b",
            "priority": "high", "owner": {"session": "s", "run": null, "plan": null},
            "block": {"scope": "nothing"}, "approval": null,
        });
        let unraisable: [(&str, Value); 4] = [
            ("/title", json!(" ")),
            ("/dedup_key", json!(" ")),
            ("/owner/session", json!(" ")),
            ("/block", json!({"scope": "plan", "plan": " "})),
        ];
        for (index, (pointer, blank)) in unraisable.into_iter().enumerate() {
            let mut supplied = item.clone();
            *supplied.pointer_mut(pointer).expect("a key of the item") = blank;
            let written = a.root.join(format!("bad-item-{index}.json"));
            let answer = json!({"refusals": [
                {"node": null, "field": null, "reason": "approve it", "human_item": supplied},
            ]});
            std::fs::write(&written, answer.to_string()).expect("the check's answer");
            let check = posix_script(
                &a.root,
                &format!("bad-item-check-{index}"),
                &format!("cat > /dev/null\ncat '{}'", shell_path(&written)),
            );
            let (run, answer) = checked(a, &a.project, &project, &check);
            run.exited(NOT_ANSWERED);
            assert_eq!(answer["refusals"], json!([]), "{pointer}: {answer}");
            let unrunnable = answer["unrunnable"].as_array().expect("unrunnable");
            assert_eq!(unrunnable.len(), 1, "{pointer}: {answer}");
            assert!(
                unrunnable[0]["stderr"].as_str().is_some_and(
                    |said| said.contains("answered with something this build cannot read")
                ),
                "{pointer}: {answer}"
            );
        }
    }
}
