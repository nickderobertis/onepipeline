//! The `onevcs` seam.
//!
//! Repository identities, sessions, preserved work, and publication stay in that
//! library. A lifecycle node is this crate opening a session there, running its
//! dispatches inside the worktree that session hands back, and publishing
//! through it — never re-deriving a branch name or a merge policy, and never
//! verifying the change itself: what verifies it is the repository's own merge
//! path, which is the host's required checks for a remote-publishing identity and
//! the repository's `pre-push` hook at the publishing push for a local one.
//!
//! The machine running the dispatch is the one that opens the session, which is
//! what [`WorkspaceSpec::VcsSession`](crate::executor::WorkspaceSpec::VcsSession)
//! means: the clone, worktree, and branch are cut where the work happens.
//!
//! # Reached by calling it, never by spawning it
//!
//! Every operation this crate performs is a `onevcs` **library** call:
//! [`onevcs::Vcs::open_session`], [`onevcs::publish`], [`onevcs::close_session`],
//! [`EventStream`], and — for a change request the session already holds —
//! [`onevcs::session_change`] and [`onevcs::describe_change`]. No process is
//! started and no output is parsed, and the values that come back are the
//! sibling's own types rather than a restatement of them here.
//!
//! That is not only about process cost. `onevcs publish` answers a *person* with
//! one line of English — `merged at SHA`, `change request open at URL` — and
//! this crate used to read that line as JSON, so against the real sibling every
//! publication failed as unreadable while the suite stayed green against a
//! double that printed the JSON the parser wanted. A [`Publication`] cannot be
//! misread that way: what the publication did is a case of [`PublishOutcome`],
//! and the compiler checks every reader of it.

use crate::spans::Timed as _;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use onevcs::{
    DraftReason, EventStream, Lifecycle, MergePolicy, Providers, Publication, PublishOutcome,
    PublishRequest, Session, SessionRequest, SessionToken, Subject,
};
use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::event::Envelope;
use crate::filter::EventFilter;

/// The sibling this module speaks for, as [`Error::Sibling`] names a tool.
///
/// A constant because [`session_open_conflicted`] reads it back: what that asks
/// is whether *this* function composed the refusal in hand, and comparing
/// against a literal typed out a second time would answer yes for a refusal
/// spelled the same way by anything else.
const ONEVCS: &str = "onevcs";

fn sibling(message: impl Into<String>) -> Error {
    Error::Sibling {
        tool: ONEVCS,
        message: message.into(),
    }
}

/// A refusal from the sibling, as this crate's own error.
fn refusal(error: onevcs::Error) -> Error {
    sibling(error.to_string())
}

/// Git and GitHub — what every operation here runs against.
///
/// [`Providers::real`] rather than a value held on this module: both defaults are
/// stateless and the sibling hands out one shared pair per process, so there is
/// nothing to keep.
fn providers() -> Providers<'static> {
    Providers::real()
}

/// Standings and review feedback from the sibling's single repository read.
pub(crate) fn review_standings(
    request: &onevcs::ReviewStandingsRequest,
) -> Result<onevcs::ReviewStandings> {
    crate::spans::within("onevcs:review_standings", || {
        onevcs::review_standings(&providers(), request)
    })
    .map_err(refusal)
}

/// Where each named change request of one repository stands, in one batched read.
pub(crate) fn change_standings(
    request: &onevcs::ChangeStandingsRequest,
) -> Result<onevcs::ChangeStandings> {
    crate::spans::within("onevcs:change_standings", || {
        onevcs::change_standings(&providers(), request)
    })
    .map_err(refusal)
}

/// Move a change request onto `base`, writing its description in the same request.
pub(crate) fn retarget_change(request: &onevcs::RetargetRequest) -> Result<onevcs::Retargeted> {
    crate::spans::within("onevcs:retarget_change", || {
        onevcs::retarget_change(&providers(), request)
    })
    .map_err(refusal)
}

/// Restore a closed draft's deleted base and reopen it.
pub(crate) fn reopen_change(request: &onevcs::ReopenRequest) -> Result<onevcs::Reopened> {
    crate::spans::within("onevcs:reopen_change", || {
        onevcs::reopen_change(&providers(), request)
    })
    .map_err(refusal)
}

/// Normalize a repository spelling before collecting a batched host read.
pub(crate) fn repository_identity(repo: &str) -> Result<String> {
    providers()
        .vcs
        .resolve_identity(repo)
        .map(|identity| identity.origin)
        .map_err(refusal)
}

/// The origin's answer before a cold takeover dispatches an unfinished branch.
#[derive(Debug)]
pub(crate) enum OriginContinuation {
    Restart,
    Continue,
    /// Its change request is open and waits on no person, so only another dispatch lands it.
    ContinueOpen {
        change: onevcs::Url,
    },
    Delivered {
        change: Option<onevcs::Url>,
        head: Option<onevcs::Sha>,
        landing: crate::graph::Landing,
    },
}

/// Who moves a task's open change request on once a takeover finds it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum OpenChange {
    /// The policy lands it unaided, and an open draft does not prove its worker finished.
    LandsItself,
    AwaitsPerson,
}

impl OpenChange {
    pub(crate) fn of(node: &crate::plan::Node, policy: &onevcs::ResolvedPolicy) -> Self {
        let publication = node.merge_policy.unwrap_or(policy.publication);
        let awaits_person = node.draft
            || policy.approvals == onevcs::rules::Approvals::Required
            || publication == MergePolicy::ChangeOpen;
        if awaits_person {
            Self::AwaitsPerson
        } else {
            Self::LandsItself
        }
    }

    fn continuation(self, change: onevcs::Url, head: onevcs::Sha) -> OriginContinuation {
        match self {
            Self::LandsItself => OriginContinuation::ContinueOpen { change },
            Self::AwaitsPerson => OriginContinuation::Delivered {
                change: Some(change),
                head: Some(head),
                landing: crate::graph::Landing::Unlanded,
            },
        }
    }
}

/// The host adapter authorized by manager ruling c15.0. Replace this with
/// onevcs's public equivalent of its private `publish::change_host` when exposed.
/// Failing closed here prevents a new hosting backend being sent to GitHub.
// llmlint: ignore[code_lands_in_the_domain_that_owns_it] c15.0 explicitly authorizes this exact github.com identity adapter until onevcs exposes publish::change_host; a13 directs its replacement together with the drafted public recovery read.
fn continuation_host(identity: &str) -> std::result::Result<Box<dyn onevcs::RemoteHost>, String> {
    let parts: Vec<_> = identity.split('/').collect();
    match parts.as_slice() {
        ["github.com", owner, name] if !owner.is_empty() && !name.is_empty() => providers()
            .hosting.for_repo(&format!("{owner}/{name}")).map_err(|why| why.to_string()),
        _ => Err(format!("identity '{identity}': this build cannot ask its host; check its origin and change request before continuing")),
    }
}

/// Fetch once per repository at the launch boundary. No result outlives it.
// llmlint: ignore[code_lands_in_the_domain_that_owns_it] manager ruling a13 authorizes this temporary composition of onevcs resolution and git reads; the drafted onevcs public recovery read will replace these helpers together.
pub(crate) fn continuation_repository(
    repo: &str,
) -> std::result::Result<onevcs::ResolvedRepository, String> {
    let resolved = onevcs::resolve_repository(&providers(), repo).map_err(|why| why.to_string())?;
    // llmlint: ignore-block[changed_behavior_has_e2e] onevcs reads checkout policy while resolving and already refuses an absent directory; the missing-checkout journey drives that boundary. This guard catches deletion between that successful read and is_dir. Placing that adjacent filesystem race deterministically would require a new private ordering hook or mocking onevcs; keep the fail-closed guard without that test-only mechanism.
    if !resolved.publication_checkout.is_dir() {
        return Err(format!(
            "repository '{repo}' has no materialized publication checkout"
        ));
    }
    // llmlint: ignore-end[changed_behavior_has_e2e]
    if !std::path::Path::new(&resolved.identity).is_absolute() {
        continuation_git(&resolved, &["fetch", "--prune", "origin"])?;
    }
    Ok(resolved)
}

// llmlint: ignore[code_lands_in_the_domain_that_owns_it] a13 keeps this bounded git adapter beside the existing engine git reads until the drafted onevcs recovery operation replaces it.
fn continuation_git(
    repo: &onevcs::ResolvedRepository,
    args: &[&str],
) -> std::result::Result<String, String> {
    let output = std::process::Command::new("git")
        .args(args)
        .current_dir(&repo.publication_checkout)
        .output()
        .map_err(|why| why.to_string())?;
    if !output.status.success() {
        return Err(format!(
            "origin of '{}': git {} failed: {}",
            repo.identity,
            args.join(" "),
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    String::from_utf8(output.stdout)
        .map(|text| text.trim().to_owned())
        .map_err(|why| why.to_string())
}

// llmlint: ignore[code_lands_in_the_domain_that_owns_it] a13 requires this safe materialization in the temporary recovery adapter: preserved local commits cannot be overwritten while composing the released onevcs reads.
fn materialize_continuation(
    repo: &onevcs::ResolvedRepository,
    branch: &str,
    remote: &str,
) -> std::result::Result<(), String> {
    let checkout = crate::templates::plain(repo.publication_checkout.clone());
    let local = format!("refs/heads/{branch}");
    let origin = continuation_git(repo, &["rev-parse", remote])?;
    let found = std::process::Command::new("git")
        .args(["show-ref", "--verify", "--quiet", &local])
        .current_dir(&repo.publication_checkout)
        .output()
        .map_err(|why| why.to_string())?;
    if found.status.code() == Some(1) {
        return continuation_git(
            repo,
            &["update-ref", &local, &origin, &"0".repeat(origin.len())],
        )
        .map(|_| ());
    }
    if !found.status.success() {
        return Err(format!(
            "local branch '{branch}' in {} could not be read: {}",
            checkout.display(),
            String::from_utf8_lossy(&found.stderr)
        ));
    }
    let local_tip = continuation_git(repo, &["rev-parse", &local])?;
    if local_tip == origin || continuation_ancestor(repo, &origin, &local_tip)? {
        return Ok(());
    }
    if !continuation_ancestor(repo, &local_tip, &origin)? {
        return Err(format!("local branch '{branch}' at {local_tip} diverges from origin at {origin}; both tips are kept in {}; reconcile them before continuing", checkout.display()));
    }
    let worktrees = continuation_git(repo, &["worktree", "list", "--porcelain"])?;
    if worktrees
        .lines()
        .any(|line| line == format!("branch {local}"))
    {
        return Err(format!("local branch '{branch}' at {local_tip} is checked out; origin is at {origin}; both tips are kept in {}; finish that worktree before continuing", checkout.display()));
    }
    continuation_git(repo, &["update-ref", &local, &origin, &local_tip]).map(|_| ())
}

// llmlint: ignore[code_lands_in_the_domain_that_owns_it] a13 authorizes the temporary git history check composing onevcs evidence; exit 1 is a negative ancestry answer, while every other failed read is unanswered.
fn continuation_ancestor(
    repo: &onevcs::ResolvedRepository,
    before: &str,
    after: &str,
) -> std::result::Result<bool, String> {
    let output = std::process::Command::new("git")
        .args(["merge-base", "--is-ancestor", before, after])
        .current_dir(&repo.publication_checkout)
        .output()
        .map_err(|why| why.to_string())?;
    match output.status.code() {
        Some(0) => Ok(true),
        Some(1) => Ok(false),
        _ => Err(format!(
            "history of '{}' between {before} and {after} was unanswered: {}",
            repo.identity,
            String::from_utf8_lossy(&output.stderr)
        )),
    }
}

/// Evidence order is known change URL, surviving branch history, then the
/// exceptional missing-branch or unknown-landing merged lookup. A refusal is never a base restart.
// llmlint: ignore[code_lands_in_the_domain_that_owns_it] a13 authorizes composing onevcs landing and typed host evidence here for this release; safe local ref materialization is part of that temporary adapter, replaced by the drafted sibling operation.
pub(crate) fn continue_from_origin(
    repo: &onevcs::ResolvedRepository,
    branch: &str,
    base: Option<&str>,
    change: Option<&str>,
    open: OpenChange,
) -> std::result::Result<OriginContinuation, String> {
    if std::path::Path::new(&repo.identity).is_absolute() {
        return Ok(OriginContinuation::Restart);
    }
    let base = match base {
        Some(base) => base.to_owned(),
        None => continuation_git(
            repo,
            &["symbolic-ref", "--short", "refs/remotes/origin/HEAD"],
        )?
        .strip_prefix("origin/")
        .ok_or_else(|| "origin has no default base branch".to_owned())?
        .to_owned(),
    };
    if let Some(change) = change {
        let url = onevcs::Url::parse(change).map_err(|why| why.to_string())?;
        let read = change_standings(&onevcs::ChangeStandingsRequest {
            repo: repo.identity.clone(),
            root: base.clone(),
            changes: vec![url.clone()],
        })
        .map_err(|why| why.to_string())?;
        let [standing] = read.standings.as_slice() else {
            return Err(format!("change {change} did not answer exactly once"));
        };
        return match &standing.state {
            onevcs::ChangeState::Open => {
                if open == OpenChange::LandsItself {
                    // Any other branch would publish a second change request.
                    if standing.head_branch != branch {
                        return Err(format!("check known change {change}: it is open from branch '{}', which is not the branch recorded for its task", standing.head_branch));
                    }
                    materialize_continuation(repo, branch, &format!("refs/remotes/origin/{branch}"))?;
                }
                Ok(open.continuation(url, standing.head.clone()))
            }
            onevcs::ChangeState::Merged { commit, landing: true, .. } => Ok(OriginContinuation::Delivered {
                change: Some(url), head: Some(commit.clone()), landing: crate::graph::Landing::Landed,
            }),
            _ => Err(format!("check known change {change}: it is closed or merged into another base; delivery is undecided")),
        };
    }
    let remote = format!("refs/remotes/origin/{branch}");
    let found = std::process::Command::new("git")
        .args(["show-ref", "--verify", "--quiet", &remote])
        .current_dir(&repo.publication_checkout)
        .output()
        .map_err(|why| why.to_string())?;
    if found.status.success() {
        materialize_continuation(repo, branch, &remote)?;
        let mut answers =
            onevcs::landing_statuses(&[branch], &repo.identity).map_err(|why| why.to_string())?;
        let landed = answers
            .pop()
            .ok_or_else(|| "origin branch landing was unanswered".to_owned())?
            .map_err(|why| why.to_string())?;
        if landed.is_landed() {
            return Ok(OriginContinuation::Delivered {
                change: None,
                head: None,
                landing: crate::graph::Landing::Landed,
            });
        }
        if let onevcs::Landed::InPart { evidence, unlanded } = landed {
            let (head, change) = match evidence {
                onevcs::LandingEvidence::RecordedLanding { commit }
                | onevcs::LandingEvidence::Trailer { commit }
                | onevcs::LandingEvidence::Retired { commit, .. } => (commit, None),
                onevcs::LandingEvidence::ChangeRequest { commit, change_url } => {
                    (commit, Some(change_url))
                }
            };
            eprintln!("onepipeline: task branch '{branch}' was delivered at {}; {unlanded} extra commits remain on origin '{}' branch '{branch}' and are not another delivery", head.0, repo.identity);
            return Ok(OriginContinuation::Delivered {
                change,
                head: Some(head),
                landing: crate::graph::Landing::Landed,
            });
        }
        let host = continuation_host(&repo.identity)?;
        if matches!(landed, onevcs::Landed::Unknown | onevcs::Landed::No) {
            if let Some(delivered) =
                merged_continuation(repo, host.as_ref(), branch, &base, Some(&remote))?
            {
                return Ok(delivered);
            }
        }
        let changes = host
            .find_changes(branch, &base)
            .map_err(|why| why.to_string())?;
        return match changes.as_slice() {
            [] => Ok(OriginContinuation::Continue),
            [change] => Ok(open.continuation(change.url.clone(), change.head_sha.clone())),
            _ => Err(format!("origin '{}' branch '{branch}' has ambiguous open changes; check them before continuing", repo.identity)),
        };
    }
    if found.status.code() != Some(1) {
        return Err(format!(
            "origin '{}' branch '{branch}' could not be read: {}",
            repo.identity,
            String::from_utf8_lossy(&found.stderr)
        ));
    }
    let host = continuation_host(&repo.identity)?;
    Ok(
        merged_continuation(repo, host.as_ref(), branch, &base, None)?
            .unwrap_or(OriginContinuation::Restart),
    )
}

/// A successful empty host read is the only negative answer. History is checked
/// in both directions: the merge belongs to this base, and a surviving branch
/// contains the accepted head, even when it carries additional unpublished work.
// llmlint: ignore[code_lands_in_the_domain_that_owns_it] a13 authorizes checking onevcs typed merged-head evidence against fetched history here until its public recovery read owns the composed operation.
fn merged_continuation(
    repo: &onevcs::ResolvedRepository,
    host: &dyn onevcs::RemoteHost,
    branch: &str,
    base: &str,
    surviving: Option<&str>,
) -> std::result::Result<Option<OriginContinuation>, String> {
    let changes = host.find_merged_changes(branch, base).map_err(|why| format!("origin '{}' branch '{branch}' into '{base}': {why}; check its merged changes before continuing", repo.identity))?;
    match changes.as_slice() {
        [] => Ok(None),
        [change] => {
            let merged = host.merged_head(change).map_err(|why| why.to_string())?
                .ok_or_else(|| format!("change {} has no merged-head evidence", change.url))?;
            let at = host.merged_at(change).map_err(|why| why.to_string())?;
            if merged.head != change.head_sha || at.as_ref() != Some(&merged.commit) || change.base != base {
                return Err(format!("change {} has inconsistent merge evidence; check its head and base", change.url));
            }
            let target = format!("refs/remotes/origin/{base}");
            if !continuation_ancestor(repo, &merged.commit.0, &target)? {
                return Err(format!("change {} merge {} is not in origin base '{base}'; check its landing", change.url, merged.commit.0));
            }
            if let Some(remote) = surviving {
                if !continuation_ancestor(repo, &merged.head.0, remote)? {
                    return Err(format!("change {} merged head {} is outside branch '{branch}' history; check its origin", change.url, merged.head.0));
                }
                let tip = continuation_git(repo, &["rev-parse", remote])?;
                if tip != merged.head.0 {
                    eprintln!("onepipeline: task branch '{branch}' was delivered as {}; extra commits remain on origin '{}' branch '{branch}' at {tip} and are not another delivery", change.url, repo.identity);
                }
            }
            Ok(Some(OriginContinuation::Delivered { change: Some(change.url.clone()), head: Some(merged.commit), landing: crate::graph::Landing::Landed }))
        }
        _ => Err(format!("origin '{}' branch '{branch}' into '{base}' has ambiguous merged changes; check them before continuing", repo.identity)),
    }
}

/// Answer one review comment on the host, as `onevcs`'s `reply_to_comment` does.
pub(crate) fn reply_to_comment(request: &onevcs::ReplyRequest) -> Result<onevcs::PostedReply> {
    crate::spans::within("onevcs:reply_to_comment", || {
        onevcs::reply_to_comment(&providers(), request)
    })
    .map_err(refusal)
}

/// A full host snapshot, by URL, including on a host with no local session.
pub(crate) fn review_comments(change_url: &str) -> Result<onevcs::ReviewRead> {
    crate::spans::within("onevcs:review_comments", || {
        onevcs::review_comments(
            &providers(),
            &onevcs::ChangeRef::Url(change_url.to_owned()),
            None,
        )
    })
    .map_err(refusal)
}

/// How a refusal this module composed says a session open met a **base
/// conflict**, written at the **head** of the message.
///
/// Written and read here, so it is this module's own convention rather than a
/// reading of somebody else's sentence: the classification is made off `onevcs`'s
/// typed [`SyncConflict`](onevcs::Error::SyncConflict) and this marker carries it
/// the one hop to the retry loop.
///
/// A marker at all because the hop is the **executor seam**, whose refusal
/// `docs/contract.md` fixes as [`Error::Sibling`] — a tool and a message, with
/// no room for a class of its own, and [`crate::error::Error`]'s variants are
/// that document's too. What is in this crate's gift is where the marker is
/// composed, where it is read, and what it is read *off*: one function each, and
/// the error value the seam returned rather than any prose downstream of it.
const SESSION_OPEN_CONFLICT: &str = "the base conflicts with this branch";

/// How a refusal this module composed says a session open met an **exhausted
/// pool**: the identity's every slot is held and its overflow admits no more.
///
/// The second head marker, composed and read exactly as [`SESSION_OPEN_CONFLICT`]
/// is and for the same reason: the classification is made off `onevcs`'s typed
/// [`PoolExhausted`](onevcs::Error::PoolExhausted), and the executor seam has no
/// room for a class of its own. What the marker carries the one hop to the
/// retry loop is that this refusal is the **host's**, not the node's: nothing
/// about the branch or the task was refused, so the node goes back to the queue
/// rather than spending a boundary attempt on a host being busy.
const SESSION_OPEN_EXHAUSTED: &str = "the identity admits no more sessions now";

/// Open a session over a per-run clone and worktree.
pub fn session_open(request: &SessionRequest) -> Result<Session> {
    // A session cuts its branch, or continues a pinned one, so it moves one.
    moving_branches(|| providers().vcs.open_session(request.clone())).map_err(session_refusal)
}

/// How many sessions a request's identity admits right now, and whether that
/// request would be placed.
///
/// The sibling's own advisory read over the same records `open` reads, asked
/// with the same request `open` would be — so what it answers is what the open
/// would meet, short of the race between the two. Advisory is the whole of it:
/// a read that fails holds nothing, because `open` is authoritative and refuses
/// on its own account.
pub fn workspace_capacity(
    request: &SessionRequest,
) -> std::result::Result<onevcs::WorkspaceCapacity, String> {
    crate::spans::within("onevcs:workspace_capacity", || {
        onevcs::workspace_capacity(request)
    })
    .map_err(|error| error.to_string())
}

/// A session open `onevcs` refused, as this crate's own error — with the two
/// refusals no further attempt of the *node* converges on **named**.
///
/// A sync conflict is two conditions sharing one word. During a publication the
/// base moved under work already going and the bounded resolve-and-requeue lost
/// the race, which another attempt can win — [`Preserving::SyncConflict`]. At
/// *session open* it is a merge nobody has performed, and opening the session
/// again reproduces the identical refusal. That second one is a refusal this
/// engine no longer asks for: [`request_for`] leaves `refuse_conflicts` unset, so
/// `onevcs` opens such a session with the merge in progress and the worker it is
/// dispatched to concludes it — see [`merge_in_progress`]. It is still classified,
/// for a sibling that refuses anyway, and is not the path a conflict takes.
///
/// An exhausted pool is the other: the identity has no room, which a later open
/// may find it has again once a session somewhere closes — but not a later
/// attempt of this dispatch, taken seconds apart with nothing changed.
fn session_refusal(error: onevcs::Error) -> Error {
    match &error {
        onevcs::Error::SyncConflict { .. } => sibling(format!("{SESSION_OPEN_CONFLICT}: {error}")),
        onevcs::Error::PoolExhausted { .. } => {
            sibling(format!("{SESSION_OPEN_EXHAUSTED}: {error}"))
        }
        _ => refusal(error),
    }
}

/// Whether a dispatch was refused because the session it needed met a base
/// conflict when it opened.
///
/// Asked of the **error the executor seam returned**, and never of a settlement's
/// detail: a detail is prose, an agent writes prose, and a decision that stops
/// retrying and blocks a subtree must not be reachable from anything a dispatch
/// can say. Three things have to hold at once, and only [`session_refusal`] makes
/// all three — the refusal is [`Error::Sibling`], it names [`ONEVCS`], and its
/// message *begins* with [`SESSION_OPEN_CONFLICT`] rather than merely containing
/// it somewhere.
pub(crate) fn session_open_conflicted(error: &Error) -> bool {
    matches!(
        error,
        Error::Sibling { tool, message }
            if *tool == ONEVCS && message.starts_with(SESSION_OPEN_CONFLICT)
    )
}

/// Whether a dispatch was refused because the session it needed could not be
/// placed: the identity's pool is full and its overflow admits no more.
///
/// Asked of the **error the executor seam returned**, on exactly
/// [`session_open_conflicted`]'s terms and for its reason — the decision it
/// drives takes a node out of flight without a settlement, which must not be
/// reachable from anything a dispatch says about itself.
pub(crate) fn session_open_exhausted(error: &Error) -> bool {
    matches!(
        error,
        Error::Sibling { tool, message }
            if *tool == ONEVCS && message.starts_with(SESSION_OPEN_EXHAUSTED)
    )
}

/// Verify a session's work and publish it under its policy.
///
/// The answer is [`Publication`] — the sibling's own value — so *what happened*
/// is a case to match on rather than a sentence to read. A publication that did
/// not land is [`PublishOutcome::Failed`] and not an `Err`: the sibling draws the
/// line between a refused request and a publication that ran and did not land,
/// and this crate reads its line rather than a second one.
///
/// The title is checked here, where the request is built, because
/// [`Subject`]'s conversion is where the sibling checks it — a title too long to
/// be a commit subject is refused before a session's work is committed rather
/// than after. A title of `None` is the plan stating none: the sibling then
/// derives the subject from the branch's own conventional commits, which is a
/// better subject than anything this crate could compose about work it did not
/// do.
///
/// The body crosses as the prose it is. Nothing checks it, here or there — a
/// host places no shape on a change request's body, so there is no rule to hold
/// it to and inventing one would refuse a body the host would have taken. What
/// it is *not* is a node's `task`: that is the brief its agent was given, not a
/// description of what the branch turned out to hold, so a body is one that was
/// drafted from the diff or there is none.
///
/// `cancel` is the node's own token, asked by every phase of the publication that
/// waits — the host's checks, a merge the host was armed to perform, the
/// identity's merge queue — so a `cancel`, `drop` or `retry` of the node ends the
/// watch rather than waiting out its bound. A publication it stops answers
/// [`PublishOutcome::Failed`] of kind [`onevcs::FailureKind::Cancelled`], with the
/// branch on its remote and any change request open.
pub fn publish(
    token: &SessionToken,
    policy: Option<MergePolicy>,
    title: Option<&str>,
    body: Option<&str>,
    draft: Option<&DraftReason>,
    cancel: &crate::executor::CancellationToken,
    term_scope: &onevcs::TermScope,
) -> std::result::Result<Publication, PublishRefused> {
    let title = title
        .map(|title| title.parse::<Subject>().map_err(sibling))
        .transpose()
        .map_err(PublishRefused::Refused)?;
    // Held to the sibling's own rule where it is composed rather than where it
    // arrives, for [`Subject`]'s reason: a reason that would not render as itself
    // is refused before a session's work is committed against it.
    if let Some(reason) = draft {
        reason
            .checked()
            .map_err(|error| PublishRefused::Refused(refusal(error)))?;
    }
    moving_branches(|| {
        crate::spans::within("onevcs:publish_with_cancellation", || {
            onevcs::publish_with_cancellation(
                &providers(),
                token,
                &PublishRequest {
                    policy,
                    title,
                    body: body.map(str::to_owned),
                    draft: draft.cloned(),
                    term_scope: term_scope.clone(),
                    // First publications and missing-head-record fallbacks watch their checks.
                    defer_checks: false,
                    adopt: None,
                },
                &NodeCancellation(cancel),
            )
        })
    })
    .map_err(publication_refusal)
}

/// Push into a recorded review draft; watch it when this host lacks its branch record.
pub(crate) fn republish(
    token: &SessionToken,
    policy: Option<MergePolicy>,
    title: Option<&str>,
    body: Option<&str>,
    change: &str,
    cancel: &crate::executor::CancellationToken,
    term_scope: &onevcs::TermScope,
) -> std::result::Result<Publication, PublishRefused> {
    let subject = title
        .map(|title| title.parse::<Subject>().map_err(sibling))
        .transpose()
        .map_err(PublishRefused::Refused)?;
    let adopt = change
        .parse::<onevcs::Url>()
        .map_err(|error| PublishRefused::Refused(sibling(format!("review draft URL: {error}"))))?;
    let adopted = adopt.clone();
    let answer = moving_branches(|| {
        crate::spans::within("onevcs:publish_with_cancellation", || {
            onevcs::publish_with_cancellation(
                &providers(),
                token,
                &PublishRequest {
                    policy,
                    title: subject,
                    body: body.map(str::to_owned),
                    draft: None,
                    term_scope: term_scope.clone(),
                    defer_checks: true,
                    adopt: Some(adopt),
                },
                &NodeCancellation(cancel),
            )
        })
    });
    match answer {
        // A record naming another branch is the one refusal that must never fall back:
        // the change request is not this session's, and the planner decides.
        Err(onevcs::Error::Invalid { reason })
            if reason.contains("by this host's newest record of it") =>
        {
            Err(PublishRefused::NotThisDraft {
                change: adopted,
                reason,
            })
        }
        // This refusal proves that nothing was pushed. A different recorded
        // branch is a distinct refusal and must remain a planner-visible failure.
        Err(onevcs::Error::UnrecordedChangeHead { .. }) => {
            eprintln!("onepipeline: review draft {change} has no local head-branch record; watching its existing draft instead");
            publish(token, policy, title, body, None, cancel, term_scope)
        }
        answer => answer.map_err(publication_refusal),
    }
}

/// The node's cancellation, as the publication watch asks it.
///
/// A wrapper rather than an implementation on the token itself: the token is the
/// executor seam's public type, and the sibling's trait implemented on it would
/// publish a promise the contract does not make.
struct NodeCancellation<'a>(&'a crate::executor::CancellationToken);

impl onevcs::PublicationCancellation for NodeCancellation<'_> {
    fn is_cancelled(&self) -> bool {
        self.0.is_cancelled()
    }
}

/// A publication call `onevcs` did not answer with a publication.
///
/// Typed rather than composed into [`Error`], because one of the two routes the
/// node into a re-dispatch and the other settles it, and that decision is made
/// off `onevcs`'s own typed refusal rather than off any wording downstream of it.
#[derive(Debug)]
pub(crate) enum PublishRefused {
    /// The session holds its base's merge unfinished: it opened with the merge in
    /// progress and the worker did not conclude it. `onevcs` refuses that as a
    /// [`SyncConflict`](onevcs::Error::SyncConflict) before committing or pushing
    /// anything, so the branch is where the session found it and the next
    /// attempt, handed the conflict again, can answer it. Carries the sibling's
    /// own sentence.
    MergeUnfinished(String),
    /// A deferred republication refused because this host's newest record says the
    /// review draft carries another branch than the session's: not this session's
    /// change request, so nothing is pushed and nothing falls back to publishing it.
    /// Carries the change request and the sibling's own sentence.
    NotThisDraft {
        /// The change request the republication named.
        change: onevcs::Url,
        /// What the sibling said.
        reason: String,
    },
    /// Any other refusal of the call.
    Refused(Error),
}

impl std::fmt::Display for PublishRefused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::MergeUnfinished(reason) | Self::NotThisDraft { reason, .. } => {
                f.write_str(reason)
            }
            Self::Refused(error) => error.fmt(f),
        }
    }
}

/// A publication `onevcs` refused, classified off its typed error.
fn publication_refusal(error: onevcs::Error) -> PublishRefused {
    match &error {
        onevcs::Error::SyncConflict { .. } => PublishRefused::MergeUnfinished(error.to_string()),
        _ => PublishRefused::Refused(refusal(error)),
    }
}

/// The session's own change request — the one a publication of it would adopt —
/// as the host holds it now, or `None` when the host holds none.
///
/// Asked at the closeout, before anything is drafted, because it decides which
/// closeout this is: a session whose worker opened its change request as a draft,
/// or whose earlier attempt opened one, is finished off rather than published
/// beside — the description is *written onto* that change request and the same
/// publication lifts and lands it. The read is the sibling's `change show`, and
/// it never opens one.
///
/// **`Err` is the host not having answered**, which is a different fact from
/// *none*: a host that could not be asked has not said the session holds nothing,
/// and the caller says so and publishes as it always has rather than reading
/// silence as an answer.
pub fn session_change(token: &SessionToken) -> Result<Option<onevcs::SessionChange>> {
    crate::spans::within("onevcs:session_change", || {
        onevcs::session_change(&providers(), token)
    })
    .map_err(refusal)
}

/// Write a drafted description onto the session's own change request, and answer
/// with the change as the host holds it after the write.
///
/// The title is the node's, on every write, so the change request carries the
/// plan's subject whatever the worker opened it under — it is the squash subject
/// a `change-auto` merge lands under, and `onevcs` holds it to the repository's
/// own `commit-msg` hook exactly as it holds a publication's. It is checked here
/// where the request is built, for [`publish`]'s reason. The body crosses as the
/// prose it is, for the same reason a publication's does.
///
/// # Errors
///
/// The sibling's own refusal: a session holding no change request, a title the
/// hook turns down, or a host that would not take the write.
pub fn describe_change(
    token: &SessionToken,
    title: Option<&str>,
    body: &str,
    term_scope: &onevcs::TermScope,
) -> Result<onevcs::SessionChange> {
    let title = title
        .map(|title| title.parse::<Subject>().map_err(sibling))
        .transpose()?;
    crate::spans::within("onevcs:describe_change", || {
        onevcs::describe_change(
            &providers(),
            token,
            &onevcs::ChangeDescription {
                title,
                body: body.to_owned(),
                term_scope: term_scope.clone(),
            },
        )
    })
    .map_err(refusal)
}

/// Assemble, advance or confirm a node's stack base, as `onevcs stack-base` does.
///
/// The sibling's own answer, conflict included: a merge that stopped is left in
/// progress in the session [`onevcs::StackBaseOutcome::Conflicted`] names, for
/// the node's worker to conclude, and the same request made again then merges
/// what is left and pushes.
///
/// # Errors
///
/// The sibling's own refusal: a parent or root the origin does not have, a name
/// outside the stack-base namespace, a push the origin or the public boundary
/// turned down.
pub fn assemble_stack_base(request: &onevcs::StackBaseRequest) -> Result<onevcs::StackBase> {
    moving_branches(|| {
        crate::spans::within("onevcs:assemble_stack_base", || {
            onevcs::assemble_stack_base(&providers(), request)
        })
    })
    .map_err(refusal)
}

/// The word a node whose change request is held open as a **draft** settles on.
///
/// Its own outcome beside `change-open` rather than a shade of it, because the
/// two differ in the one fact every reader of a settlement acts on: an open change
/// can land and a draft cannot. Folded together, a fast-adoption node that stopped
/// short of merging its temporary git pin would report exactly as one that
/// published a change somebody is reviewing — which is the reading that let a git
/// pin become permanent in a base branch in the first place.
pub const DRAFTED: &str = "change-draft";

/// The word a node settles on when its work is finished and accepted, its
/// publication opens **no** change request, and a release it adopted early has
/// not happened yet — so its branch is kept unlanded on its identity's origin as
/// `complete-but-held` rather than squashed onto its base with the temporary pin
/// in it.
///
/// [`DRAFTED`]'s twin for `local-direct`: there is no change request to be a
/// draft, and the outcome says so rather than borrowing that word for a change
/// that does not exist.
pub const HELD_FOR_RELEASE: &str = "held-for-release";

/// The word a node settles on when its change request's required checks came back
/// green and it is **kept as a draft for its own user's review** — what `onevcs`'s
/// draft lifecycle answers under `change-open` with approvals required.
///
/// Its own word beside [`DRAFTED`] rather than a shade of it, because a reader acts
/// on the difference: this work is done — green, and waiting for the person who
/// dispatched it — where a `change-draft` is held back by a reason, and a
/// `change-open` is already asking the team for review.
pub const REVIEW_DRAFTED: &str = "change-review-draft";

/// A review draft pushed without a check watch, awaiting the next standings read.
pub(crate) const REVIEW_DRAFTED_UNCHECKED: &str = "change-review-draft-unchecked";

/// How a publication settles the node that made it.
///
/// This crate's own outcome vocabulary, which a plan's readers and `results`
/// render: `no-changes` is the name a node whose steps all declared no diff
/// already settles on, so a publication with nothing to publish reads the same
/// way rather than inventing a second word for it.
pub fn outcome_of(outcome: &PublishOutcome) -> &'static str {
    match outcome {
        PublishOutcome::Merged(_) => "merged",
        PublishOutcome::ChangeOpen(_) => "change-open",
        // Its own word and not `change-open`'s, because the two differ in the one
        // thing a reader acts on: a draft cannot land. See [`DRAFTED`].
        PublishOutcome::ChangeDraft(_) => DRAFTED,
        // Green and done, but not yet lifted: see [`REVIEW_DRAFTED`].
        PublishOutcome::ChangeReviewDraft(_) => REVIEW_DRAFTED,
        PublishOutcome::ChangeReviewDraftUnchecked(_) => REVIEW_DRAFTED_UNCHECKED,
        PublishOutcome::Queued(_) => "queued",
        PublishOutcome::NothingToPublish => "no-changes",
        PublishOutcome::Failed { kind, .. } => failure_of(*kind).outcome(),
    }
}

/// A publication failure a further attempt **by the agent** on the same branch
/// could answer.
///
/// A closed set and not a word, because these four *are* the vocabulary: each
/// one is a settlement the contract publishes, a routing decision this crate
/// makes, and a case a reader of a preserved failure switches on. Carried as a
/// string, a fifth spelling would be constructible everywhere one of these is —
/// in a settlement, in a re-dispatch's reason, in the roll-up a spent budget
/// writes — and every one of those is a word the contract does not name reaching
/// an operator as though it did.
///
/// Every one of them is the **tree** being rejected, which is why the answer to
/// each is a worker sent back to the branch that carries it. A push that reached
/// the remote and left only the read behind it unanswered is not one of those and
/// is [`Failure::Unread`] instead.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Preserving {
    /// A required check the host reports concluded red.
    ChecksFailed,
    /// The bound on watching the host elapsed with the change still outstanding.
    ChecksUnsettled,
    /// The publishing push was refused by the merge path.
    PushRejected,
    /// The base moved under the publication and the bounded resolve-and-requeue
    /// did not converge.
    SyncConflict,
}

impl Preserving {
    /// The word the node settles on.
    #[must_use]
    pub fn outcome(self) -> &'static str {
        match self {
            Self::ChecksFailed => "checks-failed",
            Self::ChecksUnsettled => "checks-unsettled",
            Self::PushRejected => "push-rejected",
            Self::SyncConflict => "sync-conflict",
        }
    }
}

/// One publication failure, as this crate settles and routes it.
///
/// The word and the routing are **one** value, because they are one judgement:
/// a failure this crate names is exactly a failure it knows what to do about,
/// and one it cannot name is the residual it can only report. Two fields would
/// permit the state that judgement rules out — a word of its own that is never
/// re-dispatched, which reads from every view as a failure that was routed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Failure {
    /// Its fix is *more work on the same branch* — a red check to make green, a
    /// conflict to resolve, a push a hook refused — and it settles under that
    /// failure's own word. The tree that was rejected is still there, so a
    /// worker sent back to it meets the thing that rejected it.
    Preserving(Preserving),
    /// The publishing push **reached the remote** and only the merge path behind
    /// it could not be read.
    ///
    /// Apart from [`Preserving`](Self::Preserving) because the fix is not more
    /// work: nothing about the tree was rejected, and a worker sent back to it
    /// would pay for a fresh clone and a fresh gate to re-push what the origin
    /// already carries. What is missing is one more **read of the host**, so this
    /// one is answered by a bounded re-read and settles under
    /// [`Failure::UNREAD`] only when that read is spent.
    Unread,
    /// The merge path refused the publishing push because **this host** is
    /// missing a tool or a credential one of its hooks needs, and said so on the
    /// one line [`onevcs::HOST_PREREQUISITE_MARKER`] begins.
    ///
    /// Neither of the two above, on purpose. Not [`Preserving`](Self::Preserving):
    /// the tree was not what refused, so a worker sent back to the branch meets
    /// the same refusal however it edits — which is exactly what happened before
    /// this arm existed, a whole publication budget spent on a hook that wanted
    /// one install on the host. Not [`Unread`](Self::Unread): the push never
    /// landed, so there is no merge path to re-read. It settles under
    /// [`Failure::HOST`], the word the dispatch layer already uses for a host
    /// that could not launch a dispatch, carrying the preserved branch, its head
    /// and the hook's own remediation, and is not dispatched again.
    HostPrerequisite,
    /// Nothing a further attempt could answer: a request `onevcs` refused at its
    /// trust boundary, a seam with no implementation, and a gate that ran on the
    /// tree as it stands all answer the same way however many times they are
    /// asked. It settles under [`Failure::RESIDUAL`].
    Terminal,
    /// The node's own `cancel`, `drop` or `retry` stopped the publication while
    /// it waited. Nothing rejected the tree and nothing was undone — the branch
    /// is on its remote and any change request is open — so it is neither sent
    /// back to a worker nor reported as a failure: the node settles
    /// [`Failure::CANCELLED`], the status every stopped dispatch settles under.
    Cancelled,
}

impl Failure {
    /// The word every failure with nothing to continue settles on.
    ///
    /// The one this crate settled *every* publication failure on before any of
    /// them were told apart, kept for exactly the kinds no continuation follows
    /// from — so no reader of it has to relearn anything.
    pub const RESIDUAL: &'static str = "publication-failed";

    /// The word a push that reached the remote settles on once the re-read of
    /// the merge path behind it is spent.
    ///
    /// The spelling it has always had: what changed is how the node is recovered,
    /// not what a reader of the settled node reads.
    pub const UNREAD: &'static str = "pushed-unverified";

    /// The word a push the merge path refused for a prerequisite **this host**
    /// is missing settles on.
    ///
    /// Deliberately the word [`crate::engine::INFRASTRUCTURE_FAILURE`] already
    /// is, and not a word of its own: both are the host — never the work —
    /// standing in the way, and a reader acts on them the same way, by fixing
    /// the host and asking again. The one other word two vocabularies share is
    /// `no-changes`, and `engine::tests::the_words_this_crate_publishes_are_one_vocabulary`
    /// names both sharings rather than letting a third arrive unnoticed.
    pub const HOST: &'static str = crate::engine::INFRASTRUCTURE_FAILURE;

    /// The word a publication its node's cancellation stopped settles on.
    ///
    /// The **status** a stopped dispatch settles under rather than an outcome of
    /// its own: the stop is the node's, not the publication's, and a reader of a
    /// node a `cancel` interrupted reads the same word wherever it was stopped.
    pub const CANCELLED: &'static str = "cancelled";

    /// The word the node settles on.
    #[must_use]
    pub fn outcome(self) -> &'static str {
        match self {
            Self::Preserving(preserving) => preserving.outcome(),
            Self::Unread => Self::UNREAD,
            Self::HostPrerequisite => Self::HOST,
            Self::Terminal => Self::RESIDUAL,
            Self::Cancelled => Self::CANCELLED,
        }
    }
}

/// Which failure a publication ended in, in this crate's own words.
///
/// Arm by arm rather than by a wildcard, deliberately: a kind the sibling adds
/// is a routing decision this crate has to make, and a wildcard would make it
/// silently — reporting a new failure as the residual and never re-dispatching
/// it, which is exactly the undifferentiated settlement this exists to end.
pub fn failure_of(kind: onevcs::FailureKind) -> Failure {
    use onevcs::FailureKind;
    match kind {
        FailureKind::ChecksFailed => Failure::Preserving(Preserving::ChecksFailed),
        FailureKind::ChecksUnsettled => Failure::Preserving(Preserving::ChecksUnsettled),
        FailureKind::PushRejected => Failure::Preserving(Preserving::PushRejected),
        FailureKind::SyncConflict => Failure::Preserving(Preserving::SyncConflict),
        // The push landed and only the *read* behind it did not, which is the
        // opposite of "nothing a further attempt could answer" — and equally not
        // one of the four above: the tree was never rejected, so what answers it
        // is another read of the host rather than another dispatch of the agent.
        FailureKind::PushedUnverified => Failure::Unread,
        // The merge path said, on the marker line, that the host is missing a
        // tool or a credential a hook needs. A refusal carrying no such line is
        // `PushRejected` above, and preserving; this one is routed apart from it
        // because no edit to the tree clears it — the fix is on the host — and
        // apart from `Unread` because nothing landed to re-read.
        FailureKind::HostPrerequisite => Failure::HostPrerequisite,
        // `Gate` is a kind no publication produces any more — `onevcs` 0.11.0
        // runs no gate — and it is routed rather than dropped because the
        // sibling still names it: an arm removed here would be a wildcard by
        // another name the day anything emits it again. Terminal beside the
        // other two, on the reading the kind was written for: a verdict on the
        // tree as it stands, which nothing this crate can do from here changes.
        FailureKind::Gate | FailureKind::Invalid | FailureKind::NotImplemented => Failure::Terminal,
        // The node's own token stopped the watch, which is a decision about the
        // node rather than a verdict on its tree: re-dispatching it would undo
        // the stop, and settling it failed would report a failure nobody judged.
        FailureKind::Cancelled => Failure::Cancelled,
    }
}

/// One piece of evidence a session's publication recorded, as a reader fetches
/// it.
///
/// A **pointer**, never the bytes: an artifact is a check's log or a conflict's
/// hunks, which is megabytes of somebody else's output, and what a diagnosis
/// carries is what to ask for it with. Both halves stay the types the envelope
/// they were read off carries them as, so nothing between that stream and the
/// note is a string this crate re-derived.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Evidence {
    /// Which part of the publication produced it — `onevcs`'s own kind, so
    /// naming one restates no vocabulary this crate does not own.
    pub kind: crate::event::EventKind,
    /// What `onevcs artifact cat` takes.
    pub id: crate::event::ArtifactId,
}

/// The evidence one session's publication recorded.
///
/// Read off the session's **own stream** and **unfiltered**, deliberately: this
/// is not a relay into the merged store but the node's own read of what its
/// publication left behind, and a launch that narrowed what it *ingests* did not
/// ask to be unable to diagnose a failure.
///
/// In stream order and **deduplicated**, because an artifact is stored once and
/// referenced from wherever the publication points at it: a note listing one id
/// twice reads as two runs of whatever produced it, and sends somebody looking
/// for the difference between them. `onevcs` 0.11.0 happens to reference each
/// artifact it stores from one record only — the two-record shape was the
/// `pre-push` gate's, whose verdict *was* the push's own output, and that gate is
/// gone — so nothing downstream of this crate holds the property. It is kept
/// because it is a property of the **note**, not of any one version of the
/// stream behind it.
pub fn evidence_in(token: &SessionToken) -> Vec<Evidence> {
    let mut evidence: Vec<Evidence> = Vec::new();
    for envelope in events(token, None) {
        for artifact in envelope.artifacts {
            let found = Evidence {
                kind: envelope.kind.clone(),
                id: crate::event::ArtifactId(artifact.id),
            };
            if !evidence.iter().any(|kept| kept.id == found.id) {
                evidence.push(found);
            }
        }
    }
    evidence
}

/// Whether the publication's change reached its base branch.
///
/// Read off **what the publication answered**, and off nothing else. The
/// repository's policy is not consulted here and must not be: a `change-direct`
/// or `change-auto` identity asks the host to land the change immediately, and
/// whether it did is the host's answer rather than the ask — a required check
/// still running, a branch protection rule, or a merge queue all leave the same
/// policy sitting at [`PublishOutcome::Queued`]. Deriving "landed" from the
/// policy would report exactly the state this distinction exists to expose.
///
/// [`PublishOutcome::Merged`] is the one landed case, and it is an observation:
/// `onevcs` produces it holding the commit the change reached its base at, from
/// git on the direct path and from the host's own answer on the change-request
/// one.
///
/// `None` where the node has no change of its own to land.
/// [`PublishOutcome::NothingToPublish`] is a branch whose base already carried
/// its content. [`PublishOutcome::Failed`] is here for totality rather than for
/// use: `crate::lifecycle` settles that case before it asks, under its own
/// `failed` status — which no reader mistakes for success, so qualifying it would
/// put a second word on a fact already stated. Both answer `None`, so the arm and
/// the early return agree if that ever changes.
///
/// Nothing here waits. A change request a person has to merge is reported as
/// unlanded and the round moves on; the run neither blocks nor polls for a merge
/// somebody else owns.
pub fn landing_of(outcome: &PublishOutcome) -> Option<crate::graph::Landing> {
    use crate::graph::Landing;
    match outcome {
        PublishOutcome::Merged(_) => Some(Landing::Landed),
        PublishOutcome::ChangeOpen(_)
        | PublishOutcome::ChangeDraft(_)
        | PublishOutcome::ChangeReviewDraft(_)
        | PublishOutcome::ChangeReviewDraftUnchecked(_)
        | PublishOutcome::Queued(_) => Some(Landing::Unlanded),
        // Settled as the residual, as `Failed` is: see [`outcome_of`].
        PublishOutcome::NothingToPublish | PublishOutcome::Failed { .. } => None,
    }
}

/// What a landing read taken **now** says about one branch.
///
/// Two cases, because there are two things that can happen: the sibling answered,
/// or the read refused. The answer is that library's own [`onevcs::Landed`],
/// carried whole rather than unpacked into a verdict and a sentence beside it —
/// so evidence that does not belong to an answer is unrepresentable, and this
/// crate holds no second account of what a landing is. Which of the three a
/// reader is shown is decided at the line that prints it, out of the same value.
///
/// The refusal is prose because it is somebody else's error, which is the one
/// thing here that has no type to be.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum LandingRead {
    /// `onevcs` decided it, and this is what it decided.
    Answered(onevcs::Landed),
    /// The read did not get an answer, and this is what refused.
    Refused {
        /// What could not decide it, on one line.
        because: String,
    },
}

impl LandingRead {
    /// Whether this read shows the work on its base: `onevcs` answered, and what
    /// it answered is landed. A refusal proves nothing either way.
    pub(crate) fn proves_landed(&self) -> bool {
        matches!(self, LandingRead::Answered(landed) if landed.is_landed())
    }
}

/// How many times this process has published or moved a branch, counted where it
/// happens — see [`moving_branches`].
///
/// One count for the whole process rather than one per repository: the seams
/// that move a branch name it by a session, a request or a worktree, and the
/// spelling of the repository there is not the spelling a node's `repo` gives a
/// landing question. A count keyed by one could miss a move made under the other,
/// and the miss is the one mistake a [`LandingPass`] exists not to make — serving
/// an answer a move has since changed. Moving any branch re-reads every
/// repository at its next question, which costs one read and never a wrong
/// answer.
static BRANCHES_MOVED: AtomicU64 = AtomicU64::new(0);

/// Run one of this crate's seams that publishes or moves a branch, and count the
/// move whatever the seam answered.
///
/// Counted after the seam returns, and on a refusal as well: a publication that
/// failed may still have pushed, and a [`LandingPass`] that read while the seam
/// was running took its snapshot before the count moved, so its next question
/// reads again.
pub(crate) fn moving_branches<R>(seam: impl FnOnce() -> R) -> R {
    let answer = seam();
    BRANCHES_MOVED.fetch_add(1, Ordering::SeqCst);
    answer
}

/// The landing answers the engine's **current reconcile pass** has read, shared by
/// every [`LandingPass`] in this process — the pass's own reads, the run's
/// close-out, and an attach stream rendering the run beside it.
///
/// Each of those opens a pass of its own, so without this they asked the same
/// repository the same question within moments of each other: on the e2e tier's
/// heaviest modules the close-out repeated a whole `onevcs::landing_statuses` a
/// render had just made, and the render repeated the close-out's, about 1,800
/// git processes in all.
///
/// An answer is taken from here only where reading it again could not answer
/// differently by anything this engine did, and no later than either consumer
/// already accepts:
///
/// * **Read in this pass** — after it began ([`pass_begins`]) and before the loop
///   began waiting for work ([`pass_waits`]), which empties this. So it is what
///   one batch of those reads at one instant inside the pass would have answered.
///   Every claim, wait and share names the pass open when its read began, and is
///   refused by any other: a read begun outside a pass, or in one that has since
///   ended, finishes answering from before the pass open now, and is shared with
///   nobody — `a_read_is_shared_only_with_the_pass_it_began_in` below, and
///   `tests/e2e/landing.rs`'s
///   `a_landing_read_begun_between_passes_is_not_the_close_out_s_answer`.
/// * **At the same move count** — this process has published or moved no branch
///   since ([`moving_branches`]); any such write retires every answer.
/// * **Inside [`crate::views::STREAM_READ_REUSE`]** of when it was read, the
///   window an attach stream and the close-out already take one another's reads
///   up within.
/// * **Answered**, never a refusal: a read that could not decide is asked again.
///
/// A read **in flight** is shared too: where two passes ask one branch at the same
/// moment — the close-out and the stream's render are commonly side by side — the
/// second waits for the first's answer rather than starting the same git, which is
/// exactly one read at one instant. It waits no longer than the reuse window, and
/// reads for itself if the first read refused or the pass ended meanwhile.
///
/// Nothing is held outside a pass: a process that never runs the reconcile loop
/// — `status`, `results`, `watch` — never opens one, and reads as it always has.
static PASS_READS: Mutex<Option<PassReads>> = Mutex::new(None);

/// Woken whenever [`PASS_READS`] changes, so a pass waiting on a read in flight
/// sees it land.
static PASS_READ_LANDED: std::sync::Condvar = std::sync::Condvar::new();

/// What [`PASS_READS`] holds while a pass is open.
#[derive(Debug, Default)]
struct PassReads {
    /// Which of the engine's passes this is, counted from one in this process.
    pass: u64,
    /// Each branch asked, by repository and branch.
    held: BTreeMap<Asked, Shared>,
}

/// One branch's landing as the open pass holds it, each at the move count it was
/// asked at.
#[derive(Debug)]
enum Shared {
    /// Read, at this moment, answering this.
    Read(u64, std::time::Instant, LandingRead),
    /// Being read by one pass now, which every other asks to wait for.
    Reading(u64),
}

fn pass_reads() -> std::sync::MutexGuard<'static, Option<PassReads>> {
    PASS_READS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// The engine's reconcile loop begins a pass: what it reads from here on may be
/// shared until it waits — see [`PASS_READS`]. Nothing an earlier pass read is.
pub(crate) fn pass_begins() {
    static PASSES_BEGUN: AtomicU64 = AtomicU64::new(0);
    *pass_reads() = Some(PassReads {
        pass: PASSES_BEGUN.fetch_add(1, Ordering::SeqCst) + 1,
        ..PassReads::default()
    });
    PASS_READ_LANDED.notify_all();
}

/// The engine's reconcile loop is waiting for work: no answer read before the wait
/// is shared after it — see [`PASS_READS`].
pub(crate) fn pass_waits() {
    *pass_reads() = None;
    PASS_READ_LANDED.notify_all();
}

/// The engine's pass open now, if one is — see [`PASS_READS`].
fn current_pass() -> Option<u64> {
    pass_reads().as_ref().map(|reads| reads.pass)
}

/// What the open pass says about one branch a pass is about to ask.
enum Claim {
    /// Already read, and shareable: this is the answer.
    Answered(LandingRead),
    /// Another pass is reading it now: wait for that with [`awaited_read`].
    Theirs,
    /// Read it: no pass is open, or this one is now marked as reading it.
    Mine,
}

/// Take up `asked` from the open pass, or mark it as being read by the caller.
///
/// `pass` is the engine pass open when the caller began asking — see
/// [`LandingPass::read`]. Only that pass is claimed in: where another has begun since,
/// or none was open, the caller reads for itself and shares nothing.
fn claim_read(asked: &Asked, pass: Option<u64>, moved: u64) -> Claim {
    let mut reads = pass_reads();
    let Some(reads) = reads.as_mut().filter(|reads| Some(reads.pass) == pass) else {
        return Claim::Mine;
    };
    match reads.held.get(asked) {
        Some(Shared::Read(read_at, when, read))
            if *read_at == moved && when.elapsed() < crate::views::STREAM_READ_REUSE =>
        {
            return Claim::Answered(read.clone());
        }
        Some(Shared::Reading(read_at)) if *read_at == moved => return Claim::Theirs,
        _ => {}
    }
    reads.held.insert(asked.clone(), Shared::Reading(moved));
    Claim::Mine
}

/// Wait for the read of `asked` another pass has in flight, and take its answer
/// up where it may be shared; `None` where the caller is to read it itself — that
/// read refused, a move or the pass's end retired it, or it took longer than the
/// reuse window.
fn awaited_read(asked: &Asked, pass: Option<u64>, moved: u64) -> Option<LandingRead> {
    let deadline = std::time::Instant::now() + crate::views::STREAM_READ_REUSE;
    let mut reads = pass_reads();
    loop {
        // Only from the pass the caller claimed in: one begun since holds nothing the
        // caller waited for.
        let open = reads.as_ref().filter(|reads| Some(reads.pass) == pass)?;
        match open.held.get(asked) {
            Some(Shared::Read(read_at, _, read)) if *read_at == moved => {
                return Some(read.clone());
            }
            Some(Shared::Reading(read_at)) if *read_at == moved => {}
            _ => return None,
        }
        let left = deadline.checked_duration_since(std::time::Instant::now())?;
        reads = PASS_READ_LANDED
            .wait_timeout(reads, left)
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .0;
    }
}

/// Hand what the caller read of `asked`, at `moved`, to the pass it was claimed in, and
/// wake whoever waits on it. A refusal is not shared: the claim is let go of, so a
/// waiter reads for itself.
///
/// Only into `pass`, the pass open when the caller began asking: a read that finishes
/// after that pass ended answers from before the one open now began — a ref moved
/// between the two is not in it — so it is shared with nobody, and a read begun
/// outside any pass never is.
fn share_read(asked: Asked, pass: Option<u64>, moved: u64, read: &LandingRead) {
    if let Some(reads) = pass_reads()
        .as_mut()
        .filter(|reads| Some(reads.pass) == pass)
    {
        if matches!(read, LandingRead::Answered(_)) {
            reads.held.insert(
                asked,
                Shared::Read(moved, std::time::Instant::now(), read.clone()),
            );
        } else if matches!(reads.held.get(&asked), Some(Shared::Reading(_))) {
            reads.held.remove(&asked);
        }
    }
    PASS_READ_LANDED.notify_all();
}

/// One landing question: the node it is asked for, the branch its work is on,
/// and the repository it is narrowed to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
// llmlint: ignore[invalid_states_unrepresentable] a node id, a branch and a repository are the plain strings every landing question in this crate already carries, for the reason `landing_now` records below: what the journal payload holds and what the sibling's own reference grammar takes. Each was checked where it entered.
pub(crate) struct Question<'a> {
    /// The node whose landing is being decided, which the read is counted
    /// against.
    pub(crate) node: &'a str,
    pub(crate) branch: &'a str,
    pub(crate) repo: Option<&'a str>,
}

/// The landing answers one **pass** has read — one render of a view, or one
/// reconcile pass of the driver — held per repository and branch for the rest of
/// that pass.
///
/// What it saves is the repository. [`onevcs::landing_statuses`] answers every
/// reference of one repository from one load of the registry and one resolution
/// of the repository, so a pass that asks its questions together pays for each
/// repository once however many of its nodes it decides; one asked alone pays
/// for its repository again.
///
/// Each answer is that branch's own, a refusal included: the sibling refuses one
/// reference without refusing the rest, and a refusal is undecided, never "not
/// landed". An answer is held only until this process publishes or moves a branch
/// — see [`moving_branches`] — after which the next question reads again. And it
/// never outlives the pass: a pass is dropped when its render or reconcile pass
/// ends, so the next one reads the repository afresh — except for what the
/// engine's current reconcile pass already read, which every pass in the process
/// shares on the terms [`PASS_READS`] sets.
#[derive(Debug, Default)]
pub(crate) struct LandingPass {
    /// Each answer, by repository and branch, beside the move count it was read
    /// at.
    held: Mutex<BTreeMap<Asked, (u64, LandingRead)>>,
}

/// What one landing answer is about: the repository it was narrowed to, and the
/// branch.
type Asked = (Option<String>, String);

thread_local! {
    /// The passes open on this thread, innermost last. A read asked outside any
    /// is a pass of its own.
    static PASSES: std::cell::RefCell<Vec<Arc<LandingPass>>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// A pass open on this thread, for as long as it is held.
pub(crate) struct Passing(());

/// Open a pass on this thread: every landing read asked on it until the
/// [`Passing`] is dropped shares its answers, and none asked after does.
///
/// Always a **new** pass, even inside another: a driver's close-out is not the
/// render around it, and an answer the render read is reused by the close-out only
/// on the terms [`PASS_READS`] sets for the engine's own pass. A render opens one
/// only where it is the outermost render.
pub(crate) fn passing() -> Passing {
    PASSES.with_borrow_mut(|passes| passes.push(Arc::default()));
    Passing(())
}

impl Drop for Passing {
    fn drop(&mut self) {
        PASSES.with_borrow_mut(|passes| {
            passes.pop();
        });
    }
}

/// The landings of a whole listing, read before a row of it is drawn: one pass every row
/// shares, so a repository several runs have work in is read once rather than once a run.
pub(crate) struct ListingPass(Arc<LandingPass>);

thread_local! {
    /// Whether this thread is drawing a row of a listing, whose pass is the listing's.
    static LISTING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Whether this thread is drawing a row of a [`ListingPass`]: a render opened inside one
/// reads through it rather than opening a pass of its own.
pub(crate) fn listing() -> bool {
    LISTING.get()
}

impl ListingPass {
    /// Read the landings every row will ask for, each repository once, side by side.
    pub(crate) fn read(asked: &[Question<'_>]) -> Self {
        let pass = Arc::<LandingPass>::default();
        pass.read(asked);
        Self(pass)
    }

    /// `draw` of each of `rows`, in order, over a few threads that share this pass.
    pub(crate) fn draw<T: Sync, R: Send>(
        &self,
        rows: &[T],
        draw: impl Fn(&T) -> R + Sync,
    ) -> Vec<R> {
        side_by_side(rows, listing_helpers(rows.len()), |row| {
            let outer = LISTING.replace(true);
            PASSES.with_borrow_mut(|passes| passes.push(Arc::clone(&self.0)));
            let _shared = Passing(());
            let drawn = draw(row);
            LISTING.set(outer);
            drawn
        })
    }
}

/// The pass this thread is in, or a pass of its own for a read asked outside one.
fn this_pass() -> Arc<LandingPass> {
    PASSES.with_borrow(|passes| passes.last().cloned().unwrap_or_default())
}

impl LandingPass {
    /// The answer to each of `asked`, in order.
    ///
    /// What this pass already holds at the current move count is handed back
    /// unread. The rest is read together — one [`onevcs::landing_statuses`] per
    /// repository, side by side across repositories — and a question naming no
    /// repository is read on its own, because the batch read needs one to share.
    /// A branch asked twice is read once, counted against the first node that
    /// asked it.
    pub(crate) fn read(&self, asked: &[Question<'_>]) -> Vec<LandingRead> {
        // A read a journey holds across the engine's pass boundary — see
        // `crate::ordering::landing_read_held`: a render's rather than the engine's,
        // begun while the engine is between passes.
        let reconciling = crate::rendercost::reconciling();
        let held_by_journey = !reconciling
            && crate::ordering::landing_read_held(asked.iter().map(|question| question.node));
        if held_by_journey {
            while current_pass().is_some() {
                std::thread::sleep(Duration::from_millis(5));
            }
        } else if reconciling {
            crate::ordering::pass_read_after_held();
        }
        // The pass these questions are asked in, taken with the move count: what this
        // reads is shared with that pass and no other — see [`share_read`].
        let pass = current_pass();
        let moved = BRANCHES_MOVED.load(Ordering::SeqCst);
        let key = |question: &Question<'_>| {
            (question.repo.map(str::to_owned), question.branch.to_owned())
        };
        let mut groups: Vec<(Option<&str>, Vec<Question<'_>>)> = Vec::new();
        // Asked by another pass of the engine's current pass at this moment, which
        // this one waits for rather than reads — see [`PASS_READS`].
        let mut theirs: Vec<Question<'_>> = Vec::new();
        let mut claimed: std::collections::BTreeSet<Asked> = std::collections::BTreeSet::new();
        {
            let mut held = self
                .held
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            for question in asked {
                if held
                    .get(&key(question))
                    .is_some_and(|(read_at, _)| *read_at == moved)
                {
                    continue;
                }
                // Read already in the engine's current pass, or being read now,
                // by another pass beside this one — see [`PASS_READS`].
                if !claimed.contains(&key(question)) {
                    match claim_read(&key(question), pass, moved) {
                        Claim::Answered(read) => {
                            held.insert(key(question), (moved, read));
                            continue;
                        }
                        Claim::Theirs => {
                            theirs.push(*question);
                            continue;
                        }
                        Claim::Mine => {
                            claimed.insert(key(question));
                        }
                    }
                }
                // One group per repository; a question naming none is a group of
                // its own, since there is no repository to share.
                let group = groups
                    .iter()
                    .position(|(of, questions)| match question.repo {
                        Some(_) => *of == question.repo,
                        None => of.is_none() && questions[0].branch == question.branch,
                    });
                match group {
                    Some(at) => {
                        let questions = &mut groups[at].1;
                        if !questions
                            .iter()
                            .any(|taken| taken.branch == question.branch)
                        {
                            questions.push(*question);
                        }
                    }
                    None => groups.push((question.repo, vec![*question])),
                }
            }
        }
        let within = crate::rendercost::within();
        let answered = side_by_side(&groups, helpers_for(groups.len()), |(repo, questions)| {
            let _adopted = within.adopted();
            read_repository(*repo, questions, moved)
        });
        if held_by_journey {
            crate::ordering::landing_read_step();
        }
        let mut held = self
            .held
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        for ((_, questions), reads) in groups.iter().zip(answered) {
            for (question, read) in questions.iter().zip(reads) {
                share_read(key(question), pass, moved, &read);
                held.insert(key(question), (moved, read));
            }
        }
        drop(held);
        if held_by_journey {
            crate::ordering::landing_read_step();
        }
        // Only after this pass's own reads are shared, so two passes each waiting
        // on what the other has in flight both get there.
        for question in theirs {
            if self
                .held
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .contains_key(&key(&question))
            {
                continue;
            }
            let read = awaited_read(&key(&question), pass, moved).unwrap_or_else(|| {
                let read = read_repository(question.repo, &[question], moved)
                    .pop()
                    .expect("one question is one answer");
                share_read(key(&question), pass, moved, &read);
                read
            });
            self.held
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .insert(key(&question), (moved, read));
        }
        let held = self
            .held
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        asked
            .iter()
            .map(|question| {
                held.get(&key(question))
                    .map(|(_, read)| read.clone())
                    .expect("every question asked was read or held")
            })
            .collect()
    }
}

/// Read the landings of `questions`, every one of them in `repo`, in one ask of
/// that repository.
///
/// Each read is counted against the node it was asked for, and the repository
/// once for all of them — see [`crate::rendercost::repository_asked`].
fn read_repository(repo: Option<&str>, questions: &[Question<'_>], moved: u64) -> Vec<LandingRead> {
    let pass = current_pass();
    for question in questions {
        let _deciding = crate::rendercost::deciding(question.node);
        crate::rendercost::landing_read_taken(question.branch, repo, pass, moved);
    }
    let reads = match repo {
        Some(repo) => {
            let references: Vec<&str> = questions.iter().map(|question| question.branch).collect();
            let answered = crate::spans::within("onevcs:landing_statuses", || {
                onevcs::landing_statuses(&references, repo)
            });
            match answered {
                Ok(each) if each.len() == references.len() => {
                    each.into_iter().map(read_of).collect()
                }
                // The sibling promises one answer per reference, so this is a
                // linked release breaking its own contract. Told to each question
                // as a refusal, because a short answer must never be read as some
                // other branch's. Untested by design: no linked library can be
                // made to break that promise from here, and the arm is one line.
                Ok(each) => {
                    let refused = read_of(Err(onevcs::Error::Invalid {
                        reason: format!(
                            "{} answer(s) to {} landing question(s)",
                            each.len(),
                            references.len()
                        ),
                    }));
                    vec![refused; references.len()]
                }
                // Refused whole only where every answer would have been this
                // refusal, so each question is told it.
                Err(refused) => vec![read_of(Err(refused)); references.len()],
            }
        }
        None => questions
            .iter()
            .map(|question| {
                read_of(crate::spans::within("onevcs:landing_status", || {
                    onevcs::landing_status(question.branch, None)
                }))
            })
            .collect(),
    };
    // Recorded after the read rather than inferred from it, so a build that asked
    // about a repository without reading a landing — or twice for one read — is
    // counted rather than assumed away.
    crate::rendercost::repository_asked(repo, questions.len());
    reads
}

/// Ask `onevcs` whether one branch's work has reached its base, as of now, in
/// the pass this thread is in — see [`LandingPass`].
///
/// [`onevcs::landing_status`] is the landing decision on that library's public
/// surface **on its own**, and [`onevcs::landing_statuses`] the same decision for
/// several references of one repository: neither takes a release target or reads
/// release configuration, and both answer every repository the same way — which
/// is what makes them askable of a run whose repository declares no release
/// target at all. The four tiers behind them are that library's, decided in one
/// place there, so this crate holds no second account of what a landing is.
///
/// The **branch** is the reference, because that is the spelling the sibling
/// resolves work by — see [`crate::release::Dependency::reference`], which asks
/// the same library the same way — and `repo` is the node's own repository,
/// which narrows a branch name two identities could both hold to the one this
/// run's work is in.
///
/// Asked alone, a question pays for its repository; a caller deciding several
/// nodes asks them together, through [`landings_now`] or [`LandingPass::read`],
/// so the pass pays for each repository once — see [`crate::rendercost`].
//
// llmlint: ignore-block[invalid_states_unrepresentable] a branch is the plain string every
// reference in this crate is, for the reason `crate::projection`'s `landing_commits`
// records: it is what the journal payload carries and what the sibling's own reference
// grammar takes. What could go wrong with an unchecked one is checked where it enters,
// by `usable`, which is what wrote every value that reaches this.
pub(crate) fn landing_now(node: &str, branch: &str, repo: Option<&str>) -> LandingRead {
    this_pass()
        .read(&[Question { node, branch, repo }])
        .pop()
        .expect("one question is one answer")
}
// llmlint: ignore-end[invalid_states_unrepresentable]

/// How the sibling's answer reaches a caller.
///
/// Split out so a refusal is provable without a repository: the two are not the
/// same answer, and a refusal read as "not landed" is the one mistake that sends
/// somebody to publish work the base already carries.
fn read_of(answered: onevcs::Result<onevcs::Landed>) -> LandingRead {
    match answered {
        Ok(landed) => LandingRead::Answered(landed),
        Err(refused) => LandingRead::Refused {
            because: crate::views::one_line(&format!("this host could not decide it: {refused}")),
        },
    }
}

/// The answer to each of `asked`, in order, asked together in the pass this thread
/// is in — see [`LandingPass::read`].
pub(crate) fn landings_of(asked: &[Question<'_>]) -> Vec<LandingRead> {
    this_pass().read(asked)
}

/// [`landing_now`] of each of `nodes` that `state` records a branch for, asked of
/// that branch in the node's own repository, and handed back by node in the order
/// asked — asked **together**, in the pass this thread is in, so each repository
/// is read once however many of `nodes` are its.
///
/// Each read is counted against the node it was asked for and the render or pass
/// the caller is inside, if any — see [`crate::rendercost::within`] — so a read
/// taken on another thread costs the render exactly what one taken in it would.
///
/// **One read per branch and repository**, however many of `nodes` name it: a
/// rework continues the branch of the node it replaced, so both name one branch in
/// one repository, and the sibling's answer is about that branch alone. The read
/// is counted against the first node asked that names it, and handed back for
/// every one.
pub(crate) fn landings_now(
    state: &crate::projection::RunState,
    nodes: &[&String],
) -> Vec<(String, LandingRead)> {
    // The node's own repository, so a branch name two identities both hold is
    // asked about the one this run's work is in.
    let asked: Vec<Question<'_>> = nodes
        .iter()
        .filter_map(|node| {
            let branch = state.branches.get(*node)?;
            let repo = state.graph.get(node).and_then(|node| node.repo.as_deref());
            Some(Question {
                node: node.as_str(),
                branch: branch.as_str(),
                repo,
            })
        })
        .collect();
    let read = this_pass().read(&asked);
    asked
        .iter()
        .zip(read)
        .map(|(question, read)| (question.node.to_owned(), read))
        .collect()
}

/// `held`, answering as well each of `nodes` that names the branch and repository
/// a node of `held` names — the rule [`landings_now`] reads by, for answers
/// already in hand.
pub(crate) fn sharing_work<T: Clone>(
    state: &crate::projection::RunState,
    nodes: &[&String],
    mut held: BTreeMap<String, T>,
) -> BTreeMap<String, T> {
    let work = |node: &str| {
        let branch = state.branches.get(node)?;
        let repo = state.graph.get(node).and_then(|node| node.repo.as_deref());
        Some((branch.as_str(), repo))
    };
    for node in nodes {
        if held.contains_key(*node) {
            continue;
        }
        let Some(named) = work(node) else {
            continue;
        };
        let shared = held
            .iter()
            .find(|(other, _)| work(other) == Some(named))
            .map(|(_, answer)| answer.clone());
        if let Some(answer) = shared {
            held.insert((*node).clone(), answer);
        }
    }
    held
}

/// How many threads besides the caller's [`side_by_side`] starts for `reads`: as
/// many as the host has cores, counting the caller's, and never more than there
/// are reads to share.
fn helpers_for(reads: usize) -> usize {
    std::thread::available_parallelism()
        .map_or(1, std::num::NonZeroUsize::get)
        .min(reads)
        .saturating_sub(1)
}

/// How many helpers a listing of `runs` runs reads and draws its rows with: a few, since a
/// row is a handful of small files and more threads than that wait on each other.
pub(crate) fn listing_helpers(runs: usize) -> usize {
    helpers_for(runs).min(3)
}

/// `read` of each of `items`, in order, taken by the calling thread and as many as
/// `helpers` more, each taking the next item not yet taken until none is left.
///
/// The caller reads too, and a helper the host will not start is one fewer pair
/// of hands rather than a refusal: every item is read whatever number started.
pub(crate) fn side_by_side<T: Sync, R: Send>(
    items: &[T],
    helpers: usize,
    read: impl Fn(&T) -> R + Sync,
) -> Vec<R> {
    let next = std::sync::atomic::AtomicUsize::new(0);
    let answers = std::sync::Mutex::new(Vec::with_capacity(items.len()));
    let reading = || loop {
        let at = next.fetch_add(1, Ordering::Relaxed);
        let Some(item) = items.get(at) else {
            return;
        };
        let answer = read(item);
        answers
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push((at, answer));
    };
    std::thread::scope(|scope| {
        for _ in 0..helpers {
            // Not started is one fewer helper: the queue is the same queue either way.
            let _ = std::thread::Builder::new().spawn_scoped(scope, reading);
        }
        reading();
    });
    let mut answers = answers
        .into_inner()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    answers.sort_by_key(|(at, _)| *at);
    answers.into_iter().map(|(_, answer)| answer).collect()
}

/// The nodes whose publication left its work on the origin with the merge path
/// unread, and how many times this run has asked again about each.
///
/// `crate::graph` holds their dependents rather than skipping them, and a hold
/// nothing lifts stops a run just as surely — so this is what lifts it. Bounded
/// by [`HOLD_ASKS`], and asked only about a node actually holding something.
#[derive(Debug, Default)]
pub(crate) struct UnreadMergePaths {
    /// Keyed by the type that *is* a node identity rather than by the string one
    /// spells: every key here came from a node in this run's graph, and
    /// [`crate::graph::NodeRef`] is what carries that past the boundary.
    asking: BTreeMap<crate::graph::NodeRef, Asking>,
}

/// How many times one node's unread merge path is asked about again.
///
/// Deliberately not [`crate::engine::merge_path_reads`]: that one is a
/// publication holding a session open, so it is small, while nothing is occupied
/// by waiting here. Twelve at the default interval is a minute of holding, which
/// is a host outage's timescale — and a merge a *person* performs is not
/// something a run waits for at all.
const HOLD_ASKS: std::num::NonZeroU32 = match std::num::NonZeroU32::new(12) {
    Some(asks) => asks,
    None => unreachable!(),
};

/// How one node's asking has gone.
///
/// The count rides both cases, so a landing this run never asked for cannot be
/// recorded.
#[derive(Debug, Clone, Copy)]
enum Asking {
    /// Asked this many times, and no landing shown yet.
    Unanswered(std::num::NonZeroU32),
    /// `onevcs` showed the change reaching its base, on the last of this many
    /// asks.
    Landed(std::num::NonZeroU32),
}

impl Asking {
    fn asks(self) -> std::num::NonZeroU32 {
        match self {
            Self::Unanswered(asks) | Self::Landed(asks) => asks,
        }
    }
}

impl UnreadMergePaths {
    /// How long to leave between asks: the publication's own first backoff,
    /// because it is the same question about the same host and how patient a run
    /// is with a merge path should not need saying twice.
    pub(crate) fn every(&self) -> Duration {
        crate::engine::merge_path_backoff()
    }

    /// The nodes still worth asking about: settled with their work on the origin,
    /// holding at least one dependent, and neither answered nor asked out.
    pub(crate) fn watching(
        &self,
        state: &crate::projection::RunState,
        statuses: &BTreeMap<String, crate::graph::NodeStatus>,
    ) -> Vec<crate::graph::NodeRef> {
        let budget = HOLD_ASKS.get();
        state
            .graph
            .iter()
            // A node identity leaving the graph's own scope is carried as one
            // rather than as a field anybody could put anything in.
            .filter_map(crate::graph::NodeRef::of)
            .filter(|node| {
                statuses.get(node.as_str()) == Some(&crate::graph::NodeStatus::Failed)
                    && state.outcomes.get(node.as_str()).map(String::as_str)
                        == Some(Failure::UNREAD)
                    && match self.asking.get(node) {
                        None => true,
                        Some(Asking::Unanswered(asks)) => asks.get() < budget,
                        Some(Asking::Landed(_)) => false,
                    }
            })
            .filter(|node| {
                state
                    .graph
                    .dependents_of(node.as_str())
                    .iter()
                    .any(|dependent| {
                        statuses.get(dependent) == Some(&crate::graph::NodeStatus::Blocked)
                    })
            })
            .collect()
    }

    /// Put every landing this run has been shown back onto the state it belongs
    /// to.
    ///
    /// Every pass rather than once where it was read, because the loop re-folds
    /// the whole state from the journal each time a node settles and this is not
    /// in the journal. Reports whether the state had lost one.
    pub(crate) fn apply(&self, state: &mut crate::projection::RunState) -> bool {
        let mut restored = false;
        for (node, _) in self
            .asking
            .iter()
            .filter(|(_, asking)| matches!(asking, Asking::Landed(_)))
        {
            let already = state
                .landings
                .insert(node.as_str().to_owned(), crate::graph::Landing::Landed);
            restored |= already != Some(crate::graph::Landing::Landed);
        }
        restored
    }

    /// Ask `onevcs` again about each of them, and record every landing it can
    /// show.
    ///
    /// The answer goes onto the run's own state rather than into its journal, for
    /// the reason `crate::engine`'s cross-DAG resolution does the same: it is a
    /// read of something this run does not write, so a fresh driver re-derives it
    /// rather than inheriting a claim it cannot check. Reports whether anything
    /// became decidable.
    pub(crate) fn read_again(
        &mut self,
        run: &str,
        state: &mut crate::projection::RunState,
        watching: &[crate::graph::NodeRef],
    ) -> bool {
        let mut lifted = false;
        for node in watching {
            // Every ask is counted, whatever it answers: the budget is on the
            // asking rather than on the answers, so a host that never comes back
            // is bounded by the same number a host that does is.
            let asks = self
                .asking
                .get(node)
                .map_or(std::num::NonZeroU32::MIN, |asking| {
                    asking.asks().saturating_add(1)
                });
            self.asking.insert(node.clone(), Asking::Unanswered(asks));
        }
        // Asked together, as one pass of the driver: each repository is read once
        // however many of its nodes are held — see [`LandingPass`]. Each in the
        // node's own repository, so a branch name two identities both hold is
        // asked about the one this run's work is in.
        let nodes: Vec<String> = watching
            .iter()
            .map(|node| node.as_str().to_owned())
            .collect();
        let asked: Vec<&String> = nodes.iter().collect();
        let read = {
            let _pass = crate::rendercost::rendering(crate::rendercost::Rendered::Reconcile, run);
            let _passing = passing();
            landings_now(state, &asked)
        };
        for (id, read) in read {
            if !read.proves_landed() {
                continue;
            }
            let Some(node) = watching.iter().find(|node| node.as_str() == id) else {
                continue;
            };
            let asks = self
                .asking
                .get(node)
                .map_or(std::num::NonZeroU32::MIN, |asking| asking.asks());
            self.asking.insert(node.clone(), Asking::Landed(asks));
            lifted = true;
        }
        let _ = self.apply(state);
        lifted
    }
}

/// Where a human reads the change a publication produced, when there is one.
///
/// A change request that is open, or that the host is holding, names its URL. A
/// `local-direct` merge has no change request at all, and a change request the
/// *host* merged is [`PublishOutcome::Merged`], which carries the commit rather
/// than the URL — see the `onevcs` proposal in `docs/contract-divergences.md`.
pub fn change_url(outcome: &PublishOutcome) -> Option<String> {
    match outcome {
        PublishOutcome::ChangeOpen(url)
        | PublishOutcome::ChangeDraft(url)
        | PublishOutcome::ChangeReviewDraft(url)
        | PublishOutcome::ChangeReviewDraftUnchecked(url)
        | PublishOutcome::Queued(url) => Some(url.to_string()),
        PublishOutcome::Merged(_)
        | PublishOutcome::NothingToPublish
        | PublishOutcome::Failed { .. } => None,
    }
}

/// One read of an open session's own record: the sibling's own value, carrying
/// the worktree its dispatches work in and the base its branch is measured
/// against. Read once, because a second read at publication would ask a question
/// already answered on a path where the answer cannot have changed.
///
/// Its values are taken as that record states them. A record is `onevcs`'s own
/// state, written under its occupancy lease when it cut this session; a session's
/// **stream** is the untrusted one — a log any process holding the token appends
/// to — and what this crate reads off one is checked where it enters, by
/// [`DispatchSession::read_from`].
///
/// A read, not a claim: [`onevcs::session`] takes no lease, commits nothing, and
/// reclaims nothing, so asking where a session is working cannot disturb it —
/// unlike `adopt`, which commits whatever the worktree holds behind an
/// incomplete-step marker.
///
/// `None` when the record cannot be read, which leaves the caller to open a
/// session as it would have. The second and later dispatches of one lifecycle
/// node run in the worktree it names; they must **not** open a session of their
/// own, because `onevcs` cuts each session its own clone and opening a second one
/// reclaims the first's workspace. Both are recorded in
/// `docs/contract-divergences.md`.
pub fn working_session(token: &SessionToken) -> Option<Session> {
    crate::spans::within("onevcs:session", || onevcs::session(&providers(), token))
        .map(|record| record.session)
        .map_err(|error| {
            eprintln!(
                "onepipeline: cannot read session {}'s record: {error}",
                token.0
            );
            error
        })
        .ok()
}

/// Put one branch on its identity's origin, as `onevcs preserve` does.
///
/// The repository is the node's own `repo`, read exactly as the sibling reads
/// one; the answer is the sibling's [`onevcs::Preserved`] or its own refusal in
/// its own words. Nothing about which outcome is wanted is decided here — that
/// the identity has no origin is as much an answer as a push.
pub fn preserve_branch(
    repo: &str,
    branch: &str,
    term_scope: &onevcs::TermScope,
) -> std::result::Result<onevcs::Preserved, String> {
    moving_branches(|| {
        crate::spans::within("onevcs:preserve", || {
            onevcs::preserve(&onevcs::PreserveRequest {
                repo: repo.to_owned(),
                branch: branch.to_owned(),
                term_scope: term_scope.clone(),
            })
        })
    })
    .map_err(|refusal| refusal.to_string())
}

/// The word a [`onevcs::Preservation`] travels as, which is the sibling's own
/// `branch-preserved` spelling and the one a settlement records.
pub fn preservation_word(outcome: onevcs::Preservation) -> &'static str {
    match outcome {
        onevcs::Preservation::Pushed => "pushed",
        onevcs::Preservation::AlreadyOnOrigin => "already-on-origin",
        onevcs::Preservation::NoRemote => "no-remote",
    }
}

/// Read a word [`preservation_word`] wrote back, or `None` for one it never
/// writes — a journal is a file a person can edit, and an unknown word is no
/// answer at all rather than some answer.
pub fn preservation_of(word: &str) -> Option<onevcs::Preservation> {
    [
        onevcs::Preservation::Pushed,
        onevcs::Preservation::AlreadyOnOrigin,
        onevcs::Preservation::NoRemote,
    ]
    .into_iter()
    .find(|outcome| preservation_word(*outcome) == word)
}

/// The commit a session's worktree has checked out, read before the session
/// closes so that a branch whose preservation is refused can still be named at
/// the commit its work stands at.
///
/// Run in the session's own worktree, for the reason [`level_with_base`] runs
/// there (`docs/contract-divergences.md` entry 35). `None` where git could not
/// answer, or answered with something this crate will not carry.
pub fn worktree_head(worktree: &std::path::Path) -> Option<String> {
    let output = std::process::Command::new("git")
        .args(["rev-parse", "--verify", "HEAD^{commit}"])
        .current_dir(worktree)
        .stdin(std::process::Stdio::null())
        .timed_output()
        .ok()
        .filter(|output| output.status.success())?;
    usable(String::from_utf8_lossy(&output.stdout).trim())
}

/// Release a session's worktree and its occupancy lease.
///
/// Closing is best-effort on the failure path: a node that already failed must
/// not be reported as a different failure because its cleanup also failed.
pub fn session_close(token: &SessionToken) -> Result<Session> {
    moving_branches(|| {
        crate::spans::within("onevcs:close_session", || {
            onevcs::close_session(&providers(), token)
        })
    })
    .map_err(refusal)
}

/// Commit a sealed session's pending work in its own clone and answer the complete
/// tree to screen before it is released.
pub(crate) fn prepare_release(token: &SessionToken) -> Result<onevcs::Candidate> {
    crate::spans::within("onevcs:prepare_release", || {
        onevcs::prepare_release(&providers(), token)
    })
    .map_err(refusal)
}

/// Hand only the screened `tree` across a sealed session's boundary, as one new
/// commit on its base carrying `message`. `Ok(None)` is onevcs's `candidate-changed`:
/// the worktree changed after `tree` was prepared, and nothing was released.
pub(crate) fn release_session(
    token: &SessionToken,
    tree: &str,
    message: &onevcs::ReleaseMessage,
) -> Result<Option<onevcs::Released>> {
    match moving_branches(|| {
        crate::spans::within("onevcs:release_session", || {
            onevcs::release_session(&providers(), token, tree, message)
        })
    }) {
        Ok(released) => Ok(Some(released)),
        Err(error) if error.to_string().contains("candidate-changed") => Ok(None),
        Err(error) => Err(refusal(error)),
    }
}

/// The commit one session's branch was last recorded at, when `onevcs` recorded
/// one.
///
/// Read off the session's **own stream**, and off nothing else, for the reason
/// [`change_opened_in`] gives: what a branch is at is the repository side's
/// business, and a second route to it here would be git regrown in the
/// composition layer. `commit-preserved` is the record that carries it —
/// `onevcs` emits one, holding the branch and the `sha`, wherever it commits a
/// session's worktree onto the branch that outlives it.
///
/// It is what a settlement names when it says the branch may carry finished
/// work: a branch alone sends a reader to a ref, and the commit sends them to the
/// tree.
///
/// `None` when nothing recorded one, when the record names no usable commit, and
/// equally when the stream cannot be read — the caller settles exactly as it
/// would have, because an unreadable record is not evidence of a branch nobody
/// committed to. A caller that has to tell those apart asks [`session_tip`],
/// which is what this reads and collapses.
pub fn branch_head_in(token: &SessionToken) -> Option<String> {
    match session_tip(token) {
        SessionTip::At(commit) => Some(commit.as_str().to_owned()),
        SessionTip::Unmoved | SessionTip::Unknown => None,
    }
}

/// A session's branch found **level** with its base: every commit on it is one
/// the base already carries, and the worktree holds nothing to commit.
///
/// Read off the worktree the session opened, *before* a publication is spent on
/// it — the drafting dispatch and the push both — and split on the one fact the
/// ahead-count alone cannot say: whether this dispatch **wrote** a commit the
/// branch still carries. Two situations are zero commits ahead and the two are
/// opposite endings. A dispatch that wrote no commit left an empty branch, and a
/// node that did not declare it expected that has a modelling error nobody would
/// otherwise see; a dispatch that wrote a commit the base then took — an agent
/// that pushed to the base itself — is the second reading `engine::NO_CHANGES`
/// documents, a legitimate success. `crate::lifecycle` settles the two apart.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LevelBranch {
    /// The branch the worktree has checked out.
    pub branch: String,
    /// What it was measured against: the base's remote-tracking copy where the
    /// clone carries one, and the local base otherwise — the same ref the
    /// sibling's own publication compares against.
    pub base: String,
    /// What this dispatch wrote to the branch, as far as the worktree's own
    /// record says. See [`level_with_base`] for the evidence.
    pub wrote: Wrote,
}

/// What a dispatch wrote to a level branch: the one distinction that decides
/// its settlement, named rather than carried as a flag.
///
/// Movement alone is neither: a worker that fast-forwarded or reset its branch
/// onto a commit the base already had moved `HEAD` and wrote nothing, and a
/// report that the base carried what it committed would be false. Nor is a
/// commit an earlier dispatch wrote in the same worktree, which a session taken
/// up again still remembers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wrote {
    /// No commit of this dispatch's is on the branch: it wrote none, or reset
    /// away what it wrote.
    Nothing,
    /// A commit this dispatch wrote is on the branch — and so, the branch being
    /// level, already on the base.
    ACommitTheBaseCarries,
}

/// Whether one entry of the worktree's `HEAD` reflog records a commit being
/// **written** there, read off the subject git itself stamps on the entry.
///
/// Git names the action that moved `HEAD` on every entry: `commit: …` and its
/// `(amend)`, `(initial)` and `(merge)` forms, `cherry-pick: …`, `am: …`, a
/// `rebase (pick): …` that replays one, and a `merge …`/`pull …` that was not a
/// fast-forward — each of which created the commit the entry points at. A
/// `reset`, a `checkout`, a fast-forward, and a `rebase (start)`/`(finish)` moved
/// `HEAD` onto a commit that already existed, and are not that.
// llmlint: ignore[changed_behavior_has_e2e] `git commit`, a fast-forward and a reset are
// driven end to end by `tests/e2e/lifecycle.rs`'s three level-branch journeys and
// `tests/e2e/session_reuse.rs`'s stranded retry — the acts a worker double performs. The
// other spellings here are git's own for the same act, and each is driven over **real
// git** in this module's `a_level_branch_is_told_by_a_commit_written_here_and_not_by_movement_alone`,
// so the subject matched is the one git stamps rather than one written out; a journey per
// git verb would prove git's reflog rather than this crate.
fn reflog_entry_wrote_a_commit(subject: &str) -> bool {
    let subject = subject.trim();
    if subject.starts_with("commit")
        || subject.starts_with("cherry-pick")
        || subject.starts_with("am:")
    {
        return true;
    }
    if let Some(rest) = subject.strip_prefix("rebase") {
        return !["(start)", "(finish)", "(abort)"]
            .iter()
            .any(|phase| rest.trim_start().starts_with(phase));
    }
    (subject.starts_with("merge") || subject.starts_with("pull"))
        && !subject.ends_with("Fast-forward")
}

/// Hold until the clock has left the second `began` fell in.
///
/// The reflog [`level_with_base`] reads is stamped in whole seconds, so a commit
/// written in the second a dispatch began cannot be told, by its stamp, from one
/// written just before the dispatch did. Waiting that second out before the
/// dispatch's first session opens is what makes the boundary exact: every entry
/// stamped in that second or earlier was there before this dispatch, and every
/// one it writes is stamped later. At most a second, once per node, and only
/// where a session is about to open — which is also the one place it matters.
/// A `began` the clock cannot place waits for nothing; the read that follows
/// then takes the epoch as its boundary, and credits everything.
pub fn wait_out_the_second(began: std::time::SystemTime) {
    let Ok(since) = began.duration_since(std::time::UNIX_EPOCH) else {
        return;
    };
    // A second the clock cannot represent is one it will never reach either.
    let Some(next) =
        std::time::UNIX_EPOCH.checked_add(Duration::from_secs(since.as_secs().saturating_add(1)))
    else {
        return;
    };
    while let Ok(remaining) = next.duration_since(std::time::SystemTime::now()) {
        if remaining.is_zero() {
            break;
        }
        std::thread::sleep(remaining);
    }
}

/// Where a session's branch stands against its base, asked of the worktree
/// `onevcs` opened for it.
///
/// `Some` only for a branch this read can prove level: a worktree with
/// **nothing to commit** — the sibling commits whatever a worktree holds at
/// publication, so a tree holding a change is a commit the branch is about to
/// gain, and one holding none it cannot commit at all — whose head is an
/// ancestor of the base, with every read that decides it answered. Anything else is `None`, and
/// the caller publishes exactly as it always has: a read git would not answer is
/// not evidence about the branch, and settling a node on it either way would be
/// a report nobody could stand behind.
///
/// The evidence that this dispatch wrote a commit is the worktree's own `HEAD`
/// reflog, which git writes for every move of `HEAD` there, stamps with the
/// clock, and names the action that made — see [`reflog_entry_wrote_a_commit`].
/// Only the entries stamped **after the second `began` fell in** are this
/// dispatch's: `onevcs` cuts every session its own non-bare clone and adds the
/// worktree fresh, but a session it takes up again for a later dispatch keeps
/// the worktree and its reflog, and what an earlier dispatch wrote there is not
/// what this one did. The stamp is whole seconds, so the boundary is a second
/// rather than an instant, and [`wait_out_the_second`] is what makes it exact —
/// the caller holds its first session open until that second has passed. A
/// commit counts only while the branch still carries it: one written and then
/// reset away is not on the base whatever the reflog says.
///
/// This crate runs git itself here, inside a session and against the worktree
/// and base the session's own record names; why that is the one place it may is
/// `docs/contract-divergences.md` entry 35.
pub fn level_with_base(
    worktree: &std::path::Path,
    base: &str,
    began: std::time::SystemTime,
) -> Option<LevelBranch> {
    let git = |args: &[&str]| -> Option<String> {
        let output = std::process::Command::new("git")
            .args(args)
            .current_dir(worktree)
            .stdin(std::process::Stdio::null())
            .timed_output()
            .map_err(|error| {
                eprintln!(
                    "onepipeline: cannot run `git {}` in {}: {error}",
                    args.join(" "),
                    worktree.display()
                );
            })
            .ok()?;
        if !output.status.success() {
            eprintln!(
                "onepipeline: `git {}` in {} exited {}: {}",
                args.join(" "),
                worktree.display(),
                output.status.code().unwrap_or(-1),
                crate::views::one_line(&String::from_utf8_lossy(&output.stderr))
            );
            return None;
        }
        Some(String::from_utf8_lossy(&output.stdout).trim().to_owned())
    };
    // Clean means *nothing to commit*, read by content rather than off `git
    // status --porcelain`, which answers off the stat cache: a tracked file whose
    // size changed is `M` to it before any byte is compared. Under
    // `core.autocrlf=true` — Git for Windows' system default — a checkout writes
    // a text file with CRLF, and a worker rewriting it with LF and the very
    // content the base carries leaves a file status calls modified, `git diff`
    // finds identical once normalised, and `git commit` refuses with nothing to
    // commit. Publishing that tree is a commit the sibling cannot write and a
    // failure nobody caused; the branch is level. `git diff --quiet HEAD` is the
    // content comparison over every tracked path, staged or not — exit 1 is
    // git's answer "different", and only a refusal to answer exits higher — and
    // the untracked files are asked for separately, since no diff lists them.
    match std::process::Command::new("git")
        .args(["diff", "--quiet", "HEAD", "--"])
        .current_dir(worktree)
        .stdin(std::process::Stdio::null())
        .timed_output()
    {
        Ok(compared) if compared.status.success() => {}
        Ok(compared) if compared.status.code() == Some(1) => return None,
        Ok(refused) => {
            eprintln!(
                "onepipeline: `git diff --quiet HEAD --` in {} exited {}: {}",
                worktree.display(),
                refused.status.code().unwrap_or(-1),
                crate::views::one_line(&String::from_utf8_lossy(&refused.stderr))
            );
            return None;
        }
        Err(error) => {
            eprintln!(
                "onepipeline: cannot run `git diff --quiet HEAD --` in {}: {error}",
                worktree.display()
            );
            return None;
        }
    }
    if !git(&["ls-files", "--others", "--exclude-standard"])?.is_empty() {
        return None;
    }
    let remote = format!("origin/{base}");
    // Counted against the base's remote-tracking ref where the worktree carries
    // one, and against the local base where it does not — the ordinary case for a
    // repository with no remote. Asked as one count of the tracking ref first,
    // rather than a `for-each-ref` to see whether it is there and then the count:
    // a ref that is not there is the one answer that sends this to the local base,
    // and it costs that one process more.
    let (compared, ahead) = match ahead_of(worktree, &remote) {
        Some(Ahead::Counted(ahead)) => (remote, ahead),
        Some(Ahead::NoSuchRef) => (
            base.to_owned(),
            git(&["rev-list", "--count", &format!("{base}..HEAD"), "--"])?,
        ),
        None => return None,
    };
    if ahead.parse::<u64>().ok()? != 0 {
        return None;
    }
    // Every commit the reflog says was written here since this dispatch began,
    // that the branch still carries. Each line is the entry's stamp as seconds
    // — `%gd` under `--date=unix` is `HEAD@{<seconds>}` — the commit it moved
    // `HEAD` to, and the entry's own subject, which is the action; the three are
    // split on spaces a stamp and a commit name never contain. A stamp this
    // build cannot read leaves the entry out: it is not evidence either way.
    //
    // Strictly after the second `began` fell in. The stamp is whole seconds, so
    // an entry from that second could be either side of the boundary; at-or-after
    // took it as this dispatch's, and credited a retry with the commit the run it
    // took the worktree from had written moments before — a stop and a retry
    // land within one second on a fast host, which `tests/e2e/session_reuse.rs`'s
    // stranded retry met on a hosted runner. Strictly-after is exact because the
    // caller waited that second out before its first session opened, so nothing
    // this dispatch wrote is stamped in it; the unit test drives the boundary
    // through git's own clock, and that journey drives it over a real stop.
    let began = began
        .duration_since(std::time::UNIX_EPOCH)
        .map(|since| since.as_secs())
        .unwrap_or(0);
    let written: Vec<String> = git(&["log", "-g", "--date=unix", "--format=%gd %H %gs", "HEAD"])?
        .lines()
        .filter_map(|line| {
            let (stamp, rest) = line.split_once(' ')?;
            let (sha, subject) = rest.split_once(' ')?;
            let stamped: u64 = stamp
                .strip_prefix("HEAD@{")?
                .strip_suffix('}')?
                .parse()
                .ok()?;
            (stamped > began && reflog_entry_wrote_a_commit(subject)).then(|| sha.to_owned())
        })
        .collect();
    let mut wrote = Wrote::Nothing;
    for sha in &written {
        // Exit 1 is git's answer "not an ancestor", which the closure reports as
        // a refusal; only a refusal to answer at all leaves the read undecided,
        // and that one exits higher than 1.
        match std::process::Command::new("git")
            .args(["merge-base", "--is-ancestor", sha, "HEAD"])
            .current_dir(worktree)
            .stdin(std::process::Stdio::null())
            .timed_output()
        {
            Ok(answered) if answered.status.success() => {
                wrote = Wrote::ACommitTheBaseCarries;
                break;
            }
            Ok(answered) if answered.status.code() == Some(1) => {}
            _ => return None,
        }
    }
    let branch = git(&["rev-parse", "--abbrev-ref", "HEAD"])?;
    Some(LevelBranch {
        branch,
        base: compared,
        wrote,
    })
}

/// What counting `HEAD`'s commits past one ref answered.
enum Ahead {
    /// The count git printed.
    Counted(String),
    /// The worktree carries no such ref.
    NoSuchRef,
}

/// How many commits `HEAD` carries that `reference` does not, in `worktree` —
/// or that it carries no `reference` at all, which `git show-ref` tells apart from
/// any other refusal. `None` where git answered neither.
fn ahead_of(worktree: &std::path::Path, reference: &str) -> Option<Ahead> {
    let run = |args: &[&str]| {
        std::process::Command::new("git")
            .args(args)
            .current_dir(worktree)
            .stdin(std::process::Stdio::null())
            .timed_output()
            .map_err(|error| {
                eprintln!(
                    "onepipeline: cannot run `git {}` in {}: {error}",
                    args.join(" "),
                    worktree.display()
                );
            })
            .ok()
    };
    let range = format!("refs/remotes/{reference}..HEAD");
    let counted = run(&["rev-list", "--count", &range, "--"])?;
    if counted.status.success() {
        return Some(Ahead::Counted(
            String::from_utf8_lossy(&counted.stdout).trim().to_owned(),
        ));
    }
    // Only on a refusal, which is rare: whether the ref is simply absent, the one
    // refusal that is an answer.
    let present = run(&[
        "show-ref",
        "--verify",
        "--quiet",
        &format!("refs/remotes/{reference}"),
    ])?;
    if present.status.code() == Some(1) {
        return Some(Ahead::NoSuchRef);
    }
    eprintln!(
        "onepipeline: `git rev-list --count {range} --` in {} exited {}: {}",
        worktree.display(),
        counted.status.code().unwrap_or(-1),
        crate::views::one_line(&String::from_utf8_lossy(&counted.stderr))
    );
    None
}

/// A commit value this crate will carry.
///
/// A newtype and never a bare `String`, because [`usable`] is what stands
/// between a recorded sha and a settlement, a view, and an event payload — and a
/// variant holding a `String` puts that value back where anything could
/// construct one that never passed it. [`Commit::of`] is the only constructor
/// and it *is* that check, so a `Commit` in hand is a commit this crate renders
/// rather than one it is about to have to re-examine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Commit(String);

impl Commit {
    /// The commit `sha` names, or `None` where this crate will not carry it.
    pub(crate) fn of(sha: &str) -> Option<Self> {
        usable(sha).map(Self)
    }

    /// The commit as a settlement, a view, and an event payload spell it.
    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }
}

/// Where a session left the branch that outlives it, as far as its own stream
/// says.
///
/// Three cases and not an `Option`, because the absence [`branch_head_in`]
/// answers with is two facts that a caller comparing one attempt with the next
/// must not read as one: a session that committed nothing left the branch
/// exactly where it stood, and a stream nothing could read says nothing about
/// where the branch stands at all.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionTip {
    /// `commit-preserved` named this commit, so the branch stands at it.
    At(Commit),
    /// The stream was read and carries no commit this session made. `onevcs`
    /// commits a session's worktree only where it holds something to commit, so
    /// the session added nothing and the branch stands where it stood.
    Unmoved,
    /// Nothing is known: the stream could not be read, or the commit it named is
    /// not one this crate will carry. **Never** read as
    /// [`Unmoved`](Self::Unmoved) — an unreadable record is not evidence of a
    /// branch nobody committed to.
    Unknown,
}

/// Read that off the session's stream.
///
/// The stream is opened **and read** here rather than through [`events`], which
/// answers a read it could not perform with the empty batch a readable and empty
/// stream also gives: telling those two apart is the whole of what this adds.
/// Both refusals count — a stream that would not open, and a batch
/// [`EventStream::read`] turned down over one line it could not parse.
///
/// The commit is checked where it enters, by [`Commit::of`], for the reason
/// [`landing_commit_of`] is: a commit is rendered into a settlement, a view, and
/// an event payload, and one carrying a control character forges a row wherever
/// it lands. One that fails that check is [`Unknown`](SessionTip::Unknown) and
/// not [`Unmoved`](SessionTip::Unmoved) — a session that recorded a commit did
/// commit, whatever this crate can do with the value.
pub fn session_tip(token: &SessionToken) -> SessionTip {
    let Some(mut stream) = opened(token, None) else {
        return SessionTip::Unknown;
    };
    let batch = match stream.read() {
        Ok(batch) => batch,
        Err(error) => {
            eprintln!(
                "onepipeline: cannot read session {}'s events: {error}",
                token.0
            );
            return SessionTip::Unknown;
        }
    };
    let preserved = kind_of(onevcs::EventKind::CommitPreserved);
    // The last one wins: a session that committed twice was left at the second.
    // llmlint: ignore-block[changed_behavior_has_e2e] the only change here is what a stream
    // whose final line is torn answers, and a torn line exists only between two writes of
    // one record by `onevcs` — a library this crate links, with no subprocess boundary a
    // journey could hold that instant at. Reaching it end to end would mean the suite
    // truncating a live session's stream underneath the binary, which is a fixture and not
    // a user's journey. The unit test beside this reads real stream files through the real
    // `onevcs` reader, and the one consumer, `lifecycle.rs`'s republication comparison, is
    // unchanged and keeps its own journeys.
    let Some(envelope) = batch
        .into_iter()
        .rev()
        .find(|envelope| envelope.kind == preserved)
    else {
        return SessionTip::Unmoved;
    };
    // llmlint: ignore-end[changed_behavior_has_e2e]
    envelope
        .payload
        .get("sha")
        .and_then(|sha| sha.as_str())
        .and_then(Commit::of)
        .map_or(SessionTip::Unknown, SessionTip::At)
}

/// The commit a session's publication last put on its own branch at the origin,
/// when it put one there.
///
/// Read off the session's own stream, as [`change_opened_in`] reads its change
/// request: the last accepted `push` of the branch carrying the `head` `onevcs`
/// records on a push of the publication's own branch. What the origin was given
/// is the branch's head, whatever the worktree's own `HEAD` says — a publication
/// that merged its base again as it synced pushes a commit the worktree never
/// held. `None` when nothing was pushed, or the stream cannot be read.
pub(crate) fn pushed_head_in(token: &SessionToken) -> Option<String> {
    events(token, None)
        .iter()
        .rev()
        .filter(|envelope| is_push(&envelope.kind))
        .filter(|envelope| {
            envelope
                .payload
                .get("accepted")
                .and_then(|accepted| accepted.as_bool())
                == Some(true)
        })
        .find_map(|envelope| envelope.payload.get("head").and_then(|head| head.as_str()))
        .and_then(usable)
}

/// The change request one session's work reached, when it reached one.
///
/// Read off the session's **own stream**, which is where `onevcs` records a
/// change request as it opens one — `change-opened` carries the URL. That is the
/// only source this crate may ask: which host answers for a repository, and how
/// a change request is addressed on it, are that library's business, and a
/// second route to the same fact here would be host knowledge regrown in the
/// composition layer.
///
/// It matters because the engine is not the only thing that publishes from a
/// session: a dispatch that runs `onevcs publish` in its own final turn opens a
/// change request the engine's publication step never ran, and the record of it
/// is on this stream either way.
///
/// The URL is **validated where it enters**, through the parser `onevcs`
/// re-exports for exactly this — a session's stream is a file on disk that any
/// process holding the token appends to, so its payload is external input here
/// however trusted its usual writer is. A value that is not an absolute URL is
/// no change request a reviewer can open, and putting one on a settlement would
/// hand every reader of that node something to follow that goes nowhere.
///
/// `None` when nothing opened one, when the record names no readable URL, and
/// equally when the stream cannot be read — the caller settles exactly as it
/// would have, because an unreadable record is not evidence of a change nobody
/// opened.
pub fn change_opened_in(token: &SessionToken) -> Option<String> {
    let opened = kind_of(onevcs::EventKind::ChangeOpened);
    // The last one wins: a session that opened a change request, closed it, and
    // opened another names the one it ended with.
    events(token, None)
        .iter()
        .rev()
        .find(|envelope| envelope.kind == opened)
        .and_then(|envelope| envelope.payload.get("url"))
        .and_then(|url| url.as_str())
        // llmlint: ignore-block[changed_behavior_has_e2e] no invocation a user can type
        // reaches the refusal this line makes. The only producer of a `change-opened` is
        // `onevcs`, which builds the payload from its own `Url` — so a record naming
        // something that is not one can only come from a stream a hand-written line was
        // appended to, and writing that line would make this suite an oracle for a
        // payload nothing produces, which is the weakness `crates/testfakes` exists to
        // avoid. The two answers a producer *can* give are both driven end to end in
        // `tests/e2e/lifecycle.rs`: a change request that was opened, and a stream this
        // build cannot read a record off at all.
        .and_then(|url| onevcs::Url::parse(url.trim()).ok())
        // llmlint: ignore-end[changed_behavior_has_e2e]
        .map(|url| url.to_string())
}

/// Whether **this session** recorded opening its change request as a draft —
/// which is a worker that ran `onevcs publish --draft` in its worktree.
///
/// Read off the session's own stream, for [`change_opened_in`]'s reason: the
/// `change-drafted` a draft publication records is the one fact that says who
/// held the change request. A change request the host holds as a draft with no
/// such record on this session's stream was drafted by an earlier session of the
/// same branch — an attempt this one continues — and its worker did nothing of
/// the kind. Asked before this crate's own publication, so the record that
/// publication may go on to write is never mistaken for the worker's.
///
/// `false` when nothing recorded one, and equally when the stream cannot be
/// read: an unreadable record is not evidence of a worker's draft.
pub fn change_drafted_in(token: &SessionToken) -> bool {
    let drafted = kind_of(onevcs::EventKind::ChangeDrafted);
    events(token, None)
        .iter()
        .any(|envelope| envelope.kind == drafted)
}

/// Whether **this session's** publication lifted its draft before any required
/// check had run on it, **and warned** that it did — `draft-lifted-early` with
/// `warned: true`.
///
/// `onevcs` lifts a draft early only once its grace window has passed with its
/// required checks absent or skipped **and nothing on its head still running**: no
/// check the host reports there, required or not, is incomplete, and the host's
/// `head_activity` names no work in progress — or, where the host will not answer
/// that, the checks alone say so. A required check gated by `needs:` on jobs still
/// running therefore holds the draft rather than lifting it.
///
/// Read off the session's own stream for [`change_drafted_in`]'s reason. An identity
/// whose rules say `drafts: {warn_on_early_lift: false}` records the lift with
/// `warned: false`, and that is the operator having asked not to be told, so it
/// answers `false` here too. `false` as well where the stream cannot be read.
pub fn lifted_early_in(token: &SessionToken) -> bool {
    let early = kind_of(onevcs::EventKind::DraftLiftedEarly);
    events(token, None).iter().any(|envelope| {
        envelope.kind == early
            && envelope
                .payload
                .get("warned")
                .and_then(serde_json::Value::as_bool)
                == Some(true)
    })
}

/// The required checks **this session's** publication settled with as skipped —
/// the names a `checks-settled` whose `verdict` is `passed-with-skipped` carries.
///
/// A skipped check is one the host's merge path accepted without it having run, so
/// it is never read as passed: the node's settlement names it. Empty where no such
/// record was written, where its `verdict` is `passed`, and where the stream cannot
/// be read; a name that is not a string is not a name and is left out.
pub fn skipped_required_in(token: &SessionToken) -> Vec<String> {
    let settled = kind_of(onevcs::EventKind::ChecksSettled);
    let mut skipped: Vec<String> = events(token, None)
        .iter()
        .filter(|envelope| {
            envelope.kind == settled
                && envelope
                    .payload
                    .get("verdict")
                    .and_then(serde_json::Value::as_str)
                    == Some("passed-with-skipped")
        })
        .filter_map(|envelope| envelope.payload.get("skipped")?.as_array().cloned())
        .flatten()
        .filter_map(|name| name.as_str().map(str::to_owned))
        .collect();
    skipped.sort();
    skipped.dedup();
    skipped
}

/// The sessions holding one repository's workspaces, as `onevcs` reports them.
///
/// The same enumeration the launch interlock reads, asked of one repository:
/// what a node waiting to dispatch into an occupied workspace is waiting for.
///
/// An empty list is a workspace nothing holds. A repository this host cannot
/// answer for is the **error**, and the two are deliberately not the same value:
/// a view never reports an unmeasured thing as a measured nothing, and rendering
/// "nobody could be asked" as "nothing holds it" is what would tell a supervisor
/// to stop looking for what a node is waiting on. The caller renders the
/// refusal rather than deciding for itself what it meant.
pub fn holders_of(repo: &str) -> std::result::Result<Vec<onevcs::SessionHolder>, String> {
    crate::spans::within("onevcs:session_holders", || onevcs::session_holders(repo)).map_err(
        |error| {
            eprintln!("onepipeline: cannot read the session holders of {repo}: {error}");
            error.to_string()
        },
    )
}

/// One session's stream, read from the start of what this reader has not seen.
///
/// `None` when the stream cannot be opened or a line of it cannot be read. That
/// is a publication with no *evidence* rather than a publication that did not
/// happen — the node's own settlement stands — but a silent gap in the merged
/// store is what makes a later reader think nothing happened, so it is said out
/// loud.
fn opened(token: &SessionToken, filter: Option<&EventFilter>) -> Option<EventStream> {
    let filter = match filter.map(sibling_filter).transpose() {
        Ok(filter) => filter.unwrap_or_default(),
        Err(error) => {
            eprintln!(
                "onepipeline: cannot follow session {}'s events: {error}",
                token.0
            );
            return None;
        }
    };
    match EventStream::open_filtered(token, filter) {
        Ok(stream) => Some(stream),
        Err(error) => {
            eprintln!(
                "onepipeline: cannot read session {}'s events: {error}",
                token.0
            );
            None
        }
    }
}

/// One envelope the sibling handed over, as this crate's own.
///
/// `onevcs` declares its own vocabulary over the `onemessagebus` core and this
/// crate declares its own, so the two are no longer one Rust type: the crossing
/// is the wire shape they share by contract, exactly as `src/agentgraph.rs`
/// crosses a graph's. Through `Serialize`/`Deserialize` rather than field by
/// field, because the wire shape *is* the contract — a direct copy would be a
/// second reading of a schema the sibling owns, and would silently drop the
/// first field it added. `tests/contract.rs`'s drift check holds the two shapes
/// to each other, so a producer that moved is a refusal here rather than a
/// value quietly lost.
///
/// What crosses keeps everything its producer wrote: `stream`, `seq`, `source`,
/// kind, phase and labels, unchanged.
fn relayed(envelope: onevcs::Envelope) -> Result<Envelope> {
    let value = serde_json::to_value(envelope)
        .map_err(|error| sibling(format!("serializing session event: {error}")))?;
    serde_json::from_value::<Envelope>(value)
        .map_err(|error| sibling(format!("reading session event: {error}")))
}

/// The next batch of a stream, for relaying into the merged one.
///
/// Each envelope crosses through [`relayed`]. One that does not cross — a source
/// word outside this crate's closed set, a field a newer `onevcs` added that
/// this build has no place for — is **reported, naming the session and why, and
/// the rest of the batch is still relayed**. A silent drop is what makes a later
/// reader of the merged store think nothing happened, and refusing the whole
/// batch over one record would throw away the publication around it.
///
/// [`EventStream::read`] refuses a whole batch over one line it cannot parse, and
/// its cursor has already moved past that line — so a refusal here is events
/// lost, not events deferred. It is reported for that reason and the follow keeps
/// reading: the alternative is to stop relaying a live publication over one
/// record.
fn next_batch(stream: &mut EventStream, token: &SessionToken) -> Vec<Envelope> {
    let read = match stream.read() {
        Ok(events) => events,
        Err(error) => {
            eprintln!(
                "onepipeline: cannot read session {}'s events: {error}",
                token.0
            );
            return Vec::new();
        }
    };
    read.into_iter()
        .filter_map(|envelope| {
            let described = format!("{} seq {}", envelope.kind.0, envelope.seq);
            match relayed(envelope) {
                Ok(envelope) => Some(envelope),
                Err(error) => {
                    eprintln!("{}", relay_refusal(token, &described, &error));
                    None
                }
            }
        })
        .collect()
}

/// What a relay says about an envelope that did not cross.
///
/// One function so the sentence has one source: `next_batch` prints it, and
/// `an_envelope_that_does_not_cross_is_reported_and_the_batch_around_it_is_relayed`
/// asserts on it. `described` is the envelope's own kind and `seq`, which is what
/// lets a reader find the line in the session's stream.
fn relay_refusal(token: &SessionToken, described: &str, error: &Error) -> String {
    format!(
        "onepipeline: cannot relay session {}'s {described}: {error}",
        token.0
    )
}

/// A session's own event stream, for relaying into the merged one.
pub fn events(token: &SessionToken, filter: Option<&EventFilter>) -> Vec<Envelope> {
    let Some(mut stream) = opened(token, filter) else {
        return Vec::new();
    };
    next_batch(&mut stream, token)
}

/// This crate's filter, as the sibling's own type.
///
/// The filter is handed to `onevcs` as a **value** rather than as a spec each
/// source parses again, which is what its filtered constructor takes — so this
/// is the one conversion, and it crosses at the wire shape the two types share
/// by contract rather than field by field, so a field one of them grows and the
/// other has not is a refusal here rather than a value silently dropped.
fn sibling_filter(filter: &EventFilter) -> Result<onevcs::EventFilter> {
    let document = serde_json::to_string(filter).map_err(|error| Error::Sibling {
        tool: "onevcs",
        message: format!("rendering the event filter: {error}"),
    })?;
    serde_json::from_str(&document).map_err(|error| Error::Sibling {
        tool: "onevcs",
        message: format!("`onevcs` refused the event filter: {error}"),
    })
}

/// The phase the sibling stamps on an event of one of its kinds.
///
/// For the envelopes this crate writes *beside* the sibling's own records about
/// one session: they carry the sibling's kind, so they carry the phase that
/// library puts that kind in rather than a second classification made here.
/// `None` for the one kind whose phase its producer decides — a push, which this
/// crate never records. `Phase` is **`onevcs`'s own type**, re-exported by
/// [`crate::vocabulary`], so what the sibling answers is this crate's value with
/// no conversion between — the one part of a relayed envelope that needs none.
fn phase_of_kind(kind: onevcs::EventKind) -> Option<crate::event::Phase> {
    <crate::event::Phase as onevcs::PhaseOf>::of(kind)
}

/// A kind as the sibling spells it on the wire.
///
/// Through `onevcs`'s own serializer rather than an arm per variant: how a kind
/// is spelled is the sibling's to decide, and a table here would be a second
/// copy of a vocabulary this crate does not own — which is what
/// `src/AGENTS.md` forbids and what let a double script a kind the sibling has
/// never emitted.
pub(crate) fn kind_of(kind: onevcs::EventKind) -> crate::event::EventKind {
    let wire = serde_json::to_value(kind)
        .ok()
        .and_then(|value| value.as_str().map(str::to_string))
        // `EventKind` is a fieldless enum serialized as a string, so this arm is
        // unreachable today. It carries the variant's own name rather than
        // panicking, because losing a relay thread is a worse answer than an
        // unfamiliar kind in the store.
        .unwrap_or_else(|| format!("{kind:?}"));
    crate::event::EventKind(wire)
}

/// Whether `kind` is `of` as [`kind_of`] spells it, that spelling derived once into
/// `wire`: the fold asks these of every record it reads, and deriving it serializes.
fn is_kind_of(
    kind: &crate::event::EventKind,
    of: onevcs::EventKind,
    wire: &'static std::sync::OnceLock<crate::event::EventKind>,
) -> bool {
    *kind == *wire.get_or_init(|| kind_of(of))
}

/// How often a follow asks the stream for what has been appended since.
const FOLLOW_POLL: Duration = Duration::from_millis(20);

/// How often a follow asks whether its session has closed.
///
/// Far less often than it reads the stream, because the two cost different
/// things: a read of the stream is a file read, and the question is
/// [`onevcs::session`], which runs `git` about ten times in the session's
/// clone to answer it. What ends a follow is [`Follower::finish`], called before
/// the close; this is only what ends one whose session something else closed,
/// so asking it every pass bought nothing but those processes — on a host where
/// starting one is slow, a core's worth for every session open, and still a
/// third of one when asked every second. Five seconds is the longest a follow
/// outlives a close made elsewhere.
const FOLLOW_CLOSED_ASK: Duration = Duration::from_secs(5);

/// A session's own event stream, followed as `onevcs` writes it.
///
/// Read *once at settlement*, a lifecycle node's push, change request, check
/// polling, and merge are one opaque blocking call: every record appears at
/// once, when it is over — and that stretch is the longest wall-clock segment
/// the node has. This is the same stream read as it grows,
/// through [`EventStream`], which hands back only what has been appended since
/// the last read.
///
/// `None` when the session's stream cannot be opened at all. That is a
/// publication nobody is watching rather than a publication with no record, so
/// it is said out loud and the caller reads the stream once instead.
pub fn follow(
    token: &SessionToken,
    filter: Option<&EventFilter>,
    sink: Box<dyn Fn(Envelope) + Send>,
) -> Option<Follower> {
    let mut stream = opened(token, filter)?;

    let progress: Arc<Mutex<Watermarks>> = Arc::new(Mutex::new(Watermarks::default()));
    let reached = Arc::clone(&progress);
    let stop = Arc::new(AtomicBool::new(false));
    let stopping = Arc::clone(&stop);
    let followed = token.clone();
    let reader = std::thread::Builder::new()
        .name(format!("onevcs-{}-events", token.0))
        .spawn(move || {
            let mut asked = std::time::Instant::now();
            loop {
                // Read *before* asking whether the session closed, so a record
                // written between the two is relayed on the next pass rather than
                // lost to a follow that stopped one read early.
                for envelope in next_batch(&mut stream, &followed) {
                    if let Ok(mut reached) = reached.lock() {
                        reached.reached(&envelope);
                    }
                    sink(envelope);
                }
                if stopping.load(Ordering::SeqCst) {
                    return;
                }
                if asked.elapsed() >= FOLLOW_CLOSED_ASK {
                    if settled(&followed) {
                        return;
                    }
                    asked = std::time::Instant::now();
                }
                std::thread::sleep(FOLLOW_POLL);
            }
        });
    match reader {
        Ok(reader) => Some(Follower {
            reader: Some(reader),
            stop,
            progress,
        }),
        Err(error) => {
            eprintln!(
                "onepipeline: cannot follow session {}'s events: {error}",
                token.0
            );
            None
        }
    }
}

/// Whether a session has been released, which is what ends a follow.
///
/// A session whose record cannot be read is treated as settled: a follow that
/// kept reading a stream nobody will ever close is a thread this process would
/// never collect. **Said out loud**, the way [`working_session`] says it: the
/// sibling refuses an unreadable record rather than answering that no such
/// session is open, and a follow that ended because this host could not read the
/// record is not a follow that ended because the session closed. Ending it is
/// still the safe direction; ending it in silence is what leaves a reader
/// thinking the stream ran out.
fn settled(session: &SessionToken) -> bool {
    match crate::spans::within("onevcs:session", || onevcs::session(&providers(), session)) {
        Ok(record) => record.lifecycle == Lifecycle::Closed,
        Err(error) => {
            eprintln!(
                "onepipeline: cannot read session {}'s record, so the follow of its stream ends \
                 here: {error}",
                session.0
            );
            true
        }
    }
}

/// How far a reader got into each stream it relayed from.
///
/// The `seq` rather than a count, because that is what says which records are
/// still unread: `onevcs` numbers a stream monotonically from one and resumes
/// the series in the next process that writes to it, so the highest `seq`
/// relayed is exactly the point a second reader continues from.
///
/// Per **stream**, and that is load-bearing rather than tidy. Reading one
/// session hands back records of more than one stream: the session's own, and —
/// since `onevcs` joined the identity's release record to the session whose
/// landing it names — that repository's releases, numbered in a series of their
/// own over every session in it. One high-water mark over both would let the
/// higher series hide the lower one's next record, which is a relayed record
/// lost, and would make the per-stream `seq` gaps a consumer detects loss
/// through describe two producers at once.
#[derive(Debug, Default, Clone)]
pub struct Watermarks {
    /// The highest `seq` relayed, per producing stream.
    reached: BTreeMap<String, u64>,
}

impl Watermarks {
    /// The marks a run's own store already stands at.
    ///
    /// Folded from what was relayed rather than tracked beside it, so what stops
    /// a record being relayed twice is the record. A driver reads the same marks
    /// off its run's checkpoint ([`of_streams`](Self::of_streams)); this is the
    /// fold that reading is held equal to.
    #[cfg(test)]
    pub fn of_relayed(envelopes: &[Envelope]) -> Self {
        let mut marks = Self::default();
        for envelope in envelopes {
            marks.reached(envelope);
        }
        marks
    }

    /// The marks each stream stands at, as already counted.
    pub(crate) fn of_streams(reached: BTreeMap<String, u64>) -> Self {
        Self { reached }
    }

    /// Record that one envelope was relayed.
    pub fn reached(&mut self, envelope: &Envelope) {
        self.reached
            .entry(envelope.stream.clone())
            .and_modify(|seq| *seq = (*seq).max(envelope.seq))
            .or_insert(envelope.seq);
    }

    /// Whether one envelope is past the mark its own stream stands at.
    ///
    /// A stream nothing has been relayed from is entirely unread, so its first
    /// record passes: not a bare `0`, which a producer numbering from zero would
    /// be indistinguishable from and whose first record a reader would skip.
    #[must_use]
    pub fn beyond(&self, envelope: &Envelope) -> bool {
        self.reached
            .get(&envelope.stream)
            .is_none_or(|seq| envelope.seq > *seq)
    }
}

/// Whether one relayed envelope is the record a session's stream ends with.
///
/// Spelled through `onevcs`'s own serializer rather than as a literal, for
/// [`kind_of`]'s reason: the vocabulary is the sibling's, and a second copy of it
/// here is one that goes stale the release the sibling renames a kind — and this
/// is the kind a settlement is *checked* against, so a stale copy would report
/// every session as having ended without its terminator.
#[must_use]
pub fn is_terminator(envelope: &Envelope) -> bool {
    envelope.kind == kind_of(onevcs::EventKind::SessionClosed)
}

/// One session's stream, being followed.
///
/// Dropping one ends the follow. Not every caller reaches a settlement — a node
/// whose next step needs a person holds its session *open* for them, and returns
/// — and a follow left behind there is a thread nothing would ever collect,
/// reading a stream nobody is waiting for.
#[derive(Debug)]
pub struct Follower {
    /// Taken by [`finish`](Follower::finish), so a drop after one has nothing
    /// left to wait on.
    reader: Option<std::thread::JoinHandle<()>>,
    /// Set to end the follow without waiting for the session to close.
    stop: Arc<AtomicBool>,
    progress: Arc<Mutex<Watermarks>>,
}

impl Drop for Follower {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
    }
}

impl Follower {
    /// Stop following, and say how far into the stream it got.
    ///
    /// Called *before* `session close`, and the flag rather than the close is
    /// what ends it. `onevcs` refuses to release a session any live process is
    /// working inside its run root, and asking whether the session closed is a
    /// library call that shells out to `git` in that session's clone — so a
    /// follow still polling at the moment of the close is, a fraction of the
    /// time, exactly such a process, and the close fails. Waiting here is what
    /// makes it not one: the reader relays one last batch and the join is what
    /// says its last `git` child has been reaped.
    ///
    /// The answer is a **floor, never a promise that the rest is not there**.
    /// Everything the close itself writes — the `session-closed` record among it
    /// — is appended after this returns, so the caller reads the stream once
    /// more from this point instead. Treating a clean end as "everything was
    /// relayed" is what dropped that record out of the merged store.
    ///
    /// Empty when it relayed nothing at all, which is the whole stream still to
    /// read rather than a stream that held nothing.
    pub fn finish(mut self) -> Watermarks {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
        let mut reached = self
            .progress
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        std::mem::take(&mut *reached)
    }
}

/// The envelope that records a session opening, for the merged stream.
///
/// It carries `Source::Vcs` because `onevcs` is what opened the session: the
/// merge is an interleaving of three streams, and a lifecycle node's branch
/// belongs to that one.
pub fn session_opened_event(session: &Session, labels: &crate::event::Labels) -> Envelope {
    Envelope {
        v: crate::event::ENVELOPE_VERSION,
        ts: crate::sys::now_rfc3339(),
        stream: format!("onevcs-{}", session.token.0),
        seq: 0,
        source: crate::event::Source::Vcs,
        // The sibling's own spelling, through its own serializer: this envelope
        // stands beside the ones `onevcs` writes for the same session, and a
        // reader that folds one of them has to fold both.
        kind: kind_of(onevcs::EventKind::SessionOpened),
        // And the phase that library puts that kind in, for the same reason.
        dimensions: phase_of_kind(onevcs::EventKind::SessionOpened).into(),
        labels: labels.clone(),
        payload: crate::journal::payload(&[
            ("token", serde_json::json!(session.token.0)),
            ("branch", serde_json::json!(session.branch)),
            ("base", serde_json::json!(session.base)),
            ("worktree", serde_json::json!(session.worktree)),
        ])
        .into_iter()
        // The merge the session opened with, where it opened with one, as the
        // same object and under the same key `onevcs`'s own `session-opened`
        // carries it — and absent otherwise, so every other opening reads as it
        // always did. [`conflict_opened_in`] is what reads it back.
        .chain(
            session
                .conflict
                .as_ref()
                .map(|conflict| (OPENED_CONFLICT.to_owned(), serde_json::json!(conflict))),
        )
        .collect(),
        artifacts: Vec::new(),
    }
}

/// What a `worktree-provision-failed` record states, read as `onevcs`'s own payload.
///
/// `None` for every other record, and for one that does not read as that payload.
pub(crate) fn provision_failure(envelope: &Envelope) -> Option<onevcs::WorktreeProvision> {
    if envelope.source != crate::event::Source::Vcs
        || envelope.kind != kind_of(onevcs::EventKind::WorktreeProvisionFailed)
    {
        return None;
    }
    serde_json::from_value(serde_json::Value::Object(envelope.payload.clone())).ok()
}

/// The last `worktree-provision-failed` record of this session's own stream,
/// stamped with this dispatch's labels and keeping what `onevcs` labelled it with.
///
/// Read from the stream directly, because the worker's first turn is composed
/// before anything of this session has been relayed.
pub(crate) fn provision_failure_in(
    token: &SessionToken,
    labels: &crate::event::Labels,
) -> Option<Envelope> {
    let mut failed = events(token, None)
        .into_iter()
        .rfind(|envelope| provision_failure(envelope).is_some())?;
    let mut stamped = labels.clone();
    for (key, value) in std::mem::take(&mut failed.labels.extra) {
        stamped.extra.entry(key).or_insert(value);
    }
    failed.labels = stamped;
    Some(failed)
}

/// The key a `session-opened` payload carries an open conflict under: `onevcs`'s
/// own spelling, which this crate's envelope for the same opening repeats.
const OPENED_CONFLICT: &str = "conflict";

/// The merge a session opened with, read back off a `session-opened` envelope.
///
/// `None` for every other envelope, for an opening that carried no conflict, and
/// for one whose conflict does not read as `onevcs`'s own shape — a session that
/// did open conflicted is then not counted as one, which errs toward reporting
/// fewer conflicted dispatches rather than inventing one.
// llmlint: ignore[changed_behavior_has_e2e] the read every journey reaches — this crate's
// own opening, carrying a conflict or not — is driven by the conflict journeys in
// `tests/e2e/lifecycle.rs`. Its two refusals, an envelope another source wrote and a
// conflict not in the sibling's shape, are reachable only by a producer writing into this
// run's stream what no producer here writes; `an_opened_conflict_rides_the_session_opened_
// envelope_and_reads_back` holds both over real envelopes.
pub(crate) fn conflict_opened_in(envelope: &Envelope) -> Option<onevcs::OpenConflict> {
    if envelope.source != crate::event::Source::Vcs
        || envelope.kind != kind_of(onevcs::EventKind::SessionOpened)
    {
        return None;
    }
    serde_json::from_value(envelope.payload.get(OPENED_CONFLICT)?.clone()).ok()
}

/// What a dispatch into `session` is told about the merge it opened with, or
/// `None` for a session that opened on a clean tree.
///
/// `onevcs`'s report plus the base's commits that made the conflict: those
/// between the branch's tip and the merged base commit that touch an unmerged
/// path, newest first, at most [`MERGE_COMMITS_LISTED`]. This crate runs git
/// itself here, read-only, in the worktree the session's own record names and
/// against the two commits `onevcs` reported — the same grounds
/// [`level_with_base`] runs it on. A listing git refuses is reported as one that
/// could not be made rather than as none.
///
/// [`MERGE_COMMITS_LISTED`]: crate::plan::MERGE_COMMITS_LISTED
// llmlint: ignore[changed_behavior_has_e2e] the journeys in `tests/e2e/lifecycle.rs` drive
// the listing a conflicted worker is handed, through the binary; its bounds — more than
// twenty commits, a subject cut short, a path no commit touches, a listing git refuses —
// are held over real git by `a_merge_in_progress_lists_the_bases_commits_on_the_unmerged_
// paths_and_bounds_them`, since a journey building twenty-two base commits would prove the
// fixture's history rather than this function.
pub(crate) fn merge_in_progress(session: &Session) -> Option<crate::plan::MergeInProgress> {
    let conflict = session.conflict.clone()?;
    let range = format!("{}..{}", conflict.branch_tip, conflict.base_commit);
    let git = |args: &[&str]| -> Option<String> {
        let output = std::process::Command::new("git")
            .args(args)
            .arg("--")
            .args(&conflict.paths)
            .current_dir(&session.worktree)
            .stdin(std::process::Stdio::null())
            .timed_output()
            .ok()?;
        output
            .status
            .success()
            .then(|| String::from_utf8_lossy(&output.stdout).into_owned())
    };
    let listed = crate::plan::MERGE_COMMITS_LISTED;
    let commits = git(&[
        "log",
        "--no-merges",
        "--format=%h %s",
        &format!("--max-count={listed}"),
        &range,
    ])
    .map(|out| {
        out.lines()
            .map(|line| commit_line(line.trim()))
            .filter(|line| !line.is_empty())
            .collect::<Vec<_>>()
    });
    let unlisted = match &commits {
        Some(commits) if commits.len() == listed => {
            git(&["rev-list", "--no-merges", "--count", &range])
                .and_then(|count| count.trim().parse::<usize>().ok())
                .map_or(0, |count| count.saturating_sub(listed))
        }
        _ => 0,
    };
    Some(crate::plan::MergeInProgress {
        base_name: session.base.clone(),
        branch_name: session.branch.clone(),
        conflict,
        commits,
        unlisted,
    })
}

// llmlint: ignore-block[code_lands_in_the_domain_that_owns_it] this merge belongs in
// `onevcs`, and the pinned 0.49.0 offers no public operation that does it: whether a
// continued session's open merges its moved base is decided by `onevcs`'s crate-private
// `base_merge::decide` from the identity's rules file alone, with no per-open override,
// and its git helpers are private too. The op-readjust amendment requires a restacked
// draft to carry its new base's head whatever that policy resolves, so this helper stays
// here, operating only on the session worktree `onevcs` opened; publication still goes
// through `onevcs`. The missing operation is a per-open base-merge override on
// `onevcs::SessionRequest` (a `base_merge: Some(BaseMerge::Always)` that the open honours
// over the rules file); once `onevcs` ships it, a restack's open asks for it and this
// helper is deleted.
/// Merge the head of `session`'s base into its branch, in its worktree, where the
/// branch does not carry it already: `Ok(None)` for a branch that carries it or a merge
/// that concluded, and `Ok(Some(conflict))` for one git stopped on, left in progress for
/// a worker to conclude.
///
/// What a restack owes whatever the identity's base-merge policy: `onevcs` merges a moved
/// base at a continued session's open only where it conflicts or the host requires an
/// up-to-date branch, and a restacked draft has to carry its new base's work either way,
/// or its diff against that base is not its own. Merge only, never a rebase: the branch
/// only grows. The base is read off the session clone's `origin/<base>`, which `onevcs`
/// brings up to the origin at the open, and off the local branch where that is absent.
pub(crate) fn bring_base_in(
    session: &Session,
) -> std::result::Result<Option<onevcs::OpenConflict>, String> {
    let at = &session.worktree;
    let git = |args: &[&str]| {
        std::process::Command::new("git")
            .args(args)
            .current_dir(at)
            .stdin(std::process::Stdio::null())
            .timed_output()
            .map_err(|error| format!("git {args:?}: {error}"))
    };
    // The three names this reads, asked of git in one process rather than one
    // `rev-parse` each: nothing writes the worktree between them, so one batch at
    // one instant answers exactly what the three asked one after another did.
    let tracked = format!("origin/{}", session.base);
    let [tracked, local, head] = commits_named(at, [&tracked, &session.base, "HEAD"])?;
    let base = tracked
        .or(local)
        .ok_or_else(|| format!("the session's base {} names no commit", session.base))?;
    let tip = head.ok_or_else(|| "the session's branch names no commit".to_owned())?;
    if git(&["merge-base", "--is-ancestor", &base, &tip])?
        .status
        .success()
    {
        return Ok(None);
    }
    let message = format!("Merge {} into {}", session.base, session.branch);
    let merged = git(&["merge", "--no-ff", "--no-edit", "-m", &message, &base])?;
    if merged.status.success() {
        return Ok(None);
    }
    // llmlint: ignore-block[changed_behavior_has_e2e] no journey reaches either ending below:
    // a session the identity's policy opened clean is one whose base `onevcs` found merging
    // cleanly into this very branch, so a conflict here needs the base to move between the
    // open and this merge, and a merge git refuses with nothing unmerged needs a damaged
    // worktree. `bring_base_in_hands_on_a_conflict_and_refuses_a_merge_git_will_not_make`
    // holds both over real git repositories; the clean merge every journey takes is driven by
    // `a_readjustment_merges_the_root_in_where_the_policy_merges_only_on_a_conflict`.
    let unmerged = git(&["diff", "--name-only", "--diff-filter=U"])?;
    let paths: Vec<String> = String::from_utf8_lossy(&unmerged.stdout)
        .lines()
        .map(str::to_owned)
        .filter(|path| !path.is_empty())
        .collect();
    if paths.is_empty() {
        let _ = git(&["merge", "--abort"]);
        return Err(format!(
            "merging {} into {} failed: {}",
            session.base,
            session.branch,
            String::from_utf8_lossy(&merged.stderr).trim()
        ));
    }
    Ok(Some(onevcs::OpenConflict {
        paths,
        base_commit: base,
        branch_tip: tip,
    }))
    // llmlint: ignore-end[changed_behavior_has_e2e]
}
// llmlint: ignore-end[code_lands_in_the_domain_that_owns_it]

/// The commit each of `names` names in the repository at `dir`, or `None` for a
/// name that names none — each what `git rev-parse --verify --quiet <name>^{commit}`
/// answers, asked of one `git cat-file --batch-check` rather than one process a name.
///
/// `Err` only where git could not be run or answered a shape this does not read,
/// which is no answer about any of the names.
fn commits_named<const N: usize>(
    dir: &std::path::Path,
    names: [&str; N],
) -> std::result::Result<[Option<String>; N], String> {
    use std::io::Write as _;
    // Timed as every other git this crate starts is, through `Timed`'s own span.
    let _span = crate::spans::child(std::ffi::OsStr::new("git"));
    let mut child = std::process::Command::new("git")
        .args(["cat-file", "--batch-check=%(objectname) %(objecttype)"])
        .current_dir(dir)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .map_err(|error| format!("git cat-file --batch-check: {error}"))?;
    let asked: String = names
        .iter()
        .map(|name| format!("{name}^{{commit}}\n"))
        .collect();
    // A few names, far inside a pipe's buffer, so writing them all before reading
    // anything cannot block; closing the pipe is what tells git the batch is over.
    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(asked.as_bytes())
            .map_err(|error| format!("git cat-file --batch-check: {error}"))?;
    }
    let output = child
        .wait_with_output()
        .map_err(|error| format!("git cat-file --batch-check: {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "git cat-file --batch-check exited {}: {}",
            output.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    let answered = String::from_utf8_lossy(&output.stdout);
    let lines: Vec<&str> = answered.lines().collect();
    if lines.len() != N {
        return Err(format!(
            "git cat-file --batch-check answered {} line(s) to {N} name(s)",
            lines.len()
        ));
    }
    // A name that resolves is `<id> commit`; one that does not is `<name> missing`
    // or `<name> ambiguous`, which is what `rev-parse --verify --quiet` answers
    // with nothing.
    Ok(std::array::from_fn(|at| {
        lines[at].strip_suffix(" commit").and_then(usable)
    }))
}

/// One commit's line as a conflicted dispatch is shown it: a subject is the
/// committer's prose, so it is cut where a line in a task stops being one.
fn commit_line(line: &str) -> String {
    const LONGEST: usize = 160;
    match line.char_indices().nth(LONGEST) {
        Some((at, _)) => format!("{}…", &line[..at]),
        None => line.to_owned(),
    }
}

/// The envelope that records a publication, for the merged stream.
///
/// Every field is read off the [`Publication`] rather than off the caller: the
/// branch that carried the change and the policy it landed under are the
/// sibling's answer, and a second copy assembled here could disagree with it.
pub fn published_event(published: &Publication, labels: &crate::event::Labels) -> Envelope {
    Envelope {
        v: crate::event::ENVELOPE_VERSION,
        ts: crate::sys::now_rfc3339(),
        stream: format!("onevcs-{}", published.branch),
        seq: 1,
        source: crate::event::Source::Vcs,
        kind: crate::event::EventKind("published".into()),
        // `published` is this crate's own kind rather than one of the sibling's,
        // so there is no producer's classification to carry: a phase here would
        // be this crate inventing one.
        dimensions: Default::default(),
        labels: labels.clone(),
        payload: crate::journal::payload(&[
            ("branch", serde_json::json!(published.branch)),
            ("policy", serde_json::json!(published.policy)),
            ("outcome", serde_json::json!(outcome_of(&published.outcome))),
            ("url", serde_json::json!(change_url(&published.outcome))),
            (
                "landing",
                serde_json::json!(landing_of(&published.outcome).map(crate::graph::Landing::as_str)),
            ),
        ]),
        artifacts: Vec::new(),
    }
}

/// Where one node's dispatch is working: the session `onevcs` opened for it.
///
/// The token and the branch together, because either alone leaves work
/// unreachable — the branch says where the commits are and the token says which
/// worktree and clone still hold them — and both are private, so a value of this
/// type is one [`read_from`](Self::read_from) has already checked. There is no
/// other way to make one.
///
/// A checkpoint of the fold carries this value, and it is read back through
/// [`read_from`](Self::read_from)'s own checks rather than straight into the two
/// private fields: a checkpoint is a file, so the values in it arrive from
/// outside exactly as a stream's record does, and a token or a branch this crate
/// would have refused off a stream is one it refuses off a document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DispatchSession {
    token: SessionToken,
    branch: BranchName,
}

/// A session as a checkpoint carries it, before the checks that make it one.
///
/// **One type for both directions**, so the wire is declared once: a second
/// declaration is a shape that drifts, and a document the writer produced that the
/// reader refuses would take a run's sessions away on the quiet.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SessionAsWritten {
    token: String,
    branch: String,
}

impl Serialize for DispatchSession {
    fn serialize<S: serde::Serializer>(&self, writer: S) -> std::result::Result<S::Ok, S::Error> {
        SessionAsWritten {
            token: self.token.0.clone(),
            branch: self.branch.0.clone(),
        }
        .serialize(writer)
    }
}

impl<'de> Deserialize<'de> for DispatchSession {
    fn deserialize<D: serde::Deserializer<'de>>(reader: D) -> std::result::Result<Self, D::Error> {
        let written = SessionAsWritten::deserialize(reader)?;
        let token = token_of(&written.token).ok_or_else(|| {
            serde::de::Error::custom(format!("'{}' is no session handle", written.token))
        })?;
        let branch = BranchName::checked(&written.branch).ok_or_else(|| {
            serde::de::Error::custom(format!("'{}' is no branch name", written.branch))
        })?;
        Ok(Self { token, branch })
    }
}

/// A branch a stream's record named, and [`usable`] accepted.
///
/// Deliberately **not** a claim that git would accept the name: that parser is
/// git's, and asking it would mean this crate running git, which no path of it
/// ever has.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BranchName(String);

impl BranchName {
    /// A name off a stream's record, where it is one this crate can act on.
    pub fn checked(value: &str) -> Option<Self> {
        usable(value).map(Self)
    }

    /// The name itself, for a caller that needs the string.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl Serialize for BranchName {
    fn serialize<S: serde::Serializer>(
        &self,
        serializer: S,
    ) -> std::result::Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}

/// Read back through [`BranchName::checked`], so a written name is one a stream's
/// record could have named.
impl<'de> Deserialize<'de> for BranchName {
    fn deserialize<D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> std::result::Result<Self, D::Error> {
        let written = String::deserialize(deserializer)?;
        Self::checked(&written)
            .ok_or_else(|| serde::de::Error::custom(format!("'{written}' is no branch name")))
    }
}

impl std::fmt::Display for BranchName {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl DispatchSession {
    /// Read a session out of a relayed `session-opened`, where it is one this
    /// crate can act on.
    ///
    /// **The trust boundary for a session record**, which the envelope module
    /// leaves to the reader seam that parses a stream. Three questions, and only
    /// the last two are this crate's:
    ///
    /// * **Which fields** is [`Session`]'s, so the payload is parsed through the
    ///   producer's own declaration rather than by key. The fields it does not
    ///   declare are left alone — `onevcs`'s own record of the same session
    ///   carries seven more — while a field this crate acts on is required by the
    ///   type, so a missing or misspelled `branch` drops the record.
    /// * **Whether the values are usable**: see [`usable`].
    /// * **Whether the record is about the session that carried it**, which no
    ///   value inside it can answer. A stream is a log any process holding the
    ///   token appends to, so a record on one naming a *different* session is a
    ///   pointer at somebody else's work, arriving where nobody can check it.
    pub fn read_from(envelope: &Envelope) -> Option<Self> {
        let session: Session =
            serde_json::from_value(serde_json::Value::Object(envelope.payload.clone())).ok()?;
        let token = token_of(&session.token.0)?;
        if !wrote(&envelope.stream, &token) {
            return None;
        }
        Some(Self {
            token,
            branch: BranchName::checked(&session.branch)?,
        })
    }

    /// The handle `onevcs` addresses the session by.
    pub fn token(&self) -> &SessionToken {
        &self.token
    }

    /// The branch its worktree has checked out, and therefore the branch the
    /// dispatch's commits are on.
    pub fn branch(&self) -> &BranchName {
        &self.branch
    }
}

/// Whether a stream is the one a session writes.
///
/// Two spellings, because two producers write a session's opening: `onevcs`
/// streams a session under its own token, and this crate writes its copy for the
/// merged store under that token namespaced by the sibling it came from — see
/// [`session_opened_event`]. Both are that session's, and neither is another's.
fn wrote(stream: &str, token: &SessionToken) -> bool {
    stream == token.0 || stream == format!("onevcs-{}", token.0)
}

/// One session token off a stream's record, where it is one this crate can hand
/// back.
///
/// [`usable`], and one rule more that is about what a token is *for*: it
/// addresses a session, and both libraries name a file by it, so a value
/// carrying a path separator — or one that is a directory hop — is no handle
/// however well it reads. What a token may otherwise be is `onevcs`'s to say,
/// and it says so by refusing one it does not know.
fn token_of(value: &str) -> Option<SessionToken> {
    let value = usable(value)?;
    if value.contains(['/', '\\']) || value.trim_matches('.').is_empty() {
        return None;
    }
    Some(SessionToken(value))
}

/// One payload text field, where it is whole and names something.
///
/// Three checks, each about what this crate does with the value. It is handed
/// back to `onevcs` as a session handle and a branch name, and it is rendered
/// into `results` and onto an operator's terminal:
///
/// * **Not empty.** A branch nobody can name is not a pointer at work, and
///   recording one would put an empty name where a manager reads for one.
/// * **Whole.** A producer cuts a payload text field at
///   [`MAX_PAYLOAD_TEXT_BYTES`](crate::event::MAX_PAYLOAD_TEXT_BYTES) and says
///   so beside it, so a value that long may be a *prefix* — and a truncated
///   branch name addresses a branch that does not exist. Checked per value
///   rather than off the payload's own marker, which says only that something in
///   the record was cut.
/// * **One word, on one line.** Neither a session token nor a branch name
///   carries whitespace or a control character, and both are rendered into
///   line-oriented views where a value carrying a newline forges a line — a
///   record that appears to be about a node nobody dispatched.
pub(crate) fn usable(value: &str) -> Option<String> {
    if value.is_empty() || value.len() >= crate::event::MAX_PAYLOAD_TEXT_BYTES {
        return None;
    }
    if value.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return None;
    }
    Some(value.to_owned())
}

/// How much of a rework's net diff its drafting dispatch is shown, in bytes.
pub(crate) const NET_DIFF_CAP: usize = 200 * 1024;

/// The patch a session's change makes against its base, as its worktree stands
/// now — committed or not, new files included — capped at [`NET_DIFF_CAP`] with a
/// line saying where and how much was cut.
///
/// Compared from the merge base of the branch and the base's remote-tracking ref,
/// or the base itself where there is no such ref, which is what the change
/// request shows a reviewer. Read through a scratch index of its own, so the
/// worktree's own index — which the publication commits from — is untouched.
///
/// # Errors
///
/// What git refused, in its own words.
pub(crate) fn net_diff(
    worktree: &std::path::Path,
    base: &str,
) -> std::result::Result<String, String> {
    let scratch = std::env::temp_dir().join(format!(
        "onepipeline-net-diff-{}-{}.index",
        std::process::id(),
        crate::sys::now_millis()
    ));
    let git = |args: &[&str]| -> std::result::Result<String, String> {
        let output = std::process::Command::new("git")
            .args(args)
            .current_dir(worktree)
            .env("GIT_INDEX_FILE", &scratch)
            .stdin(std::process::Stdio::null())
            .timed_output()
            .map_err(|error| format!("cannot run `git {}`: {error}", args.join(" ")))?;
        if !output.status.success() {
            return Err(format!(
                "`git {}` exited {}: {}",
                args.join(" "),
                output.status.code().unwrap_or(-1),
                crate::views::one_line(&String::from_utf8_lossy(&output.stderr))
            ));
        }
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    };
    let read = (|| {
        let remote = format!("refs/remotes/origin/{base}");
        let compared = if git(&["for-each-ref", "--format=%(refname)", &remote])?
            .trim()
            .is_empty()
        {
            base.to_owned()
        } else {
            format!("origin/{base}")
        };
        let from = git(&["merge-base", &compared, "HEAD"])?.trim().to_owned();
        git(&["read-tree", "HEAD"])?;
        git(&["add", "--all", "--", "."])?;
        git(&["diff", "--cached", "--no-color", "--no-ext-diff", &from])
    })();
    let _ = std::fs::remove_file(&scratch);
    read.map(|patch| capped(patch, NET_DIFF_CAP))
}

/// `patch`, cut at the last line end at or before `cap` bytes where it is longer,
/// with a line saying where it was cut and how much is not shown.
// llmlint: ignore[changed_behavior_has_e2e] reaching the cut end to end needs a rework whose change is over 200 KB, which a journey would write only to read the line back; `a_net_diff_over_its_cap_is_cut_at_a_line_end_saying_where_and_how_much` holds the cut, and the uncut patch reaches the drafter in `tests/e2e/rework.rs`'s `a_rework_whose_change_outgrew_its_title_is_retitled_by_the_drafter`.
fn capped(patch: String, cap: usize) -> String {
    if patch.len() <= cap {
        return patch;
    }
    let mut cut = cap;
    while !patch.is_char_boundary(cut) {
        cut -= 1;
    }
    if let Some(line_end) = patch[..cut].rfind('\n') {
        cut = line_end + 1;
    }
    format!(
        "{}[the net diff was cut here, at byte {cut} of {}: the last {} bytes are not shown]\n",
        &patch[..cut],
        patch.len(),
        patch.len() - cut
    )
}

/// Whether an envelope is a session opening, in `onevcs`'s own vocabulary.
///
/// Asked through that library's enum rather than against a string of this
/// crate's, for the reason [`kind_of`] gives: how a kind is spelled is the
/// sibling's to decide, and a literal here would keep matching after a rename
/// and silently stop folding anything.
pub fn is_session_opened(kind: &crate::event::EventKind) -> bool {
    static WIRE: std::sync::OnceLock<crate::event::EventKind> = std::sync::OnceLock::new();
    *kind == *WIRE.get_or_init(session_opened_kind)
}

/// Whether an envelope is a push `onevcs` recorded, in its own vocabulary — the
/// read [`is_session_opened`] makes, for the same reason.
pub(crate) fn is_push(kind: &crate::event::EventKind) -> bool {
    static WIRE: std::sync::OnceLock<crate::event::EventKind> = std::sync::OnceLock::new();
    is_kind_of(kind, onevcs::EventKind::Push, &WIRE)
}

/// How `onevcs` spells a session opening, for a caller that has to *write* one
/// rather than recognise it. One derivation with [`is_session_opened`], so a
/// test that builds the record and the fold that reads it cannot disagree.
pub(crate) fn session_opened_kind() -> crate::event::EventKind {
    kind_of(onevcs::EventKind::SessionOpened)
}

/// Whether an envelope is a publication reaching its base, in `onevcs`'s own
/// vocabulary.
///
/// Asked through that library's enum for the reason
/// [`is_session_opened`] is: how a kind is spelled is the sibling's to decide.
pub fn is_merge_completed(kind: &crate::event::EventKind) -> bool {
    static WIRE: std::sync::OnceLock<crate::event::EventKind> = std::sync::OnceLock::new();
    is_kind_of(kind, onevcs::EventKind::MergeCompleted, &WIRE)
}

/// Whether an envelope is one of the two records `onevcs` writes for a landing — a
/// `merge-completed`, or the `change-merged` beside it on the change-request path — each of
/// which reports the issues the landing closes.
pub(crate) fn is_landing(kind: &crate::event::EventKind) -> bool {
    static WIRE: std::sync::OnceLock<crate::event::EventKind> = std::sync::OnceLock::new();
    is_merge_completed(kind) || is_kind_of(kind, onevcs::EventKind::ChangeMerged, &WIRE)
}

/// The commit one publication reached its base at, off the sibling's own record.
///
/// The whole boundary read in one named place rather than a validator handed back
/// for a caller to apply: a landing commit is rendered into a table, into a task,
/// and into an event payload, so a value carrying whitespace or a control
/// character forges a row wherever it lands. `None` for an envelope that is not
/// one, and for a `sha` that could not be rendered — the same check [`usable`]
/// makes of a session token and a branch name, and for the same reason.
pub fn landing_commit_of(event: &crate::event::Envelope) -> Option<String> {
    if event.source != crate::event::Source::Vcs || !is_merge_completed(&event.kind) {
        return None;
    }
    usable(event.payload.get("sha")?.as_str()?)
}

/// The session a lifecycle node asks for on this host.
///
/// Its authored fields, [`request_as_authored`], with its preferred execution checkout
/// left out where this host has registered no checkout of that alias: `onevcs` then
/// clones the session from the identity's publication checkout, which `start` names
/// when it launches. The node itself is never changed, so neither is its task.
pub fn request_for(node: &crate::plan::Node) -> Option<SessionRequest> {
    let mut request = request_as_authored(node)?;
    request.execution_checkout = request
        .execution_checkout
        // llmlint: ignore[changed_behavior_has_e2e] Only a registry that becomes unreadable between the preflight (`an_unreadable_registry_leaves_the_repositories_unchecked` drives that one) and this session open reaches the listing's failure here, a race no journey stages deterministically; the open then reads the same registry and fails on it, whichever alias is asked for.
        .filter(|alias| crate::checkouts::registered_alias(alias));
    Some(request)
}

/// The session a lifecycle node's own fields describe, before anything of this host
/// is asked.
pub(crate) fn request_as_authored(node: &crate::plan::Node) -> Option<SessionRequest> {
    Some(SessionRequest {
        placement: Default::default(),
        resume_bundle: None,
        repo: node.repo.clone()?,
        // A `resume` names the branch its continuation lives on, and the
        // reconciler has already pinned `branch` to it, so there is one answer
        // here rather than two.
        branch: node.branch.clone(),
        // Named only by [`opening_for`], where the session that cuts it opens.
        branch_name: None,
        // The host's own, which is `onevcs`'s to resolve: this crate names none.
        branch_prefix: None,
        base: node.base_branch.clone(),
        execution_checkout: node.execution_checkout.clone(),
        // The node's own placement overrides, passed through as the sibling's
        // types: what `pool: 0` and `overflow: unlimited` mean is its to say.
        pool: node.pool,
        overflow: node.overflow,
        // Stamped where the session opens, which is where the run, the node and
        // the launch that owns it are known: see `executor::SESSION_RUN_LABEL`.
        // The one key known here is whether the node keeps its work rather than
        // landing it, which the launch interlock reads off a live holder: see
        // `executor::SESSION_PUBLISH_LABEL`.
        labels: match node.publish {
            crate::plan::Publish::Preserve => std::collections::BTreeMap::from([(
                crate::executor::SESSION_PUBLISH_LABEL.to_owned(),
                crate::plan::Publish::Preserve.as_str().to_owned(),
            )]),
            crate::plan::Publish::Land => std::collections::BTreeMap::new(),
        },
        // A continued branch that conflicts with its moved base opens with the
        // merge in progress, and the worker it is dispatched to concludes it:
        // see `lifecycle::merge_resolution`.
        refuse_conflicts: false,
        // onevcs's session-open rules probe still runs, as it did before the
        // field existed: this crate does not merge a session's base itself.
        caller_merges_base: false,
        worktree_of: None,
    })
}

/// The session a lifecycle node **opens**: its [`request_for`], proposing the name
/// the branch it cuts is to carry.
///
/// Proposed only where the request pins no `branch`, which is the one place that
/// answers whether a branch is being cut: a `resume`, a `retry` naming a branch and
/// the re-dispatch after a merge-path refusal all arrive pinned, and a pinned branch
/// is continued, never renamed. And proposed as `branch_name` — a name to cut —
/// never as `branch`, which `onevcs` continues when anything already carries it: a
/// rendered name colliding with somebody else's branch takes that library's suffix
/// rather than silently continuing their work. A run naming no template proposes
/// nothing, and `onevcs` derives the name as it always has.
///
/// `request` is that node's [`request_for`]. `Err` carries the template's own
/// failure, naming the node, and no session is opened.
pub(crate) fn opening_for(
    mut request: SessionRequest,
    node: &crate::plan::Node,
    naming: Option<&crate::branchname::RunNaming>,
) -> std::result::Result<SessionRequest, String> {
    if let (None, Some(naming)) = (&request.branch, naming) {
        request.branch_name = Some(crate::branchname::name_for(naming, node)?);
    }
    Ok(request)
}

/// Serialises the tests that point `ONEVCS_HOME` at a scratch state root.
///
/// That variable is process-global and this crate's unit tests share one process,
/// so two modules pointing it at two roots at once read each other's state. Each
/// such test holds this for its duration instead; the guard is the whole of the
/// protocol, which is why it is a value the caller binds rather than a pair of
/// calls it could get half right.
///
/// It also turns the session bus off for the process. The linked `onevcs` asks the `gh` on
/// `PATH` as it registers a hosted identity, and with no token that lookup autolaunches a
/// session bus whose daemon outlives the test and holds one of the host's inotify instances.
#[cfg(test)]
pub(crate) fn scratch_home_held() -> std::sync::MutexGuard<'static, ()> {
    static IN_USE: Mutex<()> = Mutex::new(());
    let held = IN_USE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    std::env::set_var("DBUS_SESSION_BUS_ADDRESS", "disabled:");
    held
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;
    use crate::plan::Node;

    /// The real `gh` under what [`scratch_home_held`] leaves the process with, against a
    /// recording `dbus-launch` that starts nothing, so a failing guard leaks nothing. A
    /// signed-in account with no token sends `gh` to the keyring and stops it there; the
    /// closed proxy is there so that nothing could reach GitHub even if a later `gh` went on.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_scratch_home_keeps_the_real_gh_from_asking_for_a_session_bus() {
        use std::os::unix::fs::PermissionsExt;

        let _home = super::scratch_home_held();
        if std::process::Command::new("gh")
            .arg("--version")
            .output()
            .is_err()
        {
            eprintln!("skipped: no session bus can start here, as this guard needs the real gh");
            return;
        }
        let dir = std::env::temp_dir().join(format!("op-gh-bus-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("a directory for the recording");
        let record = dir.join("bus-calls");
        let stand_in = dir.join("dbus-launch");
        std::fs::write(
            &stand_in,
            "#!/bin/sh\necho called >> \"$BUS_RECORD\"\nexit 1\n",
        )
        .expect("the recording dbus-launch");
        std::fs::set_permissions(&stand_in, std::fs::Permissions::from_mode(0o755))
            .expect("the recording dbus-launch is executable");
        std::fs::write(
            dir.join("hosts.yml"),
            "github.com:\n    user: fixture\n    git_protocol: https\n",
        )
        .expect("a signed-in account for gh to look up");
        let path = std::env::join_paths(std::iter::once(dir.clone()).chain(std::env::split_paths(
            &std::env::var_os("PATH").unwrap_or_default(),
        )))
        .expect("a PATH this host can spell");

        let asks_for_a_bus = |without_the_variable: bool| {
            let _ = std::fs::remove_file(&record);
            let mut gh = std::process::Command::new("gh");
            gh.args(["api", "repos/owner/service", "--include"])
                .env("GH_CONFIG_DIR", &dir)
                .env("BUS_RECORD", &record)
                .env("HTTPS_PROXY", "http://127.0.0.1:9")
                .env("PATH", &path)
                .env_remove("NO_PROXY")
                .env_remove("no_proxy")
                .env_remove("GH_TOKEN")
                .env_remove("GITHUB_TOKEN");
            if without_the_variable {
                gh.env_remove("DBUS_SESSION_BUS_ADDRESS");
            }
            gh.output().expect("the real gh runs");
            std::fs::read_to_string(&record)
                .map(|calls| calls.lines().count())
                .unwrap_or(0)
        };

        let control = asks_for_a_bus(true);
        let guarded = asks_for_a_bus(false);
        let _ = std::fs::remove_dir_all(&dir);
        if control == 0 {
            eprintln!("skipped: this gh asks for no session bus even without the variable");
            return;
        }
        assert_eq!(guarded, 0, "a scratch home lets gh ask for a session bus");
        assert_eq!(
            std::env::var("DBUS_SESSION_BUS_ADDRESS").as_deref(),
            Ok("disabled:")
        );
    }

    /// **A written branch name reads back only as one [`BranchName::checked`]
    /// accepts**: a checkpoint's session base round-trips, and an empty name or one
    /// holding whitespace is refused, so the checkpoint is rebuilt rather than a
    /// dispatch pinned to it.
    #[test]
    fn a_written_branch_name_reads_back_only_as_one_the_check_accepts() {
        let base = BranchName::checked("release/1.2").expect("a branch");
        let written = serde_json::to_value(&base).expect("a name writes");
        assert_eq!(written, serde_json::json!("release/1.2"));
        assert_eq!(
            serde_json::from_value::<BranchName>(written).expect("it reads back"),
            base
        );
        for refused in ["", "two words", "tab\there"] {
            assert!(
                serde_json::from_value::<BranchName>(serde_json::json!(refused)).is_err(),
                "{refused:?} read as a branch"
            );
        }
    }

    /// Run git in `at`, as a person setting a repository up, and hand back its stdout.
    fn git_out(at: &std::path::Path, args: &[&str]) -> String {
        let output = std::process::Command::new("git")
            .args(["-c", "user.name=Test", "-c", "user.email=test@example.com"])
            .args(args)
            .current_dir(at)
            .output()
            .expect("git runs");
        assert!(output.status.success(), "git {args:?}: {output:?}");
        String::from_utf8_lossy(&output.stdout).trim().to_owned()
    }

    /// A repository with `main` and a branch `draft` off it, each having written
    /// `shared.md` differently, checked out on `draft`, as a session's worktree.
    fn diverged(name: &str) -> Session {
        let at =
            std::env::temp_dir().join(format!("onepipeline-base-in-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&at);
        std::fs::create_dir_all(&at).expect("a scratch repository");
        git_out(&at, &["init", "--quiet", "--initial-branch=main"]);
        git_out(&at, &["config", "user.name", "Test"]);
        git_out(&at, &["config", "user.email", "test@example.com"]);
        std::fs::write(at.join("shared.md"), "first\n").expect("written");
        git_out(&at, &["add", "shared.md"]);
        git_out(&at, &["commit", "--quiet", "-m", "first"]);
        git_out(&at, &["checkout", "--quiet", "-b", "draft"]);
        std::fs::write(at.join("shared.md"), "the draft's\n").expect("written");
        git_out(&at, &["commit", "--quiet", "-am", "draft"]);
        git_out(&at, &["checkout", "--quiet", "main"]);
        std::fs::write(at.join("shared.md"), "the base's\n").expect("written");
        git_out(&at, &["commit", "--quiet", "-am", "base"]);
        git_out(&at, &["checkout", "--quiet", "draft"]);
        Session {
            sealed_bundle: None,
            token: SessionToken("s-test".into()),
            worktree: at,
            branch: "draft".into(),
            base: "main".into(),
            conflict: None,
            worktree_reuse: None,
        }
    }

    /// A base whose merge conflicts is left in progress and answered as the conflict an
    /// open would have reported; a merge git refuses with nothing unmerged — local
    /// changes it would overwrite — is aborted and refused; and a branch already carrying
    /// its base is left as it is.
    #[test]
    fn bring_base_in_hands_on_a_conflict_and_refuses_a_merge_git_will_not_make() {
        let session = diverged("conflict");
        let tip = git_out(&session.worktree, &["rev-parse", "HEAD"]);
        let base = git_out(&session.worktree, &["rev-parse", "main"]);
        let conflict = bring_base_in(&session)
            .expect("the merge was made")
            .expect("it conflicted");
        assert_eq!(conflict.paths, ["shared.md"]);
        assert_eq!(conflict.branch_tip, tip);
        assert_eq!(conflict.base_commit, base);
        assert!(session.worktree.join(".git").join("MERGE_HEAD").is_file());

        let session = diverged("refused");
        std::fs::write(session.worktree.join("shared.md"), "uncommitted\n").expect("written");
        let refused = bring_base_in(&session).expect_err("git would not merge");
        assert!(
            refused.contains("merging main into draft failed"),
            "{refused}"
        );
        assert!(!session.worktree.join(".git").join("MERGE_HEAD").exists());

        let session = diverged("carried");
        git_out(
            &session.worktree,
            &["merge", "--quiet", "-X", "ours", "--no-edit", "main"],
        );
        let tip = git_out(&session.worktree, &["rev-parse", "HEAD"]);
        assert_eq!(bring_base_in(&session), Ok(None));
        assert_eq!(git_out(&session.worktree, &["rev-parse", "HEAD"]), tip);
        for name in ["conflict", "refused", "carried"] {
            let _ = std::fs::remove_dir_all(
                std::env::temp_dir()
                    .join(format!("onepipeline-base-in-{name}-{}", std::process::id())),
            );
        }
    }

    /// Every `FailureKind` the sibling distinguishes.
    ///
    /// Written out because the sibling's enum offers no enumeration of itself.
    /// It does not stand alone: [`failure_of`] matches arm by arm, so a variant
    /// added there fails *that* to compile, and this list is what makes the same
    /// addition fail the document's gate below rather than pass it silently.
    const EVERY_KIND: &[onevcs::FailureKind] = &[
        onevcs::FailureKind::Gate,
        onevcs::FailureKind::Invalid,
        onevcs::FailureKind::SyncConflict,
        onevcs::FailureKind::NotImplemented,
        onevcs::FailureKind::ChecksFailed,
        onevcs::FailureKind::ChecksUnsettled,
        onevcs::FailureKind::PushRejected,
        onevcs::FailureKind::PushedUnverified,
        onevcs::FailureKind::HostPrerequisite,
        onevcs::FailureKind::Cancelled,
    ];

    /// Every failure a further attempt can answer, as the type spells them.
    ///
    /// Written out for the same reason [`EVERY_KIND`] is, and standing alone no
    /// more than it does: [`Preserving::outcome`] matches arm by arm, so a
    /// variant added there fails *that* to compile, and this list is what makes
    /// the same addition fail the document's gate below rather than pass it
    /// silently.
    const EVERY_PRESERVING: &[Preserving] = &[
        Preserving::ChecksFailed,
        Preserving::ChecksUnsettled,
        Preserving::PushRejected,
        Preserving::SyncConflict,
    ];

    /// The words this crate settles a failed publication on and the words the
    /// contract names are one vocabulary.
    ///
    /// The document is the approved surface and the match above is what a run
    /// actually does; only one of them is compiled, so the other needs a gate —
    /// the same one `crate::lifecycle`'s drafting endings have, for the same
    /// reason. A word in the code the document does not name is a settlement
    /// nobody was promised, and a word in the document nothing produces is a
    /// promise nobody keeps.
    #[test]
    fn the_publication_failure_words_and_the_contract_are_one_vocabulary() {
        let contract = std::fs::read_to_string(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("docs/contract.md"),
        )
        .expect("the contract ships");
        for kind in EVERY_KIND {
            let word = failure_of(*kind).outcome();
            assert!(
                contract.contains(&format!("`{word}`")),
                "docs/contract.md does not name the `{word}` outcome this crate settles on"
            );
        }
        // And the other direction. The contract lists them in one clause, so the
        // clause is read and its backticked tokens compared with the set the
        // code produces rather than the whole document searched.
        let clause = contract
            .split_once("under a word of its own:")
            .expect("the contract lists the words a failed publication settles on")
            .1
            .split_once("is the **residual**")
            .expect("the clause ends where the residual is named")
            .0;
        let listed: BTreeSet<&str> = clause.split('`').skip(1).step_by(2).collect();
        let vocabulary: BTreeSet<&str> = EVERY_PRESERVING
            .iter()
            .map(|preserving| preserving.outcome())
            .chain([
                Failure::UNREAD,
                Failure::HOST,
                Failure::CANCELLED,
                Failure::RESIDUAL,
            ])
            .collect();
        let produced: BTreeSet<&str> = EVERY_KIND
            .iter()
            .map(|kind| failure_of(*kind).outcome())
            .collect();
        // The routing table and the vocabulary are the same set, in both
        // directions: a `Preserving` variant no `FailureKind` reaches is a
        // settlement nothing can produce, and a word `failure_of` produces from
        // outside the vocabulary is one this gate would otherwise never see.
        assert_eq!(
            produced, vocabulary,
            "the words `failure_of` settles on are not the vocabulary `Preserving` closes"
        );
        assert_eq!(
            listed, vocabulary,
            "the contract's publication-failure words are not the ones this crate settles on"
        );
        // And the one word that is shared rather than a publication's own is
        // routed the way the contract says: a host missing a prerequisite is
        // settled once, carrying what a person fixes the host with, and never
        // sent back to a worker.
        assert!(
            contract.contains(
                "A refused push carrying the host-prerequisite marker is **not** re-dispatched"
            ),
            "the contract does not say a host-prerequisite refusal is settled rather than re-dispatched"
        );
        assert!(
            contract.contains(&format!(
                "settles the node `failed` under `{}` — no word of its own and no new event \
                 kind — carrying the preserved branch, the commit it stands at, and the \
                 hook's own remediation",
                Failure::HOST
            )),
            "the contract does not say what a host-prerequisite settlement carries"
        );
    }

    /// The README summarises the same vocabulary, so it is gated the same way.
    ///
    /// It is a third copy — the match above, the contract, and the prose an
    /// operator actually reads — and the first two already hold each other. Left
    /// ungated the README is the one that goes quietly stale: nothing compiles
    /// it, and an operator meeting a settlement it does not list has no way to
    /// know which of the two is behind.
    ///
    /// Two facts, because the README states two: that every word it carries is
    /// one this crate settles on, and **which of them are re-dispatched**. The
    /// second is the one an operator plans around — a word that quietly moved
    /// across that line would have them waiting for a retry that never comes —
    /// so the clause naming those is compared as a set with what `Preserving`
    /// closes rather than searched one word at a time.
    ///
    /// Both ends of that clause are anchored on prose that does not count them,
    /// so widening the vocabulary is a README edit rather than a README edit and
    /// a test edit.
    #[test]
    fn the_readmes_publication_failure_summary_is_the_vocabulary_this_crate_settles_on() {
        let raw = std::fs::read_to_string(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("README.md"),
        )
        .expect("the README ships");
        // Wrapped prose, so match on its words rather than its line breaks.
        let readme = raw.split_whitespace().collect::<Vec<_>>().join(" ");
        for kind in EVERY_KIND {
            let word = failure_of(*kind).outcome();
            assert!(
                readme.contains(&format!("`{word}`")),
                "the README does not name the `{word}` outcome this crate settles on"
            );
        }
        let clause = readme
            .split_once("settle under a word of their own")
            .expect("the README names the failures that settle under a word of their own")
            .1
            .split_once("The first four leave the rejected tree")
            .expect("that clause ends where the README says what those failures share")
            .0;
        let listed: BTreeSet<&str> = clause.split('`').skip(1).step_by(2).collect();
        let routed: BTreeSet<&str> = EVERY_PRESERVING
            .iter()
            .map(|preserving| preserving.outcome())
            .chain(std::iter::once(Failure::UNREAD))
            .collect();
        assert_eq!(
            listed, routed,
            "the README's named failures are not the ones this crate gives a word of its own"
        );
        // And that the one whose work is on the origin is recovered by reading
        // the host rather than by dispatching the agent, which is the whole of
        // what tells it from the four above it.
        assert!(
            readme.contains(&format!("`{}` is answered differently", Failure::UNREAD)),
            "the README does not say that `{}` is recovered by a re-read",
            Failure::UNREAD
        );
        assert!(
            readme.contains(crate::engine::MERGE_PATH_READS_ENV),
            "the README does not name what bounds that re-read"
        );
        assert!(
            readme.contains(&format!("Everything else settles `{}`", Failure::RESIDUAL)),
            "the README does not name `{}` as what everything else settles on",
            Failure::RESIDUAL
        );
        // And the host's own refusal is the other one recovered without a
        // dispatch — the README has to say so in the same breath as the word,
        // because a reader of the word alone would wait for a retry that never
        // comes.
        assert!(
            readme.contains(&format!(
                "is not re-dispatched at all, because no edit to the tree installs anything on \
                 the host: it settles `failed` under `{}`",
                Failure::HOST
            )),
            "the README does not say a host-prerequisite refusal settles `{}` without a re-dispatch",
            Failure::HOST
        );
        assert!(
            readme.contains("carrying the preserved branch, the commit it stands at, and the hook's own remediation"),
            "the README does not say what a host-prerequisite settlement carries"
        );
    }

    /// Which kinds a further attempt can answer, said kind by kind — and which
    /// one a further **read** answers instead.
    ///
    /// That a word of its own *is* a routing decision is no longer assertable —
    /// [`Failure`] makes the two one value, so the inconsistent state has no
    /// spelling. What still needs saying is which side of each line a kind falls
    /// on, because that is a judgement about the failure rather than about the
    /// type: a refused request and an unimplemented seam answer the same way
    /// however many times they are asked, a gate that ran on the tree as it
    /// stands is not the host's report on a change request, and a push that
    /// reached the remote has nothing about its tree left to fix.
    #[test]
    fn each_kind_is_on_the_side_of_the_line_the_contract_puts_it() {
        let terminal = [
            onevcs::FailureKind::Invalid,
            onevcs::FailureKind::NotImplemented,
            onevcs::FailureKind::Gate,
        ];
        for kind in terminal {
            assert_eq!(
                failure_of(kind),
                Failure::Terminal,
                "{kind:?} is retried, and asking again would reproduce the diagnosis"
            );
        }
        // The one kind whose work is already on the origin. It is deliberately
        // not preserving: sending a worker back to that tree pays for a fresh
        // clone and a fresh gate to re-push what the remote already has.
        assert_eq!(
            failure_of(onevcs::FailureKind::PushedUnverified),
            Failure::Unread,
            "a push that reached the remote is answered by re-dispatching the agent"
        );
        // The one kind that is the **host** refusing. Deliberately not preserving
        // — a worker sent back to the branch cannot install anything on the host,
        // and re-dispatching it spent whole budgets on one missing tool — and not
        // unread, because the push never landed.
        assert_eq!(
            failure_of(onevcs::FailureKind::HostPrerequisite),
            Failure::HostPrerequisite,
            "a prerequisite the host is missing is answered by re-dispatching the agent"
        );
        // The one kind that is the node's own stop. Not preserving — the manager
        // stopped the node, so sending a worker back would undo the stop — and
        // settled under the status every stopped dispatch settles under rather
        // than a failure word, because nothing about the work was judged.
        assert_eq!(
            failure_of(onevcs::FailureKind::Cancelled),
            Failure::Cancelled,
            "a publication its node's cancellation stopped is answered by re-dispatching the agent"
        );
        assert_eq!(
            Failure::Cancelled.outcome(),
            crate::graph::NodeStatus::Cancelled.as_str(),
            "a stopped publication settles under a word other than the stopped status"
        );
        let preserving: BTreeSet<&str> = EVERY_KIND
            .iter()
            .filter(|kind| !terminal.contains(kind))
            .filter(|kind| **kind != onevcs::FailureKind::PushedUnverified)
            .filter(|kind| **kind != onevcs::FailureKind::HostPrerequisite)
            .filter(|kind| **kind != onevcs::FailureKind::Cancelled)
            .map(|kind| match failure_of(*kind) {
                Failure::Preserving(preserving) => preserving.outcome(),
                Failure::Unread
                | Failure::HostPrerequisite
                | Failure::Terminal
                | Failure::Cancelled => {
                    panic!("{kind:?} is not the tree being rejected, so nothing re-dispatches it")
                }
            })
            .collect();
        assert_eq!(
            preserving,
            BTreeSet::from([
                "checks-failed",
                "checks-unsettled",
                "push-rejected",
                "sync-conflict"
            ]),
            "the failures a further attempt can answer are not the four the contract names"
        );
        // And the residual is one word for all of them, which is what keeps it a
        // residual rather than a fifth name.
        assert_eq!(Failure::Terminal.outcome(), Failure::RESIDUAL);
        // The word an unread merge path settles on is the one it always was:
        // what changed is how the node is recovered, not what a reader reads.
        assert_eq!(Failure::Unread.outcome(), "pushed-unverified");
        // And a missing host prerequisite settles under the dispatch layer's own
        // word for a host that could not launch, not a word of its own.
        assert_eq!(
            Failure::HostPrerequisite.outcome(),
            crate::engine::INFRASTRUCTURE_FAILURE
        );
    }

    /// The payload of a session opening, as one of the two producers writes it.
    ///
    /// This crate's own is built by [`session_opened_event`] rather than spelled
    /// out, so the fixture cannot say a shape the producer does not.
    fn ours(token: &str, branch: &str) -> Envelope {
        session_opened_event(
            &Session {
                sealed_bundle: None,
                token: SessionToken(token.to_owned()),
                worktree: std::path::PathBuf::from("/tmp/worktree"),
                branch: branch.to_owned(),
                base: "main".to_owned(),
                conflict: None,
                worktree_reuse: None,
            },
            &crate::event::Labels::default(),
        )
    }

    /// The net diff over real git: against the base a change is drafted on, with
    /// what the worktree has not committed and a file it has not added in it, from
    /// a base with no remote-tracking ref to read; the worktree's own index — what
    /// a publication commits from — left exactly as it was; and a read git refuses
    /// answered as one.
    #[test]
    fn a_net_diff_is_the_whole_change_against_its_base_and_leaves_the_index_alone() {
        let root =
            std::env::temp_dir().join(format!("onepipeline-net-diff-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("a scratch root");
        git_in(&root, &["init", "-q", "--initial-branch=main", "repo"]);
        let repo = root.join("repo");
        std::fs::write(repo.join("reader.md"), "read the plan from disk\n").expect("a file");
        git_in(&repo, &["add", "-A"]);
        git_in(&repo, &["commit", "-q", "-m", "feat: the reader"]);
        git_in(&repo, &["checkout", "-q", "-b", "feature"]);
        std::fs::write(repo.join("reader.md"), "read the plan, retrying\n").expect("a file");
        git_in(&repo, &["commit", "-q", "-am", "feat: retry"]);
        // Uncommitted, and a file nothing has added.
        std::fs::write(repo.join("reader.md"), "read the plan, retrying twice\n").expect("a file");
        std::fs::write(repo.join("retry.md"), "the retry policy\n").expect("a file");
        let index = || std::fs::read(repo.join(".git").join("index")).expect("the index");
        let before = index();

        let patch = net_diff(&repo, "main").expect("the diff reads");
        assert!(patch.contains("-read the plan from disk\n"), "{patch}");
        assert!(
            patch.contains("+read the plan, retrying twice\n"),
            "{patch}"
        );
        assert!(
            patch.contains("+++ b/retry.md") && patch.contains("+the retry policy"),
            "{patch}"
        );
        assert!(!patch.contains("retrying\n+"), "{patch}");
        assert_eq!(index(), before, "the worktree's own index moved");
        assert!(
            std::fs::read_dir(std::env::temp_dir())
                .expect("the temporary directory")
                .filter_map(std::result::Result::ok)
                .all(|entry| !entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with(&format!("onepipeline-net-diff-{}-", std::process::id()))),
            "the scratch index was left behind"
        );
        // A base git cannot name is a read refused, said in git's words.
        let refused = net_diff(&repo, "nowhere").expect_err("no such base");
        assert!(refused.contains("merge-base"), "{refused}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_net_diff_over_its_cap_is_cut_at_a_line_end_saying_where_and_how_much() {
        let patch = "+one\n+two\n+three\n".to_owned();
        assert_eq!(capped(patch.clone(), patch.len()), patch);
        let cut = capped(patch.clone(), 10);
        assert!(cut.starts_with("+one\n+two\n["), "{cut}");
        assert!(
            cut.contains("at byte 10 of 17: the last 7 bytes are not shown"),
            "{cut}"
        );
        assert!(!cut.contains("three"), "{cut}");
    }

    /// The conflict a session opened with rides its `session-opened` envelope in
    /// `onevcs`'s own shape and reads back off it; an opening without one carries
    /// no `conflict` key at all, and no other envelope answers one.
    #[test]
    fn an_opened_conflict_rides_the_session_opened_envelope_and_reads_back() {
        let conflict = onevcs::OpenConflict {
            paths: vec!["service.md".to_owned()],
            base_commit: "b".repeat(40),
            branch_tip: "t".repeat(40),
        };
        let opened = session_opened_event(
            &Session {
                conflict: Some(conflict.clone()),
                ..Session {
                    sealed_bundle: None,
                    token: SessionToken("s-abc".to_owned()),
                    worktree: std::path::PathBuf::from("/tmp/worktree"),
                    branch: "feature".to_owned(),
                    base: "main".to_owned(),
                    conflict: None,
                    worktree_reuse: None,
                }
            },
            &crate::event::Labels::default(),
        );
        assert_eq!(
            opened.payload.get("conflict"),
            Some(&serde_json::json!(conflict))
        );
        assert_eq!(conflict_opened_in(&opened), Some(conflict));

        let clean = ours("s-abc", "feature");
        assert!(!clean.payload.contains_key("conflict"));
        assert_eq!(conflict_opened_in(&clean), None);

        // Another producer's envelope of the same kind is not a session this
        // crate's executor opened, and a conflict that does not read as the
        // sibling's shape is not counted as one.
        let mut elsewhere = opened.clone();
        elsewhere.source = crate::event::Source::Pipeline;
        assert_eq!(conflict_opened_in(&elsewhere), None);
        let mut malformed = opened.clone();
        malformed.payload.insert(
            "conflict".to_owned(),
            serde_json::json!({"paths": "service.md"}),
        );
        assert_eq!(conflict_opened_in(&malformed), None);

        let mut relabelled = opened;
        relabelled.kind = crate::event::EventKind("session-closed".into());
        assert_eq!(conflict_opened_in(&relabelled), None);
    }

    /// What a session record is read for, and what is refused instead of read.
    ///
    /// The refusals are the point. This record is the only pointer a manager has
    /// at work an adoption left behind, so a value that is not whole, or not a
    /// name, sends them looking for a branch that does not exist — and one
    /// carrying a newline forges a line in a view that is read line by line.
    #[test]
    fn a_session_record_is_read_only_where_every_value_it_names_is_usable() {
        let read = DispatchSession::read_from(&ours("s-abc", "onevcs/s-abc"))
            .expect("a whole session record is read");
        assert_eq!(read.token(), &SessionToken("s-abc".into()));
        assert_eq!(read.branch().as_str(), "onevcs/s-abc");

        // The sibling's own record of the same session: the four fields this
        // crate reads, plus everything else `onevcs` knows about it. Those are
        // kept out of the way rather than refused — it is the producer's account
        // of the session, and a reader that rejected what it had not heard of
        // would drop the record this fold exists to read.
        let mut theirs = ours("s-abc", "onevcs/s-abc");
        // And on the stream `onevcs` writes it to, which is the session's own
        // token rather than this crate's namespaced spelling of it.
        theirs.stream = "s-abc".to_owned();
        for (key, value) in [
            ("identity", serde_json::json!("github.com/owner/service")),
            ("clone", serde_json::json!("/tmp/runs/s-abc/clone")),
            ("execution_checkout", serde_json::json!("/tmp/service")),
            ("publication_checkout", serde_json::json!("/tmp/service")),
            ("reused", serde_json::json!(true)),
        ] {
            theirs.payload.insert(key.to_owned(), value);
        }
        assert_eq!(
            DispatchSession::read_from(&theirs).as_ref(),
            Some(&read),
            "the sibling's own record of a session it opened was not read"
        );

        let without = |key: &str| {
            let mut event = ours("s-abc", "onevcs/s-abc");
            event.payload.remove(key);
            event
        };
        // A record about a session other than the one whose log carried it: the
        // stream is whose log it is, and a pointer at somebody else's work
        // arriving here is one nobody can check.
        let mut elsewhere = ours("s-elsewhere", "onevcs/s-elsewhere");
        elsewhere.stream = "onevcs-s-abc".to_owned();
        for (why, event) in [
            ("a record naming no branch at all", without("branch")),
            ("a record naming no token at all", without("token")),
            ("a record about another session entirely", elsewhere),
        ] {
            assert_eq!(
                DispatchSession::read_from(&event),
                None,
                "{why} was read as a session a manager can be sent to"
            );
        }
        for (why, value) in unusable() {
            assert_eq!(
                DispatchSession::read_from(&ours("s-abc", &value)),
                None,
                "a branch that is {why} was read as one a manager can be sent to"
            );
        }
        // A token is everything a branch is, and a plain name besides: both
        // libraries name a file by it, and a branch — which may hold a `/` —
        // this crate only ever hands back.
        let hops = [
            ("a directory hop", "..".to_owned()),
            ("carrying a path separator", "onevcs/../x".to_owned()),
        ];
        for (why, value) in unusable().into_iter().chain(hops) {
            let mut record = ours(&value, "onevcs/s-abc");
            record.stream = value.clone();
            assert_eq!(
                DispatchSession::read_from(&record),
                None,
                "a token that is {why} was read as one a session answers to"
            );
        }
    }

    /// Every value neither a branch nor a token may be, and why.
    ///
    /// One table, because one check answers for both and for the base a
    /// publication names beside them: a value that is not whole, or not a name,
    /// is the same fault wherever this crate reads one.
    fn unusable() -> Vec<(&'static str, String)> {
        vec![
            ("empty", String::new()),
            (
                "a line of its own",
                "onevcs/x\n  audit    running".to_owned(),
            ),
            ("carrying a space", "onevcs/ x".to_owned()),
            ("carrying a control character", "onevcs/x\u{7}".to_owned()),
            // A value that is *cut* is the one that reads as a name and is not
            // one: `onevcs` bounds a payload text field and says so beside it, so
            // a name this long may be a prefix of what the work is actually on.
            (
                "as long as the bound a producer cuts text at",
                "b".repeat(crate::event::MAX_PAYLOAD_TEXT_BYTES),
            ),
        ]
    }

    #[test]
    fn a_lifecycle_node_asks_for_the_session_its_fields_describe() {
        let node = Node {
            id: "service".into(),
            repo: Some("owner/repo".into()),
            branch: Some("feature".into()),
            base_branch: Some("main".into()),
            execution_checkout: Some("primary".into()),
            persona: Some("engineer".into()),
            task: Some("## What\nship".into()),
            ..Node::default()
        };
        let request = request_as_authored(&node).expect("a lifecycle node asks for a session");
        assert_eq!(request.repo, "owner/repo");
        assert_eq!(request.branch.as_deref(), Some("feature"));
        assert_eq!(request.base.as_deref(), Some("main"));
        assert_eq!(request.execution_checkout.as_deref(), Some("primary"));
        // Naming neither override asks for the host's own resolution.
        assert_eq!(request.pool, None);
        assert_eq!(request.overflow, None);

        // Naming both passes both through as the sibling's own types.
        let overriding = Node {
            pool: Some(0),
            overflow: Some(onevcs::Bound::Unlimited),
            ..node
        };
        let request =
            request_as_authored(&overriding).expect("a lifecycle node asks for a session");
        assert_eq!(request.pool, Some(0));
        assert_eq!(request.overflow, Some(onevcs::Bound::Unlimited));
        // A landing node asks for no label of its own; a preserve node says it keeps its work.
        assert!(request.labels.is_empty());
        let keeping = Node {
            publish: crate::plan::Publish::Preserve,
            ..overriding
        };
        let request = request_as_authored(&keeping).expect("a lifecycle node asks for a session");
        assert_eq!(
            request.labels,
            std::collections::BTreeMap::from([("publish".to_owned(), "preserve".to_owned())])
        );
    }

    #[test]
    fn a_cut_proposes_the_rendered_name_and_a_pinned_branch_proposes_none() {
        let naming = crate::branchname::Naming {
            template: crate::branchname::BranchTemplate::parse(
                crate::branchname::DEFAULT_TEMPLATE,
                crate::branchname::KEY,
            )
            .expect("the default parses"),
            plan_name: "demo".into(),
            plan_id: "plans:demo".into(),
            run: "demo-1".into(),
            public_name: None,
            sources: crate::branchname::Sources::default(),
        };
        let cut = Node {
            id: "service".into(),
            repo: Some("owner/repo".into()),
            ..Node::default()
        };
        let asked =
            |node: &Node| request_as_authored(node).expect("a lifecycle node opens a session");
        let request =
            opening_for(asked(&cut), &cut, Some(&Ok(naming.clone()))).expect("the default renders");
        assert_eq!(request.branch_name.as_deref(), Some("demo/service"));
        assert_eq!(
            request.branch, None,
            "a rendered name is never one to continue"
        );

        let pinned = Node {
            branch: Some("feature/kept".into()),
            ..cut.clone()
        };
        let request = opening_for(asked(&pinned), &pinned, Some(&Ok(naming.clone())))
            .expect("a pinned branch renders nothing");
        assert_eq!(request.branch.as_deref(), Some("feature/kept"));
        assert_eq!(request.branch_name, None);

        let unnamed = opening_for(asked(&cut), &cut, None).expect("no template renders nothing");
        assert_eq!(unnamed.branch_name, None);

        let broken = crate::branchname::Naming {
            template: crate::branchname::BranchTemplate::parse(
                "{{ task.key }}",
                crate::branchname::KEY,
            )
            .expect("it parses"),
            ..naming.clone()
        };
        let why = opening_for(asked(&cut), &cut, Some(&Ok(broken)))
            .expect_err("an undefined key does not render");
        assert!(why.contains("node 'service'"), "{why}");
    }

    #[test]
    fn a_direct_agent_node_asks_for_no_session() {
        let node = Node {
            id: "build".into(),
            persona: Some("engineer".into()),
            task: Some("## What\ndo it".into()),
            ..Node::default()
        };
        assert!(request_for(&node).is_none());
    }

    #[test]
    fn every_ending_a_publication_has_settles_the_node_under_its_own_name() {
        let sha = onevcs::Sha("abc".into());
        let url: onevcs::Url = "https://example.invalid/pull/7".parse().expect("a URL");
        assert_eq!(outcome_of(&PublishOutcome::Merged(sha)), "merged");
        assert_eq!(
            outcome_of(&PublishOutcome::ChangeOpen(url.clone())),
            "change-open"
        );
        assert_eq!(
            outcome_of(&PublishOutcome::ChangeDraft(url.clone())),
            "change-draft"
        );
        assert_eq!(
            outcome_of(&PublishOutcome::ChangeReviewDraft(url.clone())),
            "change-review-draft"
        );
        assert_eq!(REVIEW_DRAFTED, "change-review-draft");
        // A deferred republication remains an unlanded draft at its push.
        assert_eq!(
            outcome_of(&PublishOutcome::ChangeReviewDraftUnchecked(url.clone())),
            REVIEW_DRAFTED_UNCHECKED
        );
        assert_eq!(
            landing_of(&PublishOutcome::ChangeReviewDraftUnchecked(url.clone())),
            Some(crate::graph::Landing::Unlanded)
        );
        assert_eq!(outcome_of(&PublishOutcome::Queued(url)), "queued");
        assert_eq!(outcome_of(&PublishOutcome::NothingToPublish), "no-changes");
        // A failed publication settles under the word its **kind** earns, which
        // is what a caller branches on. Every kind, so the residual is proven to
        // be a residual rather than the only answer.
        let failed = |kind| {
            outcome_of(&PublishOutcome::Failed {
                kind,
                reason: "the publication said no".into(),
                retained: None,
                armed: None,
            })
        };
        assert_eq!(failed(onevcs::FailureKind::Gate), "publication-failed");
        assert_eq!(failed(onevcs::FailureKind::Invalid), "publication-failed");
        assert_eq!(
            failed(onevcs::FailureKind::NotImplemented),
            "publication-failed"
        );
        assert_eq!(failed(onevcs::FailureKind::ChecksFailed), "checks-failed");
        assert_eq!(
            failed(onevcs::FailureKind::ChecksUnsettled),
            "checks-unsettled"
        );
        assert_eq!(failed(onevcs::FailureKind::PushRejected), "push-rejected");
        assert_eq!(failed(onevcs::FailureKind::SyncConflict), "sync-conflict");
        assert_eq!(
            failed(onevcs::FailureKind::PushedUnverified),
            "pushed-unverified"
        );
        assert_eq!(
            failed(onevcs::FailureKind::HostPrerequisite),
            "infrastructure-failure"
        );
    }

    /// The green team draft's word is the one entry 100 of the divergence record
    /// names, and the contract and the README name it too.
    #[test]
    fn the_review_draft_word_is_what_the_divergence_record_names() {
        let docs = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("docs");
        let record = std::fs::read_to_string(docs.join("contract-divergences.md"))
            .expect("the divergence record ships");
        let entry = record
            .split("\n## ")
            .find(|entry| entry.starts_with("100."))
            .expect("the record carries entry 100");
        let block: serde_json::Value = entry
            .split("```json")
            .nth(1)
            .and_then(|rest| rest.split("```").next())
            .and_then(|block| serde_json::from_str(block).ok())
            .expect("entry 100 carries the json block this test drives");
        assert_eq!(block["outcomes"], serde_json::json!([REVIEW_DRAFTED]));
        assert_eq!(block["status"], "done");
        let contract =
            std::fs::read_to_string(docs.join("contract.md")).expect("the contract ships");
        assert!(
            contract.contains(&format!("`{REVIEW_DRAFTED}`")),
            "docs/contract.md does not name {REVIEW_DRAFTED}"
        );
        // And the README's account of it says the same status and word.
        let readme = std::fs::read_to_string(docs.join("../README.md"))
            .expect("the README ships")
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        assert!(
            readme.contains(&format!(
                "settles `done` with outcome `{REVIEW_DRAFTED}`, unlanded"
            )),
            "README.md does not say a green team draft settles done as {REVIEW_DRAFTED}"
        );
    }

    /// The held-for-release word, and the status it settles under, are the ones
    /// entry 141 of the divergence record names, and the contract and the README
    /// name both in the same breath.
    #[test]
    fn the_held_for_release_word_is_what_the_divergence_record_names() {
        let docs = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("docs");
        let record = std::fs::read_to_string(docs.join("contract-divergences.md"))
            .expect("the divergence record ships");
        let entry = record
            .split("\n## ")
            .find(|entry| entry.starts_with("141."))
            .expect("the record carries entry 141");
        let block: serde_json::Value = entry
            .split("```json")
            .nth(1)
            .and_then(|rest| rest.split("```").next())
            .and_then(|block| serde_json::from_str(block).ok())
            .expect("entry 141 carries the json block this test drives");
        let held = crate::graph::NodeStatus::CompleteHeld.as_str();
        assert_eq!(block["outcomes"], serde_json::json!([HELD_FOR_RELEASE]));
        assert_eq!(block["node_statuses"], serde_json::json!([held]));
        assert_eq!(
            crate::graph::NodeStatus::parse(held),
            Some(crate::graph::NodeStatus::CompleteHeld)
        );
        let flat = |path: std::path::PathBuf| {
            std::fs::read_to_string(&path)
                .unwrap_or_else(|error| panic!("{} ships: {error}", path.display()))
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
        };
        let said = format!("settles **`{held}`** with outcome **`{HELD_FOR_RELEASE}`**");
        assert!(
            flat(docs.join("contract.md")).contains(&said),
            "docs/contract.md does not say a held node {said}"
        );
        let said = format!("settles `{held}` with outcome `{HELD_FOR_RELEASE}`");
        assert!(
            flat(docs.join("../README.md")).contains(&said),
            "README.md does not say a held node {said}"
        );
    }

    /// Which endings this crate is willing to call landed.
    ///
    /// Exactly one: the case `onevcs` produces holding the commit the change
    /// reached its base at. The two that carry a change-request URL are the ones
    /// a policy asking for an immediate merge produces when the host has not
    /// merged, so a derivation that read the policy — or that read "the
    /// publication succeeded" — would call both of them landed. That is the
    /// false report this whole distinction exists to remove, so it is stated
    /// case by case here rather than left to a catch-all.
    #[test]
    fn only_a_change_observed_on_its_base_is_called_landed() {
        use crate::graph::Landing;
        let url: onevcs::Url = "https://example.invalid/pull/7".parse().expect("a URL");
        assert_eq!(
            landing_of(&PublishOutcome::Merged(onevcs::Sha("abc".into()))),
            Some(Landing::Landed)
        );
        // A change request somebody has to merge, one nobody may merge yet, and
        // one the host is holding behind checks: each is a change that has not
        // reached its base.
        assert_eq!(
            landing_of(&PublishOutcome::ChangeOpen(url.clone())),
            Some(Landing::Unlanded)
        );
        assert_eq!(
            landing_of(&PublishOutcome::ChangeDraft(url.clone())),
            Some(Landing::Unlanded)
        );
        // Green and kept as a draft for its user's review is done, and still not
        // on its base: nothing merged it.
        assert_eq!(
            landing_of(&PublishOutcome::ChangeReviewDraft(url.clone())),
            Some(Landing::Unlanded)
        );
        assert_eq!(
            landing_of(&PublishOutcome::Queued(url)),
            Some(Landing::Unlanded)
        );
        // Neither of these has a change of its own to land, and neither is
        // reported as though it might: a branch its base already carried settles
        // `no-changes`, and a publication that failed settles `failed`.
        assert_eq!(landing_of(&PublishOutcome::NothingToPublish), None);
        assert_eq!(
            landing_of(&PublishOutcome::Failed {
                kind: onevcs::FailureKind::PushRejected,
                reason: "the merge path refused the publishing push".into(),
                retained: None,
                armed: None,
            }),
            None
        );
    }

    #[test]
    fn a_change_request_is_where_a_human_reads_it_and_a_local_merge_names_none() {
        let url: onevcs::Url = "https://example.invalid/pull/7".parse().expect("a URL");
        assert_eq!(
            change_url(&PublishOutcome::ChangeOpen(url.clone())).as_deref(),
            Some("https://example.invalid/pull/7")
        );
        assert_eq!(
            change_url(&PublishOutcome::ChangeReviewDraft(url.clone())).as_deref(),
            Some("https://example.invalid/pull/7")
        );
        assert_eq!(
            change_url(&PublishOutcome::ChangeReviewDraftUnchecked(url.clone())).as_deref(),
            Some("https://example.invalid/pull/7")
        );
        assert_eq!(
            change_url(&PublishOutcome::Queued(url)).as_deref(),
            Some("https://example.invalid/pull/7")
        );
        assert_eq!(
            change_url(&PublishOutcome::Merged(onevcs::Sha("abc".into()))),
            None
        );
        assert_eq!(change_url(&PublishOutcome::NothingToPublish), None);
    }

    #[test]
    fn a_publication_records_what_the_sibling_said_it_did() {
        let url: onevcs::Url = "https://example.invalid/pull/7".parse().expect("a URL");
        let published = Publication {
            session: SessionToken("s-1".into()),
            branch: "onepipeline/service".into(),
            policy: MergePolicy::ChangeOpen,
            outcome: PublishOutcome::ChangeOpen(url),
        };
        let event = published_event(&published, &crate::event::Labels::default());
        assert_eq!(event.stream, "onevcs-onepipeline/service");
        assert_eq!(event.payload["branch"], "onepipeline/service");
        assert_eq!(event.payload["policy"], "change-open");
        assert_eq!(event.payload["outcome"], "change-open");
        assert_eq!(event.payload["url"], "https://example.invalid/pull/7");
        // The publication's own record says where the change got to, so a reader
        // watching the stream sees it at the moment it happened rather than only
        // in the settlement folded from it afterwards.
        assert_eq!(event.payload["landing"], "unlanded");

        let merged = Publication {
            outcome: PublishOutcome::Merged(onevcs::Sha("abc".into())),
            ..published
        };
        let event = published_event(&merged, &crate::event::Labels::default());
        assert_eq!(event.payload["landing"], "landed");

        // Nothing to publish is nothing to land, and the record says so by
        // carrying no claim rather than by carrying the convenient one.
        let empty = Publication {
            outcome: PublishOutcome::NothingToPublish,
            ..merged
        };
        let event = published_event(&empty, &crate::event::Labels::default());
        assert_eq!(event.payload["landing"], serde_json::Value::Null);
    }

    /// What reads as a session-open conflict — a refusal this engine no longer
    /// asks for, still classified — and what deliberately does not.
    ///
    /// The decision this drives stops a node retrying and blocks the subtree
    /// under it until a person answers, so the only thing that may reach it is
    /// the refusal [`session_refusal`] composed at the executor seam.
    /// `tests/e2e/lifecycle.rs` drives the real conflict end to end and reads the
    /// decision it raises; what is held here is everything that *resembles* one
    /// and is not — which no journey can drive, because a dispatch has no way to
    /// make its own prose arrive as the seam's own refusal.
    #[test]
    fn only_the_refusal_this_module_composed_reads_as_a_session_open_conflict() {
        let refused = session_refusal(onevcs::Error::SyncConflict {
            reason: "both sides changed README.md".into(),
        });
        assert!(
            session_open_conflicted(&refused),
            "the refusal this module composes for the conflict was not read as one: {refused}"
        );

        // Every other refusal of the same call keeps its retries.
        let invalid = session_refusal(onevcs::Error::Invalid {
            reason: "no such base".into(),
        });
        assert!(
            !session_open_conflicted(&invalid),
            "a refusal no part of this is was read as the conflict: {invalid}"
        );

        // A dispatch quoting the marker in its own account of itself is not the
        // seam saying it, wherever in the sentence the words land.
        assert!(!session_open_conflicted(&Error::Sibling {
            tool: ONEVCS,
            message: format!("the agent reported that {SESSION_OPEN_CONFLICT}"),
        }));

        // Nor is a refusal spelled this way by anything that is not `onevcs`.
        assert!(!session_open_conflicted(&Error::Sibling {
            tool: "oneagentgraph",
            message: format!("{SESSION_OPEN_CONFLICT}: sync conflict"),
        }));

        // Nor a failure of this crate's own that is not a sibling's at all.
        assert!(!session_open_conflicted(&Error::Invalid(format!(
            "{SESSION_OPEN_CONFLICT}: sync conflict"
        ))));
    }

    /// What reads as an exhausted pool at session open, and what deliberately
    /// does not — on [`only_the_refusal_this_module_composed_reads_as_a_session_open_conflict`]'s
    /// terms, because the decision this one drives takes a node out of flight
    /// without a settlement. `tests/e2e/lifecycle.rs` drives the real refusal
    /// end to end against the linked sibling.
    #[test]
    fn only_the_refusal_this_module_composed_reads_as_an_exhausted_pool() {
        let refused = session_refusal(onevcs::Error::PoolExhausted {
            reason: "no session of github.com/owner/service can be placed now".into(),
        });
        assert!(
            session_open_exhausted(&refused),
            "the refusal this module composes for the exhausted pool was not read as one: \
             {refused}"
        );
        assert!(
            refused.to_string().contains("can be placed now"),
            "the sibling's own account of the refusal was dropped: {refused}"
        );
        // The two markers are two decisions, and neither reads as the other.
        assert!(!session_open_conflicted(&refused));
        assert!(!session_open_exhausted(&session_refusal(
            onevcs::Error::SyncConflict {
                reason: "both sides changed README.md".into(),
            }
        )));

        // Every other refusal of the same call keeps its retries.
        let invalid = session_refusal(onevcs::Error::Invalid {
            reason: "no such base".into(),
        });
        assert!(!session_open_exhausted(&invalid));

        // A dispatch quoting the marker in its own account of itself is not the
        // seam saying it, nor is a refusal spelled this way by anything that is
        // not `onevcs`, nor a failure of this crate's own.
        assert!(!session_open_exhausted(&Error::Sibling {
            tool: ONEVCS,
            message: format!("the agent reported that {SESSION_OPEN_EXHAUSTED}"),
        }));
        assert!(!session_open_exhausted(&Error::Sibling {
            tool: "oneagentgraph",
            message: format!("{SESSION_OPEN_EXHAUSTED}: pool exhausted"),
        }));
        assert!(!session_open_exhausted(&Error::Invalid(format!(
            "{SESSION_OPEN_EXHAUSTED}: pool exhausted"
        ))));
    }

    /// A worktree cut the way `onevcs` cuts a session's: a base repository with
    /// one commit, a shared non-checkout clone of it whose `origin` is that base,
    /// and a worktree on a fresh branch from `origin/main`.
    ///
    /// Real git, because what [`level_with_base`] reads is git's own reflog and
    /// its own ancestry, and a double for either would be an oracle for what
    /// this test wants to know.
    fn a_cut_worktree(name: &str) -> (std::path::PathBuf, std::path::PathBuf) {
        let root =
            std::env::temp_dir().join(format!("onepipeline-level-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("a scratch root");
        let base = root.join("base");
        let clone = root.join("clone");
        let worktree = root.join("worktree");
        git_in(&root, &["init", "-q", "--initial-branch=main", "base"]);
        std::fs::write(base.join("README.md"), "seed\n").expect("the seed file");
        git_in(&base, &["add", "-A"]);
        git_in(&base, &["commit", "-q", "-m", "chore: seed"]);
        // Taken as a push target below, which a checkout refuses for its own
        // branch; the cut origin is a bare repository too.
        git_in(
            &base,
            &["config", "receive.denyCurrentBranch", "updateInstead"],
        );
        git_in(
            &root,
            &["clone", "-q", "--shared", "--no-checkout", "base", "clone"],
        );
        git_in(
            &clone,
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                "work",
                &worktree.to_string_lossy(),
                "origin/main",
            ],
        );
        (base, worktree)
    }

    /// Run git as the test's own actor, refusing anything but success.
    fn git_in(dir: &std::path::Path, args: &[&str]) {
        let ran = std::process::Command::new("git")
            .args(args)
            .current_dir(dir)
            .env("GIT_AUTHOR_NAME", "test")
            .env("GIT_AUTHOR_EMAIL", "test@example.invalid")
            .env("GIT_COMMITTER_NAME", "test")
            .env("GIT_COMMITTER_EMAIL", "test@example.invalid")
            .output()
            .expect("git runs");
        assert!(
            ran.status.success(),
            "`git {}` in {}: {}",
            args.join(" "),
            dir.display(),
            String::from_utf8_lossy(&ran.stderr)
        );
    }

    /// A commit written into the worktree, on the branch it has checked out.
    fn commit_in(worktree: &std::path::Path, name: &str) {
        std::fs::write(worktree.join(name), format!("{name}\n")).expect("the file");
        git_in(worktree, &["add", "-A"]);
        git_in(worktree, &["commit", "-q", "-m", &format!("feat: {name}")]);
    }

    /// What a conflicted dispatch is told about the base's commits, read over real
    /// git: only the commits touching an unmerged path, newest first, at most
    /// [`MERGE_COMMITS_LISTED`](crate::plan::MERGE_COMMITS_LISTED) of them with
    /// the rest counted, a subject cut where a line stops being one — and a
    /// listing git refuses reported as not made rather than as empty.
    #[test]
    fn a_merge_in_progress_lists_the_bases_commits_on_the_unmerged_paths_and_bounds_them() {
        let root = std::env::temp_dir().join(format!("onepipeline-merge-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("a scratch root");
        git_in(&root, &["init", "-q", "--initial-branch=main", "repo"]);
        let repo = root.join("repo");
        commit_in(&repo, "seed.md");
        let head = |repo: &std::path::Path| {
            let out = std::process::Command::new("git")
                .args(["rev-parse", "HEAD"])
                .current_dir(repo)
                .output()
                .expect("git runs");
            String::from_utf8_lossy(&out.stdout).trim().to_owned()
        };
        let tip = head(&repo);
        let listed = crate::plan::MERGE_COMMITS_LISTED;
        for n in 0..listed + 2 {
            std::fs::write(repo.join("a.md"), format!("{n}\n")).expect("the file");
            git_in(&repo, &["add", "-A"]);
            let subject = if n == listed + 1 {
                format!("feat: {}", "x".repeat(300))
            } else {
                format!("feat: a {n}")
            };
            git_in(&repo, &["commit", "-q", "-m", &subject]);
        }
        commit_in(&repo, "b.md");
        let base_commit = head(&repo);
        let session = |worktree: std::path::PathBuf, paths: &[&str]| Session {
            sealed_bundle: None,
            token: SessionToken("s-merge".to_owned()),
            worktree,
            branch: "feature".to_owned(),
            base: "main".to_owned(),
            conflict: Some(onevcs::OpenConflict {
                paths: paths.iter().map(|path| (*path).to_owned()).collect(),
                base_commit: base_commit.clone(),
                branch_tip: tip.clone(),
            }),
            worktree_reuse: None,
        };

        let merge = merge_in_progress(&session(repo.clone(), &["a.md"])).expect("a conflict");
        let commits = merge.commits.expect("git listed them");
        assert_eq!(commits.len(), listed, "{commits:#?}");
        assert_eq!(merge.unlisted, 2);
        assert!(
            commits.iter().all(|line| !line.contains("b.md")),
            "{commits:#?}"
        );
        assert!(
            commits[0].ends_with('…') && commits[0].chars().count() == 161,
            "the long subject was not cut: {}",
            commits[0]
        );
        assert!(
            commits[1].ends_with(&format!("feat: a {listed}")),
            "{commits:#?}"
        );

        let untouched = merge_in_progress(&session(repo.clone(), &["c.md"])).expect("a conflict");
        assert_eq!(untouched.commits, Some(Vec::new()));
        assert_eq!(untouched.unlisted, 0);

        let unread = merge_in_progress(&session(root.join("no-such-worktree"), &["a.md"]))
            .expect("a conflict");
        assert_eq!(unread.commits, None);

        let mut clean = session(repo, &["a.md"]);
        clean.conflict = None;
        assert_eq!(merge_in_progress(&clean), None);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A level branch is told apart by whether **this dispatch wrote a commit**
    /// the branch carries, and movement alone is not that.
    ///
    /// One worktree per situation the read has to tell apart, over real git: the
    /// reflog and the ancestry are git's own, and what the read claims — "the
    /// base already carries what this dispatch committed" — is only true where a
    /// commit was written here, since this dispatch began, and is still on the
    /// branch. A worker that fast-forwarded or reset onto a commit the base
    /// already had moved `HEAD` and committed nothing, and used to be reported as
    /// the former; so did one taking up a worktree an earlier dispatch had
    /// committed in.
    #[test]
    fn a_level_branch_is_told_by_a_commit_written_here_and_not_by_movement_alone() {
        use std::time::{Duration, SystemTime, UNIX_EPOCH};
        // Begun at the epoch: every entry the worktree's reflog holds is this
        // dispatch's, which is what a fresh cut gives.
        let level =
            |worktree: &std::path::Path| super::level_with_base(worktree, "main", UNIX_EPOCH);
        let wrote = |worktree: &std::path::Path| level(worktree).map(|read| read.wrote);
        let land = |worktree: &std::path::Path| {
            git_in(worktree, &["push", "-q", "origin", "HEAD:refs/heads/main"]);
            git_in(worktree, &["fetch", "-q", "origin"]);
        };

        // Fresh: level, and nothing written.
        let (_, fresh) = a_cut_worktree("fresh");
        assert_eq!(
            level(&fresh),
            Some(LevelBranch {
                branch: "work".into(),
                base: "origin/main".into(),
                wrote: Wrote::Nothing,
            })
        );

        // The base moved and the worker fast-forwarded onto it — and, in a
        // second worktree, reset onto it. `HEAD` moved in both; neither wrote.
        for (name, catch_up) in [
            ("ff", vec!["merge", "-q", "--ff-only", "origin/main"]),
            ("reset", vec!["reset", "-q", "--hard", "origin/main"]),
        ] {
            let (base, worktree) = a_cut_worktree(name);
            commit_in(&base, "landed-by-somebody-else.md");
            git_in(&worktree, &["fetch", "-q", "origin"]);
            git_in(&worktree, &catch_up);
            assert_eq!(
                wrote(&worktree),
                Some(Wrote::Nothing),
                "{name}: a worker that moved onto a commit the base already had was read as \
                 having committed it"
            );
        }

        // Every way git writes a commit here, each landed on the base by the
        // worker itself: written here, still on the branch, and the base carries
        // it. `git commit` is what a worker ordinarily runs; the rest are git's
        // other spellings of the same act, each driven for real so the reflog
        // subject read is the one git stamps rather than one written out here.
        let (_, landed) = a_cut_worktree("landed");
        commit_in(&landed, "mine.md");
        land(&landed);
        assert_eq!(wrote(&landed), Some(Wrote::ACommitTheBaseCarries), "commit");

        // Picked off a side branch of the base's, and `-x`, so the pick is a
        // commit of its own rather than — same tree, same parent, same second —
        // the very object it was picked from.
        let (base, picked) = a_cut_worktree("picked");
        git_in(&base, &["checkout", "-q", "-b", "side"]);
        commit_in(&base, "elsewhere.md");
        git_in(&base, &["checkout", "-q", "main"]);
        git_in(&picked, &["fetch", "-q", "origin"]);
        git_in(&picked, &["cherry-pick", "-x", "origin/side"]);
        // A pick is a new commit, so the base does not carry it until it is
        // landed: ahead by one until then.
        assert_eq!(level(&picked), None, "a cherry-picked commit read as level");
        land(&picked);
        assert_eq!(
            wrote(&picked),
            Some(Wrote::ACommitTheBaseCarries),
            "cherry-pick"
        );

        let (base, merged) = a_cut_worktree("merged");
        commit_in(&merged, "mine.md");
        commit_in(&base, "theirs.md");
        git_in(&merged, &["fetch", "-q", "origin"]);
        git_in(
            &merged,
            &["merge", "-q", "--no-ff", "-m", "merge", "origin/main"],
        );
        land(&merged);
        assert_eq!(wrote(&merged), Some(Wrote::ACommitTheBaseCarries), "merge");

        let (base, rebased) = a_cut_worktree("rebased");
        commit_in(&rebased, "mine.md");
        commit_in(&base, "theirs.md");
        git_in(&rebased, &["fetch", "-q", "origin"]);
        git_in(&rebased, &["rebase", "-q", "origin/main"]);
        land(&rebased);
        assert_eq!(
            wrote(&rebased),
            Some(Wrote::ACommitTheBaseCarries),
            "rebase"
        );

        // The patch comes off a side branch of the base's, like the pick above,
        // so `main` stays at the seed and the applied commit is a commit of its
        // own that the landing then carries. Taken off `main` itself, the
        // landing only fast-forwards when `am` reproduces the base's very
        // object — same tree, same parent, same author date, and a committer
        // date in the same second — which a slow runner does not give, and
        // which would land nothing even when it did.
        let (base, applied) = a_cut_worktree("applied");
        git_in(&base, &["checkout", "-q", "-b", "side"]);
        commit_in(&base, "patch.md");
        let patch = std::process::Command::new("git")
            .args(["format-patch", "-1", "--stdout", "side"])
            .current_dir(&base)
            .output()
            .expect("git runs");
        assert!(patch.status.success());
        git_in(&base, &["checkout", "-q", "main"]);
        std::fs::write(applied.join("../patch.mbox"), &patch.stdout).expect("the patch");
        git_in(&applied, &["am", "-q", "../patch.mbox"]);
        assert_eq!(level(&applied), None, "an applied patch read as level");
        land(&applied);
        assert_eq!(wrote(&applied), Some(Wrote::ACommitTheBaseCarries), "am");

        // The worker wrote a commit and then reset it away: written here, but
        // the branch no longer carries it, so the base does not either.
        let (_, undone) = a_cut_worktree("undone");
        commit_in(&undone, "undone.md");
        git_in(&undone, &["reset", "-q", "--hard", "origin/main"]);
        assert_eq!(
            wrote(&undone),
            Some(Wrote::Nothing),
            "a commit reset off the branch was read as one the base carries"
        );

        // A worktree taken up again: an earlier dispatch wrote a commit here
        // that the base then took, and this dispatch — begun after it — wrote
        // nothing. The reflog still holds the earlier commit; it is not this
        // dispatch's. Stamped a day earlier through git's own clock rather
        // than waited for, and read from three beginnings: the second before
        // the stamp, the stamp's own second, and an hour after it.
        let (_, resumed) = a_cut_worktree("resumed");
        std::fs::write(resumed.join("earlier.md"), "earlier\n").expect("the file");
        git_in(&resumed, &["add", "-A"]);
        let earlier = SystemTime::now() - Duration::from_secs(86_400);
        let stamp = format!(
            "@{} +0000",
            earlier
                .duration_since(UNIX_EPOCH)
                .expect("after the epoch")
                .as_secs()
        );
        let dated = std::process::Command::new("git")
            .args(["commit", "-q", "-m", "feat: earlier"])
            .current_dir(&resumed)
            .env("GIT_AUTHOR_NAME", "test")
            .env("GIT_AUTHOR_EMAIL", "test@example.invalid")
            .env("GIT_COMMITTER_NAME", "test")
            .env("GIT_COMMITTER_EMAIL", "test@example.invalid")
            .env("GIT_AUTHOR_DATE", &stamp)
            .env("GIT_COMMITTER_DATE", &stamp)
            .status()
            .expect("git runs");
        assert!(dated.success());
        land(&resumed);
        assert_eq!(
            wrote(&resumed),
            Some(Wrote::ACommitTheBaseCarries),
            "read as the dispatch that wrote it, the commit counts"
        );
        let begun = |began: SystemTime| {
            super::level_with_base(&resumed, "main", began).map(|read| read.wrote)
        };
        assert_eq!(
            begun(earlier - Duration::from_secs(1)),
            Some(Wrote::ACommitTheBaseCarries),
            "a commit stamped the second after this dispatch began was not read as its own"
        );
        // The boundary itself: a dispatch begun in the commit's own second waited
        // that second out before it could have written anything, so the commit
        // is the earlier dispatch's. This is the stop-and-retry that landed
        // within one second on a hosted runner.
        assert_eq!(
            begun(earlier),
            Some(Wrote::Nothing),
            "a commit stamped in the second this dispatch began was read as this one's"
        );
        assert_eq!(
            begun(earlier + Duration::from_secs(3_600)),
            Some(Wrote::Nothing),
            "a commit an earlier dispatch wrote in this worktree was read as this one's"
        );

        // Not level at all: a commit the base does not have, and a dirty tree
        // the sibling would commit at publication.
        let (_, ahead) = a_cut_worktree("ahead");
        commit_in(&ahead, "ahead.md");
        assert_eq!(
            level(&ahead),
            None,
            "a branch ahead of its base read as level"
        );
        let (_, dirty) = a_cut_worktree("dirty");
        std::fs::write(dirty.join("dirty.md"), "uncommitted\n").expect("the file");
        assert_eq!(level(&dirty), None, "a dirty worktree read as level");
        let (_, edited) = a_cut_worktree("edited");
        std::fs::write(edited.join("README.md"), "seed, reworded\n").expect("the file");
        assert_eq!(
            level(&edited),
            None,
            "a rewritten tracked file read as level"
        );
        let (_, staged) = a_cut_worktree("staged");
        git_in(&staged, &["rm", "-q", "README.md"]);
        assert_eq!(level(&staged), None, "a staged deletion read as level");

        // Level, though `git status` says otherwise: under `core.autocrlf=true`
        // the checkout wrote `README.md` with CRLF, and the worker rewrote it
        // with LF and the very content the base carries. Status calls it
        // modified on the size alone, and a commit of it is refused as nothing
        // to commit — which is what the publication used to fail on. Git for
        // Windows sets that option system-wide, and the hosted `cross` leg met
        // it there; set here so every platform reads the same tree.
        let (_, normalised) = a_cut_worktree("normalised");
        git_in(&normalised, &["config", "core.autocrlf", "true"]);
        // Removed and checked out again rather than checked out over: a file
        // whose stat still matches the index is one a checkout leaves alone.
        std::fs::remove_file(normalised.join("README.md")).expect("the file");
        git_in(&normalised, &["checkout", "-q", "--", "README.md"]);
        assert_eq!(
            std::fs::read(normalised.join("README.md")).expect("the file"),
            b"seed\r\n",
            "the checkout under autocrlf did not write CRLF, so nothing is being proved"
        );
        std::fs::write(normalised.join("README.md"), "seed\n").expect("the file");
        let status = std::process::Command::new("git")
            .args(["status", "--porcelain"])
            .current_dir(&normalised)
            .output()
            .expect("git runs");
        assert_eq!(
            String::from_utf8_lossy(&status.stdout).trim(),
            "M README.md",
            "git status no longer over-reports the rewrite, so nothing is being proved"
        );
        assert_eq!(
            wrote(&normalised),
            Some(Wrote::Nothing),
            "a tracked file rewritten with what the base carries, differing only in \
             line endings the index normalises away, was not read as level"
        );

        for name in [
            "fresh",
            "ff",
            "reset",
            "landed",
            "picked",
            "merged",
            "rebased",
            "applied",
            "undone",
            "resumed",
            "ahead",
            "dirty",
            "edited",
            "staged",
            "normalised",
        ] {
            let _ = std::fs::remove_dir_all(
                std::env::temp_dir()
                    .join(format!("onepipeline-level-{name}-{}", std::process::id())),
            );
        }
    }

    /// Waiting a second out returns with the clock in a later whole second than
    /// the one it was given, and returns at once for a beginning already past.
    #[test]
    fn the_second_a_dispatch_began_in_is_over_before_its_first_session_opens() {
        use std::time::{Duration, SystemTime, UNIX_EPOCH};
        let seconds = |at: SystemTime| {
            at.duration_since(UNIX_EPOCH)
                .expect("after the epoch")
                .as_secs()
        };
        let began = SystemTime::now();
        super::wait_out_the_second(began);
        assert!(
            seconds(SystemTime::now()) > seconds(began),
            "the wait returned inside the second it was asked to leave"
        );

        // Already over: nothing to wait for.
        let long_ago = SystemTime::now() - Duration::from_secs(60);
        let asked = std::time::Instant::now();
        super::wait_out_the_second(long_ago);
        assert!(
            asked.elapsed() < Duration::from_secs(1),
            "a second already past was waited for"
        );
        // And one the clock cannot place at all.
        super::wait_out_the_second(UNIX_EPOCH - Duration::from_secs(1));
    }

    /// The reflog subjects that record a commit being written, against the ones
    /// git stamps for movement onto a commit that already existed.
    #[test]
    fn a_reflog_entry_that_wrote_a_commit_is_told_from_one_that_only_moved_head() {
        for wrote in [
            "commit: feat: one",
            "commit (amend): feat: one",
            "commit (initial): chore: seed",
            "commit (merge): Merge branch 'x'",
            "cherry-pick: feat: one",
            "am: feat: one",
            "rebase (pick): feat: one",
            "rebase (continue): feat: one",
            "merge origin/main: Merge made by the 'ort' strategy.",
            "pull: Merge made by the 'ort' strategy.",
        ] {
            assert!(super::reflog_entry_wrote_a_commit(wrote), "{wrote}");
        }
        for moved in [
            "",
            "reset: moving to origin/main",
            "reset: moving to HEAD",
            "checkout: moving from main to work",
            "merge origin/main: Fast-forward",
            "pull: Fast-forward",
            "rebase (start): checkout origin/main",
            "rebase (finish): returning to refs/heads/work",
            "rebase (abort): returning to refs/heads/work",
        ] {
            assert!(!super::reflog_entry_wrote_a_commit(moved), "{moved:?}");
        }
    }

    /// The three answers [`session_tip`] gives, against three real streams.
    ///
    /// The distinction is the whole of why the type has three cases: a session
    /// that committed nothing left its branch where it stood, and a stream
    /// nothing could read says nothing about where the branch stands — so
    /// `crate::lifecycle` hands an attempt back for the first and spends it for
    /// the second. Driven through the sibling's own reader over files on disk,
    /// because "the reader refuses this batch" is a fact about that reader.
    ///
    /// It takes [`scratch_home_held`] for the reason the journey below states:
    /// `ONEVCS_HOME` is process-global and this crate's unit tests share one
    /// process.
    #[test]
    fn a_session_tip_tells_a_branch_that_did_not_move_from_one_nothing_could_read() {
        let _home = super::scratch_home_held();
        let root = std::env::temp_dir().join(format!("onepipeline-tip-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("streams")).expect("a scratch state root");
        std::env::set_var(onevcs_home(), &root);

        let record = |token: &str, seq: u64, kind: &str, payload: serde_json::Value| {
            serde_json::json!({
                "v": 1,
                "ts": "2026-01-01T00:00:00.000Z",
                "stream": token,
                "seq": seq,
                "source": "vcs",
                "kind": kind,
                "labels": {},
                "payload": payload,
                "artifacts": [],
            })
            .to_string()
        };
        let write = |token: &str, body: String| {
            std::fs::write(root.join("streams").join(format!("{token}.ndjson")), body)
                .expect("the stream is written");
        };
        let opened = |token: &str| record(token, 1, "session-opened", serde_json::json!({}));
        let committed = |token: &str, sha: &str| {
            record(
                token,
                2,
                "commit-preserved",
                serde_json::json!({"branch": "b", "sha": sha}),
            )
        };

        // A session that committed: the branch stands at what it recorded.
        let at = "s-tip-committed";
        write(at, format!("{}\n{}\n", opened(at), committed(at, "c0ffee")));
        assert_eq!(
            session_tip(&SessionToken(at.into())),
            SessionTip::At(Commit::of("c0ffee").expect("a commit this crate carries"))
        );

        // A session that committed nothing: `onevcs` commits a worktree only
        // where it holds something to commit, so the branch stands where it
        // stood — which is evidence, and not the absence of it.
        let unmoved = "s-tip-nothing";
        write(unmoved, format!("{}\n", opened(unmoved)));
        assert_eq!(
            session_tip(&SessionToken(unmoved.into())),
            SessionTip::Unmoved
        );

        // A stream cut mid-record. This answered `Unknown` before `onevcs` 0.24.0:
        // its typed reader refused the whole batch, so the session was one this
        // crate could not read. That release reads its stream through the bus
        // reader, which hands back the whole records before a line no newline has
        // ended and holds that line back without saying so — so the branch stands
        // where the whole records put it, and the commit is read the moment its
        // line is. What is lost is telling a torn record from no record at all:
        // entry 75 of `docs/contract-divergences.md` proposes `onevcs` expose the
        // reader's torn report so this can answer `Unknown` again.
        let torn = "s-tip-torn";
        let whole = committed(torn, "decaf");
        write(torn, format!("{}\n{}", opened(torn), &whole[..20]));
        assert_eq!(
            session_tip(&SessionToken(torn.into())),
            SessionTip::Unmoved,
            "the records before a torn line were not read for what they hold"
        );
        write(torn, format!("{}\n{whole}\n", opened(torn)));
        assert_eq!(
            session_tip(&SessionToken(torn.into())),
            SessionTip::At(Commit::of("decaf").expect("a commit this crate carries")),
            "a commit whose line was finished was not read"
        );

        // A stream nothing wrote at all: refused by name, and equally unknown.
        assert_eq!(
            session_tip(&SessionToken("s-tip-neverwritten".into())),
            SessionTip::Unknown
        );

        // And a recorded commit this crate will not carry. The session did
        // commit, whatever the value is, so this is not the branch standing
        // still either.
        let forged = "s-tip-forged";
        write(
            forged,
            format!(
                "{}\n{}\n",
                opened(forged),
                committed(forged, "c0ffee\u{7}bad")
            ),
        );
        assert_eq!(
            session_tip(&SessionToken(forged.into())),
            SessionTip::Unknown,
            "a commit that would forge a row was read as a session that committed nothing"
        );

        // The `Option` the older reader answers with is this, collapsed.
        assert_eq!(
            branch_head_in(&SessionToken(at.into())),
            Some("c0ffee".to_string())
        );
        assert_eq!(branch_head_in(&SessionToken(unmoved.into())), None);
        // And the torn stream, once its writer finished the line, is the commit.
        assert_eq!(
            branch_head_in(&SessionToken(torn.into())),
            Some("decaf".to_string())
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    /// What this crate reads from a session stream that is not whole.
    ///
    /// `onevcs` appends a record as *two* writes — the line, then its newline —
    /// so a reader can see the line before its terminator, and its typed reader
    /// advances its cursor over whatever `str::lines` yields. That was carried
    /// in as a known risk on exactly the path a publication is followed on, and
    /// a stream read wrongly is a publication that looks like it never
    /// happened. So it is exercised rather than reasoned about.
    ///
    /// One test, not three: `ONEVCS_HOME` is process-global, and separate tests
    /// would set it from separate threads and read one another's state root. The
    /// other module that needs a scratch root takes turns with this one through
    /// [`scratch_home_held`], which is held for as long as this root is pointed at.
    #[test]
    fn a_session_stream_that_is_not_whole_is_read_for_what_it_holds() {
        let _home = super::scratch_home_held();
        let root = std::env::temp_dir().join(format!("onepipeline-stream-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("streams")).expect("a scratch state root");
        std::env::set_var(onevcs_home(), &root);

        let record = |token: &str, seq: u64, kind: &str| {
            serde_json::json!({
                "v": 1,
                "ts": "2026-01-01T00:00:00.000Z",
                "stream": token,
                "seq": seq,
                "source": "vcs",
                "kind": kind,
                "labels": {},
                "payload": {},
                "artifacts": [],
            })
            .to_string()
        };
        let write = |token: &str, body: String| {
            std::fs::write(root.join("streams").join(format!("{token}.ndjson")), body)
                .expect("the stream is written");
        };
        let seqs = |envelopes: &[Envelope]| envelopes.iter().map(|e| e.seq).collect::<Vec<_>>();

        // A whole record whose newline has not been written yet. It is read when
        // its newline lands — the bus reader's torn-line rule, which the sibling
        // reads through — and read *once*: the cursor that stopped before it hands
        // it back with the record after it, and never again.
        let torn = "s-unterminated";
        let followed = SessionToken(torn.to_owned());
        write(
            torn,
            format!(
                "{}\n{}",
                record(torn, 1, "session-opened"),
                record(torn, 2, "push")
            ),
        );
        let mut stream = opened(&followed, None).expect("the stream opens");
        assert_eq!(
            seqs(&next_batch(&mut stream, &followed)),
            vec![1],
            "a record whose newline was still unwritten was handed over unfinished"
        );
        write(
            torn,
            format!(
                "{}\n{}\n{}\n",
                record(torn, 1, "session-opened"),
                record(torn, 2, "push"),
                record(torn, 3, "session-closed")
            ),
        );
        assert_eq!(
            seqs(&next_batch(&mut stream, &followed)),
            vec![2, 3],
            "the terminator arriving lost the record or handed one back a second time"
        );

        // A line that is not a whole envelope — a stream cut mid-record. Before
        // `onevcs` 0.24.0 this handed back nothing: its typed reader refused the
        // batch, and the whole record before the tear was lost with it (entry 17
        // of `docs/contract-divergences.md`). That release reads through the bus
        // reader, so the whole records before it are handed back and the torn one
        // alone is not — held back as the line its writer has not finished, and
        // reported nowhere this crate can read, which entry 75 proposes it expose.
        let cut = "s-cutmidline";
        let whole = record(cut, 1, "session-opened");
        let partial = record(cut, 2, "push");
        write(cut, format!("{whole}\n{}", &partial[..20]));
        assert_eq!(
            seqs(&events(&SessionToken(cut.to_owned()), None)),
            vec![1],
            "the records before a torn one were not read for what they hold"
        );

        // And a stream nothing wrote at all is not an empty one: it is refused
        // by name, which is what stops a token nobody opened reading as a
        // session that recorded nothing.
        assert!(events(&SessionToken("s-neverwritten".into()), None).is_empty());

        let _ = std::fs::remove_dir_all(&root);
    }

    /// A follow nobody finishes still relays its stream as it grows, and ends on
    /// its own once it asks whether its session closed — every
    /// [`FOLLOW_CLOSED_ASK`] rather than on every read of the stream.
    ///
    /// The session here has no record at all, which [`settled`] answers as closed
    /// for the reason it gives; a session somebody else closed takes the same arm.
    /// Driven through [`follow`] itself over a real stream on disk, and timed only
    /// as loosely as the interval it is about.
    ///
    /// The cadence is held here rather than by a journey. The arm it paces is driven
    /// end to end by `tests/e2e/unreadable_sessions.rs`, where a live attached run's
    /// follow meets its session's record going unreadable and says so; but *how
    /// often* it asks prints nothing — a follow that asked on every pass would end the
    /// same way, only sooner and dearer — so the interval is asserted where the clock
    /// it runs on can be watched without the binary's own instrumentation.
    #[test]
    fn a_follow_nobody_finishes_relays_its_stream_and_ends_once_it_asks_after_its_session() {
        let _home = super::scratch_home_held();
        let root = std::env::temp_dir().join(format!("onepipeline-asked-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("streams")).expect("a scratch state root");
        std::env::set_var(onevcs_home(), &root);

        let token = "s-closed-elsewhere";
        let record = |seq: u64, kind: &str| {
            serde_json::json!({
                "v": 1,
                "ts": "2026-01-01T00:00:00.000Z",
                "stream": token,
                "seq": seq,
                "source": "vcs",
                "kind": kind,
                "labels": {},
                "payload": {},
                "artifacts": [],
            })
            .to_string()
        };
        let stream = root.join("streams").join(format!("{token}.ndjson"));
        std::fs::write(&stream, format!("{}\n", record(1, "session-opened")))
            .expect("the stream is written");

        let relayed = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&relayed);
        let began = std::time::Instant::now();
        let follower = follow(
            &SessionToken(token.into()),
            None,
            Box::new(move |envelope| sink.lock().expect("the relay").push(envelope.seq)),
        )
        .expect("the stream is followed");
        std::thread::sleep(Duration::from_millis(300));
        std::fs::write(
            &stream,
            format!("{}\n{}\n", record(1, "session-opened"), record(2, "push")),
        )
        .expect("the stream grows");

        let reader = follower.reader.as_ref().expect("the follow has a reader");
        std::thread::sleep(Duration::from_secs(2));
        assert!(
            !reader.is_finished(),
            "the follow asked whether its session closed sooner than every {FOLLOW_CLOSED_ASK:?}"
        );
        let deadline = FOLLOW_CLOSED_ASK + Duration::from_secs(5);
        while !reader.is_finished() && began.elapsed() < deadline {
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(
            reader.is_finished(),
            "a follow whose session closed elsewhere was still running after {deadline:?}"
        );
        assert_eq!(
            *relayed.lock().expect("the relay"),
            vec![1, 2],
            "the follow did not relay its stream, before and after it started, before it ended"
        );
        let _ = follower.finish();
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Every item [`side_by_side`] is handed is read once and answered in the order
    /// it was handed, whatever number of helpers is asked for — none at all among
    /// them, which is also what a host that starts none of them leaves.
    #[test]
    fn reads_side_by_side_are_each_answered_once_in_the_order_asked() {
        for helpers in [0, 1, 7] {
            for count in [0, 1, 9] {
                let items: Vec<usize> = (0..count).collect();
                let calls = std::sync::atomic::AtomicUsize::new(0);
                let read = side_by_side(&items, helpers, |item| {
                    calls.fetch_add(1, Ordering::Relaxed);
                    item * 10
                });
                assert_eq!(
                    read,
                    items.iter().map(|item| item * 10).collect::<Vec<_>>(),
                    "{count} items over {helpers} helpers were not each answered in order"
                );
                assert_eq!(
                    calls.into_inner(),
                    count,
                    "an item was read twice or not at all"
                );
            }
        }
    }

    /// With a helper to take one, two reads are under way at the same moment.
    ///
    /// Held here rather than by a journey: what it is about is invisible on every
    /// command's output — a render prints the same lines whether its reads ran one
    /// after another or together — and a journey could only infer it from the host's
    /// clock, which is the load this exists to cut. So each read waits for another
    /// to be under way beside it, and says whether one was: read one after another,
    /// the first waits out the whole of its patience alone.
    #[test]
    fn reads_side_by_side_are_under_way_at_once() {
        let under_way = std::sync::Mutex::new(0_usize);
        let arrived = std::sync::Condvar::new();
        let met = side_by_side(&[(), ()], 1, |()| {
            let mut count = under_way.lock().expect("the count");
            *count += 1;
            arrived.notify_all();
            let (count, waited) = arrived
                .wait_timeout_while(count, Duration::from_secs(10), |count| *count < 2)
                .expect("the count");
            drop(count);
            !waited.timed_out()
        });
        assert_eq!(
            met,
            [true, true],
            "the two reads were not under way at once"
        );
    }

    /// [`landings_now`] reads each node the run recorded a branch for, of that
    /// branch, and hands the answers back by node in the order asked; a node with no
    /// branch has nothing to read and is left out.
    #[test]
    fn landings_now_reads_each_node_s_recorded_branch_in_the_order_asked() {
        let _home = super::scratch_home_held();
        let root =
            std::env::temp_dir().join(format!("onepipeline-side-by-side-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("a scratch state root");
        std::env::set_var(onevcs_home(), &root);

        let mut state = crate::projection::RunState::default();
        for node in ["a", "c", "d"] {
            state.branches.insert(node.into(), format!("me/{node}"));
        }
        let nodes: Vec<String> = ["d", "a", "b", "c"].map(String::from).to_vec();
        let asked: Vec<&String> = nodes.iter().collect();
        let read = landings_now(&state, &asked);
        let expected: Vec<(String, LandingRead)> = ["d", "a", "c"]
            .map(|node| {
                (
                    node.to_owned(),
                    landing_now(node, &format!("me/{node}"), None),
                )
            })
            .to_vec();
        assert_eq!(read, expected);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Two nodes naming one branch in one repository — a rework and the node it
    /// replaced — are read once between them, and each is handed that one answer;
    /// the same branch in another repository is a read of its own.
    ///
    /// Counted off the render record [`crate::rendercost`] writes, which is the
    /// account of every read a render takes.
    ///
    /// Here rather than in a journey because nothing outside the process can count
    /// it: the reads this saves are the driver's close-out's, which runs outside any
    /// render, so no record a journey reads names them — and from outside, one read
    /// and two of the same branch answer the same. The journey that takes this path,
    /// a rework closing out beside the node it replaced, is
    /// `tests/e2e/review_round.rs`, which holds its cost only as the round's whole
    /// count of `git` processes; telling the repositories apart is held here alone,
    /// because no offline journey registers one branch name in two repositories.
    #[test]
    fn landings_now_reads_a_branch_two_nodes_name_once() {
        let _home = super::scratch_home_held();
        let _measuring = crate::rendercost::MEASURING
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let root =
            std::env::temp_dir().join(format!("onepipeline-one-read-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("a scratch state root");
        std::env::set_var(onevcs_home(), &root);
        let record = root.join("render-cost.jsonl");
        std::env::set_var(crate::rendercost::RENDER_COST_ENV, &record);

        let mut state = crate::projection::RunState::default();
        for (node, repo) in [
            ("a", "owner/service"),
            ("a-rework-1", "owner/service"),
            ("b", "owner/other"),
        ] {
            state.graph.insert(crate::plan::Node {
                id: node.into(),
                repo: Some(repo.into()),
                ..crate::plan::Node::default()
            });
        }
        for node in ["a", "a-rework-1", "b"] {
            state.branches.insert(node.into(), "me/a".into());
        }
        let nodes: Vec<String> = ["a-rework-1", "a", "b"].map(String::from).to_vec();
        let asked: Vec<&String> = nodes.iter().collect();
        let read = {
            let _render =
                crate::rendercost::rendering(crate::rendercost::Rendered::Summary, "one-read");
            landings_now(&state, &asked)
        };
        std::env::remove_var(crate::rendercost::RENDER_COST_ENV);

        let by_node: Vec<&str> = read.iter().map(|(node, _)| node.as_str()).collect();
        assert_eq!(
            by_node,
            ["a-rework-1", "a", "b"],
            "handed back in the order asked"
        );
        assert_eq!(
            read[0].1, read[1].1,
            "the two nodes were told different things"
        );
        let written = std::fs::read_to_string(&record).expect("the render was recorded");
        let reads: Vec<serde_json::Value> = written
            .lines()
            .map(|line| serde_json::from_str(line).expect("a JSON line"))
            .filter(|act: &serde_json::Value| act["act"] == "landing-read")
            .collect();
        let asked_of: Vec<(&str, &str)> = reads
            .iter()
            .map(|act| {
                (
                    act["node"].as_str().unwrap_or_default(),
                    act["repo"].as_str().unwrap_or_default(),
                )
            })
            .collect();
        assert_eq!(asked_of.len(), 2, "{written}");
        assert!(
            asked_of.contains(&("a-rework-1", "owner/service")),
            "{written}"
        );
        assert!(asked_of.contains(&("b", "owner/other")), "{written}");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// An answer in hand for one node answers each other node naming the same
    /// branch in the same repository, and no node naming it in another, naming
    /// another branch, or naming none.
    ///
    /// Here rather than in a journey for the reason `landings_now`'s own test above
    /// gives: one read and two of one branch answer the same from outside, and no
    /// offline journey registers one branch name in two repositories.
    #[test]
    fn an_answer_in_hand_answers_every_node_naming_its_branch_in_its_repository() {
        let mut state = crate::projection::RunState::default();
        for (node, repo, branch) in [
            ("a", "owner/service", Some("me/a")),
            ("a-rework-1", "owner/service", Some("me/a")),
            ("elsewhere", "owner/other", Some("me/a")),
            ("b", "owner/service", Some("me/b")),
            ("unpublished", "owner/service", None),
        ] {
            state.graph.insert(crate::plan::Node {
                id: node.into(),
                repo: Some(repo.into()),
                ..crate::plan::Node::default()
            });
            if let Some(branch) = branch {
                state.branches.insert(node.into(), branch.into());
            }
        }
        let nodes: Vec<String> = ["a", "a-rework-1", "elsewhere", "b", "unpublished"]
            .map(String::from)
            .to_vec();
        let asked: Vec<&String> = nodes.iter().collect();
        let held = BTreeMap::from([("a-rework-1".to_owned(), "the rework's answer")]);
        let shared = sharing_work(&state, &asked, held);
        assert_eq!(
            shared,
            BTreeMap::from([
                ("a".to_owned(), "the rework's answer"),
                ("a-rework-1".to_owned(), "the rework's answer"),
            ])
        );
    }

    /// The variable naming the sibling's state root, spelled once.
    ///
    /// `onevcs` publishes no constant for it, so the test that points it at a
    /// scratch root says it here rather than in three places.
    fn onevcs_home() -> &'static str {
        "ONEVCS_HOME"
    }

    /// An envelope that cannot cross into this crate's type is **reported** and
    /// the rest of its batch is still relayed.
    ///
    /// The one thing the wire crossing added. Each producer declares its own
    /// vocabulary now, and `onevcs`'s source is the core's *open* newtype while
    /// this crate's is a closed enum of the three producers — so a word outside
    /// that set is an envelope the sibling hands over quite happily and this
    /// crate has no value for. Dropping it silently is what makes a later reader
    /// of the merged store conclude nothing happened, and refusing the batch
    /// would throw away the publication around it; so it is said on stderr,
    /// naming the session and the reason, and the follow keeps going.
    ///
    /// Driven through the relay path — `events`, which is `next_batch` over a
    /// real `onevcs::EventStream` — against a stream file, because no journey can
    /// make the linked sibling write a source word it does not have. The reader
    /// under test is this crate's own; nothing is doubled.
    ///
    /// It takes [`scratch_home_held`] because `ONEVCS_HOME` is process-global
    /// and this crate's unit tests share one process.
    #[test]
    fn an_envelope_that_does_not_cross_is_reported_and_the_batch_around_it_is_relayed() {
        let _home = super::scratch_home_held();
        let root =
            std::env::temp_dir().join(format!("onepipeline-uncrossable-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("streams")).expect("a scratch state root");
        std::env::set_var(onevcs_home(), &root);

        let token = SessionToken("s-uncrossable".into());
        let line = |seq: u64, source: &str, kind: &str| {
            serde_json::json!({
                "v": 1,
                "ts": "2026-01-01T00:00:00.000Z",
                "stream": token.0,
                "seq": seq,
                "source": source,
                "kind": kind,
                "phase": "development",
                "labels": {},
                "payload": {},
                "artifacts": [],
            })
            .to_string()
        };
        // The middle line is the one this crate has no `Source` for. It is a
        // whole, valid envelope of the *sibling's* vocabulary, which is the case
        // that matters: a line neither of them can read is refused by the
        // sibling's reader long before it reaches here.
        let batch = [
            line(1, onevcs::SOURCE_WORD, "session-opened"),
            line(2, "harness", "fetch"),
            line(3, onevcs::SOURCE_WORD, "push"),
        ]
        .join("\n")
            + "\n";
        std::fs::write(
            root.join("streams").join(format!("{}.ndjson", token.0)),
            &batch,
        )
        .expect("the stream is written");

        // The sibling really does hand all three over: without that, this would
        // prove nothing about what the crossing decided.
        let mut sibling = EventStream::open(&token).expect("the stream opens");
        assert_eq!(
            sibling
                .read()
                .expect("the sibling reads its own stream")
                .len(),
            3,
            "the sibling did not hand over the envelope this crate cannot cross"
        );

        let merged = events(&token, None);
        assert_eq!(
            merged
                .iter()
                .map(|envelope| (envelope.seq, envelope.kind.0.clone()))
                .collect::<Vec<_>>(),
            vec![(1, "session-opened".to_owned()), (3, "push".to_owned())],
            "the envelopes around the one that did not cross were not relayed"
        );
        for envelope in &merged {
            assert_eq!(envelope.source, crate::event::Source::Vcs);
            assert_eq!(
                envelope.dimensions.phase,
                Some(crate::event::Phase::Development)
            );
        }

        // And the refusal names the session and says why, which is what stops the
        // loss being silent. Composed here rather than captured off stderr: the
        // sentence `next_batch` prints is this one, and a test that scraped the
        // stream would be reading the terminal rather than the decision.
        let uncrossable: onevcs::Envelope =
            serde_json::from_str(&line(2, "harness", "fetch")).expect("the sibling reads it");
        let refusal = relayed(uncrossable).expect_err("it does not cross");
        let said = relay_refusal(&token, "fetch seq 2", &refusal);
        assert!(
            said.contains(&token.0) && said.contains("fetch seq 2") && said.contains("harness"),
            "the refusal does not name the session, the record, and the word it could not \
             read: {said}"
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    /// The marks a reader starts from are the store's own, one series per stream.
    ///
    /// A store holds more than one producer's records, so a fold that kept a
    /// single mark would let the higher series hide the lower one's next record.
    #[test]
    fn the_marks_a_later_reader_starts_from_are_folded_from_what_the_store_holds() {
        let wrote = |stream: &str, seq: u64| Envelope {
            v: crate::event::ENVELOPE_VERSION,
            ts: "2026-01-01T00:00:00.000Z".into(),
            stream: stream.to_owned(),
            seq,
            source: crate::event::Source::Vcs,
            kind: crate::event::EventKind("release-observed".into()),
            dimensions: crate::event::Phase::Release.into(),
            labels: crate::event::Labels::default(),
            payload: serde_json::Map::new(),
            artifacts: Vec::new(),
        };
        // A store holding two producers' records, each in its own series and
        // neither of them contiguous: what a run is handed of a stream its
        // producer shares across runs is the part correlated to its own work.
        let held = vec![wrote("s-1", 1), wrote("s-1", 2), wrote("releases-abc", 7)];
        let marks = Watermarks::of_relayed(&held);
        for envelope in &held {
            assert!(
                !marks.beyond(envelope),
                "a record the store already holds would be relayed again: {envelope:?}"
            );
        }
        // And each stream continues from its own mark, so the higher series
        // cannot hide the lower one's next record.
        assert!(marks.beyond(&wrote("s-1", 3)));
        assert!(marks.beyond(&wrote("releases-abc", 8)));
        assert!(!marks.beyond(&wrote("releases-abc", 6)));
        // A stream nothing was relayed from is entirely unread, first record and
        // all: a producer numbering from zero is not a producer that said nothing.
        assert!(marks.beyond(&wrote("releases-def", 0)));
    }

    /// A relayed `onevcs` envelope is the same value whether it crossed as a
    /// value or as a line.
    ///
    /// The sibling declares its own vocabulary, so the crossing is the wire
    /// shape the two share by contract: [`relayed`] takes the value a session's
    /// stream hands over, and the line that value serializes to reads back as
    /// the same thing — kind, phase, the `member` attribution and a key nobody
    /// reserves, and the artifact, all as the producer stamped them.
    #[test]
    fn a_relayed_envelope_keeps_the_kind_and_attribution_its_producer_wrote() {
        let mut labels = onevcs::Labels {
            member: Some("worker".into()),
            ..onevcs::Labels::default()
        };
        labels
            .extra
            .insert("session".into(), serde_json::json!("s-1"));
        let produced = onevcs::Envelope {
            v: 1,
            ts: "2026-01-01T00:00:00.000Z".into(),
            stream: "s-1".into(),
            seq: 4,
            source: onevcs::Source::from(onevcs::SOURCE_WORD),
            kind: kind_of(onevcs::EventKind::ChangeOpened),
            dimensions: onevcs::Phase::Review.into(),
            labels,
            payload: serde_json::Map::new(),
            artifacts: vec![onevcs::ArtifactRef {
                id: "a-1".into(),
                kind: "log".into(),
                bytes: 12,
            }],
        };
        let line = serde_json::to_string(&produced).expect("the sibling's envelope serializes");
        let as_line: Envelope = serde_json::from_str(&line).expect("the line reads back");
        let as_value: Envelope = relayed(produced).expect("the value crosses");
        assert_eq!(as_line, as_value);

        assert_eq!(as_value.kind.0, "change-opened");
        assert_eq!(as_value.source, crate::event::Source::Vcs);
        assert_eq!(as_value.seq, 4);
        assert_eq!(as_value.dimensions.phase, Some(crate::event::Phase::Review));
        assert_eq!(as_value.labels.member.as_deref(), Some("worker"));
        assert_eq!(as_value.labels.extra["session"], "s-1");
        assert_eq!(as_value.artifacts[0].id, "a-1");
        // And in the producer's own byte order: the reserved `member` before a key
        // nobody reserves.
        assert!(
            line.contains(r#""labels":{"member":"worker","session":"s-1"}"#),
            "{line}"
        );
    }

    /// A read that did not get an answer says what refused, on one line.
    ///
    /// The one thing this seam decides: a refusal is **not** the sibling saying
    /// the work has not landed, and reading it as one is what would send somebody
    /// to publish work the base already carries. The sibling's answers travel
    /// whole and are read where they are printed — see `views::evidence` and
    /// `Reported::stands` — so there is nothing else to decide here.
    ///
    /// Stripped, because the message is somebody else's and a rendered line is
    /// one line.
    #[test]
    fn a_read_that_got_no_answer_says_what_refused_rather_than_that_nothing_landed() {
        let refused = read_of(Err(onevcs::Error::Invalid {
            reason: "no such repository\nand a second line".into(),
        }));
        assert_eq!(
            refused,
            LandingRead::Refused {
                because: "this host could not decide it: invalid input: no such repository and \
                          a second line"
                    .into()
            }
        );
        assert!(!proved_landed_from(&refused), "a refusal read as a landing");

        // And the sibling's own answers reach a caller unchanged.
        let landed = read_of(Ok(onevcs::Landed::Yes {
            evidence: onevcs::LandingEvidence::RecordedLanding {
                commit: onevcs::Sha("abc1234".into()),
            },
        }));
        assert!(matches!(
            &landed,
            LandingRead::Answered(onevcs::Landed::Yes { .. })
        ));
        assert!(proved_landed_from(&landed));
    }

    /// A repository registered in a scratch `onevcs` home, as an operator
    /// registers one: a bare origin, a checkout of it, and a branch per name in
    /// `branches`, each carrying a commit of its own and pushed.
    ///
    /// Real git and the real sibling, because what a [`LandingPass`] shares is the
    /// sibling's answer about a real repository, and a double for either would be
    /// an oracle for what these tests want to know. Registered by its path, so
    /// nothing here is a hosted identity and nothing asks a host.
    fn a_registered_repository(name: &str, branches: &[&str]) -> (std::path::PathBuf, String) {
        let root =
            std::env::temp_dir().join(format!("onepipeline-pass-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let home = root.join("home");
        std::fs::create_dir_all(&home).expect("a scratch state root");
        std::env::set_var(onevcs_home(), &home);
        std::fs::write(
            home.join("rules.yml"),
            "version: 4\nrules: []\ndefault:\n  publication: local-direct\n  approvals: none\n",
        )
        .expect("the rules file is written");
        git_in(
            &root,
            &[
                "init",
                "-q",
                "--bare",
                "--initial-branch=main",
                "origin.git",
            ],
        );
        git_in(&root, &["clone", "-q", "origin.git", "service"]);
        let checkout = root.join("service");
        commit_in(&checkout, "README.md");
        git_in(&checkout, &["push", "-q", "-u", "origin", "main"]);
        for branch in branches {
            git_in(&checkout, &["checkout", "-q", "-b", branch, "main"]);
            commit_in(&checkout, &format!("{}.md", branch.replace('/', "-")));
            git_in(&checkout, &["push", "-q", "origin", branch]);
        }
        git_in(&checkout, &["checkout", "-q", "main"]);
        let code = {
            use clap::Parser;
            onevcs::run(&onevcs::cli::Cli::parse_from([
                "onevcs",
                "register",
                &checkout.to_string_lossy(),
            ]))
        };
        assert_eq!(code, 0, "onevcs refused to register the scratch checkout");
        let repo = checkout.to_string_lossy().into_owned();
        (checkout, repo)
    }

    /// Take one branch onto `main` and onto the origin, the way a landing does:
    /// under the trailer naming the commit it lands, which the sibling reads as a
    /// landing.
    fn land_in(checkout: &std::path::Path, branch: &str) {
        let tip = git_out(checkout, &["rev-parse", branch]).trim().to_owned();
        git_in(
            checkout,
            &[
                "merge",
                "-q",
                "--no-ff",
                "-m",
                &format!("chore: land {branch}\n\nOnevcs-Landed-Commit: {tip}\n"),
                branch,
            ],
        );
        git_in(checkout, &["push", "-q", "origin", "main"]);
    }

    /// How many times `run`'s passes asked the sibling about a repository, off the
    /// record [`crate::rendercost`] writes.
    fn repository_asks(record: &std::path::Path, run: &str) -> usize {
        std::fs::read_to_string(record)
            .unwrap_or_default()
            .lines()
            .map(|line| serde_json::from_str::<serde_json::Value>(line).expect("a JSON line"))
            .filter(|act| act["run"] == run && act["act"] == "repository-asked")
            .count()
    }

    /// The question one branch of `repo` is, asked for a node of the same name.
    fn question<'a>(branch: &'a str, repo: &'a str) -> Question<'a> {
        Question {
            node: branch,
            branch,
            repo: Some(repo),
        }
    }

    /// Whether a read decided the work is on its base, refusing a read that did
    /// not decide at all: a refusal here is a fixture that did not happen.
    fn landed(read: &LandingRead) -> bool {
        match read {
            LandingRead::Answered(landed) => landed.is_landed(),
            LandingRead::Refused { because } => panic!("the read was refused: {because}"),
        }
    }

    /// Inside one pass an answer is shared — a branch landed behind the pass's
    /// back is still answered as it was read — **until this process publishes**:
    /// the publication path's count of moved branches makes the next question
    /// about the repository read again, in the same pass, and answer what the
    /// publication did. A later pass reads afresh whatever happened in between.
    ///
    /// Here rather than in a journey because no pass of the binary asks about one
    /// repository twice around a publication: a render publishes nothing, and the
    /// driver's re-read and close-out each ask once. So nothing outside the
    /// process can see the second question this holds.
    #[test]
    fn a_publication_inside_a_pass_makes_its_next_question_read_again() {
        let _home = super::scratch_home_held();
        let _measuring = crate::rendercost::MEASURING
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let (checkout, repo) = a_registered_repository("published", &["me/a", "me/b"]);
        let record = checkout.with_file_name("render-cost.jsonl");
        std::env::set_var(crate::rendercost::RENDER_COST_ENV, &record);
        let run = "a-publication-inside-a-pass";
        {
            let _render = crate::rendercost::rendering(crate::rendercost::Rendered::Reconcile, run);
            let _pass = passing();
            let first = landings_of(&[question("me/a", &repo), question("me/b", &repo)]);
            assert!(
                !landed(&first[0]) && !landed(&first[1]),
                "neither branch is on its base yet: {first:?}"
            );
            assert_eq!(
                repository_asks(&record, run),
                1,
                "two branches, one repository"
            );

            // Landed by somebody else: nothing in this process moved a branch, so
            // the pass still answers what it read and asks nothing.
            land_in(&checkout, "me/a");
            assert_eq!(
                landings_of(&[question("me/a", &repo)]),
                vec![first[0].clone()],
                "the pass did not share what it had read"
            );
            assert_eq!(repository_asks(&record, run), 1);

            // Published from here: the very count `publish` keeps.
            moving_branches(|| land_in(&checkout, "me/b"));
            let after = landings_of(&[question("me/a", &repo), question("me/b", &repo)]);
            assert!(
                landed(&after[0]) && landed(&after[1]),
                "an answer outlived the publication that changed it: {after:?}"
            );
            assert_eq!(
                repository_asks(&record, run),
                2,
                "the next question after a publication was not read again"
            );
        }
        let next = "the-pass-after";
        {
            let _render =
                crate::rendercost::rendering(crate::rendercost::Rendered::Reconcile, next);
            let _pass = passing();
            assert!(landed(&landings_of(&[question("me/a", &repo)])[0]));
        }
        assert_eq!(repository_asks(&record, next), 1, "a new pass read nothing");
        std::env::remove_var(crate::rendercost::RENDER_COST_ENV);
        let _ = std::fs::remove_dir_all(checkout.parent().expect("a scratch root"));
    }

    /// What the engine's current reconcile pass read is shared with **another**
    /// pass beside it — the close-out after a render, a render beside the loop —
    /// and asked of nobody again; a branch this process moves retires it, so the
    /// next pass to ask reads the state the move made; and once the loop waits,
    /// nothing read before the wait is shared.
    ///
    /// Here rather than in a journey for the reason the publication's test above
    /// gives: a binary's passes never ask about one repository around a move of
    /// their own, so nothing outside the process can see the question after it.
    #[test]
    fn the_engine_pass_shares_its_reads_with_other_passes_until_a_move_or_its_wait() {
        let _home = super::scratch_home_held();
        let _measuring = crate::rendercost::MEASURING
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let (checkout, repo) = a_registered_repository("shared", &["me/a", "me/b"]);
        let record = checkout.with_file_name("render-cost.jsonl");
        std::env::set_var(crate::rendercost::RENDER_COST_ENV, &record);
        let asked_in = |run: &str, ask: &dyn Fn() -> Vec<LandingRead>| {
            let _render = crate::rendercost::rendering(crate::rendercost::Rendered::Reconcile, run);
            let _pass = passing();
            ask()
        };
        pass_begins();
        let first = asked_in("render", &|| {
            landings_of(&[question("me/a", &repo), question("me/b", &repo)])
        });
        assert!(!landed(&first[0]) && !landed(&first[1]), "{first:?}");
        assert_eq!(repository_asks(&record, "render"), 1);

        // The close-out, a pass of its own, takes up what the render read.
        let again = asked_in("close-out", &|| {
            landings_of(&[question("me/a", &repo), question("me/b", &repo)])
        });
        assert_eq!(again, first, "the second pass answered differently");
        assert_eq!(
            repository_asks(&record, "close-out"),
            0,
            "a read the engine's pass already held was asked again"
        );

        // This process lands `me/b`: the next pass reads, and answers the landing.
        moving_branches(|| land_in(&checkout, "me/b"));
        let after = asked_in("after-the-move", &|| {
            landings_of(&[question("me/b", &repo)])
        });
        assert!(
            landed(&after[0]),
            "an answer outlived the landing this process made: {after:?}"
        );
        assert_eq!(repository_asks(&record, "after-the-move"), 1);

        // Landed by somebody else, then the loop waits: nothing read before the
        // wait is shared after it, so the next pass reads `me/a` as it now is.
        land_in(&checkout, "me/a");
        pass_waits();
        pass_begins();
        let next = asked_in("next-pass", &|| landings_of(&[question("me/a", &repo)]));
        assert!(landed(&next[0]), "a read crossed the loop's wait: {next:?}");
        assert_eq!(repository_asks(&record, "next-pass"), 1);
        pass_waits();
        std::env::remove_var(crate::rendercost::RENDER_COST_ENV);
        let _ = std::fs::remove_dir_all(checkout.parent().expect("a scratch root"));
    }

    /// A read is shared only with the pass it began in. One claimed in a pass the
    /// loop has since replaced — it starts the next pass without waiting whenever the
    /// last one moved the run — finishes answering from before a landing made outside
    /// the engine in between: shared into the new pass it would overwrite that pass's
    /// own answer, a claim or a wait from the old pass would take the new pass's up,
    /// and a read begun outside any pass would be shared at all. None of them is.
    ///
    /// Here rather than in a journey: a driver leaves a pass within milliseconds and
    /// starts the next one only when something moves the run, so holding a read
    /// claimed inside one across into the next takes a third failpoint and a
    /// bus-driven pass. `landing`'s
    /// `a_landing_read_begun_between_passes_is_not_the_close_out_s_answer` drives the
    /// read begun between passes through the binary.
    #[test]
    fn a_read_is_shared_only_with_the_pass_it_began_in() {
        let _home = super::scratch_home_held();
        let _measuring = crate::rendercost::MEASURING
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let (checkout, repo) = a_registered_repository("rollover", &["me/a"]);
        let asked: Asked = (Some(repo.clone()), "me/a".to_owned());
        let moved = BRANCHES_MOVED.load(Ordering::SeqCst);
        let read = || {
            read_repository(Some(&repo), &[question("me/a", &repo)], moved)
                .pop()
                .expect("one question is one answer")
        };

        // Claimed in one pass, and answered before the branch lands.
        pass_begins();
        let old = current_pass();
        assert!(matches!(claim_read(&asked, old, moved), Claim::Mine));
        let stale = read();
        assert!(!landed(&stale), "{stale:?}");

        // Landed outside the engine, and the loop goes straight on to its next pass,
        // which reads the landing for itself.
        land_in(&checkout, "me/a");
        pass_begins();
        let new = current_pass();
        assert_ne!(new, old);
        assert!(
            matches!(claim_read(&asked, new, moved), Claim::Mine),
            "the new pass took up a read the old one had claimed"
        );
        let fresh = read();
        assert!(landed(&fresh), "{fresh:?}");
        share_read(asked.clone(), new, moved, &fresh);

        // The old pass's read finishes now, and so does one begun outside any pass:
        // the new pass still answers the landing.
        share_read(asked.clone(), old, moved, &stale);
        share_read(asked.clone(), None, moved, &stale);
        match claim_read(&asked, new, moved) {
            Claim::Answered(shared) => assert!(
                landed(&shared),
                "a read from before the pass overwrote its answer: {shared:?}"
            ),
            _ => panic!("the new pass lost the answer it read"),
        }
        // And a claim or a wait from the old pass is handed nothing the new one holds.
        assert!(
            matches!(claim_read(&asked, old, moved), Claim::Mine),
            "a claim from an ended pass took up the next pass's answer"
        );
        assert!(
            awaited_read(&asked, old, moved).is_none(),
            "a wait from an ended pass took up the next pass's answer"
        );
        assert!(matches!(claim_read(&asked, None, moved), Claim::Mine));
        pass_waits();
        let _ = std::fs::remove_dir_all(checkout.parent().expect("a scratch root"));
    }

    /// A branch this process moves inside one pass — here a real
    /// [`preserve_branch`], the push that puts a branch on its origin — makes the
    /// next question about that repository read again rather than reuse what the
    /// pass read before it: a landed branch that has gained a commit since is
    /// answered as the work it now is, not as the landing it was.
    ///
    /// Here rather than in a journey for the reason the publication's test above
    /// gives.
    #[test]
    fn a_branch_moved_inside_a_pass_makes_its_next_question_read_again() {
        let _home = super::scratch_home_held();
        let _measuring = crate::rendercost::MEASURING
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let (checkout, repo) = a_registered_repository("moved", &["me/c"]);
        land_in(&checkout, "me/c");
        let record = checkout.with_file_name("render-cost.jsonl");
        std::env::set_var(crate::rendercost::RENDER_COST_ENV, &record);
        let run = "a-branch-moved-inside-a-pass";
        {
            let _render = crate::rendercost::rendering(crate::rendercost::Rendered::Reconcile, run);
            let _pass = passing();
            assert!(
                landed(&landings_of(&[question("me/c", &repo)])[0]),
                "the landed branch is not read as landed"
            );

            // The branch goes on past its landing, and is pushed.
            git_in(&checkout, &["checkout", "-q", "me/c"]);
            commit_in(&checkout, "after-the-landing.md");
            git_in(&checkout, &["checkout", "-q", "main"]);
            let preserved = preserve_branch(&repo, "me/c", &onevcs::TermScope::Identities(vec![]));
            assert!(
                preserved.is_ok(),
                "the branch was not pushed: {preserved:?}"
            );

            let after = landings_of(&[question("me/c", &repo)]);
            assert!(
                matches!(
                    &after[0],
                    LandingRead::Answered(onevcs::Landed::InPart { .. })
                ),
                "a branch moved in this pass was answered from before it moved: {after:?}"
            );
            assert_eq!(
                repository_asks(&record, run),
                2,
                "the question after the move was not read again"
            );
        }
        std::env::remove_var(crate::rendercost::RENDER_COST_ENV);
        let _ = std::fs::remove_dir_all(checkout.parent().expect("a scratch root"));
    }

    /// What [`LandingRead::proves_landed`] decides, without a repository to ask.
    fn proved_landed_from(read: &LandingRead) -> bool {
        read.proves_landed()
    }
}
