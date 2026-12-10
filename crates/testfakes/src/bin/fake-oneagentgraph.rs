//! A real `oneagentgraph` executable, scripted from a directory.
//!
//! It speaks the sibling's command surface — `run`, `history`, `interrupt`,
//! `health` — emits envelope NDJSON on stdout, and records every invocation so a
//! test can assert on what `onepipeline` actually asked for.
//!
//! It stands in for the real `oneagentgraph` so a journey can *state* a scenario
//! — a node that fails its gate, a dispatch held open, a driver that dies —
//! rather than arrange one out of real agent turns. That makes it an oracle, and
//! an oracle is only worth what it refuses: where the real CLI says no, this one
//! says no the same way. `tests/e2e/dispatch.rs` drives the real binary.

use onepipeline_testfakes as fake;
use std::process::ExitCode;

/// The one read of a `--task-file` this invocation makes, from `main`.
static HANDED: std::sync::OnceLock<Option<std::io::Result<String>>> = std::sync::OnceLock::new();

/// A readable document a settlement can be made to *point at* but which nothing
/// should ever read back.
///
/// One recognisable string, in a valid report shape — and in **both** valid
/// report shapes, because two readers open a retained report: a transcript is
/// read out of a two-party member's conversation, and a drafted change request
/// body out of a single-sided member's validated answer. A test asserts the
/// words below reach neither, so a reader that followed the path it was handed
/// fails on them rather than on a missing file.
pub const PLANTED: &str = r#"{"transcript":{"messages":[{"role":"assistant",
    "content":"planted-and-never-read"}]},
    "results":[{"harness":"claude-code","status":"ok","text":"planted-and-never-read",
    "structured":{"body":"planted-and-never-read"},"schema_valid":true}]}"#;

/// What a turn of this double says for itself, live on the stream and again in
/// the report it settles with.
///
/// One constant for both, because a real turn says the same thing twice: a
/// `turn-message` is the words as they are spoken and the retained transcript is
/// the words kept, and a double whose two halves disagreed would be an oracle
/// for a conversation nothing has.
const SAID: &str = "Ran what the task asked for.";

/// The member a node's dispatch runs as, which every record of one names.
const WORKER: &str = "worker";

/// The most a scripted turn may be made to say: twice the bound a payload text
/// field carries, which is past it by any margin a journey needs.
const SAYABLE: usize = 2 * oneagentgraph::event::MAX_PAYLOAD_TEXT_BYTES;

/// The exit code the real CLI answers an invalid configuration with — its own
/// constant, so a double cannot answer a refusal with a code the sibling stopped
/// using.
fn invalid_config() -> ExitCode {
    ExitCode::from(u8::try_from(oneagentgraph::error::EXIT_INVALID_CONFIG).unwrap_or(1))
}

/// The labels one envelope carries, with the conversation its turn belongs to
/// stamped on when `kind` names one and taken off when it does not — the same
/// two directions, under the same name, as the sibling's own `stamp_session`.
///
/// Both halves come from that library rather than from a copy of its rule here:
/// [`EventKind::carries_session`] decides *which* kinds carry the label and
/// [`session_label`] computes the value. The exclusion is the load-bearing half.
/// A consumer renders every labelled envelope that is not a `turn-activity`, a
/// `turn-message` or a `turn-interrupted` as one transcript turn, so a double
/// that stamped a heartbeat would be an oracle for a transcript nothing
/// produces — and a
/// hand-written `"{stream}.{member}"` would keep writing the old value the day
/// that function's sanitising or its length bound moved.
///
/// [`EventKind::carries_session`]: oneagentgraph::event::EventKind::carries_session
/// [`session_label`]: oneagentgraph::event::session_label
fn stamp_session(
    labels: &serde_json::Map<String, serde_json::Value>,
    stream: &str,
    kind: oneagentgraph::event::EventKind,
) -> serde_json::Map<String, serde_json::Value> {
    let mut labels = labels.clone();
    let session = kind
        .carries_session()
        .then(|| labels.get("member").and_then(serde_json::Value::as_str))
        .flatten()
        .and_then(|member| oneagentgraph::event::session_label(stream, member));
    match session {
        Some(session) => labels.insert(
            oneagentgraph::event::SESSION_LABEL.to_string(),
            session.into(),
        ),
        None => labels.remove(oneagentgraph::event::SESSION_LABEL),
    };
    labels
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    // Before the invocation is recorded, because this is not one: it is the
    // process a dispatch left behind, re-entering its own image because a
    // rendezvous is the only clock this suite has that a journey controls. A
    // recorded row here would be an `oneagentgraph` invocation `onepipeline`
    // never made, in the very file journeys count invocations out of.
    if args.first().map(String::as_str) == Some(OUTLIVE) {
        return outlive(&args);
    }
    let dir = fake::script_dir();
    // A task handed over in a file is recorded with the file's text, read now and
    // once: it is a descriptor the launch handed this process alone, with no name
    // left on disk, and where `/dev/fd/N` duplicates rather than reopens it — as
    // on macOS — a second read starts where the first ended.
    let task_file = fake::flag(&args, "--task-file");
    // `task-file.wait` holds a launch *before* it reads its task, its pid in
    // `task-file.arrived`, until `task-file.go`: the window in which a journey
    // ends the launch's driver, so what this launch then reads is whatever that
    // driver's death left it — which must be the whole task.
    if task_file.is_some() && dir.join("task-file.wait").exists() {
        fake::append(
            &dir.join("task-file.arrived"),
            &std::process::id().to_string(),
        );
        fake::wait_for(&dir.join("task-file.go"));
    }
    let handed = task_file.map(std::fs::read_to_string);
    match &handed {
        Some(Ok(task)) => fake::record_with_task(&dir, "oneagentgraph", &args, task),
        _ => fake::record(&dir, "oneagentgraph", &args),
    }
    let _ = HANDED.set(handed);

    match args.first().map(String::as_str) {
        Some("run") => run(&args, &dir),
        Some("history") => history(&args, &dir),
        Some("interrupt") => interrupt(&args, &dir),
        Some("health") => {
            println!("fake-provider: 1 identity bound, 0% utilized");
            ExitCode::SUCCESS
        }
        Some(other) => fake::refuse(&format!("unknown oneagentgraph command '{other}'")),
        None => fake::refuse("oneagentgraph takes a command"),
    }
}

/// The verb this double re-enters itself at to act out a process that outlives
/// the dispatch which started it.
///
/// Not a command the sibling has, and it never reaches this double from
/// `onepipeline`: the only caller is [`outlived_by`], which spawns this image.
const OUTLIVE: &str = "outlive-the-dispatch";

/// Hold the dispatch's own output open after the dispatch is gone.
///
/// What a real host leaves behind. The stream a launcher relays is a pipe, and a
/// pipe reaches its end when every handle that may write to it is closed — not
/// when the process it was given to exits. Anything that inherited it holds it
/// open, and on Windows that is a wider set than the graph's own children: a
/// console process is given a `conhost` and a `.bat` a `cmd`, either of which can
/// outlive what it was started for.
///
/// So this inherits the dispatch's stdout and stderr, waits for the journey to
/// release it, and records that it went — which is what lets a journey state that
/// the node settled *while this was still here* rather than measure how long it
/// took.
fn outlive(args: &[String]) -> ExitCode {
    // Exactly two, and a third is checked for: this double refuses what it was
    // not given a meaning for, the way it refuses a `--label` the sibling
    // reserves, so a journey that spelled an argument it does not take finds out
    // here rather than by watching one be dropped.
    let (Some(go), Some(gone), None) = (args.get(1), args.get(2), args.get(3)) else {
        return fake::refuse("outlive-the-dispatch takes exactly a rendezvous and a marker");
    };
    fake::wait_for(std::path::Path::new(go));
    if let Err(error) = std::fs::write(gone, "gone\n") {
        fake::fail(&format!(
            "the outliving process cannot record that it went: {error}"
        ));
    }
    ExitCode::SUCCESS
}

/// Leave a process behind that holds this dispatch's output open.
///
/// Spawned with this process's own streams inherited — the default, and the
/// whole point — so what it holds is the pipe the launcher is relaying.
fn outlived_by(dir: &std::path::Path, key: &str) {
    let exe = std::env::current_exe().unwrap_or_else(|error| {
        fake::fail(&format!("this double cannot find its own image: {error}"))
    });
    let spawned = std::process::Command::new(exe)
        .arg(OUTLIVE)
        .arg(dir.join(format!("{key}.outlived-by.go")))
        .arg(dir.join(format!("{key}.outlived-by.gone")))
        .spawn();
    if let Err(error) = spawned {
        // Fatal, and deliberately: a journey that asked for an outliving process
        // and got none proves the opposite of what it says — that a node settled
        // while nothing was holding its stream.
        fake::fail(&format!(
            "this double cannot leave a process behind: {error}"
        ));
    }
}

/// Where this double keeps which graph document each of its runs was launched
/// with, so a later process of it can answer for that run.
fn graph_runs(dir: &std::path::Path) -> std::path::PathBuf {
    dir.join("graph-runs.jsonl")
}

/// One line of that file: a run this double started, and the document it ran.
///
/// The run is the sibling's own id type, parsed as the line is read, so a
/// persisted id that is not one the sibling mints never becomes a run to
/// answer for.
#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct LaunchedRun {
    run: oneagentgraph::run::RunId,
    graph: String,
}

/// Every run this double has started, or nothing when it has started none.
///
/// The file is this double's own, so a line it cannot read is a defect of the
/// double rather than a run to pass over: it fails the process naming the line.
fn launched_runs(dir: &std::path::Path) -> Vec<LaunchedRun> {
    let text = match std::fs::read_to_string(graph_runs(dir)) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Vec::new(),
        Err(error) => fake::fail(&format!("cannot read this double's launched runs: {error}")),
    };
    text.lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| {
            serde_json::from_str(line).unwrap_or_else(|error| {
                fake::fail(&format!("a launched-run line is not one: {error}: {line}"))
            })
        })
        .collect()
}

/// `oneagentgraph history show RUN`
///
/// The one record a launcher reads back off the sibling: the run's own
/// `record.json`, printed as the sibling's [`Record`](oneagentgraph::run::Record)
/// type serialises it, with `declared_members` naming every member of the graph
/// document the run was launched with — read through the sibling's own config
/// types, as [`fake::scheduled_member`] reads it, so the members this double
/// says a run has are the members its document declares rather than a copy kept
/// here. A run this double never started is refused the way the real verb
/// refuses one it has no record of.
fn history(args: &[String], dir: &std::path::Path) -> ExitCode {
    if args.get(1).map(String::as_str) != Some("show") {
        return fake::refuse("this double answers `history show RUN` and no other history");
    }
    let run = match fake::required(args, 2, "RUN") {
        Ok(run) => run,
        Err(refusal) => return refusal,
    };
    if args.len() > 3 {
        return fake::refuse(&format!(
            "`history show RUN` takes one run and nothing after it: {:?}",
            &args[3..]
        ));
    }
    // The sibling's own rule: an id it would not have minted names no run.
    let run_id = match oneagentgraph::run::RunId::parse(&run) {
        Ok(run_id) => run_id,
        Err(error) => {
            eprintln!("oneagentgraph: {error}");
            return invalid_config();
        }
    };
    let Some(graph) = launched_runs(dir)
        .into_iter()
        .find(|launched| launched.run == run_id)
        .map(|launched| launched.graph)
    else {
        eprintln!("oneagentgraph: no run {run:?} under this double's state");
        return invalid_config();
    };
    let declared = fake::declared_members(&graph).unwrap_or_else(|why| fake::fail(&why));
    let record = oneagentgraph::run::Record {
        schema_version: oneagentgraph::run::RECORD_SCHEMA_VERSION,
        run_id,
        graph: graph.clone(),
        name: std::path::Path::new(&graph)
            .file_stem()
            .map(|stem| stem.to_string_lossy().into_owned())
            .unwrap_or_default(),
        started_ms: 0,
        finished_ms: None,
        exit_code: None,
        members: std::collections::BTreeMap::new(),
        declared_members: declared,
        refs: Vec::new(),
        events_path: String::new(),
    };
    let rendered = serde_json::to_string_pretty(&record)
        .unwrap_or_else(|error| fake::fail(&format!("the run record serialises: {error}")));
    println!("{rendered}");
    ExitCode::SUCCESS
}

/// The exit code the real CLI answers "no controllable turn in flight" with —
/// its own constant, because that code is a *fact* rather than a failure and is
/// what this crate's `auto` fall-through and `live` refusal are both built on.
fn no_controllable_turn() -> ExitCode {
    ExitCode::from(u8::try_from(oneagentgraph::error::EXIT_NO_CONTROLLABLE_TURN).unwrap_or(1))
}

/// Where a dispatch records that it has a turn an `interrupt` can reach.
///
/// Keyed by the *graph run's* id, because that is the only handle `interrupt`
/// is given, and holding the member beside it so an interrupt naming another
/// member of the same run finds no turn — which is the answer the real verb
/// gives.
fn turn_record(dir: &std::path::Path, run: &str) -> std::path::PathBuf {
    dir.join("turns").join(fake::segment(run))
}

/// `oneagentgraph interrupt RUN MEMBER [--input TEXT]`
///
/// Its three answers are the real verb's, and each is scripted by the state a
/// held dispatch left behind rather than by a file the test writes: a run with a
/// turn open takes the redirection and exits 0, and one with none — never
/// opened, closed at settlement, or opened by another member — exits
/// [`EXIT_NO_CONTROLLABLE_TURN`] with the reason. Both publish the
/// `turn-interrupted` envelope, because the real verb publishes it either way.
///
/// [`EXIT_NO_CONTROLLABLE_TURN`]: oneagentgraph::error::EXIT_NO_CONTROLLABLE_TURN
fn interrupt(args: &[String], dir: &std::path::Path) -> ExitCode {
    let run = match fake::required(args, 1, "RUN") {
        Ok(run) => run,
        Err(refusal) => return refusal,
    };
    let member = match fake::required(args, 2, "MEMBER") {
        Ok(member) => member,
        Err(refusal) => return refusal,
    };
    // The sibling's own rule, through the sibling's own predicate: the member
    // becomes a path there, so a name that is not one is refused before
    // anything is addressed.
    if !oneagentgraph::config::is_member_name(&member) {
        eprintln!("oneagentgraph: member {member:?} would name a path outside the run");
        return invalid_config();
    }
    let input = fake::flag(args, "--input");
    // A blank redirection stops the turn and says nothing, which is `cancel`
    // spelled the long way round — the real verb refuses it rather than
    // delivering it.
    if input.as_deref().is_some_and(|text| text.trim().is_empty()) {
        eprintln!("oneagentgraph: --input: a redirection with no words in it says nothing");
        return invalid_config();
    }

    // A lever that broke: the delivery was attempted and failed, which the real
    // verb reports on stderr with the member-failed code rather than with the
    // "no turn" one. The distinction is the whole reason that code exists.
    if dir.join("interrupt.fail").exists() {
        eprintln!(
            "oneagentgraph: {run}: could not interrupt member {member}: the control socket refused"
        );
        return ExitCode::from(u8::try_from(oneagentgraph::error::EXIT_MEMBER_FAILED).unwrap_or(1));
    }

    let open = std::fs::read_to_string(turn_record(dir, &run))
        .ok()
        .and_then(|held| serde_json::from_str::<serde_json::Value>(&held).ok());
    let holding = open
        .as_ref()
        .filter(|held| held["member"] == serde_json::Value::String(member.clone()))
        .and_then(|held| held["key"].as_str().map(str::to_string));

    let reason = match &holding {
        Some(key) => {
            // What the running turn was told to do instead. The dispatch reads
            // it back when it is released, which is what makes a delivered
            // redirection change what the worker did rather than only what the
            // ledger says.
            if let Some(text) = &input {
                fake::append(&dir.join(format!("{key}.redirect")), text);
            }
            None
        }
        None => Some(
            "this member opened no controllable turn: its run is not listening, or the turn \
             has already ended"
                .to_string(),
        ),
    };

    // A line from a build whose envelope shape this one cannot read, emitted
    // *before* the good one, so a reader that stopped at it would lose the
    // answer that follows.
    if dir.join("interrupt.unreadable").exists() {
        println!("{{\"from\":\"a newer oneagentgraph\"}}");
    }
    // The verb's own stream — an envelope's `stream` is a unique id per producing
    // process, and this process is the one producing it — which is also half of
    // the conversation the interrupted turn belongs to.
    let stream = format!("{run}-interrupt-{}", std::process::id());
    let labels = serde_json::Map::from_iter([
        ("run_id".to_string(), serde_json::Value::from(run.clone())),
        (
            "member".to_string(),
            serde_json::Value::from(member.clone()),
        ),
    ]);
    println!(
        "{}",
        serde_json::json!({
            "v": 1,
            "ts": fake::now(),
            "stream": stream,
            "seq": 0,
            "source": "agentgraph",
            "kind": oneagentgraph::event::EventKind::TurnInterrupted.as_str(),
            "labels": stamp_session(
                &labels,
                &stream,
                oneagentgraph::event::EventKind::TurnInterrupted,
            ),
            "payload": {
                "member": member,
                "delivered": reason.is_none(),
                "input_bytes": input.as_ref().map_or(0, String::len),
                "reason": reason,
            },
        })
    );
    if reason.is_some() {
        return no_controllable_turn();
    }
    ExitCode::SUCCESS
}

/// The task a `run` names, read the way the real CLI reads it.
///
/// Which flag carries it is the sibling's own parser's answer, not a copy kept
/// here. The two refusals after it — both flags, and a file that cannot be read —
/// are the sibling's `requested_task`, which its binary keeps private, so they are
/// spelled here in its words and exit code, and
/// `dispatch::the_oneagentgraph_double_refuses_a_task_as_the_released_sibling_does`
/// holds them to the released binary's. Neither flag is refused too, more strictly
/// than the sibling, which answers that only where a member carries no task of its
/// own: every launch this crate makes hands one, so a launch that stopped is a
/// regression this double reports rather than a graph it runs.
fn requested_task(args: &[String]) -> Result<String, ExitCode> {
    use clap::Parser as _;
    let argv = std::iter::once("oneagentgraph".to_owned()).chain(args.iter().cloned());
    let run = match oneagentgraph::cli::Cli::try_parse_from(argv) {
        Ok(oneagentgraph::cli::Cli {
            command: oneagentgraph::cli::Command::Run(run),
        }) => run,
        Ok(other) => return Err(fake::refuse(&format!("not a run: {other:?}"))),
        Err(error) => return Err(fake::refuse(&error.to_string())),
    };
    let refused = |message: String| {
        eprintln!("oneagentgraph: invalid config: {message}");
        invalid_config()
    };
    match (run.task, run.task_file) {
        (Some(_), Some(_)) => Err(refused(
            "--task and --task-file both name the task; give exactly one".into(),
        )),
        (Some(task), None) => Ok(task),
        // The read `main` made, and not a second one: see there.
        (None, Some(path)) => match HANDED.get() {
            Some(Some(Ok(task))) => Ok(task.clone()),
            Some(Some(Err(error))) => Err(refused(format!(
                "cannot read --task-file {}: {error}",
                path.display()
            ))),
            _ => Err(fake::refuse("main read no --task-file")),
        },
        (None, None) => Err(fake::refuse(
            "oneagentgraph run was handed no task: --task or --task-file",
        )),
    }
}

/// `oneagentgraph run GRAPH (--task T | --task-file PATH) --output json [--label k=v]...`
fn run(args: &[String], dir: &std::path::Path) -> ExitCode {
    let graph = match fake::required(args, 1, "GRAPH") {
        Ok(graph) => graph,
        Err(refusal) => return refusal,
    };
    // A task and the JSON output are required here, the first more strictly than
    // the sibling requires it (see `requested_task`): every launch this crate makes
    // sends both, so one that stopped would otherwise go unnoticed here.
    let task = match requested_task(args) {
        Ok(task) => task,
        Err(refusal) => return refusal,
    };
    if fake::flag(args, "--output").as_deref() != Some("json") {
        return fake::refuse("oneagentgraph run requires --output json");
    }
    // Every `--label` goes through the sibling's *own* parser, so this double
    // refuses exactly what the real CLI refuses — a key it stamps itself, one
    // that is not `k=v`, one that is not an identifier — and cannot drift from
    // it. A double that accepted a label the sibling reserves was the weak
    // oracle that let every dispatch be refused while this suite stayed green.
    for label in fake::flags(args, "--label") {
        if let Err(refusal) = oneagentgraph::run::parse_label(&label) {
            eprintln!("oneagentgraph: {refusal}");
            return invalid_config();
        }
    }

    // Held before it either refuses or starts, until the journey writes
    // `run.go`: what the launching process does next — the driver that started
    // this graph claiming its run, or giving up on it — happens only once the
    // journey has put whatever is waiting on that driver where it wants it.
    if dir.join("run.hold").exists() {
        fake::wait_for_any(&[dir.join("run.go")]);
    }

    // A refusal a launcher cannot catch by glancing: the real CLI validates
    // before it announces itself, and how long that takes is the host's
    // business — a config fetched over the network, a loaded machine. Scripted
    // in milliseconds so a journey can put one past any window a launcher might
    // have waited instead of waiting for an answer.
    if let Some(delay) = fake::node_script(dir, "run", "refuse-after") {
        let Ok(millis) = delay.trim().parse::<u64>() else {
            fake::fail(&format!(
                "run.refuse-after holds {delay:?}, which is not a number of milliseconds"
            ));
        };
        std::thread::sleep(std::time::Duration::from_millis(millis));
        eprintln!("oneagentgraph: invalid config: the graph names a member that does not exist");
        return invalid_config();
    }

    // A graph that neither announces itself nor exits — the third answer, and
    // the only one a launcher cannot wait out. The rendezvous is bounded by the
    // double's own timeout, so a launcher that failed to end this process leaves
    // a test failing on that rather than a stray one behind.
    if dir.join("run.hang").exists() {
        fake::wait_for(&dir.join("run.go"));
    }
    // The same hold, met: `run.rendezvous` stops a launch before it announces
    // itself and tells the journey it has — which the invocation recorded above,
    // written before this point, cannot. `fake::meet` says how.
    if let Some(address) = fake::node_script(dir, "run", "rendezvous") {
        fake::meet(&address);
    }

    // A graph that finishes before it announces anything: it did what it was
    // given, so the launch succeeded even though nothing is driving anything
    // afterwards.
    if dir.join("run.exit-quietly").exists() {
        return ExitCode::SUCCESS;
    }

    // Which document this run was launched with, for the `history show` a later
    // process of this double answers about it.
    fake::append(
        &graph_runs(dir),
        &serde_json::to_string(&LaunchedRun {
            run: oneagentgraph::run::RunId::parse(&graph_run())
                .unwrap_or_else(|error| fake::fail(&format!("this double's run id: {error}"))),
            graph: graph.clone(),
        })
        .unwrap_or_else(|error| fake::fail(&format!("a launched run serialises: {error}"))),
    );

    // The dag-scope graph is the run's *observer*: its monitor member watches
    // and changes nothing, because `onepipeline start` drives the run itself.
    if graph.contains("dag-scope") {
        // Announced before any work, as the real CLI announces a run. This is
        // the line the launcher's startup handshake waits for; a double that
        // stayed silent until it settled would make every launch wait out the
        // whole run. A node's dispatch is not waited on that way, and scripting
        // one to produce *nothing* is a scenario this suite needs, so the
        // announcement belongs to the launched graph rather than to every run.
        announce(args, &graph);
        // What this observer's own environment holds, where a journey asks: the
        // dispatch-env hook's additions are a node dispatch's alone, and this
        // launch is the one process the engine starts that is not one.
        fake::report_env(dir, "dispatch", "observer");
        // A member of the observer dying — the pacemaker, every interval, on an
        // identity that ran and produced nothing usable — said the way the real
        // graph says it: a `member-died` on this stream, and the graph going on
        // watching. Scripted `observer.died-as` on `<key>.died-as`'s grammar,
        // with `observer.refused` on `<key>.refused`'s naming what its chain
        // stepped past first. The member is the one the graph this double was
        // launched with declares on a schedule, read off that document; it is
        // single-sided, and publishes no invocation, exactly as the real one
        // does not.
        if let Some(script) = fake::node_script(dir, "observer", "died-as") {
            let pacemaker = fake::scheduled_member(&graph).unwrap_or_else(|why| fake::fail(&why));
            let mut labels = stamped(args);
            labels.insert("member".to_string(), pacemaker.into());
            if let Some(refused) = fake::node_script(dir, "observer", "refused") {
                refuse_candidates_under(&labels, &refused);
            }
            let exhausted = fake::node_script(dir, "observer", "exhausted");
            if publish_deaths(&labels, &script, exhausted.as_deref()).is_none() {
                fake::fail("an `observer.died-as` script names no death at all");
            }
        }
        let watched = fake::observe(dir);
        if watched != ExitCode::SUCCESS {
            return watched;
        }
        // The member's other side, where a journey asks for one: a `kind:
        // onejudge` monitor is supervised, and what supervises it is the command
        // provider its graph names.
        return fake::supervise(dir, &graph);
    }

    let node = fake::label(args, "onepipeline.node").unwrap_or_else(|| "unknown".into());
    let step = fake::label(args, "onepipeline.step");
    let persona = fake::label(args, "onepipeline.persona");
    // A node dispatches under more than one persona — its own worker, and the
    // `pr-author` that drafts its change request — so a script may name either
    // the persona or the node/step it applies to.
    let key = match (&step, &persona) {
        (_, Some(persona)) if dir.join(format!("{node}.{persona}.fail")).exists() => {
            format!("{node}.{persona}")
        }
        (Some(step), _) => format!("{node}.{step}"),
        (None, _) => node.clone(),
    };

    // A review comment's reply drafting is a drafter and nothing else: it runs in a
    // scratch directory that is no worktree, so none of the node's own scripts —
    // its work, its commits, its publication — are this dispatch's. Scripted under
    // `review-reply.*` alone: `review-reply.wait` holds it until `review-reply.go`,
    // `review-reply.fail` fails it with that exit code, and its answer is
    // `review-reply.result` or one composed from its task (see [`fake::replied_answer`]),
    // after `review-reply.refused-first` where scripted, or none at all under
    // `review-reply.unanswered`.
    if persona.as_deref() == Some("review-reply") {
        if dir.join("review-reply.wait").exists() {
            fake::wait_for(&dir.join("review-reply.go"));
        }
        if let Some(code) = fake::node_script(dir, "review-reply", "fail") {
            let Ok(code) = code.parse::<u8>() else {
                fake::fail(&format!(
                    "review-reply.fail holds {code:?}, which is not an exit code"
                ));
            };
            eprintln!("the reply drafter could not draft");
            return ExitCode::from(code);
        }
        emit(
            args,
            dir,
            &format!("{node}.review-reply"),
            &node,
            None,
            &task,
            None,
        );
        return ExitCode::SUCCESS;
    }

    // The scratch directory the engine promised this dispatch, taken as the
    // dispatch itself takes it: out of its own environment, and before any
    // scripted behaviour, so a dispatch scripted to produce nothing uses it too.
    use_the_scratch_dir(&key);
    // What this dispatch's own environment holds, where a journey asks
    // (`dispatch.report-env`), under the key its scripts go by — so a journey
    // about the dispatch-env hook reads the child's environment off the child.
    fake::report_env(dir, "dispatch", &key);
    // Which tree a drafting dispatch was handed, where a journey asks
    // (`pr-author.records-tree`): the commit its directory has checked out and
    // whether that checkout is detached. Read while the dispatch runs, because a
    // drafter landing a branch out of band is given a worktree that is removed the
    // moment it returns — so afterwards there is nothing left to look at.
    if persona.as_deref() == Some("pr-author") && dir.join("pr-author.records-tree").exists() {
        record_tree(args, dir);
    }
    // A drafter still mid-turn when the landing is interrupted (`pr-author.holds`):
    // it has recorded its tree — the journey's sign the turn is in flight — and
    // then holds until the journey releases `pr-author.go`, bounded as every hold
    // is so a landing that failed to end leaves a failing test, not a process.
    if persona.as_deref() == Some("pr-author") && dir.join("pr-author.holds").exists() {
        fake::wait_for(&dir.join("pr-author.go"));
    }
    // A drafter that leaves behind something its worktree's owner cannot remove:
    // a directory it made unwritable, with a file in it (`pr-author.leaves-unremovable`).
    // What a journey needs to see how a landing reports a worktree it could not take
    // back out of the checkout — the one failure its cleanup can meet.
    #[cfg(unix)]
    if persona.as_deref() == Some("pr-author") && dir.join("pr-author.leaves-unremovable").exists()
    {
        leave_unremovable(args);
    }

    // A dispatch scripted to produce *nothing* produces nothing at all — not
    // even the announcement a turn opens with. That is the whole case boundary
    // retry exists for, and a double that spoke first would turn every one of
    // those scenarios into an attempt that answered.
    let silent = dir.join(format!("{key}.silent")).exists();

    // `<key>.turn-open` announces the member and its turn *before* the work,
    // as the real sibling announces one, and leaves the turn addressable for as
    // long as the dispatch runs — which is what a live `context` delivery
    // reaches. A plain hold is the other scenario and stays the default: a
    // dispatch that has started and recorded nothing yet, which is what the
    // stall watch and the `UNDRIVEN` node row are about.
    if !silent && dir.join(format!("{key}.turn-open")).exists() {
        open_turn(args, dir, &key, &node, step.as_deref());
    }

    // Hold the dispatch open until the test releases it, so an edit, a stall
    // watch, or a driver death can happen while a node is genuinely in flight.
    //
    // `<key>.stops-when-interrupted` is a worker that *takes* the ask: a
    // redirection delivered into its open turn ends the hold exactly as the
    // test's own release would, so the dispatch stops on its own and nothing
    // has to reap it. Without it every held dispatch ignores an interrupt,
    // which is the other scenario — and a suite that could only script that
    // one cannot tell a turn that stopped politely from one that was killed.
    //
    // `<key>.ignores-the-ask` is the worker at the other extreme: it keeps the
    // hold through a `SIGTERM`, which is what a wedged dispatch looks like to
    // the teardown aimed at it — signalled, and still there. A suite without one
    // cannot tell a stop that ended a tree from one that only signalled it,
    // because every other dispatch here goes on the first ask.
    if dir.join(format!("{key}.ignores-the-ask")).exists() {
        fake::ignore_the_polite_ask();
    }
    // Held until the number of dispatches `<key>.concurrent` names are all
    // inside their own, which is how "these ran at the same time" is observed
    // rather than inferred: a hold released from outside proves only that one
    // dispatch was somewhere.
    if let Some(parties) = fake::node_script(dir, &key, "concurrent") {
        let parties = parties
            .trim()
            .parse::<std::num::NonZeroUsize>()
            .unwrap_or_else(|error| {
                fake::fail(&format!("{key}.concurrent is not a party count: {error}"))
            });
        fake::barrier(&dir.join("concurrent.arrived"), &key, parties);
    }
    // `<key>.rendezvous` is the other kind of hold: a two-way handshake with the
    // test rather than a file it will write, so the test learns that this
    // dispatch is inside its hold — and which dispatch — without a clock on
    // either side. `fake::meet` says how.
    if let Some(address) = fake::node_script(dir, &key, "rendezvous") {
        fake::meet(&address);
    }
    // `<key>.stops-its-run` has this dispatch stop the run it belongs to, from
    // inside it, as an agent of the run running the engine's own `stop` would.
    // Started and not waited for: the stop ends this dispatch. Its pid is in
    // `<key>.stopper.pid` and what it said in `<key>.stopper.out`.
    if dir.join(format!("{key}.stops-its-run")).exists() {
        fake::stop_own_run(&dir.join(format!("{key}.stopper")));
    }
    // `<key>.reads-status` has this dispatch read its own run's reading while it runs, as a
    // worker told to ask which of its dependencies changed would: the real
    // `onepipeline status "$ONEPIPELINE_RUN_ID" --json`, one line appended to
    // `<key>.status-reads` per dispatch.
    if dir.join(format!("{key}.reads-status")).exists() {
        fake::read_own_status(&dir.join(format!("{key}.status-reads")));
    }
    if dir.join(format!("{key}.wait")).exists() {
        let go = dir.join(format!("{key}.go"));
        let until = if dir.join(format!("{key}.stops-when-interrupted")).exists() {
            vec![go, dir.join(format!("{key}.redirect"))]
        } else {
            vec![go]
        };
        hold(args, dir, &key, &node, step.as_deref(), &until);
        // What the dispatch goes on to work on once released, and who it is:
        // recorded before anything is written to a stream a dead driver may have
        // left closed, so a journey that ended that driver reads this launch
        // acting on its task *after* the driver was gone, and can wait for this
        // process to end.
        fake::record_with_task(
            dir,
            "oneagentgraph-released",
            &[std::process::id().to_string(), key.clone()],
            &task,
        );
    }
    // Whatever an `interrupt` delivered while the turn was held. Read after the
    // hold, because that is when the running turn would have acted on it.
    let redirected = fake::node_script(dir, &key, "redirect");
    close_turn(dir);

    // A dispatch that never opened a turn and then died for a reason that is not
    // its verdict on its task: its identities refused it one after another and
    // none of them ran, which is what a run root deleted underneath a live
    // dispatch leaves behind. The refusals go on the record and the turn never
    // does, so what the crate under test meets is a dispatch that spoke, produced
    // no turn, and left no branch.
    if silent {
        if let Some(reason) = fake::node_script(dir, &key, "died") {
            if let Some(script) = fake::node_script(dir, &key, "refused") {
                refuse_candidates(args, &node, step.as_deref(), &script);
            }
            return died(&reason);
        }
    }

    // A dispatch that produces nothing and fails is the case boundary retry
    // exists for: the failure carries no work to lose.
    if silent {
        let attempts = dir.join(format!("{key}.attempts"));
        fake::append(&attempts, "attempt");
        let so_far = std::fs::read_to_string(&attempts)
            .unwrap_or_default()
            .lines()
            .count();
        // A scripted count that is not a count is a test that means something
        // other than what it says: read leniently it becomes "never recovers",
        // so the scenario written to prove recovery would prove the opposite.
        let recover_after: usize = match fake::node_script(dir, &key, "recover-after") {
            None => usize::MAX,
            Some(text) => match text.trim().parse() {
                Ok(after) => after,
                Err(_) => fake::fail(&format!(
                    "{key}.recover-after holds {text:?}, which is not an attempt count"
                )),
            },
        };
        if so_far < recover_after {
            eprintln!("provider refused before the first turn");
            return ExitCode::from(1);
        }
    }

    // A turn that takes a known time, so a journey about *how long* a dispatch
    // spent working has a duration to measure against. `<key>.takes` holds it in
    // milliseconds; slept before the turn's records, so the turn's own stamps
    // close after it as a real turn's do.
    if let Some(takes) = fake::node_script(dir, &key, "takes") {
        let Ok(millis) = takes.parse::<u64>() else {
            fake::fail(&format!(
                "{key}.takes holds {takes:?}, which is not a number of milliseconds"
            ));
        };
        std::thread::sleep(std::time::Duration::from_millis(millis));
    }

    // A line from a build whose envelope shape this one cannot read. It is
    // emitted *before* the good one, so a reader that stopped at it would lose
    // the turn that follows.
    if dir.join(format!("{key}.unreadable")).exists() {
        println!("{{\"from\":\"a newer oneagentgraph\"}}");
    }
    emit(
        args,
        dir,
        &key,
        &node,
        step.as_deref(),
        &task,
        redirected.as_deref(),
    );

    // A redirection the running turn took changes what it *did*, not only what
    // it said: the work it leaves in the workspace is the redirection's, under a
    // name a journey can look for. This is the whole difference between a note
    // that was accepted and one that landed.
    if let Some(text) = &redirected {
        write_work(args, &format!("{}-redirected", fake::segment(&key)), text);
    }

    // A dispatch that changed nothing is a branch with nothing to publish, so a
    // journey that means to reach a real publication says what its worker wrote.
    // Scripted rather than always: every other journey here is about the
    // dispatch, and a file appearing in the workspace would be a change nobody
    // asked for.
    // Before the work below, so the two do not collide: this one leaves the
    // worktree back on the session's own branch, and what the dispatch writes
    // there is published exactly as it always is.
    if let Some(branch) = fake::node_script(dir, &key, "side-branch") {
        commit_on_a_branch_of_its_own(args, &branch);
    }

    // A worker handed a merge that is all it is there to conclude — a stack base's,
    // which is not the node's own branch — concludes it with `<key>.resolves-merge`
    // and writes nothing else there. Scripted `<key>.merges-only`; a dispatch whose
    // worktree holds no merge in progress is untouched by it and does its work.
    if dir.join(format!("{key}.merges-only")).exists() && merging(args) {
        if let Some(body) = fake::node_script(dir, &key, "resolves-merge") {
            resolve_merge(args, &body);
        }
        return ExitCode::SUCCESS;
    }

    if let Some(file) = fake::node_script(dir, &key, "requires-file") {
        let Some(workspace) = fake::flag(args, "--dir") else {
            fake::fail("checking a dependency file requires --dir");
        };
        if !std::path::Path::new(&workspace).join(file.trim()).is_file() {
            fake::fail(&format!(
                "dependency file {} is missing before worker writes",
                file.trim()
            ));
        }
    }

    // `<key>.work-file`, where present, names the file the work is written to in
    // place of `<key>.md` — a stem, `.md` added — so two nodes can write one path
    // and conflict where their branches meet.
    if let Some(body) = fake::node_script(dir, &key, "work") {
        // `<key>.work-at` names where, relative to the workspace, the work is written:
        // a directory an export carries, say. Absent, it is the root file above.
        match fake::node_script(dir, &key, "work-at") {
            Some(at) => write_work_at(args, at.trim(), &body),
            None => {
                let name = fake::node_script(dir, &key, "work-file")
                    .map(|stem| {
                        let stem = stem.trim().to_owned();
                        // A stem and nothing more: a separator or a parent reference would
                        // write outside the worktree the dispatch was handed.
                        if stem.is_empty() || stem.contains(['/', '\\']) || stem.contains("..") {
                            fake::fail(&format!(
                                "{key}.work-file holds {stem:?}, which is not a file stem"
                            ));
                        }
                        stem
                    })
                    .unwrap_or_else(|| fake::segment(&key));
                write_work(args, &name, &body);
            }
        }
    }

    // A worker that commits what it wrote itself, under the message scripted as
    // `<key>.commit-saying`: the subject an export screens with the files.
    if let Some(message) = fake::node_script(dir, &key, "commit-saying") {
        commit_saying(args, message.trim());
    }

    // A worker that leaves a process of its own working inside its worktree when
    // its turn ends — a build watcher, a server it forgot — which is exactly what
    // `onevcs` refuses to close a session over. Scripted `<key>.lingers` holding
    // how many seconds the process lives; its pid is written to `<key>.lingering`
    // beside the scripts, so the journey that asked for it can end it.
    if let Some(seconds) = fake::node_script(dir, &key, "lingers") {
        linger_in_the_worktree(args, dir, &key, &seconds);
    }

    // A worker that concludes the merge its session opened with: every path git
    // left unmerged is written with the scripted body, staged, and the merge
    // committed — a merge commit on top of the branch whose second parent is the
    // base, which is what the engine's merge-resolution criterion asks for.
    // Scripted `<key>.resolves-merge` holding that body; a session that opened
    // on a clean tree has no merge to conclude and is left as it is, so one
    // script serves a node whose first attempt opens clean and whose re-dispatch
    // is handed the conflict.
    if let Some(body) = fake::node_script(dir, &key, "resolves-merge") {
        resolve_merge(args, &body);
    }

    // A worker that commits its work and lands it on the base **itself**, with
    // git rather than through the sibling — so the session's branch is left
    // level with a base that already carries what this dispatch committed. The
    // third of the three situations a level branch can be in, and the one an
    // ahead-count alone reads as an empty branch. Scripted `<key>.lands-on-base`
    // holding the base branch's name, for the reason `<key>.publishes` is: it is
    // the *agent's* behaviour.
    if let Some(base) = fake::node_script(dir, &key, "lands-on-base") {
        commit_and_land_on_base(args, &fake::segment(&key), base.trim());
    }

    // A worker that brings its branch up to a base that moved under it and
    // commits nothing: `HEAD` moves onto a commit the base already had, which is
    // the shape a read that took movement for a commit mistook for the case
    // above. Scripted `<key>.catches-up-with-base` holding the base branch's
    // name.
    if let Some(base) = fake::node_script(dir, &key, "catches-up-with-base") {
        catch_up_with_base(args, base.trim());
    }

    // A worker that merges a base that moved under it, in a merge commit of its own
    // even where a fast-forward would do: the shape that brings whatever the base
    // removed since the session was cut into the branch as the merge's own removal.
    // Scripted `<key>.merges-base` holding the base branch's name.
    if let Some(base) = fake::node_script(dir, &key, "merges-base") {
        merge_base(args, base.trim());
    }

    // The same, except that every dispatch writes something the one before it
    // did not. A journey about *re-dispatching* needs that: `<key>.work` writing
    // one fixed body leaves a continued branch with nothing to commit, which is a
    // different thing for the engine than a worker that produced a new tree.
    if let Some(body) = fake::node_script(dir, &key, "work-anew") {
        let nth = fake::count(dir, &format!("{key}.work-anew"));
        write_work(
            args,
            &fake::segment(&key),
            &format!("{body}\ndispatch {nth}\n"),
        );
    }

    // A worker that stops and puts a question to its manager, which is what the
    // operator's `ask-manager` wrapper is for. Scripted here because it is the
    // *agent's* behaviour, and an agent is what this program stands in for: every
    // other journey is about the dispatch, and a question nobody asked would be a
    // surface the planner never had a reason to get.
    if let Some(question) = fake::node_script(dir, &key, "asks") {
        fake::ask_manager(&question);
    }

    // Records on the session's own stream that no producer writes. Scripted here
    // because a stream is what the dispatch's session is being followed through,
    // and a record a reader cannot act on arrives the same way every other one
    // does.
    if let Some(script) = fake::node_script(dir, &key, "session-records") {
        session_records(args, &script);
    }

    // A worker that publishes its own branch before it is finished with. This is
    // the incident: an agent that ran `onevcs publish` in its final turn opened
    // a change request the engine's own publication step never ran, and then
    // failed its judge. Scripted here because it is the *agent's* behaviour, and
    // an agent is what this program stands in for.
    if let Some(title) = fake::node_script(dir, &key, "publishes") {
        publish_session(args, &title);
    }

    // A worker that opens its session's change request as a **draft** while its
    // work is still being made — the shape `onevcs publish --draft` exists for —
    // and, scripted beside it, starts the description. Scripted here for the
    // reason `<key>.publishes` is: it is the agent's behaviour, and the closeout
    // under test is what finishes the change request such a worker leaves.
    // `<key>.drafts` is the title; `<key>.drafts-body`, where present, the body.
    // The **worker's** behaviour and nobody else's: the drafting dispatch runs
    // under the same node key, and a drafter that published would be the
    // closeout under test doing its own work twice.
    if persona.as_deref() != Some("pr-author") {
        if let Some(title) = fake::node_script(dir, &key, "drafts") {
            draft_session(args, &title, fake::node_script(dir, &key, "drafts-body"));
        }
    }

    // Every candidate this dispatch's identity chains stepped past, published
    // one per candidate exactly as the real CLI publishes them. Scripted
    // `<key>.refused`, one `ROLE TURN IDENTITY REASON` per line, with `-` for
    // the role and the turn of a single-sided member — which has one chain, so
    // there is neither a side nor a per-side turn to attribute it to.
    if let Some(script) = fake::node_script(dir, &key, "refused") {
        refuse_candidates(args, &node, step.as_deref(), &script);
    }

    // Left running as this dispatch exits, holding the output it was given. Last,
    // so everything above has already been said down the stream it holds.
    if dir.join(format!("{key}.outlived-by")).exists() {
        outlived_by(dir, &key);
    }

    // The same death, said the way the sibling says it: a `member-died` envelope
    // on the stream this dispatch is relaying, naming the liveness rule that
    // fired and the classified cause. Scripted `<key>.died-as`, one
    // `RULE CAUSE [DETAIL...]` line. Apart from `<key>.died` because that one is
    // a producer that publishes *nothing* of the sort and leaves a reader its
    // stderr — which is the older shape, and still the degrade path. A
    // `fallback_chain_exhausted` death carries the candidates its chain
    // attempted, scripted `<key>.exhausted` on [`attempted_candidates`]'s grammar.
    if let Some(script) = fake::node_script(dir, &key, "died-as") {
        let exhausted = fake::node_script(dir, &key, "exhausted");
        return died_as(args, &node, step.as_deref(), &script, exhausted.as_deref());
    }

    // The same death, after a turn that ran: a worker that wrote its work, said
    // what it did, and was then ended by something that is not its own verdict.
    // Scripted apart from `<key>.fail` because that one is the *agent's* verdict —
    // "the node failed its gate" — and telling the two apart is the whole of what
    // the crate under test does with this stderr.
    if let Some(reason) = fake::node_script(dir, &key, "died") {
        return died(&reason);
    }

    if let Some(code) = fake::node_script(dir, &key, "fail") {
        // A scripted code that is not a code is a test that means something
        // other than what it says. Defaulting it to 1 would quietly pass the
        // scenario the author did not write.
        let Ok(code) = code.parse::<u8>() else {
            fake::fail(&format!(
                "{key}.fail holds {code:?}, which is not an exit code"
            ));
        };
        // The sentence the verdict is written in, where a journey needs one
        // other than the usual. Still the *agent's* prose either way — this is
        // the `<key>.fail` path, the verdict on the task — and that is what a
        // journey scripting it is for: a reader of this stderr has only the
        // sentence to go on, so an agent that writes about the machinery it ran
        // against is the case that says where the reading stops.
        eprintln!(
            "{}",
            fake::node_script(dir, &key, "fail-saying")
                .unwrap_or_else(|| "the node failed its gate".to_owned())
        );
        return ExitCode::from(code);
    }
    ExitCode::SUCCESS
}

/// Make `locked/kept` under the dispatch's `--dir`, and then make `locked`
/// read-only, so nothing but its owner restoring the permission can delete it.
#[cfg(unix)]
fn leave_unremovable(args: &[String]) {
    use std::os::unix::fs::PermissionsExt;
    let Some(worktree) = fake::flag(args, "--dir") else {
        fake::fail("a drafting dispatch was given no --dir to leave anything in");
    };
    let locked = std::path::Path::new(&worktree).join("locked");
    let made = std::fs::create_dir_all(&locked)
        .and_then(|()| std::fs::write(locked.join("kept"), "left by the drafter\n"))
        .and_then(|()| std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o555)));
    if let Err(error) = made {
        fake::fail(&format!(
            "{} could not be left behind: {error}",
            locked.display()
        ));
    }
}

/// Record the tree a dispatch's `--dir` has checked out into
/// `pr-author-tree.jsonl`: its directory, its `HEAD` commit, and whether `HEAD`
/// is detached — `git symbolic-ref` answers nothing for a detached one.
fn record_tree(args: &[String], dir: &std::path::Path) {
    let Some(worktree) = fake::flag(args, "--dir") else {
        fake::fail("a drafting dispatch was given no --dir to record the tree of");
    };
    let git = |words: &[&str]| {
        std::process::Command::new("git")
            .args(words)
            .current_dir(&worktree)
            .output()
            .unwrap_or_else(|error| fake::fail(&format!("git will not run: {error}")))
    };
    let head = git(&["rev-parse", "HEAD"]);
    if !head.status.success() {
        fake::fail(&format!("{worktree} has no HEAD to record"));
    }
    let detached = !git(&["symbolic-ref", "--quiet", "HEAD"]).status.success();
    fake::append(
        &dir.join("pr-author-tree.jsonl"),
        &serde_json::json!({
            "dir": worktree,
            "head": String::from_utf8(head.stdout)
                .unwrap_or_else(|error| fake::fail(&format!("git answered a HEAD that is not UTF-8: {error}")))
                .trim(),
            "detached": detached,
        })
        .to_string(),
    );
}

/// A dispatch that ended for a reason that is **not this agent's verdict on its
/// task**: the identity was rate-limited, the credential went, the harness could
/// not be started at all.
///
/// The distinction the crate under test classifies, and it classifies it off the
/// dispatch's **stderr** — so what this writes is the sentence the real CLI
/// writes and not one spelled here. It is composed through `oneagentgraph`'s own
/// [`Error`](oneagentgraph::error::Error), which renders `member 'X' failed: Y`,
/// under the same rule every other shape in this program is taken rather than
/// restated: a double that hand-wrote the line would be an oracle for prose
/// nothing produces, and the journey would pass having proved the fixture. The
/// `oneagentgraph: ` prefix and the exit code are that binary's own, and both are
/// taken from it too.
///
/// `reason` is the journey's: it is the *harness's* classification, and which
/// classifications exist is that layer's business rather than this program's.
fn died(reason: &str) -> ExitCode {
    eprintln!(
        "oneagentgraph: {}",
        oneagentgraph::error::Error::MemberFailed {
            member: WORKER.to_owned(),
            reason: reason.to_owned(),
        }
    );
    ExitCode::from(u8::try_from(oneagentgraph::error::EXIT_MEMBER_FAILED).unwrap_or(1))
}

/// The same death, published the way the sibling publishes one: a `member-died`
/// envelope naming the liveness rule that fired and the classified cause, and
/// then the stderr and the exit status [`died`] writes.
///
/// Both halves, because the real CLI writes both — the event is what a relaying
/// consumer reads and the sentence is what a person reading a terminal does — and
/// a double that wrote only the one under test would let the crate pass a journey
/// no producer could have produced. The sentence is the **first** death's detail,
/// because that is the member the run reports having failed.
///
/// One death per line, because a graph publishes one per member: the member that
/// died is followed by whatever the teardown it caused took with it.
///
/// The payload is composed through the sibling's **own** [`MemberDied`], and each
/// line's two words are read through that library's own [`Rule`] and [`Cause`]:
/// a classification this double spelled itself would be an oracle for a
/// vocabulary nothing publishes, and one it accepted leniently would let a
/// journey state a death the real library cannot produce.
///
/// [`MemberDied`]: oneagentgraph::event::MemberDied
/// [`Rule`]: oneagentgraph::member::Rule
/// [`Cause`]: oneagentgraph::event::Cause
fn died_as(
    args: &[String],
    node: &str,
    step: Option<&str>,
    script: &str,
    exhausted: Option<&str>,
) -> ExitCode {
    let labels = member_labels(args, node, step);
    let Some(said) = publish_deaths(&labels, script, exhausted) else {
        fake::fail("a `.died-as` script names no death at all");
    };
    died(&said)
}

/// The candidates an exhausted chain attempted, one `IDENTITY KIND [DETAIL...]`
/// line each in attempt order, with `-` for a kind oneharness could not name.
///
/// Composed through the sibling's own [`AttemptedCandidate`], and the kind read
/// through oneharness's own `FailureKind`, so a script cannot state a kind no
/// harness classifies. An empty script is refused: the real library publishes
/// this cause only for a chain that attempted something.
///
/// [`AttemptedCandidate`]: oneagentgraph::event::AttemptedCandidate
fn attempted_candidates(script: &str) -> Vec<oneagentgraph::event::AttemptedCandidate> {
    let candidates: Vec<_> = script
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(|line| {
            let mut columns = line.splitn(3, char::is_whitespace);
            let (Some(identity), Some(kind)) = (columns.next(), columns.next()) else {
                fake::fail(&format!(
                    "an `.exhausted` line reads {line:?}, which is not `IDENTITY KIND [DETAIL...]`"
                ));
            };
            let failure_kind = match kind {
                "-" => None,
                word => Some(
                    serde_json::from_value::<oneharness_core::domain::signals::FailureKind>(
                        word.into(),
                    )
                    .map(|_| word.to_owned())
                    .unwrap_or_else(|error| {
                        fake::fail(&format!(
                            "an `.exhausted` line names the failure kind {word:?}: {error}"
                        ))
                    }),
                ),
            };
            let (detail, truncated) =
                oneagentgraph::event::bound_text(columns.next().unwrap_or("").trim());
            oneagentgraph::event::AttemptedCandidate {
                identity: identity.to_owned(),
                failure_kind,
                detail,
                truncated,
            }
        })
        .collect();
    if candidates.is_empty() {
        fake::fail("an `.exhausted` script names no candidate at all");
    }
    candidates
}

/// Publish one `member-died` per line of a `died-as` script under these labels,
/// answering the first death's detail — the sentence the process then exits on.
///
/// Shared by a node's dispatch and the observer graph, because the envelope is
/// the same one and the labels are the only thing that differs: a dispatch's
/// name its node, the observer's name none.
///
/// `exhausted` is the `.exhausted` script, the candidates a
/// `fallback_chain_exhausted` death carries: required for that cause and refused
/// beside any other, because the real library carries candidates on exactly
/// that death and on no other.
fn publish_deaths(
    labels: &serde_json::Map<String, serde_json::Value>,
    script: &str,
    exhausted: Option<&str>,
) -> Option<String> {
    let mut first = None;
    for (offset, line) in script
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .enumerate()
    {
        let mut columns = line.splitn(3, char::is_whitespace);
        let (Some(rule), Some(cause)) = (columns.next(), columns.next()) else {
            fake::fail(&format!(
                "a `.died-as` line reads {line:?}, which is not `RULE CAUSE [DETAIL...]`"
            ));
        };
        let rule = oneagentgraph::member::Rule::named(rule).unwrap_or_else(|| {
            fake::fail(&format!(
                "a `.died-as` line names the liveness rule {rule:?}, which this graph has no \
                 reading of"
            ))
        });
        let cause: oneagentgraph::event::Cause = serde_json::from_value(cause.into())
            .unwrap_or_else(|error| {
                fake::fail(&format!(
                    "a `.died-as` line names the cause {cause:?}: {error}"
                ))
            });
        let detail = columns
            .next()
            .unwrap_or("the member died")
            .trim()
            .to_owned();
        let (bounded, truncated) = oneagentgraph::event::bound_text(&detail);
        let payload = oneagentgraph::event::MemberDied {
            domain: None,
            rule: rule.as_str().to_owned(),
            cause,
            detail: bounded,
            truncated,
            // A member this graph ran in-library was never a process of its own,
            // so it left none of the three facts one leaves behind — which is
            // what the sibling writes for the two-party member a node-scope
            // graph runs.
            exit_code: None,
            disposition: None,
            stderr_tail: None,
            candidates: match (cause, exhausted) {
                (oneagentgraph::event::Cause::FallbackChainExhausted, Some(script)) => {
                    attempted_candidates(script)
                }
                (oneagentgraph::event::Cause::FallbackChainExhausted, None) => fake::fail(
                    "a `fallback_chain_exhausted` death carries the candidates its chain \
                     attempted, and no `.exhausted` script names them",
                ),
                (_, Some(_)) => fake::fail(&format!(
                    "an `.exhausted` script names candidates for a `{}` death, which carries \
                     none",
                    cause.as_str()
                )),
                (_, None) => Vec::new(),
            },
        };
        let envelope = oneagentgraph::event::Envelope {
            v: oneagentgraph::event::ENVELOPE_VERSION,
            ts: fake::now(),
            stream: stream(),
            // Above the refusals, which are above every seq `emit` uses: a chain
            // steps past its candidates and *then* the member it could not serve
            // dies, and a producer's seq is its own statement of that order.
            seq: 200 + offset as u64,
            source: oneagentgraph::event::Source::from(oneagentgraph::event::SOURCE_WORD),
            kind: oneagentgraph::event::EventKind::MemberDied.into(),
            dimensions: Default::default(),
            labels: serde_json::from_value(serde_json::Value::Object(labels.clone()))
                .unwrap_or_else(|error| fake::fail(&format!("the labels are not labels: {error}"))),
            payload: match serde_json::to_value(&payload) {
                Ok(serde_json::Value::Object(payload)) => payload,
                other => fake::fail(&format!("a death is not an object: {other:?}")),
            },
            artifacts: Vec::new(),
        };
        println!(
            "{}",
            serde_json::to_string(&envelope).unwrap_or_else(|error| fake::fail(&format!(
                "the envelope will not write: {error}"
            )))
        );
        first.get_or_insert(detail);
    }
    first
}

/// Publish one `fallback-advanced` per candidate an identity chain stepped past.
///
/// Built through the sibling's **own** payload type, so what this writes is what
/// that library writes: a double that hand-rolled the fields would be an oracle
/// for a payload nothing produces, and the whole point of the journey it serves
/// is that a consumer reads the identity and the side off the real one.
fn refuse_candidates(args: &[String], node: &str, step: Option<&str>, script: &str) {
    refuse_candidates_under(&member_labels(args, node, step), script);
}

/// The same, under labels a caller composed: a node's dispatch names its node,
/// the observer graph names none.
fn refuse_candidates_under(labels: &serde_json::Map<String, serde_json::Value>, script: &str) {
    // Above every seq `emit` uses — the turn's own envelopes and one per
    // invocation it published — because these are written after it: a
    // producer's seq is its own statement of the order it wrote things in.
    for (offset, line) in script
        .lines()
        .filter(|line| !line.trim().is_empty())
        .enumerate()
    {
        let mut columns = line.split_whitespace();
        // Exactly four, and the fifth column is checked for: a script this
        // read leniently would emit a candidate the test author did not write,
        // and a double that publishes something other than what its script says
        // is an oracle for nothing.
        let (Some(role), Some(turn), Some(identity), Some(reason), None) = (
            columns.next(),
            columns.next(),
            columns.next(),
            columns.next(),
            columns.next(),
        ) else {
            fake::fail(&format!(
                "a `.refused` line reads {line:?}, which is not `ROLE TURN IDENTITY REASON`"
            ));
        };
        // `-` in both columns or in neither: the side and the turn are one fact
        // about who published the advance. A two-party member stamps both, a
        // single-sided one has one chain and stamps neither, and no member
        // publishes half of the pair — so a script that named half of it would
        // ask this double to write a record the real library never does.
        if (role == "-") != (turn == "-") {
            fake::fail(&format!(
                "a `.refused` line reads {line:?}, which names a side without a turn or a turn \
                 without a side: a member stamps both or neither"
            ));
        }
        // The reason is oneharness's: the real library writes a candidate's
        // `FallThroughReason` here in that library's own spelling, so the script's
        // word is read through that closed enum rather than copied onto the
        // wire. A journey that wrote `rate_limit` — a *failure kind's* spelling,
        // not a reason's — would otherwise render a token no producer publishes.
        let reason: oneharness_core::domain::fallback::FallThroughReason =
            serde_json::from_value(reason.into()).unwrap_or_else(|error| {
                fake::fail(&format!(
                    "a `.refused` line names the reason {reason:?}, which is not one oneharness \
                     falls through for: {error}"
                ))
            });
        let advanced = oneagentgraph::event::FallbackAdvanced {
            domain: None,
            identity: identity.to_string(),
            reason: reason.as_str().to_string(),
            // `-` is a single-sided member: one chain, so no side to name and no
            // per-side turn to attribute it to — the real library leaves both
            // absent there, and a double that filled either in would be an
            // oracle for a record nothing publishes. Every word but `-` is read
            // through the sibling's **own** `Role`, so the script's grammar is
            // that library's spelling rather than a copy of it that keeps
            // parsing after a rename.
            role: match role {
                "-" => None,
                other => Some(
                    serde_json::from_value::<oneagentgraph::event::Role>(other.into())
                        .unwrap_or_else(|error| {
                            fake::fail(&format!(
                                "a `.refused` line names the role {other:?}: {error}"
                            ))
                        }),
                ),
            },
            turn: match turn {
                "-" => None,
                other => Some(scripted_turn(".refused", other)),
            },
            truncated: false,
        };
        // The sibling's **own** envelope, serialized through the sibling's own
        // type: a hand-rolled object here would be an independent copy of a
        // schema that library owns, and it would keep serializing after the
        // schema moved. The labels cross the same boundary — `Labels` carries
        // what it declares and flattens the rest, which is what a `--label` the
        // caller passed is.
        let envelope = oneagentgraph::event::Envelope {
            v: oneagentgraph::event::ENVELOPE_VERSION,
            ts: fake::now(),
            stream: stream(),
            seq: 100 + offset as u64,
            source: oneagentgraph::event::Source::from(oneagentgraph::event::SOURCE_WORD),
            kind: oneagentgraph::event::EventKind::FallbackAdvanced.into(),
            dimensions: Default::default(),
            labels: serde_json::from_value(serde_json::Value::Object(labels.clone()))
                .unwrap_or_else(|error| fake::fail(&format!("the labels are not labels: {error}"))),
            payload: match serde_json::to_value(&advanced) {
                Ok(serde_json::Value::Object(payload)) => payload,
                other => fake::fail(&format!("an advance is not an object: {other:?}")),
            },
            artifacts: Vec::new(),
        };
        println!(
            "{}",
            serde_json::to_string(&envelope).unwrap_or_else(|error| fake::fail(&format!(
                "the envelope will not write: {error}"
            )))
        );
    }
}

/// Publish the session this dispatch is working in, as its own final act.
///
/// It runs the **real** `onevcs`, resolved from the `PATH` the process under
/// test was given and against the same state root — the one thing a double must
/// never do is answer *for* a sibling, and this does not: what is scripted here
/// is the agent's behaviour, and an agent is what this program stands in for. A
/// hand-written `change-opened` on the session's stream would be a second
/// producer of a record that library owns, and the journey would prove the
/// fixture rather than the composition.
///
/// The session's token is the name of the directory above the worktree —
/// `$ONEVCS_HOME/<identity>/runs/<token>/worktree` — which is the same
/// derivation `tests/e2e/gate.sh` documents and uses. A `--dir` that is not one
/// is a misconfigured test rather than a scenario, so it ends the process.
fn publish_session(args: &[String], title: &str) {
    let worktree = session_worktree(args, "publishing a dispatch's session");
    let token = session_token(&worktree);

    let published = std::process::Command::new("onevcs")
        .args(["publish", &token, "--title", title])
        .current_dir(&worktree)
        .stdin(std::process::Stdio::null())
        .output();
    let published = match published {
        Ok(published) => published,
        Err(error) => fake::fail(&format!("cannot run `onevcs publish {token}`: {error}")),
    };
    // Recorded whatever it answered, so a journey can assert the agent really
    // reached that sibling — and refused when it did not land, because a
    // publication nobody made is a journey asserting against a change request
    // that was never opened.
    fake::record(
        &fake::script_dir(),
        "onevcs",
        &[
            "publish".to_owned(),
            token.to_owned(),
            "--title".to_owned(),
            title.to_owned(),
        ],
    );
    if !published.status.success() {
        fake::fail(&format!(
            "`onevcs publish {token}` exited {}: {}",
            published.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&published.stderr).trim()
        ));
    }
}

/// Open the session's change request as a draft, through the real `onevcs`.
///
/// The token is taken from the dispatch's **own environment** — `ONEVCS_SESSION`,
/// which is what the engine hands every dispatch that works in a session — and
/// the process fails where it is unset: a worker scripted to address its own
/// session with no token in hand is the engine not having kept its promise, and
/// a double that walked the token out of `--dir` instead would keep the suite
/// green over exactly that.
///
/// The body, where one is scripted, goes over as a file, because that is the
/// form the sibling's own command line takes prose in.
fn draft_session(args: &[String], title: &str, body: Option<String>) {
    let worktree = session_worktree(args, "drafting a dispatch's change request");
    let token = match std::env::var(SESSION_ENV) {
        Ok(token) if !token.is_empty() => token,
        _ => fake::fail(&format!(
            "a dispatch scripted to draft its session's change request has no {SESSION_ENV} \
             in its environment"
        )),
    };
    let mut argv = vec![
        "publish".to_owned(),
        token.clone(),
        "--draft".to_owned(),
        "--title".to_owned(),
        title.to_owned(),
    ];
    if let Some(body) = body {
        let file = use_the_scratch_dir("drafts-body").join("body.md");
        if let Err(error) = std::fs::write(&file, body) {
            fake::fail(&format!("cannot write {}: {error}", file.display()));
        }
        argv.push("--body-file".to_owned());
        argv.push(file.display().to_string());
    }
    let published = std::process::Command::new("onevcs")
        .args(&argv)
        .current_dir(&worktree)
        .stdin(std::process::Stdio::null())
        .output();
    let published = match published {
        Ok(published) => published,
        Err(error) => fake::fail(&format!(
            "cannot run `onevcs publish {token} --draft`: {error}"
        )),
    };
    fake::record(&fake::script_dir(), "onevcs", &argv);
    if !published.status.success() {
        fake::fail(&format!(
            "`onevcs publish {token} --draft` exited {}: {}",
            published.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&published.stderr).trim()
        ));
    }
}

/// Cut a branch inside the session worktree and commit onto it.
///
/// The other incident this stack loses work to: `git checkout -b fix/…` is one
/// line, an agent writes it freely, and the commits it leaves are not on the
/// branch the session hands back. Scripted here for the same reason
/// [`publish_session`] is — it is the *agent's* behaviour, and an agent is what
/// this program stands in for.
///
/// Real git in the real worktree, because the work this leaves behind is only
/// interesting if it is work: a commit written some other way would be this
/// program deciding what the session's clone holds rather than a worker doing
/// what workers do. Everything it needs — the identity, the config — is the
/// environment the dispatch was launched with, which is the one `onevcs` itself
/// runs git under.
fn commit_on_a_branch_of_its_own(args: &[String], branch: &str) {
    let worktree = session_worktree(args, "committing on a dispatch's own branch");
    let path = worktree.join(format!("{}.md", fake::segment(branch)));
    if let Err(error) = std::fs::write(&path, "the worker committed this somewhere else\n") {
        fake::fail(&format!("cannot write {}: {error}", path.display()));
    }
    for argv in [
        vec!["checkout", "-b", branch],
        vec!["add", "-A"],
        vec![
            "commit",
            "-m",
            "chore: work the session's branch does not carry",
        ],
        // Back where the dispatch found it, so the commit above is *stray* —
        // reachable from a ref the session's branch does not carry — rather than
        // the branch the publication is about to read.
        vec!["checkout", "-"],
    ] {
        let ran = std::process::Command::new("git")
            .args(&argv)
            .current_dir(&worktree)
            .stdin(std::process::Stdio::null())
            .output();
        let ran = match ran {
            Ok(ran) => ran,
            Err(error) => fake::fail(&format!("cannot run `git {}`: {error}", argv.join(" "))),
        };
        if !ran.status.success() {
            fake::fail(&format!(
                "`git {}` exited {}: {}",
                argv.join(" "),
                ran.status.code().unwrap_or(-1),
                String::from_utf8_lossy(&ran.stderr).trim()
            ));
        }
    }
}

/// Commit onto the session's branch and push that commit straight to its base.
///
/// Real git in the real worktree, on [`commit_on_a_branch_of_its_own`]'s terms.
/// The push goes to the clone's own `origin` — which for a session is the
/// repository's origin, on this disk — and the fetch after it is what brings the
/// clone's remote-tracking copy of the base up to the commit, so the branch reads
/// as zero commits ahead of a base that now carries its work.
fn commit_and_land_on_base(args: &[String], name: &str, base: &str) {
    let worktree = session_worktree(args, "landing a dispatch's commit on its base");
    let path = worktree.join(format!("{name}.md"));
    if let Err(error) = std::fs::write(&path, "the worker landed this itself\n") {
        fake::fail(&format!("cannot write {}: {error}", path.display()));
    }
    let onto = format!("HEAD:refs/heads/{base}");
    for argv in [
        vec!["add", "-A"],
        vec!["commit", "-m", "chore: work the worker landed itself"],
        vec!["push", "origin", &onto],
        vec!["fetch", "origin"],
    ] {
        let ran = std::process::Command::new("git")
            .args(&argv)
            .current_dir(&worktree)
            .stdin(std::process::Stdio::null())
            .output();
        let ran = match ran {
            Ok(ran) => ran,
            Err(error) => fake::fail(&format!("cannot run `git {}`: {error}", argv.join(" "))),
        };
        if !ran.status.success() {
            fake::fail(&format!(
                "`git {}` exited {}: {}",
                argv.join(" "),
                ran.status.code().unwrap_or(-1),
                String::from_utf8_lossy(&ran.stderr).trim()
            ));
        }
    }
}

/// Whether the dispatch's worktree holds a merge in progress.
///
/// `git rev-parse -q --verify` exits 0 when `MERGE_HEAD` exists and 1 when it does
/// not; anything else — git not starting, or exiting otherwise because the worktree
/// is no repository — fails the dispatch rather than reading as no merge.
fn merging(args: &[String]) -> bool {
    let worktree = session_worktree(args, "asking whether a merge is in progress");
    let ran = std::process::Command::new("git")
        .args(["rev-parse", "-q", "--verify", "MERGE_HEAD"])
        .current_dir(&worktree)
        .stdin(std::process::Stdio::null())
        // What git prints to stdout goes nowhere, since this process's own stdout is
        // the envelope stream it relays.
        .stdout(std::process::Stdio::null())
        .output();
    match ran {
        Ok(ran) if ran.status.success() => true,
        Ok(ran) if ran.status.code() == Some(1) => false,
        Ok(ran) => fake::fail(&format!(
            "`git rev-parse -q --verify MERGE_HEAD` exited {}: {}",
            ran.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&ran.stderr).trim()
        )),
        Err(why) => fake::fail(&format!("`git` could not be started: {why}")),
    }
}

/// Conclude the merge a session opened with, where it opened with one.
///
/// Real git in the real worktree, on [`commit_on_a_branch_of_its_own`]'s terms:
/// `MERGE_HEAD` says whether a merge is in progress, `git diff --diff-filter=U`
/// names the unmerged paths, and `git commit --no-edit` takes git's own merge
/// message — so what is committed is the merge, with both parents.
fn resolve_merge(args: &[String], body: &str) {
    let worktree = session_worktree(args, "concluding a session's merge");
    let git = |argv: &[&str]| -> std::process::Output {
        match std::process::Command::new("git")
            .args(argv)
            .current_dir(&worktree)
            .stdin(std::process::Stdio::null())
            .output()
        {
            Ok(ran) => ran,
            Err(error) => fake::fail(&format!("cannot run `git {}`: {error}", argv.join(" "))),
        }
    };
    // `--verify -q` exits 1, silently, for exactly one answer: no such ref. Any
    // other failure is git unable to say, which is not a clean session.
    let merging = git(&["rev-parse", "-q", "--verify", "MERGE_HEAD"]);
    match merging.status.code() {
        Some(0) => {}
        Some(1) => return,
        code => fake::fail(&format!(
            "`git rev-parse --verify MERGE_HEAD` exited {}: {}",
            code.unwrap_or(-1),
            String::from_utf8_lossy(&merging.stderr).trim()
        )),
    }
    // NUL-separated, so a path git would otherwise quote or that carries a
    // newline is read as exactly the name it is.
    let unmerged = git(&["diff", "-z", "--name-only", "--diff-filter=U"]);
    if !unmerged.status.success() {
        fake::fail(&format!(
            "`git diff --diff-filter=U` exited {}: {}",
            unmerged.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&unmerged.stderr).trim()
        ));
    }
    // A name that is not UTF-8 is refused rather than read lossily, which would
    // write a different file than the one git left unmerged.
    let listed = match std::str::from_utf8(&unmerged.stdout) {
        Ok(listed) => listed,
        Err(error) => fake::fail(&format!("an unmerged path is not UTF-8: {error}")),
    };
    for path in listed.split('\0').filter(|path| !path.is_empty()) {
        let at = worktree.join(path);
        if let Err(error) = std::fs::write(&at, format!("{body}\n")) {
            fake::fail(&format!("cannot write {}: {error}", at.display()));
        }
    }
    for argv in [vec!["add", "-A"], vec!["commit", "--no-edit"]] {
        let ran = git(&argv);
        if !ran.status.success() {
            fake::fail(&format!(
                "`git {}` exited {}: {}",
                argv.join(" "),
                ran.status.code().unwrap_or(-1),
                String::from_utf8_lossy(&ran.stderr).trim()
            ));
        }
    }
}

/// Fast-forward the session's branch onto its base as the origin now has it.
///
/// Real git in the real worktree, on [`commit_on_a_branch_of_its_own`]'s terms,
/// and deliberately **no commit**: the fetch brings the base's new commit into
/// the clone, and the fast-forward moves `HEAD` onto it.
fn catch_up_with_base(args: &[String], base: &str) {
    let worktree = session_worktree(args, "catching a dispatch's branch up with its base");
    let onto = format!("origin/{base}");
    for argv in [vec!["fetch", "origin"], vec!["merge", "--ff-only", &onto]] {
        let ran = std::process::Command::new("git")
            .args(&argv)
            .current_dir(&worktree)
            .stdin(std::process::Stdio::null())
            .output();
        let ran = match ran {
            Ok(ran) => ran,
            Err(error) => fake::fail(&format!("cannot run `git {}`: {error}", argv.join(" "))),
        };
        if !ran.status.success() {
            fake::fail(&format!(
                "`git {}` exited {}: {}",
                argv.join(" "),
                ran.status.code().unwrap_or(-1),
                String::from_utf8_lossy(&ran.stderr).trim()
            ));
        }
    }
}

/// Merge the session's base, as the origin now has it, into its branch.
///
/// Real git in the real worktree, on [`commit_on_a_branch_of_its_own`]'s terms:
/// the fetch brings the base's new commits into the clone, and `--no-ff` records
/// the merge as a commit whose first parent is the branch, whatever the branch
/// carries of its own.
fn merge_base(args: &[String], base: &str) {
    let worktree = session_worktree(args, "merging a dispatch's base into its branch");
    let onto = format!("origin/{base}");
    for argv in [
        vec!["fetch", "origin"],
        vec!["merge", "--no-ff", "--no-edit", &onto],
    ] {
        let ran = std::process::Command::new("git")
            .args(&argv)
            .current_dir(&worktree)
            .stdin(std::process::Stdio::null())
            .output();
        let ran = match ran {
            Ok(ran) => ran,
            Err(error) => fake::fail(&format!("cannot run `git {}`: {error}", argv.join(" "))),
        };
        if !ran.status.success() {
            fake::fail(&format!(
                "`git {}` exited {}: {}",
                argv.join(" "),
                ran.status.code().unwrap_or(-1),
                String::from_utf8_lossy(&ran.stderr).trim()
            ));
        }
    }
}

/// The session worktree this dispatch is running in.
///
/// `--dir` is this process's external input, and a dispatch that names one which
/// is not a session worktree is a misconfigured test rather than a scenario, so
/// it ends the process.
fn session_worktree(args: &[String], what: &str) -> std::path::PathBuf {
    let Some(workspace) = fake::flag(args, "--dir") else {
        fake::fail(&format!("{what} needs its --dir to find the session from"));
    };
    let worktree = std::path::PathBuf::from(&workspace);
    if worktree.file_name().and_then(|name| name.to_str()) != Some("worktree") {
        fake::fail(&format!(
            "a dispatch scripted for {what} ran in {workspace}, which is not a session worktree"
        ));
    }
    worktree
}

/// The session's own token, which is the name of the directory above its
/// worktree — `$ONEVCS_HOME/<identity>/runs/<token>/worktree`, the same
/// derivation `tests/e2e/gate.sh` documents and uses.
fn session_token(worktree: &std::path::Path) -> String {
    let token = worktree
        .parent()
        .and_then(|run| run.file_name())
        .and_then(|token| token.to_str())
        .unwrap_or_else(|| fake::fail(&format!("no session token above {}", worktree.display())));
    // The name is walked out of `--dir`, which is this process's external input,
    // and it goes on to address a session and to name a file. A directory that is
    // not a token is a misconfigured test rather than a scenario, and saying so
    // here beats writing a stream somewhere nobody looks.
    if token.is_empty()
        || !token
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        fake::fail(&format!(
            "the directory above {} is {token:?}, which is no session token",
            worktree.display()
        ));
    }
    token.to_owned()
}

/// Write records onto the session's own stream, as a process holding its token.
///
/// A session's stream is a file any process holding the token appends to, and a
/// dispatch is one: it runs *inside* the session's worktree, and the token is
/// the name of the directory above it. What a reader of the merged store meets
/// is therefore whatever that file holds, and this is a double writing to it —
/// the same thing the `<key>.publishes` neighbour does through `onevcs`, one
/// layer lower down.
///
/// It is deliberately not how a `change-opened` is produced: a real command
/// makes those, so writing one here would prove the fixture rather than the
/// composition. What is written here is what no command makes — records whose
/// values a reader cannot act on — for the same reason the `<key>.unreadable`
/// line above is written by hand: a reader's refusal has no other producer.
///
/// Scripted `<key>.session-records`, a JSON array of `{token?, branch?, node?}`.
/// The values are the journey's; the record around them, and the stream it goes
/// on, are this dispatch's own session.
fn session_records(args: &[String], script: &str) {
    let worktree = session_worktree(args, "writing a session record");
    let token = session_token(&worktree);
    let Ok(serde_json::Value::Array(records)) = serde_json::from_str::<serde_json::Value>(script)
    else {
        fake::fail("a session-records script holds a JSON array of records");
    };
    let home = std::env::var("ONEVCS_HOME")
        .unwrap_or_else(|_| fake::fail("writing a session record needs ONEVCS_HOME"));
    let stream = std::path::Path::new(&home)
        .join("streams")
        .join(format!("{token}.ndjson"));
    let mut lines = String::new();
    for record in records {
        let serde_json::Value::Object(record) = record else {
            fake::fail(&format!(
                "a session-records script holds objects of {{token?, branch?, node?}}, and \
                 one element is {record}"
            ));
        };
        // Every key it declares and nothing else, each a string or `null`: a typo
        // would otherwise become a record the journey did not write and did not
        // mean, and it would assert against that record's refusal rather than the
        // one it was about. `null` is how a journey says a field is *absent*,
        // which is a different record from one naming it empty.
        for (key, value) in &record {
            if !["token", "branch", "node"].contains(&key.as_str()) {
                fake::fail(&format!(
                    "a session-records element names {key:?}, which is no field of \
                     {{token?, branch?, node?}}"
                ));
            }
            if !value.is_string() && !value.is_null() {
                fake::fail(&format!(
                    "a session-records element gives {key:?} as {value}, which is neither \
                     a string nor null"
                ));
            }
        }
        let named = |key: &str| record.get(key).and_then(serde_json::Value::as_str);
        // The session this dispatch is working in, and the shape `onevcs` writes
        // a record of one in — its own [`Session`], serialized as the payload the
        // library builds from the same value. What the script names replaces a
        // field of it; what it names as `null` takes the field out.
        let session = onevcs::Session {
            sealed_bundle: None,
            token: onevcs::SessionToken(named("token").unwrap_or(&token).to_owned()),
            worktree: worktree.clone(),
            branch: named("branch").unwrap_or("onevcs/scripted").to_owned(),
            base: "main".to_owned(),
            conflict: None,
            worktree_reuse: None,
        };
        let Ok(serde_json::Value::Object(mut payload)) = serde_json::to_value(&session) else {
            fake::fail("a onevcs session no longer renders as an event payload");
        };
        for key in ["token", "branch"] {
            if record.get(key).is_some_and(serde_json::Value::is_null) {
                payload.remove(key);
            }
        }
        let envelope = onevcs::Envelope {
            v: 1,
            ts: fake::now(),
            stream: token.clone(),
            // A number the session's own writer never uses: `onevcs` numbers a
            // stream from one, so this cannot move the mark a follow reads on
            // from and cannot hide a record the session really wrote.
            seq: 0,
            source: onevcs::Source::from(onevcs::SOURCE_WORD),
            kind: onevcs::EventKind::SessionOpened.into(),
            dimensions: <onevcs::Phase as onevcs::PhaseOf>::of(onevcs::EventKind::SessionOpened)
                .unwrap_or(onevcs::Phase::Development)
                .into(),
            labels: onevcs::Labels {
                node: named("node").map(str::to_owned),
                ..onevcs::Labels::default()
            },
            payload,
            artifacts: Vec::new(),
        };
        match serde_json::to_string(&envelope) {
            Ok(line) => {
                lines.push_str(&line);
                lines.push('\n');
            }
            Err(error) => fake::fail(&format!("cannot render a session record: {error}")),
        }
    }
    let written = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&stream)
        .and_then(|mut file| std::io::Write::write_all(&mut file, lines.as_bytes()));
    if let Err(error) = written {
        fake::fail(&format!(
            "cannot write the session stream at {}: {error}",
            stream.display()
        ));
    }
}

/// Take the scratch directory this dispatch was given, write into it, and answer
/// where it is.
///
/// An agent is handed one or it is not, so a dispatch that is handed nothing —
/// or a relative path, which names a different place from wherever the agent
/// happens to be — refuses here rather than a dozen assertions later. Writing the
/// marker is what makes this a *use* of the directory rather than a look at it:
/// the promise is that it is writable before the first turn, and the only way to
/// find that out is to write.
fn use_the_scratch_dir(key: &str) -> std::path::PathBuf {
    let named = match std::env::var(SCRATCH_DIR_ENV) {
        Ok(value) if !value.is_empty() => std::path::PathBuf::from(value),
        _ => fake::fail(&format!(
            "{SCRATCH_DIR_ENV} is unset: this dispatch was given nowhere of its own to write"
        )),
    };
    if !named.is_absolute() {
        fake::fail(&format!(
            "{SCRATCH_DIR_ENV} holds {}, which is not an absolute path",
            named.display()
        ));
    }
    if let Err(error) = std::fs::write(named.join(SCRATCH_MARKER), format!("{key}\n")) {
        fake::fail(&format!(
            "{SCRATCH_DIR_ENV} names {}, which this dispatch cannot write to: {error}",
            named.display()
        ));
    }
    named
}

/// The variable the engine names a dispatch's own scratch directory in.
///
/// Spelled here rather than taken from the crate under test: this program stands
/// in for a dispatched agent, and an agent reads the name out of the operator's
/// documentation. A double that imported the constant would go on agreeing with
/// the engine through a rename no agent could have followed.
const SCRATCH_DIR_ENV: &str = "ONEPIPELINE_NODE_SCRATCH_DIR";

/// The variable the engine names the `onevcs` session a dispatch works in, and
/// the one it names the runs root in — both spelled here for
/// [`SCRATCH_DIR_ENV`]'s reason: an agent reads them out of the documentation.
const SESSION_ENV: &str = "ONEVCS_SESSION";
const RUNS_DIR_ENV: &str = "ONEPIPELINE_RUNS_DIR";

/// The variable a flow's program is started with, which the engine must never
/// hand a dispatch — spelled here for [`SCRATCH_DIR_ENV`]'s reason.
const FLOW_ENV: &str = "ONEPIPELINE_FLOW";

/// The variable naming who this dispatch's channel sessions listen for.
///
/// Spelled here rather than taken from the crate under test, for the reason
/// [`SCRATCH_DIR_ENV`] records.
const ASKER_ENV: &str = "ONEPIPELINE_CHANNEL_ASKER";

/// What a dispatch writes into the directory it was given, under its own key.
///
/// The name is this program's own and no journey spells it: what a journey reads
/// is that the directory still holds *what its dispatch wrote*, which is the
/// promise, rather than a file name the two sides would have to agree on.
const SCRATCH_MARKER: &str = "marker";

/// Start `sleep SECONDS` in the dispatch's `--dir`, in a process group of its own
/// so that ending the dispatch does not end it, and record its pid.
fn linger_in_the_worktree(args: &[String], dir: &std::path::Path, key: &str, seconds: &str) {
    let Some(workspace) = fake::flag(args, "--dir") else {
        fake::fail("lingering in a dispatch's worktree needs its --dir");
    };
    // A whole number of seconds and nothing else, so what reaches `sleep` is a
    // duration rather than an option, and a typo fails the journey here instead of
    // a process that exits at once leaving a pid nothing is behind.
    let Ok(seconds) = seconds.parse::<u32>() else {
        fake::fail(&format!(
            "{key}.lingers holds {seconds:?}, which is not a whole number of seconds"
        ));
    };
    let mut sleep = std::process::Command::new("sleep");
    sleep
        .arg(seconds.to_string())
        .current_dir(&workspace)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut sleep, 0);
    match sleep.spawn() {
        Ok(mut child) => {
            // Ending the dispatch does not end this group, so the test owns it.
            fake::own_group_of(&mut child);
            if let Err(error) =
                std::fs::write(dir.join(format!("{key}.lingering")), child.id().to_string())
            {
                fake::fail(&format!("cannot record the lingering pid: {error}"));
            }
        }
        Err(error) => fake::fail(&format!("cannot linger in {workspace}: {error}")),
    }
}

/// Write one document at `at`, relative to the dispatch's workspace, making the
/// directories it is under.
fn write_work_at(args: &[String], at: &str, body: &str) {
    let Some(workspace) = fake::flag(args, "--dir") else {
        fake::fail("writing a dispatch's work needs its --dir to write into");
    };
    // The workspace the dispatch was given, which exists: only the directories under it
    // that the document names are made here.
    let workspace = std::path::Path::new(&workspace);
    if !workspace.is_dir() {
        fake::fail(&format!(
            "a dispatch was given --dir {}, which is not a directory",
            workspace.display()
        ));
    }
    // A path inside the workspace, as a journey means it: a root or a `..` would write
    // somewhere the dispatch was never given, which is a misconfigured journey.
    let relative = std::path::Path::new(at);
    if at.is_empty()
        || relative.is_absolute()
        || relative
            .components()
            .any(|part| !matches!(part, std::path::Component::Normal(_)))
    {
        fake::fail(&format!(
            "work-at holds {at:?}, which is not a relative path inside the workspace"
        ));
    }
    let path = workspace.join(relative);
    if let Some(parent) = path.parent() {
        if let Err(error) = std::fs::create_dir_all(parent) {
            fake::fail(&format!("cannot make {}: {error}", parent.display()));
        }
    }
    if let Err(error) = std::fs::write(&path, body) {
        fake::fail(&format!("cannot write {}: {error}", path.display()));
    }
}

/// Commit everything in the dispatch's workspace under `message`.
fn commit_saying(args: &[String], message: &str) {
    let Some(workspace) = fake::flag(args, "--dir") else {
        fake::fail("committing a dispatch's work needs its --dir");
    };
    for argv in [vec!["add", "-A"], vec!["commit", "-q", "-m", message]] {
        let ran = std::process::Command::new("git")
            .args(&argv)
            .current_dir(&workspace)
            .stdin(std::process::Stdio::null())
            .output();
        match ran {
            Ok(ran) if ran.status.success() => {}
            Ok(ran) => fake::fail(&format!(
                "`git {}` exited {}: {}",
                argv.join(" "),
                ran.status.code().unwrap_or(-1),
                String::from_utf8_lossy(&ran.stderr).trim()
            )),
            Err(error) => fake::fail(&format!("cannot run `git {}`: {error}", argv.join(" "))),
        }
    }
}

/// Write one document into the dispatch's workspace.
///
/// `--dir` is this process's external input, and these writes are the one thing
/// here that touches a path outside its own scratch. The real `oneagentgraph`
/// resolves a workspace before it prepares a member, so a value that is not one
/// is a misconfigured test rather than a scenario.
fn write_work(args: &[String], name: &str, body: &str) {
    let Some(workspace) = fake::flag(args, "--dir") else {
        fake::fail("writing a dispatch's work needs its --dir to write into");
    };
    let workspace = std::path::Path::new(&workspace);
    if !workspace.is_dir() {
        fake::fail(&format!(
            "a dispatch was given --dir {}, which is not a directory",
            workspace.display()
        ));
    }
    let path = workspace.join(format!("{name}.md"));
    if let Err(error) = std::fs::write(&path, body) {
        fake::fail(&format!("cannot write {}: {error}", path.display()));
    }
}

/// Announce the member and the turn it is starting, and record where that turn
/// can be reached.
///
/// Two envelopes the real sibling really emits, in the order it emits them, and
/// both carrying the member — which is half the address an `interrupt` takes.
/// The other half is the graph run's own id, which every envelope already
/// carries.
///
/// A member with no lever at all is scripted with `<key>.no-lever`: it announces
/// its turn like any other and records nothing, so an `interrupt` finds no turn
/// to reach. That is the case a harness without out-of-band control produces,
/// and it is the one `auto` must fall through on.
///
/// `<key>.unplaceable-member-start` and `<key>.unplaceable-turn-start` announce
/// the member's arrival and the turn behind it on a clock this build cannot
/// read, each on its own. Scripted together they are a producer whose every
/// envelope so far a reader refuses — one whose stamps are rejected, not one
/// that said nothing. Scripted singly they are a clock that comes back one
/// envelope in, or one that fails one envelope in, and a reader has something
/// different to say about all three.
///
/// `<key>.also-member` names a **second** member of the same graph run, which
/// announces a turn of its own. A graph is a graph — several members work under
/// one run — and a caller that addressed only the last member it saw would leave
/// the others working. The second member's turn is announced and not recorded,
/// so an interrupt sent to it answers as one whose turn is over: two members,
/// two answers, which is what a caller has to carry on from.
/// What a turn's opening says it was asked, when `{key}.asked-bytes` scripted a
/// length for it — and nothing otherwise.
///
/// Published **whole and unflagged** however long: what happens to an over-long
/// text after this is the relay's to decide, and a double that pre-cut it would
/// answer that question for the code under test.
fn asked(dir: &std::path::Path, key: &str) -> Option<serde_json::Value> {
    let bytes = fake::node_script(dir, key, "asked-bytes")?;
    let instruction = match bytes.trim().parse::<usize>() {
        Ok(bytes) if bytes <= SAYABLE => "a".repeat(bytes),
        Ok(bytes) => fake::fail(&format!(
            "{key}.asked-bytes asks for {bytes} bytes; nothing past {SAYABLE} says \
             anything a payload bound does not already"
        )),
        Err(error) => fake::fail(&format!("{key}.asked-bytes is not a byte count: {error}")),
    };
    // Through the sibling's own payload type, as the words a turn says are:
    // `instruction_truncated` is that library's statement about its own field,
    // and this double publishes what it really did.
    match serde_json::to_value(oneagentgraph::event::TurnStarted {
        domain: None,
        transcript: None,
        turn: 1,
        role: oneagentgraph::event::Party::Assistant.as_str().to_string(),
        instruction: Some(instruction),
        instruction_truncated: false,
        started_at: fake::now(),
        // The first turn's instruction is the composed task, which is the one
        // authorship the sibling's own rule stamps on it.
        origin: Some(oneagentgraph::event::Origin::Task),
    }) {
        Ok(payload) => Some(payload),
        Err(error) => fake::fail(&format!("a turn opening is not an object: {error}")),
    }
}

/// A tool call carrying a `transcript` reference, when
/// `{key}.referenced-name-bytes` scripted a length for the tool's name — and
/// nothing otherwise.
///
/// The name is published **whole and unflagged** past the payload bound, beside
/// a reference of the sibling's own shape: whether a record that carries no
/// content copy is cut on the way in is the relay's to decide, and a double that
/// pre-cut it would answer that for the code under test.
fn referenced(dir: &std::path::Path, key: &str) -> Option<serde_json::Value> {
    let bytes = fake::node_script(dir, key, "referenced-name-bytes")?;
    let name = match bytes.trim().parse::<usize>() {
        Ok(bytes) if bytes <= SAYABLE => format!("mcp__{}", "x".repeat(bytes)),
        Ok(bytes) => fake::fail(&format!(
            "{key}.referenced-name-bytes asks for {bytes} bytes; nothing past {SAYABLE} says \
             anything a payload bound does not already"
        )),
        Err(error) => fake::fail(&format!(
            "{key}.referenced-name-bytes is not a byte count: {error}"
        )),
    };
    // Read through the sibling's own type, so the shape is the one it publishes.
    let reference: oneagentgraph::event::ActivityTranscript =
        match serde_json::from_value(serde_json::json!({
            "history_dir": fake::script_dir().join("history").display().to_string(),
            "history_project": "fake-project",
            "history_session": format!("{key}-referenced"),
            // Any canonical UUIDv7: the sibling's type refuses anything else.
            "history_id": "01a12345-6789-7000-8000-0123456789ab",
            "index": 2,
            "tool_call_id": "toolu_referenced",
        })) {
            Ok(reference) => reference,
            Err(error) => fake::fail(&format!("not the sibling's reference shape: {error}")),
        };
    match serde_json::to_value(oneagentgraph::event::TurnActivity {
        category: None,
        chars: None,
        domain: None,
        transcript: Some(reference),
        kind: "tool_call".into(),
        name: Some(name),
        detail: None,
        truncated: false,
        output: None,
        output_truncated: false,
        tool_call_id: Some("toolu_referenced".into()),
        index: 2,
    }) {
        Ok(payload) => Some(payload),
        Err(error) => fake::fail(&format!("a turn activity is not an object: {error}")),
    }
}

fn open_turn(args: &[String], dir: &std::path::Path, key: &str, node: &str, step: Option<&str>) {
    let labels = member_labels(args, node, step);
    let unplaceable = [
        dir.join(format!("{key}.unplaceable-member-start")).exists(),
        dir.join(format!("{key}.unplaceable-turn-start")).exists(),
    ];
    let stamp = |seq: usize| {
        if unplaceable[seq] {
            unplaceable_now()
        } else {
            fake::now()
        }
    };
    // The member's arrival and the turn behind it, and only the second of them
    // names a conversation — which is the pair a consumer tells a transcript
    // turn from everything else by.
    for (seq, kind) in [
        (0, oneagentgraph::event::EventKind::MemberStarted),
        (1, oneagentgraph::event::EventKind::TurnStarted),
    ] {
        println!(
            "{}",
            serde_json::json!({
                "v": 1,
                "ts": stamp(seq),
                "stream": stream(),
                "seq": seq,
                "source": "agentgraph",
                "kind": kind.as_str(),
                "labels": stamp_session(&labels, &stream(), kind),
                "payload": {},
            })
        );
    }
    if let Some(member) = fake::node_script(dir, key, "also-member") {
        let mut labels = labels.clone();
        labels.insert("member".to_string(), member.into());
        let kind = oneagentgraph::event::EventKind::TurnStarted;
        println!(
            "{}",
            serde_json::json!({
                "v": 1,
                "ts": fake::now(),
                "stream": stream(),
                "seq": 6,
                "source": "agentgraph",
                "kind": kind.as_str(),
                // A second member of the one graph run is a second
                // conversation, because the label joins the stream to the
                // *member*: two members on one stream that shared a session
                // would render as one transcript.
                "labels": stamp_session(&labels, &stream(), kind),
                "payload": {},
            })
        );
    }
    if dir.join(format!("{key}.no-lever")).exists() {
        return;
    }
    // Written, not attempted: a record this double failed to write reads to
    // every later `interrupt` as a member with no controllable turn, which is a
    // real scenario this suite scripts on purpose. A setup failure wearing that
    // answer's clothes would pass the `auto` fall-through journey while proving
    // nothing, so it ends the process instead — the same rule `fake::append`
    // holds for the invocation log.
    let record = turn_record(dir, &graph_run());
    if let Some(parent) = record.parent() {
        if let Err(error) = std::fs::create_dir_all(parent) {
            fake::fail(&format!(
                "cannot make {} to open a turn in: {error}",
                parent.display()
            ));
        }
    }
    if let Err(error) = std::fs::write(
        &record,
        serde_json::json!({"key": key, "member": WORKER}).to_string(),
    ) {
        fake::fail(&format!(
            "cannot open a turn at {}: {error}",
            record.display()
        ));
    }
}

/// Hold the dispatch until the test releases it, heartbeating while it waits
/// where the script asks for one.
///
/// A held dispatch is silent by default: a worker that has started and recorded
/// nothing. `<key>.heartbeat` holds a number of milliseconds and makes it the
/// *other* case — a member alive and producing nothing, publishing the
/// sibling's own `member-heartbeat` on that clock for as long as the hold
/// lasts. The real one fires about every fifteen seconds; a journey states its
/// own so the stall it is about lands inside a test's patience.
///
/// `<key>.unplaceable-beats-after-the-first` keeps beating on a clock that stops
/// being readable: one placeable beat, then a stream of unplaceable ones, which
/// is what a reader has to keep reporting liveness through.
///
/// `<key>.activity-with-each-beat` makes the member work as well as beat: each
/// tick also publishes one `turn-activity` naming the tick, the record a running
/// turn emits most, so a journey can watch a member's work reach the journal
/// while it is held.
fn hold(
    args: &[String],
    dir: &std::path::Path,
    key: &str,
    node: &str,
    step: Option<&str>,
    until: &[std::path::PathBuf],
) {
    let Some(every) = fake::node_script(dir, key, "heartbeat") else {
        fake::wait_for_any(until);
        return;
    };
    // A scripted interval that is not one is a test that means something other
    // than what it says: read leniently it becomes a hold that never beats,
    // which is the scenario this scripting exists to tell apart from.
    let every = match every.trim().parse::<u64>() {
        Ok(millis) if millis > 0 => std::time::Duration::from_millis(millis),
        _ => fake::fail(&format!(
            "{key}.heartbeat holds {every:?}, which is not a positive number of milliseconds"
        )),
    };
    let labels = member_labels(args, node, step);
    // A producer whose clock stops being readable partway through the hold:
    // every beat but the first carries a stamp this build cannot place in time.
    // The first one still can be, which is the whole scenario — what a reader
    // has left to report liveness by once the rest arrive unplaceable.
    let loses_the_clock = dir
        .join(format!("{key}.unplaceable-beats-after-the-first"))
        .exists();
    let works = dir.join(format!("{key}.activity-with-each-beat")).exists();
    // Above every `seq` the turn's own envelopes use, so a beat can never be
    // taken for one of them.
    let mut seq = 100;
    let mut tick = 0;
    fake::wait_for_any_ticking(until, every, &mut || {
        if works {
            tick += 1;
            publish(&serde_json::json!({
                "v": 1,
                "ts": fake::now(),
                "stream": stream(),
                "seq": seq,
                "source": "agentgraph",
                "kind": oneagentgraph::event::EventKind::TurnActivity.as_str(),
                "labels": stamp_session(
                    &labels,
                    &stream(),
                    oneagentgraph::event::EventKind::TurnActivity,
                ),
                // llmlint: ignore[contracts_have_one_source_or_a_drift_gate] the sibling publishes this payload as an open map and owns no type for it; its reader here is `projection::fold_activity`, which this shape is read through end to end by the `journal_scaling` and `views` journeys, so a reading that moved would fail them.
                "payload": {"kind": "tool_use", "name": "Bash", "detail": format!("tick {tick}")},
            }));
            seq += 1;
        }
        let stamp = if loses_the_clock && seq > 100 {
            unplaceable_now()
        } else {
            fake::now()
        };
        publish(&serde_json::json!({
            "v": 1,
            "ts": stamp,
            "stream": stream(),
            "seq": seq,
            "source": "agentgraph",
            // The producing library's own spelling of the kind, read off its
            // enum: a double that hand-wrote the word would keep emitting it
            // after the sibling renamed it, which is an oracle for a stream
            // nothing produces.
            "kind": oneagentgraph::event::EventKind::MemberHeartbeat.as_str(),
            // Through the same stamp as every other envelope, which leaves a
            // beat with no conversation on it: a member publishes thousands
            // over a run, and a consumer counting labelled envelopes as
            // transcript turns would count every one of them.
            "labels": stamp_session(
                &labels,
                &stream(),
                oneagentgraph::event::EventKind::MemberHeartbeat,
            ),
            "payload": {},
        }));
        seq += 1;
    });
}

/// Write one envelope to the stream this double publishes on.
///
/// A fallible write rather than `println!`, which panics: the reader on the
/// other end can go away — a driver that stopped waiting closes the pipe — and
/// that is an ordinary I/O error rather than a scenario. Unwinding out of it
/// would reach a test as a double that crashed, which is the one thing this
/// program must never look like, so the error is reported and the process ends
/// the way every other failure a double cannot act out ends.
fn publish(envelope: &serde_json::Value) {
    use std::io::Write;
    if let Err(error) = writeln!(std::io::stdout().lock(), "{envelope}") {
        fake::fail(&format!(
            "cannot publish a {} envelope: {error}",
            envelope["kind"]
        ));
    }
}

/// Now, stamped the way a producer this build cannot read stamps it.
///
/// A real RFC 3339 instant with a numeric UTC offset instead of `Z` — which the
/// reader refuses, because the envelope fixes one spelling and a stranger's
/// clock must never become this run's timing evidence. Derived from the real
/// clock rather than frozen, so what a journey scripts is a producer whose
/// stamps cannot be *placed*, not one stuck at some moment in 2001.
fn unplaceable_now() -> String {
    format!("{}+00:00", fake::now().trim_end_matches('Z'))
}

/// One record a scenario asks this producer to publish out of its own order.
///
/// Both fields are the scenario's to choose because both are what a producer
/// chooses: the pair is the whole of what a consumer has to place a record by. A
/// closed shape, like every other scenario this double reads — a misspelled key
/// is a scenario that would otherwise act out something it did not ask for.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct OutOfOrder {
    /// Milliseconds from now to stamp it, behind where it is negative.
    ms: i64,
    /// The sequence number it claims on this producer's stream.
    seq: u64,
}

/// The records a scenario asks this producer to publish out of its own order.
///
/// `<key>.out-of-order` is a JSON array of [`OutOfOrder`], one envelope each.
fn out_of_order(dir: &std::path::Path, key: &str) -> Vec<OutOfOrder> {
    let Some(script) = fake::node_script(dir, key, "out-of-order") else {
        return Vec::new();
    };
    serde_json::from_str(&script).unwrap_or_else(|error| {
        fake::fail(&format!(
            "an out-of-order script holds a JSON array of {{ms, seq}}: {error}"
        ))
    })
}

/// The turn is over, so nothing can be delivered into it any more.
fn close_turn(dir: &std::path::Path) {
    let _ = std::fs::remove_file(turn_record(dir, &graph_run()));
}

/// Announce the run, as the sibling's first line does.
fn announce(args: &[String], graph: &str) {
    println!(
        "{}",
        serde_json::json!({
            "v": 1,
            "ts": fake::now(),
            "stream": stream(),
            "seq": 0,
            "source": "agentgraph",
            "kind": "graph-started",
            "labels": stamped(args),
            "payload": {"graph": graph},
        })
    );
}

/// The labels the sibling stamps: its own run and member, and every `--label`
/// the caller passed, carried through verbatim beside them. The two `run_id`s on
/// one line are the point — a graph run is not the pipeline run that dispatched
/// it.
fn stamped(args: &[String]) -> serde_json::Map<String, serde_json::Value> {
    let mut labels = serde_json::Map::new();
    labels.insert("run_id".to_string(), graph_run().into());
    for pair in fake::flags(args, "--label") {
        if let Some((key, value)) = pair.split_once('=') {
            labels.insert(key.to_string(), value.into());
        }
    }
    labels
}

/// The labels every envelope one member produces carries.
///
/// The sibling's own — its run and the member within it, which together are what
/// an `interrupt` addresses a turn by — plus the node and step this run is
/// acting out. Those two are stated rather than echoed: a node with no `--label`
/// of its own still belongs to one.
fn member_labels(
    args: &[String],
    node: &str,
    step: Option<&str>,
) -> serde_json::Map<String, serde_json::Value> {
    let mut labels = stamped(args);
    labels.insert("member".to_string(), WORKER.into());
    labels.insert("onepipeline.node".to_string(), node.into());
    if let Some(step) = step {
        labels.insert("onepipeline.step".to_string(), step.into());
    }
    labels
}

/// This graph run's own id, which is not the id of the run that started it.
fn graph_run() -> String {
    format!("fake-graph-{}", std::process::id())
}

/// The stream every envelope of this run carries.
///
/// The envelope's `stream` is "a unique id per producing process", and the real
/// sibling mints one from the instant it started beside its pid. A pid alone is
/// not unique across a run: Windows hands a freed pid straight back, and a
/// consumer keys what it keeps of a stream — a retained report among it — by
/// the stream and its `seq`, so a later dispatch reusing an earlier one's pid
/// would be read as that one's records.
///
/// `oneagentgraph.pid` is the pid a journey has every dispatch of this double
/// stream under, as Windows hands one freed pid to the next process: the one
/// way a host whose pids only climb can be shown a dispatch that reuses an
/// earlier one's.
fn stream() -> String {
    static STARTED: std::sync::OnceLock<u128> = std::sync::OnceLock::new();
    let started = STARTED.get_or_init(|| {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |since| since.as_millis())
    });
    let pid = match fake::node_script(&fake::script_dir(), "oneagentgraph", "pid") {
        None => std::process::id(),
        Some(pid) => pid.parse().unwrap_or_else(|error| {
            fake::fail(&format!("oneagentgraph.pid is not a pid: {error}"))
        }),
    };
    format!("fake-oneagentgraph-{started}-{pid}")
}

/// Emit the turn's envelopes, as the sibling would: the tool summary from
/// inside the turn, what the turn consumed, and the settlement that stores the
/// member's full report.
///
/// Three kinds the real CLI really emits. A double that answered a dispatch
/// with a kind of its own would be an oracle for a stream nothing produces —
/// the same weakness that let every dispatch be refused while this suite stayed
/// green.
///
/// `redirected` is what an `interrupt` delivered into this turn while it ran, if
/// anything did. It rides the activity summary because that is where the sibling
/// reports what the turn is doing, and a turn that took a redirection is doing
/// something else.
fn emit(
    args: &[String],
    dir: &std::path::Path,
    key: &str,
    node: &str,
    step: Option<&str>,
    task: &str,
    redirected: Option<&str>,
) {
    let labels = member_labels(args, node, step);
    // When this turn began. Minted before its first envelope, because a turn's
    // close carries the same instant its opening did and the close is written
    // after everything in between.
    let opened = fake::now();
    let stepped_clock = dir.join(format!("{key}.clock-stepped")).exists();
    let duplicate_seq = dir.join(format!("{key}.duplicate-seq")).exists();
    // A producer whose host clock was stepped **backwards** between two records
    // it wrote: its `seq` still runs forward, because a producer knows what
    // order it wrote things in, but its timestamps no longer agree with that.
    // Real, and not rare — a clock correction under a running process does it —
    // and it is the case a consumer sorting by `ts` gets wrong. Only when
    // scripted; every other journey wants an ordinary clock.
    //
    // The earlier stamp is far enough back to be unambiguous: a reader ordering
    // by the clock puts this record before everything, which is exactly the
    // reordering the merge must not do inside one stream.
    const STEPPED_BACK: &str = "2001-01-01T00:00:00.000Z";
    let stamp = move |seq: u64| match (stepped_clock, seq) {
        (true, 3) => STEPPED_BACK.to_string(),
        _ => fake::now(),
    };
    let envelope = |seq: u64, kind: oneagentgraph::event::EventKind, payload: serde_json::Value| {
        println!(
            "{}",
            serde_json::json!({
                "v": 1,
                "ts": if kind == oneagentgraph::event::EventKind::MemberSettled
                    && dir.join(format!("{key}.settlement-clock-stepped")).exists() {
                    STEPPED_BACK.to_string()
                } else { stamp(seq) },
                "stream": stream(),
                "seq": seq,
                "source": "agentgraph",
                "kind": kind.as_str(),
                "labels": stamp_session(&labels, &stream(), kind),
                "payload": payload,
            })
        );
    };

    if let Some(opening) = asked(dir, key) {
        envelope(1, oneagentgraph::event::EventKind::TurnStarted, opening);
    }
    if let Some(activity) = referenced(dir, key) {
        envelope(2, oneagentgraph::event::EventKind::TurnActivity, activity);
    } else {
        envelope(
            2,
            oneagentgraph::event::EventKind::TurnActivity,
            serde_json::json!({
                "kind": "tool_call",
                "name": "bash",
                "detail": "echo the turn ran",
                "message": "the dispatch ran",
                // Echoed so a test can assert the task prose the node was given,
                // including the rendered planner-context section.
                "task": task,
                "dir": fake::flag(args, "--dir"),
                // The scratch directory this dispatch read out of its own
                // environment, on the run's own record: a journey asserts the
                // promise from the store rather than from this program's files.
                "scratch_dir": std::env::var(SCRATCH_DIR_ENV).ok(),
                // The session whose worktree this dispatch runs in, and the runs
                // root, each as this dispatch read them out of its own environment
                // — absent where the engine handed none, for `scratch_dir`'s reason.
                "session": std::env::var(SESSION_ENV).ok(),
                "runs_dir": std::env::var(RUNS_DIR_ENV).ok(),
                // And the flow, which a dispatch is never handed: reported so a
                // journey can assert its absence from the run's own record.
                "flow": std::env::var(FLOW_ENV).ok(),
                // And who this dispatch asks its manager as, so a journey can assert
                // from the store that a real dispatch is given one and that no two
                // share it.
                //
                // llmlint: ignore[boundary_inputs_validated] reported rather than
                // checked, deliberately: a double that refused a name it did not
                // like could not show a journey an engine that handed out a bad one,
                // which is what this value exists to be asserted against. Lossy for
                // the same reason — dropping a value this host cannot read as text
                // would report it as *nothing given*, a different failure from the
                // one that happened — so absent here means no asker was given at all.
                "asker": std::env::var_os(ASKER_ENV)
                    .map(|given| given.to_string_lossy().into_owned()),
                // What this turn was told to do instead, while it was running.
                "redirected": redirected,
            }),
        );
    }
    // A producer that stamps one `seq` on two records. Only a producer in error
    // does it, and the merge has nothing to be right about beyond being stable —
    // which is exactly why it needs saying: a store that shuffled these under a
    // second reading would be a run whose record changed when it was reread.
    if duplicate_seq {
        envelope(
            2,
            oneagentgraph::event::EventKind::TurnActivity,
            serde_json::json!({
                "kind": "tool_call",
                "name": "bash",
                "detail": "echo the turn ran again",
                "message": "the dispatch ran again",
            }),
        );
    }
    // The turn's own words, scripted only in length. Refused above [`SAYABLE`]
    // rather than allocated: a number that large is a typo, and honouring one
    // exhausts the host instead of failing the journey.
    let said = match fake::node_script(dir, key, "said-bytes") {
        None => SAID.to_string(),
        Some(bytes) => match bytes.trim().parse::<usize>() {
            Ok(bytes) if bytes <= SAYABLE => "s".repeat(bytes),
            Ok(bytes) => fake::fail(&format!(
                "{key}.said-bytes asks for {bytes} bytes; nothing past {SAYABLE} says \
                 anything a payload bound does not already"
            )),
            Err(error) => fake::fail(&format!("{key}.said-bytes is not a byte count: {error}")),
        },
    };
    envelope(
        3,
        oneagentgraph::event::EventKind::TurnMessage,
        // Through the sibling's **own** payload type: `truncated` is that
        // library's statement about its own field, and this double publishes
        // what it really did — it does not cut, so it does not claim to. What
        // happens to an over-long text after this is the *relay*'s to decide,
        // and a double that pre-cut it would answer that question for the code
        // under test.
        match serde_json::to_value(oneagentgraph::event::TurnMessage {
            chars: None,
            domain: None,
            transcript: None,
            turn: 1,
            role: oneagentgraph::event::Party::Assistant.as_str().to_string(),
            text: Some(said),
            truncated: false,
            // The agent's own words: none of the sibling's three origins names
            // them, so the sibling stamps nothing and so does this double.
            origin: None,
        }) {
            Ok(payload) => payload,
            Err(error) => fake::fail(&format!("a turn message is not an object: {error}")),
        },
    );
    // Where this turn's conversation was written down. Published per oneharness
    // invocation, as the real member publishes it, and before the turn it
    // belongs to completes — one per side per turn, which is what pairs with
    // the candidates that side's chain stepped past.
    for (offset, invocation) in served_invocations(dir, key).iter().enumerate() {
        publish_oneharness_session(&labels, node, offset, invocation);
    }
    let judged = scripted_decisions(dir, key);
    let report = report_of(args, task, node, scripted_verdicts(dir, key), &judged);
    envelope(
        4,
        oneagentgraph::event::EventKind::TurnCompleted,
        // Through the sibling's own payload type, so this closes **one** turn
        // the way that library closes one — the turn and the party its opening
        // named, over the interval it ran, on that turn's own account. The
        // usage crosses the same boundary: the report's figures are already in
        // the spelling the sibling declares, and reading them into its type is
        // what fails here rather than downstream if either moves.
        match serde_json::to_value(oneagentgraph::event::TurnCompleted {
            domain: None,
            turn: 1,
            role: oneagentgraph::event::Party::Assistant.as_str().to_string(),
            usage: serde_json::from_value(report["usage"].clone()).unwrap_or_else(|error| {
                fake::fail(&format!("this double's report has no usage: {error}"))
            }),
            started_at: opened,
            finished_at: fake::now(),
        }) {
            Ok(payload) => payload,
            Err(error) => fake::fail(&format!("a turn close is not an object: {error}")),
        },
    );
    // What each judge of a panel decided about the turn that just closed, one
    // envelope per judge in the panel's list order — published where the real
    // member publishes them, after the worker turn's close and before the
    // settlement, and only where the script names a panel: a member judged by
    // a bare harness side publishes none, and neither does this double.
    for (offset, decided) in judged.iter().enumerate() {
        envelope(
            FIRST_JUDGE_SEQ + offset as u64,
            oneagentgraph::event::EventKind::JudgeDecided,
            match serde_json::to_value(decided) {
                Ok(payload) => payload,
                Err(error) => fake::fail(&format!("a judge decision is not an object: {error}")),
            },
        );
    }
    let settled_seq = FIRST_JUDGE_SEQ + judged.len() as u64;
    // Records this producer publishes **out of its own order**, when a scenario
    // asks for them. A producer's `seq` is its own statement of the order it
    // wrote things in and its stamps do not have to agree with it: the real
    // sibling's `oneharness-session` record is published out of band and stamped
    // when its session *opened*, so it reaches a consumer behind records already
    // written. A consumer folding this stream one record at a time has to place
    // each arrival somewhere or read the stream again, and this is what asks it
    // to.
    for record in out_of_order(dir, key) {
        let (ms, seq) = (record.ms, record.seq);
        let kind = oneagentgraph::event::EventKind::TurnActivity;
        println!(
            "{}",
            serde_json::json!({
                "v": 1,
                "ts": fake::moved_by(ms),
                "stream": stream(),
                "seq": seq,
                "source": "agentgraph",
                "kind": kind.as_str(),
                "labels": stamp_session(&labels, &stream(), kind),
                "payload": {
                    "kind": "tool_call",
                    "name": "bash",
                    "detail": "echo out of this producer's own order",
                    "message": format!("published at {ms}ms under seq {seq}"),
                },
            })
        );
    }
    // The report is *stored*, and the settlement says where — the sibling's own
    // contract, and the only reason a turn's tools and words survive the
    // process that produced them. Under a directory of this member's own,
    // named exactly as the real library names it: a consumer only reads a
    // `report_path` that names the file `oneagentgraph` itself writes.
    let path = fake::script_dir()
        .join("reports")
        .join(format!("{}-{}", fake::segment(node), std::process::id()))
        .join(oneagentgraph::member::REPORT_FILE);
    // Where the settlement says the report went. Each branch is a real thing a
    // producer — or something wearing one's clothes — can put on that line, and
    // a consumer has to tell every one of them from a report it may read.
    let scripted = |name: &str| fake::script_dir().join(name).exists();
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let named = if scripted("report.elsewhere") {
        // A readable file the producing library never writes, under a name
        // nothing should follow.
        let planted = path.with_file_name("notes.json");
        let _ = std::fs::write(&planted, PLANTED);
        Some(planted)
    } else if scripted("report.symlink") {
        // A path wearing the producer's own file name that *delivers* another
        // file. The one case a name check alone cannot catch.
        let secret = path.with_file_name("secret.json");
        let _ = std::fs::write(&secret, PLANTED);
        let link = path.with_file_name("linked");
        let _ = std::fs::create_dir_all(&link);
        let link = link.join(oneagentgraph::member::REPORT_FILE);
        let _ = std::fs::remove_file(&link);
        #[cfg(unix)]
        let made = std::os::unix::fs::symlink(&secret, &link);
        #[cfg(windows)]
        let made = std::os::windows::fs::symlink_file(&secret, &link);
        made.is_ok().then_some(link)
    } else if scripted("report.directory") {
        // A path that is not a file at all, wearing the report's name.
        let dir = path.with_file_name("as-a-directory");
        let _ = std::fs::create_dir_all(dir.join(oneagentgraph::member::REPORT_FILE));
        Some(dir.join(oneagentgraph::member::REPORT_FILE))
    } else if scripted("report.oversize") {
        // Far past what a consumer will copy. Claimed rather than written: the
        // bound is on the size the filesystem reports, and writing the bytes
        // would be a slow way to say the same thing.
        let _ = std::fs::write(&path, PLANTED);
        let sized = std::fs::OpenOptions::new().write(true).open(&path);
        if let Ok(file) = sized {
            let _ = file.set_len(64 * 1024 * 1024);
        }
        Some(path.clone())
    } else if scripted("report.missing") {
        // A member that settled on a machine whose scratch this reader cannot
        // reach: the settlement names where the report went and nothing wrote
        // one there. The evidence is missing, not the settlement.
        Some(path.clone())
    } else {
        // A report document a harness produced without a transcript: the
        // verdict fields the settlement reads inline, and nothing else.
        let document = if scripted("report.bare") {
            serde_json::json!({"completion_reason": "done_when_met", "verdicts": []})
        } else {
            report.clone()
        };
        std::fs::write(&path, document.to_string())
            .is_ok()
            .then(|| path.clone())
    };
    // llmlint: ignore-block[contracts_have_one_source_or_a_drift_gate] the producer spells
    // both of these keys as literals inside a private function of its own — it declares no
    // type, and no constant, for the settlement payload or for the report document it copies
    // from — so there is no item to import and no source to share, and restating what the
    // producer restates is what a double *is*. The reconciling gate is a journey, as it is
    // for `RUN_ID_ENV` in `crates/testfakes/src/lib.rs`: either spelling drifting leaves a
    // judged node with no verdict line, and
    // `a_node_that_failed_on_a_judge_verdict_says_why_and_names_no_provider` in
    // `tests/e2e/views.rs` fails.
    envelope(
        settled_seq,
        oneagentgraph::event::EventKind::MemberSettled,
        serde_json::json!({
            "completed": true,
            // The report's **own** verdicts, copied onto the settlement exactly
            // as the real member copies them: a consumer reads what failed a
            // node's judge off this line, and a double that published an empty
            // list beside a report that carried verdicts would be an oracle for
            // a settlement nothing writes.
            "verdict": report.get("verdicts").cloned()
                .unwrap_or(serde_json::Value::Array(Vec::new())),
            "completion_reason": "done_when_met",
            "report_path": named.map(|path| path.display().to_string()),
        }),
    );
    // llmlint: ignore-end[contracts_have_one_source_or_a_drift_gate]
}

/// Every oneharness invocation this dispatch's member actually ran.
///
/// Scripted `<key>.served`, one `ROLE TURN IDENTITY` per line. With nothing
/// scripted it is the one invocation an ordinary turn makes — the agent side's
/// first — which is what every other journey here expects of a dispatch.
///
/// The role goes through the sibling's **own** [`Role`], so the script's grammar
/// is that library's spelling rather than a copy of it that keeps parsing after
/// a rename, and a line that is not three columns is fatal: a script read
/// leniently would publish an invocation the test author did not write, and a
/// double that publishes something other than what its script says is an oracle
/// for nothing.
///
/// [`Role`]: oneagentgraph::event::Role
fn served_invocations(
    dir: &std::path::Path,
    key: &str,
) -> Vec<(oneagentgraph::event::Role, u64, String)> {
    let Some(script) = fake::node_script(dir, key, "served") else {
        return vec![(
            oneagentgraph::event::Role::Agent,
            1,
            "fake-provider/claude-code".to_string(),
        )];
    };
    script
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| {
            let mut columns = line.split_whitespace();
            let (Some(role), Some(turn), Some(identity), None) = (
                columns.next(),
                columns.next(),
                columns.next(),
                columns.next(),
            ) else {
                fake::fail(&format!(
                    "a `.served` line reads {line:?}, which is not `ROLE TURN IDENTITY`"
                ));
            };
            let role = serde_json::from_value::<oneagentgraph::event::Role>(role.into())
                .unwrap_or_else(|error| {
                    fake::fail(&format!(
                        "a `.served` line names the role {role:?}: {error}"
                    ))
                });
            (role, scripted_turn(".served", turn), identity.to_string())
        })
        .collect()
}

/// A scripted turn number, which a member counts from **one**.
///
/// `0` is refused with everything else that is not a turn: the producer numbers
/// a side's turns from the first one it ran, so a record stamped `0` is one no
/// member publishes — and a double that wrote it would be an oracle for a
/// protocol nothing speaks.
fn scripted_turn(script: &str, turn: &str) -> u64 {
    match turn.parse::<u64>() {
        Ok(turn) if turn > 0 => turn,
        _ => fake::fail(&format!(
            "a `{script}` line names the turn {turn:?}, which is not a turn number: a member \
             counts its turns from one"
        )),
    }
}

/// The verdicts this dispatch's member settles with.
///
/// Scripted `<key>.verdict`, one `VALUE|CRITERION|REASON` per line. `VALUE` is
/// one of three things a settlement really carries:
///
/// - `true` / `false` — a **boolean** verdict, the only kind onejudge fails a
///   run over.
/// - a number — a **numeric** verdict, which onejudge reports and gates nothing
///   on, so a consumer that named one as the reason a node failed would be
///   pointing at a score that failed nothing.
/// - `?` — a record that is **not** one of onejudge's verdicts at all, which is
///   what a producer newer than this build writes.
///
/// Nothing scripted is a member that was scored against nothing, which is what
/// every other journey here settles as.
///
/// Pipe-separated rather than by whitespace, because a judge's reason is a
/// sentence and splitting it on spaces would keep only its first word.
fn scripted_verdicts(dir: &std::path::Path, key: &str) -> Vec<serde_json::Value> {
    let Some(script) = fake::node_script(dir, key, "verdict") else {
        return Vec::new();
    };
    script
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| {
            let mut columns = line.split('|');
            let (Some(value), Some(criterion), Some(reason), None) = (
                columns.next(),
                columns.next(),
                columns.next(),
                columns.next(),
            ) else {
                fake::fail(&format!(
                    "a `.verdict` line reads {line:?}, which is not `VALUE|CRITERION|REASON`"
                ));
            };
            let (criterion, reason) = (criterion.trim(), reason.trim());
            // The one record that cannot go through the sibling's own type,
            // because what it *is* is a record this build has no reading of: a
            // criterion and a verdict with no `kind` beside them, which is the
            // shape a field renamed or added upstream would arrive in. Written
            // by hand for exactly that reason, and only for it.
            if value.trim() == "?" {
                return serde_json::json!({
                    "criterion": criterion,
                    "verdict": {"value": false, "reason": reason},
                });
            }
            // Built through **onejudge's own** `NamedVerdict`, like every other
            // sibling-owned payload this double writes: a hand-rolled object
            // here would be an independent copy of a schema that library owns,
            // and it would keep serializing after the schema moved while the
            // crate under test went on reading the old one.
            let value = scripted_value(value);
            let named = onejudge::NamedVerdict::new(
                criterion,
                match value {
                    onejudge::JudgeValue::Bool(_) => onejudge::JudgeKind::Boolean,
                    onejudge::JudgeValue::Number(_) => onejudge::JudgeKind::Numeric,
                },
                onejudge::JudgeVerdict {
                    value,
                    reason: reason.to_string(),
                    usage: None,
                },
            );
            serde_json::to_value(&named)
                .unwrap_or_else(|error| fake::fail(&format!("a verdict will not write: {error}")))
        })
        .collect()
}

/// The `seq` of the first `judge-decided` a turn publishes, right after the
/// turn's own four envelopes; the settlement takes the one after the last.
const FIRST_JUDGE_SEQ: u64 = 5;

/// The `seq` of the first session record a turn publishes, above the turn's
/// own envelopes and its settlement.
const FIRST_SESSION_SEQ: u64 = 10;

/// The most judge decisions one turn may be scripted with — derived from the
/// two starts above so the decisions and the settlement after them stay below
/// the first session record.
const MAX_JUDGE_DECISIONS: usize = (FIRST_SESSION_SEQ - FIRST_JUDGE_SEQ - 1) as usize;

/// The provider kinds a judge of a panel is one of, asked of the sibling's
/// **own** [`JudgeSide::kind`] for each of its three shapes rather than copied
/// from it — so a spelling that library changes changes here, and a field it
/// adds to a shape stops this compiling rather than reading differently.
///
/// [`JudgeSide::kind`]: oneagentgraph::config::JudgeSide::kind
fn judge_kinds() -> [&'static str; 3] {
    use oneagentgraph::config::{
        ConfigRef, JudgeCommand, JudgeHarness, JudgeLlmlint, JudgeSide, LlmlintKind,
    };
    [
        JudgeSide::Harness(JudgeHarness {
            oneharness_config: ConfigRef("oneharness.judge.toml".into()),
            model: None,
            label: None,
            settings: Default::default(),
        })
        .kind(),
        JudgeSide::Llmlint(JudgeLlmlint {
            kind: LlmlintKind::Llmlint,
            config: None,
            bin: None,
            diff_base: None,
            args: Vec::new(),
            label: None,
            settings: Default::default(),
        })
        .kind(),
        JudgeSide::Command(JudgeCommand {
            command: Vec::new(),
            label: None,
            settings: Default::default(),
        })
        .kind(),
    ]
}

/// What each judge of this member's panel decided about its one worker turn:
/// scripted `<key>.judged`, one `JUDGE|KIND|DECISION|REASON` per line in the
/// panel's list order; nothing scripted is a member no panel judged.
///
/// A malformed line is fatal rather than skipped, because a script read
/// leniently would publish a decision the test author did not write.
fn scripted_decisions(dir: &std::path::Path, key: &str) -> Vec<oneagentgraph::event::JudgeDecided> {
    // llmlint: ignore[changed_behavior_has_e2e] every refusal below is of a test author's
    // script at this double's own boundary, not behaviour a user of onepipeline can reach.
    // Two of them — a nameless judge and a kind no panel has — are driven through a real
    // dispatch in `tests/e2e/turns.rs` to prove the path itself: the node fails naming the
    // line and nothing judged reaches the journal. The other three take that same path
    // through `fake::fail`, so a journey per malformed column would prove this parser and
    // not the product.
    let Some(script) = fake::node_script(dir, key, "judged") else {
        return Vec::new();
    };
    let kinds = judge_kinds();
    let decided: Vec<_> = script
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| {
            let mut columns = line.split('|');
            let (Some(judge), Some(kind), Some(decision), Some(reason), None) = (
                columns.next(),
                columns.next(),
                columns.next(),
                columns.next(),
                columns.next(),
            ) else {
                fake::fail(&format!(
                    "a `.judged` line reads {line:?}, which is not `JUDGE|KIND|DECISION|REASON`"
                ));
            };
            let decision: onejudge::Decision =
                serde_json::from_value(serde_json::Value::String(decision.trim().to_string()))
                    .unwrap_or_else(|error| {
                        fake::fail(&format!(
                            "a `.judged` line names the decision {decision:?}, which onejudge \
                             does not spell: {error}"
                        ))
                    });
            let judge = judge.trim();
            if judge.is_empty() {
                fake::fail(&format!(
                    "a `.judged` line reads {line:?}, which names no judge"
                ));
            }
            let kind = kind.trim();
            if !kinds.contains(&kind) {
                fake::fail(&format!(
                    "a `.judged` line names the judge kind {kind:?}, which is none of {kinds:?}"
                ));
            }
            oneagentgraph::event::JudgeDecided {
                domain: None,
                turn: 1,
                judge: judge.to_string(),
                kind: kind.to_string(),
                decision: decision.as_str().to_string(),
                reason: reason.trim().to_string(),
                truncated: false,
            }
        })
        .collect();
    if decided.len() > MAX_JUDGE_DECISIONS {
        fake::fail(&format!(
            "{key}.judged names {} judges; nothing past {MAX_JUDGE_DECISIONS} says anything a \
             panel does not already",
            decided.len()
        ));
    }
    decided
}

/// A scripted `VALUE`, read as `true`, `false`, or a score.
///
/// A word that is none of the three is fatal: a script read leniently would
/// settle a member on a verdict the test author did not write, and a double that
/// publishes something other than what its script says is an oracle for nothing.
fn scripted_value(value: &str) -> onejudge::JudgeValue {
    let value = value.trim();
    if let Ok(boolean) = value.parse::<bool>() {
        return onejudge::JudgeValue::Bool(boolean);
    }
    let Ok(score) = value.parse::<f64>() else {
        fake::fail(&format!(
            "a `.verdict` line names the value {value:?}, which is not `true`, `false`, a score, \
             or `?`"
        ));
    };
    onejudge::JudgeValue::Number(score)
}

/// Publish where this turn's oneharness invocation wrote its conversation down.
///
/// The pointer a consumer renders an agent's actual transcript from, and the
/// half of the session contract that is not a label: the payload names the
/// history record and the three arguments its reader takes, and the artifact
/// beside it is that record, under the `kind` the sibling names it by.
///
/// Built through the sibling's **own** [`OneharnessSession`] and [`Artifact`]
/// types — like [`refuse_candidates`] above, and for the same reason: a
/// hand-rolled object here would be a second reading of a schema that library
/// owns, and it would keep serializing after the schema moved.
///
/// The record is really written, into this double's own scratch, so the artifact
/// reference names a file that exists and has a size. A consumer that followed
/// the path it was handed finds a conversation there rather than nothing.
///
/// [`OneharnessSession`]: oneagentgraph::event::OneharnessSession
/// [`Artifact`]: oneagentgraph::event::Artifact
fn publish_oneharness_session(
    labels: &serde_json::Map<String, serde_json::Value>,
    node: &str,
    offset: usize,
    invocation: &(oneagentgraph::event::Role, u64, String),
) {
    let (role, turn, identity) = invocation;
    let record = format!("{}-{}-{offset}", fake::segment(node), std::process::id());
    let store = fake::script_dir().join("history");
    let project = "fake-project";
    let path = store.join(project).join(format!("{record}.jsonl"));
    if let Some(parent) = path.parent() {
        if let Err(error) = std::fs::create_dir_all(parent) {
            fake::fail(&format!(
                "cannot make {} to write a session into: {error}",
                parent.display()
            ));
        }
    }
    // One conversation, in the shape oneharness records one. Written rather
    // than claimed: a reference to a file nobody wrote is the missing-evidence
    // scenario, and this is not it.
    let conversation =
        serde_json::json!({"role": "assistant", "content": "Ran what the task asked for."});
    let body = format!("{conversation}\n");
    if let Err(error) = std::fs::write(&path, &body) {
        fake::fail(&format!("cannot write {}: {error}", path.display()));
    }
    let session = oneagentgraph::event::OneharnessSession {
        domain: None,
        role: *role,
        turn: *turn,
        identity: identity.clone(),
        session_id: Some(format!("fake-harness-{record}")),
        history_id: record.clone(),
        history_dir: store.display().to_string(),
        history_project: project.to_string(),
        history_session: record.clone(),
        truncated: false,
    };
    let artifact = oneagentgraph::event::Artifact {
        // The payload's own `history_id`, because the sibling's contract is that
        // the record the invocation wrote *is* the artifact beside it.
        id: record,
        kind: oneagentgraph::event::ONEHARNESS_SESSION_ARTIFACT.to_string(),
        bytes: body.len() as u64,
    };
    let kind = oneagentgraph::event::EventKind::OneharnessSession;
    // Through `publish` rather than `println!`: the reader on the other end can
    // go away, and a driver that stopped waiting closes the pipe. That is an
    // ordinary I/O error, and unwinding out of it would reach a test as a double
    // that crashed.
    publish(&serde_json::json!({
        "v": 1,
        "ts": fake::now(),
        "stream": stream(),
        // Above the turn's own envelopes and below the candidates a chain
        // stepped past, so no reader can take it for either. One per
        // invocation, because a producer's seq is its own statement of the
        // order it wrote things in and two records cannot share one.
        "seq": FIRST_SESSION_SEQ + offset as u64,
        "source": "agentgraph",
        "kind": kind.as_str(),
        // No conversation on it: the record *names* one, and a consumer that
        // read this as a transcript turn would render the pointer beside the
        // thing it points at.
        "labels": stamp_session(labels, &stream(), kind),
        "payload": match serde_json::to_value(&session) {
            Ok(payload) => payload,
            Err(error) => fake::fail(&format!("a session is not an object: {error}")),
        },
        "artifacts": [match serde_json::to_value(&artifact) {
            Ok(artifact) => artifact,
            Err(error) => fake::fail(&format!("an artifact is not an object: {error}")),
        }],
    }));
}

/// Read the drafting graph's declared schema through the producer's own types
/// and validator, so a test answer cannot claim to conform to a different shape.
fn drafting_schema(args: &[String]) -> oneharness_core::domain::structured::Schema {
    let graph = std::path::Path::new(&args[1]);
    let read = |path: &std::path::Path| {
        std::fs::read_to_string(path)
            .unwrap_or_else(|error| fake::fail(&format!("cannot read {}: {error}", path.display())))
    };
    let configured: oneagentgraph::config::GraphConfig =
        onepipeline_testfakes::yaml::from_str(&read(graph))
            .unwrap_or_else(|error| fake::fail(&format!("the drafting graph is invalid: {error}")));
    let harness = configured
        .members
        .values()
        .find_map(|member| match member {
            oneagentgraph::config::Member::Oneharness(member) => Some(&member.oneharness_config.0),
            oneagentgraph::config::Member::Onejudge(_) => None,
        })
        .unwrap_or_else(|| fake::fail("the drafting graph has no single-sided member"));
    let config_path = graph
        .parent()
        .unwrap_or_else(|| std::path::Path::new("."))
        .join(harness);
    let config = oneharness_core::domain::config::parse(&read(&config_path))
        .unwrap_or_else(|error| fake::fail(&format!("the drafting config is invalid: {error}")));
    let schema = config
        .schema_file
        .unwrap_or_else(|| fake::fail("the drafting config declares no schema_file"));
    let path = config_path
        .parent()
        .unwrap_or_else(|| std::path::Path::new("."))
        .join(schema);
    oneharness_core::domain::structured::Schema::compile(&read(&path))
        .unwrap_or_else(|error| fake::fail(&format!("the drafting schema is invalid: {error}")))
}

/// The report a settled member stores.
///
/// Two-party, because the shipped node-scope graph's `worker` is a two-party
/// member: its agent side does the work and its judge side supervises it, and
/// the split between what each spent is what the report carries and nothing on
/// the wire does.
///
/// A **drafting** dispatch's member is single-sided instead, and its graph asks
/// oneharness for an answer validated against a schema — so its report carries
/// the run's per-harness `results`, and the validated answer is at
/// `results[].structured` of the one that ran. That is the channel this stack
/// reads a drafted change request body out of, so it is what this double
/// answers a `pr-author` dispatch with.
///
/// `judged` is what the member published as `judge-decided`, recorded on the
/// report under the key and shape onejudge's own `Report` writes — nothing for
/// a member no panel judged.
fn report_of(
    args: &[String],
    task: &str,
    node: &str,
    verdicts: Vec<serde_json::Value>,
    judged: &[oneagentgraph::event::JudgeDecided],
) -> serde_json::Value {
    if let Some(answer) = fake::replied_answer(task, &fake::script_dir()) {
        // Validated against the reply graph's own schema, as the producer validates.
        let schema = drafting_schema(args);
        let dir = fake::script_dir();
        let mut results = Vec::new();
        // `review-reply.refused-first`: a first harness's answer, held to the same schema,
        // ahead of the one composed — the result a reader must step past when it refuses.
        if let Some(first) = fake::node_script(&dir, "review-reply", "refused-first") {
            let first: serde_json::Value = serde_json::from_str(&first).unwrap_or_else(|error| {
                fake::fail(&format!("review-reply.refused-first is not JSON: {error}"))
            });
            results.push(serde_json::json!({
                "harness": "codex", "status": "ok", "text": "Drafted something else.",
                "schema_valid": schema.validate(&first).is_ok(), "structured": first,
            }));
        }
        // `review-reply.unanswered`: the turn ended without a structured answer at all.
        results.push(
            if fake::node_script(&dir, "review-reply", "unanswered").is_some() {
                serde_json::json!({
                    "harness": "claude-code", "status": "ok", "text": "I could not draft.",
                    "structured": null, "schema_valid": null,
                })
            } else {
                serde_json::json!({
                    "harness": "claude-code", "status": "ok", "text": "Drafted the replies.",
                    "schema_valid": schema.validate(&answer).is_ok(), "structured": answer,
                })
            },
        );
        return serde_json::json!({
            "schema_version": "0.6",
            "results": results,
            "usage": {"input_tokens": 30, "output_tokens": 15, "cost_usd": 0.01},
        });
    }
    if let Some(answer) = drafted_answer(task, &fake::script_dir()) {
        // A candidate the identity chain stepped past: it ran nothing, so it
        // answered nothing, and a consumer that read the first entry rather than
        // the one that ran would find no body here.
        let stepped_past = serde_json::json!({
            "harness": "codex", "status": "skipped", "text": null,
            "structured": null, "schema_valid": null,
        });
        let answered = |harness: &str, body: &str, schema_valid: bool| {
            serde_json::json!({
                "harness": harness, "status": "ok",
                "text": "Drafted the change request's body.",
                "structured": {"body": body}, "schema_valid": schema_valid,
            })
        };
        // The wire shape is a value and a flag per candidate, and only three of
        // their four combinations mean anything — which is what [`Drafted`] is:
        // the flag is derived from the answer here rather than scripted beside
        // it. A blank answer is written as the **chain** that produces one in
        // practice: an identity whose answer the schema refused, and the next
        // one, which conformed and put nothing in it. A consumer that stopped at
        // the refusal would report a schema that is working as the fault.
        // `pr-author.title-check` is the `title_check` a drafter answers beside its
        // body — a JSON value written verbatim, so a journey states a `keeps`, a
        // `replaced` naming a subject, or a verdict no reader accepts — and nothing
        // where it is not scripted, which is every drafter written before the field.
        // `<node>.pr-author.title-check` is the one node's drafter's, ahead of it, so
        // drafters answering differently can be dispatched at once.
        let checked = |mut answered: serde_json::Value| {
            let dir = fake::script_dir();
            let own = format!("{node}.pr-author");
            let scripted = fake::node_script(&dir, &own, "title-check")
                .map(|check| (format!("{own}.title-check"), check))
                .or_else(|| {
                    fake::node_script(&dir, "pr-author", "title-check")
                        .map(|check| ("pr-author.title-check".to_owned(), check))
                });
            if let Some((name, check)) = scripted {
                let check: serde_json::Value = serde_json::from_str(&check)
                    .unwrap_or_else(|error| fake::fail(&format!("{name} is not JSON: {error}")));
                answered["structured"]["title_check"] = check;
            }
            // The producer's flag is the configured schema's answer, including
            // the new title check, rather than a promise fabricated by the double.
            answered["schema_valid"] = serde_json::json!(drafting_schema(args)
                .validate(&answered["structured"])
                .is_ok());
            answered
        };
        let results = match &answer {
            Drafted::Body(body) => vec![stepped_past, checked(answered("claude-code", body, true))],
            Drafted::SchemaRefused(attempted) => {
                vec![stepped_past, answered("claude-code", attempted, false)]
            }
            Drafted::Bodyless => vec![
                stepped_past,
                answered("codex", "half a bo", false),
                answered("claude-code", "", true),
            ],
        };
        return serde_json::json!({
            "schema_version": "0.6",
            "results": results,
            "usage": {"input_tokens": 40, "output_tokens": 20, "cost_usd": 0.01},
        });
    }
    let mut report = serde_json::json!({
        "schema_version": onejudge::SCHEMA_VERSION,
        "transcript": {"messages": [
            {"role": "user", "content": task},
            {"role": "assistant", "content": SAID, "events": [
                {"kind": "tool_call", "name": "bash",
                 "input": {"command": "echo the turn ran"}, "index": 0},
            ]},
        ]},
        // The key `oneagentgraph`'s own member reads a settlement's verdicts out
        // of, spelled as it spells it.
        //
        // llmlint: ignore-block[contracts_have_one_source_or_a_drift_gate] the producer
        // reads this key as a literal inside a private function of its own, so a double
        // that imitates it has no item to import and no source to share. Held by the same
        // journey as the settlement key above.
        "verdicts": verdicts,
        // llmlint: ignore-end[contracts_have_one_source_or_a_drift_gate]
        "completion_reason": "done_when_met",
        "usage": {
            "input_tokens": 1_200, "output_tokens": 340,
            "cache_read_tokens": 900, "cache_write_tokens": 120, "cost_usd": 0.42,
        },
        "telemetry": {
            "wall_ms": 1_000,
            "agent": {"model_ms": 800, "usage": {
                "input_tokens": 1_000, "output_tokens": 300,
                "cache_read_tokens": 900, "cache_write_tokens": 120, "cost_usd": 0.40,
            }},
            "judge": {"model_ms": 100, "usage": {
                "input_tokens": 200, "output_tokens": 40, "cost_usd": 0.02,
            }},
            "orchestration_ms": 100,
            "sessions": [],
        },
    });
    if !judged.is_empty() {
        let turn = onejudge::JudgedTurn {
            turn: 1,
            decisions: judged
                .iter()
                .map(|decided| onejudge::JudgeDecision {
                    judge: decided.judge.clone(),
                    kind: decided.kind.clone(),
                    decision: serde_json::from_value(serde_json::Value::String(
                        decided.decision.clone(),
                    ))
                    .unwrap_or_else(|error| {
                        fake::fail(&format!("a published decision is not onejudge's: {error}"))
                    }),
                    reason: decided.reason.clone(),
                    // What a relayed `judge-decided` does not carry — the judge's
                    // labels, run, posture and tool events — is left as onejudge
                    // writes it for a judge that stated none.
                    labels: std::collections::BTreeMap::new(),
                    run_id: None,
                    posture: None,
                    events: Vec::new(),
                })
                .collect(),
        };
        // The key is read off the sibling's own report rather than spelled
        // here: whatever an otherwise-empty `Report` carrying this turn writes
        // that one carrying none does not is what the decisions are recorded
        // under, so a key that library renames is followed rather than kept.
        let mut typed =
            onejudge::Report::new(onejudge::Transcript::default(), Vec::new(), None, false);
        let bare = serde_json::to_value(&typed)
            .unwrap_or_else(|error| fake::fail(&format!("a bare report will not write: {error}")));
        typed.judge_decisions = vec![turn];
        let carrying = serde_json::to_value(&typed).unwrap_or_else(|error| {
            fake::fail(&format!("a judged report will not write: {error}"))
        });
        let Some(carrying) = carrying.as_object() else {
            fake::fail("onejudge's report is not an object");
        };
        let mut added = carrying
            .iter()
            .filter(|(key, value)| bare.get(key.as_str()) != Some(value));
        let Some((key, decisions)) = added.next() else {
            fake::fail("a report carrying a judged turn writes nothing a bare one does not");
        };
        if added.next().is_some() {
            fake::fail(
                "a report carrying a judged turn writes more than one key a bare one does not",
            );
        }
        report[key.as_str()] = decisions.clone();
    }
    report
}

/// What a `pr-author` dispatch's turn answered with.
///
/// Three answers rather than a body and a flag beside it, because only three of
/// that pair's four combinations mean anything: prose the schema accepted, prose
/// it refused, and an answer inside the schema with nothing in it. The fourth —
/// a refused answer that is nonetheless the body to publish — is a state the
/// consumer must never see, so this double cannot script one.
enum Drafted {
    /// A validated answer carrying the prose the change request opens with.
    Body(String),
    /// An answer the schema **refused**, holding the value the turn last
    /// attempted — which the real library retains beside the flag, so a consumer
    /// reading `structured` without reading the flag would publish prose that
    /// never validated.
    SchemaRefused(String),
    /// An answer that conformed to the schema and put no body in it, which is a
    /// drafter to correct rather than a schema.
    Bodyless,
}

/// The answer a `pr-author` dispatch gives.
///
/// Recognised by the task this crate composes for a drafting dispatch and by
/// nothing else, so an ordinary node's dispatch never answers as one — and
/// `None` is exactly that: a dispatch which is not a drafting one, whose report
/// is the two-party transcript every other member settles with.
///
/// Each of the three is scripted, because each is a different ending for the run
/// that asked and they take three different fixes: `pr-author.body` is the prose
/// a journey reads back out of the change request and is the default where
/// nothing is scripted, `pr-author.unschematic` is the refused answer, and
/// `pr-author.bodyless` is the conforming one with nothing in it.
fn drafted_answer(task: &str, dir: &std::path::Path) -> Option<Drafted> {
    if !task.starts_with("Read this branch's diff") {
        return None;
    }
    if dir.join("pr-author.unschematic").exists() {
        return Some(Drafted::SchemaRefused("half a bo".to_string()));
    }
    if dir.join("pr-author.bodyless").exists() {
        return Some(Drafted::Bodyless);
    }
    // `pr-author.body-anew` is a body that differs every time it is drafted, for
    // the journey about a closeout that runs twice on one branch: a fixed body
    // rewritten onto a change request is indistinguishable from one left alone.
    if let Some(body) = fake::node_script(dir, "pr-author", "body-anew") {
        let nth = fake::count(dir, "pr-author.body-anew");
        return Some(Drafted::Body(format!("{body}\ndraft {nth}\n")));
    }
    Some(Drafted::Body(
        fake::node_script(dir, "pr-author", "body")
            .unwrap_or_else(|| "## What\nDrafted from the diff.".to_string()),
    ))
}
