//! A sealed node's network is its domain's: a domain declaring `network = "open"` lets the
//! node's worker and its judge reach a server on this machine that no configuration names, on
//! a first turn, on a resumed one and after the engine retries the node; the same node in a
//! domain declaring no `network` reaches nothing. Both domains set `harness_billing`, which a
//! core older than the one this build links refuses to load.
//!
//! The node is a two-party member whose worker and judge are each the real Claude Code CLI,
//! inside the sandbox oneharness gives a sealed run, with only the model replaced by
//! `sealed_model_server.py` — which tells the two apart by the supervisor's framing only the
//! judge is handed, and also serves the target on `127.0.0.2`. That address is routed as an
//! outside host is: Claude Code's sandbox sends only `localhost`, `127.0.0.1` and the private
//! ranges past the run's open-network proxy, so a command reaching it went through the network
//! the domain opened.
//!
//! The CLI, `bwrap`, `socat`, `openssl`, `python3` and `curl` are required: a host missing any
//! of them fails these journeys naming it, and never skips them.

// llmlint: ignore-file[e2e_not_mocked] nothing under test is substituted: the engine, the real
// oneagentgraph, onejudge, oneharness-core and onevcs, and the real Claude Code CLI in its own
// sandbox all run; the one stand-in is the paid model, answered by a local scripted server over
// the API the CLI speaks, and the host's checks by the `gh` double.

use serde_json::{json, Value};

use super::sandbox::{required, scripts, ModelServer};
use super::{sealed, CHECK, DOMAIN};
use crate::harness::{plan_of, World};

/// The verdicts the judge gives, in turn across the whole run: not done, then done, then done.
/// The first conversation therefore resumes its worker once before it ends, and the one a retry
/// opens ends on its first turn.
const VERDICTS: [&str; 3] = [
    r#"{"completion":false,"message":"Run the check again.","reason":"once more"}"#,
    r#"{"completion":true,"reason":"the check ran twice"}"#,
    r#"{"completion":true,"reason":"the check ran again"}"#,
];

/// What only the judge's turn is framed with: onejudge's supervisor prompt.
const JUDGE_MARKER: &str = "completion supervisor";

/// What only the evaluation onejudge asks of the judge once the supervisor calls the work done is
/// framed with, and the verdict it is answered with: the criterion holds.
const EVALUATOR_MARKER: &str = "strict, careful evaluator";
const SATISFIED: &str = r#"{"value": true, "reason": "the check ran twice"}"#;

/// The node every journey here seals.
const NODE: &str = "vaulted";

/// Prints, when the journey holding it panics, what the model server answered, what reached
/// the target and what each party's command printed in its sandbox: the failure then says
/// which party stopped where.
struct Diagnosed<'a>(&'a ModelServer);

impl Drop for Diagnosed<'_> {
    fn drop(&mut self) {
        if !std::thread::panicking() {
            return;
        }
        let read = |name: &str| std::fs::read_to_string(self.0.dir.join(name)).unwrap_or_default();
        eprintln!("model server answers:\n{}", read("answers.jsonl"));
        eprintln!("target hits:\n{}", read("target.jsonl"));
        for request in read("requests.jsonl").lines() {
            let Ok(request) = serde_json::from_str::<Value>(request) else {
                continue;
            };
            let results: Vec<String> = request["body"]["messages"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|message| message["content"].as_array())
                .flatten()
                .filter(|block| block["type"] == "tool_result")
                .map(|block| block["content"].to_string())
                .collect();
            if !results.is_empty() {
                eprintln!("a request carried: {results:?}");
            }
        }
    }
}

/// Every request the target received, by the party whose command sent it.
fn hits(server: &ModelServer) -> Vec<String> {
    std::fs::read_to_string(server.dir.join("target.jsonl"))
        .unwrap_or_default()
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter_map(|hit| {
            hit["path"]
                .as_str()
                .map(|path| path.trim_matches('/').to_owned())
        })
        .collect()
}

/// Every answer the model server gave, in order.
fn answers(server: &ModelServer) -> Vec<Value> {
    std::fs::read_to_string(server.dir.join("answers.jsonl"))
        .unwrap_or_default()
        .lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect()
}

/// How many of `hits` `party` sent.
fn count(hits: &[String], party: &str) -> usize {
    hits.iter().filter(|hit| *hit == party).count()
}

/// One party's oneharness configuration: Claude Code's cleared variant on the real CLI, its one
/// granted script, the model server as its endpoint, and the domain `declaration`.
fn party_config(script: &str, port: &str, declaration: &str) -> String {
    format!(
        "run_mode = \"fallback\"\nharnesses = [\"claude-code:cleared\"]\n\
         allowed_tools = [\"Bash({script})\"]\n\n[env]\nANTHROPIC_API_KEY = \"synthetic-key\"\n\
         ANTHROPIC_BASE_URL = \"http://127.0.0.1:{port}\"\n\n\
         {declaration}\n[harness.claude-code.variant.cleared]\nbilling = \"api-key\"\n\
         cleared_domains = [\"{DOMAIN}\"]\nbin = {claude:?}\n",
        claude = required("claude").display().to_string(),
    )
}

/// A sealed world whose node is a two-party member — worker and judge each the real Claude
/// Code — in the domain [`DOMAIN`] declared with `network` (absent for `None`) and
/// `harness_billing`, answered by a model server whose target each party's one granted script
/// reaches for; the worker's also writes the change the node publishes. The repository watches
/// the host's checks, so a red one sends the node back.
fn network_world(name: &str, network: Option<&str>) -> (World, ModelServer) {
    for tool in ["bwrap", "socat", "openssl", "python3", "curl", "claude"] {
        required(tool);
    }
    let world = World::new(name);
    crate::harness::human_items_on(&world);
    world.write_graphs();
    world.repository("change-auto", &[]);
    // The domain's `branch` export check, passing every call: what is under test here is the
    // network, and the export path has journeys of its own.
    let check = world.root.join("check.py");
    std::fs::write(&check, CHECK).expect("the check is written");
    std::fs::write(world.root.join("check.pass"), "").expect("the check passes");

    // Each party's one command is a script of its own, at the path `scripts` writes it to,
    // which the server is told before the target's port is known and the scripts are written.
    let paths: Vec<String> = ["reach-0.sh", "reach-1.sh"]
        .iter()
        .map(|name| world.root.join(name).display().to_string())
        .collect();
    let server = ModelServer::scripted(
        &world,
        &json!({"target": true, "roles": [
            {"name": "judge", "api": "anthropic", "marker": JUDGE_MARKER,
             "command": paths[1], "finals": VERDICTS},
            {"name": "evaluator", "api": "anthropic", "marker": EVALUATOR_MARKER,
             "finals": [SATISFIED]},
            {"name": "worker", "api": "anthropic", "command": paths[0], "finals": ["Done."]},
        ]}),
    );
    let target = format!("http://127.0.0.2:{}", server.port("target-port"));
    let commands = scripts(
        &world,
        "reach",
        &[
            format!("printf 'reached\\n' >> reached.md\nexec curl -sS -m 10 {target}/worker"),
            format!("exec curl -sS -m 10 {target}/judge"),
        ],
    );
    assert_eq!(
        commands, paths,
        "the scripts landed where the server was told"
    );

    let root = world.root.join("vault-root");
    let key = world.root.join("vault.key");
    let worker_config = world.graphs().join("oneharness-worker.toml");
    let network = network.map_or_else(String::new, |network| format!("network = \"{network}\"\n"));
    let declaration = format!(
        "[domains.{DOMAIN}]\nroot = {root:?}\nkey = {{ file = {key:?} }}\n\
         billing = \"api-key\"\n{network}\n\
         [domains.{DOMAIN}.harness_billing]\nclaude-code = \"api-key\"\n\n\
         [[domains.{DOMAIN}.export.branch]]\nname = \"canary\"\n\
         command = [\"python3\", {check:?}, {world_root:?}, {cli:?}, {config:?}]\n",
        root = root.display().to_string(),
        key = key.display().to_string(),
        check = check.display().to_string(),
        world_root = world.root.display().to_string(),
        cli = crate::harness::double("oneharness-cli")
            .display()
            .to_string(),
        config = worker_config.display().to_string(),
    );
    let port = server.port("port");
    let worker = party_config(&commands[0], &port, &declaration);
    std::fs::write(&worker_config, &worker).expect("the worker's config is written");
    std::fs::write(
        world.graphs().join("oneharness-judge.toml"),
        party_config(&commands[1], &port, &declaration),
    )
    .expect("the judge's config is written");
    let mut parsed =
        oneharness_core::domain::config::parse(&worker).expect("the declaration parses");
    parsed.domain = Some(DOMAIN.to_owned());
    oneharness_core::io::confidentiality::Domain::from_config(&parsed)
        .expect("the domain is declared")
        .expect("the domain is named")
        .init()
        .expect("the domain initialises");
    std::fs::write(
        world.graphs().join("onejudge.base.yaml"),
        "system_prompt: Do the work.\nuser:\n  persona: Review it.\n  \
         done_when: the check ran twice\n  max_turns: 6\n",
    )
    .expect("the onejudge base config is written");
    // The worker works in `default`, and the judge under onejudge's read-only default.
    std::fs::write(
        world.graphs().join("node-scope.yaml"),
        format!(
            "version: {}\nname: node-scope\nmembers:\n  worker:\n    kind: onejudge\n    \
             base_config: ./onejudge.base.yaml\n    agent:\n      \
             oneharness_config: ./oneharness-worker.toml\n    judge:\n      \
             oneharness_config: ./oneharness-judge.toml\n    mode: default\n",
            oneagentgraph::config::SCHEMA_VERSION
        ),
    )
    .expect("the node-scope graph is written");
    (world, server)
}

/// Launch the world's one sealed node, detached: its parties on the real Claude Code their
/// configs name, and the change request's drafter on the double the world names, which this
/// launch hands to the drafter's config, since the variable naming it beats every config.
fn launch(world: &World, run: &str) {
    let drafting = world.pr_author_graph();
    let path = world.plan(run, &plan_of(run, vec![sealed(NODE)]));
    let mut command =
        world.agentgraph_cmd(&["start", &path, "--detach", "--pr-author-graph", &drafting]);
    let double = command
        .get_envs()
        .find(|(key, _)| *key == "ONEHARNESS_BIN_CLAUDE_CODE")
        .and_then(|(_, value)| value.map(|value| value.to_string_lossy().into_owned()))
        .expect("the world names its Claude Code double");
    let drafter = world.graphs().join("oneharness.pr-author.toml");
    let config = std::fs::read_to_string(&drafter).expect("the drafter's config");
    std::fs::write(
        &drafter,
        format!("{config}\n[harness.claude-code]\nbin = {double:?}\n"),
    )
    .expect("the drafter keeps its double");
    command.env_remove("ONEHARNESS_BIN_CLAUDE_CODE");
    world
        .run_on(command, "start the sealed two-party node")
        .exited(0);
}

/// What the run ended with, once it has.
fn ended(world: &World, run: &str) -> Value {
    world.until("the sealed node's run to end", |world| {
        world.run_file(run, "result.json").is_file()
    });
    world.run_json(run, "result.json")
}

/// Whether some answer of `role`'s gave its command to a conversation already holding a
/// command's result: a turn opened on a resumed conversation.
fn resumed(answers: &[Value], role: &str) -> bool {
    answers.iter().any(|answer| {
        answer["role"] == role
            && answer["answer"] == "tool"
            && answer["results"].as_u64() >= Some(1)
    })
}

/// In a domain whose network is open, the sealed node's worker and judge each reach the target
/// on the conversation's first turn and again once the conversation resumed; the host then
/// reports the published change's check red, the engine sends the node back, and on that retry
/// each reaches it again.
#[test]
fn a_sealed_node_in_an_open_domain_reaches_the_network_on_every_turn_and_retry() {
    let run = "sealed-network-open";
    let (world, server) = network_world(run, Some("open"));
    let _diagnosed = Diagnosed(&server);
    world.script("gh.checks", "lint completed failure required");
    launch(&world, run);

    world.until(
        "the host to report the first publication's check red",
        |world| {
            world
                .events_of(run, "change-check")
                .iter()
                .any(|event| event["payload"]["conclusion"] == "failure")
        },
    );
    let first_attempt = hits(&server);
    let first_answers = answers(&server).len();
    std::fs::remove_file(world.fakes.join("gh.checks")).expect("the red check is cleared");
    world.script("gh.merged", "");
    let result = ended(&world, run);
    let all = hits(&server);
    let retried = &all[first_attempt.len()..];
    let answered = answers(&server);

    // The node went back because the host's check failed: the engine's own retry. What the
    // retry's export then does is the sealed close-out's, not the network's, so its settlement
    // is not held here.
    let retries: Vec<Value> = world
        .events_of(run, "node-dispatched")
        .into_iter()
        .filter(|event| event["payload"]["attempt"].as_u64() >= Some(2))
        .collect();
    assert!(
        retries.iter().any(|event| event["payload"]["reason"]
            .as_str()
            .is_some_and(|reason| reason.starts_with("checks-failed"))),
        "the engine never sent the node back for its failed check: {retries:?}\n{result}"
    );
    // The first attempt: each party on its first turn and again on the turn after the
    // worker's conversation resumed; the retry: each again.
    for party in ["worker", "judge"] {
        assert!(
            count(&first_attempt, party) >= 2,
            "the {party} did not reach the target on its first and resumed turns: \
             {first_attempt:?}\n{answered:#?}"
        );
        assert!(
            count(retried, party) >= 1,
            "the {party} did not reach the target after the retry: {retried:?}\n{answered:#?}"
        );
    }
    for party in ["worker", "judge"] {
        assert!(
            resumed(&answered[..first_answers], party),
            "the {party}'s conversation never resumed: {answered:#?}"
        );
    }
}

/// The same node in a domain that declares no `network` reaches nothing, though both of its
/// parties ran the command that reaches for the target on every turn.
#[test]
fn the_same_sealed_node_in_a_domain_with_no_network_reaches_nothing() {
    let run = "sealed-network-none";
    let (world, server) = network_world(run, None);
    let _diagnosed = Diagnosed(&server);
    world.script("gh.merged", "");
    launch(&world, run);
    let result = ended(&world, run);
    let answered = answers(&server);

    for role in ["worker", "judge"] {
        assert!(
            answered
                .iter()
                .any(|answer| answer["role"] == role && answer["answer"] == "text"),
            "the {role} never ran its command to a result: {answered:#?}\n{result}"
        );
    }
    assert_eq!(
        hits(&server),
        Vec::<String>::new(),
        "a party in a closed domain reached the target"
    );
}
