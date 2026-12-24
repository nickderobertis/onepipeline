//! An envelope reviewer, as `onepipeline start --envelope-reviewer` names one.
//!
//! **Not a double for anything in this stack**, for the reason the sibling
//! `node-validator` is not: the hook's whole promise is that a command the
//! *host* names is run over a document this crate has never seen, and the host's
//! own reviewer is a plan-quality review of the edit against the run's goal. So
//! what stands here is a real reviewer — it reads the envelope off its stdin the
//! way the contract says one does, decides, and answers with an exit status and
//! its own words on stderr.
//!
//! It is scripted from the same directory the sibling doubles are:
//!
//!   `reviewer.refuse`    present → refuse every envelope, declaring the node it
//!                        objected to and then naming itself and this file's
//!                        text on stderr; absent → accept
//!   `reviewer.objection` present → declare exactly these lines instead, verbatim,
//!                        an empty file declaring nothing at all; absent → declare
//!                        the first node the envelope changes
//!   `reviewer.chatter`   present → write this file's text to **stderr** before
//!                        answering, the way a review that narrates what it
//!                        checked does
//!   `reviewer.silent`    present → refuse without saying anything, which is the
//!                        answer a caller still has to be able to act on
//!   `reviewer.flood`     present → after refusing, write this many bytes more to
//!                        stderr, the way a review that dumps its whole trace
//!                        does; the caller's refusal must not grow with it
//!   `reviewer.approved-task` present → refuse every envelope changing a node
//!                        whose `task` is not this file's text exactly, declaring
//!                        that node: a host's review that a task still renders as
//!                        it was approved
//!
//! It names itself in every refusal, so a journey about which of three names a
//! launch resolved reads the answer off `onepipeline reply`'s own stderr. Every
//! invocation is also recorded to `reviewer.jsonl`, carrying the name and the
//! envelope as it arrived, which is the only witness there is to *what crossed
//! the stdin*.

use std::io::Read;

use onepipeline_testfakes as fake;
use serde::Deserialize;

/// A word this boundary accepts as a name — a node id, or an op.
///
/// Blank names nothing a reviewer could be about, so it is not a value these
/// types can hold: the check happens where the document is read, and every later
/// line has a name or the program never got here.
#[derive(Debug)]
struct Named(String);

impl<'de> Deserialize<'de> for Named {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let written = String::deserialize(deserializer)?;
        match written.trim().is_empty() {
            true => Err(serde::de::Error::custom(
                "an envelope crossed naming something blank, which is nothing this reviewer \
                 could review",
            )),
            false => Ok(Self(written)),
        }
    }
}

/// The ops a change may arrive under.
///
/// A closed set rather than a string: the caller lists a node under exactly the
/// ops entry 45 of the divergence record names, so an op outside them is a seam
/// that moved, and a reviewer that read it anyway would let a journey pass on a
/// document nothing checked.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "lowercase")]
enum ChangeOp {
    Add,
    Retry,
    Amend,
    Requeue,
    Reparent,
}

impl ChangeOp {
    /// The op as the wire spells it, which is how this reviewer records it.
    fn wire(&self) -> &'static str {
        match self {
            Self::Add => "add",
            Self::Retry => "retry",
            Self::Amend => "amend",
            Self::Requeue => "requeue",
            Self::Reparent => "reparent",
        }
    }
}

/// One node the envelope introduces or changes, with the op that produced it.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ChangedNode {
    op: ChangeOp,
    node: OfferedNode,
}

/// A node as it crosses the reviewer's stdin: the whole plan node, because a
/// plan-quality review reads the prose it is about to judge.
///
/// The three fields a review is actually about are named and each is refused
/// blank — a node with an empty id, an empty persona, or an empty task states
/// nothing a reviewer could judge, and reading one anyway would let a journey
/// pass on a document nothing checked. Everything else a node carries is kept as
/// written, because this is a host's reviewer and a host reads the whole node.
#[derive(Debug, Deserialize)]
struct OfferedNode {
    id: Named,
    #[serde(default)]
    persona: Option<Named>,
    #[serde(default)]
    task: Option<Named>,
    #[serde(flatten)]
    rest: serde_json::Map<String, serde_json::Value>,
}

impl OfferedNode {
    /// The node as this reviewer records it, which is the node as it arrived.
    fn recorded(&self) -> serde_json::Value {
        let named = [("persona", &self.persona), ("task", &self.task)]
            .into_iter()
            .filter_map(|(key, held)| {
                held.as_ref()
                    .map(|value| (key, serde_json::Value::from(value.0.clone())))
            });
        beside(
            std::iter::once(("id", serde_json::Value::from(self.id.0.clone())))
                .chain(named)
                .collect(),
            &self.rest,
        )
    }
}

/// One document's fields put back the way they crossed: the named ones, and
/// everything else beside them rather than under a key of this program's own.
fn beside(
    named: Vec<(&str, serde_json::Value)>,
    rest: &serde_json::Map<String, serde_json::Value>,
) -> serde_json::Value {
    let mut document = serde_json::Map::new();
    for (key, value) in named {
        document.insert(key.into(), value);
    }
    document.extend(rest.clone());
    serde_json::Value::Object(document)
}

/// The plan schema this reviewer was written against.
///
/// A literal rather than the crate's own constant, deliberately: this program is
/// a **host's**, and a host has this crate's plan schema written down in its own
/// rules rather than linked from it. So a plan arriving at another version is a
/// wire contract that moved under a host that was never told, which is a thing
/// the journeys should fail on loudly — and when this crate bumps the plan
/// schema, this line is one of the places that has to be brought along.
const REVIEWED_PLAN_SCHEMA: u32 = 3;

/// How this reviewer declares the node it objected to.
///
/// A literal rather than the caller's own constant, for the reason
/// [`REVIEWED_PLAN_SCHEMA`] is one: this program is a **host's**, and a host has
/// the line it is required to write down in its own rules rather than linked
/// from the crate that reads it. A caller that moved the prefix would stop
/// recognising every declaration this reviewer makes, which is a thing the
/// journeys should fail on loudly.
const OBJECTION_PREFIX: &str = "objection:";

/// A plan's schema version, as this boundary accepts one.
///
/// The version is what says the rest of the document means what this reviewer
/// reads it as, so a document declaring one this program does not know is
/// refused where it is read rather than reviewed as though it said something
/// else.
#[derive(Debug)]
struct PlanSchema(u32);

impl<'de> Deserialize<'de> for PlanSchema {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let declared = u32::deserialize(deserializer)?;
        match declared == REVIEWED_PLAN_SCHEMA {
            true => Ok(Self(declared)),
            false => Err(serde::de::Error::custom(format!(
                "a plan crossed at schema {declared}, and this reviewer reads \
                 {REVIEWED_PLAN_SCHEMA}"
            ))),
        }
    }
}

/// The plan the edits are being made into, as it crosses.
///
/// Its two required fields are required here rather than defaulted: a plan
/// arriving without a schema version, or without the tasks a review is about, is
/// a seam that broke rather than a plan that states neither, and a reviewer that
/// read it anyway would let a journey pass on a document nothing checked. The
/// rest of the plan is kept as written, because a host's review reads the whole
/// document and this fixture is not the place to restate the plan schema.
#[derive(Debug, Deserialize)]
struct ReviewedPlan {
    schema_version: PlanSchema,
    tasks: Vec<OfferedNode>,
    #[serde(flatten)]
    rest: serde_json::Map<String, serde_json::Value>,
}

/// The envelope under review, as the contract states the document.
///
/// Closed at the top level: this is the document the crate under test writes,
/// and a key it grew that nothing here reads is a seam that moved silently.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct EnvelopeUnderReview {
    #[serde(default)]
    goal: Option<Named>,
    changes: Vec<ChangedNode>,
    plan: ReviewedPlan,
}

impl EnvelopeUnderReview {
    /// The envelope as this reviewer records it, which is the envelope as it
    /// arrived: every field back where the document had it, the plan's own
    /// included, and a field the document omitted omitted here too — an envelope
    /// stating no goal and one stating a null goal are different documents, and
    /// recording the first as the second would have this reviewer witnessing a
    /// field the caller never wrote.
    fn recorded(&self) -> serde_json::Value {
        let goal = self
            .goal
            .as_ref()
            .map(|goal| ("goal", serde_json::Value::from(goal.0.clone())));
        let changes = self
            .changes
            .iter()
            .map(|change| serde_json::json!({"op": change.op.wire(), "node": change.node.recorded()}))
            .collect::<Vec<_>>();
        let plan = beside(
            vec![
                (
                    "schema_version",
                    serde_json::Value::from(self.plan.schema_version.0),
                ),
                (
                    "tasks",
                    serde_json::Value::from(
                        self.plan
                            .tasks
                            .iter()
                            .map(OfferedNode::recorded)
                            .collect::<Vec<_>>(),
                    ),
                ),
            ],
            &self.plan.rest,
        );
        beside(
            goal.into_iter()
                .chain([
                    ("changes", serde_json::Value::from(changes)),
                    ("plan", plan),
                ])
                .collect(),
            &serde_json::Map::new(),
        )
    }

    /// The node a refusal is about: the first this envelope changes, and none
    /// for an envelope that changes none — there the objection is to the plan
    /// the edits leave behind and there is no node to declare.
    fn objection(&self) -> Option<&str> {
        self.changes.first().map(|change| change.node.id.0.as_str())
    }
}

fn main() -> std::process::ExitCode {
    let dir = fake::script_dir();

    // The name this copy of the program was invoked as, which is the command the
    // launch resolved. Three names for one program is how a journey tells the
    // flag's reviewer from the environment's and from the config's.
    let invoked_as = std::env::args()
        .next()
        .map(|argv0| {
            std::path::Path::new(&argv0)
                .file_stem()
                .map(|stem| stem.to_string_lossy().into_owned())
                .unwrap_or(argv0)
        })
        .unwrap_or_else(|| "unknown".to_string());

    let mut document = String::new();
    if let Err(error) = std::io::stdin().read_to_string(&mut document) {
        fake::fail(&format!("cannot read the envelope on stdin: {error}"));
    }
    let envelope: EnvelopeUnderReview = match serde_json::from_str(&document) {
        Ok(envelope) => envelope,
        Err(error) => {
            eprintln!("the envelope did not cross as one document: {error}: {document}");
            return std::process::ExitCode::from(1);
        }
    };
    fake::append(
        &dir.join("reviewer.jsonl"),
        &serde_json::json!({"as": invoked_as, "envelope": envelope.recorded()}).to_string(),
    );

    // A reviewer that narrates is ordinary — a review says what it checked — and
    // the narration goes to stderr, because stdout is the verdict.
    if let Some(chatter) = scenario(&dir.join("reviewer.chatter")) {
        eprintln!("{}", chatter.trim());
    }
    // A reviewer is a hook in behaviour: it passes by printing the document it
    // was given. `reviewer.empty` passes in the older protocol, printing nothing,
    // and `reviewer.rewrite` prints a changed document; each is read as no verdict.
    if marker(&dir.join("reviewer.empty")) {
        return std::process::ExitCode::SUCCESS;
    }
    if marker(&dir.join("reviewer.rewrite")) {
        println!("{{\"rewritten\":true}}");
        return std::process::ExitCode::SUCCESS;
    }

    // A reviewer that refuses without saying anything is still an answer the
    // caller has to act on, and what it must not do is read the silence as a
    // verdict.
    if marker(&dir.join("reviewer.silent")) {
        return std::process::ExitCode::from(5);
    }

    if let Ok(approved) = std::fs::read_to_string(dir.join("reviewer.approved-task")) {
        if let Some(changed) = envelope.changes.iter().find(|change| {
            change.node.task.as_ref().map(|task| task.0.as_str()) != Some(approved.as_str())
        }) {
            eprintln!("{OBJECTION_PREFIX} {}", changed.node.id.0);
            eprintln!(
                "{invoked_as}: node '{}' does not carry its approved task",
                changed.node.id.0
            );
            return std::process::ExitCode::from(1);
        }
    }

    match scenario(&dir.join("reviewer.refuse")) {
        Some(reason) => {
            // The node it objected to, declared where the caller reads it, and
            // then the sentence a manager does: an envelope is no longer one
            // command, so a refusal that declared none would leave a manager
            // reading it with nothing to look at.
            for line in declaration(&dir, &envelope) {
                eprintln!("{line}");
            }
            eprintln!("{invoked_as}: {}", reason.trim());
            flood(&dir);
            std::process::ExitCode::from(1)
        }
        None => {
            print!("{document}");
            std::process::ExitCode::SUCCESS
        }
    }
}

/// What this reviewer declares it objected to, before its own sentence.
///
/// Ordinarily the first node the envelope changes: a review that refuses an edit
/// refuses it over something, and the caller can only report which node if the
/// reviewer says. A scenario may state the lines instead, verbatim, which is how
/// a journey drives a reviewer that declares a name the envelope does not carry,
/// two nodes at once, or nothing at all — three answers the caller has to tell
/// apart.
fn declaration(dir: &std::path::Path, envelope: &EnvelopeUnderReview) -> Vec<String> {
    match scenario(&dir.join("reviewer.objection")) {
        Some(scripted) => scripted
            .lines()
            .filter(|line| !line.trim().is_empty())
            .map(str::to_string)
            .collect(),
        None => envelope
            .objection()
            .map(|id| vec![format!("{OBJECTION_PREFIX} {id}")])
            .into_iter()
            .flatten()
            .collect(),
    }
}

/// Whether one scenario marker is set.
///
/// Set is a file that is there and absent is `NotFound`, and nothing else is
/// either: a marker whose state this program cannot read is a scenario it does
/// not know, and answering "absent" to that runs the ordinary path where a
/// journey asked for a silent refusal.
fn marker(path: &std::path::Path) -> bool {
    match std::fs::metadata(path) {
        Ok(found) if found.is_file() => true,
        Ok(_) => fake::fail(&format!(
            "{} is not a file, so what it scripts cannot be read",
            path.display()
        )),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
        Err(error) => fake::fail(&format!(
            "{} is there and this reviewer cannot read its state ({error}), so whether it \
             scripts this run is unknown rather than unset",
            path.display()
        )),
    }
}

/// The largest trace a scenario may ask this reviewer to dump.
///
/// Two orders of magnitude past the loudest journey and three past the caller's
/// own `MAX_HOOK_STDERR`, so every scenario worth writing fits under it — and a
/// file asking for more is a typo rather than a louder reviewer, which is worth
/// saying before this program allocates it.
const MAX_FLOOD_BYTES: usize = 1 << 20;

/// Write as much further stderr as the scenario asks for.
///
/// A review that dumps its whole trace after the sentence that matters is
/// ordinary, and what the caller must not do is hold all of it or put all of it
/// in front of a manager. The count is this program's input and is read as one:
/// a value that is not a number of bytes, or one past [`MAX_FLOOD_BYTES`], is a
/// misconfigured scenario rather than a run of zero.
fn flood(dir: &std::path::Path) {
    let Some(asked) = scenario(&dir.join("reviewer.flood")) else {
        return;
    };
    let Ok(bytes) = asked.trim().parse::<usize>() else {
        fake::fail(&format!(
            "reviewer.flood holds {:?}, which is not a number of bytes",
            asked.trim()
        ));
    };
    if bytes > MAX_FLOOD_BYTES {
        fake::fail(&format!(
            "reviewer.flood asks for {bytes} bytes of trace, past the {MAX_FLOOD_BYTES} this \
             reviewer will write; a scenario needs far less to prove a refusal stays bounded"
        ));
    }
    eprintln!("{}", "x".repeat(bytes));
}

/// What one scenario file states, or `None` when that scenario is simply not
/// set.
///
/// Read exactly as the sibling validator reads its own, and for the same reason:
/// the file not being there is the scenario being off, and every *other* way a
/// read can fail is a scenario set to something unreadable, which is not the
/// same answer. Folded together they would be, and the fold is fail-open — an
/// unreadable `reviewer.refuse` would fall through to accepting the envelope, so
/// a journey about refusal would pass having proved the opposite.
fn scenario(path: &std::path::Path) -> Option<String> {
    match std::fs::read_to_string(path) {
        Ok(text) => Some(text),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => fake::fail(&format!(
            "{} is there and this reviewer cannot read it ({error}), so what it scripts \
             is unknown rather than unset",
            path.display()
        )),
    }
}
