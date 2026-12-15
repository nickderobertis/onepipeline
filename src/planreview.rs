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
use onetaskgraph_plugin_api::{MetadataRecord, StatusCategory};
use serde::Serialize;

use crate::cli::PlanReviewArgs;
use crate::error::{Error, Result, EXIT_QUEUED, EXIT_REFUSED, EXIT_SUCCESS};
use crate::filter::{LaunchConfig, PlanEditHook};
use crate::planedit::{Context, Judged, RecordKind, Review, Reviewed};
use crate::taskgraph::{Attesting, QualifiedId, Store};

/// What became of one record, with the reasons that outcome carries.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Outcome {
    /// The hook passed it, and its attestation was recorded.
    Attested,
    /// The hook refused it: the line it is shown by, and the hook's stderr.
    Refused { summary: String, full: String },
    /// The hook could not judge it, and why.
    Unjudged { why: String },
    /// It needed review and was not offered, because an earlier record was refused or
    /// unjudged.
    NotOffered { why: &'static str },
}

impl Outcome {
    /// The word `--json` names it by.
    fn word(&self) -> &'static str {
        match self {
            Self::Attested => "attested",
            Self::Refused { .. } => "refused",
            Self::Unjudged { .. } => "unjudged",
            Self::NotOffered { .. } => "not-offered",
        }
    }

    /// The line it is shown by, where it has one.
    fn summary(&self) -> Option<&str> {
        match self {
            Self::Attested => None,
            Self::Refused { summary, .. } => Some(summary),
            Self::Unjudged { .. } => Some(UNJUDGED),
            Self::NotOffered { why } => Some(why),
        }
    }

    /// The whole of what the hook said, where it said anything.
    fn full_reason(&self) -> Option<&str> {
        match self {
            Self::Refused { full, .. } => Some(full),
            Self::Unjudged { why } => Some(why),
            Self::Attested | Self::NotOffered { .. } => None,
        }
    }
}

/// One record's line of the report.
#[derive(Debug, Clone)]
struct Reported {
    id: QualifiedId,
    record: RecordKind,
    outcome: Outcome,
}

/// Written flat, as the contract states one record: `id`, `record`, `outcome`, and `summary`
/// and `full_reason`, `null` where the outcome has none.
impl Serialize for Reported {
    fn serialize<S: serde::Serializer>(
        &self,
        serializer: S,
    ) -> std::result::Result<S::Ok, S::Error> {
        use serde::ser::SerializeStruct;
        let mut record = serializer.serialize_struct("Reported", 5)?;
        record.serialize_field("id", &self.id)?;
        record.serialize_field("record", &self.record)?;
        record.serialize_field("outcome", self.outcome.word())?;
        record.serialize_field("summary", &self.outcome.summary())?;
        record.serialize_field("full_reason", &self.outcome.full_reason())?;
        record.end()
    }
}

/// The whole report, as `--json` prints it.
#[derive(Debug, Serialize)]
struct Report<'a> {
    project: &'a QualifiedId,
    kind: &'a str,
    bar: &'a str,
    records: &'a [Reported],
    already_valid: usize,
    accepted: bool,
}

/// What an unjudged record's summary says.
const UNJUDGED: &str = "the plan-edit hook could not judge it";

/// Why the project, or an output, was left unoffered after a refused task.
const AFTER_A_REFUSAL: &str = "a task of the plan was refused";

/// Why the project, or an output, was left unoffered after an unjudged record.
const AFTER_UNJUDGED: &str = "a record of the plan was not judged";

/// Why an output was left unoffered after the project was refused.
const AFTER_THE_PROJECT_REFUSED: &str = "the plan's project was refused";

/// The outputs a review offers after the project: each registered output of the plan as one
/// listing read it, and the bar each is recorded and checked under — `--bar` bound to the plan's
/// digest as the review read it.
struct Outputs {
    listed: Vec<crate::planoutputs::Output>,
    bar: AttestationLabel,
}

impl Outputs {
    /// The outputs of `project` the host root registers: none with `--without-outputs`, or where
    /// the root — ONEPIPELINE_TEMPLATE_ROOT, else the launch config's `template_root` — registers
    /// no plan-output name, and the store is then not asked for the project's documents.
    fn of(
        args: &PlanReviewArgs,
        dir: &Path,
        store: &Store,
        project: &QualifiedId,
        read: &crate::taskgraph::Read,
    ) -> Result<Option<Self>> {
        if args.without_outputs {
            return Ok(None);
        }
        let configured = match &args.launch_config {
            Some(path) => LaunchConfig::load(path)?.template_root,
            None => None,
        };
        let root = crate::templates::resolve_root(None, configured.as_deref(), dir, dir)?;
        let registry = crate::templates::Registry::load(root.as_deref())?;
        if !registry.registers_plan_outputs() {
            return Ok(None);
        }
        let listed =
            crate::planoutputs::outputs_of(&registry, store.plan_documents(project, read)?);
        let digest = crate::planoutputs::plan_digest(read);
        let bar = AttestationLabel::new(
            "--bar",
            crate::planoutputs::bound_bar(args.bar.as_str(), &digest),
        )
        .map_err(|error| {
            Error::Invalid(format!(
                "plan review: an output's review is recorded under `--bar` bound to the plan's \
                 digest, and that bar is no attestation's: {error}"
            ))
        })?;
        Ok(Some(Self { listed, bar }))
    }
}

/// Review one plan's open records, and report.
///
/// # Errors
///
/// A kind or label that is no attestation's, a plan that could not be read, no hook declared,
/// a registration the host root holds that this build refuses, a project whose documents could
/// not be listed, and a store that could not answer an attestation check — each exits 2.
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
    let outputs = Outputs::of(args, &dir, &store, &project, &read)?;
    let attesting = Attesting::of(&store, kind.clone(), bar.clone())?;
    let context = Context::of(&read, &project);
    let owned = crate::writeback::writeback_keys();
    let excludes: Vec<String> = owned
        .task
        .iter()
        .chain(&owned.project)
        .cloned()
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect();
    let mut tally = Tally {
        json: args.json,
        ..Tally::default()
    };
    let mut already_valid = 0;
    // The open tasks, as the load holds them and in the order the store listed them: each
    // whose status category is neither done nor cancelled — the set `onetaskgraph project
    // attestation check --tasks --not-status done --not-status cancelled` lists — checked by
    // the same engine check, so the record offered is the one the context shows.
    let open = read.plan.tasks.iter().filter_map(|node| {
        let held = read.tasks.get(&node.id)?;
        (!matches!(
            held.item.status.category,
            StatusCategory::Done | StatusCategory::Cancelled
        ))
        .then_some((node, held))
    });
    let offering = Offering {
        hook: &hook,
        dir: &dir,
        context: &context,
        attesting: &attesting,
        by: &by,
        excludes: &excludes,
    };
    for (node, held) in open {
        let id = QualifiedId::from(&held.id);
        match attesting.task_valid(&id) {
            Err(error) => {
                tally.failed = Some(error);
                break;
            }
            Ok(true) => {
                already_valid += 1;
                continue;
            }
            Ok(false) if tally.stopped() => continue,
            Ok(false) => {}
        }
        tally.settle(offering.offer(
            &bar,
            Review {
                plan: &project,
                record: Reviewed::Task { id, node },
                title: held.item.title.clone(),
                body: held.item.content.clone().unwrap_or_default(),
            },
        ));
    }
    let templates = outputs
        .as_ref()
        .map(|outputs| crate::planoutputs::output_templates(&outputs.listed))
        .unwrap_or_default();
    let checked = if tally.failed.is_none() && !templates.is_empty() {
        match attesting.project_checks(&project, &templates) {
            Ok(checked) => Some(checked),
            Err(error) => {
                tally.failed = Some(error);
                None
            }
        }
    } else {
        None
    };
    // The batch checks content under no bar: the project uses the plain bar while
    // outputs use the bar bound to this plan, so each held record is compared here.
    let valid = |id: &QualifiedId, record, bar: &AttestationLabel| {
        checked
            .as_ref()
            .and_then(|batch| {
                batch
                    .entries
                    .iter()
                    .find(|entry| entry.id == id.global() && entry.record == record)
            })
            .is_some_and(|entry| {
                entry.state == onetaskgraph_core::attestation::AttestationState::Valid
                    && entry
                        .attestation
                        .as_ref()
                        .is_some_and(|held| &held.bar == bar)
            })
    };
    let mut project_refused = false;
    if tally.failed.is_none() {
        let project_valid = if checked.is_some() {
            Ok(valid(
                &project,
                onetaskgraph_core::attestation::AttestationRecord::Project,
                &bar,
            ))
        } else {
            attesting.project_valid(&project)
        };
        match project_valid {
            Err(error) => tally.failed = Some(error),
            Ok(true) => already_valid += 1,
            Ok(false) if tally.unjudged => {
                tally.settle(Ok(not_offered(
                    &project,
                    RecordKind::Project,
                    AFTER_UNJUDGED,
                )));
            }
            Ok(false) if tally.refused => {
                tally.settle(Ok(not_offered(
                    &project,
                    RecordKind::Project,
                    AFTER_A_REFUSAL,
                )));
            }
            Ok(false) => {
                tally.settle(offering.offer(
                    &bar,
                    Review {
                        plan: &project,
                        record: Reviewed::Project {
                            id: project.clone(),
                        },
                        title: read.project_title.clone(),
                        body: read.project_content.clone(),
                    },
                ));
                project_refused = tally.refused;
            }
        }
    }
    // Each output after the project, in id order, held to `--bar` bound to the plan as this
    // review read it: offered only once every task and the project stood, and otherwise said to
    // be left unoffered for the reason the project carries.
    let held_back = |tally: &Tally| {
        if tally.unjudged {
            Some(AFTER_UNJUDGED)
        } else if project_refused {
            Some(AFTER_THE_PROJECT_REFUSED)
        } else if tally.refused {
            Some(AFTER_A_REFUSAL)
        } else {
            None
        }
    };
    let before_outputs = held_back(&tally);
    if let Some(outputs) = &outputs {
        for output in &outputs.listed {
            if tally.failed.is_some() {
                break;
            }
            // The store's own check under the bound bar, an approval comment included.
            if valid(
                &output.id,
                onetaskgraph_core::attestation::AttestationRecord::Document,
                &outputs.bar,
            ) {
                already_valid += 1;
                continue;
            }
            // An output unjudged leaves every later one unoffered, as the project would be.
            if let Some(why) = before_outputs.or_else(|| tally.unjudged.then_some(AFTER_UNJUDGED)) {
                tally.settle(Ok(not_offered(&output.id, RecordKind::Document, why)));
                continue;
            }
            tally.settle(offering.offer(
                &outputs.bar,
                Review {
                    plan: &project,
                    record: Reviewed::Document {
                        id: output.id.clone(),
                    },
                    title: output.document.title.clone(),
                    body: output.document.content.clone().unwrap_or_default(),
                },
            ));
        }
    }
    let Tally {
        reported,
        refused,
        unjudged,
        failed,
        ..
    } = tally;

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
                project: &project,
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
            .filter(|entry| !matches!(entry.outcome, Outcome::NotOffered { .. }))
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

/// What a review has met so far: each record's outcome in order, whether any was refused or
/// unjudged, and a pass whose attestation could not be recorded.
#[derive(Default)]
struct Tally {
    /// Whether the report is printed whole at the end rather than a line per record.
    json: bool,
    reported: Vec<Reported>,
    refused: bool,
    unjudged: bool,
    failed: Option<Error>,
}

impl Tally {
    /// Whether nothing more is offered: a record was unjudged, or a pass not recorded.
    fn stopped(&self) -> bool {
        self.unjudged || self.failed.is_some()
    }

    /// Keep one record's outcome — saying it now, without `--json` — or the failure that
    /// stops the review.
    fn settle(&mut self, entry: Result<Reported>) {
        match entry {
            Ok(entry) => {
                self.refused |= matches!(entry.outcome, Outcome::Refused { .. });
                self.unjudged |= matches!(entry.outcome, Outcome::Unjudged { .. });
                if !self.json {
                    print_line(&entry);
                }
                self.reported.push(entry);
            }
            Err(error) => self.failed = Some(error),
        }
    }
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

/// What every record of one review is offered through: the hook, from the launch directory,
/// beside the plan as loaded, and each pass attested by `by` leaving `excludes` out.
struct Offering<'a> {
    hook: &'a PlanEditHook,
    dir: &'a Path,
    context: &'a Context,
    attesting: &'a Attesting,
    by: &'a AttestationLabel,
    excludes: &'a [String],
}

impl Offering<'_> {
    /// Offer one record and, on a pass, attest it under `bar`. `Err` is a pass whose attestation
    /// could not be recorded.
    fn offer(&self, bar: &AttestationLabel, review: Review<'_>) -> Result<Reported> {
        let record = review.record.record();
        let entry = |outcome| Reported {
            id: record.id.clone(),
            record: record.kind,
            outcome,
        };
        Ok(
            match crate::planedit::review(self.hook, self.dir, review, self.context) {
                Judged::Passed => {
                    let stored = match record.kind {
                        RecordKind::Task => MetadataRecord::Task,
                        RecordKind::Project => MetadataRecord::Project,
                        RecordKind::Document => MetadataRecord::Document,
                    };
                    self.attesting
                        .attest(stored, &record.id, self.by, bar, self.excludes)
                        .map_err(|error| Error::Sibling {
                            tool: "onetaskgraph",
                            message: format!(
                                "the plan-edit hook passed {}, and its attestation could not be \
                                 recorded, so nothing more was offered: {error}",
                                record.id
                            ),
                        })?;
                    entry(Outcome::Attested)
                }
                Judged::Refused { summary, full } => entry(Outcome::Refused { summary, full }),
                Judged::Unjudged(why) => entry(Outcome::Unjudged { why }),
            },
        )
    }
}

/// A record — the project or an output — left unoffered for `why`.
fn not_offered(id: &QualifiedId, record: RecordKind, why: &'static str) -> Reported {
    Reported {
        id: id.clone(),
        record,
        outcome: Outcome::NotOffered { why },
    }
}

/// One record's line on stdout, and a refusal's full reason on stderr under it.
fn print_line(entry: &Reported) {
    let id = &entry.id;
    let mut out = std::io::stdout().lock();
    let _ = match &entry.outcome {
        Outcome::Attested => writeln!(out, "attested {id}"),
        Outcome::Refused { summary, .. } => writeln!(out, "refused {id}: {summary}"),
        Outcome::Unjudged { why } => writeln!(out, "unjudged {id}: {UNJUDGED} ({why})"),
        Outcome::NotOffered { why } => writeln!(out, "not offered {id}: {why}"),
    };
    let _ = out.flush();
    drop(out);
    if let Outcome::Refused { full, .. } = &entry.outcome {
        let mut err = std::io::stderr().lock();
        let _ = write!(err, "{full}");
        if !full.ends_with('\n') {
            let _ = writeln!(err);
        }
    }
}
