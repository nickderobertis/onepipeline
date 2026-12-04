//! A draft a continuing launch reworks in place because its task changed reopens the directory
//! its earlier dispatch worked in, and its worker continues the conversation it held there —
//! compacted first above the launch config's `resume_compact_above_tokens` — or starts fresh,
//! the run's record saying which and why.
//!
//! Each journey drives the compiled binary with the **real** `oneagentgraph`, `onejudge` and
//! `onevcs` linked in process, as the engine runs them; what stands in is below them, at
//! `oneharness`: the repository's own double, which answers `session context` with the size it
//! is given and answers `compact`.
//!
//! A conversation is continued only from the turn control its earlier run recorded, and
//! oneharness's turn-control socket is a unix domain socket, which Windows does not provide: there
//! the earlier run records the control unavailable, and a redone draft starts fresh saying so —
//! the designed fallback. So each journey that needs a conversation continued is
//! `#[cfg(unix)]`, and
//! `a_redone_draft_on_a_platform_with_no_turn_control_starts_fresh_saying_so` holds that
//! fallback on Windows.

// llmlint: ignore-file[e2e_not_mocked] the crate under test is the compiled binary, and the
// siblings it links run for real; only the paid harness turn is the repository's own double,
// at the process boundary the real `oneagentgraph` spawns. `harness.rs` carries the full
// rationale.

// llmlint: ignore-file[expensive_tests_stay_behind_their_own_edge] each journey runs two
// supervised conversations through the real stack over real git, which is what continuing a
// conversation in the directory it was filed under has to be proven against; what they
// exercise is `continuation`, the `lifecycle`'s in-place open, the executor's graph launch and
// the sibling's own continuation together, which any change under `src/` can move, so they
// belong to this binary for the reason `mod redo` does.

use serde_json::{json, Value};

use crate::harness::{lifecycle, plan_of, World};

/// A team world whose node-scope graph is the two-party member the shipped graph is, driven
/// through the real stack, its harness double serving turn control as the real CLI does.
fn supervised_world(name: &str) -> World {
    let world = crate::continuation::team_world(name);
    world.write_graphs();
    world.write_supervised_node_graph();
    world.script("harness.control", "serve");
    world
}

/// Author `nodes` as project `name`, one dispatch at a time.
fn author(world: &World, name: &str, nodes: Vec<Value>) -> String {
    let mut plan = plan_of(name, nodes);
    plan["concurrency"] = json!(1);
    world.plan(name, &plan)
}

/// Launch `project` attached through the real stack, waiting for run `run` to settle.
fn launch(world: &World, run: &str, project: &str, extra: &[&str]) -> crate::harness::Run {
    launch_with(world, run, project, extra, &[])
}

/// [`launch`], its command carrying `env` beside the world's own.
fn launch_with(
    world: &World,
    run: &str,
    project: &str,
    extra: &[&str],
    env: &[(&str, &str)],
) -> crate::harness::Run {
    let mut args = vec!["start", project, "--attach"];
    args.extend_from_slice(extra);
    let mut command = world.agentgraph_cmd(&args);
    for (key, value) in env {
        command.env(key, value);
    }
    let launched = world.run_on(command, "start --attach");
    assert!(
        world.run_file(run, "result.json").is_file(),
        "the run did not settle:\n{}\n{}",
        launched.stdout,
        launched.stderr
    );
    launched
}

/// A launch config setting `resume_compact_above_tokens` to `tokens`, written under a name built
/// from `tokens`' letters and digits alone, so a refused value such as `"many"` still names a
/// file Windows accepts.
fn compacting_above(world: &World, tokens: &str) -> String {
    let stem: String = tokens
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    let path = world.root.join(format!("compact-{stem}.yaml"));
    std::fs::write(
        &path,
        format!("schema_version: 17\nresume_compact_above_tokens: {tokens}\n"),
    )
    .expect("the launch config is written");
    path.to_string_lossy().into_owned()
}

/// Replace `from` with `to` in what `node`'s task asks, as a person editing the board would.
fn edit(world: &World, project: &str, node: &str, from: &str, to: &str) {
    let task = world
        .store_tasks(project)
        .into_iter()
        .find(|task| task["item"]["metadata"]["onepipeline.id"] == node)
        .unwrap_or_else(|| panic!("{project} holds no task of node {node}"));
    let body = task["item"]["content"].as_str().unwrap_or_default();
    assert!(
        body.contains(from),
        "{node}'s task does not say {from:?}: {body}"
    );
    let id = crate::harness::global(task["id"].as_str().expect("a task id"));
    let update = onetaskgraph_plugin_api::TaskUpdate {
        content: Some(body.replace(from, to)),
        ..onetaskgraph_plugin_api::TaskUpdate::default()
    };
    world
        .store_call(|engine| async move { engine.update_task(&id, &update).await })
        .unwrap_or_else(|why| panic!("the store takes the edit of {node}: {why}"));
}

/// One `oneharness` call the double recorded: its argv.
#[derive(Debug, Clone)]
struct Call(Vec<String>);

impl Call {
    fn flag(&self, name: &str) -> Option<&str> {
        self.0
            .iter()
            .position(|arg| arg == name)
            .and_then(|at| self.0.get(at + 1))
            .map(String::as_str)
    }

    /// Whether this is an agent side's turn: a `run` asked for its events.
    fn agent_turn(&self) -> bool {
        self.0.first().map(String::as_str) == Some("run") && self.0.iter().any(|a| a == "--events")
    }

    #[cfg(unix)]
    fn verb(&self) -> String {
        match self.0.first().map(String::as_str) {
            Some("session") => format!("session {}", self.0.get(1).cloned().unwrap_or_default()),
            Some(verb) => verb.to_owned(),
            None => String::new(),
        }
    }
}

/// Every `oneharness` call the double recorded from the `skip`th on, in order.
fn calls_from(world: &World, skip: usize) -> Vec<Call> {
    world
        .invocations()
        .into_iter()
        .filter(|call| call["tool"] == "oneharness")
        .skip(skip)
        .map(|call| {
            Call(
                call["args"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect(),
            )
        })
        .collect()
}

/// How many `oneharness` calls the double has recorded so far.
fn calls_so_far(world: &World) -> usize {
    calls_from(world, 0).len()
}

/// Every prompt an agent side's turn was handed, from the `skip`th agent turn on.
fn agent_prompts_from(world: &World, skip: usize) -> Vec<String> {
    world
        .invocations()
        .into_iter()
        .filter(|call| call["tool"] == "oneharness-config")
        .filter_map(|call| call["args"][0].as_str().map(str::to_owned))
        .filter(|prompt| prompt.contains("## What"))
        .skip(skip)
        .collect()
}

/// The `session-opened` `onevcs` recorded for `node` in `run`: the sibling's own payload.
fn session_opened(world: &World, run: &str, node: &str) -> Value {
    world
        .journal(run)
        .into_iter()
        .find(|event| {
            event["source"] == "vcs"
                && event["kind"] == "session-opened"
                && event["labels"]["node"] == node
                && event["payload"].get("clone").is_some()
        })
        .map(|event| event["payload"].clone())
        .unwrap_or_else(|| panic!("{node} opened no session in {run}"))
}

/// Each `conversation-continued` the graph runs of `run` relayed, its payload.
fn continued_envelopes(world: &World, run: &str) -> Vec<Value> {
    world
        .events_of(run, "conversation-continued")
        .into_iter()
        .map(|event| event["payload"].clone())
        .collect()
}

/// Each `conversation-fresh` `run` journalled, its payload.
fn fresh_events(world: &World, run: &str) -> Vec<Value> {
    world
        .events_of(run, "conversation-fresh")
        .into_iter()
        .map(|event| event["payload"].clone())
        .collect()
}

/// The settlement `node` reached in `run`: its last `node-settled`'s payload.
#[cfg(unix)]
fn settled(world: &World, run: &str, node: &str) -> Value {
    world
        .events_of(run, "node-settled")
        .into_iter()
        .rfind(|event| event["labels"]["node"] == node)
        .map(|event| event["payload"].clone())
        .unwrap_or_else(|| panic!("{node} never settled in {run}"))
}

/// What the first run left of node `a`: its worktree, and the session its agent side's
/// conversation was threaded under.
struct Earlier {
    worktree: String,
    session: String,
}

/// A world in which node `a` settled as a review draft through the real stack and its task was
/// then edited, ready to be launched again: the world, the project, what the first run left,
/// and how many harness calls and agent prompts there were before the relaunch.
fn settled_then_edited(name: &str) -> (World, String, Earlier, usize, usize) {
    settled_then_edited_with(name, &[])
}

/// [`settled_then_edited`], its first launch carrying `env`.
fn settled_then_edited_with(
    name: &str,
    env: &[(&str, &str)],
) -> (World, String, Earlier, usize, usize) {
    let world = supervised_world(name);
    world.script("harness.work", "the first pass\n");
    let project = author(&world, name, vec![lifecycle("a", &[])]);
    launch_with(&world, name, &project, &[], env).exited(0);
    let settled = crate::continuation::stored_settlements(&world, &project)["a"].clone();
    assert_eq!(settled["outcome"], "change-review-draft", "{settled}");
    let worktree = session_opened(&world, name, "a")["worktree"]
        .as_str()
        .expect("a worktree")
        .to_owned();
    let session = calls_from(&world, 0)
        .iter()
        .find(|call| call.agent_turn())
        .and_then(|call| call.flag("--session").map(str::to_owned))
        .expect("the first run's agent side named its session");
    edit(
        &world,
        &project,
        "a",
        "Users need it.",
        "Users need it today.",
    );
    world.script("harness.work", "the second pass\n");
    let calls = calls_so_far(&world);
    let prompts = agent_prompts_from(&world, 0).len();
    (
        world,
        project,
        Earlier { worktree, session },
        calls,
        prompts,
    )
}

/// What one relaunch's continuation came to.
#[cfg(unix)]
struct Relaunched {
    calls: Vec<Call>,
    prompts: Vec<String>,
    envelope: Value,
}

/// Launch the edited project again as run `run`, with `extra` arguments.
#[cfg(unix)]
fn relaunched(
    world: &World,
    project: &str,
    run: &str,
    calls: usize,
    prompts: usize,
    extra: &[&str],
) -> Relaunched {
    launch(world, run, project, extra).exited(0);
    let envelopes = continued_envelopes(world, run);
    assert_eq!(envelopes.len(), 1, "{envelopes:#?}");
    Relaunched {
        calls: calls_from(world, calls),
        prompts: agent_prompts_from(world, prompts),
        envelope: envelopes[0].clone(),
    }
}

#[cfg(unix)]
impl Relaunched {
    /// Whether `verb` ran before the relaunch's first agent turn.
    fn ran_before_the_first_turn(&self, verb: &str) -> usize {
        let first = self
            .calls
            .iter()
            .position(Call::agent_turn)
            .expect("the relaunch ran an agent turn");
        self.calls[..first]
            .iter()
            .filter(|call| call.verb() == verb)
            .count()
    }

    fn compactions(&self) -> usize {
        self.calls
            .iter()
            .filter(|call| call.verb() == "compact")
            .count()
    }

    /// The session the relaunch's first agent turn was threaded under.
    fn first_turn_session(&self) -> String {
        self.calls
            .iter()
            .find(|call| call.agent_turn())
            .and_then(|call| call.flag("--session").map(str::to_owned))
            .expect("the first agent turn named a session")
    }

    fn first_prompt(&self) -> &str {
        self.prompts.first().expect("an agent prompt")
    }
}

/// The task change section a prompt carries, after asserting it carries one.
fn carries_the_task_change(prompt: &str) {
    assert!(
        prompt.contains(onepipeline::plan::TASK_CHANGE_HEADING)
            && prompt.contains("\n+Users need it today.\n"),
        "the turn carried no task change: {prompt}"
    );
}

/// The journey part 6 exists for: the redone draft's session reopens the directory the first
/// run's dispatch worked in, reporting `reused`; its context, above the threshold, is compacted
/// once before the first turn, and that turn continues the first run's conversation carrying the
/// `## Task change`; the relayed envelope reads `compacted`; and once the run settles, the
/// reopened directory is reaped as any closed session's is.
///
/// Unix only, as every journey here that needs a conversation continued is: see the
/// module note.
#[cfg(unix)]
#[test]
fn a_redone_drafts_worker_continues_its_conversation_compacted_in_the_directory_it_worked_in() {
    let (world, project, earlier, calls, prompts) = settled_then_edited("conv-compacted");
    world.script("oneharness.context-tokens", "5000");
    let config = compacting_above(&world, "1000");
    let run = "conv-compacted-2";
    let relaunched = relaunched(
        &world,
        &project,
        run,
        calls,
        prompts,
        &["--launch-config", &config],
    );
    let opened = session_opened(&world, run, "a");
    assert_eq!(opened["worktree"], json!(earlier.worktree), "{opened}");
    assert_eq!(opened["worktree_reuse"]["outcome"], "reused", "{opened}");
    assert_eq!(relaunched.ran_before_the_first_turn("compact"), 1);
    assert_eq!(relaunched.compactions(), 1);
    assert_eq!(relaunched.first_turn_session(), earlier.session);
    carries_the_task_change(relaunched.first_prompt());
    assert_eq!(
        relaunched.envelope["status"], "compacted",
        "{}",
        relaunched.envelope
    );
    assert_eq!(relaunched.envelope["context_tokens"], 5000);
    assert!(fresh_events(&world, run).is_empty());
    assert!(
        !std::path::Path::new(&earlier.worktree).exists(),
        "the reopened directory outlived its session"
    );
}

/// Below the threshold, and again with the key unset, nothing is compacted and the
/// conversation is continued as it was.
///
/// Unix only, as every journey here that needs a conversation continued is: see the
/// module note.
#[cfg(unix)]
#[test]
fn a_conversation_below_the_threshold_or_with_no_threshold_is_continued_uncompacted() {
    for (case, tokens, config) in [("below", "500", Some("1000")), ("unset", "5000", None)] {
        let (world, project, earlier, calls, prompts) =
            settled_then_edited(&format!("conv-{case}"));
        world.script("oneharness.context-tokens", tokens);
        let config = config.map(|threshold| compacting_above(&world, threshold));
        let extra: Vec<&str> = config
            .as_deref()
            .map_or_else(Vec::new, |config| vec!["--launch-config", config]);
        let run = format!("conv-{case}-2");
        let relaunched = relaunched(&world, &project, &run, calls, prompts, &extra);
        assert_eq!(relaunched.compactions(), 0, "{case}");
        assert_eq!(
            relaunched.envelope["status"], "continued",
            "{case}: {}",
            relaunched.envelope
        );
        assert_eq!(relaunched.first_turn_session(), earlier.session, "{case}");
        carries_the_task_change(relaunched.first_prompt());
    }
}

/// The double reads no context size and the key is set: nothing is compacted, and the
/// conversation is continued with a reason saying the size could not be read.
///
/// Unix only, as every journey here that needs a conversation continued is: see the
/// module note.
#[cfg(unix)]
#[test]
fn a_conversation_whose_size_cannot_be_read_is_continued_uncompacted_saying_so() {
    let (world, project, earlier, calls, prompts) = settled_then_edited("conv-unsized");
    let config = compacting_above(&world, "1000");
    let relaunched = relaunched(
        &world,
        &project,
        "conv-unsized-2",
        calls,
        prompts,
        &["--launch-config", &config],
    );
    assert_eq!(relaunched.compactions(), 0);
    assert_eq!(
        relaunched.envelope["status"], "continued",
        "{}",
        relaunched.envelope
    );
    assert!(
        relaunched.envelope["reason"]
            .as_str()
            .is_some_and(|reason| reason.contains("could not be read")),
        "{}",
        relaunched.envelope
    );
    assert_eq!(relaunched.first_turn_session(), earlier.session);
}

/// A compaction that fails, and a conversation the double answers unresumable: the worker starts
/// a new conversation, the envelope reads `fresh` with the reason, and the first turn carries the
/// `## Task change` and the branch's net diff.
///
/// Unix only, as every journey here that needs a conversation continued is: see the
/// module note.
#[cfg(unix)]
#[test]
fn a_conversation_that_cannot_be_continued_starts_fresh_with_the_task_change_and_net_diff() {
    for case in ["compact-failed", "not-resumable"] {
        let (world, project, earlier, calls, prompts) =
            settled_then_edited(&format!("conv-{case}"));
        world.script("oneharness.context-tokens", "5000");
        let says = match case {
            "compact-failed" => {
                world.script(
                    "oneharness.compact.fail",
                    "the provider refused to summarise",
                );
                "compacting the earlier conversation failed"
            }
            _ => {
                world.script(
                    "oneharness.not-resumable",
                    "the earlier conversation's transcript is gone",
                );
                "the earlier conversation's transcript is gone"
            }
        };
        let config = compacting_above(&world, "1000");
        let run = format!("conv-{case}-2");
        let relaunched = relaunched(
            &world,
            &project,
            &run,
            calls,
            prompts,
            &["--launch-config", &config],
        );
        assert_eq!(
            relaunched.envelope["status"], "fresh",
            "{case}: {}",
            relaunched.envelope
        );
        assert!(
            relaunched.envelope["reason"]
                .as_str()
                .is_some_and(|reason| reason.contains(says)),
            "{case}: {}",
            relaunched.envelope
        );
        assert_ne!(relaunched.first_turn_session(), earlier.session, "{case}");
        carries_the_task_change(relaunched.first_prompt());
        assert!(
            relaunched
                .first_prompt()
                .contains("against its base `main`"),
            "{case}: no net diff: {}",
            relaunched.first_prompt()
        );
    }
}

/// The redone dispatch's push is refused once by the repository's own merge path, so the node is
/// dispatched again on its branch: each attempt works in the directory the first run's dispatch
/// worked in, and each attempt's first turn continues the same worker conversation — the retry's
/// holding the refused attempt's turns too.
///
/// Unix only, as every journey here that needs a conversation continued is: see the
/// module note.
#[cfg(unix)]
#[test]
fn a_retried_redone_dispatch_continues_the_same_conversation_in_the_same_directory() {
    let name = "conv-retried";
    // A team repository whose `pre-push` hook refuses one push while `refuse-once` is there.
    let world = World::new(name).with_env("ONEVCS_BRANCH_PREFIX", crate::stacked_drafts::PREFIX);
    let marker = world.root.join("refuse-once");
    let hook = format!(
        "if [ -f '{0}' ]; then rm '{0}'; exit 1; fi",
        marker.display()
    );
    world.repository("change-open", &["sh", "-c", &hook]);
    crate::draft_lifecycle::rules(&world, "change-open", "required", None);
    world.script("gh.checks", crate::draft_lifecycle::GREEN);
    world.write_graphs();
    world.write_supervised_node_graph();
    world.script("harness.control", "serve");
    world.script("harness.work", "the first pass\n");
    let project = author(&world, name, vec![lifecycle("a", &[])]);
    launch(&world, name, &project, &[]).exited(0);
    let earlier_worktree = session_opened(&world, name, "a")["worktree"]
        .as_str()
        .expect("a worktree")
        .to_owned();
    let earlier_session = calls_from(&world, 0)
        .iter()
        .find(|call| call.agent_turn())
        .and_then(|call| call.flag("--session").map(str::to_owned))
        .expect("the first run's agent side named its session");
    edit(
        &world,
        &project,
        "a",
        "Users need it.",
        "Users need it today.",
    );
    world.script("harness.work", "the second pass\n");
    let calls = calls_so_far(&world);
    std::fs::write(&marker, "").expect("the merge path refuses the next push");

    let run = format!("{name}-2");
    launch(&world, &run, &project, &[]).exited(0);
    assert!(!marker.exists(), "the merge path was never asked");
    let attempts: Vec<Call> = calls_from(&world, calls)
        .into_iter()
        .filter(Call::agent_turn)
        .collect();
    assert!(
        attempts.len() >= 2,
        "the node was not dispatched again: {attempts:#?}"
    );
    for attempt in &attempts {
        assert_eq!(
            attempt.flag("--session"),
            Some(earlier_session.as_str()),
            "{attempt:?}"
        );
        assert_eq!(
            attempt.flag("--cwd"),
            Some(earlier_worktree.as_str()),
            "{attempt:?}"
        );
    }
    let envelopes = continued_envelopes(&world, &run);
    assert!(envelopes.len() >= 2, "{envelopes:#?}");
    assert!(
        envelopes
            .iter()
            .all(|envelope| envelope["status"] == "continued"),
        "{envelopes:#?}"
    );
}

/// The redone dispatch's worker fails its turn, so the node settles `failed` and is retried by a
/// `retry` naming a replacement: the replacement reopens the directory the failed attempt worked
/// in, and its first turn continues the same worker conversation — threaded under the same
/// session, continued from the same earlier graph run, and so holding the failed attempt's turn
/// too — compacted again before that turn, its context above the launch's threshold.
///
/// Unix only, as every journey here that needs a conversation continued is: see the
/// module note.
#[cfg(unix)]
#[test]
fn a_redone_draft_retried_after_its_worker_failed_continues_the_same_conversation() {
    let name = "conv-worker-retried";
    let (world, project, earlier, calls, prompts) = settled_then_edited(name);
    world.script("oneharness.context-tokens", "5000");
    // The redone dispatch's worker turn ends without reaching its bar, once.
    world.script("harness.rejects-once", "");
    let config = compacting_above(&world, "1000");
    let run = format!("{name}-2");
    launch(&world, &run, &project, &["--launch-config", &config]);
    let failed = settled(&world, &run, "a");
    assert_eq!(failed["status"], "failed", "{failed}");
    assert_eq!(failed["outcome"], "task-failed", "{failed}");
    let attempted = session_opened(&world, &run, "a");
    assert_eq!(
        attempted["worktree"],
        json!(earlier.worktree),
        "{attempted}"
    );
    assert_eq!(
        attempted["worktree_reuse"]["outcome"], "reused",
        "{attempted}"
    );

    world
        .run_with_stdin(
            &["reply", &run],
            &json!({"version": 2, "commands": [
                {"op": "retry", "id": "a", "node": lifecycle("a-r2", &[])}
            ]})
            .to_string(),
        )
        .exited(0);
    world
        .run_on(
            world.agentgraph_cmd(&["adopt", &run]),
            "adopt the retried run",
        )
        .exited(0)
        .out_has("\"settlement\":\"complete\"");

    let retried = session_opened(&world, &run, "a-r2");
    assert_eq!(retried["worktree"], json!(earlier.worktree), "{retried}");
    assert_eq!(retried["worktree_reuse"]["outcome"], "reused", "{retried}");
    assert_eq!(retried["branch"], attempted["branch"], "{retried}");

    let since = calls_from(&world, calls);
    let turns: Vec<&Call> = since.iter().filter(|call| call.agent_turn()).collect();
    assert_eq!(
        turns.len(),
        2,
        "the failed attempt and its retry: {turns:#?}"
    );
    for turn in &turns {
        assert_eq!(
            turn.flag("--session"),
            Some(earlier.session.as_str()),
            "{turn:?}"
        );
        assert_eq!(
            turn.flag("--cwd"),
            Some(earlier.worktree.as_str()),
            "{turn:?}"
        );
    }
    // Compacted before each attempt's first turn: once before the failed one, and again before
    // the retry's, whose conversation now also holds the failed attempt's turn.
    let retry_turn = since
        .iter()
        .rposition(Call::agent_turn)
        .expect("the retry ran a turn");
    let failed_turn = since
        .iter()
        .position(Call::agent_turn)
        .expect("the failed attempt ran a turn");
    let compacted_between = since[failed_turn..retry_turn]
        .iter()
        .filter(|call| call.verb() == "compact")
        .count();
    assert_eq!(compacted_between, 1, "{since:#?}");
    assert_eq!(
        since[..failed_turn]
            .iter()
            .filter(|call| call.verb() == "compact")
            .count(),
        1,
        "{since:#?}"
    );
    let envelopes = continued_envelopes(&world, &run);
    assert_eq!(envelopes.len(), 2, "{envelopes:#?}");
    assert!(
        envelopes
            .iter()
            .all(|envelope| envelope["status"] == "compacted"
                && envelope["from_run"] == envelopes[0]["from_run"]),
        "the retry did not continue the same earlier graph run: {envelopes:#?}"
    );
    assert!(fresh_events(&world, &run).is_empty());
    // The worker's turns, the supervisor's own prompts aside.
    let prompts: Vec<String> = agent_prompts_from(&world, prompts)
        .into_iter()
        .filter(|prompt| prompt.starts_with("## What"))
        .collect();
    assert_eq!(prompts.len(), 2, "{prompts:#?}");
    carries_the_task_change(&prompts[1]);
    assert_eq!(settled(&world, &run, "a-r2")["status"], "done");
}

/// The first run's directory made unusable before the relaunch, so `onevcs` declines it: the
/// session reports `declined`, no conversation is continued, the journal's `conversation-fresh`
/// quotes `onevcs`'s reason, and the first turn starts a new conversation carrying the
/// `## Task change` and the net diff. A launch config whose threshold is not a positive whole
/// number is refused before any run exists.
#[test]
fn a_declined_directory_starts_a_fresh_conversation_quoting_onevcs() {
    // The first run's dispatch works in a slot of the identity's pool; the relaunch's pool is
    // 0, which places no session on a slot, so that directory cannot be reused.
    let (world, project, earlier, calls, prompts) =
        settled_then_edited_with("conv-declined", &[("ONEVCS_POOL", "1")]);
    let config = compacting_above(&world, "1000");
    let run = "conv-declined-2";
    launch_with(
        &world,
        run,
        &project,
        &["--launch-config", &config],
        &[("ONEVCS_POOL", "0")],
    )
    .exited(0);
    let opened = session_opened(&world, run, "a");
    assert_eq!(opened["worktree_reuse"]["outcome"], "declined", "{opened}");
    let declined = opened["worktree_reuse"]["reason"]
        .as_str()
        .expect("onevcs's reason")
        .to_owned();
    assert!(
        continued_envelopes(&world, run).is_empty(),
        "a conversation was continued"
    );
    let fresh = fresh_events(&world, run);
    assert_eq!(fresh.len(), 1, "{fresh:#?}");
    assert_eq!(fresh[0]["node"], "a");
    assert!(
        fresh[0]["reason"]
            .as_str()
            .is_some_and(|reason| reason.contains(&declined)),
        "{fresh:#?}"
    );
    let first = calls_from(&world, calls)
        .into_iter()
        .find(Call::agent_turn)
        .expect("an agent turn");
    assert_ne!(first.flag("--session"), Some(earlier.session.as_str()));
    let prompt = agent_prompts_from(&world, prompts)
        .into_iter()
        .next()
        .expect("a prompt");
    carries_the_task_change(&prompt);
    assert!(prompt.contains("against its base `main`"), "{prompt}");

    for refused in ["0", "-3", "1.5", "\"many\""] {
        let config = compacting_above(&world, refused);
        let before = std::fs::read_dir(&world.runs).map_or(0, Iterator::count);
        world
            .run_on(
                world.agentgraph_cmd(&["start", &project, "--attach", "--launch-config", &config]),
                "start",
            )
            .exited(2)
            .err_has("resume_compact_above_tokens");
        assert_eq!(
            std::fs::read_dir(&world.runs).map_or(0, Iterator::count),
            before,
            "a refused config minted a run"
        );
    }
}

/// The settling run's directory removed from the runs root before the relaunch: the
/// `## Task change` says the earlier task text is unavailable on this host and still carries the
/// net diff, no earlier directory is named and no conversation continued, the journal's
/// `conversation-fresh` names the node and why, and the relaunch otherwise proceeds.
#[test]
fn a_settling_run_not_on_this_host_reworks_in_place_with_a_fresh_conversation() {
    let (world, project, _earlier, _calls, prompts) = settled_then_edited("conv-gone");
    std::fs::remove_dir_all(world.runs.join("conv-gone")).expect("the settling run is removed");
    let config = compacting_above(&world, "1000");
    // The name the removed run held is free again, so the relaunch mints it.
    let run = "conv-gone";
    launch(&world, run, &project, &["--launch-config", &config]).exited(0);
    let opened = session_opened(&world, run, "a");
    assert!(opened.get("worktree_reuse").is_none(), "{opened}");
    assert!(continued_envelopes(&world, run).is_empty());
    let fresh = fresh_events(&world, run);
    assert_eq!(fresh.len(), 1, "{fresh:#?}");
    assert_eq!(fresh[0]["node"], "a");
    assert!(
        fresh[0]["reason"]
            .as_str()
            .is_some_and(|reason| reason.contains("is not on this host")),
        "{fresh:#?}"
    );
    let prompt = agent_prompts_from(&world, prompts)
        .into_iter()
        .next()
        .expect("a prompt");
    assert!(
        prompt.contains("The earlier task text is unavailable on this host"),
        "{prompt}"
    );
    assert!(prompt.contains("against its base `main`"), "{prompt}");
    let settled = crate::continuation::settled(&world, run, "a");
    assert!(
        settled["outcome"]
            .as_str()
            .is_some_and(|outcome| outcome.starts_with("change-review-draft")),
        "{settled}"
    );
}

/// On a platform with no turn control the earlier run recorded its worker's control unavailable,
/// so the redone draft reopens its directory but cannot continue its conversation: the relayed
/// envelope reads `fresh` quoting the unavailable control, nothing is compacted, and the worker's
/// first turn starts a new conversation carrying the `## Task change` and the net diff.
#[cfg(windows)]
#[test]
fn a_redone_draft_on_a_platform_with_no_turn_control_starts_fresh_saying_so() {
    let (world, project, earlier, calls, prompts) = settled_then_edited("conv-no-control");
    world.script("oneharness.context-tokens", "5000");
    let config = compacting_above(&world, "1000");
    let run = "conv-no-control-2";
    launch(&world, run, &project, &["--launch-config", &config]).exited(0);
    let opened = session_opened(&world, run, "a");
    assert_eq!(opened["worktree"], json!(earlier.worktree), "{opened}");
    assert_eq!(opened["worktree_reuse"]["outcome"], "reused", "{opened}");
    let envelopes = continued_envelopes(&world, run);
    assert_eq!(envelopes.len(), 1, "{envelopes:#?}");
    assert_eq!(envelopes[0]["status"], "fresh", "{envelopes:#?}");
    assert!(
        envelopes[0]["reason"]
            .as_str()
            .is_some_and(|reason| reason.contains("turn control was unavailable")),
        "{envelopes:#?}"
    );
    let since = calls_from(&world, calls);
    assert!(
        !since
            .iter()
            .any(|call| call.0.first().map(String::as_str) == Some("compact")),
        "a conversation that was not continued was compacted: {since:#?}"
    );
    let first = since
        .iter()
        .find(|call| call.agent_turn())
        .expect("an agent turn");
    assert_ne!(first.flag("--session"), Some(earlier.session.as_str()));
    let prompt = agent_prompts_from(&world, prompts)
        .into_iter()
        .next()
        .expect("a prompt");
    carries_the_task_change(&prompt);
    assert!(prompt.contains("against its base `main`"), "{prompt}");
}

/// Each graph run `run` started for `node`, in the order its envelopes first name them.
#[cfg(unix)]
fn graph_runs_of(world: &World, run: &str, node: &str) -> Vec<String> {
    let mut runs: Vec<String> = Vec::new();
    for event in world.journal(run) {
        if event["source"] == "agentgraph" && event["labels"]["node"] == node {
            if let Some(graph) = event["labels"]["run_id"].as_str() {
                if !runs.iter().any(|seen| seen == graph) {
                    runs.push(graph.to_owned());
                }
            }
        }
    }
    runs
}

/// Two independent drafts of one repository whose dispatches both worked in its one pool slot,
/// both edited: the relaunch holds one under `workspace` while the other works in the slot, both
/// then work in that slot, and each worker continues its own earlier conversation.
///
/// The ordering a release run met is forced rather than left to the host: the first draft's
/// close has handed the slot back and its settlement is held, so it is still in flight with the
/// slot reading free. That is the window in which the release run's close was still tearing
/// the slot's checkout down, the held draft was started into it, its open was refused, and it
/// settled `failed`, leaving the attached launch `unattended` with work it could still finish.
/// The held draft stays held until the first has settled.
///
/// Unix only, as every journey here that needs a conversation continued is: see the
/// module note.
#[cfg(unix)]
#[test]
fn redone_drafts_that_worked_in_one_slot_take_it_in_turn_each_continuing_its_conversation() {
    let name = "conv-slot";
    let world = supervised_world(name);
    world.script("harness.work", "the first pass\n");
    let mut plan = plan_of(name, vec![lifecycle("a", &[]), lifecycle("b", &[])]);
    plan["concurrency"] = json!(2);
    let project = world.plan(name, &plan);
    // One slot and no overflow, so both drafts work in the slot; a held node re-read each second.
    let one_slot = [
        ("ONEVCS_POOL", "1"),
        ("ONEVCS_OVERFLOW", "0"),
        ("ONEPIPELINE_WORKSPACE_POLL_SECONDS", "1"),
    ];
    launch_with(&world, name, &project, &[], &one_slot).exited(0);
    let slot = session_opened(&world, name, "a")["worktree"].clone();
    assert_eq!(
        session_opened(&world, name, "b")["worktree"],
        slot,
        "not one slot"
    );
    let earlier: Vec<String> = ["a", "b"]
        .iter()
        .map(|node| {
            graph_runs_of(&world, name, node)
                .pop()
                .expect("a graph run")
        })
        .collect();
    edit(
        &world,
        &project,
        "a",
        "Users need it.",
        "Users need it today.",
    );
    edit(
        &world,
        &project,
        "b",
        "Users need it.",
        "Users need it today.",
    );
    world.script("harness.work", "the second pass\n");

    let run = format!("{name}-2");
    // llmlint: ignore-block[tests_mirror_real_usage] the property is an order between two
    // dispatches of one driver, which no user-facing input can set. The failpoints only hold the
    // real driver in place; the launch, both sessions and every outcome asserted come from the
    // binary itself.
    let settling = crate::harness::Rendezvous::failpoint();
    let starting = crate::harness::Rendezvous::failpoint();
    let holding = crate::harness::Rendezvous::failpoint();
    let (settling_at, starting_at, holding_at) =
        (settling.address(), starting.address(), holding.address());
    let mut forced = one_slot.to_vec();
    forced.extend([
        ("ONEPIPELINE_TEST_SETTLEMENT_NODE", "a"),
        (
            "ONEPIPELINE_TEST_SETTLEMENT_BEFORE_QUEUE_GATE",
            settling_at.as_str(),
        ),
        ("ONEPIPELINE_TEST_DISPATCH_BEGIN_NODE", "b"),
        ("ONEPIPELINE_TEST_DISPATCH_BEGIN_GATE", starting_at.as_str()),
        ("ONEPIPELINE_TEST_WORKSPACE_HELD_NODE", "b"),
        ("ONEPIPELINE_TEST_WORKSPACE_HELD_GATE", holding_at.as_str()),
    ]);
    let (asked, served) = (
        std::sync::atomic::AtomicBool::new(false),
        std::sync::atomic::AtomicBool::new(true),
    );
    // Served until the scope's body ends, by its return or its panic, so a failing wait
    // fails the journey rather than leaving the scope waiting on this thread.
    struct Serving<'a>(&'a std::sync::atomic::AtomicBool);
    impl Drop for Serving<'_> {
        fn drop(&mut self) {
            self.0.store(false, std::sync::atomic::Ordering::SeqCst);
        }
    }
    let launched = std::thread::scope(|scope| {
        let launching = scope.spawn(|| launch_with(&world, &run, &project, &[], &forced));
        // Every start of `b` is handed to the journey as it comes; only the first is held.
        let (started, starts) = std::sync::mpsc::channel();
        scope.spawn(move || {
            let _ = started.send(starting.arrived());
            starting.release_the_rest();
        });
        // Every pass that holds `b` waits at its gate while the journey reads the run as that
        // pass left it: the driver writes the record alone, so nothing moves under the read.
        // Whether a hold's `node-held` is recorded at all depends on its reading differing from
        // the last one, which the host decides, so the pass itself is what the journey watches.
        scope.spawn(|| {
            let of_a = |kind: &str| {
                world
                    .events_of(&run, kind)
                    .iter()
                    .any(|event| event["labels"]["node"] == "a")
            };
            while served.load(std::sync::atomic::Ordering::SeqCst) {
                let Some(hold) = holding.arrived_now() else {
                    std::thread::sleep(std::time::Duration::from_millis(20));
                    continue;
                };
                // `a` has closed its session, handing the slot back, and has not settled.
                if of_a("session-closed") && !of_a("node-settled") {
                    asked.store(true, std::sync::atomic::Ordering::SeqCst);
                }
                hold.release();
            }
        });
        let serving = Serving(&served);
        // `a` has worked, published and closed its session, handing the slot back; its
        // settlement is not yet queued, so it is still in flight.
        let finishing = settling.arrived_within_a_step(&world, "a to finish in the slot");
        // The driver asks about `b` with `a`'s close on the record: it holds `b`, or starts it.
        let mut early = None;
        world.until(
            "the driver to ask about b with the slot handed back",
            |_| {
                early = early.take().or_else(|| starts.try_recv().ok());
                early.is_some() || asked.load(std::sync::atomic::Ordering::SeqCst)
            },
        );
        // A start here is an open into the slot `a`'s close may still be tearing down, which
        // the sibling refuses as no class marks the host's: the node settled `failed` and the
        // launch `unattended`, as a release run's did.
        let early = early.map(|start| {
            start.release();
            format!(
                "b was started while a was still finishing in the slot b reopens: {:#?}",
                world.journal(&run)
            )
        });
        finishing.release();
        // Held until `a` has settled, the first start of `b` goes then.
        if early.is_none() {
            if let Ok(start) = starts.recv() {
                start.release();
            }
        }
        let launched = launching.join();
        drop(serving);
        if let Some(early) = early {
            panic!("{early}");
        }
        launched.expect("the attached launch returns")
    });
    // llmlint: ignore-end[tests_mirror_real_usage]
    launched.exited(0).out_has("\"settlement\":\"complete\"");
    for node in ["a", "b"] {
        let settled: Vec<Value> = world
            .events_of(&run, "node-settled")
            .into_iter()
            .filter(|event| event["labels"]["node"] == node)
            .map(|event| event["payload"].clone())
            .collect();
        assert_eq!(settled.len(), 1, "{node}: {settled:#?}");
        assert_eq!(settled[0]["status"], "done", "{node}: {settled:#?}");
    }
    let held: Vec<Value> = world
        .events_of(&run, "node-held")
        .into_iter()
        .filter(|event| {
            event["payload"]["reasons"]
                .as_array()
                .is_some_and(|reasons| reasons.iter().any(|reason| reason["kind"] == "workspace"))
        })
        .collect();
    assert!(!held.is_empty(), "neither draft was held for the slot");
    for (node, from) in ["a", "b"].iter().zip(&earlier) {
        let opened = session_opened(&world, &run, node);
        assert_eq!(opened["worktree"], slot, "{node}: {opened}");
        assert_eq!(
            opened["worktree_reuse"]["outcome"], "reused",
            "{node}: {opened}"
        );
        let continued: Vec<Value> = world
            .events_of(&run, "conversation-continued")
            .into_iter()
            .filter(|event| event["labels"]["node"] == *node)
            .map(|event| event["payload"].clone())
            .collect();
        assert_eq!(continued.len(), 1, "{node}: {continued:#?}");
        assert_eq!(
            continued[0]["from_run"],
            json!(from),
            "{node}: {continued:#?}"
        );
        assert_eq!(
            continued[0]["status"], "continued",
            "{node}: {continued:#?}"
        );
    }
}

/// A run reworking a draft in place is shut down mid-turn, the session it left open is closed,
/// and it is adopted after its launch config is gone: the adoption's dispatch reopens the earlier
/// directory and continues the same earlier conversation, compacted above the threshold its
/// launch recorded, reading no launch config.
///
/// Unix only, as every journey here that needs a conversation continued is: see the
/// module note.
#[cfg(unix)]
#[test]
fn an_adopted_rework_replays_the_compaction_its_launch_recorded() {
    let (world, project, _earlier, _calls, _prompts) = settled_then_edited("conv-adopted");
    world.script("oneharness.context-tokens", "5000");
    let config = compacting_above(&world, "1000");
    world.script("turn.hold", "hold");
    let run = "conv-adopted-2";
    world
        .run_on(
            world.agentgraph_cmd(&["start", &project, "--detach", "--launch-config", &config]),
            "start --detach",
        )
        .exited(0);
    world.until("the reworked draft's turn to start", |world| {
        !continued_envelopes(world, run).is_empty()
    });
    let first = continued_envelopes(&world, run);
    assert_eq!(first[0]["status"], "compacted", "{first:#?}");
    let shutdown = world.run_on(
        world.agentgraph_cmd(&["shutdown", run, "--grace", "1"]),
        "shutdown",
    );
    assert!([0, 2].contains(&shutdown.code), "{}", shutdown.stderr);
    std::fs::remove_file(&config).expect("the launch config is removed");
    world.unscript("turn.hold");
    // The shutdown leaves the dispatch's session open for an adoption to resume, and a resumed
    // session keeps its own directory rather than reopening the earlier one; an operator closing
    // it first is what lets the adopted dispatch reopen that directory.
    let token = session_opened(&world, run, "a")["token"]
        .as_str()
        .expect("the abandoned session's token")
        .to_owned();
    let closed = world
        .cmd_on(
            &crate::harness::onevcs_binary(),
            &["session", "close", &token],
        )
        .output()
        .expect("onevcs runs");
    assert!(
        closed.status.success(),
        "{}",
        String::from_utf8_lossy(&closed.stderr)
    );

    world
        .run_on(world.agentgraph_cmd(&["adopt", run, "--attach"]), "adopt")
        .exited(0);
    assert_eq!(
        world.run_json(run, "launch.json")["resume_compact_above_tokens"],
        1000
    );
    let envelopes = continued_envelopes(&world, run);
    assert!(
        envelopes.len() >= 2,
        "the adoption continued nothing: {envelopes:#?}"
    );
    let adopted = envelopes.last().expect("the adoption's envelope");
    assert_eq!(adopted["status"], "compacted", "{envelopes:#?}");
    assert_eq!(adopted["from_run"], first[0]["from_run"], "{envelopes:#?}");
}
