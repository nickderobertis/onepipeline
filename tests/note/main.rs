//! Where a manager's note lands: in the live conversation, in both parties' hands,
//! and in the bar its judge decides against — or nowhere, said out loud.
//!
//! **Its own test binary and its own Nx project**, `onepipeline-note-journeys`,
//! because each journey starts a real two-party conversation and holds one side's
//! turn open — the most expensive shape this repository runs.
//!
//! Two things about that split are not recoverable from the files that make it.
//! The 95% floor is still measured over the *whole* offline tier: the two
//! instrumented runs report nothing and one merge reports both, so splitting the
//! run does not split the floor. And `src/**` and `crates/**` cannot come out of
//! this project's inputs, however narrow the rest of them are — every journey
//! here drives the compiled binary and the doubles that crate builds, so dropping
//! either would let Nx report a cached pass over a binary that no longer exists,
//! and a hand-listed subset of `src` is the same hole with a delay on it.
//!
//! These journeys drive the **real** `oneagentgraph` and a real two-party
//! conversation, because that is the only place the claim can be made: which side
//! of a member is live, what a live turn does with a note, and what the judge is
//! shown beside the transcript are all decided there, and a double standing in for
//! the sibling would be this suite asserting its own fixture. What each journey
//! reads is what the two sides were really given — the prompts the harness under
//! them recorded — and what the run wrote down about it.
//!
//! The one thing standing in is the paid model turn, at `oneharness`'s own seam.

// llmlint: ignore-file[e2e_not_mocked] nothing between the note and the assertion is
// substituted: `oneagentgraph` is the linked library, the conversation is onejudge's own
// engine, and what is read back is the prompt each side was handed. The stand-in is the
// paid turn, one layer below both parties, exactly as `turns.rs` runs it — and it is what
// makes the conversation's shape scriptable rather than billed. `harness.rs` carries the
// same suppression and the full rationale.

#[path = "../e2e/harness.rs"]
mod harness;

use std::path::Path;
use std::time::{Duration, Instant};

use oneagentgraph::event::{Origin, TurnMessage, TurnStarted};
use onemessagebus::{Config, Layouts, LocalTransport, Transport, TransportKinds};
use onepipeline::channel::layout::{PlannerChannel, COMMANDS, PLANNER_CHANNEL, REPLIES};
use onepipeline::channel::Command;
use onepipeline::channel::Deliver;
use onepipeline::note::{deliver, deliver_with, Addressee, Delivered, Note, NoteTurn, Reached};
use onepipeline::views::RunPaths;
use serde_json::{json, Value};

use harness::{agent, lifecycle, plan_of, World, CANCEL_GRACE_ENV, REFUSED};

/// The correction a manager sends at the moment it matters: while the worker is
/// still working, and before its judge has ruled on anything.
const NOTE: &str = "the reviewer asked for a smaller diff; stop editing src/old.rs";

/// A note that changes what the finished tree must contain, rather than only how
/// the worker should go about it.
const CRITERION: &str = "`version.txt` holds `v: 2`";

/// The planner's own note a node can be launched with, rendered as observed state.
const PLANNER_CONTEXT: &str = "the fixture moved to fixtures/v2 before this node was launched";

/// The instruction the shipped judge side opens with, which is how a recorded
/// prompt says which party it was for.
///
/// The supervisor's own prompt is not relayed as any turn's instruction — a
/// supervisor turn opens on the *worker's* reply — so the only place the judge's
/// whole brief exists is the process that answered it, and this is how that
/// process's record is told from the worker's.
const SUPERVISOR_OPENING: &str = "You are the simulated USER and completion supervisor";

fn envelope(command: Value) -> String {
    json!({"version": 2, "commands": [command]}).to_string()
}

fn note_op(node: &str, addressee: &str, text: &str, criterion: Option<&str>) -> Value {
    let mut op = json!({"op": "note", "id": node, "addressee": addressee, "text": text});
    if let Some(criterion) = criterion {
        op["criterion"] = json!(criterion);
    }
    op
}

/// The same, naming both axes rather than taking their defaults.
fn note_op_with(node: &str, text: &str, deliver: &str, persist: bool) -> Value {
    let mut op = note_op(node, "worker", text, None);
    op["deliver"] = json!(deliver);
    op["persist"] = json!(persist);
    op
}

/// The instruction each turn of one node opened on, grouped by **dispatch**.
///
/// Read out of the run's own merged store rather than out of the doubles: a
/// `node-dispatched` opens a group and every `turn-started` under that node joins
/// the one it is in, so `[0]` is what the node's first dispatch was given and
/// `[1]` what the dispatch after it was. That grouping is what a claim about "the
/// node's *next* dispatch" needs and a flat list of prompts cannot give, and it
/// races nothing: the journal is ordered.
fn dispatches_of(world: &World, run: &str, node: &str) -> Vec<Vec<String>> {
    let mut dispatched: Vec<Vec<String>> = Vec::new();
    for event in world.journal(run) {
        if event["labels"]["node"] != node {
            continue;
        }
        match event["kind"].as_str() {
            Some("node-dispatched") => dispatched.push(Vec::new()),
            Some("turn-started") => {
                if let (Some(turns), Some(instruction)) =
                    (dispatched.last_mut(), instruction_of(&event))
                {
                    turns.push(instruction);
                }
            }
            _ => {}
        }
    }
    dispatched
}

/// The whole prompt one relayed `turn-started` opened its turn on, read through
/// the engine's own resolver: out of the history file a reference names, or the
/// copy a record without one carries.
fn instruction_of(event: &Value) -> Option<String> {
    let payload = event["payload"].as_object()?;
    match onepipeline::views::transcript::entry_of_record("turn-started", payload)? {
        Ok(resolved) => match resolved.text {
            onepipeline::views::transcript::Text::Instruction(instruction) => Some(instruction),
            other => panic!("a turn opening resolved to something other than a prompt: {other:?}"),
        },
        Err(unresolved) => panic!("a relayed turn opening did not resolve: {unresolved}: {event}"),
    }
}

/// Every turn one node opened, read back through the producer's own payload type.
///
/// Its `instruction` is the whole prompt the turn opened on, resolved through
/// [`instruction_of`] wherever the record references its history instead of
/// carrying a copy.
///
/// Through that type rather than by field name, because `deny_unknown_fields`
/// on it is what makes this an assertion about the *whole* payload this engine
/// relayed: a relay that stamped something of its own onto the sibling's payload
/// fails on the unknown field, and one that dropped a field fails on the missing
/// one.
fn openings_of(world: &World, run: &str, node: &str) -> Vec<TurnStarted> {
    world
        .journal(run)
        .iter()
        .filter(|event| event["labels"]["node"] == node && event["kind"] == "turn-started")
        .map(|event| {
            let mut opening: TurnStarted = serde_json::from_value(event["payload"].clone())
                .unwrap_or_else(|error| {
                    panic!("a relayed turn-started is not the payload the linked oneagentgraph declares: {error}: {event}")
                });
            opening.instruction = instruction_of(event);
            opening
        })
        .collect()
}

/// Whether one turn opened on a prompt carrying `text`.
fn carries(opening: &TurnStarted, text: &str) -> bool {
    opening
        .instruction
        .as_deref()
        .is_some_and(|instruction| instruction.contains(text))
}

/// Every word a party of one node said, read back the same way.
fn words_of(world: &World, run: &str, node: &str) -> Vec<TurnMessage> {
    world
        .journal(run)
        .iter()
        .filter(|event| event["labels"]["node"] == node && event["kind"] == "turn-message")
        .map(|event| {
            serde_json::from_value(event["payload"].clone()).unwrap_or_else(|error| {
                panic!("a relayed turn-message is not the payload the linked oneagentgraph declares: {error}: {event}")
            })
        })
        .collect()
}

/// The `note-shown` records of one node, in order: one per presentation the
/// run saw happen.
fn presentations_of(world: &World, run: &str, node: &str) -> Vec<Value> {
    world
        .events_of(run, "note-shown")
        .into_iter()
        .filter(|event| event["labels"]["node"] == node)
        .collect()
}

/// The `node-dispatched` records of one node, in order: one per dispatch.
fn dispatch_records_of(world: &World, run: &str, node: &str) -> Vec<Value> {
    world
        .events_of(run, "node-dispatched")
        .into_iter()
        .filter(|event| event["labels"]["node"] == node)
        .collect()
}

/// Start a run whose nodes are two-party members, against the real sibling.
///
/// Whatever a journey scripted before calling this is what the conversation then
/// does: the scripts are read by the doubles under the members, so they are
/// written before the run starts rather than passed in here.
fn supervised_run(world: &World, run: &str, nodes: Vec<Value>) {
    world.write_graphs();
    world.write_supervised_node_graph();
    let path = world.plan(run, &plan_of(run, nodes));
    world
        .run_on_agentgraph(&["start", &path, "--detach"])
        .exited(0);
}

/// Start a supervised run whose worker turn is held open, and wait until it is.
///
/// The judge asks once and then completes, which is the shortest conversation with
/// two decisions in it — so a note delivered into the held worker turn is in the
/// judge's hands for the *first* of them, and "before the verdict" is a claim about
/// a verdict that really came later.
fn held_conversation(world: &World, run: &str, nodes: Vec<Value>) {
    world.script(
        "judge.asks-again",
        "Run the check again and report what it said.",
    );
    world.script("turn.hold", "hold");
    supervised_run(world, run, nodes);
    world.until("the worker's turn to open", |world| {
        !world.events_of(run, "turn-started").is_empty()
    });
}

/// Start a supervised run whose **judge** turn is held open, and wait until it is.
///
/// The other half of [`held_conversation`], and the only way to offer a note while
/// the supervisor is the party taking a turn: holding the worker holds the wrong
/// party, and every turn either party takes is otherwise over in milliseconds.
fn held_judge(world: &World, run: &str, nodes: Vec<Value>) {
    world.script("judge.hold", "hold");
    supervised_run(world, run, nodes);
    world.until("the judge's turn to open", |world| {
        world.fakes.join("judge.holding").exists()
    });
}

/// Release the held turn once the note is really in its conversation's hands, or
/// once the run has recorded it without offering it to any.
///
/// The signal is the member's own: `oneagentgraph` publishes `note-admitted` once
/// a note is in the onejudge inbox, untaken, and this engine relays it into the
/// run's journal. A turn released after it ends with the note already waiting for
/// the turn's end, so the note reaches the turn it was sent to rather than
/// whichever party happened to be speaking when a timer went off. A note the run
/// carries or refuses without offering it is never admitted, and its own record
/// is the signal instead — never its envelope's answer, which a live driver
/// writes as it hands the note off, before any inbox admits it. Both are counted
/// from when this is called, so a note admitted earlier in the journey is not
/// mistaken for this one.
fn release_once_admitted(world: &World, run: &str, gates: &[&str]) -> std::thread::JoinHandle<()> {
    let journal = world.run_file(run, "events.jsonl");
    let fakes = world.fakes.clone();
    let gates: Vec<String> = gates.iter().map(|gate| (*gate).to_string()).collect();
    let (admitted_before, recorded_before) = (admissions_in(&journal), note_records_in(&journal));
    std::thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(120);
        let arrived = || {
            admissions_in(&journal) > admitted_before || note_records_in(&journal) > recorded_before
        };
        while Instant::now() < deadline && !arrived() {
            onepipeline_testfakes::profile::thread::sleep(Duration::from_millis(20));
        }
        let arrived = arrived();
        for gate in &gates {
            release(&fakes, gate);
        }
        assert!(
            arrived,
            "no note was admitted or answered in {} within 120 seconds",
            journal.display()
        );
    })
}

/// How many `note-admitted` envelopes the journal at `path` holds.
fn admissions_in(path: &Path) -> usize {
    std::fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter(|envelope| envelope["kind"] == "note-admitted")
        .count()
}

/// How many records of a note — its `note-delivered` commit or its refusal — the
/// journal at `path` holds.
fn note_records_in(path: &Path) -> usize {
    std::fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter(|event| {
            (event["kind"] == "edit-committed" || event["kind"] == "edit-rejected")
                && event["payload"]["command"]["op"] == "note"
        })
        .count()
}

/// Whether the run's durable command queue already carries a `note` op.
///
/// Read as the records it holds rather than as text: the queue is a ledger of
/// submitted envelopes, and asking a substring whether one has arrived would
/// answer yes to a note *named* inside some other op's prose. A queue file that
/// does not exist yet is the state this waits out, and is the only read failure
/// treated as one — anything else, and any record this build cannot parse as the
/// commands it is, ends the journey rather than reading as "not yet".
fn a_note_is_queued(queue: &Path) -> bool {
    let text = match std::fs::read_to_string(queue) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return false,
        Err(error) => panic!(
            "the run's command queue at {} could not be read: {error}",
            queue.display()
        ),
    };
    let mut lines = text.lines().peekable();
    let mut queued = false;
    while let Some(line) = lines.next() {
        let envelope: Value = match serde_json::from_str(line) {
            Ok(envelope) => envelope,
            // The last line, and only the last, may be an append still in
            // flight; an unreadable record before it is a queue this journey is
            // wrong about rather than one it should wait longer on.
            Err(_) if lines.peek().is_none() => break,
            Err(error) => panic!("the command queue holds an unreadable record: {error}: {line}"),
        };
        let commands: Vec<Command> = serde_json::from_value(envelope["commands"].clone())
            .unwrap_or_else(|error| {
                panic!("the command queue holds commands this build cannot read: {error}: {line}")
            });
        queued |= commands
            .iter()
            .any(|command| matches!(command, Command::Note { .. }));
    }
    queued
}

fn release(fakes: &Path, name: &str) {
    std::fs::write(fakes.join(name), "go").expect("the rendezvous is released");
}

/// Every prompt either side of the conversation was really handed, in order.
fn prompts(world: &World) -> Vec<String> {
    world
        .invocations()
        .into_iter()
        .filter(|call| call["tool"] == "oneharness-config")
        .filter_map(|call| call["args"][0].as_str().map(str::to_string))
        .collect()
}

/// The judge's, which is every prompt opening on its own brief.
fn judged(world: &World) -> Vec<String> {
    prompts(world)
        .into_iter()
        .filter(|prompt| prompt.contains(SUPERVISOR_OPENING))
        .collect()
}

/// The worker's, which is every other one.
fn worked(world: &World) -> Vec<String> {
    prompts(world)
        .into_iter()
        .filter(|prompt| !prompt.contains(SUPERVISOR_OPENING))
        .collect()
}

/// What the run recorded about the one note it committed, once it has: a live
/// driver answers the note's envelope as it hands the note off, and records the
/// note itself once its conversation answers.
fn recorded(world: &World, run: &str) -> Value {
    world.until("a note to be committed", |world| {
        world
            .events_of(run, "edit-committed")
            .iter()
            .any(|event| event["payload"]["command"]["op"] == "note")
    });
    let committed: Vec<Value> = world
        .events_of(run, "edit-committed")
        .into_iter()
        .filter(|event| event["payload"]["command"]["op"] == "note")
        .collect();
    let [one] = &committed[..] else {
        panic!(
            "the run recorded {} committed notes, not one",
            committed.len()
        );
    };
    one["payload"]["operations"][0].clone()
}

/// A note driven into a live dispatch reaches whoever is speaking, and the other
/// party has it before the judge rules on anything.
///
/// The defect this stands against is the seam that cost whole dispatches: a
/// correction delivered by interrupting the worker's turn reached the worker and
/// nobody else, and the node's own judge then reviewed against a task that never
/// mentioned it — so the worker held two instructions of equal authority and
/// resolving it took a retry that killed a live, gate-green dispatch.
///
/// So what is asserted is the pair, and its order: **both** parties were handed the
/// note, and the judge had it before the first decision it took.
#[test]
fn a_note_into_a_live_dispatch_reaches_both_parties_before_the_judges_verdict() {
    let world = World::new("note-live");
    let run = "live";
    held_conversation(&world, run, vec![agent("build", &[])]);

    let releasing = release_once_admitted(&world, run, &["turn.go", "turn.settle"]);
    let replied = world.run_with_stdin_on(
        world.agentgraph_cmd(&["reply", run]),
        &envelope(note_op("build", "worker", NOTE, None)),
    );
    releasing.join().expect("the releasing thread finishes");
    replied.exited(0).out_has("\"state\":\"applied\"");

    world.until("the run to settle", |world| {
        !world.events_of(run, "node-settled").is_empty()
    });

    // The worker had it: one of its turns opened on the note, framed as an update
    // to its own task rather than as narration beside one.
    let worker = worked(&world);
    assert!(
        worker.iter().any(|prompt| prompt.contains(NOTE)),
        "no worker turn was handed the note:\n{worker:#?}"
    );

    // And the judge had it — in the **first** decision it took, which is what
    // makes this a note that reached it before a verdict rather than after one.
    // The judge asks again before completing, so there really was a later verdict
    // for this one to be before.
    let judge = judged(&world);
    assert!(
        judge.len() >= 2,
        "the judge took {} decisions, so nothing here is 'before the verdict':\n{judge:#?}",
        judge.len()
    );
    assert!(
        judge[0].contains(NOTE),
        "the judge's first decision was taken without the note:\n{}",
        judge[0]
    );

    // And the run says which party actually took it, which is the one thing no
    // reader of the transcript can work out for itself — and which parties it
    // was put in front of, so a note for both is verifiable from this record
    // alone rather than from what the disposition is documented to imply.
    let operation = recorded(&world, run);
    assert_eq!(operation["node"], json!("build"), "{operation}");
    assert_eq!(operation["addressee"], json!("worker"), "{operation}");
    assert_eq!(operation["text"], json!(NOTE), "{operation}");
    assert_eq!(
        operation["reached"],
        json!("worker"),
        "the note reached a party the note was not delivered to first: {operation}"
    );
    // The harness under this conversation offers no control, so the default
    // `live` note could not interrupt the turn and reached it as it ended.
    assert_eq!(
        operation["turn"],
        json!("turn-end"),
        "a note to a turn that cannot be interrupted is not recorded as reaching it at its \
         end: {operation}"
    );
    assert!(
        aborted(&world).is_empty(),
        "a turn that offers no control was aborted"
    );
    // The acknowledgement confirms nothing: the conversation acknowledges a
    // reopened worker turn before that turn opens, so the record says where it
    // is routed and claims no presentation yet.
    assert!(
        operation.get("shown_to").is_none(),
        "the delivery record claims a presentation the conversation had not made: {operation}"
    );
    assert_eq!(
        operation["routed_to"],
        json!(["worker", "supervisor"]),
        "{operation}"
    );
    // Each presentation is then recorded as the stream showed it happening:
    // the worker's turn that opened on the note, and then the judge's turn
    // that answered it — in that order, and each once. Read once the driver has
    // finished writing: the delivery's answer can follow settlement, and each
    // presentation it replays is an append of its own.
    world.until(
        "the driver to finish recording the note's presentations",
        |world| !world.run_file(run, "owner.lock").exists(),
    );
    let shown = presentations_of(&world, run, "build");
    assert_eq!(
        shown
            .iter()
            .map(|event| event["payload"]["party"].clone())
            .collect::<Vec<_>>(),
        vec![json!("worker"), json!("supervisor")],
        "the presentations the run recorded are not the worker's and then the judge's:\n{shown:#?}"
    );
    assert!(
        shown
            .iter()
            .all(|event| event["payload"]["text"] == json!(NOTE)
                && event["payload"]["reached"] == json!("worker")),
        "{shown:#?}"
    );
    // And each says what it was decided from: the producer's own stamp on the
    // worker's turn, and the turn that answered it for the judge.
    assert_eq!(
        shown[0]["payload"]["evidence"],
        json!("delivered-origin"),
        "{shown:#?}"
    );
    assert_eq!(
        shown[1]["payload"]["evidence"],
        json!("answering-turn"),
        "{shown:#?}"
    );
    let worker_turn = shown[0]["payload"]["turn"].as_u64().expect("a turn");
    let judge_turn = shown[1]["payload"]["turn"].as_u64().expect("a turn");
    assert!(judge_turn >= worker_turn, "{shown:#?}");

    // And a reader of the run's own stream can tell the turn that carried the
    // manager's note from the one the simulated supervisor improvised, without
    // consulting anything outside it. This engine relays the sibling's payload
    // untouched, so the field reaching the store is the producer's own — and
    // the delivery went through the path that stamps it, which is what this
    // assertion is really about: a note handed to the conversation by any other
    // lever would arrive as the supervisor's own words.
    let openings = openings_of(&world, run, "build");
    let by_origin = |origin: Origin| -> Vec<&TurnStarted> {
        openings
            .iter()
            .filter(|opening| opening.origin == Some(origin))
            .collect()
    };
    let delivered = by_origin(Origin::Delivered);
    assert!(
        delivered.len() == 1 && carries(delivered[0], NOTE),
        "the turn that carried the manager's note is not stamped as a delivery:\n{openings:#?}"
    );
    assert_eq!(
        delivered[0].turn, worker_turn,
        "the worker's recorded presentation is not the turn the producer stamped as the \
         delivery"
    );
    let task = by_origin(Origin::Task);
    assert!(
        task.len() == 1 && task[0].turn == 1,
        "the opening turn is not stamped as the composed task:\n{openings:#?}"
    );
    let supervised = by_origin(Origin::Supervisor);
    assert!(
        !supervised.is_empty()
            && supervised
                .iter()
                .all(|opening| carries(opening, "Run the check again")),
        "the turn the supervisor sent the worker back on is not stamped as the \
         supervisor's own:\n{openings:#?}"
    );
    // The supervisor's words themselves, as they were said, carry the same
    // attribution; the worker's carry none of the three, because none names
    // them, and absent reads as unknown rather than as any of them.
    let words = words_of(&world, run, "build");
    assert!(
        words
            .iter()
            .filter(|word| word.role == "user")
            .all(|word| word.origin == Some(Origin::Supervisor))
            && words.iter().any(|word| word.role == "user"),
        "the supervisor's own words are not stamped as its own:\n{words:#?}"
    );
    assert!(
        words
            .iter()
            .filter(|word| word.role == "assistant")
            .all(|word| word.origin.is_none()),
        "the worker's words were attributed to a party that did not author them:\n{words:#?}"
    );
}

const FINDING: &str = "the fixture this node reads moved";

/// How long a held conversation's member lets its supervision go unconfirmed, in
/// seconds: short, so it publishes `member-heartbeat` every couple of seconds and
/// a journey can watch the run keep recording its latest one while a note waits.
const HEARTBEAT_BOUND_SECONDS: &str = "8";

/// The latest heartbeat the run's `liveness.json` holds for any member, as written:
/// where a driver records a dispatch member's beats, which never enter the journal.
fn latest_beat(world: &World, run: &str) -> Option<String> {
    std::fs::read(world.run_file(run, "liveness.json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        .and_then(|document| document["members"].as_array().cloned())
        .unwrap_or_default()
        .iter()
        .filter_map(|member| member["last_heartbeat_at"].as_str().map(str::to_owned))
        .max()
}

/// Wait for the run to record two more of its members' heartbeats, each later than
/// the last: the driver going on recording its dispatch across several passes.
fn two_more_beats(world: &World, run: &str, what: &str) {
    for _ in 0..2 {
        let before = latest_beat(world, run);
        world.until(what, |world| latest_beat(world, run) > before);
    }
}

/// [`held_conversation`], with the member heartbeating on a clock a journey can
/// watch.
fn held_heartbeating_conversation(world: &World, run: &str, nodes: Vec<Value>) {
    world.script("turn.hold", "hold");
    world.write_graphs();
    world.write_supervised_node_graph();
    let path = world.plan(run, &plan_of(run, nodes));
    let mut start = world.agentgraph_cmd(&["start", &path, "--detach"]);
    start.env("ONEAGENTGRAPH_HEARTBEAT_TIMEOUT", HEARTBEAT_BOUND_SECONDS);
    world.run_on(start, "start --detach").exited(0);
    world.until("the worker's turn to open", |world| {
        !world.events_of(run, "turn-started").is_empty()
    });
}

/// Submit one envelope with `reply` and leave it to its answer.
///
/// `reply` waits for the reconciler to answer the envelope, which a live driver
/// does on the pass that claims it — a live note `queued` in its receiver's inbox
/// — so the submitter runs beside the journey rather than in front of it, and a
/// journey reads the answer with [`answered`] once it has arranged what it reads
/// it against. The wait is long enough to outlast any hold.
fn submitted(
    world: &World,
    run: &str,
    envelope: &str,
) -> onepipeline_testfakes::profile::process::Child {
    use std::io::Write;
    let mut reply = world.agentgraph_cmd(&["reply", run]);
    reply
        .env("ONEPIPELINE_REPLY_TIMEOUT_SECONDS", "300")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    let mut child = reply.spawn().expect("the binary starts");
    child
        .stdin
        .take()
        .expect("stdin is piped")
        .write_all(envelope.as_bytes())
        .expect("the envelope is written");
    child
}

fn answered(child: onepipeline_testfakes::profile::process::Child) -> String {
    let output = child.wait_with_output().expect("the binary runs");
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    assert!(
        output.status.success(),
        "reply exited {:?}:\n{stdout}\n{}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
    stdout
}

/// The receipt `reply` printed, read as the JSON object entry 64 states.
fn receipt(child: onepipeline_testfakes::profile::process::Child) -> Value {
    let stdout = answered(child);
    serde_json::from_str(stdout.trim())
        .unwrap_or_else(|error| panic!("the receipt is not one JSON object: {error}: {stdout}"))
}

/// Whether `event` is the run's own record of the note at `index` of envelope
/// `id`: its `edit-committed` `note-delivered` operation, or its `edit-rejected`,
/// each naming that envelope and index.
fn is_record_of(event: &Value, id: u64, index: usize) -> bool {
    match event["kind"].as_str() {
        Some("edit-committed") => {
            event["payload"]["operations"]
                .as_array()
                .is_some_and(|operations| {
                    operations.iter().any(|operation| {
                        operation["kind"] == "note-delivered"
                            && operation["envelope"] == id
                            && operation["index"] == index
                    })
                })
        }
        Some("edit-rejected") => {
            event["payload"]["envelope"] == id && event["payload"]["index"] == index
        }
        _ => false,
    }
}

/// The run's record of the note at `index` of envelope `id`, if its receiver has
/// answered it.
fn note_record_of(world: &World, run: &str, id: u64, index: usize) -> Option<Value> {
    world
        .journal(run)
        .into_iter()
        .find(|event| is_record_of(event, id, index))
}

/// Wait for the run to record what became of the note at `index` of envelope
/// `id`, and answer that record.
fn note_recorded(world: &World, run: &str, id: u64, index: usize) -> Value {
    world.until(
        &format!("note {index} of envelope {id} to be recorded"),
        |world| note_record_of(world, run, id, index).is_some(),
    );
    note_record_of(world, run, id, index).expect("recorded")
}

/// How many records the run holds of the note at `index` of envelope `id`.
fn note_records_of(world: &World, run: &str, id: u64, index: usize) -> usize {
    world
        .journal(run)
        .iter()
        .filter(|event| is_record_of(event, id, index))
        .count()
}

/// The notes a conversation's inbox holds and has not answered yet.
///
/// Read off the run's own stream, as the member published it: each note it
/// admitted names its offer on `note-admitted`, and the answer that note later
/// gets names the same offer — a `turn-interrupted` for one a turn took or that
/// was not delivered, a `note-withdrawn` for one taken back. A note counted here
/// is one the run has **offered** and is waiting on — the exact window the
/// writer used to spend doing nothing else.
fn awaiting_an_answer(world: &World, run: &str) -> usize {
    let offers = |kind: &str| -> Vec<Value> {
        world
            .events_of(run, kind)
            .into_iter()
            .map(|event| event["payload"]["offer"].clone())
            .filter(|offer| !offer.is_null())
            .collect()
    };
    let answered: Vec<Value> = offers("turn-interrupted")
        .into_iter()
        .chain(offers("note-withdrawn"))
        .collect();
    offers("note-admitted")
        .iter()
        .filter(|offer| !answered.contains(offer))
        .count()
}

/// The requests a member's note spool holds that nothing has answered.
///
/// The one wait in this suite that is **not** on admission: with nothing driving
/// the run, nothing relays the member's stream into the run's journal and nothing
/// services the offer, so the note never reaches a conversation's inbox at all —
/// it waits in the spool, as `<id>.offer.json`, until the sibling's own bound
/// gives up on it. What is read is that spool's file names under each directory
/// called `notes`, which is where a two-party member binds it.
///
/// `#[cfg(unix)]` because the one journey that reads it is.
#[cfg(unix)]
fn offers_in_spool(world: &World) -> usize {
    fn walk(dir: &Path, found: &mut usize) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(&path, found);
                continue;
            }
            let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
                continue;
            };
            let Some(id) = name
                .strip_suffix(".taken.json")
                .or_else(|| name.strip_suffix(".offer.json"))
            else {
                continue;
            };
            if dir.ends_with("notes") && !dir.join(format!("{id}.answer.json")).exists() {
                *found += 1;
            }
        }
    }
    let mut found = 0;
    walk(&world.graph_state(), &mut found);
    found
}

/// Whether any member's note spool still has a receiver bound to it: the bus's
/// own probe, which takes the spool's `receiver.lock` and lets go of it at once,
/// so a receiver binding next is not refused by the look.
///
/// `#[cfg(unix)]` because the one journey that reads it is.
#[cfg(unix)]
fn a_receiver_is_bound(world: &World) -> bool {
    fn walk(dir: &Path) -> bool {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return false;
        };
        entries.flatten().any(|entry| {
            let path = entry.path();
            if !path.is_dir() {
                return false;
            }
            let lock = path.join("receiver.lock");
            let bound = path.ends_with("notes")
                && std::fs::OpenOptions::new()
                    .write(true)
                    .open(&lock)
                    .is_ok_and(|file| file.try_lock().is_err());
            bound || walk(&path)
        })
    }
    walk(&world.graph_state())
}

fn position_of(journal: &[Value], kind: &str, node: Option<&str>) -> Option<usize> {
    journal.iter().position(|event| {
        event["kind"] == kind && node.is_none_or(|node| event["labels"]["node"] == node)
    })
}

/// **A note past the bound a journal copy holds is still confirmed.** The note is
/// carried — `deliver: next`, so no live turn takes it — and the supervising
/// side reads it into the worker's next turn behind more than the 4,096 bytes a
/// turn record's copy was ever cut to, so the only place its text appears is past
/// that bound. The turn's record carries a reference into the worker's history
/// instead of a copy, and the run confirms the presentation off the whole prompt
/// the reference resolves to — from the words, as a carried note is — and then
/// the judge's with the turn that answered. Matched against a copy cut at the
/// bound, the same turn confirms nothing.
#[test]
fn a_note_past_the_bound_of_a_copy_is_confirmed_off_the_whole_prompt() {
    let world = World::new("note-past-the-bound");
    let run = "pastbound";
    let preamble = "Read the whole log before answering, line by line.\n".repeat(90);
    assert!(preamble.len() > onepipeline::event::MAX_PAYLOAD_TEXT_BYTES);
    world.script("judge.asks-again", &format!("{preamble}{NOTE}"));
    world.script("turn.hold", "hold");
    supervised_run(&world, run, vec![agent("build", &[])]);
    world.until("the worker's turn to open", |world| {
        !world.events_of(run, "turn-started").is_empty()
    });

    let releasing = release_once_admitted(&world, run, &["turn.go", "turn.settle"]);
    world
        .run_with_stdin_on(
            world.agentgraph_cmd(&["reply", run]),
            &envelope(note_op_with("build", NOTE, "next", true)),
        )
        .exited(0)
        .out_has("\"state\":\"applied\"");
    releasing.join().expect("the releasing thread finishes");
    assert_eq!(recorded(&world, run)["reached"], json!("carried"));
    world.until("the run to settle", |world| {
        !world.events_of(run, "node-settled").is_empty()
    });

    // The turn that carried it: a reference and no copy, whose whole prompt
    // holds the note only past the bound.
    let opening = world
        .journal(run)
        .into_iter()
        .filter(|event| event["labels"]["node"] == "build" && event["kind"] == "turn-started")
        .filter(|event| event["payload"]["role"] == "assistant")
        .find(|event| instruction_of(event).is_some_and(|prompt| prompt.contains(NOTE)))
        .unwrap_or_else(|| panic!("no worker turn opened on the note's text"));
    assert!(
        opening["payload"].get("transcript").is_some()
            && opening["payload"].get("instruction").is_none(),
        "the turn's record is not a reference: {opening}"
    );
    let prompt = instruction_of(&opening).expect("the turn opened on a prompt");
    let at = prompt.find(NOTE).expect("the prompt carries the note");
    assert!(
        at >= onepipeline::event::MAX_PAYLOAD_TEXT_BYTES,
        "the note starts at byte {at}, inside the bound a copy holds, so this proves \
         nothing about a note past it"
    );
    let mut copy = prompt.clone();
    copy.truncate(onepipeline::event::MAX_PAYLOAD_TEXT_BYTES);
    assert!(
        !copy.contains(NOTE),
        "a copy cut at the bound would carry the note too"
    );

    let shown = presentations_of(&world, run, "build");
    assert_eq!(
        shown
            .iter()
            .map(|event| {
                (
                    event["payload"]["party"].clone(),
                    event["payload"]["evidence"].clone(),
                    event["payload"]["turn"].clone(),
                )
            })
            .collect::<Vec<_>>(),
        vec![
            (
                json!("worker"),
                json!("instruction-text"),
                opening["payload"]["turn"].clone()
            ),
            (
                json!("supervisor"),
                json!("answering-turn"),
                opening["payload"]["turn"].clone()
            ),
        ],
        "a note past the bound was not confirmed shown off the whole prompt:\n{shown:#?}"
    );
}

/// A note waiting on a turn that takes it only as it ends leaves the run
/// recording everything else.
///
/// A run's writer used to wait on that answer itself, so nothing the dispatch did
/// reached the journal until the turn was over. Here the note's envelope is
/// answered at once with the note `queued`, the note stays untaken while the turn
/// reports work and its member heartbeats, and both must be recorded meanwhile;
/// an edit naming the note's node, sent after it, is applied without waiting for
/// it; and once the turn ends the run records the delivery and then its
/// presentation.
#[test]
fn a_note_waiting_on_a_held_turn_leaves_the_run_journalling_its_dispatch() {
    let world = World::new("note-unfrozen");
    let run = "unfrozen";
    held_heartbeating_conversation(&world, run, vec![agent("build", &[])]);

    let reply = submitted(
        &world,
        run,
        &envelope(note_op("build", "worker", NOTE, None)),
    );
    world.until("the note to wait in the conversation's inbox", |world| {
        awaiting_an_answer(world, run) == 1
    });
    // Naming `build` among its `deps`, and valid however `build` has ended by
    // the time it is judged.
    let answer = receipt(reply);
    assert_eq!(
        (&answer["state"], &answer["notes"]),
        (&json!("applied"), &json!({"build": "queued"})),
        "the note's envelope was not answered as its note was queued: {answer}"
    );
    let edit = submitted(
        &world,
        run,
        &envelope(json!({"op": "add", "node": agent(ADDED, &["build"])})),
    );
    assert!(
        answered(edit).contains("\"state\":\"applied\""),
        "the edit naming the note's node was not applied while the note waited"
    );
    let activity = world.events_of(run, "turn-activity").len();

    // The held turn goes on working — it reports its next tool call and stays
    // open — and the member goes on heartbeating, while the note is still
    // waiting on the turn to end.
    release(&world.fakes, "turn.go");
    world.until("the turn's further work to reach the journal", |world| {
        world.events_of(run, "turn-activity").len() > activity
    });
    two_more_beats(&world, run, "the member's heartbeat to keep being recorded");
    assert_eq!(
        awaiting_an_answer(&world, run),
        1,
        "the conversation answered the note before its turn ended, so nothing above was \
         recorded while one was waiting"
    );
    assert!(
        world
            .events_of(run, "edit-committed")
            .iter()
            .all(|event| event["payload"]["command"]["op"] != "note"),
        "the note was recorded before its conversation answered it"
    );

    // The turn ends, the conversation takes the note, and the record is the one
    // a delivery has always left: the delivery, and then its presentation.
    let id = queued_id_of(&world, run, NOTE);
    let answers = world.command_outcomes(run).len();
    release(&world.fakes, "turn.settle");
    note_recorded(&world, run, id, 0);
    world.until("the note's presentation to be recorded", |world| {
        !presentations_of(world, run, "build").is_empty()
    });
    let operation = recorded(&world, run);
    assert_eq!(operation["kind"], json!("note-delivered"), "{operation}");
    assert_eq!(operation["reached"], json!("worker"), "{operation}");
    assert_eq!(operation["text"], json!(NOTE), "{operation}");
    let journal = world.journal(run);
    let delivered = journal
        .iter()
        .position(|event| is_record_of(event, id, 0))
        .expect("the note was recorded");
    let shown = position_of(&journal, "note-shown", Some("build")).expect("its presentation");
    assert!(
        delivered
            > journal
                .iter()
                .position(|event| {
                    event["kind"] == "edit-committed" && event["payload"]["command"]["op"] == "add"
                })
                .expect("the edit sent after the note was recorded"),
        "the edit sent after the note waited for its conversation to answer it"
    );
    assert!(
        delivered < shown,
        "the note's presentation was recorded before its delivery"
    );
    assert_eq!(
        world.command_outcomes(run).len(),
        answers,
        "the note's envelope was answered again once its conversation took it"
    );
    assert_eq!(
        journal[shown]["payload"]["party"],
        json!("worker"),
        "{}",
        journal[shown]
    );
    // The delivery and its presentation both name the envelope the note came
    // in, which is what a driver taking the run over reads to know the note is
    // not owed a second time.
    let envelope = json!(queued_id_of(&world, run, NOTE));
    assert_eq!(journal[delivered]["payload"]["envelope"], envelope);
    assert_eq!(operation["envelope"], envelope, "{operation}");
    assert_eq!(
        journal[shown]["payload"]["envelope"], envelope,
        "{}",
        journal[shown]
    );

    world.until("the run to settle", |world| {
        !world.events_of(run, "node-settled").is_empty()
    });
}

/// A later note to one conversation never overtakes an earlier one: each reaches
/// it, and the run's record, in the order the channel claimed them, and none is
/// offered while another is still waiting — though every one of their envelopes
/// is answered, its note `queued`, as soon as it is claimed.
///
/// The writer no longer waits on a conversation, so envelopes arrive while a note
/// is still being delivered. Offering one then would put two notes in one inbox
/// in whatever order the conversation's courier happened to take them. So the
/// driver answers each and keeps its note back, behind the earlier note to the
/// same receiver, until that one is answered.
#[test]
fn notes_to_one_conversation_are_delivered_and_recorded_in_the_order_they_were_claimed() {
    let world = World::new("note-ordered");
    let run = "ordered";
    // Every worker turn holds, and consumes its gates as it ends, so each turn a
    // note opens is held open for the next note exactly as the first turn was.
    world.script("turn.hold-each", "");
    held_heartbeating_conversation(&world, run, vec![agent("build", &[])]);

    let first = submitted(
        &world,
        run,
        &envelope(note_op("build", "worker", NOTE, None)),
    );
    world.until(
        "the first note to wait in the conversation's inbox",
        |world| awaiting_an_answer(world, run) == 1,
    );
    // Two more, both sent while the first is outstanding, and each answered at
    // once with its note queued behind it.
    let second = submitted(
        &world,
        run,
        &envelope(note_op("build", "worker", PLANNER_CONTEXT, None)),
    );
    let queue = world.run_file(run, "channel/commands.jsonl");
    world.until("the second note to be queued", |_| {
        std::fs::read_to_string(&queue).is_ok_and(|text| text.contains(PLANNER_CONTEXT))
    });
    let third = submitted(
        &world,
        run,
        &envelope(note_op("build", "worker", FINDING, None)),
    );
    world.until("the third note to be queued", |_| {
        std::fs::read_to_string(&queue).is_ok_and(|text| text.contains(FINDING))
    });
    for reply in [first, second, third] {
        let answer = receipt(reply);
        assert_eq!(
            answer["notes"],
            json!({"build": "queued"}),
            "a note's envelope was not answered while an earlier note waited: {answer}"
        );
    }
    let ids = [NOTE, PLANNER_CONTEXT, FINDING].map(|text| queued_id_of(&world, run, text));
    // A pass is the one step with nothing durable to watch for, so the journey
    // watches the run keep recording its dispatch across several of them.
    two_more_beats(&world, run, "the run to go on recording its dispatch");
    assert_eq!(
        awaiting_an_answer(&world, run),
        1,
        "a later note was offered while the first was still waiting on its conversation"
    );

    // The first turn ends and the conversation takes the first note; only then is
    // the second offered, into the turn that opened on the first — held too, so it
    // is still there to take it — and the third still waits behind it.
    release(&world.fakes, "turn.go");
    release(&world.fakes, "turn.settle");
    note_recorded(&world, run, ids[0], 0);
    world.until(
        "the second note to wait in the conversation's inbox",
        |world| awaiting_an_answer(world, run) == 1,
    );
    two_more_beats(&world, run, "the run to go on recording its dispatch");
    assert_eq!(
        awaiting_an_answer(&world, run),
        1,
        "the note claimed behind the second was offered while the second was still waiting"
    );

    // The second note's turn ends; the third is offered into the turn it opened.
    release(&world.fakes, "turn.go");
    release(&world.fakes, "turn.settle");
    note_recorded(&world, run, ids[1], 0);
    world.until(
        "the third note to wait in the conversation's inbox",
        |world| awaiting_an_answer(world, run) == 1,
    );
    // No turn after this one is held, so the conversation runs to its end.
    std::fs::remove_file(world.fakes.join("turn.hold")).expect("the hold is lifted");
    release(&world.fakes, "turn.go");
    release(&world.fakes, "turn.settle");
    note_recorded(&world, run, ids[2], 0);
    let texts: Vec<Value> = world
        .events_of(run, "edit-committed")
        .into_iter()
        .filter(|event| event["payload"]["command"]["op"] == "note")
        .map(|event| event["payload"]["operations"][0]["text"].clone())
        .collect();
    assert_eq!(
        texts,
        vec![json!(NOTE), json!(PLANNER_CONTEXT), json!(FINDING)],
        "the notes were not recorded in the order the channel claimed them"
    );

    world.until("the run to settle", |world| {
        !world.events_of(run, "node-settled").is_empty()
    });
}

/// What the manager rules on a node the outstanding note's own envelope also
/// amends, and what it rules on the same node afterwards.
const FIRST_RULING: &str = "docs: describe only the flags that shipped";
const SECOND_RULING: &str = "docs: and link the changelog entry";

/// A ruling on a node nothing outstanding names.
const OTHER_RULING: &str = "other: keep the fixture where it is";

/// A node added behind the note, naming the note's node only among its `deps`.
const ADDED: &str = "after-build";

/// A ruling on that added node alone, claimed while its `add` is still held.
const ADDED_RULING: &str = "after-build: only once build's note is read";

/// A pending node reparented onto the note's node behind the note.
const REPARENTED: &str = "late";

/// How the reconciler opens its refusal of a record it cannot decode.
const MALFORMED: &str = "refused: the envelope is malformed: ";

/// Send one envelope through the planner channel's own bus, which reads only each
/// command's `op` — so a record `reply` would refuse reaches the queue this way.
fn sent_through_the_bus(world: &World, run: &str, envelope: &Value) {
    let bus = Config::local(world.run_file(run, "channel"), Some(PLANNER_CHANNEL))
        .resolve(
            &Layouts::new().with(std::sync::Arc::new(PlannerChannel)),
            &TransportKinds::builtin(),
        )
        .expect("the planner channel's bus resolves over the run's channel");
    bus.send(&REPLIES.parse().expect("a queue name"), envelope.clone())
        .unwrap_or_else(|error| panic!("the bus refused {envelope}: {error}"));
}

/// Append one record to the run's command queue as the channel's transport does,
/// beneath the layout that would refuse it.
// llmlint: ignore-block[tests_mirror_real_usage] deliberately beneath every layout: a
// record from an author the run never declared is one the planner channel's bus turns
// away, and the reconciler's answer to it — the last place that refusal still means
// something, since the queue is durable and a host or an older build may have written
// it — is the behaviour under test. The local transport's append is the real boundary,
// as `tests/e2e/malformed_envelopes.rs` says of the same call.
fn appended_beneath_the_layout(world: &World, run: &str, record: &Value) {
    let transport =
        LocalTransport::open(world.run_file(run, "channel")).expect("the run's channel opens");
    Transport::append(
        &transport,
        &COMMANDS.parse().expect("a queue name"),
        record.to_string().as_bytes(),
    )
    .expect("the record is appended");
}
// llmlint: ignore-end[tests_mirror_real_usage]

/// The queue id of the one queued envelope whose record mentions `text`.
fn queued_id_of(world: &World, run: &str, text: &str) -> u64 {
    std::fs::read_to_string(world.run_file(run, "channel/commands.jsonl"))
        .expect("the command queue is there")
        .lines()
        .filter(|line| line.contains(text))
        .map(|line| {
            serde_json::from_str::<Value>(line).expect("a queued record is JSON")["id"]
                .as_u64()
                .expect("a queued record has an id")
        })
        .next()
        .unwrap_or_else(|| panic!("nothing queued mentions {text}"))
}

/// The answer the reconciler gave envelope `id`, if it has given one: its latest,
/// since an envelope one of whose notes a `withdraw-note` took back is answered
/// again, and the answer written last stands.
fn outcome_of(world: &World, run: &str, id: u64) -> Option<Value> {
    world
        .command_outcomes(run)
        .into_iter()
        .rfind(|outcome| outcome["id"] == id)
}

/// How many answers the reconciler wrote for envelope `id`.
fn outcomes_for(world: &World, run: &str, id: u64) -> usize {
    world
        .command_outcomes(run)
        .iter()
        .filter(|outcome| outcome["id"] == id)
        .count()
}

/// A monitor's finding about the run rather than any one node.
const UNADDRESSED: &str = "the run's queue depth keeps growing";

/// Where the journal records the command `op` whose `field` reads `value` as
/// applied: an edit as `edit-committed`, and a finding, which edits nothing, as
/// `command-accepted`.
fn committed_at(journal: &[Value], op: &str, field: &str, value: &str) -> Option<usize> {
    journal.iter().position(|event| {
        (event["kind"] == "edit-committed" || event["kind"] == "command-accepted")
            && event["payload"]["command"]["op"] == op
            && event["payload"]["command"][field] == value
    })
}

/// While a note waits on a turn, only an envelope naming the node that note is
/// still waiting on waits with it; every other one is judged and answered on the
/// pass that claims it.
///
/// A worker turn can run for many minutes, and a writer that held every command
/// behind a note to it held edits and findings about the rest of the run for all
/// of that turn, unanswered and with nothing saying why. Here the note's envelope
/// also amends `docs`, which commits as the note is handed, since nothing about it
/// waits on a conversation, and the envelope is answered then. An `add` and a
/// `reparent` naming `build` among their `deps`, an `amend` of the node that `add`
/// creates, an amendment to `other`, a finding about no node, a finding about
/// `build` itself, and a second amendment to `docs` are claimed after it, and are
/// all committed and answered, in the order they were claimed, while the note is
/// still waiting; and a record naming `build` that does not decode is refused as
/// it is claimed. Only a later note to `build` would wait behind it.
#[test]
fn nothing_but_a_later_note_to_its_node_waits_behind_a_waiting_note() {
    let world = World::new("note-unrelated");
    let run = "unrelated";
    held_heartbeating_conversation(
        &world,
        run,
        vec![
            agent("build", &[]),
            agent("docs", &["build"]),
            agent("other", &["build"]),
            agent(REPARENTED, &["other"]),
        ],
    );
    let queue = world.run_file(run, "channel/commands.jsonl");
    let queued = |text: &str| {
        let text = text.to_string();
        let queue = queue.clone();
        move |_: &World| std::fs::read_to_string(&queue).is_ok_and(|held| held.contains(&text))
    };

    let note = submitted(
        &world,
        run,
        &json!({"version": 2, "commands": [
            note_op("build", "worker", NOTE, None),
            {"op": "amend", "id": "docs", "text": FIRST_RULING},
        ]})
        .to_string(),
    );
    world.until("the note to wait in the conversation's inbox", |world| {
        awaiting_an_answer(world, run) == 1
    });
    assert_eq!(
        receipt(note)["notes"],
        json!({"build": "queued"}),
        "the note's envelope was not answered as its note was queued"
    );
    // Claimed after the note, and each naming `build`.
    let after_build = submitted(
        &world,
        run,
        &envelope(json!({"op": "add", "node": agent(ADDED, &["build"])})),
    );
    world.until("the node added after build to be queued", queued(ADDED));
    assert!(
        answered(after_build).contains("\"state\":\"applied\""),
        "the node depending on build was not added while its note waited"
    );
    // Naming only the node that `add` created. Sent through the bus, as a monitor
    // sends, which reads only each command's `op`.
    sent_through_the_bus(
        &world,
        run,
        &json!({"version": 2, "commands": [
            {"op": "amend", "id": ADDED, "text": ADDED_RULING},
        ]}),
    );
    world.until(
        "the ruling on the added node to be queued",
        queued(ADDED_RULING),
    );
    let on_added = queued_id_of(&world, run, ADDED_RULING);
    let reparented = submitted(
        &world,
        run,
        &envelope(json!({"op": "reparent", "id": REPARENTED, "deps": ["build"]})),
    );
    world.until(
        "the node reparented onto build to be queued",
        queued("reparent"),
    );
    // Claimed after them, and naming nothing a waiting note names: a finding,
    // whatever node it is about, names none.
    let about_build = submitted(
        &world,
        run,
        &envelope(json!({"op": "finding", "id": "build", "message": FINDING})),
    );
    let about_docs = submitted(
        &world,
        run,
        &envelope(json!({"op": "amend", "id": "docs", "text": SECOND_RULING})),
    );
    let about_other = submitted(
        &world,
        run,
        &envelope(json!({"op": "amend", "id": "other", "text": OTHER_RULING})),
    );
    let unaddressed = submitted(
        &world,
        run,
        &envelope(json!({"op": "finding", "message": UNADDRESSED})),
    );

    // Naming `build`, and refused as it is claimed rather than held: nothing of a
    // record that does not decode can be applied, so nothing waits on its turn.
    sent_through_the_bus(
        &world,
        run,
        &json!({"version": 2, "commands": [{"op": "drop", "id": "build"}]}),
    );
    world.until("the record that does not decode to be refused", |world| {
        world.command_outcomes(run).iter().any(|outcome| {
            outcome["applied"] == json!(false)
                && outcome["reason"]
                    .as_str()
                    .is_some_and(|reason| reason.starts_with(MALFORMED))
        })
    });
    for (what, reply) in [
        ("the node reparented onto build", reparented),
        ("the finding about build", about_build),
        ("the second ruling on docs", about_docs),
        ("the ruling on other", about_other),
        ("the finding about no node", unaddressed),
    ] {
        assert!(
            answered(reply).contains("\"state\":\"applied\""),
            "{what} was not applied while the note waited"
        );
    }
    world.until("the ruling on the added node to be answered", |world| {
        outcome_of(world, run, on_added).is_some()
    });
    let outcome = outcome_of(&world, run, on_added).expect("answered");
    assert_eq!(outcome["applied"], json!(true), "{outcome}");
    assert_eq!(
        awaiting_an_answer(&world, run),
        1,
        "the conversation answered the note before its turn ended, so nothing above was \
         applied while one was waiting"
    );
    let journal = world.journal(run);
    assert!(
        committed_at(&journal, "note", "id", "build").is_none(),
        "the note was recorded before its conversation answered it"
    );
    let at = |journal: &[Value], op, field, value| {
        committed_at(journal, op, field, value)
            .unwrap_or_else(|| panic!("no {op} reading {value} was committed"))
    };
    let claimed = [
        at(&journal, "amend", "text", FIRST_RULING),
        journal
            .iter()
            .position(|event| {
                event["kind"] == "edit-committed"
                    && event["payload"]["command"]["node"]["id"] == ADDED
            })
            .expect("the added node was committed"),
        at(&journal, "amend", "text", ADDED_RULING),
        at(&journal, "reparent", "id", REPARENTED),
    ];
    assert!(
        claimed.windows(2).all(|pair| pair[0] < pair[1]),
        "the envelopes naming build were not committed in the order they were claimed: \
         {claimed:?}"
    );
    assert!(
        at(&journal, "amend", "text", FIRST_RULING) < at(&journal, "amend", "text", SECOND_RULING),
        "the second ruling on docs was committed ahead of the one the note's envelope carried"
    );

    // The turn ends and the conversation takes the note, after everything else.
    let id = queued_id_of(&world, run, NOTE);
    release(&world.fakes, "turn.go");
    release(&world.fakes, "turn.settle");
    note_recorded(&world, run, id, 0);
    let journal = world.journal(run);
    // The envelopes sent after the note were submitted together, so only their
    // place before the note is theirs to keep, not an order between them.
    let unheld = [
        at(&journal, "amend", "text", SECOND_RULING),
        at(&journal, "amend", "text", OTHER_RULING),
        at(&journal, "finding", "message", FINDING),
        at(&journal, "finding", "message", UNADDRESSED),
    ]
    .into_iter()
    .chain([at(&journal, "reparent", "id", REPARENTED)])
    .max()
    .expect("five");
    assert!(
        unheld < at(&journal, "note", "id", "build"),
        "an envelope sent after the note waited for its conversation to answer it"
    );

    world.until("the run to settle", |world| {
        world.events_of(run, "node-settled").len() == 5
    });
}

/// What a manager tells a worker it is about to cancel, and which never reaches it.
const PREEMPTED_NOTE: &str = "and drop the second fixture too";

/// A ruling on `build` queued behind its unanswered note and ahead of its cancel.
const BUILD_RULING: &str = "build: keep the public API unchanged";

/// A ruling on `lint` carried in the envelope a cancel of `build` overtakes.
const LINT_RULING: &str = "lint: check only the files this change touched";

const LINT_NOTE: &str = "lint: the fixture moved to fixtures/v2";

const NOWHERE_RULING: &str = "a ruling on a node nobody added";

const UNAUTHORIZED_CANCEL: &str = "cancelled by an author nobody declared";

const REFUSED_CANCEL: &str = "cancelled in an envelope that refuses";

const OVERTAKEN_CANCEL: &str = "parked in an envelope still waiting on lint";

/// How long a cancel may take to be applied once it is queued.
///
/// The bound the ticket set: a cancel is the lever for stopping a worker that
/// will not answer, so it is applied on the pass that claims it rather than
/// after whatever that worker is waiting on.
const CANCEL_PATIENCE: Duration = Duration::from_secs(30);

/// [`held_conversation`] over every node given, with each node's dispatch
/// reaped a second after it is cancelled — so a cancel ends a held turn without
/// the journey releasing it.
fn held_cancellable_conversation(world: &World, run: &str, nodes: Vec<Value>) {
    let ids: Vec<String> = nodes
        .iter()
        .map(|node| node["id"].as_str().expect("a node id").to_string())
        .collect();
    world.script("turn.hold", "hold");
    world.write_graphs();
    world.write_supervised_node_graph();
    let path = world.plan(run, &plan_of(run, nodes));
    let mut launch = world.agentgraph_cmd(&["start", &path, "--detach"]);
    launch.env(CANCEL_GRACE_ENV, "1");
    world.run_on(launch, "start --detach").exited(0);
    world.until("every worker's turn to open", |world| {
        let opened = world.events_of(run, "turn-started");
        ids.iter()
            .all(|node| opened.iter().any(|event| event["labels"]["node"] == *node))
    });
}

/// The run's `status` line naming envelopes claimed and never answered, if any.
fn claimed_with_no_outcome(world: &World, run: &str) -> Option<String> {
    let status = world.run(&["status", run]);
    status.exited(0);
    status
        .stdout
        .lines()
        .find(|line| line.trim_start().starts_with("claimed with no outcome:"))
        .map(str::to_string)
}

/// Assert the note at the head of envelope `id` was refused as preempted by the
/// cancel queued as `cancel` — [`assert_preempted_at`], for a note that is its
/// envelope's first.
fn assert_preempted(world: &World, run: &str, id: u64, cancel: u64, text: &str) {
    assert_preempted_at(world, run, id, 0, cancel, text);
}

/// Assert the note at `index` of envelope `id` was refused as preempted by the
/// cancel queued as `cancel`: its own `edit-rejected` names its envelope, its
/// index and the cancel, once, nothing of it was committed, and the envelope's
/// answer still says of it what it said as the note was handed — `queued`.
fn assert_preempted_at(world: &World, run: &str, id: u64, index: usize, cancel: u64, text: &str) {
    let outcome = outcome_of(world, run, id)
        .unwrap_or_else(|| panic!("the envelope of the note {text:?} was never answered"));
    assert_eq!(
        outcome["results"][index]["outcome"],
        json!("queued"),
        "the preempted note's envelope was not answered as its note was queued: {outcome}"
    );
    let rejected: Vec<Value> = world
        .events_of(run, "edit-rejected")
        .into_iter()
        .filter(|event| event["payload"]["command"]["text"] == text)
        .collect();
    let [refusal] = &rejected[..] else {
        panic!("the note {text:?} was not journalled refused once: {rejected:#?}");
    };
    assert!(
        is_record_of(refusal, id, index),
        "the refusal does not name the note's envelope and index: {refusal}"
    );
    assert!(
        refusal["payload"]["reason"]
            .as_str()
            .is_some_and(|reason| reason.contains(&format!("envelope {cancel}"))),
        "the refusal does not name the cancelling envelope {cancel}: {refusal}"
    );
    assert!(
        world
            .journal(run)
            .iter()
            .all(|event| event["kind"] != "edit-committed"
                || event["payload"]["command"]["text"] != text),
        "the preempted note {text:?} was also journalled as committed"
    );
}

/// A cancel of a node whose worker never answers its live note is applied at
/// once, and refuses the note queued for that node in its conversation's place.
///
/// A worker inside a tool call that never returns never takes a note, and the
/// delivery offering it cannot be interrupted — so a cancel of that node, the
/// one lever for stopping it, used to wait behind the note until the run was
/// stopped and adopted. Here `build`'s turn is held for the whole journey, and
/// its note's envelope carries a note to `lint` — offered at once, to `lint`'s
/// own held turn — and an amend of `lint`, which commits as the envelope is
/// handed; the envelope is answered then, both notes `queued`. After it come an
/// `amend` of `build`, a second live note to `build` beside a command that
/// refuses on its own, a cancel of `build` in an envelope that refuses, and one
/// from an author the run never declared: each is answered on the pass that
/// claims it — the amend applied, the others refused for their own reasons — and
/// no refused cancel preempts anything. Then `build` is cancelled: the note to
/// it is refused naming the cancel, journalled once as that note's own record,
/// and its envelope's answer is not rewritten; the refused envelope's note never
/// reaches a worker; and the cancel parks the node — all without the held turn
/// being released. `lint`'s held turn keeps the run driven afterwards, so
/// whatever the preempted delivery's conversation says once its member is reaped
/// reaches the writer, and is shown to record nothing a second time. Once
/// `lint` answers, its note is committed, and the envelope still has its one
/// answer.
#[test]
fn a_cancel_preempts_the_unanswered_note_to_its_node_and_what_waits_behind_it() {
    let world = World::new("note-cancel-preempts");
    let run = "preempts";
    held_cancellable_conversation(&world, run, vec![agent("build", &[]), agent("lint", &[])]);
    let queue = world.run_file(run, "channel/commands.jsonl");
    let queued = |text: &str| {
        let text = text.to_string();
        let queue = queue.clone();
        move |_: &World| std::fs::read_to_string(&queue).is_ok_and(|held| held.contains(&text))
    };

    // The note's envelope carries a note to `lint` and an amend of it too: the
    // amend commits as the envelope is handed, and the note waits on `lint`'s own
    // held turn.
    let note = submitted(
        &world,
        run,
        &json!({"version": 2, "commands": [
            note_op("build", "worker", NOTE, None),
            note_op("lint", "worker", LINT_NOTE, None),
            {"op": "amend", "id": "lint", "text": LINT_RULING},
        ]})
        .to_string(),
    );
    world.until("the notes to wait in build's and lint's inboxes", |world| {
        awaiting_an_answer(world, run) == 2
    });
    assert_eq!(
        receipt(note)["notes"],
        json!({"build": "queued", "lint": "queued"}),
        "the notes' envelope was not answered as its notes were queued"
    );
    let note_id = queued_id_of(&world, run, NOTE);
    assert!(
        committed_at(&world.journal(run), "amend", "text", LINT_RULING).is_some(),
        "the amend of lint beside the notes was not committed as its envelope was handed"
    );
    let amend = submitted(
        &world,
        run,
        &envelope(json!({"op": "amend", "id": "build", "text": BUILD_RULING})),
    );
    assert!(
        answered(amend).contains("\"state\":\"applied\""),
        "the amend of build waited behind its note"
    );
    // Carrying a command that refuses on its own merits, so it is refused, and
    // its note never offered. Sent through the bus, since `reply` refuses it
    // before it is queued.
    sent_through_the_bus(
        &world,
        run,
        &json!({"version": 2, "commands": [
            note_op("build", "worker", PREEMPTED_NOTE, None),
            {"op": "amend", "id": "nothing-by-this-name", "text": NOWHERE_RULING},
        ]}),
    );
    world.until(
        "the second note to build to be queued",
        queued(PREEMPTED_NOTE),
    );
    let second_id = queued_id_of(&world, run, PREEMPTED_NOTE);
    // A cancel in an envelope the run refuses — its other command names no node
    // the graph holds — preempts nothing. Sent through the bus, since `reply`
    // refuses it before it is queued.
    sent_through_the_bus(
        &world,
        run,
        &json!({"version": 2, "commands": [
            {"op": "cancel", "id": "build", "reason": REFUSED_CANCEL},
            {"op": "amend", "id": "nothing-by-this-name", "text": BUILD_RULING},
        ]}),
    );
    world.until("the refused cancel to be queued", queued(REFUSED_CANCEL));
    let refused_cancel = queued_id_of(&world, run, REFUSED_CANCEL);
    // And one from an author the run never declared, which no grant covers —
    // which the bus refuses, so it is the queue's own append that carries it.
    let next = std::fs::read_to_string(&queue)
        .expect("the command queue is there")
        .lines()
        .filter(|line| !line.trim().is_empty())
        .count();
    appended_beneath_the_layout(
        &world,
        run,
        &json!({"id": next, "author": "observer", "commands": [
            {"op": "cancel", "id": "build", "reason": UNAUTHORIZED_CANCEL},
        ]}),
    );
    world.until(
        "the unauthorized cancel to be queued",
        queued(UNAUTHORIZED_CANCEL),
    );
    let unauthorized = queued_id_of(&world, run, UNAUTHORIZED_CANCEL);
    world.until("each envelope after the note to be answered", |world| {
        [second_id, refused_cancel, unauthorized]
            .iter()
            .all(|id| outcome_of(world, run, *id).is_some())
    });
    for (what, id, verdicts) in [
        ("the second note's", second_id, ["validated", "refused"]),
        (
            "the refused cancel's",
            refused_cancel,
            ["validated", "refused"],
        ),
    ] {
        let outcome = outcome_of(&world, run, id).expect("answered");
        assert_eq!(outcome["applied"], json!(false), "{what}: {outcome}");
        assert_eq!(
            [0, 1].map(|index| outcome["results"][index]["outcome"].clone()),
            verdicts.map(|verdict| json!(verdict)),
            "{what}: {outcome}"
        );
    }
    let outcome = outcome_of(&world, run, second_id).expect("answered");
    assert!(
        outcome["results"][1]["reason"]
            .as_str()
            .is_some_and(|reason| reason.contains("nothing-by-this-name")),
        "the envelope's own refusal was not given: {outcome}"
    );
    assert!(
        world
            .events_of(run, "edit-rejected")
            .iter()
            .any(|event| event["payload"]["command"]["text"] == NOWHERE_RULING),
        "the envelope's own refusal was not journalled"
    );
    let refusal = outcome_of(&world, run, unauthorized).expect("answered");
    assert_eq!(refusal["applied"], json!(false), "{refusal}");
    assert_eq!(
        refusal["results"][0]["outcome"],
        json!("refused"),
        "{refusal}"
    );
    assert!(
        note_record_of(&world, run, note_id, 0).is_none() && awaiting_an_answer(&world, run) == 2,
        "a cancel its own envelope refuses preempted the note"
    );

    let cancel = submitted(
        &world,
        run,
        &envelope(json!({"op": "cancel", "id": "build", "reason": "wedged in a tool call"})),
    );
    world.until("the cancel to be queued", queued("wedged in a tool call"));
    let cancel_id = queued_id_of(&world, run, "wedged in a tool call");
    world.until_within(CANCEL_PATIENCE, "the cancel to be applied", |world| {
        outcome_of(world, run, cancel_id).is_some()
    });
    assert!(
        answered(cancel).contains("\"state\":\"applied\""),
        "the cancel was not applied"
    );
    let journal = world.journal(run);
    let amended = committed_at(&journal, "amend", "text", BUILD_RULING)
        .expect("the amend of build is journalled");
    let cancelled =
        committed_at(&journal, "cancel", "id", "build").expect("the cancel of build is journalled");
    assert!(
        amended < cancelled,
        "the amend claimed ahead of the cancel was committed after it"
    );
    assert_preempted(&world, run, note_id, cancel_id, NOTE);
    assert!(
        worked(&world)
            .iter()
            .all(|prompt| !prompt.contains(PREEMPTED_NOTE)),
        "a note in an envelope the run refused reached a worker"
    );
    world.until("build to idle as cancelled", |world| {
        world.events_of(run, "node-settled").iter().any(|event| {
            event["labels"]["node"] == "build" && event["payload"]["status"] == "cancelled"
        })
    });

    // The preempted delivery's member has been reaped, so its conversation has
    // said whatever it will; `lint`'s held turn keeps the writer there to read it.
    onepipeline_testfakes::profile::thread::sleep(Duration::from_secs(5));
    assert!(
        world
            .events_of(run, "node-settled")
            .iter()
            .all(|event| event["labels"]["node"] != "lint"),
        "lint settled, so nothing was driving the run to record a late answer"
    );
    assert_preempted(&world, run, note_id, cancel_id, NOTE);
    assert_eq!(records_of(&world, run, NOTE).len(), 1);

    release(&world.fakes, "turn.go");
    release(&world.fakes, "turn.settle");
    world.until("lint to settle", |world| {
        world
            .events_of(run, "node-settled")
            .iter()
            .any(|event| event["labels"]["node"] == "lint")
    });
    assert_eq!(
        note_recorded(&world, run, note_id, 1)["kind"],
        json!("edit-committed"),
        "the note lint read was not committed"
    );
    assert_eq!(
        records_of(&world, run, LINT_NOTE)
            .into_iter()
            .map(|(_, kind)| kind)
            .collect::<Vec<_>>(),
        ["edit-committed"],
        "the note lint read was not committed once"
    );
    assert_preempted(&world, run, note_id, cancel_id, NOTE);
    let outcome = outcome_of(&world, run, note_id).expect("answered");
    assert_eq!(
        [0, 1, 2].map(|index| outcome["results"][index]["outcome"].clone()),
        [json!("queued"), json!("queued"), json!("applied")],
        "the envelope's one answer was not the one it was given as its notes were handed: \
         {outcome}"
    );
    assert_eq!(
        claimed_with_no_outcome(&world, run),
        None,
        "an envelope was left claimed with no outcome"
    );
}

/// A cancel refuses, in their conversation's place, both the note its node's
/// conversation is being offered and a later note to it still waiting behind that
/// one, while another node's note goes on waiting on its own turn — and nothing
/// naming the node waits for any of them.
///
/// `build` is offered one note and `lint` another, each turn held. An envelope
/// amending both nodes is applied at once, and so is one carrying a second note
/// to `build` beside a finding about `lint`: its note is `queued` behind the
/// first, never offered while that one is. The cancel of `build` then refuses
/// both notes to it, each journalled once as its own record naming the cancel,
/// with neither envelope's answer rewritten, and the second note reaches no
/// worker; `lint`'s note is still waiting, and is committed once its turn ends.
#[test]
fn a_cancel_refuses_the_note_offered_to_its_node_and_the_one_queued_behind_it() {
    let world = World::new("note-cancel-overtakes");
    let run = "overtakes";
    held_cancellable_conversation(&world, run, vec![agent("build", &[]), agent("lint", &[])]);
    let queue = world.run_file(run, "channel/commands.jsonl");
    let queued = |text: &str| {
        let text = text.to_string();
        let queue = queue.clone();
        move |_: &World| std::fs::read_to_string(&queue).is_ok_and(|held| held.contains(&text))
    };

    let to_build = submitted(
        &world,
        run,
        &envelope(note_op("build", "worker", NOTE, None)),
    );
    let to_lint = submitted(
        &world,
        run,
        &envelope(note_op("lint", "worker", PLANNER_CONTEXT, None)),
    );
    world.until("both notes to wait in their inboxes", |world| {
        awaiting_an_answer(world, run) == 2
    });
    for reply in [to_build, to_lint] {
        let answer = receipt(reply);
        assert_eq!(answer["state"], json!("applied"), "{answer}");
    }
    let note_id = queued_id_of(&world, run, NOTE);
    let lint_id = queued_id_of(&world, run, PLANNER_CONTEXT);
    let both = submitted(
        &world,
        run,
        &json!({"version": 2, "commands": [
            {"op": "amend", "id": "build", "text": BUILD_RULING},
            {"op": "amend", "id": "lint", "text": LINT_RULING},
        ]})
        .to_string(),
    );
    assert!(
        answered(both).contains("\"state\":\"applied\""),
        "the envelope amending both nodes waited on their notes"
    );
    // A second note to `build`, queued behind the first and never offered while
    // the first is, beside a finding about `lint`.
    let behind = submitted(
        &world,
        run,
        &json!({"version": 2, "commands": [
            note_op("build", "worker", PREEMPTED_NOTE, None),
            {"op": "finding", "id": "lint", "message": FINDING},
        ]})
        .to_string(),
    );
    assert_eq!(
        receipt(behind)["notes"],
        json!({"build": "queued"}),
        "the second note to build was not answered queued"
    );
    let behind_id = queued_id_of(&world, run, PREEMPTED_NOTE);
    assert_eq!(
        awaiting_an_answer(&world, run),
        2,
        "the second note to build was offered while the first was"
    );
    let cancel = submitted(
        &world,
        run,
        &envelope(json!({"op": "cancel", "id": "build", "reason": "wedged in a tool call"})),
    );
    world.until("the cancel to be queued", queued("wedged in a tool call"));
    let cancel_id = queued_id_of(&world, run, "wedged in a tool call");

    world.until_within(CANCEL_PATIENCE, "the cancel to be applied", |world| {
        outcome_of(world, run, cancel_id).is_some()
    });
    assert!(
        answered(cancel).contains("\"state\":\"applied\""),
        "the cancel was not applied"
    );
    assert_preempted(&world, run, note_id, cancel_id, NOTE);
    assert_preempted(&world, run, behind_id, cancel_id, PREEMPTED_NOTE);
    assert!(
        note_record_of(&world, run, lint_id, 0).is_none(),
        "lint's note was answered, so nothing showed the cancel applied without it"
    );
    assert!(
        worked(&world)
            .iter()
            .all(|prompt| !prompt.contains(PREEMPTED_NOTE)),
        "the note queued behind the preempted one reached a worker"
    );

    release(&world.fakes, "turn.go");
    release(&world.fakes, "turn.settle");
    assert_eq!(
        note_recorded(&world, run, lint_id, 0)["kind"],
        json!("edit-committed"),
        "the note to lint was not committed"
    );
    assert_preempted(&world, run, behind_id, cancel_id, PREEMPTED_NOTE);
    assert_eq!(
        claimed_with_no_outcome(&world, run),
        None,
        "an envelope was left claimed with no outcome"
    );
}

/// Every record the journal holds of a command whose `text` or `message` reads
/// `text`, by kind.
fn records_of(world: &World, run: &str, text: &str) -> Vec<(usize, String)> {
    world
        .journal(run)
        .iter()
        .enumerate()
        .filter(|(_, event)| {
            let command = &event["payload"]["command"];
            command["text"] == text || command["message"] == text
        })
        .map(|(at, event)| (at, event["kind"].as_str().unwrap_or_default().to_string()))
        .collect()
}

/// A cancel of a node is applied while another node's note, in an envelope
/// that amended the cancelled node, still waits on its own turn.
///
/// The envelope `[note lint, amend build]` is answered as it is handed — its
/// amend committed, its note `queued` on `lint`'s held turn. A cancel of `build`
/// used to wait for that envelope — so a cancel could wait on a worker that was
/// not the one it named. It is applied within thirty seconds without `lint`
/// answering; once `lint` does, its note is recorded once, the envelope still has
/// its one answer, and the amend is recorded once, ahead of the cancel, which
/// was claimed after it.
#[test]
fn a_cancel_waits_on_no_other_nodes_note_in_an_envelope_that_amended_its_node() {
    let world = World::new("note-cancel-overtakes-delivery");
    let run = "overtakesdelivery";
    held_cancellable_conversation(&world, run, vec![agent("build", &[]), agent("lint", &[])]);
    let queue = world.run_file(run, "channel/commands.jsonl");
    let queued = |text: &str| {
        let text = text.to_string();
        let queue = queue.clone();
        move |_: &World| std::fs::read_to_string(&queue).is_ok_and(|held| held.contains(&text))
    };

    let to_lint = submitted(
        &world,
        run,
        &json!({"version": 2, "commands": [
            note_op("lint", "worker", PLANNER_CONTEXT, None),
            {"op": "amend", "id": "build", "text": BUILD_RULING},
        ]})
        .to_string(),
    );
    world.until("the note to wait in lint's inbox", |world| {
        awaiting_an_answer(world, run) == 1
    });
    let answer = receipt(to_lint);
    assert_eq!(
        (&answer["state"], &answer["notes"]),
        (&json!("applied"), &json!({"lint": "queued"})),
        "{answer}"
    );
    let amending = queued_id_of(&world, run, BUILD_RULING);
    let cancel = submitted(
        &world,
        run,
        &envelope(json!({"op": "cancel", "id": "build", "reason": "wedged in a tool call"})),
    );
    world.until("the cancel to be queued", queued("wedged in a tool call"));
    let cancel_id = queued_id_of(&world, run, "wedged in a tool call");

    world.until_within(CANCEL_PATIENCE, "the cancel to be applied", |world| {
        outcome_of(world, run, cancel_id).is_some()
    });
    assert!(
        answered(cancel).contains("\"state\":\"applied\""),
        "the cancel was not applied"
    );
    assert!(
        awaiting_an_answer(&world, run) == 1 && note_record_of(&world, run, amending, 0).is_none(),
        "lint answered, so nothing showed the cancel applied without waiting for it"
    );
    world.until("build to idle as cancelled", |world| {
        world.events_of(run, "node-settled").iter().any(|event| {
            event["labels"]["node"] == "build" && event["payload"]["status"] == "cancelled"
        })
    });

    release(&world.fakes, "turn.go");
    release(&world.fakes, "turn.settle");
    note_recorded(&world, run, amending, 0);
    world.until("lint to settle", |world| {
        world
            .events_of(run, "node-settled")
            .iter()
            .any(|event| event["labels"]["node"] == "lint")
    });
    assert_eq!(
        outcomes_for(&world, run, amending),
        1,
        "the envelope was not answered once"
    );
    let cancelled = committed_at(&world.journal(run), "cancel", "id", "build")
        .expect("the cancel of build is journalled");
    let amended = records_of(&world, run, BUILD_RULING);
    let [(at, kind)] = &amended[..] else {
        panic!("the amend of build was not recorded once: {amended:?}");
    };
    assert_eq!(kind, "edit-committed", "{amended:?}");
    assert!(
        *at < cancelled,
        "the amend claimed ahead of the cancel was recorded after it"
    );
    let outcome = outcome_of(&world, run, amending).expect("answered");
    assert_eq!(outcome["applied"], json!(true), "{outcome}");
    let noted = records_of(&world, run, PLANNER_CONTEXT);
    assert_eq!(
        noted.len(),
        1,
        "the note to lint was not recorded once: {noted:?}"
    );
    assert_eq!(
        claimed_with_no_outcome(&world, run),
        None,
        "an envelope was left claimed with no outcome"
    );
}

/// A cancel beside a live note in one envelope is applied as that envelope is
/// handed, without waiting on the note's conversation, and a later cancel of the
/// same node is judged against the node it parked.
///
/// `[note lint, cancel build]` is answered as it is handed — its note `queued` on
/// `lint`'s held turn, its cancel applied — so `build` is cancelled within thirty
/// seconds with `lint` still held, and a second cancel of `build` claimed after it
/// is refused for a node already parked, at once. Once `lint` answers, its note is
/// recorded, the envelope still has its one answer, and its cancel is recorded
/// once.
#[test]
fn a_cancel_beside_a_live_note_is_applied_as_its_envelope_is_handed() {
    let world = World::new("note-cancel-beside");
    let run = "cancelbeside";
    held_cancellable_conversation(&world, run, vec![agent("build", &[]), agent("lint", &[])]);
    let to_lint = submitted(
        &world,
        run,
        &json!({"version": 2, "commands": [
            note_op("lint", "worker", PLANNER_CONTEXT, None),
            {"op": "cancel", "id": "build", "reason": OVERTAKEN_CANCEL},
        ]})
        .to_string(),
    );
    world.until("the note to wait in lint's inbox", |world| {
        awaiting_an_answer(world, run) == 1
    });
    let beside = queued_id_of(&world, run, OVERTAKEN_CANCEL);
    world.until_within(
        CANCEL_PATIENCE,
        "the cancel beside the note to be applied",
        |world| committed_at(&world.journal(run), "cancel", "reason", OVERTAKEN_CANCEL).is_some(),
    );
    assert_eq!(
        receipt(to_lint)["notes"],
        json!({"lint": "queued"}),
        "the envelope of the note and the cancel was not answered as it was handed"
    );
    // A second cancel of `build` is judged against the node the first parked,
    // and refused — by `reply` itself, which checks it against the record.
    let output = submitted(
        &world,
        run,
        &envelope(json!({"op": "cancel", "id": "build", "reason": "wedged in a tool call"})),
    )
    .wait_with_output()
    .expect("the binary runs");
    let said = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        output.status.code(),
        Some(REFUSED),
        "a cancel of a node already parked was not refused: {said}"
    );
    assert!(
        said.contains("already parked"),
        "the second cancel was not judged against the node the first parked: {said}"
    );
    assert!(
        awaiting_an_answer(&world, run) == 1 && note_record_of(&world, run, beside, 0).is_none(),
        "lint answered, so nothing showed the cancel applied without waiting for it"
    );

    release(&world.fakes, "turn.go");
    release(&world.fakes, "turn.settle");
    note_recorded(&world, run, beside, 0);
    world.until("lint to settle", |world| {
        world
            .events_of(run, "node-settled")
            .iter()
            .any(|event| event["labels"]["node"] == "lint")
    });
    assert_eq!(
        outcomes_for(&world, run, beside),
        1,
        "the envelope was not answered once"
    );
    let journal = world.journal(run);
    let recorded: Vec<&str> = journal
        .iter()
        .filter(|event| event["payload"]["command"]["reason"] == OVERTAKEN_CANCEL)
        .filter_map(|event| event["kind"].as_str())
        .collect();
    assert_eq!(
        recorded,
        ["edit-committed"],
        "the cancel was not recorded once"
    );
    assert_eq!(
        claimed_with_no_outcome(&world, run),
        None,
        "an envelope was left claimed with no outcome"
    );
}

/// A note an envelope offers into a node a later cancel parks, still untaken, is
/// refused as preempted, naming the cancel, while the same envelope's note to
/// another node is left to that node's conversation — and the envelope keeps the
/// one answer it was given as both were queued.
///
/// Both notes are offered at once, one to each receiver, so the note to `build`
/// is in its conversation's inbox when the cancel comes: the cancel answers it in
/// that conversation's place, and what the conversation says later is dropped.
#[test]
fn an_untaken_note_into_a_cancelled_node_is_preempted_beside_one_another_node_read() {
    let world = World::new("note-cancel-overtaken-note");
    let run = "overtakennote";
    held_cancellable_conversation(&world, run, vec![agent("build", &[]), agent("lint", &[])]);
    let queue = world.run_file(run, "channel/commands.jsonl");
    let queued = |text: &str| {
        let text = text.to_string();
        let queue = queue.clone();
        move |_: &World| std::fs::read_to_string(&queue).is_ok_and(|held| held.contains(&text))
    };

    let to_both = submitted(
        &world,
        run,
        &json!({"version": 2, "commands": [
            note_op("lint", "worker", LINT_NOTE, None),
            note_op("build", "worker", PREEMPTED_NOTE, None),
        ]})
        .to_string(),
    );
    world.until("both notes to wait in their inboxes", |world| {
        awaiting_an_answer(world, run) == 2
    });
    assert_eq!(
        receipt(to_both)["notes"],
        json!({"build": "queued", "lint": "queued"})
    );
    let both = queued_id_of(&world, run, LINT_NOTE);
    let cancel = submitted(
        &world,
        run,
        &envelope(json!({"op": "cancel", "id": "build", "reason": "wedged in a tool call"})),
    );
    world.until("the cancel to be queued", queued("wedged in a tool call"));
    let cancel_id = queued_id_of(&world, run, "wedged in a tool call");
    world.until_within(CANCEL_PATIENCE, "the cancel to be applied", |world| {
        outcome_of(world, run, cancel_id).is_some()
    });
    assert!(
        answered(cancel).contains("\"state\":\"applied\""),
        "the cancel was not applied"
    );
    assert!(
        note_record_of(&world, run, both, 0).is_none(),
        "lint's note was answered before the cancel, so nothing showed it left alone"
    );
    assert_preempted_at(&world, run, both, 1, cancel_id, PREEMPTED_NOTE);

    release(&world.fakes, "turn.go");
    release(&world.fakes, "turn.settle");
    assert_eq!(
        note_recorded(&world, run, both, 0)["kind"],
        json!("edit-committed"),
        "the note lint read was not committed"
    );
    world.until("lint to settle", |world| {
        world
            .events_of(run, "node-settled")
            .iter()
            .any(|event| event["labels"]["node"] == "lint")
    });
    assert_preempted_at(&world, run, both, 1, cancel_id, PREEMPTED_NOTE);
    assert_eq!(
        claimed_with_no_outcome(&world, run),
        None,
        "an envelope was left claimed with no outcome"
    );
}

/// A node added after both the nodes notes are waiting on.
const AFTER_BOTH: &str = "after-both";

/// Notes to two conversations wait in both inboxes at once, and an envelope naming
/// both nodes waits for neither.
///
/// Each receiver a note is offered to is handed to a delivery thread of its own,
/// so a note to one conversation is offered while another conversation's turn
/// still holds the first: with one thread for every note, the second would wait in
/// that thread behind the first and never reach its inbox until the first turn
/// ended. Both turns are held on the one shared pair of gates here, so both
/// answers come together; one receiver answering while another is still held is
/// `a_note_to_each_of_two_receivers_is_recorded_as_each_answers`.
#[test]
fn notes_to_two_conversations_wait_in_both_inboxes_at_once() {
    let world = World::new("note-two-inboxes");
    let run = "twoinboxes";
    held_heartbeating_conversation(&world, run, vec![agent("build", &[]), agent("lint", &[])]);
    world.until("both workers' turns to open", |world| {
        let opened = world.events_of(run, "turn-started");
        ["build", "lint"]
            .iter()
            .all(|node| opened.iter().any(|event| event["labels"]["node"] == *node))
    });

    let to_build = submitted(
        &world,
        run,
        &envelope(note_op("build", "worker", NOTE, None)),
    );
    let to_lint = submitted(
        &world,
        run,
        &envelope(note_op("lint", "worker", PLANNER_CONTEXT, None)),
    );
    world.until(
        "both notes to wait in their conversations' inboxes",
        |world| awaiting_an_answer(world, run) == 2,
    );
    for reply in [to_build, to_lint] {
        let answer = receipt(reply);
        assert_eq!(answer["state"], json!("applied"), "{answer}");
    }
    let about_both = submitted(
        &world,
        run,
        &envelope(json!({"op": "add", "node": agent(AFTER_BOTH, &["build", "lint"])})),
    );
    assert!(
        answered(about_both).contains("\"state\":\"applied\""),
        "the envelope naming both nodes waited on their notes"
    );
    assert_eq!(
        awaiting_an_answer(&world, run),
        2,
        "a note was answered, so nothing showed the envelope naming both applied while both \
         waited"
    );

    release(&world.fakes, "turn.go");
    release(&world.fakes, "turn.settle");
    for text in [NOTE, PLANNER_CONTEXT] {
        note_recorded(&world, run, queued_id_of(&world, run, text), 0);
    }
    let journal = world.journal(run);
    let at = |op, field, value| {
        committed_at(&journal, op, field, value)
            .unwrap_or_else(|| panic!("no {op} reading {value} was committed"))
    };
    let notes = at("note", "id", "build").min(at("note", "id", "lint"));
    let added = journal
        .iter()
        .position(|event| {
            event["kind"] == "edit-committed"
                && event["payload"]["command"]["node"]["id"] == AFTER_BOTH
        })
        .expect("the node after both was committed");
    assert!(
        added < notes,
        "the envelope naming both nodes was committed after a note it waited on"
    );

    world.until("the run to settle", |world| {
        world.events_of(run, "node-settled").len() == 3
    });
}

/// [`held_heartbeating_conversation`], with each node's first worker turn held on
/// a pair of gates of its own — see [`release_turn_of`] — so one conversation can
/// answer while another is still held, and waited on until every one is open.
/// A later turn is not held unless a journey names it in `turn.gates` too.
fn held_apart(world: &World, run: &str, nodes: Vec<Value>) {
    let ids: Vec<String> = nodes
        .iter()
        .map(|node| node["id"].as_str().expect("a node id").to_string())
        .collect();
    // Each worker's prompt carries its own node's task, `Do <id>.`.
    let gates: String = ids
        .iter()
        .map(|id| format!("Do {id}. turn-{id}\n"))
        .collect();
    world.script("turn.gates", &gates);
    held_heartbeating_conversation(world, run, nodes);
    world.until("every worker's turn to open", |world| {
        let opened = world.events_of(run, "turn-started");
        ids.iter()
            .all(|node| opened.iter().any(|event| event["labels"]["node"] == *node))
    });
}

/// Release the held turn of `node`'s worker, and no other, under [`held_apart`],
/// once every live note queued to that node is in its conversation's hands.
///
/// onejudge looks for a note only as the held turn returns, so a turn released
/// while its note is still on its way ends with nothing in the inbox, the node
/// settled, and the note recorded after the dispatch it was meant for. The wait
/// is on the member's own `note-admitted`, relayed into the run's journal, for as
/// many notes as the run's command queue holds for the node to be delivered live.
fn release_turn_of(world: &World, run: &str, node: &str) {
    world.until(
        &format!("every live note to {node} to be admitted"),
        |world| admitted_to(world, run, node) >= live_notes_to(world, run, node),
    );
    release(&world.fakes, &format!("turn-{node}.go"));
    release(&world.fakes, &format!("turn-{node}.settle"));
}

/// How many notes the run's stream shows admitted into `node`'s conversation.
fn admitted_to(world: &World, run: &str, node: &str) -> usize {
    world
        .events_of(run, "note-admitted")
        .iter()
        .filter(|event| event["labels"]["node"] == node)
        .count()
}

/// How many notes the run's command queue holds for `node` that ask for a live
/// attempt.
fn live_notes_to(world: &World, run: &str, node: &str) -> usize {
    std::fs::read_to_string(world.run_file(run, "channel/commands.jsonl"))
        .unwrap_or_default()
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .flat_map(|envelope| envelope["commands"].as_array().cloned().unwrap_or_default())
        .filter(|command| {
            command["op"] == "note" && command["id"] == node && command["deliver"] != "next"
        })
        .count()
}

/// Where the journal records the note to `node` reading `text` as committed.
fn noted_at(journal: &[Value], node: &str, text: &str) -> Option<usize> {
    journal.iter().position(|event| {
        event["kind"] == "edit-committed"
            && event["payload"]["command"]["op"] == "note"
            && event["payload"]["command"]["id"] == node
            && event["payload"]["command"]["text"] == text
    })
}

/// A note for `build` in a fan-out envelope.
const BUILD_NOTE: &str = "build: the fixture moved to fixtures/v2";

/// A note for `docs` in a fan-out envelope.
const DOCS_NOTE: &str = "docs: describe only the flags that shipped";

/// One envelope's notes to two receivers are offered at once and each is
/// recorded when its own receiver answers; the envelope's one outcome was
/// written as both were handed, each `queued`, and is never written again.
///
/// `build`'s turn is held for as long as the journey says, and `lint`'s is
/// released first: `lint`'s note is committed, and its worker handed it, while
/// `build`'s is still waiting — and the envelope keeps its one answer once
/// `build` answers too.
#[test]
fn a_note_to_each_of_two_receivers_is_recorded_as_each_answers() {
    let world = World::new("note-fan-out");
    let run = "fanout";
    held_apart(&world, run, vec![agent("build", &[]), agent("lint", &[])]);

    let both = submitted(
        &world,
        run,
        &json!({"version": 2, "commands": [
            note_op("build", "worker", BUILD_NOTE, None),
            note_op("lint", "worker", LINT_NOTE, None),
        ]})
        .to_string(),
    );
    world.until("both notes to wait in their inboxes", |world| {
        awaiting_an_answer(world, run) == 2
    });
    assert_eq!(
        receipt(both)["notes"],
        json!({"build": "queued", "lint": "queued"})
    );
    let id = queued_id_of(&world, run, BUILD_NOTE);

    release_turn_of(&world, run, "lint");
    world.until("lint's note to be recorded", |world| {
        noted_at(&world.journal(run), "lint", LINT_NOTE).is_some()
    });
    world.until("lint's worker to be handed its note", |world| {
        worked(world)
            .iter()
            .any(|prompt| prompt.contains(LINT_NOTE))
    });
    // The stream relays lint's answer to its offer on its own clock, after the
    // note's record may already be written; build's offer is still unanswered.
    world.until("only build's note to still wait in an inbox", |world| {
        awaiting_an_answer(world, run) == 1
    });
    assert!(
        noted_at(&world.journal(run), "build", BUILD_NOTE).is_none(),
        "build answered, so nothing showed lint recorded while build was held"
    );

    release_turn_of(&world, run, "build");
    note_recorded(&world, run, id, 0);
    let outcomes: Vec<Value> = world
        .command_outcomes(run)
        .into_iter()
        .filter(|outcome| outcome["id"] == id)
        .collect();
    let [outcome] = &outcomes[..] else {
        panic!("the envelope was not answered once: {outcomes:#?}");
    };
    assert_eq!(outcome["applied"], json!(true), "{outcome}");
    assert_eq!(
        [0, 1].map(|index| outcome["results"][index]["outcome"].clone()),
        [json!("queued"), json!("queued")],
        "{outcome}"
    );
    let journal = world.journal(run);
    let lint = noted_at(&journal, "lint", LINT_NOTE).expect("lint's note");
    let build = noted_at(&journal, "build", BUILD_NOTE).expect("build's note");
    assert!(lint < build, "build's note was recorded ahead of lint's");
    world.until("the run to settle", |world| {
        world.events_of(run, "node-settled").len() == 2
    });
}

/// Three receivers of one envelope each answer on their own, in whatever order
/// their turns end, and the envelope keeps the one answer it was given as all
/// three were queued.
#[test]
fn each_of_three_receivers_of_one_envelope_is_recorded_as_it_answers() {
    let world = World::new("note-fan-out-three");
    let run = "fanoutthree";
    held_apart(
        &world,
        run,
        vec![agent("build", &[]), agent("lint", &[]), agent("docs", &[])],
    );

    let all = submitted(
        &world,
        run,
        &json!({"version": 2, "commands": [
            note_op("build", "worker", BUILD_NOTE, None),
            note_op("lint", "worker", LINT_NOTE, None),
            note_op("docs", "worker", DOCS_NOTE, None),
        ]})
        .to_string(),
    );
    world.until("all three notes to wait in their inboxes", |world| {
        awaiting_an_answer(world, run) == 3
    });
    assert_eq!(
        receipt(all)["notes"],
        json!({"build": "queued", "docs": "queued", "lint": "queued"})
    );
    let id = queued_id_of(&world, run, BUILD_NOTE);
    let recorded = |world: &World| {
        let journal = world.journal(run);
        [
            noted_at(&journal, "build", BUILD_NOTE).is_some(),
            noted_at(&journal, "lint", LINT_NOTE).is_some(),
            noted_at(&journal, "docs", DOCS_NOTE).is_some(),
        ]
    };

    release_turn_of(&world, run, "lint");
    world.until("lint's note to be recorded", |world| recorded(world)[1]);
    assert_eq!(recorded(&world), [false, true, false]);

    release_turn_of(&world, run, "docs");
    world.until("docs' note to be recorded", |world| recorded(world)[2]);
    assert_eq!(recorded(&world), [false, true, true]);

    release_turn_of(&world, run, "build");
    note_recorded(&world, run, id, 0);
    assert_eq!(
        outcomes_for(&world, run, id),
        1,
        "the envelope was answered again as its receivers answered"
    );
    let journal = world.journal(run);
    let order = [
        noted_at(&journal, "lint", LINT_NOTE),
        noted_at(&journal, "docs", DOCS_NOTE),
        noted_at(&journal, "build", BUILD_NOTE),
    ];
    assert!(
        order.windows(2).all(|pair| pair[0] < pair[1]),
        "the receivers were not each recorded in the order they answered: {order:?}"
    );
    world.until("the run to settle", |world| {
        world.events_of(run, "node-settled").len() == 3
    });
}

/// A note waiting on a receiver holds back no edit, whichever node it names.
///
/// Envelope 1 has notes to `build`, held, and `lint`. Envelopes naming only
/// `other` — adding it, then amending it — are applied at once; once `lint` has
/// answered its note, an envelope naming `lint` is applied, and its record
/// written, with `build` still held; and an envelope naming `build` is applied
/// at once too, ahead of `build`'s note.
#[test]
fn a_note_waiting_on_a_receiver_holds_back_no_edit_to_any_node() {
    let world = World::new("note-per-receiver");
    let run = "perreceiver";
    held_apart(&world, run, vec![agent("build", &[]), agent("lint", &[])]);
    // The turn each note opens is held too, on gates of its own, so each node is
    // still running when an edit to it is claimed; and `other`, added below, is
    // held the same way, so it is still running when it is amended.
    world.script(
        "turn.gates",
        &format!(
            "Do build. turn-build\nDo lint. turn-lint\n{BUILD_NOTE} turn-build-noted\n\
             {LINT_NOTE} turn-lint-noted\nDo other. turn-other\n"
        ),
    );

    let notes = submitted(
        &world,
        run,
        &json!({"version": 2, "commands": [
            note_op("build", "worker", BUILD_NOTE, None),
            note_op("lint", "worker", LINT_NOTE, None),
        ]})
        .to_string(),
    );
    world.until("both notes to wait in their inboxes", |world| {
        awaiting_an_answer(world, run) == 2
    });
    let notes_id = queued_id_of(&world, run, BUILD_NOTE);
    assert!(
        answered(submitted(
            &world,
            run,
            &envelope(json!({"op": "add", "node": agent("other", &[])})),
        ))
        .contains("\"state\":\"applied\""),
        "an envelope naming only a node no note waits on was not applied"
    );
    assert!(
        answered(submitted(
            &world,
            run,
            &envelope(json!({"op": "amend", "id": "other", "text": OTHER_RULING})),
        ))
        .contains("\"state\":\"applied\""),
        "an amend naming only a node no note waits on was not applied"
    );
    assert_eq!(awaiting_an_answer(&world, run), 2);

    release_turn_of(&world, run, "lint");
    world.until("lint's note to be recorded", |world| {
        noted_at(&world.journal(run), "lint", LINT_NOTE).is_some()
    });
    assert!(
        answered(submitted(
            &world,
            run,
            &envelope(json!({"op": "amend", "id": "lint", "text": LINT_RULING})),
        ))
        .contains("\"state\":\"applied\""),
        "an envelope naming a receiver that answered waited on the envelope's other one"
    );
    let journal = world.journal(run);
    assert!(
        committed_at(&journal, "amend", "text", LINT_RULING).is_some()
            && noted_at(&journal, "build", BUILD_NOTE).is_none(),
        "lint's edit was not committed while build's note was still waiting"
    );

    assert!(
        answered(submitted(
            &world,
            run,
            &envelope(json!({"op": "amend", "id": "build", "text": BUILD_RULING})),
        ))
        .contains("\"state\":\"applied\""),
        "an amend of build waited on build's note"
    );
    assert!(
        noted_at(&world.journal(run), "build", BUILD_NOTE).is_none(),
        "build answered, so nothing showed its amend applied while its note waited"
    );

    release_turn_of(&world, run, "build");
    assert_eq!(receipt(notes)["state"], json!("applied"));
    note_recorded(&world, run, notes_id, 0);
    let journal = world.journal(run);
    assert!(
        committed_at(&journal, "amend", "text", BUILD_RULING)
            < noted_at(&journal, "build", BUILD_NOTE),
        "the amend of build waited for build's note"
    );
    for turn in ["build-noted", "lint-noted", "other"] {
        release_turn_of(&world, run, turn);
    }
    world.until("the run to settle", |world| {
        world.events_of(run, "node-settled").len() == 3
    });
}

/// A blocking finding about a node.
const BLOCKING_FINDING: &str = "build's branch no longer builds on main";

/// A finding about a node a live note is waiting on reaches the planner while
/// the note still waits — non-blocking or blocking.
///
/// What a monitor finds about a node is most worth reading while that node is
/// still working, and a finding edits nothing an edit to the node could overtake.
#[test]
fn a_finding_about_a_node_surfaces_while_its_note_waits() {
    let world = World::new("note-finding-unheld");
    let run = "findingunheld";
    held_heartbeating_conversation(&world, run, vec![agent("build", &[])]);
    let note = submitted(
        &world,
        run,
        &envelope(note_op("build", "worker", NOTE, None)),
    );
    world.until("the note to wait in the conversation's inbox", |world| {
        awaiting_an_answer(world, run) == 1
    });
    for finding in [
        json!({"op": "finding", "id": "build", "message": FINDING}),
        json!({"op": "finding", "id": "build", "message": BLOCKING_FINDING, "blocking": true}),
    ] {
        assert!(
            answered(submitted(&world, run, &envelope(finding.clone())))
                .contains("\"state\":\"applied\""),
            "{finding} was not applied while the note waited"
        );
    }
    world.until("both findings to reach the planner channel", |world| {
        let surfaced = world.queued_surfaces(run);
        [FINDING, BLOCKING_FINDING].iter().all(|message| {
            surfaced
                .iter()
                .any(|record| record.to_string().contains(message))
        })
    });
    assert_eq!(
        awaiting_an_answer(&world, run),
        1,
        "the conversation answered the note, so nothing showed a finding surfaced ahead of it"
    );
    assert!(
        world
            .events_of(run, "edit-committed")
            .iter()
            .all(|event| event["payload"]["command"]["op"] != "note"),
        "the note was recorded before its conversation answered it"
    );
    release(&world.fakes, "turn.go");
    release(&world.fakes, "turn.settle");
    assert!(answered(note).contains("\"state\":\"applied\""));
}

/// The amend sent beside a note in the envelope [`an_envelope_is_answered_as_its_note_is_queued_and_the_receiver_takes_its_notes_in_order`]
/// sends first.
const QUEUED_RULING: &str = "build: keep the change to the fixture loader";

/// The amend that journey sends on its own while the note is still queued.
const LATER_AMEND: &str = "build: and leave the loader's error text alone";

/// The second note that journey sends to the same node.
const LATER_NOTE: &str = "build: the reviewer is happy with the smaller diff";

/// Every entry of the run's `channel/deliveries.json`, each read through the
/// channel layout's own published type, beside the envelope id it names.
fn sidecar_of(world: &World, run: &str) -> Vec<(u64, onepipeline::channel::deliveries::Delivery)> {
    let Ok(text) = std::fs::read_to_string(world.run_file(run, "channel/deliveries.json")) else {
        return Vec::new();
    };
    let document: Value = serde_json::from_str(&text).expect("the sidecar is JSON");
    assert_eq!(document["schema_version"], json!(1), "{document}");
    document["deliveries"]
        .as_array()
        .expect("the sidecar lists its deliveries")
        .iter()
        .map(|entry| {
            let envelope = entry["envelope"]
                .as_str()
                .and_then(|id| id.parse().ok())
                .unwrap_or_else(|| panic!("an entry names no envelope: {entry}"));
            let delivery = serde_json::from_value(entry.clone())
                .unwrap_or_else(|error| panic!("an entry is not a Delivery: {error}: {entry}"));
            (envelope, delivery)
        })
        .collect()
}

/// Whether `status` names a note of envelope `id` to `node` as waiting in an
/// inbox: one `inbox:` line per admitted note not yet taken.
fn inbox_names(status: &str, id: u64, node: &str) -> bool {
    status.lines().any(|line| {
        line.trim_start()
            .starts_with(&format!("inbox: envelope {id}'s note "))
            && line.contains(&format!(" to {node} ("))
    })
}

/// The queued notes `status --json`'s delivery reading names, as `(envelope,
/// state, node)`.
fn inbox_reading(world: &World, run: &str) -> Vec<(String, String, String)> {
    let reading = world.run(&["status", run, "--json"]);
    reading.exited(0);
    let reading = reading.json();
    assert!(
        reading.get("unanswered").is_none(),
        "the reading names an envelope claimed with no outcome: {reading}"
    );
    reading["inbox"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|note| {
            let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
            (
                text(&note["envelope"]),
                text(&note["delivery"]["state"]),
                text(&note["delivery"]["node"]),
            )
        })
        .collect()
}

/// An envelope carrying a live note to a node whose worker is mid-turn is
/// answered at once, the note `queued` in that node's inbox; everything the
/// envelope carries beside it, and every later edit to the node, is applied
/// without waiting for the turn; a later note to the node is answered `queued`
/// too and waits behind the first; and once the turn ends the node takes both,
/// in the order sent, each journalled as its own record, with no answer
/// rewritten.
///
/// The regression journey for envelopes 201 and 203 of `ci-time-budgets-wave1`:
/// `[amend X, note X]` and a later `[amend X]` to a node whose worker held one
/// turn for hours went unanswered for hours, because the envelope's outcome
/// waited for the turn to end and the later one was held behind it. Here the
/// worker's turn is held for the whole first half, and what is asserted is what
/// was answered while it was held: the command-outcomes queue, the receipt, the
/// journal, `status`, `status --json` and the sidecar.
#[test]
fn an_envelope_is_answered_as_its_note_is_queued_and_the_receiver_takes_its_notes_in_order() {
    let world = World::new("note-answered-queued");
    let run = "answeredqueued";
    // Every worker turn holds, and consumes its gates as it ends, so the turn the
    // first note opens is held for the second note exactly as the first was.
    world.script("turn.hold-each", "");
    held_heartbeating_conversation(&world, run, vec![agent("build", &[])]);

    let first = submitted(
        &world,
        run,
        &json!({"version": 2, "commands": [
            {"op": "amend", "id": "build", "text": QUEUED_RULING},
            note_op("build", "worker", NOTE, None),
        ]})
        .to_string(),
    );
    let answer = receipt(first);
    assert_eq!(answer["state"], json!("applied"), "{answer}");
    assert_eq!(
        answer["notes"],
        json!({"build": "queued"}),
        "the receipt does not say the note waits: {answer}"
    );
    let first_id = queued_id_of(&world, run, NOTE);
    assert_eq!(answer["reply"], json!(first_id), "{answer}");
    let outcome = outcome_of(&world, run, first_id).expect("the envelope is answered");
    assert_eq!(outcome["applied"], json!(true), "{outcome}");
    assert_eq!(
        [0, 1].map(|index| outcome["results"][index]["outcome"].clone()),
        [json!("applied"), json!("queued")],
        "the amend is not applied and the note queued: {outcome}"
    );
    assert!(
        committed_at(&world.journal(run), "amend", "text", QUEUED_RULING).is_some(),
        "the amend beside the note is not in the journal as edit-committed"
    );
    world.until("the note to wait in the conversation's inbox", |world| {
        awaiting_an_answer(world, run) == 1
    });
    assert!(
        note_record_of(&world, run, first_id, 1).is_none(),
        "the turn took the note, so nothing above was answered while it was held"
    );

    // While the turn is held, every reading names the note queued in build's
    // inbox.
    world.until("status to name the note in build's inbox", |world| {
        inbox_names(&world.run(&["status", run]).stdout, first_id, "build")
    });
    assert_eq!(
        inbox_reading(&world, run),
        [(
            first_id.to_string(),
            "queued".to_owned(),
            "build".to_owned()
        )],
        "status --json does not name the note queued in build's inbox"
    );
    let sidecar = sidecar_of(&world, run);
    let [(in_sidecar, onepipeline::channel::deliveries::Delivery::Queued { node, .. })] =
        &sidecar[..]
    else {
        panic!("deliveries.json does not record the one queued note: {sidecar:?}");
    };
    assert_eq!((*in_sidecar, node.as_str()), (first_id, "build"));
    let status = world.run(&["status", run]);
    status.exited(0);
    assert!(
        !status.stdout.to_lowercase().contains("abandon")
            && !status.stdout.contains("claimed with no outcome"),
        "status reads the answered envelope as unanswered or abandoned:\n{}",
        status.stdout
    );

    // A later amend of the node is applied at once, and a later note to it is
    // answered queued, behind the first.
    let later = submitted(
        &world,
        run,
        &envelope(json!({"op": "amend", "id": "build", "text": LATER_AMEND})),
    );
    let answer = receipt(later);
    assert_eq!(
        (&answer["state"], answer.get("notes")),
        (&json!("applied"), None),
        "the later amend waited on the note: {answer}"
    );
    assert!(committed_at(&world.journal(run), "amend", "text", LATER_AMEND).is_some());
    let second = submitted(
        &world,
        run,
        &envelope(note_op("build", "worker", LATER_NOTE, None)),
    );
    let answer = receipt(second);
    assert_eq!(
        (&answer["state"], &answer["notes"]),
        (&json!("applied"), &json!({"build": "queued"})),
        "the second note's envelope was not answered with its note queued: {answer}"
    );
    let second_id = queued_id_of(&world, run, LATER_NOTE);
    let outcome = outcome_of(&world, run, second_id).expect("answered");
    assert_eq!(
        outcome["results"][0]["outcome"],
        json!("queued"),
        "{outcome}"
    );
    assert_eq!(
        awaiting_an_answer(&world, run),
        1,
        "the second note was offered while the first was still waiting"
    );
    assert!(
        note_record_of(&world, run, first_id, 1).is_none(),
        "the turn took the first note, so nothing above was answered while it was held"
    );
    world.until("status to name both notes in build's inbox", |world| {
        let status = world.run(&["status", run]).stdout;
        inbox_names(&status, first_id, "build") && inbox_names(&status, second_id, "build")
    });
    assert_eq!(
        inbox_reading(&world, run),
        [first_id, second_id].map(|id| (id.to_string(), "queued".to_owned(), "build".to_owned())),
        "status --json does not name both notes queued in build's inbox"
    );

    // A sidecar this build cannot read says nothing of any inbox, and nothing it
    // says is read as abandoned.
    let path = world.run_file(run, "channel/deliveries.json");
    let written = std::fs::read_to_string(&path).expect("the live driver wrote its sidecar");
    for document in [
        "not a delivery document".to_string(),
        json!({"schema_version": 2, "deliveries": [
            {"envelope": first_id.to_string(), "state": "queued", "node": "build",
             "since": "2026-10-18T09:00:00.000Z"},
        ]})
        .to_string(),
        json!({"schema_version": 1, "deliveries": [
            {"envelope": first_id.to_string(), "state": "queued", "node": " ",
             "since": "2026-10-18T09:00:00.000Z"},
        ]})
        .to_string(),
    ] {
        std::fs::write(&path, &document).expect("the sidecar is overwritten");
        let status = world.run(&["status", run]);
        status.exited(0);
        assert!(
            !status.stdout.contains("inbox:") && !status.stdout.to_lowercase().contains("abandon"),
            "status read the sidecar {document} as naming an inbox:\n{}",
            status.stdout
        );
        assert!(inbox_reading(&world, run).is_empty(), "{document}");
    }
    std::fs::write(&path, written).expect("the sidecar is put back");

    // The turn ends, and the node takes the first note; the turn it opens on it is
    // held too, and takes the second as it ends.
    let answers = world.command_outcomes(run).len();
    let offered = admitted(&world, run);
    release(&world.fakes, "turn.go");
    release(&world.fakes, "turn.settle");
    note_recorded(&world, run, first_id, 1);
    world.until(
        "the second note to wait in the conversation's inbox",
        |world| admitted(world, run) > offered && awaiting_an_answer(world, run) == 1,
    );
    std::fs::remove_file(world.fakes.join("turn.hold")).expect("the hold is lifted");
    release(&world.fakes, "turn.go");
    release(&world.fakes, "turn.settle");
    note_recorded(&world, run, second_id, 0);
    let journal = world.journal(run);
    let taken: Vec<usize> = [(first_id, 1), (second_id, 0)]
        .iter()
        .map(|(id, index)| {
            let at = journal
                .iter()
                .position(|event| is_record_of(event, *id, *index))
                .expect("recorded");
            assert_eq!(
                journal[at]["kind"],
                json!("edit-committed"),
                "{}",
                journal[at]
            );
            assert_eq!(
                note_records_of(&world, run, *id, *index),
                1,
                "note {index} of envelope {id} was recorded more than once"
            );
            at
        })
        .collect();
    assert!(
        taken[0] < taken[1],
        "the node took the notes out of the order they were sent"
    );
    let texts: Vec<Value> = taken
        .iter()
        .map(|at| journal[*at]["payload"]["operations"][0]["text"].clone())
        .collect();
    assert_eq!(texts, [json!(NOTE), json!(LATER_NOTE)]);
    assert_eq!(
        world.command_outcomes(run).len(),
        answers,
        "an envelope was answered again once its note was taken"
    );
    for id in [first_id, second_id] {
        assert_eq!(outcomes_for(&world, run, id), 1, "envelope {id}");
    }

    // Neither reading, nor the sidecar, lists either note as waiting any more,
    // and `status` shows what became of each.
    world.until("status to drop both notes from build's inbox", |world| {
        !world.run(&["status", run]).stdout.contains("inbox:")
    });
    assert!(inbox_reading(&world, run).is_empty());
    // `status` reads a note the journal answers as answered, and the driver
    // rewrites its sidecar only after journalling, so the sidecar may still list
    // the taken notes when `status` has dropped them: it is waited on, not read once.
    world.until("deliveries.json to list neither taken note", |world| {
        sidecar_of(world, run).is_empty()
    });
    let status = world.run(&["status", run]);
    status.exited(0);
    for (id, index) in [(first_id, 1), (second_id, 0)] {
        let line = format!("note: envelope {id}'s note {index} to build, answered queued — note-delivered `worker`");
        assert!(
            status.stdout.contains(&line),
            "status does not show note {index} of envelope {id}'s note-delivered result:\n{}",
            status.stdout
        );
    }
    world.until("the run to settle", |world| {
        !world.events_of(run, "node-settled").is_empty()
    });
}

/// Of one envelope's notes to two receivers, `status` names each receiver's inbox
/// still holding its note and drops each as it answers, and `status --json` names
/// the same. Once both have answered, nothing is named waiting, and each note's
/// result is shown.
#[test]
fn status_names_each_receivers_inbox_and_drops_each_as_it_answers() {
    let world = World::new("note-status-receivers");
    let run = "statusreceivers";
    held_apart(&world, run, vec![agent("build", &[]), agent("lint", &[])]);
    let both = submitted(
        &world,
        run,
        &json!({"version": 2, "commands": [
            note_op("build", "worker", BUILD_NOTE, None),
            note_op("lint", "worker", LINT_NOTE, None),
        ]})
        .to_string(),
    );
    world.until("both notes to wait in their inboxes", |world| {
        awaiting_an_answer(world, run) == 2
    });
    assert_eq!(receipt(both)["state"], json!("applied"));
    let id = queued_id_of(&world, run, BUILD_NOTE);
    world.until("status to name both receivers' inboxes", |world| {
        let status = world.run(&["status", run]).stdout;
        inbox_names(&status, id, "build") && inbox_names(&status, id, "lint")
    });
    let named = |nodes: &[&str]| -> Vec<(String, String, String)> {
        nodes
            .iter()
            .map(|node| (id.to_string(), "queued".to_owned(), (*node).to_owned()))
            .collect()
    };
    assert_eq!(inbox_reading(&world, run), named(&["build", "lint"]));

    release_turn_of(&world, run, "build");
    note_recorded(&world, run, id, 0);
    world.until("status to drop build and keep lint", |world| {
        let status = world.run(&["status", run]).stdout;
        !inbox_names(&status, id, "build") && inbox_names(&status, id, "lint")
    });
    assert_eq!(inbox_reading(&world, run), named(&["lint"]));
    let status = world.run(&["status", run]);
    assert!(
        !status.stdout.to_lowercase().contains("abandon"),
        "status called a note in an inbox abandoned:\n{}",
        status.stdout
    );
    assert!(
        status.stdout.contains(&format!(
            "note: envelope {id}'s note 0 to build, answered queued — note-delivered"
        )),
        "status does not show build's note's result:\n{}",
        status.stdout
    );

    release_turn_of(&world, run, "lint");
    note_recorded(&world, run, id, 1);
    world.until("status to name no inbox", |world| {
        !world.run(&["status", run]).stdout.contains("inbox:")
    });
    assert_eq!(inbox_reading(&world, run), named(&[]));
    world.until("the run to settle", |world| {
        world.events_of(run, "node-settled").len() == 2
    });
}

/// A driver that dies with one receiver of an envelope answered and another's
/// note still queued leaves the next driver to record the queued one: refused —
/// journalled once, as that note's own record, saying whether it was read is not
/// known — rather than offered again, and the envelope's one answer, written as
/// both notes were handed, is not written again.
///
/// The regression journey for onepipeline#512's first half: no note of the
/// envelope is recorded twice, and `status` shows what became of each.
#[cfg(unix)]
#[test]
fn a_receiver_still_delivering_when_its_driver_died_is_refused_by_the_next() {
    let world = World::new("note-died-delivering");
    let run = "dieddelivering";
    held_apart(&world, run, vec![agent("build", &[]), agent("lint", &[])]);
    let both = submitted(
        &world,
        run,
        &json!({"version": 2, "commands": [
            note_op("build", "worker", BUILD_NOTE, None),
            note_op("lint", "worker", LINT_NOTE, None),
        ]})
        .to_string(),
    );
    world.until("both notes to wait in their inboxes", |world| {
        awaiting_an_answer(world, run) == 2
    });
    assert_eq!(
        receipt(both)["notes"],
        json!({"build": "queued", "lint": "queued"})
    );
    let id = queued_id_of(&world, run, BUILD_NOTE);
    release_turn_of(&world, run, "lint");
    note_recorded(&world, run, id, 1);

    harness::end_driver(&world, run);
    assert!(
        note_record_of(&world, run, id, 0).is_none(),
        "build's note was recorded before its driver died"
    );
    let status = world.run(&["status", run]);
    status.exited(0);
    assert!(
        !status.stdout.contains("inbox:")
            && status.stdout.contains(&format!(
                "note: envelope {id}'s note 0 to build, answered queued — no answer is recorded yet"
            )),
        "status reads a dead driver's inbox as still held, or says nothing of its note:\n{}",
        status.stdout
    );
    world
        .run_on(
            world.agentgraph_cmd(&["adopt", run, "--detach"]),
            "adopt --detach",
        )
        .exited(0);
    let refusal = note_recorded(&world, run, id, 0);
    assert_eq!(refusal["kind"], json!("edit-rejected"), "{refusal}");
    assert!(
        refusal["payload"]["reason"]
            .as_str()
            .is_some_and(|reason| reason.contains("exited before that node's conversation")),
        "the note still queued does not say why it was refused: {refusal}"
    );
    assert_eq!(
        outcomes_for(&world, run, id),
        1,
        "the successor answered the envelope again"
    );
    let outcome = outcome_of(&world, run, id).expect("answered");
    assert_eq!(
        [0, 1].map(|index| outcome["results"][index]["outcome"].clone()),
        [json!("queued"), json!("queued")],
        "{outcome}"
    );
    world.until("status to show the successor's refusal", |world| {
        world.run(&["status", run]).stdout.contains(&format!(
            "note: envelope {id}'s note 0 to build, answered queued — refused: the driver \
             delivering this live note"
        ))
    });
    release_turn_of(&world, run, "build");
    // And once build's held turn has ended, with the dead driver's offer still in
    // its conversation's inbox, nothing records that note a second time.
    world.until("the run to settle", |world| {
        world.events_of(run, "node-settled").len() >= 2
    });
    for (text, kind) in [(BUILD_NOTE, "edit-rejected"), (LINT_NOTE, "edit-committed")] {
        assert_eq!(
            records_of(&world, run, text)
                .into_iter()
                .map(|(_, kind)| kind)
                .collect::<Vec<_>>(),
            [kind],
            "a note of the envelope a dead driver left was recorded twice"
        );
    }
    assert_eq!(outcomes_for(&world, run, id), 1);
}

/// A note the conversation refuses while the run is still being driven is
/// journalled and surfaced exactly as a refusal answered inline is — as that
/// note's own record, after its envelope was answered with it `queued`.
///
/// `build` has settled `done` while `after`, which depends on it, is held mid-turn
/// and keeps the driver alive, so the note to `build` is offered on the delivery
/// thread and its refusal comes back to the writer as that thread's answer. Its
/// member has settled, and the node will never be dispatched again for `persist` to
/// carry it to, so it reached nobody.
#[test]
fn a_note_refused_while_the_run_is_driven_is_recorded_and_surfaced() {
    let world = World::new("note-driven-refusal");
    let run = "drivenrefusal";
    world.script("turn.hold-each", "");
    held_heartbeating_conversation(
        &world,
        run,
        vec![agent("build", &[]), agent("after", &["build"])],
    );
    release(&world.fakes, "turn.go");
    release(&world.fakes, "turn.settle");
    world.until(
        "the dependent's turn to open while build is settled",
        |world| {
            world
                .events_of(run, "turn-started")
                .iter()
                .any(|event| event["labels"]["node"] == "after")
        },
    );

    let queued = world.run_with_stdin_on(
        world.agentgraph_cmd(&["reply", run]),
        &envelope(note_op("build", "worker", NOTE, None)),
    );
    queued.exited(0);
    assert_eq!(queued.json()["notes"], json!({"build": "queued"}));
    let id = queued_id_of(&world, run, NOTE);
    let record = note_recorded(&world, run, id, 0);
    assert_eq!(record["kind"], json!("edit-rejected"), "{record}");
    for said in [
        "was not delivered",
        "build",
        "no dispatch of it will take the note either",
    ] {
        assert!(
            record["payload"]["reason"]
                .as_str()
                .is_some_and(|reason| reason.contains(said)),
            "the refusal does not say {said:?}: {record}"
        );
    }
    assert!(
        world.run_file(run, "owner.lock").exists(),
        "the run's driver was gone, so the refusal was not the driven one"
    );
    world.until("the refusal to reach the planner channel", |world| {
        world
            .queued_surfaces(run)
            .iter()
            .any(|surface| surface.to_string().contains("was not delivered"))
    });
    let rejected: Vec<Value> = world
        .events_of(run, "edit-rejected")
        .into_iter()
        .filter(|event| event["payload"]["command"]["op"] == "note")
        .collect();
    let [recorded] = &rejected[..] else {
        panic!(
            "the run recorded {} rejected notes, not one",
            rejected.len()
        );
    };
    assert!(
        recorded["payload"]["reason"]
            .as_str()
            .is_some_and(|reason| reason.contains("was not delivered")),
        "the record does not say the note was undelivered: {recorded}"
    );
    assert!(
        world
            .events_of(run, "edit-committed")
            .iter()
            .all(|event| event["payload"]["command"]["op"] != "note"),
        "an undelivered note was committed as though it had landed"
    );

    std::fs::remove_file(world.fakes.join("turn.hold")).expect("the hold is lifted");
    release(&world.fakes, "turn.go");
    release(&world.fakes, "turn.settle");
    world.until("the run to settle", |world| {
        world.events_of(run, "node-settled").len() >= 2
    });
}

/// What each of the three envelopes claimed together asks of `build`.
const CLAIMED_TOGETHER: [&str; 3] = [
    "build: first of three claimed together",
    "build: second of three claimed together, whose processing fails",
    "build: third of three claimed together",
];

/// A live driver answers every envelope it claims: one whose processing fails is
/// answered refused, the failure its reason, and the envelopes claimed with it —
/// one before it and one after — are still processed and answered, with the same
/// driver still running and answering what is sent after them.
///
/// The driver is held, by the debug build's pausing failpoint, just before a
/// pass claims the queue, so the three envelopes appended meanwhile are claimed
/// together; the failing failpoint names the second.
#[test]
fn an_envelope_whose_processing_fails_is_answered_refused_beside_those_claimed_with_it() {
    let world = World::new("note-envelope-fails");
    let run = "envelopefails";
    let seam = world.root.join("claim-seam");
    std::fs::create_dir_all(&seam).expect("the seam's directory");
    world.script("turn.hold", "hold");
    world.write_graphs();
    world.write_supervised_node_graph();
    let path = world.plan(run, &plan_of(run, vec![agent("build", &[])]));
    let mut start = world.agentgraph_cmd(&["start", &path, "--detach"]);
    start.env("ONEPIPELINE_REVIEW_FAILPOINT", &seam);
    world.run_on(start, "start --detach").exited(0);
    world.until("the worker's turn to open", |world| {
        !world.events_of(run, "turn-started").is_empty()
    });

    // Hold the driver before its next claim, and queue three envelopes behind it.
    std::fs::write(seam.join("before-claim"), "").expect("the seam is armed");
    world.until("the driver to be held before its claim", |_| {
        seam.join("before-claim.reached").is_file()
    });
    let queue = world.run_file(run, "channel/commands.jsonl");
    let next = std::fs::read_to_string(&queue)
        .unwrap_or_default()
        .lines()
        .filter(|line| !line.trim().is_empty())
        .count() as u64;
    let ids = [next, next + 1, next + 2];
    for (id, text) in ids.iter().zip(CLAIMED_TOGETHER) {
        appended_beneath_the_layout(
            &world,
            run,
            &json!({"id": id, "author": "planner", "commands": [
                {"op": "amend", "id": "build", "text": text},
            ]}),
        );
    }
    std::fs::write(seam.join(format!("fail-envelope-{}", ids[1])), "")
        .expect("the failing seam is armed");
    assert!(
        ids.iter().all(|id| outcome_of(&world, run, *id).is_none()),
        "an envelope was answered while the driver was held before claiming it"
    );
    std::fs::write(seam.join("before-claim.release"), "").expect("the driver is released");

    world.until("all three envelopes to be answered", |world| {
        ids.iter().all(|id| outcome_of(world, run, *id).is_some())
    });
    let failed = outcome_of(&world, run, ids[1]).expect("answered");
    assert_eq!(failed["applied"], json!(false), "{failed}");
    assert!(
        failed["reason"].as_str().is_some_and(|reason| {
            reason.contains("failed while processing this envelope")
                && reason.contains(&format!("fail-envelope-{}", ids[1]))
        }),
        "the failing envelope is not answered with its failure as its reason: {failed}"
    );
    for id in [ids[0], ids[2]] {
        let outcome = outcome_of(&world, run, id).expect("answered");
        assert_eq!(
            outcome["applied"],
            json!(true),
            "an envelope claimed with the failing one was not processed: {outcome}"
        );
    }
    let journal = world.journal(run);
    assert!(
        committed_at(&journal, "amend", "text", CLAIMED_TOGETHER[0]).is_some()
            && committed_at(&journal, "amend", "text", CLAIMED_TOGETHER[1]).is_none()
            && committed_at(&journal, "amend", "text", CLAIMED_TOGETHER[2]).is_some(),
        "the journal does not hold the amends of the two envelopes that were processed, alone"
    );
    for id in ids {
        assert_eq!(outcomes_for(&world, run, id), 1, "envelope {id}");
    }

    // The same driver is still running, and answers what is sent after them.
    assert!(
        world.run_file(run, "owner.lock").exists(),
        "the driver exited on the failure"
    );
    let pid = world.run_json(run, "owner.lock")["pid"].clone();
    world
        .run_with_stdin_on(
            world.agentgraph_cmd(&["reply", run]),
            &envelope(json!({"op": "amend", "id": "build", "text": BUILD_RULING})),
        )
        .exited(0)
        .out_has("\"state\":\"applied\"");
    assert_eq!(
        world.run_json(run, "owner.lock")["pid"],
        pid,
        "another driver answered the envelope sent after the failure"
    );
    assert_eq!(
        claimed_with_no_outcome(&world, run),
        None,
        "an envelope was left claimed with no outcome"
    );
    release(&world.fakes, "turn.go");
    release(&world.fakes, "turn.settle");
    world.until("the run to settle", |world| {
        !world.events_of(run, "node-settled").is_empty()
    });
}

/// A ruling on the node a refused note's envelope also amends.
const AFTER_RULING: &str = "after: read the fixture from fixtures/v2";

/// A second note to the receiver that refused the first, never offered.
const SKIPPED_NOTE: &str = "build: and keep the old fixture for one release";

/// A queued note its receiver refuses is journalled as that note's own
/// `edit-rejected`, naming its envelope and index, and `status` shows it; the
/// envelope keeps the answer it was given as the note was handed — the amend
/// beside it `applied`, the note `queued` — and is never answered again.
///
/// `build` has settled `done` while `after` is held mid-turn, so a live note to
/// `build` is offered on a delivery thread and refused by the conversation, as in
/// [`a_note_refused_while_the_run_is_driven_is_recorded_and_surfaced`]. The amend
/// of `after` beside it committed before that note was offered, and stays
/// committed. A second note to `build` after the refused one is never offered,
/// and its own record says so.
#[test]
fn a_queued_note_its_receiver_refuses_is_journalled_and_leaves_its_outcome_as_it_was() {
    let world = World::new("note-partly-applied");
    let run = "partlyapplied";
    world.script("turn.hold-each", "");
    held_heartbeating_conversation(
        &world,
        run,
        vec![agent("build", &[]), agent("after", &["build"])],
    );
    release(&world.fakes, "turn.go");
    release(&world.fakes, "turn.settle");
    world.until(
        "the dependent's turn to open while build is settled",
        |world| {
            world
                .events_of(run, "turn-started")
                .iter()
                .any(|event| event["labels"]["node"] == "after")
        },
    );

    let queued = world.run_with_stdin_on(
        world.agentgraph_cmd(&["reply", run]),
        &json!({"version": 2, "commands": [
            {"op": "amend", "id": "after", "text": AFTER_RULING},
            note_op("build", "worker", NOTE, None),
            note_op("build", "worker", SKIPPED_NOTE, None),
        ]})
        .to_string(),
    );
    queued.exited(0);
    let answer = queued.json();
    assert_eq!(
        (&answer["state"], &answer["notes"]),
        (&json!("applied"), &json!({"build": "queued"})),
        "{answer}"
    );
    let id = queued_id_of(&world, run, AFTER_RULING);
    let refused = note_recorded(&world, run, id, 1);
    assert_eq!(refused["kind"], json!("edit-rejected"), "{refused}");
    assert!(
        refused["payload"]["reason"]
            .as_str()
            .is_some_and(|reason| reason.contains("was not delivered")),
        "the refused note's own reason was not journalled: {refused}"
    );
    let skipped = note_recorded(&world, run, id, 2);
    assert_eq!(skipped["kind"], json!("edit-rejected"), "{skipped}");
    assert!(
        skipped["payload"]["reason"]
            .as_str()
            .is_some_and(|reason| reason.contains("never offered")),
        "the note after the refused one does not say it was never offered: {skipped}"
    );
    assert_eq!(
        outcomes_for(&world, run, id),
        1,
        "the envelope was answered again once its note was refused"
    );
    let outcome = outcome_of(&world, run, id).expect("the envelope was answered");
    assert_eq!(outcome["applied"], json!(true), "{outcome}");
    assert_eq!(
        [0, 1, 2].map(|index| outcome["results"][index]["outcome"].clone()),
        [json!("applied"), json!("queued"), json!("queued")],
        "{outcome}"
    );
    assert_eq!(
        records_of(&world, run, AFTER_RULING)
            .into_iter()
            .map(|(_, kind)| kind)
            .collect::<Vec<_>>(),
        ["edit-committed"],
        "the amend that committed is not in the record once"
    );
    for text in [NOTE, SKIPPED_NOTE] {
        assert_eq!(
            records_of(&world, run, text)
                .into_iter()
                .map(|(_, kind)| kind)
                .collect::<Vec<_>>(),
            ["edit-rejected"],
            "a refused note is not in the record once, refused"
        );
    }
    let status = world.run(&["status", run]);
    status.exited(0);
    for (index, said) in [(1, "was not delivered"), (2, "never offered")] {
        let shown = status.stdout.lines().any(|line| {
            line.trim_start().starts_with(&format!(
                "note: envelope {id}'s note {index} to build, answered queued — refused: "
            )) && line.contains(said)
        });
        assert!(
            shown,
            "status does not show note {index}'s refusal:\n{}",
            status.stdout
        );
    }

    std::fs::remove_file(world.fakes.join("turn.hold")).expect("the hold is lifted");
    release(&world.fakes, "turn.go");
    release(&world.fakes, "turn.settle");
    world.until("the run to settle", |world| {
        world.events_of(run, "node-settled").len() >= 2
    });
}

/// The same refusal read while the driver has **journalled it and not yet
/// rewritten its delivery sidecar**: `status` shows each note's refusal and no
/// longer names the note as waiting in its receiver's inbox.
///
/// A lane's answer is two writes, in order: its records into the journal, then the
/// sidecar the driver keeps of what it still holds. A reader between the two read
/// the note off the sidecar as still queued in `build`'s inbox — and so as not yet
/// answered, which hid the refusal the journal already held: the Windows lane's
/// `status does not show note 1's refusal` beside `2 edit-rejected`.
///
/// The driver is held between the two writes rather than raced to them, so the
/// window is the journey's order on any host.
#[test]
fn a_queued_notes_refusal_journalled_before_its_sidecar_is_rewritten_is_shown_refused() {
    // llmlint: ignore-block[tests_mirror_real_usage] where the driver is held is the
    // property, and no user-facing input can place it. The failpoint only orders the
    // real binary; the run, the conversation, the reply and `status` are its own.
    let recorded = harness::Rendezvous::failpoint();
    let world = World::new("note-refused-before-sidecar")
        .with_env("ONEPIPELINE_TEST_NOTE_RECORDED_GATE", &recorded.address());
    // llmlint: ignore-end[tests_mirror_real_usage]
    let run = "refusedbeforesidecar";
    world.script("turn.hold-each", "");
    held_heartbeating_conversation(
        &world,
        run,
        vec![agent("build", &[]), agent("after", &["build"])],
    );
    release(&world.fakes, "turn.go");
    release(&world.fakes, "turn.settle");
    world.until(
        "the dependent's turn to open while build is settled",
        |world| {
            world
                .events_of(run, "turn-started")
                .iter()
                .any(|event| event["labels"]["node"] == "after")
        },
    );

    let queued = world.run_with_stdin_on(
        world.agentgraph_cmd(&["reply", run]),
        &json!({"version": 2, "commands": [
            {"op": "amend", "id": "after", "text": AFTER_RULING},
            note_op("build", "worker", NOTE, None),
            note_op("build", "worker", SKIPPED_NOTE, None),
        ]})
        .to_string(),
    );
    queued.exited(0);
    let id = queued_id_of(&world, run, AFTER_RULING);
    let held = recorded.arrived_within_a_step(&world, "the driver to record build's lane");
    // The window this journey is about: both records are journalled, and the
    // sidecar still holds the note in build's inbox.
    for index in [1, 2] {
        assert_eq!(
            note_records_of(&world, run, id, index),
            1,
            "note {index} is not journalled once at the hold"
        );
    }
    let sidecar = std::fs::read_to_string(world.run_file(run, "channel/deliveries.json"))
        .expect("the driver wrote its delivery sidecar");
    assert!(
        sidecar.contains("\"build\""),
        "the sidecar no longer holds build's note, so there is no window to read: {sidecar}"
    );

    let status = world.run(&["status", run]);
    status.exited(0);
    for (index, said) in [(1, "was not delivered"), (2, "never offered")] {
        let shown = status.stdout.lines().any(|line| {
            line.trim_start().starts_with(&format!(
                "note: envelope {id}'s note {index} to build, answered queued — refused: "
            )) && line.contains(said)
        });
        assert!(
            shown,
            "status does not show note {index}'s refusal:\n{}",
            status.stdout
        );
    }
    assert!(
        !inbox_names(&status.stdout, id, "build"),
        "status names a note the run has refused as waiting in build's inbox:\n{}",
        status.stdout
    );
    assert_eq!(
        inbox_reading(&world, run),
        Vec::<(String, String, String)>::new(),
        "status --json names a note the run has refused as waiting in an inbox"
    );

    held.release();
    std::fs::remove_file(world.fakes.join("turn.hold")).expect("the hold is lifted");
    release(&world.fakes, "turn.go");
    release(&world.fakes, "turn.settle");
    world.until("the run to settle", |world| {
        world.events_of(run, "node-settled").len() >= 2
    });
}

/// A receiver's note **delivered**, read while the driver has journalled it and
/// not yet rewritten its delivery sidecar: `status` drops that receiver from its
/// inbox and shows the note delivered, and still names the other receiver, whose
/// note the journal has not answered.
///
/// The delivered half of the window
/// [`a_queued_notes_refusal_journalled_before_its_sidecar_is_rewritten_is_shown_refused`]
/// holds open for a refusal, over the envelope
/// [`status_names_each_receivers_inbox_and_drops_each_as_it_answers`] sends.
#[test]
fn a_delivered_notes_record_journalled_before_its_sidecar_is_rewritten_drops_only_its_receiver() {
    // llmlint: ignore-block[tests_mirror_real_usage] where the driver is held is the
    // property, and no user-facing input can place it. The failpoint only orders the
    // real binary; the run, the conversations, the reply and `status` are its own.
    let recorded = harness::Rendezvous::failpoint();
    let world = World::new("note-delivered-before-sidecar")
        .with_env("ONEPIPELINE_TEST_NOTE_RECORDED_GATE", &recorded.address());
    // llmlint: ignore-end[tests_mirror_real_usage]
    let run = "deliveredbeforesidecar";
    held_apart(&world, run, vec![agent("build", &[]), agent("lint", &[])]);
    let both = submitted(
        &world,
        run,
        &json!({"version": 2, "commands": [
            note_op("build", "worker", BUILD_NOTE, None),
            note_op("lint", "worker", LINT_NOTE, None),
        ]})
        .to_string(),
    );
    world.until("both notes to wait in their inboxes", |world| {
        awaiting_an_answer(world, run) == 2
    });
    assert_eq!(receipt(both)["state"], json!("applied"));
    let id = queued_id_of(&world, run, BUILD_NOTE);

    release_turn_of(&world, run, "build");
    let held = recorded.arrived_within_a_step(&world, "the driver to record build's lane");
    // The window this journey is about: build's note is journalled delivered,
    // and the sidecar still holds it in build's inbox.
    assert_eq!(
        note_records_of(&world, run, id, 0),
        1,
        "build's note is not journalled once at the hold"
    );
    assert!(
        sidecar_of(&world, run)
            .iter()
            .any(|(envelope, delivery)| *envelope == id
                && serde_json::to_value(delivery).expect("a delivery")["node"] == "build"),
        "the sidecar no longer holds build's note, so there is no window to read"
    );

    let status = world.run(&["status", run]);
    status.exited(0);
    assert!(
        !inbox_names(&status.stdout, id, "build") && inbox_names(&status.stdout, id, "lint"),
        "status does not drop build's delivered note and keep lint's waiting one:\n{}",
        status.stdout
    );
    assert!(
        status.stdout.contains(&format!(
            "note: envelope {id}'s note 0 to build, answered queued — note-delivered"
        )),
        "status does not show build's note's result:\n{}",
        status.stdout
    );
    assert_eq!(
        inbox_reading(&world, run),
        vec![(id.to_string(), "queued".to_owned(), "lint".to_owned())],
        "status --json does not name lint's note alone as waiting"
    );

    held.release();
    release_turn_of(&world, run, "lint");
    note_recorded(&world, run, id, 1);
    world.until("status to name no inbox", |world| {
        !world.run(&["status", run]).stdout.contains("inbox:")
    });
    world.until("the run to settle", |world| {
        world.events_of(run, "node-settled").len() == 2
    });
}

/// The same refusal through this crate's own API: `note::deliver` submits the
/// note to the run's live driver, which answers its envelope `queued` as it hands
/// the note off, and the call then waits on that note's own record — so a
/// receiver refusing the note after its envelope was answered is the call's
/// refusal, in the receiver's own words, rather than a success.
///
/// `build` has settled `done` while `after` is held mid-turn, as in
/// [`a_queued_note_its_receiver_refuses_is_journalled_and_leaves_its_outcome_as_it_was`],
/// so the note is offered on a delivery thread and refused by the conversation.
#[test]
fn the_note_seam_answers_a_queued_note_its_receiver_refuses_with_that_refusal() {
    let world = World::new("note-api-queued-refused");
    let run = "apiqueuedrefused";
    world.script("turn.hold-each", "");
    held_heartbeating_conversation(
        &world,
        run,
        vec![agent("build", &[]), agent("after", &["build"])],
    );
    release(&world.fakes, "turn.go");
    release(&world.fakes, "turn.settle");
    world.until(
        "the dependent's turn to open while build is settled",
        |world| {
            world
                .events_of(run, "turn-started")
                .iter()
                .any(|event| event["labels"]["node"] == "after")
        },
    );

    let paths = RunPaths::under(&world.runs, run);
    let refused = deliver(&paths, "build", &Note::to(Addressee::Worker, NOTE))
        .expect_err("a note its receiver refused is not delivered");
    let said = refused.to_string();
    assert!(
        said.starts_with("refused: note: node 'build': ") && said.contains("was not delivered"),
        "the call does not answer with the receiver's refusal: {said}"
    );
    assert_eq!(
        said.matches("note: node 'build':").count(),
        1,
        "the call names the node more than once: {said}"
    );
    let id = queued_id_of(&world, run, NOTE);
    let outcome = outcome_of(&world, run, id).expect("the envelope was answered");
    assert_eq!(
        (&outcome["applied"], &outcome["results"][0]["outcome"]),
        (&json!(true), &json!("queued")),
        "the envelope was not answered as its note was queued: {outcome}"
    );
    assert_eq!(
        outcomes_for(&world, run, id),
        1,
        "the envelope was answered again once its note was refused"
    );
    let record = note_recorded(&world, run, id, 0);
    assert_eq!(record["kind"], json!("edit-rejected"), "{record}");

    std::fs::remove_file(world.fakes.join("turn.hold")).expect("the hold is lifted");
    release(&world.fakes, "turn.go");
    release(&world.fakes, "turn.settle");
    world.until("the run to settle", |world| {
        world.events_of(run, "node-settled").len() >= 2
    });
}

/// A note submitted while **nothing** drives the run waits on no turn.
///
/// With no driver, `reply` is the run's writer itself and delivers inline, holding
/// the run's lock while it does — which is only safe because nothing it can reach
/// is a conversation that answers when a turn ends. Every conversation of a run
/// lives inside the driver that holds its lock, so with none alive the note's
/// inbox has nobody behind it. The case that could still look otherwise is a
/// driver that died mid-turn, leaving that turn's harness orphaned and still
/// working: the note is offered, withdrawn when nothing takes it within the
/// sibling's own bound, and carried to the node's next dispatch — while the
/// orphaned turn is still held, so the reply's wait was never the turn's.
///
/// A driver that tries to take the run while the reply waits is refused with the
/// reply named as the run's writer, and the run is the fresh driver's to take
/// once the reply returns.
///
/// `#[cfg(unix)]` because it ends the run's driver by pid, as the adoption
/// journeys do.
#[cfg(unix)]
#[test]
fn a_note_submitted_with_nothing_driving_waits_on_no_turn_and_leaves_the_run_adoptable() {
    let world = World::new("note-undriven");
    let run = "undriven";
    held_conversation(&world, run, vec![agent("build", &[])]);
    let lock = world.run_file(run, "owner.lock");
    let holder: Value = serde_json::from_str(
        &std::fs::read_to_string(&lock).expect("the driver holds the run's lock"),
    )
    .expect("the lock is a record");
    let driver = holder["pid"]
        .as_u64()
        .and_then(|pid| u32::try_from(pid).ok())
        .unwrap_or_else(|| panic!("the lock names its holder's pid: {holder}"));
    harness::end_process(driver);
    // The driver's member goes with it, and until it has let go of its note spool
    // a note offered there can be taken by a courier that is about to vanish —
    // carried at once rather than waited on, and the reply gone before anything
    // below can ask who is writing the run.
    world.until(
        "the dead driver's member to let go of its note spool",
        |world| !a_receiver_is_bound(world),
    );

    // The worker's turn is never released before the reply returns: whatever the
    // reply waited on, it was not that turn ending.
    let reply = submitted(
        &world,
        run,
        &envelope(note_op("build", "worker", NOTE, None)),
    );
    let writer = reply.id();
    world.until("the note's offer to wait in the member's spool", |world| {
        offers_in_spool(world) == 1
    });

    // While it waits, the reply is the run's writer, and a driver that tries to
    // take the run is told who has it.
    world
        .run_on(
            world.agentgraph_cmd(&["adopt", run, "--detach"]),
            "adopt --detach",
        )
        .exited(REFUSED)
        .err_has(&format!("run '{run}' is being written by pid {writer}"))
        .err_has("reply");

    assert!(
        answered(reply).contains("\"state\":\"applied\""),
        "the note's envelope was not applied"
    );
    assert!(
        !world.fakes.join("turn.go").exists(),
        "the held turn was released before the reply returned"
    );
    let operation = recorded(&world, run);
    assert_eq!(
        operation["reached"],
        json!("carried"),
        "a note no conversation could take was not carried to the node's next dispatch: \
         {operation}"
    );
    assert!(
        !lock.exists(),
        "the reply kept the run's lock after it answered"
    );

    // A fresh driver takes the run, and the node's next dispatch is handed the note.
    world
        .run_on(
            world.agentgraph_cmd(&["adopt", run, "--detach"]),
            "adopt --detach",
        )
        .exited(0);
    world.until("the adopted run to dispatch the node again", |world| {
        dispatch_records_of(world, run, "build").len() >= 2
    });
    release(&world.fakes, "turn.go");
    release(&world.fakes, "turn.settle");
    world.until("the adopted run to settle", |world| {
        !world.events_of(run, "node-settled").is_empty()
    });
    let dispatches = dispatches_of(&world, run, "build");
    assert!(
        dispatches
            .last()
            .is_some_and(|turns| turns.first().is_some_and(|task| task.contains(NOTE))),
        "the adopted run's dispatch was not handed the carried note:\n{dispatches:#?}"
    );
}

/// A note is **not** offered to a conversation on behalf of an envelope the run
/// is going to refuse.
///
/// Compiling a `note` used to hand it to the node's live turn, so a later
/// command's refusal left a correction a worker had read and the run had no
/// record of. The refusal here is one only the reconciler can make — `reply`'s
/// submission check carries no dispatch in its frontier, so a `settle` of a
/// running node passes it and the loop refuses it — and it comes *after* the note
/// in the envelope, which is the order that used to deliver first and refuse
/// second.
#[test]
fn a_note_in_an_envelope_the_run_refuses_is_never_offered_to_the_conversation() {
    let world = World::new("note-envelope-unoffered");
    let run = "unoffered";
    held_conversation(&world, run, vec![agent("build", &[])]);

    // The turn is released only once the envelope is answered — so the turn this
    // note would have been offered to was live and reachable for the whole
    // window, and the reason it was never offered is the pass rather than the
    // timing.
    let replied = world.run_with_stdin_on(
        world.agentgraph_cmd(&["reply", run]),
        &json!({"version": 2, "commands": [
            note_op("build", "worker", NOTE, None),
            {"op": "settle", "id": "build", "outcome": "done",
             "evidence": "the change merged while nobody was looking"},
        ]})
        .to_string(),
    );
    replied
        .exited(REFUSED)
        .err_has("still has a dispatch in flight");
    release(&world.fakes, "turn.go");
    release(&world.fakes, "turn.settle");

    world.until("the run to settle", |world| {
        !world.events_of(run, "node-settled").is_empty()
    });

    // Nothing of the envelope is in the record, and — the point — no party of the
    // conversation was ever handed the note.
    assert!(
        world.events_of(run, "edit-committed").is_empty()
            && world.events_of(run, "command-accepted").is_empty(),
        "a command of a refused envelope reached the record: {:?}",
        world.kinds(run)
    );
    let handed = prompts(&world);
    assert!(
        !handed.iter().any(|prompt| prompt.contains(NOTE)),
        "validation offered the note to the conversation on behalf of an envelope the run \
         then refused:\n{handed:#?}"
    );

    // And the answer says which command was wrong and which was not, so a manager
    // knows the note is theirs to resend rather than theirs to fix.
    let answered = world
        .command_outcomes(run)
        .last()
        .cloned()
        .expect("the envelope was answered");
    assert_eq!(answered["results"][0]["op"], json!("note"), "{answered}");
    assert_eq!(
        answered["results"][0]["outcome"],
        json!("validated"),
        "{answered}"
    );
    assert_eq!(
        answered["results"][1]["outcome"],
        json!("refused"),
        "{answered}"
    );
}

/// A note to a node the run has **no conversation for** refuses before any note of
/// its envelope has been offered to anybody.
///
/// The last refusal that could follow a delivery, and the one this journey used to
/// record as unavoidable: "nothing takes it" for a node that has never reported a
/// member is not a fact about a conversation at all, and the pass used to discover
/// it only after handing the note before it to a live turn. Deciding it in
/// validation leaves the delivery refusable by one thing alone — a conversation
/// that was asked and said no, which `engine::deliver_envelope` bounds.
///
/// This tier is the only one where a live delivery can succeed at all, since a
/// suite substituting `oneagentgraph` as an *executable* gets an undelivered note
/// by construction. That is what makes the assertion below load-bearing: a note
/// that never reaches the worker here is one the pass did not offer.
#[test]
fn a_note_to_a_node_with_no_conversation_refuses_before_any_note_of_it_is_offered() {
    let world = World::new("note-envelope-refused");
    let run = "envelope";
    // A second node that never dispatches, so the run has no member for it and
    // no conversation to offer its note to.
    held_conversation(
        &world,
        run,
        vec![agent("build", &[]), agent("later", &["build"])],
    );

    let releasing = release_once_admitted(&world, run, &["turn.go", "turn.settle"]);
    let replied = world.run_with_stdin_on(
        world.agentgraph_cmd(&["reply", run]),
        &json!({"version": 2, "commands": [
            note_op("build", "worker", NOTE, None),
            note_op_with("later", "start from the fixture", "live", false),
        ]})
        .to_string(),
    );
    releasing.join().expect("the releasing thread finishes");
    replied
        .exited(REFUSED)
        .err_has("composes it into no dispatch");

    world.until("the run to settle", |world| {
        !world.events_of(run, "node-settled").is_empty()
    });

    // The point: the worker's turn was live and reachable for the whole window —
    // the release above waited for the note to be queued before ending it — and
    // the note was never handed to it, because the envelope was already refused.
    let worker = worked(&world);
    assert!(
        !worker.iter().any(|prompt| prompt.contains(NOTE)),
        "a note of an envelope the run refused was offered to the live turn anyway:\n\
         {worker:#?}"
    );

    // And the run committed nothing of the envelope — neither the note that would
    // have landed nor the one that refused.
    assert!(
        world.events_of(run, "edit-committed").is_empty()
            && world.events_of(run, "command-accepted").is_empty(),
        "a command of a refused envelope reached the record: {:?}",
        world.kinds(run)
    );
    // And the answer tells the two apart: nothing was wrong with the first, so a
    // manager resends it — which costs nothing, because nothing of it happened.
    let answered = world
        .command_outcomes(run)
        .last()
        .cloned()
        .expect("the envelope was answered");
    assert_eq!(answered["applied"], json!(false), "{answered}");
    assert_eq!(answered["results"][0]["op"], json!("note"), "{answered}");
    assert_eq!(
        answered["results"][0]["outcome"],
        json!("validated"),
        "the note nobody was offered was reported as delivered or as its own refusal: \
         {answered}"
    );
    assert_eq!(
        answered["results"][1]["outcome"],
        json!("refused"),
        "{answered}"
    );
}

/// A note that changes what the finished tree must contain enters the acceptance
/// criteria the judge decides against — and reaches the judge as an update to the
/// **worker's** task rather than as work for itself.
///
/// Two claims about one delivery, because they fail together: a criterion the judge
/// never sees is a bar nobody moved, and a criterion the judge reads as its own
/// instruction is a judge doing the worker's job.
#[test]
fn a_binding_note_enters_the_bar_its_judge_decides_against_as_the_workers_own() {
    let world = World::new("note-binding");
    let run = "binding";
    held_conversation(&world, run, vec![agent("build", &[])]);

    let releasing = release_once_admitted(&world, run, &["turn.go", "turn.settle"]);
    let replied = world.run_with_stdin_on(
        world.agentgraph_cmd(&["reply", run]),
        &envelope(note_op("build", "worker", NOTE, Some(CRITERION))),
    );
    releasing.join().expect("the releasing thread finishes");
    replied.exited(0).out_has("\"state\":\"applied\"");

    world.until("the run to settle", |world| {
        !world.events_of(run, "node-settled").is_empty()
    });

    let judge = judged(&world);
    let first = judge.first().expect("the judge decided at least once");

    // The bar itself. Not "the criterion is somewhere in the prompt": it is in the
    // completion criterion the judge is told to decide against, which is the
    // section a note that only narrated would never reach.
    // Everything between the section the prompt names the bar in and the section
    // that follows it, which is the transcript. Bounded rather than "somewhere in
    // the prompt": the notes the judge is shown *beside* the bar are a different
    // claim, made below.
    let bar = first
        .split_once("Completion criterion:")
        .map(|(_, rest)| {
            rest.split("Conversation transcript")
                .next()
                .unwrap_or(rest)
                .to_string()
        })
        .unwrap_or_else(|| panic!("the judge was given no completion criterion:\n{first}"));
    assert!(
        bar.contains(CRITERION),
        "the criterion the note bound is not in the bar the judge decides against:\n{bar}"
    );

    // And the addressing, which survived the whole way: the judge is told the note
    // was for the worker, and told not to take the worker's job on.
    assert!(
        first.contains("delivered to the WORKER"),
        "the judge was not told whose task the note updates:\n{first}"
    );
    assert!(
        first.contains(CRITERION) && first.contains(NOTE),
        "the judge was not shown the note beside the criterion it added:\n{first}"
    );

    let operation = recorded(&world, run);
    assert_eq!(operation["criterion"], json!(CRITERION), "{operation}");
}

/// A note arriving after the node's dispatch has completed is refused, naming that
/// it was not delivered and why — and the run records that non-delivery.
///
/// The silence this replaces has its own measured price: a note reached a node
/// after the worker had reported completion, was accepted with nothing said, the
/// worker did another forty minutes of correct work, and the node was failed for a
/// completion report that preceded its own subsequent commits. A refusal would have
/// let the manager relaunch instead.
///
/// **Both places the one reach-nobody rule can be decided about a settled node are
/// driven here**, because a node that will never be dispatched again is what makes
/// them one rule rather than two. Under the default the conversation answers
/// first, and `persist` then has nowhere to carry what it could not deliver; under
/// `deliver: next` no conversation is asked at all, so the run's own record decides
/// it a step earlier. Neither is a special case beside the other, and each refusal
/// names what left the note nowhere to go.
#[test]
fn a_note_arriving_after_the_dispatch_has_completed_is_refused_and_recorded() {
    let world = World::new("note-late");
    let run = "late";
    held_conversation(&world, run, vec![agent("build", &[])]);
    release(&world.fakes, "turn.go");
    release(&world.fakes, "turn.settle");
    // The whole run, not only the node: a driver still closing out holds the run's
    // lock, and a reply that arrived then would be queued for a reconciler about to
    // exit rather than answered by one. The lock's own absence is what says it has
    // gone, which is the same question `reply` itself asks.
    world.until("the run's driver to release it", |world| {
        !world.run_file(run, "owner.lock").exists()
    });

    let refused = world.run_with_stdin_on(
        world.agentgraph_cmd(&["reply", run]),
        &envelope(note_op("build", "worker", NOTE, None)),
    );
    // Refused, and the refusal says the one thing a caller has to act on: that
    // nobody read it, and what to do instead.
    refused
        .exited(2)
        .err_has("was not delivered")
        .err_has("build")
        // The half of the rule only the run can decide: the live attempt found no
        // turn, and the `persist` this default carries had nowhere to carry it,
        // because a node that has settled `done` has no next dispatch.
        .err_has("no dispatch of it will take the note either");

    // The same note to the same node, asked for no live delivery at all. Nothing
    // asks the conversation this time — there is nothing a note could be carried
    // to — so the same rule is decided off the run's own record, before the run is
    // reached, and says which of the two fields left it nowhere.
    world
        .run_with_stdin_on(
            world.agentgraph_cmd(&["reply", run]),
            &envelope(note_op_with("build", NOTE, "next", true)),
        )
        .exited(REFUSED)
        .err_has("it has settled done")
        .err_has("`deliver: next` asks for no live delivery");

    // Nothing was silently accepted: no note is on the run's committed record.
    let committed: Vec<Value> = world
        .events_of(run, "edit-committed")
        .into_iter()
        .filter(|event| event["payload"]["command"]["op"] == "note")
        .collect();
    assert!(
        committed.is_empty(),
        "an undelivered note was committed as though it had landed: {committed:#?}"
    );

    // And the non-delivery is in the run's own record rather than only in the
    // caller's exit code — which is the difference between a manager finding it
    // afterwards and having to remember it.
    let rejected: Vec<Value> = world
        .events_of(run, "edit-rejected")
        .into_iter()
        .filter(|event| event["payload"]["command"]["op"] == "note")
        .collect();
    let [recorded] = &rejected[..] else {
        panic!(
            "the run recorded {} rejected notes, not one",
            rejected.len()
        );
    };
    let reason = recorded["payload"]["reason"]
        .as_str()
        .expect("the record says why");
    assert!(
        reason.contains("was not delivered"),
        "the record does not say the note was undelivered: {reason}"
    );
}

/// The same delivery, and the same refusal, through this crate's own API.
///
/// A consumer composing this engine reaches the seam without writing a reply
/// envelope by hand — and reaches the *same* seam: the call submits through the
/// same channel and is judged by the same reconciler, so the two spellings cannot
/// come to mean different things. Both answers are driven here, because a surface
/// that only proves the happy path is one whose refusal nobody has ever seen.
///
/// The refusal driven here is a note to a node with **no conversation yet** rather
/// than to one whose conversation is over — the other non-delivery, and the one
/// this run can hold still: a run whose every node has settled has no driver left
/// to answer through, so arrival-after-completion is driven where it belongs, in
/// `a_note_arriving_after_the_dispatch_has_completed_is_refused_and_recorded`,
/// against the same call this one makes.
#[test]
fn the_note_seam_answers_a_delivery_and_a_non_delivery_through_this_crates_own_api() {
    let world = World::new("note-api");
    let run = "api";
    held_conversation(
        &world,
        run,
        vec![agent("build", &[]), agent("later", &["build"])],
    );
    let paths = RunPaths::under(&world.runs, run);

    // First the refusals, while the held node keeps the run's own reconciler alive
    // to answer them. A node this run does not have at all is the ask that is
    // wrong rather than the delivery that failed, and it is answered as one —
    // before any conversation is looked for.
    let absent = deliver(&paths, "nowhere", &Note::to(Addressee::Worker, NOTE))
        .expect_err("a node the graph does not hold takes no note");
    let said = absent.to_string();
    assert!(
        said.contains("no node") && said.contains("nowhere"),
        "the refusal does not name the node the graph does not hold: {said}"
    );

    // Then the delivery that could not be made: `later` has not been dispatched,
    // so there is no conversation of its own for a note to be handed to. Under
    // the defaults that is not a refusal — the note would be carried to `later`'s
    // next dispatch — so this asks for the combination that has nowhere to carry
    // it to, which is the delivery-time half of the one reach-nobody rule and the
    // only half a run can decide.
    let refused = deliver_with(
        &paths,
        "later",
        &Note::to(Addressee::Worker, NOTE),
        Deliver::Live,
        false,
    )
    .expect_err("a note with no turn to take it and no dispatch to carry it to reaches nobody");
    let said = refused.to_string();
    assert!(
        said.contains("later") && said.contains("no conversation"),
        "the refusal does not name the node or say what was missing: {said}"
    );
    assert!(
        said.contains("`persist: false` composes it into no dispatch"),
        "the refusal does not say what left the note nowhere to go: {said}"
    );

    // Then the delivery, into the conversation that is live — answered with which
    // party took it, which is what a caller has no second source for.
    let releasing = release_once_admitted(&world, run, &["turn.go", "turn.settle"]);
    let delivered = deliver(
        &paths,
        "build",
        &Note::to(Addressee::Worker, NOTE)
            .binding(CRITERION)
            .expect("the seam accepts this criterion"),
    );
    releasing.join().expect("the releasing thread finishes");
    assert_eq!(
        delivered.expect("the live conversation took the note"),
        Delivered::To(Reached::Worker {
            turn: Some(NoteTurn::TurnEnd)
        })
    );

    world.until("the run's driver to release it", |world| {
        !world.run_file(run, "owner.lock").exists()
    });
}

/// A note that reached no running turn is carried to the node's **next** dispatch,
/// and the run says that is what happened rather than leaving it to inference.
///
/// One direction of the biconditional `persist` is defined by, and the journey the
/// default exists for: `deliver: live` attempts the running turn, `persist: true`
/// keeps the note where nothing took it, and a caller sending neither field gets
/// both. What is read back is the dispatch's **own prompt** — the node's task was
/// composed after the note was carried, so the note being in it is the carry and
/// nothing else.
///
/// The same node takes the delivery-time half of the reach-nobody rule first, which
/// is the only half a run can decide: with `persist: false` there is nowhere for the
/// note to go, so it is refused rather than accepted and lost.
#[test]
fn a_note_no_turn_took_is_carried_to_the_nodes_next_dispatch_and_named_as_carried() {
    let world = World::new("note-carried");
    let run = "carried";
    held_conversation(
        &world,
        run,
        vec![agent("build", &[]), agent("later", &["build"])],
    );

    // `later` has no dispatch yet, so nothing of it can take a note. With
    // `persist: false` that is a note with nowhere to go, and it is refused
    // naming both halves of why.
    let refused = world.run_with_stdin_on(
        world.agentgraph_cmd(&["reply", run]),
        &envelope(note_op_with("later", NOTE, "live", false)),
    );
    refused
        .exited(REFUSED)
        .err_has("later")
        .err_has("`persist: false` composes it into no dispatch");

    // The same note under the defaults is not a refusal: it is carried.
    let releasing = release_once_admitted(&world, run, &["turn.go", "turn.settle"]);
    world
        .run_with_stdin_on(
            world.agentgraph_cmd(&["reply", run]),
            &envelope(note_op("later", "worker", NOTE, None)),
        )
        .exited(0)
        .out_has("\"state\":\"applied\"");
    releasing.join().expect("the releasing thread finishes");

    let operation = recorded(&world, run);
    assert_eq!(operation["node"], json!("later"), "{operation}");
    assert_eq!(
        operation["reached"],
        json!("carried"),
        "a note no turn took was not named as carried: {operation}"
    );
    // Nobody has been shown it yet, and the record says nobody rather than
    // guessing at the dispatch that will.
    assert!(
        operation.get("shown_to").is_none() && operation.get("routed_to").is_none(),
        "a note nobody has read yet is recorded as shown or routed to somebody: {operation}"
    );

    world.until("the run to settle", |world| {
        world.events_of(run, "node-settled").len() >= 2
    });

    // And the dispatch really was given it. Its task was composed when the
    // dispatch started, which was after the note was carried, so there is no
    // other way the note could be in the instruction this turn opened on.
    let dispatched = dispatches_of(&world, run, "later");
    let [first] = &dispatched[..] else {
        panic!(
            "`later` was dispatched {} times, not once",
            dispatched.len()
        );
    };
    assert!(
        first.iter().any(|instruction| instruction.contains(NOTE)),
        "the carried note did not reach the dispatch it was carried to:\n{first:#?}"
    );
    // And that dispatch's record does not call the note spent: it was composed
    // with it, as the node's own context. Only a note a conversation **read**
    // that a later dispatch is composed without is spent.
    let records = dispatch_records_of(&world, run, "later");
    assert_eq!(records.len(), 1, "{records:#?}");
    assert!(
        records[0]["payload"].get("notes_spent").is_none(),
        "the dispatch a note was carried to reported it spent: {}",
        records[0]
    );
    // It was carried through the bus's carry store, and the dispatch it reached
    // drained it: what is left is the store's header line and no note.
    let store = std::fs::read_to_string(world.run_file(run, "notes/later.carried.jsonl"))
        .expect("the note was carried through a carry store");
    let lines: Vec<&str> = store.lines().collect();
    assert!(
        lines.len() == 1 && lines[0].contains("onemessagebus-carry-store"),
        "the dispatch a note was carried to did not drain its carry store:\n{store}"
    );
    // The carried record is not the last word on the note: the dispatch it was
    // carried to shows it — the opening turn as the task, the judge's answer
    // after — and each presentation is recorded as its stream showed it.
    let shown = presentations_of(&world, run, "later");
    assert_eq!(
        shown
            .iter()
            .map(|event| (
                event["payload"]["party"].clone(),
                event["payload"]["evidence"].clone()
            ))
            .collect::<Vec<_>>(),
        vec![
            (json!("worker"), json!("opening-task")),
            (json!("supervisor"), json!("answering-turn")),
        ],
        "the dispatch a note was carried to did not record showing it:\n{shown:#?}"
    );
    assert!(
        shown
            .iter()
            .all(|event| event["payload"]["text"] == json!(NOTE)
                && event["payload"]["reached"] == json!("carried")),
        "{shown:#?}"
    );
}

/// A note recorded `carried` whose text a turn of the **same** dispatch then
/// opens on is recorded as shown — from the words, since nothing routed it.
///
/// A carried note can reach a live turn by a lever outside the note seam (an
/// interrupt issued by hand into the harness process, which this suite has no
/// double for), and a record that then still says nobody took it is a
/// presentation with no receipt at all. What is driven here against the real
/// conversation is that lever's effect: `deliver: next` asks for no live
/// attempt, so the note is `carried` while the dispatch is live, and the
/// supervising side then reads its text into the worker's next turn. The
/// stream shows a worker turn opening on the note's whole text, stamped as the
/// supervisor's own, and the record says the worker was shown it, from the
/// text, and the judge with the turn that answered.
#[test]
fn a_note_recorded_carried_whose_text_a_turn_then_opens_on_is_recorded_as_shown() {
    let world = World::new("note-carried-read");
    let run = "carriedread";
    // The supervising side's next instruction is the note's own text: the
    // lever that reads a carried note into a live turn, in this suite.
    world.script("judge.asks-again", NOTE);
    world.script("turn.hold", "hold");
    supervised_run(&world, run, vec![agent("build", &[])]);
    world.until("the worker's turn to open", |world| {
        !world.events_of(run, "turn-started").is_empty()
    });

    // Recorded `carried` while the conversation is live and the worker's turn is
    // held open: no live attempt was asked for, so the seam took nothing.
    let releasing = release_once_admitted(&world, run, &["turn.go", "turn.settle"]);
    world
        .run_with_stdin_on(
            world.agentgraph_cmd(&["reply", run]),
            &envelope(note_op_with("build", NOTE, "next", true)),
        )
        .exited(0)
        .out_has("\"state\":\"applied\"");
    releasing.join().expect("the releasing thread finishes");
    let delivery = recorded(&world, run);
    assert_eq!(delivery["reached"], json!("carried"), "{delivery}");
    assert!(
        delivery.get("shown_to").is_none() && delivery.get("routed_to").is_none(),
        "the seam took nothing, and the record says it routed something: {delivery}"
    );

    world.until("the run to settle", |world| {
        !world.events_of(run, "node-settled").is_empty()
    });

    // The text reached the worker's next turn — by the supervisor's own words,
    // which the producer stamps as such — and the record says the worker was
    // shown it and how that was decided, and then the judge.
    let openings = openings_of(&world, run, "build");
    let read_in = openings
        .iter()
        .find(|opening| carries(opening, NOTE))
        .unwrap_or_else(|| panic!("no worker turn opened on the note's text:\n{openings:#?}"));
    assert_eq!(read_in.origin, Some(Origin::Supervisor), "{read_in:?}");
    let shown = presentations_of(&world, run, "build");
    assert_eq!(
        shown
            .iter()
            .map(|event| {
                (
                    event["payload"]["party"].clone(),
                    event["payload"]["evidence"].clone(),
                    event["payload"]["turn"].clone(),
                )
            })
            .collect::<Vec<_>>(),
        vec![
            (
                json!("worker"),
                json!("instruction-text"),
                json!(read_in.turn)
            ),
            (
                json!("supervisor"),
                json!("answering-turn"),
                json!(read_in.turn)
            ),
        ],
        "a note recorded carried that a turn then opened on was not recorded as shown:\n\
         {shown:#?}"
    );
    assert!(
        shown
            .iter()
            .all(|event| event["payload"]["text"] == json!(NOTE)
                && event["payload"]["reached"] == json!("carried")),
        "{shown:#?}"
    );
}

/// Two notes in one envelope reach the worker on **two** turns, and each
/// presentation the run records names the note that turn really opened on — and
/// a note whose next presentation never happened gets no receipt for it.
///
/// The conversation acknowledges a note into a live worker turn only when that
/// turn ends and the next opens carrying it, and the envelope's notes are
/// offered one at a time: the second is offered while the turn carrying the
/// first is live, so it opens the turn after. The two acknowledgements reach the
/// run's record together, in one commit, at one instant — so nothing about
/// *when* they were recorded tells the two turns apart, and a watch that read
/// any `delivered` worker turn as every pending note's presentation stamped the
/// second note on the first note's turn. The dispatch is cancelled while the
/// second note's turn is held, so neither note's judge presentation happens,
/// and the record must say so for both.
#[test]
fn two_notes_in_one_envelope_are_each_recorded_on_the_turn_that_opened_on_them() {
    let world = World::new("note-two-turns");
    let run = "twoturns";
    let first = "the reviewer asked for a smaller diff; stop editing src/old.rs";
    let second = "leave the changelog alone; release-plz writes it";
    // Every worker turn of the one node is held and released on its own — an
    // empty marker holds them all — so the turn carrying the second note is
    // still open when the cancel arrives. One node only: a second one's turns
    // would take the same gates.
    world.script("turn.hold-each", "");
    world.script("turn.hold", "hold");
    world.write_graphs();
    world.write_supervised_node_graph();
    let path = world.plan(run, &plan_of(run, vec![agent("build", &[])]));
    let mut launch = world.agentgraph_cmd(&["start", &path, "--detach"]);
    launch.env(CANCEL_GRACE_ENV, "1");
    world.run_on(launch, "start --detach").exited(0);
    world.until("the worker's turn to open", |world| {
        !world.events_of(run, "turn-started").is_empty()
    });

    // The reply is answered as both notes are queued, and their record is
    // written once both are acknowledged, which is until the turn carrying the
    // first has ended and the one carrying the second has opened. It runs on its
    // own thread while this one releases the turns.
    let mut reply = world.agentgraph_cmd(&["reply", run]);
    let body = json!({"version": 2, "commands": [
        note_op("build", "worker", first, None),
        note_op("build", "worker", second, None),
    ]})
    .to_string();
    let replied = std::thread::spawn(move || {
        use std::io::Write;
        let mut child = reply
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .expect("the binary starts");
        child
            .stdin
            .as_mut()
            .expect("stdin is piped")
            .write_all(body.as_bytes())
            .expect("the envelope is written");
        child.wait_with_output().expect("the binary runs")
    });
    // Each note is offered while a held worker turn is live, and that turn is
    // released only once the run's stream shows the note admitted to the
    // conversation's inbox.
    world.until("the first note to be admitted", |world| {
        admitted(world, run) >= 1
    });
    release(&world.fakes, "turn.go");
    release(&world.fakes, "turn.settle");
    // The first note's turn is open and held; release it so the second note is
    // acknowledged into the turn after it — promptly, because the seam waits a
    // bounded time for that acknowledgement and answers `carried` past it.
    world.until("the turn carrying the first note to open", |world| {
        worked(world).len() >= 2
    });
    // The second note is offered once the first is acknowledged.
    world.until("the second note to be admitted", |world| {
        admitted(world, run) >= 2
    });
    release(&world.fakes, "turn.go");
    release(&world.fakes, "turn.settle");
    let output = replied.join().expect("the reply thread finishes");
    assert!(
        output.status.success(),
        "the envelope was not applied: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    world.until("the turn carrying the second note to open", |world| {
        worked(world).len() >= 3
    });
    let id = queued_id_of(&world, run, first);
    for index in [0, 1] {
        note_recorded(&world, run, id, index);
    }
    // Both notes reached a live turn, and the record says so of each.
    let committed: Vec<Value> = world
        .events_of(run, "edit-committed")
        .into_iter()
        .filter(|event| event["payload"]["command"]["op"] == "note")
        .map(|event| event["payload"]["operations"][0].clone())
        .collect();
    assert_eq!(committed.len(), 2, "{committed:#?}");
    assert!(
        committed
            .iter()
            .all(|operation| operation["reached"] == json!("worker")),
        "a note did not reach the worker's turn: {committed:#?}"
    );

    // Cancelled while the second note's turn is held: neither note's judge
    // presentation ever happens.
    world
        .run_with_stdin_on(
            world.agentgraph_cmd(&["reply", run]),
            &envelope(json!({"op": "cancel", "id": "build", "reason": "stop here"})),
        )
        .exited(0);
    world.until("the held dispatch to be reaped at its deadline", |world| {
        world
            .events_of(run, "node-settled")
            .iter()
            .any(|event| event["labels"]["node"] == "build")
    });

    // Which turn opened on which note, from the producer's own record.
    let openings = openings_of(&world, run, "build");
    let turn_carrying = |text: &str| -> u64 {
        let carrying: Vec<&TurnStarted> = openings
            .iter()
            .filter(|opening| carries(opening, text))
            .collect();
        assert_eq!(
            carrying.len(),
            1,
            "{text:?} opened {} turns, not one:\n{openings:#?}",
            carrying.len()
        );
        assert_eq!(
            carrying[0].origin,
            Some(Origin::Delivered),
            "{:?}",
            carrying[0]
        );
        carrying[0].turn
    };
    let first_turn = turn_carrying(first);
    let second_turn = turn_carrying(second);
    assert!(second_turn > first_turn, "{openings:#?}");

    // Each presentation names the note that turn really opened on, and nobody
    // is recorded as shown a note on a turn that did not carry it. No judge
    // presentation at all: the conversation was reaped before one.
    let shown = presentations_of(&world, run, "build");
    let mut recorded: Vec<(String, String, u64)> = shown
        .iter()
        .map(|event| {
            (
                event["payload"]["text"]
                    .as_str()
                    .expect("a note")
                    .to_string(),
                event["payload"]["party"]
                    .as_str()
                    .expect("a party")
                    .to_string(),
                event["payload"]["turn"].as_u64().expect("a turn"),
            )
        })
        .collect();
    recorded.sort();
    let mut expected = vec![
        (first.to_string(), "worker".to_string(), first_turn),
        (second.to_string(), "worker".to_string(), second_turn),
    ];
    expected.sort();
    assert_eq!(
        recorded, expected,
        "the presentations recorded are not one per note on the turn that opened on \
         it:\n{shown:#?}"
    );

    // Released so the held turn ends with the journey rather than waiting out the
    // doubles' own bound on a hold.
    for gate in ["turn.go", "turn.settle"] {
        release(&world.fakes, gate);
    }
}

/// A `retry`'s replacement is composed from the manager's own task, so the notes
/// the node it supersedes read are **spent** by it — and its record says so.
///
/// The manager-initiated re-dispatch entry 60 ruled on, kept as ruled: nothing
/// of the superseded node's conversation is composed into the replacement, and
/// `amend` or the replacement's own task is where a ruling that has to survive
/// goes. What is new is that the replacement's dispatch names what it spent, so a
/// manager who retried a node without restating a ruling learns that from the
/// record rather than from the replacement's judge.
///
/// The node is retried **while running**, which is what leaves a conversation
/// that read the note for the replacement to supersede: a node that completed
/// would refuse the retry, and one that failed would have nothing live to have
/// read it. Every worker turn of `build` is held, as in the requeue journey
/// above, so it is still in flight when the retry arrives.
#[test]
fn a_retry_replacement_spends_the_notes_the_node_it_supersedes_read_and_says_so() {
    let world = World::new("note-retry-spent");
    let run = "retryspent";
    world.script("turn.hold-each", "Do build.");
    world.script(
        "judge.asks-again",
        "Run the check again and report what it said.",
    );
    world.script("turn.hold", "hold");
    world.script("judge.hold", "hold");
    world.write_graphs();
    world.write_supervised_node_graph();
    let path = world.plan(
        run,
        &plan_of(run, vec![agent("build", &[]), agent("keep", &[])]),
    );
    let mut launch = world.agentgraph_cmd(&["start", &path, "--detach"]);
    launch.env(CANCEL_GRACE_ENV, "1");
    world.run_on(launch, "start --detach").exited(0);
    // `build`'s own turn, not the first of either node's: `keep` is ready
    // beside it, and a note to `build` offered before `build` has named a turn
    // is carried rather than delivered — the Windows gate's failure, where
    // `keep` opened first and the note read back `carried`. The driver takes a
    // turn's address before it relays the turn, so once this is in the store
    // the note has a conversation to reach.
    world.until("build's worker turn to open", |world| {
        !openings_of(world, run, "build").is_empty()
    });

    let releasing = release_once_admitted(&world, run, &["turn.go", "turn.settle"]);
    world
        .run_with_stdin_on(
            world.agentgraph_cmd(&["reply", run]),
            &envelope(note_op("build", "worker", NOTE, None)),
        )
        .exited(0)
        .out_has("\"state\":\"applied\"");
    releasing.join().expect("the releasing thread finishes");
    assert_eq!(recorded(&world, run)["reached"], json!("worker"));

    // Superseded while its reopened turn is still held: the retry cancels that
    // dispatch and adds the replacement, which dispatches once the superseded
    // one has been reaped at its deadline.
    world
        .run_with_stdin_on(
            world.agentgraph_cmd(&["reply", run]),
            &envelope(json!({
                "op": "retry",
                "id": "build",
                "node": {
                    "id": "build-again",
                    "persona": "engineer",
                    "task": "## What\nDo build again.\n\n## Acceptance criteria\n- build is done.",
                },
            })),
        )
        .exited(0)
        .out_has("\"state\":\"applied\"");
    world.until("the replacement to be dispatched", |world| {
        !dispatch_records_of(world, run, "build-again").is_empty()
    });

    let records = dispatch_records_of(&world, run, "build-again");
    assert_eq!(records.len(), 1, "{records:#?}");
    let spent = records[0]["payload"]["notes_spent"]
        .as_array()
        .unwrap_or_else(|| {
            panic!(
                "the replacement does not say what its superseded node read: {}",
                records[0]
            )
        });
    assert_eq!(spent.len(), 1, "{spent:#?}");
    assert_eq!(spent[0]["text"], json!(NOTE), "{spent:#?}");
    assert_eq!(spent[0]["reached"], json!("worker"), "{spent:#?}");
    assert!(
        records[0]["payload"].get("notes_carried").is_none(),
        "a replacement composed from the manager's own task carried a note: {}",
        records[0]
    );

    // Released so the held turns end with the journey rather than waiting out the
    // doubles' own bound on a hold.
    for gate in ["turn.go", "turn.settle", "judge.go"] {
        release(&world.fakes, gate);
    }
}

/// The other direction: a note a running turn **did** take is not also carried to
/// that node's next dispatch.
///
/// One direction alone would pass an implementation that always composes forward,
/// which is why this one exists: `persist` carries forward only what no running
/// turn took, so a note the worker has already acted on must not be re-stated to
/// the dispatch after it. The node is parked mid-flight and brought back, which is
/// the only way one node here is dispatched twice, and what is read is the prompt
/// that second dispatch was really handed.
///
/// The second node is what keeps a driver on the run while this one is parked: a
/// graph whose every node has settled has no reconciler left to pick a requeue up,
/// and a `kind: human` action does not answer for it — an unattested one settles
/// `waiting`, which the loop counts as finished with. So `keep` is an agent node
/// whose **judge** is held, which is a turn nothing in this journey releases.
#[test]
fn a_note_a_running_turn_took_is_not_carried_to_that_nodes_next_dispatch() {
    let world = World::new("note-not-carried");
    let run = "notcarried";
    // Every worker turn of *this node* is held and released on its own: the note
    // reopens the worker's turn, so the turn after the one it was offered into
    // has to be held too for the node to still be in flight when the park below
    // asks it to stop. Releasing and re-arming from here would be a race against
    // a turn that starts as soon as the last one ends.
    world.script("turn.hold-each", "Do build.");
    world.script(
        "judge.asks-again",
        "Run the check again and report what it said.",
    );
    world.script("turn.hold", "hold");
    // `keep`'s judge, held and never released, so that node is still *running*
    // when the requeue arrives however its worker turn raced `build`'s for the
    // gates above — the two share one pair, and a second node that settled would
    // take the reconciler down with it. `build` never reaches a judge at all: its
    // worker turn is held from the moment the note reopens it until the deadline
    // below reaps it.
    world.script("judge.hold", "hold");
    world.write_graphs();
    world.write_supervised_node_graph();
    let path = world.plan(
        run,
        &plan_of(run, vec![agent("build", &[]), agent("keep", &[])]),
    );
    // A deadline this journey waits *out* rather than one it waits on. The note
    // reopens the worker's turn and every turn of this node is held, so nothing
    // of the dispatch answers the cancellation's ask — the loop's own clock is
    // what ends it, and being reaped rather than judged is what leaves the node
    // parked for the requeue below instead of settled `done`.
    let mut launch = world.agentgraph_cmd(&["start", &path, "--detach"]);
    launch.env(CANCEL_GRACE_ENV, "1");
    world.run_on(launch, "start --detach").exited(0);
    // `build`'s own turn, for the reason the retry journey above gives.
    world.until("build's worker turn to open", |world| {
        !openings_of(world, run, "build").is_empty()
    });

    let releasing = release_once_admitted(&world, run, &["turn.go", "turn.settle"]);
    world
        .run_with_stdin_on(
            world.agentgraph_cmd(&["reply", run]),
            &envelope(note_op("build", "worker", NOTE, None)),
        )
        .exited(0)
        .out_has("\"state\":\"applied\"");
    releasing.join().expect("the releasing thread finishes");

    let operation = recorded(&world, run);
    assert_eq!(
        operation["reached"],
        json!("worker"),
        "the note this journey is about did not reach a running turn: {operation}"
    );

    // Parked mid-flight and brought back, which is the only way one node here is
    // dispatched twice — and where a note that was still owed would show up. The
    // park goes out while the reopened turn is still held, so it really is a park
    // of a running node; the requeue waits until that dispatch has settled,
    // because a node still in flight is one a requeue is refused for.
    world
        .run_with_stdin_on(
            world.agentgraph_cmd(&["reply", run]),
            &envelope(json!({"op": "cancel", "id": "build", "reason": "re-dispatch it"})),
        )
        .exited(0);

    world.until("the held dispatch to be reaped at its deadline", |world| {
        world
            .events_of(run, "node-settled")
            .iter()
            .any(|event| event["labels"]["node"] == "build")
    });
    world
        .run_with_stdin_on(
            world.agentgraph_cmd(&["reply", run]),
            &envelope(json!({"op": "requeue", "id": "build"})),
        )
        .exited(0)
        .out_has("\"state\":\"applied\"");
    // The second dispatch's own turn is held by the gates the first one consumed,
    // which is what makes the instruction below readable while it is still open
    // rather than a race against a turn that ends as soon as it starts.
    world.until("the requeued node to be dispatched again", |world| {
        dispatches_of(world, run, "build")
            .get(1)
            .is_some_and(|turns| !turns.is_empty())
    });

    let dispatched = dispatches_of(&world, run, "build");
    assert!(
        dispatched[0].iter().any(|turn| turn.contains(NOTE)),
        "the note never reached a turn of the dispatch it was delivered into:\n{:#?}",
        dispatched[0]
    );
    assert!(
        dispatched[1].iter().all(|turn| !turn.contains(NOTE)),
        "a note a running turn had already read was carried into the dispatch after \
         it:\n{:#?}",
        dispatched[1]
    );

    // And the run's record says so, where a manager reading the node's history
    // will find it: the dispatch that was composed without the note names it as
    // **spent**, beside the receipt that named the party that read it. Without
    // this the receipt reads as success throughout, and the ruling the first
    // dispatch obeyed is invisible to the second dispatch's judge and to the
    // manager alike.
    let records = dispatch_records_of(&world, run, "build");
    assert_eq!(records.len(), 2, "{records:#?}");
    assert!(
        records[0]["payload"].get("notes_spent").is_none(),
        "the first dispatch spent a note nothing had delivered yet: {}",
        records[0]
    );
    let spent = records[1]["payload"]["notes_spent"]
        .as_array()
        .unwrap_or_else(|| {
            panic!(
                "the requeued dispatch does not say what it spent: {}",
                records[1]
            )
        });
    assert_eq!(spent.len(), 1, "{spent:#?}");
    assert_eq!(spent[0]["text"], json!(NOTE), "{spent:#?}");
    assert_eq!(spent[0]["reached"], json!("worker"), "{spent:#?}");
    assert_eq!(spent[0]["addressee"], json!("worker"), "{spent:#?}");

    // This is a conversation **interrupted between the two presentations**: the
    // worker's turn reopened on the note and was reaped before the judge was
    // ever consulted. The record says exactly that — the worker was shown it,
    // the judge was not — and nothing in it claims otherwise: not the delivery,
    // which routed the note and confirmed nobody, and not a presentation the
    // stream never showed.
    let delivery = recorded(&world, run);
    assert!(
        delivery.get("shown_to").is_none(),
        "the delivery record asserted a presentation the cancelled conversation never \
         made: {delivery}"
    );
    assert_eq!(delivery["routed_to"], json!(["worker", "supervisor"]));
    let shown = presentations_of(&world, run, "build");
    assert_eq!(
        shown
            .iter()
            .map(|event| event["payload"]["party"].clone())
            .collect::<Vec<_>>(),
        vec![json!("worker")],
        "a conversation reaped before its judge was consulted recorded a presentation to \
         the judge, or none to the worker whose turn opened on the note:\n{shown:#?}"
    );

    // Released so the held turns end with the journey rather than waiting out the
    // doubles' own bound on a hold.
    for gate in ["turn.go", "turn.settle", "judge.go"] {
        release(&world.fakes, gate);
    }
}

/// A note a dispatch's conversation read **survives the engine's own re-dispatch
/// of the node**: the attempt that continues a preserved branch is composed with
/// it, both parties of the new conversation read it, and the run's record names
/// it as carried.
///
/// The regression: a re-dispatch recomposes the task from the plan, which a
/// note delivered mid-dispatch is not part of, so a ruling the worker obeyed
/// was absent from the conversation whose judge ruled on that compliance —
/// while the manager's receipt still read `worker`.
///
/// The publication fails **checks-failed**, which is preserving: the host reports
/// a required check red, the branch is handed back, and the node is asked again
/// on it. What is read is the second dispatch's own prompt — the task it was
/// composed with, which is the first message of the transcript its judge is
/// handed — and the record of that dispatch. The budget is two attempts, so the
/// run settles on the second without a host that has to be flipped green.
#[test]
fn a_note_a_dispatch_read_survives_the_engines_own_redispatch_of_the_node() {
    let world = World::new("note-redispatch").with_env("ONEPIPELINE_PUBLICATION_ATTEMPTS", "2");
    let run = "redispatch";
    // `change-auto` watches the host's checks to their conclusion, which is
    // where a red one is observed at all; the worker leaves a diff behind, so
    // there is a publication to fail.
    world.repository("change-auto", &[]);
    world.script("harness.work", "the worker wrote this\n");
    world.script("gh.checks", "llmlint completed failure required");
    // The planner's own carried note, which the node is launched with: it rode
    // in as the first dispatch's context, and the continuation is the engine's
    // — not a dispatch anybody asked for — so it is owed there too.
    let mut service = lifecycle("service", &[]);
    service["context"] = json!(PLANNER_CONTEXT);
    held_conversation(&world, run, vec![service]);

    // The ruling, addressed to both parties, delivered into the held worker
    // turn — so it is read by the worker and, with the worker's response, by the
    // judge of the first conversation.
    let releasing = release_once_admitted(&world, run, &["turn.go", "turn.settle"]);
    let replied = world.run_with_stdin_on(
        world.agentgraph_cmd(&["reply", run]),
        &envelope(note_op("service", "both", NOTE, Some(CRITERION))),
    );
    releasing.join().expect("the releasing thread finishes");
    replied.exited(0).out_has("\"state\":\"applied\"");
    let operation = recorded(&world, run);
    assert_eq!(operation["reached"], json!("worker"), "{operation}");

    world.until("the run to settle", |world| {
        world.run_file(run, "result.json").is_file()
    });

    // The node was dispatched again by the engine, on the failure the host
    // reported, and the second dispatch's record names the note it was composed
    // with — the note itself, and no presentation it has not yet made.
    let records = dispatch_records_of(&world, run, "service");
    assert_eq!(
        records.len(),
        2,
        "the node was not dispatched exactly twice:\n{records:#?}"
    );
    let again = &records[1];
    assert_eq!(again["payload"]["attempt"], json!(2), "{again}");
    assert!(
        again["payload"]["reason"]
            .as_str()
            .is_some_and(|reason| reason.starts_with("checks-failed:")),
        "the re-dispatch is not the engine's own continuation: {again}"
    );
    let carried = again["payload"]["notes_carried"]
        .as_array()
        .unwrap_or_else(|| panic!("the re-dispatch does not name the notes it carries: {again}"));
    assert_eq!(carried.len(), 1, "{carried:#?}");
    assert_eq!(carried[0]["text"], json!(NOTE), "{carried:#?}");
    assert_eq!(carried[0]["criterion"], json!(CRITERION), "{carried:#?}");
    assert_eq!(carried[0]["addressee"], json!("both"), "{carried:#?}");
    assert_eq!(carried[0]["reached"], json!("worker"), "{carried:#?}");
    assert!(
        again["payload"].get("notes_spent").is_none(),
        "a dispatch composed with the note reported it spent: {again}"
    );
    // What the record says about the second conversation's presentations is
    // only what its stream showed — the opening worker turn that carried the
    // note as the task, and the judge's turn that answered it — after the ones
    // the first conversation made; the composition itself claims none.
    let journal = world.journal(run);
    let redispatched_at = journal
        .iter()
        .position(|event| {
            event["kind"] == "node-dispatched"
                && event["labels"]["node"] == "service"
                && event["payload"]["attempt"] == json!(2)
        })
        .expect("the re-dispatch is in the store");
    let after: Vec<Value> = journal[redispatched_at..]
        .iter()
        .filter(|event| event["kind"] == "note-shown" && event["labels"]["node"] == "service")
        .map(|event| event["payload"]["party"].clone())
        .collect();
    assert_eq!(
        after,
        vec![json!("worker"), json!("supervisor")],
        "the second conversation's presentations are not the worker's and then the \
         judge's:\n{:#?}",
        presentations_of(&world, run, "service")
    );
    assert_eq!(
        presentations_of(&world, run, "service").len(),
        4,
        "each conversation shows the note to each party once:\n{:#?}",
        presentations_of(&world, run, "service")
    );

    // The worker of the second conversation was handed it, in the task it opened
    // on — composed after the first conversation ended, so there is no other way
    // the note could be in it — as a ruling with the amendment's authority, and
    // with the criterion it bound.
    let dispatched = dispatches_of(&world, run, "service");
    assert_eq!(dispatched.len(), 2, "{dispatched:#?}");
    let opening = dispatched[1]
        .first()
        .unwrap_or_else(|| panic!("the second dispatch opened no turn:\n{dispatched:#?}"));
    for said in [
        "## Manager notes\nWhere this section and the operational notes below disagree, this \
         section wins.\n\nThese notes were delivered to this node during an earlier \
         dispatch of it, and this dispatch continues that node's work: each stands here exactly \
         as it stood there, for the worker and for the supervisor alike, under the line that \
         says whose ruling it is. A note that states a criterion is part of the bar this node is \
         judged against.\n\n1. Addressed to both parties",
        NOTE,
        CRITERION,
        // And the diagnosis is still there beside it: carrying the note did not
        // cost the worker the failure it was re-dispatched over — nor the
        // planner's own note the node was launched with, which the first
        // attempt was given and the continuation keeps above the diagnosis.
        "## Planner context",
        PLANNER_CONTEXT,
        "checks-failed",
    ] {
        assert!(
            opening.contains(said),
            "the re-dispatch's task lacks {said:?}:\n{opening}"
        );
    }
    assert!(
        !dispatched[0][0].contains("## Manager notes"),
        "the first dispatch was composed with a note that had not been delivered yet:\n{}",
        dispatched[0][0]
    );
    assert!(
        dispatched[0][0].contains(PLANNER_CONTEXT) && !dispatched[0][0].contains("checks-failed"),
        "the first dispatch was not composed with the planner's note alone:\n{}",
        dispatched[0][0]
    );
    let planner_note_at = opening
        .find(PLANNER_CONTEXT)
        .expect("the planner's note is in the continuation");
    let diagnosis_at = opening
        .find("The previous attempt's publication failed")
        .expect("the diagnosis is in the continuation");
    assert!(
        planner_note_at < diagnosis_at,
        "the planner's note does not lead the continuation's context:\n{opening}"
    );
    // The second conversation's opening is the composed task and nothing else,
    // which is what the stream says about it too.
    let openings = openings_of(&world, run, "service");
    let second_opening = openings
        .iter()
        .find(|turn| carries(turn, "## Manager notes"))
        .expect("the second dispatch's opening turn is in the store");
    assert_eq!(second_opening.turn, 1, "{second_opening:?}");
    assert_eq!(
        second_opening.origin,
        Some(Origin::Task),
        "{second_opening:?}"
    );

    // And the judge that rendered the second verdict read it: the ruling the
    // worker obeyed reached the party that rules on the worker, inside the task
    // it judged against rather than as a delivery it never received.
    let judge = judged(&world);
    assert!(
        judge
            .iter()
            .any(|prompt| prompt.contains("## Manager notes") && prompt.contains(NOTE)),
        "no judge decision of the second dispatch was handed the note the first \
         dispatch obeyed:\n{judge:#?}"
    );
}

/// A note whose live delivery is really **attempted and refused** is carried,
/// rather than refused with it.
///
/// The other way a note reaches no running turn, and the one only the conversation
/// can answer: `a_note_no_turn_took_is_carried_to_the_nodes_next_dispatch_and_named_as_carried`
/// drives a node that has never reported a member, so nothing is asked at all.
/// Here a member was reported and *is* asked, and the ask fails. `persist` treats
/// the two the same on purpose — what it promises is about the note reaching a
/// running turn, not about why it did not — and a journey against an absent
/// conversation cannot show that half.
///
/// The failure is the one this suite can produce on demand: a run composing the
/// `oneagentgraph` **executable**, whose command line has no verb for the note
/// seam, which is what `world.cmd` rather than `world.agentgraph_cmd` selects.
/// `a_note_is_refused_when_this_run_composes_the_sibling_as_an_executable` drives
/// the same failed ask against a node that has settled `done` and reads the
/// refusal; this one drives it against a node that has **not**, so there is a
/// dispatch ahead of it for `persist` to carry the note to, and the same failure
/// is an answer rather than a refusal.
#[test]
fn a_note_a_failed_delivery_attempt_is_carried_rather_than_refused_with_it() {
    let world = World::new("note-attempted");
    let run = "attempted";
    // The node's turn fails, so its dispatch settles and the node settles
    // `failed` — which, unlike `done`, still has a dispatch ahead of it.
    world.script("harness.fail", "");
    supervised_run(&world, run, vec![agent("build", &[])]);
    world.until("the run's driver to release it", |world| {
        !world.run_file(run, "owner.lock").exists()
    });

    world
        .run_with_stdin_on(
            world.cmd(&["reply", run]),
            &envelope(note_op("build", "worker", NOTE, None)),
        )
        .exited(0)
        .out_has("\"state\":\"applied\"");
    let operation = recorded(&world, run);
    assert_eq!(
        operation["reached"],
        json!("carried"),
        "a note whose delivery was attempted and failed was not carried: {operation}"
    );
}

/// A note offered while the **judge** is the party taking a turn re-takes that
/// decision with the note in hand, and rides the response back to the worker.
///
/// The other half of "whoever is live", and it is a different code path in the
/// conversation: the worker's turn is reopened, the judge's is *re-decided*. What
/// makes this a claim about the judge and not about a timer is that the supervisor
/// turn is held open until the note is really in the run's queue for it.
///
/// The judge sends the agent back twice here, so the decision this note re-takes
/// is not the conversation's last — which is what leaves a next worker turn for
/// the note to ride to. A re-taken decision that *completed* is the other
/// disposition, driven by
/// `a_note_the_judge_passed_the_work_with_is_recorded_as_judged_with`.
#[test]
fn a_note_reaching_the_live_judge_re_takes_its_decision_and_rides_it_to_the_worker() {
    let world = World::new("note-judge");
    let run = "judge";
    world.script(
        "judge.asks-again",
        "Run the check again and report what it said.",
    );
    world.script("judge.asks-again-times", "2");
    held_judge(&world, run, vec![agent("build", &[])]);

    let releasing = release_once_admitted(&world, run, &["judge.go"]);
    let replied = world.run_with_stdin_on(
        world.agentgraph_cmd(&["reply", run]),
        &envelope(note_op("build", "supervisor", NOTE, None)),
    );
    releasing.join().expect("the releasing thread finishes");
    replied.exited(0).out_has("\"state\":\"applied\"");

    world.until("the run to settle", |world| {
        !world.events_of(run, "node-settled").is_empty()
    });

    // The party it reached, which is the answer no reader of the transcript can
    // work out for itself.
    let operation = recorded(&world, run);
    assert_eq!(operation["addressee"], json!("supervisor"), "{operation}");
    assert_eq!(
        operation["reached"],
        json!("supervisor"),
        "the note did not reach the party whose turn was live: {operation}"
    );
    // The judge is confirmed at delivery — its decision was re-taken with the
    // note in hand before the acknowledgement was given — and the worker is
    // only routed to, until the stream shows the turn that rode the decision.
    assert_eq!(operation["shown_to"], json!(["supervisor"]), "{operation}");
    assert_eq!(operation["routed_to"], json!(["worker"]), "{operation}");
    assert_judge_note_worker_presentation(&world, run);

    // The judge read it as its own, addressed to it...
    let judge = judged(&world);
    assert!(
        judge
            .iter()
            .any(|prompt| prompt.contains("delivered to YOU, the supervisor")
                && prompt.contains(NOTE)),
        "no judge decision was handed the note as its own:\n{judge:#?}"
    );

    // ...and the worker received it *with* that response, framed as the other
    // party's rather than as an instruction of its own.
    let worker = worked(&world);
    assert!(
        worker.iter().any(|prompt| prompt
            .contains("delivered to the SUPERVISOR, addressed to it and not to you")
            && prompt.contains(NOTE)),
        "the note never rode the judge's response to the worker:\n{worker:#?}"
    );
}

/// Read the final presentation count only after the driver has finished writing.
/// Settlement may precede the delivery answer; that answer commits the note and
/// then replays witnessed turns into separate `note-shown` appends.
fn assert_judge_note_worker_presentation(world: &World, run: &str) {
    world.until(
        "the driver to finish recording the note's presentations",
        |world| !world.run_file(run, "owner.lock").exists(),
    );
    let shown = presentations_of(world, run, "build");
    assert_eq!(
        shown
            .iter()
            .map(|event| event["payload"]["party"].clone())
            .collect::<Vec<_>>(),
        vec![json!("worker")],
        "the worker's presentation of a note that rode the judge's decision was not \
         recorded once and alone:\n{shown:#?}"
    );
}

/// Hold the actual presentation append after the note's commit. Reading that
/// commit is not a barrier for the presentation that follows it.
#[test]
fn a_live_judge_notes_committed_delivery_is_not_yet_its_worker_presentation() {
    // llmlint: ignore-block[tests_mirror_real_usage] the existing journal failpoint orders
    // the real driver's writes; the note travels through the real reply and conversation.
    let appending = harness::Rendezvous::failpoint();
    let world = World::new("note-judge-presentation")
        .with_env("ONEPIPELINE_TEST_JOURNAL_HELD_KIND", "note-shown")
        .with_env("ONEPIPELINE_TEST_JOURNAL_HELD_GATE", &appending.address());
    // llmlint: ignore-end[tests_mirror_real_usage]
    let run = "judgepresentation";
    world.script(
        "judge.asks-again",
        "Run the check again and report what it said.",
    );
    world.script("judge.asks-again-times", "2");
    held_judge(&world, run, vec![agent("build", &[])]);
    let releasing = release_once_admitted(&world, run, &["judge.go"]);
    world
        .run_with_stdin_on(
            world.agentgraph_cmd(&["reply", run]),
            &envelope(note_op("build", "supervisor", NOTE, None)),
        )
        .exited(0)
        .out_has("\"state\":\"applied\"");
    releasing.join().expect("the judge is released");
    let held = appending.arrived_within_a_step(&world, "the worker presentation append");
    let operation = recorded(&world, run);
    assert_eq!(operation["reached"], json!("supervisor"), "{operation}");
    assert!(presentations_of(&world, run, "build").is_empty());

    std::thread::scope(|scope| {
        let (finished, completion) = std::sync::mpsc::channel();
        let (started, starting) = std::sync::mpsc::sync_channel(0);
        let world = &world;
        let reading = scope.spawn(move || {
            started.send(()).expect("the reader announces its attempt");
            let result = std::panic::catch_unwind(|| {
                assert_judge_note_worker_presentation(world, run);
            });
            finished.send(()).expect("the reader reports completion");
            result
        });
        // Keep the append held throughout the read attempt. A premature assertion
        // fails against an empty journal, even on a host that usually writes fast.
        starting.recv().expect("the reader starts its assertion");
        let premature = completion.recv_timeout(Duration::from_secs(1));
        held.release();
        let result = reading.join().expect("the reader finishes");
        assert!(
            matches!(premature, Err(std::sync::mpsc::RecvTimeoutError::Timeout)),
            "the presentation assertion finished before its append was released"
        );
        result.expect("the finished record contains exactly one worker presentation");
    });
}

/// A note to the supervisor that reaches the conversation only once the judge's
/// held decision has been taken reaches the **worker**, whose turn that decision
/// opened, and is routed on to the judge's next decision rather than re-taking the
/// one it missed.
///
/// This is the routing a release that overtakes the reconciler produces — a
/// note-delivered record of `reached: worker`, `routed_to: [worker, supervisor]` —
/// and so what [`release_once_admitted`] keeps the live-judge journeys
/// from reaching: the judge decides with nothing in the inbox, the worker turn its
/// decision opens is held, and only then is the note sent.
#[test]
fn a_note_that_reaches_the_conversation_after_the_judge_decided_reaches_the_worker() {
    let world = World::new("note-late");
    let run = "late";
    world.script(
        "judge.asks-again",
        "Run the check again and report what it said.",
    );
    world.script("judge.asks-again-times", "2");
    held_judge(&world, run, vec![agent("build", &[])]);

    // The judge decides with nothing in the conversation's inbox, and the worker
    // turn its decision opens is held, so the note arrives while that one is live.
    // This release is the one the gate refuses: no note has been admitted.
    world.script("turn.hold", "hold");
    assert_eq!(
        admitted(&world, run),
        0,
        "a note was admitted before any was sent, so this release is not the ordering it means"
    );
    release(&world.fakes, "judge.go");
    world.until(
        "the worker's turn after the judge's decision to open",
        |world| worked(world).len() >= 2,
    );

    let releasing = release_once_admitted(&world, run, &["turn.go", "turn.settle"]);
    let replied = world.run_with_stdin_on(
        world.agentgraph_cmd(&["reply", run]),
        &envelope(note_op("build", "supervisor", NOTE, None)),
    );
    releasing.join().expect("the releasing thread finishes");
    replied.exited(0).out_has("\"state\":\"applied\"");

    world.until("the run to settle", |world| {
        !world.events_of(run, "node-settled").is_empty()
    });

    let operation = recorded(&world, run);
    assert_eq!(operation["addressee"], json!("supervisor"), "{operation}");
    assert_eq!(
        operation["reached"],
        json!("worker"),
        "a note offered after the judge's decision reached a party that was not live: \
         {operation}"
    );
    assert_eq!(
        operation["routed_to"],
        json!(["worker", "supervisor"]),
        "{operation}"
    );
    // The decision it was addressed to was taken without it, and not re-taken: the
    // judge first reads it on the decision after the worker's reopened turn, as a
    // note routed on to it rather than one it was live for.
    let judge = judged(&world);
    assert!(
        !judge[0].contains(NOTE),
        "the judge's held decision was taken with a note that arrived after it:\n{}",
        judge[0]
    );
    assert!(
        judge[1].contains("delivered to YOU, the supervisor") && judge[1].contains(NOTE),
        "the note was not routed on to the judge's next decision:\n{judge:#?}"
    );
}

/// A note reaching a live judge whose re-taken decision is completion: the work
/// was passed with the note in hand, and the run records exactly that.
///
/// Not a failure and not a non-delivery — the note was read, by the party that
/// decided — but there was no next worker turn to deliver it into, and a run that
/// recorded it as an ordinary delivery to the worker would be saying something
/// false about who acted on it. The note here is addressed to **both** parties,
/// which is the addressing the other journeys do not drive.
#[test]
fn a_note_the_judge_passed_the_work_with_is_recorded_as_judged_with() {
    let world = World::new("note-passed");
    let run = "passed";
    held_judge(&world, run, vec![agent("build", &[])]);

    let releasing = release_once_admitted(&world, run, &["judge.go"]);
    let replied = world.run_with_stdin_on(
        world.agentgraph_cmd(&["reply", run]),
        &envelope(note_op("build", "both", NOTE, None)),
    );
    releasing.join().expect("the releasing thread finishes");
    replied.exited(0).out_has("\"state\":\"applied\"");

    world.until("the run to settle", |world| {
        !world.events_of(run, "node-settled").is_empty()
    });

    let operation = recorded(&world, run);
    assert_eq!(operation["addressee"], json!("both"), "{operation}");
    assert_eq!(
        operation["reached"],
        json!("judged-with"),
        "the run does not say the work was passed with the note in hand: {operation}"
    );
    assert!(
        operation["completion_reason"].is_string(),
        "the record does not carry the reason the work was passed: {operation}"
    );
    // The one disposition a party read alone: the decision was completion, so no
    // worker turn followed for the note to ride to — and the record says so
    // rather than leaving a note addressed to both to read as reaching both.
    assert_eq!(
        operation["shown_to"],
        json!(["supervisor"]),
        "a note only the judge read is recorded as shown to the worker too: {operation}"
    );
    assert!(
        operation.get("routed_to").is_none(),
        "a note the judge completed with was routed onward: {operation}"
    );
    assert!(
        presentations_of(&world, run, "build").is_empty(),
        "a presentation was recorded for a note that reached no turn after the decision"
    );

    // And the judge really was told it, under the addressing it was sent with.
    let judge = judged(&world);
    assert!(
        judge
            .iter()
            .any(|prompt| prompt.contains("(addressed to both)") && prompt.contains(NOTE)),
        "no judge decision was handed the note addressed to both parties:\n{judge:#?}"
    );
}

/// A note is refused rather than half-delivered when this run composes the
/// `oneagentgraph` **executable** instead of the library.
///
/// The seam the sibling publishes is a library call and its command line has no
/// verb for it, so an operator who pinned an executable is told that — rather than
/// quietly served by the interrupt that reaches one party, which is the whole
/// defect this op exists to end. The refusal names the override, so the operator
/// knows which of its own decisions to change.
///
/// `world.cmd` rather than `world.agentgraph_cmd`: the difference between the two
/// is exactly this override, which every other journey here removes.
#[test]
fn a_note_is_refused_when_this_run_composes_the_sibling_as_an_executable() {
    let world = World::new("note-pinned");
    let run = "pinned";
    held_conversation(&world, run, vec![agent("build", &[])]);
    release(&world.fakes, "turn.go");
    release(&world.fakes, "turn.settle");
    world.until("the run's driver to release it", |world| {
        !world.run_file(run, "owner.lock").exists()
    });

    let refused = world.run_with_stdin_on(
        world.cmd(&["reply", run]),
        &envelope(note_op("build", "worker", NOTE, None)),
    );
    refused
        .exited(2)
        .err_has("was not delivered")
        .err_has("ONEPIPELINE_ONEAGENTGRAPH_BIN")
        .err_has("no verb");
}

/// An observer is refused `note` by name, and nothing durable is queued from the
/// attempt.
///
/// A note may carry a criterion, and a delivered one enters the bar the node's
/// judge decides against — which is the decision `amend` makes, taken against the
/// conversation running now, and the one the monitor's own persona reserves to the
/// planner. So the refusal is the same shape as `amend`'s: the op by name, and
/// what to do instead.
///
/// What makes this worth driving end to end rather than asserting on the allowlist
/// is the second half. The refusal has to happen *before* the envelope becomes
/// durable, because a note that was refused on the way out but committed on the
/// way in would still be offered to the live conversation by the reconciler — the
/// operator would read a refusal and the worker would read the note. So the run's
/// own queue is asked, and it is asked while the conversation is still live and
/// the reconciler is still passing over it.
#[test]
fn an_undeclared_monitor_is_refused_before_its_note_is_queued() {
    let world = World::new("note-monitor");
    let run = "notemonitor";
    held_conversation(&world, run, vec![agent("build", &[])]);

    let refused = world.run_with_stdin_on(
        world.agentgraph_cmd(&["reply", run]),
        &json!({
            "version": 2,
            "author": "monitor",
            "commands": [note_op("build", "worker", NOTE, Some(CRITERION))],
        })
        .to_string(),
    );
    refused
        .exited(REFUSED)
        .err_has("the envelope's author `monitor` is not declared")
        .err_has("the declared authors are: planner");

    // Nothing of it is durable: the queue the reconciler reads carries no note, so
    // there is nothing for it to offer the turn that is still open — and the run
    // recorded neither a commit nor a rejection, because the refusal was taken
    // where the envelope arrived rather than after it became a record something
    // downstream had to answer.
    let queue = world.run_file(run, "channel/commands.jsonl");
    assert!(
        !a_note_is_queued(&queue),
        "a note the monitor was refused was queued anyway: {}",
        std::fs::read_to_string(&queue).unwrap_or_default()
    );
    for kind in ["edit-committed", "edit-rejected"] {
        assert!(
            world.events_of(run, kind).is_empty(),
            "the run recorded a `{kind}` for an envelope it refused at the boundary"
        );
    }

    // And the same note from the author that may send it goes through against the
    // same live node, so what was refused is the authority rather than the author.
    let releasing = release_once_admitted(&world, run, &["turn.go", "turn.settle"]);
    let replied = world.run_with_stdin_on(
        world.agentgraph_cmd(&["reply", run]),
        &envelope(note_op("build", "worker", NOTE, Some(CRITERION))),
    );
    releasing.join().expect("the releasing thread finishes");
    replied.exited(0);

    world.until("the run to settle", |world| {
        !world.events_of(run, "node-settled").is_empty()
    });
    assert_eq!(recorded(&world, run)["reached"], json!("worker"));
}

/// The shapes of note the envelope cannot carry, each refused where it arrives,
/// and nothing of any of them left durable.
///
/// The rules are the seam's own newtypes rather than checks this crate keeps:
/// `addressee` is required and closed, a note's text refuses a blank, and a
/// criterion is refused by the rules the judging side already applies to authored
/// criteria — a version literal among them, because a release cut between the note
/// being written and the work being judged makes finished work fail against it.
///
/// Three of them are not the seam's: the removed `context` op and the removed
/// `auto` delivery value are refused because this envelope declares neither, which
/// is the intended failure for a caller that has not moved; and `deliver: next`
/// with `persist: false` is refused because those two fields decide between them
/// that the note reaches nobody, before the run is reached at all.
///
/// What only an end-to-end journey can show is that every one of them holds at the
/// **wire**, on the envelope a manager really sends, rather than on a constructor a
/// test can call. A malformed note that parsed and became durable would still be
/// offered to the live conversation by the reconciler: the manager would read a
/// refusal and the worker would read the note. So the conversation is held open
/// across all of them, and the queue is asked while the reconciler is still passing
/// over it.
#[test]
fn a_note_the_envelope_cannot_carry_is_refused_at_the_wire_and_nothing_is_queued() {
    let world = World::new("note-boundary");
    let run = "noteboundary";
    held_conversation(&world, run, vec![agent("build", &[])]);

    // Each one, with the words its refusal owes a manager: which field, and what
    // about it. A bare `missing field` would say a note was rejected; these say
    // what to send instead.
    let refused = [
        // The op that was collapsed into this one. Refused by name, which is the
        // intended failure for a caller that has not moved: the envelope refuses
        // what it does not declare rather than quietly dropping it.
        (
            json!({"op": "context", "id": "build", "note": NOTE}),
            "unknown variant `context`",
        ),
        // And the delivery value that went with it, for the same reason: `auto`
        // named a combination of both axes, and its meaning is `deliver: live`
        // with `persist: true`.
        (
            json!({"op": "note", "id": "build", "addressee": "worker", "text": NOTE,
                   "deliver": "auto"}),
            "unknown variant `auto`",
        ),
        // The envelope-time half of the one reach-nobody rule: these two fields
        // decide it between them, so it never reaches a run at all.
        (
            note_op_with("build", NOTE, "next", false),
            "reaches nobody whatever the run does",
        ),
        // A deadline no note can meet, and one bounding a wait `deliver: next`
        // never makes: refused at the envelope, naming the field.
        (
            timed_note("build", NOTE, "live", true, 0),
            "`delivery_timeout_seconds` is 0",
        ),
        (
            timed_note("build", NOTE, "next", true, 2),
            "`deliver: next` waits on none",
        ),
        (
            json!({"op": "note", "id": "build", "addressee": "worker", "text": NOTE,
                   "deliver": "turn_end"}),
            "unknown variant `turn_end`",
        ),
        (
            json!({"op": "note", "id": "build", "addressee": "worker", "text": "   \n"}),
            "this one was blank",
        ),
        (
            json!({"op": "note", "id": "build", "addressee": "sponsor", "text": NOTE}),
            "unknown variant `sponsor`",
        ),
        (
            json!({"op": "note", "id": "build", "text": NOTE}),
            "missing field `addressee`",
        ),
        (
            note_op(
                "build",
                "worker",
                NOTE,
                Some("the tree pins oneagentgraph 0.3.15"),
            ),
            "names a version literal",
        ),
    ];
    for (op, named) in refused {
        world
            .run_with_stdin_on(world.agentgraph_cmd(&["reply", run]), &envelope(op))
            .exited(REFUSED)
            .err_has(named);
    }

    // Nothing of any of them is durable, asked while the held turn is still open:
    // the queue the reconciler reads carries no note, and the run recorded neither
    // a commit nor a rejection, because each refusal was taken where the envelope
    // arrived rather than after it became a record something downstream had to
    // answer.
    let queue = world.run_file(run, "channel/commands.jsonl");
    assert!(
        !a_note_is_queued(&queue),
        "a note the envelope refused was queued anyway: {}",
        std::fs::read_to_string(&queue).unwrap_or_default()
    );
    for kind in ["edit-committed", "edit-rejected"] {
        assert!(
            world.events_of(run, kind).is_empty(),
            "the run recorded a `{kind}` for an envelope it refused at the wire"
        );
    }

    // And the conversation none of them reached runs to its own end, so what was
    // refused is the envelope rather than the node it named.
    release(&world.fakes, "turn.go");
    release(&world.fakes, "turn.settle");
    world.until("the run to settle", |world| {
        !world.events_of(run, "node-settled").is_empty()
    });
    assert!(
        worked(&world).iter().all(|prompt| !prompt.contains(NOTE)),
        "a note the wire refused was handed to the worker anyway"
    );
}

/// The prompt of the worker turn being held, once the double has recorded it:
/// a turn opens on the run's stream before its harness has read its prompt.
fn held_worker_prompt(world: &World) -> String {
    world.until("the held worker turn to record its prompt", |world| {
        !worker_turns(world).is_empty()
    });
    worker_turns(world)
        .last()
        .cloned()
        .expect("a worker prompt")
}

/// The prompt of the judge turn being held, once the double has recorded it.
fn held_judge_prompt(world: &World) -> String {
    world.until("the held judge turn to record its prompt", |world| {
        !judged(world).is_empty()
    });
    judged(world).last().cloned().expect("a judge prompt")
}

/// Every prompt the **worker** was handed: [`worked`] without the judge side's
/// other two questions — a decision re-taken on a redirect, and the evaluator's
/// verdict — neither of which opens on the supervisor's brief.
fn worker_turns(world: &World) -> Vec<String> {
    worked(world)
        .into_iter()
        .filter(|prompt| {
            !prompt.contains(REDIRECTED_DECISION)
                && !prompt.contains(onepipeline_testfakes::EVALUATOR_OPENING)
        })
        .collect()
}

/// How onejudge opens a supervisor decision re-taken on a redirect.
const REDIRECTED_DECISION: &str = "A correction delivered into your turn";

/// The prompt of every turn the harness double recorded as **aborted** by a
/// redirect, in the order it aborted them.
fn aborted(world: &World) -> Vec<String> {
    recorded_turns(world, "oneharness-turn-aborted")
}

/// The prompt of every turn the harness double recorded as running to its own
/// end — a replacement turn's being the redirect it opened on.
fn ended(world: &World) -> Vec<String> {
    recorded_turns(world, "oneharness-turn-ended")
}

fn recorded_turns(world: &World, tool: &str) -> Vec<String> {
    world
        .invocations()
        .into_iter()
        .filter(|call| call["tool"] == tool)
        .filter_map(|call| call["args"][0].as_str().map(str::to_string))
        .collect()
}

/// How many notes the run's stream shows admitted into a conversation's inbox,
/// as the member published it: `oneagentgraph`'s `note-admitted`, relayed.
fn admitted(world: &World, run: &str) -> usize {
    world.events_of(run, "note-admitted").len()
}

/// The channel outcome's result for command `index` of envelope `id`.
fn result_of(world: &World, run: &str, id: u64, index: usize) -> Value {
    outcome_of(world, run, id).unwrap_or_else(|| panic!("envelope {id} was never answered"))
        ["results"][index]
        .clone()
}

/// A default `live` note into a held worker turn **interrupts** it: the double
/// records that turn aborted and never ending, the replacement opens on the
/// note — once — and the run records the delivery as having interrupted the
/// worker's turn, in the journal and in the envelope's own outcome. The judge's
/// next decision then judges against the note's criterion.
///
/// The held turn is never released: the redirect is what ends it, so a delivery
/// that only waited for the turn to end could not pass.
/// Unix only, like every journey here that interrupts a turn: onejudge opens no
/// out-of-band control for a turn off unix, so on Windows a `live` note reaches
/// its party at the turn's end, which
/// [`a_live_note_to_a_held_worker_turn_with_no_lever_reaches_it_at_its_end`]
/// holds there.
#[cfg(unix)]
#[test]
fn a_live_note_interrupts_the_held_worker_turn_and_its_replacement_opens_on_it() {
    let world = World::new("note-interrupt");
    let run = "interrupt";
    world.script("harness.control", "serve");
    held_conversation(&world, run, vec![agent("build", &[])]);
    let held = held_worker_prompt(&world);

    world
        .run_with_stdin_on(
            world.agentgraph_cmd(&["reply", run]),
            &envelope(note_op("build", "worker", NOTE, Some(CRITERION))),
        )
        .exited(0)
        .out_has("\"state\":\"applied\"")
        .out_has("\"notes\":{\"build\":\"queued\"}");
    let id = queued_id_of(&world, run, NOTE);
    note_recorded(&world, run, id, 0);

    assert_eq!(
        aborted(&world),
        std::slice::from_ref(&held),
        "the held worker turn was not aborted by the note"
    );
    assert!(
        admitted(&world, run) >= 1,
        "the run's stream never showed the note admitted"
    );
    let operation = recorded(&world, run);
    assert_eq!(
        [&operation["reached"], &operation["turn"]],
        [&json!("worker"), &json!("interrupted")],
        "{operation}"
    );
    assert_eq!(
        result_of(&world, run, id, 0)["outcome"],
        json!("queued"),
        "the note's channel outcome was rewritten once its turn took it"
    );
    world.until("the judge to decide on the replacement turn", |world| {
        !judged(world).is_empty()
    });
    let worker = worker_turns(&world);
    let at = worker
        .iter()
        .position(|prompt| *prompt == held)
        .expect("the held turn's prompt");
    let replacement = worker
        .get(at + 1)
        .unwrap_or_else(|| panic!("no turn opened after the held one:\n{worker:#?}"));
    assert_eq!(
        replacement.matches(NOTE).count(),
        1,
        "the replacement turn did not open on the note exactly once:\n{replacement}"
    );
    assert!(
        judged(&world)[0].contains(CRITERION),
        "the judge's next decision did not judge against the note's criterion:\n{}",
        judged(&world)[0]
    );

    // A note a turn already took cannot be taken back: the refusal says how it
    // was taken, is journalled, and leaves the note's own outcome as it was.
    let answered_before = outcome_of(&world, run, id).expect("answered");
    world
        .run_with_stdin_on(
            world.agentgraph_cmd(&["reply", run]),
            &envelope(
                json!({"op": "withdraw-note", "envelope": id.to_string(), "index": 0,
                             "reason": "superseded"}),
            ),
        )
        .exited(REFUSED)
        .err_has("already answered `worker` (turn: interrupted)");
    assert!(
        world
            .events_of(run, "edit-committed")
            .iter()
            .all(|event| event["payload"]["command"]["op"] != "withdraw-note"),
        "a withdrawal of a note a turn took was committed"
    );
    let rejected: Vec<Value> = world
        .events_of(run, "edit-rejected")
        .into_iter()
        .filter(|event| event["payload"]["command"]["op"] == "withdraw-note")
        .collect();
    assert_eq!(rejected.len(), 1, "{rejected:#?}");
    assert!(
        rejected[0].to_string().contains("(turn: interrupted)"),
        "the journalled refusal does not name the note's disposition: {}",
        rejected[0]
    );
    assert_eq!(
        [
            outcome_of(&world, run, id).expect("answered"),
            json!(outcomes_for(&world, run, id))
        ],
        [answered_before, json!(1)],
        "a refused withdrawal changed the outcome of the note a turn took"
    );

    // The supervisor asks once more, and that turn is held on the same gates.
    release(&world.fakes, "turn.go");
    release(&world.fakes, "turn.settle");
    world.until("the run to settle", |world| {
        !world.events_of(run, "node-settled").is_empty()
    });
    assert!(
        !ended(&world).contains(&held),
        "the aborted turn was recorded as running to its end:\n{:#?}",
        ended(&world)
    );
}

/// A `turn-end` note never interrupts, even a turn that could be: it waits in the
/// conversation's inbox for as long as the held worker turn runs, reaches the
/// worker only once that turn is released, and is recorded as reaching it at its
/// end. The double records no turn aborted.
#[test]
fn a_turn_end_note_waits_for_the_held_turn_to_end_and_never_interrupts_it() {
    let world = World::new("note-turn-end");
    let run = "turnend";
    world.script("harness.control", "serve");
    held_conversation(&world, run, vec![agent("build", &[])]);
    let held = held_worker_prompt(&world);

    let before = admitted(&world, run);
    let note = submitted(
        &world,
        run,
        &envelope(note_op_with("build", NOTE, "turn-end", true)),
    );
    world.until("the note to be admitted to the conversation", |world| {
        admitted(world, run) > before
    });
    assert_eq!(receipt(note)["notes"], json!({"build": "queued"}));
    let id = queued_id_of(&world, run, NOTE);
    assert!(
        note_record_of(&world, run, id, 0).is_none(),
        "a turn-end note was taken while the turn it waits for was still held"
    );
    assert!(
        worked(&world).iter().all(|prompt| !prompt.contains(NOTE)),
        "the worker was handed a turn-end note before its turn ended"
    );

    release(&world.fakes, "turn.go");
    release(&world.fakes, "turn.settle");
    note_recorded(&world, run, id, 0);
    world.until("the run to settle", |world| {
        !world.events_of(run, "node-settled").is_empty()
    });
    let operation = recorded(&world, run);
    assert_eq!(
        [&operation["reached"], &operation["turn"]],
        [&json!("worker"), &json!("turn-end")],
        "{operation}"
    );
    assert_eq!(result_of(&world, run, id, 0)["outcome"], json!("queued"));
    assert!(
        aborted(&world).is_empty(),
        "a turn-end note aborted the turn it was told to wait for"
    );
    assert!(
        ended(&world).contains(&held),
        "the held turn did not run to its end"
    );
    let worker = worked(&world);
    let at = worker
        .iter()
        .position(|prompt| *prompt == held)
        .expect("held");
    assert!(
        worker[at + 1..].iter().any(|prompt| prompt.contains(NOTE)),
        "no turn after the held one opened on the note:\n{worker:#?}"
    );
}

/// The conversation offer a note's `note-delivered` operation names.
///
/// `#[cfg(unix)]` because the one journey that reads it is.
#[cfg(unix)]
fn offer_of(operation: &Value) -> String {
    operation["offer"]
        .as_str()
        .unwrap_or_else(|| panic!("the note's record names no offer: {operation}"))
        .to_owned()
}

/// A turn-end note pending for the held worker turn.
///
/// `#[cfg(unix)]` because the one journey that reads it is.
#[cfg(unix)]
const TURN_END_NOTE: &str = "when this turn ends, also summarise what you changed";

/// A `live` note to a node whose held turn already has a `turn-end` note pending
/// interrupts that turn at once: it is admitted, interrupts the held turn — the
/// double records it aborted — and is recorded `turn: interrupted`, the
/// conversation answering it before the turn-end note, and the turn-end note is
/// delivered at the end of a turn afterwards, never interrupting one.
///
/// The held turn is never released before the live note is recorded, so a live
/// note held back behind the turn-end note until that turn ended — the order a
/// receiver's notes used to keep whatever their mode — fails the wait for its
/// record. Unix only, like every journey here that interrupts a turn.
#[cfg(unix)]
#[test]
fn a_live_note_interrupts_the_running_turn_past_a_pending_turn_end_note() {
    let world = World::new("note-live-past-turn-end");
    let run = "livepastturnend";
    world.script("harness.control", "serve");
    held_conversation(&world, run, vec![agent("build", &[])]);
    let held = held_worker_prompt(&world);

    let before = admitted(&world, run);
    let pending = submitted(
        &world,
        run,
        &envelope(note_op_with("build", TURN_END_NOTE, "turn-end", true)),
    );
    world.until("the turn-end note to be admitted", |world| {
        admitted(world, run) > before
    });
    assert_eq!(receipt(pending)["notes"], json!({"build": "queued"}));
    let turn_end = queued_id_of(&world, run, TURN_END_NOTE);

    world
        .run_with_stdin_on(
            world.agentgraph_cmd(&["reply", run]),
            &envelope(note_op("build", "worker", NOTE, None)),
        )
        .exited(0)
        .out_has("\"notes\":{\"build\":\"queued\"}");
    let live = queued_id_of(&world, run, NOTE);
    let taken = note_recorded(&world, run, live, 0);
    assert_eq!(
        aborted(&world),
        std::slice::from_ref(&held),
        "the live note did not interrupt the held turn"
    );
    let operation = &taken["payload"]["operations"][0];
    assert_eq!(
        [&operation["reached"], &operation["turn"]],
        [&json!("worker"), &json!("interrupted")],
        "{operation}"
    );
    let live_offer = offer_of(operation);

    release(&world.fakes, "turn.go");
    release(&world.fakes, "turn.settle");
    let delivered = note_recorded(&world, run, turn_end, 0);
    let operation = &delivered["payload"]["operations"][0];
    assert_eq!(
        [&operation["reached"], &operation["turn"]],
        [&json!("worker"), &json!("turn-end")],
        "the turn-end note was not delivered at a turn's end: {operation}"
    );
    let turn_end_offer = offer_of(operation);
    assert_ne!(live_offer, turn_end_offer, "both notes name one offer");

    // Each acceptance is read off the member's own relayed answers, never their
    // order: the interrupt that ends the held turn is also the turn end the
    // turn-end note waits for, so both lanes are answered at once, and the member
    // publishes each answer from that offer's own waiting thread — the two
    // `turn-interrupted` records arrive in either order (macOS CI has shown
    // both). That the live note went first is already proven above, causally: it
    // was recorded interrupting the held turn before that turn was released.
    let interrupted = world.events_of(run, "turn-interrupted");
    let [live_at, turn_end_at] = [&live_offer, &turn_end_offer].map(|offer| {
        interrupted
            .iter()
            .position(|event| event["payload"]["offer"] == json!(offer))
            .unwrap_or_else(|| panic!("no turn-interrupted names the offer {offer}"))
    });
    assert_eq!(
        [
            &interrupted[live_at]["payload"]["accepted"],
            &interrupted[turn_end_at]["payload"]["accepted"]
        ],
        [&json!("interrupted"), &json!("at-turn-end")],
        "the live note did not interrupt the turn, or the turn-end note was not taken at its end"
    );
    world.until("the run to settle", |world| {
        !world.events_of(run, "node-settled").is_empty()
    });
    assert_eq!(
        aborted(&world),
        std::slice::from_ref(&held),
        "a turn other than the one the live note interrupted was aborted"
    );
}

/// The live note sent after [`NOTE`] in
/// [`two_live_notes_to_one_running_node_interrupt_its_turns_in_admission_order`].
///
/// `#[cfg(unix)]` because the one journey that reads it is.
#[cfg(unix)]
const SECOND_LIVE_NOTE: &str = "also keep the public API of src/lib.rs unchanged";

/// Two `live` notes to one running node, the second admitted while the first is
/// still unanswered, are each taken by a turn they interrupt, in the order they
/// were admitted: the journal records the first before the second, the relayed
/// `turn-interrupted` answering the first's offer comes before the one answering
/// the second's, and the double records the held turn aborted by the first and its
/// replacement aborted by the second — each replacement running on its own note
/// alone.
///
/// The held turn and each replacement (`turn.hold-replacement`) stay held until
/// both notes are recorded, so each note's only way into a turn is to interrupt
/// it: a note that waited for a turn's end could not pass, and no judge turn opens
/// between the two for the second to reach instead.
/// Unix only, like every journey here that interrupts a turn.
#[cfg(unix)]
#[test]
fn two_live_notes_to_one_running_node_interrupt_its_turns_in_admission_order() {
    let world = World::new("note-live-order");
    let run = "liveorder";
    world.script("harness.control", "serve");
    world.script("turn.hold-replacement", "hold");
    held_conversation(&world, run, vec![agent("build", &[])]);
    let held = held_worker_prompt(&world);

    let queued = |world: &World, text: &str| {
        std::fs::read_to_string(world.run_file(run, "channel/commands.jsonl"))
            .is_ok_and(|queue| queue.contains(text))
    };
    let first_reply = submitted(
        &world,
        run,
        &envelope(note_op("build", "worker", NOTE, None)),
    );
    world.until("the first live note to be queued", |world| {
        queued(world, NOTE)
    });
    let second_reply = submitted(
        &world,
        run,
        &envelope(note_op("build", "worker", SECOND_LIVE_NOTE, None)),
    );
    world.until("the second live note to be queued", |world| {
        queued(world, SECOND_LIVE_NOTE)
    });
    let first = queued_id_of(&world, run, NOTE);
    let second = queued_id_of(&world, run, SECOND_LIVE_NOTE);
    assert!(first < second, "the notes were queued out of order");

    let records = [first, second].map(|id| note_recorded(&world, run, id, 0));
    let offers = records.clone().map(|record| {
        let operation = &record["payload"]["operations"][0];
        assert_eq!(
            [&operation["reached"], &operation["turn"]],
            [&json!("worker"), &json!("interrupted")],
            "a live note did not interrupt a turn: {operation}"
        );
        operation["offer"]
            .as_str()
            .unwrap_or_else(|| panic!("the note's record names no offer: {operation}"))
            .to_owned()
    });
    assert_ne!(offers[0], offers[1], "both notes name one offer");
    for reply in [first_reply, second_reply] {
        assert_eq!(receipt(reply)["notes"], json!({"build": "queued"}));
    }

    let journal = world.journal(run);
    let [recorded_first, recorded_second] = [first, second].map(|id| {
        journal
            .iter()
            .position(|event| is_record_of(event, id, 0))
            .expect("the note's record")
    });
    assert!(
        recorded_first < recorded_second,
        "the second live note was recorded before the first"
    );
    let interrupted = world.events_of(run, "turn-interrupted");
    let [took_first, took_second] = offers.clone().map(|offer| {
        interrupted
            .iter()
            .position(|event| event["payload"]["offer"] == json!(offer))
            .unwrap_or_else(|| panic!("no turn-interrupted names the offer {offer}"))
    });
    assert!(
        took_first < took_second,
        "the turn taking the second live note was interrupted before the first's"
    );
    for at in [took_first, took_second] {
        assert_eq!(
            interrupted[at]["payload"]["delivered"],
            json!(true),
            "{}",
            interrupted[at]
        );
    }

    let aborted = aborted(&world);
    assert_eq!(
        aborted.len(),
        2,
        "the two notes did not each interrupt one turn:\n{aborted:#?}"
    );
    assert_eq!(
        aborted[0], held,
        "the first note did not interrupt the held turn"
    );
    assert!(
        aborted[1].contains(NOTE) && !aborted[1].contains(SECOND_LIVE_NOTE),
        "the second note did not interrupt the turn the first opened, on its note alone:\n{}",
        aborted[1]
    );

    release(&world.fakes, "turn.go");
    release(&world.fakes, "turn.settle");
    world.until("the run to settle", |world| {
        !world.events_of(run, "node-settled").is_empty()
    });
    let ended = ended(&world);
    let replacement = ended
        .iter()
        .find(|prompt| prompt.contains(SECOND_LIVE_NOTE))
        .unwrap_or_else(|| panic!("no turn ran on the second live note:\n{ended:#?}"));
    assert!(
        !replacement.contains(NOTE),
        "the second note's replacement turn ran on both notes:\n{replacement}"
    );
}

/// The `inbox:` line `status` prints for the note at `index` of envelope `id`.
fn inbox_line(status: &str, id: u64, index: usize) -> Option<String> {
    status
        .lines()
        .map(str::trim_start)
        .find(|line| line.starts_with(&format!("inbox: envelope {id}'s note {index} to ")))
        .map(str::to_owned)
}

/// The `status --json` reading's `inbox` entry for the note at `index` of
/// envelope `id`.
fn inbox_entry(reading: &Value, id: u64, index: usize) -> Option<Value> {
    reading["inbox"].as_array().and_then(|inbox| {
        inbox
            .iter()
            .find(|note| {
                note["envelope"] == json!(id.to_string())
                    && note["delivery"]["index"] == json!(index)
            })
            .cloned()
    })
}

/// The `status --json` reading's `answered_notes` entry for the note at `index`
/// of envelope `id`.
fn answered_entry(reading: &Value, id: u64, index: usize) -> Option<Value> {
    reading["answered_notes"].as_array().and_then(|notes| {
        notes
            .iter()
            .find(|note| note["envelope"] == json!(id.to_string()) && note["index"] == json!(index))
            .cloned()
    })
}

/// The run's `status --json` reading.
fn reading_of(world: &World, run: &str) -> Value {
    let reading = world.run(&["status", run, "--json"]);
    reading.exited(0);
    reading.json()
}

/// A `live` note offered to a held worker turn that has not taken it yet is
/// listed by `status`, `status --json` and the sidecar as offered to that turn,
/// `live`, with when it was admitted and how long it has waited. The turn here
/// has no lever to redirect, so the note waits for its end and is delivered then;
/// once it is, `status` no longer lists it, and the journal's record of it names
/// the offer the relayed `note-admitted` and `turn-interrupted` name — the turn
/// that took it.
#[test]
fn status_lists_an_offered_live_note_until_a_turn_takes_it_and_the_journal_names_that_turn() {
    let world = World::new("note-status-no-lever");
    let run = "statusnolever";
    without_a_lever(&world);
    held_conversation(&world, run, vec![agent("build", &[])]);
    held_worker_prompt(&world);

    let before = admitted(&world, run);
    let note = submitted(
        &world,
        run,
        &envelope(note_op("build", "worker", NOTE, None)),
    );
    world.until("the note to be admitted to the conversation", |world| {
        admitted(world, run) > before
    });
    assert_eq!(receipt(note)["notes"], json!({"build": "queued"}));
    let id = queued_id_of(&world, run, NOTE);

    world.until(
        "status to name the note offered to the held turn",
        |world| {
            inbox_line(&world.run(&["status", run]).stdout, id, 0)
                .is_some_and(|line| line.contains("offered to build's turn"))
        },
    );
    let status = world.run(&["status", run]);
    status.exited(0);
    let line = inbox_line(&status.stdout, id, 0).expect("the note's inbox line");
    for said in [
        " to build (live), admitted ",
        ", waiting ",
        "offered to build's turn, not yet taken",
    ] {
        assert!(
            line.contains(said),
            "the inbox line does not say {said:?}: {line}"
        );
    }
    let reading = reading_of(&world, run);
    let entry = inbox_entry(&reading, id, 0)
        .unwrap_or_else(|| panic!("status --json names no inbox entry for the note: {reading}"));
    let delivery = &entry["delivery"];
    assert_eq!(
        [
            &delivery["state"],
            &delivery["node"],
            &delivery["mode"],
            &delivery["stage"]
        ],
        [
            &json!("queued"),
            &json!("build"),
            &json!("live"),
            &json!("offered")
        ],
        "{entry}"
    );
    assert!(delivery.get("behind_envelope").is_none(), "{entry}");
    assert!(
        delivery["since"]
            .as_str()
            .is_some_and(|since| line.contains(since)),
        "the reading's admission time is not the one status prints: {entry}\n{line}"
    );
    assert!(entry["waited_seconds"].is_u64(), "no elapsed wait: {entry}");
    let sidecar = sidecar_of(&world, run);
    assert!(
        sidecar.iter().any(|(envelope, delivery)| {
            *envelope == id
                && matches!(delivery, onepipeline::channel::deliveries::Delivery::Queued { note, .. }
                    if note.index == Some(0)
                        && note.mode == Some(onepipeline::channel::deliveries::NoteMode::Live)
                        && note.stage == Some(onepipeline::channel::deliveries::NoteStage::Offered))
        }),
        "deliveries.json does not list the note offered and live: {sidecar:?}"
    );
    assert!(
        note_record_of(&world, run, id, 0).is_none(),
        "the note was taken while the turn it cannot interrupt was held"
    );

    release(&world.fakes, "turn.go");
    release(&world.fakes, "turn.settle");
    let record = note_recorded(&world, run, id, 0);
    let operation = &record["payload"]["operations"][0];
    assert_eq!(
        [&operation["reached"], &operation["turn"]],
        [&json!("worker"), &json!("turn-end")],
        "the note was not delivered at the turn's end: {operation}"
    );
    world.until("status to stop listing the taken note", |world| {
        inbox_line(&world.run(&["status", run]).stdout, id, 0).is_none()
    });
    let reading = reading_of(&world, run);
    assert!(inbox_entry(&reading, id, 0).is_none(), "{reading}");
    let answered = answered_entry(&reading, id, 0)
        .unwrap_or_else(|| panic!("status --json does not say what became of the note: {reading}"));
    assert!(
        answered["answer"]
            .as_str()
            .is_some_and(|answer| answer.contains("`worker` (turn: turn-end)")),
        "{answered}"
    );

    // The turn that took it is named on the record: its offer is the one the
    // member admitted the note under and answered as accepted.
    let offer = operation["offer"]
        .as_str()
        .unwrap_or_else(|| panic!("the note's record names no offer: {operation}"))
        .to_owned();
    assert!(
        world
            .events_of(run, "note-admitted")
            .iter()
            .any(|event| event["payload"]["offer"] == json!(offer)),
        "no note-admitted names the record's offer {offer}"
    );
    let took = world
        .events_of(run, "turn-interrupted")
        .into_iter()
        .find(|event| event["payload"]["offer"] == json!(offer))
        .unwrap_or_else(|| panic!("no turn-interrupted names the record's offer {offer}"));
    assert_eq!(took["payload"]["delivered"], json!(true), "{took}");
    assert_eq!(took["labels"]["node"], json!("build"), "{took}");
    world.until("the run to settle", |world| {
        !world.events_of(run, "node-settled").is_empty()
    });
}

/// The reason a turn cannot be interrupted, as the member's control record
/// states it in [`a_live_note_to_a_turn_without_interrupt_control_waits_for_its_end_with_the_reason`].
const NO_LEVER: &str = "harness `fake` has no out-of-band turn control";

/// Rewrite the worker side of the run's one two-party member's control record to
/// say its turn was opened without interrupt control, as `oneagentgraph` writes it
/// — `{"state": "unavailable", "reason": ...}` — keeping the rest of the record.
fn record_turn_uncontrollable(world: &World, reason: &str) {
    fn records(dir: &Path) -> Vec<std::path::PathBuf> {
        let mut found = Vec::new();
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.is_dir() {
                found.extend(records(&path));
            } else if path.ends_with("members/worker/control.json") {
                found.push(path);
            }
        }
        found
    }
    let found = records(&world.graph_state());
    let [record] = &found[..] else {
        panic!("the run's member wrote no one control record: {found:?}");
    };
    let mut control: Value =
        serde_json::from_str(&std::fs::read_to_string(record).expect("the control record reads"))
            .expect("the control record is JSON");
    control["turn"] = json!({"state": "unavailable", "reason": reason});
    std::fs::write(record, control.to_string()).expect("the control record is written");
}

/// A `live` note to a running turn opened **without interrupt control** is not
/// refused: `status`, `status --json` and `deliveries.json` show it offered to
/// that turn, `live`, waiting for the turn's end, with the sibling's own reason
/// the turn cannot be interrupted; and once the turn ends it is delivered there
/// and `status` no longer lists it.
///
/// **The control record is arranged.** `oneagentgraph` 0.19.1 writes a two-party
/// member's turn control as open before its conversation runs and states a
/// refused ask (`control::Turn::Unavailable`) only once the member has settled,
/// so no real two-party turn yet produces that record while it runs. This
/// journey writes the record `oneagentgraph` would write into the member's
/// scratch while the turn is held, the run otherwise real: what it proves is that
/// onepipeline reads and shows that record, and that the note is still delivered
/// at the turn's end.
#[test]
fn a_live_note_to_a_turn_without_interrupt_control_waits_for_its_end_with_the_reason() {
    let world = World::new("note-status-uncontrollable");
    let run = "statusuncontrollable";
    without_a_lever(&world);
    held_conversation(&world, run, vec![agent("build", &[])]);
    held_worker_prompt(&world);
    record_turn_uncontrollable(&world, NO_LEVER);

    let before = admitted(&world, run);
    let note = submitted(
        &world,
        run,
        &envelope(note_op("build", "worker", NOTE, None)),
    );
    world.until("the note to be admitted to the conversation", |world| {
        admitted(world, run) > before
    });
    assert_eq!(receipt(note)["notes"], json!({"build": "queued"}));
    let id = queued_id_of(&world, run, NOTE);

    world.until(
        "status to give the reason the turn cannot be interrupted",
        |world| {
            inbox_line(&world.run(&["status", run]).stdout, id, 0)
                .is_some_and(|line| line.contains(NO_LEVER))
        },
    );
    let status = world.run(&["status", run]);
    status.exited(0);
    let line = inbox_line(&status.stdout, id, 0).expect("the note's inbox line");
    assert!(
        line.contains(" to build (live), admitted ")
            && line.contains(&format!(
                "offered to build's turn, which cannot be interrupted ({NO_LEVER}), so it waits \
                 for that turn to end and is delivered then"
            )),
        "{line}"
    );
    let reading = reading_of(&world, run);
    let entry = inbox_entry(&reading, id, 0)
        .unwrap_or_else(|| panic!("status --json names no inbox entry for the note: {reading}"));
    assert_eq!(
        [
            &entry["delivery"]["mode"],
            &entry["delivery"]["stage"],
            &entry["delivery"]["cannot_interrupt"]
        ],
        [&json!("live"), &json!("offered"), &json!(NO_LEVER)],
        "{entry}"
    );
    assert!(
        sidecar_of(&world, run).iter().any(|(envelope, delivery)| {
            *envelope == id
                && matches!(delivery, onepipeline::channel::deliveries::Delivery::Queued { note, .. }
                    if note.cannot_interrupt.as_deref() == Some(NO_LEVER))
        }),
        "deliveries.json does not carry the reason the turn cannot be interrupted"
    );
    assert!(
        note_record_of(&world, run, id, 0).is_none(),
        "the note was taken while the turn it cannot interrupt was held"
    );

    release(&world.fakes, "turn.go");
    release(&world.fakes, "turn.settle");
    let operation = note_recorded(&world, run, id, 0)["payload"]["operations"][0].clone();
    assert_eq!(
        [&operation["reached"], &operation["turn"]],
        [&json!("worker"), &json!("turn-end")],
        "the note was not delivered at the turn's end: {operation}"
    );
    world.until("status to stop listing the delivered note", |world| {
        inbox_line(&world.run(&["status", run]).stdout, id, 0).is_none()
    });
    world.until("the run to settle", |world| {
        !world.events_of(run, "node-settled").is_empty()
    });
}

/// A turn-end note with a deadline, pending for a held turn.
const EXPIRING_NOTE: &str = "if no turn takes this soon, drop the fixture rewrite";
/// A turn-end note sent behind it, and withdrawn while it waits.
const HELD_NOTE: &str = "also rename the fixture directory";

/// Two `turn-end` notes to one held turn: the first, with a deadline, is offered
/// to the turn, and the second is held in onepipeline behind it — `status`,
/// `status --json` and `deliveries.json` name the envelope it waits on. The held
/// one is withdrawn while it waits, and the offered one expires: each is listed
/// as pending until then and no longer once it has ended, and how each ended is
/// in the journal — a `note-withdrawn` for the one, and for the other a record
/// carrying it to the node's next dispatch that names its deadline.
#[test]
fn a_held_note_names_what_it_waits_behind_and_withdrawn_and_expired_notes_leave_the_inbox() {
    let world = World::new("note-status-held");
    let run = "statusheld";
    held_conversation(&world, run, vec![agent("build", &[])]);
    held_worker_prompt(&world);

    let before = admitted(&world, run);
    let first = submitted(
        &world,
        run,
        &envelope(timed_note("build", EXPIRING_NOTE, "turn-end", true, 15)),
    );
    world.until("the timed note to be admitted", |world| {
        admitted(world, run) > before
    });
    assert_eq!(receipt(first)["notes"], json!({"build": "queued"}));
    let expiring = queued_id_of(&world, run, EXPIRING_NOTE);
    let second = submitted(
        &world,
        run,
        &envelope(note_op_with("build", HELD_NOTE, "turn-end", true)),
    );
    assert_eq!(receipt(second)["notes"], json!({"build": "queued"}));
    let held = queued_id_of(&world, run, HELD_NOTE);

    world.until("status to name both notes", |world| {
        let status = world.run(&["status", run]).stdout;
        inbox_line(&status, expiring, 0).is_some() && inbox_line(&status, held, 0).is_some()
    });
    let status = world.run(&["status", run]);
    status.exited(0);
    let offered = inbox_line(&status.stdout, expiring, 0).expect("the offered note");
    assert!(
        offered.contains(" to build (turn-end), admitted ")
            && offered.contains("until its deadline ")
            && offered.contains("offered to build's turn, not yet taken"),
        "{offered}"
    );
    let waiting = inbox_line(&status.stdout, held, 0).expect("the held note");
    assert!(
        waiting.contains(&format!(
            "held in onepipeline, not yet offered, behind envelope {expiring}'s note to build"
        )),
        "{waiting}"
    );
    let reading = reading_of(&world, run);
    let entry = inbox_entry(&reading, held, 0)
        .unwrap_or_else(|| panic!("status --json names no entry for the held note: {reading}"));
    assert_eq!(
        [
            &entry["delivery"]["mode"],
            &entry["delivery"]["stage"],
            &entry["delivery"]["behind_envelope"]
        ],
        [
            &json!("turn-end"),
            &json!("held"),
            &json!(expiring.to_string())
        ],
        "{entry}"
    );
    assert!(
        sidecar_of(&world, run).iter().any(|(envelope, delivery)| {
            *envelope == held
                && matches!(delivery, onepipeline::channel::deliveries::Delivery::Queued { note, .. }
                    if note.stage == Some(onepipeline::channel::deliveries::NoteStage::Held {
                        behind_envelope: expiring,
                    }))
        }),
        "deliveries.json does not name the envelope the held note waits behind"
    );

    world
        .run_with_stdin_on(
            world.agentgraph_cmd(&["reply", run]),
            &envelope(withdraw_op(held, 0, WITHDRAWN_BECAUSE)),
        )
        .exited(0)
        .out_has("\"state\":\"applied\"");
    world.until("status to stop listing the withdrawn note", |world| {
        let status = world.run(&["status", run]).stdout;
        inbox_line(&status, held, 0).is_none() && inbox_line(&status, expiring, 0).is_some()
    });
    assert!(
        withdrawals(&world, run).iter().any(|withdrawn| {
            withdrawn["kind"] == "note-withdrawn"
                && withdrawn["envelope"] == held
                && withdrawn["index"] == 0
        }),
        "the journal does not record the held note withdrawn"
    );

    let carried = note_recorded(&world, run, expiring, 0)["payload"]["operations"][0].clone();
    assert_eq!(carried["reached"], json!("carried"), "{carried}");
    assert!(
        carried["reason"]
            .as_str()
            .is_some_and(|reason| reason.contains("delivery_timeout_seconds: 15")),
        "the expired note's record does not say it expired: {carried}"
    );
    world.until("status to stop listing the expired note", |world| {
        inbox_line(&world.run(&["status", run]).stdout, expiring, 0).is_none()
    });
    assert!(
        inbox_entry(&reading_of(&world, run), expiring, 0).is_none(),
        "status --json still lists the expired note"
    );

    release(&world.fakes, "turn.go");
    release(&world.fakes, "turn.settle");
    world.until("the run to settle", |world| {
        !world.events_of(run, "node-settled").is_empty()
    });
    assert!(
        note_record_of(&world, run, held, 0).is_none(),
        "the withdrawn note was delivered or refused"
    );
}

/// A note for the worker that remains in the conversation's inbox.
const UNDELIVERED_NOTE: &str = "once you are next asked, also update the changelog";

/// A `turn-end` note to the worker, offered while the worker's turn is held, is
/// admitted to the conversation; that turn then fails and the conversation ends
/// with it, so no turn ever takes the note and the conversation answers it
/// undelivered.
/// `status` and `status --json` show it listed until then and afterwards say it
/// was undelivered, with the conversation's own reason, and the journal records
/// it carried to the node's next dispatch, `undelivered` with that reason.
#[test]
fn a_note_answered_undelivered_is_shown_undelivered_with_the_conversations_reason() {
    let world = World::new("note-status-undelivered");
    let run = "statusundelivered";
    world.script("harness.fail", "the harness lost its session");
    held_conversation(&world, run, vec![agent("build", &[])]);
    held_worker_prompt(&world);

    let before = admitted(&world, run);
    let note = submitted(
        &world,
        run,
        &envelope(note_op_with("build", UNDELIVERED_NOTE, "turn-end", true)),
    );
    world.until("the note to be admitted", |world| {
        admitted(world, run) > before
    });
    assert_eq!(receipt(note)["notes"], json!({"build": "queued"}));
    let id = queued_id_of(&world, run, UNDELIVERED_NOTE);
    world.until("status to list the admitted note", |world| {
        inbox_line(&world.run(&["status", run]).stdout, id, 0)
            .is_some_and(|line| line.contains("offered to build's turn"))
    });

    release(&world.fakes, "turn.go");
    release(&world.fakes, "turn.settle");
    let record = note_recorded(&world, run, id, 0);
    let operation = &record["payload"]["operations"][0];
    assert_eq!(operation["reached"], json!("carried"), "{record}");
    let reason = operation["undelivered"]
        .as_str()
        .unwrap_or_else(|| panic!("the record does not say the note was undelivered: {record}"))
        .to_owned();
    assert_eq!(
        operation["reason"],
        json!(reason),
        "the carried note does not name why no turn took it: {record}"
    );
    assert!(reason.contains("was not delivered"), "{reason}");
    world.until("status to show the note undelivered", |world| {
        let status = world.run(&["status", run]).stdout;
        inbox_line(&status, id, 0).is_none()
            && status.lines().any(|line| {
                line.trim_start().starts_with(&format!(
                    "note: envelope {id}'s note 0 to build, answered queued"
                )) && line.contains(&format!("undelivered: {reason}"))
            })
    });
    let answered = answered_entry(&reading_of(&world, run), id, 0)
        .expect("status --json says what became of the note");
    assert_eq!(answered["undelivered"], json!(reason), "{answered}");
    world.until("the run to settle", |world| {
        !world.events_of(run, "node-settled").is_empty()
    });
}

/// A note a cancel races.
///
/// `#[cfg(unix)]` because the one journey that reads it is.
#[cfg(unix)]
const RACED_NOTE: &str = "stop: the reviewer withdrew the request for src/old.rs";

/// A `cancel` of a node that arrives once a turn has already taken the node's
/// live note — the conversation answered, the delivery not yet journalled — does
/// not record that note as undelivered: the worker read it, so the journal
/// records it delivered, as the turn that took it took it, and holds no refusal
/// of it. Before, the cancel's preemption answered the note `refused … not
/// delivered` in its conversation's place even when taking it back had failed.
///
/// The delivery is held at that point by a failpoint, so the cancel lands in
/// that window on any host. Unix only, like every journey here that interrupts a
/// turn.
#[cfg(unix)]
#[test]
fn a_cancel_racing_a_delivery_a_turn_already_took_leaves_the_note_recorded_delivered() {
    // llmlint: ignore-block[tests_mirror_real_usage] where the delivery is held is the
    // property, and no user-facing input can place it. The failpoint only orders the
    // real binary; the run, the conversation, the reply, the cancel and the journal are its own.
    let taken = harness::Rendezvous::failpoint();
    let world = World::new("note-cancel-races-delivery")
        .with_env("ONEPIPELINE_TEST_NOTE_TAKEN_GATE", &taken.address());
    // llmlint: ignore-end[tests_mirror_real_usage]
    let run = "cancelracesdelivery";
    world.script("harness.control", "serve");
    // The supervisor asks again, so the node is still running a turn when the
    // cancel arrives.
    world.script(
        "judge.asks-again",
        "Run the check again and report what it said.",
    );
    held_cancellable_conversation(&world, run, vec![agent("build", &[])]);
    let held = held_worker_prompt(&world);

    let note = submitted(
        &world,
        run,
        &envelope(note_op("build", "worker", RACED_NOTE, None)),
    );
    let holding = taken.arrived_within_a_step(&world, "the delivery of the note a turn took");
    assert_eq!(receipt(note)["notes"], json!({"build": "queued"}));
    let id = queued_id_of(&world, run, RACED_NOTE);
    assert_eq!(
        aborted(&world),
        std::slice::from_ref(&held),
        "the note did not interrupt the held turn, so no turn took it"
    );

    let cancel = submitted(
        &world,
        run,
        &envelope(json!({"op": "cancel", "id": "build", "reason": "racing the delivery"})),
    );
    assert!(
        answered(cancel).contains("\"state\":\"applied\""),
        "the cancel was not applied"
    );
    assert!(
        note_record_of(&world, run, id, 0).is_none(),
        "the cancel recorded the note the turn took: {:?}",
        note_record_of(&world, run, id, 0)
    );

    holding.release();
    let record = note_recorded(&world, run, id, 0);
    assert_eq!(
        record["kind"],
        json!("edit-committed"),
        "the note a turn took was recorded as not delivered: {record}"
    );
    let operation = &record["payload"]["operations"][0];
    assert_eq!(
        [&operation["reached"], &operation["turn"]],
        [&json!("worker"), &json!("interrupted")],
        "{operation}"
    );
    world.until("build to settle", |world| {
        !world.events_of(run, "node-settled").is_empty()
    });
    assert_eq!(
        note_records_of(&world, run, id, 0),
        1,
        "the note has a record beside its delivery"
    );
    assert_eq!(
        rejected_reading(&world, run, RACED_NOTE),
        0,
        "the journal holds a refusal of the note the turn took"
    );
}

/// A binding note to the **supervisor**, sent while the judge's turn is held,
/// interrupts that turn: the double records it aborted and never ending, and the
/// decision is re-taken on a replacement turn that opens on the note — once — and
/// judges against its criterion. That decision completes the work, so the note is
/// recorded `judged-with`, and no later worker turn is handed it.
/// Unix only, like every journey here that interrupts a turn: onejudge opens no
/// out-of-band control for a turn off unix, so on Windows a `live` note reaches
/// its party at the turn's end, which
/// [`a_live_note_to_a_held_worker_turn_with_no_lever_reaches_it_at_its_end`]
/// holds there.
#[cfg(unix)]
#[test]
fn a_note_to_the_supervisor_interrupts_the_held_judge_turn_and_its_replacement_decides_with_it() {
    let world = World::new("note-judge-interrupt");
    let run = "judgeinterrupt";
    world.script("harness.control", "serve");
    held_judge(&world, run, vec![agent("build", &[])]);
    let held = held_judge_prompt(&world);

    world
        .run_with_stdin_on(
            world.agentgraph_cmd(&["reply", run]),
            &envelope(note_op("build", "supervisor", NOTE, Some(CRITERION))),
        )
        .exited(0)
        .out_has("\"state\":\"applied\"");
    world.until("the run to settle", |world| {
        !world.events_of(run, "node-settled").is_empty()
    });

    assert_eq!(
        aborted(&world),
        std::slice::from_ref(&held),
        "the held judge turn was not aborted by the note"
    );
    assert!(
        !ended(&world).contains(&held),
        "the aborted judge turn was recorded as running to its end"
    );
    let replacement = prompts(&world)
        .into_iter()
        .find(|prompt| prompt.contains(REDIRECTED_DECISION))
        .expect("the judge's decision was re-taken on a replacement turn");
    assert_eq!(
        replacement.matches(NOTE).count(),
        1,
        "the replacement judge turn did not open on the note exactly once:\n{replacement}"
    );
    assert!(
        replacement.contains(CRITERION),
        "the replacement judge turn was not handed the note's criterion:\n{replacement}"
    );
    let operation = recorded(&world, run);
    let completed = operation["reached"] == json!("judged-with");
    assert!(
        completed
            || [&operation["reached"], &operation["turn"]]
                == [&json!("supervisor"), &json!("interrupted")],
        "the note is recorded neither as interrupting the judge nor as judged with: {operation}"
    );
    assert!(
        completed,
        "the replacement decision did not complete the work: {operation}"
    );
    assert!(
        worker_turns(&world)
            .iter()
            .all(|prompt| !prompt.contains(NOTE)),
        "a worker turn was handed a note the judge completed the work with"
    );
}

/// Leave this world's held turn with no lever to interrupt it. On Windows that is
/// a harness that serves control, because the lever is missing there whatever the
/// harness offers: onejudge opens no out-of-band control for a turn off unix.
/// Elsewhere it is a harness that offers none.
fn without_a_lever(world: &World) {
    if cfg!(windows) {
        world.script("harness.control", "serve");
    }
}

/// A default `live` note to a held worker turn that nothing can interrupt waits
/// for that turn to end, and reaches the worker then: never answered while the
/// turn is held, never aborting it, recorded with `turn: turn-end` in the journal
/// and in the note's channel outcome, opened on by the worker's next turn exactly
/// once, and judged against by the supervisor. This is what a `live` note does on
/// Windows, where onejudge opens no control for a turn.
#[test]
fn a_live_note_to_a_held_worker_turn_with_no_lever_reaches_it_at_its_end() {
    let world = World::new("note-no-lever");
    let run = "nolever";
    without_a_lever(&world);
    held_conversation(&world, run, vec![agent("build", &[])]);
    let held = held_worker_prompt(&world);

    let before = admitted(&world, run);
    let note = submitted(
        &world,
        run,
        &envelope(note_op("build", "worker", NOTE, Some(CRITERION))),
    );
    world.until("the note to be admitted to the conversation", |world| {
        admitted(world, run) > before
    });
    assert_eq!(receipt(note)["notes"], json!({"build": "queued"}));
    let id = queued_id_of(&world, run, NOTE);
    assert!(
        note_record_of(&world, run, id, 0).is_none(),
        "a live note was taken while the turn it could not interrupt was still held"
    );
    assert!(
        worked(&world).iter().all(|prompt| !prompt.contains(NOTE)),
        "the worker was handed the note before its held turn ended"
    );

    release(&world.fakes, "turn.go");
    release(&world.fakes, "turn.settle");
    note_recorded(&world, run, id, 0);
    world.until("the run to settle", |world| {
        !world.events_of(run, "node-settled").is_empty()
    });
    let operation = recorded(&world, run);
    assert_eq!(
        [&operation["reached"], &operation["turn"]],
        [&json!("worker"), &json!("turn-end")],
        "the note's own record does not say it reached the turn at its end: {operation}"
    );
    assert_eq!(
        result_of(&world, run, id, 0)["outcome"],
        json!("queued"),
        "the note's channel outcome was rewritten once its turn took it"
    );
    assert!(
        aborted(&world).is_empty(),
        "a turn with no lever was aborted"
    );
    assert!(
        ended(&world).contains(&held),
        "the held turn did not run to its end"
    );
    let worker = worker_turns(&world);
    let at = worker
        .iter()
        .position(|prompt| *prompt == held)
        .expect("the held turn's prompt");
    let next = worker
        .get(at + 1)
        .unwrap_or_else(|| panic!("no turn opened after the held one:\n{worker:#?}"));
    assert_eq!(
        next.matches(NOTE).count(),
        1,
        "the worker's next turn did not open on the note exactly once:\n{next}"
    );
    assert!(
        judged(&world)
            .iter()
            .any(|prompt| prompt.contains(CRITERION)),
        "no decision of the supervisor judged against the note's criterion:\n{:#?}",
        judged(&world)
    );
}

/// A note to the supervisor, sent while a judge turn nothing can interrupt is
/// held, waits for that turn to end and reaches the supervisor then: never
/// answered while the turn is held, never aborting it, and taken into a decision
/// that is handed the note and its criterion. It is recorded `judged-with`, or as
/// reaching the supervisor with `turn: turn-end`, and never as having interrupted
/// anything. This is what such a note does on Windows.
#[test]
fn a_live_note_to_a_held_judge_turn_with_no_lever_reaches_the_supervisor_at_its_end() {
    let world = World::new("note-judge-no-lever");
    let run = "judgenolever";
    without_a_lever(&world);
    held_judge(&world, run, vec![agent("build", &[])]);
    let held = held_judge_prompt(&world);

    let before = admitted(&world, run);
    let note = submitted(
        &world,
        run,
        &envelope(note_op("build", "supervisor", NOTE, Some(CRITERION))),
    );
    world.until("the note to be admitted to the conversation", |world| {
        admitted(world, run) > before
    });
    assert_eq!(receipt(note)["notes"], json!({"build": "queued"}));
    let id = queued_id_of(&world, run, NOTE);
    assert!(
        note_record_of(&world, run, id, 0).is_none(),
        "a live note was taken while the judge turn it could not interrupt was still held"
    );

    release(&world.fakes, "judge.go");
    note_recorded(&world, run, id, 0);
    world.until("the run to settle", |world| {
        !world.events_of(run, "node-settled").is_empty()
    });
    assert!(
        aborted(&world).is_empty(),
        "a judge turn with no lever was aborted"
    );
    assert!(
        ended(&world).contains(&held),
        "the held judge turn did not run to its end"
    );
    let operation = recorded(&world, run);
    assert!(
        operation["reached"] == json!("judged-with")
            || [&operation["reached"], &operation["turn"]]
                == [&json!("supervisor"), &json!("turn-end")],
        "the note is recorded neither as judged with nor as reaching the supervisor at its \
         turn's end: {operation}"
    );
    assert!(
        judged(&world)
            .iter()
            .any(|prompt| prompt.contains(NOTE) && prompt.contains(CRITERION)),
        "no decision of the supervisor was handed the note and its criterion:\n{:#?}",
        judged(&world)
    );
}

/// A second note, which `persist: false` refuses where the first is carried.
const UNCARRIED_NOTE: &str = "and stop reading fixtures/v1 as well";

/// A `note` op bounded by `delivery_timeout_seconds`.
fn timed_note(node: &str, text: &str, deliver: &str, persist: bool, seconds: u64) -> Value {
    let mut op = note_op_with(node, text, deliver, persist);
    op["delivery_timeout_seconds"] = json!(seconds);
    op
}

/// The one `note-delivered` the run committed for the note reading `text`, once
/// it has committed one.
fn recorded_note(world: &World, run: &str, text: &str) -> Value {
    world.until(&format!("the note {text:?} to be committed"), |world| {
        world.events_of(run, "edit-committed").iter().any(|event| {
            event["payload"]["command"]["op"] == "note"
                && event["payload"]["operations"][0]["text"] == text
        })
    });
    let committed: Vec<Value> = world
        .events_of(run, "edit-committed")
        .into_iter()
        .filter(|event| event["payload"]["command"]["op"] == "note")
        .map(|event| event["payload"]["operations"][0].clone())
        .filter(|operation| operation["text"] == text)
        .collect();
    let [one] = &committed[..] else {
        panic!(
            "the run committed {} notes reading {text:?}",
            committed.len()
        );
    };
    one.clone()
}

/// The reason the run refused the command whose note reads `text`, once it has.
fn refused_note(world: &World, run: &str, text: &str) -> String {
    world.until(&format!("the note {text:?} to be refused"), |world| {
        world
            .events_of(run, "edit-rejected")
            .iter()
            .any(|event| event["payload"]["command"]["text"] == text)
    });
    let refused: Vec<String> = world
        .events_of(run, "edit-rejected")
        .into_iter()
        .filter(|event| event["payload"]["command"]["text"] == text)
        .filter_map(|event| event["payload"]["reason"].as_str().map(str::to_owned))
        .collect();
    let [one] = &refused[..] else {
        panic!("the run refused {} notes reading {text:?}", refused.len());
    };
    one.clone()
}

/// Start a run of `build` and `keep` in which every worker turn of `build` is held
/// and `keep`'s judge is too, so the run is still being driven after `build`'s
/// dispatch is parked — the shape [`a_note_a_running_turn_took_is_not_carried_to_that_nodes_next_dispatch`]
/// documents — and answer `build`'s held prompt.
fn held_build_beside_a_kept_node(world: &World, run: &str) -> String {
    world.script("turn.hold-each", "Do build.");
    world.script("turn.hold", "hold");
    world.script("judge.hold", "hold");
    world.write_graphs();
    world.write_supervised_node_graph();
    let path = world.plan(
        run,
        &plan_of(run, vec![agent("build", &[]), agent("keep", &[])]),
    );
    let mut launch = world.agentgraph_cmd(&["start", &path, "--detach"]);
    launch.env(CANCEL_GRACE_ENV, "1");
    world.run_on(launch, "start --detach").exited(0);
    // The relayed `turn-started`, not only the fake's recorded prompt: the fake
    // records the prompt before the driver has relayed the turn's address, and a
    // note offered in that window is carried untaken with no reason — the gate's
    // flake, where the deadline journey read back `carried` naming no deadline.
    world.until("build's worker turn to open", |world| {
        !openings_of(world, run, "build").is_empty()
    });
    world.until("build's worker turn to record its prompt", |world| {
        worker_turns(world)
            .iter()
            .any(|prompt| prompt.contains("Do build."))
    });
    worker_turns(world)
        .into_iter()
        .find(|prompt| prompt.contains("Do build."))
        .expect("build's prompt")
}

/// A `turn-end` note with a deadline that the held turn outlasts is withdrawn
/// untaken at the deadline, and `persist` then decides, while that turn is still
/// held: `true` carries it — answered and recorded `carried`, naming the deadline
/// — and `false` refuses it, naming the deadline. Neither ever reaches the held
/// turn, and the node's next dispatch is composed with the carried one under its
/// `## Planner context` and without the refused one.
///
/// Both answers are written while the target turn is still held, which is the
/// half of onepipeline#512 an interrupt cannot close: a note to a turn that will
/// not take it has an outcome, bounded by its deadline, rather than none.
#[test]
fn a_turn_end_note_untaken_by_its_deadline_is_carried_or_refused_while_the_turn_is_held() {
    let world = World::new("note-deadline");
    let run = "deadline";
    let held = held_build_beside_a_kept_node(&world, run);

    world
        .run_with_stdin_on(
            world.agentgraph_cmd(&["reply", run]),
            &envelope(timed_note("build", NOTE, "turn-end", true, 2)),
        )
        .exited(0)
        .out_has("\"state\":\"applied\"");
    let carried = recorded_note(&world, run, NOTE);
    assert_eq!(carried["reached"], json!("carried"), "{carried}");
    assert!(
        carried["reason"]
            .as_str()
            .is_some_and(|reason| reason.contains("delivery_timeout_seconds: 2")),
        "the carried note does not say its deadline passed: {carried}"
    );
    world
        .run_with_stdin_on(
            world.agentgraph_cmd(&["reply", run]),
            &envelope(timed_note("build", UNCARRIED_NOTE, "turn-end", false, 2)),
        )
        .exited(0)
        .out_has("\"notes\":{\"build\":\"queued\"}");
    assert!(
        refused_note(&world, run, UNCARRIED_NOTE).contains("delivery_timeout_seconds: 2"),
        "the refusal does not name the deadline"
    );
    // Both answered, and the turn they were sent to still held.
    assert!(
        !ended(&world).contains(&held) && aborted(&world).is_empty(),
        "the held turn ended before both deadlines were answered"
    );
    assert!(
        worker_turns(&world)
            .iter()
            .all(|prompt| !prompt.contains(NOTE) && !prompt.contains(UNCARRIED_NOTE)),
        "a note whose deadline passed reached the turn it was sent to"
    );

    // Parked and brought back, which is how this node is dispatched again.
    world
        .run_with_stdin_on(
            world.agentgraph_cmd(&["reply", run]),
            &envelope(json!({"op": "cancel", "id": "build", "reason": "re-dispatch it"})),
        )
        .exited(0);
    world.until("the held dispatch to be reaped", |world| {
        world
            .events_of(run, "node-settled")
            .iter()
            .any(|event| event["labels"]["node"] == "build")
    });
    world
        .run_with_stdin_on(
            world.agentgraph_cmd(&["reply", run]),
            &envelope(json!({"op": "requeue", "id": "build"})),
        )
        .exited(0)
        .out_has("\"state\":\"applied\"");
    world.until("build to be dispatched again", |world| {
        dispatches_of(world, run, "build")
            .get(1)
            .is_some_and(|turns| !turns.is_empty())
    });
    let dispatched = dispatches_of(&world, run, "build");
    let task = &dispatched[1][0];
    let context = task
        .split_once("## Planner context")
        .map(|(_, context)| context)
        .unwrap_or_else(|| panic!("the next dispatch has no planner context:\n{task}"));
    assert!(
        context.contains(NOTE) && !task.contains(UNCARRIED_NOTE),
        "the next dispatch is not composed with the carried note alone:\n{task}"
    );
    assert!(
        !ended(&world).contains(&held),
        "the turn the deadline passed in was recorded as running to its end"
    );
    for gate in ["turn.go", "turn.settle", "judge.go"] {
        release(&world.fakes, gate);
    }
}

/// A default `live` note bounded by a deadline, sent to a held worker turn that
/// **cannot** be interrupted, is carried or refused at that deadline while the
/// turn is still held: once where the harness offers no control at all, and once
/// where it does and the redirect is refused, because nothing answers its control
/// socket. In neither is the turn aborted, and once it is released its
/// continuation is never handed either note.
#[test]
fn a_live_note_to_a_turn_that_cannot_be_interrupted_is_carried_or_refused_at_its_deadline() {
    for (name, control) in [
        ("note-deadline-uncontrolled", None),
        ("note-deadline-refused", Some("unreachable")),
    ] {
        let world = World::new(name);
        let run = "livedeadline";
        if let Some(control) = control {
            world.script("harness.control", control);
        }
        held_conversation(&world, run, vec![agent("build", &[])]);
        let held = held_worker_prompt(&world);

        world
            .run_with_stdin_on(
                world.agentgraph_cmd(&["reply", run]),
                &envelope(timed_note("build", NOTE, "live", true, 2)),
            )
            .exited(0)
            .out_has("\"state\":\"applied\"");
        let carried = recorded_note(&world, run, NOTE);
        assert_eq!(carried["reached"], json!("carried"), "{name}: {carried}");
        assert!(
            carried["reason"]
                .as_str()
                .is_some_and(|reason| reason.contains("delivery_timeout_seconds: 2")),
            "{name}: the carried note does not say its deadline passed: {carried}"
        );
        world
            .run_with_stdin_on(
                world.agentgraph_cmd(&["reply", run]),
                &envelope(timed_note("build", UNCARRIED_NOTE, "live", false, 2)),
            )
            .exited(0)
            .out_has("\"notes\":{\"build\":\"queued\"}");
        assert!(
            refused_note(&world, run, UNCARRIED_NOTE).contains("delivery_timeout_seconds: 2"),
            "{name}: the refusal does not name the deadline"
        );
        assert!(
            !ended(&world).contains(&held) && aborted(&world).is_empty(),
            "{name}: the held turn ended, or was aborted, before both deadlines were answered"
        );

        release(&world.fakes, "turn.go");
        release(&world.fakes, "turn.settle");
        world.until("the run to settle", |world| {
            !world.events_of(run, "node-settled").is_empty()
        });
        assert!(
            ended(&world).contains(&held),
            "{name}: the held turn never ended"
        );
        assert!(
            worker_turns(&world)
                .iter()
                .all(|prompt| !prompt.contains(NOTE) && !prompt.contains(UNCARRIED_NOTE)),
            "{name}: the held turn's continuation was handed a note whose deadline passed"
        );
    }
}

/// While a note with a deadline is pending at a held turn, `status` shows that
/// deadline beside the note's `queued` state in its receiver's inbox, and `status
/// --json` carries the same instant on its `inbox` reading's `delivery`; a pending
/// note with no deadline shows none.
#[test]
fn status_shows_a_pending_notes_deadline_beside_its_delivering_state() {
    let world = World::new("note-status-deadline");
    let run = "statusdeadline";
    held_apart(&world, run, vec![agent("build", &[]), agent("lint", &[])]);
    let before = admitted(&world, run);
    let timed = submitted(
        &world,
        run,
        // The largest deadline the field carries: accepted, and still shown as one.
        &envelope(timed_note("build", BUILD_NOTE, "turn-end", true, u64::MAX)),
    );
    let untimed = submitted(
        &world,
        run,
        &envelope(note_op_with("lint", LINT_NOTE, "turn-end", true)),
    );
    world.until("both notes to be admitted", |world| {
        admitted(world, run) >= before + 2
    });
    let timed_id = queued_id_of(&world, run, BUILD_NOTE);
    let untimed_id = queued_id_of(&world, run, LINT_NOTE);
    let line = |status: &str, id: u64| {
        status
            .lines()
            .find(|line| {
                line.trim_start().starts_with("inbox: ")
                    && line.contains(&format!("envelope {id}'s note"))
            })
            .map(str::to_owned)
    };
    world.until("status to name both inboxes", |world| {
        let status = world.run(&["status", run]).stdout;
        line(&status, timed_id).is_some() && line(&status, untimed_id).is_some()
    });
    let status = world.run(&["status", run]);
    status.exited(0);
    let reading = world.run(&["status", run, "--json"]);
    reading.exited(0);
    let reading = reading.json();
    let delivery = |id: u64| {
        reading["inbox"]
            .as_array()
            .and_then(|inbox| {
                inbox
                    .iter()
                    .find(|note| note["envelope"] == json!(id.to_string()))
            })
            .map(|note| note["delivery"].clone())
            .unwrap_or_else(|| {
                panic!("the reading names no queued note of envelope {id}: {reading}")
            })
    };
    assert_eq!(delivery(timed_id)["state"], json!("queued"), "{reading}");
    let deadline = delivery(timed_id)["deadline"]
        .as_str()
        .map(str::to_owned)
        .unwrap_or_else(|| panic!("the timed note's reading carries no deadline: {reading}"));
    assert_eq!(
        deadline, "9999-12-31T23:59:59.999Z",
        "the largest deadline is not held at the latest instant the run can name"
    );
    let timed_line = line(&status.stdout, timed_id).expect("the timed note's line");
    assert!(
        timed_line.contains(" to build (")
            && timed_line.contains(&format!("until its deadline {deadline}")),
        "status does not show the pending note's deadline beside its queued state:\n{}",
        status.stdout
    );
    assert_eq!(
        delivery(untimed_id).get("deadline"),
        None,
        "a pending note with no deadline reads as having one: {reading}"
    );
    let untimed_line = line(&status.stdout, untimed_id).expect("the untimed note's line");
    assert!(
        untimed_line.contains(" to lint (") && !untimed_line.contains("deadline"),
        "status shows a deadline for a note with none:\n{}",
        status.stdout
    );

    for reply in [timed, untimed] {
        assert_eq!(receipt(reply)["state"], json!("applied"));
    }
    release_turn_of(&world, run, "build");
    release_turn_of(&world, run, "lint");
    note_recorded(&world, run, timed_id, 0);
    note_recorded(&world, run, untimed_id, 0);
}

/// A second note carried beside the first, which a withdrawal of the first
/// leaves where it was.
const SECOND_CARRIED: &str = "and keep the fixture loader's public signature";

/// A carried note whose own text holds a blank line — the separator carried
/// notes are joined by — so its withdrawal has to take it out whole.
const MULTILINE_CARRIED: &str =
    "the fixture moved to fixtures/v3\n\nand the loader that reads it moved with it";

/// A third note carried beside the other two, which stays with the second.
const THIRD_CARRIED: &str = "and leave the fixture's old path as a redirect";

/// A fourth carried note, which stays.
const FOURTH_CARRIED: &str = "and keep the loader's error text unchanged";

/// A fifth carried note, withdrawn as the last carried.
const FIFTH_CARRIED: &str = "and drop the deprecation warning after one release";

/// Why the manager takes a note back.
const WITHDRAWN_BECAUSE: &str = "the fixture moved back before anyone read this";

/// A `withdraw-note` op naming note `index` of envelope `id`.
fn withdraw_op(id: u64, index: u32, reason: &str) -> Value {
    json!({"op": "withdraw-note", "envelope": id.to_string(), "index": index, "reason": reason})
}

/// Every `note-withdrawn` the run committed, as its operation.
fn withdrawals(world: &World, run: &str) -> Vec<Value> {
    world
        .events_of(run, "edit-committed")
        .into_iter()
        .filter(|event| event["payload"]["command"]["op"] == "withdraw-note")
        .flat_map(|event| {
            event["payload"]["operations"]
                .as_array()
                .cloned()
                .unwrap_or_default()
        })
        .collect()
}

/// Carried notes withdrawn before their node's next dispatch are composed into
/// none of it — the last of them, one between two others, and the first, whole
/// though its own text holds a blank line — and the notes carried beside them
/// still are, together and in carry order. Each withdrawal commits
/// `note-withdrawn` naming where its note was, and the envelope that sent the note
/// is answered again with it refused, carrying the withdrawal's reason.
/// Withdrawing a note once a dispatch has been composed with it is refused,
/// naming why.
#[test]
fn a_carried_note_withdrawn_before_its_nodes_next_dispatch_is_composed_into_none_of_it() {
    let world = World::new("note-withdraw-carried");
    let run = "withdrawcarried";
    held_conversation(
        &world,
        run,
        vec![agent("build", &[]), agent("later", &["build"])],
    );
    // `later` has no dispatch yet, so each note to it is carried to its first.
    let carried = [
        MULTILINE_CARRIED,
        SECOND_CARRIED,
        THIRD_CARRIED,
        FOURTH_CARRIED,
        FIFTH_CARRIED,
    ];
    for text in carried {
        world
            .run_with_stdin_on(
                world.agentgraph_cmd(&["reply", run]),
                &envelope(note_op("later", "worker", text, None)),
            )
            .exited(0)
            .out_has("\"state\":\"applied\"");
    }
    let first = queued_id_of(&world, run, "fixtures/v3");
    let [second, third, fifth] =
        [SECOND_CARRIED, THIRD_CARRIED, FIFTH_CARRIED].map(|text| queued_id_of(&world, run, text));
    assert_eq!(
        recorded_note(&world, run, MULTILINE_CARRIED)["reached"],
        json!("carried")
    );

    // The last carried, then one between two others, then the first.
    for sent in [fifth, third, first] {
        world
            .run_with_stdin_on(
                world.agentgraph_cmd(&["reply", run]),
                &envelope(withdraw_op(sent, 0, WITHDRAWN_BECAUSE)),
            )
            .exited(0)
            .out_has("\"state\":\"applied\"");
    }
    let recorded = withdrawals(&world, run);
    assert_eq!(recorded.len(), 3, "{recorded:#?}");
    assert_eq!(
        recorded[2],
        json!({
            "kind": "note-withdrawn",
            "node": "later",
            "envelope": first,
            "index": 0,
            "reason": WITHDRAWN_BECAUSE,
            "from": "carried",
            "text": MULTILINE_CARRIED,
        }),
        "the withdrawal was not recorded as the note it took back"
    );
    for sent in [fifth, third, first] {
        let answered_again = outcome_of(&world, run, sent).expect("answered");
        assert_eq!(answered_again["applied"], json!(false), "{answered_again}");
        assert_eq!(answered_again["results"][0]["outcome"], json!("refused"));
        assert!(
            answered_again["results"][0]["reason"]
                .as_str()
                .is_some_and(|reason| reason.contains(WITHDRAWN_BECAUSE)),
            "a withdrawn note's own command does not carry the withdrawal's reason: \
             {answered_again}"
        );
    }
    assert_eq!(
        result_of(&world, run, second, 0)["outcome"],
        json!("applied"),
        "the note carried beside the withdrawn ones was answered again too"
    );

    release(&world.fakes, "turn.go");
    release(&world.fakes, "turn.settle");
    world.until("later to be dispatched", |world| {
        dispatches_of(world, run, "later")
            .first()
            .is_some_and(|turns| !turns.is_empty())
    });
    let task = dispatches_of(&world, run, "later")[0][0].clone();
    // Every carried note but the withdrawn ones, together and in carry order.
    assert_eq!(
        planner_notes(&task),
        format!("{SECOND_CARRIED}\n\n{FOURTH_CARRIED}"),
        "later's planner context is not the two remaining carried notes in carry order:\n{task}"
    );
    assert!(
        MULTILINE_CARRIED
            .split("\n\n")
            .chain([THIRD_CARRIED, FIFTH_CARRIED])
            .all(|withdrawn| !task.contains(withdrawn)),
        "later's dispatch was composed with part of a withdrawn note:\n{task}"
    );

    // Composed into that dispatch now, so there is nothing left to take back.
    world
        .run_with_stdin_on(
            world.agentgraph_cmd(&["reply", run]),
            &envelope(withdraw_op(second, 0, WITHDRAWN_BECAUSE)),
        )
        .exited(REFUSED)
        .err_has("already been composed into a dispatch");
    assert_eq!(withdrawals(&world, run).len(), 3);
    assert_eq!(
        result_of(&world, run, second, 0)["outcome"],
        json!("applied")
    );
    world.until("the run to settle", |world| {
        world.events_of(run, "node-settled").len() >= 2
    });
}

/// A `withdraw-note` is applied while another note to the same node is still
/// waiting on its live conversation — it is held behind no note — and answers
/// again only the withdrawn note of its envelope, leaving the command beside it
/// applied. Every refusal it can earn is journalled, naming why, without touching
/// the note it names: an envelope id that is none, an envelope or a position
/// holding no note, a position holding another op, a note already withdrawn, a
/// note already answered — delivered, or refused by its receiver, whether offered
/// or never offered behind one that was — and a blank reason.
#[test]
fn a_withdrawal_is_applied_beside_a_waiting_note_and_each_refusal_names_why() {
    let world = World::new("note-withdraw-refusals");
    let run = "withdrawrefusals";
    held_conversation(&world, run, vec![agent("build", &[])]);

    // Carried to build's next dispatch by construction — no live attempt — beside
    // an amendment the same envelope applies.
    world
        .run_with_stdin_on(
            world.agentgraph_cmd(&["reply", run]),
            &json!({"version": 2, "commands": [
                note_op_with("build", NOTE, "next", true),
                {"op": "amend", "id": "build", "text": BUILD_RULING},
            ]})
            .to_string(),
        )
        .exited(0)
        .out_has("\"state\":\"applied\"");
    let carried = queued_id_of(&world, run, NOTE);
    // A note refused at its deadline, and the note behind it to the same node,
    // never offered because the one before it refused — both queued, and both
    // recorded refused before the live note below is sent.
    world
        .run_with_stdin_on(
            world.agentgraph_cmd(&["reply", run]),
            &json!({"version": 2, "commands": [
                timed_note("build", UNCARRIED_NOTE, "turn-end", false, 1),
                note_op("build", "worker", NOWHERE_RULING, None),
            ]})
            .to_string(),
        )
        .exited(0)
        .out_has("\"notes\":{\"build\":\"queued\"}");
    let answered_both = queued_id_of(&world, run, UNCARRIED_NOTE);
    for index in [0, 1] {
        note_recorded(&world, run, answered_both, index);
    }
    // And a live one, which waits for the held turn to end.
    let before = admitted(&world, run);
    let live = submitted(
        &world,
        run,
        &envelope(note_op_with("build", SECOND_CARRIED, "turn-end", true)),
    );
    world.until("the live note to be admitted", |world| {
        admitted(world, run) > before
    });
    let waiting = queued_id_of(&world, run, SECOND_CARRIED);

    world
        .run_with_stdin_on(
            world.agentgraph_cmd(&["reply", run]),
            &envelope(withdraw_op(carried, 0, WITHDRAWN_BECAUSE)),
        )
        .exited(0)
        .out_has("\"state\":\"applied\"");
    assert_eq!(withdrawals(&world, run).len(), 1);
    assert!(
        note_record_of(&world, run, waiting, 0).is_none(),
        "the live note was taken before its turn ended"
    );
    let withdrawn = outcome_of(&world, run, carried).expect("answered");
    assert_eq!(
        [
            &withdrawn["results"][0]["outcome"],
            &withdrawn["results"][1]["outcome"],
            &json!(outcomes_for(&world, run, carried))
        ],
        [&json!("refused"), &json!("applied"), &json!(2)],
        "the withdrawn note's envelope was not answered again with that note alone refused: \
         {withdrawn}"
    );

    let refused = |op: Value, why: &str| {
        world
            .run_with_stdin_on(world.agentgraph_cmd(&["reply", run]), &envelope(op))
            .exited(REFUSED)
            .err_has(why);
    };
    refused(
        json!({"op": "withdraw-note", "envelope": "the first one", "index": 0,
               "reason": WITHDRAWN_BECAUSE}),
        "'the first one' is not an envelope id",
    );
    refused(
        withdraw_op(999, 0, WITHDRAWN_BECAUSE),
        "holds no envelope 999",
    );
    refused(
        withdraw_op(carried, 3, WITHDRAWN_BECAUSE),
        "holds no note at index 3",
    );
    refused(
        withdraw_op(carried, 1, WITHDRAWN_BECAUSE),
        "is a 'amend', not a note",
    );
    refused(
        withdraw_op(carried, 0, WITHDRAWN_BECAUSE),
        "already withdrawn",
    );
    refused(withdraw_op(carried, 0, "   "), "`reason` is blank");
    refused(
        withdraw_op(answered_both, 0, WITHDRAWN_BECAUSE),
        "already answered refused",
    );
    refused(
        withdraw_op(answered_both, 1, WITHDRAWN_BECAUSE),
        "already answered refused: refused: not offered",
    );
    let rejected = world
        .events_of(run, "edit-rejected")
        .into_iter()
        .filter(|event| event["payload"]["command"]["op"] == "withdraw-note")
        .count();
    assert_eq!(
        rejected, 8,
        "each refused withdrawal was not journalled once"
    );
    assert_eq!(
        [
            &result_of(&world, run, answered_both, 0)["outcome"],
            &result_of(&world, run, answered_both, 1)["outcome"],
            &json!(outcomes_for(&world, run, answered_both))
        ],
        [&json!("queued"), &json!("queued"), &json!(1)],
        "a refused withdrawal changed the outcome of the notes it named"
    );
    assert_eq!(
        withdrawals(&world, run).len(),
        1,
        "a refused withdrawal committed a withdrawal"
    );
    assert_eq!(
        outcome_of(&world, run, carried).expect("answered"),
        withdrawn,
        "a refused withdrawal changed the outcome of the note it named"
    );
    assert!(
        note_record_of(&world, run, waiting, 0).is_none(),
        "a refused withdrawal answered the live note it named"
    );

    release(&world.fakes, "turn.go");
    release(&world.fakes, "turn.settle");
    assert!(answered(live).contains("\"state\":\"applied\""));
    note_recorded(&world, run, waiting, 0);
    assert_eq!(
        recorded_note(&world, run, SECOND_CARRIED)["turn"],
        json!("turn-end"),
        "the live note no withdrawal named was not delivered as it would have been"
    );
    // Answered now, so a withdrawal names what became of it.
    refused(
        withdraw_op(waiting, 0, WITHDRAWN_BECAUSE),
        "already answered `worker` (turn: turn-end)",
    );
    assert_eq!(withdrawals(&world, run).len(), 1);
    world.until("the run to settle", |world| {
        !world.events_of(run, "node-settled").is_empty()
    });
}

/// A live note withdrawn while a held worker turn keeps it untaken.
const LIVE_WITHDRAWN: &str = "and rename the loader before anyone imports it";

/// A second live note to the same node, behind the first in its own envelope.
const QUEUED_WITHDRAWN: &str = "and drop the loader's legacy alias";

/// A third, in an envelope held behind the first's.
const HELD_WITHDRAWN: &str = "and move the loader's tests beside it";

/// Every `note-withdrawn` the run's members published — the conversation's own
/// account of a note taken back from its inbox — naming why.
fn taken_back_by_members(world: &World, run: &str) -> Vec<Value> {
    world
        .events_of(run, "note-withdrawn")
        .into_iter()
        .map(|event| event["payload"]["reason"].clone())
        .collect()
}

/// Every command of the run's `edit-rejected` records whose text is `text`.
fn rejected_reading(world: &World, run: &str, text: &str) -> usize {
    world
        .events_of(run, "edit-rejected")
        .into_iter()
        .filter(|event| event["payload"]["command"]["text"] == text)
        .count()
}

/// A `turn-end` note waiting on a held worker turn is withdrawn while it waits:
/// the `withdraw-note` is applied at once and commits `note-withdrawn` from
/// `live`; the member takes the note out of its inbox; and once both the
/// withdrawal and the delivery that was waiting on the note have answered, the
/// run holds exactly one withdrawal of it and no other record — no delivery and
/// no refusal. The note's own envelope, answered as the note was queued, is
/// answered again by the withdrawal with that note refused, carrying the
/// withdrawal's reason. Released, the held turn ends and the conversation goes
/// on, and the note reaches no turn of it, nor — though it persists — any later
/// dispatch.
#[test]
fn a_live_note_withdrawn_while_its_turn_is_held_reaches_no_turn() {
    let world = World::new("note-withdraw-live");
    let run = "withdrawlive";
    held_conversation(&world, run, vec![agent("build", &[])]);

    let before = admitted(&world, run);
    let note = submitted(
        &world,
        run,
        &envelope(note_op_with("build", LIVE_WITHDRAWN, "turn-end", true)),
    );
    world.until("the live note to be admitted", |world| {
        admitted(world, run) > before
    });
    let sent = queued_id_of(&world, run, LIVE_WITHDRAWN);

    world
        .run_with_stdin_on(
            world.agentgraph_cmd(&["reply", run]),
            &envelope(withdraw_op(sent, 0, WITHDRAWN_BECAUSE)),
        )
        .exited(0)
        .out_has("\"state\":\"applied\"");
    assert_eq!(
        withdrawals(&world, run),
        [json!({
            "kind": "note-withdrawn",
            "node": "build",
            "envelope": sent,
            "index": 0,
            "reason": WITHDRAWN_BECAUSE,
            "from": "live",
            "text": LIVE_WITHDRAWN,
        })],
        "the withdrawal was not recorded as the live note it took back"
    );

    // The note's envelope was answered as it was queued, and the withdrawal
    // answered it again, with the turn still held.
    assert_eq!(receipt(note)["notes"], json!({"build": "queued"}));
    let outcome = outcome_of(&world, run, sent).expect("answered");
    assert_eq!(
        [
            &outcome["applied"],
            &outcome["results"][0]["outcome"],
            &json!(outcomes_for(&world, run, sent))
        ],
        [&json!(false), &json!("refused"), &json!(2)],
        "{outcome}"
    );
    assert!(
        outcome["results"][0]["reason"]
            .as_str()
            .is_some_and(|reason| reason.contains(WITHDRAWN_BECAUSE)),
        "the withdrawn note's own command does not carry the withdrawal's reason: {outcome}"
    );
    world.until("the member to take the note out of its inbox", |world| {
        awaiting_an_answer(world, run) == 0
    });
    assert_eq!(
        taken_back_by_members(&world, run),
        [json!("withdrawn")],
        "the member did not take the note back once, as withdrawn"
    );
    assert_eq!(withdrawals(&world, run).len(), 1);
    assert_eq!(rejected_reading(&world, run, LIVE_WITHDRAWN), 0);
    assert!(
        world
            .events_of(run, "edit-committed")
            .iter()
            .all(|event| event["payload"]["command"]["text"] != LIVE_WITHDRAWN),
        "the withdrawn note was also recorded as delivered"
    );

    release(&world.fakes, "turn.go");
    release(&world.fakes, "turn.settle");
    world.until("the run to settle", |world| {
        !world.events_of(run, "node-settled").is_empty()
    });
    assert!(
        worker_turns(&world).len() >= 2,
        "the conversation did not go on past the held turn"
    );
    assert!(
        prompts(&world)
            .iter()
            .all(|prompt| !prompt.contains(LIVE_WITHDRAWN)),
        "the withdrawn note was presented to a turn"
    );
    assert!(
        dispatches_of(&world, run, "build")
            .iter()
            .flatten()
            .all(|task| !task.contains(LIVE_WITHDRAWN)),
        "the withdrawn note was composed into a dispatch"
    );
    assert_eq!(withdrawals(&world, run).len(), 1);
}

/// Two live notes behind the one a held turn keeps waiting — the second note of
/// that note's own envelope, queued on its delivery, and the note of a second
/// envelope, queued behind the first — are each withdrawn while the first is
/// still outstanding: each `withdraw-note` is applied and journalled without
/// waiting for the first note's answer. Once the turn is released the first note
/// reaches it and is recorded; neither withdrawn note is ever offered to the
/// conversation or presented to a turn, and neither is recorded as anything but
/// its withdrawal. Each envelope, answered as its notes were queued, is answered
/// again with its withdrawn note refused, carrying the withdrawal's reason.
#[test]
fn live_notes_behind_an_outstanding_one_are_withdrawn_without_waiting_for_it() {
    let world = World::new("note-withdraw-behind");
    let run = "withdrawbehind";
    held_conversation(&world, run, vec![agent("build", &[])]);

    let before = admitted(&world, run);
    let first = submitted(
        &world,
        run,
        &json!({"version": 2, "commands": [
            note_op_with("build", NOTE, "turn-end", true),
            note_op_with("build", QUEUED_WITHDRAWN, "turn-end", true),
        ]})
        .to_string(),
    );
    world.until("the first note to be admitted", |world| {
        admitted(world, run) > before
    });
    assert_eq!(receipt(first)["notes"], json!({"build": "queued"}));
    let both = queued_id_of(&world, run, NOTE);
    let behind = submitted(
        &world,
        run,
        &envelope(note_op_with("build", HELD_WITHDRAWN, "turn-end", true)),
    );
    assert_eq!(receipt(behind)["notes"], json!({"build": "queued"}));
    let behind_id = queued_id_of(&world, run, HELD_WITHDRAWN);

    for (sent, index) in [(both, 1), (behind_id, 0)] {
        world
            .run_with_stdin_on(
                world.agentgraph_cmd(&["reply", run]),
                &envelope(withdraw_op(sent, index, WITHDRAWN_BECAUSE)),
            )
            .exited(0)
            .out_has("\"state\":\"applied\"");
    }
    let recorded = withdrawals(&world, run);
    assert_eq!(
        recorded
            .iter()
            .map(|withdrawn| [
                &withdrawn["envelope"],
                &withdrawn["index"],
                &withdrawn["from"]
            ])
            .collect::<Vec<_>>(),
        [
            [&json!(both), &json!(1), &json!("live")],
            [&json!(behind_id), &json!(0), &json!("live")]
        ],
        "{recorded:#?}"
    );
    assert!(
        note_record_of(&world, run, both, 0).is_none(),
        "the first note was taken before its turn ended"
    );
    assert_eq!(admitted(&world, run), before + 1);

    release(&world.fakes, "turn.go");
    release(&world.fakes, "turn.settle");
    note_recorded(&world, run, both, 0);
    assert_eq!(
        recorded_note(&world, run, NOTE)["turn"],
        json!("turn-end"),
        "the first note did not reach its turn's end"
    );
    let outcome = outcome_of(&world, run, both).expect("answered");
    assert_eq!(
        [
            &outcome["results"][0]["outcome"],
            &outcome["results"][1]["outcome"]
        ],
        [&json!("queued"), &json!("refused")],
        "{outcome}"
    );
    world.until("the run to settle", |world| {
        !world.events_of(run, "node-settled").is_empty()
    });
    for (sent, index, text) in [(both, 1, QUEUED_WITHDRAWN), (behind_id, 0, HELD_WITHDRAWN)] {
        let result = result_of(&world, run, sent, index);
        assert_eq!(result["outcome"], json!("refused"), "{result}");
        assert!(
            result["reason"]
                .as_str()
                .is_some_and(|reason| reason.contains(WITHDRAWN_BECAUSE)),
            "{text:?} was not refused carrying the withdrawal's reason: {result}"
        );
        assert_eq!(
            outcomes_for(&world, run, sent),
            2,
            "{text:?}'s envelope was not answered as it was queued and once more by its \
             withdrawal"
        );
        assert_eq!(rejected_reading(&world, run, text), 0, "{text:?}");
        assert!(
            world
                .events_of(run, "edit-committed")
                .iter()
                .all(|event| event["payload"]["command"]["text"] != text),
            "{text:?} was recorded as delivered"
        );
        assert!(
            prompts(&world).iter().all(|prompt| !prompt.contains(text)),
            "{text:?} was presented to a turn"
        );
    }
    assert_eq!(
        admitted(&world, run),
        before + 1,
        "a withdrawn note was offered to the conversation"
    );
    assert_eq!(withdrawals(&world, run).len(), 2);
}

/// A `cancel` of a node whose `turn-end` note is still untaken in its held
/// conversation's inbox takes the note back from that conversation as well as
/// answering it: the note is refused naming the cancel, the member takes it out
/// of its inbox, and no turn is ever presented with it. A note queued behind it
/// in its envelope and a note in an envelope queued behind it, each withdrawn
/// before the cancel, are answered as withdrawn rather than preempted — refused
/// carrying the withdrawal's reason, and journalled by nothing but it.
#[test]
fn a_cancel_takes_back_the_untaken_live_note_to_its_node() {
    let world = World::new("note-cancel-withdraws");
    let run = "cancelwithdraws";
    held_cancellable_conversation(&world, run, vec![agent("build", &[])]);

    let note = submitted(
        &world,
        run,
        &json!({"version": 2, "commands": [
            note_op_with("build", PREEMPTED_NOTE, "turn-end", true),
            note_op_with("build", QUEUED_WITHDRAWN, "turn-end", true),
        ]})
        .to_string(),
    );
    world.until("the note to wait in build's inbox", |world| {
        awaiting_an_answer(world, run) == 1
    });
    let sent = queued_id_of(&world, run, PREEMPTED_NOTE);
    let held = submitted(
        &world,
        run,
        &envelope(note_op_with("build", HELD_WITHDRAWN, "turn-end", true)),
    );
    let queue = world.run_file(run, "channel/commands.jsonl");
    world.until("the held note to be queued", |_| {
        std::fs::read_to_string(&queue).is_ok_and(|queued| queued.contains(HELD_WITHDRAWN))
    });
    let held_id = queued_id_of(&world, run, HELD_WITHDRAWN);
    for (envelope_id, index) in [(sent, 1), (held_id, 0)] {
        world
            .run_with_stdin_on(
                world.agentgraph_cmd(&["reply", run]),
                &envelope(withdraw_op(envelope_id, index, WITHDRAWN_BECAUSE)),
            )
            .exited(0)
            .out_has("\"state\":\"applied\"");
    }
    let cancel = submitted(
        &world,
        run,
        &envelope(json!({"op": "cancel", "id": "build", "reason": "wedged in a tool call"})),
    );
    assert!(
        answered(cancel).contains("\"state\":\"applied\""),
        "the cancel was not applied"
    );
    let cancel_id = queued_id_of(&world, run, "wedged in a tool call");
    for reply in [note, held] {
        assert_eq!(receipt(reply)["notes"], json!({"build": "queued"}));
    }
    note_recorded(&world, run, sent, 0);
    assert_preempted(&world, run, sent, cancel_id, PREEMPTED_NOTE);
    for (envelope_id, index, text) in [(sent, 1, QUEUED_WITHDRAWN), (held_id, 0, HELD_WITHDRAWN)] {
        let result = result_of(&world, run, envelope_id, index);
        assert_eq!(result["outcome"], json!("refused"), "{result}");
        assert!(
            result["reason"]
                .as_str()
                .is_some_and(|reason| reason.contains(WITHDRAWN_BECAUSE)),
            "{text:?} was answered as something other than its withdrawal: {result}"
        );
        assert_eq!(
            outcomes_for(&world, run, envelope_id),
            2,
            "{text:?}'s envelope was not answered as it was queued and again by its withdrawal"
        );
        assert_eq!(rejected_reading(&world, run, text), 0, "{text:?}");
    }
    world.until("the member to take the note out of its inbox", |world| {
        awaiting_an_answer(world, run) == 0
    });
    assert_eq!(taken_back_by_members(&world, run), [json!("withdrawn")]);
    world.until("build to settle", |world| {
        !world.events_of(run, "node-settled").is_empty()
    });
    for text in [PREEMPTED_NOTE, QUEUED_WITHDRAWN, HELD_WITHDRAWN] {
        assert!(
            prompts(&world).iter().all(|prompt| !prompt.contains(text)),
            "{text:?} was presented to a turn"
        );
    }
    assert_eq!(
        withdrawals(&world, run).len(),
        2,
        "a cancel's preemption was recorded as a withdraw-note"
    );
}

/// A note its delivery already answered without a turn taking it, while the
/// rest of its envelope is still being delivered, is refused by a `withdraw-note`
/// naming that disposition, and nothing is committed: one refused at its deadline
/// on a receiver that has answered, whose refusal is its own record, while another
/// receiver is still outstanding; and one carried at its deadline, while the note
/// queued behind it to the same node keeps that receiver outstanding. Once that
/// receiver answers, the carried note is on the record, and withdrawing it as
/// carried is applied.
#[test]
fn a_note_its_delivery_answered_untaken_is_refused_while_its_envelope_is_outstanding() {
    let world = World::new("note-withdraw-answered");
    let run = "withdrawanswered";
    held_apart(&world, run, vec![agent("build", &[]), agent("lint", &[])]);

    let before = admitted(&world, run);
    let envelope_of_three = submitted(
        &world,
        run,
        &json!({"version": 2, "commands": [
            timed_note("build", THIRD_CARRIED, "turn-end", true, 1),
            note_op_with("build", NOTE, "turn-end", true),
            timed_note("lint", UNCARRIED_NOTE, "turn-end", false, 1),
        ]})
        .to_string(),
    );
    world.until(
        "both timed notes to expire and the note behind them to wait",
        |world| {
            admitted(world, run) == before + 3
                && awaiting_an_answer(world, run) == 1
                && rejected_reading(world, run, UNCARRIED_NOTE) == 1
        },
    );
    let sent = queued_id_of(&world, run, NOTE);
    let refused = |index: u32, why: &str| {
        world
            .run_with_stdin_on(
                world.agentgraph_cmd(&["reply", run]),
                &envelope(withdraw_op(sent, index, WITHDRAWN_BECAUSE)),
            )
            .exited(REFUSED)
            .err_has(why);
    };
    note_recorded(&world, run, sent, 2);
    refused(2, "already answered refused");
    refused(0, "already answered `carried` by its delivery");
    assert_eq!(withdrawals(&world, run).len(), 0);
    assert_eq!(
        world
            .events_of(run, "edit-rejected")
            .iter()
            .filter(|event| event["payload"]["command"]["op"] == "withdraw-note")
            .count(),
        2
    );
    assert!(note_record_of(&world, run, sent, 0).is_none());
    assert_eq!(receipt(envelope_of_three)["state"], json!("applied"));

    release_turn_of(&world, run, "build");
    note_recorded(&world, run, sent, 0);
    assert_eq!(
        recorded_note(&world, run, THIRD_CARRIED)["reached"],
        json!("carried")
    );
    world
        .run_with_stdin_on(
            world.agentgraph_cmd(&["reply", run]),
            &envelope(withdraw_op(sent, 0, WITHDRAWN_BECAUSE)),
        )
        .exited(0)
        .out_has("\"state\":\"applied\"");
    assert_eq!(
        withdrawals(&world, run)
            .iter()
            .map(|withdrawn| withdrawn["from"].clone())
            .collect::<Vec<_>>(),
        [json!("carried")]
    );
    release_turn_of(&world, run, "lint");
    world.until("the run to settle", |world| {
        world.events_of(run, "node-settled").len() >= 2
    });
}

/// A live note taken back by a `withdraw-note` stays withdrawn — recorded once,
/// carrying the supplied reason — when a later command of the same envelope
/// refuses as it is delivered. Here that later command is a second
/// `withdraw-note`, naming a note its delivery already answered `carried` but
/// has not recorded yet, so it refuses only once it is applied. The envelope is
/// answered applied in part: the withdrawal that took its note back `applied`,
/// the other refused naming why, and an amend beside them `validated`, having had
/// no effect. The withdrawn note is answered refused carrying the reason,
/// journalled by nothing but its withdrawal, and presented to no turn.
#[test]
fn a_live_withdrawal_stays_recorded_when_a_later_command_of_its_envelope_refuses() {
    let world = World::new("note-withdraw-beside-refused");
    let run = "withdrawbesiderefused";
    held_conversation(
        &world,
        run,
        vec![agent("build", &[]), agent("later", &["build"])],
    );

    let before = admitted(&world, run);
    let notes = submitted(
        &world,
        run,
        &json!({"version": 2, "commands": [
            timed_note("build", THIRD_CARRIED, "turn-end", true, 1),
            note_op_with("build", LIVE_WITHDRAWN, "turn-end", true),
        ]})
        .to_string(),
    );
    world.until(
        "the timed note to expire and the note behind it to wait",
        |world| admitted(world, run) == before + 2 && awaiting_an_answer(world, run) == 1,
    );
    let sent = queued_id_of(&world, run, LIVE_WITHDRAWN);

    world
        .run_with_stdin_on(
            world.agentgraph_cmd(&["reply", run]),
            &withdrawing_beside_a_refusal(sent).to_string(),
        )
        .exited(REFUSED);
    assert_eq!(
        withdrawals(&world, run),
        [json!({
            "kind": "note-withdrawn",
            "node": "build",
            "envelope": sent,
            "index": 1,
            "reason": WITHDRAWN_BECAUSE,
            "from": "live",
            "text": LIVE_WITHDRAWN,
        })],
        "the withdrawal that took its note back was not recorded once"
    );
    let withdrawing = queued_id_of(&world, run, "withdraw-note");
    assert_answered_in_part(&world, run, withdrawing);

    release(&world.fakes, "turn.go");
    release(&world.fakes, "turn.settle");
    assert_eq!(receipt(notes)["notes"], json!({"build": "queued"}));
    note_recorded(&world, run, sent, 0);
    let result = result_of(&world, run, sent, 1);
    assert_eq!(result["outcome"], json!("refused"), "{result}");
    assert!(
        result["reason"]
            .as_str()
            .is_some_and(|reason| reason.contains(WITHDRAWN_BECAUSE)),
        "the withdrawn note's command lost the withdrawal's reason: {result}"
    );
    assert_eq!(
        outcomes_for(&world, run, sent),
        2,
        "the note's envelope was not answered as it was queued and again by its withdrawal"
    );
    assert_eq!(rejected_reading(&world, run, LIVE_WITHDRAWN), 0);
    world.until("the run to settle", |world| {
        !world.events_of(run, "node-settled").is_empty()
    });
    assert!(prompts(&world)
        .iter()
        .all(|prompt| !prompt.contains(LIVE_WITHDRAWN)));
    assert_eq!(withdrawals(&world, run).len(), 1);
}

/// An envelope whose notes are queued behind an earlier note to the same node,
/// carrying a note withdrawn while it waited beside another live note, is
/// offered once the earlier note is answered: the withdrawn note is offered to
/// nobody and answered refused carrying the withdrawal's reason, journalled by
/// nothing but its withdrawal, while the note beside it is offered to the next
/// held turn and recorded at that turn's end.
///
/// Every step waits on a state it has observed the run reach — the withdrawal
/// committed, the earlier note recorded, the later one admitted — and every turn
/// is held until the journey releases it, so a slower host lengthens the journey
/// rather than failing it. A deadline used to release the queue instead, and it
/// raced the withdrawal on a loaded host.
#[test]
fn a_held_envelope_hands_its_live_note_beside_the_one_withdrawn_while_it_waited() {
    let world = World::new("note-withdraw-held-beside");
    let run = "withdrawheldbeside";
    // Every worker turn holds, and consumes its gates as it ends, so the turn the
    // first note opens is held for the queued envelope's note exactly as the
    // first was.
    world.script("turn.hold-each", "");
    held_conversation(&world, run, vec![agent("build", &[])]);
    let before = admitted(&world, run);
    let first = submitted(
        &world,
        run,
        &envelope(note_op_with("build", NOTE, "turn-end", true)),
    );
    world.until("the first note to be admitted", |world| {
        admitted(world, run) > before
    });
    assert_eq!(receipt(first)["notes"], json!({"build": "queued"}));
    let first_id = queued_id_of(&world, run, NOTE);
    let held = submitted(
        &world,
        run,
        &json!({"version": 2, "commands": [
            note_op_with("build", HELD_WITHDRAWN, "turn-end", true),
            note_op_with("build", SECOND_CARRIED, "turn-end", true),
        ]})
        .to_string(),
    );
    assert_eq!(receipt(held)["notes"], json!({"build": "queued"}));
    let held_id = queued_id_of(&world, run, HELD_WITHDRAWN);
    world
        .run_with_stdin_on(
            world.agentgraph_cmd(&["reply", run]),
            &envelope(withdraw_op(held_id, 0, WITHDRAWN_BECAUSE)),
        )
        .exited(0)
        .out_has("\"state\":\"applied\"");
    assert_eq!(withdrawals(&world, run).len(), 1);
    assert_eq!(
        admitted(&world, run),
        before + 1,
        "a note queued behind the first was offered while the first was"
    );

    // The first note is taken as its turn ends, which starts the queued
    // envelope's delivery: its withdrawn note is offered to nobody, and the note
    // beside it waits on the turn the first note opened, held too.
    release(&world.fakes, "turn.go");
    release(&world.fakes, "turn.settle");
    assert_eq!(
        note_recorded(&world, run, first_id, 0)["kind"],
        json!("edit-committed")
    );
    world.until(
        "the note beside the withdrawn one to be admitted",
        |world| admitted(world, run) == before + 2 && awaiting_an_answer(world, run) == 1,
    );
    std::fs::remove_file(world.fakes.join("turn.hold")).expect("the hold is lifted");
    release(&world.fakes, "turn.go");
    release(&world.fakes, "turn.settle");
    note_recorded(&world, run, held_id, 1);
    let outcome = outcome_of(&world, run, held_id).expect("answered");
    assert_eq!(
        [
            &outcome["results"][0]["outcome"],
            &outcome["results"][1]["outcome"]
        ],
        [&json!("refused"), &json!("queued")],
        "{outcome}"
    );
    assert!(
        outcome["results"][0]["reason"]
            .as_str()
            .is_some_and(|reason| reason.contains(WITHDRAWN_BECAUSE)),
        "{outcome}"
    );
    assert_eq!(
        outcomes_for(&world, run, held_id),
        2,
        "the envelope was not answered as it was queued and again by the withdrawal"
    );
    assert_eq!(rejected_reading(&world, run, HELD_WITHDRAWN), 0);
    assert_eq!(
        recorded_note(&world, run, SECOND_CARRIED)["turn"],
        json!("turn-end"),
        "the note beside the withdrawn one did not reach the held turn's end"
    );
    assert_eq!(
        admitted(&world, run),
        before + 2,
        "the withdrawn note was offered to the conversation"
    );
    world.until("the run to settle", |world| {
        !world.events_of(run, "node-settled").is_empty()
    });
    assert!(prompts(&world)
        .iter()
        .all(|prompt| !prompt.contains(HELD_WITHDRAWN)));
    assert_eq!(withdrawals(&world, run).len(), 1);
}

/// In one receiver's lane of four notes — a timed note carried at its deadline,
/// a note withdrawn while it was queued behind that one, a second timed note
/// carried at its deadline, and a note still waiting on the held turn — each
/// note's answer is its own, whichever note before it was withdrawn: a
/// withdrawal of the second carried note names it `carried`, and a cancel of
/// the node leaves the four recorded as carried, withdrawn, carried, and
/// preempted, each by its own record.
#[test]
fn a_lane_answers_each_note_by_its_own_position_past_a_withdrawn_one() {
    let world = World::new("note-withdraw-lane-positions");
    let run = "withdrawlanepositions";
    held_cancellable_conversation(&world, run, vec![agent("build", &[])]);
    let before = admitted(&world, run);
    let lane = submitted(
        &world,
        run,
        &json!({"version": 2, "commands": [
            timed_note("build", THIRD_CARRIED, "turn-end", true, 3),
            note_op_with("build", QUEUED_WITHDRAWN, "turn-end", true),
            timed_note("build", FOURTH_CARRIED, "turn-end", true, 1),
            note_op_with("build", NOTE, "turn-end", true),
        ]})
        .to_string(),
    );
    world.until("the first timed note to be admitted", |world| {
        admitted(world, run) > before
    });
    let sent = queued_id_of(&world, run, NOTE);
    world
        .run_with_stdin_on(
            world.agentgraph_cmd(&["reply", run]),
            &envelope(withdraw_op(sent, 1, WITHDRAWN_BECAUSE)),
        )
        .exited(0)
        .out_has("\"state\":\"applied\"");
    world.until(
        "both timed notes to be carried and the last note to wait",
        |world| admitted(world, run) == before + 3 && awaiting_an_answer(world, run) == 1,
    );
    world
        .run_with_stdin_on(
            world.agentgraph_cmd(&["reply", run]),
            &envelope(withdraw_op(sent, 2, WITHDRAWN_BECAUSE)),
        )
        .exited(REFUSED)
        .err_has("already answered `carried` by its delivery");

    let cancel = submitted(
        &world,
        run,
        &envelope(json!({"op": "cancel", "id": "build", "reason": "wedged in a tool call"})),
    );
    assert!(answered(cancel).contains("\"state\":\"applied\""));
    let cancel_id = queued_id_of(&world, run, "wedged in a tool call");
    assert_eq!(receipt(lane)["notes"], json!({"build": "queued"}));
    let preempted = note_recorded(&world, run, sent, 3);
    assert_eq!(preempted["kind"], json!("edit-rejected"), "{preempted}");
    assert!(
        preempted["payload"]["reason"]
            .as_str()
            .is_some_and(|reason| reason.contains(&format!("envelope {cancel_id}"))),
        "{preempted}"
    );
    let outcome = outcome_of(&world, run, sent).expect("answered");
    assert_eq!(
        (0..4)
            .map(|index| outcome["results"][index]["outcome"].clone())
            .collect::<Vec<_>>(),
        [
            json!("queued"),
            json!("refused"),
            json!("queued"),
            json!("queued")
        ],
        "{outcome}"
    );
    assert!(
        outcome["results"][1]["reason"]
            .as_str()
            .is_some_and(|reason| reason.contains(WITHDRAWN_BECAUSE)),
        "{outcome}"
    );
    for text in [THIRD_CARRIED, FOURTH_CARRIED] {
        assert_eq!(
            recorded_note(&world, run, text)["reached"],
            json!("carried"),
            "{text:?} was not recorded as its own carry"
        );
    }
    assert_eq!(rejected_reading(&world, run, QUEUED_WITHDRAWN), 0);
    assert!(
        world
            .events_of(run, "edit-committed")
            .iter()
            .all(|event| event["payload"]["command"]["text"] != QUEUED_WITHDRAWN),
        "the withdrawn note was recorded as delivered"
    );
    assert_eq!(rejected_reading(&world, run, NOTE), 1);
    assert_eq!(withdrawals(&world, run).len(), 1);
}

/// One envelope withdrawing note 1 of envelope `sent` — offered, untaken — then
/// note 0, which its delivery already answered `carried`, beside an amend.
fn withdrawing_beside_a_refusal(sent: u64) -> Value {
    json!({"version": 2, "commands": [
        withdraw_op(sent, 1, WITHDRAWN_BECAUSE),
        withdraw_op(sent, 0, WITHDRAWN_BECAUSE),
        {"op": "amend", "id": "later", "text": LATER_RULING},
    ]})
}

/// What [`withdrawing_beside_a_refusal`]'s amend asks of `later`, which no note
/// waits on, so the envelope is held behind nothing.
const LATER_RULING: &str = "later: read the fixture from fixtures/v3";

/// Assert [`withdrawing_beside_a_refusal`]'s envelope `id` was answered once,
/// applied in part: the withdrawal `applied`, the refused one naming its note's
/// disposition, and the amend `validated` with no effect.
fn assert_answered_in_part(world: &World, run: &str, id: u64) {
    assert_eq!(outcomes_for(world, run, id), 1);
    let answer = outcome_of(world, run, id).expect("answered");
    assert_eq!(
        [
            &answer["applied"],
            &answer["results"][0]["outcome"],
            &answer["results"][1]["outcome"],
            &answer["results"][2]["outcome"]
        ],
        [
            &json!(false),
            &json!("applied"),
            &json!("refused"),
            &json!("validated")
        ],
        "{answer}"
    );
    assert!(
        answer["reason"]
            .as_str()
            .is_some_and(|reason| reason.starts_with("applied in part:")),
        "{answer}"
    );
    assert!(
        answer["results"][1]["reason"]
            .as_str()
            .is_some_and(|reason| reason.contains("`carried`")),
        "{answer}"
    );
    assert!(
        answer["results"][2]["reason"]
            .as_str()
            .is_some_and(|reason| reason.contains("had no effect")),
        "{answer}"
    );
    assert!(
        world
            .events_of(run, "edit-committed")
            .iter()
            .all(|event| event["payload"]["command"]["text"] != LATER_RULING),
        "the amend beside the refusal was applied"
    );
}

/// A driver that dies after committing a live withdrawal its envelope keeps
/// beside a refusal, before answering that envelope, leaves the driver that
/// takes the run over to answer it from what it wrote down: applied in part,
/// once, with the withdrawal committed exactly once and the withdrawn note
/// answered refused carrying its reason. The driver is held between the two by
/// the debug build's own crash seam, and ended there.
#[cfg(unix)]
#[test]
fn a_kept_withdrawal_its_driver_died_before_answering_is_answered_in_part_by_the_next() {
    kept_withdrawal_whose_driver_died_at("after-note-withdrawn", 1);
}

/// [`a_kept_withdrawal_its_driver_died_before_answering_is_answered_in_part_by_the_next`],
/// with the driver dying earlier: once the refusal beside the withdrawal is
/// journalled and before the withdrawal is. The next driver commits that
/// withdrawal from what was written down — once — and answers the envelope the
/// same way.
#[cfg(unix)]
#[test]
fn a_kept_withdrawal_its_driver_died_before_committing_is_committed_once_by_the_next() {
    kept_withdrawal_whose_driver_died_at("after-edit-rejected", 0);
}

/// Drive a live withdrawal kept beside a refusal into a driver held at crash
/// seam `at`, with `withdrawn_by_then` withdrawals journalled there; end that
/// driver, adopt the run, and assert what the next driver answers.
#[cfg(unix)]
fn kept_withdrawal_whose_driver_died_at(at: &str, withdrawn_by_then: usize) {
    let world = World::new(&format!("note-withdraw-kept-{at}"));
    let run = "withdrawkeptdied";
    let seam = world.root.join("withdraw-seam");
    std::fs::create_dir_all(&seam).expect("the seam's directory");
    std::fs::write(seam.join(at), "").expect("the seam is armed");
    world.script(
        "judge.asks-again",
        "Run the check again and report what it said.",
    );
    world.script("turn.hold", "hold");
    world.write_graphs();
    world.write_supervised_node_graph();
    let path = world.plan(
        run,
        &plan_of(run, vec![agent("build", &[]), agent("later", &["build"])]),
    );
    let mut start = world.agentgraph_cmd(&["start", &path, "--detach"]);
    start.env("ONEPIPELINE_REVIEW_FAILPOINT", &seam);
    world.run_on(start, "start --detach").exited(0);
    world.until("build's worker turn to open", |world| {
        !openings_of(world, run, "build").is_empty()
    });

    let before = admitted(&world, run);
    let notes = submitted(
        &world,
        run,
        &json!({"version": 2, "commands": [
            timed_note("build", THIRD_CARRIED, "turn-end", true, 1),
            note_op_with("build", LIVE_WITHDRAWN, "turn-end", true),
        ]})
        .to_string(),
    );
    world.until(
        "the timed note to expire and the note behind it to wait",
        |world| admitted(world, run) == before + 2 && awaiting_an_answer(world, run) == 1,
    );
    let sent = queued_id_of(&world, run, LIVE_WITHDRAWN);
    let withdrawing = submitted(&world, run, &withdrawing_beside_a_refusal(sent).to_string());
    world.until("the driver to be held at its crash seam", |_| {
        seam.join(format!("{at}.reached")).is_file()
    });
    let withdrawing_id = queued_id_of(&world, run, "withdraw-note");
    assert_eq!(withdrawals(&world, run).len(), withdrawn_by_then);
    assert!(
        outcome_of(&world, run, withdrawing_id).is_none(),
        "the envelope was answered before its driver died"
    );

    harness::end_driver(&world, run);
    world
        .run_on(
            world.agentgraph_cmd(&["adopt", run, "--detach"]),
            "adopt --detach",
        )
        .exited(0);
    world.until("the next driver to answer the envelope", |world| {
        outcome_of(world, run, withdrawing_id).is_some()
    });
    let output = withdrawing.wait_with_output().expect("the binary runs");
    assert_eq!(output.status.code(), Some(REFUSED));
    assert_answered_in_part(&world, run, withdrawing_id);
    assert_eq!(
        withdrawals(&world, run).len(),
        1,
        "the next driver committed the withdrawal a second time"
    );
    release(&world.fakes, "turn.go");
    release(&world.fakes, "turn.settle");
    assert_eq!(receipt(notes)["notes"], json!({"build": "queued"}));
    let result = result_of(&world, run, sent, 1);
    assert_eq!(result["outcome"], json!("refused"), "{result}");
    assert!(
        result["reason"]
            .as_str()
            .is_some_and(|reason| reason.contains(WITHDRAWN_BECAUSE)),
        "{result}"
    );
    assert_eq!(rejected_reading(&world, run, LIVE_WITHDRAWN), 0);
    world.until("the run to settle", |world| {
        !world.events_of(run, "node-settled").is_empty()
    });
    assert!(prompts(&world)
        .iter()
        .all(|prompt| !prompt.contains(LIVE_WITHDRAWN)));
}

/// Withdrawing a live note leaves a carried note of the same text to the same
/// node owed to that node's next dispatch: the live withdrawal takes nothing off
/// the node's carried context. The cancel parks the run's only node and its
/// driver exits, so the requeue is applied with nothing driving and the driver
/// that adopts the run replays the journal — withdrawal and all — before it
/// composes the node's next dispatch, which carries the carried note, once.
#[test]
fn a_live_withdrawal_leaves_an_identical_carried_note_to_the_nodes_next_dispatch() {
    let world = World::new("note-withdraw-live-twin");
    let run = "withdrawlivetwin";
    held_cancellable_conversation(&world, run, vec![agent("build", &[])]);
    world
        .run_with_stdin_on(
            world.agentgraph_cmd(&["reply", run]),
            &envelope(note_op_with("build", LIVE_WITHDRAWN, "next", true)),
        )
        .exited(0)
        .out_has("\"state\":\"applied\"");
    let before = admitted(&world, run);
    let live = submitted(
        &world,
        run,
        &envelope(note_op_with("build", LIVE_WITHDRAWN, "turn-end", true)),
    );
    world.until("the live note to be admitted", |world| {
        admitted(world, run) > before
    });
    let queue = world.run_file(run, "channel/commands.jsonl");
    let live_id = std::fs::read_to_string(&queue)
        .expect("the command queue")
        .lines()
        .filter(|line| line.contains(LIVE_WITHDRAWN))
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter_map(|record| record["id"].as_u64())
        .max()
        .expect("the live note's envelope is queued");
    world
        .run_with_stdin_on(
            world.agentgraph_cmd(&["reply", run]),
            &envelope(withdraw_op(live_id, 0, WITHDRAWN_BECAUSE)),
        )
        .exited(0)
        .out_has("\"state\":\"applied\"");
    assert_eq!(receipt(live)["notes"], json!({"build": "queued"}));

    world
        .run_with_stdin_on(
            world.agentgraph_cmd(&["reply", run]),
            &envelope(json!({"op": "cancel", "id": "build", "reason": "start it over"})),
        )
        .exited(0);
    world.until("build to settle cancelled", |world| {
        !world.events_of(run, "node-settled").is_empty()
    });
    // Requeue only after the cancelled run's driver is gone: a live driver can
    // claim it and start another held turn, so waiting for its exit afterward
    // would wait on the very dispatch this journey just started.
    world.until(
        "the cancelled run's driver to exit and release its lock",
        |world| {
            !world.events_of(run, "driver-exited").is_empty()
                && !world.run_file(run, "owner.lock").exists()
        },
    );
    world
        .run_with_stdin_on(
            world.agentgraph_cmd(&["reply", run]),
            &envelope(json!({"op": "requeue", "id": "build"})),
        )
        .exited(0);
    world
        .run_on(
            world.agentgraph_cmd(&["adopt", run, "--detach"]),
            "adopt --detach",
        )
        .exited(0);
    world.until("build's next dispatch", |world| {
        dispatches_of(world, run, "build").len() >= 2
            && !dispatches_of(world, run, "build")[1].is_empty()
    });
    let task = dispatches_of(&world, run, "build")[1][0].clone();
    let context = task
        .split_once("## Planner context")
        .map(|(_, context)| context)
        .unwrap_or_else(|| panic!("build's next dispatch has no planner context:\n{task}"));
    assert_eq!(
        context.matches(LIVE_WITHDRAWN).count(),
        1,
        "the carried note was not composed into build's next dispatch once:\n{task}"
    );
}

/// A live note in an envelope no driver claimed — queued while nothing drives
/// the run — is withdrawn by `reply` itself, from `live`; and the driver that
/// adopts the run claims that envelope and answers it with the note refused,
/// carrying the withdrawal's reason, never offering it to the conversation.
#[test]
fn a_live_note_no_driver_claimed_is_withdrawn_with_nothing_driving() {
    let world = World::new("note-withdraw-unclaimed");
    let run = "withdrawunclaimed";
    held_conversation(&world, run, vec![agent("build", &[])]);
    harness::end_driver(&world, run);
    sent_through_the_bus(
        &world,
        run,
        &json!({"version": 2, "commands": [
            note_op_with("build", LIVE_WITHDRAWN, "turn-end", true),
        ]}),
    );
    let queue = world.run_file(run, "channel/commands.jsonl");
    world.until("the note to be queued", |_| {
        std::fs::read_to_string(&queue).is_ok_and(|queued| queued.contains(LIVE_WITHDRAWN))
    });
    let sent = queued_id_of(&world, run, LIVE_WITHDRAWN);
    let withdrawing = world.run_with_stdin_on(
        world.agentgraph_cmd(&["reply", run]),
        &envelope(withdraw_op(sent, 0, WITHDRAWN_BECAUSE)),
    );
    withdrawing.exited(0).out_has("\"state\":\"applied\"");
    // Applied here, and recorded behind the envelope still waiting ahead of it,
    // under the id its receipt names.
    let withdrawal: Value = serde_json::from_str(withdrawing.stdout.trim()).expect("a receipt");
    let by = queued_id_of(&world, run, WITHDRAWN_BECAUSE);
    assert_eq!(withdrawal["reply"], json!(by), "{withdrawal}");
    assert!(
        by > sent,
        "the withdrawal was not recorded behind the note it withdraws"
    );
    assert_eq!(
        withdrawals(&world, run)
            .iter()
            .map(|withdrawn| [withdrawn["envelope"].clone(), withdrawn["from"].clone()])
            .collect::<Vec<_>>(),
        [[json!(sent), json!("live")]]
    );
    let admitted_before = admitted(&world, run);
    world
        .run_on(
            world.agentgraph_cmd(&["adopt", run, "--detach"]),
            "adopt --detach",
        )
        .exited(0);
    world.until("the adopter to answer the queued note", |world| {
        outcome_of(world, run, sent).is_some()
    });
    let result = result_of(&world, run, sent, 0);
    assert_eq!(result["outcome"], json!("refused"), "{result}");
    assert!(
        result["reason"]
            .as_str()
            .is_some_and(|reason| reason.contains(WITHDRAWN_BECAUSE)),
        "{result}"
    );
    assert_eq!(rejected_reading(&world, run, LIVE_WITHDRAWN), 0);
    assert_eq!(
        admitted(&world, run),
        admitted_before,
        "the adopter offered the withdrawn note"
    );
    release(&world.fakes, "turn.go");
    release(&world.fakes, "turn.settle");
    world.until("the run to settle", |world| {
        !world.events_of(run, "node-settled").is_empty()
    });
    assert!(prompts(&world)
        .iter()
        .all(|prompt| !prompt.contains(LIVE_WITHDRAWN)));
    // The claim that took the note's envelope off the queue took the withdrawal's
    // behind it, and passed over it: answered once, and committed once.
    assert_eq!(
        outcomes_for(&world, run, by),
        1,
        "the envelope applied here was answered again once it was claimed"
    );
    assert_eq!(withdrawals(&world, run).len(), 1);
}

/// A driver that dies while a note it withdrew from its delivery's queue still
/// waits behind another leaves the next driver to record what it still owes: the
/// note still being delivered is refused as its driver's death leaves it, as its
/// own record, and the withdrawn note is left to its withdrawal, with no refusal
/// of its own journalled. The envelope keeps the answer it had — the amend
/// applied as it was handed, the withdrawn note refused carrying the
/// withdrawal's reason — and is not answered again.
#[test]
fn a_note_withdrawn_from_a_dead_drivers_delivery_is_answered_withdrawn_by_the_next() {
    let world = World::new("note-withdraw-died-queued");
    let run = "withdrawdiedqueued";
    held_conversation(&world, run, vec![agent("build", &[])]);
    let before = admitted(&world, run);
    let both = submitted(
        &world,
        run,
        &json!({"version": 2, "commands": [
            note_op_with("build", NOTE, "turn-end", true),
            note_op_with("build", QUEUED_WITHDRAWN, "turn-end", true),
            {"op": "amend", "id": "build", "text": BUILD_RULING},
        ]})
        .to_string(),
    );
    world.until("the first note to be admitted", |world| {
        admitted(world, run) > before
    });
    // Read before the withdrawal: a reply still polling its envelope's outcome when the
    // withdrawal rewrites it reads the rewritten one, and a slow host lets it poll late.
    assert_eq!(receipt(both)["notes"], json!({"build": "queued"}));
    let sent = queued_id_of(&world, run, NOTE);
    world
        .run_with_stdin_on(
            world.agentgraph_cmd(&["reply", run]),
            &envelope(withdraw_op(sent, 1, WITHDRAWN_BECAUSE)),
        )
        .exited(0)
        .out_has("\"state\":\"applied\"");
    harness::end_driver(&world, run);
    world
        .run_on(
            world.agentgraph_cmd(&["adopt", run, "--detach"]),
            "adopt --detach",
        )
        .exited(0);
    let refused = note_recorded(&world, run, sent, 0);
    assert_eq!(refused["kind"], json!("edit-rejected"), "{refused}");
    assert_eq!(
        outcomes_for(&world, run, sent),
        2,
        "the envelope was answered other than as it was queued and once by its withdrawal"
    );
    let outcome = outcome_of(&world, run, sent).expect("answered");
    assert_eq!(
        [
            &outcome["results"][0]["outcome"],
            &outcome["results"][1]["outcome"],
            &outcome["results"][2]["outcome"]
        ],
        [&json!("queued"), &json!("refused"), &json!("applied")],
        "{outcome}"
    );
    assert!(
        outcome["results"][1]["reason"]
            .as_str()
            .is_some_and(|reason| reason.contains(WITHDRAWN_BECAUSE)),
        "the withdrawn note was not answered as withdrawn: {outcome}"
    );
    assert_eq!(rejected_reading(&world, run, NOTE), 1);
    assert_eq!(rejected_reading(&world, run, QUEUED_WITHDRAWN), 0);
    assert_eq!(withdrawals(&world, run).len(), 1);
    release(&world.fakes, "turn.go");
    release(&world.fakes, "turn.settle");
    world.until("the run to settle", |world| {
        !world.events_of(run, "node-settled").is_empty()
    });
    assert!(prompts(&world)
        .iter()
        .all(|prompt| !prompt.contains(QUEUED_WITHDRAWN)));
}

/// A note to the supervisor that interrupts its held turn, where the decision
/// re-taken on it sends the worker back, is recorded as having interrupted the
/// supervisor's turn — in the journal and in the envelope's outcome — and rides
/// that decision to the worker as the supervisor's note.
/// Unix only, like every journey here that interrupts a turn: onejudge opens no
/// out-of-band control for a turn off unix, so on Windows a `live` note reaches
/// its party at the turn's end, which
/// [`a_live_note_to_a_held_worker_turn_with_no_lever_reaches_it_at_its_end`]
/// holds there.
#[cfg(unix)]
#[test]
fn a_note_that_interrupts_the_held_judge_turn_rides_its_re_taken_decision_to_the_worker() {
    let world = World::new("note-judge-interrupt-continues");
    let run = "judgecontinues";
    world.script("harness.control", "serve");
    world.script(
        "judge.asks-again",
        "Run the check again and report what it said.",
    );
    held_judge(&world, run, vec![agent("build", &[])]);
    let held = held_judge_prompt(&world);

    let note = submitted(
        &world,
        run,
        &envelope(note_op("build", "supervisor", NOTE, None)),
    );
    assert!(answered(note).contains("\"state\":\"applied\""));
    let id = queued_id_of(&world, run, NOTE);
    note_recorded(&world, run, id, 0);
    assert_eq!(
        aborted(&world),
        std::slice::from_ref(&held),
        "the held judge turn was not aborted by the note"
    );
    let operation = recorded(&world, run);
    assert_eq!(
        [&operation["reached"], &operation["turn"]],
        [&json!("supervisor"), &json!("interrupted")],
        "{operation}"
    );
    assert_eq!(
        result_of(&world, run, id, 0)["outcome"],
        json!("queued"),
        "the note's channel outcome was rewritten once the supervisor's turn took it"
    );
    world.until("the worker's turn the re-taken decision opened", |world| {
        worker_turns(world).iter().any(|prompt| {
            prompt.contains("delivered to the SUPERVISOR, addressed to it and not to you")
                && prompt.contains(NOTE)
        })
    });
    release(&world.fakes, "judge.go");
    world.until("the run to settle", |world| {
        !world.events_of(run, "node-settled").is_empty()
    });
    assert!(
        !ended(&world).contains(&held),
        "the aborted judge turn was recorded as running to its end"
    );
}

/// A driver that dies after committing a withdrawal and before answering again
/// the envelope it took the note of leaves that answer to the driver that takes
/// the run over, which writes it exactly once and commits nothing a second time.
///
/// The driver is held between the two writes by the debug build's own crash
/// seam, and ended there.
#[cfg(unix)]
#[test]
fn a_withdrawal_its_driver_died_before_answering_is_answered_by_the_next_driver() {
    let world = World::new("note-withdraw-died");
    let run = "withdrawdied";
    let seam = world.root.join("withdraw-seam");
    std::fs::create_dir_all(&seam).expect("the seam's directory");
    std::fs::write(seam.join("after-note-withdrawn"), "").expect("the seam is armed");
    world.script(
        "judge.asks-again",
        "Run the check again and report what it said.",
    );
    world.script("turn.hold", "hold");
    world.write_graphs();
    world.write_supervised_node_graph();
    let path = world.plan(
        run,
        &plan_of(run, vec![agent("build", &[]), agent("later", &["build"])]),
    );
    let mut start = world.agentgraph_cmd(&["start", &path, "--detach"]);
    start.env("ONEPIPELINE_REVIEW_FAILPOINT", &seam);
    world.run_on(start, "start --detach").exited(0);
    world.until("build's worker turn to open", |world| {
        !openings_of(world, run, "build").is_empty()
    });

    world
        .run_with_stdin_on(
            world.agentgraph_cmd(&["reply", run]),
            &envelope(note_op("later", "worker", NOTE, None)),
        )
        .exited(0)
        .out_has("\"state\":\"applied\"");
    let sent = queued_id_of(&world, run, NOTE);
    // Carried to `later`'s next dispatch as it is handed — `later` has no
    // conversation yet — which is what is withdrawn.
    assert_eq!(
        note_recorded(&world, run, sent, 0)["kind"],
        json!("edit-committed")
    );
    let withdrawing = submitted(
        &world,
        run,
        &envelope(withdraw_op(sent, 0, WITHDRAWN_BECAUSE)),
    );
    world.until("the withdrawal to be committed and its driver held", |_| {
        seam.join("after-note-withdrawn.reached").is_file()
    });
    assert_eq!(withdrawals(&world, run).len(), 1);
    assert_eq!(
        result_of(&world, run, sent, 0)["outcome"],
        json!("applied"),
        "the envelope was answered again before its driver died"
    );

    harness::end_driver(&world, run);
    world
        .run_on(
            world.agentgraph_cmd(&["adopt", run, "--detach"]),
            "adopt --detach",
        )
        .exited(0);
    assert!(answered(withdrawing).contains("\"state\":\"applied\""));
    world.until("the next driver to answer the envelope again", |world| {
        result_of(world, run, sent, 0)["outcome"] == json!("refused")
    });
    assert!(
        result_of(&world, run, sent, 0)["reason"]
            .as_str()
            .is_some_and(|reason| reason.contains(WITHDRAWN_BECAUSE)),
        "the answer the next driver wrote does not carry the withdrawal's reason"
    );
    assert_eq!(
        outcomes_for(&world, run, sent),
        2,
        "the envelope was not answered again exactly once"
    );
    assert_eq!(
        withdrawals(&world, run).len(),
        1,
        "the next driver committed the withdrawal a second time"
    );
    release(&world.fakes, "turn.go");
    release(&world.fakes, "turn.settle");
    world.until("the run to settle", |world| {
        world.events_of(run, "node-settled").len() >= 2
    });
    assert_eq!(outcomes_for(&world, run, sent), 2);
}

/// A carried note withdrawn while the rest of its envelope is still being
/// delivered is refused in that envelope's answer at once: the withdrawal does
/// not wait behind the envelope, it answers the envelope again with that note
/// refused, and the envelope's live note, taken later, is its own record and
/// does not answer the envelope a third time.
#[test]
fn a_note_withdrawn_while_its_envelope_still_waits_is_refused_in_that_envelopes_answer() {
    let world = World::new("note-withdraw-waiting");
    let run = "withdrawwaiting";
    held_conversation(
        &world,
        run,
        vec![agent("build", &[]), agent("later", &["build"])],
    );
    // The note to `later` is carried as the envelope is handed; the one to
    // `build` waits for its held turn to end.
    let before = admitted(&world, run);
    let both = submitted(
        &world,
        run,
        &json!({"version": 2, "commands": [
            note_op("later", "worker", NOTE, None),
            note_op_with("build", SECOND_CARRIED, "turn-end", true),
        ]})
        .to_string(),
    );
    world.until("build's note to be admitted", |world| {
        admitted(world, run) > before
    });
    let sent = queued_id_of(&world, run, NOTE);
    assert_eq!(
        recorded_note(&world, run, NOTE)["reached"],
        json!("carried")
    );
    // The note to `later`, which has no conversation yet, is carried as the
    // envelope is handed; the one to `build` is queued.
    assert_eq!(
        receipt(both)["notes"],
        json!({"build": "queued", "later": "applied"})
    );

    world
        .run_with_stdin_on(
            world.agentgraph_cmd(&["reply", run]),
            &envelope(withdraw_op(sent, 0, WITHDRAWN_BECAUSE)),
        )
        .exited(0)
        .out_has("\"state\":\"applied\"");
    assert_eq!(withdrawals(&world, run).len(), 1);
    assert!(
        note_record_of(&world, run, sent, 1).is_none(),
        "the live note was taken, so nothing showed the withdrawal applied while it waited"
    );

    release(&world.fakes, "turn.go");
    release(&world.fakes, "turn.settle");
    note_recorded(&world, run, sent, 1);
    let outcome = outcome_of(&world, run, sent).expect("answered");
    assert_eq!(
        [
            &outcome["results"][0]["outcome"],
            &outcome["results"][1]["outcome"],
            &json!(outcomes_for(&world, run, sent))
        ],
        [&json!("refused"), &json!("queued"), &json!(2)],
        "the envelope's answer does not refuse the note withdrawn while its other waited: \
         {outcome}"
    );
    assert!(
        outcome["results"][0]["reason"]
            .as_str()
            .is_some_and(|reason| reason.contains(WITHDRAWN_BECAUSE)),
        "{outcome}"
    );
    world.until("later to be dispatched", |world| {
        dispatches_of(world, run, "later")
            .first()
            .is_some_and(|turns| !turns.is_empty())
    });
    assert!(
        dispatches_of(&world, run, "later")[0]
            .iter()
            .all(|turn| !turn.contains(NOTE)),
        "later's dispatch was composed with the note withdrawn before it"
    );
    world.until("the run to settle", |world| {
        world.events_of(run, "node-settled").len() >= 2
    });
}

/// The first of two carried notes that a third carried note reads as, joined.
const READ_AS_ONE: &str = "the fixture moved to fixtures/v4";

/// The second of them.
const READ_AS_TWO: &str = "and the loader moved beside it";

/// A carried note whose text is two other carried notes joined by a blank line.
const READ_AS_BOTH: &str = "the fixture moved to fixtures/v4\n\nand the loader moved beside it";

/// The planner context `task` was composed with: its notes, after the heading
/// and the sentence that says the section reports observed state.
///
/// Each carried note sits under its attribution line, which is held here to be
/// the manager's, naming the reference that declines it, and is then taken off:
/// what is answered is the notes themselves, in carry order.
fn planner_notes(task: &str) -> String {
    let notes = task
        .split_once("## Planner context")
        .and_then(|(_, context)| context.trim().split_once("\n\n"))
        .map(|(_, notes)| notes.trim().to_string())
        .unwrap_or_else(|| panic!("the dispatch has no planner context:\n{task}"));
    notes
        .split("\n\n")
        .map(|entry| {
            let (attribution, note) = entry
                .split_once('\n')
                .unwrap_or_else(|| panic!("a carried note with no attribution: {entry:?}"));
            assert!(
                attribution.starts_with("Ruling from the manager (ruling reference `c"),
                "a carried note is not under the manager's attribution: {entry:?}"
            );
            note
        })
        .collect::<Vec<_>>()
        .join("\n\n")
}

/// Withdrawing a carried note takes out that note alone — even where a later
/// carried note reads as it and another joined, and where the same text is
/// carried again after it — and the next dispatch is composed with every other,
/// in carry order.
#[test]
fn a_withdrawn_note_another_note_reads_as_part_of_takes_out_only_itself() {
    let world = World::new("note-withdraw-overlap");
    let run = "withdrawoverlap";
    held_conversation(
        &world,
        run,
        vec![agent("build", &[]), agent("later", &["build"])],
    );
    // The first note is carried again last, so two carried notes read the same.
    for text in [READ_AS_ONE, READ_AS_TWO, READ_AS_BOTH, READ_AS_ONE] {
        world
            .run_with_stdin_on(
                world.agentgraph_cmd(&["reply", run]),
                &envelope(note_op("later", "worker", text, None)),
            )
            .exited(0)
            .out_has("\"state\":\"applied\"");
    }
    let first = queued_id_of(&world, run, READ_AS_ONE);
    world
        .run_with_stdin_on(
            world.agentgraph_cmd(&["reply", run]),
            &envelope(withdraw_op(first, 0, WITHDRAWN_BECAUSE)),
        )
        .exited(0)
        .out_has("\"state\":\"applied\"");

    release(&world.fakes, "turn.go");
    release(&world.fakes, "turn.settle");
    world.until("later to be dispatched", |world| {
        dispatches_of(world, run, "later")
            .first()
            .is_some_and(|turns| !turns.is_empty())
    });
    let task = dispatches_of(&world, run, "later")[0][0].clone();
    let notes = planner_notes(&task);
    let entries: Vec<&str> = notes.split("\n\n").collect();
    assert_eq!(
        entries.len(),
        3,
        "later's planner context is not the three notes left:\n{task}"
    );
    assert_eq!(
        entries[0], READ_AS_TWO,
        "the withdrawn note's later twin was taken out in its place:\n{task}"
    );
    assert_eq!(
        entries[1].replace("\n \n", "\n\n"),
        READ_AS_BOTH,
        "the note reading as the other two was not composed whole:\n{task}"
    );
    assert_eq!(
        entries[2], READ_AS_ONE,
        "the twin carried after the withdrawn note is not where it was carried:\n{task}"
    );
    world.until("the run to settle", |world| {
        world.events_of(run, "node-settled").len() >= 2
    });
}

/// A `withdraw-note` sent with nothing driving the run is applied by `reply`
/// itself, as the run's writer: the withdrawal is committed, the envelope that
/// carried the note while a driver ran is answered again with it refused, and a
/// driver that then adopts the run composes the node's next dispatch without it.
///
/// `#[cfg(unix)]` because it ends the run's driver by pid, as the adoption
/// journeys do.
#[cfg(unix)]
#[test]
fn a_carried_note_withdrawn_with_nothing_driving_stays_withdrawn_once_the_run_is_adopted() {
    let world = World::new("note-withdraw-undriven");
    let run = "withdrawundriven";
    held_conversation(
        &world,
        run,
        vec![agent("build", &[]), agent("later", &["build"])],
    );
    for text in [NOTE, SECOND_CARRIED] {
        world
            .run_with_stdin_on(
                world.agentgraph_cmd(&["reply", run]),
                &envelope(note_op_with("later", text, "next", true)),
            )
            .exited(0)
            .out_has("\"state\":\"applied\"");
    }
    let sent = queued_id_of(&world, run, NOTE);
    // Then nothing drives the run: the withdrawal is applied by `reply` itself.
    let holder: Value = serde_json::from_str(
        &std::fs::read_to_string(world.run_file(run, "owner.lock"))
            .expect("the driver holds the run's lock"),
    )
    .expect("the lock is a record");
    let driver = holder["pid"]
        .as_u64()
        .and_then(|pid| u32::try_from(pid).ok())
        .unwrap_or_else(|| panic!("the lock names its holder's pid: {holder}"));
    harness::end_process(driver);
    world
        .run_with_stdin_on(
            world.agentgraph_cmd(&["reply", run]),
            &envelope(withdraw_op(sent, 0, WITHDRAWN_BECAUSE)),
        )
        .exited(0)
        .out_has("\"state\":\"applied\"");
    assert_eq!(withdrawals(&world, run).len(), 1);
    let answered_again = outcome_of(&world, run, sent).expect("answered");
    assert_eq!(
        [
            &answered_again["results"][0]["outcome"],
            &json!(outcomes_for(&world, run, sent))
        ],
        [&json!("refused"), &json!(2)],
        "the envelope was not answered again with the note withdrawn: {answered_again}"
    );

    // A second withdrawal of it, still with nothing driving, finds the first.
    world
        .run_with_stdin_on(
            world.agentgraph_cmd(&["reply", run]),
            &envelope(withdraw_op(sent, 0, WITHDRAWN_BECAUSE)),
        )
        .exited(REFUSED)
        .err_has("already withdrawn by a `withdraw-note`");
    assert_eq!(withdrawals(&world, run).len(), 1);
    world
        .run_on(
            world.agentgraph_cmd(&["adopt", run, "--detach"]),
            "adopt --detach",
        )
        .exited(0);
    release(&world.fakes, "turn.go");
    release(&world.fakes, "turn.settle");
    world.until("later to be dispatched", |world| {
        dispatches_of(world, run, "later")
            .first()
            .is_some_and(|turns| !turns.is_empty())
    });
    let task = dispatches_of(&world, run, "later")[0][0].clone();
    assert_eq!(
        planner_notes(&task),
        SECOND_CARRIED,
        "the adopted run's dispatch is not composed with the remaining note alone:\n{task}"
    );
    assert_eq!(withdrawals(&world, run).len(), 1);
    world.until("the run to settle", |world| {
        world.events_of(run, "node-settled").len() >= 2
    });
}

/// End the driver holding `run`'s lock, as the adoption journeys do, so nothing
/// drives the run until something adopts it.
#[cfg(unix)]
fn end_the_holder(world: &World, run: &str) {
    let holder: Value = serde_json::from_str(
        &std::fs::read_to_string(world.run_file(run, "owner.lock"))
            .expect("the driver holds the run's lock"),
    )
    .expect("the lock is a record");
    let driver = holder["pid"]
        .as_u64()
        .and_then(|pid| u32::try_from(pid).ok())
        .unwrap_or_else(|| panic!("the lock names its holder's pid: {holder}"));
    harness::end_process(driver);
}

/// Send a carried note to `later` on a run nothing drives, and read the envelope
/// id its receipt names: `reply` applies it itself, as the run's writer.
#[cfg(unix)]
fn applied_with_nothing_driving(world: &World, run: &str, text: &str) -> u64 {
    let applied = world.run_with_stdin_on(
        world.agentgraph_cmd(&["reply", run]),
        &envelope(note_op_with("later", text, "next", true)),
    );
    applied.exited(0);
    let answer: Value = serde_json::from_str(applied.stdout.trim())
        .unwrap_or_else(|error| panic!("the receipt is not JSON: {error}: {}", applied.stdout));
    assert_eq!(answer["state"], json!("applied"), "{answer}");
    answer["reply"]
        .as_u64()
        .unwrap_or_else(|| panic!("the receipt names no envelope: {answer}"))
}

/// A note `reply` applied itself, because nothing was driving the run, is named
/// by the envelope id its receipt carries — the same id the run's command record
/// holds it under — and withdrawn by that name while nothing drives the run. A
/// driver that then adopts the run composes the node's next dispatch without it,
/// and with the note carried beside it.
#[cfg(unix)]
#[test]
fn a_note_applied_with_nothing_driving_is_withdrawn_by_the_envelope_its_receipt_names() {
    let world = World::new("note-withdraw-applied-here");
    let run = "withdrawappliedhere";
    held_conversation(
        &world,
        run,
        vec![agent("build", &[]), agent("later", &["build"])],
    );
    end_the_holder(&world, run);
    let sent = applied_with_nothing_driving(&world, run, NOTE);
    let kept = applied_with_nothing_driving(&world, run, SECOND_CARRIED);

    world
        .run_with_stdin_on(
            world.agentgraph_cmd(&["reply", run]),
            &envelope(withdraw_op(sent, 0, WITHDRAWN_BECAUSE)),
        )
        .exited(0)
        .out_has("\"state\":\"applied\"");
    assert_eq!(
        [sent, kept],
        [
            queued_id_of(&world, run, NOTE),
            queued_id_of(&world, run, SECOND_CARRIED)
        ],
        "the receipts do not name the envelopes the run's command record holds"
    );
    assert_ne!(sent, kept, "two envelopes were given one id");
    assert_eq!(
        withdrawals(&world, run)
            .iter()
            .map(|withdrawn| [withdrawn["envelope"].clone(), withdrawn["from"].clone()])
            .collect::<Vec<_>>(),
        [[json!(sent), json!("carried")]]
    );
    let answered_again = outcome_of(&world, run, sent).expect("answered");
    assert_eq!(
        answered_again["results"][0]["outcome"],
        json!("refused"),
        "the envelope was not answered again with the note withdrawn: {answered_again}"
    );

    world
        .run_on(
            world.agentgraph_cmd(&["adopt", run, "--detach"]),
            "adopt --detach",
        )
        .exited(0);
    release(&world.fakes, "turn.go");
    release(&world.fakes, "turn.settle");
    world.until("later to be dispatched", |world| {
        dispatches_of(world, run, "later")
            .first()
            .is_some_and(|turns| !turns.is_empty())
    });
    let task = dispatches_of(&world, run, "later")[0][0].clone();
    assert_eq!(
        planner_notes(&task),
        SECOND_CARRIED,
        "the adopted run's dispatch is not composed with the remaining note alone:\n{task}"
    );
    assert_eq!(withdrawals(&world, run).len(), 1);
    world.until("the run to settle", |world| {
        world.events_of(run, "node-settled").len() >= 2
    });
}

/// The same note withdrawn once a driver has adopted the run, before the node's
/// next dispatch: the withdrawal reaches the driver over the queue, is answered
/// applied, and that dispatch is composed without the note.
#[cfg(unix)]
#[test]
fn a_note_applied_with_nothing_driving_is_withdrawn_after_a_driver_adopts_the_run() {
    let world = World::new("note-withdraw-applied-here-adopted");
    let run = "withdrawappliedadopted";
    held_conversation(
        &world,
        run,
        vec![agent("build", &[]), agent("later", &["build"])],
    );
    end_the_holder(&world, run);
    let sent = applied_with_nothing_driving(&world, run, NOTE);
    let kept = applied_with_nothing_driving(&world, run, SECOND_CARRIED);

    world
        .run_on(
            world.agentgraph_cmd(&["adopt", run, "--detach"]),
            "adopt --detach",
        )
        .exited(0);
    world.until("the adopted run to dispatch build again", |world| {
        dispatch_records_of(world, run, "build").len() >= 2
    });
    assert!(
        dispatches_of(&world, run, "later").is_empty(),
        "later was dispatched before the withdrawal was sent"
    );
    world
        .run_with_stdin_on(
            world.agentgraph_cmd(&["reply", run]),
            &envelope(withdraw_op(sent, 0, WITHDRAWN_BECAUSE)),
        )
        .exited(0)
        .out_has("\"state\":\"applied\"");
    assert_eq!(sent, queued_id_of(&world, run, NOTE));
    assert_eq!(
        withdrawals(&world, run)
            .iter()
            .map(|withdrawn| [withdrawn["envelope"].clone(), withdrawn["from"].clone()])
            .collect::<Vec<_>>(),
        [[json!(sent), json!("carried")]]
    );
    assert_eq!(
        outcome_of(&world, run, sent).expect("answered")["results"][0]["outcome"],
        json!("refused")
    );
    assert_eq!(
        outcome_of(&world, run, kept).expect("answered")["results"][0]["outcome"],
        json!("applied")
    );

    release(&world.fakes, "turn.go");
    release(&world.fakes, "turn.settle");
    world.until("later to be dispatched", |world| {
        dispatches_of(world, run, "later")
            .first()
            .is_some_and(|turns| !turns.is_empty())
    });
    let task = dispatches_of(&world, run, "later")[0][0].clone();
    assert_eq!(
        planner_notes(&task),
        SECOND_CARRIED,
        "the dispatch after the withdrawal is not composed with the remaining note alone:\n{task}"
    );
    world.until("the run to settle", |world| {
        world.events_of(run, "node-settled").len() >= 2
    });
}

/// An envelope `reply` applied itself takes the next id after the ones the run's
/// queue already numbered, and a driver that later adopts the run neither applies
/// it again nor answers it again: its note is journalled once, its envelope is
/// answered once, and the node's next dispatch carries it once.
#[cfg(unix)]
#[test]
fn an_envelope_applied_with_nothing_driving_is_applied_once_after_the_run_is_adopted() {
    let world = World::new("note-applied-here-once");
    let run = "appliedhereonce";
    held_conversation(
        &world,
        run,
        vec![agent("build", &[]), agent("later", &["build"])],
    );
    world
        .run_with_stdin_on(
            world.agentgraph_cmd(&["reply", run]),
            &envelope(note_op_with("later", SECOND_CARRIED, "next", true)),
        )
        .exited(0)
        .out_has("\"state\":\"applied\"");
    let queued = queued_id_of(&world, run, SECOND_CARRIED);
    end_the_holder(&world, run);
    let sent = applied_with_nothing_driving(&world, run, NOTE);
    assert_eq!(
        [sent, queued_id_of(&world, run, NOTE)],
        [queued + 1, queued + 1],
        "the envelope applied here was not numbered after the queued one"
    );
    let journalled = |world: &World| {
        world
            .journal(run)
            .iter()
            .filter(|event| is_record_of(event, sent, 0))
            .count()
    };
    assert_eq!(journalled(&world), 1);
    assert_eq!(outcomes_for(&world, run, sent), 1);

    world
        .run_on(
            world.agentgraph_cmd(&["adopt", run, "--detach"]),
            "adopt --detach",
        )
        .exited(0);
    release(&world.fakes, "turn.go");
    release(&world.fakes, "turn.settle");
    world.until("later to be dispatched", |world| {
        dispatches_of(world, run, "later")
            .first()
            .is_some_and(|turns| !turns.is_empty())
    });
    let task = dispatches_of(&world, run, "later")[0][0].clone();
    assert_eq!(
        task.matches(NOTE).count(),
        1,
        "the note applied here is not composed into the dispatch exactly once:\n{task}"
    );
    world.until("the run to settle", |world| {
        world.events_of(run, "node-settled").len() >= 2
    });
    assert_eq!(
        journalled(&world),
        1,
        "the adopting driver journalled the envelope applied here a second time"
    );
    assert_eq!(
        outcomes_for(&world, run, sent),
        1,
        "the adopting driver answered the envelope applied here a second time"
    );
    assert_eq!(
        world
            .events_of(run, "edit-committed")
            .iter()
            .filter(|event| event["payload"]["command"]["text"] == NOTE)
            .count(),
        1
    );
}

/// A `reply` that ends after answering the envelope it applied itself, and before
/// journalling any of it, leaves that envelope answered in the run's command
/// record: a driver that then adopts the run claims nothing of it and answers it
/// no second time, so nothing of it is applied twice.
///
/// The `reply` is held there by the debug build's own crash seam, and ended there.
#[cfg(unix)]
#[test]
fn an_envelope_whose_reply_ended_before_journalling_it_is_not_applied_by_the_adopter() {
    let world = World::new("note-applied-here-ended");
    let run = "appliedhereended";
    held_conversation(
        &world,
        run,
        vec![agent("build", &[]), agent("later", &["build"])],
    );
    end_the_holder(&world, run);
    let seam = world.root.join("applied-here-seam");
    std::fs::create_dir_all(&seam).expect("the seam's directory");
    std::fs::write(seam.join("applied-here-answered"), "").expect("the seam is armed");
    let mut reply = world.agentgraph_cmd(&["reply", run]);
    reply
        .env("ONEPIPELINE_REVIEW_FAILPOINT", &seam)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    let mut applying = reply.spawn().expect("the binary starts");
    {
        use std::io::Write;
        applying
            .stdin
            .take()
            .expect("stdin is piped")
            .write_all(envelope(note_op_with("later", NOTE, "next", true)).as_bytes())
            .expect("the envelope is written");
    }
    world.until("the reply to answer its envelope and be held", |_| {
        seam.join("applied-here-answered.reached").is_file()
    });
    applying.kill().expect("the held reply is ended");
    applying.wait().expect("the ended reply is reaped");
    let sent = queued_id_of(&world, run, NOTE);
    assert_eq!(
        outcome_of(&world, run, sent).expect("answered")["applied"],
        json!(true)
    );
    let journalled = |world: &World| {
        world
            .journal(run)
            .iter()
            .filter(|event| is_record_of(event, sent, 0))
            .count()
    };
    assert_eq!(
        journalled(&world),
        0,
        "the reply journalled the note before it was ended"
    );

    world
        .run_on(
            world.agentgraph_cmd(&["adopt", run, "--detach"]),
            "adopt --detach",
        )
        .exited(0);
    release(&world.fakes, "turn.go");
    release(&world.fakes, "turn.settle");
    world.until("the run to settle", |world| {
        world.events_of(run, "node-settled").len() >= 2
    });
    assert_eq!(
        outcomes_for(&world, run, sent),
        1,
        "the adopting driver answered the envelope its reply had answered"
    );
    assert_eq!(
        journalled(&world),
        0,
        "the adopting driver applied the envelope its reply had answered"
    );
}
