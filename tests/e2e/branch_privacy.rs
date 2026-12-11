//! What a branch for a **public** repository may say about a task tracked in a source the
//! plan store declares `visibility: private`.
//!
//! A branch name is published with the change, before anybody reviews it, so on a repository
//! the linked boundary reads as public the branch template is rendered without the task's
//! key, id, title and delivered tasks where they are a private source's: the shipped default
//! falls back to the plan's public name and the node id, and a template that prints one of
//! them is refused at its node before a branch is cut, naming the variable and never its
//! value. A private repository's branch, and a public source's task, are named as they always
//! were.
//!
//! Every journey drives the real binary over the real `onevcs` against a real git origin,
//! the repository's visibility declared in that library's own rules file and the source's in
//! the store's own configuration, and reads the branch off the session the sibling opened.
//! Every key and title here is synthetic.

// llmlint: ignore-file[e2e_not_mocked] the crate under test is driven as a real compiled
// binary and `onevcs` — the sibling that reads the repository's visibility and cuts the
// branch — is the real library over real git. `oneagentgraph` is substituted at its
// subprocess boundary so a journey states a dispatch outcome rather than paying for a model
// turn, and a keyed task is served by the real `local-md` plugin through `scripted-source`,
// which adds the one field a local source cannot carry. `harness.rs` carries the same
// suppression and the full rationale.

// llmlint: ignore-file[expensive_tests_stay_behind_their_own_edge] eleven journeys, each
// cutting — or refusing to cut — a real branch through the linked `onevcs` over real git.
// What they exercise is `branchname`, the boundary's repository read, the store's source
// declaration in `taskgraph`, `vcs::opening_for` and the lifecycle's session open together,
// which any change under `src/` can move: the same ground `branch_template.rs` carries.

use serde_json::{json, Value};

use crate::harness::{git, lifecycle, plan_of, Repository, World, STORE_SOURCE};
use crate::multi_source::{a_routed_world, filed, on, HOME, MEMBERS, ROUTED};
use crate::publication_boundary::declare_visibility;
use onepipeline::branchname::FLAG;

/// A synthetic key the scripted source grows onto every task it answers with.
const TASK_KEY: &str = "SYN-4821";

/// The branch every session the sibling itself opened is on, in order.
fn opened_branches(world: &World, run: &str) -> Vec<String> {
    world
        .journal(run)
        .iter()
        .filter(|event| event["source"] == "vcs" && event["kind"] == "session-opened")
        .filter(|event| event["payload"]["clone"].is_string())
        .filter_map(|event| event["payload"]["branch"].as_str().map(str::to_string))
        .collect()
}

fn settlement(world: &World, run: &str, node: &str) -> Value {
    world
        .events_of(run, "node-settled")
        .into_iter()
        .find(|event| event["labels"]["node"] == node)
        .unwrap_or_else(|| panic!("{node} never settled\n{}", world.dump()))["payload"]
        .clone()
}

/// A world whose plan store is read through the scripted source with every task keyed `key`,
/// the plans source declared `visibility` in the store's configuration and the `service`
/// repository declared `repository` in `onevcs`'s rules — and that repository.
fn world_of(name: &str, key: &str, visibility: &str, repository: &str) -> (World, Repository) {
    let world = World::new(name)
        .with_env(
            &format!(
                "ONETASKGRAPH_SOURCES__{}__VISIBILITY",
                STORE_SOURCE.to_uppercase()
            ),
            visibility,
        )
        .through_scripted_source();
    let repo = world.repository("local-direct", &[]);
    declare_visibility(&world, &[("service", repository)]);
    world.script("service.work", "the worker wrote this\n");
    world.store_keys_tasks(key);
    (world, repo)
}

/// Launch `node` as the plan `name`, detached, and wait until its session has cut a branch.
///
/// Detached, because the scripted source that serves a keyed task answers its visibility the
/// way any `subprocess` source does — `unknown` — so the store refuses this run's write-back to
/// a source declared private and an attached run would wait on that finding. The branch is
/// named when the session opens, before any write-back, and that is all these journeys read.
fn launched(world: &World, name: &str, node: Value) {
    let path = world.plan(name, &plan_of(name, vec![node]));
    world.run(&["start", path.as_str(), "--detach"]).exited(0);
    world.until("the node's session to cut its branch", |world| {
        !opened_branches(world, name).is_empty()
    });
}

fn the_branch(world: &World, run: &str) -> String {
    let branches = opened_branches(world, run);
    assert_eq!(branches.len(), 1, "{branches:?}\n{}", world.dump());
    branches[0].clone()
}

/// The public plan identity a run's launch recorded: the public id where the plan's name was
/// withheld, and the plan's name otherwise.
fn public_plan_name(world: &World, run: &str) -> String {
    let launched = world.run_json(run, "launch.json");
    if launched["name_withheld"] == true {
        launched["public_id"]
            .as_str()
            .expect("a public id")
            .to_owned()
    } else {
        run.to_owned()
    }
}

fn no_branch_beyond_the_base(world: &World, repo: &Repository) {
    for dir in [&repo.origin, &repo.checkout] {
        let branches = git(world, dir, &["branch", "--list"]);
        assert_eq!(branches.lines().count(), 1, "{}: {branches}", dir.display());
    }
}

/// Hold `node` of `run` to a refusal naming `task.<variable>` and carrying none of `values`,
/// with no branch cut.
fn held_refused(
    world: &World,
    repo: &Repository,
    run: &str,
    node: &str,
    variable: &str,
    values: &[&str],
) {
    let cut = opened_branches(world, run);
    assert!(
        cut.is_empty(),
        "a template printing `task.{variable}` cut a public branch: {cut:?}"
    );
    let settled = settlement(world, run, node);
    assert_eq!(settled["status"], "failed", "{settled}");
    assert_eq!(settled["outcome"], "infrastructure-failure", "{settled}");
    let detail = settled["detail"].as_str().expect("a detail");
    assert!(
        detail.contains(&format!("`task.{variable}`")),
        "the refusal does not name the variable: {detail}"
    );
    for value in values {
        assert!(
            !detail.contains(value),
            "the refusal carries the withheld value {value:?}: {detail}"
        );
    }
    no_branch_beyond_the_base(world, repo);
}

fn printing(variable: &str) -> String {
    format!("{{{{ task.{variable} }}}}/{{{{ node.id }}}}")
}

#[test]
fn a_public_branch_of_a_private_sources_keyed_task_names_the_plan_and_node_and_not_the_task() {
    // The task record names no source of its own: the home project's is what is private.
    let (world, _repo) = world_of("branch-private-on-public", TASK_KEY, "private", "public");
    let mut node = lifecycle("service", &[]);
    node["title"] = json!("feat: synthetic title quokka");
    let run = "withheld";
    launched(&world, run, node);

    let branch = the_branch(&world, run);
    assert!(
        !branch.contains(TASK_KEY),
        "a public branch carries the private task's key: {branch}"
    );
    assert!(
        !branch.contains("quokka"),
        "a public branch carries the private task's title: {branch}"
    );
    assert_eq!(
        branch,
        format!("{}/service", public_plan_name(&world, run)),
        "{}",
        world.dump()
    );
}

#[test]
fn a_private_branch_of_a_private_sources_keyed_task_is_named_by_its_key_as_before() {
    let (world, _repo) = world_of("branch-private-on-private", TASK_KEY, "private", "private");
    let run = "kept";
    launched(&world, run, lifecycle("service", &[]));
    assert_eq!(the_branch(&world, run), format!("{TASK_KEY}/service"));
}

#[test]
fn a_public_branch_of_a_public_sources_keyed_task_is_named_by_its_key_as_before() {
    let (world, _repo) = world_of("branch-public-on-public", TASK_KEY, "public", "public");
    let run = "open";
    launched(&world, run, lifecycle("service", &[]));
    assert_eq!(the_branch(&world, run), format!("{TASK_KEY}/service"));
}

/// Launch [`printing`] `variable` for one task of a private source on a public repository,
/// the task keyed `key` and stated as `node`, and hold it refused without any of `values`.
fn refused(name: &str, key: &str, variable: &str, node: Value, values: &[&str]) {
    let (world, repo) = world_of(name, key, "private", "public");
    refused_in(&world, &repo, name, variable, node, values);
}

fn refused_in(
    world: &World,
    repo: &Repository,
    name: &str,
    variable: &str,
    node: Value,
    values: &[&str],
) {
    refused_under(
        world,
        repo,
        name,
        variable,
        &printing(variable),
        node,
        values,
    );
}

/// Launch `template` for `node` and hold it refused naming `task.<variable>` without `values`.
fn refused_under(
    world: &World,
    repo: &Repository,
    name: &str,
    variable: &str,
    template: &str,
    node: Value,
    values: &[&str],
) {
    let path = world.plan(name, &plan_of(name, vec![node]));
    world
        .run(&["start", path.as_str(), "--detach", FLAG, template])
        .exited(0);
    // Either the node settles or — where the identity was not withheld — its branch is cut,
    // which `held_refused` then refuses at once rather than waiting on a run that went on.
    world.until("the node to settle or cut a branch", |world| {
        !opened_branches(world, name).is_empty()
            || world
                .events_of(name, "node-settled")
                .iter()
                .any(|event| event["labels"]["node"] == "service")
    });
    held_refused(world, repo, name, "service", variable, values);
}

#[test]
fn a_template_printing_a_private_tasks_key_on_a_public_branch_is_refused_naming_only_the_variable()
{
    refused(
        "branch-refused-key",
        "SYN-KEY-7310",
        "key",
        lifecycle("service", &[]),
        &["SYN-KEY-7310"],
    );
}

#[test]
fn a_template_printing_a_private_tasks_title_on_a_public_branch_is_refused_naming_only_the_variable(
) {
    let mut node = lifecycle("service", &[]);
    node["title"] = json!("feat: synthetic title wombat");
    refused(
        "branch-refused-title",
        TASK_KEY,
        "title",
        node,
        &["synthetic title wombat"],
    );
}

/// A template reaching *into* a withheld variable — a method on the title — is refused naming
/// the variable it reaches into, not the renderer's own complaint about an undefined value.
#[test]
fn a_template_calling_a_method_on_a_private_tasks_title_is_refused_naming_the_title() {
    let name = "branch-refused-title-method";
    let (world, repo) = world_of(name, TASK_KEY, "private", "public");
    let mut node = lifecycle("service", &[]);
    node["title"] = json!("feat: synthetic title bilby");
    refused_under(
        &world,
        &repo,
        name,
        "title",
        "{{ task.title.upper() }}/{{ node.id }}",
        node,
        &["synthetic title bilby", "SYNTHETIC TITLE BILBY"],
    );
}

#[test]
fn a_template_printing_a_private_tasks_id_on_a_public_branch_is_refused_naming_only_the_variable() {
    let name = "branch-refused-id";
    let (world, repo) = world_of(name, TASK_KEY, "private", "public");
    // The store's native id for the node's task, read off the store before the launch: a
    // synthetic path under this journey's own project.
    let project = world.plan(name, &plan_of(name, vec![lifecycle("service", &[])]));
    let native = world
        .store_tasks(&project)
        .into_iter()
        .find(|task| task["item"]["metadata"]["onepipeline.id"] == "service")
        .and_then(|task| task["id"].as_str().map(str::to_owned))
        .expect("the store lists the node's task")
        .split_once(':')
        .expect("a qualified task id")
        .1
        .to_owned();
    refused_in(
        &world,
        &repo,
        name,
        "id",
        lifecycle("service", &[]),
        &[&native],
    );
}

#[test]
fn a_template_printing_a_private_tasks_delivered_ticket_on_a_public_branch_is_refused_naming_only_the_variable(
) {
    let name = "branch-refused-delivers";
    let (world, repo) = world_of(name, TASK_KEY, "private", "public");
    world.write_store_item(
        "projects/synthetic-tickets.md",
        "---\ntitle: \"Synthetic tickets\"\n---\n",
    );
    world.write_store_item(
        "tasks/synthetic-tickets/numbat.md",
        "---\ntitle: \"A synthetic ticket\"\nproject: synthetic-tickets\nstatus: todo\n---\n",
    );
    let ticket = format!("{STORE_SOURCE}:synthetic-tickets/numbat");
    let mut node = lifecycle("service", &[]);
    node["delivers"] = json!([ticket]);
    refused_in(&world, &repo, name, "delivers", node, &["numbat"]);
}

/// A plan of a home task `core` on [`HOME`] titled with "echidna" and a member task `adopt` on
/// [`ROUTED`] titled with "dugong", launched with a template printing `task.title` under the
/// plans source declared `plans` and the member source `members`, both repositories public:
/// the world, once each node has settled or cut its branch.
///
/// The plan is filed before either source declares a visibility — a store whose plan source is
/// public homes a plan holding a private source's task in that private source instead.
fn membered(name: &str, plans: &str, members: &str) -> (World, Repository) {
    let world = a_routed_world(name);
    world.repository("local-direct", &[]);
    let engine = world.extra_repository("engine");
    declare_visibility(&world, &[("service", "public"), ("engine", "public")]);
    for node in ["core", "adopt"] {
        world.script(&format!("{node}.work"), &format!("{node} wrote this\n"));
    }
    let mut core = on(HOME, "core", &[]);
    core["title"] = json!("feat: synthetic title echidna");
    let mut adopt = on(ROUTED, "adopt", &[]);
    adopt["title"] = json!("feat: synthetic title dugong");
    let home = filed(&world, name, &plan_of(name, vec![core, adopt]));
    let world = world
        .with_env(
            &format!(
                "ONETASKGRAPH_SOURCES__{}__VISIBILITY",
                STORE_SOURCE.to_uppercase()
            ),
            plans,
        )
        .with_env(
            &format!(
                "ONETASKGRAPH_SOURCES__{}__VISIBILITY",
                MEMBERS.to_uppercase()
            ),
            members,
        );
    world
        .run(&["start", &home, "--detach", FLAG, &printing("title")])
        .exited(0);
    // Each node either settles or cuts its branch; a regression in either direction then
    // reaches the assertions at once.
    world.until("each node to settle or cut its branch", |world| {
        world.events_of(name, "node-settled").len() + opened_branches(world, name).len() >= 2
    });
    (world, engine)
}

/// Hold `refused` to a failure naming `task.title` without `title`, and the run's one branch
/// to carry `kept`.
fn held_one_kept(world: &World, run: &str, refused: &str, title: &str, kept: &str) {
    let settled = settlement(world, run, refused);
    assert_eq!(settled["status"], "failed", "{settled}");
    let detail = settled["detail"].as_str().expect("a detail");
    assert!(detail.contains("`task.title`"), "{detail}");
    assert!(!detail.contains(title), "{detail}");
    let branches = opened_branches(world, run);
    assert_eq!(branches.len(), 1, "{branches:?}\n{}", world.dump());
    assert!(
        branches[0].contains(kept),
        "a public source's task lost its title on its public branch: {}",
        branches[0]
    );
}

/// A task whose record names a source of its own is held to that source's declaration, not its
/// home's: with the plans source public and the member source declared private, the member
/// task printing its title onto a public branch is refused while the home task beside it is
/// named by its title as it always was.
#[test]
fn a_task_of_a_private_member_source_is_withheld_on_a_public_branch_though_its_home_is_public() {
    let name = "membered";
    let (world, engine) = membered(name, "public", "private");
    held_one_kept(&world, name, "adopt", "dugong", "echidna");
    no_branch_beyond_the_base(&world, &engine);
}

/// The other way round: with the home's source declared private and the member source public,
/// the home task is refused and the member task — whose record names its own, public, source —
/// keeps its title on its public branch.
#[test]
fn a_task_of_a_public_member_source_keeps_its_title_on_a_public_branch_though_its_home_is_private()
{
    let name = "homed";
    let (world, _engine) = membered(name, "private", "public");
    held_one_kept(&world, name, "core", "echidna", "dugong");
}

/// A task of a public source that delivers a ticket held in a source declared private: its own
/// key, id and title stay on a public branch as they always were, but the delivered ticket is
/// the private source's, so a template printing `task.delivers` is refused naming the variable
/// and never the ticket.
#[test]
fn a_public_tasks_delivered_ticket_of_a_private_source_is_refused_on_a_public_branch() {
    let name = "branch-public-delivers-private";
    let world = World::new(name);
    let secret = world.root.join("secret-store");
    let world = world
        .with_env(
            &format!(
                "ONETASKGRAPH_SOURCES__{}__VISIBILITY",
                STORE_SOURCE.to_uppercase()
            ),
            "public",
        )
        .with_env("ONETASKGRAPH_SOURCES__SECRET__PLUGIN", "local-md")
        .with_env(
            "ONETASKGRAPH_SOURCES__SECRET__CONFIG__ROOT",
            &secret.to_string_lossy(),
        )
        .with_env("ONETASKGRAPH_SOURCES__SECRET__VISIBILITY", "private")
        .through_scripted_source();
    let repo = world.repository("local-direct", &[]);
    declare_visibility(&world, &[("service", "public")]);
    world.script("service.work", "the worker wrote this\n");
    world.store_keys_tasks(TASK_KEY);
    for (relative, document) in [
        (
            "projects/synthetic-tickets.md",
            "---\ntitle: \"Synthetic tickets\"\n---\n",
        ),
        (
            "tasks/synthetic-tickets/platypus.md",
            "---\ntitle: \"A synthetic ticket\"\nproject: synthetic-tickets\nstatus: todo\n---\n",
        ),
    ] {
        let path = secret.join(relative);
        std::fs::create_dir_all(path.parent().expect("a directory")).expect("a source folder");
        std::fs::write(path, document).expect("the ticket is written");
    }
    let mut node = lifecycle("service", &[]);
    node["delivers"] = json!(["secret:synthetic-tickets/platypus"]);
    refused_in(&world, &repo, name, "delivers", node, &["platypus"]);
}
