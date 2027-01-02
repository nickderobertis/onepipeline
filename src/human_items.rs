//! Human attention records and their version-one wire contract.
mod approval;
pub mod config;
pub(crate) mod delivery;
mod durable;
mod expiry;
pub(crate) mod finishing;
mod live;
pub mod phases;
mod present;
pub(crate) mod projection;
pub(crate) mod quote;
pub(crate) mod runtime;
pub use approval::REREAD;
pub(crate) use live::validate_input;
pub use live::{item_id_for, Actor, HumanItems, ReadMode, ReadTelemetry, RUN_ENDED, TELEMETRY_ENV};
/// The store priority vocabulary; human-item boundaries reject None.
pub use onetaskgraph_plugin_api::Priority;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

pub use crate::provenance::Provenance;

/// The human-item journal relative to the engine home (the runs root).
pub const JOURNAL_PATH: &str = "human-items/events.ndjson";

fn nonempty<'de, D: serde::Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    let value = String::deserialize(d)?;
    if value.trim().is_empty() {
        return Err(serde::de::Error::custom("must not be blank"));
    }
    Ok(value)
}
fn priority<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Priority, D::Error> {
    let value = Priority::deserialize(d)?;
    if value == Priority::None {
        return Err(serde::de::Error::custom("human items require a priority"));
    }
    Ok(value)
}
pub(crate) fn priority_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
    let values: Vec<_> = Priority::ALL
        .into_iter()
        .filter(|p| *p != Priority::None)
        .map(Priority::as_str)
        .collect();
    schemars::json_schema!({"type":"string","enum":values})
}
fn version<'de, D: serde::Deserializer<'de>>(d: D) -> Result<u32, D::Error> {
    match u32::deserialize(d)? {
        1 => Ok(1),
        _ => Err(serde::de::Error::custom("expected schema_version 1")),
    }
}

/// The human-item event schema version this build writes: 2, whose actions,
/// resolutions and `by` say whose words they are.
pub const EVENT_SCHEMA_VERSION: u32 = 2;

fn event_version<'de, D: serde::Deserializer<'de>>(d: D) -> Result<u32, D::Error> {
    match u32::deserialize(d)? {
        version @ (1 | EVENT_SCHEMA_VERSION) => Ok(version),
        _ => Err(serde::de::Error::custom("expected schema_version 1 or 2")),
    }
}

// llmlint: ignore-block[invalid_states_unrepresentable] The approved human-item contract publishes flat records with these fields and imports onetaskgraph Priority, whose None variant cannot be removed here. Replacing those public fields with private constructors or a state enum changes that surface; deserialization and sample action boundaries validate the combinations instead.
macro_rules! validated_record {
    ($(#[$meta:meta])* pub struct $name:ident, $wire:ident { $( $(#[$field_meta:meta])* pub $field:ident: $ty:ty, )* }) => {
        #[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
        $(#[$meta])*
        #[serde(deny_unknown_fields)]
        pub struct $name { $( $(#[$field_meta])* pub $field: $ty, )* }
        #[derive(Deserialize, JsonSchema)]
        #[serde(deny_unknown_fields)]
        struct $wire { $( $(#[$field_meta])* $field: $ty, )* }
        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: serde::Deserializer<'de>>(decoder: D) -> Result<Self, D::Error> {
                let wire = $wire::deserialize(decoder)?;
                let value = Self { $( $field: wire.$field, )* };
                value.validate().map_err(serde::de::Error::custom)?;
                Ok(value)
            }
        }
    };
}
// llmlint: ignore-end[invalid_states_unrepresentable]

/// The human item kind.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema, clap::ValueEnum,
)]
#[serde(rename_all = "kebab-case")]
pub enum HumanItemKind {
    /// Task.
    Task,
    /// Question.
    Question,
}

/// The human item state.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema, clap::ValueEnum,
)]
#[serde(rename_all = "kebab-case")]
pub enum HumanItemState {
    /// Open.
    Open,
    /// Answered.
    Answered,
    /// Completed.
    Completed,
    /// Dismissed.
    Dismissed,
    /// Retired by the engine once one of its expiry conditions held.
    Expired,
}

/// The originating session and optional run and plan.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct HumanItemOwner {
    /// Session.
    pub session: String,
    /// Run.
    #[serde(deserialize_with = "required_option")]
    #[schemars(required, schema_with = "nullable::<String>")]
    pub run: Option<String>,
    /// Plan.
    #[serde(deserialize_with = "required_option")]
    #[schemars(required, schema_with = "nullable::<String>")]
    pub plan: Option<String>,
}

/// The scope held by an open item; never a presentation filter.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "scope", rename_all = "kebab-case", deny_unknown_fields)]
pub enum HumanItemBlock {
    /// Holds nothing.
    Nothing,
    /// Holds work in a run.
    Work {
        /// Run identifier.
        run: String,
        /// Node identifier.
        node: String,
    },
    /// Holds a whole plan.
    Plan {
        /// Plan identifier.
        plan: String,
    },
    /// Holds all work on the host.
    Host,
}

/// Who resolved an item and what they said.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct HumanItemResolution {
    /// Actor.
    pub actor: String,
    /// On behalf of.
    #[serde(deserialize_with = "required_option")]
    #[schemars(required, schema_with = "nullable::<String>")]
    pub on_behalf_of: Option<String>,
    /// Text.
    #[serde(deserialize_with = "required_option")]
    #[schemars(required, schema_with = "nullable::<String>")]
    pub text: Option<String>,
    /// The picked choice's id: only an answered question carries one, and it is omitted when null.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    // llmlint: ignore[invalid_states_unrepresentable] The contract publishes `choice` as the picked id's string on this flat resolution; HumanItem's validate refuses one naming no choice of the item and any on a resolution that is not an answer.
    pub choice: Option<String>,
    /// Reason.
    #[serde(deserialize_with = "required_option")]
    #[schemars(required, schema_with = "nullable::<String>")]
    pub reason: Option<String>,
    /// Whose words it is: the manager's own, or the user's relayed. Omitted while
    /// it is the manager's, and absent from every record written before the field
    /// existed, which reads as the manager's.
    #[serde(default, skip_serializing_if = "Provenance::is_manager")]
    pub provenance: Provenance,
    /// The expiry condition that held, as the item stored it: present only on an
    /// expired item, and omitted otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub condition: Option<HumanItemExpiryCondition>,
}

/// An opaque approval authority reference captured when raised.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct HumanItemApproval {
    /// Board copy.
    pub board_copy: String,
    /// Key.
    pub key: String,
}

// llmlint: ignore-block[invalid_states_unrepresentable] The contract publishes the binding as the flat `approval_action:{adapter,choice?}` beside `approval`, both JSON strings; HumanItem's and HumanItemInput's validate refuse a blank adapter, a choice naming none of the item's own, a question's binding without one and a task's with one, so no record holding a malformed binding is decoded or raised.
/// The configured approval adapter a plan-owned item approves through, captured when
/// raised: the adapter's name, and on a question the one choice that approves.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct HumanItemApprovalAction {
    /// A key of the host's `human_items.approval_adapters`, never a command.
    #[schemars(length(min = 1), pattern(r"\S"))]
    pub adapter: String,
    /// The id of the choice that approves: stated on a question, omitted on a task.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub choice: Option<String>,
}
// llmlint: ignore-end[invalid_states_unrepresentable]

// llmlint: ignore-block[invalid_states_unrepresentable] The contract publishes a plan's approval as the flat `{adapter,board_copy,key,choice?}` of JSON strings; `HumanItemMetadata::check` is the loader boundary that refuses a blank adapter, reference or choice and a choice the node does not offer, naming the node, and the raise refuses a reference an output left blank.
/// A plan human node's approval: the configured adapter its item approves through
/// and the opaque reference it approves.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct HumanItemMetadataApproval {
    /// A key of the host's `human_items.approval_adapters`, read as written.
    #[schemars(length(min = 1), pattern(r"\S"))]
    pub adapter: String,
    /// The reference's board copy; may quote `${steps.<node>.<output>}`.
    #[schemars(length(min = 1), pattern(r"\S"))]
    pub board_copy: String,
    /// The reference's key; may quote `${steps.<node>.<output>}`.
    #[schemars(length(min = 1), pattern(r"\S"))]
    pub key: String,
    /// The id of the choice that approves, read as written: required on a question,
    /// refused on a task.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub choice: Option<String>,
}
// llmlint: ignore-end[invalid_states_unrepresentable]

/// An associated tracker task.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct HumanItemTracker {
    /// Task.
    pub task: String,
    /// Url.
    pub url: String,
}

/// The most choices one question may offer.
pub const MAX_CHOICES: usize = 6;
/// The most characters a choice's title may hold.
pub const MAX_CHOICE_TITLE_CHARS: usize = 80;
/// The most answers one batch may carry.
pub const MAX_BATCH_ANSWERS: usize = 50;

// llmlint: ignore-block[invalid_states_unrepresentable] The contract publishes a choice as three JSON strings on this flat record, and the schema and the page validate those. A constrained id or title type would change the published shape; the deserializer and validate_choices at every raise refuse each malformed one.
validated_record! {
/// One answer a question offers.
pub struct HumanItemChoice, HumanItemChoiceWire {
    /// Unique within its item, lowercase letters, digits and hyphens.
    #[schemars(regex(pattern = "^[a-z0-9][a-z0-9-]{0,63}$"))]
    pub id: String,
    /// One nonblank line.
    #[schemars(length(min = 1, max = 80), regex(pattern = r"^[^\r\n]*\S[^\r\n]*$"))]
    pub title: String,
    /// Nonblank markdown.
    #[schemars(length(min = 1), pattern(r"\S"))]
    pub description: String,
}
}
// llmlint: ignore-end[invalid_states_unrepresentable]

/// The most expiry conditions one item may declare.
pub(crate) const MAX_EXPIRY_CONDITIONS: usize = 8;
/// The shortest and longest a check may run, in seconds.
pub(crate) const CHECK_TIMEOUT_SECONDS: std::ops::RangeInclusive<u32> = 1..=60;
/// The shortest and longest a check waits between its runs, in seconds.
pub(crate) const CHECK_INTERVAL_SECONDS: std::ops::RangeInclusive<u32> = 10..=86_400;
/// A check's timeout where its condition states none.
pub(crate) const DEFAULT_CHECK_TIMEOUT_SECONDS: u32 = 10;
/// A check's interval where its condition states none.
pub(crate) const DEFAULT_CHECK_INTERVAL_SECONDS: u32 = 60;
/// The variable a check is told the id of the item it checks by.
pub(crate) const CHECK_ITEM_ENV: &str = "ONEPIPELINE_HUMAN_ITEM_ID";

/// What a `run` expiry condition waits for its run to reach.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum HumanItemRunEnding {
    /// Every node of the run is done.
    Settled,
    /// The run reached any ending: settled, ended failed, ended unfinished or ended stopped.
    Ended,
}

macro_rules! expiry_condition {
    ($(#[$meta:meta])* $vis:vis enum $name:ident) => {
        $(#[$meta])*
        #[serde(tag = "when", rename_all = "kebab-case", deny_unknown_fields)]
        $vis enum $name {
            /// Holds once its moment is reached.
            Time {
                /// The moment, RFC 3339. A stored item always holds it.
                #[serde(default, skip_serializing_if = "Option::is_none")]
                at: Option<String>,
                /// Seconds after the raise, resolved into `at` when the item is raised.
                #[serde(default, skip_serializing_if = "Option::is_none")]
                after_seconds: Option<u64>,
                /// What an expiry by this condition records.
                #[serde(default, skip_serializing_if = "Option::is_none")]
                reason: Option<String>,
            },
            /// Holds once the run reaches what `on` names.
            Run {
                /// The run.
                run: String,
                /// Settled, or any ending.
                on: HumanItemRunEnding,
                /// What an expiry by this condition records.
                #[serde(default, skip_serializing_if = "Option::is_none")]
                reason: Option<String>,
            },
            /// Holds once the node has a settlement of any outcome.
            Node {
                /// The run, which may be other than the raiser's.
                run: String,
                /// The node.
                node: String,
                /// What an expiry by this condition records.
                #[serde(default, skip_serializing_if = "Option::is_none")]
                reason: Option<String>,
            },
            /// Holds once its program, run as argv with no shell, prints `{"expired": true}`.
            Check {
                /// The program and its arguments.
                command: Vec<String>,
                /// Where it runs, absolute; stored as the raising process's working directory
                /// where the raise names none.
                #[serde(default, skip_serializing_if = "Option::is_none")]
                cwd: Option<String>,
                /// How long it may run, 1 to 60 seconds; 10 where unstated.
                #[serde(default, skip_serializing_if = "Option::is_none")]
                timeout_seconds: Option<u32>,
                /// How long after its last run it runs again, 10 to 86400 seconds; 60 where
                /// unstated.
                #[serde(default, skip_serializing_if = "Option::is_none")]
                interval_seconds: Option<u32>,
                /// What an expiry by this condition records where the check prints none.
                #[serde(default, skip_serializing_if = "Option::is_none")]
                reason: Option<String>,
            },
        }
    };
}

// llmlint: ignore-block[invalid_states_unrepresentable] The contract publishes a condition as one flat JSON object tagged by `when`, a time condition holding exactly one of `at` and `after_seconds`; a nested enum would change that wire shape. The decoder refuses both, neither, a blank reason or an out-of-range bound, and `HumanItem`'s decoder refuses `after_seconds` and a missing `cwd` on a stored item.
expiry_condition! {
/// One declared condition under which an open item stops mattering, tagged by `when`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub enum HumanItemExpiryCondition
}
expiry_condition! {
/// A condition as written, before its rules are checked.
#[derive(Deserialize)]
enum HumanItemExpiryConditionWire
}
// llmlint: ignore-end[invalid_states_unrepresentable]

impl From<HumanItemExpiryConditionWire> for HumanItemExpiryCondition {
    fn from(wire: HumanItemExpiryConditionWire) -> Self {
        use HumanItemExpiryConditionWire as W;
        match wire {
            W::Time {
                at,
                after_seconds,
                reason,
            } => Self::Time {
                at,
                after_seconds,
                reason,
            },
            W::Run { run, on, reason } => Self::Run { run, on, reason },
            W::Node { run, node, reason } => Self::Node { run, node, reason },
            W::Check {
                command,
                cwd,
                timeout_seconds,
                interval_seconds,
                reason,
            } => Self::Check {
                command,
                cwd,
                timeout_seconds,
                interval_seconds,
                reason,
            },
        }
    }
}

impl<'de> Deserialize<'de> for HumanItemExpiryCondition {
    fn deserialize<D: serde::Deserializer<'de>>(decoder: D) -> Result<Self, D::Error> {
        let condition = Self::from(HumanItemExpiryConditionWire::deserialize(decoder)?);
        condition.validate().map_err(serde::de::Error::custom)?;
        Ok(condition)
    }
}

impl JsonSchema for HumanItemExpiryCondition {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "HumanItemExpiryCondition".into()
    }
    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        let reason = serde_json::json!({"type": "string", "minLength": 1, "pattern": "\\S"});
        let nonblank = serde_json::json!({"type": "string", "minLength": 1, "pattern": "\\S"});
        schemars::json_schema!({
            "description": "One declared condition under which an open item stops mattering, tagged by `when`.",
            "oneOf": [
                {
                    "type": "object",
                    "properties": {
                        "when": {"const": "time"},
                        "at": {"type": "string", "format": "date-time"},
                        "after_seconds": {"type": "integer", "minimum": 1},
                        "reason": reason
                    },
                    "required": ["when"],
                    "oneOf": [{"required": ["at"]}, {"required": ["after_seconds"]}],
                    "additionalProperties": false
                },
                {
                    "type": "object",
                    "properties": {
                        "when": {"const": "run"},
                        "run": nonblank,
                        "on": {"enum": ["settled", "ended"]},
                        "reason": reason
                    },
                    "required": ["when", "run", "on"],
                    "additionalProperties": false
                },
                {
                    "type": "object",
                    "properties": {
                        "when": {"const": "node"},
                        "run": nonblank,
                        "node": nonblank,
                        "reason": reason
                    },
                    "required": ["when", "run", "node"],
                    "additionalProperties": false
                },
                {
                    "type": "object",
                    "properties": {
                        "when": {"const": "check"},
                        "command": {
                            "type": "array",
                            "items": {"type": "string"},
                            "minItems": 1,
                            "prefixItems": [nonblank]
                        },
                        // Absolute: rooted at `/`, at a drive letter, or a UNC share.
                        "cwd": {"type": "string", "pattern": r"^(/|\\|[A-Za-z]:[\\/])"},
                        "timeout_seconds": {
                            "type": "integer",
                            "minimum": *CHECK_TIMEOUT_SECONDS.start(),
                            "maximum": *CHECK_TIMEOUT_SECONDS.end()
                        },
                        "interval_seconds": {
                            "type": "integer",
                            "minimum": *CHECK_INTERVAL_SECONDS.start(),
                            "maximum": *CHECK_INTERVAL_SECONDS.end()
                        },
                        "reason": reason
                    },
                    "required": ["when", "command"],
                    "additionalProperties": false
                }
            ]
        })
    }
}

impl HumanItemExpiryCondition {
    /// What an expiry by this condition records where nothing else says: its own
    /// `reason`, when it states one.
    pub(crate) fn reason(&self) -> Option<&str> {
        match self {
            Self::Time { reason, .. }
            | Self::Run { reason, .. }
            | Self::Node { reason, .. }
            | Self::Check { reason, .. } => reason.as_deref(),
        }
    }

    /// The rules every condition is held to, wherever it is written.
    fn validate(&self) -> Result<(), String> {
        if self.reason().is_some_and(|r| r.trim().is_empty()) {
            return Err("an expiry condition's reason must not be blank".into());
        }
        match self {
            Self::Time {
                at, after_seconds, ..
            } => match (at, after_seconds) {
                (Some(at), None) if rfc3339_millis(at).is_none() => Err(format!(
                    "an expiry time's `at` {at:?} is not an RFC 3339 moment"
                )),
                (Some(_), None) | (None, Some(1..)) => Ok(()),
                (None, Some(0)) => Err("an expiry time's `after_seconds` is positive".into()),
                _ => Err("an expiry time names exactly one of `at` and `after_seconds`".into()),
            },
            Self::Run { run, .. } if run.trim().is_empty() => {
                Err("a run expiry condition names its run".into())
            }
            Self::Node { run, node, .. } if run.trim().is_empty() || node.trim().is_empty() => {
                Err("a node expiry condition names its run and node".into())
            }
            Self::Run { .. } | Self::Node { .. } => Ok(()),
            Self::Check {
                command,
                cwd,
                timeout_seconds,
                interval_seconds,
                ..
            } => {
                if command.first().is_none_or(|p| p.trim().is_empty()) {
                    return Err("a check names a nonblank program".into());
                }
                if cwd
                    .as_deref()
                    .is_some_and(|cwd| !check_cwd_is_absolute(cwd))
                {
                    return Err("a check's cwd is an absolute path".into());
                }
                if timeout_seconds.is_some_and(|t| !CHECK_TIMEOUT_SECONDS.contains(&t)) {
                    return Err(format!(
                        "a check's timeout_seconds is {} to {}",
                        CHECK_TIMEOUT_SECONDS.start(),
                        CHECK_TIMEOUT_SECONDS.end()
                    ));
                }
                if interval_seconds.is_some_and(|i| !CHECK_INTERVAL_SECONDS.contains(&i)) {
                    return Err(format!(
                        "a check's interval_seconds is {} to {}",
                        CHECK_INTERVAL_SECONDS.start(),
                        CHECK_INTERVAL_SECONDS.end()
                    ));
                }
                Ok(())
            }
        }
    }
}

/// Whether a check's `cwd` is absolute, read the same on every platform the engine ships for,
/// so an item validates identically wherever it is read: a leading `/` or `\` (a POSIX root, a
/// UNC share) or a drive root (`C:\build`, `C:/build`) — the schema's own `cwd` pattern.
/// `Path::is_absolute` differs by host — a Windows engine reads `/srv/build` as relative to its
/// drive — so it would refuse there an item another host raised.
fn check_cwd_is_absolute(cwd: &str) -> bool {
    match cwd.as_bytes() {
        [b'/' | b'\\', ..] => true,
        [drive, b':', b'\\' | b'/', ..] => drive.is_ascii_alphabetic(),
        _ => false,
    }
}

/// Whether `expiry` may be declared: at most [`MAX_EXPIRY_CONDITIONS`], each by the
/// rules every condition keeps, and — on a `stored` item — every time resolved to its
/// `at` and every check holding its `cwd`.
fn validate_expiry(expiry: &[HumanItemExpiryCondition], stored: bool) -> Result<(), String> {
    if expiry.len() > MAX_EXPIRY_CONDITIONS {
        return Err(format!(
            "an item declares at most {MAX_EXPIRY_CONDITIONS} expiry conditions"
        ));
    }
    for condition in expiry {
        condition.validate()?;
        match condition {
            HumanItemExpiryCondition::Time { at: None, .. } if stored => {
                return Err("a stored expiry time holds its resolved `at`".into());
            }
            HumanItemExpiryCondition::Check { cwd: None, .. } if stored => {
                return Err("a stored check holds its absolute `cwd`".into());
            }
            _ => {}
        }
    }
    Ok(())
}

/// A plan's or a hook's conditions read as written, so the check that knows the node or
/// the hook is what refuses a malformed one, rather than a decoder error naming a line.
fn unchecked_expiry<'de, D: serde::Deserializer<'de>>(
    decoder: D,
) -> Result<Vec<HumanItemExpiryCondition>, D::Error> {
    Ok(Vec::<HumanItemExpiryConditionWire>::deserialize(decoder)?
        .into_iter()
        .map(HumanItemExpiryCondition::from)
        .collect())
}

/// Every condition of `expiry` as a stored item holds it: an `after_seconds` resolved
/// against `raised_ms`, and a check's `cwd` defaulted to `cwd`.
///
/// # Errors
///
/// A time past what a clock can say, or no working directory to default to.
pub(crate) fn resolve_expiry(
    expiry: Vec<HumanItemExpiryCondition>,
    raised_ms: u64,
    cwd: impl Fn() -> Option<std::path::PathBuf>,
) -> Result<Vec<HumanItemExpiryCondition>, String> {
    expiry
        .into_iter()
        .map(|condition| match condition {
            HumanItemExpiryCondition::Time {
                at: None,
                after_seconds: Some(seconds),
                reason,
            } => {
                let at = seconds
                    .checked_mul(1000)
                    .and_then(|ms| raised_ms.checked_add(ms))
                    .filter(|ms| *ms < 253_402_300_800_000)
                    .ok_or_else(|| {
                        format!("{seconds} seconds after the raise is past year 9999")
                    })?;
                Ok(HumanItemExpiryCondition::Time {
                    at: Some(crate::sys::rfc3339_from_millis(at)),
                    after_seconds: None,
                    reason,
                })
            }
            HumanItemExpiryCondition::Check {
                command,
                cwd: None,
                timeout_seconds,
                interval_seconds,
                reason,
            } => Ok(HumanItemExpiryCondition::Check {
                command,
                // llmlint: ignore[changed_behavior_has_e2e] only a process whose working directory was removed from under it has none, which a subprocess journey cannot arrange portably; the refusal is the raise's own Conflict, the path every malformed raise the time journey refuses takes.
                cwd: Some(
                    cwd()
                        .and_then(|dir| std::path::absolute(dir).ok())
                        .ok_or("a check names no cwd and the raising process has none")?
                        .to_string_lossy()
                        .into_owned(),
                ),
                timeout_seconds,
                interval_seconds,
                reason,
            }),
            other => Ok(other),
        })
        .collect()
}

/// An RFC 3339 moment as epoch milliseconds: `YYYY-MM-DDThh:mm:ss`, an optional
/// fraction, and `Z` or a `±hh:mm` offset. `None` for anything else, or a moment
/// before 1970.
pub(crate) fn rfc3339_millis(text: &str) -> Option<u64> {
    let b = text.as_bytes();
    let digits = |from: usize, len: usize| -> Option<i64> {
        let part = b.get(from..from + len)?;
        part.iter()
            .all(u8::is_ascii_digit)
            .then(|| std::str::from_utf8(part).ok()?.parse().ok())?
    };
    let sep = |at: usize, any: &[u8]| b.get(at).is_some_and(|c| any.contains(c));
    if !(sep(4, b"-") && sep(7, b"-") && sep(10, b"Tt ") && sep(13, b":") && sep(16, b":")) {
        return None;
    }
    let (year, month, day) = (digits(0, 4)?, digits(5, 2)?, digits(8, 2)?);
    let (hour, minute, second) = (digits(11, 2)?, digits(14, 2)?, digits(17, 2)?);
    let mut at = 19;
    let mut millis = 0;
    if sep(at, b".") {
        let start = at + 1;
        at = start;
        while b.get(at).is_some_and(u8::is_ascii_digit) {
            at += 1;
        }
        if at == start {
            return None;
        }
        let fraction = &text[start..at.min(start + 3)];
        millis = format!("{fraction:0<3}").parse::<i64>().ok()?;
    }
    let offset = match b.get(at..)? {
        [b'Z' | b'z'] => 0,
        [sign @ (b'+' | b'-'), _, _, b':', _, _] => {
            let (h, m) = (digits(at + 1, 2)?, digits(at + 4, 2)?);
            if h > 23 || m > 59 {
                return None;
            }
            (h * 60 + m) * if *sign == b'+' { 1 } else { -1 }
        }
        _ => return None,
    };
    let leap = (year % 4 == 0 && year % 100 != 0) || year % 400 == 0;
    let month_days = [
        31,
        if leap { 29 } else { 28 },
        31,
        30,
        31,
        30,
        31,
        31,
        30,
        31,
        30,
        31,
    ];
    let in_range = (1..=12).contains(&month)
        && day >= 1
        && day <= month_days[usize::try_from(month - 1).ok()?]
        && hour <= 23
        && minute <= 59
        && second <= 60;
    if !in_range {
        return None;
    }
    // Days from the civil date (Howard Hinnant's algorithm), the inverse of the one
    // `sys::rfc3339_from_millis` renders with.
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    let seconds = days * 86_400 + hour * 3_600 + minute * 60 + second - offset * 60;
    u64::try_from(seconds * 1000 + millis).ok()
}

/// What a check's last run came to, in the result protocol's words.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum HumanItemCheckOutcome {
    /// It exited 0 and printed `{"expired": true}`: the condition holds.
    Holds,
    /// It exited 0 and printed `{"expired": false}`.
    NotYet,
    /// Anything else: the item stays open and the failure is shown on it.
    Failed,
}

// llmlint: ignore-block[invalid_states_unrepresentable] The contract publishes a check's status as the flat `{condition, last_run_at, outcome, detail}` record; the containing view's decoder refuses an index naming no check condition of its item and a detail on any outcome but `failed`.
/// The last run of one check condition of an item.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct HumanItemCheckStatus {
    /// The index of the check in the item's `expiry`.
    pub condition: u32,
    /// When it last ran, RFC 3339.
    #[schemars(length(min = 1), pattern(r"\S"))]
    pub last_run_at: String,
    /// What that run came to.
    pub outcome: HumanItemCheckOutcome,
    /// Why it failed, followed by at most the last 2048 bytes of its stderr; null on any
    /// other outcome.
    #[serde(deserialize_with = "required_option")]
    #[schemars(required, schema_with = "nullable::<String>")]
    pub detail: Option<String>,
}
// llmlint: ignore-end[invalid_states_unrepresentable]

/// What one sweep of the store's expiry conditions did.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct HumanItemExpirySweep {
    /// The ids of the items it expired.
    pub expired: Vec<String>,
    /// How many checks it ran.
    pub checks_run: u32,
    /// How many of those failed.
    pub checks_failed: u32,
}

/// Whether `checks` describe check conditions of `item` that ran, each once, with a
/// detail exactly on a failure.
fn validate_checks(item: &HumanItem, checks: &[HumanItemCheckStatus]) -> Result<(), String> {
    let mut seen = std::collections::BTreeSet::new();
    for check in checks {
        let names_a_check = usize::try_from(check.condition)
            .ok()
            .and_then(|at| item.expiry.get(at))
            .is_some_and(|c| matches!(c, HumanItemExpiryCondition::Check { .. }));
        if !names_a_check || !seen.insert(check.condition) {
            return Err(format!(
                "check status {} names no check condition of the item, or names one twice",
                check.condition
            ));
        }
        let failed = check.outcome == HumanItemCheckOutcome::Failed;
        if failed != check.detail.is_some() || rfc3339_millis(&check.last_run_at).is_none() {
            return Err(
                "a check status carries a detail exactly when it failed, and an RFC 3339 time"
                    .into(),
            );
        }
    }
    Ok(())
}

// llmlint: ignore-block[invalid_states_unrepresentable] The approved Raise input publishes schema_version as a number, title/body as strings, imported Priority and an optional approval reference on a flat record. A different public constructor or a local priority enum would depart from that interface; the decoder and apply boundary check version, nonempty prose, priority and question/approval combinations.
validated_record! {
/// Immutable fields supplied when raising a human item.
#[schemars(extend("allOf" = input_constraints()))]
pub struct HumanItemInput, HumanItemInputWire {
    /// The immutable input schema version.
    #[serde(deserialize_with = "version")]
    #[schemars(range(min = 1, max = 1))]
    pub schema_version: u32,
    /// Dedup key.
    pub dedup_key: String,
    /// Kind.
    pub kind: HumanItemKind,
    /// Title.
    #[serde(deserialize_with = "nonempty")]
    #[schemars(length(min = 1), pattern(r"\S"))]
    pub title: String,
    /// Body.
    #[serde(deserialize_with = "nonempty")]
    #[schemars(length(min = 1), pattern(r"\S"))]
    pub body: String,
    /// The answers a question offers: at most six, ids unique, none on a task.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schemars(length(max = 6))]
    pub choices: Vec<HumanItemChoice>,
    /// Priority.
    #[serde(deserialize_with = "priority")]
    #[schemars(schema_with = "priority_schema")]
    pub priority: Priority,
    /// Owner.
    pub owner: HumanItemOwner,
    /// Block.
    pub block: HumanItemBlock,
    /// Approval.
#[serde(deserialize_with = "required_option")]
    #[schemars(required, schema_with = "nullable::<HumanItemApproval>")]
    pub approval: Option<HumanItemApproval>,
    /// The adapter a plan-owned item approves through. Omitted when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approval_action: Option<HumanItemApprovalAction>,
    /// When the item stops mattering: 1 to 8 conditions, any one holding expiring it.
    /// Default empty, omitted when empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schemars(length(max = 8))]
    pub expiry: Vec<HumanItemExpiryCondition>,
}
}

// llmlint: ignore-end[invalid_states_unrepresentable]

// llmlint: ignore-block[invalid_states_unrepresentable] The agreed optional metadata is this flat kind/priority/title/body record using imported Priority. Its loader boundary rejects blank prose and None; introducing new string or priority wrapper types would change the prescribed domain surface.
/// Optional onepipeline.human_item node metadata.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct HumanItemMetadata {
    /// Kind.
    pub kind: HumanItemKind,
    /// Priority.
    #[serde(deserialize_with = "priority")]
    #[schemars(schema_with = "priority_schema")]
    pub priority: Priority,
    /// Title.
    #[serde(deserialize_with = "nonempty")]
    #[schemars(length(min = 1), pattern(r"\S"))]
    pub title: String,
    /// Body.
    #[serde(deserialize_with = "nonempty")]
    #[schemars(length(min = 1), pattern(r"\S"))]
    pub body: String,
    /// The answers a question offers, carried onto its raised item: a raised item's
    /// choices, under the same rules, which the plan loader holds them to and names
    /// the node in refusing. Default empty, omitted when empty.
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "unchecked_choices"
    )]
    #[schemars(length(max = 6))]
    pub choices: Vec<HumanItemChoice>,
    /// When the raised item stops mattering, held to a raised item's rules, which the plan
    /// loader holds them to and names the node in refusing; an `after_seconds` is resolved
    /// when the node's item is raised. Default empty, omitted when empty.
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "unchecked_expiry"
    )]
    #[schemars(length(max = 8))]
    pub expiry: Vec<HumanItemExpiryCondition>,
    /// The configured adapter the raised item approves through and the reference it
    /// approves. Default absent, omitted when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approval: Option<HumanItemMetadataApproval>,
}

// llmlint: ignore-end[invalid_states_unrepresentable]

/// A plan's choices read as written, so the loader's check — which knows the node —
/// is what refuses a malformed one, rather than a decoder error naming a line.
fn unchecked_choices<'de, D: serde::Deserializer<'de>>(
    decoder: D,
) -> Result<Vec<HumanItemChoice>, D::Error> {
    Ok(Vec::<HumanItemChoiceWire>::deserialize(decoder)?
        .into_iter()
        .map(|wire| HumanItemChoice {
            id: wire.id,
            title: wire.title,
            description: wire.description,
        })
        .collect())
}

impl HumanItemMetadata {
    /// Whether a plan node may carry this metadata: its choices obey a raised
    /// item's rules, and every `${steps.<node>.<output>}` it quotes names one of
    /// `deps`.
    ///
    /// # Errors
    ///
    /// The first rule broken, in words a refusal naming the node can carry.
    pub(crate) fn check(&self, deps: &[String]) -> Result<(), String> {
        validate_choices(self.kind, &self.choices)?;
        validate_expiry(&self.expiry, false).map_err(|why| format!("`expiry`: {why}"))?;
        if let Some(approval) = &self.approval {
            approval
                .check(self.kind, &self.choices)
                .map_err(|why| format!("`approval`: {why}"))?;
        }
        for text in self.quoting() {
            for quoted in quote::quoted(text)? {
                if !deps.iter().any(|dep| *dep == quoted.step) {
                    return Err(format!(
                        "`{quoted}` quotes step '{}', which is not one of this node's deps",
                        quoted.step
                    ));
                }
            }
        }
        Ok(())
    }

    /// Every text a placeholder may sit in: the title, the body, each choice's
    /// description, and an approval's board copy and key.
    fn quoting(&self) -> impl Iterator<Item = &str> {
        [self.title.as_str(), self.body.as_str()]
            .into_iter()
            .chain(
                self.choices
                    .iter()
                    .map(|choice| choice.description.as_str()),
            )
            .chain(
                self.approval
                    .iter()
                    .flat_map(|approval| [approval.board_copy.as_str(), approval.key.as_str()]),
            )
    }
}

impl HumanItemMetadataApproval {
    fn check(&self, kind: HumanItemKind, choices: &[HumanItemChoice]) -> Result<(), String> {
        for (field, value) in [
            ("adapter", &self.adapter),
            ("board_copy", &self.board_copy),
            ("key", &self.key),
        ] {
            if value.trim().is_empty() {
                return Err(format!("`{field}` must not be blank"));
            }
        }
        match (kind, self.choice.as_deref()) {
            (HumanItemKind::Task, None) => Ok(()),
            (HumanItemKind::Task, Some(_)) => {
                Err("a task approves by its completion, so it names no `choice`".into())
            }
            (HumanItemKind::Question, None) => {
                Err("a question names the `choice` that approves".into())
            }
            (HumanItemKind::Question, Some(choice)) => choices
                .iter()
                .any(|offered| offered.id == choice)
                .then_some(())
                .ok_or_else(|| format!("`choice` {choice} is not one of this node's choices")),
        }
    }
}

/// Why `approval` and `action` cannot stand together on an item of `kind` offering
/// `choices`, if they cannot: the one rule a raise input and a stored item share.
fn validate_approval(
    kind: HumanItemKind,
    choices: &[HumanItemChoice],
    approval: Option<&HumanItemApproval>,
    action: Option<&HumanItemApprovalAction>,
) -> Result<(), String> {
    let Some(action) = action else {
        return if kind == HumanItemKind::Question && approval.is_some() {
            Err(
                "a question carries an approval only with the approval_action naming its choice"
                    .into(),
            )
        } else {
            Ok(())
        };
    };
    if approval.is_none() {
        return Err("approval_action requires the approval it acts on".into());
    }
    if action.adapter.trim().is_empty() {
        return Err("approval_action.adapter must not be blank".into());
    }
    match (kind, action.choice.as_deref()) {
        (HumanItemKind::Task, None) => Ok(()),
        (HumanItemKind::Task, Some(_)) => {
            Err("a task's approval_action names no choice: its completion approves".into())
        }
        (HumanItemKind::Question, None) => {
            Err("a question's approval_action names the choice that approves".into())
        }
        (HumanItemKind::Question, Some(choice)) => choices
            .iter()
            .any(|offered| offered.id == choice)
            .then_some(())
            .ok_or_else(|| {
                format!("approval_action.choice {choice} is not one of this item's choices")
            }),
    }
}

// llmlint: ignore-block[invalid_states_unrepresentable] HumanItem v1 fixes kind, state, resolution and approval as independent wire fields and imports the store Priority. Keep that declared public shape; the boundary decoder checks state/resolution/kind/approval combinations and rejects None priority.
validated_record! {
/// A stable host-unique human item at schema version one.
#[schemars(extend("allOf" = item_constraints()))]
pub struct HumanItem, HumanItemWire {
    /// Schema version.
    #[serde(deserialize_with = "version")]
    #[schemars(range(min = 1, max = 1))]
    pub schema_version: u32,
    /// Id.
    pub id: String,
    /// Dedup key.
    pub dedup_key: String,
    /// Kind.
    pub kind: HumanItemKind,
    /// Title.
    #[serde(deserialize_with = "nonempty")]
    #[schemars(length(min = 1), pattern(r"\S"))]
    pub title: String,
    /// Body.
    #[serde(deserialize_with = "nonempty")]
    #[schemars(length(min = 1), pattern(r"\S"))]
    pub body: String,
    /// The answers a question offers: at most six, ids unique, none on a task.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schemars(length(max = 6))]
    pub choices: Vec<HumanItemChoice>,
    /// Priority.
    #[serde(deserialize_with = "priority")]
    #[schemars(schema_with = "priority_schema")]
    pub priority: Priority,
    /// Owner.
    pub owner: HumanItemOwner,
    /// Block.
    pub block: HumanItemBlock,
    /// Approval.
#[serde(deserialize_with = "required_option")]
    #[schemars(required, schema_with = "nullable::<HumanItemApproval>")]
    pub approval: Option<HumanItemApproval>,
    /// The adapter a plan-owned item approves through, kept across a restart, a
    /// replacement and a reopen. Omitted when absent, as every record before it is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approval_action: Option<HumanItemApprovalAction>,
    /// State.
    pub state: HumanItemState,
    /// Resolution.
#[serde(deserialize_with = "required_option")]
    #[schemars(required, schema_with = "nullable::<HumanItemResolution>")]
    pub resolution: Option<HumanItemResolution>,
    /// Tracker.
#[serde(deserialize_with = "required_option")]
    #[schemars(required, schema_with = "nullable::<HumanItemTracker>")]
    pub tracker: Option<HumanItemTracker>,
    /// When the item stops mattering, each time resolved to its `at` and each check
    /// holding its `cwd`. Default empty, omitted when empty; a reopen clears it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schemars(length(max = 8))]
    pub expiry: Vec<HumanItemExpiryCondition>,
    /// Created at.
    pub created_at: String,
    /// Updated at.
    pub updated_at: String,
}
}

// llmlint: ignore-end[invalid_states_unrepresentable]

impl HumanItem {
    /// Whether this item currently holds work, derived solely from state and scope.
    pub fn is_blocking(&self) -> bool {
        self.state == HumanItemState::Open && self.block != HumanItemBlock::Nothing
    }
}
// llmlint: ignore-block[invalid_states_unrepresentable] One batch entry is the same flat `{id,choice?,text?}` JSON the answer action publishes, and an answer enum would change that wire shape; the store judges each entry by the single-answer rules and refuses one naming neither or a blank text.
/// One entry of an `answer-batch`, held to the rules of a single answer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct HumanItemBatchAnswer {
    /// Id.
    pub id: String,
    /// The picked choice's id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub choice: Option<String>,
    /// The person's own words.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
}
// llmlint: ignore-end[invalid_states_unrepresentable]

/// The authoritative human-item action vocabulary. Tasks use Complete, including design reviews.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "action", rename_all = "kebab-case", deny_unknown_fields)]
#[allow(
    clippy::large_enum_variant,
    reason = "the contract publishes `Raise(HumanItemInput)` by value, and boxing it would change how every consumer builds a raise"
)]
pub enum HumanItemAction {
    /// Raise an item with a required deduplication key.
    Raise(HumanItemInput),
    // llmlint: ignore-block[invalid_states_unrepresentable] The contract fixes answer as flat optional `choice`, `text` and a batch as a list of those, keeping the JSON a browser and the CLI send; an answer enum or a bounded list would change that wire shape. The store refuses an answer naming neither, a blank text and a malformed batch as a Conflict at both apply boundaries.
    /// Answer an open item.
    Answer {
        /// Id.
        id: String,
        /// The picked choice's id.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        choice: Option<String>,
        /// The person's own words.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        text: Option<String>,
        /// Actor.
        actor: String,
        /// On behalf of.
        #[serde(deserialize_with = "required_option")]
        #[schemars(required, schema_with = "nullable::<String>")]
        on_behalf_of: Option<String>,
        /// Whose words the action is: `manager`, the default, or `user`.
        #[serde(default, skip_serializing_if = "Provenance::is_manager")]
        provenance: Provenance,
    },
    /// Answer several open questions as one batch, through `apply_batch`.
    AnswerBatch {
        /// One to fifty answers with distinct ids.
        #[schemars(length(min = 1, max = 50))]
        answers: Vec<HumanItemBatchAnswer>,
        /// Actor.
        actor: String,
        /// On behalf of.
        #[serde(deserialize_with = "required_option")]
        #[schemars(required, schema_with = "nullable::<String>")]
        on_behalf_of: Option<String>,
        /// Whose words the action is: `manager`, the default, or `user`.
        #[serde(default, skip_serializing_if = "Provenance::is_manager")]
        provenance: Provenance,
    },
    // llmlint: ignore-end[invalid_states_unrepresentable]
    /// Complete an open item.
    Complete {
        /// Id.
        id: String,
        /// Actor.
        actor: String,
        /// On behalf of.
        #[serde(deserialize_with = "required_option")]
        #[schemars(required, schema_with = "nullable::<String>")]
        on_behalf_of: Option<String>,
        /// Whose words the action is: `manager`, the default, or `user`.
        #[serde(default, skip_serializing_if = "Provenance::is_manager")]
        provenance: Provenance,
    },
    /// Dismiss an open item.
    Dismiss {
        /// Id.
        id: String,
        /// Reason.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
        /// Actor.
        actor: String,
        /// On behalf of.
        #[serde(deserialize_with = "required_option")]
        #[schemars(required, schema_with = "nullable::<String>")]
        on_behalf_of: Option<String>,
        /// Whose words the action is: `manager`, the default, or `user`.
        #[serde(default, skip_serializing_if = "Provenance::is_manager")]
        provenance: Provenance,
    },
    // llmlint: ignore-block[invalid_states_unrepresentable] The contract fixes reopen and note as flat `{id,actor,on_behalf_of}` variants of JSON strings, as Answer, Complete and Dismiss already are, and a consumer validates against that schema. A validated identity type would change the published action shape; a blank actor is refused at both apply boundaries and an unknown id answers a typed conflict.
    /// Reopen a completed, dismissed or expired item, taking its resolution back; an
    /// expired item's conditions go with it.
    Reopen {
        /// Id.
        id: String,
        /// Actor.
        actor: String,
        /// On behalf of.
        #[serde(deserialize_with = "required_option")]
        #[schemars(required, schema_with = "nullable::<String>")]
        on_behalf_of: Option<String>,
        /// Whose words the action is: `manager`, the default, or `user`.
        #[serde(default, skip_serializing_if = "Provenance::is_manager")]
        provenance: Provenance,
    },
    /// Say something after the fact on a completed or dismissed item: its comment
    /// or its reason, replacing the stored text and leaving the resolver as it is.
    Note {
        /// Id.
        id: String,
        /// Text.
        #[serde(deserialize_with = "nonempty")]
        #[schemars(length(min = 1), pattern(r"\S"))]
        // llmlint: ignore[invalid_states_unrepresentable] The authoritative Note action declares text as a JSON string on its flat public variant, as Answer does. The shared nonempty decoder and the apply boundary reject blank text without introducing another public text type.
        text: String,
        /// Actor.
        actor: String,
        /// On behalf of.
        #[serde(deserialize_with = "required_option")]
        #[schemars(required, schema_with = "nullable::<String>")]
        on_behalf_of: Option<String>,
        /// Whose words the action is: `manager`, the default, or `user`.
        #[serde(default, skip_serializing_if = "Provenance::is_manager")]
        provenance: Provenance,
    },
    // llmlint: ignore-end[invalid_states_unrepresentable]
}

/// Query selectors; omitted state selects open items.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[derive(Default, clap::Args)]
pub struct HumanItemFilter {
    /// Kind.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[arg(long, value_enum)]
    pub kind: Option<HumanItemKind>,
    /// Blocking.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[arg(long, value_parser = parse_blocking)]
    pub blocking: Option<bool>,
    /// Priority.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[serde(deserialize_with = "optional_priority")]
    #[schemars(schema_with = "optional_priority_schema")]
    #[arg(long, value_parser = parse_priority)]
    // llmlint: ignore[invalid_states_unrepresentable] The contract requires an optional imported Priority selector; the JSON boundary rejects Some(None) without redeclaring the sibling vocabulary.
    pub priority: Option<Priority>,
    /// State: open, answered, completed, dismissed or expired.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[arg(long, value_enum)]
    pub state: Option<HumanItemState>,
    /// Session.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[arg(long)]
    pub session: Option<String>,
    /// Run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[arg(long)]
    pub run: Option<String>,
    /// Plan.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[arg(long)]
    pub plan: Option<String>,
    /// Host.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[arg(long, num_args = 0..=1, default_missing_value = "true")]
    pub host: Option<bool>,
}

/// An affected step.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct HumanItemNode {
    /// Run.
    pub run: String,
    /// Node.
    pub node: String,
    /// Title.
    pub title: String,
}

// llmlint: ignore-block[invalid_states_unrepresentable] The declared plan impact is a flat plan/count/preview record. Its containing view/detail decoders validate count/preview agreement and the detail checks the first-three partition, without replacing the public primitive fields.
/// A plan affected by an item; preview contains its first three nodes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct HumanItemBlockedPlan {
    /// Plan.
    pub plan: String,
    /// Count.
    pub count: u64,
    /// Preview.
    #[serde(deserialize_with = "preview")]
    #[schemars(length(max = 3))]
    pub preview: Vec<HumanItemNode>,
}
// llmlint: ignore-end[invalid_states_unrepresentable]

// llmlint: ignore-block[invalid_states_unrepresentable] The contract publishes total and per-plan counts as u64 fields. Their sum is validated by the view/detail boundary; a private counted collection would replace the prescribed record.
/// Affected node counts grouped by plan.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct HumanItemBlocked {
    /// Total.
    pub total: u64,
    /// Plans.
    pub plans: Vec<HumanItemBlockedPlan>,
}
// llmlint: ignore-end[invalid_states_unrepresentable]

// llmlint: ignore-block[invalid_states_unrepresentable] The contract publishes reopen as the flat `{available, reason}` record browsers and the CLI read alike. Its decoder refuses an available item with a reason and an unavailable one without, so neither reaches a consumer.
validated_record! {
/// Whether an item can be reopened, and why not when it cannot.
#[schemars(extend("allOf" = reopen_constraints()))]
pub struct HumanItemReopen, HumanItemReopenWire {
    /// Whether a reopen would be accepted, as far as the engine can tell without running a script.
    pub available: bool,
    /// What a reopen refuses with: null exactly when it is available.
    #[serde(deserialize_with = "required_option")]
    #[schemars(required, schema_with = "nullable::<String>")]
    pub reason: Option<String>,
}
}
// llmlint: ignore-end[invalid_states_unrepresentable]

// llmlint: ignore-block[invalid_states_unrepresentable] The public view is the declared item/blocked record. Its boundary validates blocking state and totals; public Rust fields retain that fixed shape rather than introducing another state-bearing view enum.
validated_record! {
/// An item and its derived impact.
pub struct HumanItemView, HumanItemViewWire {
    /// Item.
    pub item: HumanItem,
    /// Blocked.
    pub blocked: HumanItemBlocked,
    /// Whether it can be reopened.
    pub reopen: HumanItemReopen,
    /// The last run of each of its check conditions that has run; omitted when empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub checks: Vec<HumanItemCheckStatus>,
}
}
// llmlint: ignore-end[invalid_states_unrepresentable]

// llmlint: ignore-block[invalid_states_unrepresentable] The detail contract publishes item, blocked and nodes as flat fields. Its boundary validates cardinality, uniqueness and plan-ordered preview partitions, retaining the agreed representation.
validated_record! {
/// An item and its complete affected-node list.
pub struct HumanItemDetail, HumanItemDetailWire {
    /// Item.
    pub item: HumanItem,
    /// Blocked.
    pub blocked: HumanItemBlocked,
    /// Nodes.
    pub nodes: Vec<HumanItemNode>,
    /// Whether it can be reopened.
    pub reopen: HumanItemReopen,
    /// Every event the journal recorded for this item, oldest first: who took
    /// each action, when, and whose words it was. The engine's own reading of
    /// its journal; a reader never derives it again from `events.ndjson`. A live
    /// item's always holds its raise; omitted only where it is empty, as a sample
    /// bundle written before the field existed holds it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub history: Vec<HumanItemHistoryEntry>,
    /// The last run of each of its check conditions that has run; omitted when empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub checks: Vec<HumanItemCheckStatus>,
}
}
// llmlint: ignore-end[invalid_states_unrepresentable]

// llmlint: ignore-block[invalid_states_unrepresentable] The contract publishes a history entry as this flat `{action,at,actor,on_behalf_of,provenance}` record, the strings spelled as the resolution and `by` spell the same values; only the engine's fold of its own journal builds one.
/// One event of an item's history, as [`HumanItemDetail::history`] lists it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct HumanItemHistoryEntry {
    /// What the event did.
    pub action: HumanItemEventAction,
    /// When it was recorded, as RFC 3339.
    #[serde(deserialize_with = "nonempty")]
    #[schemars(length(min = 1), pattern(r"\S"))]
    pub at: String,
    /// Who took it: the resolver, the actor a reopen or a note names, the asker's
    /// session for a raise, and `engine` for an auto-resolution.
    #[serde(deserialize_with = "nonempty")]
    #[schemars(length(min = 1), pattern(r"\S"))]
    pub actor: String,
    /// The human a manager acted for, when one did.
    #[serde(deserialize_with = "required_option")]
    #[schemars(required, schema_with = "nullable::<String>")]
    pub on_behalf_of: Option<String>,
    /// Whose words it was. A raise is its asker's own and an auto-resolution
    /// the engine's, both read as `manager`, as is every event of schema
    /// version 1.
    pub provenance: Provenance,
}
// llmlint: ignore-end[invalid_states_unrepresentable]

/// A successful mutation and its event identifier.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct HumanItemReceipt {
    /// Item.
    pub item: HumanItemView,
    /// Event id.
    pub event_id: String,
}

/// One entry of a batch that was refused and not written.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct HumanItemBatchRefused {
    /// The item the entry named.
    // llmlint: ignore[invalid_states_unrepresentable] The contract publishes this `id` as the same string every action and record spells an item id with; a newtype here alone would change that wire shape.
    pub id: String,
    /// Why it was refused.
    pub refusal: HumanItemRefusal,
}

/// What an `answer-batch` did, each list in the batch's order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct HumanItemBatchReceipt {
    /// The engine's opaque id for this batch: absent when no answer was accepted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    // llmlint: ignore[invalid_states_unrepresentable] The contract publishes `batch` as an opaque id string, absent when nothing was accepted; only append_batch mints one, and a newtype would change that wire shape.
    pub batch: Option<String>,
    /// The accepted entries' receipts, an identical repeat's being its recorded one.
    pub answered: Vec<HumanItemReceipt>,
    /// The entries refused and not written.
    pub refused: Vec<HumanItemBatchRefused>,
}

// llmlint: ignore-block[invalid_states_unrepresentable] The contract publishes a batch as `{id,size}`, the id an engine-assigned string and size a number; the payload decoder refuses a blank id or a zero size, so neither is read back from a journal.
/// The batch an answered event belongs to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct HumanItemEventBatch {
    /// The batch's opaque id.
    #[schemars(length(min = 1), pattern(r"\S"))]
    pub id: String,
    /// How many answers the batch recorded.
    #[schemars(range(min = 1))]
    pub size: u64,
}
// llmlint: ignore-end[invalid_states_unrepresentable]

/// Who took a reopen or note, which neither a resolver nor a null resolution says.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct HumanItemEventBy {
    /// Actor.
    #[serde(deserialize_with = "nonempty")]
    #[schemars(length(min = 1), pattern(r"\S"))]
    // llmlint: ignore[invalid_states_unrepresentable] The contract publishes `by` as `{actor,on_behalf_of}` strings, the spelling HumanItemResolution gives the same two values; the shared nonempty decoder and the action boundary refuse a blank actor without introducing another public identity type.
    pub actor: String,
    /// On behalf of.
    #[serde(deserialize_with = "required_option")]
    #[schemars(required, schema_with = "nullable::<String>")]
    pub on_behalf_of: Option<String>,
    /// Whose words it is: the manager's own, or the user's relayed. Omitted while
    /// it is the manager's, and absent from every record written before the field
    /// existed, which reads as the manager's.
    #[serde(default, skip_serializing_if = "Provenance::is_manager")]
    pub provenance: Provenance,
}

// llmlint: ignore-block[invalid_states_unrepresentable] The event contract publishes item_id, owner, item, resolution and a numeric version together. Keep those flat public fields; the boundary verifies the duplicated identity/resolution and action/state consistency instead of replacing the prescribed envelope payload.
validated_record! {
/// The payload transported by a generic bus envelope: written at
/// [`EVENT_SCHEMA_VERSION`], and read at version 1 too, whose every action reads
/// as the manager's.
#[schemars(extend("allOf" = event_constraints()))]
pub struct HumanItemEventPayload, HumanItemEventPayloadWire {
    /// Schema version: 2, or 1 for an event written before provenance existed.
    #[serde(deserialize_with = "event_version")]
    #[schemars(range(min = 1, max = 2))]
    pub schema_version: u32,
    /// Item id.
    pub item_id: String,
    /// Owner.
    pub owner: HumanItemOwner,
    /// Action.
    pub action: HumanItemEventAction,
    /// Item.
    pub item: HumanItem,
    /// Resolution.
    #[serde(deserialize_with = "required_option")]
    #[schemars(required, schema_with = "nullable::<HumanItemResolution>")]
    pub resolution: Option<HumanItemResolution>,
    /// Who acted: set only on a reopen or a note, and absent from every other kind.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<HumanItemEventBy>,
    /// The batch this answer arrived in: set on every answered event of one, absent otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub batch: Option<HumanItemEventBatch>,
}
}
// llmlint: ignore-end[invalid_states_unrepresentable]

macro_rules! event_actions {
    ($($variant:ident => $wire:literal),+ $(,)?) => {
        /// The closed action ids transported in human-item event payloads.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
        pub enum HumanItemEventAction {
            $(#[doc = $wire] #[serde(rename = $wire)] $variant,)+
        }
        /// The eight human-item envelope kinds, sharing the payload action ids.
        pub const EVENT_KINDS: [&str; 8] = [$($wire),+];
    };
}
event_actions! {
    Raised => "human-item-raised",
    Answered => "human-item-answered",
    Completed => "human-item-completed",
    Dismissed => "human-item-dismissed",
    AutoResolved => "human-item-auto-resolved",
    Reopened => "human-item-reopened",
    Noted => "human-item-noted",
    Expired => "human-item-expired",
}

/// Export all engine-owned human-item schemas for CLI and browser conformance.
pub fn schemas() -> serde_json::Value {
    serde_json::json!({
        "priority_labels": Priority::ALL.into_iter().filter(|p| *p != Priority::None)
            .map(|p| (p.as_str(), priority_label(p))).collect::<std::collections::BTreeMap<_, _>>(),
        "HumanItemSample": schemars::schema_for!(HumanItemSample),
        "HumanItemRefusal": schemars::schema_for!(HumanItemRefusal),
        "HumanItem": schemars::schema_for!(HumanItem),
        "HumanItemInput": schemars::schema_for!(HumanItemInput),
        "HumanItemAction": schemars::schema_for!(HumanItemAction),
        "HumanItemFilter": schemars::schema_for!(HumanItemFilter),
        "HumanItemView": schemars::schema_for!(HumanItemView),
        "HumanItemDetail": schemars::schema_for!(HumanItemDetail),
        "HumanItemReceipt": schemars::schema_for!(HumanItemReceipt),
        "HumanItemBatchReceipt": schemars::schema_for!(HumanItemBatchReceipt),
        "HumanItemMetadata": schemars::schema_for!(HumanItemMetadata),
        "HumanItemEventPayload": schemars::schema_for!(HumanItemEventPayload),
        "PhaseContext": schemars::schema_for!(phases::PhaseContext)
    })
}

/// Explicit sample adapter selection and command.
#[derive(Debug, Clone, PartialEq, Eq, clap::Args)]
pub struct HumanItemsArgs {
    /// Fixture bundle to query or mutate instead of the host's live journal.
    #[arg(long, global = true)]
    pub sample: Option<std::path::PathBuf>,
    /// Human attention operation.
    #[command(subcommand)]
    pub command: HumanItemsCommand,
}

/// The CLI operations; every task, including design review, uses complete.
#[derive(Debug, Clone, PartialEq, Eq, clap::Subcommand)]
pub enum HumanItemsCommand {
    /// Raise an item from JSON immutable fields, or what a configured phase's
    /// hook expands to against a JSON context.
    // llmlint: ignore[invalid_states_unrepresentable] clap's own `required_unless_present`, `conflicts_with_all` and `requires` admit exactly `--input FILE` or `--phase P --context FILE`, refusing any other combination before this value exists; the contract publishes the first spelling and the phase form beside it.
    Raise {
        /// JSON input file.
        #[arg(long, required_unless_present = "phase", conflicts_with_all = ["phase", "context"])]
        input: Option<std::path::PathBuf>,
        /// A phase configured under `human_items.hooks`.
        #[arg(long, requires = "context")]
        phase: Option<String>,
        /// The phase's JSON context: owner, dedup_key, and what the hook expands; `-`
        /// reads it from standard input.
        #[arg(long, requires = "phase")]
        context: Option<std::path::PathBuf>,
    },
    /// List matching items: this session's own and those holding its work
    /// unless a filter or `--all` is given, each in brief unless `--full`.
    List(HumanItemsQuery),
    /// Show an item and every blocked step.
    Show {
        /// Opaque item identifier.
        id: String,
        /// Emit engine JSON.
        #[arg(long)]
        json: bool,
    },
    // llmlint: ignore-block[invalid_states_unrepresentable] clap holds the two flags the contract publishes as `[--choice] [--text]`; they become HumanItemAction::Answer's optional fields, and an answer naming neither or a blank text is refused where every other caller's is, by the store.
    /// Answer an open question.
    Answer {
        /// Item identifier.
        id: String,
        /// The id of the choice picked.
        #[arg(long)]
        choice: Option<String>,
        /// The person's own words; at least one of this and `--choice`.
        #[arg(long, value_parser = parse_answer)]
        text: Option<String>,
        /// Whose words the action is: `manager`, the default, or `user`.
        #[arg(long = "as", value_name = "PARTY", value_enum, default_value_t = Provenance::Manager)]
        provenance: Provenance,
    },
    // llmlint: ignore-end[invalid_states_unrepresentable]
    /// Answer several open questions as one batch from a JSON file `{answers: [...]}`.
    AnswerBatch {
        /// JSON batch file.
        #[arg(long)]
        input: std::path::PathBuf,
        /// Whose words the action is: `manager`, the default, or `user`.
        #[arg(long = "as", value_name = "PARTY", value_enum, default_value_t = Provenance::Manager)]
        provenance: Provenance,
    },
    /// Complete an open task using its stored approval reference, if any.
    Complete {
        /// Item identifier.
        id: String,
        /// Whose words the action is: `manager`, the default, or `user`.
        #[arg(long = "as", value_name = "PARTY", value_enum, default_value_t = Provenance::Manager)]
        provenance: Provenance,
    },
    /// Dismiss an open item.
    Dismiss {
        /// Item identifier.
        id: String,
        /// Optional dismissal reason.
        #[arg(long)]
        reason: Option<String>,
        /// Whose words the action is: `manager`, the default, or `user`.
        #[arg(long = "as", value_name = "PARTY", value_enum, default_value_t = Provenance::Manager)]
        provenance: Provenance,
    },
    /// Reopen a completed, dismissed or expired item, running its approval adapter's undo if
    /// it has one.
    Reopen {
        /// Item identifier.
        id: String,
        /// Whose words the action is: `manager`, the default, or `user`.
        #[arg(long = "as", value_name = "PARTY", value_enum, default_value_t = Provenance::Manager)]
        provenance: Provenance,
    },
    /// Comment on a completed item, or state a dismissed item's reason, after the fact.
    Note {
        /// Item identifier.
        id: String,
        /// Nonblank text; a later note replaces it.
        #[arg(long, value_parser = parse_note)]
        // llmlint: ignore[invalid_states_unrepresentable] This argument becomes HumanItemAction::Note's contract-declared String text; parse_note refuses blank text at the CLI boundary, so no blank note reaches the action.
        text: String,
        /// Whose words the action is: `manager`, the default, or `user`.
        #[arg(long = "as", value_name = "PARTY", value_enum, default_value_t = Provenance::Manager)]
        provenance: Provenance,
    },
    /// Report matching items, counting and grouping the blocking ones first:
    /// this session's own and those holding its work unless a filter or
    /// `--all` is given, each in brief unless `--full`.
    Report(HumanItemsQuery),
    /// Print the effective `human_items` configuration and where it was read from.
    Config {
        /// Emit engine JSON.
        #[arg(long)]
        json: bool,
    },
    /// Print the item events delivered to one manager session that its watch
    /// has not printed yet, waiting up to `--timeout` seconds for one.
    Watch {
        /// The owning session; omitted, `ONEPIPELINE_LAUNCHER_SESSION`.
        #[arg(long)]
        session: Option<String>,
        /// Seconds to wait when nothing is pending; `0` reads once.
        #[arg(long, default_value_t = 0)]
        timeout: u64,
    },
}

/// Human-facing selectors. Scope is deliberately not an input.
#[derive(Debug, Clone, Default, PartialEq, Eq, clap::Args)]
pub struct HumanItemsQuery {
    /// Selectors from the same engine schema used by API queries.
    #[command(flatten)]
    pub filter: HumanItemFilter,
    /// Emit engine JSON: every matching item on the host, whatever the session.
    #[arg(long)]
    pub json: bool,
    /// Print every item's complete body instead of a one-line description.
    #[arg(long)]
    pub full: bool,
    /// With no filter, list every item on the host rather than this session's
    /// own and those holding its work.
    #[arg(long)]
    pub all: bool,
}

fn parse_priority(value: &str) -> Result<Priority, String> {
    match value.to_ascii_lowercase().as_str() {
        "critical" => Ok(Priority::Urgent),
        "high" => Ok(Priority::High),
        "medium" => Ok(Priority::Medium),
        "low" => Ok(Priority::Low),
        _ => Err("priority must be Critical, High, Medium or Low".into()),
    }
}

/// What each display priority means, as the contract and the README state it.
pub const PRIORITY_DEFINITIONS: [(&str, &str); 4] = [
    (
        "Critical",
        "drop everything for complete development disruption or critical production journeys down with only a human able to fix",
    ),
    (
        "High",
        "substantial development outage, less significant journeys impaired or partial critical-journey outage needing a human",
    ),
    ("Medium", "significant lifecycle or experience decisions"),
    ("Low", "everything else"),
];

/// How an item's title and body are written, as the contract and the README state it.
pub const AUTHORING_GUIDANCE: &str = "Bodies are pithy and contain only needed input; question titles ask at high level, task titles say what to do.";

/// The rule for asking a person anything, as the contract and the README state it.
pub const QUESTION_GUIDANCE: &str = "Every question a manager asks a person is a question item, offering choices where a few answers cover it, and a person may always answer in their own words. An asker that must block on its harness's own question tool, because it can do nothing useful until the answer arrives, raises the question as an item first and records the answer that tool returns on that item, acting for the person, so the item store stays the record of every question.";

/// Human-facing priority label; wire values continue to use the imported vocabulary.
pub fn priority_label(priority: Priority) -> &'static str {
    match priority {
        Priority::Urgent => "Critical",
        Priority::High => "High",
        Priority::Medium => "Medium",
        Priority::Low => "Low",
        Priority::None => "Low",
    }
}

/// A typed refusal from a query or action adapter.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema, thiserror::Error)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub enum HumanItemRefusal {
    /// Runtime integration is not installed.
    #[error("human-items unavailable against live state")]
    Unavailable,
    /// The requested transition conflicts with stored state.
    #[error("{reason}")]
    Conflict {
        /// Actionable refusal text.
        reason: String,
    },
}

validated_record! {
/// An explicit sample bundle, validated before any query or action.
pub struct HumanItemSample, HumanItemSampleWire {
    /// Bundle version.
    #[serde(deserialize_with = "version")]
    #[schemars(range(min = 1, max = 1))]
    // llmlint: ignore[invalid_states_unrepresentable] The approved sample bundle publishes schema_version as a number; its decoder and apply boundary enforce 1 while preserving that versioned fixture shape.
    pub schema_version: u32,
    /// Sample items with complete affected-node lists.
    pub items: Vec<HumanItemDetail>,
    /// Sample approval authority's current key for each board copy.
    pub approval_keys: std::collections::BTreeMap<String, String>,
    /// Approvals accepted by the sample authority before item completion.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub approvals: Vec<HumanItemSampleApproval>,
}
}

fn conflict(reason: impl Into<String>) -> HumanItemRefusal {
    HumanItemRefusal::Conflict {
        reason: reason.into(),
    }
}

impl HumanItemSample {
    /// Query sample records with default open-state and declared ordering.
    pub fn query(&self, filter: &HumanItemFilter) -> Vec<HumanItemView> {
        let mut items: Vec<_> = self
            .items
            .iter()
            .filter(|detail| {
                let item = &detail.item;
                filter.kind.is_none_or(|kind| item.kind == kind)
                    && filter
                        .blocking
                        .is_none_or(|blocking| item.is_blocking() == blocking)
                    && filter
                        .priority
                        .is_none_or(|priority| item.priority == priority)
                    && item.state == filter.state.unwrap_or(HumanItemState::Open)
                    && filter
                        .session
                        .as_ref()
                        .is_none_or(|session| &item.owner.session == session)
                    && filter
                        .run
                        .as_ref()
                        .is_none_or(|run| item.owner.run.as_ref() == Some(run))
                    && filter
                        .plan
                        .as_ref()
                        .is_none_or(|plan| item.owner.plan.as_ref() == Some(plan))
                    && filter
                        .host
                        .is_none_or(|host| (item.block == HumanItemBlock::Host) == host)
            })
            .map(view)
            .collect();
        items.sort_by_key(|view| {
            let item = &view.item;
            let rank = match item.priority {
                Priority::Urgent => 0,
                Priority::High => 1,
                Priority::Medium => 2,
                Priority::Low => 3,
                Priority::None => 4,
            };
            (
                !item.is_blocking(),
                rank,
                item.created_at.clone(),
                item.id.clone(),
            )
        });
        items
    }

    /// Apply an action to sample state; conflicts never overwrite a resolution.
    /// Stored design-review evidence is checked against this bundle's sample authority.
    pub fn apply(&mut self, action: HumanItemAction) -> Result<HumanItemReceipt, HumanItemRefusal> {
        self.validate().map_err(conflict)?;
        if let HumanItemAction::Raise(input) = action {
            input.validate().map_err(conflict)?;
            if self
                .items
                .iter()
                .any(|d| d.item.dedup_key == input.dedup_key)
            {
                return Err(conflict("dedup_key already exists"));
            }
            let mut suffix = self.items.len() + 1;
            while self
                .items
                .iter()
                .any(|d| d.item.id == format!("sample-{suffix}"))
            {
                suffix += 1;
            }
            // A work hold's impact is derived from the fixture: the stored
            // current impact of another item holding the same run/node. Without
            // one the sample cannot say what is blocked, so it refuses rather
            // than raise an open hold that reports no affected steps.
            let (blocked, nodes) = match &input.block {
                HumanItemBlock::Work { run, node } => self
                    .items
                    .iter()
                    .find(|d| d.item.block == input.block && !d.nodes.is_empty())
                    .map(|d| (d.blocked.clone(), d.nodes.clone()))
                    .ok_or_else(|| {
                        conflict(format!(
                            "sample has no affected-node context for {run} / {node}"
                        ))
                    })?,
                _ => (
                    HumanItemBlocked {
                        total: 0,
                        plans: vec![],
                    },
                    vec![],
                ),
            };
            // The fixture keeps no clock of its own, so an `after_seconds` is resolved
            // against this host's; a sample never sweeps, so nothing reads it until a
            // live store would.
            let expiry = resolve_expiry(input.expiry, crate::sys::now_millis(), || {
                std::env::current_dir().ok()
            })
            .map_err(conflict)?;
            let item = HumanItem {
                schema_version: 1,
                id: format!("sample-{suffix}"),
                dedup_key: input.dedup_key,
                kind: input.kind,
                title: input.title,
                body: input.body,
                choices: input.choices,
                priority: input.priority,
                owner: input.owner,
                block: input.block,
                approval: input.approval,
                approval_action: input.approval_action,
                state: HumanItemState::Open,
                resolution: None,
                tracker: None,
                expiry,
                created_at: "sample".into(),
                updated_at: "sample".into(),
            };
            let reopen = reopen_availability(&item, true, false);
            let history = vec![sample_entry(
                HumanItemEventAction::Raised,
                format!("session:{}", item.owner.session),
                None,
                Provenance::Manager,
            )];
            self.items.push(HumanItemDetail {
                item,
                blocked,
                nodes,
                reopen,
                history,
                checks: Vec::new(),
            });
            return Ok(receipt(self.items.last().expect("just appended"), "raised"));
        }
        let action = match action {
            HumanItemAction::Reopen { actor, .. } | HumanItemAction::Note { actor, .. }
                if actor.trim().is_empty() =>
            {
                return Err(conflict("an action names its actor"));
            }
            HumanItemAction::Reopen {
                id,
                actor,
                on_behalf_of,
                provenance,
            } => return self.reopen(&id, sample_by(actor, on_behalf_of, provenance)),
            HumanItemAction::Note {
                id,
                text,
                actor,
                on_behalf_of,
                provenance,
            } => return self.note(&id, text, sample_by(actor, on_behalf_of, provenance)),
            other => other,
        };
        let mut picked = None;
        let whose;
        let (id, actor, on_behalf_of, state, text, reason, operation) = match action {
            HumanItemAction::Answer {
                id,
                choice,
                text,
                actor,
                on_behalf_of,
                provenance,
            } => {
                if let Some(why) = answer_refusal(choice.as_deref(), text.as_deref()) {
                    return Err(conflict(why));
                }
                picked = choice;
                whose = provenance;
                (
                    id,
                    actor,
                    on_behalf_of,
                    HumanItemState::Answered,
                    text,
                    None,
                    "answered",
                )
            }
            HumanItemAction::AnswerBatch { .. } => return Err(conflict(BATCH_ELSEWHERE)),
            HumanItemAction::Complete {
                id,
                actor,
                on_behalf_of,
                provenance,
            } => {
                whose = provenance;
                (
                    id,
                    actor,
                    on_behalf_of,
                    HumanItemState::Completed,
                    None,
                    None,
                    "completed",
                )
            }
            HumanItemAction::Dismiss {
                id,
                reason,
                actor,
                on_behalf_of,
                provenance,
            } => (
                id,
                actor,
                on_behalf_of,
                {
                    whose = provenance;
                    HumanItemState::Dismissed
                },
                None,
                reason.filter(|s| !s.trim().is_empty()),
                "dismissed",
            ),
            HumanItemAction::Raise(_)
            | HumanItemAction::Reopen { .. }
            | HumanItemAction::Note { .. } => unreachable!("answered above"),
        };
        let index = self
            .items
            .iter()
            .position(|d| d.item.id == id)
            .ok_or_else(|| conflict("no such human item"))?;
        let item = &self.items[index].item;
        if item.state != HumanItemState::Open {
            return Err(conflict("item is already resolved"));
        }
        if (state == HumanItemState::Answered && item.kind != HumanItemKind::Question)
            || (state == HumanItemState::Completed && item.kind != HumanItemKind::Task)
        {
            return Err(conflict("action does not match item kind"));
        }
        if let Some(why) = picked.as_deref().and_then(|c| unknown_choice(item, c)) {
            return Err(conflict(why));
        }
        if state == HumanItemState::Completed {
            if let Some(approval) = &item.approval {
                let current = self
                    .approval_keys
                    .get(&approval.board_copy)
                    .ok_or_else(|| conflict("sample approval authority has no evidence"))?
                    .clone();
                if current != approval.key {
                    // The replacement is checked before anything changes: a
                    // dedup_key already held refuses with the fixture intact,
                    // and an id already held moves to the next free suffix, so
                    // the written bundle never carries a duplicate.
                    let dedup_key = format!("{}:{current}", item.dedup_key);
                    if let Some(held) = self.items.iter().find(|d| d.item.dedup_key == dedup_key) {
                        return Err(conflict(format!(
                            "Re-read the current document; replacement dedup_key {dedup_key} \
                             is already held by {}",
                            held.item.id
                        )));
                    }
                    let mut suffix = self.items.len();
                    let id = loop {
                        let id = format!("{}-replacement-{suffix}", item.id);
                        if !self.items.iter().any(|d| d.item.id == id) {
                            break id;
                        }
                        suffix += 1;
                    };
                    let mut replacement = self.items[index].clone();
                    replacement.item.approval = Some(HumanItemApproval {
                        board_copy: approval.board_copy.clone(),
                        key: current.clone(),
                    });
                    replacement.item.id = id;
                    replacement.item.dedup_key = dedup_key;
                    replacement.item.created_at = "sample-replacement".into();
                    replacement.item.updated_at = "sample-replacement".into();
                    // A new item, raised by the asker of the one it replaces.
                    replacement.history = vec![sample_entry(
                        HumanItemEventAction::Raised,
                        format!("session:{}", replacement.item.owner.session),
                        None,
                        Provenance::Manager,
                    )];
                    let obsolete = &mut self.items[index].item;
                    obsolete.state = HumanItemState::Dismissed;
                    obsolete.resolution = Some(HumanItemResolution {
                        actor: actor.clone(),
                        on_behalf_of: on_behalf_of.clone(),
                        text: None,
                        choice: None,
                        reason: Some("Re-read the current document".into()),
                        provenance: whose,
                        condition: None,
                    });
                    obsolete.updated_at = "sample-obsolete".into();
                    self.items[index].history.push(sample_entry(
                        HumanItemEventAction::Dismissed,
                        actor,
                        on_behalf_of,
                        whose,
                    ));
                    self.items[index].blocked = HumanItemBlocked {
                        total: 0,
                        plans: vec![],
                    };
                    self.items[index].nodes.clear();
                    self.items[index].reopen =
                        reopen_availability(&self.items[index].item, true, false);
                    self.items.push(replacement);
                    return Err(conflict("Re-read the current document"));
                }
                self.approvals.push(HumanItemSampleApproval {
                    approval: approval.clone(),
                    actor: actor.clone(),
                    on_behalf_of: on_behalf_of.clone(),
                });
            }
        }
        let detail = &mut self.items[index];
        detail.item.state = state;
        detail.history.push(sample_entry(
            match state {
                HumanItemState::Answered => HumanItemEventAction::Answered,
                HumanItemState::Completed => HumanItemEventAction::Completed,
                _ => HumanItemEventAction::Dismissed,
            },
            actor.clone(),
            on_behalf_of.clone(),
            whose,
        ));
        detail.item.resolution = Some(HumanItemResolution {
            actor,
            on_behalf_of,
            text,
            choice: picked,
            reason,
            provenance: whose,
            condition: None,
        });
        detail.item.updated_at = "sample-resolved".into();
        detail.blocked = HumanItemBlocked {
            total: 0,
            plans: vec![],
        };
        detail.nodes.clear();
        detail.reopen = reopen_availability(&detail.item, true, false);
        Ok(receipt(detail, operation))
    }

    /// Answer several sample questions as one batch, by the live store's rules.
    pub fn apply_batch(
        &mut self,
        answers: Vec<HumanItemBatchAnswer>,
        actor: Actor,
    ) -> Result<HumanItemBatchReceipt, HumanItemRefusal> {
        self.validate().map_err(conflict)?;
        if let Some(why) = batch_refusal(&answers, &actor.actor) {
            return Err(conflict(why));
        }
        let mut receipt = HumanItemBatchReceipt {
            batch: None,
            answered: Vec::new(),
            refused: Vec::new(),
        };
        for entry in answers {
            let id = entry.id.clone();
            match self.apply(HumanItemAction::Answer {
                id: entry.id,
                choice: entry.choice,
                text: entry.text,
                actor: actor.actor.clone(),
                on_behalf_of: actor.on_behalf_of.clone(),
                provenance: actor.provenance,
            }) {
                Ok(answered) => receipt.answered.push(answered),
                Err(refusal) => receipt.refused.push(HumanItemBatchRefused { id, refusal }),
            }
        }
        if !receipt.answered.is_empty() {
            receipt.batch = Some("sample-batch".into());
        }
        Ok(receipt)
    }

    /// Reopen a sample item. The fixture authority is the undo of every approval it
    /// recorded, and refuses one for a version it no longer holds, as a script may.
    fn reopen(
        &mut self,
        id: &str,
        by: HumanItemEventBy,
    ) -> Result<HumanItemReceipt, HumanItemRefusal> {
        let index = self
            .items
            .iter()
            .position(|d| d.item.id == id)
            .ok_or_else(|| conflict("no such human item"))?;
        let item = self.items[index].item.clone();
        if let Some(reason) = reopen_refusal(&item, true, false) {
            return Err(conflict(reason));
        }
        if item.state == HumanItemState::Completed {
            if let Some(approval) = &item.approval {
                if self.approval_keys.get(&approval.board_copy) != Some(&approval.key) {
                    return Err(conflict(
                        "the sample approval authority no longer holds that version",
                    ));
                }
                self.approvals.retain(|held| &held.approval != approval);
            }
        }
        // Resolving cleared the stored impact, so a work hold's returns the way a raise
        // derives one: from another item holding the same step, if any does.
        let held = self
            .items
            .iter()
            .find(|d| {
                matches!(item.block, HumanItemBlock::Work { .. })
                    && d.item.block == item.block
                    && !d.nodes.is_empty()
            })
            .map(|d| (d.blocked.clone(), d.nodes.clone()));
        let detail = &mut self.items[index];
        if let Some((blocked, nodes)) = held {
            detail.blocked = blocked;
            detail.nodes = nodes;
        }
        detail.item.state = HumanItemState::Open;
        detail.item.resolution = None;
        // Reopening takes the item's expiry with it, so a sweep never retires it again
        // until a raise arms it anew.
        detail.item.expiry.clear();
        detail.checks.clear();
        detail.item.updated_at = "sample-reopened".into();
        detail.history.push(sample_entry(
            HumanItemEventAction::Reopened,
            by.actor,
            by.on_behalf_of,
            by.provenance,
        ));
        detail.reopen = reopen_availability(&detail.item, true, false);
        Ok(receipt(detail, "reopened"))
    }

    fn note(
        &mut self,
        id: &str,
        text: String,
        by: HumanItemEventBy,
    ) -> Result<HumanItemReceipt, HumanItemRefusal> {
        if text.trim().is_empty() {
            return Err(conflict("a note's text must not be blank"));
        }
        let detail = self
            .items
            .iter_mut()
            .find(|d| d.item.id == id)
            .ok_or_else(|| conflict("no such human item"))?;
        let state = detail.item.state;
        let resolution = detail
            .item
            .resolution
            .as_mut()
            .filter(|_| matches!(state, HumanItemState::Completed | HumanItemState::Dismissed))
            .ok_or_else(|| conflict(NOTE_REFUSED))?;
        if state == HumanItemState::Completed {
            resolution.text = Some(text);
        } else {
            resolution.reason = Some(text);
        }
        detail.item.updated_at = "sample-noted".into();
        detail.history.push(sample_entry(
            HumanItemEventAction::Noted,
            by.actor,
            by.on_behalf_of,
            by.provenance,
        ));
        Ok(receipt(detail, "noted"))
    }
}

/// Who took a sample reopen or note.
fn sample_by(
    actor: String,
    on_behalf_of: Option<String>,
    provenance: Provenance,
) -> HumanItemEventBy {
    HumanItemEventBy {
        actor,
        on_behalf_of,
        provenance,
    }
}

/// One entry of a sample item's history: the fixture keeps no clock, so every
/// entry is `at` the fixture's own word, as its items' times are.
fn sample_entry(
    action: HumanItemEventAction,
    actor: String,
    on_behalf_of: Option<String>,
    provenance: Provenance,
) -> HumanItemHistoryEntry {
    HumanItemHistoryEntry {
        action,
        at: "sample".into(),
        actor,
        on_behalf_of,
        provenance,
    }
}

pub(crate) const NOTE_REFUSED: &str = "only a completed or dismissed item takes a note";
pub(crate) const BATCH_ELSEWHERE: &str =
    "an answer-batch answers a batch receipt, so it is applied through apply_batch";

/// Why an answer's own words and choice cannot be an answer, whichever item it names.
pub(crate) fn answer_refusal(choice: Option<&str>, text: Option<&str>) -> Option<&'static str> {
    match (choice, text) {
        (_, Some(text)) if text.trim().is_empty() => Some("answer text must not be blank"),
        (None, None) => Some("an answer names a choice, text, or both"),
        _ => None,
    }
}

/// Why `choice` is not one of the choices `item` offers, if it is not.
pub(crate) fn unknown_choice(item: &HumanItem, choice: &str) -> Option<String> {
    if item.choices.is_empty() {
        return Some(format!(
            "{} offers no choices, so it takes text only; {choice} is not an answer to it",
            item.id
        ));
    }
    (!item.choices.iter().any(|c| c.id == choice))
        .then(|| format!("{} offers no choice {choice}", item.id))
}

/// Why a batch is malformed and refused whole, if it is.
pub(crate) fn batch_refusal(answers: &[HumanItemBatchAnswer], actor: &str) -> Option<String> {
    if actor.trim().is_empty() {
        return Some("an action names its actor".into());
    }
    if answers.is_empty() {
        return Some("a batch carries at least one answer".into());
    }
    if answers.len() > MAX_BATCH_ANSWERS {
        return Some(format!(
            "a batch carries at most {MAX_BATCH_ANSWERS} answers, and this one has {}",
            answers.len()
        ));
    }
    let mut seen = std::collections::BTreeSet::new();
    answers
        .iter()
        .find(|answer| !seen.insert(answer.id.as_str()))
        .map(|answer| format!("a batch answers each item once, and {} repeats", answer.id))
}

/// Why `item` cannot be reopened, if it cannot: the one answer the CLI, the browser and
/// the action itself give. `undoable` is whether a completed approval's adapter declares
/// an undo, which only a configuration can say.
pub(crate) fn reopen_refusal(item: &HumanItem, undoable: bool, step_waits: bool) -> Option<String> {
    let reason = match item.state {
        HumanItemState::Open => "the item is open, so there is nothing to reopen",
        // A plan-owned approval its adapter recorded is withdrawn through that adapter's
        // undo, whether or not its step is attested: the attestation stands, and only
        // the approval is taken back.
        HumanItemState::Answered | HumanItemState::Completed
            if item.approval_action.is_some() && item.approved() =>
        {
            if undoable {
                return None;
            }
            "its approval adapter declares no undo, so the recorded approval cannot be taken back"
        }
        // A request for revision on a plan-owned approval whose step still waits: the
        // adapter recorded nothing, so it reopens with nothing to undo.
        HumanItemState::Answered | HumanItemState::Completed
            if step_waits && item.approval_action.is_some() =>
        {
            return None;
        }
        HumanItemState::Answered => "an answered question cannot be reopened",
        _ if runtime::node_of(item).is_some() => {
            "this item stands for a human step: completing it attested the step and dismissing \
             or expiring it dropped the step, and neither can be taken back here"
        }
        // The engine retired it, and no person's resolution is taken back by reopening it.
        HumanItemState::Expired => return None,
        _ if item
            .resolution
            .as_ref()
            .is_some_and(|r| r.actor == "engine") =>
        {
            "the engine resolved this item, so no person's resolution can be taken back"
        }
        HumanItemState::Completed if item.approval.is_some() && !undoable => {
            "its approval adapter declares no undo, so the recorded approval cannot be taken back"
        }
        _ => return None,
    };
    Some(reason.to_owned())
}

/// [`reopen_refusal`] as the record a view carries.
pub(crate) fn reopen_availability(
    item: &HumanItem,
    undoable: bool,
    step_waits: bool,
) -> HumanItemReopen {
    let reason = reopen_refusal(item, undoable, step_waits);
    HumanItemReopen {
        available: reason.is_none(),
        reason,
    }
}

fn view(detail: &HumanItemDetail) -> HumanItemView {
    let mut blocked = detail.blocked.clone();
    if !detail.item.is_blocking() {
        blocked = HumanItemBlocked {
            total: 0,
            plans: vec![],
        };
    }
    HumanItemView {
        item: detail.item.clone(),
        blocked,
        reopen: detail.reopen.clone(),
        checks: detail.checks.clone(),
    }
}
fn receipt(detail: &HumanItemDetail, action: &str) -> HumanItemReceipt {
    HumanItemReceipt {
        item: view(detail),
        event_id: format!("sample-{}-{action}", detail.item.id),
    }
}

fn render(item: &HumanItem, blocked: &HumanItemBlocked, checks: &[HumanItemCheckStatus]) -> String {
    let source = present::source(item);
    let tracker = item
        .tracker
        .as_ref()
        .map(|t| format!("tracker {}\n", t.url))
        .unwrap_or_default();
    let blocking = present::blocking(item, blocked);
    let answered = present::answer(item)
        .map(|words| format!("answered: {words}\n"))
        .unwrap_or_default();
    let expiry = present::expiry(item, checks);
    format!(
        "{}  {}  {:?}  {:?}  {}  {}\n{}\n{}{}{}{}\n",
        item.id,
        priority_label(item.priority),
        item.kind,
        item.state,
        source,
        blocking,
        item.title,
        tracker,
        answered,
        expiry,
        item.body
    )
}

pub(crate) fn dispatch(args: HumanItemsArgs) -> crate::error::Result<i32> {
    use crate::error::Error;
    let Some(path) = args.sample else {
        return live_dispatch(args.command);
    };
    let read =
        std::fs::read(&path).map_err(|e| Error::Invalid(format!("{}: {e}", path.display())))?;
    let mut sample: HumanItemSample =
        serde_json::from_slice(&read).map_err(|e| Error::Invalid(e.to_string()))?;
    let action = match args.command {
        HumanItemsCommand::List(query) | HumanItemsCommand::Report(query) => {
            let items = sample.query(&query.filter);
            if query.json {
                println!(
                    "{}",
                    serde_json::to_string(&items).map_err(|e| Error::Invalid(e.to_string()))?
                );
            } else {
                for item in items {
                    print!("{}", render(&item.item, &item.blocked, &item.checks));
                }
            }
            return Ok(0);
        }
        HumanItemsCommand::Show { id, json } => {
            let detail = sample
                .items
                .iter()
                .find(|d| d.item.id == id)
                .ok_or_else(|| Error::Refused("no such human item".into()))?;
            let current = view(detail);
            let detail = HumanItemDetail {
                item: current.item,
                blocked: current.blocked,
                nodes: if detail.item.is_blocking() {
                    detail.nodes.clone()
                } else {
                    vec![]
                },
                reopen: current.reopen,
                history: detail.history.clone(),
                checks: current.checks,
            };
            if json {
                println!(
                    "{}",
                    serde_json::to_string(&detail).map_err(|e| Error::Invalid(e.to_string()))?
                );
            } else {
                print!("{}", render(&detail.item, &detail.blocked, &detail.checks));
                for node in detail.nodes {
                    println!("{} / {}: {}", node.run, node.node, node.title);
                }
            }
            return Ok(0);
        }
        HumanItemsCommand::Watch { .. } | HumanItemsCommand::Config { .. } => {
            return Err(Error::Invalid(
                "watch and config read the live store; they take no --sample".into(),
            ))
        }
        HumanItemsCommand::Raise { phase: Some(_), .. } => {
            return Err(Error::Invalid(
                "a phase raise expands a configured hook; it takes no --sample".into(),
            ))
        }
        HumanItemsCommand::Raise { input, .. } => {
            let input = input.ok_or_else(|| Error::Invalid("raise names --input".into()))?;
            let input = std::fs::read(input).map_err(|e| Error::Invalid(e.to_string()))?;
            HumanItemAction::Raise(
                serde_json::from_slice(&input).map_err(|e| Error::Invalid(e.to_string()))?,
            )
        }
        HumanItemsCommand::Answer {
            id,
            choice,
            text,
            provenance,
        } => HumanItemAction::Answer {
            id,
            choice,
            text,
            actor: "sample-operator".into(),
            on_behalf_of: None,
            provenance,
        },
        HumanItemsCommand::AnswerBatch { input, provenance } => {
            let answers = batch_file(&input)?;
            let before = sample.clone();
            let outcome = sample.apply_batch(
                answers,
                Actor {
                    actor: "sample-operator".into(),
                    on_behalf_of: None,
                    provenance,
                },
            );
            if sample != before {
                std::fs::write(
                    path,
                    serde_json::to_vec_pretty(&sample)
                        .map_err(|e| Error::Invalid(e.to_string()))?,
                )
                .map_err(|e| Error::Invalid(e.to_string()))?;
            }
            return batch_answered(outcome);
        }
        HumanItemsCommand::Complete { id, provenance } => HumanItemAction::Complete {
            id,
            actor: "sample-operator".into(),
            on_behalf_of: None,
            provenance,
        },
        HumanItemsCommand::Dismiss {
            id,
            reason,
            provenance,
        } => HumanItemAction::Dismiss {
            id,
            reason,
            actor: "sample-operator".into(),
            on_behalf_of: None,
            provenance,
        },
        HumanItemsCommand::Reopen { id, provenance } => HumanItemAction::Reopen {
            id,
            actor: "sample-operator".into(),
            on_behalf_of: None,
            provenance,
        },
        HumanItemsCommand::Note {
            id,
            text,
            provenance,
        } => HumanItemAction::Note {
            id,
            text,
            actor: "sample-operator".into(),
            on_behalf_of: None,
            provenance,
        },
    };
    let before = sample.clone();
    let outcome = sample.apply(action);
    // Ordinary refusals preserve the fixture bytes. A stale design refusal is
    // different: its obsolete-item dismissal and replacement must be retained.
    if sample != before {
        std::fs::write(
            path,
            serde_json::to_vec_pretty(&sample).map_err(|e| Error::Invalid(e.to_string()))?,
        )
        .map_err(|e| Error::Invalid(e.to_string()))?;
    }
    let receipt = outcome
        .map_err(|e| Error::Refused(serde_json::to_string(&e).unwrap_or_else(|_| e.to_string())))?;
    println!(
        "{}",
        serde_json::to_string(&receipt).map_err(|e| Error::Invalid(e.to_string()))?
    );
    Ok(0)
}

fn refused(refusal: &HumanItemRefusal) -> crate::error::Error {
    crate::error::Error::Refused(
        serde_json::to_string(refusal).unwrap_or_else(|_| refusal.to_string()),
    )
}

/// The file `answer-batch --input` reads: a JSON document naming its answers.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BatchFile {
    answers: Vec<HumanItemBatchAnswer>,
}

/// The `--input` or `--context` that names standard input rather than a file: what
/// the relay carries a sandboxed process's input or context file as.
pub const STDIN_INPUT: &str = "-";

/// What the `--input` or `--context` file `path` holds, or standard input where it
/// is [`STDIN_INPUT`].
fn input_bytes(path: &std::path::Path) -> crate::error::Result<Vec<u8>> {
    use crate::error::Error;
    if path == std::path::Path::new(STDIN_INPUT) {
        let mut bytes = Vec::new();
        std::io::Read::read_to_end(&mut std::io::stdin(), &mut bytes)
            .map_err(|e| Error::Invalid(format!("standard input: {e}")))?;
        return Ok(bytes);
    }
    std::fs::read(path).map_err(|e| Error::Invalid(format!("{}: {e}", path.display())))
}

fn batch_file(path: &std::path::Path) -> crate::error::Result<Vec<HumanItemBatchAnswer>> {
    use crate::error::Error;
    let bytes = input_bytes(path)?;
    let file: BatchFile = serde_json::from_slice(&bytes)
        .map_err(|e| Error::Invalid(format!("{}: {e}", path.display())))?;
    Ok(file.answers)
}

/// Print a batch's receipt; nonzero only when every entry was refused or it was malformed.
fn batch_answered(
    outcome: Result<HumanItemBatchReceipt, HumanItemRefusal>,
) -> crate::error::Result<i32> {
    let receipt = outcome.map_err(|e| refused(&e))?;
    println!("{}", to_json(&receipt)?);
    Ok(if receipt.answered.is_empty() {
        crate::error::EXIT_REFUSED
    } else {
        0
    })
}

fn to_json<T: Serialize>(value: &T) -> crate::error::Result<String> {
    serde_json::to_string(value).map_err(|e| crate::error::Error::Invalid(e.to_string()))
}

/// What a report says of its items beside the items themselves.
#[derive(Default)]
struct Beyond {
    /// The open tasks among them that the board does not hold, and since when.
    unheld: Vec<present::Unheld>,
    /// The checks among them that are due and have not answered.
    waiting: present::Waiting,
}

/// The one printable manager report: a count and what it reaches, the tasks the board does
/// not hold, then the blocking items and the rest, each in brief or with its full body.
fn report(views: &[HumanItemView], reach: Option<&str>, full: bool, beyond: &Beyond) -> String {
    let blocking: Vec<_> = views.iter().filter(|v| v.item.is_blocking()).collect();
    let rest: Vec<_> = views.iter().filter(|v| !v.item.is_blocking()).collect();
    let mut out = format!(
        "Human items: {} listed, {} blocking\n",
        views.len(),
        blocking.len()
    );
    out.push_str(reach.unwrap_or_default());
    out.push_str(&present::unheld(&beyond.unheld));
    for (heading, group) in [("Blocking", blocking), ("Not blocking", rest)] {
        if group.is_empty() {
            continue;
        }
        out.push_str(&format!("\n{heading} ({})\n\n", group.len()));
        for view in group {
            if !full {
                out.push_str(&present::compact(view));
                out.push_str(&present::unanswered(view, &beyond.waiting));
                continue;
            }
            out.push_str(&render(&view.item, &view.blocked, &view.checks));
            out.push_str(&present::unanswered(view, &beyond.waiting));
            for plan in &view.blocked.plans {
                for node in &plan.preview {
                    out.push_str(&format!(
                        "  - {} / {}: {}\n",
                        node.run, node.node, node.title
                    ));
                }
                if plan.count > plan.preview.len() as u64 {
                    out.push_str(&format!(
                        "  - and {} more in {}\n",
                        plan.count - plan.preview.len() as u64,
                        plan.plan
                    ));
                }
            }
            out.push('\n');
        }
    }
    out
}

/// What a human-readable read without `--json` reaches: an explicit filter
/// across the host, `--all`, or else the asking session's own and what holds
/// its work, or the whole host, said, when no session resolves.
fn reach(store: &HumanItems, query: &HumanItemsQuery) -> present::Reach {
    if query.filter != HumanItemFilter::default() {
        return present::Reach::Filtered;
    }
    if query.all {
        return present::Reach::Host;
    }
    let session = crate::sys::launching_session();
    if !crate::ledger::attributed(&session) {
        return present::Reach::Unresolved;
    }
    present::Reach::Session(store.asker(session))
}

fn live_dispatch(command: HumanItemsCommand) -> crate::error::Result<i32> {
    let began = std::time::Instant::now();
    let mut rendered = 0.0;
    // Every command but one reading the configuration, or one answering a question — which
    // never touches the board — is where this host's recovery pass may run, after it.
    let recovers = !matches!(
        command,
        HumanItemsCommand::Config { .. }
            | HumanItemsCommand::Answer { .. }
            | HumanItemsCommand::AnswerBatch { .. }
    );
    let mut opened = None;
    // What the command writes reaches the board, and a due pass runs, once it is over and in
    // the one process it leaves running: what it answers is already on disk and printed.
    finishing::hold();
    let answered = live_command(command, &mut rendered, &mut opened);
    let written = finishing::take();
    if let Some(store) = opened {
        let recovers = recovers && !live::wrote_a_question() && store.pass_due();
        store.finish_later(written, recovers);
    }
    live::record_telemetry(&serde_json::json!({
        "pid": std::process::id(),
        "process": {
            "render_ms": rendered,
            "process_ms": began.elapsed().as_secs_f64() * 1000.0,
        }
    }));
    answered
}

/// Run `command`, leaving in `opened` the store it opened, under the configuration it already
/// read: this host's recovery pass of owed board projections runs from that store, after it
/// and outside every write, and reads no configuration again. A command that opened none — a
/// store this checkout does not enable, or whose configuration does not read — leaves `None`,
/// and has nothing it could project.
fn live_command(
    command: HumanItemsCommand,
    rendered: &mut f64,
    opened: &mut Option<HumanItems>,
) -> crate::error::Result<i32> {
    use crate::error::Error;
    if let HumanItemsCommand::Config { json } = &command {
        let config = config::here().map_err(Error::Invalid)?;
        if *json {
            println!("{}", to_json(&config)?);
        } else {
            let effective = &config.human_items;
            println!("enabled: {}", effective.enabled);
            println!(
                "task_source: {}",
                effective.task_source.as_deref().unwrap_or("(none)")
            );
            let phases: Vec<&str> = effective.hooks.iter().map(|h| h.phase.as_str()).collect();
            println!(
                "hooks: {}",
                if phases.is_empty() {
                    "(none)".to_owned()
                } else {
                    phases.join(", ")
                }
            );
            for source in &config.sources {
                println!("read from: {}", source.display());
            }
        }
        return Ok(0);
    }
    let dir = std::env::current_dir().map_err(|e| Error::Invalid(e.to_string()))?;
    let store = HumanItems::open(crate::ledger::runs_root(), &dir).map_err(|e| refused(&e))?;
    *opened = Some(store.clone());
    let actor = Actor::from_environment();
    // A write is built whole, and a process in a domain writes only what its `reply`
    // export passed: what is applied is that value.
    let command = match write_of(command, &actor)? {
        Ok(write) => {
            if let Some(domain) = crate::sealed::send::ambient() {
                // The write names no run, so a hold is journalled to its dispatch's own.
                let run = crate::sealed::send::dispatched_run();
                crate::sealed::send::screen_reply(&domain, &write.export(), run.as_ref())?;
            }
            return match write {
                Write::Action(action) => {
                    let receipt = store.apply(*action).map_err(|e| refused(&e))?;
                    println!("{}", to_json(&receipt)?);
                    Ok(0)
                }
                Write::Batch { answers, actor } => {
                    batch_answered(store.apply_batch(answers, actor))
                }
            };
        }
        Err(command) => command,
    };
    if crate::sealed::send::ambient().is_some()
        && matches!(command, HumanItemsCommand::Raise { .. })
    {
        return Err(Error::Refused(
            "a process in a domain raises no phase item: its context is no value its `reply` \
             export could carry, so nothing was raised"
                .to_owned(),
        ));
    }
    match command {
        HumanItemsCommand::Config { .. } => unreachable!("answered above"),
        HumanItemsCommand::Raise {
            phase: Some(phase),
            context: Some(context),
            ..
        } => {
            let bytes = input_bytes(&context)?;
            let context: phases::PhaseContext = serde_json::from_slice(&bytes)
                .map_err(|e| Error::Invalid(format!("{}: {e}", context.display())))?;
            match store
                .raise_phase(&phase, &context)
                .map_err(|e| refused(&e))?
            {
                Some(receipt) => println!("{}", to_json(&receipt)?),
                None => println!("null"),
            }
            Ok(0)
        }
        HumanItemsCommand::List(query) | HumanItemsCommand::Report(query) if query.json => {
            let views = store.query(&query.filter).map_err(|e| refused(&e))?;
            let started = std::time::Instant::now();
            println!("{}", to_json(&views)?);
            *rendered = started.elapsed().as_secs_f64() * 1000.0;
            Ok(0)
        }
        HumanItemsCommand::List(query) => {
            let views = store.query(&query.filter).map_err(|e| refused(&e))?;
            let (views, line) = present::narrowed(views, &reach(&store, &query));
            let waiting = store.unanswered_checks(&views);
            let started = std::time::Instant::now();
            let mut text = line.unwrap_or_default();
            for view in &views {
                if query.full {
                    text.push_str(&render(&view.item, &view.blocked, &view.checks));
                } else {
                    text.push_str(&present::compact(view));
                }
                text.push_str(&present::unanswered(view, &waiting));
            }
            print!("{text}");
            *rendered = started.elapsed().as_secs_f64() * 1000.0;
            Ok(0)
        }
        HumanItemsCommand::Report(query) => {
            let views = store.query(&query.filter).map_err(|e| refused(&e))?;
            let (views, line) = present::narrowed(views, &reach(&store, &query));
            let beyond = Beyond {
                unheld: store.unheld(&views),
                waiting: store.unanswered_checks(&views),
            };
            let started = std::time::Instant::now();
            print!("{}", report(&views, line.as_deref(), query.full, &beyond));
            *rendered = started.elapsed().as_secs_f64() * 1000.0;
            Ok(0)
        }
        HumanItemsCommand::Show { id, json } => {
            let detail = store.show(&id).map_err(|e| refused(&e))?;
            if json {
                println!("{}", to_json(&detail)?);
            } else {
                print!("{}", render(&detail.item, &detail.blocked, &detail.checks));
                for node in &detail.nodes {
                    println!("{} / {}: {}", node.run, node.node, node.title);
                }
            }
            Ok(0)
        }
        HumanItemsCommand::Watch { session, timeout } => {
            let session = session
                .or_else(|| std::env::var(crate::sys::LAUNCHER_SESSION_ENV).ok())
                .filter(|s| !s.trim().is_empty())
                .ok_or_else(|| {
                    Error::Invalid(format!(
                        "no session to watch: name one with --session, or export {}",
                        crate::sys::LAUNCHER_SESSION_ENV
                    ))
                })?;
            // A watch reads the store as every read does, so an expiry due now is
            // written, and delivered, before it looks for what is pending. A store the
            // sweep cannot read is said, and delivery says what it finds there itself.
            if let Err(why) = store.expire_due() {
                eprintln!("onepipeline: no expiry condition was swept: {why}");
            }
            let mut out = std::io::stdout().lock();
            let printed = delivery::watch(
                &crate::ledger::runs_root(),
                &session,
                std::time::Duration::from_secs(timeout),
                &mut |envelope| {
                    use std::io::Write as _;
                    writeln!(
                        out,
                        "{}",
                        serde_json::to_string(envelope).unwrap_or_default()
                    )?;
                    out.flush()
                },
            )
            .map_err(Error::Invalid)?;
            Ok(if printed == 0 {
                crate::error::EXIT_WATCH_ELAPSED
            } else {
                0
            })
        }
        HumanItemsCommand::Raise { .. }
        | HumanItemsCommand::Answer { .. }
        | HumanItemsCommand::AnswerBatch { .. }
        | HumanItemsCommand::Complete { .. }
        | HumanItemsCommand::Dismiss { .. }
        | HumanItemsCommand::Reopen { .. }
        | HumanItemsCommand::Note { .. } => unreachable!("written above"),
    }
}

/// A write the human-items CLI makes, built whole from its command line before
/// anything is applied: the value a domain's `reply` export screens is the one applied.
enum Write {
    /// One action.
    Action(Box<HumanItemAction>),
    /// An `answer-batch`'s entries, under one actor.
    Batch {
        answers: Vec<HumanItemBatchAnswer>,
        actor: Actor,
    },
}

impl Write {
    /// What a domain's `reply` export is given: the action, or each batch entry as
    /// the answer it is.
    fn export(&self) -> crate::sealed::ReplyExport {
        match self {
            Self::Action(action) => crate::sealed::ReplyExport::Action {
                action: action.clone(),
            },
            Self::Batch { answers, actor } => crate::sealed::ReplyExport::Actions {
                actions: answers
                    .iter()
                    .map(|entry| HumanItemAction::Answer {
                        id: entry.id.clone(),
                        choice: entry.choice.clone(),
                        text: entry.text.clone(),
                        actor: actor.actor.clone(),
                        on_behalf_of: actor.on_behalf_of.clone(),
                        provenance: actor.provenance,
                    })
                    .collect(),
            },
        }
    }
}

/// The write `command` makes, acting as `actor`, or the command handed back when it
/// is a read or a phase raise.
///
/// # Errors
///
/// An input that cannot be read, and text recorded as the user's words that does not
/// verify.
fn write_of(
    command: HumanItemsCommand,
    actor: &Actor,
) -> crate::error::Result<Result<Write, HumanItemsCommand>> {
    use crate::error::Error;
    let actor = actor.clone();
    let action = match command {
        HumanItemsCommand::Raise {
            phase: Some(_),
            context: Some(_),
            ..
        } => return Ok(Err(command)),
        HumanItemsCommand::AnswerBatch { input, provenance } => {
            let answers = batch_file(&input)?;
            if records_the_users_words(provenance) {
                let entries: Vec<(String, Option<&str>)> = answers
                    .iter()
                    .map(|entry| (entry.id.clone(), entry.text.as_deref()))
                    .collect();
                users_words(&entries)?;
            }
            return Ok(Ok(Write::Batch {
                answers,
                actor: Actor {
                    provenance,
                    ..actor
                },
            }));
        }
        HumanItemsCommand::Raise { input, .. } => {
            let input = input.ok_or_else(|| Error::Invalid("raise names --input".into()))?;
            let bytes = input_bytes(&input)?;
            HumanItemAction::Raise(
                serde_json::from_slice(&bytes).map_err(|e| Error::Invalid(e.to_string()))?,
            )
        }
        HumanItemsCommand::Answer {
            id,
            choice,
            text,
            provenance,
        } => {
            if records_the_users_words(provenance) {
                users_words(&[(id.clone(), text.as_deref())])?;
            }
            HumanItemAction::Answer {
                id,
                choice,
                text,
                actor: actor.actor,
                on_behalf_of: actor.on_behalf_of,
                provenance,
            }
        }
        HumanItemsCommand::Complete { id, provenance } => HumanItemAction::Complete {
            id,
            actor: actor.actor,
            on_behalf_of: actor.on_behalf_of,
            provenance,
        },
        HumanItemsCommand::Dismiss {
            id,
            reason,
            provenance,
        } => {
            // A dismissal states its reason or nothing: only a reason is text to check.
            if let Some(reason) = reason.as_deref() {
                if records_the_users_words(provenance) {
                    users_words(&[(id.clone(), Some(reason))])?;
                }
            }
            HumanItemAction::Dismiss {
                id,
                reason,
                actor: actor.actor,
                on_behalf_of: actor.on_behalf_of,
                provenance,
            }
        }
        HumanItemsCommand::Reopen { id, provenance } => HumanItemAction::Reopen {
            id,
            actor: actor.actor,
            on_behalf_of: actor.on_behalf_of,
            provenance,
        },
        HumanItemsCommand::Note {
            id,
            text,
            provenance,
        } => {
            if records_the_users_words(provenance) {
                users_words(&[(id.clone(), Some(text.as_str()))])?;
            }
            HumanItemAction::Note {
                id,
                text,
                actor: actor.actor,
                on_behalf_of: actor.on_behalf_of,
                provenance,
            }
        }
        other => return Ok(Err(other)),
    };
    Ok(Ok(Write::Action(Box::new(action))))
}

/// Whether the CLI records this action's text as the user's words: under `--as user`,
/// always on the person's behalf, so the text is held to the acting session's user turns
/// and, with no acting session, refused as could-not-check. A person's own action — the
/// library call onepipeline-ui makes, with no `on_behalf_of` — never reaches this.
fn records_the_users_words(provenance: Provenance) -> bool {
    provenance == Provenance::User
}

/// Hold each `(item, text)` a manager records as the user's words to the acting
/// session's user turns: a text is required — a choice alone is the relayer's pick,
/// not words the user gave — and must be a verbatim excerpt of one of them.
///
/// # Errors
///
/// A refusal naming each item whose text is missing or does not verify, and
/// could-not-check where the acting session's history cannot be read.
fn users_words(entries: &[(String, Option<&str>)]) -> crate::error::Result<()> {
    let missing: Vec<&str> = entries
        .iter()
        .filter(|(_, text)| text.is_none_or(|text| text.trim().is_empty()))
        .map(|(id, _)| id.as_str())
        .collect();
    if !missing.is_empty() {
        return Err(crate::error::Error::Refused(format!(
            "recorded as the user's words (`--as user`) on the user's behalf, {} states no \
             `--text`: a choice alone is the relayer's pick, not words the user gave. Quote \
             the user in `--text`, or record it as the manager's (`--as manager`). Nothing \
             was recorded",
            missing.join(", ")
        )));
    }
    let (session, turns) = crate::user_words::Turns::acting()?;
    let unverified: Vec<(&str, &str)> = entries
        .iter()
        .filter_map(|(id, text)| text.map(|text| (id.as_str(), text)))
        .filter(|(_, text)| !turns.verifies(text))
        .collect();
    if unverified.is_empty() {
        return Ok(());
    }
    let items: Vec<&str> = unverified.iter().map(|(id, _)| *id).collect();
    let texts: Vec<&str> = unverified.iter().map(|(_, text)| *text).collect();
    Err(crate::error::Error::Refused(
        crate::user_words::not_verbatim(
            &format!("the text given for {}", items.join(", ")),
            &session,
            &texts,
        ),
    ))
}

impl HumanItemInput {
    fn validate(&self) -> Result<(), String> {
        if self.schema_version != 1 {
            return Err("expected schema_version 1".into());
        }
        validate_approval(
            self.kind,
            &self.choices,
            self.approval.as_ref(),
            self.approval_action.as_ref(),
        )?;
        if self.priority == Priority::None
            || self.title.trim().is_empty()
            || self.body.trim().is_empty()
        {
            return Err("human items require title, body and priority".into());
        }
        validate_choices(self.kind, &self.choices)?;
        validate_expiry(&self.expiry, false)
    }
}
impl HumanItemChoice {
    fn validate(&self) -> Result<(), String> {
        let mut id = self.id.chars();
        let well_formed = id
            .next()
            .is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
            && id.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
            && self.id.len() <= 64;
        if !well_formed {
            return Err(format!(
                "choice id {:?} must be lowercase letters, digits and hyphens, starting with a \
                 letter or digit, at most 64 long",
                self.id
            ));
        }
        if self.title.trim().is_empty()
            || self.title.contains(['\n', '\r'])
            || self.title.chars().count() > MAX_CHOICE_TITLE_CHARS
        {
            return Err(format!(
                "choice {}'s title must be one nonblank line of at most \
                 {MAX_CHOICE_TITLE_CHARS} characters",
                self.id
            ));
        }
        if self.description.trim().is_empty() {
            return Err(format!(
                "choice {}'s description must not be blank",
                self.id
            ));
        }
        Ok(())
    }
}
fn validate_choices(kind: HumanItemKind, choices: &[HumanItemChoice]) -> Result<(), String> {
    if kind == HumanItemKind::Task && !choices.is_empty() {
        return Err("choices are only valid on questions".into());
    }
    if choices.len() > MAX_CHOICES {
        return Err(format!("a question offers at most {MAX_CHOICES} choices"));
    }
    let mut seen = std::collections::BTreeSet::new();
    for choice in choices {
        choice.validate()?;
        if !seen.insert(choice.id.as_str()) {
            return Err(format!("choice id {} is repeated", choice.id));
        }
    }
    Ok(())
}
impl HumanItem {
    fn validate(&self) -> Result<(), String> {
        if self.schema_version != 1 {
            return Err("expected schema_version 1".into());
        }
        if self.priority == Priority::None
            || self.title.trim().is_empty()
            || self.body.trim().is_empty()
        {
            return Err("human items require title, body and priority".into());
        }
        validate_choices(self.kind, &self.choices)?;
        validate_expiry(&self.expiry, true)?;
        let expired = self.state == HumanItemState::Expired;
        if !expired
            && self
                .resolution
                .as_ref()
                .is_some_and(|r| r.condition.is_some())
        {
            return Err("only an expired item's resolution names the condition that held".into());
        }
        if let Some(choice) = self.resolution.as_ref().and_then(|r| r.choice.as_deref()) {
            if self.state != HumanItemState::Answered || unknown_choice(self, choice).is_some() {
                return Err(format!(
                    "resolution choice {choice} is not one of this answered question's"
                ));
            }
        }
        let valid = match (self.kind, self.state, self.resolution.as_ref()) {
            (_, HumanItemState::Open, None) => true,
            (HumanItemKind::Question, HumanItemState::Answered, Some(r)) => {
                r.text.as_ref().is_none_or(|s| !s.trim().is_empty())
                    && (r.text.is_some() || r.choice.is_some())
                    && r.reason.is_none()
            }
            (HumanItemKind::Task, HumanItemState::Completed, Some(r)) => {
                r.text.as_ref().is_none_or(|s| !s.trim().is_empty()) && r.reason.is_none()
            }
            (_, HumanItemState::Dismissed, Some(r)) => r.text.is_none(),
            // The engine's own retirement: no person's words, and the condition that
            // held, as the item stores it.
            (_, HumanItemState::Expired, Some(r)) => {
                r.actor == "engine"
                    && r.on_behalf_of.is_none()
                    && r.text.is_none()
                    && r.choice.is_none()
                    && r.provenance == Provenance::Manager
                    && r.reason.as_ref().is_some_and(|s| !s.trim().is_empty())
                    && r.condition
                        .as_ref()
                        .is_some_and(|c| self.expiry.contains(c))
            }
            _ => false,
        };
        if !valid {
            return Err("state, kind and resolution conflict".into());
        }
        validate_approval(
            self.kind,
            &self.choices,
            self.approval.as_ref(),
            self.approval_action.as_ref(),
        )
    }

    /// Whether the item's resolution is the approval its adapter recorded: a completed
    /// task, or a question answered with the choice its binding names. An item bound
    /// to no adapter is approved by any answer or completion.
    pub(crate) fn approved(&self) -> bool {
        match (self.state, &self.approval_action) {
            (HumanItemState::Completed, _) | (HumanItemState::Answered, None) => true,
            (HumanItemState::Answered, Some(action)) => {
                action.choice.is_some()
                    && self.resolution.as_ref().and_then(|r| r.choice.as_ref())
                        == action.choice.as_ref()
            }
            _ => false,
        }
    }

    /// Whether resolving the item with `choice` asks its adapter to approve: every
    /// completion of a task carrying a reference, and the bound choice of a question.
    pub(crate) fn approves(&self, choice: Option<&str>) -> bool {
        match (&self.approval_action, self.kind) {
            (Some(action), HumanItemKind::Question) => {
                action.choice.is_some() && action.choice.as_deref() == choice
            }
            (_, HumanItemKind::Task) => self.approval.is_some(),
            (None, HumanItemKind::Question) => false,
        }
    }
}

fn optional_priority<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<Priority>, D::Error> {
    let value = Option::<Priority>::deserialize(d)?;
    if value == Some(Priority::None) {
        return Err(serde::de::Error::custom("human items require a priority"));
    }
    Ok(value)
}
pub(crate) fn optional_priority_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
    let values: Vec<_> = std::iter::once(serde_json::Value::Null)
        .chain(
            Priority::ALL
                .into_iter()
                .filter(|p| *p != Priority::None)
                .map(|p| serde_json::json!(p.as_str())),
        )
        .collect();
    schemars::json_schema!({"type":["string","null"],"enum":values})
}

fn item_constraints() -> serde_json::Value {
    serde_json::json!([
        {"if":{"properties":{"state":{"const":"open"}}},"then":{"properties":{"resolution":{"type":"null"}}},"else":{"properties":{"resolution":{"type":"object"}}}},
        {"if":{"properties":{"kind":{"const":"task"}}},"then":{"properties":{"state":{"enum":["open","completed","dismissed","expired"]}}},"else":{"properties":{"state":{"enum":["open","answered","dismissed","expired"]}}}},
        {"if":{"required":["approval_action"]},"then":{"properties":{"approval":{"type":"object"}}}},
        {"if":{"properties":{"kind":{"const":"question"}}},"then":{"if":{"required":["approval_action"]},"then":{"properties":{"approval_action":{"required":["choice"]}}},"else":{"properties":{"approval":{"type":"null"}}}},"else":{"properties":{"approval_action":{"not":{"required":["choice"]}}}}},
        {"if":{"properties":{"state":{"const":"expired"}}},"then":{"properties":{"resolution":{"properties":{"actor":{"const":"engine"},"on_behalf_of":{"type":"null"},"text":{"type":"null"},"choice":{"type":"null"},"provenance":{"const":"manager"},"reason":{"type":"string","minLength":1,"pattern":"\\S"}},"required":["condition"]}}},"else":{"properties":{"resolution":{"anyOf":[{"type":"null"},{"not":{"required":["condition"]}}]}}}},
        {"if":{"properties":{"state":{"const":"answered"}}},"then":{"properties":{"resolution":{"properties":{"text":{"type":["string","null"],"minLength":1,"pattern":"\\S"},"reason":{"type":"null"}},"anyOf":[{"properties":{"text":{"type":"string"}},"required":["text"]},{"properties":{"choice":{"type":"string"}},"required":["choice"]}]}}}},
        {"if":{"properties":{"state":{"const":"dismissed"}}},"then":{"properties":{"resolution":{"properties":{"text":{"type":"null"},"choice":{"type":"null"}}}}}},
        {"if":{"properties":{"state":{"const":"completed"}}},"then":{"properties":{"resolution":{"properties":{"text":{"type":["string","null"],"minLength":1,"pattern":"\\S"},"choice":{"type":"null"},"reason":{"type":"null"}}}}}},
        {"if":{"properties":{"kind":{"const":"task"}}},"then":{"properties":{"choices":{"maxItems":0}}}},
        {"properties":{"expiry":{"items":{"not":{"anyOf":[{"required":["after_seconds"]},{"properties":{"when":{"const":"check"}},"not":{"required":["cwd"]}}]}}}}}
    ])
}

/// An approval written by the fixture authority, never a live design approval.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct HumanItemSampleApproval {
    /// Stored document reference.
    pub approval: HumanItemApproval,
    /// Resolving actor.
    pub actor: String,
    /// User represented by the actor, if any.
    #[serde(deserialize_with = "required_option")]
    #[schemars(required, schema_with = "nullable::<String>")]
    pub on_behalf_of: Option<String>,
}

fn required_option<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(
    decoder: D,
) -> Result<Option<T>, D::Error> {
    Option::<T>::deserialize(decoder)
}

fn reopen_constraints() -> serde_json::Value {
    serde_json::json!([{"if":{"properties":{"available":{"const":true}}},"then":{"properties":{"reason":{"type":"null"}}},"else":{"properties":{"reason":{"type":"string","minLength":1,"pattern":"\\S"}}}}])
}

fn input_constraints() -> serde_json::Value {
    serde_json::json!([
        {"if":{"required":["approval_action"]},"then":{"properties":{"approval":{"type":"object"}}}},
        {"if":{"properties":{"kind":{"const":"question"}}},"then":{"if":{"required":["approval_action"]},"then":{"properties":{"approval_action":{"required":["choice"]}}},"else":{"properties":{"approval":{"type":"null"}}}},"else":{"properties":{"approval_action":{"not":{"required":["choice"]}}}}},
        {"if":{"properties":{"kind":{"const":"task"}}},"then":{"properties":{"choices":{"maxItems":0}}}}
    ])
}

fn nullable<T: JsonSchema>(generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
    generator.subschema_for::<Option<T>>()
}

fn parse_answer(value: &str) -> Result<String, String> {
    if value.trim().is_empty() {
        return Err("answer text must not be blank".into());
    }
    Ok(value.to_owned())
}

fn parse_note(value: &str) -> Result<String, String> {
    if value.trim().is_empty() {
        return Err("a note's text must not be blank".into());
    }
    Ok(value.to_owned())
}

fn parse_blocking(value: &str) -> Result<bool, String> {
    match value {
        "yes" => Ok(true),
        "no" => Ok(false),
        _ => Err("blocking must be yes or no".into()),
    }
}

fn preview<'de, D: serde::Deserializer<'de>>(decoder: D) -> Result<Vec<HumanItemNode>, D::Error> {
    let nodes = Vec::<HumanItemNode>::deserialize(decoder)?;
    if nodes.len() > 3 {
        return Err(serde::de::Error::custom(
            "preview contains more than three nodes",
        ));
    }
    Ok(nodes)
}
fn validate_impact(item: &HumanItem, blocked: &HumanItemBlocked) -> Result<(), String> {
    if !item.is_blocking() && (blocked.total != 0 || !blocked.plans.is_empty()) {
        return Err("nonblocking items cannot report blocked work".into());
    }
    let mut total = 0_u64;
    let mut plans = std::collections::BTreeSet::new();
    for plan in &blocked.plans {
        if !plans.insert(&plan.plan) {
            return Err("duplicate blocked plan".into());
        }
        if plan.preview.len() as u64 != plan.count.min(3) {
            return Err("preview must contain the first three affected nodes".into());
        }
        total = total
            .checked_add(plan.count)
            .ok_or("blocked count overflow")?;
    }
    if total != blocked.total {
        return Err("blocked total differs from plan counts".into());
    }
    Ok(())
}
/// A view's reopen is what its item derives under one of the answers the record
/// cannot see: whether a configuration declares an undo, and whether the step the
/// item stands for has been attested.
fn validate_reopen(item: &HumanItem, reopen: &HumanItemReopen) -> Result<(), String> {
    let derivable = [(true, false), (false, false), (true, true), (false, true)]
        .into_iter()
        .any(|(undoable, step_waits)| *reopen == reopen_availability(item, undoable, step_waits));
    if !derivable {
        return Err("reopen differs from what the item's state derives".into());
    }
    Ok(())
}
impl HumanItemReopen {
    fn validate(&self) -> Result<(), String> {
        match (self.available, self.reason.as_deref()) {
            (true, None) => Ok(()),
            (false, Some(reason)) if !reason.trim().is_empty() => Ok(()),
            _ => Err("reopen states a reason exactly when it is unavailable".into()),
        }
    }
}
impl HumanItemView {
    fn validate(&self) -> Result<(), String> {
        validate_impact(&self.item, &self.blocked)?;
        validate_reopen(&self.item, &self.reopen)?;
        validate_checks(&self.item, &self.checks)
    }
}
impl HumanItemDetail {
    fn validate(&self) -> Result<(), String> {
        validate_impact(&self.item, &self.blocked)?;
        validate_reopen(&self.item, &self.reopen)?;
        validate_checks(&self.item, &self.checks)?;
        if self.nodes.len() as u64 != self.blocked.total {
            return Err("blocked total differs from affected nodes".into());
        }
        let mut nodes = std::collections::BTreeSet::new();
        for node in &self.nodes {
            if !nodes.insert((&node.run, &node.node)) {
                return Err("duplicate affected node".into());
            }
        }
        let mut offset = 0;
        for plan in &self.blocked.plans {
            let count =
                usize::try_from(plan.count).map_err(|_| "blocked count does not fit this host")?;
            // validate_impact established the sum, and nodes.len matches that sum.
            let group = &self.nodes[offset..offset + count];
            if group.iter().take(3).ne(plan.preview.iter()) {
                return Err("preview differs from the first affected nodes of its plan".into());
            }
            offset += count;
        }
        Ok(())
    }
}
impl HumanItemSample {
    fn validate(&self) -> Result<(), String> {
        if self.schema_version != 1 {
            return Err("expected sample schema_version 1".into());
        }
        let mut ids = std::collections::BTreeSet::new();
        let mut dedup = std::collections::BTreeSet::new();
        for detail in &self.items {
            detail.item.validate()?;
            detail.validate()?;
            if detail.reopen != reopen_availability(&detail.item, true, false) {
                return Err("reopen differs from what the item's state derives".into());
            }
            if !ids.insert(&detail.item.id) {
                return Err("duplicate human-item id".into());
            }
            if !dedup.insert(&detail.item.dedup_key) {
                return Err("duplicate human-item dedup_key".into());
            }
        }
        Ok(())
    }
}

/// Derive the future adapter's one task from a legacy human node without changing plan loading.
/// A blank stored title falls back to the first nonempty action line, then the node id.
/// The body is preserved verbatim; absent or None store priority defaults to Low.
pub fn derive_legacy(
    node_id: &str,
    stored_title: &str,
    action_body: &str,
    store_priority: Option<Priority>,
) -> HumanItemMetadata {
    let title = if stored_title.trim().is_empty() {
        action_body
            .lines()
            .map(str::trim)
            .find(|line| !line.is_empty())
            .unwrap_or(node_id)
    } else {
        stored_title
    };
    HumanItemMetadata {
        kind: HumanItemKind::Task,
        priority: store_priority
            .filter(|p| *p != Priority::None)
            .unwrap_or(Priority::Low),
        title: title.into(),
        body: action_body.into(),
        choices: Vec::new(),
        expiry: Vec::new(),
        approval: None,
    }
}

impl HumanItemEventPayload {
    fn validate(&self) -> Result<(), String> {
        self.item.validate()?;
        if !matches!(self.schema_version, 1 | EVENT_SCHEMA_VERSION)
            || self.item_id != self.item.id
            || self.owner != self.item.owner
            || self.resolution != self.item.resolution
        {
            return Err(
                "event identity, owner, version or resolution differs from its item".into(),
            );
        }
        // Version 1 predates provenance, so every one of its events is the
        // manager's: one claiming to be the user's was written by no engine.
        let users = self
            .resolution
            .as_ref()
            .is_some_and(|resolution| resolution.provenance == Provenance::User)
            || self
                .by
                .as_ref()
                .is_some_and(|by| by.provenance == Provenance::User);
        if self.schema_version == 1 && users {
            return Err("a schema version 1 event is the manager's, and this one says user".into());
        }
        let (states, by) = event_rule(self.action);
        if !states.contains(&self.item.state) {
            return Err("event action and item state conflict".into());
        }
        if by != self.by.is_some() {
            return Err("only a reopen or a note, and each of those, says who acted".into());
        }
        if let Some(batch) = &self.batch {
            if self.action != HumanItemEventAction::Answered
                || batch.id.trim().is_empty()
                || batch.size == 0
            {
                return Err("only an answered event carries a batch, named and counted".into());
            }
        }
        Ok(())
    }
}
/// The states an event of `action` leaves its item in, and whether it says who acted.
fn event_rule(action: HumanItemEventAction) -> (&'static [HumanItemState], bool) {
    use HumanItemEventAction as Action;
    use HumanItemState as State;
    match action {
        Action::Raised => (&[State::Open], false),
        Action::Answered => (&[State::Answered], false),
        Action::Completed => (&[State::Completed], false),
        Action::Dismissed | Action::AutoResolved => (&[State::Dismissed], false),
        Action::Reopened => (&[State::Open], true),
        Action::Noted => (&[State::Completed, State::Dismissed], true),
        Action::Expired => (&[State::Expired], false),
    }
}
fn event_constraints() -> serde_json::Value {
    use HumanItemEventAction as Action;
    let constraints = [
        Action::Raised,
        Action::Answered,
        Action::Completed,
        Action::Dismissed,
        Action::AutoResolved,
        Action::Reopened,
        Action::Noted,
        Action::Expired,
    ]
    .into_iter()
    .map(|action| {
        let (states, by) = event_rule(action);
        let open = states == [HumanItemState::Open];
        let mut then = serde_json::json!({"properties":{
            "item":{"properties":{"state":{"enum":states}}},
            "resolution":{"type":if open { "null" } else { "object" }},
            "by":{"type":if by { "object" } else { "null" }}
        }});
        if action != Action::Answered {
            then["properties"]["batch"] = serde_json::json!({"type":"null"});
        }
        if by {
            then["required"] = serde_json::json!(["by"]);
        }
        serde_json::json!({"if":{"properties":{"action":{"const":action}}},"then":then})
    })
    .collect::<Vec<_>>();
    serde_json::json!(constraints)
}

#[cfg(test)]
mod tests {
    use super::rfc3339_millis;

    #[test]
    fn an_rfc3339_moment_reads_as_its_utc_milliseconds() {
        assert_eq!(rfc3339_millis("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(rfc3339_millis("1970-01-01T00:00:01.5Z"), Some(1500));
        assert_eq!(rfc3339_millis("1970-01-01T00:00:01.123456Z"), Some(1123));
        assert_eq!(rfc3339_millis("1970-01-01T01:00:00+01:00"), Some(0));
        assert_eq!(rfc3339_millis("1969-12-31T23:00:00-01:00"), Some(0));
        assert_eq!(
            rfc3339_millis("2024-02-29T00:00:00z"),
            Some(1_709_164_800_000)
        );
        assert_eq!(
            rfc3339_millis("2026-11-20T09:05:00.000Z"),
            Some(crate::projection::millis_of("2026-11-20T09:05:00.000Z").unwrap())
        );
        for refused in [
            "1969-12-31T23:59:59Z",
            "2026-02-29T00:00:00Z",
            "2026-13-01T00:00:00Z",
            "2026-01-01T24:00:00Z",
            "2026-01-01T00:00:00",
            "2026-01-01T00:00:00.Z",
            "2026-01-01T00:00:00+0100",
            "2026-01-01T00:00:00+24:00",
            "tomorrow",
            "",
        ] {
            assert_eq!(rfc3339_millis(refused), None, "{refused}");
        }
    }
}
