//! The scaffolding every journey here shares.
//!
//! Each test gets its own runs root, its own launching session, its own `onevcs`
//! state root, and a scripted **double for `oneagentgraph`**. Be clear about what
//! that means: `onevcs` is **not** substituted. This crate calls that library
//! rather than spawning it, so there is no subprocess boundary to stand in at —
//! every journey below drives the real repository side, over a real bare-
//! repository origin on disk, and what a journey states instead is the world that
//! library reads: the repository's rules, the `pre-push` hook its merge path
//! verifies a publishing push with, and — at `onevcs`'s own `ONEVCS_GH` override
//! — what GitHub does with the change request it is handed.
//!
//! Nothing *inside* `onepipeline` is substituted either: it is driven as a
//! compiled subprocess.

// llmlint: ignore-file[e2e_not_mocked] one sibling is substituted at its subprocess
// boundary — `oneagentgraph`, so a journey can state a dispatch that fails, one held open,
// or a driver that dies instead of arranging one out of paid agent turns — and
// `dispatch.rs` runs the real binary through [`World::agentgraph_cmd`], substituting only
// the paid model turn. `onevcs` is not substituted anywhere: it is linked and called, and
// these journeys run it against a real git origin. The remaining stand-in is one layer
// past it — GitHub, at that library's own `ONEVCS_GH` seam, which decides only what the
// host does with a change request and leaves every git operation real. `tests/smoke/` runs
// the same publication against the real `gh` and is what holds that honest.

// A shared harness is used a piece at a time: every helper below is exercised by some
// journey, and none by all of them. Rust judges that per test binary, so without this the
// unused-code warning fires on whatever the current selection happens not to reach.
#![allow(
    dead_code,
    reason = "shared test scaffolding: each helper is used by some journey, and the \
              unused-code check cannot see across the ones that do not"
)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use onepipeline_testfakes::profile;
use onepipeline_testfakes::profile::process::{Command, Output, Stdio};
use onepipeline_testfakes::{
    rendezvous_script, segment, CLI_BIN_ENV, EVALUATOR_OPENING, MEMBER_ENV, SCRIPT_DIR_ENV,
};
use serde_json::{json, Value};

/// Start this test process's profile before `main`, so its wall clock is the
/// process's and a test that never reaches the harness still leaves a record.
///
/// A constructor rather than a call in [`World::new`], because the records are
/// one per test and not every test makes a world. Each platform's loader runs
/// the functions its own section lists before `main`: `.init_array` on Linux,
/// `__mod_init_func` on macOS, and the C runtime's `.CRT$XCU` on Windows.
/// Records land under `target/test-profile/<binary>/`; `onepipeline_testfakes::
/// profile` says what one holds.
#[used]
#[cfg_attr(target_os = "linux", link_section = ".init_array")]
#[cfg_attr(target_vendor = "apple", link_section = "__DATA,__mod_init_func")]
#[cfg_attr(windows, link_section = ".CRT$XCU")]
static PROFILED: extern "C" fn() = profiled;

extern "C" fn profiled() {
    profile::start(
        env!("CARGO_CRATE_NAME"),
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(profile::RECORD_DIR),
    );
}

/// The harness double draws its stdout as the released `oneharness` CLI does: the
/// readable **text** view unless JSON is asked for by name.
///
/// oneharness 0.20.0 made text the default on a stream as well as on a report, so
/// a program reading the NDJSON protocol passes `--format json` — as onejudge
/// does on both sides. The double answers each reading at the argv a caller
/// sends: with no `--format`, and with `--format text`, one line per event in the
/// core's own text view — the agent's reasoning and words beside its tool call —
/// then the text report; under `--format json` the event envelopes, `reasoning`,
/// `tool_call`, `tool_result` and `message` in turn order, then the `result`
/// line. `--format text` beside `--compact` is the contradiction the CLI refuses,
/// and a view it has no name for is refused naming it. The judge side's buffered
/// report follows the same flag, pretty unless compact. Driven as the process
/// onejudge spawns, against the compiled double.
#[test]
fn the_harness_double_draws_its_stream_as_the_released_cli_does() {
    let fakes = std::env::temp_dir().join(format!("onepipeline-format-{}", std::process::id()));
    let _ = profile::fs::remove_dir_all(&fakes);
    let worktree = fakes.join("worktree");
    profile::fs::create_dir_all(&worktree).expect("a scratch directory for the double");
    let config = fakes.join("role.toml");
    profile::fs::write(&config, "harnesses = [\"claude-code\"]\n").expect("the config is written");
    let run = |side: &[&str], extra: &[&str]| -> Output {
        Command::new(double("fake-oneharness"))
            .arg("run")
            .args(side)
            .args([
                "--config",
                config.to_string_lossy().as_ref(),
                "--no-history",
            ])
            .args(extra)
            .env(SCRIPT_DIR_ENV, &fakes)
            .stdin(Stdio::null())
            .output()
            .expect("the compiled double runs")
    };
    let worker = [
        "--events",
        "--stream",
        "--cwd",
        worktree.to_str().expect("a UTF-8 scratch path"),
        "--prompt",
        "do the work",
    ];
    let answered = |output: &Output| -> String {
        assert_eq!(
            output.status.code(),
            Some(0),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).into_owned()
    };

    // No `--format`: the text stream, the agent's words and its tool each on
    // their own line in the order the turn reached them, and no JSON anywhere.
    let text = answered(&run(&worker, &[]));
    let lines: Vec<&str> = text.lines().collect();
    let at = |line: &str| {
        lines
            .iter()
            .position(|drawn| *drawn == line)
            .unwrap_or_else(|| panic!("the text stream draws no {line:?}:\n{text}"))
    };
    let (thought, call, said) = (
        at("(thinking) The quickest proof is to run it."),
        at("$ echo the turn ran"),
        at("› Ran what the task asked for."),
    );
    assert!(thought < call && call < said, "{text}");
    assert!(
        lines.iter().any(|line| line.starts_with("prompt: ")),
        "the text stream closes on no text report:\n{text}"
    );
    assert!(
        !lines
            .iter()
            .any(|line| serde_json::from_str::<Value>(line).is_ok_and(|v| v.is_object())),
        "the default stream carries a JSON line:\n{text}"
    );
    // `--format text`, said outright, reads exactly as the default.
    assert_eq!(answered(&run(&worker, &["--format", "text"])), text);

    // `--format json`: the NDJSON protocol a program reads.
    let ndjson = answered(&run(&worker, &["--format", "json"]));
    let envelopes: Vec<Value> = ndjson
        .lines()
        .map(|line| serde_json::from_str(line).unwrap_or_else(|_| panic!("{line:?} is not JSON")))
        .collect();
    let kinds: Vec<&str> = envelopes
        .iter()
        .filter(|envelope| envelope["type"] == "event")
        .filter_map(|envelope| envelope["event"]["kind"].as_str())
        .collect();
    assert_eq!(
        kinds,
        ["reasoning", "tool_call", "tool_result", "message"],
        "{ndjson}"
    );
    assert_eq!(
        envelopes.last().map(|envelope| &envelope["type"]),
        Some(&json!("result")),
        "{ndjson}"
    );
    // `--compact` alone implies JSON, as it does for the released CLI — which
    // is the argv oneharness-core's own streaming SDK row sends.
    assert_eq!(answered(&run(&worker, &["--compact"])), ndjson);

    // The contradiction, and a view with no name, are refused naming what
    // was asked.
    for (extra, refusal) in [
        (
            &["--format", "text", "--compact"][..],
            "`--format text` beside `--compact`",
        ),
        (&["--format", "human"][..], "`--format human`"),
    ] {
        let refused = run(&worker, extra);
        let stderr = String::from_utf8_lossy(&refused.stderr);
        assert_eq!(
            refused.status.code(),
            Some(i32::from(onepipeline_testfakes::USAGE)),
            "{stderr}"
        );
        assert!(stderr.contains(refusal), "{stderr}");
    }

    // The judge side's one buffered report follows the same flag.
    let judge = ["--prompt", EVALUATOR_OPENING];
    let report = answered(&run(&judge, &[]));
    assert!(report.starts_with("prompt: "), "{report}");
    let pretty = answered(&run(&judge, &["--format", "json"]));
    assert!(pretty.lines().count() > 1, "not pretty: {pretty}");
    let parsed: Value = serde_json::from_str(&pretty).expect("one JSON report");
    assert_eq!(parsed["results"][0]["harness"], "claude-code", "{parsed}");
    let compact = answered(&run(&judge, &["--compact"]));
    assert_eq!(compact.lines().count(), 1, "not compact: {compact}");
    assert_eq!(
        serde_json::from_str::<Value>(&compact).expect("one JSON report"),
        parsed
    );
    let _ = profile::fs::remove_dir_all(&fakes);
}

/// The harness double refuses a held turn whose `turn.gates` script holds a line
/// that is not `<marker> <name>` with a name of letters, digits, `-` and `_`,
/// naming the line, rather than skipping it and running the turn unheld — which
/// would let a journey that meant to hold a turn race it instead — and does so
/// wherever the line stands, after a line the prompt matches too. A well-formed
/// script naming no marker the prompt carries runs the turn unheld, so the
/// refusal is the malformed line's and not the script's. Driven as the process
/// onejudge spawns, against the compiled double.
#[test]
fn the_harness_double_refuses_a_malformed_turn_gates_line() {
    let fakes = std::env::temp_dir().join(format!("onepipeline-gates-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&fakes);
    let worktree = fakes.join("worktree");
    std::fs::create_dir_all(&worktree).expect("a scratch directory for the double");
    let config = fakes.join("role.toml");
    std::fs::write(&config, "harnesses = [\"claude-code\"]\n").expect("the config is written");
    std::fs::write(fakes.join("turn.hold"), "hold").expect("the hold is written");
    let run = |gates: &str| -> Output {
        std::fs::write(fakes.join("turn.gates"), gates).expect("the gates are written");
        Command::new(double("fake-oneharness"))
            .args(["run", "--events", "--stream", "--format", "json"])
            .args(["--cwd", worktree.to_str().expect("a UTF-8 scratch path")])
            .args(["--prompt", "do the work"])
            .args([
                "--config",
                config.to_string_lossy().as_ref(),
                "--no-history",
            ])
            .env(SCRIPT_DIR_ENV, &fakes)
            .stdin(Stdio::null())
            .output()
            .expect("the compiled double runs")
    };

    // The gates a matching line names are already open, so a double that took
    // the match and never read on would run the turn through them and exit
    // cleanly rather than wait.
    for gate in ["work.go", "work.settle"] {
        std::fs::write(fakes.join(gate), "").expect("the gate is open");
    }
    // A line with no marker, one whose name is not one file name, and a
    // malformed line after one this prompt matches.
    for (script, line) in [
        ("lonely", "lonely"),
        ("do the work held/apart", "do the work held/apart"),
        ("do the work work\nlonely", "lonely"),
    ] {
        let refused = run(script);
        let stderr = String::from_utf8_lossy(&refused.stderr);
        assert_eq!(
            refused.status.code(),
            Some(i32::from(onepipeline_testfakes::USAGE)),
            "turn.gates holding {script:?} was not refused:\n{stderr}"
        );
        assert!(
            stderr.contains(&format!("turn.gates holds {line:?}"))
                && stderr.contains("which is not `<marker> <name>`"),
            "the refusal of {line:?} does not name it:\n{stderr}"
        );
    }

    // Well formed, naming a marker this prompt does not carry: not held.
    let unheld = run("another prompt gate");
    assert_eq!(
        unheld.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&unheld.stderr)
    );
    let _ = std::fs::remove_dir_all(&fakes);
}

/// The harness double takes `--config` **repeated**, and layers the files in the
/// order given — each later one over the ones before it — as the released CLI's
/// loader does.
///
/// Two files each naming a chain select the second's, and given the other way
/// round the first's; a second file that is not there is refused by name rather
/// than read as though only the first were given. A worker turn that runs a
/// nested `oneharness run` hands it every file, in order, so the nested turn
/// selects what the outer one did. Driven as the process onejudge spawns,
/// against the compiled double.
#[test]
fn the_harness_double_layers_a_repeated_config_in_order() {
    let fakes = std::env::temp_dir().join(format!("onepipeline-layers-{}", std::process::id()));
    let _ = profile::fs::remove_dir_all(&fakes);
    profile::fs::create_dir_all(&fakes).expect("a scratch directory for the double");
    let write = |name: &str, text: &str| -> String {
        let path = fakes.join(name);
        profile::fs::write(&path, text).expect("the config is written");
        path.to_string_lossy().into_owned()
    };
    let codex = write("codex.toml", "harnesses = [\"codex\"]\n");
    let claude = write("claude.toml", "harnesses = [\"claude-code\"]\n");
    let judge = |configs: &[&str]| -> Output {
        Command::new(double("fake-oneharness"))
            .args(["run", "--format", "json", "--compact", "--no-history"])
            .args(configs.iter().flat_map(|config| ["--config", config]))
            .args(["--prompt", EVALUATOR_OPENING])
            .env(SCRIPT_DIR_ENV, &fakes)
            .stdin(Stdio::null())
            .output()
            .expect("the compiled double runs")
    };
    for (configs, ran) in [
        ([codex.as_str(), claude.as_str()], "claude-code"),
        ([claude.as_str(), codex.as_str()], "codex"),
    ] {
        let output = judge(&configs);
        assert_eq!(
            output.status.code(),
            Some(0),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let report: Value =
            serde_json::from_slice(&output.stdout).expect("the double prints one report");
        assert_eq!(
            report["results"][0]["harness"], ran,
            "{configs:?} did not layer the later file over the earlier: {report}"
        );
    }

    // A nested run inherits the whole layering: the outer turn is a worker's,
    // and its nested evaluator turn is recorded with both files' texts and
    // answers under the chain the later one names.
    let worktree = fakes.join("worktree");
    profile::fs::create_dir_all(&worktree).expect("the agent side's worktree");
    profile::fs::write(fakes.join("harness.nested"), "--no-history").expect("the nested script");
    // The direct turns above recorded these same files, so what is read back
    // below has to be the outer turn's alone.
    profile::fs::remove_file(fakes.join("invocations.jsonl")).expect("the direct turns recorded");
    let outer = Command::new(double("fake-oneharness"))
        .args([
            "run",
            "--format",
            "json",
            "--events",
            "--stream",
            "--no-history",
        ])
        .args(["--config", &codex, "--config", &claude])
        .args(["--cwd", worktree.to_str().expect("a UTF-8 scratch path")])
        .args(["--prompt", "do the work"])
        .env(SCRIPT_DIR_ENV, &fakes)
        .stdin(Stdio::null())
        .output()
        .expect("the compiled double runs");
    assert_eq!(
        outer.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&outer.stderr)
    );
    profile::fs::remove_file(fakes.join("harness.nested")).expect("the nested script is removed");
    let recorded: Vec<Value> = profile::fs::read_to_string(fakes.join("invocations.jsonl"))
        .expect("the double records its invocations")
        .lines()
        .map(|line| serde_json::from_str(line).expect("one JSON record per line"))
        .collect();
    let texts = |path: &str| profile::fs::read_to_string(path).expect("the config is readable");
    let nested_configs: Vec<&Value> = recorded
        .iter()
        .filter(|call| call["tool"] == "oneharness-config")
        .filter(|call| call["args"][0] == EVALUATOR_OPENING)
        .collect();
    assert!(
        nested_configs
            .iter()
            .any(|call| call["args"] == json!([EVALUATOR_OPENING, texts(&codex), texts(&claude)])),
        "the nested run was not handed both files in order: {recorded:?}"
    );
    assert!(
        recorded
            .iter()
            .any(|call| call["tool"] == "oneharness-nested" && call["args"][1] == "0"),
        "the nested run did not answer under the layered config: {recorded:?}"
    );

    let missing = fakes.join("gone.toml");
    let refused = judge(&[codex.as_str(), missing.to_string_lossy().as_ref()]);
    let stderr = String::from_utf8_lossy(&refused.stderr);
    assert_eq!(
        refused.status.code(),
        Some(i32::from(onepipeline_testfakes::USAGE)),
        "{stderr}"
    );
    assert!(
        stderr.contains("gone.toml") && stderr.contains("not a file"),
        "{stderr}"
    );
    let _ = profile::fs::remove_dir_all(&fakes);
}

/// The harness double selects what the **real** CLI selects out of a config that
/// `extends` another: the chain its parent declares, the **model** its parent
/// asks a candidate for, and a parent the config names and nothing wrote is that
/// config's own error.
///
/// Both halves of what `--config` resolves, because `Selection` reads both out
/// of the loaded config — the identity chain and each `[harness.<id>].model` —
/// and a double that inherited one but not the other would answer a turn under
/// an identity the graph chose and a model nobody asked for.
///
/// `--config <path>` resolves an `extends` chain from `oneharness-core` 0.18.0
/// on, and `oneagentgraph` anchors a member config's `extends` into the copy it
/// composes, so the double is handed chains to follow. Reading the text alone
/// would find a role file naming no chain and *discover* one, and a candidate
/// asked for no model where its parent asks for one — a turn attributed to an
/// identity nobody in the graph chose, and one never stepped past though its
/// server serves the wrong model. Driven as the process onejudge spawns, at the
/// argv onejudge sends, against the compiled double.
#[test]
fn the_harness_double_selects_the_chain_an_extends_parent_declares() {
    let fakes = std::env::temp_dir().join(format!("onepipeline-extends-{}", std::process::id()));
    let _ = profile::fs::remove_dir_all(&fakes);
    profile::fs::create_dir_all(&fakes).expect("a scratch directory for the double");
    let write = |name: &str, text: &str| -> PathBuf {
        let path = fakes.join(name);
        profile::fs::write(&path, text).expect("the config is written");
        path
    };
    let judge = |config: &Path| -> Output {
        Command::new(double("fake-oneharness"))
            .args([
                "run",
                "--format",
                "json",
                "--compact",
                "--config",
                config.to_string_lossy().as_ref(),
                // Selection is the subject; a history record is not, and this
                // suite runs inside a dispatch whose own environment turns one
                // on. `--no-history` is how the real CLI is told, and the
                // double ranks it over the environment as the CLI does.
                "--no-history",
                // The evaluator's own opening, taken from the double's own
                // source rather than restated, which is what makes this a judge
                // turn the double answers rather than one it refuses.
                "--prompt",
                EVALUATOR_OPENING,
            ])
            .env(SCRIPT_DIR_ENV, &fakes)
            .stdin(Stdio::null())
            .output()
            .expect("the compiled double runs")
    };

    // A parent stating the chain, and a role file that states only that it
    // extends it — the shape a host refactoring ten configs onto six shared
    // identities leaves behind.
    let parent = write(
        "shared.toml",
        "run_mode = \"fallback\"\nharnesses = [\"codex\"]\n",
    );
    let child = write(
        "role.toml",
        &format!("extends = {:?}\n", parent.to_string_lossy()),
    );
    let ran = judge(&child);
    assert_eq!(
        ran.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&ran.stderr)
    );
    let report: Value = serde_json::from_slice(&ran.stdout).expect("the double prints one report");
    assert_eq!(
        report["results"][0]["harness"], "codex",
        "the double ran an identity the parent does not name: {report}"
    );

    // The parent is where the config is refused too: an identity chain naming
    // something oneharness has no harness for is the real CLI's refusal, and it
    // is only reachable by following the chain.
    let unknown = write("unknown-parent.toml", "harnesses = [\"no-such-harness\"]\n");
    let refused = judge(&write(
        "unknown-role.toml",
        &format!("extends = {:?}\n", unknown.to_string_lossy()),
    ));
    let said = String::from_utf8_lossy(&refused.stderr);
    assert_eq!(
        refused.status.code(),
        Some(i32::from(onepipeline_testfakes::USAGE)),
        "{said}"
    );
    assert!(
        said.contains("no-such-harness") && said.contains("not a config oneharness could run"),
        "{said}"
    );

    // And a parent nothing wrote is the config's own error, naming both files,
    // rather than a turn under a chain the double discovered for itself.
    let orphan = judge(&write("orphan.toml", "extends = \"./gone.toml\"\n"));
    let said = String::from_utf8_lossy(&orphan.stderr);
    assert_eq!(
        orphan.status.code(),
        Some(i32::from(onepipeline_testfakes::USAGE)),
        "{said}"
    );
    assert!(said.contains("gone.toml"), "{said}");

    // The other half the loader changed: a `model` the parent states is the
    // model the candidate is *asked* for, so the mismatch against what its
    // server says it would serve is only reachable by following the chain. The
    // identity chain sits in the child and the model in the parent, so what
    // this turns on is the inherited model alone — read the one document and
    // `[harness.codex].model` is unstated, which makes the served model
    // agreeable and runs codex rather than stepping past it.
    //
    // Driven on the **agent** side, at the argv `oneagentgraph` spawns it with:
    // the chain is stepped where the turn does the work, and a judge turn never
    // reaches it.
    const REQUESTED: &str = "gpt-5.5";
    const SERVED: &str = "gpt-5.5-mini";
    let worktree = fakes.join("worktree");
    profile::fs::create_dir_all(&worktree).expect("the agent side's worktree");
    let model_parent = write(
        "model-parent.toml",
        &format!("[harness.codex]\nmodel = {REQUESTED:?}\n"),
    );
    // What the first candidate's server says the thread would run under.
    write("harness.serves", SERVED);
    let config = write(
        "model-role.toml",
        &format!(
            "extends = {:?}\nrun_mode = \"fallback\"\nharnesses = [\"codex\", \"claude-code\"]\n",
            model_parent.to_string_lossy()
        ),
    );
    let stepped = Command::new(double("fake-oneharness"))
        .args([
            "run",
            "--format",
            "json",
            "--stream",
            "--events",
            "--config",
            config.to_string_lossy().as_ref(),
            "--cwd",
            worktree.to_string_lossy().as_ref(),
            "--no-history",
            "--prompt",
            "do the work",
        ])
        .env(SCRIPT_DIR_ENV, &fakes)
        .stdin(Stdio::null())
        .output()
        .expect("the compiled double runs");
    assert_eq!(
        stepped.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&stepped.stderr)
    );
    // The agent side streams, so the report is the envelope that terminates it.
    let report = String::from_utf8_lossy(&stepped.stdout)
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .find_map(|envelope| envelope.get("report").cloned())
        .expect("the stream ends on a report");
    assert_eq!(
        (
            report["results"][0]["harness"].as_str(),
            report["results"][0]["model"].as_str(),
            report["results"][0]["observed_model"].as_str(),
            report["results"][1]["harness"].as_str(),
        ),
        (
            Some("codex"),
            Some(REQUESTED),
            Some(SERVED),
            Some("claude-code")
        ),
        "the double did not hold the parent's model against what the server serves, so a \
         model stated in an `extends` parent is not the model the candidate is asked for: \
         {report}"
    );
    let _ = profile::fs::remove_dir_all(&fakes);
}

// The exit codes are the crate's own, not a second copy of them. A suite that
// restated the numbers would keep passing against a build that had changed one,
// which is exactly the drift these journeys exist to catch.

/// The exit code a refused or malformed command carries.
pub const REFUSED: i32 = onepipeline::error::EXIT_REFUSED;

/// The exit code for a run nothing is driving.
pub const NOTHING_DRIVING: i32 = onepipeline::error::EXIT_NOTHING_DRIVING;

/// A `watch` returning because a planner surface is waiting: unread, or blocking
/// and still unanswered.
pub const SURFACE_WAITING: i32 = onepipeline::error::EXIT_SURFACE_WAITING;

/// A `watch` returning because its bounded wait ran out with the run still live.
pub const WATCH_ELAPSED: i32 = onepipeline::error::EXIT_WATCH_ELAPSED;

/// A `watch` returning because a node it was told to return on settled.
pub const NODE_SETTLED: i32 = onepipeline::error::EXIT_NODE_SETTLED;

/// A `watch` armed on a run nothing was driving returning because the run moved.
pub const RUN_CHANGED: i32 = onepipeline::error::EXIT_RUN_CHANGED;

/// `unwatched` answering that at least one run this session owns has nothing
/// watching it.
pub const RUNS_UNWATCHED: i32 = onepipeline::error::EXIT_RUNS_UNWATCHED;

/// clap's exit code for a usage error.
pub const USAGE_ERROR: i32 = 2;

/// The variable that moves the startup handshake's backstop.
///
/// The suite's one copy, not the crate's own constant: the module that declares
/// it is private, and this crate publishes the contract's surface and nothing
/// else, so making it reachable from here would put an item on the public API
/// that `docs/contract.md` does not name.
///
/// A copy is only safe while something proves it is still the name the binary
/// reads, and that is what
/// `a_graph_that_neither_starts_nor_exits_fails_the_launch_rather_than_outlasting_it`
/// does: it sets this to a second and requires the launch to give up inside
/// [`OVERRIDE_TOOK_EFFECT`]. Renamed in the crate and not here, the override
/// would be inert, the launch would wait out the much longer default, and that
/// test would fail on the elapsed time rather than passing a little slower.
pub const STARTUP_TIMEOUT_ENV: &str = "ONEPIPELINE_STARTUP_TIMEOUT_SECONDS";

/// The variable that moves the deadline a cancelled dispatch is torn down at.
///
/// The suite's own copy of a name the crate declares, for the same reason
/// [`STARTUP_TIMEOUT_ENV`] is one: the module declaring it is private, and this
/// crate publishes the contract's surface and nothing else. What proves the copy
/// is still the name the binary reads is
/// `a_dispatch_that_ignores_the_ask_is_killed_at_the_deadline` — renamed in the
/// crate and not here, the override would be inert, the deadline would be the
/// five-minute default, and that journey would fail on its own clock.
pub const CANCEL_GRACE_ENV: &str = "ONEPIPELINE_CANCEL_GRACE_SECONDS";

/// The variable that moves the threshold a silent dispatch is reported quiet
/// past.
///
/// The suite's own copy for the same reason [`CANCEL_GRACE_ENV`] is one, and
/// proved live by the same kind of journey:
/// `a_worker_that_only_heartbeats_is_reported_quiet_rather_than_active` sets it
/// to seconds and waits for the report. Renamed in the crate and not here, the
/// override would be inert, the threshold would be the forty-minute default, and
/// that journey would time out waiting rather than passing a little slower.
pub const STALL_AFTER_ENV: &str = "ONEPIPELINE_STALL_AFTER_SECONDS";

/// The variable that says how long a scripted hold waits before it gives up.
///
/// The doubles' own, not this crate's: a hold is how a journey keeps a dispatch
/// open, and how long one may wait is the doubles' bound to enforce. Named here
/// because two things set it — every command this world runs, at a value above
/// its own patience, and the journey that proves an out-of-range one is refused.
pub const RENDEZVOUS_SECONDS_ENV: &str = "ONEPIPELINE_FAKE_RENDEZVOUS_SECONDS";

/// The variable that says how long the repository's own `pre-push` hook waits
/// for its rendezvous before it refuses the push.
///
/// The hook's own bound, and `hook.sh` says why it has one and why it is 300
/// seconds. Named here because one journey sets it —
/// [`a_held_push_nothing_releases_expires_rather_than_waiting_out_the_job`],
/// which cannot wait the default out — and every other journey runs on the
/// default, so a hold that outlives its journey is refused rather than left
/// waiting.
const HOOK_WAIT_SECONDS_ENV: &str = "ONEPIPELINE_FAKE_HOOK_WAIT_SECONDS";

/// The variable that scales every wait the binary under test runs on its shipped default
/// or on a fixed constant — `src/timescale.rs` says which waits, and why a value a journey
/// names exactly through a wait's own variable is applied as named and never scaled.
///
/// The suite's own copy of a name the crate declares, for the reason
/// [`STARTUP_TIMEOUT_ENV`] is one. What proves it is still the name the binary reads is
/// `time_scale::an_invalid_scale_is_refused_by_the_variables_name`: renamed in the crate and
/// not here, the binary would accept anything and that journey would fail on the verdict.
pub const TIME_SCALE_ENV: &str = "ONEPIPELINE_TEST_TIME_SCALE";

/// The scale every world runs at unless it says otherwise: a quarter.
///
/// What bounds it from below is the shortest scaled wait that is a **backstop** on real
/// work rather than a wait a journey sits out: the write-back's sixty-second floor, which is
/// also the whole deadline of a store read. `src/writeback.rs` records real store calls
/// measured past ten seconds under suite-wide contention, so a quarter — fifteen seconds —
/// is the smallest whole fraction that leaves every such read its measured worst case and
/// half as much again. A smaller scale would turn a loaded host's slow read into a refusal.
///
/// A journey that proves a shipped value against the real build sets
/// [`World::at_shipped_time`], and every expected wait a journey states for a scaled
/// default is [`World::scaled`] of the shipped one, so the two can never disagree.
pub const TIME_SCALE: f64 = 0.25;

/// The variable naming how long a view waits for GitHub's answer about review comments: the
/// suite's copy of `src/timescale.rs`'s `REVIEW_WAIT_ENV`, for the reason [`TIME_SCALE_ENV`]
/// is one. A world names one no answer of the double outlasts, so what a journey reads of a
/// view never turns on how busy the machine is; `tests/host_history` drives the shipped wait.
/// `time_scale::a_review_wait_that_is_no_whole_number_of_milliseconds_is_refused` is what fails
/// if the crate renames it.
pub const REVIEW_WAIT_ENV: &str = "ONEPIPELINE_TEST_REVIEW_VIEW_WAIT_MS";

/// The variable naming the directory a debug binary reads a journey's clock from: the
/// suite's copy of `src/timescale.rs`'s `CLOCK_ENV`, for the reason [`TIME_SCALE_ENV`] is
/// one. `time_scale::a_wait_scheduled_on_the_journeys_clock_passes_when_the_journey_moves_it`
/// is what fails if the crate renames it.
pub const CLOCK_ENV: &str = "ONEPIPELINE_TEST_CLOCK";

/// A record's RFC 3339 millisecond UTC stamp (`2026-01-02T03:04:05.678Z`) as epoch
/// milliseconds.
pub fn stamp_ms(stamp: &str) -> u64 {
    assert_eq!(stamp.len(), 24, "not a millisecond UTC stamp: {stamp:?}");
    let field = |from: usize, to: usize| -> i64 { stamp[from..to].parse().expect("a digit field") };
    let (year, month, day) = (field(0, 4), field(5, 7), field(8, 10));
    // Howard Hinnant's days-from-civil.
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    let ms = ((days * 86_400 + field(11, 13) * 3_600 + field(14, 16) * 60 + field(17, 19)) * 1_000)
        + field(20, 23);
    u64::try_from(ms).expect("a stamp after the epoch")
}

/// One wait a process scheduled on a [`JourneyClock`], as it recorded it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScheduledWait {
    /// The process that scheduled it.
    pub pid: u64,
    /// What it waits for: a driver loop's wait span (`wait:source-poll`), or the name of the
    /// wait a site records under.
    pub wait: String,
    /// The moment on the journey's clock it was scheduled at, in epoch milliseconds.
    pub at_ms: u64,
    /// Its length, in milliseconds.
    pub ms: u64,
}

impl ScheduledWait {
    /// The moment on the journey's clock it falls due.
    pub fn due_ms(&self) -> u64 {
        self.at_ms.saturating_add(self.ms)
    }
}

/// A clock a journey owns and the binary under test measures its clock-bound waits on: the
/// host's, plus however far the journey has moved it on (`src/timescale.rs` says which waits
/// read it, and that a release build never does).
///
/// A journey moves it rather than sitting a wait out, and reads the schedule a process chose
/// from what it recorded here — each wait it scheduled, in order — rather than from the gaps
/// it saw between what happened. Moving it on is a host pausing every process at once for
/// that long, which nothing correct can tell from waiting.
pub struct JourneyClock {
    dir: PathBuf,
}

impl JourneyClock {
    /// A clock standing at the host's time, kept under `root`.
    fn at(root: &Path) -> Self {
        let clock = Self {
            dir: root.join("journey-clock"),
        };
        profile::fs::create_dir_all(&clock.dir).expect("the journey's clock is kept");
        clock.set(0);
        clock
    }

    /// How far it has been moved on, in milliseconds.
    pub fn offset_ms(&self) -> u64 {
        profile::fs::read_to_string(self.dir.join("offset"))
            .expect("the journey's clock is readable")
            .trim()
            .parse()
            .expect("the journey's clock holds whole milliseconds")
    }

    fn set(&self, offset_ms: u64) {
        let staged = self.dir.join("offset.staged");
        profile::fs::write(&staged, offset_ms.to_string()).expect("the clock is staged");
        // A reader holding the file open makes Windows refuse the rename for a moment.
        let landed = waited(|| profile::fs::rename(&staged, self.dir.join("offset")).is_ok());
        assert!(landed, "the journey's clock could not be moved");
    }

    /// Move it on by `by`.
    pub fn advance(&self, by: std::time::Duration) {
        let by = u64::try_from(by.as_millis()).expect("a wait in milliseconds");
        self.set(self.offset_ms() + by);
    }

    /// Move it on to `at_ms`, a moment on it, where it has not reached that already.
    pub fn advance_to(&self, at_ms: u64) {
        let now = self.now_ms();
        if at_ms > now {
            self.advance(std::time::Duration::from_millis(at_ms - now));
        }
    }

    /// Give every wait already under way the chance to see where the clock now stands: one
    /// that it carried past ends within a tick (`src/timescale.rs`'s ten milliseconds), so a
    /// quarter of a second is that many ticks over. Not a wait the binary runs — what a
    /// journey asserts after it, it asserts of a moment the clock has passed.
    pub fn settle(&self) {
        std::thread::sleep(std::time::Duration::from_millis(250));
    }

    /// Move it on through the whole of `window` a second at a time, each second followed by a
    /// twentieth of one on the host's clock: what a journey proving what a process does — or
    /// does not do — over a window of its own clock does in place of sitting the window out.
    /// Every wait under way sees each second pass, and whatever a process does on the host's
    /// pace (a pass a heartbeat wakes) it still does between them.
    pub fn pass_through(&self, window: std::time::Duration) {
        let second = std::time::Duration::from_secs(1);
        let mut left = window;
        while !left.is_zero() {
            let step = left.min(second);
            self.advance(step);
            std::thread::sleep(std::time::Duration::from_millis(50));
            left -= step;
        }
    }

    /// The last wait any process scheduled for `what`, once one has been.
    pub fn last_for(&self, what: &str) -> ScheduledWait {
        let mut last = None;
        let found = waited(|| {
            last = self.waits_for(what).pop();
            last.is_some()
        });
        assert!(
            found,
            "no wait for {what} was scheduled: {:?}",
            self.waits()
        );
        last.expect("a scheduled wait")
    }

    /// What it reads now, in epoch milliseconds: what a process on it stamps a record with.
    pub fn now_ms(&self) -> u64 {
        let host = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("the host's clock is after the epoch")
            .as_millis();
        u64::try_from(host).expect("epoch milliseconds") + self.offset_ms()
    }

    /// Every wait scheduled on it so far, in the order they were scheduled.
    pub fn waits(&self) -> Vec<ScheduledWait> {
        let Ok(text) = profile::fs::read_to_string(self.dir.join("waits.jsonl")) else {
            return Vec::new();
        };
        text.lines()
            // A line still being appended is not one yet.
            .filter_map(|line| serde_json::from_str::<Value>(line).ok())
            .map(|wait| ScheduledWait {
                pid: wait["pid"].as_u64().expect("a pid"),
                wait: wait["wait"].as_str().expect("what it waits for").to_owned(),
                at_ms: wait["at_ms"].as_u64().expect("when it was scheduled"),
                ms: wait["ms"].as_u64().expect("how long it is"),
            })
            .collect()
    }

    /// Every wait scheduled for `what`, in order.
    pub fn waits_for(&self, what: &str) -> Vec<ScheduledWait> {
        self.waits()
            .into_iter()
            .filter(|wait| wait.wait == what)
            .collect()
    }

    /// The earliest-due wait for any of `what` still standing: the last one each process
    /// scheduled for it, where that has not yet come due.
    pub fn standing(&self, what: &[&str]) -> Option<ScheduledWait> {
        let now = self.now_ms();
        let mut last: BTreeMap<(u64, String), ScheduledWait> = BTreeMap::new();
        for wait in self.waits() {
            if what.contains(&wait.wait.as_str()) {
                last.insert((wait.pid, wait.wait.clone()), wait);
            }
        }
        last.into_values()
            .filter(|wait| wait.due_ms() > now)
            .min_by_key(ScheduledWait::due_ms)
    }

    /// Wait until a wait for any of `what` stands, then move the clock to the moment it falls
    /// due, and hand back the wait it moved through.
    pub fn pass(&self, what: &[&str]) -> ScheduledWait {
        let mut standing = None;
        let found = waited(|| {
            standing = self.standing(what);
            standing.is_some()
        });
        assert!(
            found,
            "no wait for {what:?} was scheduled; the clock holds {:?}",
            self.waits()
        );
        let wait = standing.expect("a standing wait");
        let now = self.now_ms();
        self.advance(std::time::Duration::from_millis(
            wait.due_ms().saturating_sub(now),
        ));
        wait
    }

    /// Keep moving the clock through every wait for any of `what` as it is scheduled, the
    /// earliest-due first, until the returned guard is dropped: for a journey whose proof is
    /// what those waits were, read afterwards from [`JourneyClock::waits_for`], and not the
    /// moment it lets each one pass.
    pub fn passing(&self, what: &[&str]) -> Passing {
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let clock = Self {
            dir: self.dir.clone(),
        };
        let what: Vec<String> = what.iter().map(|&wait| wait.to_owned()).collect();
        let stopping = stop.clone();
        let thread = std::thread::spawn(move || {
            let what: Vec<&str> = what.iter().map(String::as_str).collect();
            while !stopping.load(std::sync::atomic::Ordering::Relaxed) {
                if let Some(wait) = clock.standing(&what) {
                    let now = clock.now_ms();
                    clock.advance(std::time::Duration::from_millis(
                        wait.due_ms().saturating_sub(now),
                    ));
                }
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
        });
        Passing {
            stop,
            thread: Some(thread),
        }
    }
}

/// What [`JourneyClock::passing`] hands back: the clock is moved through those waits until
/// this is dropped.
pub struct Passing {
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Drop for Passing {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// [`TIME_SCALE`] as the binary is handed it.
const TIME_SCALE_SETTING: &str = "0.25";

/// `wait` at `factor`: the arithmetic `src/timescale.rs`'s `scaled` does, including its
/// floor — a positive wait is never scaled below one millisecond, or below itself.
// Exactly one is the setting that means "unscaled", so an exact comparison is the one that
// hands back the very duration it was given.
#[allow(clippy::float_cmp)]
pub fn scaled_by(factor: f64, wait: std::time::Duration) -> std::time::Duration {
    if factor == 1.0 || wait.is_zero() {
        return wait;
    }
    std::time::Duration::from_secs_f64(wait.as_secs_f64() * factor)
        .max(std::time::Duration::from_millis(1).min(wait))
}

/// Whole `seconds` at `factor`: the nearest whole second and never below one, which is
/// what `src/timescale.rs`'s `scaled_secs` makes of a wait a record states in seconds.
// The product is rounded and floored at one, so it is never negative; `as` saturates a
// float too large for a `u64` at `u64::MAX`, and a whole number of seconds past 2^53 loses
// precision no wait could notice.
//
// Exactly one is the setting that means "unscaled", parsed from the text `1`, so an exact
// comparison is the one that hands back the very duration it was given.
#[allow(
    clippy::float_cmp,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss
)]
pub fn scaled_secs_by(factor: f64, seconds: u64) -> u64 {
    if factor == 1.0 {
        return seconds;
    }
    ((seconds as f64 * factor).round() as u64).max(1)
}

/// How long a launch given a one-second backstop may take before the override
/// has to be presumed inert.
///
/// Well above a second of process startup on a loaded host, and well below the
/// crate's own default backstop, which is what a launch that never read
/// [`STARTUP_TIMEOUT_ENV`] would wait instead.
pub const OVERRIDE_TOOK_EFFECT: std::time::Duration = std::time::Duration::from_secs(15);

/// The graph schema version this world's ordinary configs declare.
///
/// The oldest schema a **consumer** of this crate can be written against, rather
/// than the oldest the runner parses: the launcher's task says what the run is
/// and nothing about who does what with it, so a dag-scope member that must
/// drive says so in its own `task` composed from `{task}` — and those six
/// characters stand for themselves under every schema below this one.
const CONSUMER_GRAPH_SCHEMA: u32 = oneagentgraph::config::FIRST_TASK_TOKEN_VERSION;

/// The dag-scope observer's own `task`, in this world's graph configs.
///
/// `{task}` is the run description the launcher composed — what the run is and
/// what it is for — and the rest is what *this* member does about it. The
/// shipped graph says the same thing in the `monitor` persona, which a world
/// with no persona files of its own cannot; either way it is the graph that
/// says it, because the launcher never does.
///
/// It drives nothing. There is no engine verb for it to run: `onepipeline
/// start` executes the plan itself, and this member watches.
pub const MONITOR_TASK: &str =
    "{task}\n\nObserve this run and surface what does not line up. Change nothing.";

/// The dag-scope member whose job is not the monitor's.
pub const REPORTING_MEMBER: &str = "reporter";

/// One model turn that really ran.
#[derive(Debug, Clone)]
pub struct Turn {
    /// The prose the turn was given.
    pub prompt: String,
    /// The directory it worked in.
    pub cwd: String,
    /// The member it was, from its own config's `[env]`. Empty for a turn whose
    /// config a journey wrote itself and did not stamp.
    pub member: String,
    /// The scratch directory the dispatch this turn belongs to was given, out of
    /// the turn process's own environment. Empty for a turn the engine started
    /// nothing for.
    pub scratch: String,
}

/// The prose [`REPORTING_MEMBER`] carries as its own `task`.
///
/// Composed the same way [`MONITOR_TASK`] is, and deliberately a different job:
/// the launcher hands one task to the whole graph, so what tells these two
/// members apart is the prose each carries around it.
pub const MEMBER_TASK: &str = "{task}\n\nReport on this run and change nothing about it.";

/// One directory, in the single spelling the binary under test will report.
///
/// A launch directory crosses a process boundary — `start` records where the
/// operator launched from, and every later `adopt` replays that value — so the
/// spelling this crate records is the one the *kernel* answers with, which is
/// what [`std::env::current_dir`] reads and what the record therefore carries.
/// That answer never names the route taken to a directory: on macOS `/var` is a
/// symlink to `/private/var`, so a temporary directory hands back one spelling
/// and a process changed into it reports the other.
///
/// Every path a journey compares against the binary's answer is therefore
/// resolved here first. A journey that compared [`std::env::temp_dir`]'s
/// spelling directly would be asserting that *this host's* temporary directory
/// is reached without a symlink — true on Linux, false on macOS, and nothing to
/// do with the crate under test.
pub fn resolved(path: &Path) -> PathBuf {
    let canonical = profile::fs::canonicalize(path)
        .unwrap_or_else(|error| panic!("{} cannot be resolved: {error}", path.display()));
    plain(&canonical)
}

/// A canonical path spelled the way every other API on the platform spells it.
///
/// [`profile::fs::canonicalize`] answers on Windows with the *verbatim* form — the
/// `\\?\` prefix that turns path parsing off — and nothing else there spells a
/// directory that way: `GetCurrentDirectory` does not, so neither does the
/// launch record, and `SetCurrentDirectory` does not even accept it. Removing
/// the prefix is what leaves one directory with one spelling. No other platform
/// produces the prefix, where this is the identity.
pub fn plain(path: &Path) -> PathBuf {
    let text = path.to_string_lossy();
    if let Some(share) = text.strip_prefix(r"\\?\UNC\") {
        return PathBuf::from(format!(r"\\{share}"));
    }
    match text.strip_prefix(r"\\?\") {
        Some(local) => PathBuf::from(local),
        None => path.to_path_buf(),
    }
}

/// Where every world's scratch root is made: the temporary directory, except on
/// macOS, where it is `/tmp`.
///
/// A held turn's control socket is bound at
/// `<state home>/oneharness/sessions/control/<session>.sock`, and a unix socket
/// address is at most 104 bytes on macOS. The runner's temporary directory,
/// resolved, is `/private/var/folders/<2>/<28>/T/`, and under it the control
/// directory alone took 108: no session name fit, so no turn there could be
/// interrupted, and the interrupt journeys in `tests/note` waited for an answer
/// that never came. `/tmp` resolves to `/private/tmp`, which leaves the session
/// name about 40 bytes. `a_worlds_control_socket_fits_this_platforms_address_limit`
/// holds it.
///
/// Read once, and under the lock [`WorldEnvironment`] holds while it lends a
/// world's environment to this whole process: a world that names its own
/// `TMPDIR` would otherwise, for that moment, be where a world another test is
/// creating concurrently is rooted — inside the first world, and removed with it.
fn scratch_base() -> PathBuf {
    static BASE: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    BASE.get_or_init(|| {
        let _held = POINTING.lock().unwrap_or_else(|held| held.into_inner());
        if cfg!(target_os = "macos") {
            PathBuf::from("/tmp")
        } else {
            std::env::temp_dir()
        }
    })
    .clone()
}

/// The environment variable the linked `oneharness-core` reads its per-user
/// state directory from, by platform: `%LOCALAPPDATA%` on Windows and
/// `$XDG_STATE_HOME` everywhere else — the library's own
/// `io::history::resolve_dir` reads exactly one of the two and never the other,
/// and does not publish which. A world redirects the one its platform reads,
/// so a oneharness that resolves its default store lands it in the world;
/// pointing `XDG_STATE_HOME` at the world on Windows left every session in
/// the operator's `%LOCALAPPDATA%`, which is where the `cross (windows-latest)`
/// leg found nothing under [`World::history_store`].
///
/// What holds this restatement to the library is
/// `agents::every_dispatch_of_a_run_is_visible_through_its_pointer_file_with_nothing_configured`:
/// every pointer line a launch under this redirect writes names, as its
/// `history_dir`, the store the **real linked core** resolved from this very
/// environment, and the journey holds each one to [`World::history_store`] —
/// so a core that moved to another variable on either platform fails that
/// journey there rather than quietly writing into the operator's store.
pub const STATE_HOME_ENV: &str = if cfg!(windows) {
    "LOCALAPPDATA"
} else {
    "XDG_STATE_HOME"
};

/// One test's world: a scratch root with everything the binary reads.
pub struct World {
    /// The scratch root, removed when the test finishes.
    pub root: PathBuf,
    /// The runs root the binary reads and writes.
    pub runs: PathBuf,
    /// The directory the doubles are scripted from and record into.
    pub fakes: PathBuf,
    /// The directory a direct agent node runs in.
    pub project: PathBuf,
    /// The launching session this world's commands run under.
    pub session: String,
    /// Environment this world's commands carry beyond the defaults below.
    ///
    /// Every bound this crate takes is read from the environment of the process
    /// driving the run, so a journey about one has to be able to move it — and
    /// a bound nothing ever sets is a knob that has never been proven to be
    /// read. Applied after the defaults, so a journey overrides rather than
    /// races them, and empty for every world that names none.
    pub environment: Vec<(String, String)>,
    /// Directories put ahead of everything else on the `PATH` of every command this world
    /// runs, and so of every process the engine launches: a `gh` shim in front of the `gh`
    /// stand-in, for one. Empty for every world that names none. See
    /// [`World::with_path_ahead`].
    pub path_ahead: Vec<PathBuf>,
    /// Whether the binary under test reaches this world's plans source through
    /// `scripted-source` rather than straight through `local-md`. See
    /// [`World::through_scripted_source`].
    pub scripted: bool,
    /// The `onevcs` state root this world's commands carry, where it is not the
    /// world's own: a host [`on_host`](World::on_host) made has one of its own.
    pub home: Option<PathBuf>,
}

/// The variable and value that stop the real `gh` autolaunching a session bus.
pub const NO_SESSION_BUS: (&str, &str) = ("DBUS_SESSION_BUS_ADDRESS", "disabled:");

/// What every offline journey's processes inherit, because some reach the real `gh`:
/// [`World::register`] runs `onevcs` in this process and a bare `onevcs` helper carries
/// no `ONEVCS_GH`, so each asks the `gh` on `PATH`. With no token, that lookup
/// autolaunches a session bus whose daemon outlives the journey and holds one of the
/// host's inotify instances. The credentialled tier shares this file and is left as it is.
fn keep_real_gh_off_the_session_bus() {
    if env!("CARGO_CRATE_NAME") != "smoke" {
        std::env::set_var(NO_SESSION_BUS.0, NO_SESSION_BUS.1);
    }
}

impl World {
    /// A fresh world for one test.
    ///
    /// The root is named for nothing but uniqueness, and deliberately: a real
    /// `onevcs` identity derived from a local path becomes **one flattened
    /// directory component** under the state root, so every character of this
    /// path is spent twice in a session's clone — once as its own prefix and
    /// again inside the identity's directory name. Under a Windows temporary
    /// directory a descriptive name crossed MAX_PATH and `git clone` failed with
    /// "Filename too long" before a session ever opened. The test that failed
    /// names itself; its scratch directory does not have to.
    pub fn new(name: &str) -> Self {
        static NTH: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        // Enrolled in [`World::at`], before anything is started, so that everything
        // this test starts is something its teardown can reach. See
        // [`Drop for World`](World).
        let root = scratch_base().join(format!(
            "op-{}-{}",
            std::process::id(),
            NTH.fetch_add(1, std::sync::atomic::Ordering::SeqCst)
        ));
        Self::at(&root, name)
    }

    /// A fresh world rooted at `root` rather than at a name only this process holds:
    /// for `tests/journal_workload`, whose generated run names the world's paths, so a
    /// world at one root twice is what makes one generation reproduce byte for byte.
    /// Whatever `root` held is removed first, and the world removes it when dropped.
    pub fn at(root: &Path, name: &str) -> Self {
        let _fixture = profile::span(profile::Category::Fixture);
        onepipeline_testfakes::containment::enrol();
        keep_real_gh_off_the_session_bus();
        *live() += 1;
        let root = root.to_path_buf();
        let _ = profile::fs::remove_dir_all(&root);
        // Created before it is resolved, because resolving a path asks the
        // filesystem about it, and in the one spelling the binary will report —
        // see [`resolved`].
        profile::fs::create_dir_all(&root).expect("a scratch root");
        let root = resolved(&root);
        let world = Self {
            runs: root.join("runs"),
            fakes: root.join("fakes"),
            project: root.join("project"),
            root,
            session: format!("session-{name}"),
            environment: Vec::new(),
            path_ahead: Vec::new(),
            scripted: false,
            home: None,
        };
        for dir in [&world.runs, &world.fakes, &world.project] {
            profile::fs::create_dir_all(dir).expect("a scratch directory");
        }
        world
    }

    /// The same world seen by another planner's session.
    pub fn as_session(&self, session: &str) -> Self {
        *live() += 1;
        Self {
            root: self.root.clone(),
            runs: self.runs.clone(),
            fakes: self.fakes.clone(),
            project: self.project.clone(),
            session: session.to_string(),
            environment: self.environment.clone(),
            path_ahead: self.path_ahead.clone(),
            scripted: self.scripted,
            home: self.home.clone(),
        }
    }

    /// The same host launching from a **second runs root**: the same `HOSTNAME`, `onevcs`
    /// state root, plans store and stand-in GitHub, under a launching session of its own, with
    /// the runs root `<scratch root>/<name>` beside this world's — an operator on one host
    /// who points `ONEPIPELINE_RUNS_DIR` somewhere else.
    pub fn in_runs_root(&self, name: &str) -> Self {
        *live() += 1;
        let runs = self.root.join(name);
        profile::fs::create_dir_all(&runs).expect("a scratch directory");
        Self {
            root: self.root.clone(),
            runs,
            fakes: self.fakes.clone(),
            project: self.project.clone(),
            session: format!("{}-{name}", self.session),
            environment: self.environment.clone(),
            path_ahead: self.path_ahead.clone(),
            scripted: self.scripted,
            home: self.home.clone(),
        }
    }

    /// The same project seen from **another host**: the same plans store, the same origin
    /// and the same stand-in GitHub, and none of this host's own state — an empty runs root,
    /// a fresh `onevcs` state root holding only a clone of the origin registered under the
    /// same alias and this host's rules, its own launching session, and `HOSTNAME` set to
    /// `host`, which is the name the binary records as the host it drives on.
    ///
    /// What a cold host is: everything it can know about the project is what the store says,
    /// and everything it publishes goes through the one host every other host publishes
    /// through. It shares this world's scratch root and removes only its own directory under
    /// it when it is dropped, so the world it was made from is whole until that one goes.
    pub fn on_host(&self, host: &str) -> Self {
        self.on_host_with_identity(host, "https://github.com/owner/service.git")
    }

    /// A different host whose repository is registered under a different hosting identity.
    pub fn on_host_with_identity(&self, host: &str, identity: &str) -> Self {
        let _fixture = profile::span(profile::Category::Fixture);
        *live() += 1;
        let at = self.root.join("hosts").join(host);
        let home = at.join("onevcs-home");
        let runs = at.join("runs");
        for dir in [&home, &runs] {
            profile::fs::create_dir_all(dir).expect("a scratch directory");
        }
        let mut environment = self.environment.clone();
        environment.push(("HOSTNAME".to_owned(), host.to_owned()));
        let world = Self {
            root: self.root.clone(),
            runs,
            fakes: self.fakes.clone(),
            project: self.project.clone(),
            session: format!("{}-on-{host}", self.session),
            environment,
            path_ahead: self.path_ahead.clone(),
            scripted: self.scripted,
            home: Some(home.clone()),
        };
        let rules = self.onevcs_home().join("rules.yml");
        if rules.is_file() {
            profile::fs::copy(&rules, home.join("rules.yml")).expect("the host's rules are copied");
        }
        let origin = self.root.join("origin.git");
        if origin.is_dir() {
            git(
                &world,
                &at,
                &["clone", &origin.to_string_lossy(), "service"],
            );
            world.register(&at.join("service"), Some(identity));
        }
        world
    }

    /// The same world, with `dirs` ahead of everything else on every command's
    /// `PATH`, taken at construction as [`with_env`](World::with_env) is.
    #[must_use]
    pub fn with_path_ahead(mut self, dirs: &[PathBuf]) -> Self {
        self.path_ahead.extend_from_slice(dirs);
        self
    }

    /// The same world, with one more environment variable on every command it
    /// runs.
    ///
    /// Taken at construction rather than settable afterwards, so a world cannot
    /// change what it means halfway through a journey: `World::new(..).with_env(..)`
    /// reads as one statement of what this world is.
    #[must_use]
    pub fn with_env(mut self, key: &str, value: &str) -> Self {
        assert!(
            !key.is_empty() && !key.contains(['=', '\0']) && !value.contains('\0'),
            "a fixture environment assignment must be valid for a child process"
        );
        self.environment.push((key.to_owned(), value.to_owned()));
        self
    }

    /// The same world, with git's own trace of every git process a command of it
    /// starts — the engine's, and every one `onevcs` starts for it — appended to a
    /// file of the world's own, which [`git_started`](World::git_started) counts.
    ///
    /// Git's `GIT_TRACE2` in its brief form, the instrument the CI profile counts
    /// the engine's git with: one `start` line per process, written by git itself,
    /// so what is counted is what ran rather than what this crate meant to run.
    #[must_use]
    pub fn tracing_git(self) -> Self {
        let trace = self.root.join("git-trace2.txt");
        let trace = trace.to_string_lossy().into_owned();
        self.with_env("GIT_TRACE2", &trace)
            .with_env("GIT_TRACE2_BRIEF", "1")
    }

    /// How many git processes the commands of a [`tracing_git`](World::tracing_git)
    /// world started since the trace was last [forgotten](World::forget_git_trace)
    /// whose arguments — everything after the program, as git's trace quotes them —
    /// begin with `arguments`.
    pub fn git_started(&self, arguments: &str) -> usize {
        let trace = self.root.join("git-trace2.txt");
        let text = std::fs::read_to_string(&trace).unwrap_or_default();
        text.lines()
            .filter_map(|line| line.strip_prefix("start "))
            .filter_map(|started| started.split_once(' ').map(|(_, rest)| rest))
            .filter(|rest| rest.starts_with(arguments))
            .count()
    }

    /// Start [`git_started`](World::git_started)'s count again from nothing.
    pub fn forget_git_trace(&self) {
        let _ = std::fs::remove_file(self.root.join("git-trace2.txt"));
    }

    /// The same world, with every wait the binary runs at its shipped length: for a journey
    /// that proves a shipped value, or whose recorded telemetry a budget reads at the
    /// workload that budget's description states.
    #[must_use]
    pub fn at_shipped_time(self) -> Self {
        self.with_env(TIME_SCALE_ENV, "1")
    }

    /// The time scale this world's commands run at: the last [`TIME_SCALE_ENV`] it was
    /// given, and [`TIME_SCALE`] where it was given none.
    pub fn time_scale(&self) -> f64 {
        self.environment
            .iter()
            .rev()
            .find(|(key, _)| key == TIME_SCALE_ENV)
            .map_or(TIME_SCALE, |(_, value)| {
                value
                    .trim()
                    .parse()
                    .unwrap_or_else(|_| panic!("{TIME_SCALE_ENV}={value} is no scale"))
            })
    }

    /// A shipped `wait` at this world's scale: what the binary applies in its place.
    pub fn scaled(&self, wait: std::time::Duration) -> std::time::Duration {
        scaled_by(self.time_scale(), wait)
    }

    /// Shipped whole `seconds` at this world's scale, as a record states them.
    pub fn scaled_secs(&self, seconds: u64) -> u64 {
        scaled_secs_by(self.time_scale(), seconds)
    }

    /// The same world, with every process it starts measuring its clock-bound waits on a
    /// [`JourneyClock`] this journey moves on, rather than on the host's alone.
    #[must_use]
    pub fn on_journey_clock(self) -> Self {
        let clock = JourneyClock::at(&self.root);
        let dir = clock.dir.to_string_lossy().into_owned();
        // For the doubles that are handed no environment of the world's.
        profile::fs::write(
            self.fakes.join(onepipeline_testfakes::JOURNEY_CLOCK_FILE),
            &dir,
        )
        .expect("the doubles are told the journey's clock");
        self.with_env(CLOCK_ENV, &dir)
    }

    /// [`World::on_journey_clock`], with the binary's **backstops on real work** — a store
    /// call's deadline, the store's opening, a close-out's window — measured on that clock too,
    /// for a journey proving such a bound: moving the clock past one expires whatever it
    /// bounds, so a journey that only moves it to pass a schedule leaves them on the host's.
    #[must_use]
    pub fn on_journey_clock_with_backstops(self) -> Self {
        let world = self.on_journey_clock();
        profile::fs::write(world.root.join("journey-clock").join("deadlines"), "")
            .expect("the journey's clock carries backstops");
        world
    }

    /// The clock [`World::on_journey_clock`] put this world's processes on.
    pub fn clock(&self) -> JourneyClock {
        assert!(
            self.environment.iter().any(|(key, _)| key == CLOCK_ENV),
            "this world is not on a journey clock: build it with `World::on_journey_clock`"
        );
        JourneyClock {
            dir: self.root.join("journey-clock"),
        }
    }

    /// The same world, with the binary under test reaching its plans source through
    /// `crates/testfakes`' `scripted-source`: the real `local-md` plugin over the same
    /// folder, served over the store's own plugin protocol, which answers the one call a
    /// journey scripts with the source error a hosted destination answers with, or holds it
    /// open. Every call it is handed is recorded as `store` in [`World::invocations`].
    ///
    /// Only the run reaches it: [`World::store_call`] and every read built on it go straight
    /// to `local-md`, so what a journey reads back is never refused by what it scripted, and
    /// never counted among the calls the run made.
    #[must_use]
    pub fn through_scripted_source(mut self) -> Self {
        self.scripted = true;
        self
    }

    /// The same world, with every `git` its commands start counted first and then run as
    /// the real one: see [`World::git_starts`].
    ///
    /// The count is a two-line shell program placed ahead of everything on the world's
    /// `PATH`: it appends one line to the world's count, and then `exec`s the real `git`
    /// with its argv, environment and directory untouched — so a start counted is still
    /// one process, and one it could not count is one it does not run. Unix alone, where
    /// that `exec` is a replacement rather than a second process, and where `/bin/sh`
    /// runs it.
    #[cfg(unix)]
    pub fn counting_git(self) -> Self {
        let real = Self::resolved_on(&Command::new("git"), "git").expect("the host has a git");
        let counted = self.root.join("counted-git");
        std::fs::create_dir_all(&counted).expect("a directory for the counted git");
        let quoted = |path: &Path| format!("'{}'", path_text(path).replace('\'', "'\\''"));
        onepipeline_testfakes::executable(
            &counted.join("git"),
            format!(
                "#!/bin/sh\nprintf 'start\\n' >> {} || exit 70\nexec {} \"$@\"\n",
                quoted(&self.git_starts_log()),
                quoted(&real),
            ),
        );
        let path = path_leading_with(&[
            counted,
            onevcs_binary()
                .parent()
                .expect("onevcs has a directory")
                .to_path_buf(),
        ]);
        self.with_env("PATH", path.to_str().expect("a PATH this host can spell"))
    }

    /// The file [`counting_git`](World::counting_git) counts each start into.
    #[cfg(unix)]
    pub fn git_starts_log(&self) -> PathBuf {
        self.root.join("git-starts.log")
    }

    /// How many `git` processes this world's commands have started so far, where it
    /// was made with [`counting_git`](World::counting_git).
    #[cfg(unix)]
    pub fn git_starts(&self) -> usize {
        std::fs::read_to_string(self.git_starts_log())
            .unwrap_or_default()
            .lines()
            .count()
    }

    /// The settings that declare this world's plans source to the binary under test.
    fn plans_source(&self) -> Vec<(String, String)> {
        let prefix = format!("ONETASKGRAPH_SOURCES__{}", STORE_SOURCE.to_uppercase());
        if !self.scripted {
            return vec![
                (format!("{prefix}__PLUGIN"), "local-md".to_owned()),
                (store_root_env(), path_text(&self.store())),
            ];
        }
        vec![
            (format!("{prefix}__PLUGIN"), "subprocess".to_owned()),
            (
                format!("{prefix}__CONFIG__COMMAND"),
                path_text(&double("scripted-source")),
            ),
            (
                format!("{prefix}__CONFIG__SETTINGS__ROOT"),
                path_text(&self.store()),
            ),
            (
                format!("{prefix}__CONFIG__SETTINGS__SCRIPT"),
                path_text(&self.fakes),
            ),
            // A held call outlasts whatever a journey measures around it — a copy past the
            // sixty-second floor included — so the protocol's own per-request deadline is
            // not what ends one.
            (
                format!("{prefix}__CONFIG__DEADLINE_MS"),
                "900000".to_owned(),
            ),
        ]
    }

    /// The register of process groups this world's teardown ends: every group a
    /// process this world started made, and every group this test made itself
    /// through [`own_group`](World::own_group).
    pub fn process_groups(&self) -> PathBuf {
        self.root.join("process-groups")
    }

    /// Spawn `command` leading a process group of its own, which this world's
    /// teardown then ends with everything in it, whatever has exited by then.
    ///
    /// For a process whose descendants may outlive it — a `flow run` whose
    /// program detaches a child, a landing killed mid-push — because a
    /// descendant whose parent has exited is out of the teardown's walk of this
    /// test's descendants, and never out of its group.
    #[cfg(unix)]
    pub fn spawn_owned(&self, command: &mut Command) -> std::io::Result<profile::process::Child> {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
        let child = command.spawn()?;
        self.own_group(child.id());
        Ok(child)
    }

    /// Register `pgid`, a process group this test has just made, in this world's
    /// [`process_groups`](World::process_groups).
    pub fn own_group(&self, pgid: u32) {
        onepipeline_testfakes::containment::own_group_in(&self.process_groups(), pgid)
            .unwrap_or_else(|error| panic!("{error}"));
    }

    /// The `onepipeline` binary, wired to this world.
    pub fn cmd(&self, args: &[&str]) -> Command {
        self.cmd_on(&binary(), args)
    }

    /// Another `onepipeline` executable, wired to this world exactly as the build
    /// under test is.
    ///
    /// For the one journey whose claim is about a release rather than this build:
    /// `recorded_channel` captures what a published binary answers over the same
    /// world this build is then held to, so the two answers differ in the binary
    /// and nothing else.
    pub fn cmd_on(&self, program: &Path, args: &[&str]) -> Command {
        let mut command = Command::new(program);
        let path = path_leading_with(
            &self
                .path_ahead
                .iter()
                .cloned()
                .chain([onevcs_binary()
                    .parent()
                    .expect("onevcs has a directory")
                    .to_path_buf()])
                .collect::<Vec<_>>(),
        );
        command
            .args(args)
            .env("PATH", path)
            // Where every process this command starts registers a process group it
            // makes, so the world's teardown reaches the group after its maker has
            // exited. See [`Drop for World`](World).
            .env(
                onepipeline_testfakes::containment::GROUPS_VARIABLE,
                self.process_groups(),
            )
            .env("ONEPIPELINE_RUNS_DIR", &self.runs)
            // The store every plan in this world is read out of: one `local-md`
            // source rooted in the world's own directory, declared through
            // `onetaskgraph`'s own environment layer so no configuration file is
            // discovered from wherever the test process happens to be running.
            // `XDG_CONFIG_HOME` is redirected for the same reason — the
            // operator's own sources are not this world's. The store is linked into
            // the binary under test, so this environment is all it reads.
            .env("XDG_CONFIG_HOME", self.root.join("xdg"))
            // And the state directory, for the same reason one layer down:
            // every dispatch the engine starts runs with oneharness history on,
            // and where the store lives is the *repository's* say, never the
            // engine's — so with nothing else configured oneharness resolves
            // its platform default, `<state dir>/oneharness/history`, and
            // that is the operator's own store unless this points it here. See
            // [`history_store`](World::history_store) and [`STATE_HOME_ENV`].
            .env(STATE_HOME_ENV, self.state_home())
            // And onepipeline's own state root, on every platform: the stop
            // guard's memory and `unpublished`'s acknowledgements resolve from
            // `XDG_STATE_HOME`, Windows included, falling back to the home
            // directory's `.local/state`. Redirecting only `%LOCALAPPDATA%` there
            // left both in the runner's own home, where a journey writing an
            // acknowledgement under [`state_home`](World::state_home) never
            // reached the binary reading it.
            .env("XDG_STATE_HOME", self.state_home())
            // And nothing of the operator's own oneharness history settings: a
            // journey inherits only what it sets, so an `ONEHARNESS_HISTORY_DIR`
            // in the shell that ran the suite cannot land a launch's sessions in
            // the operator's store, and a label set there cannot ride into what a
            // journey asserts a launch composed.
            .env_remove(onepipeline::agents::HISTORY_ENV)
            .env_remove(onepipeline::agents::HISTORY_DIR_ENV)
            .env_remove(onepipeline::agents::POINTER_FILE_ENV)
            .env_remove(onepipeline::agents::LABELS_ENV)
            // And the node *this* suite's own dispatch is of: `onepipeline ask`
            // reads it as the node a question is about when none is named, and a
            // journey asking outside any dispatch names its node itself.
            .env_remove("ONEPIPELINE_NODE_ID");
        // And nothing of the operator's own `onetaskgraph` environment layer: a
        // `ONETASKGRAPH_SOURCES__…` in the shell that ran the suite would add the
        // operator's sources to this world's store — or, half-declared, refuse its
        // configuration outright — so a world reads only the sources it sets below.
        for (name, _) in std::env::vars_os() {
            if name.to_string_lossy().starts_with("ONETASKGRAPH_") {
                command.env_remove(name);
            }
        }
        command
            // The world's own store configuration, as an operator's declares it: its plans
            // source is the default every read that names no source addresses. A qualified
            // plan id needs no default to be read; see `Store::tasks`.
            .env("ONETASKGRAPH_DEFAULT_SOURCES", STORE_SOURCE)
            .envs(self.plans_source())
            .env(
                "ONEPIPELINE_ONEAGENTGRAPH_BIN",
                double("fake-oneagentgraph"),
            )
            // `onevcs` is linked into the binary under test, so every command
            // below carries the state root, the git configuration, and the host
            // stand-in that library reads — including the ones that never touch a
            // repository, because a command that reached the operator's own
            // `~/.onevcs` would be a test writing outside its world.
            .env("ONEVCS_HOME", self.onevcs_home())
            .env("ONEVCS_GH", double("fake-gh"))
            // What a `change-auto` publication waits for the host to answer.
            // `onevcs` polls its checks and its merge for an hour by default —
            // a bound written for a repository whose CI is doing the work. Here
            // the host is a program that answers instantly, so the wait proves
            // nothing and the bound is only how long a journey about a host that
            // never answers takes to reach its ending.
            //
            // Two seconds is not a race with that host: the watch completes a
            // whole iteration — ask the checks, then ask whether it merged —
            // before it ever consults the bound, so a host that has an answer
            // gives it however slow the machine is. What the bound decides is
            // only how long a host with *no* answer is waited on.
            .env("ONEVCS_CHECKS_TIMEOUT_SECONDS", "2")
            .env("ONEVCS_CHECKS_POLL_SECONDS", "0.05")
            .env("GIT_CONFIG_GLOBAL", self.gitconfig())
            .env("GIT_AUTHOR_NAME", GIT_WHO)
            .env("GIT_AUTHOR_EMAIL", GIT_EMAIL)
            .env("GIT_COMMITTER_NAME", GIT_WHO)
            .env("GIT_COMMITTER_EMAIL", GIT_EMAIL)
            .env(SCRIPT_DIR_ENV, &self.fakes)
            // Where a dispatched double reaches this crate's own channel: the
            // `ask-manager` wrapper a worker asks its manager through runs
            // `onepipeline`, and the build under test is the one it has to run.
            .env(CLI_BIN_ENV, binary())
            .env("ONEPIPELINE_LAUNCHER", "e2e")
            .env("ONEPIPELINE_LAUNCHER_SESSION", &self.session)
            .env("ONEPIPELINE_PROJECT_DIR", &self.project)
            .env(
                "ONEPIPELINE_NODE_GRAPH",
                repo_file("graphs/node-scope.yaml"),
            )
            // Backoff is what the retry waits, not what it proves: a test that
            // slept the real five seconds would be measuring the sleep.
            .env("ONEPIPELINE_BOUNDARY_BACKOFF_SECONDS", "0")
            .env("ONEPIPELINE_REPLY_TIMEOUT_SECONDS", "20")
            // A held dispatch has to outlast the test holding it. The double's
            // own default is shorter than [`World::until`]'s deadline, so on a
            // host slow enough to matter the hold quietly expires, the node
            // completes, the run settles, and the test fails several steps later
            // on something that reads like a real defect — a reply refused
            // because the run it names had settled. Set above `until`'s deadline
            // so a rendezvous nobody releases fails as the timeout it is, with
            // the evidence `until` prints.
            .env(RENDEZVOUS_SECONDS_ENV, "180")
            // Every wait the binary runs on a shipped default or a fixed constant, at
            // [`TIME_SCALE`]. Before `self.environment`, so a world that says otherwise —
            // [`World::at_shipped_time`] — is the one that holds.
            .env(TIME_SCALE_ENV, TIME_SCALE_SETTING)
            .env(REVIEW_WAIT_ENV, "120000")
            // The asker *this* suite's own dispatch was given. This suite runs
            // inside a dispatch of the very system it is a library for, and a
            // leaked value would make every `onemessagebus serve` a journey starts one
            // listener of one asker — so two sessions a journey means as
            // strangers would take each other's questions back over, and the
            // scoping under test would be true of nothing the journey ran. A
            // journey that means them as one asker says so with `.env` of its
            // own; what a genuine dispatch carries is composed per dispatch by
            // `executor` and is untouched by this.
            .env_remove(onepipeline::channel::ASKER_ENV)
            // And the session that dispatch works in, for the same reason: the
            // engine hands `ONEVCS_SESSION` to a lifecycle node's dispatch alone,
            // so a direct node's dispatch that inherited the outer one read as
            // working in a session no run of this world opened.
            // `a_journey_run_inside_a_dispatch_hands_none_of_its_session_to_the_run`
            // holds it. Spelled out because the engine's own name for it is not
            // public.
            .env_remove("ONEVCS_SESSION")
            // And the wake budget a supervising host exports: every journey about
            // `watch`, `unwatched` or `stop-guard` without one means a host that sets
            // none, and one about the budget sets it with `.env` of its own.
            .env_remove(onepipeline::cli::WAKE_BUDGET_ENV)
            // And the flow this suite may itself be running in: a journey about
            // flows starts its own, and every other one means a launch in none.
            .env_remove(onepipeline::cli::FLOW_ENV)
            // And the branch-name template a host may export: a journey about the
            // shipped default means a launch that names none, and one about the
            // variable sets it with `.env` of its own.
            .env_remove(onepipeline::branchname::ENVIRONMENT)
            // And the template root and the rendered-only check a host may export, for
            // the same reason: a journey about either sets it with `.env` of its own.
            .env_remove(onepipeline::templates::ROOT_ENVIRONMENT)
            .env_remove(onepipeline::templates::REQUIRE_RENDERED_ENVIRONMENT)
            .envs(self.environment.iter().map(|(k, v)| (k, v)))
            .stdin(Stdio::null());
        command
    }

    /// Run a command to completion.
    pub fn run(&self, args: &[&str]) -> Run {
        Run::of(
            self.cmd(args).output().expect("the binary runs"),
            args,
            self,
        )
    }

    /// Run a command to completion, recording what each of its renders did.
    ///
    /// The record goes to `path` and nowhere else, so a journey measuring three
    /// renders gives each its own file. Per invocation rather than per world,
    /// because [`with_env`](World::with_env) consumes the world and the renders
    /// being compared are three commands against one.
    pub fn run_recording_renders(&self, path: &Path, args: &[&str]) -> Run {
        Run::of(
            self.cmd(args)
                .env(RENDER_COST_ENV, path)
                .output()
                .expect("the binary runs"),
            args,
            self,
        )
    }

    /// The same, from a chosen working directory.
    ///
    /// For the one journey whose claim is about *where* a path is resolved: a
    /// command that inherited this test process's directory would resolve a
    /// relative path against the crate root and prove nothing.
    pub fn run_from(&self, dir: &Path, args: &[&str]) -> Run {
        Run::of(
            self.cmd(args)
                .current_dir(dir)
                .output()
                .expect("the binary runs"),
            args,
            self,
        )
    }

    /// Read this world's project tasks back through the store the engine links.
    pub fn store_tasks(&self, project: &str) -> Vec<Value> {
        let id = global(project);
        self.store_call(|engine| async move {
            let mut items = Vec::new();
            let mut token = None;
            let mut seen = std::collections::HashSet::new();
            loop {
                let request = onetaskgraph_core::TaskRequest {
                    sources: vec![id.source.clone()],
                    filters: onetaskgraph_core::Filters::default(),
                    priorities: Vec::new(),
                    metadata: Vec::new(),
                    origin: None,
                    projected: Vec::new(),
                    project: onetaskgraph_core::ProjectSelector::Qualified(id.clone()),
                    commented_since: None,
                    include_members: false,
                    paging: onetaskgraph_core::Paging {
                        limit: std::num::NonZeroU32::new(500).expect("not zero"),
                        token,
                    },
                };
                let page = engine
                    .tasks(&request)
                    .await
                    .unwrap_or_else(|error| panic!("the store reads the tasks of {id}: {error}"));
                assert!(
                    page.errors.is_empty(),
                    "the store read the tasks of {id} in part: {:?}",
                    page.errors
                );
                items.extend(
                    page.items
                        .iter()
                        .map(|task| serde_json::to_value(task).expect("a store task renders")),
                );
                match page.next {
                    // A token the store has already handed back would read the same page
                    // again, forever, so it is refused rather than followed.
                    Some(next) => {
                        assert!(
                            seen.insert(next.clone()),
                            "the store handed back the tasks page token {next:?} for {id} again"
                        );
                        token = Some(next);
                    }
                    None => return items,
                }
            }
        })
    }

    /// The store the binary under test links, configured exactly as [`World::cmd`]
    /// configures it for that binary — plus whatever [`World::with_env`] added, so a journey
    /// that configured a second source reads and writes through it here as the run does —
    /// and one call driven against it.
    ///
    /// The engine is built afresh for the call, as the engine under test builds one per
    /// logical command, so a read here never answers from an earlier one's snapshot.
    pub fn store_call<T, Fut>(&self, call: impl FnOnce(onetaskgraph_core::Engine) -> Fut) -> T
    where
        Fut: std::future::Future<Output = T>,
    {
        self.store_call_with(&[], call)
    }

    /// The same, with `settings` — `ONETASKGRAPH_*` variables — layered over this world's
    /// own, for a journey that states a source of its own for one call.
    pub fn store_call_with<T, Fut>(
        &self,
        settings: &[(&str, &str)],
        call: impl FnOnce(onetaskgraph_core::Engine) -> Fut,
    ) -> T
    where
        Fut: std::future::Future<Output = T>,
    {
        let mut environment: Vec<(String, String)> = vec![
            (
                "XDG_CONFIG_HOME".to_owned(),
                path_text(&self.root.join("xdg")),
            ),
            ("HOME".to_owned(), path_text(&self.root)),
            // The same default the binary under test is configured with, above.
            (
                "ONETASKGRAPH_DEFAULT_SOURCES".to_owned(),
                STORE_SOURCE.to_owned(),
            ),
            (
                format!(
                    "ONETASKGRAPH_SOURCES__{}__PLUGIN",
                    STORE_SOURCE.to_uppercase()
                ),
                "local-md".to_owned(),
            ),
            (store_root_env(), path_text(&self.store())),
        ];
        environment.extend(
            self.environment
                .iter()
                .filter(|(key, _)| key.starts_with("ONETASKGRAPH_"))
                .cloned(),
        );
        environment.extend(
            settings
                .iter()
                .map(|(key, value)| ((*key).to_owned(), (*value).to_owned())),
        );
        let loaded = onetaskgraph_core::config::load(
            &self.root,
            &onetaskgraph_core::Environment::from_pairs(environment),
            &onetaskgraph_core::config::Layer::default(),
        )
        .unwrap_or_else(|error| panic!("this world's store configuration loads: {error}"));
        let engine = onetaskgraph_core::Engine::build(&loaded.config, &loaded.secrets);
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("a runtime for one store call")
            .block_on(call(engine))
    }

    /// Copy a project's metadata onto its same-titled local counterpart through the store.
    pub fn copy_project_metadata(&self, project: &str, destination: &str) {
        let project = global(project);
        let destination = onetaskgraph_plugin_api::SourceName::new(destination).unwrap();
        let report = self.store_call(|engine| async move {
            engine
                .copy(&onetaskgraph_core::CopyRequest {
                    items: onetaskgraph_core::CopyItems::new(vec![project]).unwrap(),
                    scope: onetaskgraph_core::CopyScope::Projects {
                        tasks: false,
                        documents: false,
                    },
                    destination,
                    status_policy: onetaskgraph_core::StatusPolicy::Source,
                    target_task: None,
                    into: None,
                    match_by: Some(onetaskgraph_core::MatchBy::Title),
                    recreate: false,
                    create: false,
                    dry_run: false,
                    comments: false,
                    no_link: false,
                    expect: None,
                    statuses: Vec::new(),
                    conditions: onetaskgraph_core::CopyConditions::default(),
                })
                .await
                .expect("the real store copies the project")
        });
        assert!(
            report
                .items
                .iter()
                .any(|item| item.action.destination().is_some()),
            "{report:?}"
        );
    }

    /// Read this world's project back through the store the engine links, as the page a
    /// `show` of it answers.
    pub fn store_project(&self, project: &str) -> Value {
        let answer = self
            .store_answers_project(project)
            .unwrap_or_else(|why| panic!("the store reads {project}: {why}"));
        json!({"items": answer.items, "next": answer.next})
    }

    /// The store's own answer to a read of one project, or why it gave none: a failure the
    /// engine refused the call with, or the sources that could not answer.
    pub fn store_answers_project(
        &self,
        project: &str,
    ) -> Result<
        onetaskgraph_core::QueryResponse<
            onetaskgraph_core::Qualified<onetaskgraph_plugin_api::Project>,
        >,
        String,
    > {
        let id = global(project);
        self.store_call(|engine| async move {
            let answer = engine
                .project(&id)
                .await
                .map_err(|error| error.to_string())?;
            if answer.errors.is_empty() {
                Ok(answer)
            } else {
                Err(format!("{:?}", answer.errors))
            }
        })
    }

    /// The labels this world's project holds on each of its tasks, by node id.
    ///
    /// Keyed by `onepipeline.id` rather than by the store's own task id, because the
    /// question a journey asks is whether the label a person put on *this node's* issue
    /// survived a projection — and a projection is free to have written the task under a
    /// different store id than the one it was authored at.
    pub fn store_task_labels(&self, project: &str) -> BTreeMap<String, Value> {
        self.store_tasks(project)
            .into_iter()
            .map(|task| {
                (
                    task["item"]["metadata"]["onepipeline.id"]
                        .as_str()
                        .expect("a projected task names its node")
                        .to_owned(),
                    task["item"]["labels"].clone(),
                )
            })
            .collect()
    }

    /// Read one projected task's dependency edges through the store the engine links.
    pub fn store_deps(&self, task: &str) -> Vec<Value> {
        let id = global(task);
        self.store_call(|engine| async move {
            let mut edges = Vec::new();
            let mut token = None;
            let mut seen = std::collections::HashSet::new();
            loop {
                let request = onetaskgraph_core::DependencyRequest {
                    id: id.clone(),
                    direction: onetaskgraph_plugin_api::Direction::DependsOn,
                    completeness: onetaskgraph_core::Completeness::Required,
                    paging: onetaskgraph_core::Paging {
                        limit: std::num::NonZeroU32::new(500).expect("not zero"),
                        token,
                    },
                };
                let page = engine
                    .task_dependencies(&request)
                    .await
                    .unwrap_or_else(|error| panic!("the store reads the edges of {id}: {error}"));
                assert!(page.errors.is_empty(), "{:?}", page.errors);
                edges.extend(
                    page.items
                        .iter()
                        .map(|edge| serde_json::to_value(edge).expect("an edge renders")),
                );
                match page.next {
                    // A token the store has already handed back would read the same page
                    // again, forever, so it is refused rather than followed.
                    Some(next) => {
                        assert!(
                            seen.insert(next.clone()),
                            "the store handed back the edges page token {next:?} for {id} again"
                        );
                        token = Some(next);
                    }
                    None => return edges,
                }
            }
        })
    }

    /// The `onepipeline` binary with the **real** `oneagentgraph` behind that one
    /// seam, and the stand-in moved below it.
    ///
    /// Only that seam: the host stand-in [`cmd`](World::cmd) wires up stays, so
    /// these journeys need no credential, and they name no lifecycle node —
    /// what they are about is the dispatch. `oneagentgraph` resolves the graph,
    /// prepares the member, and supervises it for real, and what stands in is
    /// below it, at whichever process that library's own documented overrides
    /// name — neither of which knows anything about this crate.
    ///
    /// **Which process depends on the member kind**, and both are set here so a
    /// journey writing either graph gets the right one without having to know
    /// that. A single-sided member's turn is an `oneharness_core` library call,
    /// so the only process under it is the harness, and the stand-in is the paid
    /// model turn alone. A two-party member's conversation spawns one
    /// `oneharness` per side per turn — onejudge's spawning seam, which
    /// `oneagentgraph` puts it on by installing the spawn hook it reaps a paid
    /// harness through — so the stand-in there is that process, one layer up.
    ///
    /// Removing `ONEPIPELINE_ONEAGENTGRAPH_BIN` is what puts these
    /// journeys on the **default** path, where every verb is a library call —
    /// including the detached launch, which retains a process because a
    /// scheduler thread cannot outlive the launcher that is about to exit, and
    /// retains *this binary* at its own `drive` verb so that process composes
    /// the same build. Nothing here resolves `oneagentgraph` by name any more.
    ///
    /// The sibling's directory still leads the `PATH` because two journeys ask
    /// that binary a question of their own, and because a host with an install
    /// of its own must not be able to answer one. What a journey states about
    /// resolving *nothing* by name says so with [`World::empty_path`].
    pub fn agentgraph_cmd(&self, args: &[&str]) -> Command {
        self.agentgraph_cmd_on(&binary(), args)
    }

    /// [`agentgraph_cmd`](World::agentgraph_cmd) for another `onepipeline`
    /// executable, wired to this world and the real stack exactly as the build
    /// under test is — for `tests/journal_workload`, which measures the release
    /// build rather than this one.
    pub fn agentgraph_cmd_on(&self, program: &Path, args: &[&str]) -> Command {
        let mut command = self.cmd_on(program, args);
        command
            .env_remove("ONEPIPELINE_ONEAGENTGRAPH_BIN")
            .env(
                "PATH",
                path_leading_with(
                    &self
                        .path_ahead
                        .iter()
                        .cloned()
                        .chain([
                            oneagentgraph_binary()
                                .parent()
                                .expect("oneagentgraph has a directory")
                                .to_path_buf(),
                            onevcs_binary()
                                .parent()
                                .expect("onevcs has a directory")
                                .to_path_buf(),
                        ])
                        .collect::<Vec<_>>(),
                ),
            )
            // `oneharness` itself: the executable a two-party member's composed
            // provider block names, and the one an in-flight redirection is
            // delivered by. No single-sided turn comes through it.
            .env("ONEAGENTGRAPH_ONEHARNESS_BIN", double("fake-oneharness"))
            // The paid turn, at oneharness's own per-harness binary seam. A
            // single-sided member's turn is an `oneharness_core` library call
            // from `oneagentgraph 0.2.18` on, so `ONEAGENTGRAPH_ONEHARNESS_BIN`
            // above does not stand between that member and a provider — the
            // only process left below the library is the harness its identity
            // chain selects, which is this one. Set here rather than only in the
            // graphs' `oneharness.toml`, because a journey that writes its own
            // config would otherwise reach for a `claude` nobody in this suite
            // chose; the environment beats a config-file `bin`, so one value
            // covers every member of every graph a journey writes — **unless the
            // config selects a variant** (`claude-code:<name>`): oneharness reads
            // this override by the composed id, so a variant is not covered and
            // a config naming one must name `[harness.claude-code] bin` itself,
            // as `dispatch_env_hook.rs` does, or it runs the real `claude`.
            .env("ONEHARNESS_BIN_CLAUDE_CODE", double("fake-claude"))
            // The candidate this suite's identity chains are written to fall
            // *through*, named at the same seam so that it is a fact of the
            // launch rather than a fact of the developer's machine. The chain a
            // fall-through journey writes is only a chain if its first candidate
            // is missing, and the inherited `PATH` still follows the entries
            // above — so on a host that has `codex` installed, oneharness
            // resolved it, the chain stepped past nothing, and the journey
            // failed on a premise the test could not see was false. It also
            // stopped that host from spending a *real* codex turn, which is what
            // the `env_remove`s below guard the same launch against. A journey
            // that wants Codex *answering* names `fake-codex` on its own launch.
            .env("ONEHARNESS_BIN_CODEX", self.uninstalled_harness())
            .env("ONEAGENTGRAPH_STATE_DIR", self.graph_state())
            .env(
                "ONEPIPELINE_NODE_GRAPH",
                self.graphs().join("node-scope.yaml"),
            )
            // This suite runs inside a dispatch of the very system it is a
            // library for, and that dispatch exports its own harness selection.
            // A leaked value would put a member on an identity — and a bill —
            // nobody in this test chose.
            .env_remove("ONEHARNESS_HARNESSES")
            .env_remove("ONEHARNESS_MODEL")
            .env_remove("ONEHARNESS_MODELS")
            .env_remove("ONEHARNESS_MODE")
            // And the scratch directory *this* suite's own dispatch was given,
            // for the same reason one step further in: a turn with no scratch of
            // its own reads this variable as the one it was handed. Every turn a
            // journey launches is then holding a directory, and the outer
            // dispatch's at that — so a supervisory member arrives at
            // `concurrent_dispatches_each_hold_their_own_scratch_directory_throughout`'s
            // barrier as a third party, and the set of directories live at one
            // instant holds one belonging to no dispatch under test. What a
            // dispatch is given is composed per dispatch by `executor`, so
            // removing it here leaves every genuine one untouched.
            .env_remove("ONEPIPELINE_NODE_SCRATCH_DIR");
        command
    }

    /// Where a harness this suite wants **not** installed would be.
    ///
    /// Inside the world, and under a directory nothing ever creates: a path that
    /// does not resolve is what oneharness reads as a candidate it cannot run,
    /// and one scoped to this world cannot be brought into existence by
    /// something an operator has on their host.
    fn uninstalled_harness(&self) -> PathBuf {
        self.root.join("harnesses-not-installed").join("codex")
    }

    /// Run a command against the real `oneagentgraph`.
    pub fn run_on_agentgraph(&self, args: &[&str]) -> Run {
        Run::of(
            self.agentgraph_cmd(args).output().expect("the binary runs"),
            args,
            self,
        )
    }

    /// The platform state directory every command in this world resolves —
    /// [`STATE_HOME_ENV`] and `XDG_STATE_HOME`, per world — so a process that
    /// resolves a default under it writes here and never under the operator's
    /// `~/.local/state` or `%LOCALAPPDATA%`.
    pub fn state_home(&self) -> PathBuf {
        self.root.join("xdg-state")
    }

    /// Where a oneharness in this world writes its history when nothing names
    /// a store: the platform default under [`state_home`](World::state_home),
    /// spelled as that library spells it. A journey about *where* the store is
    /// reads a launch's pointer lines rather than this; this is what such a
    /// journey holds the unconfigured case to.
    pub fn history_store(&self) -> PathBuf {
        self.state_home().join("oneharness").join("history")
    }

    /// Record `texts` as words the person behind this world's launching session said
    /// there, in the history store its commands read with nothing configured
    /// ([`history_store`](World::history_store)): what a reply or a human-item action
    /// recorded as the user's words is held to.
    pub fn said(&self, texts: &[&str]) {
        for text in texts {
            oneharness_core::io::history::record_user_turn(
                &self.history_store(),
                "claude-code",
                &self.session,
                text,
                oneharness_core::domain::history::HistoryLabels::default(),
            )
            .unwrap_or_else(|why| panic!("the session's words record: {why}"));
        }
    }

    /// The state root `onevcs` keeps everything under.
    ///
    /// Per world, so a journey's registry, sessions, streams, and locks are its
    /// own and never the operator's `~/.onevcs`.
    pub fn onevcs_home(&self) -> PathBuf {
        self.home
            .clone()
            .unwrap_or_else(|| self.root.join("onevcs-home"))
    }

    /// A repository this world's lifecycle nodes publish from.
    ///
    /// A bare origin, a checkout of it registered against that origin, and the
    /// rules file that decides how work published from it lands. The checkout is
    /// named `service`, which is the alias `onevcs` registers it under and
    /// therefore what [`lifecycle`] names as its `repo`.
    ///
    /// `publication` is the policy — `local-direct` reaches the base with git
    /// alone and asks no host for anything; a `change-*` policy opens a change
    /// request through [`ONEVCS_GH`](World::cmd)'s stand-in.
    ///
    /// `pre_push` is the repository's **own `pre-push` hook**, which is what
    /// verifies a local-publishing change now that nothing in this stack runs a
    /// gate of its own: `onevcs` names none, and a remote-publishing identity is
    /// verified by the host's required checks instead. `&[]` installs no hook,
    /// which is a repository whose merge path lets every publishing push
    /// through; a journey that needs verification to *refuse* states the argv
    /// [`hook_script`] writes here, and one that needs it to *hold* the push
    /// states [`held_publication`]'s, which is let through however that journey
    /// ends. A journey that means to *abandon* a hold reaches for
    /// [`abandonable_hook_script`], which exists on Unix alone.
    ///
    /// The hook is installed through `core.hooksPath` on the checkout rather
    /// than as tracked content, because a file in the tree would be published by
    /// the very journeys that install it. `onevcs` carries that setting into the
    /// clone a session cuts — `git clone` copies no repository-local config — so
    /// the hook git runs at the publishing push is this one.
    pub fn repository(&self, publication: &str, pre_push: &[&str]) -> Repository {
        let _fixture = profile::span(profile::Category::Fixture);
        let origin = self.root.join("origin.git");
        let checkout = self.root.join("service");
        let home = self.onevcs_home();
        for dir in [&origin, &home] {
            profile::fs::create_dir_all(dir).expect("a scratch directory");
        }
        let remote = seed_repository(self, &origin, &checkout, SERVICE_README);

        // Version 4: no `gate:` in it at all — what verifies a change is the
        // repository's own merge path, so the rules file says how the change is
        // published and whether it needs approving — and every repository of this
        // world's one owner declared private, as an operator states it. The host's
        // own answer is a GitHub read the `gh` stand-in cannot give, and an unanswered
        // one leaves a repository `unknown`: screened for private terms at every
        // publication, the repository's own name among them.
        profile::fs::write(
            home.join("rules.yml"),
            format!(
                "version: 4\nrules:\n  - match: {{owner: owner}}\n    visibility: private\n\
                 default:\n  publication: {publication}\n  approvals: none\n"
            ),
        )
        .expect("the rules file is written");

        if !pre_push.is_empty() {
            let hooks = hooks_dir(self);
            profile::fs::create_dir_all(&hooks).expect("a hooks directory");
            install_hook(&hooks.join("pre-push"), pre_push);
            set_hooks_path(&checkout, &hooks);
        }

        // A hosted origin, so the identity resolves to a host slug and a
        // `change-*` policy has somewhere to open a change request. It names the
        // identity and nothing else: the clone a session cuts takes its remote
        // from the *checkout*, which points at the bare origin above, so every
        // fetch and push this journey makes stays on this disk.
        self.register_seeded(&checkout, "https://github.com/owner/service.git", &remote);
        Repository { origin, checkout }
    }

    /// A **second** repository, beside [`repository`](World::repository)'s own.
    ///
    /// A journey about a dependency that lands *outside* a node's own repository
    /// needs two identities to tell apart, and one origin cannot be two. It takes
    /// no publication policy and installs no hook: the rules file the first
    /// repository wrote is this **host's**, so it already decides how work
    /// published from either of them lands. Call it after that one.
    ///
    /// The alias is what `onevcs` registers the checkout under and therefore what
    /// a plan node names as its `repo`.
    pub fn extra_repository(&self, alias: &str) -> Repository {
        let _fixture = profile::span(profile::Category::Fixture);
        let origin = self.root.join(format!("{alias}.git"));
        let checkout = self.root.join(alias);
        let remote = seed_repository(
            self,
            &origin,
            &checkout,
            &format!("the {alias} repository\n"),
        );
        self.register_seeded(
            &checkout,
            &format!("https://github.com/owner/{alias}.git"),
            &remote,
        );
        Repository { origin, checkout }
    }

    /// Install a repository's **own `commit-msg` hook**: the subject policy every
    /// publication into it is held to.
    ///
    /// The rule it states is the one this stack keeps meeting — a repository that
    /// cuts a release for a feature, a fix, or a performance change, so a subject
    /// of any other type merges green and never cuts one. It reads the subject
    /// and nothing else, because that is the only thing there is to read where it
    /// is asked: `onevcs` puts a change request's title to this hook with no
    /// index, no diff and no branch, and so does the loader that refuses the
    /// title before the dispatch is paid for.
    ///
    /// Through `core.hooksPath` for [`repository`](World::repository)'s reason —
    /// a file in the tree would be published by the journeys that install it —
    /// and set here as well as there, because a repository that installed no
    /// `pre-push` hook has never had that setting written.
    pub fn commit_msg_hook(&self, repository: &Repository) {
        let _fixture = profile::span(profile::Category::Fixture);
        let hooks = hooks_dir(self);
        profile::fs::create_dir_all(&hooks).expect("a hooks directory");
        let path = hooks.join("commit-msg");
        onepipeline_testfakes::executable(&path, COMMIT_MSG_POLICY);
        git(
            self,
            &repository.checkout,
            &["config", "core.hooksPath", &hooks.to_string_lossy()],
        );
    }

    /// Commit a **release probe** into a repository, and say what it answers.
    ///
    /// The `script` form of a probe is a file the repository being released
    /// carries, run as a direct subprocess from the publication checkout on its
    /// base branch — so it is committed and pushed here rather than dropped in
    /// the tree. What it prints is whatever [`releases`](World::releases) later
    /// writes to the returned path, so one committed script answers "nothing is
    /// released", "0.1.0 is", and "0.2.0 is" as a journey moves through them; an
    /// absent file is a target with no release, which is an answer.
    ///
    /// Every run of it also leaves a line in the file
    /// [`probe_runs`](World::probe_runs) counts, so a journey about *how often*
    /// this host asks has something to assert on: a probe is a subprocess, and
    /// how many of them one release costs is behaviour rather than an internal.
    ///
    /// Returns the script's name relative to the repository root — which is what
    /// the release-targets document names it by — and the file its answer is
    /// written to.
    pub fn probe_in(&self, repository: &Repository, name: &str) -> (String, PathBuf) {
        self.probe_at(repository, name, probe_script().0)
    }

    /// The same, committed under a script name of its own — `<name>-probe.sh`, or
    /// `.bat` — so one repository can carry a probe per release target, each
    /// answering from its own file.
    pub fn probe_for_target(&self, repository: &Repository, name: &str) -> (String, PathBuf) {
        let script = format!("{name}-{}", probe_script().0);
        self.probe_at(repository, name, &script)
    }

    fn probe_at(&self, repository: &Repository, name: &str, script: &str) -> (String, PathBuf) {
        let _fixture = profile::span(profile::Category::Fixture);
        let answer = self.root.join(format!("{name}.version"));
        let (_, body) = probe_script();
        let path = repository.checkout.join(script);
        onepipeline_testfakes::executable(
            &path,
            body.replace("@VERSION_FILE@", &answer.to_string_lossy())
                .replace("@RUNS_FILE@", &self.probe_runs_file(name).to_string_lossy()),
        );
        git(self, &repository.checkout, &["add", "-A"]);
        git(
            self,
            &repository.checkout,
            &["commit", "-m", "chore: carry a release probe"],
        );
        git(self, &repository.checkout, &["push", "origin", "main"]);
        (script.to_owned(), answer)
    }

    /// How many times the probe [`probe_in`](World::probe_in) committed for
    /// `name` has been run.
    ///
    /// The probe appends a line per run, so this is a count of subprocesses this
    /// host actually started — the only evidence a journey has for how often a
    /// release was asked about, because the sibling records a probe against the
    /// identity's own release stream rather than against this run's store.
    ///
    /// A tally that is not there yet is a count of none, and it is the **only**
    /// read failure that is: reading an unreadable one as zero would let a
    /// journey pass having counted a host that ran nothing. A torn last line is
    /// not a run to count either — this is polled while a probe appends to it.
    pub fn probe_runs(&self, name: &str) -> usize {
        let path = self.probe_runs_file(name);
        match profile::fs::read_to_string(&path) {
            Ok(tally) => tally.lines().filter(|line| line.trim() == "run").count(),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => 0,
            Err(error) => panic!(
                "the probe tally {} is there and cannot be read, so no journey can count what \
                 this host asked: {error}",
                path.display()
            ),
        }
    }

    /// Where the probe committed for `name` records its runs.
    fn probe_runs_file(&self, name: &str) -> PathBuf {
        self.root.join(format!("{name}.probe-runs"))
    }

    /// Write this host's release-targets document.
    ///
    /// `onevcs` finds it at one conventional path under the state root and
    /// nowhere else, so this writes it there. A world that never calls this has
    /// no such file at all, which is a host where every repository has no release
    /// targets and adopts fast — the behaviour every journey written before
    /// adoption existed runs under.
    pub fn releases(&self, document: &str) {
        let _fixture = profile::span(profile::Category::Fixture);
        let home = self.onevcs_home();
        profile::fs::create_dir_all(&home).expect("the state root is there");
        profile::fs::write(home.join("releases.yml"), document)
            .expect("the release-targets file is written");
    }

    /// Run one `onevcs` release verb **in this process**, under this world's
    /// state root.
    ///
    /// The same lock and the same reason as [`register`](World::register): the
    /// state root is process-global, so two worlds asking at once would otherwise
    /// read one another's.
    pub fn on_onevcs<T>(&self, ask: impl FnOnce() -> T) -> T {
        let _git = profile::span(profile::Category::Git);
        let _held = self.pointed_at_this_world();
        ask()
    }

    /// Point the process-global `ONEVCS_HOME`/`GIT_CONFIG_GLOBAL` pair at this
    /// world, and hold the one lock over them until the caller is done.
    ///
    /// **One lock across every caller**, because they set the same two variables:
    /// a lock of its own guards a caller against its own kind and against nothing
    /// else, so a registration ran with another world's state root between its
    /// `set_var` and its call and landed in that world's registry — which the
    /// launch then met as `"engine" is not a registered repository`, naming the
    /// repository whichever thread had lost the race.
    pub(crate) fn pointed_at_this_world(&self) -> std::sync::MutexGuard<'static, ()> {
        pointed_at(&self.onevcs_home(), &self.gitconfig())
    }

    /// Register a checkout with `onevcs`, **in this process**.
    ///
    /// A library call, because nothing in this repository reaches that sibling by
    /// spawning it any more. Its state root is process-global, so the variable is
    /// set and the registration run under one lock: two worlds registering at once
    /// would otherwise write into each other's registry.
    pub fn register(&self, checkout: &Path, origin: Option<&str>) {
        self.register_with_remote(checkout, origin, None);
    }

    /// [`register`](World::register) for a checkout [`seed_repository`] made, whose
    /// `origin` remote is already known because the seeding wrote it: the stand-in is
    /// told that remote rather than git being asked it back.
    fn register_seeded(&self, checkout: &Path, origin: &str, remote: &str) {
        self.register_with_remote(checkout, Some(origin), Some(remote));
    }

    fn register_with_remote(&self, checkout: &Path, origin: Option<&str>, remote: Option<&str>) {
        let _git = profile::span(profile::Category::Git);
        let _held = self.pointed_at_this_world();
        if let Some(origin) = origin {
            self.point_the_host_at(checkout, origin, remote);
        }
        register_in_process(checkout, origin);
    }

    /// Tell the `gh` stand-in where the origin behind one identity really is.
    ///
    /// The stand-in answers `headRefOid` off the branch, because `onevcs` reads
    /// every check beside that field; only this world knows where the branch
    /// lives, since the identity says `github.com/owner/service` while the git
    /// remote under it is a bare repository in this journey's scratch. One file
    /// per host slug, holding the checkout's own `origin` — read from git so
    /// what is written down is the remote the publication really pushes to.
    ///
    /// A non-GitHub identity or a checkout with no `origin` writes nothing and
    /// is answered by the stand-in's placeholder, which is why the remote is
    /// read without asserting on it rather than through [`git`](fn@git). A
    /// `known` remote is one the seeding wrote itself, and is not asked again.
    fn point_the_host_at(&self, checkout: &Path, origin: &str, known: Option<&str>) {
        let Some((_, slug)) = origin.trim_end_matches(".git").rsplit_once("github.com/") else {
            return;
        };
        let remote = match known {
            Some(remote) => remote.to_owned(),
            None => {
                let read = Command::new("git")
                    .args(["remote", "get-url", "origin"])
                    .current_dir(checkout)
                    .env("GIT_CONFIG_GLOBAL", self.gitconfig())
                    .output()
                    .expect("git runs");
                if !read.status.success() {
                    return;
                }
                String::from_utf8_lossy(&read.stdout).trim().to_owned()
            }
        };
        if remote.is_empty() {
            return;
        }
        let dir = self.fakes.join("gh").join("origin");
        profile::fs::create_dir_all(&dir).expect("a scratch directory");
        profile::fs::write(dir.join(segment(slug)), &remote)
            .expect("the origin behind the identity is written");
    }

    /// What `onevcs` resolved a repository to, as its own typed identity.
    ///
    /// Under the same lock and for the same reason as [`register`](World::register).
    pub fn identity(&self, repo: &Path) -> onevcs::Identity {
        let _git = profile::span(profile::Category::Git);
        let _held = self.pointed_at_this_world();
        onevcs::Providers::real()
            .vcs
            .resolve_identity(&repo.to_string_lossy())
            .unwrap_or_else(|error| panic!("onevcs cannot resolve {}: {error}", repo.display()))
    }

    /// The `onepipeline` binary with **nothing but the paid model turn standing
    /// in**: `onevcs` linked in, the `oneagentgraph` binary `Cargo.lock` pins,
    /// and the real `gh` against real GitHub. Its caller must have written the
    /// graph configs with [`write_graphs`](World::write_graphs) first, as
    /// [`agentgraph_cmd`](World::agentgraph_cmd)'s callers must.
    ///
    /// The host stand-in [`cmd`](World::cmd) wires up is **removed** here, and
    /// so are the check-polling bounds it shortens. Left in place, the first
    /// would point the one credentialled journey in this repository at a program
    /// that answers every `gh` call out of a scratch directory — a smoke that
    /// passes without having talked to GitHub, which is the defect that tier
    /// exists to remove. The second would hold a real host to a two-second
    /// answer: behind the stand-in there is nothing to wait for, and against
    /// GitHub there is, so this tier waits on the sibling's own defaults.
    pub fn real_cmd(&self, args: &[&str]) -> Command {
        let mut command = self.agentgraph_cmd(args);
        command.env_remove("ONEVCS_GH");
        command.env_remove("ONEVCS_CHECKS_POLL_SECONDS");
        command.env_remove("ONEVCS_CHECKS_TIMEOUT_SECONDS");
        command
    }

    /// Whether a command this world built still carries the host stand-in.
    ///
    /// For the credentialled tier to check before it starts, rather than to
    /// discover from a change request opened somewhere nobody can look.
    pub fn substitutes_the_host(command: &Command) -> bool {
        command
            .get_envs()
            .any(|(name, value)| name == "ONEVCS_GH" && value.is_some())
    }

    /// The git configuration this world's processes read instead of the
    /// operator's, created if it is not there yet.
    ///
    /// One file, pointed at with `GIT_CONFIG_GLOBAL`, so a journey can set what a
    /// real `onevcs` needs on a platform without leaving it set for whoever ran
    /// the suite — and so the operator's own global config cannot decide what
    /// these journeys see. Append to it for what one journey needs on top.
    ///
    /// `core.longpaths` is what it carries by default. A session's clone sits
    /// under the flattened identity directory *inside* the state root, which on
    /// Windows leaves the deepest files git writes — a pack index in the clone —
    /// past MAX_PATH even from a short root.
    ///
    /// `maintenance.auto` is off: git 2.47 and later follow every commit with a
    /// detached `git maintenance run --auto`, whose daemonized child can still be
    /// inside a session's worktree when a journey closes that session, and onevcs
    /// refuses to close a session with a process working in its run root.
    pub fn gitconfig(&self) -> PathBuf {
        let path = self.root.join("gitconfig");
        if !path.is_file() {
            profile::fs::write(&path, GITCONFIG).expect("the world's git config is written");
        }
        path
    }

    /// Where this world's agent-graph configs live.
    pub fn graphs(&self) -> PathBuf {
        self.root.join("graphs")
    }

    /// Where the **real** `oneagentgraph` keeps this world's run state.
    ///
    /// The same directory [`agentgraph_cmd`](World::agentgraph_cmd) points that
    /// sibling at, so a journey can look at what a launch left in the sibling's
    /// own store rather than only at what this crate wrote down.
    pub fn graph_state(&self) -> PathBuf {
        self.root.join("graph-state")
    }

    /// Write the graph configs [`agentgraph_cmd`](World::agentgraph_cmd) names.
    ///
    /// Single-sided `kind: oneharness` members, because the seam nearly every
    /// journey is about is the same either way and a two-party member pays for a
    /// whole supervised conversation to reach it. The journeys that need that
    /// conversation say so with
    /// [`write_supervised_node_graph`](World::write_supervised_node_graph).
    pub fn write_graphs(&self) {
        self.write_graphs_with(None, CONSUMER_GRAPH_SCHEMA);
    }

    /// Replace the node-scope graph with a **two-party** `kind: onejudge` member,
    /// as the shipped one is, and write the onejudge base config it names.
    ///
    /// [`write_graphs`](World::write_graphs) must have run first: this reuses the
    /// unattributed identity chain it leaves in the graph directory, which is what
    /// the shipped graph names for both of a two-party member's sides.
    ///
    /// `12` is the default turn ceiling deliberately: it is the number a node
    /// declaring `45` was silently collapsed to for the whole life of the defect
    /// `dispatch.rs`'s turn-budget journey proves fixed.
    pub fn write_supervised_node_graph(&self) {
        let _fixture = profile::span(profile::Category::Fixture);
        profile::fs::write(
            self.graphs().join("onejudge.base.yaml"),
            "system_prompt: Do the work.\nuser:\n  persona: Review it.\n  \
             done_when: the original task is complete\n  max_turns: 12\n",
        )
        .expect("the onejudge base config is written");
        profile::fs::write(
            self.graphs().join("node-scope.yaml"),
            "version: 1\nname: node-scope\nmembers:\n  worker:\n    kind: onejudge\n    \
             base_config: ./onejudge.base.yaml\n    agent:\n      \
             oneharness_config: ./oneharness.toml\n    judge:\n      \
             oneharness_config: ./oneharness.toml\n    mode: bypass\n",
        )
        .expect("the node-scope graph is written");
    }

    /// The same configs at the **runner's own** schema version, with a second
    /// dag-scope member carrying its own [`MEMBER_TASK`].
    ///
    /// A per-member `task` is what a staler parser refuses, so this is the
    /// document that tells two parsers apart. The version is read off
    /// [`oneagentgraph::config::SCHEMA_VERSION`] rather than written here, so it
    /// moves with the runner.
    pub fn write_graphs_at_the_runners_schema(&self) {
        let extra = format!(
            "  {REPORTING_MEMBER}:\n    kind: oneharness\n    \
             oneharness_config: {}\n    task: {}\n",
            self.harness_config(REPORTING_MEMBER),
            yaml_scalar(MEMBER_TASK)
        );
        self.write_graphs_with(Some(&extra), oneagentgraph::config::SCHEMA_VERSION);
    }

    /// Write one member's own oneharness config, and return the reference a
    /// graph names it by.
    ///
    /// One file per member rather than one shared by all of them, because its
    /// `[env]` block is the only thing that reaches the harness carrying the
    /// member's name. A single-sided member's turn is an `oneharness_core`
    /// library call from `oneagentgraph 0.2.18` on, so the turn has no argv for
    /// the run to publish and no process for a journey to read a name off — and
    /// `[env]` is oneharness's own per-harness-process environment, which is
    /// exactly the seam the substituted binary already arrives on. Without it a
    /// journey can see that two members were given two different jobs and not
    /// which member got which.
    ///
    /// The binary itself is **not** named here: it rides
    /// `ONEHARNESS_BIN_CLAUDE_CODE` on every command, so a journey writing a
    /// config of its own gets the double without having to know about it.
    pub fn harness_config(&self, member: &str) -> String {
        let _fixture = profile::span(profile::Category::Fixture);
        let file = format!("oneharness-{member}.toml");
        let dir = self.graphs();
        profile::fs::create_dir_all(&dir).expect("a directory for the graph configs");
        profile::fs::write(
            dir.join(&file),
            format!(
                "run_mode = \"fallback\"\nharnesses = [\"claude-code\"]\n\n[env]\n\
                 {MEMBER_ENV} = \"{member}\"\n"
            ),
        )
        .expect("the member's harness config is written");
        format!("./{file}")
    }

    /// A `PATH` with nothing on it, in this world.
    ///
    /// For the journeys whose claim is that a launch resolves *nothing* by name.
    /// Prepending a directory cannot state that: the inherited `PATH` stays
    /// behind it, so a host with the sibling installed would answer the launch
    /// out of that install and the journey would pass for the wrong reason.
    pub fn empty_path(&self) -> PathBuf {
        let dir = self.root.join("empty-path");
        profile::fs::create_dir_all(&dir).expect("a directory with nothing in it");
        dir
    }

    /// A `PATH` holding **only** what a dispatch resolves by name, and nothing
    /// else this host happens to have installed.
    ///
    /// Between [`empty_path`](Self::empty_path) — where a dispatch is refused
    /// because it cannot ask when its own process started — and the inherited
    /// `PATH`, where every program an operator installed is in reach. A journey
    /// whose premise is that some *particular* program cannot be resolved needs
    /// this one: it has to name what the launch may find rather than what it may
    /// not, because the set it may not find is everything on the host and no
    /// journey can enumerate that.
    ///
    /// On macOS and other non-Linux Unix that set is `ps`, delegated to the real
    /// one by absolute path: the targets other than macOS ask it when a process
    /// started, and macOS — which asks the kernel that — still asks it whether a
    /// process has ended unreaped. Linux asks procfs and Windows asks the process
    /// itself, so there is nothing to hold there and this is an empty directory.
    #[cfg(all(unix, not(target_os = "linux")))]
    pub fn path_with_only_what_a_dispatch_resolves(&self) -> PathBuf {
        self.path_with_ps("only-ps", &format!("exec {} \"$@\"", real_ps().display()))
    }

    /// A `PATH` holding only what a dispatch resolves by name. Linux reads the
    /// start token from procfs and Windows reads it from the process itself, so
    /// neither needs a named program here.
    #[cfg(any(target_os = "linux", windows))]
    pub fn path_with_only_what_a_dispatch_resolves(&self) -> PathBuf {
        self.empty_path()
    }

    /// Where `name` resolves on the `PATH` a built command carries, if it does.
    ///
    /// For a journey to state its premise as a *checked fact* rather than as a
    /// comment. A fall-through journey needs a candidate the launch cannot
    /// resolve, and left to the inherited `PATH` that premise is the host's to
    /// decide: with `codex` installed, oneharness resolved it, ran it, and the
    /// chain never advanced — so the journey failed twenty seconds later over an
    /// empty event list rather than at the premise it had lost.
    ///
    /// The command's own `PATH` and not this process's, because that is the one
    /// deciding. The suffixes are tried on Windows only, where a bare name never
    /// names a program: what this asks is whether the name is reachable *at all*,
    /// so it errs towards finding one.
    ///
    /// A candidate has to be one the host would actually *start*, which on Unix is
    /// the executable bit and not mere presence — a `codex` on the `PATH` without
    /// it is a file `execvp` skips, so reporting it as resolved would fail the
    /// journey below for a premise it still had.
    pub fn resolved_on(command: &Command, name: &str) -> Option<PathBuf> {
        let path = command
            .get_envs()
            .find(|(key, _)| *key == "PATH")
            .and_then(|(_, value)| value)
            .map(std::ffi::OsString::from)
            .unwrap_or_else(|| std::env::var_os("PATH").unwrap_or_default());
        let suffixes: &[&str] = if cfg!(windows) {
            &["", ".exe", ".cmd", ".bat", ".com"]
        } else {
            &[""]
        };
        std::env::split_paths(&path)
            .flat_map(|dir| {
                suffixes
                    .iter()
                    .map(move |suffix| dir.join(format!("{name}{suffix}")))
            })
            .find(|candidate| runnable(candidate))
    }

    /// A `PATH` whose `ps` runs and **fails**, for the journeys about what a
    /// teardown does when it cannot read the process table.
    ///
    /// Distinct from [`empty_path`](Self::empty_path), and both are needed: a
    /// `ps` that cannot be spawned at all and a `ps` that answers with a
    /// non-zero exit are different faults, and a reader that checked only the
    /// first would parse the second one's stdout as if it were a listing. This
    /// one writes to stdout precisely so that a reader ignoring the exit status
    /// would see a plausible-looking table with this world's own processes
    /// absent from it — which is a teardown deciding it has no descendants.
    #[cfg(unix)]
    pub fn path_whose_ps_fails(&self) -> PathBuf {
        self.path_with_ps("failing-ps", "echo '1 0'\nexit 1")
    }

    /// A `PATH` whose `ps` answers the **first** listing with the real one and
    /// fails every listing after it.
    ///
    /// The fault a teardown meets once it has read its tree and frozen it, when
    /// the host stops answering the listings it reads again: it has a tree to
    /// end and processes it froze, and neither may be left as they are. Every
    /// other question `ps` is asked is answered for real, as [`listing_plus`]
    /// says why.
    #[cfg(unix)]
    pub fn path_whose_ps_fails_after_its_first_listing(&self) -> PathBuf {
        let listed = self.root.join("once-listing-ps.listed");
        self.path_with_ps(
            "once-listing-ps",
            &format!(
                "case \" $* \" in\n  *\" -A \"*) [ -e '{}' ] && exit 1; : >'{}' ;;\nesac\nexec {} \"$@\"",
                listed.display(),
                listed.display(),
                real_ps().display()
            ),
        )
    }

    /// A `PATH` whose `ps` runs `answer` in place of saying whether processes are
    /// stopped, and answers every other question for real.
    ///
    /// The fault a teardown meets once it has frozen its tree and asks the host
    /// whether it took: an answer it cannot trust is not a tree shown stopped.
    /// Scoped to that one question, as [`listing_plus`] says why.
    #[cfg(unix)]
    pub fn path_whose_ps_answers_whether_stopped_with(&self, name: &str, answer: &str) -> PathBuf {
        self.path_with_ps(
            name,
            &format!(
                "case \" $* \" in\n  *stat=*) {answer} ;;\nesac\nexec {} \"$@\"",
                real_ps().display()
            ),
        )
    }

    /// A `PATH` whose `ps` answers with the **real** listing and one row nobody
    /// can read.
    ///
    /// The third fault, and the one that must cost the least: the listing is
    /// good, and one line of it is not — a header a platform adds, two columns
    /// run together. Every process it named is still named, so a teardown that
    /// threw the whole listing away over that row would strand all of them. The
    /// real `ps` is invoked by absolute path, because this stand-in holds the
    /// name `ps` on the `PATH` the process under test was given.
    #[cfg(unix)]
    pub fn path_whose_ps_garbles_a_row(&self) -> PathBuf {
        self.path_with_ps("garbled-ps", &listing_plus("not-a-pid also-not"))
    }

    /// A `PATH` whose `ps` answers with the real listing plus a child of `parent`
    /// that no signal can reach.
    ///
    /// The invented id is `u32::MAX`, which is not a pid any kernel issues and
    /// does not fit the signed integer `kill` takes — so the teardown refuses to
    /// send to it and reports that it did not reach it, which is the case under
    /// test. Deliberately a number rather than a real process: the honest way to
    /// produce "a process this user may not signal" would be to name one owned by
    /// somebody else, and a suite that signalled those would be a worse bug than
    /// any it was checking for.
    #[cfg(unix)]
    pub fn path_whose_ps_invents_an_unreachable_child(&self, parent: u32) -> PathBuf {
        self.path_with_ps(
            "unreachable-child-ps",
            &listing_plus(&format!("{} {parent}", u32::MAX)),
        )
    }

    /// A `PATH` whose `ps` answers a question about **one** process with more
    /// than it was asked for.
    ///
    /// The fault that is not about the listing at all. A start token is `ps -p
    /// PID -o lstart=` — one process, one line — and a host that writes anything
    /// beside that has not answered the question. Folding what it wrote into a
    /// token would make a live process disagree with the stamp its own record
    /// carries, which a reader takes for a pid the host has handed to somebody
    /// else: the one verdict that must never come from the host misbehaving.
    #[cfg(all(unix, not(target_os = "macos")))]
    pub fn path_whose_ps_says_more_than_it_was_asked(&self) -> PathBuf {
        self.path_with_ps("talkative-ps", &answer_plus("a line nobody asked for"))
    }

    /// A `PATH` whose `ps lstart` answer has drifted far farther than the 33
    /// seconds measured from one live Linux process in the originating report.
    ///
    /// The process table remains real. On Linux the product must not ask this
    /// wall-clock question at all: its stable start token comes from procfs.
    #[cfg(target_os = "linux")]
    pub fn path_whose_ps_start_time_has_drifted(&self) -> PathBuf {
        self.path_with_ps(
            "drifted-start-ps",
            &format!(
                "case \" $* \" in\n  *lstart=*) echo 'Thu Jan  1 00:00:00 1970'; exit 0 ;;\nesac\nexec {} \"$@\"",
                real_ps().display()
            ),
        )
    }

    /// A `PATH` holding one `ps` stand-in that behaves like `script`.
    ///
    /// Unix-only: the fixture is a shell script, and the Windows arm reaches the
    /// tree through `taskkill /T` rather than through any table this could stand
    /// in for.
    ///
    /// See [`listing_plus`] for why a stand-in that alters the **listing** has
    /// to leave every other question alone.
    #[cfg(unix)]
    fn path_with_ps(&self, name: &str, script: &str) -> PathBuf {
        let dir = self.root.join(name);
        profile::fs::create_dir_all(&dir).expect("a directory for the ps stand-in");
        onepipeline_testfakes::executable(&dir.join("ps"), format!("#!/bin/sh\n{script}\n"));
        dir
    }

    /// A dag-scope graph of this world's own whose members are named by nothing
    /// built in: `watcher`, the observer, carrying [`MONITOR_TASK`] as the
    /// dag-scope member of [`write_graphs`](World::write_graphs) does, and one
    /// single-sided member on a fixed clock for each of `scheduled`, every one on
    /// an interval no journey outlasts and no first turn inside it, so no clock
    /// fires while a journey reads the run.
    ///
    /// Written beside the graphs [`write_graphs`](World::write_graphs) writes,
    /// which a journey still needs for its node dispatches; the path is what
    /// `--dag-graph` takes. The schema is the consumer's, so a schedule naming
    /// no `start_after` waits its whole interval first.
    pub fn write_observer_graph_with_clocks(&self, scheduled: &[&str]) -> String {
        let _fixture = profile::span(profile::Category::Fixture);
        let dir = self.graphs();
        profile::fs::create_dir_all(&dir).expect("a directory for the graph configs");
        let mut members = format!(
            "  watcher:\n    kind: oneharness\n    oneharness_config: {}\n    task: {}\n",
            self.harness_config("watcher"),
            yaml_scalar(MONITOR_TASK)
        );
        for member in scheduled {
            members.push_str(&format!(
                "  {member}:\n    kind: oneharness\n    oneharness_config: {}\n    \
                 schedule: {{every: 3600}}\n",
                self.harness_config(member)
            ));
        }
        let graph = dir.join("observer-with-clocks.yaml");
        profile::fs::write(
            &graph,
            format!(
                "version: {CONSUMER_GRAPH_SCHEMA}\nname: observer-with-clocks\nmembers:\n{members}\
                 env:\n  ONEPIPELINE_RUN_ID: ${{ONEPIPELINE_RUN_ID}}\n  \
                 ONEPIPELINE_RUNS_DIR: ${{ONEPIPELINE_RUNS_DIR}}\n"
            ),
        )
        .expect("the observer graph is written");
        graph.display().to_string()
    }

    /// The graph a launch drafts change request bodies with, as
    /// `--pr-author-graph` takes it.
    ///
    /// Written on demand rather than by [`write_graphs`](World::write_graphs),
    /// because naming one is what a journey about drafting *states*: every other
    /// journey proves a launch that drafts nothing, which is the shipped
    /// default.
    ///
    /// Its member is single-sided and its own oneharness config declares a
    /// `schema_file`, which is what asks that library for an answer validated
    /// against a schema — the channel a drafted body arrives on. The schema is
    /// this world's own file, so the shape the drafting dispatch must answer in
    /// is stated once, here, and the graph is a real document either sibling
    /// will read.
    pub fn pr_author_graph(&self) -> String {
        let dir = self.graphs();
        profile::fs::create_dir_all(&dir).expect("a directory for the graph configs");
        profile::fs::write(
            dir.join("body.schema.json"),
            r#"{"type":"object","properties":{
                 "body":{"type":"string"},
                 "title_check":{"type":"object","properties":{
                   "verdict":{"type":"string","enum":["keeps","replaced"]},
                   "title":{"type":"string"}},
                   "required":["verdict"],"additionalProperties":false}},
               "required":["body"],"additionalProperties":false}"#,
        )
        .expect("the drafted body's schema is written");
        profile::fs::write(
            dir.join("oneharness.pr-author.toml"),
            "run_mode = \"fallback\"\nharnesses = [\"claude-code\"]\n\
             schema_file = \"./body.schema.json\"\n",
        )
        .expect("the drafting harness config is written");
        let graph = dir.join("pr-author.yaml");
        profile::fs::write(
            &graph,
            format!(
                "version: {CONSUMER_GRAPH_SCHEMA}\nname: pr-author\nmembers:\n  author:\n    \
                 kind: oneharness\n    oneharness_config: ./oneharness.pr-author.toml\n"
            ),
        )
        .expect("the pr-author graph is written");
        graph.display().to_string()
    }

    /// A reply-drafter graph, `--review-reply-graph`'s document: one single-sided
    /// member asked for the reply result's shape, which the double answers.
    ///
    /// The schema holds the shape and nothing the engine's own rules decide — no
    /// length, no link — so a result breaking one of those rules reaches the engine.
    pub fn review_reply_graph(&self) -> String {
        let dir = self.graphs();
        std::fs::create_dir_all(&dir).expect("a directory for the graph configs");
        std::fs::write(
            dir.join("review-reply.schema.json"),
            r#"{"type":"object","properties":{
                 "replies":{"type":"array","items":{"type":"object","properties":{
                   "comment":{"type":"string"},
                   "disposition":{"type":"string","enum":["answered","declined"]},
                   "body":{"type":"string"}},
                   "required":["comment","disposition","body"],"additionalProperties":false}}},
               "required":["replies"],"additionalProperties":false}"#,
        )
        .expect("the reply result's schema is written");
        std::fs::write(
            dir.join("oneharness.review-reply.toml"),
            "run_mode = \"fallback\"\nharnesses = [\"claude-code\"]\n\
             schema_file = \"./review-reply.schema.json\"\n",
        )
        .expect("the reply drafter's harness config is written");
        let graph = dir.join("review-reply.yaml");
        std::fs::write(
            &graph,
            format!(
                "version: {CONSUMER_GRAPH_SCHEMA}\nname: review-reply\nmembers:\n  replier:\n    \
                 kind: oneharness\n    oneharness_config: ./oneharness.review-reply.toml\n"
            ),
        )
        .expect("the review-reply graph is written");
        graph.display().to_string()
    }

    fn write_graphs_with(&self, dag_extra: Option<&str>, version: u32) {
        let _fixture = profile::span(profile::Category::Fixture);
        let dir = self.graphs();
        profile::fs::create_dir_all(&dir).expect("a directory for the graph configs");
        // The identity chain is the operator's own file, which the graph names
        // and this suite never selects out of: one harness family, so the model
        // pairing rule holds. This unattributed copy is what a two-party
        // member's two sides name and what a journey copying a graph elsewhere
        // takes with it; each single-sided member below gets one of its own.
        profile::fs::write(
            dir.join("oneharness.toml"),
            "run_mode = \"fallback\"\nharnesses = [\"claude-code\"]\n",
        )
        .expect("the harness config is written");
        for (file, member) in [("dag-scope.yaml", "monitor"), ("node-scope.yaml", "worker")] {
            // The dag-scope monitor carries [`MONITOR_TASK`]; the node-scope
            // worker carries none, because the task a *node* is dispatched with
            // is that member's whole job and the launcher composes it per
            // dispatch.
            let (extra, task) = if file == "dag-scope.yaml" {
                (
                    dag_extra.unwrap_or_default(),
                    format!("    task: {}\n", yaml_scalar(MONITOR_TASK)),
                )
            } else {
                ("", String::new())
            };
            // Which run this graph is watching, in the member's own environment.
            // A launch hands the two variables to the graph *run*, where they
            // expand `${...}` references — reaching a member's own process is
            // what the graph's `env:` block is for, and the shipped dag-scope
            // graph says the same thing in the one place it needs the run id: the
            // channel-serve command its judge side runs.
            let env = if file == "dag-scope.yaml" {
                "env:\n  ONEPIPELINE_RUN_ID: ${ONEPIPELINE_RUN_ID}\n  \
                 ONEPIPELINE_RUNS_DIR: ${ONEPIPELINE_RUNS_DIR}\n"
            } else {
                ""
            };
            profile::fs::write(
                dir.join(file),
                format!(
                    "version: {version}\nname: {}\nmembers:\n  {member}:\n    \
                     kind: oneharness\n    oneharness_config: {}\n{task}{extra}{env}",
                    file.trim_end_matches(".yaml"),
                    self.harness_config(member),
                ),
            )
            .expect("the graph config is written");
        }
    }

    /// Run the binary with a hard ceiling on how large any file it writes may
    /// grow — the real short write a full disk answers with.
    ///
    /// Nothing is substituted and no write is intercepted: `RLIMIT_FSIZE` is the
    /// kernel's own ceiling, and past it `write(2)` behaves exactly as it does on
    /// a filesystem that has run out — the first call takes the bytes that fit
    /// and returns that partial count, and the next one fails. `SIGXFSZ` is set
    /// to ignored in the child so the failure arrives as `EFBIG` at the write
    /// rather than as a signal that ends the process, which is what a full disk
    /// gives a writer.
    ///
    /// Unix only: the ceiling is a Unix resource limit, and the journey that
    /// needs it says so with its own `cfg`.
    #[cfg(unix)]
    pub fn run_with_file_ceiling(&self, args: &[&str], ceiling: u64) -> Run {
        use std::os::unix::process::CommandExt;

        let mut command = self.cmd(args);
        // The ceiling is on **every** file the child writes, and under `just
        // test` one of them is the coverage profile the instrumented binary
        // dumps at exit. Truncated, that profile is a corrupt header the whole
        // run's merge then fails on — a green suite reported as a coverage
        // failure. So this child's profile is written into the world's own
        // scratch, outside the directory the merge reads.
        command.env(
            "LLVM_PROFILE_FILE",
            self.root.join("under-a-ceiling-%p.profraw"),
        );
        // SAFETY: the closure runs between `fork` and `exec` in the child, and
        // calls only async-signal-safe syscalls — no allocation, no locks.
        unsafe {
            command.pre_exec(move || {
                let ceiling = libc::rlimit {
                    rlim_cur: ceiling,
                    rlim_max: ceiling,
                };
                if libc::setrlimit(libc::RLIMIT_FSIZE, &ceiling) != 0 {
                    return Err(std::io::Error::last_os_error());
                }
                if libc::signal(libc::SIGXFSZ, libc::SIG_IGN) == libc::SIG_ERR {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        Run::of(command.output().expect("the binary runs"), args, self)
    }

    /// Run an already-configured command to completion.
    ///
    /// For a journey that needs one environment override — a timeout it is
    /// deliberately driving past — without a second copy of everything
    /// [`cmd`](World::cmd) wires up.
    ///
    /// What it leaves a process running to write on a board is its own too, as far as a
    /// journey reads the board or what was said of it: that process is waited for, and what
    /// it said follows on `stderr`. `tests/host_actions` holds the command to not waiting.
    pub fn run_on(&self, command: Command, args: &str) -> Run {
        let mut command = command;
        let from = self.finishing();
        let mut run = Run::of(command.output().expect("the binary runs"), &[args], self);
        run.stderr.push_str(&self.finished_since(from).1);
        run
    }

    /// How much the processes this world's commands left running have said so far: what a
    /// journey notes before a command whose own it then reads.
    pub fn finishing(&self) -> usize {
        std::fs::read_to_string(self.runs.join("human-items/finish.log")).map_or(0, |log| log.len())
    }

    /// Wait for every process left running to write a board since `from`, and answer their
    /// pids and what they said. A command exits without waiting for the one it leaves, so a
    /// journey that reads the board, or counts requests, waits here first — or it reads what
    /// is not there yet, and passes proving nothing. One left a check alone writes no board,
    /// and lasts as long as the check does: [`checked_since`](Self::checked_since) waits for it.
    pub fn finished_since(&self, from: usize) -> (Vec<u32>, String) {
        self.ended_since(from, |what| what != "the expiry checks that are due")
    }

    /// Wait for every process left running since `from`, those running checks among them, and
    /// answer what they said.
    pub fn checked_since(&self, from: usize) -> String {
        self.ended_since(from, |_| true).1
    }

    /// The pids of the processes left running since `from`, each named beside what it was left.
    pub fn left_since(&self, from: usize) -> Vec<(u32, String)> {
        let log = std::fs::read_to_string(self.runs.join("human-items/finish.log"));
        log.unwrap_or_default()
            .get(from..)
            .unwrap_or_default()
            .lines()
            .filter_map(|line| {
                let (before, what) = line.split_once(" is left to finish: ")?;
                let pid = before.rsplit_once("process ")?.1.parse().ok()?;
                Some((pid, what.to_owned()))
            })
            .collect()
    }

    fn ended_since(&self, from: usize, waited: impl Fn(&str) -> bool) -> (Vec<u32>, String) {
        let left: Vec<u32> = self
            .left_since(from)
            .into_iter()
            .filter(|(_, what)| waited(what))
            .map(|(pid, _)| pid)
            .collect();
        let said = || {
            let log = std::fs::read_to_string(self.runs.join("human-items/finish.log"));
            log.unwrap_or_default()
                .get(from..)
                .unwrap_or_default()
                .to_owned()
        };
        let patience = std::time::Instant::now() + std::time::Duration::from_secs(120);
        for pid in &left {
            while !process_ended(*pid) {
                assert!(
                    std::time::Instant::now() < patience,
                    "process {pid} was left running and never finished:\n{}",
                    said()
                );
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
        }
        (left, said())
    }

    /// [`run_on`](World::run_on), within `patience`: a command that has not answered by
    /// then — or that exited while something it started still holds its output open — is
    /// ended, and fails naming `args` and what it had printed, rather than leaving the
    /// journey blocked until the runner's timeout names only the test.
    pub fn run_on_within(
        &self,
        command: Command,
        args: &str,
        patience: std::time::Duration,
    ) -> Run {
        let mut command = command;
        let child = command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("the binary runs");
        self.answered_within(child, args, patience)
    }

    /// The same bound on a command already started, with both its outputs piped: what a
    /// journey that acts while it runs waits for its answer with.
    pub fn answered_within(
        &self,
        mut child: profile::process::Child,
        args: &str,
        patience: std::time::Duration,
    ) -> Run {
        use std::io::Read;
        let collect = |mut stream: Box<dyn Read + Send>| {
            let read = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
            let into = std::sync::Arc::clone(&read);
            let reading = std::thread::spawn(move || {
                let mut chunk = [0_u8; 4096];
                while let Ok(got @ 1..) = stream.read(&mut chunk) {
                    into.lock()
                        .expect("one reader")
                        .extend_from_slice(&chunk[..got]);
                }
            });
            (read, reading)
        };
        let (stdout, out_reading) =
            collect(Box::new(child.stdout.take().expect("stdout is piped")));
        let (stderr, err_reading) =
            collect(Box::new(child.stderr.take().expect("stderr is piped")));
        let deadline = std::time::Instant::now() + patience;
        let mut status = None;
        while std::time::Instant::now() < deadline {
            status = child.try_wait().expect("the command can be waited on");
            if status.is_some() && out_reading.is_finished() && err_reading.is_finished() {
                break;
            }
            profile::thread::sleep(std::time::Duration::from_millis(250));
        }
        let text = |held: &std::sync::Arc<std::sync::Mutex<Vec<u8>>>| {
            held.lock().expect("one reader").clone()
        };
        let finished = out_reading.is_finished() && err_reading.is_finished();
        let Some(status) = status.filter(|_| finished) else {
            // Ours, started above: ended so the journey's teardown has nothing of it to wait on.
            let _ = child.kill();
            let _ = child.wait();
            panic!(
                "`onepipeline {args}` had not answered {patience:?} after it started{}\n\
                 stdout: {}\nstderr: {}\nthe runs root held:\n{}",
                if status.is_some() {
                    " (it exited, and something it started still held its output open)"
                } else {
                    ""
                },
                String::from_utf8_lossy(&text(&stdout)),
                String::from_utf8_lossy(&text(&stderr)),
                self.dump()
            );
        };
        Run::of(
            Output {
                status,
                stdout: text(&stdout),
                stderr: text(&stderr),
            },
            &[args],
            self,
        )
    }

    /// The host's own channel server over one run's channel: the generic
    /// `host-channel-server` double, which speaks the bus's serving contract and
    /// nothing of this crate's — a JSON frame on its stdin is a surface of
    /// whatever kind the frame names, raised through the bus's own library
    /// server, and the line it answers with is the planner's reply or the bus's
    /// own word for a wait that ended without one.
    ///
    /// The layout it serves is the document this crate publishes, linked by
    /// path as a host's configuration links it — generated here from the
    /// compiled-in layout, which `tests/contract.rs` holds the committed copy
    /// to — so the server links no code of this crate's.
    ///
    /// The one author of a *blocking* surface these journeys have: `surface` is
    /// a report and holds nothing back. Its stdio is the caller's to pipe. The
    /// asker this suite's own dispatch carries is dropped for the reason
    /// [`cmd`](World::cmd) drops it — a journey that means two sessions as one
    /// asker sets it on the command itself.
    pub fn host_channel(&self, run: &str) -> Command {
        let bundle = self.root.join("planner-channel.json");
        profile::fs::write(&bundle, onepipeline::channel::layout::bundle_json())
            .expect("the layout document is written");
        let mut command = Command::new(double("host-channel-server"));
        command
            .arg(self.run_file(run, "channel"))
            .arg(&bundle)
            .env_remove(onepipeline::channel::ASKER_ENV);
        command
    }

    /// Every surface queued on one run's channel, as its log records them — once
    /// the channel's own projection has accounted for the whole log, and nothing
    /// before then, so a caller polling this reads a surface the bus has finished
    /// writing rather than one it is halfway through.
    ///
    /// The channel rather than the journal, because a surface a host's server
    /// raises reaches the planner without the engine writing a record of it: the
    /// engine journals `planner-surface-queued` for what it raises itself, and
    /// relays what any other writer queues as the queue says it.
    // llmlint: ignore-block[contracts_have_one_source_or_a_drift_gate] the two
    // words read here — the projection's `accounted` and the log's `queued` event
    // — are the bus's persisted spelling, and every journey polling this is the
    // gate: a moved spelling reads as no surface ever arriving, which fails them.
    // llmlint: ignore-block[tests_mirror_real_usage] read off the channel's files
    // rather than a view because no view shows a surface a host's server raised
    // as the bus wrote it — the views summarize, and what these journeys assert
    // is the record's own words; the files are the bus's real transport, written
    // by the real server, and nothing here is placed.
    // llmlint: ignore-block[boundary_inputs_validated] a readiness probe, polled
    // under `until`: a projection or log not there yet, or a line the bus is
    // halfway through writing, is "not yet" and not a refusal, and the caller's
    // deadline is what turns a state that never arrives into a failure.
    pub fn queued_surfaces(&self, run: &str) -> Vec<Value> {
        let log = self.run_file(run, "channel/surfaces.jsonl");
        let projection = profile::fs::read_to_string(self.run_file(run, "channel/queue.json"))
            .ok()
            .and_then(|text| serde_json::from_str::<Value>(&text).ok());
        let length = profile::fs::metadata(&log).map_or(0, |meta| meta.len());
        if projection
            .as_ref()
            .and_then(|state| state["accounted"].as_u64())
            .unwrap_or(0)
            < length
        {
            return Vec::new();
        }
        profile::fs::read_to_string(log)
            .unwrap_or_default()
            .lines()
            .filter_map(|line| serde_json::from_str::<Value>(line).ok())
            .filter(|record| record["event"] == "queued")
            .collect()
    }
    // llmlint: ignore-end[boundary_inputs_validated]
    // llmlint: ignore-end[tests_mirror_real_usage]
    // llmlint: ignore-end[contracts_have_one_source_or_a_drift_gate]

    /// Submit through the public SDK under the same environment as this world's CLI.
    pub fn reply_sdk(
        &self,
        run: &str,
        envelope: &str,
    ) -> onepipeline::error::Result<onepipeline::verbs::Receipt> {
        let command = self.cmd(&[]);
        let _environment = WorldEnvironment::enter(&command);
        let paths = onepipeline::views::RunPaths::under(&self.runs, run);
        onepipeline::verbs::reply(&paths, None, envelope)
    }

    /// Run a command with an envelope on stdin.
    pub fn run_with_stdin(&self, args: &[&str], stdin: &str) -> Run {
        self.run_with_stdin_on(self.cmd(args), stdin)
    }

    /// Run an already-configured command with an envelope on stdin.
    ///
    /// The caller configures the command — an environment override, most often
    /// the reply timeout — and this only feeds it and waits.
    pub fn run_with_stdin_on(&self, command: Command, stdin: &str) -> Run {
        use std::io::Write;
        let mut command = command;
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("the binary starts");
        // A command refused before it reads stdin — a malformed argument, which the
        // parser refuses first — can exit before the envelope is written; what it
        // answered is its exit and its streams, which the caller still asserts.
        match child
            .stdin
            .as_mut()
            .expect("stdin is piped")
            .write_all(stdin.as_bytes())
        {
            Err(e) if e.kind() != std::io::ErrorKind::BrokenPipe => {
                panic!("the envelope is written: {e}")
            }
            _ => {}
        }
        Run::of(
            child.wait_with_output().expect("the binary runs"),
            &["reply"],
            self,
        )
    }

    /// This world's `onetaskgraph` store: one folder of Markdown, no network.
    pub fn store(&self) -> PathBuf {
        self.root.join("plan-store")
    }

    /// A separate `local-md` source root for one concurrent run.
    pub fn store_apart(&self, name: &str) -> PathBuf {
        self.root.join(format!("plan-store-{name}"))
    }

    /// Run a command to completion against a source root of this world's own.
    ///
    /// Everything [`cmd`](World::cmd) gives the binary, with the one setting that says
    /// where the source is rooted pointed at `store` instead — so the run reads its plan
    /// out of that root and projects its board back into it. A detached run's driver
    /// inherits it, which is what makes the projection land there too.
    pub fn run_in(&self, store: &Path, args: &[&str]) -> Run {
        let root = if self.scripted {
            format!(
                "ONETASKGRAPH_SOURCES__{}__CONFIG__SETTINGS__ROOT",
                STORE_SOURCE.to_uppercase()
            )
        } else {
            store_root_env()
        };
        Run::of(
            self.cmd(args)
                .env(root, store)
                .output()
                .expect("the binary runs"),
            args,
            self,
        )
    }

    /// Write a plan into this world's store and return the project id that
    /// launches it.
    ///
    /// The inverse of what `src/taskgraph.rs` reads, written from the plan
    /// document a journey states: the plan-level settings become reserved
    /// `onepipeline.<field>` metadata on the **project**, each node becomes one
    /// **task** carrying its own id, title, prose and repositories, and each
    /// dependency becomes a real dependency edge between two of those tasks. A
    /// cross-DAG `run:<id>#<node>` reference is the one dependency that cannot
    /// be an edge — it names another run's DAG, which is an item of no source —
    /// so it stays on the reserved key.
    ///
    /// Deliberately tolerant of a document the schema will refuse: a journey
    /// about a refusal states the plan it means and this writes it faithfully,
    /// so what refuses it is the reader under test rather than the fixture.
    pub fn plan(&self, name: &str, plan: &Value) -> String {
        self.plan_in(&self.store(), name, plan)
    }

    pub fn plan_in(&self, store: &Path, name: &str, plan: &Value) -> String {
        let _fixture = profile::span(profile::Category::Fixture);
        let plan = plan.as_object().expect("a plan is a mapping");
        let mut metadata = serde_json::Map::new();
        for (key, value) in plan {
            if key == "name" || key == "tasks" {
                continue;
            }
            metadata.insert(reserved(key), value.clone());
        }
        let title = plan.get("name").and_then(Value::as_str).unwrap_or(name);
        let identifier = project_id(name);
        // A second project, so that "which project did it read?" is a question a
        // fixture can answer. Only once per root.
        self.decoy_project(store);
        self.write_item(
            &store.join("projects").join(format!("{identifier}.md")),
            &[("title", json!(title)), ("metadata", json!(metadata))],
            "",
        );
        let nodes = plan
            .get("tasks")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or_default();
        // A task's name in the store is not its node id, and this writer uses
        // that on purpose. `local-md` traverses lexicographically, so numbering
        // the files gives the project back in the order the document listed its
        // nodes — which is what a plan file used to decide, and what several
        // journeys about dispatch order are written against. It is also what
        // lets two tasks of one project carry one node id, which a journey about
        // that collision needs.
        let files: Vec<String> = nodes
            .iter()
            .enumerate()
            .map(|(index, node)| {
                let id = node.get("id").and_then(Value::as_str).unwrap_or("unnamed");
                // Only the characters some host refuses in a file name are replaced: a
                // journey about an id the loader refuses — one naming a drive or a
                // separator — still needs its document written to be refused.
                let portable: String = id
                    .chars()
                    .map(|c| if r#"<>:"/\|?*"#.contains(c) { '_' } else { c })
                    .collect();
                format!("{index:03}-{portable}")
            })
            .collect();
        let named: BTreeMap<&str, &str> = nodes
            .iter()
            .zip(&files)
            .filter_map(|(node, file)| Some((node.get("id")?.as_str()?, file.as_str())))
            .collect();
        for (node, file) in nodes.iter().zip(&files) {
            self.task(store, &identifier, node, file, &named);
        }
        // Asked of the two documents this writer put there, not of the whole store.
        // A board an earlier run of this world was projecting onto when it was
        // stopped is whatever the store's writer had got to when the signal
        // landed: `local-md` replaces a document with one `fs::write`, and a copy
        // ended between its truncate and its rewrite leaves an empty file that no
        // wait settles. That is the product's state, not this fixture's, and it
        // failed a sound fixture on the gate as `has no front matter`.
        if let Some(missing) =
            undiscriminating_among(store, Some(&[identifier.as_str(), DECOY_PROJECT]))
        {
            panic!("{missing}");
        }
        format!("{STORE_SOURCE}:{identifier}")
    }

    /// One more node of the project `name` this world authored, written as the task a
    /// planner adds on the board after a run: `file` is its name in the store, and each
    /// dependency names a node already there by its id, through `named` — that node's own
    /// file name.
    pub fn add_task(&self, name: &str, file: &str, node: &Value, named: &[(&str, &str)]) {
        let _fixture = profile::span(profile::Category::Fixture);
        let named: BTreeMap<&str, &str> = named.iter().copied().collect();
        self.task(&self.store(), &project_id(name), node, file, &named);
    }

    /// The project a run must never touch, and the reason every store fixture
    /// here holds one.
    ///
    /// Its task carries the node id this suite's plans use most, so a read that
    /// dropped `--project` does not quietly succeed: it comes back holding two
    /// tasks for one node, which is a refusal rather than a silent extra.
    fn decoy_project(&self, store: &Path) {
        let path = store.join("projects").join(format!("{DECOY_PROJECT}.md"));
        if path.exists() {
            return;
        }
        self.write_item(
            &path,
            &[
                ("title", json!("A board this run must not touch")),
                ("metadata", json!({"authored.note": "not this run's board"})),
            ],
            "",
        );
        for (file, node) in [("000-work", "work"), ("001-elsewhere", "elsewhere")] {
            self.write_item(
                &store
                    .join("tasks")
                    .join(DECOY_PROJECT)
                    .join(format!("{file}.md")),
                &[
                    ("title", json!(format!("chore: {node}, on another board"))),
                    ("project", json!(DECOY_PROJECT)),
                    ("metadata", json!({"onepipeline.id": node})),
                ],
                "",
            );
        }
    }

    /// One node of a plan, as the task carrying it.
    fn task(
        &self,
        store: &Path,
        project: &str,
        node: &Value,
        file: &str,
        named: &BTreeMap<&str, &str>,
    ) {
        let node = node.as_object().expect("a node is a mapping");
        let id = node.get("id").and_then(Value::as_str);
        let mut metadata = serde_json::Map::new();
        if let Some(id) = id {
            metadata.insert("onepipeline.id".into(), json!(id));
        }
        let mut edges: Vec<Value> = Vec::new();
        let mut crossdag: Vec<String> = Vec::new();
        for dep in node
            .get("deps")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or_default()
        {
            match dep.as_str() {
                // What a cross-DAG reference names is another run, so no
                // dependency edge in any store can point at it.
                Some(reference) if reference.starts_with("run:") => {
                    crossdag.push(reference.to_owned());
                }
                // A dependency stated as a *store* id rather than as a node id
                // of this plan: what a journey about an edge leaving the
                // project needs, and the one thing a plan document could not
                // say.
                Some(elsewhere) => match elsewhere.strip_prefix("store:") {
                    Some(native) => edges.push(json!(native)),
                    // By the far node's own file, which is not its node id: what
                    // an edge names is the store's id, and what the plan reads
                    // back off the far task is `onepipeline.id`. A dependency on
                    // a node this plan does not hold names it directly, which is
                    // what the dangling-reference journey states.
                    None => edges.push(json!(format!(
                        "{project}/{}",
                        named.get(elsewhere).copied().unwrap_or(elsewhere)
                    ))),
                },
                None => panic!("a dependency is a string"),
            }
        }
        // An edge into another tracker, named opaquely — `{"designator", "id"}` — as a copy
        // onto a public destination records one: the store resolves the designator to
        // whichever configured source that tracker is.
        for opaque in node
            .get("opaque_deps")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or_default()
        {
            edges.push(json!({
                "designator": opaque["designator"],
                "id": opaque["id"],
                "kind": "blocks",
            }));
        }
        if !crossdag.is_empty() {
            metadata.insert("onepipeline.deps".into(), json!(crossdag));
        }
        let mut front = vec![
            (
                "title",
                json!(node.get("title").and_then(Value::as_str).unwrap_or("")),
            ),
            ("project", json!(project)),
        ];
        if !edges.is_empty() {
            front.push(("depends_on", json!(edges)));
        }
        // A `onevcs` identity is either a normalized origin, which the store's
        // own repository list holds, or a local checkout named by its absolute
        // path, which that list cannot hold at all — so the second kind travels
        // on the reserved key. `docs/contract-divergences.md` records it.
        if let Some(repo) = node.get("repo").and_then(Value::as_str) {
            if repo.starts_with("github.com/") {
                // These are the hosted origins this suite states literally;
                // the real store owns and applies their shape validation.
                front.push(("repositories", json!([repo])));
            } else {
                // Aliases, local paths, and deliberately malformed schema
                // fixtures ride the consumer key. This is fixture routing, not
                // a second implementation of onetaskgraph's origin grammar.
                metadata.insert("onepipeline.repo".into(), json!(repo));
            }
        }
        // What a task delivers is the store's own field on the task, never a reserved key.
        if let Some(delivers) = node.get("delivers") {
            front.push(("delivers", delivers.clone()));
        }
        // And so is who may read it.
        if let Some(classification) = node.get("classification") {
            front.push(("classification", classification.clone()));
        }
        // And so is its priority, which a human action's item carries.
        if let Some(priority) = node.get("priority") {
            front.push(("priority", priority.clone()));
        }
        for (key, value) in node {
            if matches!(
                key.as_str(),
                "id" | "title"
                    | "task"
                    | "deps"
                    | "opaque_deps"
                    | "repo"
                    | "delivers"
                    | "classification"
                    | "priority"
            ) {
                continue;
            }
            metadata.insert(reserved(key), value.clone());
        }
        front.push(("metadata", json!(metadata)));
        self.write_item(
            &store.join("tasks").join(project).join(format!("{file}.md")),
            &front,
            node.get("task").and_then(Value::as_str).unwrap_or_default(),
        );
    }

    /// Write one document of this world's store verbatim.
    ///
    /// For the journeys that are about a document the writer above would never
    /// produce — a task with no metadata at all, say — where stating the bytes
    /// is what the journey means.
    pub fn write_store_item(&self, relative: &str, document: &str) {
        let _fixture = profile::span(profile::Category::Fixture);
        let path = self.store().join(relative);
        profile::fs::create_dir_all(path.parent().expect("a directory"))
            .expect("a store directory");
        profile::fs::write(path, document).expect("the store document is written");
    }

    /// A task of this store that belongs to no plan a journey launches.
    ///
    /// What a dependency edge leaving the project points at: it carries a node
    /// id of its own, so the plan resolves the edge and then finds no node of
    /// that name — which is the dangling-reference refusal, reached the way a
    /// store reaches it.
    pub fn stray_task(&self, project: &str, file: &str, node_id: &str) {
        let _fixture = profile::span(profile::Category::Fixture);
        self.write_item(
            &self
                .store()
                .join("tasks")
                .join(project_id(project))
                .join(format!("{file}.md")),
            &[
                ("title", json!("a task of another plan")),
                ("project", json!(format!("{project}-elsewhere"))),
                ("metadata", json!({"onepipeline.id": node_id})),
            ],
            "",
        );
    }

    /// One Markdown document of the store: YAML front matter, then the body.
    ///
    /// Every front-matter field is written in YAML block style, one key at a time
    /// in the order given, as the store itself and a person following its format
    /// write one — so a value reaches the store with the JSON type the journey
    /// wrote it at, and a targeted update, which edits a document's metadata in
    /// place and refuses a one-line flow mapping it cannot edit so, finds the
    /// shape a real board has.
    pub fn write_item(&self, path: &Path, front: &[(&str, Value)], body: &str) {
        let _fixture = profile::span(profile::Category::Fixture);
        profile::fs::create_dir_all(path.parent().expect("a directory"))
            .expect("a store directory");
        let mut document = String::from("---\n");
        for (key, value) in front {
            document.push_str(
                &onepipeline_testfakes::yaml::to_string(&json!({ *key: value }))
                    .expect("a front-matter field serialises"),
            );
        }
        document.push_str("---\n\n");
        document.push_str(body);
        document.push('\n');
        profile::fs::write(path, document).expect("the store document is written");
    }

    /// Script one of the doubles: `world.script("build.fail", "1")`.
    pub fn script(&self, name: &str, body: &str) {
        let _fixture = profile::span(profile::Category::Fixture);
        profile::fs::write(self.fakes.join(name), body).expect("the script is written");
    }

    pub fn unscript(&self, name: &str) {
        profile::fs::remove_file(self.fakes.join(name)).expect("the script is removed");
    }

    /// Have the scripted store answer every call of `method` — the plugin protocol's own
    /// name for it, `get_project`, `query_tasks`, `write_project` — with `error`, the source
    /// error in the store's own shape, until [`World::store_stops_refusing`]. Only a world
    /// [`through_scripted_source`](World::through_scripted_source) reaches it.
    pub fn store_refuses(&self, method: &str, error: &Value) {
        self.script(
            &format!("{SCRIPTED_KEY}.{method}.refuse"),
            &error.to_string(),
        );
    }

    /// Have every task the scripted store answers with carry `key` — the short handle a hosted
    /// source shows people and `local-md` never has. Only a world
    /// [`through_scripted_source`](World::through_scripted_source) reaches it.
    pub fn store_keys_tasks(&self, key: &str) {
        self.script(&format!("{SCRIPTED_KEY}.task.key"), key);
    }

    /// The same, for every write of the project metadata `key` alone: writes of any other key
    /// still reach the real store.
    pub fn store_refuses_key(&self, key: &str, error: &Value) {
        self.script(
            &format!(
                "{SCRIPTED_KEY}.set_project_metadata#{}.refuse",
                onepipeline_testfakes::segment(key)
            ),
            &error.to_string(),
        );
    }

    /// The scripted store writes the project metadata `key` to the real store again.
    pub fn store_stops_refusing_key(&self, key: &str) {
        self.unscript(&format!(
            "{SCRIPTED_KEY}.set_project_metadata#{}.refuse",
            onepipeline_testfakes::segment(key)
        ));
    }

    /// Have the scripted store answer every project read without the project metadata `key`,
    /// which it still holds: a board that reads back without what was written to it.
    pub fn store_reads_without_key(&self, key: &str) {
        self.script(&format!("{SCRIPTED_KEY}.get_project.without"), key);
    }

    /// The same, for the next call of `method` alone.
    pub fn store_refuses_once(&self, method: &str, error: &Value) {
        self.script(
            &format!("{SCRIPTED_KEY}.{method}.refuse.once"),
            &error.to_string(),
        );
    }

    /// The same, for every call of `method` but the first one each command the binary under
    /// test runs hands the scripted store: under a page size of one, a read whose first page
    /// answered and whose next page failed.
    pub fn store_refuses_after_first(&self, method: &str, error: &Value) {
        self.script(
            &format!("{SCRIPTED_KEY}.{method}.refuse.after-first"),
            &error.to_string(),
        );
    }

    /// The scripted store answers `method` from the real store again.
    pub fn store_stops_refusing(&self, method: &str) {
        self.unscript(&format!("{SCRIPTED_KEY}.{method}.refuse"));
    }

    /// Hold the first call of `method` each command the binary under test runs against the
    /// scripted store — each write-back attempt, each plan read — until the journey lets it go:
    /// the one way to make a store call slow rather than wrong. Holding the first
    /// `write_task` holds a copy at its first write, once per attempt.
    pub fn store_holds(&self, method: &str) -> Rendezvous {
        self.rendezvous(&format!("{SCRIPTED_KEY}.{method}.first"))
    }

    /// Stop holding `method`: calls from now on are answered at once.
    pub fn store_stops_holding(&self, method: &str) {
        profile::fs::remove_file(rendezvous_script(
            &self.fakes,
            &format!("{SCRIPTED_KEY}.{method}.first"),
        ))
        .expect("the hold is withdrawn");
    }

    /// Every call the scripted store was handed, as `[method, the id it names]`, in order.
    pub fn store_calls(&self) -> Vec<Vec<String>> {
        self.invocations()
            .into_iter()
            .filter(|call| call["tool"] == SCRIPTED_KEY)
            .map(|call| {
                serde_json::from_value(call["args"].clone()).expect("a recorded call's arguments")
            })
            .collect()
    }

    pub fn store_asked(&self, method: &str) -> usize {
        self.store_calls()
            .iter()
            .filter(|call| call.first().is_some_and(|called| called == method))
            .count()
    }

    /// Release a rendezvous the doubles are holding.
    pub fn release(&self, name: &str) {
        profile::fs::write(self.fakes.join(name), "go").expect("the rendezvous is released");
    }

    /// Wait until `run` reads `PAUSED`: waiting on a decision with nothing else able to move —
    /// whether its driver let go there, as an attached launch's does, or, retained, waits on the
    /// decision there.
    ///
    /// `status` can read `PAUSED` before the journal announces the decision, and a human
    /// action's decision is announced before its driver records the node `waiting`, which is
    /// what `attest` takes. So this also waits for a decision to be announced and for every
    /// announced attestation to be one `attest` takes.
    pub fn until_paused(&self, run: &str) {
        self.until_paused_on(run, true);
    }

    /// [`until_paused`](Self::until_paused), for a run whose human step waits on its human
    /// item rather than on `attest`: that item holds the step, so the driver never records it
    /// `waiting` and only the announced decision is waited for.
    pub fn until_paused_on_its_item(&self, run: &str) {
        self.until_paused_on(run, false);
    }

    fn until_paused_on(&self, run: &str, attested: bool) {
        self.until("the run to pause on its decision", |world| {
            world.run(&["status", run]).stdout.contains("PAUSED")
                && !world.events_of(run, "decision-pending").is_empty()
                && (!attested || world.attestable(run))
        });
    }

    /// Whether every human action `run` announced as a pending attestation is recorded
    /// `waiting` — the record `attest` reads, which lands a moment after the announcement.
    pub fn attestable(&self, run: &str) -> bool {
        let journal = self.journal(run);
        journal
            .iter()
            .filter(|event| {
                event["kind"] == "decision-pending" && event["payload"]["kind"] == "attestation"
            })
            .all(|pending| {
                journal.iter().any(|event| {
                    event["kind"] == "node-settled"
                        && event["labels"]["node"] == pending["payload"]["reference"]
                        && event["payload"]["status"] == "waiting"
                })
            })
    }

    /// `start` detached with `args` — the project and any flags but `--detach` — and wait
    /// until its run has paused on a decision, as [`until_paused`](Self::until_paused) says;
    /// answers the run id. Its retained driver waits on the decision.
    pub fn start_paused(&self, args: &[&str]) -> String {
        let mut argv = vec!["start"];
        argv.extend_from_slice(args);
        argv.push("--detach");
        let started = self.run(&argv);
        started.exited(0);
        let run = started.json()["run_id"]
            .as_str()
            .expect("a detached launch names its run")
            .to_owned();
        self.until_paused(&run);
        run
    }

    /// Wait until the driver that continued `run` after its decision has let go of it — the
    /// run's last driver record is a `driver-exited` newer than every `driver-adopted` — and
    /// answer the settlement it let go at: what an `adopt` used to print once a decision had been
    /// made, now that the decision continues the run with nobody adopting it.
    pub fn until_continued(&self, run: &str) -> String {
        let mut settlement = String::new();
        self.until(
            "the run's driver to carry it on past its decision",
            |world| {
                let last = world.journal(run).into_iter().rev().find(|event| {
                    event["kind"] == "driver-exited" || event["kind"] == "driver-adopted"
                });
                match last {
                    Some(event)
                        if event["kind"] == "driver-exited"
                            && event["payload"]["settlement"] != "awaiting-planner" =>
                    {
                        settlement = event["payload"]["settlement"]
                            .as_str()
                            .unwrap_or_default()
                            .to_owned();
                        true
                    }
                    _ => false,
                }
            },
        );
        settlement
    }

    /// Wait until `run` has paused on its decision, then end the driver waiting on it, as a
    /// crash or a host going down would: the run paused with nothing driving it, which a
    /// decision no longer continues and only an `adopt` takes up — the run an adoption journey
    /// adopts.
    pub fn paused_and_ended(&self, run: &str) {
        self.waiting_driver(run);
        end_driver(self, run);
    }

    /// [`paused_and_ended`](Self::paused_and_ended), for a run whose human step waits on its
    /// human item, as [`until_paused_on_its_item`](Self::until_paused_on_its_item) says.
    pub fn paused_on_its_item_and_ended(&self, run: &str) {
        self.until_paused_on_its_item(run);
        self.driver_holding(run);
        end_driver(self, run);
    }

    /// Wait until the driver `run`'s launch record names has exited of itself: the process the
    /// record stamps is no longer running. A profiled driver writes its span record as it
    /// ends, so a journey whose spans are read waits here rather than leaving the driver to
    /// this world's teardown — which on Windows terminates it before that record is written.
    pub fn until_driver_exited(&self, run: &str) {
        let launch = self.run_json(run, "launch.json");
        let pid = launch["pid"]
            .as_u64()
            .and_then(|pid| u32::try_from(pid).ok())
            .unwrap_or_else(|| panic!("the launch record of {run} names no driver"));
        let started = launch["started"].as_str().unwrap_or_default().to_owned();
        self.until("the run's driver to exit of itself", |_| {
            start_stamp(pid).as_deref() != Some(started.as_str())
        });
    }

    /// Wait until `run` has paused on its decision with a driver waiting on it, and answer that
    /// driver's pid: the live process the launch record names, holding the run's lock.
    pub fn waiting_driver(&self, run: &str) -> u32 {
        self.until_paused(run);
        self.driver_holding(run)
    }

    /// The pid of the live driver `run`'s launch record names and whose lock it holds, once it does.
    fn driver_holding(&self, run: &str) -> u32 {
        // A driver a hand-off retained holds the run's lock before it names itself on the
        // launch record: answered only once the record names the live process holding the lock.
        let mut driver = 0;
        self.until("the run's record to name the driver holding it", |world| {
            let launch = world.run_json(run, "launch.json");
            let pid = launch["pid"]
                .as_u64()
                .and_then(|pid| u32::try_from(pid).ok());
            let lock = std::fs::read_to_string(world.run_file(run, "owner.lock"))
                .ok()
                .and_then(|text| serde_json::from_str::<Value>(&text).ok());
            let holding = pid.filter(|&pid| {
                lock.as_ref().and_then(|lock| lock["pid"].as_u64()) == Some(u64::from(pid))
                    && start_stamp(pid).as_deref() == launch["started"].as_str()
            });
            holding.inspect(|&pid| driver = pid).is_some()
        });
        driver
    }

    /// Stand where the dispatches scripted at `key` will meet this test.
    ///
    /// The test's half of the handshake `fake::meet` is the double's half of.
    /// This listens on the loopback interface and writes the address into
    /// `<key>.rendezvous`, which is what sends the double here instead of to a
    /// file hold; [`Rendezvous::arrived`] then blocks until one connects. Called
    /// before the run starts, since a dispatch reads its scripts as it begins.
    pub fn rendezvous(&self, key: &str) -> Rendezvous {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("a loopback listener");
        let address = listener.local_addr().expect("the listener has an address");
        profile::fs::write(rendezvous_script(&self.fakes, key), address.to_string())
            .expect("the rendezvous is scripted");
        Rendezvous { listener }
    }

    /// Wait until a predicate holds, or fail with what was seen instead.
    pub fn until(&self, what: &str, mut ready: impl FnMut(&Self) -> bool) {
        if waited(|| ready(self)) {
            return;
        }
        panic!(
            "timed out waiting for {what}; the runs root held:\n{}",
            self.dump()
        );
    }

    /// Wait until a predicate holds within `patience`, or fail with what was seen
    /// instead.
    ///
    /// [`until`](Self::until)'s answer, with a deadline the journey sizes to the
    /// work it is waiting on — a node queued behind a hundred dispatches is that
    /// many dispatches away, not one step. It looks every quarter second rather
    /// than every twentieth, because a predicate over a run's journal re-reads
    /// that journal each time, and a wait this long would otherwise spend a core
    /// beside the driver it is waiting on.
    pub fn until_within(
        &self,
        patience: std::time::Duration,
        what: &str,
        ready: impl FnMut(&Self) -> bool,
    ) {
        self.until_within_on(&RealClock::started(), patience, what, ready);
    }

    /// [`until_within`](Self::until_within), with its deadline read from `clock`: a
    /// journey proving a wait's budget passes a [`ManualClock`] and moves its time itself.
    pub fn until_within_on(
        &self,
        clock: &dyn Clock,
        patience: std::time::Duration,
        what: &str,
        mut ready: impl FnMut(&Self) -> bool,
    ) {
        if waited_on(
            clock,
            patience,
            std::time::Duration::from_millis(250),
            || ready(self),
        ) {
            return;
        }
        panic!(
            "timed out after {patience:?} waiting for {what}; the runs root held:\n{}",
            self.dump()
        );
    }

    /// Wait for a predicate that reads the store through a real sibling process.
    ///
    /// Each store observation starts `onetaskgraph`, so this yields between
    /// reads for the reason `tests/AGENTS.md` gives; the deadline and assertion
    /// are [`until`](Self::until)'s.
    pub fn until_store(&self, what: &str, mut ready: impl FnMut(&Self) -> bool) {
        self.until_store_for(ONE_STEP, what, &mut ready);
    }

    fn until_store_for(
        &self,
        duration: std::time::Duration,
        what: &str,
        mut ready: impl FnMut(&Self) -> bool,
    ) {
        if waited_for(duration, std::time::Duration::from_millis(250), || {
            ready(self)
        }) {
            return;
        }
        panic!(
            "timed out waiting for {what}; the runs root held:\n{}",
            self.dump()
        );
    }

    /// Wait until a file inside a run's directory holds `needle`, or fail with
    /// what it held instead.
    ///
    /// [`until`](Self::until) dumps the runs root, which is where a journey
    /// waiting on an *event* finds its evidence. A journey waiting on a line
    /// some other process writes on its own cadence needs the file it was
    /// waiting on, so that is what this one prints.
    pub fn until_run_file_holds(&self, run: &str, relative: &str, needle: &str) {
        let path = self.run_file(run, relative);
        // Read leniently: a file the writer has not created yet is a wait, not a
        // failure, and if it never appears the reason is the evidence a timeout
        // has to print.
        let held =
            || profile::fs::read_to_string(&path).unwrap_or_else(|e| format!("(unreadable: {e})"));
        if waited(|| held().contains(needle)) {
            return;
        }
        panic!(
            "timed out waiting for {needle:?} in {}; it held:\n{}",
            path.display(),
            held()
        );
    }

    /// Every run's whole directory, and what each observer the launcher started
    /// found. What a failure needs to say *why* it failed — the alternative is a
    /// bare assertion with no evidence, which is a whole debugging session per
    /// platform-only defect.
    ///
    /// **Enumerated, never named.** A dump that opens a fixed list of files is
    /// blind to whatever a later change records beside them, and a diagnostic
    /// that hides the one artifact naming a cause is how a reader spends the
    /// session guessing. Walking the directory is what makes the next artifact
    /// arrive without this function being edited.
    pub fn dump(&self) -> String {
        let mut out = String::new();
        match profile::fs::read_dir(&self.runs) {
            Err(_) => out.push_str("  (no runs root)\n"),
            Ok(entries) => {
                // Sorted, because a directory listing is in whatever order the
                // filesystem answers in: two dumps of one run would otherwise be
                // a diff of the ordering rather than of what the run recorded.
                let mut runs: Vec<String> = entries
                    .flatten()
                    .map(|entry| entry.file_name().to_string_lossy().to_string())
                    .collect();
                runs.sort();
                for run in runs {
                    out.push_str(&format!("  {run}:\n"));
                    dump_into(&mut out, &self.runs.join(&run), "    ");
                }
            }
        }
        for saw in self.observer_saw() {
            out.push_str(&format!("  observer saw: {saw}\n"));
        }
        out
    }

    /// Everything the doubles were asked for, in order.
    pub fn invocations(&self) -> Vec<Value> {
        read_jsonl(&self.fakes.join("invocations.jsonl"))
    }

    /// Every model turn that really ran, in order: what it was asked to do,
    /// where it worked, and which member it was.
    ///
    /// The one place a journey can read a member's *prose* from. A single-sided
    /// member's turn is a library call inside `oneagentgraph` from 0.2.18 on, so
    /// its `member-started` names the config and worktree it was prepared with
    /// and there is no argv on it to read a prompt off — the turn itself is the
    /// last process in the stack, and this is what it recorded about the one it
    /// was given.
    pub fn turns(&self) -> Vec<Turn> {
        self.invocations()
            .into_iter()
            .filter(|call| call["tool"] == "claude-turn")
            .map(|call| Turn {
                prompt: Self::recorded(&call, 0, "the prompt"),
                cwd: Self::recorded(&call, 1, "the working directory"),
                member: Self::recorded(&call, 2, "the member"),
                scratch: Self::recorded(&call, 3, "the scratch directory"),
            })
            .collect()
    }

    /// One recorded string off a double's invocation, refused if it is not there.
    ///
    /// A field read leniently would let a double that stopped recording one look,
    /// to every assertion here, exactly like one still recording it correctly.
    fn recorded(call: &Value, at: usize, what: &str) -> String {
        call["args"][at]
            .as_str()
            .unwrap_or_else(|| panic!("a recorded turn carries no string for {what}: {call}"))
            .to_string()
    }

    /// The prose one named member's turn was given.
    ///
    /// Panics when that member never ran, naming what did: a journey asserting
    /// on a job nobody was handed would otherwise read as a job handed wrongly.
    pub fn turn_of(&self, member: &str) -> String {
        let turns = self.turns();
        turns
            .iter()
            .find(|turn| turn.member == member)
            .map(|turn| turn.prompt.clone())
            .unwrap_or_else(|| panic!("no member '{member}' ran a turn: {turns:?}"))
    }

    /// What each observer the launcher started found waiting for it, in order.
    pub fn observer_saw(&self) -> Vec<Value> {
        read_jsonl(&self.fakes.join("observer-saw.jsonl"))
    }

    /// What a supervised observer member raised, what it was ruled, and what
    /// ended it — in order.
    ///
    /// Written by the member's own judge-side exchange, so a journey reads the
    /// supervision rather than inferring it from the channel's own files.
    pub fn observer_supervision(&self) -> Vec<Value> {
        read_jsonl(&self.fakes.join("observer-supervision.jsonl"))
    }

    /// The question this run's channel hands its manager, read the way a manager
    /// reads one: `onepipeline next`.
    ///
    /// Panics when the channel had nothing to hand out, because a journey about
    /// a worker that asked has nothing to say about a run nobody asked on.
    pub fn question_for_the_manager(&self, run: &str) -> String {
        self.question_for_the_manager_on(self.cmd(&["next", run]), run)
    }

    /// The same read, made by an already-configured command — the journeys that
    /// drive the real `oneagentgraph` build theirs with
    /// [`agentgraph_cmd`](World::agentgraph_cmd).
    pub fn question_for_the_manager_on(&self, command: Command, run: &str) -> String {
        let read = self.run_on(command, &format!("next {run}"));
        read.exited(0);
        match read.json()["surface"]["message"].as_str() {
            Some(question) => question.to_string(),
            None => panic!(
                "this run's manager was handed no question:\n{}\nthe runs root held:\n{}",
                read.stdout,
                self.dump()
            ),
        }
    }

    /// Every question that reached this run's channel, off the stream a manager
    /// watches it on: `onepipeline monitor`, whose line for a queued surface
    /// carries the words it was raised with.
    ///
    /// What [`question_for_the_manager`](World::question_for_the_manager) reads is
    /// the *next* one, and a newer check-in replaces the queued one rather than
    /// waiting behind it — so a run whose workers asked more than once says so
    /// here.
    pub fn questions_on_the_stream(&self, run: &str) -> Vec<String> {
        let streamed = self.run(&["monitor", run]);
        streamed.exited(0);
        streamed
            .stdout
            .lines()
            .filter_map(|line| line.split_once("planner-surface-queued "))
            .map(|(_, surface)| {
                let message = surface
                    .split_once(" message=")
                    .and_then(|(_, rest)| rest.rsplit_once(" source="))
                    .map(|(message, _)| message)
                    .unwrap_or_else(|| {
                        panic!("a queued surface did not render its message: {surface}")
                    });
                serde_json::from_str(message).unwrap_or_else(|error| {
                    panic!("a surface rendered an invalid message ({error}): {surface}")
                })
            })
            .collect()
    }

    /// The dag-scope graph this world writes, as the flag `start` takes it.
    ///
    /// Passed rather than defaulted, because the shipped default is `off`: a
    /// journey that wants an observer says so, and every other one proves a run
    /// that launches no agent graph at all.
    pub fn dag_graph(&self) -> String {
        self.graphs().join("dag-scope.yaml").display().to_string()
    }

    /// The dag-scope graph *this repository* ships, as that same flag.
    pub fn shipped_dag_graph(&self) -> String {
        repo_file("graphs/dag-scope.yaml").display().to_string()
    }

    /// Whether a double was asked for a command whose arguments contain each of
    /// `parts`.
    pub fn was_invoked(&self, tool: &str, parts: &[&str]) -> bool {
        self.invocations().iter().any(|invocation| {
            invocation["tool"] == tool
                && parts.iter().all(|part| {
                    invocation["args"]
                        .as_array()
                        .is_some_and(|args| args.iter().any(|arg| arg == part))
                })
        })
    }

    /// Every store operation `run` has asked for, as its `store-operations.jsonl` counted them.
    pub fn store_operations(&self, run: &str) -> Vec<Value> {
        read_jsonl(&self.runs.join(run).join("store-operations.jsonl"))
    }

    /// One run's merged event store.
    pub fn journal(&self, run: &str) -> Vec<Value> {
        read_jsonl(&self.runs.join(run).join("events.jsonl"))
    }

    /// The **real** `oneagentgraph`'s own event log for one of its runs, read
    /// out of [`graph_state`](World::graph_state).
    ///
    /// What the sibling did with something this crate addressed to it — a
    /// clock it restarted, a member it settled — is recorded here and nowhere
    /// in this crate's journal.
    pub fn graph_journal(&self, graph_run: &str) -> Vec<Value> {
        read_jsonl(
            &self
                .graph_state()
                .join(graph_run)
                .join(oneagentgraph::run::EVENTS_FILE),
        )
    }

    /// The kinds one run's journal recorded, in order.
    pub fn kinds(&self, run: &str) -> Vec<String> {
        self.journal(run)
            .iter()
            .filter_map(|event| event["kind"].as_str().map(str::to_string))
            .collect()
    }

    /// Wait for the planner surface of one kind, and answer with it.
    ///
    /// The engine journals the fact a surface is *about* — a worker gone quiet,
    /// an edit refused — and then raises the surface, as two appends. A test
    /// that waited on the fact and went straight to the surface would be reading
    /// between them whenever the host put the two far enough apart, and would
    /// fail having never waited for the thing it asserts. Waiting on the surface
    /// is what closes that window; the fact is already there once it is, because
    /// it is written first.
    pub fn surfaced(&self, run: &str, kind: &str) -> Value {
        self.until(&format!("the {kind} surface"), |world| {
            world.surface_of(run, kind).is_some()
        });
        self.surface_of(run, kind)
            .expect("the surface was just seen")
    }

    /// The planner surface of one kind, if it has been raised.
    fn surface_of(&self, run: &str, kind: &str) -> Option<Value> {
        self.events_of(run, "planner-surface-queued")
            .into_iter()
            .find(|event| event["payload"]["kind"] == kind)
    }

    /// The events of one kind.
    pub fn events_of(&self, run: &str, kind: &str) -> Vec<Value> {
        self.journal(run)
            .into_iter()
            .filter(|event| event["kind"] == kind)
            .collect()
    }

    /// The reconciler's answer to each envelope submitted to one run's command
    /// queue, in the order it answered them.
    ///
    /// Read off the channel's own durable record rather than off the `reply`
    /// receipt: the receipt is one process's summary of one submission, and this
    /// is what the run itself wrote down about the envelope — which is what a
    /// manager reading a run afterwards has.
    pub fn command_outcomes(&self, run: &str) -> Vec<Value> {
        read_jsonl(&self.run_file(run, "channel/command-outcomes.jsonl"))
    }

    /// A file inside a run's directory.
    pub fn run_file(&self, run: &str, relative: &str) -> PathBuf {
        self.runs.join(run).join(relative)
    }

    /// Every entry in a run's dispatch registry, by the file it is in.
    ///
    /// The registry is what says which process each of a run's dispatches is
    /// running in, and it is what the host view decides a row's liveness from —
    /// so a journey about that decision reaches for these rather than for the
    /// run's ownership lock, which names the driver and not the work.
    pub fn dispatch_records(&self, run: &str) -> Vec<PathBuf> {
        let mut found: Vec<PathBuf> = profile::fs::read_dir(self.run_file(run, "dispatches"))
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| entry.path())
            .collect();
        found.sort();
        found
    }

    /// Whether the run's dispatch registry names `pid` as one of its dispatches.
    ///
    /// The engine's own record of where a dispatch is, written once the launch
    /// has returned — which is after the process exists, so a double that has
    /// arrived at its hold may be a moment ahead of its entry. A journey about
    /// what a `stop` or a view makes of the registry waits for this as well as
    /// for the arrival: the registry is what both read, and a stop that lands
    /// before the entry does ends a dispatch the run never recorded.
    ///
    /// An entry this cannot read as JSON, or that names no `pid`, is a failure
    /// rather than a non-match — and that refusal is the drift gate on the
    /// field's name: the record's type is the engine's and private, so this
    /// spells the field, and a rename lands here as every registry entry failing
    /// to name a pid rather than as a wait that never ends.
    pub fn registered(&self, run: &str, pid: u32) -> bool {
        self.dispatch_records(run).iter().any(|record| {
            let text = profile::fs::read_to_string(record)
                .unwrap_or_else(|error| panic!("cannot read {}: {error}", record.display()));
            let entry: Value = serde_json::from_str(&text)
                .unwrap_or_else(|error| panic!("{} is not JSON: {error}", record.display()));
            let named = entry["pid"]
                .as_u64()
                .unwrap_or_else(|| panic!("{} names no pid: {entry}", record.display()));
            named == u64::from(pid)
        })
    }

    /// A JSON document inside a run's directory.
    pub fn run_json(&self, run: &str, relative: &str) -> Value {
        let path = self.run_file(run, relative);
        serde_json::from_str(
            &profile::fs::read_to_string(&path)
                .unwrap_or_else(|e| panic!("cannot read {}: {e}", path.display())),
        )
        .unwrap_or_else(|e| panic!("{} is not JSON: {e}", path.display()))
    }
}

/// Where held dispatches meet the test: one listener, any number of arrivals.
///
/// Nothing about it counts or polls. [`arrived`](Self::arrived) is an `accept`
/// and returns when a dispatch connects; releasing is a write on that
/// connection; and a test that ends releases every arrival it held, because the
/// operating system closes what the process owned. So the only bound on a wait
/// here is the runner's own, which is the backstop for a dispatch that never
/// comes — and a wait on the product's asynchrony that *should* have a deadline
/// of its own, like the registry entry landing, still goes through
/// [`World::until`].
pub struct Rendezvous {
    listener: std::net::TcpListener,
}

/// One dispatch inside its hold, and the connection holding it there.
pub struct Arrival {
    /// The pid the dispatch announced as it arrived.
    pub pid: u32,
    stream: std::net::TcpStream,
}

impl Rendezvous {
    /// A rendezvous the binary under test meets itself rather than a double: one of its
    /// private ordering failpoints, which a journey points at [`Rendezvous::address`]
    /// through that failpoint's variable.
    pub fn failpoint() -> Self {
        Self {
            listener: std::net::TcpListener::bind("127.0.0.1:0").expect("a loopback listener"),
        }
    }

    /// Where the failpoint meets this test.
    pub fn address(&self) -> String {
        self.listener
            .local_addr()
            .expect("the listener has an address")
            .to_string()
    }

    /// Block until the next dispatch arrives, and say which one.
    ///
    /// Once this returns, what the caller does next lands on a worker that is
    /// inside its hold — which neither `node-dispatched`, the driver saying it
    /// launched something, nor a beat relayed on the double's own cadence can
    /// promise. Called again after a takeover, it answers with the fresh
    /// driver's dispatch, since the stopped one is already held.
    pub fn arrived(&self) -> Arrival {
        let (stream, _) = self.listener.accept().expect("a dispatch connects");
        Arrival::of(stream)
    }

    /// The arrival waiting now, if one is: for a journey that serves a failpoint met on every
    /// pass and stops serving it when the run has ended, which a blocking wait could not.
    pub fn arrived_now(&self) -> Option<Arrival> {
        self.listener
            .set_nonblocking(true)
            .expect("the listener can be polled");
        let accepted = self.listener.accept();
        self.listener
            .set_nonblocking(false)
            .expect("the listener blocks again");
        match accepted {
            Ok((stream, _)) => {
                // Windows hands an accepted socket the listener's mode.
                stream
                    .set_nonblocking(false)
                    .expect("the arrival's connection blocks");
                Some(Arrival::of(stream))
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => None,
            Err(error) => panic!("the rendezvous failed: {error}"),
        }
    }

    /// Let every later arrival go as it comes, for the rest of the test: a failpoint
    /// met again past the ordering a journey drives — another identity, another
    /// sweep, another run — holds nothing.
    pub fn release_the_rest(self) {
        std::thread::spawn(move || loop {
            self.arrived().release();
        });
    }

    /// [`arrived`](Self::arrived), within [`ONE_STEP`]: for a journey whose every wait has to
    /// end, a process that never reaches the failpoint, or reaches it and never finishes
    /// announcing itself, fails naming `what` it was waiting for, what it announced, and
    /// `seen` — what the journey can say of where things stood — rather than blocking
    /// until the runner's timeout names only the test.
    pub fn arrived_within(&self, what: &str, seen: impl Fn() -> String) -> Arrival {
        self.arrived_by(what, ONE_STEP, seen)
    }

    /// [`arrived_within`](Self::arrived_within), saying where things stood as
    /// [`World::until`] does: by what the runs root held.
    pub fn arrived_within_a_step(&self, world: &World, what: &str) -> Arrival {
        self.arrived_within(what, || format!("the runs root held:\n{}", world.dump()))
    }

    /// [`arrived_within`](Self::arrived_within) with the step's deadline given: the
    /// connection and the announcement after it share one.
    fn arrived_by(
        &self,
        what: &str,
        patience: std::time::Duration,
        seen: impl Fn() -> String,
    ) -> Arrival {
        use std::io::Read;
        let deadline = std::time::Instant::now() + patience;
        self.listener
            .set_nonblocking(true)
            .expect("the listener can be polled");
        let mut met = None;
        let arrived = waited_for(
            patience,
            std::time::Duration::from_millis(20),
            || match self.listener.accept() {
                Ok((stream, _)) => {
                    met = Some(stream);
                    true
                }
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => false,
                Err(error) => panic!("waiting for {what}, the rendezvous failed: {error}"),
            },
        );
        self.listener
            .set_nonblocking(false)
            .expect("the listener blocks again");
        let Some(mut stream) = met.filter(|_| arrived) else {
            panic!(
                "timed out after {patience:?} waiting for {what}; {}",
                seen()
            );
        };
        // Windows hands an accepted socket the listener's mode.
        stream
            .set_nonblocking(false)
            .expect("the arrival's connection blocks");
        // The pid line, a byte at a time so what came of it is kept to report.
        let mut announced = Vec::new();
        let stalled = |announced: &[u8], why: &str| -> ! {
            panic!(
                "timed out after {patience:?} waiting for {what}: the process connected and \
                 announced {:?} of its pid line, then {why}; {}",
                String::from_utf8_lossy(announced),
                seen()
            )
        };
        loop {
            let left = deadline.saturating_duration_since(std::time::Instant::now());
            if left.is_zero() {
                stalled(&announced, "sent nothing more");
            }
            stream
                .set_read_timeout(Some(left))
                .expect("the connection takes a read timeout");
            let mut byte = [0];
            match stream.read(&mut byte) {
                Ok(0) => stalled(&announced, "closed the connection"),
                Ok(_) if byte[0] == b'\n' => break,
                Ok(_) => announced.push(byte[0]),
                Err(error)
                    if matches!(
                        error.kind(),
                        std::io::ErrorKind::WouldBlock
                            | std::io::ErrorKind::TimedOut
                            | std::io::ErrorKind::Interrupted
                    ) => {}
                Err(error) => stalled(&announced, &format!("failed: {error}")),
            }
        }
        stream
            .set_read_timeout(None)
            .expect("the connection blocks again");
        let announced = String::from_utf8_lossy(&announced).into_owned();
        let pid = announced.trim().parse::<u32>().unwrap_or_else(|_| {
            panic!("waiting for {what}, a process announced {announced:?} where a pid was due")
        });
        Arrival { pid, stream }
    }
}

impl Arrival {
    fn of(stream: std::net::TcpStream) -> Self {
        Self::announced(stream).expect("the dispatch announces itself")
    }

    /// The arrival on `stream` once it has announced its pid, or the read that failed.
    fn announced(stream: std::net::TcpStream) -> std::io::Result<Self> {
        use std::io::BufRead;
        let mut announced = String::new();
        std::io::BufReader::new(stream.try_clone()?).read_line(&mut announced)?;
        let pid = announced
            .trim()
            .parse::<u32>()
            .unwrap_or_else(|_| panic!("a dispatch announced {announced:?} where a pid was due"));
        Ok(Arrival { pid, stream })
    }
}

impl Arrival {
    /// Let the dispatch go.
    ///
    /// One byte, then the connection: a dispatch the run has already ended is
    /// on the other side of a closed socket, so the write is allowed to fail —
    /// the release of a hold nobody is inside is not a finding.
    pub fn release(mut self) {
        use std::io::Write;
        let _ = self.stream.write_all(b"go");
    }
}

/// The bounded arrival ends on a peer that announces itself, and fails — naming
/// the step and the part of the pid line it had — on one that connects and
/// never finishes announcing, closes part-way through it, or never connects at
/// all, rather than hanging.
// llmlint: ignore-block[tests_mirror_real_usage] this holds the suite's own scaffolding,
// not a journey: no failpoint in the binary can be paused between its connect and its
// announcement, so the peer here is a socket this test drives byte by byte. The journeys
// built on it are the `dispatch` and `note` window journeys, `retirement.rs`'s two
// late-named-branch journeys and `maintenance.rs`'s closing-driver journey, and those
// drive the binary.
#[test]
fn a_bounded_arrival_ends_on_an_announcement_and_fails_on_a_stalled_one() {
    use std::io::{Read, Write};
    let world = World::new("rendezvous-bounded");
    let patience = std::time::Duration::from_secs(1);
    let held = || format!("the runs root held:\n{}", world.dump());
    let failure = |waited: Box<dyn FnOnce() + '_>| -> String {
        let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(waited))
            .expect_err("the wait returned where it was due to fail");
        panicked
            .downcast_ref::<String>()
            .cloned()
            .unwrap_or_else(|| panic!("the wait failed with no message"))
    };

    let meeting = Rendezvous::failpoint();
    let mut peer = std::net::TcpStream::connect(meeting.address()).expect("the peer connects");
    peer.write_all(b"4242\n")
        .expect("the peer announces itself");
    let arrival = meeting.arrived_by("the peer to announce itself", patience, held);
    assert_eq!(arrival.pid, 4242);
    arrival.release();
    let mut released = [0; 2];
    peer.read_exact(&mut released)
        .expect("the peer is released");
    assert_eq!(&released, b"go");

    let stalled = Rendezvous::failpoint();
    let mut half = std::net::TcpStream::connect(stalled.address()).expect("the peer connects");
    half.write_all(b"42")
        .expect("the peer announces part of itself");
    let said = failure(Box::new(|| {
        stalled.arrived_by("the stalled peer to announce itself", patience, held);
    }));
    assert!(
        said.contains("waiting for the stalled peer to announce itself")
            && said.contains("announced \"42\" of its pid line, then sent nothing more")
            && said.contains("the runs root held"),
        "the stalled announcement's failure does not name the step, its part, and the run: {said}"
    );
    drop(half);

    let truncated = Rendezvous::failpoint();
    let mut cut = std::net::TcpStream::connect(truncated.address()).expect("the peer connects");
    cut.write_all(b"98")
        .expect("the peer announces part of itself");
    drop(cut);
    let said = failure(Box::new(|| {
        truncated.arrived_by("the truncated peer to announce itself", patience, held);
    }));
    assert!(
        said.contains("waiting for the truncated peer to announce itself")
            && said.contains("announced \"98\" of its pid line, then closed the connection")
            && said.contains("the runs root held"),
        "the truncated announcement's failure does not name the step, its part, and the run: {said}"
    );

    let absent = Rendezvous::failpoint();
    let said = failure(Box::new(|| {
        absent.arrived_by("a peer that never connects", patience, held);
    }));
    assert!(
        said.contains("waiting for a peer that never connects")
            && said.contains("the runs root held"),
        "the missing arrival's failure does not name the step and the run: {said}"
    );
}
// llmlint: ignore-end[tests_mirror_real_usage]

/// A dispatch that met the test is inside its hold until the test lets it go,
/// and the letting-go is what settles the run.
///
/// The handshake's own contract, driven through the real binary and the real
/// double: [`Rendezvous::arrived`] returns only once the dispatch has connected,
/// so a run that had settled by then would be a dispatch that never held; and
/// [`Arrival::release`] is the one thing that ends the hold, so a run that
/// settles after it — on a deadline that is the product's, for the settlement —
/// is the release reaching the worker. What is not asserted is any clock
/// between the two.
// llmlint: ignore-block[tests_mirror_real_usage] this holds the suite's own scaffolding,
// not a journey: the property is that the handshake holds and releases a real dispatch,
// which no journey built on it can assert about itself without a clock. The journeys
// built on it are `views.rs`'s two `host` takeover journeys, and those drive the binary.
#[test]
fn a_dispatch_that_met_the_test_holds_until_it_is_released() {
    let world = World::new("rendezvous-held");
    let meeting = world.rendezvous("build");
    let path = world.plan("met", &plan_of("met", vec![agent("build", &[])]));
    world.run(&["start", &path, "--detach"]).exited(0);

    let held = meeting.arrived();
    assert!(
        !world.run_file("met", "result.json").is_file(),
        "the run settled before its dispatch had been released, so the dispatch was never held"
    );
    assert!(
        world.events_of("met", "node-settled").is_empty(),
        "the node settled while its dispatch was held"
    );

    held.release();
    world.until("the released dispatch to settle the run", |world| {
        world.run_file("met", "result.json").is_file()
    });
} // llmlint: ignore-end[tests_mirror_real_usage]

/// Whether a node's projected planner context carries `text` as its **latest**
/// carried note.
///
/// Notes carried to one node accumulate in carry order, one paragraph each, so
/// the next dispatch is composed with every one of them; the latest is the
/// context's last entry, and a context holding only one note is exactly it.
pub fn carries_latest(context: &Value, text: &str) -> bool {
    context
        .as_str()
        .is_some_and(|context| context == text || context.ends_with(&format!("\n\n{text}")))
}

/// Wait for a child this journey spawned with piped streams to end, draining
/// them as it goes.
///
/// `Child::wait` on a child whose `stdout` or `stderr` is a pipe nothing is
/// reading is not bounded by that child at all: it is bounded by the OS pipe
/// buffer. The child blocks writing once the buffer is full, the waiter blocks
/// waiting for a child that will never exit, and neither ever moves again.
///
/// The size of that buffer is the whole reason this is a harness function rather
/// than a call spelled at each site. Rust's standard library creates its
/// anonymous pipes with an 8192-byte buffer on Windows and inherits the kernel's
/// 65536 on Linux and macOS, so a server that writes 16 KiB passes on both
/// platforms this suite is developed on and deadlocks on the third — silently,
/// with no test named, which is exactly the failure the `cross (windows-latest)`
/// leg cannot afford to produce again. `wait_with_output` reads both streams
/// while it waits, so what bounds the wait is the child's own exit and nothing
/// else.
///
/// What it wrote is discarded: every caller here has already read what it needed
/// off a stream it took, or is ending a server whose output it never claimed.
pub fn ended(child: profile::process::Child) {
    child.wait_with_output().expect("the child ends");
}

/// Put a host-sized fixture on the device before a clock is started over it:
/// every file directly inside each of `runs`, each of those directories, and the
/// `root` that holds them — exactly what the fixture wrote, and nothing else.
///
/// For the host-sized journeys: each grows four hundred journals to ten gibibytes
/// and then times a command against them, and pages of that write still on their
/// way to the disk would put the fixture's write in the clock rather than the
/// command. Returning is the signal — the timing starts after this does — so there
/// is no deadline here and nothing to poll.
///
/// **This fixture's own files, never the host's.** What it replaced waited on the
/// machine-wide `Dirty` and `Writeback` counters, which every other process on the
/// host moves: another repository compiling beside this suite could spend a
/// journey's whole budget waiting on bytes this journey never wrote.
///
/// Directories are synced on Unix only, which is where a new entry needs its
/// directory's `fsync` to be durable; Windows opens no directory for writing
/// through `std`, and its filesystem journals the entry with the file.
pub fn synced_fixture<'a>(root: &Path, runs: impl IntoIterator<Item = &'a Path>) {
    for dir in runs {
        for entry in profile::fs::read_dir(dir)
            .unwrap_or_else(|error| panic!("{} cannot be listed: {error}", dir.display()))
        {
            let path = entry.expect("an entry of the fixture's run").path();
            if path.is_file() {
                // Opened for writing, and never written: Windows flushes a file
                // only through a handle that may write it, and refuses the
                // flush on a read-only one with `Access is denied`.
                synced(&path, opened_past_replacement(&path));
            }
        }
        synced_dir(dir);
    }
    synced_dir(root);
}

/// Open one of the fixture's files for writing, past the moment a replacement
/// refuses it.
///
/// The fixture's documents are the product's own, published by a rename, and the
/// commands the journey ran over them republish them as they read. Windows
/// refuses an open that lands while such a rename is replacing the name —
/// `Access is denied`, which a listing journey's fixture met on
/// `checkpoint.json` — for as long as anything holds the file being replaced.
/// What the name holds a moment later is the file to sync; a refusal that
/// outlasts the wait is reported as the host gave it.
fn opened_past_replacement(path: &Path) -> std::io::Result<profile::fs::File> {
    let open = || profile::fs::OpenOptions::new().write(true).open(path);
    let mut opened = open();
    waited_for(
        std::time::Duration::from_secs(5),
        std::time::Duration::from_millis(10),
        || {
            if !matches!(&opened, Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied) {
                return true;
            }
            opened = open();
            false
        },
    );
    opened
}

fn synced(path: &Path, opened: std::io::Result<profile::fs::File>) {
    opened
        .and_then(|file| file.sync_all())
        .unwrap_or_else(|error| panic!("{} is not on the device: {error}", path.display()));
}

#[cfg(unix)]
fn synced_dir(dir: &Path) {
    synced(dir, profile::fs::File::open(dir));
}

#[cfg(not(unix))]
fn synced_dir(_dir: &Path) {}

/// Poll until `ready` holds, reporting whether it did before the deadline.
///
/// Every wait in this suite is on work another process or thread is doing, so
/// the shape is always the same and the deadline is one number: what differs is
/// the evidence a caller prints when it runs out, which is why this answers
/// rather than panicking.
///
/// `ready` reads files and nothing else; `tests/AGENTS.md` says why.
///
/// Public for the journey whose evidence on a timeout is not the runs root —
/// [`World::until`] prints that — but a sibling's own state beside it.
pub fn waited(ready: impl FnMut() -> bool) -> bool {
    waited_every(std::time::Duration::from_millis(20), ready)
}

fn waited_every(interval: std::time::Duration, ready: impl FnMut() -> bool) -> bool {
    waited_for(ONE_STEP, interval, ready)
}

/// The deadline [`waited`] — and so [`World::until`] — gives one step of the product's
/// asynchrony: a dispatch carried from its start through its publication to its
/// settlement, on the slowest hosted leg with the suite running beside it.
pub const ONE_STEP: std::time::Duration = std::time::Duration::from_secs(120);

/// How long a run of `plan` may take to settle: one [`ONE_STEP`] for each node on its
/// longest chain of dependencies.
///
/// The contract's execution model fixes that count: "a node — and each step within a
/// lifecycle node — dispatches the moment its dependencies settle `done`", so the nodes
/// of one chain run one after another, and a run settles no sooner than its longest
/// chain has, each link a whole dispatch. Nodes off that chain run beside it.
pub fn settling_patience(plan: &Value) -> std::time::Duration {
    let tasks: BTreeMap<&str, Vec<&str>> = plan["tasks"]
        .as_array()
        .expect("a plan carries its tasks")
        .iter()
        .map(|task| {
            let id = task["id"].as_str().expect("a task carries its id");
            let deps = task["deps"]
                .as_array()
                .map(|deps| deps.iter().filter_map(Value::as_str).collect())
                .unwrap_or_default();
            (id, deps)
        })
        .collect();
    fn depth<'a>(
        node: &'a str,
        tasks: &BTreeMap<&'a str, Vec<&'a str>>,
        known: &mut BTreeMap<&'a str, u32>,
    ) -> u32 {
        if let Some(depth) = known.get(node) {
            return *depth;
        }
        // A dependency outside the plan — a cross-DAG edge — is another run's to settle.
        let below = tasks.get(node).map_or(0, |deps| {
            deps.iter()
                .filter(|dep| tasks.contains_key(*dep))
                .map(|dep| depth(dep, tasks, known))
                .max()
                .unwrap_or(0)
        });
        known.insert(node, below + 1);
        below + 1
    }
    let mut known = BTreeMap::new();
    let longest = tasks
        .keys()
        .map(|node| depth(node, &tasks, &mut known))
        .max()
        .unwrap_or(1);
    ONE_STEP * longest
}

fn waited_for(
    duration: std::time::Duration,
    interval: std::time::Duration,
    ready: impl FnMut() -> bool,
) -> bool {
    waited_on(&RealClock::started(), duration, interval, ready)
}

fn waited_on(
    clock: &dyn Clock,
    duration: std::time::Duration,
    interval: std::time::Duration,
    mut ready: impl FnMut() -> bool,
) -> bool {
    profile::polled(|| {
        let deadline = clock.elapsed().saturating_add(duration);
        while clock.elapsed() < deadline {
            if ready() {
                return true;
            }
            clock.pause(interval);
        }
        false
    })
}

/// The time a wait reads its deadline against.
pub trait Clock: Sync {
    /// How long the wait has been running, by this clock.
    fn elapsed(&self) -> std::time::Duration;
    /// Let `interval` go by between looks.
    fn pause(&self, interval: std::time::Duration);
}

/// The wall clock every wait in the suite runs on.
pub struct RealClock(std::time::Instant);

impl RealClock {
    pub fn started() -> Self {
        Self(std::time::Instant::now())
    }
}

impl Clock for RealClock {
    fn elapsed(&self) -> std::time::Duration {
        self.0.elapsed()
    }

    fn pause(&self, interval: std::time::Duration) {
        profile::thread::sleep(interval);
    }
}

/// A clock whose time moves only when the journey moves it.
///
/// A wait on it still looks at its predicate every real interval, so the work it waits on
/// is observed as it happens; only its deadline is the journey's to spend. Each move opens
/// a new reading, and [`read_again`](Self::read_again) says whether the wait has read the
/// moved time and then looked once more — that is, read it and not given up.
#[derive(Default)]
pub struct ManualClock {
    time: std::sync::Mutex<(std::time::Duration, u32)>,
}

impl ManualClock {
    /// Move the clock on by `by`.
    pub fn advance(&self, by: std::time::Duration) {
        let mut time = self.time.lock().expect("the clock is readable");
        *time = (time.0.saturating_add(by), 0);
    }

    /// Whether the wait has read the time since the last move at least twice.
    pub fn read_again(&self) -> bool {
        self.time.lock().expect("the clock is readable").1 >= 2
    }

    /// A guard that, once dropped, moves the clock past any deadline — so a wait on it
    /// ends, rather than holding the scope its journey runs it in when that journey
    /// fails with the clock still.
    pub fn expiring(&self) -> Expiry<'_> {
        Expiry(self)
    }
}

/// [`ManualClock::expiring`]'s guard.
pub struct Expiry<'a>(&'a ManualClock);

impl Drop for Expiry<'_> {
    fn drop(&mut self) {
        // Poisoned only by a panic while the lock was held, which nothing here makes.
        if let Ok(mut time) = self.0.time.lock() {
            *time = (std::time::Duration::MAX, 0);
        }
    }
}

impl Clock for ManualClock {
    fn elapsed(&self) -> std::time::Duration {
        let mut time = self.time.lock().expect("the clock is readable");
        time.1 = time.1.saturating_add(1);
        time.0
    }

    fn pause(&self, interval: std::time::Duration) {
        profile::thread::sleep(interval);
    }
}

/// Move `from` onto `to`, waiting out a holder that has not let go of it yet.
///
/// The store journeys rename the store's folder away and back while the run under test
/// keeps writing to it. Windows refuses to rename a directory at all while any handle
/// beneath it is open — `PermissionDenied` — so that write is what refuses the move,
/// and it is gone a moment later. A folder that never moves still fails, under the
/// caller's own words and carrying the last refusal.
pub fn renamed(from: &Path, to: &Path, what: &str) {
    renamed_within(from, to, what, std::time::Duration::from_secs(30));
}

/// The same move under a stated budget, for
/// [`a_move_nothing_ever_lets_go_of_fails_under_the_caller_s_own_words`] — which asks
/// what happens when the holder never lets go, and cannot spend the real budget finding
/// out.
fn renamed_within(from: &Path, to: &Path, what: &str, within: std::time::Duration) {
    let mut refused = None;
    let moved =
        waited_for(
            within,
            std::time::Duration::from_millis(20),
            || match profile::fs::rename(from, to) {
                Ok(()) => true,
                Err(why) => {
                    refused = Some(why);
                    false
                }
            },
        );
    assert!(
        moved,
        "{what}: {} never moved to {}: {}",
        from.display(),
        to.display(),
        refused.expect("a wait that ran out asked at least once"),
    );
}

/// Take a store away so that nothing can put it back until [`restored`] does.
///
/// A move alone is not that while the run under test is still writing to the store.
/// `onetaskgraph` writes each document by its path, creating the folders that path names
/// on the way, and `project copy` writes the project's own document again after its tasks
/// — so a copy the move lands inside puts a folder back under the store's old name,
/// holding that project, and every command after it is answered by the store the move was
/// meant to take away. A Windows leg met exactly that: the run's projection never failed,
/// and the journey waiting for the failure timed out.
///
/// So once the folder has moved, a plain file holds its name. A store whose root is a file
/// is refused by every command, and nothing can create a path beneath a file. A folder a
/// writer put back before the file was placed is moved aside as well: what it holds is
/// that writer's last word, not the store.
///
/// The file is placed the moment that folder has moved, not one poll later. A writer
/// still writing recreates the folder within a millisecond of finding it gone, so a
/// hold that waited out the poll between the two found the name taken again on every
/// attempt: a Windows leg spent the whole budget that way, refused `Access is denied`
/// each time for opening the recreated folder as a file.
pub fn unreachable(store: &Path, aside: &Path, what: &str) {
    renamed(store, aside, what);
    let mut put_back = 0;
    let mut refused = None;
    let hold = |refused: &mut Option<std::io::Error>| match profile::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(store)
    {
        Ok(_) => true,
        Err(why) => {
            *refused = Some(why);
            false
        }
    };
    let held = waited_for(
        std::time::Duration::from_secs(30),
        std::time::Duration::from_millis(20),
        || {
            if hold(&mut refused) {
                return true;
            }
            if !store.is_dir() {
                return false;
            }
            let mut beside = aside.as_os_str().to_owned();
            beside.push(format!("-put-back-{put_back}"));
            if profile::fs::rename(store, PathBuf::from(beside)).is_err() {
                return false;
            }
            put_back += 1;
            hold(&mut refused)
        },
    );
    assert!(
        held,
        "{what}: nothing could hold {} once the store moved to {}: {}",
        store.display(),
        aside.display(),
        refused.expect("a wait that ran out asked at least once"),
    );
}

/// Put back a store [`unreachable`] took away, once whatever still has its name open
/// lets go of it.
pub fn restored(aside: &Path, store: &Path, what: &str) {
    let mut refused = None;
    let cleared = waited_for(
        std::time::Duration::from_secs(30),
        std::time::Duration::from_millis(20),
        || match profile::fs::remove_file(store) {
            Ok(()) => true,
            Err(why) if why.kind() == std::io::ErrorKind::NotFound => true,
            Err(why) => {
                refused = Some(why);
                false
            }
        },
    );
    assert!(
        cleared,
        "{what}: the file holding {} never let go: {}",
        store.display(),
        refused.expect("a wait that ran out asked at least once"),
    );
    renamed(aside, store, what);
}

/// A store taken away stays away from a writer that was already writing to it, and comes
/// back whole.
///
/// The writer does what a `project copy` the move lands inside does: it resolved the
/// store's path before the move and goes on writing a document beneath it, creating the
/// folders that document names. A move alone lets it put the store back, which is how this
/// fails against [`renamed`]; what reads the store on either side is the store the engine
/// links, which is what a journey's run reads it through.
// llmlint: ignore-block[tests_mirror_real_usage] the subject is the harness's own outage,
// which the journeys built on it cannot assert about themselves; the writer stands in for
// a sibling process caught mid-copy, an interval no real command can be held inside.
#[test]
fn a_store_taken_away_stays_away_from_a_writer_already_writing_to_it() {
    let world = World::new("harness-store-unreachable");
    let project = world.plan("held", &plan_of("held", vec![agent("only", &[])]));
    let store = world.store();
    let aside = world.root.join("plan-store-unavailable");
    let writing = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
    let writer = {
        let store = store.clone();
        let writing = std::sync::Arc::clone(&writing);
        std::thread::spawn(move || {
            while writing.load(std::sync::atomic::Ordering::SeqCst) {
                let _ = profile::fs::create_dir_all(store.join("projects")).and_then(|()| {
                    profile::fs::write(
                        store.join("projects").join("written-late.md"),
                        "---\ntitle: late\n---\n",
                    )
                });
                profile::thread::sleep(std::time::Duration::from_millis(1));
            }
        })
    };

    unreachable(&store, &aside, "the store becomes unreachable");
    // Long enough for a writer that got in after the move to have put the store back.
    profile::thread::sleep(std::time::Duration::from_millis(200));
    writing.store(false, std::sync::atomic::Ordering::SeqCst);
    writer.join().expect("the writer ends");

    assert!(
        !store.is_dir(),
        "a writer that was already writing put the store back under its old name"
    );
    assert!(
        world.store_answers_project(&project).is_err(),
        "the store still read a store that was taken away"
    );

    restored(&aside, &store, "the store returns");
    assert_eq!(
        world.store_project(&project)["items"][0]["id"],
        json!(project),
        "the store came back without the project it held"
    );
} // llmlint: ignore-end[tests_mirror_real_usage]

/// A move something still holds happens once the holder lets go.
///
/// The holder here is a name that is occupied rather than a handle that is open,
/// because an open handle is only refused on the one platform this cannot run on: a
/// non-empty directory in the way refuses the move on every platform the suite runs on,
/// and stops refusing it the moment it is emptied. That is the shape the Windows leg
/// meets — a refusal that is about *now* rather than about the move — so it is the shape
/// worth driving where it can be driven.
// llmlint: ignore-block[tests_mirror_real_usage] this holds the suite's own scaffolding
// rather than a journey: the property is what the harness does when the host refuses a
// move, which the journeys built on it cannot assert about themselves. Those journeys —
// `store.rs`'s six store outages — do drive the binary.
#[test]
fn a_move_something_still_holds_happens_once_the_holder_lets_go() {
    let world = World::new("harness-rename-held");
    let store = world.root.join("held-store");
    profile::fs::create_dir_all(store.join("projects")).expect("a store to move");
    let onto = world.root.join("held-store-moved");
    profile::fs::create_dir_all(&onto).expect("an occupied name to move onto");
    let holder = onto.join("still-here");
    profile::fs::write(&holder, "what holds the name").expect("the holder is written");

    let letting_go = std::thread::spawn(move || {
        profile::thread::sleep(std::time::Duration::from_millis(200));
        profile::fs::remove_file(&holder).expect("the holder lets go");
    });
    renamed(&store, &onto, "the held store moves");
    letting_go.join().expect("the holder ends");

    assert!(
        onto.join("projects").is_dir(),
        "the move reported success without moving the store"
    );
    assert!(!store.exists(), "the store is still where it started");
} // llmlint: ignore-end[tests_mirror_real_usage]

/// A move nothing ever lets go of fails, under the caller's own words and carrying the
/// refusal that kept it.
///
/// What a journey reads in a CI log is this line, so it says which of that journey's
/// several moves this was, both paths, and what the host actually said — the last of
/// those being the whole difference between a store somebody still holds and a store
/// that was never there.
// llmlint: ignore-block[tests_mirror_real_usage] as above: the subject is the harness's
// own refusal, which is not something a journey can assert about itself.
#[test]
fn a_move_nothing_ever_lets_go_of_fails_under_the_caller_s_own_words() {
    let world = World::new("harness-rename-refused");
    let store = world.root.join("stuck-store");
    profile::fs::create_dir_all(store.join("projects")).expect("a store to move");
    let onto = world.root.join("stuck-store-moved");
    profile::fs::create_dir_all(&onto).expect("an occupied name to move onto");
    profile::fs::write(onto.join("still-here"), "what never lets go")
        .expect("the holder is written");

    let refused = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        renamed_within(
            &store,
            &onto,
            "the stuck store becomes unreachable",
            std::time::Duration::from_millis(200),
        );
    }))
    .expect_err("a move onto a name nothing releases was reported as done");
    let said = refused
        .downcast_ref::<String>()
        .expect("the refusal is a message");

    assert!(
        said.contains("the stuck store becomes unreachable"),
        "the refusal does not say which move it was: {said}"
    );
    assert!(
        said.contains(&store.display().to_string()) && said.contains(&onto.display().to_string()),
        "the refusal does not name both paths: {said}"
    );
    let host = profile::fs::rename(&store, &onto).expect_err("the name is still occupied");
    assert!(
        said.contains(&host.to_string()),
        "the refusal does not carry what the host said, which is the whole difference \
         between a store somebody still holds and a store that was never there: {said}"
    );
    assert!(
        store.join("projects").is_dir(),
        "the refused move took the store anyway"
    );
} // llmlint: ignore-end[tests_mirror_real_usage]

/// How many worlds this process still holds.
///
/// The doubles this process linked are shared by all of them, so they are
/// released when the last one goes — never on the first, which
/// [`as_session`](World::as_session) makes a real case.
///
/// A lock rather than a counter, because the last world's teardown is not one
/// step: it ends every descendant this process has, over several walks of the
/// process table. A world made on another thread while that runs would have its
/// first child — a nested `cargo build` of the doubles, in
/// `profiling::a_process_running_several_journeys_writes_no_record` — killed
/// silently by a teardown that had already decided it was the last. So the last
/// world holds this from its count until its teardown is over, and a new world
/// waits for it.
static LIVE: std::sync::Mutex<usize> = std::sync::Mutex::new(0);

/// The world count, held. A test that panicked holding it has still counted
/// right, so a poisoned lock is read through rather than failing every world after.
fn live() -> std::sync::MutexGuard<'static, usize> {
    LIVE.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

// The same environment lock covers repository registration and native cleanup.
static POINTING: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Apply a world's command environment to one synchronous library call, then
/// restore every value, including removed variables, even while unwinding.
struct WorldEnvironment {
    _held: std::sync::MutexGuard<'static, ()>,
    saved: Vec<(std::ffi::OsString, Option<std::ffi::OsString>)>,
}

impl WorldEnvironment {
    fn enter(command: &Command) -> Self {
        let held = POINTING.lock().unwrap_or_else(|held| held.into_inner());
        let changes: Vec<_> = command
            .get_envs()
            .map(|(key, value)| (key.to_owned(), value.map(std::ffi::OsStr::to_owned)))
            .collect();
        let saved = changes
            .iter()
            .map(|(key, _)| (key.clone(), std::env::var_os(key)))
            .collect();
        let environment = Self { _held: held, saved };
        for (key, value) in changes {
            match value {
                Some(value) => std::env::set_var(key, value),
                None => std::env::remove_var(key),
            }
        }
        environment
    }
}

impl Drop for WorldEnvironment {
    fn drop(&mut self) {
        for (key, value) in &self.saved {
            match value {
                Some(value) => std::env::set_var(key, value),
                None => std::env::remove_var(key),
            }
        }
    }
}

impl World {
    /// Stop the runs this world started that can be stopped, before it goes.
    ///
    /// A detached launch retains a driver on purpose — the process that returns
    /// from `start --detach` is not the one driving the run — so a journey that
    /// asserts what it came for and ends mid-run leaves that driver, and the
    /// processes under it, with no test left to own them. On Windows a child
    /// inherits every inheritable handle its parent holds, and one of those is
    /// the pipe `cargo nextest` reads this test's output from: the test exits,
    /// the pipe never reaches EOF, and the test is reported `LEAK`.
    ///
    /// Through the approved `verbs::stop` API, whose body the CLI calls too.
    /// Cleanup has no stdout or exit-code assertion; explicit stop journeys
    /// still drive the compiled binary. `force` stops a run another session's
    /// label owns, as a world seen through [`as_session`](World::as_session) may.
    ///
    /// What it cannot stop it leaves, which is why it promises only the runs it
    /// can: `stop` refuses a run whose dispatch registry it cannot read, and
    /// `driver::a_dispatch_this_run_cannot_record_is_refused_and_does_not_run`
    /// takes that registry away on purpose. The driver of such a run is still
    /// ended — any live process a run's launch record or lock names, proved by
    /// its start — so no driver outlives the journey that started it.
    ///
    /// Answers the process group of each run's retained driver: the engine gives
    /// that driver a group of its own whose id is its pid, which the launch record
    /// names before the driver starts any dispatch, and every dispatch the driver
    /// starts inherits it. Read before anything is stopped, while a live driver's
    /// start still proves its pid; a driver already gone is answered too, because
    /// a group that still holds a member keeps its id from being given to anyone
    /// else.
    fn stop_the_runs_it_can(&self) -> Vec<u32> {
        let Ok(entries) = profile::fs::read_dir(&self.runs) else {
            return Vec::new();
        };
        let directories: Vec<PathBuf> = entries.flatten().map(|entry| entry.path()).collect();
        // Every driver a run's records name, read before anything is stopped: a driver a
        // stop could not reach — one waiting on a decision under a record a journey spoiled —
        // is ended by its proved pid below, so no journey leaves a driver behind it.
        let drivers: Vec<(u32, String)> = directories
            .iter()
            .flat_map(|run| [run.join("launch.json"), run.join("owner.lock")])
            .filter_map(|record| {
                let text = profile::fs::read_to_string(record).ok()?;
                let record: Value = serde_json::from_str(&text).ok()?;
                let pid = u32::try_from(record["pid"].as_u64()?).ok()?;
                let started = record["started"].as_str().filter(|s| !s.is_empty())?;
                Some((pid, started.to_owned()))
            })
            .collect();
        let driver_groups: Vec<u32> = directories
            .iter()
            .filter_map(|run| {
                let text = profile::fs::read_to_string(run.join("launch.json")).ok()?;
                let record: Value = serde_json::from_str(&text).ok()?;
                let pid = u32::try_from(record["pid"].as_u64()?).ok()?;
                let started = record["started"].as_str()?;
                (start_stamp(pid).as_deref() == Some(started) || process_ended(pid)).then_some(pid)
            })
            .collect();
        let runs: Vec<_> = directories
            .iter()
            .filter(|run| run.join("launch.json").is_file())
            .filter_map(|run| run.file_name()?.to_str().map(str::to_owned))
            .collect();
        self.stop_runs(&runs);
        for (pid, started) in drivers {
            if start_stamp(pid).as_deref() == Some(started.as_str()) {
                end_driver_process(pid);
            }
        }
        driver_groups
    }

    /// Stop each of `runs` through the approved `verbs::stop` API, as
    /// [`stop_the_runs_it_can`](Self::stop_the_runs_it_can) says.
    fn stop_runs(&self, runs: &[String]) {
        if runs.is_empty() {
            return;
        }
        let command = self.cmd(&[]);
        let _environment = WorldEnvironment::enter(&command);
        for run in runs {
            let paths = onepipeline::views::RunPaths::under(&self.runs, run);
            let _ = onepipeline::verbs::stop(
                &paths,
                onepipeline::verbs::StopRequest {
                    session: &self.session,
                    force: true,
                },
            );
        }
    }
}

impl Drop for World {
    fn drop(&mut self) {
        let driver_groups = self.stop_the_runs_it_can();
        // Then every process group this world owns: its runs' drivers', and what
        // its register names, while the register is still there to read. A
        // member of one is reached whether or not its parent has exited, which
        // the walk below cannot do on Unix. The register goes with the root, so
        // a world that removes the root is the one that ends what it names.
        let register = self.home.is_none().then(|| self.process_groups());
        let mut left: Vec<String> = onepipeline_testfakes::containment::end_owned_groups(
            register.as_deref(),
            &driver_groups,
        )
        .err()
        .into_iter()
        .collect();
        let mut live = live();
        *live -= 1;
        let last = *live == 0;
        // Then whatever that left — what `stop` had no run to reach it through, or
        // no longer found under the run's driver — once no world is left that
        // could still want it. `containment` says why and what each platform
        // reaches. Before the directories go, because Windows will not remove a
        // directory a running process is in.
        if last {
            left.extend(onepipeline_testfakes::containment::end_descendants().err());
        }
        let left = (!left.is_empty()).then(|| left.join("; "));
        // A host [`on_host`](World::on_host) made removes only what is its own: the world it
        // was made from still has runs to stop and a root to remove.
        let removed = match &self.home {
            Some(home) => home.parent().unwrap_or(&self.root),
            None => &self.root,
        };
        let _ = profile::fs::remove_dir_all(removed);
        // The links this process made, released with the last world that could
        // still have spawned through them, so a suite leaves nothing in the
        // target directory. Best-effort: Windows refuses to unlink a running
        // image, and a directory left behind there costs a directory entry
        // rather than a binary, because these are links and not copies.
        if last {
            let _ = profile::fs::remove_dir_all(held_dir());
        }
        drop(live);
        // Said last, so a teardown that fails still removes what it made; and not
        // while the test is already failing: a second panic during the first
        // aborts, and loses the message that says why.
        if let Some(left) = left {
            assert!(
                std::thread::panicking(),
                "this test's teardown left processes running: {left}"
            );
        }
    }
}

/// A world made on one thread while another thread's last world tears down keeps
/// the child it starts. Both threads are released together, many times over, so
/// the new world's child is spawned inside the teardown's walks of the process
/// table whenever the count let that teardown think it was the last.
// llmlint: ignore-block[tests_mirror_real_usage] the subject is the harness's own
// teardown, which no journey built on it can assert about itself: the race is between
// two worlds in one process, an interval no command of the binary can be held inside.
// The journey that met it is `profiling::a_process_running_several_journeys_writes_no_record`,
// whose nested `cargo build` this teardown killed; the child here stands in for that build.
#[cfg(unix)]
#[test]
fn a_world_made_while_the_last_one_tears_down_keeps_its_child() {
    for round in 0..20 {
        let ending = World::new("teardown-ending");
        let gate = std::sync::Arc::new(std::sync::Barrier::new(2));
        let released = std::sync::Arc::clone(&gate);
        let teardown = std::thread::spawn(move || {
            released.wait();
            drop(ending);
        });
        gate.wait();
        let world = World::new("teardown-starting");
        let mut child = Command::new("sleep")
            .arg("30")
            .stdin(Stdio::null())
            .spawn()
            .expect("a child starts");
        teardown.join().expect("the teardown finishes");
        assert_eq!(
            child.try_wait().expect("the child's state is readable"),
            None,
            "round {round}: another world's teardown ended this world's child"
        );
        drop(world);
        assert!(
            child
                .try_wait()
                .expect("the child's state is readable")
                .is_some(),
            "round {round}: the last world's teardown ends its child"
        );
    }
}
// llmlint: ignore-end[tests_mirror_real_usage]

/// `teardown: signalled` is the binary's own evidence: `stop` saying it listed a
/// tree, signalled every process in it, and then watched them go — which
/// `nothing-to-stop` would not, and which is the difference between a run this
/// suite ended and one it merely outlived.
///
/// Started detached, because that is the launch that retains a process: an
/// attached one drives in the command the journey is already waiting on.
// llmlint: ignore-block[tests_mirror_real_usage] the subject is this suite's own
// scaffolding: what a *journey* does at its end is nothing, which is the point — the
// teardown runs from `Drop` and no journey can assert about its own. The verb it runs is
// the one an operator runs, and `driver.rs` drives it as a journey there.
#[test]
fn a_worlds_teardown_ends_a_run_that_is_still_working() {
    let world = World::new("teardown-signals");
    let run = "teardownsignals";
    world.script("build.wait", "hold");
    let plan = world.plan(run, &plan_of(run, vec![agent("build", &[])]));
    world.run(&["start", &plan, "--detach"]).exited(0);
    world.until("the run to dispatch something", |world| {
        !world.events_of(run, "node-dispatched").is_empty()
    });

    world.stop_the_runs_it_can();

    let stopped = world.events_of(run, "run-stopped");
    assert_eq!(
        stopped.len(),
        1,
        "the teardown left the run's driver running and recorded nothing: {}",
        world.dump()
    );
    assert_eq!(
        stopped[0]["payload"]["teardown"],
        serde_json::json!("signalled"),
        "the teardown found no live tree where the run was still holding a dispatch: {}",
        stopped[0]
    );
} // llmlint: ignore-end[tests_mirror_real_usage]

/// Keep another world alive so containment cannot hide a missed stop. Both
/// drivers must be gone after Drop, before the final world reaps descendants.
#[test]
fn teardown_stops_every_driver_without_spawning_the_cli() {
    let world = World::new("teardown-library");
    let mut drivers = Vec::new();
    for run in ["first", "second"] {
        let node = format!("{run}-work");
        world.script(&format!("{node}.wait"), "hold");
        let project = world.plan(run, &plan_of(run, vec![agent(&node, &[])]));
        world.run(&["start", &project, "--detach"]).exited(0);
        world.until("the driver to dispatch its held worker", |world| {
            !world.events_of(run, "node-dispatched").is_empty()
        });
        let pid =
            u32::try_from(world.run_json(run, "launch.json")["pid"].as_u64().unwrap()).unwrap();
        assert!(
            !process_ended(pid),
            "the driver must be alive before cleanup"
        );
        drivers.push(pid);
    }
    let holder = world.as_session("keep-containment-owned");
    let environment = std::env::vars_os().collect::<std::collections::BTreeMap<_, _>>();
    let starts = || {
        profile::snapshot()
            .programs
            .get("onepipeline")
            .map_or(0, |entry| entry.0)
    };
    let before = starts();
    let began = std::time::Instant::now();
    drop(world);
    println!(
        "teardown of two live runs: {:.6}s; CLI starts: {}",
        began.elapsed().as_secs_f64(),
        starts() - before
    );
    for pid in drivers {
        assert!(
            process_ended(pid),
            "cleanup left driver {pid} alive before containment"
        );
    }
    assert_eq!(
        starts(),
        before,
        "fixture cleanup does not need another CLI process"
    );
    assert!(
        std::env::vars_os().collect::<std::collections::BTreeMap<_, _>>() == environment,
        "cleanup restores the caller's environment"
    );
    drop(holder);
}

/// Reject invalid child settings before they enter a world. Unwinding that
/// constructor still stops its live driver and restores the caller's environment.
#[test]
fn teardown_with_invalid_child_settings_restores_the_environment() {
    let world = World::new("teardown-invalid-environment");
    world.script("work.wait", "hold");
    let project = world.plan("invalid", &plan_of("invalid", vec![agent("work", &[])]));
    world.run(&["start", &project, "--detach"]).exited(0);
    world.until("the run to dispatch", |world| {
        !world.events_of("invalid", "node-dispatched").is_empty()
    });
    let pid = u32::try_from(
        world.run_json("invalid", "launch.json")["pid"]
            .as_u64()
            .unwrap(),
    )
    .unwrap();
    let holder = world.as_session("keep-the-cleanup-owner");
    let before = std::env::vars_os().collect::<std::collections::BTreeMap<_, _>>();
    let refused = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        world.with_env("ONEPIPELINE_TEST_INVALID_ENV", "bad\0value")
    }));
    if let Ok(mut world) = refused {
        // A broken validator must fail this test without leaking its driver.
        world
            .environment
            .retain(|(key, _)| key != "ONEPIPELINE_TEST_INVALID_ENV");
        drop(world);
        panic!("an invalid child setting must be rejected");
    }
    assert!(
        std::env::vars_os().collect::<std::collections::BTreeMap<_, _>>() == before,
        "the caller's environment was not restored"
    );
    assert!(
        process_ended(pid),
        "invalid configuration left driver {pid} alive before containment"
    );
    drop(holder);
}

/// A native caller inherits the world's removals as well as its assignments;
/// unwinding after the real stop restores both for the next caller.
#[test]
fn a_native_stop_restores_removed_settings_when_its_caller_unwinds() {
    let world = World::new("teardown-unwind");
    world.script("work.wait", "hold");
    let project = world.plan("unwind", &plan_of("unwind", vec![agent("work", &[])]));
    world.run(&["start", &project, "--detach"]).exited(0);
    world.until("the driver to dispatch", |world| {
        !world.events_of("unwind", "node-dispatched").is_empty()
    });
    let pid = u32::try_from(
        world.run_json("unwind", "launch.json")["pid"]
            .as_u64()
            .unwrap(),
    )
    .unwrap();
    let holder = world.as_session("keep-the-unwind-owner");
    let key = onepipeline::cli::FLOW_ENV;
    let previous = std::env::var_os(key);
    std::env::set_var(key, "the parent owns this setting");
    let before = std::env::vars_os().collect::<std::collections::BTreeMap<_, _>>();
    let command = world.cmd(&[]);
    let unwound = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _environment = WorldEnvironment::enter(&command);
        let probe = Command::new("node")
            .args(["-e", "process.stdout.write(JSON.stringify({flow:process.env.ONEPIPELINE_FLOW??null,runs:process.env.ONEPIPELINE_RUNS_DIR}))"])
            .output().expect("a real child inherits the native caller's environment");
        assert!(probe.status.success());
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&probe.stdout).unwrap(),
            serde_json::json!({"flow": null, "runs": world.runs})
        );
        onepipeline::verbs::stop(
            &onepipeline::views::RunPaths::under(&world.runs, "unwind"),
            onepipeline::verbs::StopRequest {
                session: &world.session,
                force: true,
            },
        )
        .expect("the public API stops the real run");
        panic!("the native caller unwinds after stopping its run");
    }));
    let panic = unwound.expect_err("the native caller deliberately unwinds");
    assert_eq!(
        panic.downcast_ref::<&str>(),
        Some(&"the native caller unwinds after stopping its run")
    );
    assert!(
        std::env::vars_os().collect::<std::collections::BTreeMap<_, _>>() == before,
        "the caller's environment was not restored"
    );
    assert!(
        process_ended(pid),
        "the native stop left its driver alive before containment"
    );
    match previous {
        Some(value) => std::env::set_var(key, value),
        None => std::env::remove_var(key),
    }
    drop(world);
    drop(holder);
}

/// A dump carries what the run directory holds, including a file nothing in
/// this suite names.
///
/// The defect this pins is an absence a reader cannot see: the dump opened
/// `events.jsonl` and four write-back captures by name, so an artifact recorded
/// beside them was invisible — three consecutive dispatches proposed causes for
/// one failure and not one of them read the write-back's own error text, which
/// exists only on a runner. Enumerating the directory is what makes a later
/// artifact reach a reader without this suite being edited for it, so the file
/// written here is deliberately one no code in this repository knows about.
// llmlint: ignore-block[tests_mirror_real_usage] the subject is this suite's own
// diagnostic, and the only way to prove it carries what it has never heard of is to put
// something there it has never heard of. The run under it is a real one, started through
// the binary, and the dump reads the directory that run wrote.
#[test]
fn a_dump_carries_a_file_it_has_never_heard_of_from_the_run_directory() {
    let world = World::new("dump-enumerates");
    let run = "dumpenumerates";
    let plan = world.plan(run, &plan_of(run, vec![agent("build", &[])]));
    world.run(&["start", &plan, "--attach"]).exited(0).settled();

    // Whatever a producer drops beside the run's own records — here, the shape
    // of a capture a later change might add and this function would not know to
    // open.
    let artifact = "publication-writeback.stderr";
    let text = "onevcs: the write-back refused: no such identity 'origin'";
    profile::fs::write(world.runs.join(run).join(artifact), format!("{text}\n"))
        .expect("the run directory takes a file beside its own records");

    let dumped = world.dump();
    assert!(
        dumped.contains(artifact),
        "the dump named no artifact it had not been told about:\n{dumped}"
    );
    assert!(
        dumped.contains(text),
        "the dump named the artifact and carried none of what it holds:\n{dumped}"
    );
    // And the records it always carried are still there, including the ones in
    // the run's own subdirectories.
    assert!(
        dumped.contains("events.jsonl") && dumped.contains("node-settled"),
        "the dump lost the run's own event store:\n{dumped}"
    );
    assert!(
        dumped.contains("launch.json"),
        "the dump lost the record that says who owns the run:\n{dumped}"
    );
} // llmlint: ignore-end[tests_mirror_real_usage]

/// Unix-only for the same reason the other teardown-reading journeys in this
/// suite are — see [`abandonable_hook_script`]: what it asserts is read off the
/// host's own process table, through `ps`, and this suite has no Windows
/// spelling of that. What runs everywhere is the teardown itself, and the
/// journey above states its outcome in the binary's own words.
// llmlint: ignore-block[tests_mirror_real_usage] as above: a journey cannot assert what
// is true after itself, and being dropped is the only way this property is ever reached.
#[cfg(unix)]
#[test]
fn a_world_that_is_dropped_while_its_run_is_working_leaves_no_driver_behind() {
    let driver = {
        let world = World::new("teardown-drops");
        let run = "teardowndrops";
        world.script("build.wait", "hold");
        let plan = world.plan(run, &plan_of(run, vec![agent("build", &[])]));
        world.run(&["start", &plan, "--detach"]).exited(0);
        world.until("the run to dispatch something", |world| {
            !world.events_of(run, "node-dispatched").is_empty()
        });
        let driver = world.run_json(run, "launch.json")["pid"]
            .as_u64()
            .expect("the launch record names the driver that claimed the run");
        assert!(
            still_running(driver),
            "the driver was already gone, so this proves nothing about the teardown"
        );
        driver
    };

    assert!(
        !still_running(driver),
        "driver pid {driver} outlived the world that started it — on Windows it holds \
         the runner's own output pipe, which is what a leaky test is"
    );
}

/// A world dropped while its run waits on a decision — the driver an attached launch handed the
/// paused run to, which nothing will ever answer once the test has gone — leaves that driver gone
/// too. Unix-only and outside any journey for the reasons the journey above is, and inside the
/// same suppressed region.
#[cfg(unix)]
#[test]
fn a_world_that_is_dropped_while_its_run_waits_on_a_decision_leaves_no_driver_behind() {
    let driver = {
        let world = World::new("teardown-paused");
        let run = "teardownpaused";
        let plan = world.plan(run, &plan_of(run, vec![human("approve", &[])]));
        world
            .run(&["start", &plan, "--attach"])
            .exited(0)
            .out_has("\"settlement\":\"awaiting-planner\"");
        let driver = world.waiting_driver(run);
        assert!(
            still_running(u64::from(driver)),
            "no driver waits on the decision, so this proves nothing about the teardown"
        );
        driver
    };

    assert!(
        !still_running(u64::from(driver)),
        "the driver pid {driver} waiting on its run's decision outlived the world that started it"
    );
}

/// The same, for a run whose launch record a journey spoiled under its waiting driver: no stop
/// can reach that run, and the teardown still ends the driver its lock names, proved by its start.
#[cfg(unix)]
#[test]
fn a_world_whose_paused_run_no_stop_can_reach_still_leaves_no_driver_behind() {
    let driver = {
        let world = World::new("teardown-spoiled");
        let run = "teardownspoiled";
        let plan = world.plan(run, &plan_of(run, vec![human("approve", &[])]));
        world
            .run(&["start", &plan, "--attach"])
            .exited(0)
            .out_has("\"settlement\":\"awaiting-planner\"");
        let driver = world.waiting_driver(run);
        profile::fs::write(world.run_file(run, "launch.json"), "{ not a launch record")
            .expect("the launch record is spoiled");
        world.run(&["stop", run]).exited(2);
        assert!(
            still_running(u64::from(driver)),
            "the stop reached the driver after all, so this proves nothing about the teardown"
        );
        driver
    };

    assert!(
        !still_running(u64::from(driver)),
        "the driver pid {driver} of a run no stop could reach outlived the world that started it"
    );
}

/// Whether `pid` has yet to end, read as [`end_process`] waits on it: a driver the teardown
/// killed is a zombie until its new parent reaps it, which `kill -0` answers live, so asking
/// that way failed a teardown that had done its work inside the reaping window.
#[cfg(unix)]
fn still_running(pid: u64) -> bool {
    !process_ended(u32::try_from(pid).expect("a pid this host issued"))
} // llmlint: ignore-end[tests_mirror_real_usage]

/// A double this test started through a world's own spawning path, and the
/// long-lived process that double started in turn, are both gone once the world
/// is.
///
/// No run is involved, so the binary's own `stop` has nothing to walk: what ends
/// them is the teardown every world runs last. The descendant takes a process
/// group of its own on Unix, and both inherit this test's standard streams,
/// which is how a process left running makes nextest report a test `LEAK` and
/// keeps a CI step that tees the run waiting after its last test.
///
/// The double is still running at teardown here, which is the case every
/// platform reaches; the journey below is the one where it is not.
// llmlint: ignore-block[tests_mirror_real_usage] as above: a journey cannot assert what
// is true after itself, and being dropped is the only way this property is ever reached.
#[test]
fn a_worlds_teardown_ends_a_double_it_started_and_the_descendant_that_double_started() {
    let (pids, mut double) = {
        let world = World::new("teardown-descendant");
        let record = world.root.join("descendant.pids");
        let double = world
            .cmd_on(
                &self::double("fake-oneharness"),
                &["leave-a-descendant", &record.to_string_lossy(), "hold"],
            )
            .spawn()
            .expect("the double starts");
        let pids = left_descendant(&record);
        for pid in [pids.0, pids.1] {
            assert!(
                !process_ended(pid),
                "pid {pid} had ended before the teardown, so this proves nothing about it"
            );
        }
        (pids, double)
    };

    let (double_pid, descendant) = pids;
    assert!(
        process_ended(double_pid),
        "the double at pid {double_pid} outlived the world whose spawning path started it"
    );
    assert!(
        process_ended(descendant),
        "pid {descendant}, which the double at pid {double_pid} started, outlived the world \
         that started the double"
    );
    // Collected, so the ended double leaves no entry behind in this process.
    double.wait().expect("the ended double is collected");
}

/// The same, where what the double started is still on its way out when the
/// double is gone: killed beside the double, it is held at its exit by a tracer
/// outside the test's tree, so the double's death hands it to `init` before it
/// has finished. No walk from the test reaches it then, and it was a descendant
/// when the teardown found it; the teardown is not over until it has gone.
///
/// Linux only, because the exit stop is `ptrace`'s.
#[cfg(target_os = "linux")]
#[test]
// llmlint: ignore[expensive_tests_stay_behind_their_own_edge] the three-second hold is the
// property under test — a killed descendant still exiting after the walk has stopped finding
// it — and what it proves is `World`'s own teardown, which every e2e and note journey runs, so
// this edge is the harness's; one bounded hold does not warrant a project of its own.
fn a_worlds_teardown_waits_for_a_descendant_still_exiting_after_its_double_is_gone() {
    let (double_pid, descendant) = {
        let world = World::new("teardown-exiting");
        let record = world.root.join("descendant.pids");
        // Collected by nothing here: the teardown kills it, and its zombie is
        // this process's until it ends, which the assertions below allow for.
        let _double = world
            .cmd_on(
                &double("fake-oneharness"),
                &[
                    "leave-a-descendant",
                    &record.to_string_lossy(),
                    "hold-at-exit",
                ],
            )
            .spawn()
            .expect("the double starts");
        let pids = left_descendant(&record);
        for pid in [pids.0, pids.1] {
            assert!(
                !process_ended(pid),
                "pid {pid} had ended before the teardown, so this proves nothing about it"
            );
        }
        pids
    };

    assert!(
        process_ended(double_pid),
        "the double at pid {double_pid} outlived the world whose spawning path started it"
    );
    assert!(
        process_ended(descendant),
        "pid {descendant}, which the double at pid {double_pid} started and the teardown \
         killed, was still exiting when the world was gone"
    );
}

use onepipeline_testfakes::containment::PATIENCE_VARIABLE;

/// A teardown that has killed a descendant and still finds it running when its
/// patience runs out fails its test and names it, rather than waiting on it
/// for good or letting the test pass while it holds the test's output.
///
/// Held at its exit for longer than the teardown is let wait, so the teardown
/// has already signalled what it names. Linux only, because the exit stop is
/// `ptrace`'s.
#[cfg(target_os = "linux")]
#[test]
// llmlint: ignore[expensive_tests_stay_behind_their_own_edge] as for the journey above: the
// hold is the property under test, and what it proves is `World`'s own teardown.
fn a_worlds_teardown_names_a_killed_descendant_it_could_not_wait_out() {
    let world = World::new("teardown-outwaited");
    let record = world.root.join("descendant.pids");
    // Never waited on here: the teardown under test is what ends it.
    let _double = world
        .cmd_on(
            &double("fake-oneharness"),
            &[
                "leave-a-descendant",
                &record.to_string_lossy(),
                "hold-at-exit",
            ],
        )
        .spawn()
        .expect("the double starts");
    let (_, descendant) = left_descendant(&record);

    let refused = with_variable(PATIENCE_VARIABLE, "1000", move || drop(world))
        .expect_err("a teardown that could not wait out what it killed let its test pass");
    let said = panic_text(refused.as_ref());
    assert!(
        said.contains("this test's teardown left processes running")
            && said.contains(&descendant.to_string()),
        "the teardown's failure does not name pid {descendant}, which it killed and could not \
         wait out: {said}"
    );
    // Its exit finishes once the hold does; waited for here so this test does
    // not return while it still holds the test's output.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while !process_ended(descendant) {
        assert!(
            std::time::Instant::now() < deadline,
            "pid {descendant} never finished its exit"
        );
        profile::thread::sleep(std::time::Duration::from_millis(50));
    }
}

/// A teardown that runs out of patience fails its test and names what it left
/// running, rather than letting the test pass with them still there — and
/// what it left, it ends once it is given the time.
///
/// Out of patience at once, through the variable that says how long it waits,
/// so it gives up at its first look and before it has ended anything.
#[test]
fn a_worlds_teardown_that_runs_out_of_patience_names_what_it_left_running() {
    let world = World::new("teardown-impatient");
    let (double_pid, descendant) = holding_a_descendant(&world);

    let refused = with_variable(PATIENCE_VARIABLE, "0", move || drop(world))
        .expect_err("a teardown that left processes running let its test pass");
    let said = panic_text(refused.as_ref());
    assert!(
        said.contains("this test's teardown left processes running"),
        "the teardown's failure does not say what it is: {said}"
    );
    for pid in [double_pid, descendant] {
        assert!(
            said.contains(&pid.to_string()),
            "the teardown's failure does not name pid {pid}, which it left running: {said}"
        );
    }
    ends_what_it_left(&[double_pid, descendant]);
}

/// When the test is already failing, a teardown that also fails leaves the
/// test's own failure as the reason, rather than aborting the process over a
/// second panic and losing it.
#[test]
fn a_failing_tests_own_failure_survives_a_teardown_that_also_fails() {
    let world = World::new("teardown-impatient-failing");
    let (double_pid, descendant) = holding_a_descendant(&world);

    let failed = with_variable(PATIENCE_VARIABLE, "0", move || {
        let _world = world;
        panic!("the test's own failure");
    })
    .expect_err("the test's own failure was swallowed");
    assert_eq!(
        panic_text(failed.as_ref()),
        "the test's own failure",
        "the test's own failure is not what it failed with"
    );
    ends_what_it_left(&[double_pid, descendant]);
}

/// A teardown told to wait for something that is no length of time, or for
/// longer than it may, says so rather than guessing one — and with its own
/// patience back, ends what it found.
#[test]
fn a_worlds_teardown_given_a_patience_it_cannot_keep_fails_saying_so() {
    let world = World::new("teardown-unkeepable-patience");
    let (double_pid, descendant) = holding_a_descendant(&world);

    for (patience, refusal) in [
        ("soon", "is not a number of milliseconds"),
        ("600001", "is longer than the 600s a teardown may wait"),
    ] {
        let answered = with_variable(
            PATIENCE_VARIABLE,
            patience,
            onepipeline_testfakes::containment::end_descendants,
        )
        .expect("the teardown answers rather than panicking");
        let said = answered.expect_err("a patience the teardown cannot keep was kept");
        assert!(
            said.contains(PATIENCE_VARIABLE) && said.contains(refusal),
            "a patience of {patience:?} is not refused as one: {said}"
        );
    }
    drop(world);
    for pid in [double_pid, descendant] {
        assert!(
            process_ended(pid),
            "pid {pid} outlived the world once its patience was its own"
        );
    }
}

/// A teardown that cannot list this host's processes says so by name, rather
/// than passing with nothing ended.
#[cfg(unix)]
#[test]
fn a_worlds_teardown_that_cannot_list_processes_fails_saying_why() {
    let world = World::new("teardown-unlisted");
    let (double_pid, descendant) = holding_a_descendant(&world);
    let empty = world.root.join("no-programs");
    profile::fs::create_dir_all(&empty).expect("an empty directory to search");

    let refused = with_variable("PATH", &empty, move || drop(world))
        .expect_err("a teardown that could not look let its test pass");
    let said = panic_text(refused.as_ref());
    assert!(
        said.contains("this test's teardown left processes running")
            && said.contains("ps did not run"),
        "the teardown's failure does not say it could not list processes: {said}"
    );
    ends_what_it_left(&[double_pid, descendant]);
}

/// A teardown handed a process list it cannot read refuses it by name, rather
/// than reading it as a host with nothing left to end: a `ps` that fails, one
/// that writes something other than text, and one that writes a row that is no
/// process are each its own refusal — and with the host's own `ps` back, the
/// teardown ends what it found.
#[cfg(unix)]
#[test]
fn a_worlds_teardown_refuses_a_process_list_it_cannot_read() {
    let world = World::new("teardown-unreadable-list");
    let (double_pid, descendant) = holding_a_descendant(&world);
    for (case, script, refusal) in [
        ("fails", "exit 3", "ps exited"),
        (
            "not-text",
            "printf '\\377\\n'",
            "ps wrote something other than text",
        ),
        (
            "not-a-row",
            "printf 'not a process\\n'",
            "ps wrote a row that is not a process",
        ),
    ] {
        let bin = world.root.join(format!("ps-that-{case}"));
        profile::fs::create_dir_all(&bin).expect("a directory for the stand-in ps");
        let ps = bin.join("ps");
        profile::fs::write(&ps, format!("#!/bin/sh\n{script}\n")).expect("the stand-in ps");
        profile::fs::set_permissions(&ps, std::os::unix::fs::PermissionsExt::from_mode(0o755))
            .expect("the stand-in ps is runnable");

        let answered = with_variable("PATH", &bin, || {
            onepipeline_testfakes::containment::end_descendants()
        })
        .expect("the teardown answers rather than panicking");
        let said = answered.expect_err("a process list nobody could read was read as empty");
        assert!(
            said.contains(refusal),
            "a ps that {case} is not refused as one: {said}"
        );
    }
    drop(world);
    for pid in [double_pid, descendant] {
        assert!(
            process_ended(pid),
            "pid {pid} outlived the world once its process list could be read"
        );
    }
}

/// The same of the pass that ends a world's registered process groups: a `ps`
/// that cannot be found, that fails, that writes something other than text, or
/// that writes a row missing a column, with an id that is no number, or with a
/// state `ps` never writes is each its own refusal, never a group read as empty
/// — and with the host's own `ps` back, the teardown ends the orphaned group it
/// was asked about.
#[cfg(unix)]
#[test]
fn a_worlds_teardown_refuses_a_process_list_it_cannot_read_for_its_groups() {
    let world = World::new("teardown-unreadable-groups");
    let record = world.root.join("descendant.pids");
    let exited = world
        .cmd_on(
            &double("fake-oneharness"),
            &["leave-a-descendant", &record.to_string_lossy(), "exit"],
        )
        .status()
        .expect("the double runs");
    assert!(exited.success(), "the double refused: {exited}");
    let (_, orphan) = left_descendant(&record);
    let register = world.process_groups();
    for (case, script, refusal) in [
        ("is-missing", None, "ps did not run"),
        ("fails", Some("exit 3"), "ps exited"),
        (
            "not-text",
            Some("printf '\\377\\n'"),
            "ps wrote something other than text",
        ),
        (
            "short-a-column",
            Some("printf '12 12\\n'"),
            "ps wrote a row that is not a process",
        ),
        (
            "not-a-number",
            Some("printf 'twelve 12 S\\n'"),
            "ps wrote a row that is not a process",
        ),
        (
            "not-a-state",
            Some("printf '12 12 -\\n'"),
            "ps wrote a row that is not a process",
        ),
    ] {
        let bin = world.root.join(format!("groups-ps-that-{case}"));
        profile::fs::create_dir_all(&bin).expect("a directory for the stand-in ps");
        if let Some(script) = script {
            let ps = bin.join("ps");
            profile::fs::write(&ps, format!("#!/bin/sh\n{script}\n")).expect("the stand-in ps");
            profile::fs::set_permissions(&ps, std::os::unix::fs::PermissionsExt::from_mode(0o755))
                .expect("the stand-in ps is runnable");
        }

        let answered = with_variable("PATH", &bin, || {
            onepipeline_testfakes::containment::end_owned_groups(Some(&register), &[])
        })
        .expect("the teardown answers rather than panicking");
        let said = answered.expect_err("a process list nobody could read was read as empty");
        assert!(
            said.contains(refusal),
            "a ps that {case} is not refused as one: {said}"
        );
    }
    drop(world);
    assert!(
        process_ended(orphan),
        "pid {orphan} outlived the world once its process list could be read"
    );
}

/// A row whose state `ps` could not classify — the `?` macOS writes for a
/// process mid-exit, as `?<` — is a process the teardown ends, rather than a
/// row it refuses: the host's own `ps`, with the double's and its
/// descendant's states rewritten that way until each has ended, leaves the
/// teardown answering and neither still running.
#[cfg(unix)]
#[test]
fn a_worlds_teardown_ends_a_process_ps_lists_in_a_state_it_could_not_classify() {
    let world = World::new("teardown-unclassified-state");
    let (double_pid, descendant) = holding_a_descendant(&world);
    let host_path = std::env::var_os("PATH").expect("the host has a PATH");
    let bin = world.root.join("ps-unclassified");
    profile::fs::create_dir_all(&bin).expect("a directory for the stand-in ps");
    let ps = bin.join("ps");
    // The host's own `ps`, found on the host's own PATH. Only a row not yet a
    // zombie is rewritten: a zombie written `?` would be a process that never
    // ends, which is not what macOS reports.
    profile::fs::write(
        &ps,
        format!(
            "#!/bin/sh\nPATH='{}'\nexport PATH\n\
             ps \"$@\" | awk -v pids=' {double_pid} {descendant} ' \
             '{{ if (index(pids, \" \" $1 \" \") && $3 !~ /^Z/) $3 = \"?\" substr($3, 2); print }}'\n",
            host_path.to_string_lossy().replace('\'', "'\\''")
        ),
    )
    .expect("the stand-in ps");
    profile::fs::set_permissions(&ps, std::os::unix::fs::PermissionsExt::from_mode(0o755))
        .expect("the stand-in ps is runnable");

    let answered = with_variable("PATH", &bin, || {
        onepipeline_testfakes::containment::end_descendants()
    })
    .expect("the teardown answers rather than panicking");
    answered.expect("a row in a state ps could not classify was refused as no process");
    for pid in [double_pid, descendant] {
        assert!(
            process_ended(pid),
            "pid {pid}, listed in a state ps could not classify, outlived the teardown"
        );
    }
    drop(world);
}

/// More descendants than the teardown's first look has room for are all gone
/// once the world is: on Windows the job is asked again, with room for all of
/// them, rather than ended as far as the first answer went.
#[test]
fn a_worlds_teardown_ends_more_descendants_than_its_first_look_has_room_for() {
    let pids = {
        let world = World::new("teardown-many");
        let record = world.root.join("descendants.pids");
        // Never waited on here: the teardown under test is what ends it.
        let _double = world
            .cmd_on(
                &double("fake-oneharness"),
                &["leave-descendants", &record.to_string_lossy(), "80"],
            )
            .spawn()
            .expect("the double starts");
        let pids = recorded_pids(&record);
        assert_eq!(pids.len(), 81, "the record is not the double and 80 others");
        for pid in &pids {
            assert!(
                !process_ended(*pid),
                "pid {pid} had ended before the teardown, so this proves nothing about it"
            );
        }
        pids
    };

    let left: Vec<u32> = pids
        .into_iter()
        .filter(|pid| !process_ended(*pid))
        .collect();
    assert!(
        left.is_empty(),
        "pids {left:?} outlived the world whose spawning path started them"
    );
}

/// The same, where the double has already exited by the teardown and what it
/// started is an orphan: the process the Windows leg was left holding.
///
/// Every platform reaches it now. On Windows the orphan is still in this test's
/// job. On Unix it was handed to `init` when the double exited, out of reach of
/// any walk from this test, but it leads a process group the double registered
/// before it could exit, and the teardown ends every group the world's register
/// names, whoever parents its members by then.
#[test]
fn a_worlds_teardown_ends_a_descendant_whose_double_has_already_exited() {
    let descendant = {
        let world = World::new("teardown-orphan");
        let record = world.root.join("descendant.pids");
        let exited = world
            .cmd_on(
                &double("fake-oneharness"),
                &["leave-a-descendant", &record.to_string_lossy(), "exit"],
            )
            .status()
            .expect("the double runs");
        assert!(exited.success(), "the double refused: {exited}");
        let (double_pid, descendant) = left_descendant(&record);
        assert!(
            process_ended(double_pid),
            "the double at pid {double_pid} is still running, so its descendant is no orphan"
        );
        assert!(
            !process_ended(descendant),
            "pid {descendant} had ended before the teardown, so this proves nothing about it"
        );
        descendant
    };

    assert!(
        process_ended(descendant),
        "pid {descendant}, orphaned by a double this test started, outlived the world that \
         started it"
    );
}

/// The same for many orphans at once, each leading a group of its own that the
/// double registered before it exited: every one is ended, on every platform,
/// for the reasons the journey above gives.
#[test]
fn a_worlds_teardown_ends_every_descendant_whose_double_has_already_exited() {
    let orphans = {
        let world = World::new("teardown-orphans");
        let record = world.root.join("descendants.pids");
        let exited = world
            .cmd_on(
                &double("fake-oneharness"),
                &["leave-descendants", &record.to_string_lossy(), "8", "exit"],
            )
            .status()
            .expect("the double runs");
        assert!(exited.success(), "the double refused: {exited}");
        let pids = recorded_pids(&record);
        let [double_pid, orphans @ ..] = &pids[..] else {
            panic!("the record names no double: {pids:?}")
        };
        assert_eq!(
            orphans.len(),
            8,
            "the record is not the double and 8 others"
        );
        assert!(
            process_ended(*double_pid),
            "the double at pid {double_pid} is still running, so its descendants are no orphans"
        );
        for pid in orphans {
            assert!(
                !process_ended(*pid),
                "pid {pid} had ended before the teardown, so this proves nothing about it"
            );
        }
        orphans.to_vec()
    };

    let left: Vec<u32> = orphans
        .into_iter()
        .filter(|pid| !process_ended(*pid))
        .collect();
    assert!(
        left.is_empty(),
        "pids {left:?}, orphaned by a double this test started, outlived the world that \
         started it"
    );
}

/// A journey that fails an assertion before it releases its flow fixture ends
/// everything that flow started, including what its parents have already left
/// behind: a detached child of the flow's program, now `init`'s, and a
/// descendant that a double left in a process group of its own and then exited.
///
/// The flow is started as the landing journeys start theirs, through the real
/// `onepipeline flow run`, leading a group the world owns. The forced failure is
/// caught around the world's whole scope, so the teardown runs during the
/// unwind exactly as it does for a journey whose assertion fails. What follows
/// asks the host's process table, not the teardown, whether anything survived.
#[cfg(unix)]
#[test]
fn a_failing_journeys_teardown_ends_every_process_its_flow_left_behind() {
    let mut started: Option<FlowLeftovers> = None;
    let failed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let world = World::new("teardown-failing-flow");
        let record = world.root.join("descendant.pids");
        let program = world.root.join("program.pid");
        let detached = world.root.join("detached.pid");
        let ready = world.root.join("program.ready");
        let release = world.root.join("program.end");
        let script = world.root.join("plan.sh");
        let quote = |path: &Path| format!("'{}'", path.display());
        std::fs::write(
            &script,
            format!(
                "echo $$ > {program}\n\
                 (sleep 6123 & echo $! > {detached})\n\
                 {double} leave-a-descendant {record} exit || exit 70\n\
                 : > {ready}\n\
                 while [ ! -f {release} ]; do sleep 0.05; done\n",
                program = quote(&program),
                detached = quote(&detached),
                double = quote(&double("fake-oneharness")),
                record = quote(&record),
                ready = quote(&ready),
                release = quote(&release),
            ),
        )
        .expect("the program is written");
        let mut command = world.cmd(&[
            "flow",
            "run",
            "--name",
            "plan",
            "--",
            "sh",
            script.to_str().expect("a path"),
        ]);
        command.stdout(Stdio::null()).stderr(Stdio::null());
        // Never waited on: what it leaves is the teardown's to end.
        let flow = world.spawn_owned(&mut command).expect("flow run starts");
        world.until("the flow's program to be ready", |_| ready.is_file());
        let (double_pid, descendant) = left_descendant(&record);
        let leftovers = FlowLeftovers {
            flow: flow.id(),
            program: read_pid(&program),
            detached: read_pid(&detached),
            double: double_pid,
            descendant,
        };
        started = Some(leftovers);
        assert!(
            process_ended(double_pid),
            "the double at pid {double_pid} is still running, so its descendant is no orphan"
        );
        for pid in [leftovers.descendant, leftovers.detached, leftovers.program] {
            assert!(
                !process_ended(pid),
                "pid {pid} had ended before the teardown, so this proves nothing about it"
            );
        }
        assert_eq!(
            process_group_of(leftovers.program),
            Some(leftovers.flow),
            "the flow's program is not in the flow's group"
        );
        assert_eq!(
            process_group_of(descendant),
            Some(descendant),
            "the double's descendant does not lead a group of its own, so the separate-group \
             path was not taken"
        );
        assert!(
            release.is_file(),
            "forced: this journey fails before it releases its flow"
        );
    }));

    let payload = failed.expect_err("the forced assertion did not fail");
    assert!(
        panic_text(payload.as_ref()).contains("forced: this journey fails"),
        "the journey failed somewhere other than its forced assertion: {}",
        panic_text(payload.as_ref())
    );
    let left = started.expect("the journey failed before it read what its flow started");
    for (what, pid) in [
        (
            "the double's descendant, in a group of its own,",
            left.descendant,
        ),
        ("the program's detached child", left.detached),
        ("the flow's program", left.program),
        ("the double", left.double),
        ("`flow run`", left.flow),
    ] {
        assert!(
            process_ended(pid),
            "{what} at pid {pid} outlived the failed journey that started it"
        );
    }
    let members = live_members_of(&[left.flow, left.descendant]);
    assert!(
        members.is_empty(),
        "pids {members:?} of the flow's or the descendant's group outlived the failed journey"
    );
}

/// A process a detached run's dispatch leaves in the run's retained driver's
/// process group ends with the world that launched the run, after the run has
/// finished and its driver has exited.
///
/// The engine gives its retained driver a group of its own, and every dispatch
/// it starts inherits it; the launch record names that driver, and so that
/// group, before any dispatch starts. The dispatch here is the
/// `fake-oneagentgraph` double, which leaves behind a process holding its
/// output (`build.outlived-by`) that nothing in this journey releases. Its
/// parent has exited, so no walk from this test reaches it; the driver's group
/// does. The world is dropped as a journey's is, with nothing ended first.
#[cfg(unix)]
#[test]
fn a_worlds_teardown_ends_what_a_finished_runs_dispatch_left_in_its_drivers_group() {
    let (driver, members) = {
        let world = World::new("teardown-driver-group");
        world.script("build.outlived-by", "");
        let path = world.plan("left", &plan_of("left", vec![agent("build", &[])]));
        world.run(&["start", &path, "--detach"]).exited(0);
        world.until("the run to finish", |world| {
            world.run_file("left", "result.json").is_file()
        });
        let driver = u32::try_from(
            world.run_json("left", "launch.json")["pid"]
                .as_u64()
                .expect("the launch record names its driver"),
        )
        .expect("a pid");
        world.until("the run's driver to exit", |_| process_ended(driver));
        let members = live_members_of(&[driver]);
        assert!(
            !members.is_empty(),
            "nothing is left in the driver's group {driver}, so this proves nothing about it"
        );
        (driver, members)
    };

    let left = live_members_of(&[driver]);
    assert!(
        left.is_empty(),
        "pids {left:?} of the finished run's driver group {driver} (of {members:?} before the \
         teardown) outlived the world that launched it"
    );
}

/// A double that cannot write the register of groups ends the group it has
/// just made and fails saying why, rather than going on with a group no
/// teardown could reach.
///
/// The register is a directory here, which no process can append a line to.
/// The descendant inherits the double's output, so the double's output reaching
/// its end at all is the proof that the descendant has ended too: one left
/// running would hold it open, and this would wait for good.
#[cfg(unix)]
#[test]
fn a_double_that_cannot_register_its_group_ends_it_and_fails() {
    let world = World::new("teardown-unregistrable");
    let record = world.root.join("descendant.pids");
    let refused = world
        .cmd_on(
            &double("fake-oneharness"),
            &["leave-a-descendant", &record.to_string_lossy(), "exit"],
        )
        .env(
            onepipeline_testfakes::containment::GROUPS_VARIABLE,
            &world.root,
        )
        .output()
        .expect("the double runs");
    let said = String::from_utf8_lossy(&refused.stderr);
    assert_eq!(
        refused.status.code(),
        Some(78),
        "the double did not fail: {said}"
    );
    assert!(
        said.contains("could not be registered"),
        "the double's failure does not say its group could not be registered: {said}"
    );
    assert!(
        !record.exists(),
        "the double recorded a descendant it could not register"
    );
}

/// A teardown that cannot read its register of groups fails its test saying so,
/// rather than reading it as naming nothing.
#[test]
fn a_worlds_teardown_that_cannot_read_its_register_of_groups_fails_saying_why() {
    let world = World::new("teardown-unreadable-register");
    std::fs::create_dir_all(world.process_groups()).expect("the register is a directory");
    let refused = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || drop(world)))
        .expect_err("a teardown that could not read its register let its test pass");
    let said = panic_text(refused.as_ref());
    assert!(
        said.contains("the register of process groups") && said.contains("could not be read"),
        "the teardown's failure does not say its register could not be read: {said}"
    );
}

/// A register line that is no group id fails the teardown naming it, and only
/// once every group the register does name has been ended.
#[test]
fn a_worlds_teardown_ends_every_registered_group_before_it_names_a_line_that_is_no_group() {
    let world = World::new("teardown-malformed-register");
    let record = world.root.join("descendant.pids");
    let exited = world
        .cmd_on(
            &double("fake-oneharness"),
            &["leave-a-descendant", &record.to_string_lossy(), "exit"],
        )
        .status()
        .expect("the double runs");
    assert!(exited.success(), "the double refused: {exited}");
    let (_, descendant) = left_descendant(&record);
    assert!(
        !process_ended(descendant),
        "pid {descendant} had ended before the teardown, so this proves nothing about it"
    );
    let mut register = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(world.process_groups())
        .expect("the register opens");
    std::io::Write::write_all(&mut register, b"not-a-group\n").expect("the line is written");

    let refused = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || drop(world)))
        .expect_err("a teardown whose register holds a line that is no group let its test pass");
    let said = panic_text(refused.as_ref());
    assert!(
        said.contains("not-a-group"),
        "the teardown's failure does not name the line that is no group: {said}"
    );
    assert!(
        process_ended(descendant),
        "pid {descendant}, in a registered group, outlived a teardown that met a bad line"
    );
}

/// A register naming this test's own group, a broadcast, `init`'s group or an id
/// no group can have ends none of them: the teardown passes, and this test is
/// still running to say so. Were its own group ended, `SIGKILL` would have
/// taken this test with it.
#[cfg(unix)]
#[test]
fn a_worlds_teardown_never_ends_its_own_group_or_one_that_is_no_group() {
    let world = World::new("teardown-excluded-groups");
    let mine = process_group_of(std::process::id()).expect("this test has a group");
    for pgid in [mine, 0, 1, u32::MAX] {
        world.own_group(pgid);
    }
    drop(world);
    assert_eq!(
        process_group_of(std::process::id()),
        Some(mine),
        "this test's group is not what it was before the teardown"
    );
}

/// What [`a_failing_journeys_teardown_ends_every_process_its_flow_left_behind`]
/// read of its flow before it failed.
#[cfg(unix)]
#[derive(Clone, Copy)]
struct FlowLeftovers {
    /// `flow run`'s pid, which is its group's id.
    flow: u32,
    program: u32,
    detached: u32,
    double: u32,
    descendant: u32,
}

/// The pid a program wrote at `at`.
#[cfg(unix)]
fn read_pid(at: &Path) -> u32 {
    let text = profile::fs::read_to_string(at)
        .unwrap_or_else(|error| panic!("{} was not written: {error}", at.display()));
    text.trim()
        .parse()
        .unwrap_or_else(|_| panic!("{} holds no pid: {text:?}", at.display()))
}

/// The process group `pid` is in, while it is running.
#[cfg(unix)]
pub fn process_group_of(pid: u32) -> Option<u32> {
    let pid = libc::pid_t::try_from(pid).ok()?;
    // SAFETY: `getpgid` takes a pid and touches no memory; `-1` is its refusal.
    let group = unsafe { libc::getpgid(pid) };
    u32::try_from(group).ok()
}

/// Every pid the host's process table lists in any of `groups` that has not
/// ended, a zombie counting as ended for the reason [`process_ended`] gives.
#[cfg(unix)]
pub fn live_members_of(groups: &[u32]) -> Vec<u32> {
    let listed = Command::new("ps")
        .args(["-A", "-o", "pid=,pgid=,stat="])
        .env("LC_ALL", "C")
        .stderr(Stdio::null())
        .output()
        .expect("this host lists its processes");
    assert!(listed.status.success(), "ps exited {}", listed.status);
    let text = String::from_utf8(listed.stdout).expect("ps lists its processes as text");
    text.lines()
        .filter(|line| !line.trim().is_empty())
        .filter_map(|line| {
            let mut columns = line.split_whitespace();
            let row = (|| {
                let pid: u32 = columns.next()?.parse().ok()?;
                // Wider than a group id: Linux lists a process past having one
                // with the group `-1`, unsigned, which is no group of these.
                let group: i64 = columns.next()?.parse().ok()?;
                // A state `ps` writes: a one-letter code, or macOS's `?`, then flags.
                let state = columns.next()?;
                let code = state.chars().next()?;
                let well_formed = (code.is_ascii_alphabetic() || code == '?')
                    && state.chars().all(|flag| flag.is_ascii_graphic());
                well_formed.then(|| (pid, group, !state.starts_with('Z')))
            })();
            let (pid, group, live) =
                row.unwrap_or_else(|| panic!("ps wrote a row that is not a process: {line:?}"));
            let ours = groups.iter().any(|ours| i64::from(*ours) == group);
            (live && ours).then_some(pid)
        })
        .collect()
}
// llmlint: ignore-end[tests_mirror_real_usage]

/// The pids `fake-oneharness leave-a-descendant` records, once it has: the
/// double's own, then its descendant's.
fn left_descendant(record: &Path) -> (u32, u32) {
    let pids = recorded_pids(record);
    let [double, descendant] = pids[..] else {
        panic!("the record is not two pids: {pids:?}")
    };
    (double, descendant)
}

/// The pids a double records at `record`, once it has: its own first.
fn recorded_pids(record: &Path) -> Vec<u32> {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    let text = loop {
        if let Ok(text) = profile::fs::read_to_string(record) {
            break text;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the double never recorded what it started at {}",
            record.display()
        );
        profile::thread::sleep(std::time::Duration::from_millis(20));
    };
    text.split_whitespace()
        .map(|pid| {
            pid.parse()
                .ok()
                .filter(|pid| *pid != 0)
                .unwrap_or_else(|| panic!("the record is not pids: {text:?}"))
        })
        .collect()
}

/// Start a double from `world` that keeps running beside a descendant of its
/// own, and return both pids once both are.
fn holding_a_descendant(world: &World) -> (u32, u32) {
    let record = world.root.join("descendant.pids");
    // Never waited on here: the teardown under test is what ends it.
    let _double = world
        .cmd_on(
            &double("fake-oneharness"),
            &["leave-a-descendant", &record.to_string_lossy(), "hold"],
        )
        .spawn()
        .expect("the double starts");
    left_descendant(&record)
}

/// Run `run` with the environment variable `name` set to `value`, and put it
/// back as it was however `run` ends.
///
/// This process's own environment, which no other test shares: nextest runs
/// each in a process of its own.
fn with_variable<T>(
    name: &str,
    value: impl AsRef<std::ffi::OsStr>,
    run: impl FnOnce() -> T,
) -> std::thread::Result<T> {
    let was = std::env::var_os(name);
    std::env::set_var(name, value);
    // Unwind-safe in fact: nothing `run` could leave half-changed is read after
    // a panic except the variable, which is put back below either way, and the
    // panic itself, which is handed to the caller rather than resumed past.
    let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(run));
    match was {
        Some(was) => std::env::set_var(name, was),
        None => std::env::remove_var(name),
    }
    ran
}

/// End what a failed teardown left, as a teardown with its patience back does,
/// and hold it to having ended every one of `pids`.
fn ends_what_it_left(pids: &[u32]) {
    onepipeline_testfakes::containment::end_descendants()
        .expect("the teardown ends what it left once it is let");
    for pid in pids {
        assert!(
            process_ended(*pid),
            "pid {pid} is still running after the teardown that was let finish"
        );
    }
}

/// What a caught panic said: a `String` when `panic!` formatted its message, a
/// `&str` when it was a literal.
fn panic_text(payload: &(dyn std::any::Any + Send)) -> String {
    payload
        .downcast_ref::<String>()
        .cloned()
        .or_else(|| {
            payload
                .downcast_ref::<&str>()
                .map(|said| (*said).to_owned())
        })
        .unwrap_or_else(|| "a panic that said nothing".to_owned())
}

/// A repository `onevcs` knows about, and what its base branch carries.
pub struct Repository {
    /// The bare repository that stands in for the remote.
    pub origin: PathBuf,
    /// The registered execution and publication checkout.
    pub checkout: PathBuf,
}

impl World {
    /// Every change request this world's host was asked to open, in order.
    ///
    /// The host is `gh`, standing in at `onevcs`'s own `ONEVCS_GH` override, and
    /// it records what it was asked for — the title and the body a reviewer
    /// reads among them. That is the far side of a publication, which is the
    /// only place a drafted body is a fact rather than an argument this crate
    /// passed.
    pub fn changes_opened(&self) -> Vec<Value> {
        read_jsonl(&self.fakes.join("gh").join("opened.jsonl"))
    }
}

/// Whether one recorded `gh` invocation is `onevcs`'s probe of a repository's
/// visibility — `gh api repos/<owner>/<name> --include` and nothing more.
///
/// `onevcs` 0.44.0 on asks it before every write that could reach a public
/// destination, to decide what the public boundary screens, and 0.56.0 on asks it
/// with `--include`, so a host that did not answer is told from one that refused. The engine's
/// own ask of it, `onevcs::inspect_repositories`, is one GraphQL query, which also asks what
/// a merge requires where a criterion names it. Either reads the
/// repository's metadata and nothing of a change request, a merge path or a ref,
/// so a journey counting what a run asked the host about its *work* leaves it out.
pub fn is_visibility_probe(call: &Value) -> bool {
    let args: Vec<&str> = call["args"]
        .as_array()
        .map(|args| args.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    match args.as_slice() {
        ["api", path, "--include"] => path.split('/').count() == 3 && path.starts_with("repos/"),
        ["api", "graphql", "-f", query] => {
            query.starts_with("query=query { v0: repository(")
                || query.starts_with("query=query { r0: repository(")
        }
        _ => false,
    }
}

impl Repository {
    /// What the origin's base branch carries now, newest first.
    pub fn base_commits(&self, world: &World) -> Vec<String> {
        git(world, &self.origin, &["log", "--format=%s", "main"])
            .lines()
            .map(str::to_string)
            .collect()
    }

    /// One file's contents on the origin's base branch, if it carries one.
    pub fn base_file(&self, name: &str) -> Option<String> {
        let shown = Command::new("git")
            .arg("show")
            .arg(format!("main:{name}"))
            .current_dir(&self.origin)
            .output()
            .expect("git runs");
        shown
            .status
            .success()
            .then(|| String::from_utf8_lossy(&shown.stdout).into_owned())
    }

    /// Whether the registered checkout carries a branch.
    ///
    /// The checkout rather than the origin, because that is where a session
    /// hands its branch back: closing one copies the branch out of the
    /// disposable clone into the checkout, published or not, so this is where a
    /// preserved-but-unpublished workstream survives.
    pub fn has_branch(&self, world: &World, branch: &str) -> bool {
        !git(world, &self.checkout, &["branch", "--list", branch])
            .trim()
            .is_empty()
    }
}

/// What the one commit of [`World::repository`]'s seed carries as its README, and so
/// which [`template`] it copies.
pub const SERVICE_README: &str = "the repository under test\n";

/// Every world's global git configuration, and every template's.
const GITCONFIG: &str = "[core]\n\tlongpaths = true\n[maintenance]\n\tauto = false\n";

/// Point the process-global `ONEVCS_HOME`/`GIT_CONFIG_GLOBAL` pair at `home` and
/// `gitconfig` under the one lock [`World::pointed_at_this_world`] explains.
fn pointed_at(home: &Path, gitconfig: &Path) -> std::sync::MutexGuard<'static, ()> {
    let held = POINTING.lock().unwrap_or_else(|held| held.into_inner());
    std::env::set_var("ONEVCS_HOME", home);
    std::env::set_var("GIT_CONFIG_GLOBAL", gitconfig);
    held
}

/// `onevcs register <checkout> [--origin <origin>]`, run in this process under whatever
/// state root the caller pointed it at.
fn register_in_process(checkout: &Path, origin: Option<&str>) {
    use clap::Parser;
    let mut argv: Vec<String> = vec![
        "onevcs".to_owned(),
        "register".to_owned(),
        checkout.to_string_lossy().into_owned(),
    ];
    if let Some(origin) = origin {
        argv.push("--origin".to_owned());
        argv.push(origin.to_owned());
    }
    let code = onevcs::run(&onevcs::cli::Cli::parse_from(argv));
    assert_eq!(code, 0, "onevcs refused to register {}", checkout.display());
}

/// One seeded repository built once, which every world wanting that seed copies.
///
/// A bare origin holding one commit, a clone of it, and that clone registered once
/// under a state root of the template's own — so the settings `onevcs register`
/// writes into a checkout's configuration are already there in every copy, and a
/// world's own registration finds them set and starts nothing to write them.
pub struct Template {
    /// The directory the template is built in.
    pub dir: PathBuf,
    /// What `origin` names, spelled as `git clone` wrote it into the clone.
    url: String,
    /// The same origin spelled as this platform spells a path.
    origin_path: String,
}

/// The template for a repository whose one commit carries `readme`, built on first
/// use and then shared by every test of this nextest run.
///
/// Shared the way [`build`] shares the doubles: under nextest every test is a process
/// of its own, so a template made once per *process* would be made once per test and
/// save nothing. It is made under [`build_once`]'s lock in a directory named for the
/// run, and every later process copies what that marker says is complete. Outside
/// nextest the directory is named for the process instead. Neither goes with the last
/// world, which another thread's next world could be copying from; a later build
/// removes them once they are a day old.
pub fn template(readme: &str) -> Template {
    template_in(&templates_root(), readme)
}

/// [`template`], under `root` rather than this run's own directory: what lets the
/// harness's own test count what building one costs, whichever test of the run built
/// the shared one first.
pub fn template_in(root: &Path, readme: &str) -> Template {
    use sha2::Digest;
    let key: String = sha2::Sha256::digest(readme.as_bytes())
        .iter()
        .take(8)
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let dir = root.join(key);
    build_once(&dir, || build_template(&dir, readme));
    let read = |name: &str| {
        profile::fs::read_to_string(dir.join(name))
            .unwrap_or_else(|error| panic!("the template's {name} cannot be read: {error}"))
    };
    Template {
        url: read("origin-url"),
        origin_path: read("origin-path"),
        dir,
    }
}

/// Where this run's templates are made.
fn templates_root() -> PathBuf {
    match std::env::var("NEXTEST_RUN_ID") {
        Ok(run) => {
            assert!(
                !run.is_empty()
                    && run
                        .bytes()
                        .all(|byte| byte.is_ascii_hexdigit() || byte == b'-'),
                "nextest's run id must be a safe path component"
            );
            shared_templates().join(run)
        }
        Err(_) => shared_templates().join(format!("process-{}", std::process::id())),
    }
}

/// The directory every nextest run's templates are made under, beside the doubles.
fn shared_templates() -> PathBuf {
    binary()
        .parent()
        .expect("the binary is in a directory")
        .join("build")
        .join("world-templates")
}

/// Seed a bare origin in one plumbing transaction, clone it, and register the clone,
/// all inside `dir`. Whatever an interrupted builder left there is removed first.
fn build_template(dir: &Path, readme: &str) {
    let _fixture = profile::span(profile::Category::Fixture);
    let dir = resolved(dir);
    let (origin, checkout, home) = (
        dir.join("origin.git"),
        dir.join("checkout"),
        dir.join("home"),
    );
    for stale in [&origin, &checkout, &home] {
        let _ = profile::fs::remove_dir_all(stale);
    }
    let gitconfig = dir.join("gitconfig");
    profile::fs::write(&gitconfig, GITCONFIG).expect("the template's git config is written");
    profile::fs::create_dir_all(&origin).expect("a template origin");
    git_under(
        &gitconfig,
        &origin,
        &["init", "--bare", "--initial-branch=main"],
    );
    let message = "chore: seed the repository";
    let timestamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("the clock is after the epoch")
        .as_secs();
    let stream = format!(
        "blob\nmark :1\ndata {}\n{readme}\ncommit refs/heads/main\n\
         committer {GIT_WHO} <{GIT_EMAIL}> {timestamp} +0000\ndata {}\n{message}\n\
         M 100644 :1 README.md\n\ndone\n",
        readme.len(),
        message.len(),
    );
    let mut import = Command::new("git")
        .args(["fast-import", "--quiet", "--done"])
        .current_dir(&origin)
        .env("GIT_CONFIG_GLOBAL", &gitconfig)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("git imports the seed commit");
    std::io::Write::write_all(
        &mut import.stdin.take().expect("the import stream"),
        stream.as_bytes(),
    )
    .expect("the seed stream is written");
    let imported = import.wait_with_output().expect("git finishes importing");
    assert!(
        imported.status.success(),
        "{}",
        String::from_utf8_lossy(&imported.stderr)
    );
    git_under(
        &gitconfig,
        &dir,
        &[
            "clone",
            &origin.to_string_lossy(),
            &checkout.to_string_lossy(),
        ],
    );
    {
        let _git = profile::span(profile::Category::Git);
        let _held = pointed_at(&home, &gitconfig);
        register_in_process(&checkout, None);
    }
    let url = git_under(&gitconfig, &checkout, &["remote", "get-url", "origin"]);
    let url = url.trim_end_matches(['\r', '\n']);
    let origin_path = path_text(&origin);
    assert!(
        url == origin_path || url == origin_path.replace('\\', "/"),
        "git clone wrote the origin as {url:?}, which is no spelling of {origin_path:?} a copy \
         can be rewritten from"
    );
    profile::fs::write(dir.join("origin-url"), url).expect("the template's origin is written");
    profile::fs::write(dir.join("origin-path"), &origin_path)
        .expect("the template's origin path is written");
    forget_stale_runs();
}

/// Remove the templates of runs and processes that ended long ago, so a target
/// directory that runs the suite every day does not keep a template set per run for
/// ever. A day is far past any run of this suite, so no live run's are reached.
fn forget_stale_runs() {
    let Ok(runs) = profile::fs::read_dir(shared_templates()) else {
        return;
    };
    let day = std::time::Duration::from_secs(24 * 60 * 60);
    for run in runs.flatten() {
        let old = run
            .metadata()
            .and_then(|metadata| metadata.modified())
            .ok()
            .and_then(|modified| modified.elapsed().ok())
            .is_some_and(|age| age > day);
        if old {
            let _ = profile::fs::remove_dir_all(run.path());
        }
    }
}

/// Give `world` a seeded origin at `origin` and a clone of it at `checkout`, copied
/// from the [`template`] for `readme`, and answer what the clone's `origin` names.
///
/// The copies are plain files, so the world's repositories share nothing with the
/// template or with another world's. What named the template's location — the
/// clone's `origin` and the reflog lines `git clone` wrote — is rewritten to name
/// this world's origin, spelled as git spelled the template's; anything still naming
/// the template afterwards is refused here rather than read later by the engine.
fn seed_repository(world: &World, origin: &Path, checkout: &Path, readme: &str) -> String {
    seed_from(world, &template(readme), origin, checkout)
}

/// [`seed_repository`], from a template the caller already has.
///
/// A path is rewritten in both of the spellings a repository's files hold it in: as
/// written, in the reflog, and as `git config` escapes a value, in the configuration —
/// where every `\` of a Windows path is doubled, so the written spelling is no
/// substring of it.
fn seed_from(world: &World, template: &Template, origin: &Path, checkout: &Path) -> String {
    copy_tree(&template.dir.join("origin.git"), origin);
    copy_tree(&template.dir.join("checkout"), checkout);
    let origin_path = path_text(origin);
    let url = if template.url == template.origin_path {
        origin_path
    } else {
        origin_path.replace('\\', "/")
    };
    let spellings = [
        (config_escaped(&template.url), config_escaped(&url)),
        (template.url.clone(), url.clone()),
    ];
    for (path, text) in repository_text(&checkout.join(".git")) {
        let mut rewritten = text.clone();
        for (from, to) in &spellings {
            rewritten = rewritten.replace(from.as_str(), to);
        }
        if rewritten != text {
            profile::fs::write(&path, rewritten).expect("a copied repository file is rewritten");
        }
    }
    let dir = path_text(&resolved(&template.dir));
    let named = [
        config_escaped(&dir),
        config_escaped(&dir.replace('\\', "/")),
        dir.replace('\\', "/"),
        dir,
    ];
    for (path, text) in repository_text(&checkout.join(".git"))
        .into_iter()
        .chain(repository_text(origin))
    {
        assert!(
            !named.iter().any(|named| text.contains(named.as_str())),
            "{} still names the template it was copied from, in {}",
            path.display(),
            world.root.display()
        );
    }
    url
}

/// Copy a directory tree file by file, empty directories included.
fn copy_tree(from: &Path, to: &Path) {
    profile::fs::create_dir_all(to).expect("a directory of the copy");
    for entry in profile::fs::read_dir(from).expect("the template is readable") {
        let entry = entry.expect("a template entry");
        let target = to.join(entry.file_name());
        if entry.file_type().expect("a template entry's type").is_dir() {
            copy_tree(&entry.path(), &target);
        } else {
            profile::fs::copy(entry.path(), &target).expect("a template file is copied");
        }
    }
}

/// Every text file of a git directory outside its object store and index, with its
/// contents: the files that can name a path.
fn repository_text(git_dir: &Path) -> Vec<(PathBuf, String)> {
    let mut found = Vec::new();
    let mut pending = vec![git_dir.to_path_buf()];
    while let Some(dir) = pending.pop() {
        for entry in profile::fs::read_dir(&dir).expect("a repository directory is readable") {
            let entry = entry.expect("a repository entry");
            let path = entry.path();
            if entry.file_type().expect("an entry's type").is_dir() {
                if path != git_dir.join("objects") {
                    pending.push(path);
                }
            } else if path != git_dir.join("index") {
                if let Ok(text) = profile::fs::read_to_string(&path) {
                    found.push((path, text));
                }
            }
        }
    }
    found
}

/// `value` as `git config` writes it into a configuration file, short of the quotes
/// it adds around a value with outer spaces or a comment character.
fn config_escaped(value: &str) -> String {
    let mut escaped = String::new();
    for c in value.chars() {
        match c {
            '\\' => escaped.push_str("\\\\"),
            '"' => escaped.push_str("\\\""),
            '\t' => escaped.push_str("\\t"),
            '\n' => escaped.push_str("\\n"),
            c => escaped.push(c),
        }
    }
    escaped
}

/// Set `core.hooksPath` in a checkout's own configuration to `hooks`, written as
/// `git config core.hooksPath <hooks>` writes it — the key appended to the `[core]`
/// section a clone's configuration opens with, its value escaped and quoted by git's
/// own rules — without starting git to write it.
fn set_hooks_path(checkout: &Path, hooks: &Path) {
    let config = checkout.join(".git").join("config");
    let text = profile::fs::read_to_string(&config).expect("the checkout's config is readable");
    let value = path_text(hooks);
    let mut escaped = config_escaped(&value);
    if value.starts_with(' ') || value.ends_with(' ') || value.contains([';', '#']) {
        escaped = format!("\"{escaped}\"");
    }
    let mut lines: Vec<&str> = text.lines().collect();
    assert_eq!(
        lines.first().copied(),
        Some("[core]"),
        "a clone's configuration opens with its [core] section:\n{text}"
    );
    let end = lines
        .iter()
        .skip(1)
        .position(|line| line.starts_with('['))
        .map_or(lines.len(), |at| at + 1);
    let line = format!("\thooksPath = {escaped}");
    lines.insert(end, &line);
    profile::fs::write(&config, format!("{}\n", lines.join("\n")))
        .expect("the checkout's config is written");
}

#[test]
fn seeded_repositories_track_their_own_origin_and_keep_hooks() {
    let world = World::new("seed-repositories");
    let starts = || {
        profile::snapshot()
            .programs
            .get("git")
            .map_or(0, |entry| entry.0)
    };
    let readmes = [SERVICE_README, "the dependency repository\n"];
    // Under a root of this test's own, so what building a template costs is counted
    // here whichever test of the run built the shared ones first.
    let before = starts();
    for readme in readmes {
        template_in(&world.root.join("templates"), readme);
    }
    assert_eq!(
        starts() - before,
        8,
        "a template is seeded by an init, an import and a clone, and reads back the remote \
         its clone wrote"
    );
    for readme in readmes {
        template(readme);
    }
    let before = starts();
    let first = world.repository("local-direct", &["exit 1"]);
    let second = world.extra_repository("dependency");
    assert_eq!(
        starts() - before,
        0,
        "a world's repositories are copies of their templates: the hook is configured and \
         the remote is known without starting git"
    );
    assert_eq!(
        git(
            &world,
            &first.checkout,
            &["config", "--get", "core.hooksPath"]
        )
        .trim(),
        path_text(&hooks_dir(&world))
    );
    for (repository, readme) in [(&first, readmes[0]), (&second, readmes[1])] {
        assert_eq!(
            PathBuf::from(
                git(
                    &world,
                    &repository.checkout,
                    &["remote", "get-url", "origin"]
                )
                .trim()
            ),
            repository.origin
        );
        git(&world, &repository.checkout, &["fsck", "--strict"]);
        git(&world, &repository.origin, &["fsck", "--strict"]);
        assert_eq!(
            git(&world, &repository.checkout, &["show", "HEAD:README.md"]),
            readme
        );
        assert_eq!(
            git(&world, &repository.checkout, &["log", "-1", "--format=%s"]).trim(),
            "chore: seed the repository"
        );
        assert_eq!(
            git(&world, &repository.checkout, &["status", "--porcelain"]),
            ""
        );
        assert_eq!(
            git(&world, &repository.checkout, &["rev-parse", "HEAD"]),
            git(&world, &repository.origin, &["rev-parse", "main"])
        );
        assert_eq!(
            git(
                &world,
                &repository.checkout,
                &["rev-parse", "--abbrev-ref", "@{upstream}"]
            )
            .trim(),
            "origin/main"
        );
    }
    git(
        &world,
        &first.checkout,
        &["commit", "--allow-empty", "-m", "fix: exercise the hook"],
    );
    let pushed = Command::new("git")
        .arg("push")
        .current_dir(&first.checkout)
        .env("GIT_CONFIG_GLOBAL", world.gitconfig())
        .output()
        .unwrap();
    assert!(
        !pushed.status.success(),
        "the installed pre-push hook must still refuse"
    );
    assert_ne!(
        git(&world, &first.checkout, &["rev-parse", "HEAD"]),
        git(&world, &first.origin, &["rev-parse", "main"])
    );
}

/// Two worlds seeded from one template are two sets of repositories: what one does to
/// its checkout or origin — a commit, a branch, a setting — the other never sees, and
/// every path either names is inside its own world.
#[test]
fn worlds_copied_from_one_template_are_independent() {
    let (left, right) = (World::new("template-left"), World::new("template-right"));
    let ours = left.repository("local-direct", &["true"]);
    let theirs = right.repository("local-direct", &[]);
    let tip = |world: &World, repo: &Path, name: &str| {
        git(world, repo, &["rev-parse", name]).trim().to_owned()
    };
    assert_eq!(
        tip(&left, &ours.checkout, "HEAD"),
        tip(&right, &theirs.checkout, "HEAD"),
        "both worlds start from the one seed commit their template holds"
    );
    let seed = tip(&right, &theirs.origin, "main");

    git(
        &left,
        &ours.checkout,
        &["commit", "--allow-empty", "-m", "fix: only on the left"],
    );
    git(&left, &ours.checkout, &["push", "origin", "main"]);
    git(&left, &ours.checkout, &["branch", "left-only"]);
    git(&left, &ours.checkout, &["push", "origin", "left-only"]);
    git(&left, &ours.checkout, &["config", "e2e.side", "left"]);
    let pushed = tip(&left, &ours.origin, "main");
    assert_ne!(pushed, seed);

    assert_eq!(tip(&right, &theirs.origin, "main"), seed);
    assert_eq!(tip(&right, &theirs.checkout, "HEAD"), seed);
    for repo in [&theirs.origin, &theirs.checkout] {
        let present = Command::new("git")
            .args(["cat-file", "-e", &format!("{pushed}^{{commit}}")])
            .current_dir(repo)
            .env("GIT_CONFIG_GLOBAL", right.gitconfig())
            .output()
            .expect("git runs");
        assert!(
            !present.status.success(),
            "{} holds the commit made in the other world",
            repo.display()
        );
        assert_eq!(git(&right, repo, &["branch", "--list", "left-only"]), "");
    }
    let unset = Command::new("git")
        .args(["config", "--get", "e2e.side"])
        .current_dir(&theirs.checkout)
        .env("GIT_CONFIG_GLOBAL", right.gitconfig())
        .output()
        .expect("git runs");
    assert_eq!(unset.status.code(), Some(1), "the setting crossed worlds");

    for (world, repository) in [(&left, &ours), (&right, &theirs)] {
        let remote = git(
            world,
            &repository.checkout,
            &["remote", "get-url", "origin"],
        );
        assert_eq!(PathBuf::from(remote.trim()), repository.origin);
        assert!(repository.origin.starts_with(&world.root));
        assert!(repository.checkout.starts_with(&world.root));
        let reflog = git(world, &repository.checkout, &["reflog", "--format=%gs"]);
        assert!(
            reflog.contains(&*repository.origin.to_string_lossy())
                || reflog.contains(&repository.origin.to_string_lossy().replace('\\', "/")),
            "the clone's reflog names its own world's origin: {reflog}"
        );
    }
    assert_eq!(
        git(
            &left,
            &ours.checkout,
            &["config", "--get", "core.hooksPath"]
        )
        .trim(),
        path_text(&hooks_dir(&left))
    );
    let hookless = Command::new("git")
        .args(["config", "--get", "core.hooksPath"])
        .current_dir(&theirs.checkout)
        .env("GIT_CONFIG_GLOBAL", right.gitconfig())
        .output()
        .expect("git runs");
    assert_eq!(hookless.status.code(), Some(1), "the hook crossed worlds");
}

/// A template whose location `git config` escapes is still rewritten in each copy.
///
/// Every Windows path is one: `git config` doubles each of its `\\`, so the clone's
/// `origin` is not spelled in the configuration file as `git remote get-url` answers
/// it. A copy that rewrote only the answered spelling kept naming the template's origin,
/// and every world pushed into that one shared repository. A directory name holding a
/// `\\` is escaped the same way on every platform that allows one.
#[cfg(unix)]
#[test]
fn a_copy_of_a_template_whose_path_git_config_escapes_names_its_own_origin() {
    let world = World::new("template-escaped");
    let template = template_in(
        &world.root.join(r"templates\escaped"),
        "the escaped repository\n",
    );
    let config = profile::fs::read_to_string(template.dir.join("checkout/.git/config"))
        .expect("the template's config is readable");
    assert!(
        config.contains(r"templates\\escaped"),
        "git config escapes the template's path:\n{config}"
    );
    let repository = Repository {
        origin: world.root.join("origin.git"),
        checkout: world.root.join("service"),
    };
    let remote = seed_from(&world, &template, &repository.origin, &repository.checkout);
    assert_eq!(PathBuf::from(&remote), repository.origin);
    assert_eq!(
        PathBuf::from(
            git(
                &world,
                &repository.checkout,
                &["remote", "get-url", "origin"]
            )
            .trim()
        ),
        repository.origin
    );
    git(
        &world,
        &repository.checkout,
        &["commit", "--allow-empty", "-m", "fix: only in this world"],
    );
    git(&world, &repository.checkout, &["push", "origin", "main"]);
    assert_eq!(
        git(&world, &repository.origin, &["rev-parse", "main"]),
        git(&world, &repository.checkout, &["rev-parse", "HEAD"])
    );
    assert_ne!(
        git(
            &world,
            &template.dir.join("origin.git"),
            &["rev-parse", "main"]
        ),
        git(&world, &repository.origin, &["rev-parse", "main"]),
        "the push reached the template's origin"
    );
}

/// Run git in a repository, refusing to continue on anything it rejects.
///
/// Through the world's own git config, like every git `onevcs` runs from here:
/// the origin these journeys build is what the identity is derived from, so it
/// has to be readable under the same settings the session's clone needs.
pub fn git(world: &World, repo: &Path, args: &[&str]) -> String {
    git_under(&world.gitconfig(), repo, args)
}

/// [`git`](fn@git) under the global configuration at `gitconfig` rather than a world's.
fn git_under(gitconfig: &Path, repo: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .args(args)
        .current_dir(repo)
        .env("GIT_CONFIG_GLOBAL", gitconfig)
        .env("GIT_AUTHOR_NAME", GIT_WHO)
        .env("GIT_AUTHOR_EMAIL", GIT_EMAIL)
        .env("GIT_COMMITTER_NAME", GIT_WHO)
        .env("GIT_COMMITTER_EMAIL", GIT_EMAIL)
        .output()
        .expect("git runs");
    assert!(
        output.status.success(),
        "git {args:?} in {} failed: {}",
        repo.display(),
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).into_owned()
}

/// What one command did.
pub struct Run {
    /// Its exit code.
    pub code: i32,
    /// What it wrote to stdout.
    pub stdout: String,
    /// What it wrote to stderr.
    pub stderr: String,
    /// The arguments it was given, for a failure message that names them.
    pub args: String,
    /// What the world held once it had run, for a failure message that says
    /// *why*. Taken here rather than in the assertion because a command is
    /// often asserted on well after the next one has moved the run on.
    pub world: String,
}

impl Run {
    fn of(output: Output, args: &[&str], world: &World) -> Self {
        Self {
            code: output.status.code().unwrap_or(-1),
            stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
            args: args.join(" "),
            world: world.dump(),
        }
    }

    /// Assert the exit code, reporting what the command said when it differs.
    pub fn exited(&self, code: i32) -> &Self {
        assert_eq!(
            self.code, code,
            "`onepipeline {}` exited {} not {code}\nstdout: {}\nstderr: {}\nthe world held:\n{}",
            self.args, self.code, self.stdout, self.stderr, self.world
        );
        self
    }

    /// Assert stdout contains a fragment.
    pub fn out_has(&self, fragment: &str) -> &Self {
        assert!(
            self.stdout.contains(fragment),
            "`onepipeline {}` stdout lacks {fragment:?}:\n{}",
            self.args,
            self.stdout
        );
        self
    }

    /// Assert stdout does **not** carry a fragment.
    ///
    /// For a journey whose claim is that a view left something out: a record the
    /// store is about to say it lost is not one a reader should be shown, and an
    /// absence is only a claim when something asserts it.
    pub fn out_lacks(&self, fragment: &str) -> &Self {
        assert!(
            !self.stdout.contains(fragment),
            "`onepipeline {}` stdout carries {fragment:?}, which this journey says it \
             should not:\n{}",
            self.args,
            self.stdout
        );
        self
    }

    /// Assert an attached launch reported a settlement rather than failing.
    ///
    /// `start --attach` prints one `{"run_id": …, "settlement": …}` line however
    /// the run settled, so its absence means the launch itself failed — a driver
    /// that could not be started, a ledger that could not be read. Said here,
    /// because the wait that follows a launch in a test can otherwise only fail
    /// as a bare timeout, with the reason on a descriptor nobody kept.
    pub fn settled(&self) -> &Self {
        assert!(
            self.stdout.contains("\"settlement\""),
            "`onepipeline {}` stdout lacks a settlement:\n{}\nstderr:\n{}",
            self.args,
            self.stdout,
            self.stderr
        );
        self
    }

    /// Assert stderr contains a fragment.
    pub fn err_has(&self, fragment: &str) -> &Self {
        assert!(
            self.stderr.contains(fragment),
            "`onepipeline {}` stderr lacks {fragment:?}:\n{}",
            self.args,
            self.stderr
        );
        self
    }

    /// Assert stderr does **not** contain a fragment.
    ///
    /// For a journey whose claim is that one diagnostic reached the caller
    /// *instead of* another: two refusals a command could give are not
    /// interchangeable when only one of them says what to do.
    pub fn err_lacks(&self, fragment: &str) -> &Self {
        assert!(
            !self.stderr.contains(fragment),
            "`onepipeline {}` stderr carries {fragment:?}, which displaces the refusal \
             this journey is about:\n{}",
            self.args,
            self.stderr
        );
        self
    }

    /// The last JSON document it printed on stdout.
    pub fn json(&self) -> Value {
        self.stdout
            .lines()
            .rev()
            .find_map(|line| serde_json::from_str::<Value>(line.trim()).ok())
            .unwrap_or_else(|| {
                panic!(
                    "`onepipeline {}` printed no JSON:\n{}",
                    self.args, self.stdout
                )
            })
    }
}

/// The compiled binary under test, resolved by cargo rather than by PATH.
pub fn binary() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_onepipeline"))
}

/// The run lines of a listing: every line of `runs`, `status` or `goals` given
/// no run that is not a project's header.
///
/// A listing groups its runs by project by default, under a header line each
/// that names the project and the plan — and a plan's name is usually the run's
/// own id, so a journey scanning a listing for a run's line by that id finds the
/// header first unless it looks past them. The rows beneath a header are the
/// rows the flat listing renders, byte for byte.
pub fn rows(stdout: &str) -> Vec<&str> {
    stdout
        .lines()
        .filter(|line| !line.starts_with(onepipeline::views::GROUP_HEADER))
        .collect()
}

/// One of the sibling doubles, pinned to a name only this process holds.
///
/// The doubles live in a separate workspace member so they can never ship. The
/// first test needing a package builds it; the rest of that nextest run reuse
/// that freshness check. Direct test-binary runs still ask cargo each time.
/// Each process holds its own alias, so another build's uplift cannot remove a
/// binary from underneath a running journey (see [`held_alias`]).
pub fn double(name: &str) -> PathBuf {
    static BUILT: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    let held = BUILT.get_or_init(|| build(&["--package", "onepipeline-testfakes"]));
    held_alias(held, name)
}

/// A live process working inside a run root.
///
/// What a real dispatch has and a session opened from the command line does not:
/// `onevcs session open` prints a token and exits, so its record answers stale
/// from that instant while an agent works in the worktree for hours. A journey
/// asserting what the sibling does with an abandoned record needs the occupancy
/// too, or it is asserting against a shape no dispatch is ever in.
///
/// The fixture is this suite's own `outlive-the-graph` process, which parks
/// rather than doing anything: what the sibling reads is a working directory.
/// Unix-only, because that is how it reads one, and Windows exposes no supported
/// way to ask which process holds a directory.
#[cfg(unix)]
pub fn occupy(world: &World, run_root: &Path) -> profile::process::Child {
    let recorded = world.root.join(format!(
        "occupant-{}.pid",
        run_root
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default()
    ));
    let held = Command::new(double("fake-claude"))
        .arg("outlive-the-graph")
        .arg(&recorded)
        .current_dir(run_root)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("a process starts inside the run root");
    // Started is not yet working *there*: the pid file is written from inside that
    // directory, so waiting for it is what makes the occupancy a fact before
    // anything asks the sibling about it.
    world.until("the run root's occupant to be working in it", |_| {
        recorded.is_file()
    });
    held
}

/// Who a commit a journey's `onevcs` makes is attributed to.
///
/// Carried in the environment on every command, because a session's clone
/// inherits no local config and a global one is the operator's, not this
/// suite's.
pub const GIT_WHO: &str = "onepipeline e2e";

/// The address that attribution carries. Reserved by RFC 2606, so it can never
/// reach anybody.
pub const GIT_EMAIL: &str = "e2e@onepipeline.invalid";

/// The **real** `oneagentgraph` binary, built from the version this crate
/// depends on.
///
/// Not the one on `PATH`: that is whatever an operator happened to install, and
/// a journey proving this crate composes its sibling has to compose the sibling
/// `Cargo.lock` pins. Cargo builds a dependency's binary the same way it builds
/// a workspace member's, so this needs no extra provisioning — the library is
/// already compiled by the time a test runs.
pub fn oneagentgraph_binary() -> PathBuf {
    static BUILT: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    let held = BUILT.get_or_init(|| {
        build(&[
            "--package",
            "oneagentgraph",
            "--bin",
            "oneagentgraph",
            "--locked",
        ])
    });
    held_alias(held, "oneagentgraph")
}

/// The **real** `oneharness` binary, built from the release `crates/testfakes`
/// names as a normal dependency, over the one `oneharness-core` this lock resolves.
///
/// For the journeys whose claim is about the process a two-party member's
/// onejudge spawns for each turn rather than about what this suite's double
/// answers, the way [`oneagentgraph_binary`] is for the graph.
pub fn oneharness_binary() -> PathBuf {
    static BUILT: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    let held = BUILT
        .get_or_init(|| build(&["--package", "oneharness", "--bin", "oneharness", "--locked"]));
    held_alias(held, "oneharness")
}

/// The project every store fixture here holds beside the plan under test.
pub const DECOY_PROJECT: &str = "not-this-runs-board";

/// The identifier a store holds the plan named `name` under.
///
/// Deliberately not the plan's own name, which is the project's *title*: a store
/// item's id is the store's and a heading is a person's, and the two coincide
/// only in a fixture that could not tell them apart.
pub fn project_id(name: &str) -> String {
    format!("{name}-board")
}

/// The status one node's task reads on the board `project` is homed in: its category and the
/// name the store holds it under.
pub fn task_status_on_board(world: &World, project: &str, node: &str) -> (String, String) {
    let tasks = world.store_tasks(project);
    let task = tasks
        .iter()
        .find(|task| task["item"]["metadata"]["onepipeline.id"] == node)
        .unwrap_or_else(|| panic!("the board holds no task for {node}: {tasks:#?}"));
    let status = &task["item"]["status"];
    (
        status["category"].as_str().unwrap_or_default().to_owned(),
        status["name"].as_str().unwrap_or_default().to_owned(),
    )
}

/// Wait until `node`'s task reads `category` on the board, and every projection attempt of
/// `run` has landed.
pub fn reads_on_board(world: &World, run: &str, project: &str, node: &str, category: &str) {
    world.until_store(&format!("{node} to read {category}"), |world| {
        task_status_on_board(world, project, node).0 == category && every_attempt_landed(world, run)
    });
}

/// [`reads_on_board`], for a run whose plan the harness authored in the world's folder of
/// Markdown under the run's own name: what a journey about a publication asks of the board it
/// was homed in.
pub fn reads_on_its_board(world: &World, run: &str, node: &str, category: &str) {
    let project = format!("{STORE_SOURCE}:{}", project_id(run));
    reads_on_board(world, run, &project, node, category);
}

/// Whether every projection attempt `run` recorded landed.
fn every_attempt_landed(world: &World, run: &str) -> bool {
    projection_attempts(world, run)
        .iter()
        .all(|record| record["outcome"] == "projected")
}

/// Every attempt `run`'s write-back recorded.
pub fn projection_attempts(world: &World, run: &str) -> Vec<Value> {
    let path = world.run_file(run, "writeback-projections.jsonl");
    std::fs::read_to_string(&path)
        .unwrap_or_default()
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| serde_json::from_str(line).expect("a projection record"))
        .collect()
}

/// Assert that every write-back attempt of `run` that touched `item` with its node's settlement
/// in hand asked the store for exactly one operation for it, a `task-update`, and answer how
/// many such attempts there were: the first is the settlement's own write-back, and any after
/// it are a later record — a landing `settle` — written back the same way.
pub fn settled_write_backs_each_one_update(world: &World, run: &str, item: &str) -> usize {
    let mut attempts: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for operation in world.store_operations(run) {
        if operation["phase"] == "write-back"
            && operation["item"] == item
            && operation["settled"] == true
        {
            attempts
                .entry(
                    operation["projection_at"]
                        .as_str()
                        .unwrap_or_default()
                        .to_owned(),
                )
                .or_default()
                .push(
                    operation["operation"]
                        .as_str()
                        .unwrap_or_default()
                        .to_owned(),
                );
        }
    }
    for (projection_at, operations) in &attempts {
        assert_eq!(
            operations,
            &["task-update"],
            "{item}'s settled write-back at {projection_at} took other than one store write"
        );
    }
    attempts.len()
}

/// The public id a run whose plan names something private is published under: `run-` and
/// the first twelve lowercase hex digits of the SHA-256 of `run`'s UTF-8 bytes.
pub fn hashed(run: &str) -> String {
    use sha2::Digest;
    let digest = sha2::Sha256::digest(run.as_bytes());
    let hex: String = digest
        .iter()
        .take(6)
        .map(|byte| format!("{byte:02x}"))
        .collect();
    format!("run-{hex}")
}

/// Why a store fixture could not tell a right answer from a wrong one, or `None`
/// when it can.
///
/// Two rules, checked where the fixture is built rather than trusted to be
/// remembered per journey, because each is a defect that shipped through a
/// worker, a judge, a monitor and a manager:
///
/// 1. **A destination whose identifier differs from its title.** Every fixture
///    here used to hold a project whose native id *was* its file stem *was* its
///    title, so writing the id as the title was byte-identical to correct.
/// 2. **Two of what the code under test filters on.** Every fixture held one
///    project, so an ignored `--project` was indistinguishable from an honoured
///    one.
///
/// Named for the failure rather than for the property, so the answer that means
/// "this is fine" is the falsy one and a caller cannot forget to negate it.
///
/// A store this cannot *read* is refused too, and by name. A rule that answered
/// "fine" for a directory entry it could not stat, a document it could not open,
/// or front matter it could not parse would pass exactly the fixtures nobody can
/// check.
pub fn undiscriminating(store: &Path) -> Option<String> {
    undiscriminating_among(store, None)
}

/// The same rule, asked only of the projects `only` names when it names any.
///
/// [`World::plan`] asks it of what it wrote — the project and the decoy — so a
/// board an earlier run of the same world was stopped over is left to the
/// product; `undiscriminating` asks it of everything, which is what a whole
/// store a journey authored by hand is held to.
fn undiscriminating_among(store: &Path, only: Option<&[&str]>) -> Option<String> {
    let fixture = store
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| store.display().to_string());
    let entries = match profile::fs::read_dir(store.join("projects")) {
        Ok(entries) => entries,
        Err(error) => {
            return Some(format!(
                "fixture '{fixture}': its projects directory could not be read ({error}), so it \
                 is not a store at all"
            ))
        }
    };
    let mut projects: Vec<(String, String)> = Vec::new();
    for entry in entries {
        let path = match entry {
            Ok(entry) => entry.path(),
            Err(error) => {
                return Some(format!(
                    "fixture '{fixture}': one of its project entries could not be read ({error})"
                ))
            }
        };
        if path.extension().and_then(|extension| extension.to_str()) != Some("md") {
            continue;
        }
        let identifier = path
            .file_stem()
            .map(|stem| stem.to_string_lossy().into_owned())
            .unwrap_or_default();
        if only.is_some_and(|only| !only.contains(&identifier.as_str())) {
            continue;
        }
        let title = match settled_title(&path) {
            Ok(title) => title,
            Err(why) => return Some(format!("fixture '{identifier}': {why}")),
        };
        projects.push((identifier, title));
    }
    if projects.len() < 2 {
        return Some(format!(
            "fixture '{fixture}': holds {} project, so a read that ignored the project filter \
             cannot be told from one that honoured it",
            projects.len()
        ));
    }
    for (identifier, title) in &projects {
        if identifier == title {
            return Some(format!(
                "fixture '{identifier}': its identifier is its own title, so writing the \
                 identifier and preserving a person's heading are the same bytes"
            ));
        }
    }
    None
}

/// One project document's title, read once the store has finished writing it.
///
/// **Read again rather than believed the first time**, because the store this reads is
/// one live runs write to. A run projects its nodes back onto the store it launched
/// from by handing `onetaskgraph` a `project copy`, and that store's writer replaces a
/// document in place — it truncates the file and then writes it again — so a read taken
/// between those two halves is an empty document with no front matter on it. Every
/// journey that launches a second run against a store an earlier run of the same
/// journey is still settling can take one, and read once, a sound fixture is reported
/// as one that could prove nothing: the failure names the *previous* run's board and
/// looks nothing like the timing it is.
///
/// **Asked at the rate the window closes at, not at the rate a run settles.** What a
/// replacement leaves behind is a *window* rather than a duration — the document is whole
/// only between the write that finished it and the open that truncates it again — so what
/// decides whether this ever lands in that window is how *often* it asks, not how long it
/// is willing to wait. A 20 ms cadence spends a 5 s budget on about 250 samples, and the
/// worst of 200 asks measured against a writer replacing the document back to back needed
/// 66 of them. A margin under four is a lottery, and it was losing about one ask in 200
/// here and two in 200 on CI. The same half second asked at 100 µs buys about 4 000.
///
/// The slower cadence still follows it, because the two phases answer different
/// questions: the first is a writer caught *inside* one replacement, the second one that
/// is slow *between* them.
///
/// A document that never settles is still a defect, and is still named by the same four
/// reasons — the wait only decides how long "never" is. It costs nothing in the ordinary
/// case, where the first read answers, and the budget once for a fixture that really is
/// malformed.
fn settled_title(path: &Path) -> Result<String, String> {
    let mut settled = None;
    let mut last = "its project document was never read".to_owned();
    let mut ask = || match title_of(path) {
        Ok(title) => {
            settled = Some(title);
            true
        }
        Err(why) => {
            last = why;
            false
        }
    };
    let crossed = waited_for(
        std::time::Duration::from_millis(500),
        std::time::Duration::from_micros(100),
        &mut ask,
    );
    if !crossed {
        waited_for(
            std::time::Duration::from_secs(5),
            std::time::Duration::from_millis(20),
            &mut ask,
        );
    }
    settled.ok_or(last)
}

/// The four ways one read of a project document answers with no title.
///
/// Each is both a way a fixture is malformed *and* a state the store's writer passes
/// through mid-replacement, which is why [`settled_title`] cannot tell them apart by
/// shape and asks again instead.
fn title_of(path: &Path) -> Result<String, String> {
    let document = profile::fs::read_to_string(path)
        .map_err(|error| format!("its project document could not be read ({error})"))?;
    let front = document
        .strip_prefix("---\n")
        .and_then(|rest| rest.split_once("---\n"))
        .map(|(front, _)| front)
        .ok_or_else(|| "its project document has no front matter".to_owned())?;
    let front = onepipeline_testfakes::yaml::from_str::<serde_json::Map<String, Value>>(front)
        .map_err(|error| format!("its front matter is not a mapping ({error})"))?;
    front
        .get("title")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| {
            "its project states no title, so there is nothing for an identifier to differ from"
                .to_owned()
        })
}

/// The reserved metadata key one plan field rides on.
///
/// A journey that spells the whole key means it literally — which is what a
/// journey about a key the mapping refuses has to be able to say — and one that
/// names a plain field means that field.
fn reserved(field: &str) -> String {
    // The store's own keys are written as the store spells them: a journey stating that a task
    // is a copy says so under `onetaskgraph.`.
    match field.starts_with("onepipeline.") || field.starts_with("onetaskgraph.") {
        true => field.to_owned(),
        false => format!("onepipeline.{field}"),
    }
}

/// A qualified id, as the store's own type — refused loudly when a journey wrote one the
/// store could not name, since a read of it would prove nothing.
pub fn global(id: &str) -> onetaskgraph_core::GlobalId {
    id.parse()
        .unwrap_or_else(|error| panic!("{id:?} is not a qualified store id: {error}"))
}

/// A path as the text a store setting carries.
fn path_text(path: &Path) -> String {
    path.to_str()
        .unwrap_or_else(|| panic!("{} is not a path a store setting can name", path.display()))
        .to_owned()
}

/// What `scripted-source` names its scenario files and its recorded calls by, when a world
/// reaches its plans source through it: the double's own default.
pub const SCRIPTED_KEY: &str = "store";

/// The name of the one source every world configures.
///
/// A qualified project id is `<source>:<native>`, so this is the first half of
/// every id a journey launches. A source name may not contain an underscore,
/// which is what makes `onetaskgraph`'s environment layer unambiguous.
pub const STORE_SOURCE: &str = "plans";

/// The `onetaskgraph` setting that says where this world's one source is rooted.
///
/// One source for the three places that set it — the binary under test, the real store a
/// journey reads back through, and a run pointed at a root of its own — because a journey
/// that set a key one of the others spells differently would read a store nobody wrote.
pub fn store_root_env() -> String {
    format!(
        "ONETASKGRAPH_SOURCES__{}__CONFIG__ROOT",
        STORE_SOURCE.to_uppercase()
    )
}

/// The released `onevcs` executable whose holders verb the launcher consumes.
///
/// The build is remembered and the alias is not, as for
/// [`oneagentgraph_binary`]: the last world a process drops removes the
/// directory the alias lives in, so a test that opens a second world must place
/// it again. Remembered, it would name a file that is gone, and every `onevcs`
/// a later world spawns would resolve to whatever the host's `PATH` holds —
/// nothing at all on a host without an install of its own.
pub fn onevcs_binary() -> PathBuf {
    static BUILT: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    let held = BUILT.get_or_init(|| build(&["--package", "onevcs", "--bin", "onevcs", "--locked"]));
    held_alias(held, "onevcs")
}

/// The **released** `onetaskgraph` executable the template journeys pipe this build's
/// `template resolve --json` into: the one `just bootstrap` installs into this clone's
/// build directory at the justfile's `onetaskgraph-version`, which
/// `tests/linked_engines.rs` holds to the release the engine links.
///
/// Refused, never skipped, when it is not there or answers as another release: a
/// journey about the seam between two products proves nothing against a third.
pub fn onetaskgraph_binary() -> PathBuf {
    let justfile = profile::fs::read_to_string(repo_file("justfile")).expect("the justfile");
    let version = justfile
        .lines()
        .find_map(|line| line.strip_prefix("onetaskgraph-version := "))
        .map(|value| value.trim().trim_matches('"').to_owned())
        .expect("the justfile names the onetaskgraph release the journeys install");
    let bin = repo_file(&format!("target/tools/onetaskgraph-{version}/bin"));
    let program = ["onetaskgraph", "onetaskgraph.exe"]
        .iter()
        .map(|name| bin.join(name))
        .find(|path| path.is_file())
        .unwrap_or_else(|| {
            panic!(
                "onetaskgraph {version} is not installed at {}: run `just bootstrap` (or `just \
                 _ensure-onetaskgraph`), which installs the release these journeys drive",
                bin.display()
            )
        });
    let said = Command::new(&program)
        .arg("--version")
        .output()
        .expect("the installed onetaskgraph runs");
    let said = String::from_utf8_lossy(&said.stdout);
    assert_eq!(
        said.trim(),
        format!("onetaskgraph {version}"),
        "{} answers as another release",
        program.display()
    );
    program
}

/// A pid this host can prove is gone: a real process, started and reaped.
///
/// Picked out of the air it would not be one — the kernel may have handed it to
/// something else — and every journey about a record that names a driver which
/// is no longer there turns on the difference.
pub fn reaped_pid() -> u32 {
    let mut child = Command::new(binary())
        .arg("--version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("the binary starts");
    let pid = child.id();
    child.wait().expect("it exits");
    pid
}

/// Whether this host can show that `pid` has ended — the moment a **detached**
/// driver hands back, which nothing in its run store marks: it lets go of the run
/// and then still has its closeout to write, so the last file it touches is not a
/// signal that it has finished touching them.
///
/// [`onepipeline_testfakes::containment::process_ended`] says what counts as
/// ended, and why it asks `ps` rather than `/proc`.
pub fn process_ended(pid: u32) -> bool {
    onepipeline_testfakes::containment::process_ended(pid)
}

/// End one process this suite is entitled to end, and wait until it is gone.
///
/// Forcefully, because both things it is used on are processes a polite ask does
/// not settle: a dispatch scripted to keep working through `SIGTERM`, and a
/// run's driver which a journey needs *gone* without the tree it started going
/// with it, which is the state an adoption recovers from.
///
/// The wait is what makes this usable as a precondition. `kill` returns when the
/// signal is queued, not when the process has exited, so a journey that went
/// straight on from here would be asserting against a host that had not caught
/// up with it yet. Gone means ended, not reaped — see [`process_ended`].
#[cfg(unix)]
pub fn end_process(pid: u32) {
    Command::new("kill")
        .args(["-KILL", &pid.to_string()])
        .status()
        .expect("this host ends a process it owns");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while std::time::Instant::now() < deadline {
        // Ended rather than reaped: a process this suite did not start is reaped
        // by its own parent, which a journey may be holding at a failpoint, and
        // a zombie writes and holds nothing.
        if process_ended(pid) {
            return;
        }
        profile::thread::sleep(std::time::Duration::from_millis(20));
    }
    panic!("pid {pid} outlived the one ask no process can ignore");
}

/// End exactly the recorded process, preserving its children for recovery.
#[cfg(windows)]
pub fn end_process(pid: u32) {
    end_driver_process(pid);
}

/// End the driver a run's launch record names, and wait until it is gone: the
/// state an adoption recovers from, and the one way a journey makes a run whose
/// driver is alive into one nothing is driving.
///
/// A live driver that has merely gone quiet is `PARKED`, and still driving, so
/// an adoption refuses it; a journey that needs the run taken over ends the
/// driver first, as an operator's `stop` or a crash would.
///
/// Only ever **this run's own driver**: the pid the run's launch record names
/// under this world's own runs root, holding that run's ownership lock, and —
/// what tells it from a stranger handed the same pid — a process whose start
/// this host reports with the very stamp the record was written with. A pid
/// whose process started at any other moment is refused rather than signalled.
/// Several suites share a host, and a pid that is not provably this run's driver
/// belongs to somebody. What is left is the instant between that proof and the
/// signal, inside which the driver would have to exit and its pid be reissued.
pub fn end_driver(world: &World, run: &str) -> u32 {
    let launch = world.run_json(run, "launch.json");
    let pid_of = |record: &Value| {
        record["pid"]
            .as_u64()
            .and_then(|pid| u32::try_from(pid).ok())
    };
    let pid =
        pid_of(&launch).unwrap_or_else(|| panic!("the launch record of {run} names no driver"));
    assert_eq!(
        pid_of(&world.run_json(run, "owner.lock")),
        Some(pid),
        "the driver {run}'s launch record names is not the one holding its lock; \
         refusing to end pid {pid}"
    );
    let started = launch["started"]
        .as_str()
        .filter(|started| !started.is_empty())
        .unwrap_or_else(|| panic!("the launch record of {run} stamps no start for pid {pid}"));
    assert_eq!(
        start_stamp(pid).as_deref(),
        Some(started),
        "pid {pid} is not the process {run}'s launch record started; refusing to end it"
    );
    end_driver_process(pid);
    await_reaping(pid);
    pid
}

/// End the process holding a run's ownership lock, and wait until it is gone.
///
/// For the driver a detached adoption retained, between its taking the lock and
/// its claiming the run in the launch record: the one moment the lock names a
/// driver the record does not yet. The same proof [`end_driver`] asks of its
/// target, read off the lock — the pid it names, started at the very moment
/// the lock was stamped with — so a pid the host has handed on is refused rather
/// than signalled.
pub fn end_lock_holder(world: &World, run: &str) -> u32 {
    let lock = world.run_json(run, "owner.lock");
    let pid = lock["pid"]
        .as_u64()
        .and_then(|pid| u32::try_from(pid).ok())
        .unwrap_or_else(|| panic!("the ownership lock of {run} names no holder"));
    let started = lock["started"]
        .as_str()
        .filter(|started| !started.is_empty())
        .unwrap_or_else(|| panic!("the ownership lock of {run} stamps no start for pid {pid}"));
    assert_eq!(
        start_stamp(pid).as_deref(),
        Some(started),
        "pid {pid} is not the process holding {run}'s lock; refusing to end it"
    );
    end_driver_process(pid);
    pid
}

/// When the process at `pid` started, spelled the way the engine stamps a launch
/// record, or nothing for no such process.
///
/// Linux reads field 22 of `/proc/<pid>/stat`, the start in clock ticks after
/// boot, parsed from after the command's closing parenthesis because the command
/// may itself hold one.
#[cfg(target_os = "linux")]
fn start_stamp(pid: u32) -> Option<String> {
    let stat = profile::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let ticks = stat.rsplit_once(')')?.1.split_whitespace().nth(19)?;
    Some(format!("linux-proc-stat:{}", ticks.parse::<u64>().ok()?))
}

/// The other Unix hosts have no procfs, and the engine stamps `ps`'s `lstart`,
/// read in UTC under the C locale so the spelling does not follow the reader's —
/// on macOS followed by ` +0.` and the kernel's microseconds of that start.
#[cfg(all(unix, not(target_os = "linux")))]
pub(crate) fn start_stamp(pid: u32) -> Option<String> {
    let listed = Command::new("ps")
        .args(["-p", &pid.to_string(), "-o", "lstart="])
        .env("TZ", "UTC")
        .env("LC_ALL", "C")
        .stderr(Stdio::null())
        .output()
        .expect("this host answers about its processes");
    let answer = String::from_utf8_lossy(&listed.stdout).trim().to_string();
    let second = (listed.status.success() && !answer.is_empty()).then_some(answer)?;
    #[cfg(target_os = "macos")]
    let second = format!("{second} +0.{:06}", start_micros(pid)?);
    Some(second)
}

/// The microseconds of `pid`'s start, as macOS's `proc_pidinfo` gives them.
#[cfg(target_os = "macos")]
fn start_micros(pid: u32) -> Option<u64> {
    let size = libc::c_int::try_from(std::mem::size_of::<libc::proc_bsdinfo>()).ok()?;
    let mut info = std::mem::MaybeUninit::<libc::proc_bsdinfo>::uninit();
    // SAFETY: `info` is writable storage of the flavor's struct, `size` its size.
    let written = unsafe {
        libc::proc_pidinfo(
            libc::c_int::try_from(pid).ok()?,
            libc::PROC_PIDTBSDINFO,
            0,
            info.as_mut_ptr().cast(),
            size,
        )
    };
    // SAFETY: a whole answer sets every field.
    (written == size).then(|| unsafe { info.assume_init() }.pbi_start_tvusec)
}

/// Windows stamps the process's creation `FILETIME` as `high:low`.
#[cfg(windows)]
fn start_stamp(pid: u32) -> Option<String> {
    use windows_sys::Win32::Foundation::{CloseHandle, FILETIME};
    use windows_sys::Win32::System::Threading::{
        GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    };

    // SAFETY: `OpenProcess` returns a null handle on failure and a handle this
    // function closes on success; no borrowed memory crosses the boundary.
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if handle.is_null() {
        return None;
    }
    let mut created = FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    };
    let mut exited = created;
    let mut kernel = created;
    let mut user = created;
    // SAFETY: `handle` is a live handle and every out-parameter is a `FILETIME`
    // this frame owns for the duration of the call.
    let read = unsafe {
        GetProcessTimes(
            handle,
            &raw mut created,
            &raw mut exited,
            &raw mut kernel,
            &raw mut user,
        )
    };
    // SAFETY: the handle came from `OpenProcess` above and is closed once.
    unsafe { CloseHandle(handle) };
    (read != 0).then(|| format!("{}:{}", created.dwHighDateTime, created.dwLowDateTime))
}

/// Wait until a driver [`end_driver`] ended has been reaped, not merely ended.
///
/// [`end_process`] stops at a zombie, but the engine reads a zombie holding the
/// run's lock as the live driver: on a loaded host the orphan outlasts the kill
/// until `init` reaps it, and an adoption made in that window is refused while a
/// `reply` queues behind it and takes the run over only once its wait runs out.
/// The state [`end_driver`] promises is the one an adoption recovers from, so it
/// is not reached until the engine would read it that way too. Not asked of
/// [`end_lock_holder`], whose target's launcher is still alive to be its reaper.
#[cfg(unix)]
fn await_reaping(pid: u32) {
    let raw = libc::pid_t::try_from(pid).expect("a driver's pid fits this host's");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while std::time::Instant::now() < deadline {
        // SAFETY: signal 0 delivers nothing and touches no memory this call owns.
        let refused = unsafe { libc::kill(raw, 0) } != 0;
        if refused && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH) {
            return;
        }
        profile::thread::sleep(std::time::Duration::from_millis(20));
    }
    panic!("pid {pid} ended and nothing reaped it, so the engine still reads it as the driver");
}

/// Windows has no zombie: [`end_driver_process`] waited until the pid left the list.
#[cfg(windows)]
fn await_reaping(_pid: u32) {}

#[cfg(unix)]
fn end_driver_process(pid: u32) {
    end_process(pid);
}

/// The Windows spelling of [`end_process`], for a driver alone.
///
/// `taskkill /F` without `/T`: the driver and nothing under it, which is the
/// state an adoption recovers from — a driver gone with its dispatches left in
/// flight. Forcefully, because a console process ignores the polite ask (the
/// crate's own `sys` says why). Which process that is, [`end_driver`] has
/// already proved by its start.
#[cfg(windows)]
fn end_driver_process(pid: u32) {
    let ended = Command::new("taskkill")
        .args(["/PID", &pid.to_string(), "/F"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .expect("this host ends a process it owns");
    // A driver proved by its start can still exit on its own before the signal lands — one
    // that let go of its run as the teardown read its record — and `taskkill` then fails for a
    // process that is already gone, which is the outcome asked for.
    assert!(
        ended.success() || listed_image(pid).is_none(),
        "taskkill could not end pid {pid}"
    );
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while std::time::Instant::now() < deadline {
        if listed_image(pid).is_none() {
            return;
        }
        profile::thread::sleep(std::time::Duration::from_millis(20));
    }
    panic!("pid {pid} outlived a forced taskkill");
}

/// The image name `tasklist` reports at `pid`, or nothing for no such process.
///
/// Read from the CSV form, whose first two fields are the image and the pid;
/// the row is matched on the pid field itself, so the informational line
/// `tasklist` prints when nothing matches is never read as a process. A listing
/// that failed is refused rather than read as empty, because the wait above
/// takes nothing at that pid as proof the driver has gone.
#[cfg(windows)]
fn listed_image(pid: u32) -> Option<String> {
    let listing = Command::new("tasklist")
        .args(["/FI", &format!("PID eq {pid}"), "/FO", "CSV", "/NH"])
        .output()
        .expect("this host lists its processes");
    assert!(
        listing.status.success(),
        "tasklist could not list pid {pid}: {}",
        String::from_utf8_lossy(&listing.stderr)
    );
    let wanted = pid.to_string();
    String::from_utf8_lossy(&listing.stdout)
        .lines()
        .find_map(|row| {
            let mut fields = row
                .split("\",\"")
                .map(|field| field.trim().trim_matches('"'));
            let image = fields.next()?;
            (fields.next()? == wanted).then(|| image.to_string())
        })
}

/// This host's own `ps`, found the way a shell finds it.
///
/// Resolved here rather than written down, because it is `/bin/ps` on some hosts
/// and `/usr/bin/ps` on others, and a stand-in that shadowed the name would
/// recurse into itself if it called `ps` by name.
#[cfg(unix)]
fn real_ps() -> PathBuf {
    std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
        .map(|dir| dir.join("ps"))
        .find(|candidate| candidate.is_file())
        .expect("this host has a ps")
}

/// A `ps` stand-in that answers the real thing, with `row` added to the process
/// **listing** and to nothing else.
///
/// The guard is the whole point. `ps` is asked two different questions here — for
/// the table a teardown walks (`-A`), and for when one process started, which is
/// what a recorded pid is proved against — and a stand-in that wrote its row into
/// both would be two faults wearing one name: the journey would still refuse, but
/// over a host that could not describe a *process*, which is a different journey
/// with a different verdict. So the fault is scoped to the question it is about.
#[cfg(unix)]
fn listing_plus(row: &str) -> String {
    ps_plus("*\" -A \"*", row)
}

/// The other half of that pair: `row` added to what this host says about **one**
/// process, and to nothing else, so the listing a teardown walks stays good.
#[cfg(unix)]
fn answer_plus(row: &str) -> String {
    ps_plus("*lstart=*", row)
}

/// A `ps` stand-in that answers the real thing, with `row` written ahead of the
/// answers whose arguments match `question` and no others.
#[cfg(unix)]
fn ps_plus(question: &str, row: &str) -> String {
    format!(
        "case \" $* \" in\n  {question}) echo '{row}' ;;\nesac\nexec {} \"$@\"",
        real_ps().display()
    )
}

/// A `PATH` with `dirs` ahead of the one this process inherited.
///
/// Every program this stack resolves *by name* has to resolve to the build
/// `Cargo.lock` pins rather than to whatever an operator installed — otherwise a
/// journey composing a sibling proves only that the host had one, and says
/// nothing about the version this crate is written against. The inherited `PATH`
/// still follows, because git and the platform's own tools live on it.
pub fn path_leading_with(dirs: &[PathBuf]) -> std::ffi::OsString {
    std::env::join_paths(dirs.iter().cloned().chain(std::env::split_paths(
        &std::env::var_os("PATH").unwrap_or_default(),
    )))
    .expect("a PATH")
}

/// Where this process holds its own names for the binaries it resolves.
///
/// Named for the process rather than shared, because the name is what an uplift
/// replaces — see [`held_alias`]. Removed by the last [`World`] this process
/// drops, so a suite leaves the target directory as it found it. Under `build/`,
/// which `scripts/coverage-unit.sh` does not scan for objects: another tier's
/// process removes its own copies here while a concurrent unit's report is built.
fn held_dir() -> PathBuf {
    binary()
        .parent()
        .expect("the binary is in a directory")
        .join("build")
        .join("doubles")
        .join(std::process::id().to_string())
}

/// Build one package's binaries into the target directory this test's own binary
/// came out of, and return the per-process directory they are held in.
///
/// Cargo and the per-run file lock may wait for another builder. The runner's
/// slow-timeout bounds that wait, as it bounds the subprocess journeys.
fn build(selection: &[&str]) -> PathBuf {
    if let Ok(run) = std::env::var("NEXTEST_RUN_ID") {
        assert!(
            !run.is_empty()
                && run
                    .bytes()
                    .all(|byte| byte.is_ascii_hexdigit() || byte == b'-'),
            "nextest's run id must be a safe path component"
        );
        let key = selection.join("_").replace('-', "");
        let cache = binary()
            .parent()
            .expect("the binary's directory")
            .join("double-builds")
            .join(run)
            .join(key);
        build_once(&cache, || build_package(selection));
    } else {
        build_package(selection);
    }
    let held = held_dir();
    profile::fs::create_dir_all(&held).expect("a directory for this process's doubles");
    held
}

/// A failed or interrupted builder leaves no success marker; dropping its OS
/// lock lets the next process retry. Only small markers are shared, never a
/// mutable executable or a process's aliases.
pub(crate) fn build_once(cache: &Path, build: impl FnOnce()) {
    let ready = cache.join("ready");
    if ready.is_file() {
        return;
    }
    profile::fs::create_dir_all(cache).expect("a directory for the run's build marker");
    let lock = profile::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(cache.join("lock"))
        .expect("a build lock");
    {
        let _wait = profile::span(profile::Category::Wait);
        fs4::fs_std::FileExt::lock_exclusive(&lock).expect("the run's build lock");
    }
    if !ready.is_file() {
        build();
        profile::fs::write(ready, b"").expect("the completed build marker");
    }
}

/// Ask for real doubles from independent test processes. A recording forwarder
/// observes Cargo starts; a missing compiler exercises Cargo's actual refusal.
#[test]
fn concurrent_builders_share_success_and_retry_failure() {
    const CHILD: &str = "ONEPIPELINE_BUILD_CACHE_CHILD";
    if let Some(scripts) = std::env::var_os(CHILD) {
        let _world = World::new("build-cache-child");
        let output = Command::new(double("reviewer-bar"))
            .env(SCRIPT_DIR_ENV, scripts)
            .output()
            .expect("the built double runs");
        assert!(output.status.success(), "{output:?}");
        assert_eq!(output.stdout, b"fixture built\n");
        return;
    }
    let world = World::new("build-cache");
    world.script("reviewer-bar.fingerprint", "fixture built");
    let recorder = double("cargo-record");
    let log = world.root.join("cargo-starts");
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let run = |nth: u32| {
        let hex = format!("{:032x}", stamp + u128::from(nth));
        format!(
            "{}-{}-{}-{}-{}",
            &hex[..8],
            &hex[8..12],
            &hex[12..16],
            &hex[16..20],
            &hex[20..]
        )
    };
    let child = |run: &str| {
        let mut command = Command::new(std::env::current_exe().expect("the test executable"));
        command
            .args([
                "--exact",
                "harness::concurrent_builders_share_success_and_retry_failure",
            ])
            .env(CHILD, &world.fakes)
            .env("NEXTEST_RUN_ID", run)
            .env("CARGO", &recorder)
            .env(
                "ONEPIPELINE_REAL_CARGO",
                std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into()),
            )
            .env("ONEPIPELINE_CARGO_STARTS", &log);
        command
    };
    let failed = child(&run(0))
        .env("RUSTC", world.root.join("missing-rustc"))
        .output()
        .expect("a builder starts");
    assert!(
        !failed.status.success(),
        "the missing compiler must refuse the build"
    );
    let refusal = format!(
        "{}{}",
        String::from_utf8_lossy(&failed.stdout),
        String::from_utf8_lossy(&failed.stderr)
    );
    assert!(refusal.contains("missing-rustc"), "{refusal}");
    let starts = || profile::fs::read_to_string(&log).unwrap().lines().count();
    assert_eq!(starts(), 1, "Cargo was asked and refused");
    let children: Vec<_> = (0..4)
        .map(|_| child(&run(0)).spawn().expect("a waiting builder starts"))
        .collect();
    for mut child in children {
        assert!(child.wait().expect("a builder exits").success());
    }
    assert_eq!(
        starts(),
        2,
        "one successful build after the refusal, reused by every waiter"
    );
    assert!(child(&run(1)).status().unwrap().success());
    assert_eq!(
        starts(),
        3,
        "a new run must ask Cargo about freshness again"
    );
}

fn build_package(selection: &[&str]) {
    let debug = binary()
        .parent()
        .expect("the binary is in a directory")
        .to_path_buf();
    let target = debug
        .parent()
        .expect("the profile directory is inside a target directory");
    let mut cargo = Command::new(std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into()));
    cargo
        .args(["build", "--offline"])
        .args(selection)
        .arg("--target-dir")
        .arg(target)
        .current_dir(repo_file("."));
    // llmlint: ignore-block[changed_behavior_has_e2e] a test of this would run
    // cargo over the suite's own target directory from inside the suite, which is
    // the nesting this scrub exists to make harmless. A regression shows itself
    // as the next top-level build after any e2e run compiling from `ring` up.
    // What cargo sets for a running test is not the environment a build runs
    // in. Dependency build scripts track some of it (`ring`'s reads
    // `CARGO_MANIFEST_DIR` and `CARGO_PKG_NAME`), so a nested build carrying it
    // re-runs them and leaves the shared target directory stale for every
    // top-level build after it, which then recompiles from `ring` up.
    for (name, _) in std::env::vars_os() {
        let name = name.to_string_lossy();
        if name.starts_with("CARGO_PKG_")
            || name.starts_with("CARGO_BIN_EXE_")
            || [
                "CARGO_MANIFEST_DIR",
                "CARGO_MANIFEST_PATH",
                "CARGO_CRATE_NAME",
                "CARGO_BIN_NAME",
                "CARGO_PRIMARY_PACKAGE",
                "CARGO_TARGET_TMPDIR",
                "CARGO_RUSTC_CURRENT_DIR",
                "OUT_DIR",
            ]
            .contains(&name.as_ref())
        {
            cargo.env_remove(name.as_ref());
        }
    }
    // llmlint: ignore-end[changed_behavior_has_e2e]
    let built = cargo.output().expect("cargo builds the subprocess doubles");
    assert!(
        built.status.success(),
        "{selection:?} did not build: {}",
        String::from_utf8_lossy(&built.stderr)
    );
}

/// This process's own name for a built binary, made once and kept.
///
/// A link rather than a copy, and the difference is not an optimisation. What
/// this name has to survive is a concurrent cargo uplift, which is an unlink of
/// `target/debug/<name>` followed by a replacement — so what a spawn needs is
/// the *inode* held open under a name nothing else replaces. A hard link is
/// exactly that, at zero bytes: the suite's own measurement was 162 copies of
/// one double, 271 MB per process directory and 25 GB across a single coverage
/// run, which is what exhausted the disk on the host that supervises these runs.
///
/// A **link** wherever the filesystem allows one, and a copy only where it does
/// not — a target directory on a mount without hard links, or across a device
/// boundary. Both give the same guarantee; only one of them scales, which is
/// why the name says alias rather than promising the link.
fn held_alias(held: &Path, name: &str) -> PathBuf {
    let debug = binary()
        .parent()
        .expect("the binary is in a directory")
        .to_path_buf();
    let file = format!("{name}{}", std::env::consts::EXE_SUFFIX);
    let published = debug.join(&file);
    let mine = held.join(&file);
    if !mine.is_file() {
        // Here rather than only in [`build`], which runs once per process: the
        // last world a process drops takes this directory with it, and a test
        // that opens a second world afterwards would otherwise link into a
        // directory that is no longer there — an ENOENT the retry below cannot
        // outlast, because nothing is going to recreate it.
        profile::fs::create_dir_all(held).expect("a directory for this process's doubles");
        // Bounded, and retried rather than asserted on the first look: the
        // window this closes is another process's uplift, which is short but
        // real, and a bare `is_file` here would only move the flake one line up.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        loop {
            let _ = profile::fs::remove_file(&mine);
            match place(&published, &mine) {
                Ok(()) => break,
                Err(error) => assert!(
                    std::time::Instant::now() < deadline,
                    "the {name} double never appeared in {}: {error}",
                    debug.display()
                ),
            }
            profile::thread::sleep(std::time::Duration::from_millis(20));
        }
    }
    mine
}

/// How many staging names this process has spent placing doubles.
///
/// Per attempt rather than per name: the retry above may place the same double
/// twice, and a staging file left behind by an attempt that failed must not be
/// the one the next attempt writes.
static STAGED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Put one built binary at the name this process holds it under, whole or not at
/// all.
///
/// The hard link is atomic by construction — the name either resolves or it does
/// not — and it stays the fast path for the reason [`held_alias`] gives. The copy
/// behind it is *not* atomic, and writing it straight to `mine` leaves that name
/// resolving to a **partial** binary for as long as the copy takes: a world that
/// execs the double in that window reads a truncated image and gets
/// `Exec format error (os error 8)`, which was reported from a real dispatch in
/// three tests on a cold build. It reads as a broken double rather than as a
/// race, and the retry loop above cannot catch it — the file exists while it is
/// partial, so the copy returns `Ok` and the loop breaks.
///
/// So the copy lands on a name of this process's own **in the destination's own
/// directory** and is renamed into place. Rename is atomic within a filesystem,
/// and staging beside the destination is what keeps it one: a reader watching
/// `mine` sees nothing, the old file, or a complete new one.
fn place(published: &Path, mine: &Path) -> std::io::Result<()> {
    if profile::fs::hard_link(published, mine).is_ok() {
        return Ok(());
    }
    let staging = mine.with_file_name(format!(
        "{}.staging-{}-{}",
        mine.file_name().unwrap_or_default().to_string_lossy(),
        std::process::id(),
        STAGED.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
    ));
    // Through the shared helper rather than `profile::fs::copy`, which would hold the
    // copy open for writing in this process — the `ETXTBSY` its doc explains.
    onepipeline_testfakes::executable(&staging, profile::fs::read(published)?);
    profile::fs::rename(&staging, mine).inspect_err(|_| {
        // A rename that did not happen leaves the staging file next to the
        // destination, where the next `build` would sweep nothing: the directory
        // is this process's own and lives as long as it does.
        let _ = profile::fs::remove_file(&staging);
    })
}

/// A double is never visible half-written at the name a world execs it under.
///
/// The window is [`place`]'s copy fallback, and it is only observable while the
/// copy runs — so this watches the destination while a file too big to be copied
/// in one write is placed over one that is already there, and asserts that every
/// observation is one of three things: no file, the whole of the old one, or the
/// whole of the new one. A length that is neither is the truncated image a
/// concurrent exec reads as `Exec format error (os error 8)`.
///
/// The destination exists before the placement, which is what sends this down
/// the fallback: `hard_link` refuses a name that already resolves. The fast path
/// is what every other journey in this suite takes.
// llmlint: ignore-block[tests_mirror_real_usage] the subject is this suite's own
// scaffolding rather than a journey: `place` is how a test process gets a double onto a
// name it can spawn, and it is reachable from no interface a user of this crate has. What
// it has to be true of is a property of the placement itself — that no concurrent reader
// of the destination ever sees a partial — and the only way to observe that is to watch
// the destination while the placement runs. The journeys that then *spawn* the doubles
// are every other test in this directory, all of which drive the compiled binary.
#[test]
fn a_double_is_placed_whole_or_not_at_all() {
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    use std::sync::Arc;

    let dir = std::env::temp_dir().join(format!("onepipeline-place-{}", std::process::id()));
    let _ = profile::fs::remove_dir_all(&dir);
    profile::fs::create_dir_all(&dir).expect("a scratch directory for the placement");

    // Big enough that copying it is many writes rather than one. A small file
    // would be placed inside a single write and would prove nothing about a
    // binary, which is the size that made this a real failure.
    let replacement = vec![b'N'; 64 << 20];
    let replaced = b"the double this one replaces".to_vec();
    let published = dir.join("double.published");
    let mine = dir.join("double");
    profile::fs::write(&published, &replacement).expect("the built double is written");
    profile::fs::write(&mine, &replaced).expect("the double this one replaces is written");

    let watching = Arc::new(AtomicBool::new(true));
    let stop = Arc::clone(&watching);
    let looked = Arc::new(AtomicU64::new(0));
    let looks = Arc::clone(&looked);
    let destination = mine.clone();
    let whole = [replaced.len() as u64, replacement.len() as u64];
    let reader = std::thread::spawn(move || {
        let mut partial: Option<u64> = None;
        while stop.load(Ordering::Relaxed) {
            looks.fetch_add(1, Ordering::Relaxed);
            // A name that does not resolve is one of the three: a reader that
            // finds nothing there looks again, and never execs a fragment.
            if let Ok(seen) = profile::fs::metadata(&destination) {
                if !whole.contains(&seen.len()) {
                    partial = partial.or(Some(seen.len()));
                }
            }
        }
        partial
    });

    // The window this journey is about is the one *during* the placement, and a
    // thread the scheduler has not run yet is not in it: wait for the reader to
    // be looking before the placement starts, rather than spawning it and
    // trusting the host to have started it in time. It did not, on macOS.
    assert!(
        waited(|| looked.load(Ordering::Relaxed) > 0),
        "the reader never looked at the destination"
    );
    place(&published, &mine).expect("the double is placed");
    watching.store(false, Ordering::Relaxed);
    let partial = reader.join().expect("the reader ends");

    assert_eq!(
        partial,
        None,
        "a reader saw {} byte(s) at {} while it was being placed — neither the old \
         double ({}) nor the new one ({})",
        partial.unwrap_or_default(),
        mine.display(),
        whole[0],
        whole[1]
    );
    assert_eq!(
        profile::fs::metadata(&mine)
            .expect("the placed double")
            .len(),
        replacement.len() as u64,
        "the placement did not leave the new double behind"
    );

    let _ = profile::fs::remove_dir_all(&dir);
} // llmlint: ignore-end[tests_mirror_real_usage]

/// A verb the repository's own `pre-push` hook answers **and returns from on its
/// own**.
///
/// A closed set rather than the free argv this used to be handed: the hook's third
/// verb, `wait-for`, blocks until something writes its rendezvous, and a journey
/// that means to hold a push states [`held_publication`] or
/// [`abandonable_hook_script`] instead of spelling one.
pub enum ReturningHookVerb {
    /// Leave a file where the session's stream directory was, so the next read of
    /// that stream meets a broken store rather than a missing one.
    BreakStreams,
    /// Append a line to this session's stream that no build of `onevcs` can read.
    AppendFutureEvent,
    /// Append a whole, valid `onevcs` envelope to this session's stream whose
    /// **source word** `onepipeline`'s closed `Source` has no variant for: the
    /// one line the sibling hands over and the relay cannot cross.
    AppendForeignSourceEvent,
    /// Refuse the push the way a hook does when the host it runs on lacks a tool
    /// it needs: on the one line `onevcs` reads as the host's refusal rather than
    /// the work's, naming the tool and how to install it.
    MissingPrerequisite,
}

impl ReturningHookVerb {
    /// The word both halves of the hook dispatch on.
    fn word(&self) -> &'static str {
        match self {
            Self::BreakStreams => "break-streams",
            Self::AppendFutureEvent => "append-future-event",
            Self::AppendForeignSourceEvent => "append-foreign-source-event",
            Self::MissingPrerequisite => "missing-prerequisite",
        }
    }
}

/// The remediation the `missing-prerequisite` hook prints after the marker: what
/// the settlement's detail has to carry to a person, word for word.
///
/// Stated once here and read back out of both scripts by
/// [`the_hooks_prerequisite_line_begins_with_the_marker_onevcs_reads`], so the
/// journey asserting on it and the hook saying it cannot drift apart.
pub const MISSING_PREREQUISITE_REMEDIATION: &str =
    "release-plz is not on PATH; install it with cargo install release-plz and retry the node";

/// A repository's own `pre-push` hook running `verb`, written into this world as
/// a script and handed back as the argv that runs it.
///
/// Available on every platform, because every verb reachable through here runs
/// and returns on its own: git waits for it, the push it declines or lets through
/// is over by the time the journey looks, and nothing is left holding a pipe.
pub fn hook_script(world: &World, verb: &ReturningHookVerb) -> Vec<String> {
    hook_argv(world, &[verb.word()])
}

/// A repository's own `pre-push` hook that makes `fixture` a repository of its own
/// and commits in it, finding it from that directory and unsetting nothing git
/// exported to the hook — what a hook testing against a scratch repository does.
pub fn fixture_hook_script(world: &World, fixture: &Path) -> Vec<String> {
    hook_argv(world, &["commit-in-fixture", &fixture.to_string_lossy()])
}

/// A `pre-push` hook **holding** the publishing push, and the release that ends
/// the hold however the journey ends.
///
/// [`Drop`] covers abandonment — the rendezvous is written on the assertion that
/// failed, the [`World::until`] that ran out, the panic that unwound past both —
/// and the ceiling `hook.sh` states covers the deadlock it cannot reach, a
/// journey that waits for the publication to finish before its own scope ends.
/// Between them a held push cannot outlive its journey on any platform.
///
/// Declare it *after* the [`World`], so it drops *before* the world removes the
/// tree the rendezvous lives in. Holding the value is not optional and the
/// compiler says so: [`argv`](Self::argv) borrows from `self`, so a temporary
/// cannot reach [`World::repository`].
pub struct HeldPublication {
    argv: Vec<String>,
    rendezvous: PathBuf,
}

impl HeldPublication {
    /// The argv [`World::repository`] installs as the repository's own hook.
    pub fn argv(&self) -> Vec<&str> {
        self.argv.iter().map(String::as_str).collect()
    }

    /// Whether the merge path has started holding the push — git is running the
    /// hook, so the push is under way. Held at the repository's `pre-push`, a
    /// caller's cancellation still stops it (`onevcs` 0.56 on).
    ///
    /// Not the same moment as the publication's last record before the push:
    /// `onevcs` asks its caller's cancellation between the two, so a journey
    /// about a cancel that lands *during* the push waits for this.
    pub fn holding(&self) -> bool {
        let mut marker = self.rendezvous.clone().into_os_string();
        marker.push(".holding");
        PathBuf::from(marker).is_file()
    }

    /// Let the held push through, now, because this journey has seen what it
    /// needed to while the publication was still running.
    pub fn release(&self) {
        profile::fs::write(&self.rendezvous, "go").expect("the held publication is released");
    }

    /// Hold the next push again, once every push this hold let through is over:
    /// the rendezvous and the marker the last push left are both taken away, so
    /// [`holding`](Self::holding) answers for the next one alone.
    pub fn rearm(&self) {
        let mut marker = self.rendezvous.clone().into_os_string();
        marker.push(".holding");
        for path in [PathBuf::from(marker), self.rendezvous.clone()] {
            match std::fs::remove_file(&path) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => panic!("{} could not be taken away: {error}", path.display()),
            }
        }
    }
}

/// Hold every push from here on at `held`'s rendezvous rather than at the one the
/// repository's hook was installed with.
///
/// git reads the hook again at every push, so a push already inside the old hook
/// waits on the old rendezvous and every later push on `held`'s — which is how a
/// journey holds the second of two pushes it cannot tell apart by anything else,
/// switching once it has seen the first held. Only for a world whose
/// [`World::repository`] installed a hook, since that is what points git here.
pub fn hold_later_pushes_at(world: &World, held: &HeldPublication) {
    let hook = hooks_dir(world).join("pre-push");
    assert!(
        hook.is_file(),
        "this world's repository has no hook of its own to hold a push with"
    );
    install_hook(&hook, &held.argv());
}

impl Drop for HeldPublication {
    fn drop(&mut self) {
        // Unconditional, and best-effort: a journey that already released writes
        // the same bytes twice, and one that panicked before releasing is exactly
        // the case this exists for. Failure here means the world's tree is already
        // gone, which means so is the hook.
        let _ = profile::fs::write(&self.rendezvous, "go");
    }
}

/// A merge path that holds the publishing push until this journey lets it
/// through. See [`HeldPublication`].
pub fn held_publication(world: &World, rendezvous: &Path) -> HeldPublication {
    HeldPublication {
        argv: hook_argv(world, &["wait-for", &rendezvous.to_string_lossy()]),
        rendezvous: rendezvous.to_path_buf(),
    }
}

/// An abandoned hold still lets the push through.
///
/// This is half of why the journeys that hold a publication run on every
/// platform: not that they release, but that they cannot fail to. Delete the
/// [`Drop`] and three of them go back to leaving a hook waiting on a rendezvous
/// nobody writes, which off Unix nothing reaps — and nothing else in the suite
/// would say so, because on Unix the run's own group teardown covers for it. The
/// other half is the hook's own ceiling, which bounds even a hold this cannot
/// reach; `hook.sh` states it, and
/// [`a_held_push_nothing_releases_expires_rather_than_waiting_out_the_job`]
/// drives it.
// llmlint: ignore-block[tests_mirror_real_usage] this holds the suite's own scaffolding,
// not a journey: the property is what happens when a journey is abandoned, which no
// journey can assert about itself. The journeys built on it are `lifecycle.rs`'s and
// `views.rs`'s, and those do drive the binary.
#[test]
fn an_abandoned_hold_is_released_anyway() {
    let world = World::new("held-abandoned");
    let go = world.fakes.join("push.go");
    let abandoned = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _held = held_publication(&world, &go);
        assert!(
            !go.exists(),
            "the rendezvous was written while the push was supposed to be held"
        );
        panic!("a journey that ends before it releases");
    }));

    assert!(abandoned.is_err(), "the abandonment did not happen");
    assert!(
        go.is_file(),
        "an abandoned hold left {} unwritten, so the hook waiting on it outlives the \
         journey — which is what wedges a platform that cannot reap one",
        go.display()
    );
} // llmlint: ignore-end[tests_mirror_real_usage]

/// The same hold, as a bare argv with **no release attached** — for a journey
/// that abandons its hook on purpose and asserts on what the host leaves behind.
///
/// **Unix-only for what those journeys assert**, not because a hold is unsafe off
/// Unix: they read the teardown itself — `ps` and process groups in
/// `session_reuse.rs`, the Unix-only `end_process` in `driver.rs` — and neither
/// has a Windows spelling. Anything that merely *holds* a push wants
/// [`held_publication`], which runs everywhere; the release on drop it has would
/// let the push through before these have read what an abandoned hold leaves.
#[cfg(unix)]
pub fn abandonable_hook_script(world: &World, rendezvous: &Path) -> Vec<String> {
    hook_argv(world, &["wait-for", &rendezvous.to_string_lossy()])
}

/// The hook script for this platform, written into this world's own scratch, with
/// `args` behind it.
///
/// A script rather than a compiled binary, and per platform rather than one
/// artifact, because the alternative was a workspace member shipping a Rust
/// program to stand in for three shell one-liners. The argv is what
/// [`install_hook`] puts behind the hook git executes, and on Windows nothing can
/// start a `.bat` directly, so each platform's interpreter leads its own.
///
/// Private, and free-form only in here: the two public doors above are what a
/// journey states a merge path with, and the one caller that needs a command line
/// neither of them can spell is [`the_hook_refuses_a_command_line_it_does_not_speak`],
/// which is about the argv the hook *turns down*.
fn hook_argv(world: &World, args: &[&str]) -> Vec<String> {
    let mut argv = interpreted(&write_hook_script(world));
    argv.extend(args.iter().map(|arg| (*arg).to_owned()));
    argv
}

/// What the hook's POSIX line has to say before it hands the process over, so
/// that the verb's argv arrives as it was written. See [`install_hook`].
#[cfg(windows)]
const VERBATIM_ARGUMENTS: &str =
    "MSYS2_ARG_CONV_EXCL='*'\nMSYS_NO_PATHCONV=1\nexport MSYS2_ARG_CONV_EXCL MSYS_NO_PATHCONV\n";

/// Nothing: no runtime stands between this shell and the verb it starts.
#[cfg(not(windows))]
const VERBATIM_ARGUMENTS: &str = "";

/// The `commit-msg` hook [`World::commit_msg_hook`] installs, whole.
///
/// A real script rather than an argv the way a `pre-push` hook is stated, because
/// git hands this hook the path to the message and the policy is a fact about
/// what is *in* that file. Written in the POSIX shell every hook in this suite is
/// written in.
///
/// The refusal's wording is this repository-under-test's own and is asserted on by
/// the journeys that install it: what the engine reports is whatever the hook
/// said, verbatim, so a sentence composed anywhere but here would be one the
/// engine had restated.
pub const COMMIT_MSG_POLICY: &str = "\
#!/bin/sh
subject=$(sed -n '1p' \"$1\")
case \"$subject\" in
feat:* | fix:* | perf:*) exit 0 ;;
'feat('* | 'fix('* | 'perf('*) exit 0 ;;
esac
echo \"commit-msg: this repository does not release from '${subject%%[(:]*}:', and every \
commit here changes the deliverable: $subject\" >&2
exit 1
";

/// The `commit-msg` hook [`World::commit_msg_hook`] installed, as a path.
///
/// A journey that makes the repository's own hook *unrunnable* — the two states
/// git tells apart, present-but-not-executable and executable-but-unstartable —
/// edits the file this returns rather than composing a second guess at where it
/// went.
pub fn commit_msg_hook(world: &World) -> PathBuf {
    hooks_dir(world).join("commit-msg")
}

/// Where a world keeps the repository's own hooks, which is what its checkout's
/// `core.hooksPath` names.
///
/// One statement of it, so the journey that installs a hook and the drift gate
/// that rewrites one are naming the same directory rather than agreeing by hand.
fn hooks_dir(world: &World) -> PathBuf {
    world.root.join("hooks")
}

/// Write `argv` at `path` as an executable `pre-push` hook.
///
/// git runs a hook as a program of its own, so the argv a journey states is
/// wrapped rather than written out: one POSIX line that hands the process over to
/// it, which is what git for Windows runs its hooks with too. `exec` rather than a
/// call, so what git waits on — and what its refusal reports — is the verb itself
/// and never a shell that outlived it.
///
/// Every word is single-quoted, because a world's scratch directory carries the
/// journey's own name and nothing promises that a path is one shell word.
///
/// On Windows that POSIX line is read by the MSYS2 `sh` git for Windows bundles,
/// and it is [`interpreted`] that puts `cmd /C` in front of the verb — so the
/// shell starts a *native* program, and the MSYS2 runtime rewrites arguments
/// shaped like POSIX paths on the way across that boundary. `/C` is exactly that
/// shape, and rewritten it stops being cmd's switch: cmd reads the verb as a
/// command line rather than running it as a batch file, and the push is left in a
/// hook that never returns. So [`VERBATIM_ARGUMENTS`] switches the conversion off
/// for the one `exec` below, under both names, because `MSYS_NO_PATHCONV` is git
/// for Windows' own spelling of the MSYS2 knob and neither release promises the
/// other. Empty on Unix, where the line is what it always was.
fn install_hook(path: &Path, argv: &[&str]) {
    let quoted: Vec<String> = argv
        .iter()
        .map(|word| format!("'{}'", word.replace('\'', r"'\''")))
        .collect();
    onepipeline_testfakes::executable(
        path,
        format!(
            "#!/bin/sh\n{}exec {}\n",
            VERBATIM_ARGUMENTS,
            quoted.join(" ")
        ),
    );
}

/// The two halves of the hook answer the same verbs.
///
/// One contract in two languages, because no platform runs both — so a verb
/// added to one and not the other is a journey that passes here and hangs on the
/// Windows leg, a fortnight later, with nothing pointing at the hook. Held by
/// reading the scripts rather than by generating one from the other: a generator
/// would need a third source, and what actually has to agree is the verb each
/// half dispatches on.
// llmlint: ignore-block[tests_mirror_real_usage] this and the test after it are drift gates
// over the suite's own scaffolding, not journeys: what they hold is that two files stay in
// step with each other and with the marker the linked sibling reads, and neither file is
// reachable from any interface a user of this crate has. There is nothing to drive
// through the binary here — the hook is the repository's own, which git runs at the
// publishing push, and the journeys that exercise it are `lifecycle.rs`'s and `views.rs`'s,
// which do drive the binary. Reading the two scripts is the only way to compare them,
// because no platform executes both.
#[test]
fn both_hook_scripts_answer_the_same_verbs() {
    let verb = |candidate: &str| {
        !candidate.is_empty()
            && candidate
                .chars()
                .all(|c| c.is_ascii_lowercase() || c == '-')
    };
    // `sh`'s `case` arms, which are the only lines ending in a bare `)` whose
    // whole body is a verb — `*)` and every expression that happens to close a
    // parenthesis are filtered out by the alphabet.
    let shell: Vec<&str> = include_str!("hook.sh")
        .lines()
        .map(str::trim)
        .filter_map(|line| line.strip_suffix(')'))
        .filter(|candidate| verb(candidate))
        .collect();
    // `cmd`'s dispatch, which is one `if "%~1"=="VERB" goto …` per verb.
    let batch: Vec<&str> = include_str!("hook.bat")
        .lines()
        .map(str::trim)
        .filter_map(|line| line.strip_prefix("if \"%~1\"==\""))
        .filter_map(|rest| rest.split('"').next())
        .filter(|candidate| verb(candidate))
        .collect();
    assert_eq!(
        shell, batch,
        "the hook scripts have drifted: one platform answers verbs the other does not"
    );
    // The extraction is only a drift gate while it still finds anything: a
    // rewrite that changed either dispatch's shape would otherwise compare two
    // empty lists and pass.
    assert_eq!(
        shell,
        [
            "wait-for",
            "break-streams",
            "append-future-event",
            "append-foreign-source-event",
            "missing-prerequisite",
            "commit-in-fixture"
        ],
        "the hook scripts no longer dispatch the way this reads them"
    );
    // The ceiling `wait-for` gives up at is the other thing two files have to
    // agree on: a half that waited longer would hang the leg the bound exists to
    // keep off, and one that waited less would refuse pushes its journeys are
    // still holding. Read as the default each half writes, because the
    // environment can move it and neither half may disagree about what it moves.
    let ceiling = |script: &str, source: &str| -> String {
        source
            .lines()
            .map(str::trim)
            .filter_map(|line| line.split_once("seconds=").map(|(_, rest)| rest))
            .map(|rest| {
                rest.chars()
                    .take_while(|character| character.is_ascii_digit())
                    .collect::<String>()
            })
            .find(|digits| !digits.is_empty())
            .unwrap_or_else(|| panic!("{script} states no default ceiling for wait-for"))
    };
    assert_eq!(
        ceiling("hook.sh", include_str!("hook.sh")),
        ceiling("hook.bat", include_str!("hook.bat")),
        "the hook scripts give a held push up at different ceilings"
    );
    assert_eq!(
        ceiling("hook.sh", include_str!("hook.sh")),
        "300",
        "the ceiling moved: `hook.sh` says why it is 300 seconds, and a journey \
         that holds a push for longer than that is a journey this suite does not have"
    );
    // The refusal names the verbs, so it is a third statement of the same list
    // and drifts the same way — and it is the one a person reads when the hook
    // has just refused them, so a verb missing from it is worse than a verb
    // missing from a comment.
    for (script, source) in [
        ("hook.sh", include_str!("hook.sh")),
        ("hook.bat", include_str!("hook.bat")),
    ] {
        let usage = source
            .lines()
            .find(|line| line.contains("the verbs are:"))
            .unwrap_or_else(|| panic!("{script} refuses without naming the verbs it speaks"));
        for verb in &shell {
            assert!(
                usage.contains(verb),
                "{script} dispatches {verb} but its refusal does not name it: {usage}"
            );
        }
    }
}

/// The line `missing-prerequisite` prints begins with the marker the linked
/// `onevcs` reads, and carries the remediation the journey asserts on.
///
/// The marker's spelling is `onevcs`'s to state, and the hook is a script no
/// compiler checks against it: a marker that moved in the sibling would leave the
/// hook printing a line nothing reads, and the journey would then be asserting
/// on a push that was merely rejected. Read out of both scripts, because neither
/// platform runs the other's.
#[test]
fn the_hooks_prerequisite_line_begins_with_the_marker_onevcs_reads() {
    for (script, source) in [
        ("hook.sh", include_str!("hook.sh")),
        ("hook.bat", include_str!("hook.bat")),
    ] {
        // The `echo` that carries the marker, stripped of the shell's quoting
        // and of the redirection to stderr that follows it on both platforms.
        let said = source
            .lines()
            .map(str::trim)
            .filter(|line| line.starts_with("echo"))
            .find(|line| line.contains(onevcs::HOST_PREREQUISITE_MARKER))
            .unwrap_or_else(|| {
                panic!(
                    "{script} prints no line beginning `{}`; the marker onevcs reads may have \
                     moved, and the hook has to follow it",
                    onevcs::HOST_PREREQUISITE_MARKER
                )
            })
            .trim_start_matches("echo")
            .trim()
            .trim_start_matches('"');
        assert!(
            said.starts_with(onevcs::HOST_PREREQUISITE_MARKER),
            "{script}'s line does not *begin* with the marker, which is the only place \
             onevcs reads it: {said}"
        );
        assert!(
            said.contains(MISSING_PREREQUISITE_REMEDIATION),
            "{script}'s remediation is not the one the journey asserts on: {said}"
        );
    }
} // llmlint: ignore-end[tests_mirror_real_usage]

/// The two halves of the release probe fill in the same placeholders.
///
/// Same reason the hook's halves are held in step: no platform runs both, so a
/// placeholder added to one and not the other is a journey that passes here and
/// answers nothing on the other leg — a probe writing the literal `@RUNS_FILE@`
/// into the tree instead of a tally. [`World::probe_in`] substitutes exactly this
/// set.
// llmlint: ignore-block[tests_mirror_real_usage] a drift gate over the suite's own
// scaffolding rather than a journey, exactly as
// [`both_hook_scripts_answer_the_same_verbs`] is: no platform executes both halves, and
// reading them is the only way to compare them. The probe itself is driven as a real
// subprocess throughout `tests/e2e/adoption.rs`.
#[test]
fn both_probe_scripts_fill_in_the_same_placeholders() {
    // `@NAME@`, and nothing else that holds an `@` — `cmd`'s own `@echo off` is
    // the first line of one of these two files.
    let placeholders = |source: &str| -> Vec<String> {
        let mut found: Vec<String> = source
            .match_indices('@')
            .filter_map(|(at, _)| {
                let rest = &source[at + 1..];
                let name: String = rest
                    .chars()
                    .take_while(|c| c.is_ascii_uppercase() || *c == '_')
                    .collect();
                (!name.is_empty() && rest[name.len()..].starts_with('@'))
                    .then(|| format!("@{name}@"))
            })
            .collect();
        found.sort();
        found.dedup();
        found
    };
    let shell = placeholders(include_str!("probe.sh"));
    assert_eq!(
        shell,
        placeholders(include_str!("probe.bat")),
        "the probe scripts have drifted: one platform fills in a placeholder the other does not"
    );
    // A drift gate comparing two empty lists finds nothing and passes.
    assert_eq!(shell, ["@RUNS_FILE@", "@VERSION_FILE@"]);
} // llmlint: ignore-end[tests_mirror_real_usage]

/// The other half of that contract — what the hook *refuses*, and with what —
/// held by pushing at a repository that has it installed.
///
/// The verb list is the part two files can be compared on; what a refusal
/// actually costs a caller is the part only a push proves, and no host runs both
/// halves. So each platform's leg proves its own: read together across the CI
/// matrix, the two tests are the whole drift gate.
///
/// Driven through **git**, because that is the only thing that runs a `pre-push`
/// hook: the repository is the one every journey publishes into, the hook behind
/// its `core.hooksPath` is written by [`install_hook`] from the argv
/// [`hook_argv`] states, and each case is a real `git push` at a real bare
/// origin. That also makes this the one test that runs the wrapper `install_hook`
/// writes rather than the argv inside it — on Windows the wrapper is a POSIX line
/// git's bundled shell reads before it ever reaches `hook.bat`, and a wrapper that
/// lost the verb's arguments there would leave every push in a hook that never
/// returns.
///
/// What is asserted is what git makes observable, and the exit code is not part
/// of it: git relays a hook's *words* to the caller and its own verdict to the
/// shell, so every non-zero the script can answer with arrives as one declined
/// push. `sysexits.h`'s 64 and a host that refused a write are still separate
/// exits in both halves — `hook.sh` says why — but nothing downstream of git can
/// tell them apart, so a test asserting the difference here would be asserting
/// against an interface no caller has. What a caller does have is these three,
/// and each of them is load-bearing: the push is **refused**, the base does
/// **not** move, and the hook's own complaint reaches them — the last checked as
/// the words both halves write, because the two disagree over how much of the
/// usage line a missing argument earns and neither wording is wrong.
///
/// The last push is the control. Six refusals prove nothing on their own — a hook
/// that turned every push down would pass all of them — so a command line the
/// script *does* speak follows, and the base moves.
///
/// The state root is handed over even though only the last case reaches it, and
/// that is the point: without it that one would refuse for the *missing* root
/// rather than for the tree git is running the hook in, and the complaint
/// asserted on below would be one this test never meant to provoke.
#[test]
fn the_hook_refuses_a_command_line_it_does_not_speak() {
    let world = World::new("hook-refusals");
    // Installed through the same door a journey uses, so what git runs here is
    // what git runs there. The argv is rewritten per case below; the checkout's
    // `core.hooksPath` already points at the directory holding it.
    let repo = world.repository("local-direct", &as_argv(&hook_argv(&world, &["nonsense"])));
    let hook = hooks_dir(&world).join("pre-push");
    let base = || git(&world, &repo.origin, &["rev-parse", "main"]);
    let seed = base();

    for (argv, complaint) in [
        (vec!["nonsense"], "unknown command 'nonsense'"),
        // Both halves refuse this, and they word it differently — one counts the
        // arguments before it looks at them and says so, the other misses the
        // path first. The part they share is the part a caller needs.
        (vec!["wait-for"], "wait-for takes the path to wait for"),
        (
            vec!["wait-for", "one", "two"],
            "wait-for takes the path to wait for, and nothing else",
        ),
        (
            vec!["break-streams", "extra"],
            "break-streams takes no arguments",
        ),
        (
            vec!["append-future-event", "extra"],
            "append-future-event takes no arguments",
        ),
        // Not under a session's run root, which is where the stream is found.
        (
            vec!["append-future-event"],
            "append-future-event runs in a tree under a session's run root",
        ),
    ] {
        install_hook(&hook, &as_argv(&hook_argv(&world, &argv)));
        let refused = publishing_push(&world, &repo.checkout, &format!("{argv:?}"));
        let said = String::from_utf8_lossy(&refused.stderr).into_owned();
        assert!(
            !refused.status.success(),
            "the repository's merge path let {argv:?} through: {said}"
        );
        assert!(
            said.contains(complaint),
            "the hook refused {argv:?} without saying {complaint:?}: {said}"
        );
        assert!(
            said.contains("the verbs are:"),
            "the hook refused {argv:?} without naming the verbs it does speak: {said}"
        );
        assert_eq!(
            base(),
            seed,
            "a push the repository's merge path turned down over {argv:?} landed anyway"
        );
    }

    // `wait-for`, and yet this case runs on every platform — because the
    // rendezvous is written *first*, so the verb finds it on its first look and
    // returns without ever blocking. A hook this test could abandon still waiting
    // is what [`abandonable_hook_script`]'s Unix-only gate is drawn around, and this
    // one cannot be; that is why the argv is spelled through [`hook_argv`] rather than
    // through the gated door.
    //
    // The ordering is therefore load-bearing rather than incidental, and it is
    // asserted rather than left to the reader: move the write below the install,
    // or drop it, and this refuses here instead of hanging the Windows leg on a
    // push nothing releases — which is the failure this whole gate exists to end.
    let go = world.root.join("push.go");
    profile::fs::write(&go, "go").expect("the rendezvous is written");
    assert!(
        go.is_file(),
        "the rendezvous at {} is not in place before the hook that waits for it is \
         installed, so the push below would block on a file nothing writes",
        go.display()
    );
    install_hook(
        &hook,
        &as_argv(&hook_argv(&world, &["wait-for", &go.to_string_lossy()])),
    );
    let accepted = publishing_push(&world, &repo.checkout, "a verb it speaks");
    assert!(
        accepted.status.success(),
        "the repository's merge path turned down a command line its hook speaks: {}",
        String::from_utf8_lossy(&accepted.stderr)
    );
    assert_ne!(
        base(),
        seed,
        "the base did not move for a push nothing refused, so the six above were \
         refused by something other than the hook"
    );
}

/// A removal `break-streams` cannot perform refuses the push, rather than
/// reporting the verb it did not do as done.
///
/// The verb's other ending. [`the_hook_refuses_a_command_line_it_does_not_speak`]
/// covers the argv a caller got wrong, which `hook.sh` answers with `fail`; this
/// is the host's own refusal, which it answers with `broke` — and the difference
/// matters to the caller, because the remedy for one is the command line and for
/// the other the mount. Without the check behind it the removal's failure would
/// print on stderr and the verb would still succeed, leaving a journey asserting
/// on a stream that is still there.
///
/// Provoked the only way a removal can be made to fail without touching the code
/// under test: the state root is sealed, so `rm -rf` still empties `streams/` and
/// then cannot unlink the directory out of its parent.
///
/// **Unix-only for the provocation, not for the path** — `hook.bat` guards the
/// same removal, and the drift gate in
/// [`both_hook_scripts_answer_the_same_verbs`] is what keeps the
/// two halves in step. A mode bit is what has no Windows spelling. It also reads
/// a suite that is not running as root, which unlinks whatever the mode says: no
/// runner this suite runs on does, and one that did would fail here rather than
/// pass on a provocation that never happened.
#[cfg(unix)]
#[test]
fn a_removal_the_host_refuses_declines_the_push_rather_than_reporting_it_done() {
    use std::os::unix::fs::PermissionsExt;

    let world = World::new("hook-unremovable-streams");
    let repo = world.repository(
        "local-direct",
        &as_argv(&hook_argv(&world, &["break-streams"])),
    );
    let base = || git(&world, &repo.origin, &["rev-parse", "main"]);
    let seed = base();

    // The parts of the state root a real run would have written and registering
    // alone does not. `require_state_root` demands the whole store `onevcs::home`
    // lays out, and then the stream of the session making the push — found by the
    // basename of an ancestor of the tree git runs the hook in. Laid out here so
    // the verb reaches its removal rather than refusing earlier, for a root that
    // is not this push's, in a complaint this journey never meant to provoke.
    let home = world.onevcs_home();
    assert!(
        home.join("registry.json").is_file(),
        "registering wrote no registry.json, so this journey would provoke the hook's \
         complaint about the root rather than about the removal"
    );
    let streams = home.join("streams");
    for held in ["locks", "sessions", "workspaces"] {
        profile::fs::create_dir_all(home.join(held)).expect("the state root is laid out");
    }
    profile::fs::create_dir_all(&streams).expect("the state root is laid out");
    let named = repo
        .checkout
        .file_name()
        .expect("the checkout is a named directory");
    profile::fs::write(
        streams.join(format!("{}.ndjson", named.to_string_lossy())),
        "",
    )
    .expect("this tree's stream is in place");

    // Sealed after the registration above, which needed to write here.
    let opened = profile::fs::metadata(&home)
        .expect("the state root is there to seal")
        .permissions();
    profile::fs::set_permissions(&home, profile::fs::Permissions::from_mode(0o555))
        .expect("the state root is sealed");
    let refused = publishing_push(&world, &repo.checkout, "a removal the host refuses");
    // Restored before anything is asserted, so a failing assertion still leaves
    // the world's scratch removable rather than failing its teardown as well.
    profile::fs::set_permissions(&home, opened).expect("the state root is unsealed");

    let said = String::from_utf8_lossy(&refused.stderr).into_owned();
    assert!(
        !refused.status.success(),
        "the merge path let a push through whose hook could not remove {}: {said}",
        streams.display()
    );
    // The hook's own words, not `rm`'s. Unguarded, the removal still writes
    // `rm: cannot remove …` to the same stderr and the verb carries on — so an
    // assertion on that phrase alone passes against the bug it exists to catch.
    assert!(
        said.contains("pre-push: cannot remove"),
        "the hook declined the push without saying the removal is what failed: {said}"
    );
    assert!(
        said.contains("the host refused the write, not the caller"),
        "the hook read a removal it could not perform as the caller's mistake: {said}"
    );
    assert_eq!(
        base(),
        seed,
        "a push the repository's merge path turned down landed anyway"
    );
}

/// A hold nothing releases gives the push up, rather than waiting out the job it
/// runs in.
///
/// The one thing no other journey reaches: every journey that holds a publication
/// releases it, on drop if not before, so none of them ever waits the ceiling out.
///
/// Driven through **git** for the reason
/// [`the_hook_refuses_a_command_line_it_does_not_speak`] gives, and asserting what
/// that leaves a caller: the push declined, the words the hook wrote, and a base
/// that did not move. The ceiling comes from the environment because no journey
/// can wait five minutes out.
#[test]
fn a_held_push_nothing_releases_expires_rather_than_waiting_out_the_job() {
    let world = World::new("hook-expiry").with_env(HOOK_WAIT_SECONDS_ENV, "2");
    // Written by nothing, here or in the world's teardown: the abandonment this
    // ceiling exists for is a hold whose journey is gone, and a rendezvous that
    // arrived late would make this a slow release rather than an expiry.
    let go = world.root.join("push.go");
    let repo = world.repository(
        "local-direct",
        &as_argv(&hook_argv(&world, &["wait-for", &go.to_string_lossy()])),
    );
    let base = || git(&world, &repo.origin, &["rev-parse", "main"]);
    let seed = base();

    let waited = std::time::Instant::now();
    let refused = publishing_push(&world, &repo.checkout, "a hold nothing releases");
    let said = String::from_utf8_lossy(&refused.stderr).into_owned();

    assert!(
        !refused.status.success(),
        "the repository's merge path let a push through that its hook was still \
         holding: {said}"
    );
    assert!(
        said.contains(&go.display().to_string()),
        "the hook gave up without naming the rendezvous nothing wrote, which is the \
         one thing a person reading this has to know: {said}"
    );
    assert!(
        said.contains("the held push expired"),
        "the hook refused the push without saying the wait expired, so this reads \
         like a merge path that turned the change down: {said}"
    );
    assert!(
        said.contains("within the ceiling of 2 seconds"),
        "the hook gave up at a ceiling other than the one this world gave it, so \
         what expired is some other bound: {said}"
    );
    assert_eq!(
        base(),
        seed,
        "the push landed anyway, so the expiry refused nothing"
    );
    // It waited. A ceiling misread as zero would expire every hold before its
    // journey had looked at anything, and the words above would not say so.
    // A second rather than the two given, because the hook counts its deadline in
    // whole seconds and may start a fraction of one into the first.
    assert!(
        waited.elapsed() >= std::time::Duration::from_secs(1),
        "the hook gave up at once instead of holding the push for the ceiling it \
         was given: {said}"
    );
    assert!(
        !go.is_file(),
        "something wrote the rendezvous at {}, so the push was released rather \
         than expired",
        go.display()
    );
}

/// A hold stated while another is holding a push leaves that push to its own
/// release: the held push still goes through when its rendezvous is written.
///
/// What [`hold_later_pushes_at`] is for — a journey switching the hook to a second
/// rendezvous while the first push is inside the hook — and the script that push
/// is running is the one the second hold would write. So the assertion that
/// matters is that it was not written again: on Windows a rewrite under a running
/// `wait-for` can end the hook as a refusal, and whether it does is a race, so
/// the push succeeding here proves nothing on its own about the rewrite.
#[test]
fn a_second_hold_leaves_the_push_the_first_is_holding_to_its_own_release() {
    let world = World::new("hook-second-hold");
    let first = held_publication(&world, &world.root.join("first.go"));
    let repo = world.repository("local-direct", &first.argv());
    let base = || git(&world, &repo.origin, &["rev-parse", "main"]);
    let seed = base();
    let script = world
        .root
        .join(if cfg!(windows) { "hook.bat" } else { "hook.sh" });

    // Released before anything is asserted, so a failing assertion ends this test
    // rather than leaving the push held until the hook's own ceiling.
    let (written, rewritten, pushed) = std::thread::scope(|scope| {
        let pushing =
            scope.spawn(|| publishing_push(&world, &repo.checkout, "a push held across a switch"));
        world.until("the push to be held", |_| first.holding());
        let modified = || {
            std::fs::metadata(&script)
                .and_then(|meta| meta.modified())
                .expect("the hook script the held push runs is there")
        };
        let written = modified();
        let second = held_publication(&world, &world.root.join("second.go"));
        hold_later_pushes_at(&world, &second);
        let rewritten = modified();
        first.release();
        let pushed = pushing.join().expect("the push ran to its end");
        (written, rewritten, pushed)
    });

    assert_eq!(
        rewritten,
        written,
        "stating a second hold wrote {} again while a push was running it",
        script.display()
    );
    assert!(
        pushed.status.success(),
        "the push the first hold was holding was refused once it was released: {}",
        String::from_utf8_lossy(&pushed.stderr)
    );
    assert_ne!(base(), seed, "the released push did not land");
}

/// Commit one change and push it, and hand back whatever git made of that —
/// which is a refusal as often as not, so unlike [`git`] this does not assert.
///
/// A commit of its own per push because git runs no `pre-push` hook for a push
/// with nothing in it: without one the second case onwards would be
/// `Everything up-to-date`, the hook would never run, and every assertion after
/// it would be reading the first case's answer.
///
/// The state root travels on the push rather than on this process, because the
/// hook is git's child and inherits it from there.
fn publishing_push(world: &World, checkout: &Path, what: &str) -> std::process::Output {
    let file = checkout.join(format!("{}.md", slug_of(what)));
    profile::fs::write(&file, format!("{what}\n")).expect("the change is written");
    git(world, checkout, &["add", "-A"]);
    git(world, checkout, &["commit", "-m", &format!("feat: {what}")]);
    Command::new("git")
        .args(["push", "origin", "main"])
        .current_dir(checkout)
        .env("GIT_CONFIG_GLOBAL", world.gitconfig())
        .env("GIT_AUTHOR_NAME", GIT_WHO)
        .env("GIT_AUTHOR_EMAIL", GIT_EMAIL)
        .env("GIT_COMMITTER_NAME", GIT_WHO)
        .env("GIT_COMMITTER_EMAIL", GIT_EMAIL)
        .env("ONEVCS_HOME", world.onevcs_home())
        // What the world was handed reaches the hook too: git passes its own
        // environment to the hook it runs, and a journey that stated one for this
        // world means it wherever this world publishes.
        .envs(world.environment.iter().map(|(key, value)| (key, value)))
        .output()
        .expect("git runs")
}

/// The borrowed argv every installer takes, out of the owned one
/// [`hook_argv`] hands back.
fn as_argv(argv: &[String]) -> Vec<&str> {
    argv.iter().map(String::as_str).collect()
}

/// A filename for a case named by its own argv, which is full of characters a
/// path is not.
fn slug_of(what: &str) -> String {
    what.chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect()
}

/// The interpreter that leads a hook script's argv on this platform.
#[cfg(windows)]
fn interpreted(script: &Path) -> Vec<String> {
    vec![
        "cmd".to_owned(),
        "/C".to_owned(),
        script.to_string_lossy().into_owned(),
    ]
}

/// The interpreter that leads a hook script's argv on this platform.
#[cfg(not(windows))]
fn interpreted(script: &Path) -> Vec<String> {
    vec!["sh".to_owned(), script.to_string_lossy().into_owned()]
}

/// The hook script for this platform, written into the world's own scratch.
///
/// Written with **CRLF**, and that is a correctness requirement rather than a
/// convention. `cmd.exe` does not read a batch file line by line: it seeks by
/// byte offset after each command, and the arithmetic assumes two bytes end a
/// line. Given the LF the repository's `.gitattributes` checks every file out
/// with, each seek lands one byte earlier than the last, and cmd starts
/// executing the *middles of words* — the first symptom was `'ows' is not
/// recognized as an internal or external command`, out of `rem The Windows half`
/// eight lines above anything this script does. So the conversion happens here,
/// at the one place the file becomes a program, rather than by excepting `.bat`
/// from the repository's line-ending policy for a file no editor on this side
/// ever opens.
#[cfg(windows)]
fn write_hook_script(world: &World) -> PathBuf {
    write_hook_script_once(
        &world.root.join("hook.bat"),
        &include_str!("hook.bat").replace('\n', "\r\n"),
    )
}

/// The hook script for this platform, written into the world's own scratch.
#[cfg(not(windows))]
fn write_hook_script(world: &World) -> PathBuf {
    write_hook_script_once(&world.root.join("hook.sh"), include_str!("hook.sh"))
}

/// Write the hook script at `path` unless the world already holds it, word for word.
///
/// Every hold a journey states reaches here, and a journey states the second while
/// the first is running: [`hold_later_pushes_at`] exists for exactly that. Writing
/// the same bytes again is not harmless then, because `std::fs::write` truncates
/// before it writes, and `cmd.exe` reopens a batch file at every `goto` — so a
/// `wait-for` turning through its loop can find the file empty, lose its label, and
/// end the hook with a failure git reads as the merge path refusing the push.
fn write_hook_script_once(path: &Path, body: &str) -> PathBuf {
    if profile::fs::read(path).ok().as_deref() != Some(body.as_bytes()) {
        profile::fs::write(path, body).expect("the hook script is written");
    }
    path.to_path_buf()
}

/// Whether the host would start this file if a `PATH` lookup landed on it.
///
/// The executable bit is what `execvp` asks on Unix, so it is what is asked here.
/// Windows carries no such bit and decides by extension instead, which
/// [`World::resolved_on`] has already applied by the time this is reached.
#[cfg(unix)]
fn runnable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    profile::fs::metadata(path)
        .map(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
        .unwrap_or(false)
}

/// Whether the host would start this file if a `PATH` lookup landed on it.
#[cfg(not(unix))]
fn runnable(path: &Path) -> bool {
    path.is_file()
}

/// The release-probe script for this platform: its file name and its body.
///
/// Written with **CRLF** on Windows, and for the reason
/// [`write_hook_script`] states at length: `cmd.exe` seeks a batch file by byte
/// offset and the arithmetic assumes two bytes end a line.
#[cfg(windows)]
fn probe_script() -> (&'static str, String) {
    ("probe.bat", include_str!("probe.bat").replace('\n', "\r\n"))
}

/// The release-probe script for this platform: its file name and its body.
#[cfg(not(windows))]
fn probe_script() -> (&'static str, String) {
    ("probe.sh", include_str!("probe.sh").to_owned())
}

/// A file shipped in the repository.
pub fn repo_file(relative: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join(relative)
}

/// How many lines of one file a dump prints before it says how many it left.
///
/// The remainder is counted out loud rather than dropped: a silently truncated
/// file reads as the whole of what was recorded. Generous, because the thing a
/// dump exists to carry is a producer's own error text and those run to tens of
/// lines — and bounded anyway, because a run directory also holds retained
/// agent reports, and a suite that printed every one of those on every failure
/// buries the assertion that failed.
const DUMP_LINE_CEILING: usize = 200;

/// Everything one directory holds, recursively, as a diagnostic reads it.
///
/// Read leniently, unlike every assertion in this suite: a dump is what a
/// failing journey prints, and one journey is *about* a store holding a line no
/// reader can parse. Panicking here would replace that journey's own failure
/// with this one's, on every command it runs — so an unreadable entry is
/// reported as unreadable and the walk carries on.
fn dump_into(out: &mut String, dir: &Path, indent: &str) {
    let Ok(entries) = profile::fs::read_dir(dir) else {
        out.push_str(&format!("{indent}(unreadable directory)\n"));
        return;
    };
    let mut names: Vec<String> = entries
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().to_string())
        .collect();
    names.sort();
    for name in names {
        let path = dir.join(&name);
        if path.is_dir() {
            out.push_str(&format!("{indent}{name}/\n"));
            dump_into(out, &path, &format!("{indent}  "));
            continue;
        }
        out.push_str(&format!("{indent}{name}:\n"));
        let held = format!("{indent}  ");
        match profile::fs::read(&path) {
            Err(error) => out.push_str(&format!("{held}(unreadable: {error})\n")),
            Ok(bytes) if bytes.is_empty() => out.push_str(&format!("{held}(empty)\n")),
            Ok(bytes) => match String::from_utf8(bytes) {
                Ok(text) => {
                    let lines: Vec<&str> = text
                        .lines()
                        .filter(|line| !line.trim().is_empty())
                        .collect();
                    for line in lines.iter().take(DUMP_LINE_CEILING) {
                        out.push_str(&format!("{held}{line}\n"));
                    }
                    if let Some(left) = lines.len().checked_sub(DUMP_LINE_CEILING) {
                        if left > 0 {
                            out.push_str(&format!("{held}(and {left} more line(s))\n"));
                        }
                    }
                }
                Err(error) => {
                    out.push_str(&format!("{held}(not UTF-8: {})\n", error.utf8_error()));
                }
            },
        }
    }
}

/// Read a JSONL file the code under test wrote.
///
/// A file that is not there yet is an empty stream: every `until` polls one
/// before its first record exists. A **line** that is not JSON is not read the
/// same way. Several processes append to these, so the last line of the file
/// may be an append still in flight and is skipped; a torn line with another
/// line after it cannot be, so it is a record the writer lost, and reading past
/// it would let a test assert against a gap and call it a pass.
pub(crate) fn read_jsonl(path: &Path) -> Vec<Value> {
    let text = profile::fs::read_to_string(path).unwrap_or_default();
    let lines: Vec<&str> = text
        .lines()
        .filter(|line| !line.trim().is_empty())
        .collect();
    let last = lines.len().saturating_sub(1);
    lines
        .iter()
        .enumerate()
        .filter_map(|(at, line)| match serde_json::from_str(line) {
            Ok(value) => Some(value),
            Err(_) if at == last => None,
            Err(error) => panic!(
                "{} line {} is torn, so a record the writer appended was lost: {error}\n{line}",
                path.display(),
                at + 1
            ),
        })
        .collect()
}

/// One string as a YAML scalar that survives being read back.
///
/// A member `task` carries newlines and braces, and both change meaning
/// unquoted: `{task}` on its own opens a flow mapping, so a config written
/// plainly would be refused by the runner rather than handed to the member. JSON
/// string syntax is valid YAML double-quoted syntax, so the serializer that
/// already knows every escape does the quoting.
fn yaml_scalar(text: &str) -> String {
    serde_json::to_string(text).expect("a string serializes")
}

/// The variable that asks a driver to report what its reconcile loop did.
///
/// The suite's own copy of a name the crate declares privately, for the reason
/// [`STARTUP_TIMEOUT_ENV`] is one. What proves the copy is still the name the
/// binary reads is every journey that calls [`counts`]: a driver launched under
/// a name it does not read writes no counts file at all, and [`counts`] fails
/// naming the file it never found rather than passing a little emptier.
pub const LOOP_STATS_ENV: &str = "ONEPIPELINE_LOOP_STATS";

/// The environment variable asking a process to record what each render of a
/// view did **per node** — every act, not the landing reads alone.
///
/// It names a file the process appends a line to per act, so a journey measuring
/// one command points it at a path of that command's own — see
/// `tests/e2e/landing.rs`, which holds a render's cost as work rather than as
/// elapsed time.
///
/// Spelled here because a test binary cannot see a private module's constants.
/// The gate that keeps this copy and the crate's one vocabulary is
/// `rendercost`'s own `every_word_this_record_is_read_by_is_the_word_it_writes`,
/// which pins the variable and every act and view word this file and that journey
/// read by.
pub const RENDER_COST_ENV: &str = "ONEPIPELINE_RENDER_COST";

/// What one driver's reconcile loop did, as it reports it.
///
/// Read as a delta across an interval rather than as an absolute — the counts
/// are per process and a driver has been running since before any window opened
/// — so every claim over them is stated as work done inside a window rather than
/// as time taken, and a loaded host cannot fail correct work.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Counts {
    pub passes: u64,
    pub statuses: u64,
    pub publications: u64,
    pub upstream_reads: u64,
    /// Rounds of upstream reads begun before the upstream interval since the
    /// round before them had passed.
    pub early_upstream_reads: u64,
    pub release_asks: u64,
    /// Pool-maintenance sweeps the driver started.
    pub maintenance_sweeps: u64,
    pub store_bytes: u64,
    /// Journal records the loop folded into the run's state.
    ///
    /// What the fold checkpoint is measured by: a loop that re-folds a run's
    /// whole journal per applied command counts every record the run has ever
    /// written, and one resuming from a checkpoint counts what the store has
    /// grown by since.
    pub records_folded: u64,
    /// Reads of the project's driver claim the driver asked its plan store for.
    pub claim_reads: u64,
    /// Claims of the run's command queue the driver made, each of which takes the
    /// queue's lock and reads its log from the cursor's offset.
    pub queue_claims: u64,
}

impl Counts {
    /// What was done between an earlier reading and this one.
    pub fn since(self, before: Self) -> Self {
        Self {
            passes: self.passes - before.passes,
            statuses: self.statuses - before.statuses,
            publications: self.publications - before.publications,
            upstream_reads: self.upstream_reads - before.upstream_reads,
            early_upstream_reads: self.early_upstream_reads - before.early_upstream_reads,
            release_asks: self.release_asks - before.release_asks,
            maintenance_sweeps: self.maintenance_sweeps - before.maintenance_sweeps,
            store_bytes: self.store_bytes - before.store_bytes,
            records_folded: self.records_folded - before.records_folded,
            claim_reads: self.claim_reads - before.claim_reads,
            queue_claims: self.queue_claims - before.queue_claims,
        }
    }
}

/// The counts a run's driver has reported so far.
pub fn counts(world: &World, run: &str) -> Counts {
    let path = world.run_file(run, "loop-stats.json");
    let read = || -> Option<Value> {
        serde_json::from_str(&profile::fs::read_to_string(&path).ok()?).ok()
    };
    // Written atomically, so a partial read is not a thing that happens — an
    // absent one is, on the first look before the driver's first wait.
    let value = read().unwrap_or_else(|| {
        panic!(
            "{run} reported no loop counts at {}\n{}",
            path.display(),
            world.dump()
        )
    });
    let count = |name: &str| {
        value[name]
            .as_u64()
            .unwrap_or_else(|| panic!("{run}'s counts carry no {name}: {value}"))
    };
    Counts {
        passes: count("passes"),
        statuses: count("statuses"),
        publications: count("publications"),
        upstream_reads: count("upstream_reads"),
        early_upstream_reads: count("early_upstream_reads"),
        release_asks: count("release_asks"),
        maintenance_sweeps: count("maintenance_sweeps"),
        store_bytes: count("store_bytes"),
        claim_reads: count("claim_reads"),
        records_folded: count("records_folded"),
        queue_claims: count("queue_claims"),
    }
}

/// Wait until a driver has reported anything at all, which it does on its first
/// wait.
pub fn reporting(world: &World, run: &str) {
    world.until("the driver to report its loop counts", |world| {
        world.run_file(run, "loop-stats.json").is_file()
    });
}

/// A direct agent node.
pub fn agent(id: &str, deps: &[&str]) -> Value {
    serde_json::json!({
        "id": id,
        "persona": "engineer",
        "task": format!("## What\nDo {id}.\n\n## Why\nSo the run can settle.\n\n## Acceptance criteria\n- {id} is done."),
        "deps": deps,
    })
}

/// A `kind: human` action.
pub fn human(id: &str, deps: &[&str]) -> Value {
    serde_json::json!({
        "id": id,
        "kind": "human",
        "task": format!("Do {id}, which only a person can do."),
        "deps": deps,
    })
}

/// A lifecycle node: one that names a repository.
///
/// `service` is the alias [`World::repository`] registers its checkout under, so
/// a journey states the repository once and the node names it the way an
/// operator would.
pub fn lifecycle(id: &str, deps: &[&str]) -> Value {
    serde_json::json!({
        "id": id,
        "repo": "service",
        "persona": "engineer",
        // The title its change request opens under, which a lifecycle node
        // states from plan schema 3 on. A journey about the title or the body
        // states its own.
        "title": format!("feat: ship {id}"),
        "task": format!("## What\nShip {id}.\n\n## Why\nUsers need it.\n\n## Acceptance criteria\n- {id} is published."),
        "deps": deps,
    })
}

/// The `awaiting` entries of the last `release-wait` raised about one node.
pub fn awaiting(world: &World, run: &str, node: &str) -> Vec<Value> {
    world
        .events_of(run, "release-wait")
        .into_iter()
        .rfind(|event| event["labels"]["node"] == node)
        .and_then(|event| event["payload"]["awaiting"].as_array().cloned())
        .unwrap_or_default()
}

/// Hold one node's every `node-settled` record and its `status <RUN> --json`
/// entry to carrying **no** `awaiting`: the field is written only on a node held
/// for a release it adopted early, and an older reader must never meet it on any
/// other settlement.
pub fn no_awaiting(world: &World, run: &str, node: &str) {
    let settled = world.events_of(run, "node-settled");
    let of_node: Vec<&Value> = settled
        .iter()
        .filter(|event| event["labels"]["node"] == node)
        .collect();
    assert!(!of_node.is_empty(), "{node} never settled in {run}");
    for event in of_node {
        assert!(
            event["payload"].get("awaiting").is_none(),
            "{node}'s settlement carries `awaiting`: {event}"
        );
    }
    let reading = world.run(&["status", run, "--json"]).json();
    let entry = reading["nodes"]
        .as_array()
        .and_then(|nodes| nodes.iter().find(|entry| entry["id"] == node))
        .unwrap_or_else(|| panic!("`status {run} --json` does not list {node}: {reading}"));
    assert!(
        entry.get("awaiting").is_none(),
        "{node}'s reading carries `awaiting`: {entry}"
    );
}

/// A plan holding these nodes.
pub fn plan_of(name: &str, nodes: Vec<Value>) -> Value {
    serde_json::json!({
        "schema_version": onepipeline::plan::PLAN_SCHEMA_VERSION,
        "name": name,
        "concurrency": 4,
        "goal": {"text": format!("Deliver {name}")},
        "tasks": nodes,
    })
}

/// A run's patience counts the dispatches on its longest dependency chain, one step
/// each, and nothing for nodes running beside that chain or edges to another run.
#[test]
fn a_runs_settling_patience_is_one_step_per_node_on_its_longest_chain() {
    let chained = |id: &str, deps: &[&str]| json!({"id": id, "deps": deps});
    let patience = |nodes: Vec<Value>| settling_patience(&plan_of("patience", nodes));
    assert_eq!(patience(vec![json!({"id": "only"})]), ONE_STEP);
    assert_eq!(
        patience(vec![
            chained("a", &[]),
            chained("b", &[]),
            chained("c", &[])
        ]),
        ONE_STEP
    );
    assert_eq!(
        patience(vec![
            chained("ship", &["adopt"]),
            chained("core", &[]),
            chained("adopt", &["core"]),
        ]),
        ONE_STEP * 3
    );
    assert_eq!(
        patience(vec![
            chained("a", &[]),
            chained("b", &["a"]),
            chained("c", &["a"]),
            chained("d", &["b", "c", "run:other#x"]),
            chained("e", &[]),
        ]),
        ONE_STEP * 3
    );
}

/// A directory reached through a symlink resolves to the directory itself.
///
/// The rule [`resolved`] exists for, held where the symlink can be built. macOS
/// ships this shape by default — `/var` is a link to `/private/var`, so every
/// temporary directory there is reached through one — and it is what made a
/// journey compare two spellings of one directory and fail. A symlink is a
/// symlink on Linux too, so the rule is held here rather than only on the
/// platform that ships it.
///
/// Unix-only because creating a *directory* symlink on Windows needs a
/// privilege no CI account is guaranteed to hold. What `resolved` has to get
/// right on Windows is [`plain`]'s rule, and the test below holds that one on
/// every platform.
/// A world's state home leaves a held turn room to bind its control socket on
/// this platform, at the address onejudge dials for a session name of the length
/// a graph mints. See [`scratch_base`]: on macOS the temporary directory left
/// none.
#[cfg(unix)]
#[test]
fn a_worlds_control_socket_fits_this_platforms_address_limit() {
    use oneharness_core::domain::control::{socket_address_within_limit, socket_path};
    let world = World::new("control-socket");
    let store = world.state_home().join("oneharness").join("sessions");
    let socket = socket_path(&store, "node-scope-1760000000000-123456-worker-skill")
        .unwrap_or_else(|too_long| {
            panic!(
                "no control socket fits under a world's state home: {} is past the limit",
                too_long.path().display()
            )
        });
    if let Err(too_long) = socket_address_within_limit(&socket) {
        panic!("{} is past the limit", too_long.path().display());
    }
}

#[cfg(unix)]
#[test]
fn a_directory_reached_through_a_symlink_resolves_to_the_directory_itself() {
    let scratch =
        resolved(&std::env::temp_dir()).join(format!("op-resolved-{}", std::process::id()));
    let _ = profile::fs::remove_dir_all(&scratch);
    let directory = scratch.join("real");
    profile::fs::create_dir_all(&directory).expect("a directory to resolve to");
    let route = scratch.join("route");
    std::os::unix::fs::symlink(&directory, &route).expect("a symlinked route to it");

    assert_ne!(
        route, directory,
        "the route is not a second spelling at all"
    );
    assert_eq!(
        resolved(&route),
        directory,
        "a route to a directory was kept instead of the directory"
    );
    profile::fs::remove_dir_all(&scratch).ok();
}

/// A verbatim Windows path is spelled the way the rest of Windows spells it.
///
/// [`profile::fs::canonicalize`] is the only thing on that platform that produces
/// the `\\?\` prefix, so holding its answer against a launch record — which
/// carries `GetCurrentDirectory`'s — would compare two spellings of one
/// directory. The rule is pure text, so it is held on every platform rather
/// than only on the one where it fires.
#[test]
fn a_verbatim_windows_path_is_spelled_the_way_the_rest_of_windows_spells_it() {
    assert_eq!(
        plain(Path::new(r"\\?\C:\Users\op\runs")),
        PathBuf::from(r"C:\Users\op\runs")
    );
    assert_eq!(
        plain(Path::new(r"\\?\UNC\host\share\runs")),
        PathBuf::from(r"\\host\share\runs")
    );
    // And nothing else is touched: a path that never carried the prefix is
    // already the spelling everything else uses.
    assert_eq!(
        plain(Path::new("/private/var/folders/op")),
        PathBuf::from("/private/var/folders/op")
    );
    assert_eq!(
        plain(Path::new(r"C:\Users\op\runs")),
        PathBuf::from(r"C:\Users\op\runs")
    );
}

/// Seconds since the epoch of an RFC 3339 UTC stamp as the journal writes one,
/// `YYYY-MM-DDTHH:MM:SS(.fff)Z`.
pub fn epoch_seconds(stamp: &str) -> u64 {
    let number = |range: std::ops::Range<usize>| -> i64 {
        stamp[range]
            .parse()
            .unwrap_or_else(|_| panic!("`{stamp}` is not a journal stamp"))
    };
    let (year, month, day) = (number(0..4), number(5..7), number(8..10));
    let (hour, minute, second) = (number(11..13), number(14..16), number(17..19));
    // Days from the civil date, by the standard era arithmetic.
    let shifted = if month <= 2 { year - 1 } else { year };
    let era = shifted.div_euclid(400);
    let of_era = shifted - era * 400;
    let of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    let of_cycle = of_era * 365 + of_era / 4 - of_era / 100 + of_year;
    let days = era * 146_097 + of_cycle - 719_468;
    u64::try_from(days * 86_400 + hour * 3_600 + minute * 60 + second)
        .expect("a stamp after the epoch")
}

/// Milliseconds since the epoch of a journal stamp, on the scale of
/// [`now_millis`] — so an instant the run recorded and one this process read off
/// its clock are compared directly.
pub fn epoch_millis(stamp: &str) -> u64 {
    let millis = stamp
        .trim_end_matches('Z')
        .split_once('.')
        .map_or(0, |(_, fraction)| {
            fraction
                .parse::<u64>()
                .unwrap_or_else(|_| panic!("`{stamp}` is not a journal stamp"))
        });
    epoch_seconds(stamp) * 1_000 + millis
}

/// This process's clock, in milliseconds since the epoch.
pub fn now_millis() -> u64 {
    let since = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("a clock after the epoch");
    u64::try_from(since.as_millis()).expect("milliseconds since the epoch fit")
}

/// Read a run until `status` calls it `PARKED`, with the threshold at a second.
///
/// What a journey about a live, quiet driver waits for before asking anything
/// else: its driver has gone quiet past the bound and nothing is outstanding.
pub fn until_parked(world: &World, run: &str) {
    world.until("the run to be reported parked", |world| {
        parked_reading(world, run, "1")["liveness"] == "PARKED"
    });
}

fn parked_reading(world: &World, run: &str, after: &str) -> Value {
    let mut status = world.cmd(&["status", run, "--json"]);
    status.env(onepipeline::views::PARKED_AFTER_ENV, after);
    world.run_on(status, "status --json").json()
}

/// What every reader owes a run whose recorded driver is alive on this host and
/// whose journal has gone quiet past the threshold with nothing outstanding:
/// `PARKED` is a live driver, so the run is **driven** and not one an adoption
/// may take over.
///
/// - `status` and `runs` read it `PARKED`, and the advice under it names the live
///   driver's pid, how long the journal has been quiet, and `stop` — never
///   `adopt`;
/// - `status --json` reads it driven, with neither an ending nor a pause;
/// - `adopt` refuses it, naming the live driver, and leaves that driver holding it.
///
/// Asked of a run [`until_parked`] has already seen parked. Parked is not a state
/// the run stays in between two reads: the driver re-surfaces an unchanged hold on
/// its own cadence, and the record that journals reads `ACTIVE` until the journal
/// is quiet again. So each reader is asked until it reads the run `PARKED` — a
/// slow runner was seen to land a `runs` read on that record — and what it says
/// then is what is asserted.
pub fn a_parked_run_is_read_as_driven(world: &World, run: &str) {
    let pid = world.run_json(run, "launch.json")["pid"]
        .as_u64()
        .expect("the launch record names the live driver");
    let parked = [(onepipeline::views::PARKED_AFTER_ENV, "1")];
    let with_parked = |args: &[&str]| {
        let mut command = world.cmd(args);
        command.envs(parked);
        world.run_on(command, &args.join(" "))
    };

    let mut reading = Value::Null;
    world.until("`status --json` to read the run parked", |world| {
        reading = parked_reading(world, run, "1");
        reading["liveness"] == "PARKED"
    });
    assert_eq!(reading["word"], "PARKED", "{reading}");
    assert_eq!(reading["driven"], json!(true), "{reading}");
    assert_eq!(reading["ending"], Value::Null, "{reading}");
    assert_eq!(reading["paused"], Value::Null, "{reading}");

    // `onepipeline adopt` rather than `adopt`: a held node's own line may well
    // say `adoption`, which is a node's release policy and not this advice.
    for args in [&["status", run][..], &["runs"][..]] {
        let mut rendered = None;
        world.until(
            &format!("`{}` to read the run parked", args.join(" ")),
            |_| {
                let read = with_parked(args);
                let parked = read.code != 0 || read.stdout.contains("PARKED");
                rendered = Some(read);
                parked
            },
        );
        let rendered = rendered.expect("the wait read the run");
        rendered
            .exited(0)
            .out_has("PARKED")
            .out_has(&format!("driver pid {pid} is alive"))
            .out_has("its journal has been quiet for ")
            .out_has(&format!("onepipeline stop {run}"));
        assert!(
            !rendered.stdout.contains("onepipeline adopt"),
            "a parked run's advice invited an adoption of a live driver:\n{}",
            rendered.stdout
        );
    }

    // Detached, so an adoption this build wrongly accepted returns rather than
    // driving the run to its end inside the journey. A refusal on a re-surfacing
    // record names the run `ACTIVE`, which is no adoption either, so only that one
    // is asked again.
    let mut adopt = None;
    world.until("`adopt` to be refused on the run parked", |_| {
        let read = with_parked(&["adopt", run, "--detach"]);
        let settled = read.code != REFUSED || !read.stderr.contains("(ACTIVE)");
        adopt = Some(read);
        settled
    });
    adopt
        .expect("the wait asked for the adoption")
        .exited(REFUSED)
        .err_has(&format!("still being driven by driver pid {pid} (PARKED)"))
        .err_has(&format!("onepipeline stop {run}"));
    assert!(
        world.events_of(run, "driver-adopted").is_empty(),
        "a refused adoption took the run over anyway"
    );
    assert_eq!(
        world.run_json(run, "launch.json")["pid"],
        json!(pid),
        "the refused adoption rewrote who drives the run"
    );
    assert!(
        !process_ended(u32::try_from(pid).expect("a pid fits")),
        "the refused adoption ended the live driver"
    );
}

/// A watch armed on a run while it read `ACTIVE` does not end `nothing-driving`
/// when the run turns `PARKED`: a live driver going quiet is not the run losing
/// its driver.
///
/// The threshold is a few seconds here rather than one, so the watch can be
/// armed inside it: a reply journals a fresh record, the watch arms, and a read
/// after arming still says `ACTIVE` — quiet only grows between writes, so it was
/// `ACTIVE` when the watch armed too. The watch then outlives the run turning
/// `PARKED` and ends at its own deadline.
pub fn a_watch_armed_active_outlasts_the_run_turning_parked(world: &World, run: &str) {
    const AFTER: &str = "4";
    let watchers = || {
        profile::fs::read_dir(world.run_file(run, "watchers")).map_or(0, |entries| {
            entries
                .filter_map(Result::ok)
                .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "json"))
                .count()
        })
    };
    let before = watchers();
    world
        .run_with_stdin(&["reply", run], r#"{"message": "carry on"}"#)
        .exited(0);
    let mut watch = world.cmd(&[
        "watch",
        run,
        "--until",
        "nothing-driving",
        "--timeout",
        "8",
        "--tick-interval",
        "0",
    ]);
    watch.env(onepipeline::views::PARKED_AFTER_ENV, AFTER);
    let watching = watch
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("the watch starts");
    world.until("the watch to arm", |_| watchers() > before);
    let armed = parked_reading(world, run, AFTER);
    assert_eq!(
        armed["liveness"], "ACTIVE",
        "the run was not ACTIVE when the watch armed, so this proves nothing: {armed}"
    );
    world.until("the run to turn parked under the watch", |world| {
        parked_reading(world, run, AFTER)["liveness"] == "PARKED"
    });

    let output = watching.wait_with_output().expect("the watch exits");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let last: Value = serde_json::from_str(stdout.lines().last().unwrap_or_default())
        .unwrap_or_else(|error| panic!("the watch's last line is not JSON ({error}):\n{stdout}"));
    assert_eq!(
        last["condition"],
        json!("elapsed"),
        "a watch armed on a driven run ended when its driver went quiet: {last}\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(output.status.code(), Some(WATCH_ELAPSED), "{last}");
}

/// One executable written into `directory`, its body POSIX shell, answering with its path.
///
/// A real program, spawned by the binary under test, in this platform's spelling: a
/// `#!/bin/sh` script on Unix, and on Windows a batch file handing the same body to git for
/// Windows' `bash` (see below).
#[cfg(unix)]
pub fn posix_script(directory: &Path, name: &str, body: &str) -> PathBuf {
    let path = directory.join(format!("{name}.sh"));
    onepipeline_testfakes::executable(&path, format!("#!/bin/sh\n{body}\n"));
    path
}

/// One executable written into `directory`, in this platform's spelling.
///
/// Windows starts no `#!` script, so what the `--check` flag names here is a
/// batch file and the POSIX body sits beside it: the batch hands it to the
/// `bash` git for Windows installs, which is the same shell every `just` recipe
/// on this platform already runs through, and the check's arguments (`%*`),
/// stdin, stdout, stderr and exit status all reach it through `cmd` unchanged. One body per check
/// rather than two, so a journey states what its check does once and neither
/// spelling can drift from the other.
///
/// Written with **CRLF**, for the reason `harness::write_hook_script` records:
/// `cmd.exe` seeks by byte offset between commands and the arithmetic assumes
/// two bytes end a line, so an LF batch file is executed from the middles of
/// words.
#[cfg(windows)]
pub fn posix_script(directory: &Path, name: &str, body: &str) -> PathBuf {
    let posix = directory.join(format!("{name}.sh"));
    std::fs::write(&posix, format!("#!/bin/sh\n{body}\n")).expect("the check is written");
    let path = directory.join(format!("{name}.bat"));
    std::fs::write(
        &path,
        format!(
            "@echo off\r\n\"{}\" \"{}\" %*\r\nexit /b %ERRORLEVEL%\r\n",
            bash().display(),
            shell_path(&posix)
        ),
    )
    .expect("the check is written");
    path
}

/// The `bash` this platform's checks are read by, as an absolute path.
///
/// Resolved here rather than left as a bare name in the batch file, so a host
/// without one fails naming what was looked for instead of leaving every check
/// reported as one that could not be run.
#[cfg(windows)]
fn bash() -> PathBuf {
    let on_path = std::env::var_os("PATH").unwrap_or_default();
    let installed = PathBuf::from(
        std::env::var_os("ProgramFiles").unwrap_or_else(|| r"C:\Program Files".into()),
    )
    .join(r"Git\bin");
    std::env::split_paths(&on_path)
        .chain([installed])
        .map(|dir| dir.join("bash.exe"))
        .find(|candidate| candidate.is_file())
        .expect("git for windows installs the bash these checks are written in")
}

/// A path as the shell that reads these bodies spells it.
///
/// The bodies are POSIX on both platforms, and that shell reads `\` as an escape
/// rather than as a separator, so a native path reaches it spelled with the one
/// separator both sides accept.
#[cfg(windows)]
pub fn shell_path(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

/// A path as the shell that reads these bodies spells it.
#[cfg(not(windows))]
pub fn shell_path(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

/// A plan-edit hook that keeps every document it is handed — `edit-hook.<n>.json` under the
/// world's root — and passes every node: a host's hook as far as the engine can tell, for a
/// journey about what that hook is shown.
pub fn recording_edit_hook(world: &World) -> PathBuf {
    let base = shell_path(&world.root.join("edit-hook"));
    posix_script(
        &world.root,
        "recording-edit-hook",
        &format!(
            "n=$(( $(cat '{base}.count' 2>/dev/null || echo 0) + 1 ))\n\
             echo $n > '{base}.count'\n\
             cat > '{base}.'$n'.json'\n\
             exit 0"
        ),
    )
}

/// Every document [`recording_edit_hook`] has been handed, in order.
pub fn edit_hook_offers(world: &World) -> Vec<Value> {
    let count = std::fs::read_to_string(world.root.join("edit-hook.count"))
        .map(|count| count.trim().parse::<usize>().expect("the hook counts"))
        .unwrap_or(0);
    (1..=count)
        .map(|n| {
            let path = world.root.join(format!("edit-hook.{n}.json"));
            serde_json::from_slice(&std::fs::read(&path).expect("the hook kept its stdin"))
                .unwrap_or_else(|error| panic!("{} is not JSON: {error}", path.display()))
        })
        .collect()
}

/// The task body the last offer to [`recording_edit_hook`] naming `node` carried.
pub fn edit_hook_body(world: &World, node: &str) -> String {
    edit_hook_offers(world)
        .iter()
        .rev()
        .find(|offer| offer["node"]["id"] == node)
        .and_then(|offer| offer["task"]["body"].as_str().map(str::to_owned))
        .unwrap_or_else(|| panic!("the hook was never offered {node}:\n{}", world.dump()))
}

/// The task one recorded `oneagentgraph` invocation was handed, in whichever form it came.
///
/// A retained launch hands it over as `--task-file`, which the double reads and records beside
/// the arguments, because the file is gone once its launch is; an inline `--task` is read off
/// the arguments themselves. `None` for an invocation that was handed no task.
pub fn task_handed(call: &Value) -> Option<String> {
    if let Some(task) = call["task"].as_str() {
        return Some(task.to_owned());
    }
    let args = call["args"].as_array()?;
    let at = args.iter().position(|arg| arg == "--task")?;
    args.get(at + 1)?.as_str().map(str::to_owned)
}

/// The task of every `oneagentgraph run` this world's binary issued whose task opens with
/// `opening`, in order: what each such dispatch was given.
pub fn dispatched_tasks(world: &World, opening: &str) -> Vec<String> {
    world
        .invocations()
        .into_iter()
        .filter(|call| call["tool"] == "oneagentgraph")
        .filter_map(|call| task_handed(&call))
        .filter(|task| task.starts_with(opening))
        .collect()
}

/// Human items enabled for this world, through its host-local configuration —
/// which every launch, and so every `kind: human` node's item, reads.
pub fn human_items_on(world: &World) {
    let dir = world.root.join("xdg/onepipeline");
    std::fs::create_dir_all(&dir).expect("the configuration directory");
    std::fs::write(dir.join("config.yaml"), "human_items:\n  enabled: true\n")
        .expect("the configuration");
}

/// A plan whose `approve` is a person's to do and whose `build` waits behind it,
/// with `more` beside them.
pub fn awaiting_approval(world: &World, name: &str, more: Vec<serde_json::Value>) -> String {
    let mut nodes = vec![human("approve", &[]), agent("build", &["approve"])];
    nodes.extend(more);
    world.plan(name, &plan_of(name, nodes))
}

/// Launch `project` attached, and answer once its run has paused on its person
/// with the driver it hands over to waiting on it.
pub fn paused_on_a_person(world: &World, project: &str, run: &str) -> String {
    world.run(&["start", project, "--attach"]).exited(0);
    world.waiting_driver(run);
    run.to_owned()
}

/// Read every planner surface waiting on `run`, as its manager does.
pub fn read_every_surface(world: &World, run: &str) {
    while !world.run(&["next", run]).json()["surface"].is_null() {}
}

/// The id of the item standing for `run`'s `approve`.
pub fn approval_item(world: &World, run: &str) -> String {
    let listed = world.run(&["human-items", "list", "--json", "--all"]);
    listed.exited(0);
    let items: serde_json::Value = serde_json::from_str(&listed.stdout).expect("the items as JSON");
    let key = format!("run:{run}#approve");
    items
        .as_array()
        .expect("a list")
        .iter()
        .find(|item| item["item"]["dedup_key"] == serde_json::json!(key))
        .and_then(|item| item["item"]["id"].as_str())
        .unwrap_or_else(|| panic!("no item stands for {run}'s approve: {items}"))
        .to_owned()
}

/// One `flow run` a journey started: its program launches each project in turn,
/// detached, marking `launched-<N>` after the `N`th and waiting for the journey to
/// open `more-<N>` before going on, then exits `0`.
///
/// Kept in the harness rather than borrowed from `tests/e2e/flow.rs`, so a suite
/// that starts one compiles no flow journeys with it. Unix-only, as those are:
/// the program is a shell script, started in a process group the world owns.
#[cfg(unix)]
pub struct Flowing {
    child: onepipeline_testfakes::profile::process::Child,
    steps: PathBuf,
}

#[cfg(unix)]
impl Flowing {
    pub fn start(world: &World, id: &str, projects: &[&str]) -> Self {
        let steps = world.root.join(format!("flow-steps-{id}"));
        std::fs::create_dir_all(&steps).expect("a steps directory");
        let mut program = Vec::new();
        for (index, project) in projects.iter().enumerate() {
            program.push(format!(
                "\"$ONEPIPELINE_FAKE_CLI_BIN\" start '{project}' --detach >/dev/null || exit 70"
            ));
            program.push(format!(
                "touch '{}'",
                steps.join(format!("launched-{index}")).display()
            ));
            program.push(format!(
                "while [ ! -f '{}' ]; do sleep 0.05; done",
                steps.join(format!("more-{index}")).display()
            ));
        }
        let path = world.root.join(format!("{id}.sh"));
        std::fs::write(&path, program.join("\n") + "\n").expect("the program is written");
        let mut command = world.cmd(&[
            "flow",
            "run",
            "--name",
            id,
            "--",
            "sh",
            path.to_str().expect("a path"),
        ]);
        command
            .env_remove("ONEPIPELINE_RUN_ID")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        let child = world.spawn_owned(&mut command).expect("flow run starts");
        Self { child, steps }
    }

    pub fn reached(&self, world_step: &str) {
        let marked = self.steps.join(world_step);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(120);
        while !marked.is_file() {
            assert!(
                std::time::Instant::now() < deadline,
                "the flow never reached {world_step}"
            );
            onepipeline_testfakes::profile::thread::sleep(std::time::Duration::from_millis(50));
        }
    }

    pub fn open(&self, gate: &str) {
        std::fs::write(self.steps.join(gate), "go").expect("the gate opens");
    }

    pub fn ended(mut self) -> i32 {
        self.child
            .wait()
            .expect("flow run is waited for")
            .code()
            .unwrap_or(-1)
    }
}

/// Whether `claim` is a released record: its driver let the project go, and the record keeps
/// that driver's identity rather than clearing it.
pub(crate) fn let_go(claim: &Value) -> bool {
    claim["record_version"] == 1 && claim["released"] == true && claim["run"].is_string()
}
