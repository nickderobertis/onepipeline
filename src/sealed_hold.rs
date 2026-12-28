//! What a held export's records say of it outside the domain, whatever its kind: which of
//! the domain's checks held it, and the kind of value that check found — never the value.
//!
//! A check's output stays in the domain's encrypted export record, since a detector's
//! findings carry the values themselves. It is read there and reduced to these types,
//! whose every field is a word of a fixed enumeration or a count: a word outside its
//! enumeration becomes `other`, so no text a check wrote can reach a record.

use std::collections::{BTreeMap, BTreeSet};

use oneharness_core::io::confidentiality::{
    CheckOutcome, CheckVerdict, Domain, ExportOutcome, ExportRequest, SealedRef,
};
use schemars::JsonSchema;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::ledger::RunPaths;

/// The store kind `oneharness-core` keeps each export's record under. It publishes neither
/// that nor the record's shape, so the tests below export through the linked release and
/// fail where either moves.
const RECORD_KIND: &str = "export";

/// The export kind `onefollowup` screens a draft from a domain under, as its README states:
/// `content` holds the draft's `title`, its `text` and its `fields`.
// llmlint: ignore[contracts_have_one_source_or_a_drift_gate] the filing command is a program the host names at launch, nothing this workspace links or installs, so no check here can read the shape it exports. Entry 195 of `docs/contract-divergences.md` records the shape; a command that exports in another is answered with its own words and no check named, which loses detail and discloses nothing.
const FOLLOW_UP: &str = "follow-up";

/// One check that held an export, and what it reported in closed vocabularies.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "check", rename_all = "kebab-case", deny_unknown_fields)]
pub(crate) enum HeldBy {
    /// The deterministic detector. No kinds means it held the export without
    /// reporting a finding, as when it could not run.
    Deidentify {
        /// Each kind it found, once, in the enumeration's order.
        kinds: Vec<KindCount>,
    },
    /// The export judge.
    ExportJudge {
        /// What it decided.
        decision: JudgeDecision,
        /// The one category it gave.
        category: JudgeCategory,
    },
    /// The host's `sealed_export_command`, which runs before the branch is prepared: no
    /// check was asked.
    SealedExportCommand {
        /// How it ended.
        ending: ExportCommandEnding,
    },
    /// A check the domain declares under any other name.
    #[serde(other)]
    Other,
}

/// How many findings of one kind the detector reported.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct KindCount {
    /// The detector's own name for it.
    pub(crate) kind: DetectorKind,
    /// How many findings carried it.
    pub(crate) count: u64,
}

/// The fixed labels of the `oneanonymizer` detector: its own steps', its `presidio` and
/// `stanford` plugins', and the Presidio entities the first of those asks for. A label a
/// workflow makes up, as a `patterns` step may, is [`Other`](Self::Other).
// llmlint: ignore[contracts_have_one_source_or_a_drift_gate] the set is closed here on purpose: a word may leave a domain only because this crate names it. The detector is a tool a domain's check runs, nothing this workspace links, so no check here can read its labels; one it gains is counted as `other`, which loses detail and discloses nothing.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
#[allow(
    missing_docs,
    reason = "each variant is the detector's own label, which this crate gives no meaning"
)]
pub(crate) enum DetectorKind {
    KnownValue,
    PrivateTerm,
    SpokenDate,
    SpokenPhone,
    SpokenIdentifier,
    SpokenEmail,
    SpelledOut,
    Email,
    Ssn,
    Mrn,
    Phone,
    Date,
    Address,
    Patient,
    Hcw,
    Hospital,
    Vendor,
    Id,
    Person,
    DateTime,
    PhoneNumber,
    EmailAddress,
    UsSsn,
    Location,
    MedicalRecordNumber,
    UsStreetAddress,
    UsDriverLicense,
    UsBankNumber,
    UsPassport,
    UsItin,
    Nrp,
    IpAddress,
    Url,
    CreditCard,
    IbanCode,
    #[serde(rename = "other", other)]
    Other,
}

/// What the export judge decided.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum JudgeDecision {
    /// The content holds a protected value.
    Protected,
    /// It might, and the judge could not rule it out.
    Uncertain,
    /// The check reported no decision, as when its judge never answered.
    Unreported,
    /// It reported a decision outside this enumeration.
    #[serde(other)]
    Other,
}

/// The category of value the export judge gave for its decision.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum JudgeCategory {
    /// A person's name.
    PersonName,
    /// A date tied to a person.
    Date,
    /// A phone number, an email address or another way to reach a person.
    Contact,
    /// A street address or another place tied to a person.
    Location,
    /// A record, member, account or government number.
    Identifier,
    /// A health detail tied to a person.
    HealthDetail,
    /// A term the domain declares private.
    PrivateTerm,
    /// The check reported no category.
    Unreported,
    /// It reported a category outside this enumeration.
    #[serde(other)]
    Other,
}

/// How a `sealed_export_command` that held a branch ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum ExportCommandEnding {
    /// It exited non-zero, or a signal ended it.
    Failed,
    /// It outlived its timeout and was stopped.
    TimedOut,
    /// It could not be started.
    NotStarted,
    /// The host's configuration could not be read, so which command to run is unknown.
    Misconfigured,
}

/// `reported` as a word of `T`: `absent` where the check reported none, and `other` for
/// anything the enumeration does not name.
fn word<T: DeserializeOwned>(reported: Option<&Value>, absent: T, other: T) -> T {
    reported.map_or(absent, |value| {
        serde_json::from_value(value.clone()).unwrap_or(other)
    })
}

/// Every JSON object `stdout` holds on a line of its own.
fn objects(stdout: &str) -> impl DoubleEndedIterator<Item = Value> + '_ {
    stdout
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter(Value::is_object)
}

/// What the check named `name` reported on `stdout`: `oneanonymizer`'s JSON findings, one
/// per line, for `deidentify`; and a line `{"decision", "category"}` for `export-judge`,
/// the last one standing.
fn reported(name: &str, stdout: &str) -> HeldBy {
    match name {
        "deidentify" => {
            let mut counts = BTreeMap::<DetectorKind, u64>::new();
            for finding in objects(stdout) {
                if let Some(label) = finding.get("label") {
                    let kind = word(Some(label), DetectorKind::Other, DetectorKind::Other);
                    *counts.entry(kind).or_default() += 1;
                }
            }
            HeldBy::Deidentify {
                kinds: counts
                    .into_iter()
                    .map(|(kind, count)| KindCount { kind, count })
                    .collect(),
            }
        }
        "export-judge" => {
            let answer = objects(stdout).rfind(|line| line.get("decision").is_some());
            let field = |key: &str| answer.as_ref().and_then(|answer| answer.get(key));
            HeldBy::ExportJudge {
                decision: word(
                    field("decision"),
                    JudgeDecision::Unreported,
                    JudgeDecision::Other,
                ),
                category: word(
                    field("category"),
                    JudgeCategory::Unreported,
                    JudgeCategory::Other,
                ),
            }
        }
        _ => HeldBy::Other,
    }
}

/// The names of the export records `domain`'s store holds now.
pub(super) fn records(domain: &Domain) -> BTreeSet<String> {
    // `oneharness-core` answers an export with no reference to its record and lists none,
    // so the store's directory is read for the name alone.
    std::fs::read_dir(domain.root().join("history").join(RECORD_KIND))
        .map(|entries| {
            entries
                .flatten()
                .filter_map(|entry| entry.file_name().into_string().ok())
                .collect()
        })
        .unwrap_or_default()
}

/// The newest record in `domain`'s store that `is_it` knows by its content, among those written
/// since `before`: another node's export may have written one meanwhile.
fn record_of(
    domain: &Domain,
    before: &BTreeSet<String>,
    is_it: impl Fn(&Value) -> bool,
) -> Option<Value> {
    let store = domain.store().ok()?;
    // Newest first: a record's name is a time-ordered UUID.
    let written = records(domain);
    let mut since = written.iter().rev().filter(|name| !before.contains(*name));
    since.find_map(|name| {
        let reference = format!("{}:{RECORD_KIND}/{name}", domain.name())
            .parse::<SealedRef>()
            .ok()?;
        let bytes = store.get(&reference, super::held::READER).ok()?;
        serde_json::from_slice::<Value>(&bytes).ok().filter(&is_it)
    })
}

/// Which of `checks` held `request`, and what each reported in the record written since
/// `before`. A record that cannot be read leaves each check named with nothing reported.
pub(super) fn held_by(
    domain: &Domain,
    before: &BTreeSet<String>,
    request: &ExportRequest,
    checks: &[CheckVerdict],
) -> Vec<HeldBy> {
    let record = record_of(domain, before, |record| {
        record["kind"] == request.kind.as_str()
            && record["content"] == request.content
            && record["history_ids"] == serde_json::json!(request.history_ids)
    });
    checks
        .iter()
        .enumerate()
        .filter(|(_, check)| check.verdict != CheckOutcome::Pass)
        .map(|(at, check)| {
            let stdout = record
                .as_ref()
                .map(|record| &record["checks"][at])
                .filter(|recorded| recorded["name"] == check.name.as_str())
                .and_then(|recorded| recorded["stdout"].as_str());
            reported(&check.name, stdout.unwrap_or_default())
        })
        .collect()
}

/// Which checks held the follow-up draft of body `text`, whose filing command exported it
/// itself, by the record that export wrote since `before`: `None` where no export of it was
/// held, and no check named where the domain declares none for a draft. The command trims
/// the body, so it is matched trimmed.
pub(super) fn follow_up_held_by(
    domain: &Domain,
    before: &BTreeSet<String>,
    text: &str,
) -> Option<Vec<HeldBy>> {
    let record = record_of(domain, before, |record| {
        record["kind"] == FOLLOW_UP
            && record["content"]["text"]
                .as_str()
                .is_some_and(|exported| exported.trim() == text.trim())
    })
    .filter(|record| record["verdict"] != serde_json::json!(ExportOutcome::Pass))?;
    let held_by = record["checks"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|check| check["verdict"] != serde_json::json!(CheckOutcome::Pass))
        .map(|check| {
            reported(
                check["name"].as_str().unwrap_or_default(),
                check["stdout"].as_str().unwrap_or_default(),
            )
        })
        .collect();
    Some(held_by)
}

/// What a hold's own words are followed by, wherever it is told in text: a new line for each
/// check that held it.
pub(super) fn lines(held_by: &[HeldBy]) -> String {
    held_by.iter().map(|held| format!("\n{held}")).collect()
}

/// A send whose hold the run's journal records as `send-held`. A held branch is none of
/// these: its settlement records it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum HeldSend {
    /// An `onepipeline ask`.
    Question,
    /// Any other surface, a declined ruling among them.
    Proposal,
    /// A reply envelope or a human-item write.
    Reply,
    /// A draft the relay's filing command exported.
    FollowUp,
}

/// Journal that a send of kind `export`, made by `node` where a dispatch made it, was held
/// by `held_by` in the run at `paths`.
///
/// A journal that refuses the record leaves the hold as it stands, said on stderr: the send
/// is held either way.
pub(super) fn journal(
    paths: &RunPaths,
    node: Option<&str>,
    export: HeldSend,
    held_by: Vec<HeldBy>,
) {
    // llmlint: ignore[changed_behavior_has_e2e] a journal that refuses one append and admits the run's others is a host fault no journey can stage, as `skills.rs` says of its own record; the emit itself is driven for every kind in `tests/e2e/sealed_held_by.rs`.
    let written =
        crate::journal::object(&crate::payload::SendHeld { export, held_by }).and_then(|payload| {
            crate::journal::Journal::open(paths).emit(
                crate::event::PipelineKind::SendHeld,
                crate::journal::labels(&paths.run, node),
                payload,
            )
        });
    if let Err(why) = written {
        eprintln!(
            "onepipeline: a sealed send was held, and run '{}''s journal did not record it: {why}",
            paths.run
        );
    }
}

/// The word `value`, a unit of one of the enumerations here, is serialized as.
fn spelled(value: impl Serialize) -> String {
    match serde_json::to_value(value) {
        Ok(Value::String(word)) => word,
        _ => unreachable!("a unit variant serializes as its word"),
    }
}

impl std::fmt::Display for HeldBy {
    /// The line a text-free item, a send's result or a refusal gives it.
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Deidentify { kinds } if kinds.is_empty() => {
                out.write_str("held by: deidentify; kinds: (none reported)")
            }
            Self::Deidentify { kinds } => {
                let kinds: Vec<String> = kinds
                    .iter()
                    .map(|found| format!("{} {}", spelled(found.kind), found.count))
                    .collect();
                write!(out, "held by: deidentify; kinds: {}", kinds.join(", "))
            }
            Self::ExportJudge { decision, category } => write!(
                out,
                "held by: export-judge; decision: {}; category: {}",
                spelled(decision),
                spelled(category)
            ),
            Self::SealedExportCommand { ending } => write!(
                out,
                "held by: {}; ending: {}",
                super::command::KEY.replace('_', "-"),
                spelled(ending)
            ),
            Self::Other => out.write_str("held by: other"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// A word a check reports outside its enumeration is `other`, whatever its shape, and
    /// one it reports nothing for is `unreported`.
    #[test]
    fn a_word_outside_its_enumeration_is_other() {
        for (name, stdout, record) in [
            (
                "deidentify",
                "{\"label\":\"Orlaith Quenby\"}\n{\"label\":[\"SSN\"]}\n{\"label\":\"ssn\"}\n",
                json!({"check": "deidentify", "kinds": [{"kind": "other", "count": 3}]}),
            ),
            (
                "deidentify",
                "deidentify: Orlaith Quenby\n{\"summary\":{\"findings\":0}}\n",
                json!({"check": "deidentify", "kinds": []}),
            ),
            (
                "export-judge",
                "{\"decision\":\"it names Orlaith Quenby\",\"category\":7}\n",
                json!({"check": "export-judge", "decision": "other", "category": "other"}),
            ),
            (
                "export-judge",
                "it names Orlaith Quenby\n",
                json!({"check": "export-judge", "decision": "unreported", "category": "unreported"}),
            ),
            (
                "Orlaith Quenby",
                "{\"label\":\"SSN\"}\n",
                json!({"check": "other"}),
            ),
        ] {
            let held = reported(name, stdout);
            let written = serde_json::to_value(&held).unwrap();
            assert_eq!(written, record);
            assert_eq!(serde_json::from_value::<HeldBy>(written).unwrap(), held);
            assert!(!held.to_string().contains("Orlaith"), "{held}");
        }
    }

    /// A hold is read from its own export's record in the real store, though another export
    /// wrote a newer one meanwhile; with no record of it, its check is named with nothing
    /// reported.
    #[cfg(unix)]
    #[test]
    fn a_hold_is_read_from_its_own_export_record_or_reports_nothing() {
        let root = std::env::temp_dir().join(format!("onepipeline-hold-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        // The check reports the label its export's content asks it to.
        let config = format!(
            "[domains.vault]\nroot = {:?}\nkey = {{ file = {:?} }}\nbilling = \"api-key\"\n\n\
             [[domains.vault.export.branch]]\nname = \"deidentify\"\n\
             command = [\"sh\", \"-c\", \"grep -q SSN && echo '{{\\\"label\\\":\\\"SSN\\\"}}' \
             || echo '{{\\\"label\\\":\\\"MRN\\\"}}'; exit 1\"]\n",
            root.join("vault"),
            root.join("vault.key"),
        );
        let mut config = oneharness_core::domain::config::parse(&config).unwrap();
        config.domain = Some("vault".to_owned());
        let domain = Domain::from_config(&config).unwrap().unwrap();
        domain.init().unwrap();
        let request = |text: &str| ExportRequest {
            kind: "branch".to_owned(),
            content: json!({"diff": text}),
            history_ids: Vec::new(),
        };
        let found = |kinds: Value| json!([{"check": "deidentify", "kinds": kinds}]);
        let read = |before: &BTreeSet<String>, request: &ExportRequest, checks: &[CheckVerdict]| {
            serde_json::to_value(held_by(&domain, before, request, checks)).unwrap()
        };

        let before = records(&domain);
        let checks = domain.export(request("SSN")).unwrap().checks;
        domain.export(request("another node's")).unwrap();
        assert_eq!(
            read(&before, &request("SSN"), &checks),
            found(json!([{"kind": "SSN", "count": 1}]))
        );
        assert_eq!(
            read(&records(&domain), &request("SSN"), &checks),
            found(json!([]))
        );
        std::fs::remove_dir_all(&root).unwrap();
    }
}
