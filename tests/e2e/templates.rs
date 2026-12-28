//! Task templates, registered and layered here and rendered by `onetaskgraph` (contract C4,
//! C6a, C7 and C8).
//!
//! Every journey drives the compiled binary. The seam journeys pipe this build's
//! `template resolve --json` into the **released** `onetaskgraph` — the one `just bootstrap`
//! installs at the release the engine links — which renders into a real `local-md` store,
//! and then hold what it wrote to `plan check`, `start` and `template check`. Every template
//! name a journey uses beside `plan-task` is registered by that journey's own host root.

// llmlint: ignore-file[e2e_not_mocked] nothing here is substituted: the store is the real
// `local-md` plugin, the renderer is the released `onetaskgraph` binary, and the one board a
// node is placed on is `scripted-source`, the real `local-md` plugin served over the
// store's own subprocess plugin protocol — standing in for a hosted board that keeps no
// answers, which the manager ruled in place of a GitHub Projects loopback this repository
// does not have (`docs/contract-divergences.md` entry 94).

// llmlint: ignore-file[expensive_tests_stay_behind_their_own_edge] measured rather than
// assumed: these journeys take about a minute on the wall under the suite's parallelism,
// most of it the released `onetaskgraph` and a few attached launches. What they exercise is
// `templates`, `taskgraph`, `plancheck`, `driver`, `filter` and `verbs` together, and the
// seam to the store the engine links, which any change under `src/` can move; a project
// edged narrower than the crate would drop them out of `nx affected` for the very changes
// they exist to catch — the ground `branch_template.rs` and `criteria_rule.rs` carry.

use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use crate::harness::{double, human, onetaskgraph_binary, plan_of, Run, World, REFUSED};
use onepipeline::templates::{
    BASE, BUILT_IN, REQUIRE_RENDERED_ENVIRONMENT, ROOT_ENVIRONMENT, ROOT_KEY, RULE_BODY_CHANGED,
    RULE_CRITERIA_TYPE, RULE_FOREIGN, RULE_NOT_EXTENDED, RULE_NO_PROVENANCE, RULE_TEMPLATE_CHANGED,
};

/// `plan check`'s exit when the loader refused the plan.
const HAS_REFUSALS: i32 = 1;

/// What every C7 refusal names as its remedy, in part.
const REMEDY: &str = "--json | onetaskgraph task render";

/// The two names every host root here registers beside `plan-task`: one of each role.
const REGISTRATION: &str = "onepipeline_templates: 1\n\
templates:\n  \
follow-up:\n    \
role: task\n    \
description: Work a finished node leaves for later.\n  \
design-doc:\n    \
role: document\n    \
description: A design document a run writes before it builds.\n";

/// What a verb printed, read as the one JSON document it is: the `template` verbs and
/// `onetaskgraph` both print theirs pretty, across many lines.
trait Whole {
    fn whole(&self) -> Value;
}

impl Whole for Run {
    fn whole(&self) -> Value {
        serde_json::from_str(&self.stdout).unwrap_or_else(|error| {
            panic!(
                "`{}` printed no JSON document ({error}):\n{}\nstderr:\n{}",
                self.args, self.stdout, self.stderr
            )
        })
    }
}

pub(crate) fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().expect("a directory")).expect("a directory");
    std::fs::write(path, text).expect("the file is written");
}

pub(crate) fn text(path: &Path) -> String {
    path.to_str().expect("a path as text").to_owned()
}

/// A host root registering [`REGISTRATION`]'s names, holding no template file yet.
pub(crate) fn host(world: &World) -> PathBuf {
    let root = world.root.join("host");
    write(&root.join("templates.yaml"), REGISTRATION);
    root
}

/// A role-`task` template: it extends the base, states `what` before the criteria, and
/// carries `marker` so a journey can tell which file rendered.
pub(crate) fn task_template(marker: &str) -> String {
    format!(
        "---\nonetaskgraph_template: 1\nvariables:\n  what:\n    description: What the task \
         builds.\n    type: text\n---\n{{% extends \"{BASE}\" %}}\n{{% block before_criteria \
         %}}\n## What\n\n{{{{ what }}}}\n\n<!-- {marker} -->\n\n{{% endblock %}}\n"
    )
}

fn document_template(marker: &str) -> String {
    format!("# Design\n\n{marker}\n")
}

fn template_for(name: &str, marker: &str) -> String {
    if name == "design-doc" {
        document_template(marker)
    } else {
        task_template(marker)
    }
}

pub(crate) fn verb(world: &World, dir: &Path, root: &Path, args: &[&str]) -> Run {
    let mut all = vec!["template"];
    all.extend_from_slice(args);
    all.extend(["--template-root", root.to_str().expect("a path")]);
    world.run_from(dir, &all)
}

/// The released `onetaskgraph`, wired to this world's store — and `stdin`, where given.
pub(crate) fn otg(world: &World, args: &[&str], stdin: Option<&str>) -> Run {
    otg_with(world, args, stdin, &[])
}

fn otg_with(world: &World, args: &[&str], stdin: Option<&str>, env: &[(String, String)]) -> Run {
    let mut command = world.cmd_on(&onetaskgraph_binary(), args);
    command.envs(env.iter().map(|(key, value)| (key, value)));
    let run = match stdin {
        Some(stdin) => world.run_with_stdin_on(command, stdin),
        None => world.run_on(command, &args.join(" ")),
    };
    assert_eq!(
        run.code,
        0,
        "`onetaskgraph {}` failed\nstdout: {}\nstderr: {}",
        args.join(" "),
        run.stdout,
        run.stderr
    );
    run
}

/// A project of this world's store with no tasks yet: the id `start` takes, and its native
/// half, which `onetaskgraph task create --project` takes.
pub(crate) fn project(world: &World, name: &str) -> (String, String) {
    let id = world.plan(name, &plan_of(name, vec![]));
    let native = id.split_once(':').expect("a qualified id").1.to_owned();
    (id, native)
}

pub(crate) fn answers(what: &str, criteria: &[&str]) -> String {
    onepipeline_testfakes::yaml::to_string(&json!({"what": what, "acceptance_criteria": criteria}))
        .expect("answers serialise")
}

/// A node `node` of `native`, created by the released `onetaskgraph` from `loader` — this
/// build's `template resolve --json` — with `answers`: its qualified id and its file.
pub(crate) fn created(
    world: &World,
    native: &str,
    node: &str,
    loader: &str,
    answers: &str,
    extra: &[&str],
) -> (String, PathBuf) {
    let file = world.root.join(format!("{native}-{node}.answers.yaml"));
    write(&file, answers);
    let title = format!("feat: {node} of {native}");
    let id_metadata = format!("onepipeline.id=\"{node}\"");
    let mut args = vec![
        "task",
        "create",
        crate::harness::STORE_SOURCE,
        "--project",
        native,
        "--title",
        &title,
        "--template-loader",
        "-",
        "--answers",
        file.to_str().expect("a path"),
        "--metadata",
        &id_metadata,
        "--metadata",
        "onepipeline.persona=\"engineer\"",
        "--no-interactive",
        "--json",
    ];
    args.extend_from_slice(extra);
    let made = otg(world, &args, Some(loader)).whole();
    let item = &made["items"][0];
    (
        item["id"].as_str().expect("an id").to_owned(),
        PathBuf::from(
            item["item"]["location"]["path"]
                .as_str()
                .expect("a local-md item has a path"),
        ),
    )
}

/// Every file of this world's store and what it holds, to hold a verb to having written
/// nothing.
fn store_snapshot(world: &World) -> Vec<(PathBuf, String)> {
    let mut files = Vec::new();
    let mut pending = vec![world.store()];
    while let Some(dir) = pending.pop() {
        for entry in std::fs::read_dir(&dir).expect("a store directory") {
            let path = entry.expect("an entry").path();
            if path.is_dir() {
                pending.push(path);
            } else {
                let held = std::fs::read_to_string(&path).expect("a store file");
                files.push((path, held));
            }
        }
    }
    files.sort();
    files
}

#[test]
fn a_host_registers_names_beside_plan_task_and_each_bad_declaration_is_refused_by_name() {
    let world = World::new("templates-registration");
    let dir = &world.project;

    // No root at all, and a root holding no registration file: `plan-task` alone.
    let listed = world.run_from(dir, &["template", "list", "--json"]);
    listed.exited(0);
    let listed = listed.whole();
    assert_eq!(listed["registration"], Value::Null);
    assert_eq!(
        listed["templates"],
        json!([{
            "name": BUILT_IN, "role": "task",
            "description": "The task onepipeline dispatches, ending in its acceptance criteria.",
            "layer": "built-in", "path": null, "plan_output": false
        }])
    );
    let empty = world.root.join("empty-root");
    std::fs::create_dir_all(&empty).expect("a root");
    let listed = verb(&world, dir, &empty, &["list", "--json"]).whole();
    assert_eq!(listed["templates"].as_array().map(Vec::len), Some(1));

    // A registration: both of its names beside `plan-task`, with their roles and
    // descriptions, and no layer supplying either yet.
    let root = host(&world);
    let listed = verb(&world, dir, &root, &["list", "--json"]);
    listed.exited(0);
    let listed = listed.whole();
    assert_eq!(
        listed["registration"],
        json!(text(&root.join("templates.yaml")))
    );
    let names: Vec<(&str, &str, &str)> = listed["templates"]
        .as_array()
        .expect("a list")
        .iter()
        .map(|entry| {
            (
                entry["name"].as_str().unwrap(),
                entry["role"].as_str().unwrap(),
                entry["description"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        names,
        [
            (
                BUILT_IN,
                "task",
                "The task onepipeline dispatches, ending in its acceptance criteria."
            ),
            (
                "design-doc",
                "document",
                "A design document a run writes before it builds."
            ),
            (
                "follow-up",
                "task",
                "Work a finished node leaves for later."
            ),
        ]
    );
    assert_eq!(listed["templates"][1]["layer"], Value::Null);
    // `plan_output` is reported for every name, `false` where the registration leaves it out.
    for entry in listed["templates"].as_array().expect("a list") {
        assert_eq!(entry["plan_output"], json!(false), "{entry}");
    }
    verb(&world, dir, &root, &["list"])
        .exited(0)
        .out_has("follow-up [task] no layer supplies it: Work a finished node leaves for later.")
        .out_has("plan-task [task] built-in:");
    // The variable names the root where no flag does, and the flag beats it.
    let mut command = world.cmd(&["template", "list", "--json"]);
    command.current_dir(dir).env(ROOT_ENVIRONMENT, text(&root));
    let listed = world.run_on(command, "template list").whole();
    assert_eq!(
        listed["registration"],
        json!(text(&root.join("templates.yaml")))
    );
    let mut command = world.cmd(&[
        "template",
        "list",
        "--json",
        "--template-root",
        &text(&empty),
    ]);
    command.current_dir(dir).env(ROOT_ENVIRONMENT, text(&root));
    let listed = world.run_on(command, "template list").whole();
    assert_eq!(listed["registration"], Value::Null);
    assert_eq!(listed["templates"].as_array().map(Vec::len), Some(1));

    // A role-`document` name marked a plan output is listed as one, in both forms.
    let outputs = crate::plan_outputs::outputs_root(&world);
    let listed = verb(&world, dir, &outputs, &["list", "--json"]).whole();
    let marked: Vec<(&str, &Value)> = listed["templates"]
        .as_array()
        .expect("a list")
        .iter()
        .map(|entry| (entry["name"].as_str().unwrap(), &entry["plan_output"]))
        .collect();
    assert_eq!(
        marked,
        [
            (BUILT_IN, &json!(false)),
            ("design-doc", &json!(true)),
            ("notes", &json!(false)),
            ("spike-report", &json!(true)),
        ]
    );
    verb(&world, dir, &outputs, &["list"])
        .exited(0)
        .out_has("design-doc [document] (plan output) host ")
        .out_has("notes [document] host ");

    // Each bad declaration, refused naming the file and what is wrong with it — by the
    // verbs, by `plan check` and by `start` alike.
    let plan = world.plan(
        "registered",
        &plan_of("registered", vec![human("approve", &[])]),
    );
    for (registration, named) in [
        (
            "onepipeline_templates: 1\ntemplates:\n  x:\n    role: task\n    description: d\n    \
             colour: red\n",
            "unknown field `colour`",
        ),
        (
            "onepipeline_templates: 1\nextra: 1\ntemplates: {}\n",
            "unknown field `extra`",
        ),
        (
            "onepipeline_templates: 1\ntemplates:\n  x:\n    role: task\n",
            "missing field `description`",
        ),
        (
            "onepipeline_templates: 1\ntemplates:\n  x:\n    role: task\n    description: \"  \"\n",
            "template `x` has a blank `description`",
        ),
        (
            "onepipeline_templates: 1\ntemplates:\n  Bad_Name:\n    role: task\n    description: \
             d\n",
            "`Bad_Name` is not a template name",
        ),
        (
            "onepipeline_templates: 1\ntemplates:\n  plan-task:\n    role: task\n    \
             description: d\n",
            "`plan-task` is pre-registered",
        ),
        (
            "onepipeline_templates: 2\ntemplates: {}\n",
            "`onepipeline_templates: 2` is not a registration version",
        ),
        (
            "onepipeline_templates: 1\ntemplates:\n  ship:\n    role: task\n    description: d\n    \
             plan_output: true\n",
            "template `ship` (role task): plan_output is only for role document",
        ),
        (
            "onepipeline_templates: 1\ntemplates:\n  brief:\n    role: project\n    description: \
             d\n    plan_output: true\n",
            "template `brief` (role project): plan_output is only for role document",
        ),
        (
            "onepipeline_templates: 1\ntemplates:\n  doc:\n    role: document\n    description: \
             d\n    plan_output: yes please\n",
            "invalid boolean",
        ),
    ] {
        let bad = world.root.join("bad-root");
        write(&bad.join("templates.yaml"), registration);
        let file = text(&bad.join("templates.yaml"));
        verb(&world, dir, &bad, &["list"])
            .exited(REFUSED)
            .err_has(&file)
            .err_has(named);
        world
            .run_from(
                dir,
                &["plan", "check", &plan, "--template-root", &text(&bad)],
            )
            .exited(HAS_REFUSALS)
            .out_has(named);
        world
            .run_from(
                dir,
                &["start", &plan, "--detach", "--template-root", &text(&bad)],
            )
            .exited(REFUSED)
            .err_has(&file)
            .err_has(named);
    }
    assert!(!world.runs.join("registered").exists());
}

#[test]
fn the_host_root_is_the_flag_then_the_variable_then_the_schema_12_key_and_adopt_keeps_it() {
    let world = World::new("templates-root");
    let dir = world.project.clone();
    let [flag, variable, keyed] = ["flag-root", "variable-root", "config-root"].map(|name| {
        let root = dir.join(name);
        std::fs::create_dir_all(&root).expect("a root");
        root
    });
    // Outside the launch directory, deliberately: the key's relative root resolves against
    // the launch directory, so `config-root` beside the file would not exist.
    let config = world.root.join("launch.yaml");
    write(
        &config,
        "schema_version: 12\ntemplate_root: ./config-root\nrequire_rendered: true\n",
    );
    let config = text(&config);
    let plan_named = |name: &str| world.plan(name, &plan_of(name, vec![human("approve", &[])]));

    let launched = |run: &str, extra: &[&str], env: Option<&str>| {
        let plan = plan_named(run);
        let mut args = vec![
            "start",
            plan.as_str(),
            "--attach",
            "--launch-config",
            &config,
        ];
        args.extend_from_slice(extra);
        let mut command = world.cmd(&args);
        command.current_dir(&dir);
        if let Some(env) = env {
            command.env(ROOT_ENVIRONMENT, env);
        }
        world.run_on(command, run).settled();
        world.run_json(run, "launch.json")
    };
    let record = launched(
        "flagged",
        &["--template-root", "flag-root"],
        Some("variable-root"),
    );
    assert_eq!(record[ROOT_KEY], json!(text(&flag)));
    let record = launched("varied", &[], Some("variable-root"));
    assert_eq!(record[ROOT_KEY], json!(text(&variable)));
    let record = launched("configured", &[], None);
    assert_eq!(record[ROOT_KEY], json!(text(&keyed)));
    assert_eq!(record["require_rendered"], json!(true));
    // Named nowhere: the record says nothing about either.
    let plan = plan_named("unnamed");
    world
        .run_from(&dir, &["start", &plan, "--attach"])
        .settled();
    let record = world.run_json("unnamed", "launch.json");
    assert!(record.get(ROOT_KEY).is_none() && record.get("require_rendered").is_none());

    // An adopting process's own environment names another root and turns the check off,
    // and the run keeps what it was launched with. The driver its paused launch handed it to
    // is ended first, as a host going down would end it, so there is a run to adopt.
    world.paused_and_ended("configured");
    world.run(&["attest", "configured", "approve"]).exited(0);
    let mut command = world.cmd(&["adopt", "configured"]);
    command
        .env(ROOT_ENVIRONMENT, text(&variable))
        .env(REQUIRE_RENDERED_ENVIRONMENT, "false");
    world.run_on(command, "adopt configured").exited(0);
    let record = world.run_json("configured", "launch.json");
    assert_eq!(record[ROOT_KEY], json!(text(&keyed)));
    assert_eq!(record["require_rendered"], json!(true));
    assert!(
        world
            .run(&["adopt", "configured", "--template-root", "x"])
            .code
            != 0
    );

    // A root that cannot be read is refused by the rung that named it, before any run.
    let plan = plan_named("unreadable");
    let missing = dir.join("no-such-root");
    world
        .run_from(
            &dir,
            &[
                "start",
                &plan,
                "--detach",
                "--template-root",
                "no-such-root",
            ],
        )
        .exited(REFUSED)
        .err_has(&format!(
            "template root {} (from --template-root) cannot be read",
            missing.display()
        ));
    let mut command = world.cmd(&["plan", "check", &plan]);
    command
        .current_dir(&dir)
        .env(ROOT_ENVIRONMENT, "no-such-root");
    world
        .run_on(command, "plan check")
        .exited(REFUSED)
        .err_has(&format!("(from {ROOT_ENVIRONMENT}) cannot be read"));
    let broken = world.root.join("broken.yaml");
    write(
        &broken,
        "schema_version: 12\ntemplate_root: ./no-such-root\n",
    );
    world
        .run_from(
            &dir,
            &[
                "start",
                &plan,
                "--detach",
                "--launch-config",
                &text(&broken),
            ],
        )
        .exited(REFUSED)
        .err_has(&format!(
            "(from the launch config's `{ROOT_KEY}`) cannot be read"
        ));
    assert!(!world.runs.join("unreadable").exists());

    // Schema 12's keys, refused by name below it and refused blank at it; and every
    // earlier schema still loads — schema 11's key among them.
    for (document, named) in [
        (
            "schema_version: 11\ntemplate_root: ./config-root\n",
            "`template_root` is a schema 12 key",
        ),
        (
            "schema_version: 11\nrequire_rendered: true\n",
            "`require_rendered` is a schema 12 key",
        ),
        (
            "schema_version: 12\ntemplate_root: \"\"\n",
            "`template_root` is present and names nothing",
        ),
        (
            "schema_version: 12\ntemplate_root:\n",
            "`template_root` is present and names nothing",
        ),
        (
            "schema_version: 12\nrequire_rendered:\n",
            "`require_rendered` is present and names nothing",
        ),
        // Only `true` and `false` are booleans: a YAML 1.1 `yes` is a string, refused where it
        // stands rather than read as true.
        (
            "schema_version: 12\nrequire_rendered: yes\n",
            "invalid type: string \"yes\", expected true or false at line 2, column 1",
        ),
    ] {
        write(&world.root.join("refused.yaml"), document);
        world
            .run_from(
                &dir,
                &[
                    "start",
                    &plan,
                    "--detach",
                    "--launch-config",
                    &text(&world.root.join("refused.yaml")),
                ],
            )
            .exited(REFUSED)
            .err_has(named);
    }
    for version in 1..=11 {
        let name = format!("schema{version}");
        let plan = plan_named(&name);
        let document = world.root.join(format!("{name}.yaml"));
        let branch = if version == 11 {
            "branch_template: \"{{ node.id }}\"\n"
        } else {
            ""
        };
        write(&document, &format!("schema_version: {version}\n{branch}"));
        world
            .run_from(
                &dir,
                &[
                    "start",
                    &plan,
                    "--attach",
                    "--launch-config",
                    &text(&document),
                ],
            )
            .settled();
    }
}

#[test]
fn every_name_resolves_at_the_first_layer_that_supplies_it_and_says_which() {
    let world = World::new("templates-layers");
    let root = host(&world);
    let repo = world.root.join("repo");
    std::fs::create_dir_all(&repo).expect("a checkout overriding nothing yet");
    let dir = world.project.clone();

    // `plan-task` with nothing over it is the built-in.
    let resolved = verb(&world, &dir, &root, &["resolve", BUILT_IN, "--json"]).whole();
    assert_eq!(resolved["layer"], "built-in");
    assert_eq!(resolved["path"], Value::Null);
    assert_eq!(resolved["reference"], "onepipeline:plan-task");
    assert_eq!(resolved["entry"], BASE);
    // Its chain is the base alone, from no file.
    assert_eq!(
        resolved["chain"],
        json!([{"name": BASE, "layer": "built-in", "path": null}])
    );

    for name in [BUILT_IN, "follow-up", "design-doc"] {
        let file = format!("{name}.md.j2");
        let hosted = root.join(&file);
        let overridden = repo.join(".onepipeline").join("templates").join(&file);
        let explicit = world.root.join(format!("explicit-{file}"));

        // Registered and supplied by no layer: refused naming every path searched.
        if name != BUILT_IN {
            verb(
                &world,
                &dir,
                &root,
                &["resolve", name, "--repo", &text(&repo)],
            )
            .exited(REFUSED)
            .err_has(&format!("no template for {name}"))
            .err_has(&text(&overridden))
            .err_has(&text(&hosted));
        }

        write(&hosted, &template_for(name, "host"));
        let resolved = verb(
            &world,
            &dir,
            &root,
            &["resolve", name, "--repo", &text(&repo), "--json"],
        )
        .whole();
        assert_eq!(resolved["layer"], "host", "{name}");
        assert_eq!(resolved["path"], json!(text(&hosted)), "{name}");

        write(&overridden, &template_for(name, "repository"));
        let resolved = verb(
            &world,
            &dir,
            &root,
            &["resolve", name, "--repo", &text(&repo), "--json"],
        )
        .whole();
        assert_eq!(resolved["layer"], "repository", "{name}");
        assert_eq!(resolved["path"], json!(text(&overridden)), "{name}");
        // The host's file for the name is reachable beneath it, so its directory follows.
        assert_eq!(
            resolved["search_path"],
            json!([text(overridden.parent().unwrap()), text(&root)])
        );
        // With no `--repo`, the working directory is the checkout.
        let resolved = verb(&world, &repo, &root, &["resolve", name, "--json"]).whole();
        assert_eq!(resolved["layer"], "repository", "{name}");

        write(&explicit, &template_for(name, "explicit"));
        verb(
            &world,
            &dir,
            &root,
            &[
                "resolve",
                name,
                "--repo",
                &text(&repo),
                "--template",
                &text(&explicit),
            ],
        )
        .exited(0)
        .out_has(&format!("explicit layer, {}", explicit.display()));

        // What each layer resolves to is what the released renderer renders.
        for (extra, marker) in [
            (vec!["--repo".to_owned(), text(&repo)], "repository"),
            (vec!["--template".to_owned(), text(&explicit)], "explicit"),
            (vec![], "host"),
        ] {
            let mut args = vec!["resolve", name, "--json"];
            args.extend(extra.iter().map(String::as_str));
            let loader = verb(&world, &dir, &root, &args).stdout;
            let rendered = otg(
                &world,
                &[
                    "template",
                    "render",
                    "--template-loader",
                    "-",
                    "--var",
                    "what=layers",
                    "--var",
                    "acceptance_criteria=[\"it resolves\"]",
                    "--no-interactive",
                    "--json",
                ]
                .into_iter()
                .filter(|arg| name != "design-doc" || !arg.contains('=') && *arg != "--var")
                .collect::<Vec<_>>(),
                Some(&loader),
            )
            .whole();
            assert!(
                rendered["body"]
                    .as_str()
                    .unwrap_or_default()
                    .contains(marker),
                "{name} at the {marker} layer rendered {rendered}"
            );
        }
    }

    // A parent a chain names in a subdirectory resolves over the same search path — the
    // resolved file's own directory — as every other name, and a template reaching the base
    // through it passes C6a and renders through the released renderer.
    let templates = repo.join(".onepipeline").join("templates");
    write(
        &templates.join("parts/parent.md.j2"),
        &format!(
            "{{% extends \"{BASE}\" %}}\n{{% block before_criteria %}}From the parent.\n\n\
             {{% endblock %}}\n"
        ),
    );
    write(
        &templates.join("follow-up.md.j2"),
        "{% extends \"parts/parent.md.j2\" %}\n",
    );
    verb(
        &world,
        &dir,
        &root,
        &["check", "follow-up", "--repo", &text(&repo)],
    )
    .exited(0)
    .out_has("ok (repository layer,");
    let loader = verb(
        &world,
        &dir,
        &root,
        &["resolve", "follow-up", "--repo", &text(&repo), "--json"],
    )
    .stdout;
    let rendered = otg(
        &world,
        &[
            "template",
            "render",
            "--template-loader",
            "-",
            "--var",
            "acceptance_criteria=[\"the parent is there\"]",
            "--no-interactive",
            "--json",
        ],
        Some(&loader),
    )
    .whole();
    assert_eq!(
        rendered["body"],
        "From the parent.\n\n## Acceptance criteria\n\n- the parent is there\n"
    );

    // A repository template extending the base and including a sibling in its own
    // directory: it passes C6a, and renders with the sibling in it.
    write(
        &templates.join("sibling.md.j2"),
        "The sibling says hello.\n",
    );
    write(
        &templates.join("follow-up.md.j2"),
        &format!(
            "{{% extends \"{BASE}\" %}}\n{{% block before_criteria %}}\n{{% include \
             \"sibling.md.j2\" %}}\n\n{{% endblock %}}\n"
        ),
    );
    verb(
        &world,
        &dir,
        &root,
        &["check", "follow-up", "--repo", &text(&repo)],
    )
    .exited(0)
    .out_has("template follow-up [task]: ok (repository layer,");
    let loader = verb(
        &world,
        &dir,
        &root,
        &["resolve", "follow-up", "--repo", &text(&repo), "--json"],
    )
    .stdout;
    let rendered = otg(
        &world,
        &[
            "template",
            "render",
            "--template-loader",
            "-",
            "--var",
            "acceptance_criteria=[\"the sibling is there\"]",
            "--no-interactive",
            "--json",
        ],
        Some(&loader),
    )
    .whole();
    assert_eq!(
        rendered["body"],
        "The sibling says hello.\n\n## Acceptance criteria\n\n- the sibling is there\n"
    );

    // The single `--repository` origin names the checkout `onevcs` resolves it to, and a
    // `--repo` that is not there is refused rather than searched as empty.
    let repository = world.repository("local-direct", &[]);
    let registered = repository
        .checkout
        .join(".onepipeline")
        .join("templates")
        .join("plan-task.md.j2");
    write(&registered, &task_template("the registered checkout's"));
    let resolved = verb(
        &world,
        &dir,
        &root,
        &[
            "resolve",
            BUILT_IN,
            "--repository",
            "github.com/owner/service",
            "--json",
        ],
    )
    .whole();
    assert_eq!(resolved["layer"], "repository");
    assert_eq!(resolved["path"], json!(text(&registered)));
    verb(
        &world,
        &dir,
        &root,
        &["resolve", BUILT_IN, "--repo", "no-such-checkout"],
    )
    .exited(REFUSED)
    .err_has("--repo")
    .err_has("no-such-checkout")
    .err_has("cannot be read as a checkout");
    // Several origins name no single checkout, so the working directory is the one.
    let resolved = verb(
        &world,
        &repo,
        &root,
        &[
            "resolve",
            BUILT_IN,
            "--repository",
            "github.com/owner/service",
            "--repository",
            "github.com/owner/other",
            "--json",
        ],
    )
    .whole();
    assert_eq!(resolved["layer"], "repository");
    assert_eq!(
        resolved["path"],
        json!(text(
            &repo
                .join(".onepipeline")
                .join("templates")
                .join("plan-task.md.j2")
        ))
    );
    // A single origin `onevcs` cannot resolve is refused, never read as the working
    // directory.
    verb(
        &world,
        &repo,
        &root,
        &[
            "resolve",
            BUILT_IN,
            "--repository",
            "github.com/owner/unregistered",
        ],
    )
    .exited(REFUSED)
    .err_has("--repository github.com/owner/unregistered: its checkout could not be resolved");
    // A layer's file that is there and is not a template file is refused where it is,
    // never passed over for the layer under it.
    let odd_root = world.root.join("odd-root");
    std::fs::create_dir_all(odd_root.join("plan-task.md.j2")).expect("a directory by that name");
    verb(&world, &dir, &odd_root, &["resolve", BUILT_IN])
        .exited(REFUSED)
        .err_has(&format!(
            "{} (host layer) is not a template file",
            odd_root.join("plan-task.md.j2").display()
        ));
    verb(&world, &dir, &odd_root, &["list"])
        .exited(REFUSED)
        .err_has("(host layer) is not a template file");
    // An explicit file that is not there is refused, never passed over for the next layer.
    let absent = world.root.join("absent.md.j2");
    verb(
        &world,
        &dir,
        &root,
        &["resolve", BUILT_IN, "--template", &text(&absent)],
    )
    .exited(REFUSED)
    .err_has(&format!(
        "--template {} is not a readable template file",
        absent.display()
    ));

    // An unregistered name, refused naming the registration read.
    verb(&world, &dir, &root, &["resolve", "nope"])
        .exited(REFUSED)
        .err_has("template nope is not registered")
        .err_has(&text(&root.join("templates.yaml")));
    world
        .run_from(&dir, &["template", "resolve", "follow-up"])
        .exited(REFUSED)
        .err_has("template follow-up is not registered (no template root was named");
}

/// A layer holding a link whose target is gone is refused where it is, not read as absent:
/// the host layer under it never wins by an error nobody saw. Only Unix lets a test make a
/// link without a privilege.
#[cfg(unix)]
#[test]
fn a_dangling_link_at_a_layer_is_refused_rather_than_passed_to_the_layer_under_it() {
    let world = World::new("templates-dangling");
    let root = host(&world);
    let repo = world.root.join("repo");
    let dir = world.project.clone();
    for name in [BUILT_IN, "follow-up", "design-doc"] {
        let file = format!("{name}.md.j2");
        write(&root.join(&file), &template_for(name, "host"));
        let overridden = repo.join(".onepipeline").join("templates").join(&file);
        std::fs::create_dir_all(overridden.parent().unwrap()).expect("a templates directory");
        std::os::unix::fs::symlink(world.root.join(format!("gone-{file}")), &overridden)
            .expect("a link to nothing");
        verb(
            &world,
            &dir,
            &root,
            &["resolve", name, "--repo", &text(&repo)],
        )
        .exited(REFUSED)
        .err_has(&format!(
            "{} (repository layer) cannot be read: it links to a file that does not exist",
            overridden.display()
        ));
        // With the link gone the host layer is what answers, as it always was.
        std::fs::remove_file(&overridden).expect("the link is removed");
        verb(
            &world,
            &dir,
            &root,
            &["resolve", name, "--repo", &text(&repo)],
        )
        .exited(0)
        .out_has("host layer");
    }
}

#[test]
fn c6a_holds_a_task_template_to_the_base_and_its_criteria_and_a_rendering_to_listing_one() {
    let world = World::new("templates-c6a");
    let root = host(&world);
    let repo = world.root.join("repo");
    let dir = world.project.clone();

    // Not extending the base, at the host layer and as a repository override of
    // `plan-task`: refused naming the rule and the layer.
    let hosted = root.join("follow-up.md.j2");
    write(
        &hosted,
        "---\nonetaskgraph_template: 1\nvariables:\n  what:\n    description: What.\n    type: \
         text\n---\n## What\n\n{{ what }}\n",
    );
    verb(&world, &dir, &root, &["check", "follow-up"])
        .exited(REFUSED)
        .err_has(&format!(
            "template follow-up (host layer, {}): {RULE_NOT_EXTENDED}",
            hosted.display()
        ));
    let overridden = repo
        .join(".onepipeline")
        .join("templates")
        .join("plan-task.md.j2");
    write(&overridden, "## Acceptance criteria\n\n- fixed\n");
    verb(
        &world,
        &dir,
        &root,
        &["check", BUILT_IN, "--repo", &text(&repo)],
    )
    .exited(REFUSED)
    .err_has(&format!(
        "(repository layer, {}): {RULE_NOT_EXTENDED}",
        overridden.display()
    ));
    // `--template FILE` is checked in place of that override, and refused naming it.
    let explicit = world.root.join("explicit.md.j2");
    write(&explicit, "## Acceptance criteria\n\n- fixed\n");
    let with_explicit = [
        "check",
        BUILT_IN,
        "--repo",
        &text(&repo),
        "--template",
        &text(&explicit),
    ];
    verb(&world, &dir, &root, &with_explicit)
        .exited(REFUSED)
        .err_has(&format!(
            "(explicit layer, {}): {RULE_NOT_EXTENDED}",
            explicit.display()
        ));
    write(&explicit, &task_template("explicit"));
    verb(&world, &dir, &root, &with_explicit).exited(0);

    // Extending the base and redeclaring its criteria as one string, as a list of strings or
    // of objects, or as a list of any entry under a schema other than the base's: each is not
    // a list of criteria.
    for declared in [
        "type: string",
        "type: list",
        "type: list\n    items: object",
        "type: list\n    items: any\n    schema: {type: array, items: {type: string}}",
        // onetaskgraph takes a redeclaration's schema from the nearer file, so one restating
        // `items: any` and no schema holds its answers to no entry schema at all.
        "type: list\n    items: any\n    default: []",
    ] {
        write(
            &hosted,
            &format!(
                "---\nonetaskgraph_template: 1\nvariables:\n  acceptance_criteria:\n    \
                 description: Criteria.\n    {declared}\n---\n{{% extends \"{BASE}\" %}}\n"
            ),
        );
        verb(&world, &dir, &root, &["check", "follow-up"])
            .exited(REFUSED)
            .err_has(&format!(
                "(host layer, {}): {RULE_CRITERIA_TYPE}",
                hosted.display()
            ))
            .err_has("or drop the redeclaration to inherit it");
    }
    // Redeclaring the criteria by restating the base's declaration verbatim — `items: any` and
    // its entry schema — passes.
    let base_front = onepipeline::templates::BASE_SOURCE
        .split("---\n")
        .nth(1)
        .expect("the base's front matter");
    let declaration = &base_front[base_front
        .find("  acceptance_criteria:\n")
        .expect("the base declares its criteria")..];
    write(
        &hosted,
        &format!(
            "---\nonetaskgraph_template: 1\nvariables:\n{declaration}---\n{{% extends \"{BASE}\" %}}\n"
        ),
    );
    verb(&world, &dir, &root, &["check", "follow-up"])
        .exited(0)
        .out_has("ok (host layer,");
    // An `extends` spelled in the front matter is a YAML value: the template extends nothing.
    write(
        &hosted,
        &format!(
            "---\nonetaskgraph_template: 1\ndescription: \"Written as {{% extends '{BASE}' %}}\"\n\
             ---\n## Acceptance criteria\n\n- fixed\n"
        ),
    );
    verb(&world, &dir, &root, &["check", "follow-up"])
        .exited(REFUSED)
        .err_has(RULE_NOT_EXTENDED);
    // An `extends` inside a comment is text: the template extends nothing.
    write(
        &hosted,
        &format!("{{# {{% extends \"{BASE}\" %}} #}}\n## Acceptance criteria\n\n- fixed\n"),
    );
    verb(&world, &dir, &root, &["check", "follow-up"])
        .exited(REFUSED)
        .err_has(RULE_NOT_EXTENDED);

    // A chain that does not load is refused naming the layer and the file, and a stored
    // item named by anything but a qualified id is refused before any store is asked.
    write(
        &hosted,
        "{% extends \"onepipeline/plan-task.md.j2\" %}{% block unclosed %}",
    );
    verb(&world, &dir, &root, &["check", "follow-up"])
        .exited(REFUSED)
        .err_has(&format!(
            "template follow-up (host layer, {}) does not load",
            hosted.display()
        ));
    verb(
        &world,
        &dir,
        &root,
        &["check", BUILT_IN, "--item", "not-qualified"],
    )
    .exited(REFUSED)
    .err_has("'not-qualified' is not a qualified onetaskgraph id");

    // A document extending nothing passes; so do task templates using their variables any
    // way minijinja allows — nothing is rendered to check them. Neither below redeclares the
    // criteria, so both inherit the base's declaration whole.
    write(
        &root.join("design-doc.md.j2"),
        &document_template("{{ anything }}"),
    );
    verb(&world, &dir, &root, &["check", "design-doc"]).exited(0);
    for body in [
        "{% block before_criteria %}The third: {{ items[2] }}\n\n{% endblock %}",
        "{% block before_criteria %}{% for item in items | sort %}{% if item | length > 3 \
         %}- {{ item | upper }}\n{% endif %}{% endfor %}{{ items | join(', ') | default('none') \
         }}\n\n{% endblock %}{% block more_criteria %}{% if items %}- {{ items | first }} is \
         done.\n{% endif %}{% endblock %}",
    ] {
        write(
            &hosted,
            &format!(
                "---\nonetaskgraph_template: 1\nvariables:\n  items:\n    description: Things.\n    \
                 type: list\n---\n{{% extends \"{BASE}\" %}}\n{body}\n"
            ),
        );
        verb(&world, &dir, &root, &["check", "follow-up"])
            .exited(0)
            .out_has("ok (host layer,");
    }

    // A rendering: refused with C6b's rule when it lists no criterion, for role `task`;
    // any text at all for role `document`.
    let mut command = world.cmd(&[
        "template",
        "check",
        BUILT_IN,
        "--rendering",
        "-",
        "--template-root",
        &text(&root),
    ]);
    command.current_dir(&dir);
    let refused = world.run_with_stdin_on(command, "## What\n\nIt.\n\n## Acceptance criteria\n\n");
    refused
        .exited(REFUSED)
        .err_has("the rendering: no criteria listed");
    let mut command = world.cmd(&[
        "template",
        "check",
        BUILT_IN,
        "--rendering",
        "-",
        "--template-root",
        &text(&root),
    ]);
    command.current_dir(&dir);
    world
        .run_with_stdin_on(command, "## Acceptance criteria\n\n- it is listed\n")
        .exited(0)
        .out_has("rendering: ok");
    let mut command = world.cmd(&[
        "template",
        "check",
        "design-doc",
        "--rendering",
        "-",
        "--template-root",
        &text(&root),
    ]);
    command.current_dir(&dir);
    world
        .run_with_stdin_on(command, "no criteria at all, and that is fine")
        .exited(0);
    let rendering = world.root.join("rendering.md");
    write(
        &rendering,
        "## Acceptance criteria\n\n- it is listed in a file\n",
    );
    verb(
        &world,
        &dir,
        &root,
        &["check", BUILT_IN, "--rendering", &text(&rendering)],
    )
    .exited(0)
    .out_has("rendering: ok");
    let missing = world.root.join("no-such-rendering.md");
    verb(
        &world,
        &dir,
        &root,
        &["check", BUILT_IN, "--rendering", &text(&missing)],
    )
    .exited(REFUSED)
    .err_has(&format!("--rendering {} cannot be read", missing.display()));
}

/// The seam, end to end, for one role-`task` name: rendered by the released `onetaskgraph`
/// from this build's resolved template, accepted, refused once its host template changes,
/// cleared by a re-render, and refused again once an answer renders no criterion.
fn a_rendered_task_holds_until_its_template_changes(world: &World, name: &str) {
    let root = world.root.join("host");
    let dir = world.project.clone();
    let hosted = root.join(format!("{name}.md.j2"));
    write(&hosted, &task_template("first"));
    let (plan, native) = project(world, &format!("seam-{name}"));
    let loader = verb(world, &dir, &root, &["resolve", name, "--json"]).stdout;
    let (id, _) = created(
        world,
        &native,
        "build",
        &loader,
        &answers("Build it.", &["It builds.", "It ships."]),
        &[],
    );
    let before = store_snapshot(world);

    let check = |expect: i32| {
        world
            .run_from(
                &dir,
                &[
                    "plan",
                    "check",
                    &plan,
                    "--require-rendered",
                    "true",
                    "--template-root",
                    &text(&root),
                ],
            )
            .exited(expect)
            .stdout
            .clone()
    };
    check(0);
    verb(world, &dir, &root, &["check", name, "--item", &id])
        .exited(0)
        .out_has(&format!("item {id}: ok"));
    // A well-formed id naming no item is refused naming it, rather than read as empty.
    let missing = format!("{id}-missing");
    let refused = verb(world, &dir, &root, &["check", name, "--item", &missing]);
    assert_ne!(refused.code, 0, "an absent item passed");
    refused.err_has(&missing);
    // No `template` verb wrote anything.
    verb(world, &dir, &root, &["list"]).exited(0);
    verb(world, &dir, &root, &["resolve", name, "--json"]).exited(0);
    assert_eq!(
        store_snapshot(world),
        before,
        "a template verb wrote to the store"
    );

    // The host template is edited: both refuse, naming both digests and where.
    write(&hosted, &task_template("second"));
    let refused = check(HAS_REFUSALS);
    assert!(
        refused.contains(RULE_TEMPLATE_CHANGED) && refused.contains(&text(&hosted)),
        "{refused}"
    );
    assert!(
        refused.contains(REMEDY) && refused.contains("--template-loader -"),
        "{refused}"
    );
    verb(world, &dir, &root, &["check", name, "--item", &id])
        .exited(REFUSED)
        .err_has(RULE_TEMPLATE_CHANGED)
        .err_has("host layer");

    // Re-rendered from what resolves now: accepted again, and the new template rendered.
    let loader = verb(world, &dir, &root, &["resolve", name, "--json"]).stdout;
    otg(
        world,
        &[
            "task",
            "render",
            &id,
            "--template-loader",
            "-",
            "--no-interactive",
        ],
        Some(&loader),
    );
    check(0);
    verb(world, &dir, &root, &["check", name, "--item", &id]).exited(0);
    assert!(world
        .store_tasks(&plan)
        .iter()
        .any(|task| task["item"]["content"]
            .as_str()
            .unwrap_or_default()
            .contains("second")));

    // The layer it was rendered from is gone. `plan-task` falls through to the built-in,
    // whose digest is not the recorded one; a host-registered name has nothing under it, and
    // is refused naming every path searched rather than with a re-render that cannot run.
    std::fs::remove_file(&hosted).expect("the host template is removed");
    let refused = check(HAS_REFUSALS);
    if name == BUILT_IN {
        assert!(
            refused.contains(RULE_TEMPLATE_CHANGED) && refused.contains("built-in"),
            "{refused}"
        );
    } else {
        assert!(
            refused.contains(&format!("no template for {name}"))
                && refused.contains(&text(&hosted))
                && !refused.contains(REMEDY),
            "{refused}"
        );
    }
    write(&hosted, &task_template("second"));
    check(0);

    // An answer rendering no criterion: refused on the dry run's own output, and — once
    // written — by the plan's own criteria rule, which holds whether or not C7 is on.
    let empty = world.root.join(format!("{name}-empty.yaml"));
    write(&empty, "acceptance_criteria: []\n");
    let dry = otg(
        world,
        &[
            "task",
            "render",
            &id,
            "--template-loader",
            "-",
            "--answers",
            &text(&empty),
            "--dry-run",
            "--no-interactive",
            "--json",
        ],
        Some(&loader),
    )
    .whole();
    let body = dry["body"].as_str().expect("a dry run shows its body");
    let mut command = world.cmd(&[
        "template",
        "check",
        name,
        "--rendering",
        "-",
        "--template-root",
        &text(&root),
    ]);
    command.current_dir(&dir);
    world
        .run_with_stdin_on(command, body)
        .exited(REFUSED)
        .err_has("no criteria listed");
    otg(
        world,
        &[
            "task",
            "render",
            &id,
            "--template-loader",
            "-",
            "--answers",
            &text(&empty),
            "--no-interactive",
        ],
        Some(&loader),
    );
    let refused = check(HAS_REFUSALS);
    assert!(refused.contains("no criteria listed"), "{refused}");
    verb(world, &dir, &root, &["check", name, "--item", &id])
        .exited(REFUSED)
        .err_has(&format!("item {id}: no criteria listed"));
    world
        .run_from(&dir, &["plan", "check", &plan])
        .exited(HAS_REFUSALS)
        .out_has("no criteria listed");
}

#[test]
fn the_seam_holds_for_plan_task_rendered_by_the_released_onetaskgraph() {
    let world = World::new("templates-seam");
    host(&world);
    a_rendered_task_holds_until_its_template_changes(&world, BUILT_IN);
}

#[test]
fn a_rendered_task_with_an_image_asset_loads_and_dispatches() {
    let world = World::new("templates-assets");
    let root = host(&world);
    write(&root.join("plan-task.md.j2"), &task_template("assets"));
    let (plan, native) = project(&world, "asset-plan");
    let loader = verb(
        &world,
        &world.project,
        &root,
        &["resolve", BUILT_IN, "--json"],
    )
    .stdout;
    let image = world.root.join("screen.png");
    let bytes = b"\x89\x50\x4e\x47\x0d\x0a\x1a\x0a\x00\x00\x00\x0d\x49\x48\x44\x52\x00\x00\x00\x01\x00\x00\x00\x01\x08\x06\x00\x00\x00\x1f\x15\xc4\x89\x00\x00\x00\x0d\x49\x44\x41\x54\x78\x9c\x63\x60\x60\x60\xf8\x0f\x00\x01\x04\x01\x00\x5f\xe5\xc3\x4b\x00\x00\x00\x00\x49\x45\x4e\x44\xae\x42\x60\x82";
    std::fs::write(&image, bytes).expect("the input image");
    let reference = "![the screen](./screen.png)";
    let (_, file) = created(
        &world,
        &native,
        "build",
        &loader,
        &answers(reference, &["The screen ships."]),
        &["--asset", &text(&image)],
    );
    let held = file.with_extension("assets").join("screen.png");
    assert_eq!(std::fs::read(&held).expect("the stored asset"), bytes);
    world
        .run(&[
            "plan",
            "check",
            &plan,
            "--require-rendered",
            "true",
            "--template-root",
            &text(&root),
        ])
        .exited(0);
    world
        .run(&[
            "start",
            &plan,
            "--attach",
            "--require-rendered",
            "true",
            "--template-root",
            &text(&root),
        ])
        .exited(0)
        .settled();
    assert_eq!(world.events_of("asset-plan", "node-dispatched").len(), 1);
    let tasks = world.store_tasks(&plan);
    assert!(tasks[0]["item"]["content"]
        .as_str()
        .expect("the task body")
        .contains(reference));
    assert!(tasks[0]["item"]["metadata"]["onetaskgraph.template"].is_object());
    assert_eq!(
        std::fs::read(&held).expect("the asset after settlement"),
        bytes
    );

    // A hand edit still invalidates provenance for a task that holds an image.
    let body = std::fs::read_to_string(&file).expect("the task file");
    write(
        &file,
        &body.replace(reference, "![an edited screen](./screen.png)"),
    );
    world
        .run(&[
            "plan",
            "check",
            &plan,
            "--require-rendered",
            "true",
            "--template-root",
            &text(&root),
        ])
        .exited(HAS_REFUSALS)
        .out_has(RULE_BODY_CHANGED);
}

#[test]
fn the_seam_holds_for_a_host_registered_task_name() {
    let world = World::new("templates-seam-host");
    host(&world);
    a_rendered_task_holds_until_its_template_changes(&world, "follow-up");
}

#[test]
fn require_rendered_refuses_each_node_that_is_not_its_rendering_and_off_refuses_none() {
    let world = World::new("templates-c7");
    let root = host(&world);
    let dir = world.project.clone();
    write(&root.join("plan-task.md.j2"), &task_template("host"));
    let loader = verb(&world, &dir, &root, &["resolve", BUILT_IN, "--json"]).stdout;
    let rendered = answers("Build it.", &["It builds."]);

    // One project per case, since the loader answers with its first refusal.
    let (unrendered, _) = {
        let id = world.plan(
            "unrendered",
            &plan_of(
                "unrendered",
                vec![json!({"id": "build", "persona": "engineer",
                    "task": "## What\nBuild it.\n\n## Acceptance criteria\n- It builds."})],
            ),
        );
        (id, ())
    };
    let (foreign, native) = project(&world, "foreign");
    let other = world.root.join("other.md.j2");
    write(
        &other,
        "## What\n\nOther.\n\n## Acceptance criteria\n\n- It builds.\n",
    );
    otg(
        &world,
        &[
            "task",
            "create",
            crate::harness::STORE_SOURCE,
            "--project",
            &native,
            "--title",
            "feat: foreign",
            "--template",
            &text(&other),
            "--metadata",
            "onepipeline.id=\"build\"",
            "--metadata",
            "onepipeline.persona=\"engineer\"",
            "--no-interactive",
        ],
        None,
    );
    let (changed, native) = project(&world, "changed");
    created(&world, &native, "build", &loader, &rendered, &[]);
    let (fine, native) = project(&world, "fine");
    let (fine_id, _) = created(&world, &native, "build", &loader, &rendered, &[]);
    // `changed` and `fine` were rendered before the host template changed; `fine` is
    // re-rendered after it, and `edited` is rendered after it and then edited by hand.
    write(
        &root.join("plan-task.md.j2"),
        &task_template("host, edited"),
    );
    let loader = verb(&world, &dir, &root, &["resolve", BUILT_IN, "--json"]).stdout;
    otg(
        &world,
        &[
            "task",
            "render",
            &fine_id,
            "--template-loader",
            "-",
            "--no-interactive",
        ],
        Some(&loader),
    );
    let (edited, native) = project(&world, "edited");
    let (edited_id, _) = created(&world, &native, "build", &loader, &rendered, &[]);
    let content = world.store_tasks(&edited)[0]["item"]["content"]
        .as_str()
        .expect("a rendered task has content")
        .replacen("- It builds.", "- It builds, edited by hand.", 1);
    let edited_file = world.root.join("edited.md");
    write(&edited_file, &content);
    otg(
        &world,
        &[
            "task",
            "content",
            "set",
            &edited_id,
            "--file",
            &text(&edited_file),
            "--no-interactive",
        ],
        None,
    );

    // A provenance entry a person broke by hand, in the store's own file: no provenance
    // this build can read.
    // llmlint: ignore-block[tests_mirror_real_usage] onetaskgraph refuses every write to its
    // reserved `onetaskgraph.` metadata namespace through each of its verbs, so a broken
    // provenance entry arises only from editing the item's own file — which is how a person
    // edits a `local-md` store, and is the case this refusal exists for.
    let (malformed, native) = project(&world, "malformed");
    world.write_store_item(
        &format!("tasks/{native}/000-build.md"),
        &format!(
            "---\ntitle: \"feat: malformed\"\nproject: \"{native}\"\nmetadata: {}\n---\n\n\
             ## What\n\nBuild it.\n\n## Acceptance criteria\n\n- It builds.\n",
            json!({
                "onepipeline.id": "build",
                "onepipeline.persona": "engineer",
                "onetaskgraph.template": "not a provenance entry",
            })
        ),
    );

    // llmlint: ignore-end[tests_mirror_real_usage]

    let cases = [
        (&unrendered, RULE_NO_PROVENANCE.to_owned(), true),
        (
            &malformed,
            format!("{RULE_NO_PROVENANCE} this build can read"),
            true,
        ),
        (
            &foreign,
            format!("{RULE_FOREIGN}: {}", other.display()),
            true,
        ),
        (&changed, RULE_TEMPLATE_CHANGED.to_owned(), false),
        (&edited, RULE_BODY_CHANGED.to_owned(), false),
    ];
    for (plan, rule, answers) in &cases {
        let refused = world
            .run_from(
                &dir,
                &[
                    "plan",
                    "check",
                    plan,
                    "--require-rendered",
                    "true",
                    "--template-root",
                    &text(&root),
                ],
            )
            .exited(HAS_REFUSALS)
            .stdout
            .clone();
        assert!(
            refused.contains(&format!("node 'build': {rule}")),
            "{plan}: {refused}"
        );
        assert!(
            refused.contains(&format!("onepipeline template resolve {BUILT_IN} {REMEDY}")),
            "{plan}: {refused}"
        );
        assert_eq!(
            refused.contains("--answers FILE"),
            *answers,
            "{plan}: {refused}"
        );
        // `template check --item` refuses the stored item on the same rule, and `--json`
        // carries the refusal as the engine's, about the node's task.
        let id = world.store_tasks(plan)[0]["id"]
            .as_str()
            .expect("an id")
            .to_owned();
        verb(&world, &dir, &root, &["check", BUILT_IN, "--item", &id])
            .exited(REFUSED)
            .err_has(&format!("item {id}: {rule}"))
            .err_has(REMEDY);
        let json = world.run_from(
            &dir,
            &[
                "plan",
                "check",
                plan,
                "--require-rendered",
                "true",
                "--template-root",
                &text(&root),
                "--json",
            ],
        );
        json.exited(HAS_REFUSALS);
        assert_eq!(json.stderr, "", "{plan}");
        let answered = json.whole();
        assert_eq!(answered["accepted"], json!(false), "{answered}");
        let refusal = &answered["refusals"][0];
        assert_eq!(refusal["source"], "engine", "{answered}");
        assert_eq!(refusal["node"], "build", "{answered}");
        assert_eq!(refusal["field"], "task", "{answered}");
        assert!(
            refusal["reason"]
                .as_str()
                .is_some_and(|reason| reason.contains(rule.as_str())),
            "{answered}"
        );
        // Off, the same plan is refused by nothing.
        world
            .run_from(
                &dir,
                &["plan", "check", plan, "--template-root", &text(&root)],
            )
            .exited(0);
    }
    world
        .run_from(
            &dir,
            &[
                "plan",
                "check",
                &fine,
                "--require-rendered",
                "true",
                "--template-root",
                &text(&root),
            ],
        )
        .exited(0);

    // A variable that is neither `true` nor `false` is refused by name, not read as off.
    let mut command = world.cmd(&[
        "plan",
        "check",
        &unrendered,
        "--template-root",
        &text(&root),
    ]);
    command
        .current_dir(&dir)
        .env(REQUIRE_RENDERED_ENVIRONMENT, "yes");
    world
        .run_on(command, "plan check yes")
        .exited(REFUSED)
        .err_has(&format!("{REQUIRE_RENDERED_ENVIRONMENT} is \"yes\""));
    // Either variable holding bytes that are not text is refused by its name, not read as
    // unset. Only Unix hands a process an environment value that is not UTF-8.
    #[cfg(unix)]
    for variable in [REQUIRE_RENDERED_ENVIRONMENT, ROOT_ENVIRONMENT] {
        use std::os::unix::ffi::OsStrExt;
        let mut command = world.cmd(&["plan", "check", &unrendered]);
        command
            .current_dir(&dir)
            .env(variable, std::ffi::OsStr::from_bytes(b"\xff\xfe"));
        world
            .run_on(command, variable)
            .exited(REFUSED)
            .err_has(&format!(
                "{variable} holds something this build cannot read as text"
            ));
    }

    // `start` refuses by each of its three rungs, and mints no run; `false` on a higher
    // rung turns a lower one off.
    let config = world.root.join("strict.yaml");
    write(
        &config,
        &format!(
            "schema_version: 12\nrequire_rendered: true\ntemplate_root: {}\n",
            text(&root)
        ),
    );
    world
        .run_from(
            &dir,
            &[
                "start",
                &unrendered,
                "--detach",
                "--launch-config",
                &text(&config),
            ],
        )
        .exited(REFUSED)
        .err_has(RULE_NO_PROVENANCE);
    let mut command = world.cmd(&[
        "start",
        &edited,
        "--detach",
        "--template-root",
        &text(&root),
    ]);
    command
        .current_dir(&dir)
        .env(REQUIRE_RENDERED_ENVIRONMENT, "true");
    world
        .run_on(command, "start edited")
        .exited(REFUSED)
        .err_has(RULE_BODY_CHANGED)
        .err_has("onetaskgraph task render");
    world
        .run_from(
            &dir,
            &[
                "start",
                &changed,
                "--detach",
                "--require-rendered",
                "true",
                "--template-root",
                &text(&root),
            ],
        )
        .exited(REFUSED)
        .err_has(RULE_TEMPLATE_CHANGED);
    for run in ["unrendered", "edited", "changed"] {
        assert!(
            !world.runs.join(run).exists(),
            "a refused launch minted {run}"
        );
    }
    world
        .run_from(
            &dir,
            &[
                "start",
                &unrendered,
                "--attach",
                "--launch-config",
                &text(&config),
                "--require-rendered",
                "false",
            ],
        )
        .settled();
    world
        .run_from(
            &dir,
            &[
                "start",
                &fine,
                "--attach",
                "--launch-config",
                &text(&config),
            ],
        )
        .settled();
}

/// The key the engine marks a body it wrote with.
const BODY_DIGEST_KEY: &str = "onepipeline.body_digest";

/// A run whose `build` a live retry rewrote, whose `amended` a requeue did and whose `extra` a
/// live add created, beside `authored`, which it only ran, and `restated`, retried with the
/// very text its author rendered. The rendered-only check accepts all five as the run left
/// them, only the first three marked, and refuses each of `build`, `authored` and `extra` once
/// its body is edited by hand, with the message it had before a run wrote any body. A changed template is refused over an engine-written body too, and re-rendering
/// that body makes it the author's again, unmarked by the next run.
#[test]
fn a_body_the_engine_wrote_is_accepted_and_a_hand_edit_of_any_body_is_refused() {
    let name = "engine-bodies";
    let world = World::new("templates-engine-bodies");
    let root = host(&world);
    let template = root.join("plan-task.md.j2");
    write(&template, &task_template("host"));
    let loader = verb(
        &world,
        &world.project,
        &root,
        &["resolve", BUILT_IN, "--json"],
    )
    .stdout;
    let (plan, native) = project(&world, name);
    for node in ["build", "authored", "restated", "amended"] {
        let answers = answers(&format!("Do {node}."), &["It is done."]);
        let parked: &[&str] = match node {
            "amended" => &["--metadata", "onepipeline.parked=true"],
            _ => &[],
        };
        created(&world, &native, node, &loader, &answers, parked);
    }
    let root_text = text(&root);
    let checked = |command: &[&str], extra: &[&str]| {
        let mut args = command.to_vec();
        args.extend([
            plan.as_str(),
            "--require-rendered",
            "true",
            "--template-root",
            root_text.as_str(),
        ]);
        args.extend_from_slice(extra);
        world.run_from(&world.project, &args)
    };
    let item = |node: &str| {
        world
            .store_tasks(&plan)
            .into_iter()
            .find(|task| task["item"]["metadata"]["onepipeline.id"] == node)
            .unwrap_or_else(|| panic!("the store holds no {node}"))
    };
    let marked = |node: &str| item(node)["item"]["metadata"].get(BODY_DIGEST_KEY).cloned();
    let body = |node: &str| {
        item(node)["item"]["content"]
            .as_str()
            .expect("a task has content")
            .to_owned()
    };

    world.script("build.fail", "1");
    world.script("restated.fail", "1");
    world.script("authored.wait", "hold");
    checked(&["start"], &["--detach"]).exited(0);
    let settled = |run: &str, node: &str| {
        world
            .events_of(run, "node-settled")
            .iter()
            .any(|event| event["labels"]["node"] == node)
    };
    world.until("build and restated to fail", |_| {
        settled(name, "build") && settled(name, "restated")
    });
    let task = "## What\n\nDo it again.\n\n## Acceptance criteria\n\n- It is corrected.";
    world
        .run_with_stdin(
            &["reply", name],
            &json!({"version": 2, "commands": [
                {"op": "retry", "id": "build",
                 "node": {"id": "build-2", "persona": "engineer", "task": task}},
                {"op": "retry", "id": "restated",
                 "node": {"id": "restated-2", "persona": "engineer",
                          "task": body("restated").trim()}},
                {"op": "requeue", "id": "amended", "amend": {"task": task}},
                {"op": "add", "node": {"id": "extra", "persona": "engineer", "task": task}},
            ]})
            .to_string(),
        )
        .exited(0);
    world.until("the edited nodes to settle", |_| {
        ["build-2", "restated-2", "amended", "extra"]
            .iter()
            .all(|node| settled(name, node))
    });
    world.release("authored.go");
    world.until("the run to settle", |world| {
        world.run_file(name, "result.json").is_file()
            && !world.events_of(name, "driver-exited").is_empty()
    });

    checked(&["plan", "check"], &[]).exited(0);
    for node in ["build", "amended", "extra"] {
        assert!(body(node).contains("- It is corrected."), "{node}");
        assert_eq!(
            marked(node),
            Some(json!(onetaskgraph_plugin_api::body_digest(&body(node)))),
            "{node}"
        );
        let id = item(node)["id"].as_str().expect("an id").to_owned();
        verb(
            &world,
            &world.project,
            &root,
            &["check", BUILT_IN, "--item", &id],
        )
        .exited(0);
    }
    for node in ["authored", "restated"] {
        assert_eq!(marked(node), None, "{node}'s body is its author's own");
    }

    let set_body = |node: &str, content: &str| {
        let file = world.root.join("body.md");
        write(&file, content);
        let id = item(node)["id"].as_str().expect("an id").to_owned();
        let file = text(&file);
        otg(
            &world,
            &[
                "task",
                "content",
                "set",
                &id,
                "--file",
                &file,
                "--no-interactive",
            ],
            None,
        );
    };
    for (node, rule) in [
        ("build", RULE_BODY_CHANGED),
        ("authored", RULE_BODY_CHANGED),
        ("extra", RULE_NO_PROVENANCE),
    ] {
        let before = body(node);
        set_body(node, &format!("{before}\n- Added by hand."));
        checked(&["plan", "check"], &[])
            .exited(HAS_REFUSALS)
            .out_has(&format!("node '{node}': {rule}; re-render it: "));
        set_body(node, &before);
        checked(&["plan", "check"], &[]).exited(0);
    }

    let build = item("build")["id"].as_str().expect("an id").to_owned();
    write(&template, &task_template("host, edited"));
    verb(
        &world,
        &world.project,
        &root,
        &["check", BUILT_IN, "--item", &build],
    )
    .exited(REFUSED)
    .err_has(RULE_TEMPLATE_CHANGED);
    write(&template, &task_template("host"));

    otg(
        &world,
        &[
            "task",
            "render",
            &build,
            "--template-loader",
            "-",
            "--no-interactive",
        ],
        Some(&loader),
    );
    assert!(body("build").contains("Do build."), "{}", body("build"));
    world.unscript("build.fail");
    world.unscript("restated.fail");
    checked(&["start"], &["--attach"]).settled();
    assert_eq!(
        marked("build"),
        None,
        "the re-rendered body kept the digest of the one the engine wrote"
    );
    checked(&["plan", "check"], &[]).exited(0);
}

/// `plan writeback-keys` names the key the engine marks its bodies with, in both forms.
#[test]
fn the_engine_written_body_key_is_one_plan_writeback_keys_prints() {
    let world = World::new("templates-body-key");
    let lines = world.run(&["plan", "writeback-keys"]);
    lines.exited(0);
    assert!(
        lines
            .stdout
            .lines()
            .any(|line| line == format!("task {BODY_DIGEST_KEY}")),
        "{}",
        lines.stdout
    );
    let listed = world.run(&["plan", "writeback-keys", "--json"]);
    listed.exited(0);
    assert!(
        listed.whole()["task"]
            .as_array()
            .is_some_and(|keys| keys.contains(&json!(BODY_DIGEST_KEY))),
        "{}",
        listed.stdout
    );
}

#[test]
fn a_direct_node_resolves_against_the_launch_directory() {
    let world = World::new("templates-direct");
    let root = host(&world);
    let launch = world.root.join("launch");
    let elsewhere = world.project.clone();
    write(
        &launch.join(".onepipeline/templates/plan-task.md.j2"),
        &task_template("the launch directory's own"),
    );
    let loader = verb(&world, &launch, &root, &["resolve", BUILT_IN, "--json"]);
    assert_eq!(loader.whole()["layer"], "repository");
    let (plan, native) = project(&world, "direct");
    created(
        &world,
        &native,
        "build",
        &loader.stdout,
        &answers("Build it.", &["It builds."]),
        &[],
    );
    let args = [
        "plan",
        "check",
        plan.as_str(),
        "--require-rendered",
        "true",
        "--template-root",
        root.to_str().expect("a path"),
    ];
    world.run_from(&launch, &args).exited(0);
    // From another directory the same node resolves to the built-in, whose digest is not
    // the one it was rendered with.
    world
        .run_from(&elsewhere, &args)
        .exited(HAS_REFUSALS)
        .out_has(RULE_TEMPLATE_CHANGED)
        .out_has("built-in layer");
    world
        .run_from(
            &launch,
            &[
                "start",
                &plan,
                "--attach",
                "--require-rendered",
                "true",
                "--template-root",
                &text(&root),
            ],
        )
        .settled();
}

#[test]
fn a_lifecycle_node_resolves_against_its_publication_checkout() {
    let world = World::new("templates-lifecycle");
    let root = host(&world);
    let dir = world.project.clone();
    let repository = world.repository("local-direct", &[]);
    // Joined a component at a time, so the path the refusal is held to below is spelled
    // with the platform's own separator, as the engine joins it.
    let overridden = repository
        .checkout
        .join(".onepipeline")
        .join("templates")
        .join("plan-task.md.j2");
    write(&overridden, &task_template("the service's own"));
    let loader = verb(
        &world,
        &dir,
        &root,
        &[
            "resolve",
            BUILT_IN,
            "--repo",
            &text(&repository.checkout),
            "--json",
        ],
    );
    assert_eq!(loader.whole()["layer"], "repository");
    let (plan, native) = project(&world, "lifecycle");
    created(
        &world,
        &native,
        "service",
        &loader.stdout,
        &answers("Ship it.", &["It ships."]),
        &["--metadata", "onepipeline.repo=\"service\""],
    );
    let args = [
        "plan",
        "check",
        plan.as_str(),
        "--require-rendered",
        "true",
        "--template-root",
        root.to_str().expect("a path"),
    ];
    // Checked from a launch directory holding no override: the node's own checkout is
    // where its repository layer is.
    world.run_from(&dir, &args).exited(0);
    // A changed override is named at the path the caller registered the checkout under —
    // on Windows too, where `onevcs` answers it in its extended-length spelling.
    write(&overridden, &task_template("the service's edited"));
    world
        .run_from(&dir, &args)
        .exited(HAS_REFUSALS)
        .out_has(RULE_TEMPLATE_CHANGED)
        .out_has(&format!("repository layer, {}", overridden.display()));
    std::fs::remove_file(&overridden).expect("the override is removed");
    world
        .run_from(&dir, &args)
        .exited(HAS_REFUSALS)
        .out_has(RULE_TEMPLATE_CHANGED)
        .out_has("built-in layer");

    // Provenance is checked first: a lifecycle node carrying none is refused for that,
    // before anything asks `onevcs` about a repository that does not resolve.
    let unresolved = world.plan(
        "unresolved",
        &plan_of(
            "unresolved",
            vec![json!({
                "id": "ship", "repo": "nowhere", "persona": "engineer", "title": "feat: ship it",
                "task": "## What\nShip it.\n\n## Acceptance criteria\n- It ships.",
            })],
        ),
    );
    world
        .run_from(
            &dir,
            &[
                "plan",
                "check",
                &unresolved,
                "--require-rendered",
                "true",
                "--template-root",
                &text(&root),
            ],
        )
        .exited(HAS_REFUSALS)
        .out_has(&format!("node 'ship': {RULE_NO_PROVENANCE}"))
        .out_lacks("could not be resolved");

    // Provenance that passes, on a node whose repository `onevcs` cannot resolve: refused
    // there, naming the repository, rather than searched as a checkout with no override.
    // The service's own override back as it rendered, so its node passes and this one is
    // the refusal.
    write(&overridden, &task_template("the service's own"));
    let built_in = verb(&world, &dir, &root, &["resolve", BUILT_IN, "--json"]).stdout;
    created(
        &world,
        &native,
        "stranded",
        &built_in,
        "acceptance_criteria: [It ships.]\n",
        &["--metadata", "onepipeline.repo=\"nowhere\""],
    );
    world
        .run_from(&dir, &args)
        .exited(HAS_REFUSALS)
        .out_has("node 'stranded'")
        .out_has("the checkout of nowhere could not be resolved");
}

#[test]
fn a_node_s_steps_are_held_to_their_criteria_and_never_to_a_rendering() {
    let world = World::new("templates-steps");
    let root = host(&world);
    let dir = world.project.clone();
    world.repository("local-direct", &[]);
    let stepped = |name: &str, task: &str| {
        world.plan(
            name,
            &plan_of(
                name,
                vec![json!({
                    "id": "ship", "repo": "service", "title": "feat: ship it",
                    "steps": [
                        {"id": "implement", "persona": "engineer", "task": task},
                        {"id": "approve", "kind": "human", "task": "Approve the branch.",
                         "deps": ["implement"]}
                    ]
                })],
            ),
        )
    };
    let check = |plan: &str| {
        world.run_from(
            &dir,
            &[
                "plan",
                "check",
                plan,
                "--require-rendered",
                "true",
                "--template-root",
                &text(&root),
            ],
        )
    };
    // Written by hand, never rendered: loads under the check because it states its bar.
    check(&stepped(
        "stated",
        "## What\nShip it.\n\n## Acceptance criteria\n- It ships.",
    ))
    .exited(0);
    check(&stepped(
        "unstated",
        "## What\nShip it.\n\n## Acceptance criteria\nIt ships, in prose.",
    ))
    .exited(HAS_REFUSALS)
    .out_has("node 'ship': step 'implement': no criteria listed")
    .out_lacks(RULE_NO_PROVENANCE);
}

/// The settings that declare a second source, `board`: `scripted-source`, the real
/// `local-md` plugin served over the store's subprocess plugin protocol, which keeps no
/// answers beside an item it is handed.
fn board(world: &World) -> Vec<(String, String)> {
    let prefix = "ONETASKGRAPH_SOURCES__BOARD";
    vec![
        (format!("{prefix}__PLUGIN"), "subprocess".to_owned()),
        (
            format!("{prefix}__CONFIG__COMMAND"),
            text(&double("scripted-source")),
        ),
        (
            format!("{prefix}__CONFIG__SETTINGS__ROOT"),
            text(&world.root.join("board")),
        ),
        (
            format!("{prefix}__CONFIG__SETTINGS__SCRIPT"),
            text(&world.fakes),
        ),
        (
            format!("{prefix}__CONFIG__SETTINGS__KEY"),
            "board".to_owned(),
        ),
    ]
}

/// One Markdown item of `local-md`'s own layout, holding `content` byte for byte: the
/// plugin reads one line break after the front matter and the one that ends the file as its
/// framing, so the content is written between them exactly as it is.
fn board_item(front: &Value, content: &str) -> String {
    let front = onepipeline_testfakes::yaml::to_string(front).expect("front matter serialises");
    format!("---\n{front}---\n{content}\n")
}

#[test]
fn a_rendered_node_on_a_board_that_keeps_no_answers_loads_under_the_check_until_it_is_edited() {
    let world = World::new("templates-board");
    let root = host(&world);
    let dir = world.project.clone();
    write(&root.join("plan-task.md.j2"), &task_template("host"));
    let loader = verb(&world, &dir, &root, &["resolve", BUILT_IN, "--json"]).stdout;
    let (plan, native) = project(&world, "boarded");
    created(
        &world,
        &native,
        "build",
        &loader,
        &answers("Build it.", &["It builds.", "It ships."]),
        &[],
    );
    let [task] = world
        .store_tasks(&plan)
        .try_into()
        .unwrap_or_else(|tasks: Vec<Value>| panic!("the project holds one task: {tasks:?}"));
    let content = task["item"]["content"]
        .as_str()
        .expect("a rendered task has content")
        .to_owned();
    let metadata = task["item"]["metadata"].clone();
    assert!(
        metadata.get("onetaskgraph.template").is_some(),
        "{metadata}"
    );

    // The board holds the item's content and its metadata — provenance included — and no
    // answers: `scripted-source` serves this folder through the store's own subprocess plugin
    // protocol, the way a hosted board that keeps no answers is reached.
    // llmlint: ignore-block[tests_mirror_real_usage] the board's file is written directly
    // because `onetaskgraph project copy` in 0.2.47 trims a copied item's content, and C7
    // needs the bytes exactly as rendered (entry 94 of `docs/contract-divergences.md`). Every
    // read and the edit below go through the store's own verbs.
    let board_root = world.root.join("board");
    write(
        &board_root.join("projects").join(format!("{native}.md")),
        &board_item(
            &json!({"title": "boarded", "metadata": {"onepipeline.schema_version": 3}}),
            "",
        ),
    );
    let item = board_root.join("tasks").join(format!("{native}-build.md"));
    let front = json!({
        "title": task["item"]["title"],
        "project": native,
        "metadata": metadata,
    });
    write(&item, &board_item(&front, &content));
    let held = std::fs::read_to_string(&item).expect("the board's item");
    assert!(
        !held.contains("template-answers"),
        "the board keeps answers:\n{held}"
    );
    // llmlint: ignore-end[tests_mirror_real_usage]

    let env = board(&world);
    let on_board = format!("board:{native}");
    let check = |expect: i32| {
        let mut command = world.cmd(&[
            "plan",
            "check",
            &on_board,
            "--require-rendered",
            "true",
            "--template-root",
            &text(&root),
        ]);
        command
            .current_dir(&dir)
            .envs(env.iter().map(|(key, value)| (key, value)));
        world
            .run_on(command, "plan check board")
            .exited(expect)
            .stdout
            .clone()
    };
    check(0);

    // One interior line changed on the board, through the store's own content verb: refused
    // as differing from its rendering.
    let edited = world.root.join("edited-on-board.md");
    write(
        &edited,
        &content.replacen("- It builds.", "- It builds, on the board.", 1),
    );
    otg_with(
        &world,
        &[
            "task",
            "content",
            "set",
            &format!("{on_board}-build"),
            "--file",
            &text(&edited),
            "--no-interactive",
        ],
        None,
        &env,
    );
    let refused = check(HAS_REFUSALS);
    assert!(refused.contains(RULE_BODY_CHANGED), "{refused}");
    assert!(
        refused.contains(&format!("{REMEDY} {on_board}-build --template-loader -")),
        "{refused}"
    );
}

#[test]
fn a_stored_document_is_checked_against_its_host_registered_document_template() {
    let world = World::new("templates-document");
    let root = host(&world);
    let dir = world.project.clone();
    let hosted = root.join("design-doc.md.j2");
    write(&hosted, &document_template("first draft"));
    let loader = verb(&world, &dir, &root, &["resolve", "design-doc", "--json"]).stdout;
    let (_, native) = project(&world, "documented");
    let made = otg(
        &world,
        &[
            "document",
            "create",
            crate::harness::STORE_SOURCE,
            "--project",
            &native,
            "--title",
            "The design",
            "--template-loader",
            "-",
            "--no-interactive",
            "--json",
        ],
        Some(&loader),
    )
    .whole();
    let id = made["items"][0]["id"]
        .as_str()
        .expect("a created document has an id")
        .to_owned();

    // No criteria are asked of a document: its own C7 checks are what it is held to.
    verb(&world, &dir, &root, &["check", "design-doc", "--item", &id])
        .exited(0)
        .out_has(&format!("item {id}: ok"));
    write(&hosted, &document_template("second draft"));
    verb(&world, &dir, &root, &["check", "design-doc", "--item", &id])
        .exited(REFUSED)
        .err_has(RULE_TEMPLATE_CHANGED)
        .err_has(&format!(
            "onepipeline template resolve design-doc --json | onetaskgraph document render {id} \
             --template-loader -"
        ));
}

/// [`REGISTRATION`], and a role-`project` name beside its two.
const PROJECT_REGISTRATION: &str = "  plan-description:\n    \
role: project\n    \
description: A plan's own description, with its plan-level answers.\n";

fn project_template(marker: &str) -> String {
    format!(
        "---\nonetaskgraph_template: 1\nvariables:\n  budget:\n    description: The \
         plan's budget.\n    type: text\n---\n# The plan\n\nBudget: {{{{ budget }}}}\n\n\
         <!-- {marker} -->\n"
    )
}

#[test]
fn a_host_registered_project_template_is_listed_rendered_into_a_project_and_checked() {
    let world = World::new("templates-project");
    let dir = world.project.clone();
    let root = world.root.join("host");
    write(
        &root.join("templates.yaml"),
        &format!("{REGISTRATION}{PROJECT_REGISTRATION}"),
    );
    let hosted = root.join("plan-description.md.j2");
    write(&hosted, &project_template("first"));

    // Listed with its role beside the task and document names, which keep theirs.
    let listed = verb(&world, &dir, &root, &["list", "--json"]).whole();
    let roles: Vec<(&str, &str)> = listed["templates"]
        .as_array()
        .expect("a list")
        .iter()
        .map(|entry| {
            (
                entry["name"].as_str().unwrap(),
                entry["role"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        roles,
        [
            (BUILT_IN, "task"),
            ("design-doc", "document"),
            ("follow-up", "task"),
            ("plan-description", "project"),
        ]
    );
    verb(&world, &dir, &root, &["list"])
        .exited(0)
        .out_has("plan-description [project] host ");

    // Resolved to the loader document the released renderer creates a project from.
    let resolved = verb(
        &world,
        &dir,
        &root,
        &["resolve", "plan-description", "--json"],
    );
    resolved.exited(0);
    let loader = resolved.stdout.clone();
    let stated = resolved.whole();
    assert_eq!(stated["role"], json!("project"));
    assert_eq!(stated["reference"], json!("onepipeline:plan-description"));
    // A plan the store holds already, written as it is rather than rendered.
    let (bare, _) = project(&world, "unrendered");
    let answers = world.root.join("budget.answers.yaml");
    write(&answers, "budget: forty dispatch-hours\n");
    let made = otg(
        &world,
        &[
            "project",
            "create",
            crate::harness::STORE_SOURCE,
            "--id",
            "budgeted",
            "--title",
            "A budgeted plan",
            "--template-loader",
            "-",
            "--answers",
            &text(&answers),
            "--no-interactive",
            "--json",
        ],
        Some(&loader),
    )
    .whole();
    let id = made["items"][0]["id"]
        .as_str()
        .expect("a created project has an id")
        .to_owned();
    let file = PathBuf::from(
        made["items"][0]["item"]["location"]["path"]
            .as_str()
            .expect("a local-md project has a path"),
    );
    let shown = otg(&world, &["project", "show", &id, "--json"], None).whole();
    let content = shown["items"][0]["item"]["content"]
        .as_str()
        .expect("the project has a description");
    assert!(
        content.contains("Budget: forty dispatch-hours") && content.contains("<!-- first -->"),
        "the description is the host template's rendering: {content}"
    );

    // Any text passes as its rendering, from a file or standard input: no criteria are
    // asked of a project's description.
    let rendering = world.root.join("description.md");
    write(&rendering, content);
    verb(
        &world,
        &dir,
        &root,
        &[
            "check",
            "plan-description",
            "--rendering",
            &text(&rendering),
        ],
    )
    .exited(0)
    .out_has("; rendering: ok");
    let mut command = world.cmd(&[
        "template",
        "check",
        "plan-description",
        "--rendering",
        "-",
        "--template-root",
        &text(&root),
    ]);
    command.current_dir(&dir);
    world
        .run_with_stdin_on(command, "# The plan\n\nNo criteria at all.\n")
        .exited(0)
        .out_has("; rendering: ok");

    // Its stored rendering passes, with no criteria asked of it.
    verb(&world, &dir, &root, &["check", "plan-description"])
        .exited(0)
        .out_has("template plan-description [project]: ok");
    verb(
        &world,
        &dir,
        &root,
        &["check", "plan-description", "--item", &id],
    )
    .exited(0)
    .out_has(&format!("item {id}: ok"));
    let remedy = format!(
        "onepipeline template resolve plan-description --json | onetaskgraph project render \
         {id} --template-loader -"
    );

    // Hand-edited, it is refused naming the project's own regenerate.
    let held = std::fs::read_to_string(&file).expect("the project's file");
    write(&file, &held.replace("Budget: forty", "Budget: ninety"));
    verb(
        &world,
        &dir,
        &root,
        &["check", "plan-description", "--item", &id],
    )
    .exited(REFUSED)
    .err_has(RULE_BODY_CHANGED)
    .err_has(&remedy);

    // The remedy it names is one the released renderer runs, and clears the refusal.
    otg(
        &world,
        &[
            "project",
            "render",
            &id,
            "--template-loader",
            "-",
            "--no-interactive",
        ],
        Some(&loader),
    );
    verb(
        &world,
        &dir,
        &root,
        &["check", "plan-description", "--item", &id],
    )
    .exited(0)
    .out_has(&format!("item {id}: ok"));

    // A changed template is refused the same way, naming both digests' remedy.
    write(&hosted, &project_template("second"));
    verb(
        &world,
        &dir,
        &root,
        &["check", "plan-description", "--item", &id],
    )
    .exited(REFUSED)
    .err_has(RULE_TEMPLATE_CHANGED)
    .err_has(&remedy);

    // A project nothing rendered carries no provenance, and is told to render one.
    verb(
        &world,
        &dir,
        &root,
        &["check", "plan-description", "--item", &bare],
    )
    .exited(REFUSED)
    .err_has(RULE_NO_PROVENANCE)
    .err_has(&format!(
        "onepipeline template resolve plan-description --json | onetaskgraph project render \
             {bare} --template-loader - --answers FILE"
    ));

    // A project rendered from a file this build never stated is foreign, and is told to be
    // rendered from the name's loader document instead.
    let foreign_template = world.root.join("elsewhere.md.j2");
    write(&foreign_template, "# Rendered elsewhere\n");
    let made = otg(
        &world,
        &[
            "project",
            "create",
            crate::harness::STORE_SOURCE,
            "--id",
            "foreign",
            "--title",
            "A plan rendered elsewhere",
            "--template",
            &text(&foreign_template),
            "--no-interactive",
            "--json",
        ],
        None,
    )
    .whole();
    let foreign = made["items"][0]["id"]
        .as_str()
        .expect("a created project has an id")
        .to_owned();
    let foreign_file = PathBuf::from(
        made["items"][0]["item"]["location"]["path"]
            .as_str()
            .expect("a local-md project has a path"),
    );
    let foreign_remedy = format!(
        "onepipeline template resolve plan-description --json | onetaskgraph project render \
         {foreign} --template-loader - --answers FILE"
    );
    verb(
        &world,
        &dir,
        &root,
        &["check", "plan-description", "--item", &foreign],
    )
    .exited(REFUSED)
    .err_has(&format!("{RULE_FOREIGN}: {}", text(&foreign_template)))
    .err_has(&foreign_remedy);

    // Provenance this build cannot read is refused as that, with the same remedy.
    let held = std::fs::read_to_string(&foreign_file).expect("the project's file");
    let unreadable: String = held
        .lines()
        .filter(|line| !line.trim_start().starts_with("digest:"))
        .map(|line| format!("{line}\n"))
        .collect();
    assert_ne!(unreadable, held, "the provenance's digest is dropped");
    write(&foreign_file, &unreadable);
    verb(
        &world,
        &dir,
        &root,
        &["check", "plan-description", "--item", &foreign],
    )
    .exited(REFUSED)
    .err_has(&format!("{RULE_NO_PROVENANCE} this build can read"))
    .err_has(&foreign_remedy);

    // A project the store does not hold is refused naming it, and nothing is checked.
    let absent = format!("{}:no-such-plan", crate::harness::STORE_SOURCE);
    verb(
        &world,
        &dir,
        &root,
        &["check", "plan-description", "--item", &absent],
    )
    .exited(REFUSED)
    .err_has("no-such-plan");
}

#[test]
fn nothing_in_this_repository_ships_a_template_but_the_plan_task_base() {
    // The tree, and what `cargo package` publishes from it — the crate every other
    // distribution builds its binary from, and so embeds from.
    let listed = |program: &str, args: &[&str]| {
        let output = onepipeline_testfakes::profile::process::Command::new(program)
            .args(args)
            .current_dir(env!("CARGO_MANIFEST_DIR"))
            .output()
            .unwrap_or_else(|error| panic!("`{program}` lists the files: {error}"));
        assert!(
            output.status.success(),
            "`{program} {}` failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout)
            .lines()
            .map(|line| line.replace('\\', "/"))
            .filter(|line| line.ends_with(".j2"))
            .collect::<std::collections::BTreeSet<String>>()
    };
    let only_the_base =
        std::collections::BTreeSet::from(["src/templates/onepipeline/plan-task.md.j2".to_owned()]);
    assert_eq!(listed("git", &["ls-files"]), only_the_base, "the tree");
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".to_owned());
    assert_eq!(
        listed(
            &cargo,
            &[
                "package",
                "--list",
                "--locked",
                "--offline",
                "--allow-dirty"
            ]
        ),
        only_the_base,
        "the published crate"
    );
}

/// A host `design-doc` with two blocks: what a repository layer extends and replaces one of.
const HOSTED_DESIGN: &str = "# Design\n\n{% block summary %}The summary.{% endblock %}\n\n\
{% block contracts_guidance %}State each contract exactly.{% endblock %}\n";

/// A repository `design-doc` extending [`HOSTED_DESIGN`] and overriding its one block.
const EXTENDING_DESIGN: &str = "{% extends \"onepipeline/host/design-doc.md.j2\" %}\n\
{% block contracts_guidance %}This repository's own guidance.{% endblock %}\n";

/// A resolved chain as `(name, layer, path)` triples, to compare against a literal one.
fn chain_of(resolved: &Value) -> Vec<(String, String, Value)> {
    resolved["chain"]
        .as_array()
        .unwrap_or_else(|| panic!("no chain in {resolved}"))
        .iter()
        .map(|file| {
            (
                file["name"].as_str().expect("a name").to_owned(),
                file["layer"].as_str().expect("a layer").to_owned(),
                file["path"].clone(),
            )
        })
        .collect()
}

fn link(name: &str, layer: &str, path: Option<&Path>) -> (String, String, Value) {
    (
        name.to_owned(),
        layer.to_owned(),
        path.map_or(Value::Null, |path| json!(text(path))),
    )
}

/// What the released renderer renders `loader` to, with no answers: a document's body.
fn rendered_document(world: &World, loader: &str) -> String {
    otg(
        world,
        &[
            "template",
            "render",
            "--template-loader",
            "-",
            "--no-interactive",
            "--json",
        ],
        Some(loader),
    )
    .whole()["body"]
        .as_str()
        .expect("a rendered body")
        .to_owned()
}

/// A host root holding `design-doc` and a checkout beside it overriding nothing yet: the
/// root, the host file, the checkout, and its repository layer's directory.
fn layered(world: &World) -> (PathBuf, PathBuf, PathBuf, PathBuf) {
    let root = host(world);
    let hosted = root.join("design-doc.md.j2");
    write(&hosted, HOSTED_DESIGN);
    let repo = world.root.join("repo");
    let templates = repo.join(".onepipeline").join("templates");
    std::fs::create_dir_all(&templates).expect("a checkout's repository layer");
    (root, hosted, repo, templates)
}

#[test]
fn a_repository_layer_extends_the_host_s_file_and_replaces_only_the_block_it_overrides() {
    let world = World::new("templates-extend-host");
    let (root, hosted, repo, templates) = layered(&world);
    let dir = world.project.clone();
    let resolve = |world: &World| {
        verb(
            world,
            &dir,
            &root,
            &["resolve", "design-doc", "--repo", &text(&repo), "--json"],
        )
        .exited(0)
        .stdout
        .clone()
    };
    let hosted_loader = resolve(&world);
    let hosted_body = rendered_document(&world, &hosted_loader);
    assert!(
        hosted_body.contains("State each contract exactly."),
        "{hosted_body}"
    );

    let overriding = templates.join("design-doc.md.j2");
    write(&overriding, EXTENDING_DESIGN);
    let loader = resolve(&world);
    let resolved: Value = serde_json::from_str(&loader).expect("a loader document");
    assert_eq!(resolved["layer"], "repository");
    assert_eq!(resolved["path"], json!(text(&overriding)));
    assert_eq!(
        chain_of(&resolved),
        [
            link("design-doc.md.j2", "repository", Some(&overriding)),
            link("onepipeline/host/design-doc.md.j2", "host", Some(&hosted)),
        ]
    );
    // The host's directory follows the repository's, and its file is registered whole under
    // its reserved name after the base.
    assert_eq!(
        resolved["search_path"],
        json!([text(&templates), text(&root)])
    );
    assert_eq!(
        resolved["templates"],
        json!([
            {"name": BASE, "source": onepipeline::templates::BASE_SOURCE},
            {"name": "onepipeline/host/design-doc.md.j2", "source": HOSTED_DESIGN},
        ])
    );

    // The released renderer renders the host's file with only the overridden block replaced.
    assert_eq!(
        rendered_document(&world, &loader),
        hosted_body.replace(
            "State each contract exactly.",
            "This repository's own guidance."
        )
    );
    verb(
        &world,
        &dir,
        &root,
        &["check", "design-doc", "--repo", &text(&repo)],
    )
    .exited(0)
    .out_has("ok (repository layer,");

    // The digest covers the host's file: changing only its text changes the digest.
    write(
        &hosted,
        &HOSTED_DESIGN.replace("The summary.", "A new summary."),
    );
    let changed: Value = serde_json::from_str(&resolve(&world)).expect("a loader document");
    assert_ne!(changed["digest"], resolved["digest"]);
    assert_eq!(changed["layer"], "repository");
}

/// The digests the release before lower layers were reachable (v0.55.0, the tag this branch
/// was cut from) reported for [`unchanged_fixtures`]'s three chains, read off that release's
/// `template resolve --json` over the same files. The task chain's holds the built-in base,
/// so it was read again when the base's criteria came to name their verifiers
/// (`docs/contract-divergences.md` entry 169): the base is the one file of that chain that moved,
/// and a lower layer reachable from it still changes nothing.
const HOSTED_DOCUMENT_DIGEST: &str =
    "sha256:66e17cfbf91be2ca36f06ddd6893015da9768c7c56c4b453f3154530164d89fd";
const HOSTED_TASK_DIGEST: &str =
    "sha256:4cb1c95ce7b90d7353176680cccefc1956334a4388400e01b48ca96fbf4958b4";
const REPOSITORY_DOCUMENT_DIGEST: &str =
    "sha256:e34a0abaf2baa4a342116296efa9ea6a4e2e853abf22325c1316c16375039e75";

#[test]
fn a_chain_that_loads_no_lower_file_keeps_the_digest_the_release_before_reported() {
    let world = World::new("templates-extend-digests");
    let (root, hosted, repo, templates) = layered(&world);
    let hosted_task = root.join("plan-task.md.j2");
    write(
        &hosted_task,
        "{% extends \"onepipeline/plan-task.md.j2\" %}\n{% block before_criteria %}Hosted \
         task.\n\n{% endblock %}\n",
    );
    let empty = world.root.join("overrides-nothing");
    std::fs::create_dir_all(&empty).expect("a checkout overriding nothing");
    let dir = world.project.clone();
    let resolve = |name: &str, checkout: &Path| {
        verb(
            &world,
            &dir,
            &root,
            &["resolve", name, "--repo", &text(checkout), "--json"],
        )
        .whole()
    };

    // A host document extending nothing, and a host task extending the base: the same digest,
    // search path and registered pairs as that release.
    for (name, file, digest) in [
        ("design-doc", &hosted, HOSTED_DOCUMENT_DIGEST),
        (BUILT_IN, &hosted_task, HOSTED_TASK_DIGEST),
    ] {
        let resolved = resolve(name, &empty);
        assert_eq!(resolved["layer"], "host", "{name}");
        assert_eq!(resolved["digest"], digest, "{name}");
        assert_eq!(resolved["search_path"], json!([text(&root)]), "{name}");
        assert_eq!(
            resolved["templates"],
            json!([{"name": BASE, "source": onepipeline::templates::BASE_SOURCE}]),
            "{name}"
        );
        let mut expected = vec![link(&format!("{name}.md.j2"), "host", Some(file))];
        if name == BUILT_IN {
            expected.push(link(BASE, "built-in", None));
        }
        assert_eq!(chain_of(&resolved), expected, "{name}");
    }

    // A repository template extending nothing over a host root holding its name: the host's
    // file is reachable and never loaded, so the digest is that release's.
    let overriding = templates.join("design-doc.md.j2");
    write(&overriding, "# Repository design\n\nNo blocks here.\n");
    let resolved = resolve("design-doc", &repo);
    assert_eq!(resolved["layer"], "repository");
    assert_eq!(resolved["digest"], REPOSITORY_DOCUMENT_DIGEST);
    assert_eq!(
        chain_of(&resolved),
        [link("design-doc.md.j2", "repository", Some(&overriding))]
    );
}

#[test]
fn an_explicit_file_reaches_each_lower_layer_and_a_name_no_layer_holds_is_refused() {
    let world = World::new("templates-extend-explicit");
    let (root, hosted, repo, templates) = layered(&world);
    let dir = world.project.clone();
    let overriding = templates.join("design-doc.md.j2");
    write(&overriding, EXTENDING_DESIGN);
    let explicit = world.root.join("explicit").join("design-doc.md.j2");
    write(
        &explicit,
        "{% extends \"onepipeline/repository/design-doc.md.j2\" %}\n{% block summary %}The \
         explicit summary.{% endblock %}\n",
    );
    let resolved = verb(
        &world,
        &dir,
        &root,
        &[
            "resolve",
            "design-doc",
            "--repo",
            &text(&repo),
            "--template",
            &text(&explicit),
            "--json",
        ],
    )
    .whole();
    assert_eq!(resolved["layer"], "explicit");
    assert_eq!(
        chain_of(&resolved),
        [
            link("design-doc.md.j2", "explicit", Some(&explicit)),
            link(
                "onepipeline/repository/design-doc.md.j2",
                "repository",
                Some(&overriding)
            ),
            link("onepipeline/host/design-doc.md.j2", "host", Some(&hosted)),
        ]
    );
    let body = rendered_document(&world, &serde_json::to_string(&resolved).expect("json"));
    assert!(
        body.contains("The explicit summary.") && body.contains("This repository's own guidance."),
        "{body}"
    );

    // With the host's file gone, the repository file's reserved name reaches nothing: the
    // chain does not load, naming the repository layer and its file as what named it.
    std::fs::remove_file(&hosted).expect("the host's file is removed");
    verb(
        &world,
        &dir,
        &root,
        &[
            "resolve",
            "design-doc",
            "--repo",
            &text(&repo),
            "--template",
            &text(&explicit),
        ],
    )
    .exited(REFUSED)
    .err_has("does not load")
    .err_has("onepipeline/host/design-doc.md.j2")
    .err_has(&format!("repository layer, {}", overriding.display()));
    verb(
        &world,
        &dir,
        &root,
        &["resolve", "design-doc", "--repo", &text(&repo)],
    )
    .exited(REFUSED)
    .err_has("does not load")
    .err_has("onepipeline/host/design-doc.md.j2")
    .err_has(&format!("repository layer, {}", overriding.display()));
    // The host layer reaches no lower-layer name, not even an alias of the built-in.
    write(
        &root.join("plan-task.md.j2"),
        "{% extends \"onepipeline/built-in/plan-task.md.j2\" %}\n",
    );
    verb(&world, &dir, &root, &["resolve", BUILT_IN])
        .exited(REFUSED)
        .err_has("does not load")
        .err_has("onepipeline/built-in/plan-task.md.j2")
        .err_has(&format!(
            "host layer, {}",
            root.join("plan-task.md.j2").display()
        ));
}

#[test]
fn a_lower_file_s_sibling_loads_from_its_own_directory_unless_the_upper_one_holds_it() {
    let world = World::new("templates-extend-sibling");
    let (root, hosted, repo, templates) = layered(&world);
    let dir = world.project.clone();
    write(
        &hosted,
        "# Design\n\n{% block summary %}The summary.{% endblock %}\n\n{% include \
         \"guidance.md.j2\" %}\n",
    );
    let sibling = root.join("guidance.md.j2");
    write(&sibling, "The host's guidance.\n");
    let overriding = templates.join("design-doc.md.j2");
    write(
        &overriding,
        "{% extends \"onepipeline/host/design-doc.md.j2\" %}\n{% block summary %}The \
         repository's summary.{% endblock %}\n",
    );
    let resolve = || {
        verb(
            &world,
            &dir,
            &root,
            &["resolve", "design-doc", "--repo", &text(&repo), "--json"],
        )
        .exited(0)
        .stdout
        .clone()
    };

    // Only the host's directory holds the sibling: it loads from there.
    let loader = resolve();
    let resolved: Value = serde_json::from_str(&loader).expect("a loader document");
    assert_eq!(
        chain_of(&resolved),
        [
            link("design-doc.md.j2", "repository", Some(&overriding)),
            link("onepipeline/host/design-doc.md.j2", "host", Some(&hosted)),
            link("guidance.md.j2", "host", Some(&sibling)),
        ]
    );
    let body = rendered_document(&world, &loader);
    assert!(
        body.contains("The repository's summary.") && body.contains("The host's guidance."),
        "{body}"
    );

    // Both directories hold it: first found wins, so the upper directory's renders.
    let shadowing = templates.join("guidance.md.j2");
    write(&shadowing, "The repository's guidance.\n");
    let loader = resolve();
    let resolved: Value = serde_json::from_str(&loader).expect("a loader document");
    assert_eq!(
        chain_of(&resolved),
        [
            link("design-doc.md.j2", "repository", Some(&overriding)),
            link("onepipeline/host/design-doc.md.j2", "host", Some(&hosted)),
            link("guidance.md.j2", "repository", Some(&shadowing)),
        ]
    );
    let body = rendered_document(&world, &loader);
    assert!(
        body.contains("The repository's guidance.") && !body.contains("The host's guidance."),
        "{body}"
    );
}

#[test]
fn a_repository_plan_task_reaches_the_base_through_the_host_s_or_is_refused() {
    let world = World::new("templates-extend-task");
    let root = host(&world);
    let dir = world.project.clone();
    let repo = world.root.join("repo");
    let hosted = root.join("plan-task.md.j2");
    let overriding = repo
        .join(".onepipeline")
        .join("templates")
        .join("plan-task.md.j2");
    write(&hosted, &task_template("host"));
    write(
        &overriding,
        "{% extends \"onepipeline/host/plan-task.md.j2\" %}\n{% block after_criteria %}From \
         the repository.\n{% endblock %}\n",
    );
    verb(
        &world,
        &dir,
        &root,
        &["check", BUILT_IN, "--repo", &text(&repo)],
    )
    .exited(0)
    .out_has("ok (repository layer,");
    let resolved = verb(
        &world,
        &dir,
        &root,
        &["resolve", BUILT_IN, "--repo", &text(&repo), "--json"],
    )
    .whole();
    assert_eq!(
        chain_of(&resolved),
        [
            link("plan-task.md.j2", "repository", Some(&overriding)),
            link("onepipeline/host/plan-task.md.j2", "host", Some(&hosted)),
            link(BASE, "built-in", None),
        ]
    );

    // The host's file reaches no base: the repository's is refused though it extends one.
    write(
        &hosted,
        "---\nonetaskgraph_template: 1\n---\n# No base here.\n",
    );
    verb(
        &world,
        &dir,
        &root,
        &["check", BUILT_IN, "--repo", &text(&repo)],
    )
    .exited(REFUSED)
    .err_has(RULE_NOT_EXTENDED)
    .err_has(&text(&overriding));
}

#[test]
fn a_document_rendered_through_an_extending_chain_holds_until_the_host_s_file_changes() {
    let world = World::new("templates-extend-rendered");
    let (root, hosted, repo, templates) = layered(&world);
    let dir = world.project.clone();
    write(&templates.join("design-doc.md.j2"), EXTENDING_DESIGN);
    let resolved = verb(
        &world,
        &dir,
        &root,
        &["resolve", "design-doc", "--repo", &text(&repo), "--json"],
    )
    .exited(0)
    .stdout
    .clone();
    let rendered_with = serde_json::from_str::<Value>(&resolved).expect("a loader document")
        ["digest"]
        .as_str()
        .expect("a digest")
        .to_owned();
    let (_, native) = project(&world, "extended");
    let made = otg(
        &world,
        &[
            "document",
            "create",
            crate::harness::STORE_SOURCE,
            "--project",
            &native,
            "--title",
            "The design",
            "--template-loader",
            "-",
            "--no-interactive",
            "--json",
        ],
        Some(&resolved),
    )
    .whole();
    let id = made["items"][0]["id"]
        .as_str()
        .expect("a created document has an id")
        .to_owned();
    let check = || {
        verb(
            &world,
            &dir,
            &root,
            &["check", "design-doc", "--repo", &text(&repo), "--item", &id],
        )
    };
    check().exited(0).out_has(&format!("item {id}: ok"));

    // Only the lower file changes, and the item is no longer its template's rendering.
    write(
        &hosted,
        &HOSTED_DESIGN.replace("The summary.", "A new summary."),
    );
    let now = verb(
        &world,
        &dir,
        &root,
        &["resolve", "design-doc", "--repo", &text(&repo), "--json"],
    )
    .whole()["digest"]
        .as_str()
        .expect("a digest")
        .to_owned();
    assert_ne!(now, rendered_with);
    check()
        .exited(REFUSED)
        .err_has(RULE_TEMPLATE_CHANGED)
        .err_has(&rendered_with)
        .err_has(&now);
}

#[test]
fn a_lower_file_that_is_not_text_is_refused_as_that_and_never_as_not_found() {
    let world = World::new("templates-extend-unreadable");
    let (root, hosted, repo, templates) = layered(&world);
    let dir = world.project.clone();
    let overriding = templates.join("design-doc.md.j2");
    let refusal = format!(
        "onepipeline/host/design-doc.md.j2 is {} (host layer), which cannot be read as a \
         template: ",
        hosted.display()
    );

    // Each way a file can be there and not be text: not UTF-8, a directory, and, where a
    // test can make a link without a privilege, a link to nothing.
    #[cfg(unix)]
    let gone = world.root.join("gone-design-doc.md.j2");
    #[cfg(unix)]
    let link: Option<(&str, &dyn Fn(), &str)> = Some((
        "a link to nothing",
        &|| std::os::unix::fs::symlink(&gone, &hosted).expect("a link to nothing"),
        "it links to a file that does not exist",
    ));
    #[cfg(not(unix))]
    let link = None;
    let cases: [(&str, &dyn Fn(), &str); 2] = [
        (
            "not UTF-8",
            &|| std::fs::write(&hosted, b"# Design\n\n\xff\xfe not UTF-8\n").expect("written"),
            "it is not UTF-8 text",
        ),
        (
            "a directory",
            &|| std::fs::create_dir_all(&hosted).expect("a directory where the file goes"),
            "",
        ),
    ];
    for (case, make, why) in cases.into_iter().chain(link) {
        match std::fs::symlink_metadata(&hosted) {
            Ok(held) if held.is_dir() => std::fs::remove_dir_all(&hosted).expect("cleared"),
            Ok(_) => std::fs::remove_file(&hosted).expect("cleared"),
            Err(_) => {}
        }
        make();

        // A chain that never names the host's file resolves as it did, whatever is there.
        write(&overriding, "# Repository design\n\nNo blocks here.\n");
        let resolved = verb(
            &world,
            &dir,
            &root,
            &["resolve", "design-doc", "--repo", &text(&repo), "--json"],
        )
        .whole();
        assert_eq!(resolved["digest"], REPOSITORY_DOCUMENT_DIGEST, "{case}");

        // One that extends it is refused naming the host layer, the file and why.
        write(&overriding, EXTENDING_DESIGN);
        for verb_name in ["resolve", "check"] {
            let refused = verb(
                &world,
                &dir,
                &root,
                &[verb_name, "design-doc", "--repo", &text(&repo)],
            );
            refused
                .exited(REFUSED)
                .err_has("does not load")
                .err_has(&format!("{refusal}{why}"));
            assert!(
                !refused.stderr.contains("was not found"),
                "`{verb_name}` read {case} as an absent file: {}",
                refused.stderr
            );
        }
    }
}

#[test]
fn a_layer_directory_holding_a_reserved_name_is_found_before_the_lower_layer() {
    let world = World::new("templates-extend-shadowed");
    let (root, hosted, repo, templates) = layered(&world);
    let dir = world.project.clone();
    let overriding = templates.join("design-doc.md.j2");
    write(&overriding, EXTENDING_DESIGN);
    // The hazard C4 names: the `onepipeline/` names are the engine's, and a file at that
    // relative path in a searched directory is what the chain loads instead.
    let shadow = templates
        .join("onepipeline")
        .join("host")
        .join("design-doc.md.j2");
    write(
        &shadow,
        "# Shadowed\n\n{% block contracts_guidance %}{% endblock %}\n",
    );
    let loader = verb(
        &world,
        &dir,
        &root,
        &["resolve", "design-doc", "--repo", &text(&repo), "--json"],
    )
    .exited(0)
    .stdout
    .clone();
    let resolved: Value = serde_json::from_str(&loader).expect("a loader document");
    assert_eq!(
        chain_of(&resolved),
        [
            link("design-doc.md.j2", "repository", Some(&overriding)),
            link(
                "onepipeline/host/design-doc.md.j2",
                "repository",
                Some(&shadow)
            ),
        ]
    );
    let body = rendered_document(&world, &loader);
    assert!(
        body.contains("# Shadowed") && !body.contains("The summary."),
        "{body}"
    );
    // The host's file is still stated, and loads once the shadow is gone.
    std::fs::remove_file(&shadow).expect("the shadow is removed");
    let resolved = verb(
        &world,
        &dir,
        &root,
        &["resolve", "design-doc", "--repo", &text(&repo), "--json"],
    )
    .whole();
    assert_eq!(
        chain_of(&resolved)[1],
        link("onepipeline/host/design-doc.md.j2", "host", Some(&hosted))
    );
}

/// The built-in base exactly as it stood before criteria came to name their verifier: what
/// every rendering answered before then is held to rendering byte-identical to.
const BASE_BEFORE_CRITERIA_GROUPS: &str = "---\nonetaskgraph_template: 1\ndescription: The task \
onepipeline dispatches, ending in the acceptance criteria its worker and its judge are held \
to.\nvariables:\n  acceptance_criteria:\n    description: What must be true when this task is \
done; each entry is one criterion.\n    type: list\n    items: string\n    required: true\n---\n\
{% block before_criteria %}{% endblock %}\n## Acceptance criteria\n\n{% for criterion in \
acceptance_criteria %}\n- {{ criterion | replace(\"\\n\", \"\\n  \") }}\n{% endfor %}\n\
{% block more_criteria %}{% endblock %}\n{% block after_criteria %}{% endblock %}\n";

/// A host `plan-task` extending the base, rendering a derived criterion into `more_criteria`
/// as a budget-carrying override does.
const EXTENDING_TASK: &str = "---\nonetaskgraph_template: 1\n---\n{% extends \
\"onepipeline/plan-task.md.j2\" %}\n{% block before_criteria %}\n## What\n\nBuild it.\n\n\
{% endblock %}\n{% block more_criteria %}\n- The derived budget holds.\n{% endblock %}\n";

/// What the base before criteria groups renders from `criteria`, under `child` where one
/// extends it — through the onetaskgraph release this crate links.
fn rendered_before(criteria: &Value, child: Option<&str>) -> String {
    let entry = if child.is_some() {
        "plan-task.md.j2"
    } else {
        BASE
    };
    let mut document = onetaskgraph_core::LoaderDocument::new("onepipeline:plan-task", entry)
        .and_then(|document| document.with_template(BASE, BASE_BEFORE_CRITERIA_GROUPS))
        .expect("the earlier base is a template");
    if let Some(child) = child {
        document = document
            .with_template("plan-task.md.j2", child)
            .expect("the override is a template");
    }
    let mut answers = onetaskgraph_core::Answers::new();
    answers.set("acceptance_criteria", criteria.clone());
    document
        .load()
        .and_then(|template| template.render(&answers))
        .expect("the earlier base renders")
        .body
}

/// What `criteria` reads back as: each judge-verified entry in list order, then `derived`,
/// then each merge-path-verified entry in list order.
fn answered_as(criteria: &Value, derived: &[&str]) -> Vec<onepipeline::plan::GroupedCriterion> {
    use onepipeline::plan::{CriterionOrigin, GroupedCriterion, Verifier};
    let entries = criteria.as_array().expect("a list of criteria");
    let of = |entry: &Value| match entry {
        Value::String(text) => (text.clone(), Verifier::Judge),
        entry if entry["verifier"] == "judge" => (
            entry["criterion"].as_str().expect("a criterion").to_owned(),
            Verifier::Judge,
        ),
        entry => (
            entry["criterion"].as_str().expect("a criterion").to_owned(),
            Verifier::MergePath {
                check: entry["check"]
                    .as_str()
                    .and_then(onepipeline::plan::CheckName::new)
                    .expect("a check"),
                merge_path: entry["merge_path"]
                    .as_str()
                    .and_then(onepipeline::plan::CheckName::new)
                    .expect("a merge path"),
            },
        ),
    };
    let read: Vec<(String, Verifier)> = entries.iter().map(of).collect();
    let judged = read
        .iter()
        .filter(|(_, verifier)| *verifier == Verifier::Judge)
        .cloned()
        .chain(
            derived
                .iter()
                .map(|text| ((*text).to_owned(), Verifier::Judge)),
        );
    let merged = read
        .iter()
        .filter(|(_, verifier)| *verifier != Verifier::Judge)
        .cloned();
    judged
        .chain(merged)
        .map(|(criterion, verifier)| GroupedCriterion {
            criterion,
            verifier,
            origin: CriterionOrigin::Task,
        })
        .collect()
}

#[test]
fn criteria_naming_their_verifier_render_through_the_released_onetaskgraph_and_read_back() {
    let world = World::new("templates-criteria-groups");
    let root = host(&world);
    let dir = world.project.clone();
    let (plan, native) = project(&world, "grouped");
    // C6a accepts the base as it stands.
    verb(&world, &dir, &root, &["check", BUILT_IN]).exited(0);
    let base = verb(&world, &dir, &root, &["resolve", BUILT_IN, "--json"]).stdout;

    let strings = json!(["It builds.", "It ships\nacross two lines."]);
    let judged = json!([
        {"criterion": "It builds.", "verifier": "judge"},
        {"criterion": "It ships\nacross two lines.", "verifier": "judge"}
    ]);
    let linted = json!({
        "criterion": "A refused plan names its node.", "verifier": "merge-path",
        "check": "tests/e2e/plan.rs", "merge_path": "test-linux"
    });
    let hooked = json!({
        "criterion": "Every rule is spelled\nas the contract spells it.", "verifier": "merge-path",
        "check": "clippy::doc_markdown", "merge_path": "pre-push"
    });
    let mixed = json!([
        "It builds.",
        linted,
        {"criterion": "The preview renders.", "verifier": "judge"},
        hooked
    ]);
    let only_merge = json!([linted]);
    let create = |node: &str, loader: &str, criteria: &Value| {
        let answers = onepipeline_testfakes::yaml::to_string(&json!({
            "acceptance_criteria": criteria
        }))
        .expect("answers serialise");
        created(&world, &native, node, loader, &answers, &[]);
    };
    create("strings", &base, &strings);
    create("judged", &base, &judged);
    create("only-merge", &base, &only_merge);
    // An override extending the base: C6a accepts it, and it renders its derived criterion
    // into the judge-verified group.
    write(&root.join("plan-task.md.j2"), EXTENDING_TASK);
    verb(&world, &dir, &root, &["check", BUILT_IN])
        .exited(0)
        .out_has("ok (host layer,");
    let extending = verb(&world, &dir, &root, &["resolve", BUILT_IN, "--json"]).stdout;
    create("extended-strings", &extending, &strings);
    create("extended-mixed", &extending, &mixed);
    create("extended-only-merge", &extending, &only_merge);

    let tasks = world.store_tasks(&plan);
    let content = |node: &str| {
        let title = format!("feat: {node} of {native}");
        tasks
            .iter()
            .find(|task| task["item"]["title"] == title.as_str())
            .and_then(|task| task["item"]["content"].as_str())
            .unwrap_or_else(|| panic!("no task {title:?} in {tasks:?}"))
            .to_owned()
    };
    // Strings, and the same criteria as `judge` objects, render exactly as the base before.
    assert_eq!(content("strings"), rendered_before(&strings, None));
    assert_eq!(content("judged"), rendered_before(&strings, None));
    assert_eq!(
        content("extended-strings"),
        rendered_before(&strings, Some(EXTENDING_TASK))
    );
    // Interleaved: both headings, each group in list order, the override's derived
    // criterion inside the judge-verified group, and each `Check:` line.
    assert_eq!(
        content("extended-mixed"),
        "## What\n\nBuild it.\n\n## Acceptance criteria\n\n### Judge-verified\n\n- It builds.\n\
         - The preview renders.\n- The derived budget holds.\n\n### Merge-path-verified\n\n\
         - A refused plan names its node.\n  Check: `tests/e2e/plan.rs`, run on the merge path \
         by `test-linux`.\n- Every rule is spelled\n  as the contract spells it.\n  Check: \
         `clippy::doc_markdown`, run on the merge path by `pre-push`.\n"
    );
    // Merge-path-verified entries alone: no judge-verified heading.
    assert_eq!(
        content("only-merge"),
        "## Acceptance criteria\n\n### Merge-path-verified\n\n- A refused plan names its node.\n  \
         Check: `tests/e2e/plan.rs`, run on the merge path by `test-linux`.\n"
    );
    // Merge-path-verified entries alone beside an override's derived criterion: that
    // criterion is the judge-verified group, under its heading.
    assert_eq!(
        content("extended-only-merge"),
        "## What\n\nBuild it.\n\n## Acceptance criteria\n\n### Judge-verified\n\n- The \
         derived budget holds.\n\n### Merge-path-verified\n\n- A refused plan names its \
         node.\n  Check: `tests/e2e/plan.rs`, run on the merge path by `test-linux`.\n"
    );
    // The public reader reads each rendering back into what it was answered with.
    for (node, criteria, derived) in [
        ("strings", &strings, &[][..]),
        ("judged", &judged, &[][..]),
        ("only-merge", &only_merge, &[][..]),
        (
            "extended-strings",
            &strings,
            &["The derived budget holds."][..],
        ),
        ("extended-mixed", &mixed, &["The derived budget holds."][..]),
        (
            "extended-only-merge",
            &only_merge,
            &["The derived budget holds."][..],
        ),
    ] {
        assert_eq!(
            onepipeline::plan::read_criteria(&content(node)),
            Ok(answered_as(criteria, derived)),
            "{node}"
        );
    }

    // Every entry the schema does not admit is refused before anything renders.
    let before = store_snapshot(&world);
    let merge_without = |key: &str| {
        let mut entry = linted.clone();
        entry.as_object_mut().expect("an object").remove(key);
        entry
    };
    let mut with_backtick = linted.clone();
    with_backtick["check"] = json!("tests/`e2e`.rs");
    let mut merge_path_backtick = linted.clone();
    merge_path_backtick["merge_path"] = json!("test`linux");
    for (index, refused) in [
        merge_without("check"),
        merge_without("merge_path"),
        json!({"criterion": "It builds.", "verifier": "judge", "check": "tests/e2e/plan.rs"}),
        json!({"criterion": "It builds.", "verifier": "judge", "merge_path": "pre-push"}),
        json!({"criterion": "It builds.", "verifier": "judge", "colour": "red"}),
        json!(""),
        json!({"criterion": "", "verifier": "judge"}),
        json!({"criterion": "It builds.", "verifier": "reviewer"}),
        with_backtick,
        merge_path_backtick,
    ]
    .into_iter()
    .enumerate()
    {
        let file = world.root.join(format!("refused-{index}.answers.yaml"));
        write(
            &file,
            &onepipeline_testfakes::yaml::to_string(&json!({"acceptance_criteria": [refused]}))
                .expect("answers serialise"),
        );
        let command = world.cmd_on(
            &onetaskgraph_binary(),
            &[
                "task",
                "create",
                crate::harness::STORE_SOURCE,
                "--project",
                &native,
                "--title",
                "feat: refused",
                "--template-loader",
                "-",
                "--answers",
                &text(&file),
                "--no-interactive",
                "--json",
            ],
        );
        let run = world.run_with_stdin_on(command, &base);
        assert_ne!(run.code, 0, "{refused} rendered: {}", run.stdout);
        run.err_has("does not satisfy its schema");
        assert_eq!(
            store_snapshot(&world),
            before,
            "{refused} reached the store"
        );
    }
}
