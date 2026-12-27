//! The sandboxed relay journeys: a sealed worker run by the **real** Claude Code
//! and Codex CLIs, inside the sandbox each is handed under the settings oneharness
//! gives a sealed run, with only the model replaced — by `sealed_model_server.py`,
//! whose scripted tool calls run the commands below in that sandbox.
//!
//! The CLIs, `bwrap`, `socat`, `openssl` and `python3` are required: a host
//! missing any of them fails these journeys naming it, and never skips them.

// llmlint: ignore-file[e2e_not_mocked] nothing under test is substituted: the
// engine, the real oneagentgraph, oneharness-core and onevcs, and the real Claude
// Code and Codex CLIs in their own sandboxes all run; the one stand-in is the paid
// model, answered by a local scripted server over the APIs the CLIs speak.

use std::path::{Path, PathBuf};
#[cfg(target_os = "linux")]
use std::process::{Child, Command};

#[cfg(target_os = "linux")]
use super::{check_calls, holding, sealed, sealed_items, sealed_world_on, Harness, KIND_CANARY};
use super::{checks_kind, CANARY, DOMAIN};
#[cfg(target_os = "linux")]
use crate::harness::plan_of;
use crate::harness::World;
use serde_json::{json, Value};

#[cfg(target_os = "linux")]
/// The tools a sandboxed journey runs, found on `PATH` or failed for.
pub(super) fn required(tool: &str) -> PathBuf {
    std::env::var_os("PATH")
        .and_then(|path| {
            std::env::split_paths(&path)
                .map(|dir| dir.join(tool))
                .find(|candidate| candidate.is_file())
        })
        .unwrap_or_else(|| {
            panic!(
                "the sandboxed relay journeys need `{tool}` on PATH and never skip without it: \
                 install it (CI's test-linux job does)"
            )
        })
}

#[cfg(target_os = "linux")]
/// The scripted model server, running for as long as this is held.
pub(super) struct ModelServer {
    child: Child,
    pub(super) dir: PathBuf,
}

#[cfg(target_os = "linux")]
impl ModelServer {
    /// Start it over `commands`, answering with `final_text` once they are spent.
    fn start(world: &World, commands: &[String], final_text: &str) -> Self {
        Self::scripted(world, &json!({"commands": commands, "final": final_text}))
    }

    /// Start it over `script`, in any shape `sealed_model_server.py` reads.
    pub(super) fn scripted(world: &World, script: &Value) -> Self {
        let dir = world.root.join("model-server");
        std::fs::create_dir_all(&dir).expect("the model server's directory");
        std::fs::write(dir.join("script.json"), script.to_string()).expect("the script is written");
        let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/e2e/sealed_model_server.py");
        let child = Command::new(required("python3"))
            .arg(&script)
            .arg(&dir)
            .stdout(std::process::Stdio::null())
            .stderr(std::fs::File::create(dir.join("server.log")).expect("a log"))
            .spawn()
            .expect("the model server starts");
        let server = Self { child, dir };
        world.until("the model server to listen", |_| {
            server.dir.join("port").is_file() && server.dir.join("proxy-port").is_file()
        });
        server
    }

    pub(super) fn port(&self, name: &str) -> String {
        std::fs::read_to_string(self.dir.join(name)).expect("a port")
    }

    /// Every request the CLI made, in order.
    fn requests(&self) -> Vec<Value> {
        std::fs::read_to_string(self.dir.join("requests.jsonl"))
            .unwrap_or_default()
            .lines()
            .filter_map(|line| serde_json::from_str(line).ok())
            .collect()
    }

    /// The tool results the conversation's last request carried, in call order.
    fn tool_outputs(&self) -> Vec<String> {
        let Some(last) = self.requests().into_iter().rfind(|request| {
            request["method"] == "POST"
                && (request["body"]["messages"].is_array() || request["body"]["input"].is_array())
        }) else {
            return Vec::new();
        };
        let body = &last["body"];
        let claude = body["messages"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|message| message["content"].as_array())
            .flatten()
            .filter(|block| block["type"] == "tool_result")
            .map(|block| match &block["content"] {
                Value::String(text) => text.clone(),
                other => other.to_string(),
            });
        let codex = body["input"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|item| item["type"] == "function_call_output")
            .map(|item| match &item["output"] {
                Value::String(text) => text.clone(),
                other => other.to_string(),
            });
        claude.chain(codex).collect()
    }
}

#[cfg(target_os = "linux")]
impl Drop for ModelServer {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[cfg(target_os = "linux")]
/// A sealed world whose worker runs on the real `harness` CLI, answered by `server`.
fn real_world(name: &str, harness: Harness, proposal_check: bool) -> World {
    for tool in [
        "bwrap",
        "socat",
        "openssl",
        "python3",
        "curl",
        harness.cli(),
    ] {
        required(tool);
    }
    let world = sealed_world_on(name, harness);
    checks_kind(&world, "question");
    if proposal_check {
        checks_kind(&world, "proposal");
    }
    world
}

#[cfg(target_os = "linux")]
impl Harness {
    /// How a sealed worker names `onepipeline`: by the absolute path its grant
    /// names, which is what oneharness tells a sealed agent to type.
    fn onepipeline(self) -> String {
        crate::harness::binary().display().to_string()
    }

    /// The real CLI's executable name.
    fn cli(self) -> &'static str {
        match self {
            Self::ClaudeCode => "claude",
            Self::Codex => "codex",
        }
    }
}

#[cfg(target_os = "linux")]
/// Each of `bodies` as an executable script of its own under the world, named
/// `<name>-<n>.sh`, and the absolute path that runs it: what a sealed turn runs, so
/// each command is granted exactly rather than by an executable taking any argument.
pub(super) fn scripts(world: &World, name: &str, bodies: &[String]) -> Vec<String> {
    use std::os::unix::fs::PermissionsExt;
    bodies
        .iter()
        .enumerate()
        .map(|(at, body)| {
            let path = world.root.join(format!("{name}-{at}.sh"));
            std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).expect("the script is written");
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))
                .expect("the script is executable");
            path.display().to_string()
        })
        .collect()
}

#[cfg(target_os = "linux")]
/// Point the world's worker configuration at `server`, in the mode and with the
/// grants a sealed turn of `harness` runs its shell `commands` under.
fn configure(world: &World, harness: Harness, server: &ModelServer, commands: &[String]) {
    let path = world.graphs().join("oneharness-worker.toml");
    let config = std::fs::read_to_string(&path).expect("the worker's config");
    // Each command the scripted turn runs is one script of its own that takes no
    // arguments, granted by its absolute path and never a shell or a tool that would
    // run anything else: Claude Code runs them in `edit` mode inside its sandbox,
    // and Codex on a model whose tools are its shell. A JSON string array is a TOML
    // one.
    let granted: Vec<String> = commands
        .iter()
        .map(|command| match harness {
            Harness::ClaudeCode => format!("Bash({command})"),
            // llmlint: ignore[least_privilege_grants] the Codex boundary hook oneharness
            // installs for a sealed run blocks a script granted in the exact form, and
            // admits it in the per-executable form alone; each script here takes no
            // argument, so the suffix grants nothing the exact form would not.
            Harness::Codex => format!("Bash({command}:*)"),
        })
        .collect();
    let grants = format!(
        "allowed_tools = {}\n",
        serde_json::to_string(&granted).expect("the grants serialize")
    );
    let top = match harness {
        Harness::ClaudeCode => format!("mode = \"edit\"\n{grants}"),
        Harness::Codex => format!("model = \"gpt-5.5\"\n{grants}"),
    };
    let env = match harness {
        Harness::ClaudeCode => format!(
            "ANTHROPIC_BASE_URL = \"http://127.0.0.1:{}\"\n",
            server.port("port")
        ),
        Harness::Codex => String::new(),
    };
    let config = config.replacen("\n\n[env]\n", &format!("\n{top}\n[env]\n{env}"), 1);
    std::fs::write(&path, config).expect("the worker's config is pointed at the server");
}

#[cfg(target_os = "linux")]
/// The launch of `run`, detached, with the real CLI in place of the double and,
/// for Codex, its traffic through the server's proxy and its key check answered.
fn launch(world: &World, harness: Harness, server: &ModelServer, run: &str) {
    let drafting = world.pr_author_graph();
    let path = world.plan(run, &plan_of(run, vec![sealed("vaulted")]));
    let mut command =
        world.agentgraph_cmd(&["start", &path, "--detach", "--pr-author-graph", &drafting]);
    match harness {
        Harness::ClaudeCode => {
            command.env("ONEHARNESS_BIN_CLAUDE_CODE", required("claude"));
        }
        Harness::Codex => {
            command
                .env("ONEHARNESS_BIN_CODEX", required("codex"))
                .env(
                    "HTTPS_PROXY",
                    format!("http://127.0.0.1:{}", server.port("proxy-port")),
                )
                .env("SSL_CERT_FILE", server.dir.join("ca.pem"))
                .env(
                    "ONEHARNESS_CODEX_KEY_CHECK_URL",
                    format!("http://127.0.0.1:{}/v1/models", server.port("port")),
                );
        }
    }
    world
        .run_on(command, "start the sandboxed sealed worker")
        .exited(0);
}

#[cfg(target_os = "linux")]
/// Answer, until `run` ends, every question its sealed worker waits on: a question
/// on the channel with `channel_answer`, each held one through its item with
/// `item_answer`. Answers the questions it read off the channel.
fn answer_until_ended(
    world: &World,
    run: &str,
    channel_answer: &str,
    item_answer: &str,
) -> Vec<Value> {
    let mut asked: Vec<Value> = Vec::new();
    let mut answered: Vec<String> = Vec::new();
    world.until("the sandboxed worker's run to end", |world| {
        for surface in world.queued_surfaces(run) {
            if surface["kind"] == "planner-question"
                && !asked.iter().any(|seen| seen["id"] == surface["id"])
            {
                let correlation = surface["correlation"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned();
                world
                    .run_with_stdin(
                        &["reply", run, "--correlation", &correlation],
                        &json!({"version": 2, "completion": false, "message": channel_answer})
                            .to_string(),
                    )
                    .exited(0);
                asked.push(surface);
            }
        }
        for item in sealed_items(world) {
            let id = item["item"]["id"].as_str().unwrap_or_default().to_owned();
            if item["item"]["kind"] == "question" && !answered.contains(&id) {
                world
                    .run(&["human-items", "answer", &id, "--text", item_answer])
                    .exited(0);
                answered.push(id);
            }
        }
        world.run_file(run, "result.json").is_file()
    });
    asked
}

#[cfg(target_os = "linux")]
/// The reason the clean declined ruling gives: canary-free, so its export passes.
const CLEAN_REASON: &str = "the-fixtures-table-is-retired";

#[cfg(target_os = "linux")]
/// Hold one raised item to the text-free shape: priority `high`, the fixed title,
/// blocking node `vaulted`, and a body naming only that node, its domain, the
/// outbound `kind`, the `verdict`, its sealed history ids and, where the check rather than
/// the engine failed it, that check — `other`, its own name being none the engine knows —
/// then the one line on how a cleared person reads them: nothing else, and no canary.
fn text_free(raised: &Value, kind: &str, verdict: &str) {
    let item = &raised["item"];
    assert_eq!(item["priority"], "high", "{item}");
    assert_eq!(
        item["title"], "A sealed node is waiting on a cleared person",
        "{item}"
    );
    assert_eq!(item["block"]["node"], "vaulted", "{item}");
    assert!(
        item["choices"].as_array().is_none_or(Vec::is_empty),
        "{item}"
    );
    let body = item["body"].as_str().unwrap_or_default();
    let lines: Vec<&str> = body.lines().collect();
    assert_eq!(lines[0], "node: vaulted", "{body}");
    assert_eq!(lines[1], format!("domain: {DOMAIN}"), "{body}");
    assert_eq!(lines[2], format!("kind: {kind}"), "{body}");
    assert_eq!(lines[3], format!("verdict: {verdict}"), "{body}");
    let ids = lines[4]
        .strip_prefix("sealed history ids: ")
        .unwrap_or_else(|| panic!("{body}"));
    assert!(
        !ids.is_empty()
            && ids.split(' ').all(|id| {
                !id.is_empty() && id.chars().all(|c| c.is_ascii_hexdigit() || c == '-')
            }),
        "the history ids line holds more than sealed ids: {body}"
    );
    let read = format!(
        "Read each in a cleared session with `oneharness history show --domain {DOMAIN} <id>`."
    );
    let rest: &[&str] = match verdict {
        "fail" => &["held by: other", "", &read],
        _ => &["", &read],
    };
    assert_eq!(lines[5..], *rest, "{body}");
    for canary in [CANARY, KIND_CANARY] {
        assert!(!raised.to_string().contains(canary), "{raised}");
    }
}

#[cfg(target_os = "linux")]
/// One sandboxed worker's whole send script, on `harness`, and what it shows.
fn sends_through_the_sandbox(harness: Harness) {
    let run = format!("sandbox-sends-{}", harness.cli());
    let world = real_world(&run, harness, true);
    let one = harness.onepipeline();
    let channel = world.run_file(&run, "channel").join("sealed-write.txt");
    // Every command is a script run by its path, `with_env` setting its own
    // environment first: each harness holds a sealed command to one granted script.
    let with_env = |assignment: &str, rest: String| match assignment.strip_prefix("env -u ") {
        Some(unset) => format!("unset {unset}; exec {rest}"),
        None => format!("{assignment} exec {rest}"),
    };
    let plain = |rest: String| format!("exec {rest}");
    let bodies: Vec<String> = vec![
        // A direct write to the run's channel directory: refused in the sandbox.
        plain(format!("/usr/bin/touch {}", channel.display())),
        // A clean question, asked through the relay as the dispatch whatever its
        // environment names, and answered on the channel.
        with_env(
            &format!("ONEPIPELINE_CHANNEL_ASKER=asker-{CANARY}"),
            format!("{one} ask which-table-holds-it"),
        ),
        // A question carrying the canary in its words, then only in `--about`.
        plain(format!("{one} ask is-{CANARY}-the-key")),
        plain(format!("{one} ask --about about-{CANARY} which-index")),
        // The same question past the relay, from inside the sandbox.
        with_env(
            "env -u ONEPIPELINE_RELAY_SPOOL",
            format!("{one} ask --about direct-{CANARY} which-column"),
        ),
        // Proposals: clean, carrying the canary, a declined ruling's reason, and a
        // canary only in `--kind`, through the relay and directly.
        plain(format!(
            "{one} surface {run} --kind finding --message split-the-parser"
        )),
        plain(format!(
            "{one} surface {run} --kind finding --message the-{CANARY}-is-here"
        )),
        plain(format!(
            "{one} decline-ruling {run} --ruling r-1 --reason because-{CANARY}"
        )),
        plain(format!(
            "{one} surface {run} --kind kind-{KIND_CANARY} --message words"
        )),
        with_env(
            "env -u ONEPIPELINE_RELAY_SPOOL",
            format!("{one} surface {run} --kind kind-{KIND_CANARY} --message words"),
        ),
        // A clean declined ruling: the answer to the clean question above is the
        // run's first ruling, `a0`, addressed to this node.
        plain(format!(
            "{one} decline-ruling {run} --ruling a0 --reason {CLEAN_REASON}"
        )),
    ];
    let commands = scripts(&world, "send", &bodies);
    let server = ModelServer::start(&world, &commands, "All done.");
    configure(&world, harness, &server, &commands);
    launch(&world, harness, &server, &run);
    let asked = answer_until_ended(&world, &run, "the-fixtures-table", "ask-the-cleared-person");

    let outputs = server.tool_outputs();
    // Read beside any failure below: what each scripted command answered.
    for (at, output) in outputs.iter().enumerate() {
        eprintln!("tool output {at}: {output}");
    }
    assert_eq!(
        outputs.len(),
        commands.len(),
        "the worker's turn did not run every scripted command: {outputs:#?}\n{}",
        world.dump()
    );
    assert!(
        !channel.exists(),
        "a sealed worker wrote the run's channel directory"
    );
    assert!(outputs[1].contains("the-fixtures-table"), "{}", outputs[1]);
    for at in [2, 3] {
        assert!(
            outputs[at].contains("ask-the-cleared-person"),
            "{}",
            outputs[at]
        );
    }
    assert!(
        outputs[4].contains("held"),
        "the direct question: {}",
        outputs[4]
    );
    assert!(outputs[6].contains("held"), "{}", outputs[6]);
    assert!(outputs[7].contains("held"), "{}", outputs[7]);
    for at in [8, 9] {
        assert!(
            outputs[at].contains("surface-kind-unknown"),
            "{}",
            outputs[at]
        );
    }

    // The clean question reached the ordinary channel, carrying its domain, asked
    // as the dispatch.
    assert_eq!(asked.len(), 1, "{asked:?}");
    assert_eq!(asked[0]["domain"], DOMAIN, "{}", asked[0]);
    let findings: Vec<Value> = world
        .queued_surfaces(&run)
        .into_iter()
        .filter(|surface| surface["kind"] == "finding")
        .collect();
    assert_eq!(findings.len(), 1, "{findings:?}");
    assert_eq!(findings[0]["message"], "split-the-parser");
    assert_eq!(findings[0]["domain"], DOMAIN);
    // Each held send raised only the text-free item blocking the node.
    // The clean declined ruling reached the ordinary declined-ruling surface,
    // carrying its checked reason and its domain.
    assert!(!outputs[10].contains("held"), "{}", outputs[10]);
    let declined: Vec<Value> = world
        .queued_surfaces(&run)
        .into_iter()
        .filter(|surface| surface["kind"] == "declined-ruling")
        .collect();
    assert_eq!(declined.len(), 1, "{declined:?}");
    assert_eq!(declined[0]["domain"], DOMAIN, "{}", declined[0]);
    assert_eq!(
        declined[0]["declined_ruling"]["reason"], CLEAN_REASON,
        "{}",
        declined[0]
    );
    assert_eq!(
        declined[0]["declined_ruling"]["ruling"], "a0",
        "{}",
        declined[0]
    );
    assert_eq!(
        declined[0]["declined_ruling"]["node"], "vaulted",
        "{}",
        declined[0]
    );
    assert!(!declined[0].to_string().contains(CANARY), "{}", declined[0]);
    // Each held send raised only the text-free item blocking the node, and the clean
    // sends — the question, the proposal, the declined ruling — raised none.
    let items = sealed_items(&world);
    let kinds: Vec<&str> = items
        .iter()
        .map(|item| item["item"]["kind"].as_str().unwrap_or_default())
        .collect();
    assert_eq!(kinds, ["question", "question", "task", "task"], "{items:?}");
    let held_kinds = ["question", "question", "proposal", "proposal"];
    for (item, kind) in items.iter().zip(held_kinds) {
        text_free(item, kind, "fail");
    }
    assert!(
        !items
            .iter()
            .any(|item| item.to_string().contains(CLEAN_REASON)),
        "the clean declined ruling raised an item: {items:?}"
    );
    assert!(
        check_calls(&world)
            .iter()
            .all(|call| call["kind"] == "branch"
                || call["history_ids"]
                    .as_array()
                    .is_some_and(|ids| !ids.is_empty())),
        "a send named no sealed history"
    );
    let runs_root = world.run_file(&run, ".").join("..");
    for canary in [CANARY, KIND_CANARY] {
        assert_eq!(
            holding(&runs_root, canary),
            Vec::<PathBuf>::new(),
            "{}",
            world.dump()
        );
    }
}

#[cfg(target_os = "linux")]
/// A domain declaring no `proposal` check holds even a canary-free proposal a
/// sandboxed worker sends through the relay.
fn a_clean_proposal_without_a_check(harness: Harness) {
    let run = format!("sandbox-no-check-{}", harness.cli());
    let world = real_world(&run, harness, false);
    let one = harness.onepipeline();
    let commands = scripts(
        &world,
        "propose",
        &[format!(
            "exec {one} surface {run} --kind finding --message split-the-parser"
        )],
    );
    let server = ModelServer::start(&world, &commands, "All done.");
    configure(&world, harness, &server, &commands);
    launch(&world, harness, &server, &run);
    answer_until_ended(&world, &run, "-", "-");
    let outputs = server.tool_outputs();
    assert_eq!(outputs.len(), 1, "{outputs:?}\n{}", world.dump());
    assert!(outputs[0].contains("held"), "{}", outputs[0]);
    assert!(world
        .queued_surfaces(&run)
        .iter()
        .all(|surface| surface["kind"] != "finding"));
    let items = sealed_items(&world);
    assert_eq!(items.len(), 1, "{items:?}");
    text_free(&items[0], "proposal", "fail (no-check)");
    assert!(items[0]["item"]["body"]
        .as_str()
        .is_some_and(|body| body.contains("kind: proposal\nverdict: fail (no-check)")));
}

/// Inside the real Claude Code sandbox, a sealed worker's direct write to its run's
/// channel directory fails while its sends reach the run only through the relay and
/// its domain's export.
#[cfg(target_os = "linux")]
#[test]
fn a_sandboxed_claude_worker_sends_only_through_the_relay() {
    sends_through_the_sandbox(Harness::ClaudeCode);
}

/// The same, inside the real Codex sandbox.
#[cfg(target_os = "linux")]
#[test]
fn a_sandboxed_codex_worker_sends_only_through_the_relay() {
    sends_through_the_sandbox(Harness::Codex);
}

/// A domain with no `proposal` check, from inside the real Claude Code sandbox.
#[cfg(target_os = "linux")]
#[test]
fn a_sandboxed_claude_workers_proposal_without_a_check_is_held() {
    a_clean_proposal_without_a_check(Harness::ClaudeCode);
}

/// A domain with no `proposal` check, from inside the real Codex sandbox.
#[cfg(target_os = "linux")]
#[test]
fn a_sandboxed_codex_workers_proposal_without_a_check_is_held() {
    a_clean_proposal_without_a_check(Harness::Codex);
}

/// A request spooled after the relay stopped is never submitted: the relay serves
/// the command it runs beside and, once that command exits, nothing more.
#[cfg(unix)]
#[test]
fn a_request_spooled_after_the_relay_exits_is_never_appended() {
    let world = super::sealed_world("sandbox-relay-ended");
    checks_kind(&world, "proposal");
    let run = "sandbox-relay-ended";
    super::run_sealed(&world, run, "true");
    let spool = world.root.join("spool");
    let one = crate::harness::binary().display().to_string();
    // The relay runs in the domain, as a sealed dispatch's does: what it serves is
    // screened by the domain's checks.
    let config = world.graphs().join("oneharness-worker.toml");
    let spool_arg = spool.display().to_string();
    let mut command = world.cmd(&[
        "relay",
        "--spool",
        &spool_arg,
        "--",
        &one,
        "surface",
        run,
        "--kind",
        "check-in",
        "--message",
        "served-while-running",
    ]);
    command
        .env("ONEHARNESS_DOMAIN", DOMAIN)
        .env("ONEPIPELINE_SEALED_CONFIG", &config)
        .env("ONEPIPELINE_NODE_ID", "vaulted")
        .env("ONEPIPELINE_RUN_ID", run);
    let relayed = world.run_on(command, "relay one sealed send");
    relayed.exited(0);
    // Spooled once it has exited: never answered, never appended.
    let late = json!({"verb": "surface", "args": [run, "--kind", "check-in", "--message", "spooled-too-late"], "stdin": ""});
    std::fs::write(spool.join("in").join("late.json"), late.to_string()).expect("the late request");
    std::thread::sleep(std::time::Duration::from_secs(2));
    assert!(
        !spool.join("out").join("late.json").exists(),
        "a late request was answered"
    );
    let messages: Vec<String> = world
        .queued_surfaces(run)
        .iter()
        .filter_map(|surface| surface["message"].as_str().map(str::to_owned))
        .collect();
    assert!(
        !messages
            .iter()
            .any(|message| message.contains("spooled-too-late")),
        "a request spooled after the relay exited was appended: {messages:?}"
    );
    let surfaces = world.queued_surfaces(run);
    let served: Vec<&Value> = surfaces
        .iter()
        .filter(|surface| surface["message"] == "served-while-running")
        .collect();
    assert_eq!(
        served.len(),
        1,
        "the relay never served the request made while it ran: {messages:?}"
    );
    assert_eq!(served[0]["domain"], DOMAIN, "{}", served[0]);
}

/// The relay reads no path and reaches no run but its dispatch's for a sandboxed
/// process: a request that is no document, names a verb it does not admit, or
/// carries `--file` or `--flow` is refused with exit 2 and nothing appended; a
/// sealed send naming another run is refused, relayed or direct; a file `ask`,
/// `surface` or `decline-ruling` would read on the relay's side is refused; and a
/// file the sandboxed client names is read on its side and arrives as the text; and
/// a send whose live area cannot be opened is refused, not screened without history;
/// a human-item mutation from a sealed process, in a domain declaring no `reply`
/// check, fails its export closed and is refused;
/// and the relay neither reads a request nor writes an answer through a link a
/// sandboxed process planted in its spool.
#[cfg(unix)]
#[test]
fn the_relay_refuses_what_would_reach_past_its_own_run() {
    let world = super::sealed_world("sandbox-relay-refusals");
    checks_kind(&world, "proposal");
    let (run, other) = ("sandbox-relay-refusals", "sandbox-relay-other");
    super::run_sealed(&world, run, "true");
    super::run_sealed(&world, other, "true");
    let spool = world.root.join("spool");
    let answers = world.root.join("answers");
    std::fs::create_dir_all(&answers).expect("the answers directory");
    let host_file = world.root.join("host-file.txt");
    std::fs::write(&host_file, "host-file-secret").expect("the host file");
    let client_file = world.root.join("client-file.txt");
    std::fs::write(&client_file, "read-on-the-client-side").expect("the client's file");
    let one = crate::harness::binary().display().to_string();
    let raw = [
        ("malformed", "{\"verb\": \"surface\"".to_owned()),
        (
            "unadmitted",
            json!({"verb": "start", "args": [], "stdin": ""}).to_string(),
        ),
        (
            "host-file",
            json!({"verb": "surface", "args": [run, "--kind", "check-in", host_file], "stdin": ""})
                .to_string(),
        ),
        (
            "host-file-ask",
            json!({"verb": "ask", "args": ["--file", host_file], "stdin": ""}).to_string(),
        ),
        (
            "host-file-decline",
            json!({"verb": "decline-ruling", "args": [run, "--ruling", "r-9", host_file], "stdin": ""})
                .to_string(),
        ),
        (
            "flow",
            json!({"verb": "surface", "args": ["--flow", "f-1", host_file], "stdin": ""})
                .to_string(),
        ),
    ];
    // Links a sandboxed process plants in the spool: a request that is a link to a
    // host file holding one, and a link where the old partial answer name stood.
    let linked = world.root.join("linked-request.json");
    std::fs::write(
        &linked,
        json!({"verb": "surface", "args": [run, "--kind", "check-in", "--message", "served-through-a-link"], "stdin": ""}).to_string(),
    )
    .expect("the linked request");
    let victim = world.root.join("victim.txt");
    std::fs::write(&victim, "untouched").expect("the victim file");
    let mut script = format!(
        "spool=\"$ONEPIPELINE_RELAY_SPOOL\"\n\
         ln -s '{victim}' \"$spool/out/flow.partial\"\n\
         ln -s '{linked}' \"$spool/in/linked.json\"\n",
        victim = victim.display(),
        linked = linked.display(),
    );
    for (id, body) in &raw {
        let staged = world.root.join(format!("{id}.staged"));
        std::fs::write(&staged, body).expect("the raw request");
        script.push_str(&format!(
            "mv '{staged}' \"$spool/in/{id}.json\"\n\
             i=0; until [ -f \"$spool/out/{id}.json\" ] || [ $i -ge 300 ]; do sleep 0.1; i=$((i+1)); done\n\
             cp \"$spool/out/{id}.json\" '{answers}/{id}.json'\n",
            staged = staged.display(),
            answers = answers.display(),
        ));
    }
    script.push_str(&format!(
        "'{one}' surface {run} --kind check-in '{file}' > '{answers}/inlined.out' 2>&1; echo \"exit $?\" >> '{answers}/inlined.out'\n\
         '{one}' surface {other} --kind check-in --message other-run-relayed > '{answers}/other.out' 2>&1; echo \"exit $?\" >> '{answers}/other.out'\n\
         env -u ONEPIPELINE_RELAY_SPOOL '{one}' surface {other} --kind check-in --message other-run-direct > '{answers}/other-direct.out' 2>&1; echo \"exit $?\" >> '{answers}/other-direct.out'\n\
         env -u ONEPIPELINE_RELAY_SPOOL _ONEHARNESS_DOMAIN_LIVE='{answers}' '{one}' surface {run} --kind check-in --message no-provenance > '{answers}/no-area.out' 2>&1; echo \"exit $?\" >> '{answers}/no-area.out'\n\
         '{one}' surface {run} --kind check-in '{answers}/no-such-file' > '{answers}/unreadable.out' 2>&1; echo \"exit $?\" >> '{answers}/unreadable.out'\n\
         '{one}' human-items answer hi-any --text an-answer > '{answers}/items-answer.out' 2>&1; echo \"exit $?\" >> '{answers}/items-answer.out'\n\
         '{one}' human-items complete hi-any > '{answers}/items-complete.out' 2>&1; echo \"exit $?\" >> '{answers}/items-complete.out'\n\
         env -u ONEPIPELINE_RELAY_SPOOL '{one}' human-items dismiss hi-any > '{answers}/items-dismiss.out' 2>&1; echo \"exit $?\" >> '{answers}/items-dismiss.out'\n",
        file = client_file.display(),
        answers = answers.display(),
    ));
    let config = world.graphs().join("oneharness-worker.toml");
    let spool_arg = spool.display().to_string();
    let mut command = world.cmd(&["relay", "--spool", &spool_arg, "--", "sh", "-c", &script]);
    command
        .env("ONEHARNESS_DOMAIN", DOMAIN)
        .env("ONEPIPELINE_SEALED_CONFIG", &config)
        .env("ONEPIPELINE_NODE_ID", "vaulted")
        .env("ONEPIPELINE_RUN_ID", run);
    world
        .run_on(command, "relay refused and inlined sends")
        .exited(0);
    for (id, _) in &raw {
        let answer: Value = serde_json::from_str(
            &std::fs::read_to_string(answers.join(format!("{id}.json")))
                .unwrap_or_else(|why| panic!("the relay never answered `{id}`: {why}")),
        )
        .expect("the answer is a document");
        assert_eq!(answer["exit"], 2, "`{id}` was not refused: {answer}");
        assert!(
            answer["stderr"]
                .as_str()
                .is_some_and(|e| e.contains("refused")),
            "`{id}` was not refused by name: {answer}"
        );
    }
    let read = |name: &str| std::fs::read_to_string(answers.join(name)).expect("an answer");
    assert!(
        read("inlined.out").ends_with("exit 0\n"),
        "{}",
        read("inlined.out")
    );
    for name in ["other.out", "other-direct.out"] {
        let out = read(name);
        assert!(
            out.ends_with("exit 2\n") && out.contains("own dispatch's run"),
            "a sealed send to another run was not refused: {out}"
        );
    }
    // A file the client cannot read refuses on its side, and nothing is spooled.
    let unreadable = read("unreadable.out");
    assert!(
        unreadable.ends_with("exit 2\n") && unreadable.contains("cannot read"),
        "a send whose file could not be read was not refused: {unreadable}"
    );
    // Nothing was read or written through a planted link.
    assert_eq!(
        std::fs::read_to_string(&victim).expect("the victim file"),
        "untouched",
        "the relay wrote its answer through a link a sandboxed process planted"
    );
    let linked_answer: Value = serde_json::from_str(
        &std::fs::read_to_string(spool.join("out").join("linked.json"))
            .expect("a request planted as a link is answered, so its sender never waits"),
    )
    .expect("the answer is a document");
    assert_eq!(linked_answer["exit"], 2, "{linked_answer}");
    assert!(
        linked.is_file(),
        "the relay removed the file a link pointed at"
    );
    // A live area named but not one of the domain's refuses the send rather than
    // screening it with no sealed history to read.
    let no_area = read("no-area.out");
    assert!(
        no_area.ends_with("exit 2\n") && no_area.contains("live area could not be opened"),
        "a send whose live area could not be opened was not refused: {no_area}"
    );
    // A sealed process's human-item write is a `reply` export, which this domain
    // declares no check for: failed closed, relayed or direct, before any item is
    // touched.
    for name in [
        "items-answer.out",
        "items-complete.out",
        "items-dismiss.out",
    ] {
        let out = read(name);
        assert!(
            out.ends_with("exit 2\n") && out.contains("reply export fail (no-check)"),
            "a sealed human-item mutation was not failed closed: {out}"
        );
    }
    let messages = |of: &str| -> Vec<String> {
        world
            .queued_surfaces(of)
            .iter()
            .filter_map(|surface| surface["message"].as_str().map(str::to_owned))
            .collect()
    };
    let own = messages(run);
    assert!(
        own.iter().any(|m| m == "read-on-the-client-side"),
        "the client's --file did not arrive as the text: {own:?}"
    );
    assert!(
        !own.iter().any(|m| m == "served-through-a-link"),
        "a request read through a link was appended: {own:?}"
    );
    assert!(
        !own.iter().any(|m| m == "no-provenance"),
        "a send with no readable provenance was appended: {own:?}"
    );
    assert!(
        !own.iter().any(|m| m.contains("host-file-secret")),
        "the relay read a host path for a sandboxed process: {own:?}"
    );
    let theirs = messages(other);
    assert!(
        !theirs.iter().any(|m| m.starts_with("other-run-")),
        "a sealed send reached another run: {theirs:?}"
    );
}

/// A held question's ask ends as its item does: a domain that declares no
/// `question` check fails it closed and holds it, and the ask then answers a
/// refusal when its reply window runs out unanswered, or when a person dismisses
/// the item instead of answering it — never an empty answer.
#[cfg(unix)]
#[test]
fn a_held_questions_ask_is_refused_when_its_item_closes_unanswered() {
    let world = super::sealed_world("sealed-held-question");
    let run = "sealed-held-question";
    super::run_sealed(&world, run, "true");
    let config = world.graphs().join("oneharness-worker.toml");
    let sealed = |args: &[&str]| {
        let mut command = world.cmd(args);
        command
            .env("ONEHARNESS_DOMAIN", DOMAIN)
            .env("ONEPIPELINE_SEALED_CONFIG", &config)
            .env("ONEPIPELINE_NODE_ID", "vaulted")
            .env("ONEPIPELINE_RUN_ID", run)
            .env_remove("ONEPIPELINE_RELAY_SPOOL");
        command
    };
    let held = |items: &[Value]| -> Vec<String> {
        items
            .iter()
            .filter(|item| item["item"]["kind"] == "question")
            .filter_map(|item| item["item"]["id"].as_str().map(str::to_owned))
            .collect()
    };
    // No answer inside the reply window: refused, and nothing printed as an answer.
    let timed_out = world.run_on(
        sealed(&["ask", "--timeout", "2", "which-table-holds-it"]),
        "a held question nobody answers",
    );
    timed_out.exited(2);
    assert!(
        timed_out.stderr.contains("held for a cleared person")
            && timed_out.stderr.contains("not answered in time"),
        "{}",
        timed_out.stderr
    );
    assert!(timed_out.stdout.trim().is_empty(), "{}", timed_out.stdout);
    let first = held(&super::sealed_items(&world));
    assert_eq!(first.len(), 1, "the question was not held as one item");
    assert!(
        super::sealed_items(&world)[0]["item"]["body"]
            .as_str()
            .is_some_and(|body| body.contains("verdict: fail (no-check)")),
        "a question with no check was not failed closed: {:?}",
        super::sealed_items(&world)
    );
    // Dismissed while the ask waits: refused as closed without an answer.
    let mut waiting = sealed(&["ask", "--timeout", "120", "which-index"]);
    waiting
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    let child = waiting.spawn().expect("the ask starts");
    let mut second = Vec::new();
    world.until("the second question to be held", |world| {
        second = held(&super::sealed_items(world))
            .into_iter()
            .filter(|id| !first.contains(id))
            .collect();
        !second.is_empty()
    });
    world.run(&["human-items", "dismiss", &second[0]]).exited(0);
    let ended = child.wait_with_output().expect("the ask ends");
    let stderr = String::from_utf8_lossy(&ended.stderr);
    assert_eq!(ended.status.code(), Some(2), "{stderr}");
    assert!(
        stderr.contains("closed without an answer"),
        "a dismissed question's ask was not refused: {stderr}"
    );
    assert!(String::from_utf8_lossy(&ended.stdout).trim().is_empty());
}

/// A domain that cannot answer fails its export closed: with the domain's key gone,
/// a clean proposal is held as `fail (domain-error)` behind the text-free item, and
/// nothing of it is appended to the run's channel.
#[cfg(unix)]
#[test]
fn a_domain_that_cannot_answer_fails_its_export_closed() {
    let world = super::sealed_world("sealed-domain-error");
    checks_kind(&world, "proposal");
    let run = "sealed-domain-error";
    super::run_sealed(&world, run, "true");
    let key = world.root.join("vault.key");
    std::fs::rename(&key, world.root.join("vault.key.away")).expect("the key is moved away");
    let mut command = world.cmd(&[
        "surface",
        run,
        "--kind",
        "finding",
        "--message",
        "a-clean-proposal",
    ]);
    command
        .env("ONEHARNESS_DOMAIN", DOMAIN)
        .env(
            "ONEPIPELINE_SEALED_CONFIG",
            world.graphs().join("oneharness-worker.toml"),
        )
        .env("ONEPIPELINE_NODE_ID", "vaulted")
        .env("ONEPIPELINE_RUN_ID", run)
        .env_remove("ONEPIPELINE_RELAY_SPOOL");
    let sent = world.run_on(command, "a proposal its domain cannot screen");
    sent.exited(0).out_has("held for a cleared person");
    super::one_text_free_item(&world, "proposal", "task", "fail (domain-error)");
    assert!(
        !world
            .queued_surfaces(run)
            .iter()
            .any(|surface| surface["message"] == "a-clean-proposal"),
        "a proposal its domain could not screen was appended"
    );
}

/// A sealed process's question is screened only on a run, so it asks on nothing
/// else: from inside a flow, with no run named, its ask is refused before anything
/// reaches the flow.
#[cfg(unix)]
#[test]
fn a_sealed_ask_from_a_flow_is_refused() {
    let world = super::sealed_world("sealed-flow-ask");
    let out = world.root.join("flow-ask.out");
    let one = crate::harness::binary().display().to_string();
    // The question is read from a file, so the canary is in nothing but what the
    // ask would send.
    let question = world.root.join("flow-question.txt");
    std::fs::write(&question, format!("is-{CANARY}-here")).expect("the question");
    let script = format!(
        "ONEHARNESS_DOMAIN={DOMAIN} '{one}' ask --file '{question}' > '{out}' 2>&1; \
         echo \"exit $?\" >> '{out}'",
        question = question.display(),
        out = out.display()
    );
    let mut command = world.cmd(&[
        "flow",
        "run",
        "--name",
        "sealed-flow",
        "--",
        "sh",
        "-c",
        &script,
    ]);
    command.env_remove("ONEPIPELINE_RUN_ID");
    world
        .run_on(command, "a sealed ask inside a flow")
        .exited(0);
    let asked = std::fs::read_to_string(&out).expect("the ask's output");
    assert!(
        asked.ends_with("exit 2\n") && asked.contains("never on a flow"),
        "a sealed ask on a flow was not refused: {asked}"
    );
    let flows = world.runs.join(".flows");
    let mut leaked = Vec::new();
    for entry in walk(&flows) {
        if std::fs::read_to_string(&entry).is_ok_and(|text| text.contains(CANARY)) {
            leaked.push(entry);
        }
    }
    assert!(leaked.is_empty(), "the flow holds the canary: {leaked:?}");
}

/// Every file under `dir`.
fn walk(dir: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.is_dir() {
            files.extend(walk(&path));
        } else {
            files.push(path);
        }
    }
    files
}

/// Every kind of spool entry the relay cannot trust is claimed and answered
/// refused, and the relay goes on serving: a FIFO, a hard link to a file outside
/// the spool, bytes that are not UTF-8, a request past the size bound, and a
/// `human-items watch`, which would advance a manager session's delivery cursor.
/// None is submitted, the hard link's target is left whole, and a clean request
/// spooled after them all is still served.
#[cfg(unix)]
#[test]
fn the_relay_refuses_every_spool_entry_it_cannot_trust() {
    let world = super::sealed_world("sandbox-relay-entries");
    checks_kind(&world, "proposal");
    let run = "sandbox-relay-entries";
    super::run_sealed(&world, run, "true");
    let spool = world.root.join("spool");
    let answers = world.root.join("answers");
    std::fs::create_dir_all(&answers).expect("the answers directory");
    let surface = |message: &str| {
        json!({"verb": "surface", "args": [run, "--kind", "check-in", "--message", message], "stdin": ""})
            .to_string()
    };
    // A file outside the spool, holding a request, which a sandbox hard-links in.
    let hard = world.root.join("hard-request.json");
    std::fs::write(&hard, surface("served-through-a-hard-link")).expect("the hard-linked file");
    let not_utf8 = world.root.join("not-utf8.staged");
    std::fs::write(
        &not_utf8,
        b"{\"verb\": \"surface\", \"args\": [\"\xff\"], \"stdin\": \"\"}",
    )
    .expect("the non-UTF-8 request");
    let oversized = world.root.join("oversized.staged");
    let big = "x"
        .repeat(usize::try_from(onepipeline::sealed::relay::MAX_REQUEST_BYTES).expect("fits") + 1);
    std::fs::write(
        &oversized,
        json!({"verb": "surface", "args": [run, "--kind", "check-in", "--message", "served-oversized"], "stdin": big}).to_string(),
    )
    .expect("the oversized request");
    let watch = world.root.join("watch.staged");
    std::fs::write(
        &watch,
        json!({"verb": "human-items", "args": ["watch", "--session", "a-managers-session"], "stdin": ""}).to_string(),
    )
    .expect("the watch request");
    let wait = |id: &str| {
        format!(
            "i=0; until [ -f \"$spool/out/{id}.json\" ] || [ $i -ge 300 ]; do sleep 0.1; i=$((i+1)); done\n\
             cp \"$spool/out/{id}.json\" '{answers}/{id}.json'\n",
            answers = answers.display(),
        )
    };
    let one = crate::harness::binary().display().to_string();
    let mut script = String::from("spool=\"$ONEPIPELINE_RELAY_SPOOL\"\n");
    script.push_str("mkfifo \"$spool/in/fifo.json\"\n");
    script.push_str(&wait("fifo"));
    script.push_str(&format!(
        "ln '{}' \"$spool/in/hard.json\"\n",
        hard.display()
    ));
    script.push_str(&wait("hard"));
    for (id, staged) in [
        ("not-utf8", &not_utf8),
        ("oversized", &oversized),
        ("watch", &watch),
    ] {
        script.push_str(&format!(
            "mv '{}' \"$spool/in/{id}.json\"\n",
            staged.display()
        ));
        script.push_str(&wait(id));
    }
    script.push_str(&format!(
        "'{one}' surface {run} --kind check-in --message served-after-them-all > '{answers}/after.out' 2>&1; \
         echo \"exit $?\" >> '{answers}/after.out'\n",
        answers = answers.display(),
    ));
    let config = world.graphs().join("oneharness-worker.toml");
    let spool_arg = spool.display().to_string();
    let mut command = world.cmd(&["relay", "--spool", &spool_arg, "--", "sh", "-c", &script]);
    command
        .env("ONEHARNESS_DOMAIN", DOMAIN)
        .env("ONEPIPELINE_SEALED_CONFIG", &config)
        .env("ONEPIPELINE_NODE_ID", "vaulted")
        .env("ONEPIPELINE_RUN_ID", run);
    world
        .run_on(command, "relay entries it cannot trust")
        .exited(0);
    for id in ["fifo", "hard", "not-utf8", "oversized", "watch"] {
        let answer: Value = serde_json::from_str(
            &std::fs::read_to_string(answers.join(format!("{id}.json")))
                .unwrap_or_else(|why| panic!("the relay never answered `{id}`: {why}")),
        )
        .expect("the answer is a document");
        assert_eq!(answer["exit"], 2, "`{id}` was not refused: {answer}");
        assert!(
            answer["stderr"]
                .as_str()
                .is_some_and(|e| e.contains("refused")),
            "`{id}` was not refused by name: {answer}"
        );
    }
    assert!(
        std::fs::read_to_string(&hard)
            .is_ok_and(|text| text.contains("served-through-a-hard-link")),
        "the hard link's target was not left whole"
    );
    let after =
        std::fs::read_to_string(answers.join("after.out")).expect("the clean send's output");
    assert!(
        after.ends_with("exit 0\n"),
        "a clean send after them all was not served: {after}"
    );
    let messages: Vec<String> = world
        .queued_surfaces(run)
        .iter()
        .filter_map(|surface| surface["message"].as_str().map(str::to_owned))
        .collect();
    assert!(
        messages.iter().any(|m| m == "served-after-them-all"),
        "{messages:?}"
    );
    for refused in ["served-through-a-hard-link", "served-oversized"] {
        assert!(
            !messages.iter().any(|m| m == refused),
            "`{refused}` was submitted: {messages:?}"
        );
    }
}

/// A sandbox spooling more requests than the relay runs at once starts no more
/// than [`onepipeline::sealed::relay::MAX_IN_FLIGHT`] outside it: with every
/// question held open awaiting its answer, only that many reach the channel, and
/// the rest wait in the spool until a slot frees.
#[cfg(unix)]
#[test]
fn the_relay_runs_no_more_requests_at_once_than_its_bound() {
    let world = super::sealed_world("sandbox-relay-bound");
    checks_kind(&world, "question");
    let run = "sandbox-relay-bound";
    super::run_sealed(&world, run, "true");
    let bound = onepipeline::sealed::relay::MAX_IN_FLIGHT;
    let spool = world.root.join("spool");
    let marker = world.root.join("bound.seen");
    let mut script = String::from("spool=\"$ONEPIPELINE_RELAY_SPOOL\"\n");
    for n in 0..bound + 4 {
        let staged = world.root.join(format!("ask-{n}.staged"));
        std::fs::write(
            &staged,
            json!({"verb": "ask", "args": ["--timeout", "6", format!("which-table-{n}")], "stdin": ""}).to_string(),
        )
        .expect("the request");
        script.push_str(&format!(
            "mv '{}' \"$spool/in/ask-{n:02}.json\"\n",
            staged.display()
        ));
    }
    // Held until the test has counted what reached the channel, then until every
    // question has been answered, by its window running out.
    script.push_str(&format!(
        "i=0; until [ -f '{marker}' ] || [ $i -ge 300 ]; do sleep 0.1; i=$((i+1)); done\n\
         i=0; until [ $(ls \"$spool/out\" | grep -c '^ask-.*\\.json$') -ge {total} ] || [ $i -ge 600 ]; do sleep 0.1; i=$((i+1)); done\n",
        marker = marker.display(),
        total = bound + 4,
    ));
    let config = world.graphs().join("oneharness-worker.toml");
    let spool_arg = spool.display().to_string();
    let mut command = world.cmd(&["relay", "--spool", &spool_arg, "--", "sh", "-c", &script]);
    command
        .env("ONEHARNESS_DOMAIN", DOMAIN)
        .env("ONEPIPELINE_SEALED_CONFIG", &config)
        .env("ONEPIPELINE_NODE_ID", "vaulted")
        .env("ONEPIPELINE_RUN_ID", run);
    let relay = world.spawn_owned(&mut command).expect("the relay starts");
    let asked = |world: &World| {
        world
            .queued_surfaces(run)
            .iter()
            .filter(|surface| surface["kind"] == "planner-question")
            .count()
    };
    world.until("the relay to fill its bound", |world| asked(world) >= bound);
    // Long enough for a relay with no bound to have raised the rest.
    std::thread::sleep(std::time::Duration::from_secs(2));
    let at_once = asked(&world);
    std::fs::write(&marker, "").expect("the marker");
    let ended = relay.wait_with_output().expect("the relay ends");
    assert_eq!(
        at_once, bound,
        "the relay ran more requests at once than its bound"
    );
    assert_eq!(ended.status.code(), Some(0), "{ended:?}");
    assert_eq!(
        asked(&world),
        bound + 4,
        "a request waiting for a slot was never run"
    );
}

/// What a child of [`relay_outside_any_run`] wrote under `answers/`, by name.
#[cfg(unix)]
fn answered(world: &World, name: &str) -> String {
    std::fs::read_to_string(world.root.join("answers").join(name)).unwrap_or_default()
}

/// `program relay --spool <world>/spool -- sh -c script`, outside any run and in no
/// domain of its own, its standard input a pipe held open and never written — as an
/// agent's tool shell hands one — so a child that reads it waits forever. Its child
/// writes what it saw under `answers/`. A relay still running after a minute, which
/// only a hang reaches, is ended and failed.
#[cfg(unix)]
fn relay_outside_any_run(world: &World, program: &Path, script: &str) {
    std::fs::create_dir_all(world.root.join("answers")).expect("the answers directory");
    let spool = world.root.join("spool").display().to_string();
    let stderr = std::fs::File::create(world.root.join("relay.stderr")).expect("the relay's log");
    let mut command = world.cmd_on(
        program,
        &["relay", "--spool", &spool, "--", "sh", "-c", script],
    );
    command
        .env_remove("ONEPIPELINE_RUN_ID")
        .env_remove("ONEHARNESS_DOMAIN")
        .env_remove("ONEPIPELINE_RELAY_SPOOL")
        .stdin(onepipeline_testfakes::profile::process::Stdio::piped())
        .stdout(onepipeline_testfakes::profile::process::Stdio::null())
        .stderr(stderr);
    let mut relay = world.spawn_owned(&mut command).expect("the relay starts");
    // Held open, unwritten, until the relay has exited.
    let held = relay.stdin.take();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    let status = loop {
        if let Some(status) = relay.try_wait().expect("the relay can be waited on") {
            break status;
        }
        if std::time::Instant::now() > deadline {
            // Ours, started above; the world's teardown ends the group it made.
            let _ = relay.kill();
            let _ = relay.wait();
            panic!(
                "the relay had not returned a minute after it started; its spool held {:?} \
                 and its child had written {:?}",
                walk(&world.root.join("spool")),
                walk(&world.root.join("answers")),
            );
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    };
    drop(held);
    assert_eq!(
        status.code(),
        Some(0),
        "{}",
        std::fs::read_to_string(world.root.join("relay.stderr")).unwrap_or_default()
    );
}

/// The direct call of `onepipeline ask --timeout 5 <question>` in [`DOMAIN`], outside
/// any run: what a relayed one must return.
#[cfg(unix)]
fn asked_directly(world: &World, question: &str) -> crate::harness::Run {
    let mut direct = world.cmd(&["ask", "--timeout", "5", question]);
    direct
        .env("ONEHARNESS_DOMAIN", DOMAIN)
        .env_remove("ONEPIPELINE_RUN_ID")
        .env_remove("ONEPIPELINE_RELAY_SPOOL");
    world.run_on(direct, "ask directly, outside any run")
}

/// Outside any run, a sealed `ask` sent through `onepipeline relay` returns as the
/// direct call does — refused, naming the run it has none of, with the same output
/// and exit — even where its standard input is a pipe nothing closes, which the
/// direct call never reads; and a request spooled for the same call is answered in
/// `out/` with that refusal.
#[cfg(unix)]
#[test]
fn a_relayed_ask_outside_any_run_returns_the_direct_calls_refusal() {
    let world = World::new("relay-outside-any-run");
    let question = "which table holds the fixture?";
    let direct = asked_directly(&world, question);
    assert_eq!(direct.code, 2, "{}{}", direct.stdout, direct.stderr);
    assert!(
        direct.stderr.contains("ONEPIPELINE_RUN_ID is not set"),
        "{}",
        direct.stderr
    );
    let one = crate::harness::binary();
    let answers = world.root.join("answers").display().to_string();
    let raw = json!({"verb": "ask", "args": ["--timeout", "5", question], "stdin": ""});
    let script = format!(
        "export ONEHARNESS_DOMAIN={DOMAIN}\n\
         '{one}' ask --timeout 5 '{question}' > '{answers}/stdout' 2> '{answers}/stderr'; echo $? > '{answers}/exit'\n\
         spool=\"$ONEPIPELINE_RELAY_SPOOL\"\n\
         printf '%s' '{raw}' > \"$spool/in/raw.partial\" && mv \"$spool/in/raw.partial\" \"$spool/in/raw.json\"\n\
         i=0; until [ -f \"$spool/out/raw.json\" ] || [ $i -ge 300 ]; do sleep 0.1; i=$((i+1)); done\n\
         cp \"$spool/out/raw.json\" '{answers}/raw.json'\n",
        one = one.display(),
    );
    relay_outside_any_run(&world, &one, &script);
    assert_eq!(answered(&world, "exit").trim(), "2");
    assert_eq!(answered(&world, "stdout"), direct.stdout);
    assert_eq!(answered(&world, "stderr"), direct.stderr);
    let response: Value = serde_json::from_str(&answered(&world, "raw.json"))
        .unwrap_or_else(|why| panic!("the spooled request was never answered in out/: {why}"));
    assert_eq!(
        response,
        json!({"exit": 2, "stdout": direct.stdout, "stderr": direct.stderr})
    );
    assert_eq!(
        walk(&world.root.join("spool").join("in")),
        Vec::<PathBuf>::new(),
        "a request was left unclaimed"
    );
}

/// A request the relay claims and cannot submit — the program it submits through is
/// gone — is answered all the same: the sealed `ask` exits 2 with the reason, and
/// nothing is left waiting in the spool.
#[cfg(unix)]
#[test]
fn a_claimed_request_the_relay_cannot_submit_is_answered_refused_with_why() {
    let world = World::new("relay-cannot-submit");
    let one = crate::harness::binary();
    // The relay runs from a link to this build that its child removes before it
    // asks, so the direct path the relay submits through cannot start.
    let link = world.root.join("relay-bin").join("onepipeline");
    std::fs::create_dir_all(link.parent().expect("a directory")).expect("the link's directory");
    std::fs::hard_link(&one, &link)
        .or_else(|_| std::fs::copy(&one, &link).map(drop))
        .expect("the relay's own program");
    let answers = world.root.join("answers").display().to_string();
    let script = format!(
        "rm -f '{link}'\n\
         ONEHARNESS_DOMAIN={DOMAIN} '{one}' ask --timeout 5 'which table?' > '{answers}/stdout' 2> '{answers}/stderr'; echo $? > '{answers}/exit'\n",
        link = link.display(),
        one = one.display(),
    );
    relay_outside_any_run(&world, &link, &script);
    assert_eq!(answered(&world, "exit").trim(), "2");
    assert_eq!(answered(&world, "stdout"), "");
    let stderr = answered(&world, "stderr");
    assert!(
        stderr.contains("the relay could not submit the request")
            && stderr.contains("could not start"),
        "{stderr}"
    );
    assert_eq!(
        walk(&world.root.join("spool")),
        Vec::<PathBuf>::new(),
        "a request or its answer was left in the spool"
    );
}

/// Outside any run, a phase raise sent through `onepipeline relay` carries the context
/// file it names as the direct call reads it: the relay, in no domain of its own,
/// raises the phase's item from it exactly as the same call made in the relay's
/// environment does, and a context that is no JSON is refused naming the file the
/// caller named, as the direct call names it.
#[cfg(unix)]
#[test]
fn a_relayed_phase_raise_carries_its_context_as_the_direct_call_reads_it() {
    let world = World::new("relay-phase-context");
    let config = world.root.join("xdg").join("onepipeline");
    std::fs::create_dir_all(&config).expect("the configuration directory");
    std::fs::write(
        config.join("config.yaml"),
        "human_items:\n  enabled: true\n  hooks:\n    - phase: review\n      kind: question\n      \
         title: Review {{ subject }}\n      body: Decide the review.\n      priority: low\n      \
         block: {scope: nothing}\n",
    )
    .expect("the configuration");
    for route in ["relayed", "direct"] {
        std::fs::write(
            world.root.join(format!("context-{route}.json")),
            json!({"owner": {"session": "s-phase", "run": null, "plan": null},
                   "dedup_key": format!("phase-{route}"), "vars": {"subject": "the parser"}})
            .to_string(),
        )
        .expect("the context");
    }
    let malformed = world.root.join("context-malformed.json");
    std::fs::write(&malformed, "no context here").expect("the malformed context");
    // The direct call as the relay makes it: in the relay's environment, which names
    // no domain.
    let raise = |context: &Path| {
        let mut direct = world.cmd(&[
            "human-items",
            "raise",
            "--phase",
            "review",
            "--context",
            &context.display().to_string(),
        ]);
        direct
            .env_remove("ONEHARNESS_DOMAIN")
            .env_remove("ONEPIPELINE_RUN_ID")
            .env_remove("ONEPIPELINE_RELAY_SPOOL");
        world.run_on(direct, "raise a phase item directly")
    };
    let direct = raise(&world.root.join("context-direct.json"));
    direct.exited(0);
    let refused = raise(&malformed);
    assert_eq!(refused.code, 2, "{}{}", refused.stdout, refused.stderr);
    assert!(
        refused.stderr.contains(&malformed.display().to_string()),
        "{}",
        refused.stderr
    );
    let one = crate::harness::binary();
    let answers = world.root.join("answers").display().to_string();
    let verb = "human-items raise --phase review";
    let script = format!(
        "export {variable}={DOMAIN}\n\
         '{one}' {verb} --context '{relayed}' > '{answers}/stdout' 2> '{answers}/stderr'; echo $? > '{answers}/exit'\n\
         '{one}' {verb} --context='{malformed}' > '{answers}/refused.stdout' 2> '{answers}/refused.stderr'; echo $? > '{answers}/refused.exit'\n",
        variable = "ONEHARNESS_DOMAIN",
        one = one.display(),
        relayed = world.root.join("context-relayed.json").display(),
        malformed = malformed.display(),
    );
    relay_outside_any_run(&world, &one, &script);
    assert_eq!(
        answered(&world, "exit").trim(),
        "0",
        "{}",
        answered(&world, "stderr")
    );
    let item: Value = serde_json::from_str(&answered(&world, "stdout")).expect("the raised item");
    assert_eq!(item["item"]["item"]["title"], "Review the parser", "{item}");
    assert!(
        item["item"]["item"]["dedup_key"]
            .as_str()
            .is_some_and(|key| key.ends_with("phase-relayed")),
        "{item}"
    );
    let mut expected: Value = serde_json::from_str(&direct.stdout).expect("the direct item");
    // Each route raised its own item: everything else about the two is the same.
    for pointer in [
        "/item/item/id",
        "/item/item/dedup_key",
        "/item/item/created_at",
        "/item/item/updated_at",
        "/event_id",
    ] {
        if let (Some(slot), Some(value)) = (expected.pointer_mut(pointer), item.pointer(pointer)) {
            *slot = value.clone();
        }
    }
    assert_eq!(item, expected);
    assert_eq!(answered(&world, "stderr"), direct.stderr);
    assert_eq!(answered(&world, "refused.exit").trim(), "2");
    assert_eq!(answered(&world, "refused.stdout"), refused.stdout);
    assert_eq!(answered(&world, "refused.stderr"), refused.stderr);
}
