//! The merge-path rule: every merge-path-verified criterion names, as its `merge_path`, a
//! check the merge path of its node's repository runs.
//!
//! It holds **only** `merge_path` (manager ruling `a2` of the plan that introduced the
//! groups). It never reads, resolves or looks for the criterion's `check`, nor asks whether
//! the merge-path check invokes it: at plan and edit time that check usually does not exist
//! yet, because the node's own worker writes it, and whether it exists, asserts the property
//! and is wired in is the dispatch's judge's to verify.
//!
//! What a merge path runs is the linked onevcs's answer, read through its public
//! [`onevcs::repositories`] with [`onevcs::GateAudit::Asked`] — the base's required checks
//! where the identity's resolved publication opens a change request, and [`PRE_PUSH`] where
//! the publication checkout's coverage is a pre-push hook. The call is handed a
//! [`Hosting`](onevcs::Hosting) that answers only for the identities the criteria being
//! checked name, so GitHub is asked about no other repository, and one call answers every
//! criterion of the check, so each repository is asked once per check.

use std::collections::{BTreeMap, BTreeSet};

use crate::criteria_groups::{CriterionOrigin, GroupedCriterion, Verifier, PRE_PUSH};
use crate::plan::{Node, NodeKind};

/// Whether what a merge requires is wanted of every repository a plan names: `plan check`'s.
pub(crate) static GATES: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The node field that states a criterion.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Field {
    Task,
    Steps,
    Amendment,
}

impl Field {
    /// The field as a plan names it, and as a refusal reports it.
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Task => "task",
            Self::Steps => "steps",
            Self::Amendment => "amendment",
        }
    }
}

/// Whether the merge path answered about one criterion it did not accept.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Verdict {
    /// It answered, and does not run the name: a refusal.
    Refused,
    /// A host that could not be read, or whose answer was incomplete and did not hold the
    /// name: neither an accept nor a refusal.
    NotAnswered,
}

/// One merge-path-verified criterion of a node, and where the node states it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Stated {
    /// The node it belongs to.
    pub(crate) node: String,
    /// The step whose task states it, where a step's does.
    pub(crate) step: Option<String>,
    /// The node field that states it.
    pub(crate) field: Field,
    /// The node's repository, which owns the merge path; `None` for a node naming none.
    pub(crate) repo: Option<String>,
    /// The criterion's text.
    pub(crate) criterion: String,
    /// The merge-path check it names.
    pub(crate) merge_path: crate::criteria_groups::CheckName,
}

/// What became of one criterion the rule could not accept.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Finding {
    /// The node it belongs to.
    pub(crate) node: String,
    /// The node field that states it.
    pub(crate) field: Field,
    /// Why, beginning with the step where a step states it; never the node, which a caller
    /// renders as its refusals render one.
    pub(crate) reason: String,
    /// Whether the merge path answered.
    pub(crate) verdict: Verdict,
}

/// Which of a node's criteria a check is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Scope {
    /// Its task's, each agent step's and its stored amendment's: what a plan and an edit
    /// stating task text carry.
    Whole,
    /// Its stored amendment's alone: what an `amend` states.
    Amendment,
}

/// Every merge-path-verified criterion `node` states within `scope`.
///
/// A body that breaks the structural rules states none here: those rules are checked first,
/// and refuse it under their own spelling.
pub(crate) fn stated(node: &Node, scope: Scope) -> Vec<Stated> {
    if matches!(node.kind, NodeKind::Human | NodeKind::Command) {
        return Vec::new();
    }
    let mut stated = Vec::new();
    let mut take = |criteria: Vec<GroupedCriterion>,
                    field: Field,
                    step: Option<&str>,
                    origin: CriterionOrigin| {
        for criterion in criteria {
            if criterion.origin != origin {
                continue;
            }
            if let Verifier::MergePath { merge_path, .. } = criterion.verifier {
                stated.push(Stated {
                    node: node.id.clone(),
                    step: step.map(str::to_owned),
                    field,
                    repo: node.repo.clone(),
                    criterion: criterion.criterion,
                    merge_path,
                });
            }
        }
    };
    if scope == Scope::Whole {
        if let Some(task) = &node.task {
            take(
                crate::criteria_groups::read_criteria(task).unwrap_or_default(),
                Field::Task,
                None,
                CriterionOrigin::Task,
            );
        }
        for step in node.steps.iter().flatten() {
            if step.kind == NodeKind::Human {
                continue;
            }
            if let Some(task) = &step.task {
                take(
                    crate::criteria_groups::read_criteria(task).unwrap_or_default(),
                    Field::Steps,
                    Some(&step.id),
                    CriterionOrigin::Task,
                );
            }
        }
    }
    if let Some(amendment) = &node.amendment {
        take(
            crate::criteria_groups::task_criteria("", Some(amendment)).unwrap_or_default(),
            Field::Amendment,
            None,
            CriterionOrigin::Amendment,
        );
    }
    stated
}

/// Hold every stated criterion to the merge path of its node's repository.
///
/// Asks nothing at all when `stated` is empty, so a plan or an edit carrying no
/// merge-path-verified criterion reaches no host. Every finding is returned, in the order the
/// criteria were stated: empty is every criterion accepted.
pub(crate) fn check(stated: &[Stated]) -> Vec<Finding> {
    if stated.is_empty() {
        return Vec::new();
    }
    let repos: BTreeSet<&str> = stated
        .iter()
        .filter_map(|criterion| criterion.repo.as_deref())
        .collect();
    crate::spike::ask(repos.iter().copied(), true);
    let answers = if repos.is_empty() {
        BTreeMap::new()
    } else {
        crate::spans::within("onevcs:repositories", || runs(&repos))
    };
    stated
        .iter()
        .filter_map(|criterion| judge(criterion, &answers))
        .collect()
}

/// What the merge path of each repository runs, or why it could not be read.
type Answers = BTreeMap<String, Result<Runs, String>>;

/// What one repository's merge path runs.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Runs {
    /// Every check name it runs, [`PRE_PUSH`] among them where its hook does.
    names: BTreeSet<String>,
    /// Why the list may be short: a protection source the host could not read, or a host
    /// whose required checks could not be read at all.
    incomplete: Option<String>,
}

fn judge(criterion: &Stated, answers: &Answers) -> Option<Finding> {
    let step = criterion
        .step
        .as_ref()
        .map(|step| format!("step '{step}': "))
        .unwrap_or_default();
    let named = format!(
        "merge-path-verified criterion '{}' names `{}`",
        criterion.criterion.replace('\n', " "),
        criterion.merge_path
    );
    let finding = |reason: String, verdict: Verdict| {
        Some(Finding {
            node: criterion.node.clone(),
            field: criterion.field,
            reason: format!("{step}{reason}"),
            verdict,
        })
    };
    let Some(repo) = &criterion.repo else {
        return finding(
            format!("{named}, and the node names no repository, so it has no merge path to run it"),
            Verdict::Refused,
        );
    };
    match answers.get(repo) {
        None => finding(
            format!("{named}, and the merge path of `{repo}` was not asked"),
            Verdict::NotAnswered,
        ),
        Some(Err(reason)) => finding(
            format!("{named}, and the merge path of `{repo}` could not be read: {reason}"),
            Verdict::NotAnswered,
        ),
        Some(Ok(runs)) if runs.names.contains(criterion.merge_path.as_str()) => None,
        Some(Ok(Runs {
            incomplete: Some(reason),
            ..
        })) => finding(
            format!(
                "{named}, which the merge path of `{repo}` was not seen to run, and its answer \
                 is incomplete: {reason}"
            ),
            Verdict::NotAnswered,
        ),
        Some(Ok(runs)) => {
            let run = if runs.names.is_empty() {
                "nothing".to_owned()
            } else {
                runs.names
                    .iter()
                    .map(|name| format!("`{name}`"))
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            finding(
                format!("{named}, which the merge path of `{repo}` does not run; it runs {run}"),
                Verdict::Refused,
            )
        }
    }
}

/// A host factory that answers only for the repositories a check is about, delegating each
/// to the real one, and refuses every other: the scope that keeps
/// [`onevcs::repositories`] from asking GitHub about a repository no criterion names.
struct Scoped {
    slugs: BTreeSet<String>,
}

impl onevcs::Hosting for Scoped {
    fn for_repo(&self, slug: &str) -> onevcs::Result<Box<dyn onevcs::RemoteHost>> {
        if let Some(required) = crate::spike::answered(&format!("github.com/{slug}"))
            .filter(|_| self.slugs.contains(slug))
            .and_then(|answer| answer.required)
        {
            return Ok(Box::new(crate::spike::Held(required)));
        }
        if self.slugs.contains(slug) {
            onevcs::Providers::real().hosting.for_repo(slug)
        } else {
            Err(onevcs::Error::Invalid {
                reason: format!("{slug} is not a repository this merge-path check is about"),
            })
        }
    }
}

/// The repository a hosted identity key names as `owner/name`: the key without its host.
fn slug_of(identity: &str) -> Option<String> {
    identity
        .split_once('/')
        .map(|(_, slug)| slug.to_owned())
        .filter(|slug| slug.split('/').count() == 2)
}

fn runs(repos: &BTreeSet<&str>) -> Answers {
    let real = onevcs::Providers::real();
    let mut answers = Answers::new();
    let mut resolved: BTreeMap<&str, onevcs::ResolvedRepository> = BTreeMap::new();
    for repo in repos {
        match onevcs::resolve_repository(&real, repo) {
            Ok(found) => {
                resolved.insert(repo, found);
            }
            Err(error) => {
                answers.insert((*repo).to_owned(), Err(error.to_string()));
            }
        }
    }
    if resolved.is_empty() {
        return answers;
    }
    let scoped = Scoped {
        slugs: resolved
            .values()
            .filter_map(|found| slug_of(&found.identity))
            .collect(),
    };
    let providers = onevcs::Providers {
        vcs: real.vcs,
        hosting: &scoped,
    };
    let listed = match onevcs::repositories(&providers, onevcs::GateAudit::Asked) {
        Ok(listed) => listed,
        Err(error) => {
            for repo in resolved.keys() {
                answers.insert((*repo).to_owned(), Err(error.to_string()));
            }
            return answers;
        }
    };
    for (repo, found) in resolved {
        answers.insert(repo.to_owned(), of_identity(&listed, &found));
    }
    answers
}

/// What the merge path of one resolved repository runs, off the audited listing.
fn of_identity(
    listed: &[onevcs::RegisteredRepository],
    found: &onevcs::ResolvedRepository,
) -> Result<Runs, String> {
    let repository = listed
        .iter()
        .find(|repository| repository.identity == found.identity)
        .ok_or_else(|| format!("onevcs lists no identity {}", found.identity))?;
    let audit = repository
        .checkouts
        .iter()
        .find(|checkout| checkout.alias == found.alias)
        .or_else(|| repository.checkouts.first())
        .and_then(|checkout| checkout.audit.as_ref())
        .ok_or_else(|| format!("onevcs audited no checkout of {}", found.identity))?;
    let mut runs = Runs {
        names: BTreeSet::new(),
        incomplete: None,
    };
    if audit.policy.publication.opens_change_request() {
        match &repository.required_checks {
            Some(onevcs::RequiredChecksAnswer::Answered { checks, .. }) => {
                runs.names.extend(checks.checks.iter().cloned());
                if !checks.complete() {
                    runs.incomplete = Some(
                        checks
                            .unconsulted
                            .values()
                            .cloned()
                            .collect::<Vec<_>>()
                            .join("; "),
                    );
                }
            }
            Some(onevcs::RequiredChecksAnswer::Unreadable { reason }) => {
                runs.incomplete = Some(reason.clone());
            }
            Some(onevcs::RequiredChecksAnswer::NotHosted) => {}
            None => runs.incomplete = Some("the host's required checks were not asked".to_owned()),
        }
    }
    if matches!(audit.coverage, onevcs::MergePathCoverage::PrePushHook(_)) {
        runs.names.insert(PRE_PUSH.to_owned());
    }
    Ok(runs)
}

/// Refuse an edit whose merge-path-verified criteria the merge path does not run, or could
/// not be read for — the one sentence an edit is refused with, prefixed `prefix`.
pub(crate) fn refuse_edit(stated: &[Stated], prefix: &str) -> crate::error::Result<()> {
    let Some(finding) = check(stated).into_iter().next() else {
        return Ok(());
    };
    let resend = match finding.verdict {
        Verdict::Refused => "",
        Verdict::NotAnswered => {
            "; nothing was applied, so send the edit again once the host answers"
        }
    };
    Err(crate::error::Error::Refused(format!(
        "{prefix}node '{}': {}{resend}",
        finding.node, finding.reason
    )))
}
