//! A command queue of a stated size, as a run in use for weeks holds one: what a view reads to
//! say where each note answered `queued` got to. Shared with `tests/status_read`.

use serde_json::{json, Value};

/// A run's command queue, every envelope of it answered, and what its driver journalled.
pub struct CommandQueue {
    /// The lines of `commands.jsonl` and of `command-outcomes.jsonl`.
    pub commands: String,
    pub outcomes: String,
    /// The `edit-committed` payload of each note's delivery, by which a view reads it back.
    pub committed: Vec<Value>,
    /// The id the next envelope takes, which is where the driver's cursor stands.
    pub next: usize,
}

/// `bytes` of envelopes to `node` from id `first` on, `notes` of them each one note answered
/// `queued` and the rest amendments applied.
pub fn command_queue(
    prose: &mut dyn FnMut(usize) -> String,
    first: usize,
    node: &str,
    bytes: usize,
    notes: usize,
) -> CommandQueue {
    let mut queue = CommandQueue {
        commands: String::new(),
        outcomes: String::new(),
        committed: Vec::new(),
        next: first,
    };
    let put = |queue: &mut CommandQueue, command: &Value, outcome: &str| {
        let id = queue.next;
        let envelope = json!({"id": id, "author": "planner", "commands": [command]});
        let result = json!({"index": 0, "op": command["op"], "outcome": outcome});
        let answered = json!({"id": id, "applied": true, "results": [result]});
        queue.commands += &format!("{envelope}\n");
        queue.outcomes += &format!("{answered}\n");
        queue.next += 1;
        id
    };
    for _ in 0..notes {
        let text = prose(500);
        let command = json!({"op": "note", "id": node, "addressee": "worker", "text": text,
            "deliver": "next"});
        let envelope = put(&mut queue, &command, "queued");
        queue.committed.push(json!({
            "author": "planner", "command": command, "envelope": envelope,
            "operations": [{"kind": "note-delivered", "node": node, "addressee": "worker",
                "text": text, "reached": "carried", "envelope": envelope, "index": 0}],
            "operation_kinds": ["note-delivered"],
        }));
    }
    while queue.commands.len() < bytes {
        let text = format!(
            "## What\nDo {node}.\n{}\n\n## Acceptance criteria\n- {node} is done.",
            prose(12_000)
        );
        let amend = json!({"op": "amend", "id": node, "text": text});
        put(&mut queue, &amend, "applied");
    }
    queue
}
