//! The user's own words, read from the session oneharness's hooks recorded.
//!
//! Each journey seeds a real oneharness history store through `oneharness_core`'s own
//! writers — `record_payload` with Claude Code hook payloads, exactly as `oneharness
//! history record` stores them, and `record_user_turn` — points the compiled binary at
//! it with `ONEHARNESS_HISTORY_DIR`, and asserts on exit codes, output, and what the
//! binary left in the item store and the history store.

// llmlint: ignore-file[e2e_not_mocked] `World` substitutes the `oneagentgraph` sibling at its
// subprocess boundary and nothing inside the crate under test; the history store is
// oneharness's real one, written by its own recorder. `harness.rs` carries the rationale.

use onepipeline_testfakes::profile::process::Command;
use std::path::{Path, PathBuf};

use crate::harness::{agent, human, plan_of, World};
use oneharness_core::domain::history::HistoryLabels;
use oneharness_core::io::history::{read_user_turns, record_payload, record_user_turn};
use serde_json::{json, Value};

const REFUSED: i32 = 2;
/// What `plan check` exits with when the plan holds a refusal.
const HAS_REFUSALS: i32 = 1;

/// S's first prompt: two lines, so a quote spanning the break is one with
/// different whitespace.
const PROMPT: &str =
    "Rename the release flag to ship-it.\nKeep the old spelling working for a minor.";
const PICKED: &str = "Large";
const TYPED: &str = "Roughly oval, with one flat edge";
const OTHER_PROMPT: &str = "Delete every branch named scratch.";
const LAUNCHED_PROMPT: &str = "Build the dispatch the planner composed.";

fn history(world: &World) -> PathBuf {
    world.root.join("history")
}

fn record(dir: &Path, payload: &Value) {
    record_payload(dir, "claude-code", payload.to_string().as_bytes())
        .unwrap_or_else(|why| panic!("a Claude Code hook payload records: {why}: {payload}"));
}

fn prompt(world: &World, session: &str, text: &str) -> Value {
    json!({"session_id": session, "cwd": world.project, "hook_event_name": "UserPromptSubmit",
        "prompt": text})
}

/// S as its hooks record it: a multi-line prompt, a shell call, a question
/// answered with one picked option and one typed answer, and the turn's end.
fn seed_s(world: &World, session: &str) {
    let dir = history(world);
    record(&dir, &prompt(world, session, PROMPT));
    record(
        &dir,
        &json!({"session_id": session, "cwd": world.project, "hook_event_name": "PostToolUse",
            "tool_name": "Bash", "tool_use_id": "toolu_bash_1",
            "tool_input": {"command": "git grep release-flag"},
            "tool_response": {"stdout": "src/flags.rs: release-flag", "stderr": ""}}),
    );
    record(
        &dir,
        &json!({"session_id": session, "cwd": world.project, "hook_event_name": "PostToolUse",
            "tool_name": "AskUserQuestion", "tool_use_id": "toolu_ask_1",
            "tool_input": {"questions": [
                {"question": "Which size?", "options": [{"label": "Large"}, {"label": "Small"}]},
                {"question": "What shape?", "options": [{"label": "Round"}]}]},
            "tool_response": {"answers": {"Which size?": PICKED, "What shape?": TYPED}}}),
    );
    record(
        &dir,
        &json!({"session_id": session, "cwd": world.project, "hook_event_name": "Stop"}),
    );
}

fn seed_other(world: &World, session: &str, text: &str) {
    record(&history(world), &prompt(world, session, text));
}

/// A session oneharness itself launched, whose prompt is no person's words.
fn seed_launched(world: &World) {
    let writer = oneharness_core::io::history::HistoryWriter::open(
        &history(world),
        &world.project,
        "launched",
        HistoryLabels::default(),
    )
    .expect("a launched session's writer");
    writer.begin_harness_run(
        &"claude-code".parse().expect("a harness id"),
        LAUNCHED_PROMPT,
    );
}

fn texts(world: &World, session: &str) -> Vec<(String, Option<String>)> {
    read_user_turns(&history(world), session)
        .expect("the store reads")
        .into_iter()
        .map(|turn| {
            let labels = serde_json::to_value(&turn.labels).expect("labels serialize");
            (
                turn.text,
                labels
                    .get("onepipeline.item")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
            )
        })
        .collect()
}

/// The command `args` in `world`, reading the world's history store.
fn cmd(world: &World, args: &[&str]) -> Command {
    let mut command = world.cmd(args);
    command.env("ONEHARNESS_HISTORY_DIR", history(world));
    command
}

fn run(world: &World, args: &[&str]) -> crate::harness::Run {
    world.run_on(cmd(world, args), &args.join(" "))
}

/// As the manager session `session` acting for the person.
fn as_session(world: &World, session: &str, args: &[&str]) -> crate::harness::Run {
    let mut command = cmd(world, args);
    command.env("ONEPIPELINE_LAUNCHER_SESSION", session);
    world.run_on(command, &args.join(" "))
}

/// With no manager session: what a command run outside any session does.
fn outside_any_session(world: &World, args: &[&str]) -> crate::harness::Run {
    let mut command = cmd(world, args);
    command.env_remove("ONEPIPELINE_LAUNCHER_SESSION");
    world.run_on(command, &args.join(" "))
}

fn with_stdin(world: &World, args: &[&str], stdin: &str) -> crate::harness::Run {
    world.run_with_stdin_on(cmd(world, args), stdin)
}

/// Human items enabled for this world.
fn enabled(world: &World) {
    let dir = world.root.join("xdg/onepipeline");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("config.yaml"), "human_items:\n  enabled: true\n").unwrap();
}

fn raise(world: &World, dedup: &str, kind: &str, owner: Value, block: Value) -> String {
    let path = world.root.join(format!("{dedup}.json"));
    std::fs::write(
        &path,
        json!({
            "schema_version": 1, "dedup_key": dedup, "kind": kind,
            "title": format!("Decide {dedup}"), "body": format!("What {dedup} needs."),
            "priority": "high", "owner": owner, "block": block, "approval": null,
            "choices": [{"id": "c1", "title": format!("Option one of {dedup}"), "description": "The first way."},
                        {"id": "c2", "title": format!("Option two of {dedup}"), "description": "The second way."}]
        })
        .to_string(),
    )
    .unwrap();
    let raised = world.run(&["human-items", "raise", "--input", path.to_str().unwrap()]);
    raised.exited(0);
    raised.json()["item"]["item"]["id"]
        .as_str()
        .unwrap()
        .to_owned()
}

fn owner(session: &str, run: Option<&str>, plan: Option<&str>) -> Value {
    json!({"session": session, "run": run, "plan": plan})
}

fn item(world: &World, id: &str) -> Value {
    let shown = world.run(&["human-items", "show", id, "--json"]);
    shown.exited(0);
    shown.json()["item"].clone()
}

/// A run session `world.session` launched, waiting on its person: its run id and plan.
fn launched_run(world: &World, name: &str) -> (String, String) {
    let project = world.plan(
        name,
        &plan_of(name, vec![human("gate", &[]), agent("after", &["gate"])]),
    );
    world.run(&["start", &project, "--attach"]).exited(0);
    (name.to_owned(), project)
}

/// **The launching session, beside the run.** A run launched from session S shows S's
/// turns — its prompt, both answers and its tool call, in the order they were fed — as
/// `transcript` renders a dispatch's, and nothing of T; the dispatch transcript and the
/// item report print what they printed before the store existed.
#[test]
fn a_runs_launching_session_shows_its_turns_and_tool_calls_and_nothing_of_another() {
    let world = World::new("uw-transcript");
    enabled(&world);
    let name = "uwtranscript";
    let path = world.plan(name, &plan_of(name, vec![agent("build", &[])]));
    world.run(&["start", &path, "--attach"]).exited(0);
    let before = [
        world.run(&["transcript", name]),
        world.run(&["transcript", name, "build"]),
        world.run(&["human-items", "report"]),
        world.run(&["human-items", "report", "--full"]),
    ];
    // No history recorded for the session yet: how to record one is said.
    let unrecorded = run(&world, &["transcript", name, "--launching-session"]);
    unrecorded
        .exited(0)
        .out_has(&format!("launched from session {}", world.session));
    for word in [
        "`[[sync.hooks]]`",
        "`user-prompt`",
        "`user-answer`",
        "`post-tool`",
        "`turn-end`",
        "`oneharness history record {harness}`",
        "`oneharness sync`",
    ] {
        unrecorded.out_has(word);
    }

    seed_s(&world, &world.session);
    seed_other(&world, "session-uw-t", OTHER_PROMPT);
    let shown = run(&world, &["transcript", name, "--launching-session"]);
    shown.exited(0).out_lacks(OTHER_PROMPT);
    let expected = format!(
        "{name}  launching session {}\n  turn 1\n    instruction\n      Rename the release flag \
         to ship-it.\n      Keep the old spelling working for a minor.\n    tool_call Bash  \
         {{\"command\":\"git grep release-flag\"}}\n    tool_result Bash  src/flags.rs: \
         release-flag\n",
        world.session
    );
    assert!(shown.stdout.starts_with(&expected), "{}", shown.stdout);
    let rest = &shown.stdout[expected.len()..];
    let picked = rest
        .find(&format!("    instruction\n      {PICKED}\n"))
        .unwrap_or_else(|| panic!("the picked answer is a turn: {rest}"));
    let typed = rest
        .find(&format!("    instruction\n      {TYPED}\n"))
        .unwrap_or_else(|| panic!("the typed answer is a turn: {rest}"));
    let asked = rest
        .find("tool_call AskUserQuestion")
        .unwrap_or_else(|| panic!("the question's call is shown: {rest}"));
    assert!(asked < picked && picked < typed, "{rest}");

    // The dispatch transcript and the report read what they read before.
    let after = [
        run(&world, &["transcript", name]),
        run(&world, &["transcript", name, "build"]),
        run(&world, &["human-items", "report"]),
        run(&world, &["human-items", "report", "--full"]),
    ];
    for (before, after) in before.iter().zip(&after) {
        after.exited(0);
        assert_eq!(before.stdout, after.stdout, "{}", after.args);
    }

    // A line that is not history is counted and said, never drawn with its fields
    // defaulted, and a last line still being written is not read at all.
    let file =
        oneharness_core::io::history::find_session_path(&history(&world), None, &world.session)
            .expect("the store reads")
            .expect("S has a session file");
    let mut appended = std::fs::OpenOptions::new()
        .append(true)
        .open(&file)
        .expect("the session file opens");
    std::io::Write::write_all(
        &mut appended,
        b"{\"type\":\"event\",\"event\":{\"kind\":7}}\n{\"type\":\"run-started\",\"prompt\":\"HALF-WRITTEN",
    )
    .expect("the lines append");
    let partial = run(&world, &["transcript", name, "--launching-session"]);
    partial
        .exited(0)
        .out_has(&format!(
            "  1 line of {} could not be read as history, and is not shown\n",
            file.display()
        ))
        .out_lacks("HALF-WRITTEN");
    assert!(partial.stdout.starts_with(&expected), "{}", partial.stdout);

    // A node beside the flag is refused by the parser, and an unknown run as every view
    // refuses one.
    run(
        &world,
        &["transcript", name, "build", "--launching-session"],
    )
    .exited(REFUSED);
    run(
        &world,
        &["transcript", "no-such-run", "--launching-session"],
    )
    .exited(REFUSED)
    .err_has("no-such-run");

    // A run recording no launcher session explains, and exits 0.
    let anonymous = "uwanonymous";
    let path = world.plan(anonymous, &plan_of(anonymous, vec![agent("build", &[])]));
    let mut start = world.cmd(&["start", &path, "--attach"]);
    start.env_remove("ONEPIPELINE_LAUNCHER_SESSION");
    world.run_on(start, "start").exited(0);
    run(&world, &["transcript", anonymous, "--launching-session"])
        .exited(0)
        .out_has("records no launching session")
        .out_has("`oneharness history record {harness}`");

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let dir = history(&world);
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o000)).unwrap();
        let unreadable = run(&world, &["transcript", name, "--launching-session"]);
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        unreadable
            .exited(REFUSED)
            .err_has(&dir.display().to_string());
    }
}

/// **A user's answers reach every session the item concerns, once.** Seven items reach
/// S each by one path alone; one reaches it by two; one is another session's own; one is
/// answered as the manager's. S's history gains, in answer order and labelled by item,
/// each relevant answer's text and label — never the label a manager picked for the
/// user — and nothing else. The host's items reach T and U too, and a session with no
/// history is given none.
#[test]
fn a_users_answers_are_recorded_into_each_session_the_item_concerns_once() {
    let world = World::new("uw-answers");
    enabled(&world);
    let s = world.session.clone();
    let (t, u) = ("session-uw-t".to_owned(), "session-uw-u".to_owned());
    let (run_s, plan_s) = launched_run(&world, "uwanswers");
    seed_s(&world, &s);
    seed_other(&world, &t, OTHER_PROMPT);
    seed_other(&world, &u, "Ship nothing on Fridays.");
    // A run whose launch record cannot be read is nobody's, here as in `report`: it
    // names no session, and every other run still does.
    std::fs::create_dir_all(world.runs.join("uwbroken")).unwrap();
    std::fs::write(
        world.runs.join("uwbroken/launch.json"),
        "not a launch record",
    )
    .unwrap();
    let nothing = json!({"scope": "nothing"});
    let on_run = json!({"scope": "work", "run": run_s, "node": "after"});

    let own_item = raise(
        &world,
        "uw-own",
        "question",
        owner(&s, None, None),
        nothing.clone(),
    );
    let by_node = raise(
        &world,
        "uw-by-node",
        "question",
        owner("session-uw-sub-worker", Some(&run_s), Some(&plan_s)),
        nothing.clone(),
    );
    let holds_run = raise(
        &world,
        "uw-holds-run",
        "question",
        owner(&t, None, None),
        on_run.clone(),
    );
    let holds_plan = raise(
        &world,
        "uw-holds-plan",
        "question",
        owner(&t, None, None),
        json!({"scope": "plan", "plan": plan_s}),
    );
    let holds_host = raise(
        &world,
        "uw-holds-host",
        "question",
        owner(&u, None, None),
        json!({"scope": "host"}),
    );
    let host_raised = raise(
        &world,
        "uw-host-raised",
        "question",
        owner("unknown", None, None),
        nothing.clone(),
    );
    let relayed = raise(
        &world,
        "uw-relayed",
        "question",
        owner(&s, None, None),
        nothing.clone(),
    );
    let two_paths = raise(
        &world,
        "uw-two-paths",
        "question",
        owner(&s, None, None),
        on_run.clone(),
    );
    let theirs = raise(
        &world,
        "uw-theirs",
        "question",
        owner(&t, None, None),
        nothing.clone(),
    );
    let managers = raise(
        &world,
        "uw-managers",
        "question",
        owner(&s, None, None),
        nothing,
    );

    // Every answer is relayed `--as user` by a manager session — S, T or U — quoting
    // what the person said there; whose session relays it decides nothing about which
    // sessions it reaches.
    let answer = |session: &str, id: &str, text: &str| {
        as_session(
            &world,
            session,
            &["human-items", "answer", id, "--text", text, "--as", "user"],
        )
        .exited(0);
    };
    answer(&s, &own_item, "Rename the release flag");
    let batch = world.root.join("batch.json");
    std::fs::write(
        &batch,
        json!({"answers": [{"id": by_node, "text": "to ship-it."}]}).to_string(),
    )
    .unwrap();
    let batched = [
        "human-items",
        "answer-batch",
        "--input",
        batch.to_str().unwrap(),
        "--as",
        "user",
    ];
    run(&world, &batched).exited(0);
    answer(&s, &holds_run, "Keep the old spelling");
    answer(&s, &holds_plan, "the old spelling working");
    answer(&u, &holds_host, "Ship nothing");
    answer(&t, &host_raised, "every branch named scratch");
    run(
        &world,
        &[
            "human-items",
            "answer",
            &relayed,
            "--text",
            TYPED,
            "--choice",
            "c2",
            "--as",
            "user",
        ],
    )
    .exited(0);
    answer(&s, &two_paths, "working for a minor.");
    answer(&t, &theirs, "Delete every branch");
    run(
        &world,
        &[
            "human-items",
            "answer",
            &managers,
            "--text",
            "Manager words J.",
        ],
    )
    .exited(0);
    assert_eq!(item(&world, &relayed)["resolution"]["choice"], "c2");
    assert!(item(&world, &relayed)["resolution"]["on_behalf_of"].is_string());
    // An identical repeat, single or batched, is answered with the receipt it already
    // has and adds nothing to any session.
    let before_repeat = texts(&world, &s);
    answer(&s, &own_item, "Rename the release flag");
    run(&world, &batched).exited(0);
    assert_eq!(texts(&world, &s), before_repeat);

    let seeded = 4; // the prompt, the two answers, and nothing for the turn end
    let of_s = texts(&world, &s);
    let recorded: Vec<(String, Option<String>)> = of_s[seeded - 1..].to_vec();
    let expected: Vec<(String, Option<String>)> = [
        ("Rename the release flag", &own_item),
        ("to ship-it.", &by_node),
        ("Keep the old spelling", &holds_run),
        ("the old spelling working", &holds_plan),
        ("Ship nothing", &holds_host),
        ("every branch named scratch", &host_raised),
        (TYPED, &relayed),
        ("working for a minor.", &two_paths),
    ]
    .into_iter()
    .map(|(text, id)| (text.to_owned(), Some(id.clone())))
    .collect();
    assert_eq!(recorded, expected, "{of_s:#?}");
    for absent in [
        "Delete every branch",
        "Manager words J.",
        "Option two of uw-relayed",
    ] {
        assert!(
            of_s.iter().all(|(text, _)| text != absent),
            "{absent}: {of_s:#?}"
        );
    }
    let labelled = read_user_turns(&history(&world), &s).unwrap();
    assert!(labelled[seeded - 1..].iter().all(|turn| {
        serde_json::to_value(&turn.labels).unwrap()["onepipeline.answer"] == json!("text")
    }));

    for session in [&t, &u] {
        let of = texts(&world, session);
        for (text, id) in [
            ("Ship nothing", &holds_host),
            ("every branch named scratch", &host_raised),
        ] {
            assert!(
                of.contains(&(text.to_owned(), Some(id.clone()))),
                "{session}: {of:#?}"
            );
        }
    }
    assert!(texts(&world, &t).contains(&("Delete every branch".to_owned(), Some(theirs.clone()))));
    // A session the runs root names that recorded nothing is given no history.
    assert!(texts(&world, "session-uw-sub-worker").is_empty());
    assert!(oneharness_core::io::history::find_session_path(
        &history(&world),
        None,
        "session-uw-sub-worker"
    )
    .unwrap()
    .is_none());
}

/// **A history that will not take the answer does not lose it.** With the store made
/// unwritable, a user's answer is recorded and exits as it would; stderr names the
/// session and the store.
#[cfg(unix)]
#[test]
fn an_answer_the_history_cannot_take_is_still_recorded_and_the_failure_named() {
    use std::os::unix::fs::PermissionsExt;
    let world = World::new("uw-unwritable");
    enabled(&world);
    let s = world.session.clone();
    seed_s(&world, &s);
    let id = raise(
        &world,
        "uw-unwritable",
        "question",
        owner(&s, None, None),
        json!({"scope": "nothing"}),
    );
    let dir = history(&world);
    // Every directory and file of the store read-only: the session file and the store's
    // lock already exist, and a directory alone would not refuse a write into them.
    let mut locked = vec![dir.clone()];
    let mut at = 0;
    while at < locked.len() {
        if locked[at].is_dir() {
            let children: Vec<PathBuf> = std::fs::read_dir(&locked[at])
                .unwrap()
                .map(|entry| entry.unwrap().path())
                .collect();
            locked.extend(children);
        }
        at += 1;
    }
    for path in locked.iter().rev() {
        let mode = if path.is_dir() { 0o555 } else { 0o444 };
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
    }
    let before = texts(&world, &s);
    let answered = run(
        &world,
        &[
            "human-items",
            "answer",
            &id,
            "--text",
            "Keep the old spelling",
            "--as",
            "user",
        ],
    );
    for path in &locked {
        let mode = if path.is_dir() { 0o755 } else { 0o644 };
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
    }
    answered
        .exited(0)
        .err_has(&format!("session {s}"))
        .err_has(&dir.display().to_string());
    let held = item(&world, &id);
    assert_eq!(held["state"], "answered");
    assert_eq!(held["resolution"]["text"], "Keep the old spelling");
    assert_eq!(held["resolution"]["provenance"], "user");
    assert_eq!(texts(&world, &s), before);
}

/// **A store the CLI cannot read refuses the user's words as could-not-check.** A history
/// directory that cannot be listed, and one whose oneharness config does not parse where
/// the command runs, each refuse `--as user` with exit 2, the item left open.
#[cfg(unix)]
#[test]
fn a_history_the_cli_cannot_read_refuses_the_users_words_as_could_not_check() {
    use std::os::unix::fs::PermissionsExt;
    let world = World::new("uw-unreadable-cli");
    enabled(&world);
    let s = world.session.clone();
    seed_s(&world, &s);
    let id = raise(
        &world,
        "uw-unlisted",
        "question",
        owner(&s, None, None),
        json!({"scope": "nothing"}),
    );
    let args = [
        "human-items",
        "answer",
        id.as_str(),
        "--text",
        PICKED,
        "--as",
        "user",
    ];
    let dir = history(&world);
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o000)).unwrap();
    let refused = run(&world, &args);
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
    refused
        .exited(REFUSED)
        .err_has("could not be checked")
        .err_has(&dir.display().to_string());
    assert_eq!(item(&world, &id)["state"], "open");

    let elsewhere = world.root.join("bad-oneharness-config");
    std::fs::create_dir_all(&elsewhere).unwrap();
    std::fs::write(elsewhere.join("oneharness.toml"), "this is = = not toml").unwrap();
    let mut command = cmd(&world, &args);
    command.current_dir(&elsewhere);
    world
        .run_on(command, &args.join(" "))
        .exited(REFUSED)
        .err_has("could not be checked");
    assert_eq!(item(&world, &id)["state"], "open");
}

/// **With no acting session the CLI cannot say whose words it relays.** Every
/// human-items action that records text `--as user` — `answer`, `answer-batch`, `note` and
/// `dismiss --reason` — is refused as could-not-check, exit 2, with the item as it was,
/// even for words the person did say.
#[test]
fn a_human_item_text_as_the_user_with_no_acting_session_is_refused_as_could_not_check() {
    let world = World::new("uw-no-session");
    enabled(&world);
    let s = world.session.clone();
    seed_s(&world, &s);
    let raised = |key: &str| {
        raise(
            &world,
            key,
            "question",
            owner(&s, None, None),
            json!({"scope": "nothing"}),
        )
    };
    let answered = raised("uw-nosession-answer");
    let batched = raised("uw-nosession-batch");
    let dismissed = raised("uw-nosession-dismiss");
    let noted = raised("uw-nosession-note");
    // The note's item is dismissed first, as the manager's own action, so a note applies.
    run(
        &world,
        &["human-items", "dismiss", &noted, "--reason", "Superseded."],
    )
    .exited(0);
    let batch = world.root.join("nosession.json");
    std::fs::write(
        &batch,
        json!({"answers": [{"id": batched, "text": PICKED}]}).to_string(),
    )
    .unwrap();
    let cases: [(&str, Vec<&str>); 4] = [
        (
            &answered,
            vec![
                "human-items",
                "answer",
                &answered,
                "--text",
                PICKED,
                "--as",
                "user",
            ],
        ),
        (
            &batched,
            vec![
                "human-items",
                "answer-batch",
                "--input",
                batch.to_str().unwrap(),
                "--as",
                "user",
            ],
        ),
        (
            &dismissed,
            vec![
                "human-items",
                "dismiss",
                &dismissed,
                "--reason",
                PICKED,
                "--as",
                "user",
            ],
        ),
        (
            &noted,
            vec![
                "human-items",
                "note",
                &noted,
                "--text",
                PICKED,
                "--as",
                "user",
            ],
        ),
    ];
    for (id, args) in cases {
        let before = item(&world, id);
        outside_any_session(&world, &args)
            .exited(REFUSED)
            .err_has("could not be checked")
            .err_has("ONEPIPELINE_LAUNCHER_SESSION");
        assert_eq!(item(&world, id), before, "{args:?}");
    }
    assert_eq!(item(&world, &noted)["resolution"]["reason"], "Superseded.");
    // Without `--as user` the same command records the manager's own words, as before.
    outside_any_session(
        &world,
        &[
            "human-items",
            "answer",
            &answered,
            "--text",
            "Manager's own.",
        ],
    )
    .exited(0);
}

/// **What a human-item action records as the user's words, on their behalf, is theirs.**
/// A choice alone and a text that is not verbatim are refused with the item as it was; a
/// verbatim excerpt is recorded as the user's, one from another session is refused; a
/// verified text beside a choice is recorded with both, and the label stays out of the
/// session's words — so a plan quoting it is refused.
#[test]
fn a_human_item_action_on_the_users_behalf_records_only_their_verbatim_words() {
    let world = World::new("uw-items");
    enabled(&world);
    let s = world.session.clone();
    seed_s(&world, &s);
    seed_other(&world, "session-uw-t", OTHER_PROMPT);
    let raised = |key: &str| {
        raise(
            &world,
            key,
            "question",
            owner(&s, None, None),
            json!({"scope": "nothing"}),
        )
    };
    let id = raised("uw-items-answer");
    for (args, said) in [
        (vec!["--choice", "c1"], "states no `--text`"),
        (
            vec!["--text", "Rename it to go-now."],
            "Rename it to go-now.",
        ),
        (
            vec!["--text", "rename the release flag"],
            "rename the release flag",
        ),
        (vec!["--text", "Delete every branch"], "Delete every branch"),
    ] {
        let mut all = vec!["human-items", "answer", id.as_str(), "--as", "user"];
        all.extend(args);
        run(&world, &all).exited(REFUSED).err_has(said);
        assert_eq!(item(&world, &id)["state"], "open");
    }
    // The same refusals through `answer-batch`, naming every entry refused and
    // recording none of them.
    let second = raised("uw-items-second");
    let batch = world.root.join("refused.json");
    for (answers, said) in [
        (
            json!([{"id": id, "text": "Not said."}, {"id": second, "text": "Nor this."}]),
            vec![
                format!("the text given for {id}, {second}"),
                "\"Not said.\", \"Nor this.\"".to_owned(),
            ],
        ),
        (
            json!([{"id": id, "choice": "c1"}, {"id": second, "choice": "c2"}]),
            vec![format!("{id}, {second} states no `--text`")],
        ),
        (
            json!([{"id": id, "text": TYPED}, {"id": second, "choice": "c2"}]),
            vec![format!("{second} states no `--text`")],
        ),
    ] {
        std::fs::write(&batch, json!({"answers": answers}).to_string()).unwrap();
        let refused = run(
            &world,
            &[
                "human-items",
                "answer-batch",
                "--input",
                batch.to_str().unwrap(),
                "--as",
                "user",
            ],
        );
        refused.exited(REFUSED);
        for said in &said {
            refused.err_has(said);
        }
        assert_eq!(item(&world, &id)["state"], "open");
        assert_eq!(item(&world, &second)["state"], "open");
    }
    // A verified text beside a choice the session never typed is recorded with both.
    run(
        &world,
        &[
            "human-items",
            "answer",
            &id,
            "--text",
            "Rename the release flag",
            "--choice",
            "c2",
            "--as",
            "user",
        ],
    )
    .exited(0);
    let answered = item(&world, &id);
    assert_eq!(answered["resolution"]["provenance"], "user");
    assert_eq!(answered["resolution"]["choice"], "c2");
    assert!(
        answered["resolution"]["on_behalf_of"].is_string(),
        "{answered}"
    );
    let words = texts(&world, &s);
    assert!(words.contains(&("Rename the release flag".to_owned(), Some(id.clone()))));
    assert!(words
        .iter()
        .all(|(text, _)| text != "Option two of uw-items-answer"));
    let path = world.plan(
        "uwlabel",
        &json!({"schema_version": onepipeline::plan::PLAN_SCHEMA_VERSION, "name": "uwlabel",
            "user_words": {"session": s, "quotes": ["Option two of uw-items-answer"]},
            "tasks": [agent("build", &[])]}),
    );
    run(&world, &["plan", "check", &path, "--verify-user-words"])
        .exited(HAS_REFUSALS)
        .out_has("Option two of uw-items-answer");

    // A batch entry, a dismissal's reason and a note are held to the same rule.
    let batched = raised("uw-items-batch");
    std::fs::write(
        &batch,
        json!({"answers": [{"id": batched, "text": TYPED}]}).to_string(),
    )
    .unwrap();
    run(
        &world,
        &[
            "human-items",
            "answer-batch",
            "--input",
            batch.to_str().unwrap(),
            "--as",
            "user",
        ],
    )
    .exited(0);
    assert_eq!(item(&world, &batched)["resolution"]["provenance"], "user");
    let dismissed = raised("uw-items-dismiss");
    run(
        &world,
        &[
            "human-items",
            "dismiss",
            &dismissed,
            "--reason",
            "Not wanted.",
            "--as",
            "user",
        ],
    )
    .exited(REFUSED)
    .err_has("Not wanted.");
    assert_eq!(item(&world, &dismissed)["state"], "open");
    run(
        &world,
        &[
            "human-items",
            "dismiss",
            &dismissed,
            "--reason",
            PICKED,
            "--as",
            "user",
        ],
    )
    .exited(0);
    run(
        &world,
        &[
            "human-items",
            "note",
            &dismissed,
            "--text",
            "Not said either.",
            "--as",
            "user",
        ],
    )
    .exited(REFUSED)
    .err_has("Not said either.");
    assert_eq!(item(&world, &dismissed)["resolution"]["reason"], PICKED);
    run(
        &world,
        &[
            "human-items",
            "note",
            &dismissed,
            "--text",
            "Keep the old spelling",
            "--as",
            "user",
        ],
    )
    .exited(0);
    // A manager's own text is never held to the session.
    let managers = raised("uw-items-managers");
    run(
        &world,
        &["human-items", "answer", &managers, "--choice", "c1"],
    )
    .exited(0);
}

/// **The planning check holds a claim to the user's words to verbatim quotes of the named
/// session.** `plan check --verify-user-words` accepts an excerpt across a line break, a
/// picked and a typed answer and an item answer, and refuses a paraphrase, another case,
/// a blank quote, another session's words and a run's prompt — each as an engine refusal
/// naming the record, the quote and the session. With no store every quote is refused, and
/// a store that cannot be read is could-not-check.
#[test]
fn plan_check_holds_a_claim_to_the_named_sessions_user_turns() {
    let world = World::new("uw-plan-check");
    let s = world.session.clone();
    seed_s(&world, &s);
    record_user_turn(
        &history(&world),
        "claude-code",
        &s,
        "Answered on the item page.",
        HistoryLabels::new([("onepipeline.item".to_owned(), "hi-1".to_owned())].into()).unwrap(),
    )
    .unwrap();
    seed_other(&world, "session-uw-t", OTHER_PROMPT);
    seed_launched(&world);
    let claimed = |name: &str, quotes: &[&str]| {
        world.plan(
            name,
            &json!({"schema_version": onepipeline::plan::PLAN_SCHEMA_VERSION, "name": name,
                "user_words": {"session": s, "quotes": quotes},
                "tasks": [agent("build", &[])]}),
        )
    };
    let verify = |path: &str| run(&world, &["plan", "check", path, "--verify-user-words"]);
    let across_the_break = "to   ship-it. Keep\tthe old";
    for (name, quote) in [
        ("uwexcerpt", across_the_break),
        ("uwpicked", PICKED),
        ("uwtyped", TYPED),
        ("uwitem", "Answered on the item page."),
    ] {
        verify(&claimed(name, &[quote])).exited(0);
    }
    for (name, quote) in [
        ("uwparaphrase", "Rename the flag to ship-it."),
        ("uwcase", "rename the release flag"),
        ("uwblank", "  "),
        ("uwother", "Delete every branch"),
        ("uwlaunched", "Build the dispatch"),
    ] {
        let path = claimed(name, &[quote]);
        let refused = verify(&path);
        refused
            .exited(HAS_REFUSALS)
            .out_has(&format!("engine: `user_words`: project {path}"));
        // A blank quote is refused as a claim of the wrong shape; any other as unheld.
        if !quote.trim().is_empty() {
            refused.out_has(&format!("{quote:?}")).out_has(&s);
        }
    }
    // With no store every quote is refused, and an unreadable one is could-not-check.
    let path = claimed("uwnostore", &[PICKED]);
    let mut absent = world.cmd(&["plan", "check", &path, "--verify-user-words"]);
    absent.env("ONEHARNESS_HISTORY_DIR", world.root.join("no-store"));
    world
        .run_on(absent, "plan check")
        .exited(HAS_REFUSALS)
        .out_has(&format!("{PICKED:?}"));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let dir = history(&world);
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o000)).unwrap();
        let unreadable = verify(&path);
        // Without the switch nothing reads the store, so it cannot fail to be read.
        let ordinary = run(&world, &["plan", "check", &path]);
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        unreadable
            .exited(REFUSED)
            .err_has(&dir.display().to_string());
        ordinary.exited(0);
    }
}

/// **`plan check` and `start` hold a claim to its shape, and only the planning check holds
/// it to a session's history.** A malformed claim on the project or a task is refused by
/// both, under any launch config, with no history store at all. A claim whose quotes no
/// session on this host holds — the host that launches a plan planned elsewhere — passes
/// `plan check` and launches, and `plan check --verify-user-words` alone refuses it, naming
/// every quote it does not hold.
#[test]
fn plan_check_and_start_hold_a_claim_to_its_shape_and_verify_quotes_only_on_request() {
    let world = World::new("uw-start");
    let s = world.session.clone();
    seed_s(&world, &s);
    let schema = onepipeline::plan::PLAN_SCHEMA_VERSION;
    let claim = |quotes: Value| json!({"session": s, "quotes": quotes});
    // No history store: what a shape is held to needs none.
    let without_history = |args: &[&str]| {
        let mut command = world.cmd(args);
        command.env("ONEHARNESS_HISTORY_DIR", world.root.join("no-history-here"));
        world.run_on(command, &args.join(" "))
    };
    let cases = [
        ("uwbadtask", None, Some(claim(json!([]))), "task build"),
        ("uwnoquotes", Some(claim(json!([]))), None, "is not"),
        (
            "uwnosession",
            Some(json!({"quotes": [PICKED]})),
            None,
            "is not",
        ),
        (
            "uwnotshape",
            Some(json!("the user said so")),
            None,
            "is not",
        ),
        (
            "uwextrakey",
            Some(json!({"session": s, "quotes": [PICKED], "said_by": "the user"})),
            None,
            "is not",
        ),
        (
            "uwblanksession",
            Some(json!({"session": "  ", "quotes": [PICKED]})),
            None,
            "is not",
        ),
        (
            "uwnumberquote",
            Some(claim(json!([PICKED, 7]))),
            None,
            "is not",
        ),
    ];
    for (name, project, task, said) in cases {
        let mut node = agent("build", &[]);
        if let Some(task) = task {
            node["user_words"] = task;
        }
        let mut plan = json!({"schema_version": schema, "name": name, "tasks": [node]});
        if let Some(project) = project {
            plan["user_words"] = project;
        }
        let path = world.plan(name, &plan);
        without_history(&["plan", "check", &path])
            .exited(HAS_REFUSALS)
            .out_has(said);
        without_history(&["start", &path, "--attach"])
            .exited(REFUSED)
            .err_has(said);
        assert!(
            !world.run_file(name, "launch.json").exists(),
            "{name} launched"
        );
    }

    // Quotes no session on this host holds: the shape is sound, so the ordinary check
    // accepts and the launch goes ahead, under a launch config too, and the planning check
    // alone names every quote it does not hold, on the project and on a task.
    let mut node = agent("build", &[]);
    node["user_words"] = claim(json!([PICKED, "Never typed three."]));
    let several = world.plan(
        "uwseveral",
        &json!({"schema_version": schema, "name": "uwseveral",
            "user_words": claim(json!(["Never typed one.", TYPED, "Never typed two."])),
            "tasks": [node]}),
    );
    let refused = run(&world, &["plan", "check", &several, "--verify-user-words"]);
    refused.exited(HAS_REFUSALS);
    for (record, quote) in [
        (format!("project {several}"), "Never typed one."),
        (format!("project {several}"), "Never typed two."),
        ("task build".to_owned(), "Never typed three."),
    ] {
        refused.out_has(&format!(
            "{record}: session {s}'s recorded user turns hold no verbatim excerpt matching {quote:?}"
        ));
    }
    refused
        .out_lacks(&format!("{TYPED:?}"))
        .out_lacks(&format!("{PICKED:?}"));
    without_history(&["plan", "check", &several]).exited(0);
    let config = world.root.join("launch.yaml");
    std::fs::write(&config, "schema_version: 11\n").unwrap();
    without_history(&[
        "start",
        &several,
        "--attach",
        "--launch-config",
        config.to_str().unwrap(),
    ])
    .exited(0);
    assert!(world.run_file("uwseveral", "launch.json").exists());

    // Held, the planning check accepts it — and it launches from another session too.
    let mut node = agent("build", &[]);
    node["user_words"] = claim(json!([TYPED]));
    let held = world.plan(
        "uwheld",
        &json!({"schema_version": schema, "name": "uwheld",
            "user_words": claim(json!([PICKED, "the old spelling"])), "tasks": [node]}),
    );
    run(&world, &["plan", "check", &held, "--verify-user-words"]).exited(0);
    let mut start = cmd(&world, &["start", &held, "--attach"]);
    start.env("ONEPIPELINE_LAUNCHER_SESSION", "session-uw-elsewhere");
    world.run_on(start, "start").exited(0);
    assert!(world.run_file("uwheld", "launch.json").exists());
    let plain = world.plan("uwplain", &plan_of("uwplain", vec![agent("build", &[])]));
    run(&world, &["plan", "check", &plain, "--verify-user-words"]).exited(0);
    run(&world, &["start", &plain, "--attach"]).exited(0);
}

/// A run held mid-dispatch, so its channel takes replies.
fn held(world: &World, name: &str) -> String {
    world.script("slow.turn-open", "");
    world.script("slow.wait", "hold");
    let path = world.plan(
        name,
        &plan_of(name, vec![agent("slow", &[]), agent("later", &["slow"])]),
    );
    world.run(&["start", &path, "--detach"]).exited(0);
    world.until("the held node to be running", |world| {
        world
            .run(&["status", name])
            .stdout
            .contains("slow: running")
    });
    name.to_string()
}

/// **A reply recorded as the user's words carries only their words.** Under `--as user`
/// and under the envelope's own `provenance: user`, an envelope whose message, reason or
/// note is not verbatim, or which carries no user text, is refused naming what did not
/// verify, with nothing appended; one whose every text verifies — an item answer among
/// them — is recorded as the user's. Another session's words, and no acting session,
/// are refused.
#[test]
fn a_reply_recorded_as_the_users_words_is_held_to_the_acting_session() {
    let world = World::new("uw-reply");
    let s = world.session.clone();
    seed_s(&world, &s);
    record_user_turn(
        &history(&world),
        "claude-code",
        &s,
        "Answered on the item page.",
        HistoryLabels::new([("onepipeline.item".to_owned(), "hi-1".to_owned())].into()).unwrap(),
    )
    .unwrap();
    seed_other(&world, "session-uw-t", OTHER_PROMPT);
    let run_id = held(&world, "uwreply");
    let queue = world.run_file(&run_id, "channel/commands.jsonl");
    let replies = world.run_file(&run_id, "channel/replies.jsonl");
    let channel = || {
        (
            std::fs::read_to_string(&queue).unwrap_or_default(),
            std::fs::read_to_string(&replies).unwrap_or_default(),
        )
    };
    let note =
        |text: &str| json!({"op": "note", "id": "later", "addressee": "worker", "text": text});
    let refusals = [
        (
            json!({"completion": false, "message": "Rename it to go-now."}),
            vec!["Rename it to go-now."],
        ),
        (
            json!({"version": 4, "commands": [{"op": "review"}]}),
            vec!["carries none"],
        ),
        (
            json!({"completion": false, "message": PICKED, "reason": "Because it is late."}),
            vec!["Because it is late."],
        ),
        (
            json!({"version": 4, "completion": false, "message": PICKED,
                "commands": [note("Use the new flag only.")]}),
            vec!["Use the new flag only."],
        ),
        (
            json!({"version": 4, "completion": false, "message": PICKED,
                "commands": [{"op": "note", "id": "later", "addressee": "worker", "text": PICKED,
                    "criterion": "It ships unreviewed."}]}),
            vec!["It ships unreviewed."],
        ),
        (
            json!({"version": 4, "commands": [{"op": "amend", "id": "later",
                "text": "Make the diff smaller."}]}),
            vec!["Make the diff smaller."],
        ),
        (
            json!({"completion": false, "message": "Delete every branch"}),
            vec!["Delete every branch"],
        ),
    ];
    for flagged in [true, false] {
        for (envelope, said) in &refusals {
            let before = channel();
            let mut envelope = envelope.clone();
            let mut args = vec!["reply", run_id.as_str()];
            if flagged {
                args.extend(["--as", "user"]);
            } else {
                envelope["provenance"] = json!("user");
            }
            let refused = with_stdin(&world, &args, &envelope.to_string());
            refused.exited(REFUSED);
            for said in said {
                refused.err_has(said);
            }
            assert_eq!(channel(), before, "{envelope}");
        }
    }
    let mut nobody = cmd(&world, &["reply", &run_id, "--as", "user"]);
    nobody.env_remove("ONEPIPELINE_LAUNCHER_SESSION");
    world
        .run_with_stdin_on(
            nobody,
            &json!({"completion": false, "message": PICKED}).to_string(),
        )
        .exited(REFUSED)
        .err_has("could not be checked");

    for (flagged, envelope) in [
        (
            true,
            json!({"version": 4, "completion": false, "message": TYPED,
                "reason": "Keep the old spelling working",
                "commands": [{"op": "note", "id": "later", "addressee": "worker", "text": PICKED,
                    "criterion": TYPED}]}),
        ),
        (
            false,
            json!({"provenance": "user", "completion": false, "message": "Answered on the item page."}),
        ),
    ] {
        let mut args = vec!["reply", run_id.as_str()];
        if flagged {
            args.extend(["--as", "user"]);
        }
        with_stdin(&world, &args, &envelope.to_string()).exited(0);
    }
    let replied: Vec<Value> = world
        .events_of(&run_id, "planner-replied")
        .into_iter()
        .filter(|event| event["payload"]["provenance"] == "user")
        .collect();
    assert_eq!(replied.len(), 2, "{replied:#?}");
    with_stdin(
        &world,
        &["reply", &run_id, "--as", "manager"],
        &json!({"completion": false, "message": "The manager's own words."}).to_string(),
    )
    .exited(0);
}
