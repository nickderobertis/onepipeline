//! The repository skills a node names, held to the repository that has to carry them.
//!
//! A node's `skills` are names, and whether a name is a skill is a fact about a
//! repository: `oneharness_core::skills` owns the lookup, so nothing here restates
//! where a skill is kept. This module asks it three times, each where the answer
//! is cheapest:
//!
//! * `check_node` is the plan document's own half, run with every other node
//!   rule: a name the Agent Skills rule refuses, a name stated twice, and a node
//!   kind that dispatches no worker.
//! * `check` is the **load check**, run beside `crate::destination::check`: each
//!   skill is located in the node's repository before anything is dispatched. A
//!   misspelled skill then costs the seconds a plan takes to load rather than a
//!   worker's orientation and a failed node.
//! * `located_in` is the **dispatch check**, run by the executor in the worktree
//!   the worker is about to start in. It is the only one a node stacked on a
//!   dependency in its own repository gets, because that dependency may be what
//!   adds the skill.
//!
//! A repository this host cannot resolve leaves the load check unasked, and that
//! is reported as *not checked* on the terms `crate::destination` states.
//!
//! Each dispatch the dispatch check passes then records which `SKILL.md` its
//! worker received, as [`SkillsLinked`]: the text a skill name means moves with
//! its repository, so what a worker was told is kept as a commit-pinned link
//! [`onevcs::file_link`] answers, or onevcs's reason there is none. That record is
//! the journal's alone — never a write-back key — because the repository it links
//! may be private.

use std::collections::{BTreeMap, BTreeSet};
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};

use oneharness_core::skills::{locate, validate_name, LocatedSkill, SkillLookupError};
use serde::{Deserialize, Serialize};

use crate::error::Error;
use crate::plan::{Node, NodeKind, Plan};
use crate::refusal::Refusal;

/// The `skills-linked` record: the `SKILL.md` each required skill of one dispatch
/// resolved to, as the worker it started received it.
///
/// Journalled once per dispatch requiring at least one skill, after the dispatch
/// check located every one and before the worker starts, labelled with the node.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SkillsLinked {
    /// The attempt this dispatch's `node-dispatched` records.
    pub attempt: NonZeroU32,
    /// One per required skill, in the node's authored order.
    pub skills: Vec<LinkedSkill>,
}

/// One required skill of a [`SkillsLinked`] record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LinkedSkill {
    /// The skill's name, as the node states it.
    pub name: String,
    /// A permalink to exactly the `SKILL.md` bytes the worker received, or why
    /// there is none — onevcs's own answer, serialized as onevcs serializes it.
    pub link: onevcs::FileLink,
}

/// The sibling whose lookup refuses a dispatch here.
const ONEHARNESS: &str = "oneharness";

/// What every dispatch refusal of [`located_in`] opens on.
///
/// [`dispatch_refused`] reads it off the typed error and never off a settlement's
/// prose, for the reason [`crate::vcs::session_open_conflicted`] gives.
const MISSING_AT_DISPATCH: &str = "a skill this node requires is not in its worktree";

/// Hold one node's `skills` to what the plan document alone can answer.
pub(crate) fn check_node(node: &Node) -> std::result::Result<(), Refusal> {
    if node.skills.is_empty() {
        return Ok(());
    }
    let named = |what: String| Refusal::node(&node.id, what).field("skills");
    let workerless = match node.kind {
        NodeKind::Human => Some("a `kind: human` node"),
        NodeKind::Command => Some("a `kind: command` node"),
        NodeKind::Agent => None,
    };
    if let Some(kind) = workerless {
        return Err(named(format!(
            "`skills` names what a node's worker must use, and {kind} dispatches no worker"
        )));
    }
    let mut seen = BTreeSet::new();
    for skill in &node.skills {
        validate_name(skill).map_err(|why| named(format!("`skills`: {why}")))?;
        if !seen.insert(skill.as_str()) {
            return Err(named(format!("`skills` names `{skill}` more than once")));
        }
    }
    Ok(())
}

/// Where a direct node's worker starts, which is where its skills are located from.
///
/// The directory [`crate::engine::PROJECT_DIR_ENV`] names is where a direct
/// dispatch works whenever it is set, so it answers first. Otherwise `recorded` —
/// the directory a live run's launch record names, which an edit is checked
/// against — and a plan being loaded, which has none, is launched from here.
pub(crate) fn launch_dir(recorded: Option<&Path>) -> PathBuf {
    std::env::var_os(crate::engine::PROJECT_DIR_ENV)
        .filter(|dir| !dir.is_empty())
        .map(PathBuf::from)
        .or_else(|| recorded.map(Path::to_path_buf))
        .unwrap_or_else(|| PathBuf::from("."))
}

/// Locate every skill each node of `plan` names, in the repository it works in.
///
/// `only` narrows the check to one node — the one a live edit adds or amends — and
/// `launch` is where a direct node's worker starts.
pub(crate) fn check(
    plan: &Plan,
    only: Option<&str>,
    launch: &Path,
) -> std::result::Result<(), Refusal> {
    let by_id: BTreeMap<&str, &Node> = plan.tasks.iter().map(|n| (n.id.as_str(), n)).collect();
    let mut checkouts: BTreeMap<String, Result<PathBuf, String>> = BTreeMap::new();
    for node in &plan.tasks {
        if node.skills.is_empty() || only.is_some_and(|id| id != node.id) {
            continue;
        }
        if let Some(dependency) = same_repository_dependency(node, &by_id) {
            eprintln!(
                "onepipeline: node '{}': its skills ({}) are checked when it is dispatched \
                 rather than now, because it depends on node '{dependency}' of the same \
                 repository, which may be what adds one",
                node.id,
                node.skills.join(", ")
            );
            continue;
        }
        let (start, repository) = match node.repo.as_deref() {
            None => (
                launch.to_path_buf(),
                format!("the launch directory {}", launch.display()),
            ),
            Some(repo) => {
                let checkout = checkouts.entry(repo.to_owned()).or_insert_with(|| {
                    crate::destination::resolve(repo)
                        .map(|destination| destination.resolved.publication_checkout)
                });
                match checkout {
                    Ok(checkout) => (checkout.clone(), format!("repository {repo}")),
                    Err(why) => {
                        eprintln!(
                            "onepipeline: node '{}': this build could not find {repo}'s \
                             checkout, so the plan loaded with this node's skills ({}) not \
                             checked — {why}",
                            node.id,
                            node.skills.join(", ")
                        );
                        continue;
                    }
                }
            }
        };
        for skill in &node.skills {
            locate(&start, skill).map_err(|why| {
                Refusal::node(&node.id, format!("`skills`: in {repository}, {why}")).field("skills")
            })?;
        }
    }
    Ok(())
}

/// The first node `node` depends on, at any depth, that works in its repository.
///
/// At any depth because every such node has settled before this one starts, so
/// any of them may be what adds the skill. Two direct nodes share the launch
/// directory, which is the repository a direct node's skills are located in.
fn same_repository_dependency<'a>(
    node: &Node,
    by_id: &BTreeMap<&'a str, &'a Node>,
) -> Option<&'a str> {
    let mut seen = BTreeSet::new();
    let mut pending: Vec<&str> = node.deps.iter().map(String::as_str).collect();
    while let Some(id) = pending.pop() {
        // A cross-DAG reference names no node of this plan.
        let Some((id, dependency)) = by_id.get_key_value(id) else {
            continue;
        };
        if !seen.insert(*id) {
            continue;
        }
        if dependency.repo == node.repo {
            return Some(id);
        }
        pending.extend(dependency.deps.iter().map(String::as_str));
    }
    None
}

/// Locate every skill a dispatch requires from the worktree its worker starts in,
/// in the order `skills` names them.
///
/// # Errors
///
/// The refusal [`dispatch_refused`] recognises, naming the first skill that is not
/// there and every path searched for it.
pub(crate) fn located_in(worktree: &Path, skills: &[String]) -> crate::Result<Vec<LocatedSkill>> {
    skills
        .iter()
        .map(|skill| {
            locate(worktree, skill).map_err(|why: SkillLookupError| Error::Sibling {
                tool: ONEHARNESS,
                message: format!("{MISSING_AT_DISPATCH}: {why}"),
            })
        })
        .collect()
}

/// What `skills-linked` records of one dispatch of attempt `attempt`: each skill
/// [`located_in`] found, linked by onevcs from `worktree`, in the order located.
///
/// `None` where the dispatch requires no skill, which records nothing. A link
/// onevcs cannot make is its `Unlinked` answer, so nothing here can fail.
pub(crate) fn linked(
    worktree: &Path,
    located: &[LocatedSkill],
    attempt: NonZeroU32,
) -> Option<SkillsLinked> {
    (!located.is_empty()).then(|| SkillsLinked {
        attempt,
        skills: located
            .iter()
            .map(|skill| LinkedSkill {
                name: skill.name.clone(),
                link: onevcs::file_link(worktree, &skill.skill_md),
            })
            .collect(),
    })
}

/// Journal `skills-linked` for one dispatch of `node` in `run`, where it requires a
/// skill: see [`linked`].
///
/// A journal that refuses the record costs the dispatch nothing — the worker still
/// starts, and the refusal is said on stderr — because nothing about links may fail
/// or refuse a dispatch.
pub(crate) fn record_links(
    run: &str,
    node: &str,
    worktree: &Path,
    located: &[LocatedSkill],
    attempt: NonZeroU32,
) {
    let Some(record) = linked(worktree, located, attempt) else {
        return;
    };
    let paths = crate::ledger::RunPaths::under(&crate::ledger::runs_root(), run);
    // llmlint: ignore[changed_behavior_has_e2e] a journal that refuses one append and
    // admits the run's others is a host fault no journey can stage, as `ask.rs` says of
    // its own record; the emit itself is driven in `tests/e2e/node_skills.rs`.
    let written = crate::journal::object(&record).and_then(|payload| {
        crate::journal::Journal::open(&paths).emit(
            crate::event::PipelineKind::SkillsLinked,
            crate::journal::labels(run, Some(node)),
            payload,
        )
    });
    if let Err(error) = written {
        eprintln!(
            "onepipeline: node '{node}' dispatched, and run '{run}''s journal did not record \
             which skill files its worker received: {error}"
        );
    }
}

/// Whether the executor refused a dispatch because a required skill is missing.
///
/// Asked of the error the executor seam returned, on
/// [`crate::vcs::session_open_conflicted`]'s terms: only [`located_in`] makes an
/// [`Error::Sibling`] that names [`ONEHARNESS`] and *begins* with
/// [`MISSING_AT_DISPATCH`].
// llmlint: ignore[invalid_states_unrepresentable] the executor seam's error is the
// public `Error`, whose variants the contract fixes, so a refusal the engine must tell
// apart crosses it the way a session-open conflict already does — as the sibling
// variant under a constant only one function writes. A variant of its own would be a
// public item the contract does not state.
pub(crate) fn dispatch_refused(error: &Error) -> bool {
    matches!(
        error,
        Error::Sibling { tool, message }
            if *tool == ONEHARNESS && message.starts_with(MISSING_AT_DISPATCH)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(id: &str, repo: Option<&str>, deps: &[&str]) -> Node {
        Node {
            id: id.into(),
            repo: repo.map(str::to_owned),
            deps: deps.iter().map(|dep| (*dep).to_owned()).collect(),
            ..Node::default()
        }
    }

    /// A dependency reached through another repository's node still defers the
    /// check, and a cross-DAG reference or a cycle-free revisit ends the walk.
    #[test]
    fn a_same_repository_dependency_is_found_at_any_depth() {
        let nodes = [
            node("root", Some("a"), &[]),
            node("middle", Some("b"), &["root", "run:other#node"]),
            node("leaf", Some("a"), &["middle", "middle"]),
            node("apart", Some("c"), &["middle"]),
        ];
        let by_id = nodes.iter().map(|n| (n.id.as_str(), n)).collect();
        assert_eq!(same_repository_dependency(&nodes[2], &by_id), Some("root"));
        assert_eq!(same_repository_dependency(&nodes[3], &by_id), None);
    }

    /// Only this module's own refusal reads as a missing skill: the decision it
    /// drives ends a node without a retry.
    #[test]
    fn only_a_missing_skill_refusal_is_read_as_one() {
        let dir = std::env::temp_dir();
        let refused = located_in(&dir, &["no-such-skill-here".into()]).expect_err("it is missing");
        assert!(
            linked(&dir, &[], NonZeroU32::MIN).is_none(),
            "no skill, no record"
        );
        assert!(dispatch_refused(&refused), "{refused}");
        assert!(!dispatch_refused(&Error::Sibling {
            tool: "onevcs",
            message: MISSING_AT_DISPATCH.into(),
        }));
        assert!(!dispatch_refused(&Error::Invalid(
            MISSING_AT_DISPATCH.into()
        )));
    }
}
