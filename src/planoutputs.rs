//! A plan's outputs beyond its tasks: the documents the linked `onetaskgraph` files under the
//! plan's project that were rendered from a name the host registers as a plan output.
//!
//! Nothing stores a list of them. A document is an output because its own
//! `onetaskgraph.template` provenance records `onepipeline:<name>` for a registered name carrying
//! `plan_output: true`, so the registration and the store answer it together, and this module
//! never learns what a design document or a spike report is.
//!
//! An output's review is bound to the plan it was judged against: `plan review` records it under
//! `<bar>@plan:<plan digest>`, the digest of every task's and the project's authored content, so a
//! change to any of them leaves the review standing as `plan-changed`, and a write-back, a copy,
//! a status move or another record's attestation leaves it valid. Each state is the one the
//! store's own document attestation check answers, so an approval a hosted document holds only
//! as a comment is read as `onetaskgraph document attestation check` reads it: one batch across
//! outputs and kinds, the kinds being those its metadata records and those the caller names. A
//! kind held only in comments that no caller names is not seen: the store offers no read of every
//! attestation on a document (`docs/contract-divergences.md`, entry 187).

use std::collections::BTreeMap;

use onetaskgraph_core::attestation::{
    canonical::canonical_markdown, records, Attestation, AttestationCheck, AttestationKind,
    AttestationState, VoidReason,
};
use onetaskgraph_core::template::Sha256Digest;
use onetaskgraph_core::Qualified;
use onetaskgraph_plugin_api::{Document, Location, MetadataKey, StatusCategory};
use serde_json::{json, Map, Value};

use crate::error::{Error, Result};
use crate::taskgraph::{Checking, QualifiedId, Read, Store};
use crate::templates::{
    PlanOutput, PlanOutputAttestation, PlanOutputState, PlanOutputVoidReason, PlanOutputs,
    Registered, Registry, TemplateOptions,
};

/// What joins a review bar to the plan digest it was judged against.
const PLAN_BINDING: &str = "@plan:";

/// One stored document that is an output of its plan, and the name it was rendered from.
pub(crate) struct Output {
    pub(crate) id: QualifiedId,
    pub(crate) document: Document,
    pub(crate) registered: Registered,
}

/// The outputs of `project` among `documents`, by ascending qualified id: each whose
/// provenance names a registered plan-output name.
pub(crate) fn outputs_of(registry: &Registry, documents: Vec<Qualified<Document>>) -> Vec<Output> {
    let mut outputs: Vec<Output> = documents
        .into_iter()
        .filter_map(|held| {
            let reference = held
                .item
                .metadata
                .get(MetadataKey::TEMPLATE_KEY)?
                .get("template")?
                .as_str()?;
            let registered = registry.plan_output(reference)?.clone();
            Some(Output {
                id: QualifiedId::from(&held.id),
                document: held.item,
                registered,
            })
        })
        .collect();
    outputs.sort_by(|a, b| a.id.as_str().cmp(b.id.as_str()));
    outputs
}

/// Distinct registered template names, so a batch never checks unrelated documents.
pub(crate) fn output_templates(outputs: &[Output]) -> Vec<String> {
    outputs
        .iter()
        .map(|output| output.registered.name.clone())
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect()
}

/// The digest of the plan as `read` holds it, `sha256:<hex>`: every task but a cancelled one, and
/// the project — each record's title, body, template answers, repositories, dependencies and
/// caller-owned metadata, leaving out its status, every attestation and each key `plan
/// writeback-keys` names — each task named by its `onepipeline.id` and each dependency by the
/// depended-on task's, in ascending `onepipeline.id` order. Nothing a copy rewrites is read, so a
/// copy of the plan on another board answers the digest its authoring copy did. Bodies use the
/// same canonical Markdown as task and project attestations, so tracker presentation rewrites
/// leave the binding intact.
pub(crate) fn plan_digest(read: &Read) -> Sha256Digest {
    let owned = crate::writeback::writeback_keys();
    let authored = |metadata: &BTreeMap<String, Value>| -> Map<String, Value> {
        metadata
            .iter()
            .filter(|(key, _)| MetadataKey::new(key.as_str()).is_ok())
            .filter(|(key, _)| {
                !owned.task.contains(key.as_str()) && !owned.project.contains(key.as_str())
            })
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect()
    };
    let answers = |metadata: &BTreeMap<String, Value>| {
        metadata
            .get(MetadataKey::TEMPLATE_KEY)
            .and_then(|entry| entry.get("answers_digest"))
            .cloned()
            .unwrap_or(Value::Null)
    };
    let repositories = |held: &[onetaskgraph_plugin_api::Repository]| -> Vec<String> {
        let mut named: Vec<String> = held
            .iter()
            .map(|repository| repository.as_str().to_owned())
            .collect();
        named.sort_unstable();
        named
    };
    let kept: BTreeMap<&str, &Qualified<onetaskgraph_plugin_api::Task>> = read
        .plan
        .tasks
        .iter()
        .filter_map(|node| {
            let task = read.tasks.get(&node.id)?;
            (task.item.status.category != StatusCategory::Cancelled)
                .then_some((node.id.as_str(), task))
        })
        .collect();
    let tasks: BTreeMap<&str, Value> = read
        .plan
        .tasks
        .iter()
        .filter_map(|node| {
            let task = kept.get(node.id.as_str())?;
            let mut depends_on: Vec<&str> = node
                .deps
                .iter()
                .map(String::as_str)
                .filter(|dep| kept.contains_key(dep))
                .collect();
            depends_on.sort_unstable();
            depends_on.dedup();
            // As the write-back writes it: a blank title is projected as the node's id.
            let title = match task.item.title.trim() {
                "" => node.id.as_str(),
                _ => task.item.title.as_str(),
            };
            Some((
                node.id.as_str(),
                json!({
                    "id": node.id,
                    "title": title,
                    "content": task.item.content.as_deref().map_or(Value::Null, canonical_markdown),
                    "answers_digest": answers(&task.item.metadata),
                    "repositories": repositories(&task.item.repositories),
                    "metadata": authored(&task.item.metadata),
                    "depends_on": depends_on,
                }),
            ))
        })
        .collect();
    let plan = json!({
        "project": {
            "title": read.project_title,
            "content": canonical_markdown(&read.project_content),
            "answers_digest": answers(&read.project_metadata),
            "repositories": repositories(&read.project_repositories),
            "metadata": authored(&read.project_metadata),
        },
        "tasks": tasks.into_values().collect::<Vec<_>>(),
    });
    Sha256Digest::of(canonical(&plan).as_bytes())
}

/// `value` as canonical JSON: keys sorted at every depth, no insignificant whitespace — this
/// build keeps JSON objects in insertion order, so the order is imposed here.
fn canonical(value: &Value) -> String {
    match value {
        Value::Object(entries) => {
            let sorted: BTreeMap<&String, &Value> = entries.iter().collect();
            let inner: Vec<String> = sorted
                .into_iter()
                .map(|(key, entry)| format!("{}:{}", Value::String(key.clone()), canonical(entry)))
                .collect();
            format!("{{{}}}", inner.join(","))
        }
        Value::Array(entries) => {
            let inner: Vec<String> = entries.iter().map(canonical).collect();
            format!("[{}]", inner.join(","))
        }
        scalar => scalar.to_string(),
    }
}

/// The bar an output's review is recorded and checked under: the review's `bar` bound to the
/// plan digest `plan`.
pub(crate) fn bound_bar(bar: &str, plan: &Sha256Digest) -> String {
    format!("{bar}{PLAN_BINDING}{}", plan.as_str())
}

/// The review bar and plan digest a recorded bar binds, where it binds one.
fn binding(recorded: &str) -> Option<(&str, &str)> {
    let (bar, plan) = recorded.rsplit_once(PLAN_BINDING)?;
    Sha256Digest::parse(plan).ok().map(|_| (bar, plan))
}

/// Whether `checked`, the store's own check of a record under no bar, holds for the plan: as that
/// check answers it, except that a review bound to another plan digest than `plan` is
/// `plan-changed` whatever the check answers — and, where `asked` names a bar, held to it:
/// `bar-moved` when the record's bar is another. A review `plan review` recorded is held to the
/// bar bound to `plan`, so it is `plan-changed` when only the plan digest differs; a record
/// binding no plan — a host's own approval — is held to the bar as it was recorded, so one
/// listing can hold a review and an approval to the same bar.
pub(crate) fn standing(
    record: &Attestation,
    checked: (AttestationState, Option<VoidReason>),
    plan: Option<&Sha256Digest>,
    asked: Option<&str>,
) -> (PlanOutputState, Option<PlanOutputVoidReason>) {
    let void = |reason| (PlanOutputState::Void, Some(reason));
    let bound = binding(record.bar.as_str());
    if let Some(bar) = asked {
        let recorded = bound.map_or(record.bar.as_str(), |(recorded, _)| recorded);
        if recorded != bar {
            return void(PlanOutputVoidReason::BarMoved);
        }
    }
    if let (Some((_, judged)), Some(plan)) = (bound, plan) {
        if judged != plan.as_str() {
            return void(PlanOutputVoidReason::PlanChanged);
        }
    }
    match checked {
        (AttestationState::Valid, _) => (PlanOutputState::Valid, None),
        (_, Some(VoidReason::BarMoved)) => void(PlanOutputVoidReason::BarMoved),
        (_, Some(VoidReason::ImagesUnbound)) => void(PlanOutputVoidReason::ImagesUnbound),
        (_, Some(VoidReason::ContentMoved) | None) => void(PlanOutputVoidReason::ContentMoved),
    }
}

/// The kinds checked on `document`: each its metadata records an attestation under, and each of
/// `asked`, once, in kind order. A kind the metadata files a record under that no attestation can
/// carry is not one.
fn kinds_of(document: &Document, asked: &[AttestationKind]) -> Vec<AttestationKind> {
    let mut kinds: std::collections::BTreeSet<AttestationKind> = records(&document.metadata)
        .into_keys()
        .filter_map(|kind| AttestationKind::new(kind).ok())
        .collect();
    kinds.extend(asked.iter().cloned());
    kinds.into_iter().collect()
}

/// `plan outputs`: every output of `project` with each attestation's state, the `kind` record
/// held to the review bar `bar` bound to the plan's current digest where `asked` names them.
///
/// # Errors
///
/// A registration the host root holds that this build refuses, a project id that is not
/// qualified, a kind or bar no attestation can carry, a project the store cannot read, and a
/// plan-output name whose template no layer supplies.
pub(crate) fn list(
    project: &str,
    options: &TemplateOptions,
    asked: Option<(&[&str], &str)>,
) -> Result<PlanOutputs> {
    let invalid = |error: onetaskgraph_core::attestation::AttestationInputError| {
        Error::Invalid(format!("plan outputs: {error}"))
    };
    let (kinds, bar) = match asked {
        Some(([], _)) => {
            return Err(Error::Invalid(
                "plan outputs: a review bar is held to at least one kind; name it with --kind"
                    .to_owned(),
            ))
        }
        Some((kinds, bar)) => {
            let kinds = kinds
                .iter()
                .map(|kind| AttestationKind::new(*kind).map_err(invalid))
                .collect::<Result<Vec<_>>>()?;
            onetaskgraph_core::attestation::AttestationLabel::new("--bar", bar).map_err(invalid)?;
            (kinds, Some(bar))
        }
        None => (Vec::new(), None),
    };
    let registry = Registry::load(options.template_root.as_deref())?;
    let project: QualifiedId = project.parse()?;
    // A host registering no output has none to list, and the store is not asked.
    if !registry.registers_plan_outputs() {
        return Ok(PlanOutputs {
            project: project.as_str().to_owned(),
            outputs: Vec::new(),
        });
    }
    let store = Store::discovered()?;
    let (held, documents) = store.documents(&project)?;
    let outputs = outputs_of(&registry, documents);
    let batch_kinds: std::collections::BTreeSet<_> = outputs
        .iter()
        .flat_map(|output| kinds_of(&output.document, &kinds))
        .collect();
    let recorded: Vec<Vec<(Attestation, AttestationCheck)>> = if batch_kinds.is_empty() {
        vec![Vec::new(); outputs.len()]
    } else {
        let checked = Checking::of(&store)?.project(
            &project,
            &batch_kinds.into_iter().collect::<Vec<_>>(),
            &output_templates(&outputs),
        )?;
        outputs
            .iter()
            .map(|output| {
                let selected = kinds_of(&output.document, &kinds);
                checked
                    .entries
                    .iter()
                    .filter(|entry| {
                        entry.record == onetaskgraph_core::attestation::AttestationRecord::Document
                            && entry.id == output.id.global()
                            && selected.contains(&entry.kind)
                    })
                    .filter_map(|entry| {
                        entry.attestation.clone().map(|record| {
                            (
                                record,
                                AttestationCheck {
                                    kind: entry.kind.clone(),
                                    state: entry.state,
                                    reason: entry.reason,
                                    record: entry.attestation.clone(),
                                },
                            )
                        })
                    })
                    .collect()
            })
            .collect()
    };
    // The plan is read only when a state turns on its digest: a review bar asked about, or a
    // review some output records.
    let bound = bar.is_some()
        || recorded
            .iter()
            .flatten()
            .any(|(record, _)| binding(record.bar.as_str()).is_some());
    let plan = if bound {
        Some(plan_digest(
            &store.listed_plan(&project, held).map_err(Error::from)?,
        ))
    } else {
        None
    };
    let checkout = crate::templates::verb_checkout(options)?;
    let mut digests: BTreeMap<String, String> = BTreeMap::new();
    let mut listed = Vec::with_capacity(outputs.len());
    for (output, recorded) in outputs.into_iter().zip(recorded) {
        let name = output.registered.name.clone();
        let template_digest = match digests.get(&name) {
            Some(digest) => digest.clone(),
            None => {
                let resolved = crate::templates::resolve(
                    &registry,
                    &name,
                    crate::templates::Search {
                        explicit: None,
                        repo: Some(&checkout),
                        root: options.template_root.as_deref(),
                    },
                )?;
                digests.insert(name.clone(), resolved.stated.digest.clone());
                resolved.stated.digest
            }
        };
        let attestations = recorded
            .into_iter()
            .map(|(record, check)| {
                let held_to = bar.filter(|_| kinds.contains(&record.kind));
                let (state, reason) =
                    standing(&record, (check.state, check.reason), plan.as_ref(), held_to);
                PlanOutputAttestation {
                    kind: record.kind.as_str().to_owned(),
                    by: record.by.as_str().to_owned(),
                    at: record.to_value()["at"]
                        .as_str()
                        .unwrap_or_default()
                        .to_owned(),
                    state,
                    reason,
                }
            })
            .collect();
        let (url, path) = location(&output.document);
        listed.push(PlanOutput {
            id: output.id.as_str().to_owned(),
            title: output.document.title,
            template: name,
            description: output.registered.description,
            template_digest,
            url,
            path,
            attestations,
        });
    }
    Ok(PlanOutputs {
        project: project.as_str().to_owned(),
        outputs: listed,
    })
}

/// Where the store keeps `document`: the address it gives, and the file it is kept in.
fn location(document: &Document) -> (Option<String>, Option<String>) {
    match &document.location {
        Some(Location::Path(path)) => (document.url.clone(), Some(path.clone())),
        Some(Location::Url(url)) => (document.url.clone().or_else(|| Some(url.clone())), None),
        None => (document.url.clone(), None),
    }
}

/// What `plan outputs` prints without `--json`: one line per output, `<id>  [<template>]
/// <title>`, and under it one indented line per attestation, `  <kind>: <state>`, with ` (<reason>)`
/// when void.
pub(crate) fn render(outputs: &PlanOutputs) -> String {
    let mut lines = Vec::new();
    for output in &outputs.outputs {
        lines.push(format!(
            "{}  [{}]  {}",
            output.id, output.template, output.title
        ));
        for attestation in &output.attestations {
            let mut line = format!("  {}: {}", attestation.kind, attestation.state.as_str());
            if let Some(reason) = attestation.reason {
                line.push_str(&format!(" ({})", reason.as_str()));
            }
            lines.push(line);
        }
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A document titled `title` holding `body`, kept where `location` says, with `metadata`.
    fn document(body: &str, location: Option<Location>, metadata: Value) -> Document {
        let mut document: Document = serde_json::from_value(json!({
            "id": "d1", "title": "The design", "content": body, "project": "p1", "labels": [],
            "url": null, "created_at": null, "updated_at": null,
            "metadata": metadata,
        }))
        .expect("a document");
        document.location = location;
        document
    }

    fn plan(byte: char) -> Sha256Digest {
        Sha256Digest::parse(format!("sha256:{}", byte.to_string().repeat(64))).expect("a digest")
    }

    /// A record of `kind` recorded under `bar`.
    fn record(kind: &str, bar: &str) -> Attestation {
        serde_json::from_value(json!({
            "kind": kind, "by": "a-reviewer", "at": "2026-12-01T00:00:00Z",
            "content_digest": format!("sha256:{}", "c".repeat(64)), "bar": bar,
        }))
        .expect("a record")
    }

    #[test]
    fn a_bound_bar_binds_its_review_bar_to_the_last_plan_digest() {
        let digest = plan('a');
        let bound = bound_bar("sha256:the-bar", &digest);
        assert_eq!(binding(&bound), Some(("sha256:the-bar", digest.as_str())));
        let nested = bound_bar(&bound, &plan('b'));
        assert_eq!(binding(&nested), Some((bound.as_str(), plan('b').as_str())));
        assert_eq!(
            binding("sha256:the-bar"),
            None,
            "an unbound bar binds nothing"
        );
        assert_eq!(binding("sha256:the-bar@plan:not-a-digest"), None);
    }

    #[test]
    fn a_bar_moved_wins_over_a_plan_changed_which_wins_over_the_store_s_own_check() {
        let bound = record("plan-review", &bound_bar("sha256:the-bar", &plan('a')));
        let (a, b) = (plan('a'), plan('b'));
        let valid = (AttestationState::Valid, None);
        let moved = (AttestationState::Void, Some(VoidReason::ContentMoved));
        let void = |reason| (PlanOutputState::Void, Some(reason));
        assert_eq!(
            standing(&bound, valid, Some(&a), Some("sha256:the-bar")),
            (PlanOutputState::Valid, None)
        );
        assert_eq!(
            standing(&bound, moved, Some(&b), Some("sha256:another")),
            void(PlanOutputVoidReason::BarMoved)
        );
        assert_eq!(
            standing(&bound, moved, Some(&b), Some("sha256:the-bar")),
            void(PlanOutputVoidReason::PlanChanged)
        );
        assert_eq!(
            standing(&bound, valid, Some(&b), None),
            void(PlanOutputVoidReason::PlanChanged),
            "with no bar asked, a review of another plan is still stale"
        );
        assert_eq!(
            standing(&bound, moved, Some(&a), Some("sha256:the-bar")),
            void(PlanOutputVoidReason::ContentMoved)
        );
        // A host's own attestation binds no plan: it is held to the bar as it was recorded, and
        // otherwise the store's check is the answer.
        let unbound = record("approval", "sha256:the-bar");
        assert_eq!(
            standing(&unbound, valid, Some(&a), Some("sha256:the-bar")),
            (PlanOutputState::Valid, None)
        );
        assert_eq!(
            standing(&unbound, valid, Some(&a), Some("sha256:another")),
            void(PlanOutputVoidReason::BarMoved)
        );
        assert_eq!(
            standing(&unbound, moved, Some(&a), Some("sha256:the-bar")),
            void(PlanOutputVoidReason::ContentMoved)
        );
        assert_eq!(
            standing(&unbound, valid, None, None),
            (PlanOutputState::Valid, None)
        );
        assert_eq!(
            standing(&unbound, moved, None, None),
            void(PlanOutputVoidReason::ContentMoved)
        );
        assert_eq!(
            standing(
                &unbound,
                (AttestationState::Void, Some(VoidReason::BarMoved)),
                None,
                None
            ),
            void(PlanOutputVoidReason::BarMoved)
        );
    }

    #[test]
    fn the_kinds_checked_are_those_the_metadata_records_and_those_asked_once_each() {
        let review = serde_json::to_value(record("plan-review", "sha256:the-bar")).expect("json");
        let held = document(
            "# Design\n",
            None,
            json!({"onetaskgraph.attestations": {
                "plan-review": review,
                "Not A Kind": review,
            }}),
        );
        let kind = |kind: &str| AttestationKind::new(kind).expect("a kind");
        let named = |kinds: Vec<AttestationKind>| -> Vec<String> {
            kinds.iter().map(|kind| kind.as_str().to_owned()).collect()
        };
        assert_eq!(named(kinds_of(&held, &[])), ["plan-review"]);
        assert_eq!(
            named(kinds_of(
                &held,
                &[kind("plan-review"), kind("design-approval")]
            )),
            ["design-approval", "plan-review"]
        );
        assert!(kinds_of(&document("", None, json!({})), &[]).is_empty());
    }

    #[test]
    fn a_document_is_located_by_its_file_or_its_address() {
        let path = Some(Location::Path("/store/d1.md".to_owned()));
        assert_eq!(
            location(&document("", path, json!({}))),
            (None, Some("/store/d1.md".to_owned()))
        );
        let url = Some(Location::Url("https://docs.example/d1".to_owned()));
        assert_eq!(
            location(&document("", url, json!({}))),
            (Some("https://docs.example/d1".to_owned()), None)
        );
        let mut addressed = document("", None, json!({}));
        addressed.url = Some("https://board.example/d1".to_owned());
        assert_eq!(
            location(&addressed),
            (Some("https://board.example/d1".to_owned()), None)
        );
        assert_eq!(location(&document("", None, json!({}))), (None, None));
    }

    #[test]
    fn canonical_json_sorts_keys_at_every_depth() {
        assert_eq!(
            canonical(&json!({"b": [{"d": 1, "c": "x"}], "a": null})),
            r#"{"a":null,"b":[{"c":"x","d":1}]}"#
        );
    }
}
