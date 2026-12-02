//! `onepipeline plan review`: the plan-edit hook driven over every open record of a plan that
//! lacks a valid attestation of a kind under a bar, each pass recorded as that attestation.
//!
//! The same hook a run's live edits are offered to, handed the same document — with
//! `op: "review"`, the record's stored content and the plan as loaded — under the same timeout,
//! streams and reading of its exit. Which records still need review is the linked
//! `onetaskgraph` engine's own attestation check, and each pass is recorded through its own
//! `attest`, leaving out every key the write-back owns: so a record this verb attests is one
//! that check answers `valid`, a run's later write-back never voids it, and one a host attested
//! with the same exclusions is never offered again.

use std::io::Write;
use std::path::Path;

use onetaskgraph_core::attestation::{AttestationKind, AttestationLabel};
use onetaskgraph_plugin_api::MetadataRecord;
use serde::Serialize;

use crate::cli::PlanReviewArgs;
use crate::error::{Error, Result, EXIT_QUEUED, EXIT_REFUSED, EXIT_SUCCESS};
use crate::filter::{LaunchConfig, PlanEditHook};
use crate::planedit::{Context, Judged, Record, RecordKind, Review};
use crate::taskgraph::{Attesting, QualifiedId, Store};

/// What became of one record.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
enum Outcome {
    /// The hook passed it, and its attestation was recorded.
    Attested,
    /// The hook refused it.
    Refused,
    /// The hook could not judge it.
    Unjudged,
    /// It needed review and was not offered, because an earlier record was refused or
    /// unjudged.
    NotOffered,
}

impl Outcome {
    fn word(self) -> &'static str {
        match self {
            Self::Attested => "attested",
            Self::Refused => "refused",
            Self::Unjudged => "unjudged",
            Self::NotOffered => "not offered",
        }
    }
}

/// One record's line of the report.
#[derive(Debug, Clone, Serialize)]
struct Reported {
    id: String,
    record: RecordKind,
    outcome: Outcome,
    summary: Option<String>,
    full_reason: Option<String>,
}

/// The whole report, as `--json` prints it.
#[derive(Debug, Serialize)]
struct Report<'a> {
    project: &'a str,
    kind: &'a str,
    bar: &'a str,
    records: &'a [Reported],
    already_valid: usize,
    accepted: bool,
}

/// What an unjudged record's summary says.
const UNJUDGED: &str = "the plan-edit hook could not judge it";

/// Why the project was left unoffered after a refused task.
const AFTER_A_REFUSAL: &str = "a task of the plan was refused";

/// Why the project was left unoffered after an unjudged record.
const AFTER_UNJUDGED: &str = "a record of the plan was not judged";

/// Review one plan's open records, and report.
///
/// # Errors
///
/// A kind or label that is no attestation's, a plan that could not be read, no hook declared,
/// and a store that could not answer an attestation check — each exits 2.
pub(crate) fn review(args: &PlanReviewArgs) -> Result<i32> {
    let invalid = |error: onetaskgraph_core::attestation::AttestationInputError| {
        Error::Invalid(format!("plan review: {error}"))
    };
    let kind = AttestationKind::new(args.kind.as_str()).map_err(invalid)?;
    let bar = AttestationLabel::new("--bar", args.bar.as_str()).map_err(invalid)?;
    let by = AttestationLabel::new("--by", args.by.as_str()).map_err(invalid)?;
    let dir = std::env::current_dir()
        .map_err(|error| Error::Invalid(format!("cannot read the launch directory: {error}")))?;
    let store = Store::discovered()?;
    let project: QualifiedId = args.project.parse()?;
    let read = store.read_plan(&project).map_err(Error::from)?;
    let hook = hook(args, &dir)?;
    let attesting = Attesting::of(&store, kind, bar)?;
    let context = Context::of(&read, project.as_str());
    let owned = crate::writeback::writeback_keys();
    let excludes: Vec<String> = owned
        .task
        .iter()
        .chain(&owned.project)
        .cloned()
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect();
    let node_of = |id: &QualifiedId| {
        read.stored
            .iter()
            .find(|(_, stored)| stored.qualified == *id)
            .and_then(|(node, _)| read.plan.tasks.iter().find(|held| &held.id == node))
    };

    let mut reported: Vec<Reported> = Vec::new();
    let mut already_valid = 0;
    let mut refused = false;
    let mut unjudged = false;
    let mut failed: Option<Error> = None;
    let say = |entry: &Reported| {
        if !args.json {
            print_line(entry);
        }
    };
    for task in attesting.open_tasks(&project)? {
        if task.valid {
            already_valid += 1;
            continue;
        }
        if unjudged || failed.is_some() {
            continue;
        }
        let node = node_of(&task.id);
        let stored = read
            .tasks
            .values()
            .find(|held| held.id.to_string() == task.id.as_str());
        let entry = offer(
            &hook,
            &dir,
            &context,
            &attesting,
            &by,
            &excludes,
            Review {
                plan: project.as_str(),
                node,
                record: Record {
                    kind: RecordKind::Task,
                    id: task.id.as_str().to_owned(),
                },
                title: stored
                    .map(|held| held.item.title.clone())
                    .unwrap_or_default(),
                body: stored
                    .and_then(|held| held.item.content.clone())
                    .unwrap_or_default(),
            },
        );
        match entry {
            Ok(entry) => {
                refused |= entry.outcome == Outcome::Refused;
                unjudged |= entry.outcome == Outcome::Unjudged;
                say(&entry);
                reported.push(entry);
            }
            Err(error) => failed = Some(error),
        }
    }
    if failed.is_none() {
        if attesting.project_valid(&project)? {
            already_valid += 1;
        } else {
            let entry = match (unjudged, refused) {
                (true, _) => Ok(not_offered(&project, AFTER_UNJUDGED)),
                (false, true) => Ok(not_offered(&project, AFTER_A_REFUSAL)),
                (false, false) => offer(
                    &hook,
                    &dir,
                    &context,
                    &attesting,
                    &by,
                    &excludes,
                    Review {
                        plan: project.as_str(),
                        node: None,
                        record: Record {
                            kind: RecordKind::Project,
                            id: project.as_str().to_owned(),
                        },
                        title: read.project_title.clone(),
                        body: read.project_content.clone(),
                    },
                ),
            };
            match entry {
                Ok(entry) => {
                    refused |= entry.outcome == Outcome::Refused;
                    unjudged |= entry.outcome == Outcome::Unjudged;
                    say(&entry);
                    reported.push(entry);
                }
                Err(error) => failed = Some(error),
            }
        }
    }

    let code = if unjudged || failed.is_some() {
        EXIT_REFUSED
    } else if refused {
        EXIT_QUEUED
    } else {
        EXIT_SUCCESS
    };
    if args.json {
        println!(
            "{}",
            serde_json::to_string(&Report {
                project: project.as_str(),
                kind: &args.kind,
                bar: &args.bar,
                records: &reported,
                already_valid,
                accepted: code == EXIT_SUCCESS,
            })
            .map_err(|error| Error::Invalid(format!("the report does not serialize: {error}")))?
        );
    } else {
        let offered = reported
            .iter()
            .filter(|entry| entry.outcome != Outcome::NotOffered)
            .count();
        println!(
            "reviewed {offered} record{} of {}; {already_valid} already held a valid {} \
             attestation under the bar",
            if offered == 1 { "" } else { "s" },
            project.as_str(),
            args.kind
        );
    }
    if let Some(error) = failed {
        eprintln!("onepipeline: {error}");
    }
    Ok(code)
}

/// The hook that reviews: `--plan-edit-hook`, resolved against `dir` at the default timeout,
/// else the launch config's `plan_edit_hook`, exactly as `start` resolves it.
fn hook(args: &PlanReviewArgs, dir: &Path) -> Result<PlanEditHook> {
    if let Some(path) = &args.plan_edit_hook {
        return PlanEditHook::new(
            vec![dir.join(path).display().to_string()],
            crate::filter::DEFAULT_PLAN_EDIT_HOOK_TIMEOUT_SECONDS,
        );
    }
    let declared = match &args.launch_config {
        Some(path) => LaunchConfig::load(path)?,
        None => LaunchConfig::default(),
    };
    declared.plan_edit_hook.ok_or_else(|| {
        Error::Invalid(
            "plan review: no plan-edit hook is declared — name one with `--plan-edit-hook \
             <PATH>`, or with the `plan_edit_hook` key of the launch config `--launch-config` \
             names"
                .to_owned(),
        )
    })
}

/// Offer one record and, on a pass, attest it. `Err` is a pass whose attestation could not be
/// recorded.
#[allow(clippy::too_many_arguments)]
fn offer(
    hook: &PlanEditHook,
    dir: &Path,
    context: &Context,
    attesting: &Attesting,
    by: &AttestationLabel,
    excludes: &[String],
    review: Review<'_>,
) -> Result<Reported> {
    let record = review.record.clone();
    let id: QualifiedId = record.id.parse()?;
    let entry = |outcome, summary, full_reason| Reported {
        id: record.id.clone(),
        record: record.kind,
        outcome,
        summary,
        full_reason,
    };
    Ok(match crate::planedit::review(hook, dir, review, context) {
        Judged::Passed => {
            let stored = match record.kind {
                RecordKind::Task => MetadataRecord::Task,
                RecordKind::Project => MetadataRecord::Project,
            };
            attesting
                .attest(stored, &id, by, excludes)
                .map_err(|error| Error::Sibling {
                    tool: "onetaskgraph",
                    message: format!(
                        "the plan-edit hook passed {}, and its attestation could not be \
                             recorded, so nothing more was offered: {error}",
                        record.id
                    ),
                })?;
            entry(Outcome::Attested, None, None)
        }
        Judged::Refused { summary, full } => entry(Outcome::Refused, Some(summary), Some(full)),
        Judged::Unjudged(why) => entry(Outcome::Unjudged, Some(UNJUDGED.to_owned()), Some(why)),
    })
}

/// The project, left unoffered for `why`.
fn not_offered(project: &QualifiedId, why: &str) -> Reported {
    Reported {
        id: project.as_str().to_owned(),
        record: RecordKind::Project,
        outcome: Outcome::NotOffered,
        summary: Some(why.to_owned()),
        full_reason: None,
    }
}

/// One record's line on stdout, and a refusal's full reason on stderr under it.
fn print_line(entry: &Reported) {
    let mut out = std::io::stdout().lock();
    let _ = match (entry.outcome, &entry.summary, &entry.full_reason) {
        (Outcome::Attested, _, _) => writeln!(out, "attested {}", entry.id),
        (Outcome::Unjudged, Some(summary), Some(why)) => {
            writeln!(out, "unjudged {}: {summary} ({why})", entry.id)
        }
        (outcome, Some(summary), _) => writeln!(out, "{} {}: {summary}", outcome.word(), entry.id),
        (outcome, None, _) => writeln!(out, "{} {}", outcome.word(), entry.id),
    };
    let _ = out.flush();
    drop(out);
    if let (Outcome::Refused, Some(full)) = (entry.outcome, &entry.full_reason) {
        let mut err = std::io::stderr().lock();
        let _ = write!(err, "{full}");
        if !full.ends_with('\n') {
            let _ = writeln!(err);
        }
    }
}
