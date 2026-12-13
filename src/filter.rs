//! The shared event-filter grammar, and this library's two uses of it.
//!
//! One grammar across the stack — `{include, exclude}` over `source`, a `kind`
//! glob on the kebab-case wire string, and the reserved labels `run_id`, `node`,
//! `step`, `member`, `persona`. Like the [envelope](crate::event::Envelope)
//! beside it, the filter and its matcher are the `onemessagebus` core's generic
//! types over [`crate::vocabulary`], re-exported here at the paths this crate
//! has always published them at, and `tests/contract.rs` drives the grammar
//! committed in `docs/contract.md` through them. Each sibling declares the same
//! grammar over its own vocabulary, so a filter crosses to one of them at its
//! JSON form rather than as a shared Rust value. What stays this crate's is its
//! policy: the launch config, the block naming each source's filter and the
//! read-time profiles, and the profiles it ships.
//!
//! `onepipeline` uses it twice, and the two are not the same thing:
//!
//! - **Source filters** ([`Filters::agentgraph`], [`Filters::vcs`]) are passed
//!   through to the libraries that own those streams — `oneagentgraph`'s
//!   `--event-filter` and `onevcs`'s filtered `EventStream` — so a run stops
//!   paying to relay events nobody will read. They decide what enters the run's
//!   merged store, and they are declared once, at launch.
//! - **Read-time profiles** ([`Filters::profiles`]) shape what one reader is
//!   shown. They never touch the store, so two readers of the same run see the
//!   same events differently and neither loses any.

use std::collections::BTreeMap;
use std::num::NonZeroU64;
use std::path::Path;

use serde::{Deserialize, Deserializer, Serialize};

use crate::error::{Error, Result};
use crate::event::Source;

pub use crate::vocabulary::{EventFilter, Matcher};

/// The profile `next` and `monitor` read through when a caller names none.
pub const DEFAULT_PROFILE: &str = "planner";

/// The profile that shows the detailed activity the default one leaves out:
/// the whole merged stream, which is what an observer of a run reads.
pub const DETAILED_PROFILE: &str = "detailed";

/// The launch-config schema version this build **writes**.
///
/// **9** since a launch names the pool-maintenance schedule its idle driver
/// sweeps on: `maintenance_config` is a key versions 1 to 8 never had, so a
/// document carrying it is a different document and says so. **8** named the
/// command run before every node dispatch to refresh that child's environment:
/// `dispatch_env_hook` and `dispatch_env_hook_timeout`. **7** declared the
/// `onemessagebus` configuration a run's channel is kept under and the bar its
/// envelope reviewer judges against — `bus_config` and `envelope_reviewer_bar` —
/// and **6** the commands a run fires when it ends — `success_hook`,
/// `failure_hook` and `hook_timeout`. **10** adds the ordered node and dag
/// graph override lists, **11** the template a lifecycle node's branch is
/// named from, `branch_template`, **12** the host's template root and the
/// rendered-only check, `template_root` and `require_rendered`, **13** the
/// graph a review comment's reply is drafted by, `review_reply_graph`, and **14**
/// the checks a launch is refused by and the hook a live edit is offered to,
/// `checks` and `plan_edit_hook`, **15** whether a launch continues a `done` node whose
/// task changed since it settled rather than redoing it, `keep_changed`, **16** what the
/// write-back shows a draft waiting on its author as, `writeback`, and **17** the context size
/// above which a redone draft's continued worker conversation is compacted first,
/// `resume_compact_above_tokens`.
pub const LAUNCH_CONFIG_SCHEMA_VERSION: u32 = 17;

/// Every launch-config version this build **reads**, newest first.
///
/// The same rule the plan schema is read by, and for the same reason: a config
/// is a file an operator wrote at a version, and what each version added is
/// keyed to the version the document declares. An earlier config is a complete
/// document — a version-1 one says nothing about drafting, a version-2 one says
/// nothing about validating a node, a version-3 one says nothing about
/// reviewing an envelope, a version-4 one says nothing about the write-back's
/// budget, a version-5 one says nothing about a run-end hook, a version-6 one
/// says nothing about the bus or a reviewer's bar, a version-7 one says nothing
/// about a dispatch-env hook, a version-8 one says nothing about a maintenance
/// schedule, a version-9 one says nothing about graph overrides, and a
/// version-10 one says nothing about a branch-name template, a version-11
/// one says nothing about templates, a version-12 one says nothing about a
/// reply drafter, a version-13 one says nothing about launch checks or a
/// plan-edit hook, a version-14 one says nothing about keeping changed work, a version-15
/// one says nothing about the write-back's review stops, and a version-16 one says nothing about
/// compacting a continued conversation, which is what a launch naming none of them means — and
/// naming a later key there is refused by that field's name**, exactly as a key
/// no version ever had is.
pub const LAUNCH_CONFIG_SCHEMA_VERSIONS_READ: [u32; 17] = [
    LAUNCH_CONFIG_SCHEMA_VERSION,
    16,
    15,
    14,
    13,
    12,
    11,
    10,
    9,
    8,
    7,
    6,
    5,
    4,
    3,
    2,
    1,
];

const OVERRIDE_LIST_SCHEMA_VERSION: u32 = 10;

/// Each key younger than the schema itself: the version it arrived at, and
/// whether a blank value is refused.
///
/// A table rather than a comparison against [`LAUNCH_CONFIG_SCHEMA_VERSION`]:
/// asked that way, every earlier key becomes refused the moment the schema
/// version moves again, and a version-2 config naming the drafting graph
/// version 2 introduced would start being turned down by the bump that added an
/// unrelated key.
///
/// The blank rule is **per key and not per schema**, for the same reason. It is
/// the two hook keys' and the budget's: each was refused-when-blank from the
/// version it arrived at, so no config on disk carries a blank one and refusing
/// it costs nobody a launch that used to work. `pr_author_graph` has shipped since version 2 and a document
/// already written may carry a blank one; whatever that meant then it goes on
/// meaning, because a build that started refusing it would break a config over
/// a key the operator did not change. What it means is settled where the value
/// is *read* rather than here: `driver::start` reads a blank drafting graph as
/// naming none, which is what the document omitting the key says.
///
/// The two run-end hook commands are kept blank from the version they arrived
/// at, deliberately unlike the validator and the reviewer: the contract states a
/// blank hook as this launch saying it has none, so `driver::start` reads it the
/// way it reads a blank drafting graph. Their timeout is a number, and a blank
/// number is the half-written decision the budget's is. The dispatch-env hook
/// and its timeout are read on exactly those two terms, and so is the
/// maintenance schedule: the contract states a blank value, flag or key, as this
/// launch saying it has none.
const KEYS_BY_VERSION: &[(&str, u32, BlankValue)] = &[
    ("pr_author_graph", 2, BlankValue::Kept),
    ("node_validator", 3, BlankValue::Refused),
    ("envelope_reviewer", 4, BlankValue::Refused),
    (WRITEBACK_ITEM_BUDGET_KEY, 5, BlankValue::Refused),
    ("success_hook", 6, BlankValue::Kept),
    ("failure_hook", 6, BlankValue::Kept),
    (HOOK_TIMEOUT_KEY, 6, BlankValue::Refused),
    ("envelope_reviewer_bar", 7, BlankValue::Refused),
    ("bus_config", 7, BlankValue::Refused),
    ("dispatch_env_hook", 8, BlankValue::Kept),
    (DISPATCH_ENV_HOOK_TIMEOUT_KEY, 8, BlankValue::Refused),
    (crate::maintenance::KEY, 9, BlankValue::Kept),
    ("node_sets", OVERRIDE_LIST_SCHEMA_VERSION, BlankValue::Kept),
    ("dag_sets", OVERRIDE_LIST_SCHEMA_VERSION, BlankValue::Kept),
    (
        crate::branchname::KEY,
        crate::branchname::CONFIG_SCHEMA_VERSION,
        BlankValue::Kept,
    ),
    (
        crate::templates::ROOT_KEY,
        crate::templates::CONFIG_SCHEMA_VERSION,
        BlankValue::Refused,
    ),
    (
        crate::templates::REQUIRE_RENDERED_KEY,
        crate::templates::CONFIG_SCHEMA_VERSION,
        BlankValue::Refused,
    ),
    (REVIEW_REPLY_GRAPH_KEY, 13, BlankValue::Kept),
    (
        CHECKS_KEY,
        LAUNCH_CHECKS_SCHEMA_VERSION,
        BlankValue::Refused,
    ),
    (
        PLAN_EDIT_HOOK_KEY,
        LAUNCH_CHECKS_SCHEMA_VERSION,
        BlankValue::Refused,
    ),
    (
        KEEP_CHANGED_KEY,
        KEEP_CHANGED_SCHEMA_VERSION,
        BlankValue::Refused,
    ),
    (WRITEBACK_KEY, WRITEBACK_SCHEMA_VERSION, BlankValue::Refused),
    (
        RESUME_COMPACT_KEY,
        RESUME_COMPACT_SCHEMA_VERSION,
        BlankValue::Refused,
    ),
];

/// The launch-config version that added `resume_compact_above_tokens`.
const RESUME_COMPACT_SCHEMA_VERSION: u32 = 17;

/// The launch-config key naming the context size above which a redone draft's continued
/// worker conversation is compacted before its first turn.
const RESUME_COMPACT_KEY: &str = "resume_compact_above_tokens";

/// Read `resume_compact_above_tokens` as the positive whole number of tokens it is: zero, a
/// negative or fractional number, a string and a blank are each refused by the key's name.
fn compact_above_tokens<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> std::result::Result<Option<NonZeroU64>, D::Error> {
    struct Tokens;
    impl Tokens {
        fn refused<E: serde::de::Error>(held: &dyn std::fmt::Display) -> E {
            E::custom(format!(
                "`{RESUME_COMPACT_KEY}` holds {held}, which is not a positive whole number of \
                 tokens — give it one, or leave the key out to compact nothing"
            ))
        }
    }
    impl<'de> serde::de::Visitor<'de> for Tokens {
        type Value = Option<NonZeroU64>;
        fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            formatter.write_str("a positive whole number of tokens")
        }
        fn visit_u64<E: serde::de::Error>(
            self,
            tokens: u64,
        ) -> std::result::Result<Self::Value, E> {
            NonZeroU64::new(tokens)
                .map(Some)
                .ok_or_else(|| Self::refused(&tokens))
        }
        fn visit_i64<E: serde::de::Error>(
            self,
            tokens: i64,
        ) -> std::result::Result<Self::Value, E> {
            match u64::try_from(tokens) {
                Ok(tokens) => self.visit_u64(tokens),
                Err(_) => Err(Self::refused(&tokens)),
            }
        }
        fn visit_f64<E: serde::de::Error>(
            self,
            tokens: f64,
        ) -> std::result::Result<Self::Value, E> {
            Err(Self::refused(&tokens))
        }
        fn visit_bool<E: serde::de::Error>(
            self,
            held: bool,
        ) -> std::result::Result<Self::Value, E> {
            Err(Self::refused(&held))
        }
        fn visit_str<E: serde::de::Error>(self, text: &str) -> std::result::Result<Self::Value, E> {
            if text.trim().is_empty() {
                return Err(E::custom(refused_blank(RESUME_COMPACT_KEY)));
            }
            Err(Self::refused(&format!("{text:?}")))
        }
        fn visit_unit<E: serde::de::Error>(self) -> std::result::Result<Self::Value, E> {
            Err(E::custom(refused_blank(RESUME_COMPACT_KEY)))
        }
        fn visit_none<E: serde::de::Error>(self) -> std::result::Result<Self::Value, E> {
            self.visit_unit()
        }
        fn visit_some<D2: Deserializer<'de>>(
            self,
            deserializer: D2,
        ) -> std::result::Result<Self::Value, D2::Error> {
            deserializer.deserialize_any(self)
        }
    }
    deserializer.deserialize_any(Tokens)
}

/// The launch-config version that added `writeback`.
const WRITEBACK_SCHEMA_VERSION: u32 = 16;

/// The launch-config key holding what the write-back shows a review stop as.
const WRITEBACK_KEY: &str = "writeback";

/// The status a node that stopped for review is shown under on its plan's board, where the
/// launch config may choose one.
///
/// Only a draft waiting on its **author** is chosen this way — `change-draft`,
/// `change-review-draft` and `change-review-draft-unchecked` — because a team reads a review
/// column two ways: someone other than the author may review now, or the work is finished and
/// its author reviews next. A `change-open` change is always shown `in-review`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum AuthorDraft {
    /// `in-review`: shown in the board's review column, or `done` on a board without one.
    #[default]
    #[serde(rename = "in-review")]
    InReview,
    /// `in-progress`: shown as work still under way.
    #[serde(rename = "in-progress")]
    InProgress,
}

impl AuthorDraft {
    /// Every value a launch config may name, as it names them.
    const NAMES: [&'static str; 2] = ["in-review", "in-progress"];
}

/// What one review-stop setting says: `review_stop: {author_draft: <word>}`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReviewStop {
    /// The status a draft waiting on its author is shown under, where this setting names one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author_draft: Option<AuthorDraft>,
}

/// What a launch config says for the plans homed in one store source.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WritebackSource {
    /// This source's own review-stop setting, which wins over the launch config's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review_stop: Option<ReviewStop>,
}

/// The launch config's `writeback` block: how the settlement write-back shows a node that
/// stopped for review.
///
/// `review_stop.author_draft` holds for every plan, and `sources.<source>.review_stop.author_draft`
/// for a plan homed in that source, winning over the first. Naming neither reads as
/// [`AuthorDraft::InReview`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WritebackConfig {
    /// The setting for every plan.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review_stop: Option<ReviewStop>,
    /// Each source's own setting, by the store source's name.
    // llmlint: ignore[invalid_states_unrepresentable] a store source's name as the launch config document wrote it, compared only against the source of the run's home; the store's own `SourceName` validates names the store configures, and a name here that no source configures is one no plan is homed in, so it changes nothing.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub sources: BTreeMap<String, WritebackSource>,
}

impl WritebackConfig {
    /// Whether this block says nothing, which is what a document omitting it says.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.review_stop.is_none() && self.sources.is_empty()
    }

    /// The status a draft waiting on its author is shown under on a board homed in `source`:
    /// that source's own setting, else the launch config's, else [`AuthorDraft::InReview`].
    #[must_use]
    pub fn author_draft_for(&self, source: &str) -> AuthorDraft {
        self.sources
            .get(source)
            .and_then(|own| own.review_stop.as_ref())
            .and_then(|stop| stop.author_draft)
            .or_else(|| self.review_stop.as_ref().and_then(|stop| stop.author_draft))
            .unwrap_or_default()
    }
}

/// Refuse an `author_draft` that is not one of the two words, naming the key it is under —
/// read off the document as written, before its typed reading, so the refusal names the whole
/// path rather than only the word serde could not place.
fn check_author_drafts(written: &serde_json::Value) -> std::result::Result<(), String> {
    let Some(block) = written.get(WRITEBACK_KEY) else {
        return Ok(());
    };
    let mut settings = vec![(
        format!("{WRITEBACK_KEY}.review_stop.author_draft"),
        block.get("review_stop"),
    )];
    if let Some(serde_json::Value::Object(sources)) = block.get("sources") {
        for (source, own) in sources {
            settings.push((
                format!("{WRITEBACK_KEY}.sources.{source}.review_stop.author_draft"),
                own.get("review_stop"),
            ));
        }
    }
    for (key, stop) in settings {
        let Some(value) = stop.and_then(|stop| stop.get("author_draft")) else {
            continue;
        };
        if !value
            .as_str()
            .is_some_and(|word| AuthorDraft::NAMES.contains(&word))
        {
            return Err(format!(
                "`{key}` is {value}, and it is one of `{}` (the default) or `{}`",
                AuthorDraft::NAMES[0],
                AuthorDraft::NAMES[1]
            ));
        }
    }
    Ok(())
}

/// The launch-config version that added `keep_changed`.
const KEEP_CHANGED_SCHEMA_VERSION: u32 = 15;

/// The launch-config key saying a launch continues every `done` node whose task changed.
const KEEP_CHANGED_KEY: &str = "keep_changed";

/// The launch-config version that added `checks` and `plan_edit_hook`.
const LAUNCH_CHECKS_SCHEMA_VERSION: u32 = 14;

/// The launch-config key naming the checks a launch is refused by.
const CHECKS_KEY: &str = "checks";

/// The launch-config key naming the hook a live edit is offered to.
const PLAN_EDIT_HOOK_KEY: &str = "plan_edit_hook";

/// How long a plan-edit hook is awaited where its launch says nothing: ten minutes.
pub const DEFAULT_PLAN_EDIT_HOOK_TIMEOUT_SECONDS: NonZeroU64 = match NonZeroU64::new(600) {
    Some(seconds) => seconds,
    None => unreachable!(),
};

/// A program and its arguments, run with no shell: never empty, and its program never
/// blank.
///
/// What a launch config's `checks` entries and its `plan_edit_hook`'s `command` are, written
/// in a document as one list of words. A list naming no program is refused where the
/// document is read, so an argv that can be held is one that can be started.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "Vec<String>", into = "Vec<String>")]
pub struct Argv {
    program: String,
    arguments: Vec<String>,
}

impl Argv {
    /// The argv `words` spell: the first is the program, the rest its arguments.
    ///
    /// # Errors
    ///
    /// [`Error::Invalid`] for `words` that are empty or whose first is blank.
    pub fn new(words: Vec<String>) -> Result<Self> {
        let mut words = words.into_iter();
        match words.next() {
            Some(program) if !program.trim().is_empty() => Ok(Self {
                program,
                arguments: words.collect(),
            }),
            _ => Err(Error::Invalid(NAMES_NO_PROGRAM.to_owned())),
        }
    }

    /// The program.
    pub fn program(&self) -> &str {
        &self.program
    }

    /// Its arguments, after the program.
    pub fn arguments(&self) -> &[String] {
        &self.arguments
    }

    /// The program as it is spawned from `dir`: a relative path naming a file — one with a
    /// separator in it — taken against `dir`, and anything else, a bare name looked up on
    /// `PATH` included, as written.
    ///
    /// Said here rather than left to the host, because a relative program under a child's
    /// own working directory is resolved against the parent's on one platform and the
    /// child's on another: a command or hook a launch names beside itself is the file beside
    /// that launch, wherever the process starting it stands.
    pub(crate) fn program_from(&self, dir: &std::path::Path) -> std::path::PathBuf {
        let program = std::path::Path::new(&self.program);
        let names_a_file = self.program.contains('/') || self.program.contains('\\');
        if program.is_relative() && names_a_file && !dir.as_os_str().is_empty() {
            dir.join(program)
        } else {
            program.to_path_buf()
        }
    }

    /// Every word, the program first, joined by one space: how a refusal names it.
    pub(crate) fn spelled(&self) -> String {
        std::iter::once(self.program.as_str())
            .chain(self.arguments.iter().map(String::as_str))
            .collect::<Vec<_>>()
            .join(" ")
    }
}

impl TryFrom<Vec<String>> for Argv {
    type Error = String;

    fn try_from(words: Vec<String>) -> std::result::Result<Self, String> {
        Self::new(words).map_err(|_| NAMES_NO_PROGRAM.to_owned())
    }
}

impl From<Argv> for Vec<String> {
    fn from(argv: Argv) -> Self {
        std::iter::once(argv.program)
            .chain(argv.arguments)
            .collect()
    }
}

/// What an argv naming no program is refused with: by the two keys that hold one.
const NAMES_NO_PROGRAM: &str = "names no program — each `checks` entry and `plan_edit_hook`'s \
                                `command` is the program to run followed by its arguments; give \
                                it one, or leave the key out to declare that this launch has none";

/// The ops a live edit offers a node to the plan-edit hook under, as its document's `op`.
pub const PLAN_EDIT_HOOK_OPS: [&str; 4] = ["add", "retry", "requeue", "amend"];

/// The op `onepipeline plan review` offers a stored record to the plan-edit hook under.
pub const PLAN_EDIT_HOOK_REVIEW_OPS: [&str; 1] = ["review"];

/// Every `record.kind` a plan-edit hook's document can name: a task of the plan, its project,
/// and one of its outputs — a document `plan review` offers after the project.
pub const PLAN_EDIT_HOOK_RECORD_KINDS: [&str; 3] = ["task", "project", "document"];

/// Every field a plan-edit hook's document can carry, at every level, as one document whose
/// optional members are all present and whose lists each hold one entry — serialized from the
/// very types a hook is handed, so a reader can hold a statement of the document's shape to it.
#[must_use]
pub fn plan_edit_hook_document_fields() -> serde_json::Value {
    crate::planedit::every_field()
}

/// The command a launch offers every node a live edit introduces or changes to,
/// with the task that node's next dispatch would be given, before the edit is
/// applied.
///
/// The launch config's `plan_edit_hook` (schema 14), and `start`'s
/// `--plan-edit-hook <PATH>`, which names one executable and the default
/// timeout. Run once per such node with one JSON document on its stdin: exit `0`
/// passes it, `1` refuses it with its stderr as the reason, and any other exit
/// or the timeout is *could not be judged*. Either refusal refuses the whole
/// reply before anything is appended or applied.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlanEditHook {
    command: Argv,
    #[serde(
        default = "default_plan_edit_hook_timeout",
        deserialize_with = "plan_edit_hook_timeout"
    )]
    timeout_seconds: NonZeroU64,
}

impl PlanEditHook {
    /// The hook spawning `command` — its program, then its arguments, with no shell — and
    /// awaited for `timeout_seconds` per node.
    ///
    /// # Errors
    ///
    /// [`Error::Invalid`] for a `command` that is empty or whose program is blank.
    pub fn new(command: Vec<String>, timeout_seconds: NonZeroU64) -> Result<Self> {
        Ok(Self {
            command: Argv::new(command)?,
            timeout_seconds,
        })
    }

    /// What the hook spawns.
    pub fn command(&self) -> &Argv {
        &self.command
    }

    /// The program the hook spawns.
    pub fn program(&self) -> &str {
        self.command.program()
    }

    /// The arguments it is spawned with, after the program.
    pub fn arguments(&self) -> &[String] {
        self.command.arguments()
    }

    /// How long one offer is awaited before the hook is stopped and the edit read as not
    /// judged.
    pub fn timeout_seconds(&self) -> NonZeroU64 {
        self.timeout_seconds
    }
}

fn default_plan_edit_hook_timeout() -> NonZeroU64 {
    DEFAULT_PLAN_EDIT_HOOK_TIMEOUT_SECONDS
}

/// A plan-edit hook's timeout, refused zero by its own name.
fn plan_edit_hook_timeout<'de, D: serde::Deserializer<'de>>(
    reader: D,
) -> std::result::Result<NonZeroU64, D::Error> {
    let seconds = u64::deserialize(reader)?;
    NonZeroU64::new(seconds).ok_or_else(|| {
        serde::de::Error::custom(
            "`plan_edit_hook.timeout_seconds` is zero, which no hook could answer within — \
             give it a positive number of seconds, or leave it out for 600",
        )
    })
}

/// The launch-config key naming the reply drafter's graph, spelled once for the
/// readers that refuse and resolve by it.
pub(crate) const REVIEW_REPLY_GRAPH_KEY: &str = "review_reply_graph";

/// The launch-config key naming the write-back's per-item budget, spelled once
/// for the two readers that refuse by it.
const WRITEBACK_ITEM_BUDGET_KEY: &str = "writeback_item_budget";

/// The launch-config key naming how long a run-end hook is awaited, spelled
/// once for the two readers that refuse by it.
const HOOK_TIMEOUT_KEY: &str = "hook_timeout";

/// The launch-config key naming how long the dispatch-env hook is awaited,
/// spelled once for the two readers that refuse by it.
const DISPATCH_ENV_HOOK_TIMEOUT_KEY: &str = "dispatch_env_hook_timeout";

/// How a document carries one of the keys [`KEYS_BY_VERSION`] names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Carried {
    Absent,
    Blank,
    Named,
}

impl Carried {
    fn text(value: Option<&str>) -> Self {
        match value {
            None => Self::Absent,
            Some(text) if text.trim().is_empty() => Self::Blank,
            Some(_) => Self::Named,
        }
    }
}

/// The refusal for a key present and holding nothing, by the key's own name.
///
/// A decision half-written: it reads as "this launch names one" everywhere
/// downstream. One sentence, whichever reader turns it down.
fn refused_blank(key: &str) -> String {
    format!(
        "`{key}` is present and names nothing — give it a value, or leave the key out to \
         declare that this launch has none"
    )
}

/// Read `writeback_item_budget` as the positive whole number of seconds it is.
///
/// Serde's own reading of a `u64` would take the key present and holding
/// nothing — `writeback_item_budget:` — as the document omitting it, which is the
/// half-written decision every other refused-when-blank key is turned down for,
/// and would accept zero, which is no budget at all. Both are refused here by the
/// key's name**, where the value is read, because a number has no blank for
/// [`LaunchConfig::load`]'s loop to see; the blank's sentence is the one that
/// loop uses, and zero's is the one the flag and the variable use.
fn item_budget<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> std::result::Result<Option<NonZeroU64>, D::Error> {
    deserializer.deserialize_any(PositiveSeconds {
        key: WRITEBACK_ITEM_BUDGET_KEY,
        unit: "seconds per item",
        default: crate::cli::DEFAULT_WRITEBACK_ITEM_BUDGET_SECONDS,
        zero: crate::writeback::refused_zero_budget,
    })
}

/// Read `hook_timeout` as the positive whole number of seconds it is.
///
/// On [`item_budget`]'s terms and for its reasons: serde's own reading would
/// take the key present and blank as omitted, and would accept zero — a timeout
/// that ends every hook before it has begun. Both are refused by the key's name.
fn hook_timeout<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> std::result::Result<Option<NonZeroU64>, D::Error> {
    deserializer.deserialize_any(PositiveSeconds {
        key: HOOK_TIMEOUT_KEY,
        unit: "seconds",
        default: crate::cli::DEFAULT_HOOK_TIMEOUT_SECONDS,
        zero: crate::hooks::refused_zero_timeout,
    })
}

/// Read `dispatch_env_hook_timeout` as the positive whole number of seconds it
/// is, on [`hook_timeout`]'s terms and for its reasons.
fn dispatch_env_hook_timeout<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> std::result::Result<Option<NonZeroU64>, D::Error> {
    deserializer.deserialize_any(PositiveSeconds {
        key: DISPATCH_ENV_HOOK_TIMEOUT_KEY,
        unit: "seconds",
        default: crate::cli::DEFAULT_DISPATCH_ENV_HOOK_TIMEOUT_SECONDS,
        zero: crate::dispatchenv::refused_zero_timeout,
    })
}

/// A launch-config key read as a positive whole number of seconds, refused by
/// its own name wherever it is anything else.
///
/// One reading for every such key, so a budget and a timeout cannot come to
/// refuse the same mistake in two different sentences.
struct PositiveSeconds {
    /// The key, as the refusal names it.
    key: &'static str,
    /// What one of the seconds is counted per, in the refusal's words.
    unit: &'static str,
    /// What a document leaving the key out takes.
    default: NonZeroU64,
    /// The sentence a zero is refused with, given the key's spelling — the one
    /// the flag refuses a zero with too.
    zero: fn(&str) -> String,
}

impl PositiveSeconds {
    fn refused<E: serde::de::Error>(&self, held: &dyn std::fmt::Display) -> E {
        E::custom(format!(
            "`{}` holds {held}, which is not a positive whole number of {} — give it one, or \
             leave the key out to take {} {}",
            self.key, self.unit, self.default, self.unit
        ))
    }
}

impl<'de> serde::de::Visitor<'de> for PositiveSeconds {
    type Value = Option<NonZeroU64>;

    fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "a positive whole number of {}", self.unit)
    }

    fn visit_u64<E: serde::de::Error>(self, seconds: u64) -> std::result::Result<Self::Value, E> {
        NonZeroU64::new(seconds)
            .map(Some)
            .ok_or_else(|| E::custom((self.zero)(&format!("`{}`", self.key))))
    }

    fn visit_i64<E: serde::de::Error>(self, seconds: i64) -> std::result::Result<Self::Value, E> {
        match u64::try_from(seconds) {
            Ok(seconds) => self.visit_u64(seconds),
            Err(_) => Err(self.refused(&seconds)),
        }
    }

    fn visit_f64<E: serde::de::Error>(self, seconds: f64) -> std::result::Result<Self::Value, E> {
        Err(self.refused(&seconds))
    }

    fn visit_str<E: serde::de::Error>(self, text: &str) -> std::result::Result<Self::Value, E> {
        if text.trim().is_empty() {
            return Err(E::custom(refused_blank(self.key)));
        }
        Err(self.refused(&format!("{text:?}")))
    }

    fn visit_unit<E: serde::de::Error>(self) -> std::result::Result<Self::Value, E> {
        Err(E::custom(refused_blank(self.key)))
    }

    fn visit_none<E: serde::de::Error>(self) -> std::result::Result<Self::Value, E> {
        self.visit_unit()
    }

    fn visit_some<D2: Deserializer<'de>>(
        self,
        deserializer: D2,
    ) -> std::result::Result<Self::Value, D2::Error> {
        deserializer.deserialize_any(self)
    }
}

/// Read `template_root` as the directory it names.
///
/// Serde's own reading of an optional string would take the key present and holding
/// nothing — `template_root:`, a YAML null — as the document omitting it, so a root a launch
/// half-wrote would be read as none. That is refused here by the key's own name; a blank
/// string is refused by [`LaunchConfig::load`]'s loop in the same sentence.
fn template_root<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> std::result::Result<Option<String>, D::Error> {
    struct Root;

    impl<'de> serde::de::Visitor<'de> for Root {
        type Value = Option<String>;

        fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            formatter.write_str("the template root directory")
        }

        fn visit_str<E: serde::de::Error>(self, text: &str) -> std::result::Result<Self::Value, E> {
            Ok(Some(text.to_owned()))
        }

        fn visit_unit<E: serde::de::Error>(self) -> std::result::Result<Self::Value, E> {
            Err(E::custom(refused_blank(crate::templates::ROOT_KEY)))
        }

        fn visit_none<E: serde::de::Error>(self) -> std::result::Result<Self::Value, E> {
            self.visit_unit()
        }

        fn visit_some<D2: Deserializer<'de>>(
            self,
            deserializer: D2,
        ) -> std::result::Result<Self::Value, D2::Error> {
            deserializer.deserialize_any(self)
        }
    }

    deserializer.deserialize_any(Root)
}

/// Read `require_rendered` as the `true` or `false` it is.
///
/// Serde's own reading of an optional boolean would take the key present and
/// holding nothing as the document omitting it — the half-written decision every
/// refused-when-blank key is turned down for — so that, and anything that is not
/// a boolean, is refused here by the key's own name.
fn require_rendered<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> std::result::Result<Option<bool>, D::Error> {
    struct Flag;

    impl<'de> serde::de::Visitor<'de> for Flag {
        type Value = Option<bool>;

        fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            formatter.write_str("true or false")
        }

        fn visit_bool<E: serde::de::Error>(
            self,
            value: bool,
        ) -> std::result::Result<Self::Value, E> {
            Ok(Some(value))
        }

        fn visit_unit<E: serde::de::Error>(self) -> std::result::Result<Self::Value, E> {
            Err(E::custom(refused_blank(
                crate::templates::REQUIRE_RENDERED_KEY,
            )))
        }

        fn visit_none<E: serde::de::Error>(self) -> std::result::Result<Self::Value, E> {
            self.visit_unit()
        }

        fn visit_some<D2: Deserializer<'de>>(
            self,
            deserializer: D2,
        ) -> std::result::Result<Self::Value, D2::Error> {
            deserializer.deserialize_any(self)
        }
    }

    deserializer.deserialize_any(Flag)
}

/// What a key present and holding nothing means.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BlankValue {
    /// Refused by the key's own name: a decision half-written, which everything
    /// downstream would read as a launch that named one.
    Refused,
    /// Read as the document wrote it, whatever that key made of it before —
    /// the promise every config already on disk was written against.
    Kept,
}

/// A launch config: what a launch declares about its run, as one document.
///
/// The `filters:` block is long enough to be worth keeping in a file beside the
/// plan rather than pasted onto one line of argv, and it is the kind of thing a
/// team writes once and reuses across launches — so `start --launch-config FILE`
/// reads it, and the repeatable flags spell exactly the same block for a launch
/// that would rather say it inline.
///
/// A block rather than a bare `filters:` key at the document root, because what
/// a launch declares is a subject of its own: this is where a second launch-level
/// decision goes, rather than beside the filters that happen to be the first one.
///
/// Versioned and closed. It is **external input** — a file an operator wrote —
/// so an unknown key is refused by name rather than silently dropped, a key a
/// declared version never had is refused by *its* name, and a document declaring
/// a version this build does not read is refused by its number rather than read
/// as though it said something else.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LaunchConfig {
    /// Schema version; [`LAUNCH_CONFIG_SCHEMA_VERSION`] for anything this crate
    /// writes.
    pub schema_version: u32,
    /// Ordered overrides for every node-scope graph launch.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub node_sets: Vec<String>,
    /// Ordered overrides for the dag-scope graph launch.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dag_sets: Vec<String>,
    /// What this launch says about its run's events.
    ///
    /// Omitted when empty, so a config that declares nothing about events
    /// round-trips as the file wrote it.
    #[serde(default, skip_serializing_if = "Filters::is_empty")]
    pub filters: Filters,
    /// The agent graph this launch drafts change request bodies with, if any.
    ///
    /// The second launch-level decision, and it is one a team writes down beside
    /// a plan for the same reason the filters are: which graph authors a change
    /// request is a property of how a team works rather than of one launch.
    /// `--pr-author-graph` spells the same thing for a launch that would rather
    /// say it inline, and overrides this when both are given.
    ///
    /// A key [`LAUNCH_CONFIG_SCHEMA_VERSION`] added, so a document below it may
    /// not carry one. Omitted when absent, so a config that names no graph
    /// round-trips as the file wrote it — and so what this crate writes for a
    /// launch that named none is a document a version-1 reader still accepts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pr_author_graph: Option<String>,
    /// The command this launch checks a live-edited node with, if any.
    ///
    /// The third launch-level decision, and it is written down beside a plan for
    /// the reason the first two are: which rules a node has to satisfy before it
    /// is dispatched is a property of how a team works rather than of one
    /// launch. `--node-validator` spells the same thing for a launch that would
    /// rather say it inline and overrides this, as does
    /// `ONEPIPELINE_NODE_VALIDATOR` between them.
    ///
    /// A key [`LAUNCH_CONFIG_SCHEMA_VERSION`] added, so a document below it may
    /// not carry one. Omitted when absent, so a config that names no validator
    /// round-trips as the file wrote it — and so what this crate writes for a
    /// launch that named none is a document an earlier reader still accepts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node_validator: Option<String>,
    /// The command this launch reviews a whole reply envelope with, if any.
    ///
    /// The fourth launch-level decision, and it is written down beside a plan
    /// for the reason the first three are: whether a run's edits are reviewed
    /// against its goal and its plan before they are committed is a property of
    /// how a team works rather than of one launch. `--envelope-reviewer` spells
    /// the same thing for a launch that would rather say it inline and overrides
    /// this, as does `ONEPIPELINE_ENVELOPE_REVIEWER` between them.
    ///
    /// A key [`LAUNCH_CONFIG_SCHEMA_VERSION`] added, so a document below it may
    /// not carry one. Omitted when absent, so a config that names no reviewer
    /// round-trips as the file wrote it — and so what this crate writes for a
    /// launch that named none is a document an earlier reader still accepts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub envelope_reviewer: Option<String>,
    /// The command whose output fingerprints the bar this launch's envelope
    /// reviewer judges against, if any.
    ///
    /// Named, a pass the reviewer gives is recorded under the run's own
    /// `validator-passes/`, keyed on the document it judged and on what this
    /// command prints when the pass is looked for — so an identical envelope
    /// under an unchanged bar is passed without running the reviewer again, and
    /// a bar that moved runs it again. `--envelope-reviewer-bar` spells the same
    /// thing inline and overrides this, as does `ONEPIPELINE_ENVELOPE_REVIEWER_BAR`
    /// between them.
    ///
    /// A key [`LAUNCH_CONFIG_SCHEMA_VERSION`] added, so a document below it may
    /// not carry one, refused blank by its own name, and omitted when absent.
    // llmlint: ignore[invalid_states_unrepresentable] a command line spelled as the launch config document wrote it, exactly as its sibling `envelope_reviewer` and the hook keys are: this is a public field of the type `docs/contract.md`'s launch config names, a blank one is refused by this key's name where the document is read, and a command newtype would be a public item that contract never promised.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub envelope_reviewer_bar: Option<String>,
    /// How long this launch's settlement write-back allows its store's
    /// `project copy` per item it writes, in seconds, if the launch says.
    ///
    /// The fifth launch-level decision, written down beside a plan for the
    /// reason the first four are: how patient a run is with the board it
    /// projects to is a property of the store a team keeps rather than of one
    /// launch. The lowest of the three rungs `--writeback-item-budget` heads.
    ///
    /// A key [`LAUNCH_CONFIG_SCHEMA_VERSION`] added, so a document below it may
    /// not carry one. Omitted when absent, so a config that names no budget
    /// round-trips as the file wrote it.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "item_budget"
    )]
    pub writeback_item_budget: Option<NonZeroU64>,
    /// The command this launch's run fires once when it ends with every node
    /// `done`, if any.
    ///
    /// The sixth launch-level decision, written down beside a plan for the
    /// reason the first five are: what happens after a graph completes — a
    /// follow-up run launched, a board told — is a property of how a team works
    /// rather than of one launch. `--success-hook` spells the same thing inline
    /// and overrides this.
    ///
    /// A key [`LAUNCH_CONFIG_SCHEMA_VERSION`] added, so a document below it may
    /// not carry one. Blank is kept as written and read at the launch as naming
    /// none, which is what the contract says a blank hook is. Omitted when
    /// absent, so a config that names no hook round-trips as the file wrote it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub success_hook: Option<String>,
    /// The command this launch's run fires once when it ends any other way, if
    /// any.
    ///
    /// Declared, overridden and omitted exactly as
    /// [`success_hook`](Self::success_hook) is; `--failure-hook` overrides it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure_hook: Option<String>,
    /// How long a run-end hook is awaited, in seconds, if the launch says.
    ///
    /// The lower of the two rungs `--hook-timeout` heads. A key
    /// [`LAUNCH_CONFIG_SCHEMA_VERSION`] added, refused blank and refused zero by
    /// its own name, and omitted when absent.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "hook_timeout"
    )]
    pub hook_timeout: Option<NonZeroU64>,
    /// The `onemessagebus` configuration file this launch keeps its run's
    /// channel under, if any.
    ///
    /// Read once, at the launch, and retained in the launch record as the
    /// document it read: its `authors` block narrows what each author may issue,
    /// its `hooks` decide what is offered to the channel's queues, and its
    /// `codecs.onejudge` block sets what the host bus server waits and reads. A
    /// `--bus-config` given inline overrides this.
    ///
    /// A key [`LAUNCH_CONFIG_SCHEMA_VERSION`] added, so a document below it may
    /// not carry one, refused blank by its own name, and omitted when absent.
    // llmlint: ignore[invalid_states_unrepresentable] a path spelled as the launch config document wrote it, resolved against that document's own directory at the launch and read there, where a path that names no configuration is refused naming this key; a blank one is refused by this key's name where the document is read. It is a public field of the type `docs/contract.md`'s launch config names, beside the other keys written as strings, and a path newtype would be a public item that contract never promised.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bus_config: Option<String>,
    /// The command this launch runs immediately before every node-scope
    /// dispatch, whose stdout adds environment to that one child launch, if any.
    ///
    /// The seventh launch-level decision, written down beside a plan for the
    /// reason the others are: which command produces the environment a host's
    /// harness routing indirects through is a property of that host rather than
    /// of one launch. `--dispatch-env-hook` spells the same thing inline and
    /// overrides this.
    ///
    /// A key [`LAUNCH_CONFIG_SCHEMA_VERSION`] added, so a document below it may
    /// not carry one. Blank is kept as written and read at the launch as naming
    /// none, as the run-end hooks are. Omitted when absent, so a config that
    /// names no hook round-trips as the file wrote it.
    // llmlint: ignore[invalid_states_unrepresentable] a command line spelled as the launch config document wrote it, exactly as `success_hook` and `failure_hook` beside it are: this is a public field of the type `docs/contract.md`'s launch config names, a blank one is read at the launch as naming none — which the contract states a blank hook to be — and a command newtype would be a public item that contract never promised.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dispatch_env_hook: Option<String>,
    /// How long the dispatch-env hook is awaited, in seconds, if the launch says.
    ///
    /// The lower of the two rungs `--dispatch-env-hook-timeout` heads. A key
    /// [`LAUNCH_CONFIG_SCHEMA_VERSION`] added, refused blank and refused zero by
    /// its own name, and omitted when absent.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "dispatch_env_hook_timeout"
    )]
    pub dispatch_env_hook_timeout: Option<NonZeroU64>,
    /// The pool-maintenance schedule this launch's idle driver sweeps on, if
    /// any.
    ///
    /// The eighth launch-level decision, written down beside a plan for the
    /// reason the others are: how often a host's warm worktrees are kept up is
    /// a property of that host rather than of one launch. `--maintenance-config`
    /// spells the same thing inline and overrides this.
    ///
    /// A key [`LAUNCH_CONFIG_SCHEMA_VERSION`] added, so a document below it may
    /// not carry one. Blank is kept as written and read at the launch as naming
    /// none, as the hooks are. Omitted when absent, so a config that names no
    /// schedule round-trips as the file wrote it.
    // llmlint: ignore[invalid_states_unrepresentable] a path spelled as the launch config document wrote it, exactly as `bus_config` beside it is: resolved against the document's own directory at the launch and read there, where a document this build does not accept is refused naming its key. It is a public field of the type `docs/contract.md`'s launch config names, and a path newtype would be a public item that contract never promised.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub maintenance_config: Option<String>,
    /// The minijinja template the branch a lifecycle node's session cuts is
    /// named from, if the launch says.
    ///
    /// The ninth launch-level decision, written down beside a plan for the
    /// reason the others are: what a team's branches say is a property of how it
    /// works rather than of one launch. `--branch-template` spells the same thing
    /// inline and overrides this, as does `ONEPIPELINE_BRANCH_TEMPLATE` between
    /// them. Where none of the three is there, the launch takes the shipped
    /// default; one that is there and blank names none.
    ///
    /// A key [`LAUNCH_CONFIG_SCHEMA_VERSION`] added, so a document below it may
    /// not carry one. Blank is kept as written and read at the launch as naming
    /// none, as the hooks are: a run naming none proposes no branch name, and its
    /// branches are the ones `onevcs` derives. Parsed at the launch, where one
    /// that does not parse is refused naming this key. Omitted when absent.
    // llmlint: ignore[invalid_states_unrepresentable] a template spelled as the launch config document wrote it, exactly as the command keys beside it are: it is parsed where the launch reads it, and refused there naming this key, and a template newtype would be a public item `docs/contract.md`'s launch config never promised.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch_template: Option<String>,
    /// The host's template root — where `templates.yaml` registers names and
    /// `<name>.md.j2` supplies each one's host layer — if the launch says.
    ///
    /// The lowest of the three rungs `--template-root` heads, below
    /// `ONEPIPELINE_TEMPLATE_ROOT`, and relative to the launch directory. A key
    /// [`LAUNCH_CONFIG_SCHEMA_VERSION`] added, so a document below it may not carry
    /// one, refused blank by its own name, and omitted when absent.
    // llmlint: ignore[invalid_states_unrepresentable] a path spelled as the launch config document wrote it, exactly as `bus_config` beside it is: resolved against the launch directory at the launch and read there, where a root that cannot be read is refused naming this key. It is a public field of the type `docs/contract.md`'s launch config names, and a path newtype would be a public item that contract never promised.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "template_root"
    )]
    pub template_root: Option<String>,
    /// Whether the plan's agent nodes have to be the renderings their provenance
    /// records (contract C7), if the launch says.
    ///
    /// The lowest of the three rungs `--require-rendered` heads, below
    /// `ONEPIPELINE_REQUIRE_RENDERED`; `false` where none says. A key
    /// [`LAUNCH_CONFIG_SCHEMA_VERSION`] added, refused blank or other than a
    /// boolean by its own name, and omitted when absent.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "require_rendered"
    )]
    pub require_rendered: Option<bool>,
    /// The agent graph a review comment's reply is drafted by, if any.
    ///
    /// The launch-level decision `--review-reply-graph` spells inline and
    /// overrides, written down beside a plan for the reason the drafting graph
    /// is: who answers a reviewer is a property of how a team works rather than
    /// of one launch. Named, `onepipeline review` drafts and posts every reply a
    /// rework owes and a `decline` posts its own; named nowhere, every rework's
    /// reply stays owed and surfaced, and a `decline` is refused.
    ///
    /// A key [`LAUNCH_CONFIG_SCHEMA_VERSION`] added, so a document below it may
    /// not carry one. Blank is kept as written and read at the launch as naming
    /// none, as the drafting graph is. Omitted when absent.
    // llmlint: ignore[invalid_states_unrepresentable] a path spelled as the launch config document wrote it, exactly as `pr_author_graph` beside it is: resolved against the launch directory at the launch and read there by `oneagentgraph`, whose own boundary refuses a graph it cannot run. It is a public field of the type `docs/contract.md`'s launch config names, and a path newtype would be a public item that contract never promised.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review_reply_graph: Option<String>,
    /// The checks this launch is refused by, each an argv run as `plan check
    /// --check` runs a registered check, in order, after the engine's own loader
    /// and before any run exists.
    ///
    /// `start --check <PATH>` appends one more after these. `adopt` runs none of
    /// them. A key [`LAUNCH_CONFIG_SCHEMA_VERSION`] added, so a document below it
    /// may not carry one; an empty argv, or one whose program is blank, is
    /// refused by this key's name. Omitted when empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub checks: Vec<Argv>,
    /// The hook every node a live edit introduces or changes is offered to, if
    /// any. `start --plan-edit-hook <PATH>` overrides it.
    ///
    /// A key [`LAUNCH_CONFIG_SCHEMA_VERSION`] added, so a document below it may
    /// not carry one; a command that is empty or whose program is blank is
    /// refused by this key's name. Omitted when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan_edit_hook: Option<PlanEditHook>,
    /// Whether this launch continues every `done` node whose task changed since it settled,
    /// rather than redoing it and its done dependents. `start --keep-changed` says `true`
    /// inline; neither can say `false` over the other. An adoption replays the decision its
    /// launch recorded and reads no launch config.
    ///
    /// A key [`LAUNCH_CONFIG_SCHEMA_VERSION`] added, so a document below it may not carry
    /// one. Omitted when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keep_changed: Option<bool>,
    /// What the settlement write-back shows a node that stopped for review as: whether a draft
    /// waiting on its author reads `in-review` or `in-progress`, for every plan and per store
    /// source. An adoption replays the block its launch recorded and reads no launch config.
    ///
    /// A key [`LAUNCH_CONFIG_SCHEMA_VERSION`] added, so a document below it may not carry one;
    /// an `author_draft` other than `in-review` or `in-progress` is refused naming its key.
    /// Omitted when empty.
    #[serde(default, skip_serializing_if = "WritebackConfig::is_empty")]
    pub writeback: WritebackConfig,
    /// The context size, in tokens, above which a redone draft's continued worker conversation
    /// is compacted before its first turn: passed to the graph run as
    /// `oneagentgraph::run::Continues::compact_above_tokens`. Unset, nothing is compacted.
    /// An adoption replays the value its launch recorded and reads no launch config.
    ///
    /// A key [`LAUNCH_CONFIG_SCHEMA_VERSION`] added, so a document below it may not carry one.
    /// Omitted when absent.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "compact_above_tokens"
    )]
    pub resume_compact_above_tokens: Option<NonZeroU64>,
}

impl Default for LaunchConfig {
    fn default() -> Self {
        Self {
            schema_version: LAUNCH_CONFIG_SCHEMA_VERSION,
            node_sets: Vec::new(),
            dag_sets: Vec::new(),
            filters: Filters::default(),
            pr_author_graph: None,
            node_validator: None,
            envelope_reviewer: None,
            envelope_reviewer_bar: None,
            writeback_item_budget: None,
            success_hook: None,
            failure_hook: None,
            hook_timeout: None,
            bus_config: None,
            dispatch_env_hook: None,
            dispatch_env_hook_timeout: None,
            maintenance_config: None,
            branch_template: None,
            template_root: None,
            require_rendered: None,
            review_reply_graph: None,
            checks: Vec::new(),
            plan_edit_hook: None,
            keep_changed: None,
            writeback: WritebackConfig::default(),
            resume_compact_above_tokens: None,
        }
    }
}

impl LaunchConfig {
    /// Read a launch config file: JSON, or the YAML the document is written in,
    /// of which JSON is a subset.
    ///
    /// Refused at the same boundary a plan's own project is: this is a file an
    /// operator wrote, and the only place it can be refused *before* a run
    /// exists is where it is read.
    ///
    /// # Errors
    ///
    /// [`Error::Ledger`] for a file that cannot be read, and [`Error::Invalid`]
    /// — naming the path — for a document this schema does not accept, a key its
    /// declared version never had, a version this build does not read, or a
    /// filter that could not be honoured.
    pub fn load(path: &Path) -> Result<Self> {
        let _span = crate::spans::span("configuration:launch");
        let text = std::fs::read_to_string(path).map_err(|source| Error::Ledger {
            path: path.to_path_buf(),
            source,
        })?;
        let named = |why: String| Error::Invalid(format!("{}: {why}", path.display()));
        // The document's keys as parsed, never its text: a key spelled with an escape names it
        // as surely as one spelled plainly. Whether it names `writeback` at all, an empty block
        // included, is read here because what the block deserializes to cannot tell one written
        // empty from one never written, and a document below its version may carry neither —
        // refused below, with the other keys by version.
        let written: serde_json::Value = crate::yaml::from_str(&text).map_err(named)?;
        check_author_drafts(&written).map_err(named)?;
        let writeback_written = written.get(WRITEBACK_KEY).is_some();
        let config: Self = crate::yaml::from_str(&text).map_err(named)?;
        // The list and object keys are refused by their **presence** in the document, an
        // empty list and a null included: what they deserialize to cannot tell a key written
        // empty from one never written, and a document below their version may carry neither.
        if config.schema_version < LAUNCH_CHECKS_SCHEMA_VERSION {
            for (key, version, _) in KEYS_BY_VERSION.iter().filter(|(_, version, _)| {
                *version == OVERRIDE_LIST_SCHEMA_VERSION || *version == LAUNCH_CHECKS_SCHEMA_VERSION
            }) {
                if config.schema_version >= *version {
                    continue;
                }
                if written.get(*key).is_some() {
                    return Err(named(format!(
                        "`{key}` is a schema {version} key and this config declares schema_version {} — set `schema_version: {LAUNCH_CONFIG_SCHEMA_VERSION}`",
                        config.schema_version
                    )));
                }
            }
        }
        if !LAUNCH_CONFIG_SCHEMA_VERSIONS_READ.contains(&config.schema_version) {
            let known = LAUNCH_CONFIG_SCHEMA_VERSIONS_READ
                .iter()
                .map(u32::to_string)
                .collect::<Vec<_>>()
                .join(", ");
            return Err(named(format!(
                "launch config schema_version {}, and this build reads {known} — set \
                 `schema_version: {LAUNCH_CONFIG_SCHEMA_VERSION}`",
                config.schema_version
            )));
        }
        // The field's own name, not the version's number: an operator who wrote a
        // drafting graph and had it dropped would find that out from a change
        // request nobody drafted a body for, one who wrote a validator would
        // find it out from a node nothing checked, and one who wrote a budget
        // would find it out from a settlement that never reached the board.
        let carried: [(&str, Carried); 21] = [
            (
                "pr_author_graph",
                Carried::text(config.pr_author_graph.as_deref()),
            ),
            (
                "node_validator",
                Carried::text(config.node_validator.as_deref()),
            ),
            (
                "envelope_reviewer",
                Carried::text(config.envelope_reviewer.as_deref()),
            ),
            // Never `Blank` here: a blank budget has no number to be read as, so
            // `item_budget` refused it by name before this document existed.
            (
                WRITEBACK_ITEM_BUDGET_KEY,
                config
                    .writeback_item_budget
                    .map_or(Carried::Absent, |_| Carried::Named),
            ),
            (
                "success_hook",
                Carried::text(config.success_hook.as_deref()),
            ),
            (
                "failure_hook",
                Carried::text(config.failure_hook.as_deref()),
            ),
            // Never `Blank`, for the budget's reason: `hook_timeout` refused a
            // blank one by name before this document existed.
            (
                HOOK_TIMEOUT_KEY,
                config
                    .hook_timeout
                    .map_or(Carried::Absent, |_| Carried::Named),
            ),
            (
                "envelope_reviewer_bar",
                Carried::text(config.envelope_reviewer_bar.as_deref()),
            ),
            ("bus_config", Carried::text(config.bus_config.as_deref())),
            (
                "dispatch_env_hook",
                Carried::text(config.dispatch_env_hook.as_deref()),
            ),
            // Never `Blank`, for the hook timeout's reason.
            (
                DISPATCH_ENV_HOOK_TIMEOUT_KEY,
                config
                    .dispatch_env_hook_timeout
                    .map_or(Carried::Absent, |_| Carried::Named),
            ),
            (
                crate::maintenance::KEY,
                Carried::text(config.maintenance_config.as_deref()),
            ),
            (
                crate::branchname::KEY,
                Carried::text(config.branch_template.as_deref()),
            ),
            (
                crate::templates::ROOT_KEY,
                Carried::text(config.template_root.as_deref()),
            ),
            // Never `Blank`: `require_rendered` refused a blank one by name before
            // this document existed.
            (
                crate::templates::REQUIRE_RENDERED_KEY,
                config
                    .require_rendered
                    .map_or(Carried::Absent, |_| Carried::Named),
            ),
            (
                REVIEW_REPLY_GRAPH_KEY,
                Carried::text(config.review_reply_graph.as_deref()),
            ),
            // Never `Blank`: an entry naming no program was refused where the document was
            // read, by `Argv`. An empty list is no key at all.
            (
                CHECKS_KEY,
                if config.checks.is_empty() {
                    Carried::Absent
                } else {
                    Carried::Named
                },
            ),
            // Never `Blank`: a hook naming no program was refused by name where the document
            // was read, before this one existed.
            (
                PLAN_EDIT_HOOK_KEY,
                config
                    .plan_edit_hook
                    .as_ref()
                    .map_or(Carried::Absent, |_| Carried::Named),
            ),
            // Never `Blank`: a boolean has no blank to be read as, so the document's own
            // reading refused one before this existed.
            (
                KEEP_CHANGED_KEY,
                config
                    .keep_changed
                    .map_or(Carried::Absent, |_| Carried::Named),
            ),
            // Never `Blank`: a block has no blank to be read as. Carried by its presence, so a
            // block written empty under a schema before its own is refused like a full one.
            (
                WRITEBACK_KEY,
                if writeback_written {
                    Carried::Named
                } else {
                    Carried::Absent
                },
            ),
            // Never `Blank`: `compact_above_tokens` refused a blank one by name before this
            // document existed.
            (
                RESUME_COMPACT_KEY,
                config
                    .resume_compact_above_tokens
                    .map_or(Carried::Absent, |_| Carried::Named),
            ),
        ];
        for (key, value) in carried {
            let Some((arrived, blank)) = KEYS_BY_VERSION
                .iter()
                .find_map(|(named, at, blank)| (*named == key).then_some((*at, *blank)))
            else {
                continue;
            };
            if value != Carried::Absent && config.schema_version < arrived {
                return Err(named(format!(
                    "`{key}` is a schema {arrived} key and this config declares schema_version \
                     {} — set `schema_version: {LAUNCH_CONFIG_SCHEMA_VERSION}`",
                    config.schema_version
                )));
            }
            // A key present and blank is a decision half-written: it reads as
            // "this launch names one" everywhere downstream and resolves to a
            // command nothing can start. Refused here, at the boundary, rather
            // than left to fail every edit later — the only thing about a
            // command this crate can check is that there is one.
            //
            // Only for a key that arrives with this version. An older one may
            // already carry a blank value in a file somebody wrote, and turning
            // that document down would break a launch over a key its author
            // never touched — see [`KEYS_BY_VERSION`].
            if blank == BlankValue::Refused && value == Carried::Blank {
                return Err(named(refused_blank(key)));
            }
        }
        Ok(config)
    }
}

/// What one launch says about its run's events.
///
/// Empty is what every launch made before this block existed says, and goes on
/// meaning: nothing is filtered on the way into the store, and the shipped
/// profiles are what a reader reads through.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Filters {
    /// Forwarded to every `oneagentgraph` launch this run starts, restricting
    /// what that source relays into the merged store.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "honoured_filter"
    )]
    pub agentgraph: Option<EventFilter>,
    /// Passed to every followed `onevcs` session's stream, restricting what that
    /// source relays into the merged store.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "honoured_filter"
    )]
    pub vcs: Option<EventFilter>,
    /// Named read-time profiles, overriding the shipped ones by name.
    #[serde(
        default,
        skip_serializing_if = "BTreeMap::is_empty",
        deserialize_with = "honoured_profiles"
    )]
    pub profiles: BTreeMap<String, EventFilter>,
}

/// Every field is a filter whose equality is total — a word, a glob, and labels
/// compared as text — so the equivalence the launch record is compared under
/// holds of the block as it did before the filter became the bus's.
impl Eq for Filters {}

/// A source filter the block carries, refused by the grammar's own rules where
/// it is read.
///
/// The bus's filter checks a spec it *parses* and not one a document embeds, so
/// this is where the block's boundary asks the same question: a filter arrives
/// here from a launch config and — every time a later `next` or `monitor` opens a
/// run — from the launch record on disk, which is external input like any other
/// file this process re-reads. A filter checked only where an operator typed it
/// would be a launch record that could be edited into a matcher this build says
/// it will not honour, and then honoured.
fn honoured_filter<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> std::result::Result<Option<EventFilter>, D::Error> {
    let filter = Option::<EventFilter>::deserialize(deserializer)?;
    if let Some(filter) = &filter {
        filter.validate().map_err(serde::de::Error::custom)?;
    }
    Ok(filter)
}

/// Every read-time profile the block carries, each refused as a source filter is.
fn honoured_profiles<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> std::result::Result<BTreeMap<String, EventFilter>, D::Error> {
    let profiles = BTreeMap::<String, EventFilter>::deserialize(deserializer)?;
    for (name, filter) in &profiles {
        filter
            .validate()
            .map_err(|why| serde::de::Error::custom(format!("profile {name:?}: {why}")))?;
    }
    Ok(profiles)
}

impl Filters {
    /// Whether this launch declared nothing at all, which is what a record
    /// written before the block existed carries.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self == &Self::default()
    }

    /// The profile a reader named, or the reason there is none.
    ///
    /// A launch's own profile of that name wins over the shipped one, so both
    /// `planner` and `detailed` are overridable without being special-cased here:
    /// the launch's map is consulted first and the shipped defaults are the
    /// fallback.
    ///
    /// # Errors
    ///
    /// [`Error::Invalid`] naming the profile asked for and listing the ones this
    /// run has, because a planner who mistyped a profile name would otherwise be
    /// silently served the default view of a run they meant to look at another
    /// way.
    pub fn profile(&self, name: &str) -> Result<EventFilter> {
        if let Some(filter) = self.profiles.get(name) {
            return Ok(filter.clone());
        }
        if let Some(filter) = shipped_profile(name) {
            return Ok(filter);
        }
        let mut names: Vec<&str> = self.profiles.keys().map(String::as_str).collect();
        for shipped in [DEFAULT_PROFILE, DETAILED_PROFILE] {
            if !names.contains(&shipped) {
                names.push(shipped);
            }
        }
        names.sort_unstable();
        Err(Error::Invalid(format!(
            "'{name}' is not a filter profile of this run; it has {}",
            names.join(", ")
        )))
    }
}

/// The shipped profile of that name, before any launch override.
///
/// `planner` is every pipeline-level event — node dispatch, settlement and
/// failure, decisions, surfaces, edits, attestations, stop and adopt — except
/// one stamped `significance: progress`, beside every `vcs` event its producer
/// stamped a `milestone` or a `blocker`; the detailed `agentgraph` activity, and
/// `vcs` progress, are left out, because planner attention is the scarce
/// resource. An unstamped pipeline event — every kind this crate wrote before
/// the stamp — is still in, and an unstamped `vcs` event is still out, because
/// what each producer's stamp means is that producer's table and an absent one
/// says nothing new. `detailed` is unfiltered: an observer's whole job is to
/// read the detail.
fn shipped_profile(name: &str) -> Option<EventFilter> {
    let stamped = |source: Source, significance: crate::vocabulary::Significance| Matcher {
        source: Some(source),
        fields: crate::vocabulary::MatchFields {
            significance: Some(significance),
            ..crate::vocabulary::MatchFields::default()
        },
        ..Matcher::default()
    };
    match name {
        DEFAULT_PROFILE => Some(EventFilter {
            include: vec![
                Matcher {
                    source: Some(Source::Pipeline),
                    ..Matcher::default()
                },
                stamped(Source::Vcs, crate::vocabulary::Significance::Milestone),
                stamped(Source::Vcs, crate::vocabulary::Significance::Blocker),
                // A check that blocks nothing and failed: a person should look, and
                // it is the one place a manager reading the default view sees it.
                stamped(Source::Vcs, crate::vocabulary::Significance::Attention),
            ],
            exclude: vec![stamped(
                Source::Pipeline,
                crate::vocabulary::Significance::Progress,
            )],
        }),
        DETAILED_PROFILE => Some(EventFilter::default()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    /// `resume_compact_above_tokens` is a positive whole number of tokens from schema 17 on:
    /// every other value — zero, negative, fractional, a word, a boolean, blank — is refused by
    /// the key's name, and an earlier schema naming it is refused by its version.
    #[test]
    fn the_compaction_threshold_is_a_positive_whole_number_from_schema_17() {
        let root = std::env::temp_dir().join(format!(
            "onepipeline-compaction-threshold-{}",
            crate::sys::pid()
        ));
        std::fs::create_dir_all(&root).expect("a scratch directory");
        let load = |name: &str, body: &str| {
            let path = root.join(name);
            std::fs::write(&path, body).expect("the config is written");
            LaunchConfig::load(&path)
        };
        let read = load(
            "set.yaml",
            "schema_version: 17\nresume_compact_above_tokens: 4000\n",
        )
        .expect("a positive threshold reads");
        assert_eq!(read.resume_compact_above_tokens, NonZeroU64::new(4000));
        for (name, value) in [
            ("zero", "0"),
            ("negative", "-3"),
            ("fraction", "1.5"),
            ("word", "many"),
            ("flag", "true"),
            ("blank", "\"\""),
            ("null", "~"),
        ] {
            let refused = load(
                &format!("{name}.yaml"),
                &format!("schema_version: 17\nresume_compact_above_tokens: {value}\n"),
            )
            .expect_err("refused")
            .to_string();
            assert!(
                refused.contains("`resume_compact_above_tokens`"),
                "{name}: {refused}"
            );
        }
        let early = load(
            "early.yaml",
            "schema_version: 16\nresume_compact_above_tokens: 4000\n",
        )
        .expect_err("a schema before the key's is refused")
        .to_string();
        assert!(early.contains("schema 17 key"), "{early}");
        std::fs::remove_dir_all(&root).expect("the scratch directory is removed");
    }

    /// The checked-in shape of a launch config, one file per version this build
    /// reads.
    ///
    /// Read rather than restated: this is the document an operator writes and a
    /// later build parses, and the only thing that stops a key being renamed, an
    /// omitted block becoming an explicit empty one, or the version moving
    /// without anyone deciding to move it. The earlier ones stay checked in for
    /// the half a single golden cannot pin — that a config written before the
    /// current version is still a document this build reads.
    const GOLDEN: &str = include_str!("../tests/golden/launch-config-v17.json");

    /// The same document as each earlier version wrote it: the block it had, and
    /// no key that version never had, newest first.
    const GOLDEN_EARLIER: [(u32, &str); 16] = [
        (16, include_str!("../tests/golden/launch-config-v16.json")),
        (15, include_str!("../tests/golden/launch-config-v15.json")),
        (14, include_str!("../tests/golden/launch-config-v14.json")),
        (13, include_str!("../tests/golden/launch-config-v13.json")),
        (12, include_str!("../tests/golden/launch-config-v12.json")),
        (11, include_str!("../tests/golden/launch-config-v11.json")),
        (10, include_str!("../tests/golden/launch-config-v10.json")),
        (9, include_str!("../tests/golden/launch-config-v9.json")),
        (8, include_str!("../tests/golden/launch-config-v8.json")),
        (7, include_str!("../tests/golden/launch-config-v7.json")),
        (6, include_str!("../tests/golden/launch-config-v6.json")),
        (5, include_str!("../tests/golden/launch-config-v5.json")),
        (4, include_str!("../tests/golden/launch-config-v4.json")),
        (3, include_str!("../tests/golden/launch-config-v3.json")),
        (2, include_str!("../tests/golden/launch-config-v2.json")),
        (1, include_str!("../tests/golden/launch-config-v1.json")),
    ];

    /// The name every golden records its unfiltered override under.
    ///
    /// The goldens are recordings, written when the unfiltered profile shipped
    /// under another name, and a recording is never renamed: what they pin is
    /// that each still loads as the document it is, override and all. The name
    /// is read off the newest golden rather than restated, so the retired word
    /// lives in the recordings alone — and that it is *not* the name the
    /// profile ships under now is asserted, so a golden regenerated under the
    /// current name would be noticed here rather than quietly accepted.
    fn recorded_override() -> String {
        let value: Value = serde_json::from_str(GOLDEN).expect("the golden is JSON");
        let mut names: Vec<String> = value["filters"]["profiles"]
            .as_object()
            .expect("the golden declares profiles")
            .keys()
            .filter(|name| name.as_str() != DEFAULT_PROFILE)
            .cloned()
            .collect();
        let [name] = &mut names[..] else {
            panic!("the golden declares one override beside `planner`: {names:?}");
        };
        assert_ne!(
            name.as_str(),
            DETAILED_PROFILE,
            "the golden was regenerated under the current shipped name"
        );
        std::mem::take(name)
    }

    /// The filters both goldens carry.
    ///
    /// Both source filters, the shipped `planner` profile and the recorded
    /// override, because each is a distinct shape on the wire — an
    /// `exclude`-only filter, an `include` of several matchers, an overridden
    /// profile, and the empty filter that means "unfiltered" — and a golden
    /// carrying one of them would pin a quarter of the document.
    fn pinned_filters() -> Filters {
        let kind = |glob: &str| Matcher {
            kind: Some(glob.to_string()),
            ..Matcher::default()
        };
        Filters {
            agentgraph: Some(EventFilter {
                include: Vec::new(),
                exclude: vec![kind("turn-activity")],
            }),
            vcs: Some(EventFilter {
                include: vec![kind("gate-*"), kind("session-closed")],
                exclude: Vec::new(),
            }),
            // The `planner` override as these configs declare it — the profile
            // that shipped when they were recorded — rather than the one that
            // ships now: a declared override is the operator's document, and
            // what the shipped default became since does not move it.
            profiles: [
                (
                    DEFAULT_PROFILE.to_string(),
                    EventFilter {
                        include: vec![Matcher {
                            source: Some(Source::Pipeline),
                            ..Matcher::default()
                        }],
                        exclude: Vec::new(),
                    },
                ),
                (
                    recorded_override(),
                    shipped_profile(DETAILED_PROFILE).expect("detailed ships"),
                ),
            ]
            .into_iter()
            .collect(),
        }
    }

    /// The document [`GOLDEN`] pins, built through the types: the block, and the
    /// launch's other decision.
    fn golden() -> LaunchConfig {
        LaunchConfig {
            schema_version: LAUNCH_CONFIG_SCHEMA_VERSION,
            node_sets: vec!["members.worker.agent.model=node".into()],
            dag_sets: vec!["members.observer.agent.model=dag".into()],
            filters: pinned_filters(),
            pr_author_graph: Some("./graphs/pr-author.yaml".to_string()),
            node_validator: Some("./scripts/check-node.sh".to_string()),
            envelope_reviewer: Some("./scripts/review-envelope.sh".to_string()),
            envelope_reviewer_bar: Some("./scripts/reviewer-bar.sh".to_string()),
            writeback_item_budget: NonZeroU64::new(10),
            success_hook: Some("./scripts/follow-up.sh".to_string()),
            failure_hook: Some("./scripts/report-failure.sh".to_string()),
            hook_timeout: NonZeroU64::new(600),
            bus_config: Some("./onemessagebus.yaml".to_string()),
            dispatch_env_hook: Some("./scripts/dispatch-env.sh".to_string()),
            dispatch_env_hook_timeout: NonZeroU64::new(60),
            maintenance_config: Some("./maintenance.yml".to_string()),
            branch_template: Some("{{ task.key }}/{{ node.id }}".to_string()),
            template_root: Some("./templates".to_string()),
            require_rendered: Some(true),
            review_reply_graph: Some("./graphs/review-reply.yaml".to_string()),
            checks: vec![
                Argv::new(vec!["./scripts/check-plan.sh".to_string()])
                    .expect("the golden's check names a program"),
                Argv::new(vec![
                    "python3".to_string(),
                    "./scripts/check-budget.py".to_string(),
                    "--strict".to_string(),
                ])
                .expect("the golden's check names a program"),
            ],
            plan_edit_hook: Some(
                PlanEditHook::new(
                    vec![
                        "./scripts/judge-edit.sh".to_string(),
                        "--bar".to_string(),
                        "./bar.md".to_string(),
                    ],
                    DEFAULT_PLAN_EDIT_HOOK_TIMEOUT_SECONDS,
                )
                .expect("the golden's hook names a program"),
            ),
            keep_changed: Some(true),
            writeback: WritebackConfig {
                review_stop: Some(ReviewStop {
                    author_draft: Some(AuthorDraft::InProgress),
                }),
                sources: BTreeMap::from([(
                    "board".to_string(),
                    WritebackSource {
                        review_stop: Some(ReviewStop {
                            author_draft: Some(AuthorDraft::InReview),
                        }),
                    },
                )]),
            },
            resume_compact_above_tokens: NonZeroU64::new(120_000),
        }
    }

    #[test]
    fn a_launch_config_is_the_shape_its_version_golden_pins() {
        let rendered = serde_json::to_string_pretty(&golden()).expect("it serialises");
        assert_eq!(
            rendered.trim(),
            GOLDEN.trim(),
            "the launch config changed shape. If that was deliberate, bump \
             LAUNCH_CONFIG_SCHEMA_VERSION and add tests/golden/launch-config-v<n>.json \
             in the same change"
        );
    }

    #[test]
    fn the_schema_version_and_the_golden_name_the_same_number() {
        let parsed: LaunchConfig = serde_json::from_str(GOLDEN).expect("the golden parses");
        assert_eq!(parsed.schema_version, LAUNCH_CONFIG_SCHEMA_VERSION);
        assert_eq!(parsed, golden(), "the golden is not the document it pins");
    }

    /// Every version before this one is still a document this build reads.
    ///
    /// A promise to every config already written beside a plan: each carries the
    /// same block, declares its own number, and says nothing about the keys its
    /// version did not have — which is what a launch naming no drafting graph
    /// and no validator means. Held against the checked-in files rather than
    /// strings built here, because those files are what an operator has on disk.
    #[test]
    fn every_earlier_version_still_reads_and_says_nothing_about_the_keys_it_never_had() {
        for (version, golden) in GOLDEN_EARLIER {
            let earlier: LaunchConfig =
                serde_json::from_str(golden).expect("the earlier golden parses");
            assert_eq!(
                earlier,
                LaunchConfig {
                    schema_version: version,
                    // Version 10 declared the graph override lists.
                    node_sets: if version >= 10 {
                        vec!["members.worker.agent.model=node".to_string()]
                    } else {
                        Vec::new()
                    },
                    dag_sets: if version >= 10 {
                        vec!["members.observer.agent.model=dag".to_string()]
                    } else {
                        Vec::new()
                    },
                    filters: pinned_filters(),
                    // Version 2 is the one that declared the drafting graph, and
                    // it names one; version 1 never had the key at all. Version 3
                    // declared the node validator the same way, and version 4 the
                    // envelope reviewer.
                    pr_author_graph: (version >= 2).then(|| "./graphs/pr-author.yaml".to_string()),
                    node_validator: (version >= 3).then(|| "./scripts/check-node.sh".to_string()),
                    envelope_reviewer: (version >= 4)
                        .then(|| "./scripts/review-envelope.sh".to_string()),
                    // Version 5 declared the write-back's budget, version 6 the
                    // run-end hooks, version 7 the bus and a reviewer's bar,
                    // version 8 the dispatch-env hook, and none of them the
                    // maintenance schedule.
                    writeback_item_budget: NonZeroU64::new(10).filter(|_| version >= 5),
                    success_hook: (version >= 6).then(|| "./scripts/follow-up.sh".to_string()),
                    failure_hook: (version >= 6).then(|| "./scripts/report-failure.sh".to_string()),
                    hook_timeout: NonZeroU64::new(600).filter(|_| version >= 6),
                    envelope_reviewer_bar: (version >= 7)
                        .then(|| "./scripts/reviewer-bar.sh".to_string()),
                    bus_config: (version >= 7).then(|| "./onemessagebus.yaml".to_string()),
                    dispatch_env_hook: (version >= 8)
                        .then(|| "./scripts/dispatch-env.sh".to_string()),
                    dispatch_env_hook_timeout: NonZeroU64::new(60).filter(|_| version >= 8),
                    maintenance_config: (version >= 9).then(|| "./maintenance.yml".to_string()),
                    // Version 11 declared the branch-name template, version 12 the
                    // template root and the rendered-only check, version 13 the reply
                    // drafter, version 14 the launch checks and the plan-edit hook, version
                    // 15 whether a launch keeps changed work, version 16 the write-back's
                    // review stops, and none of them the compaction of a continued
                    // conversation.
                    branch_template: (version >= 11)
                        .then(|| "{{ task.key }}/{{ node.id }}".to_string()),
                    template_root: (version >= 12).then(|| "./templates".to_string()),
                    require_rendered: (version >= 12).then_some(true),
                    review_reply_graph: (version >= 13)
                        .then(|| "./graphs/review-reply.yaml".to_string()),
                    checks: if version >= 14 {
                        self::golden().checks
                    } else {
                        Vec::new()
                    },
                    plan_edit_hook: self::golden().plan_edit_hook.filter(|_| version >= 14),
                    keep_changed: (version >= 15).then_some(true),
                    writeback: if version >= 16 {
                        self::golden().writeback
                    } else {
                        WritebackConfig::default()
                    },
                    resume_compact_above_tokens: None,
                }
            );
            assert!(
                LAUNCH_CONFIG_SCHEMA_VERSIONS_READ.contains(&earlier.schema_version),
                "the version the earlier golden declares is not one this build reads"
            );
            // And it is an *earlier* document, not this one wearing an older
            // number: what this build writes carries the current version.
            assert_ne!(earlier.schema_version, LAUNCH_CONFIG_SCHEMA_VERSION);
        }
    }

    /// The launch's other two decisions round-trip when they are there and are
    /// written as no key at all when they are not.
    ///
    /// The second half is what keeps each bump additive: a launch that named
    /// neither is written as a document carrying nothing about drafting or
    /// validating, which is what an earlier reader accepts and what an earlier
    /// file already says.
    #[test]
    fn the_launch_level_keys_round_trip_when_named_and_are_omitted_when_they_are_not() {
        let named = LaunchConfig {
            pr_author_graph: Some("./graphs/pr-author.yaml".to_string()),
            node_validator: Some("./scripts/check-node.sh".to_string()),
            envelope_reviewer: Some("./scripts/review-envelope.sh".to_string()),
            writeback_item_budget: NonZeroU64::new(15),
            success_hook: Some("./scripts/follow-up.sh".to_string()),
            failure_hook: Some("./scripts/report-failure.sh".to_string()),
            hook_timeout: NonZeroU64::new(30),
            dispatch_env_hook: Some("./scripts/dispatch-env.sh".to_string()),
            dispatch_env_hook_timeout: NonZeroU64::new(20),
            ..LaunchConfig::default()
        };
        let rendered = serde_json::to_string(&named).expect("it serialises");
        assert_eq!(
            rendered,
            format!(
                r#"{{"schema_version":{LAUNCH_CONFIG_SCHEMA_VERSION},"pr_author_graph":"./graphs/pr-author.yaml","node_validator":"./scripts/check-node.sh","envelope_reviewer":"./scripts/review-envelope.sh","writeback_item_budget":15,"success_hook":"./scripts/follow-up.sh","failure_hook":"./scripts/report-failure.sh","hook_timeout":30,"dispatch_env_hook":"./scripts/dispatch-env.sh","dispatch_env_hook_timeout":20}}"#
            )
        );
        assert_eq!(
            serde_json::from_str::<LaunchConfig>(&rendered).expect("it re-parses"),
            named
        );

        let unnamed = LaunchConfig::default();
        let rendered = serde_json::to_string(&unnamed).expect("it serialises");
        for key in [
            "pr_author_graph",
            "node_validator",
            "envelope_reviewer",
            WRITEBACK_ITEM_BUDGET_KEY,
            "success_hook",
            "failure_hook",
            HOOK_TIMEOUT_KEY,
            "dispatch_env_hook",
            DISPATCH_ENV_HOOK_TIMEOUT_KEY,
        ] {
            assert!(
                !rendered.contains(key),
                "a launch that named no {key} was written one: {rendered}"
            );
        }
        assert_eq!(
            serde_json::from_str::<LaunchConfig>(&rendered).expect("it re-parses"),
            unnamed
        );
    }

    /// A config that declares no events round-trips as the file wrote it.
    ///
    /// The backward-compatible half, checked at the wire rather than through the
    /// types: `Filters::default()` and an explicit `filters: {}` are the same
    /// value in Rust whatever the serializer does, but writing the empty block
    /// out would have every consumer branching on a key that is always present
    /// and usually meaningless — and would stop a document written before the
    /// block existed from being what this build writes back.
    #[test]
    fn a_launch_config_declaring_no_events_omits_the_block_and_round_trips() {
        let bare = LaunchConfig::default();
        let rendered = serde_json::to_string(&bare).expect("it serialises");
        assert_eq!(
            rendered,
            format!(r#"{{"schema_version":{LAUNCH_CONFIG_SCHEMA_VERSION}}}"#)
        );
        assert_eq!(
            serde_json::from_str::<LaunchConfig>(&rendered).expect("it re-parses"),
            bare
        );

        // And the version alone is a whole document, at every version this build
        // reads: a config that says nothing else is what a launch naming no
        // filters already means.
        for version in LAUNCH_CONFIG_SCHEMA_VERSIONS_READ {
            let minimal: LaunchConfig =
                crate::yaml::from_str(&format!("schema_version: {version}\n"))
                    .expect("a bare config parses");
            assert_eq!(minimal.schema_version, version);
            assert!(minimal.filters.is_empty());
            assert_eq!(minimal.pr_author_graph, None);
            assert_eq!(minimal.node_validator, None);
            assert_eq!(minimal.envelope_reviewer, None);
            assert_eq!(minimal.writeback_item_budget, None);
            assert_eq!(minimal.success_hook, None);
            assert_eq!(minimal.failure_hook, None);
            assert_eq!(minimal.hook_timeout, None);
            assert_eq!(minimal.dispatch_env_hook, None);
            assert_eq!(minimal.dispatch_env_hook_timeout, None);
        }
    }

    /// Every filter shape survives the wire, and an empty list is never written.
    #[test]
    fn a_launch_config_round_trips_without_losing_or_inventing_a_field() {
        let full = golden();
        let text = crate::yaml::to_string(&full).expect("it serialises as YAML too");
        assert_eq!(
            crate::yaml::from_str::<LaunchConfig>(&text).expect("it re-parses"),
            full
        );

        // The unfiltered profile is `{}` on the wire — both lists empty, and
        // neither written — so a reader can tell "admits everything" from a
        // profile that was never declared.
        let value: Value = serde_json::from_str(GOLDEN).expect("the golden is JSON");
        assert_eq!(
            value["filters"]["profiles"][recorded_override()],
            serde_json::json!({})
        );
        assert!(
            value["filters"]["agentgraph"].get("include").is_none(),
            "an empty include was written out: {value}"
        );
    }

    /// Every golden's recorded override — under the name the unfiltered profile
    /// shipped as when it was written — still loads as the profile it declared,
    /// and is what a reader naming it is served; and a launch declaring
    /// `detailed` overrides the profile that ships under that name now.
    ///
    /// Two halves of one promise: a launch configuration already on disk keeps
    /// meaning what it meant, and the shipped name is overridable like the one
    /// before it was.
    #[test]
    fn a_recorded_override_still_loads_by_its_name_and_detailed_overrides_the_shipped_profile() {
        let retired = recorded_override();
        for (version, golden) in GOLDEN_EARLIER
            .iter()
            .copied()
            .chain(std::iter::once((LAUNCH_CONFIG_SCHEMA_VERSION, GOLDEN)))
        {
            let config: LaunchConfig = serde_json::from_str(golden)
                .unwrap_or_else(|why| panic!("the schema-{version} golden no longer loads: {why}"));
            assert_eq!(
                config
                    .filters
                    .profile(&retired)
                    .unwrap_or_else(|why| panic!(
                        "the schema-{version} golden's `{retired}` override is not a profile the \
                     run has: {why}"
                    )),
                EventFilter::default(),
                "the schema-{version} golden's `{retired}` override is not the profile it declared"
            );
            // And it is the launch's own, not a shipped one wearing that name.
            assert!(
                Filters::default().profile(&retired).is_err(),
                "`{retired}` reads as a shipped profile, so the golden's override proved nothing"
            );
        }

        let mine = EventFilter {
            include: vec![Matcher {
                kind: Some("node-*".to_string()),
                ..Matcher::default()
            }],
            exclude: Vec::new(),
        };
        let launch = Filters {
            profiles: [(DETAILED_PROFILE.to_string(), mine.clone())]
                .into_iter()
                .collect(),
            ..Filters::default()
        };
        assert_eq!(
            launch.profile(DETAILED_PROFILE).expect("the launch's own"),
            mine,
            "the shipped `detailed` profile was read instead of the launch's override"
        );
        assert_eq!(
            Filters::default()
                .profile(DETAILED_PROFILE)
                .expect("detailed ships"),
            EventFilter::default(),
            "a launch declaring nothing is not served the shipped `detailed` profile"
        );
    }

    /// A config already on disk carrying a blank `pr_author_graph` reads exactly
    /// as it always did.
    ///
    /// The regression this exists for: the blank-value refusal that arrived with
    /// `node_validator` was written for every key at once, and applied to
    /// `pr_author_graph` it turns down a document an operator wrote against a
    /// build that accepted it — a launch broken over a key its author never
    /// touched. Whatever a blank drafting graph meant at version 2 it goes on
    /// meaning: the value is read as written, `Some("")` and not `None`, and the
    /// document loads.
    ///
    /// Held at both versions that have the key, and with the surrounding block
    /// intact, because what has to keep working is the file as it is on disk
    /// rather than the key on its own.
    #[test]
    fn a_config_carrying_a_blank_drafting_graph_still_loads_as_it_always_did() {
        let root = std::env::temp_dir().join(format!(
            "onepipeline-config-blank-drafting-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&root).expect("a scratch directory");

        for version in [2, LAUNCH_CONFIG_SCHEMA_VERSION] {
            for written in ["\"\"", "\"   \""] {
                let path = root.join(format!("v{version}-{}.yaml", written.len()));
                std::fs::write(
                    &path,
                    format!(
                        "schema_version: {version}\n\
                         pr_author_graph: {written}\n\
                         filters:\n\
                        \x20 vcs:\n\
                        \x20   include:\n\
                        \x20     - kind: session-closed\n"
                    ),
                )
                .expect("the config is written");

                let read = LaunchConfig::load(&path).unwrap_or_else(|refusal| {
                    panic!(
                        "a schema-{version} config carrying a blank `pr_author_graph` no longer \
                         loads, which breaks every one already on disk: {refusal}"
                    )
                });
                assert_eq!(
                    read.pr_author_graph.as_deref(),
                    // As written, whitespace and all: this build does not decide
                    // for an operator what their blank value meant.
                    Some(written.trim_matches('"')),
                    "a blank drafting graph was read as something other than what the file said"
                );
                assert_eq!(read.schema_version, version);
                // The rest of the document is untouched by any of this.
                assert!(read.filters.vcs.is_some(), "the block was dropped");
                assert_eq!(read.node_validator, None);
                assert_eq!(read.envelope_reviewer, None);
                assert_eq!(read.writeback_item_budget, None);
            }
        }
        std::fs::remove_dir_all(&root).ok();
    }

    /// A run-end hook present and blank loads, as a launch saying it has none.
    ///
    /// Deliberately not the validator's and the reviewer's refusal: the contract
    /// states a blank hook as naming none, so the document reads as written and
    /// the launch decides what it means.
    #[test]
    fn a_blank_run_end_hook_is_kept_as_written_rather_than_refused() {
        let root = std::env::temp_dir().join(format!(
            "onepipeline-config-blank-hook-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&root).expect("a scratch directory");
        let path = root.join("blank.yaml");
        std::fs::write(
            &path,
            format!(
                "schema_version: {LAUNCH_CONFIG_SCHEMA_VERSION}\nsuccess_hook: \"\"\n\
                 failure_hook: \"   \"\n"
            ),
        )
        .expect("the config is written");
        let read = LaunchConfig::load(&path).expect("a blank hook loads");
        assert_eq!(read.success_hook.as_deref(), Some(""));
        assert_eq!(read.failure_hook.as_deref(), Some("   "));
        assert_eq!(read.hook_timeout, None);
        std::fs::remove_dir_all(&root).ok();
    }

    /// The version is refused by its number, an unknown key by its name, and a
    /// key an earlier version never had by *that* key's name.
    #[test]
    fn a_launch_config_this_build_cannot_read_is_refused_by_name() {
        let root = std::env::temp_dir().join(format!("onepipeline-config-{}", std::process::id()));
        std::fs::create_dir_all(&root).expect("a scratch directory");
        let written = |name: &str, body: &str| {
            let path = root.join(name);
            std::fs::write(&path, body).expect("the config is written");
            path
        };

        // A number this build has never written, told the versions it reads.
        let unread = LAUNCH_CONFIG_SCHEMA_VERSION + 1;
        let later = LaunchConfig::load(&written(
            "later.yaml",
            &format!("schema_version: {unread}\n"),
        ))
        .expect_err("a version this build does not read is refused");
        let said = later.to_string();
        assert!(said.contains(&format!("schema_version {unread}")), "{said}");
        for version in LAUNCH_CONFIG_SCHEMA_VERSIONS_READ {
            assert!(
                said.contains(&version.to_string()),
                "the refusal does not name version {version}, which this build reads: {said}"
            );
        }

        // A key the version this document declares never had: refused by that
        // key's name, because the key is what its author has to act on and the
        // alternative is a drafting graph nobody drafts with, or a validator
        // that checks nothing.
        //
        // Each key is refused by **its own** arrival version rather than by the
        // schema's current number: a version-2 config naming the drafting graph
        // version 2 introduced is a document this build reads, and a rule
        // written the other way would have turned it down the day an unrelated
        // key moved the schema on.
        for (key, arrived, value) in [
            ("pr_author_graph", 2, "./graphs/pr-author.yaml"),
            ("node_validator", 3, "./scripts/check-node.sh"),
            ("envelope_reviewer", 4, "./scripts/review-envelope.sh"),
            (WRITEBACK_ITEM_BUDGET_KEY, 5, "12"),
            ("success_hook", 6, "./scripts/follow-up.sh"),
            ("failure_hook", 6, "./scripts/report-failure.sh"),
            (HOOK_TIMEOUT_KEY, 6, "45"),
            ("dispatch_env_hook", 8, "./scripts/dispatch-env.sh"),
            (DISPATCH_ENV_HOOK_TIMEOUT_KEY, 8, "20"),
        ] {
            let early = LaunchConfig::load(&written(
                &format!("early-{key}.yaml"),
                &format!("schema_version: {}\n{key}: {value}\n", arrived - 1),
            ))
            .expect_err("a key a declared version never had is refused");
            let said = early.to_string();
            assert!(said.contains(&format!("`{key}`")), "{said}");
            assert!(said.contains(&format!("schema {arrived} key")), "{said}");

            // And the same document at the version that has it is read.
            let read = LaunchConfig::load(&written(
                &format!("arrived-{key}.yaml"),
                &format!("schema_version: {arrived}\n{key}: {value}\n"),
            ))
            .expect("the version that declares the key reads it");
            let budget = read
                .writeback_item_budget
                .map(|seconds| seconds.to_string());
            let timeout = read.hook_timeout.map(|seconds| seconds.to_string());
            let dispatch_timeout = read
                .dispatch_env_hook_timeout
                .map(|seconds| seconds.to_string());
            let named = match key {
                "pr_author_graph" => read.pr_author_graph.as_deref(),
                "node_validator" => read.node_validator.as_deref(),
                "envelope_reviewer" => read.envelope_reviewer.as_deref(),
                "success_hook" => read.success_hook.as_deref(),
                "failure_hook" => read.failure_hook.as_deref(),
                "dispatch_env_hook" => read.dispatch_env_hook.as_deref(),
                HOOK_TIMEOUT_KEY => timeout.as_deref(),
                DISPATCH_ENV_HOOK_TIMEOUT_KEY => dispatch_timeout.as_deref(),
                _ => budget.as_deref(),
            };
            assert_eq!(named, Some(value));
        }

        // A hook key present and blank: a decision half-written rather than a
        // launch that declared nothing. Both of them, because each is refused
        // from the version it arrived at rather than only the newest one.
        for key in ["node_validator", "envelope_reviewer"] {
            let blank = LaunchConfig::load(&written(
                &format!("blank-{key}.yaml"),
                &format!("schema_version: {LAUNCH_CONFIG_SCHEMA_VERSION}\n{key}: \"   \"\n"),
            ))
            .expect_err("a hook that names nothing is refused");
            let said = blank.to_string();
            assert!(
                said.contains(&format!("`{key}`")) && said.contains("names nothing"),
                "{said}"
            );
        }

        // The budget present and blank is the same half-written decision, in
        // each spelling a YAML author reaches for: the bare key, and an empty or
        // whitespace string. A number has no blank to be read as, so serde's own
        // reading would take the first as the key omitted and the other two as
        // a type it did not expect — and each has to be refused by the key's
        // own name instead, with the sentence the hook keys are.
        for (spelled, written_as) in [
            ("bare", format!("{WRITEBACK_ITEM_BUDGET_KEY}:")),
            ("empty", format!("{WRITEBACK_ITEM_BUDGET_KEY}: \"\"")),
            ("spaces", format!("{WRITEBACK_ITEM_BUDGET_KEY}: \"   \"")),
        ] {
            let blank = LaunchConfig::load(&written(
                &format!("blank-budget-{spelled}.yaml"),
                &format!("schema_version: {LAUNCH_CONFIG_SCHEMA_VERSION}\n{written_as}\n"),
            ))
            .expect_err("a budget that names nothing is refused");
            let said = blank.to_string();
            assert!(
                said.contains(&format!("`{WRITEBACK_ITEM_BUDGET_KEY}`")),
                "a {spelled} budget was not refused by the key's name: {said}"
            );
        }
        // And a budget of zero is refused by name too, rather than read as a
        // launch that named none: zero is no budget at all, so it never falls
        // through to the shipped default.
        let zero = LaunchConfig::load(&written(
            "zero-budget.yaml",
            &format!(
                "schema_version: {LAUNCH_CONFIG_SCHEMA_VERSION}\n{WRITEBACK_ITEM_BUDGET_KEY}: 0\n"
            ),
        ))
        .expect_err("a budget of zero is refused");
        let said = zero.to_string();
        assert!(
            said.contains(&format!("`{WRITEBACK_ITEM_BUDGET_KEY}`")) && said.contains("zero"),
            "{said}"
        );
        // A negative or fractional number is not a whole number of seconds, and
        // the refusal still names the key.
        for (spelled, value) in [("negative", "-5"), ("fractional", "2.5")] {
            let refused = LaunchConfig::load(&written(
                &format!("{spelled}-budget.yaml"),
                &format!(
                    "schema_version: {LAUNCH_CONFIG_SCHEMA_VERSION}\n{WRITEBACK_ITEM_BUDGET_KEY}: {value}\n"
                ),
            ))
            .expect_err("a budget that is not a whole number of seconds is refused");
            let said = refused.to_string();
            assert!(
                said.contains(WRITEBACK_ITEM_BUDGET_KEY),
                "a {spelled} budget was not refused by the key's name: {said}"
            );
        }

        // A hook timeout — either hook's — is refused on the budget's terms, by
        // its own name: blank in each spelling, zero, and anything that is not a
        // whole number.
        for key in [HOOK_TIMEOUT_KEY, DISPATCH_ENV_HOOK_TIMEOUT_KEY] {
            for (spelled, written_as) in [
                ("bare", format!("{key}:")),
                ("empty", format!("{key}: \"\"")),
                ("zero", format!("{key}: 0")),
                ("negative", format!("{key}: -5")),
                ("fractional", format!("{key}: 2.5")),
            ] {
                let refused = LaunchConfig::load(&written(
                    &format!("{key}-{spelled}.yaml"),
                    &format!("schema_version: {LAUNCH_CONFIG_SCHEMA_VERSION}\n{written_as}\n"),
                ))
                .expect_err("a timeout that is not a positive whole number is refused");
                let said = refused.to_string();
                assert!(
                    said.contains(&format!("`{key}`")),
                    "a {spelled} timeout was not refused by the key's name: {said}"
                );
                if spelled == "zero" {
                    assert!(said.contains("zero"), "{said}");
                }
            }
        }

        let stray = LaunchConfig::load(&written(
            "stray.yaml",
            "schema_version: 1\nfilterz:\n  vcs: {}\n",
        ))
        .expect_err("a key this schema does not declare is refused");
        assert!(stray.to_string().contains("filterz"), "{stray}");

        // The filter grammar's own refusals reach here too: the config is one
        // more boundary the same spec crosses.
        let unusable = LaunchConfig::load(&written(
            "unusable.yaml",
            "schema_version: 1\nfilters:\n  vcs:\n    include:\n      - role: agent\n",
        ))
        .expect_err("a matcher field the grammar does not have is refused");
        assert!(unusable.to_string().contains("role"), "{unusable}");

        let missing = LaunchConfig::load(&root.join("nothing-here.yaml"))
            .expect_err("a file that is not there is refused");
        assert!(missing.to_string().contains("nothing-here"), "{missing}");

        let _ = std::fs::remove_dir_all(&root);
    }
}
