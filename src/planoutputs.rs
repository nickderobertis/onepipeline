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
//! a status move or another record's attestation leaves it valid. Every state is taken from the
//! records one listing of the project's documents answered: the browser view serves this on
//! demand, against a board whose request allowance every reader shares, so nothing here reads a
//! document again.

use std::collections::BTreeMap;

use onetaskgraph_core::attestation::{content_digest, records, Attestation, Authored};
use onetaskgraph_core::template::Sha256Digest;
use onetaskgraph_core::Qualified;
use onetaskgraph_plugin_api::{Document, Location, MetadataKey, StatusCategory};
use serde_json::{json, Map, Value};

use crate::error::{Error, Result};
use crate::taskgraph::{QualifiedId, Read, Store};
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

/// The digest of the plan as `read` holds it, `sha256:<hex>`: every task but a cancelled one, and
/// the project — each record's title, body, template answers, repositories, dependencies and
/// caller-owned metadata, leaving out its status, every attestation and each key `plan
/// writeback-keys` names — each task named by its `onepipeline.id` and each dependency by the
/// depended-on task's, in ascending `onepipeline.id` order. Nothing a copy rewrites is read, so a
/// copy of the plan on another board answers the digest its authoring copy did.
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
                    "content": task.item.content,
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
            "content": read.project_content,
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

/// Whether `record` on `document` holds: as `onetaskgraph document attestation check` answers it
/// with no bar, except that a review bound to another plan digest than `plan` is `plan-changed`
/// whatever that check answers — and, where `asked` names a review bar, held to that bar bound to
/// `plan`: `bar-moved` when it was recorded under another review bar, `plan-changed` when only
/// the plan digest differs.
pub(crate) fn standing(
    document: &Document,
    record: &Attestation,
    plan: Option<&Sha256Digest>,
    asked: Option<&str>,
) -> (PlanOutputState, Option<PlanOutputVoidReason>) {
    let void = |reason| (PlanOutputState::Void, Some(reason));
    let bound = binding(record.bar.as_str());
    if let Some(bar) = asked {
        match bound {
            Some((recorded, _)) if recorded == bar => {}
            _ => return void(PlanOutputVoidReason::BarMoved),
        }
    }
    if let (Some((_, judged)), Some(plan)) = (bound, plan) {
        if judged != plan.as_str() {
            return void(PlanOutputVoidReason::PlanChanged);
        }
    }
    let authored = Authored {
        title: &document.title,
        content: document.content.as_deref(),
        repositories: &document.repositories,
        metadata: &document.metadata,
        depends_on: Vec::new(),
    };
    if content_digest(&authored, &record.excludes) == record.content_digest {
        (PlanOutputState::Valid, None)
    } else {
        void(PlanOutputVoidReason::ContentMoved)
    }
}

/// Whether `output`'s `kind` attestation holds under the review bar `bar` bound to the plan digest
/// `plan`: what `plan review` asks before offering it.
pub(crate) fn holds(
    output: &Output,
    kind: &onetaskgraph_core::attestation::AttestationKind,
    bar: &str,
    plan: &Sha256Digest,
) -> bool {
    onetaskgraph_core::attestation::record_of(&output.document.metadata, kind).is_some_and(
        |record| {
            standing(&output.document, &record, Some(plan), Some(bar)).0 == PlanOutputState::Valid
        },
    )
}

/// Every attestation `document` records that this build can read, in kind order, beside the
/// instant it was recorded at exactly as the store wrote it.
fn recorded(document: &Document) -> Vec<(Attestation, String)> {
    records(&document.metadata)
        .into_iter()
        .filter_map(|(kind, value)| {
            let at = value.get("at")?.as_str()?.to_owned();
            let record = serde_json::from_value::<Attestation>(value).ok()?;
            (record.kind.as_str() == kind).then_some((record, at))
        })
        .collect()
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
    asked: Option<(&str, &str)>,
) -> Result<PlanOutputs> {
    if let Some((kind, bar)) = asked {
        let invalid = |error: onetaskgraph_core::attestation::AttestationInputError| {
            Error::Invalid(format!("plan outputs: {error}"))
        };
        onetaskgraph_core::attestation::AttestationKind::new(kind).map_err(invalid)?;
        onetaskgraph_core::attestation::AttestationLabel::new("--bar", bar).map_err(invalid)?;
    }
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
    let documents = store.documents(&project)?;
    let outputs = outputs_of(&registry, documents);
    let recorded: Vec<Vec<(Attestation, String)>> = outputs
        .iter()
        .map(|output| recorded(&output.document))
        .collect();
    // The plan is read only when a state turns on its digest: a review bar asked about, or a
    // review some output records.
    let bound = asked.is_some()
        || recorded
            .iter()
            .flatten()
            .any(|(record, _)| binding(record.bar.as_str()).is_some());
    let plan = if bound {
        Some(plan_digest(
            &store.read_plan(&project).map_err(Error::from)?,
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
            .map(|(record, at)| {
                let held_to = asked
                    .filter(|(kind, _)| *kind == record.kind.as_str())
                    .map(|(_, bar)| bar);
                let (state, reason) = standing(&output.document, &record, plan.as_ref(), held_to);
                PlanOutputAttestation {
                    kind: record.kind.as_str().to_owned(),
                    by: record.by.as_str().to_owned(),
                    at,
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
        Sha256Digest::parse(&format!("sha256:{}", byte.to_string().repeat(64))).expect("a digest")
    }

    /// The record `bar` would be, attesting `document` as it stands.
    fn record_of(document: &Document, bar: &str) -> Attestation {
        let authored = Authored {
            title: &document.title,
            content: document.content.as_deref(),
            repositories: &document.repositories,
            metadata: &document.metadata,
            depends_on: Vec::new(),
        };
        serde_json::from_value(json!({
            "kind": "plan-review", "by": "a-reviewer", "at": "2026-12-01T00:00:00Z",
            "content_digest": content_digest(&authored, &[]).as_str(), "bar": bar,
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
        assert_eq!(binding("sha256:the-bar"), None, "an unbound bar binds nothing");
        assert_eq!(binding("sha256:the-bar@plan:not-a-digest"), None);
    }

    #[test]
    fn a_bar_moved_wins_over_a_plan_changed_which_wins_over_a_content_moved() {
        let held = document("# Design\n", None, json!({}));
        let moved = document("# Design, moved\n", None, json!({}));
        let bound = record_of(&held, &bound_bar("sha256:the-bar", &plan('a')));
        let (a, b) = (plan('a'), plan('b'));
        let void = |reason| (PlanOutputState::Void, Some(reason));
        assert_eq!(
            standing(&held, &bound, Some(&a), Some("sha256:the-bar")),
            (PlanOutputState::Valid, None)
        );
        assert_eq!(
            standing(&moved, &bound, Some(&b), Some("sha256:another")),
            void(PlanOutputVoidReason::BarMoved)
        );
        assert_eq!(
            standing(&moved, &bound, Some(&b), Some("sha256:the-bar")),
            void(PlanOutputVoidReason::PlanChanged)
        );
        assert_eq!(
            standing(&moved, &bound, Some(&b), None),
            void(PlanOutputVoidReason::PlanChanged),
            "with no bar asked, a review of another plan is still stale"
        );
        assert_eq!(
            standing(&moved, &bound, Some(&a), Some("sha256:the-bar")),
            void(PlanOutputVoidReason::ContentMoved)
        );
        // A host's own attestation binds no plan: held to a review bar it is `bar-moved`, and
        // otherwise only its content is asked.
        let unbound = record_of(&held, "sha256:the-bar");
        assert_eq!(
            standing(&held, &unbound, Some(&a), Some("sha256:the-bar")),
            void(PlanOutputVoidReason::BarMoved)
        );
        assert_eq!(
            standing(&held, &unbound, None, None),
            (PlanOutputState::Valid, None)
        );
        assert_eq!(
            standing(&moved, &unbound, None, None),
            void(PlanOutputVoidReason::ContentMoved)
        );
    }

    #[test]
    fn every_readable_record_is_listed_in_kind_order_with_its_instant_verbatim() {
        let held = document("# Design\n", None, json!({}));
        let mut approval = serde_json::to_value(record_of(&held, "sha256:the-bar")).expect("json");
        approval["kind"] = json!("approval");
        approval["at"] = json!("2026-12-01T00:00:00.000000Z");
        let review = serde_json::to_value(record_of(&held, "sha256:the-bar")).expect("json");
        let with = document(
            "# Design\n",
            None,
            json!({"onetaskgraph.attestations": {
                "plan-review": review,
                "approval": approval,
                // Filed under another kind than it records, and not a record at all.
                "sign-off": review,
                "broken": {"kind": "broken"},
            }}),
        );
        let listed: Vec<(String, String)> = recorded(&with)
            .into_iter()
            .map(|(record, at)| (record.kind.as_str().to_owned(), at))
            .collect();
        assert_eq!(
            listed,
            [
                (
                    "approval".to_owned(),
                    "2026-12-01T00:00:00.000000Z".to_owned()
                ),
                ("plan-review".to_owned(), "2026-12-01T00:00:00Z".to_owned()),
            ]
        );
        assert!(recorded(&held).is_empty());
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
