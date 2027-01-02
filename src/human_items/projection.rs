//! Projection of human tasks into the configured `task_source`, through the
//! linked store's own `Engine::project_human`.
//!
//! **Questions are never projected**; they live only in the journal and on the
//! owner's queue. A task is projected after its event is durable and outside the
//! journal's lock, so a slow tracker holds no other writer. What has been
//! projected is kept beside the journal as each task's last projected state; a
//! task whose state is ahead of it — a process that died between its journal
//! record and its projection, or a tracker that refused — is owed a projection.
//!
//! **A write projects only the tasks it wrote.** A task whose projection is owed is
//! tried again in two ways only: by its own next write, whatever its backoff, and by a
//! recovery pass — at most one every [`RECOVERY_EVERY`] across every process sharing
//! the journal, trying at most [`PASS_TAKES`] tasks due longest, each with a backoff
//! doubling from [`FIRST_RETRY`] to [`RETRY_CEILING`] times it. Every failure is
//! treated alike, because the store gives a refusal that needs a person no sign of its
//! own; only a rate limit, which it does report as its own kind, ends a pass early.
//! What each owed task waits for, and the content it was first tried with, is kept
//! in [`RETRIES_FILE`] beside the projection record, whose shape never changes: the
//! build before this one refuses a field it does not know there.
//!
//! A try reads nothing the host already holds: a run's task takes its plan's link and
//! repositories from what the run read at launch ([`keep_reach`]), and only a task
//! naming a plan no run here holds reads it, once. The store's durable intent, keyed by
//! the item's stable id, is what makes a replay create nothing twice. A refusal is said
//! and leaves the local item, and its hold, exactly as they are.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use super::{HumanItem, HumanItemKind, HumanItemState, HumanItemTracker};

/// The lifecycle a task is projected at: the store's own three.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
enum Projected {
    Open,
    Completed,
    Dismissed,
}

impl Projected {
    fn of(state: HumanItemState) -> Self {
        match state {
            HumanItemState::Open => Self::Open,
            HumanItemState::Completed => Self::Completed,
            // A question never reaches here; a dismissed task is dismissed, and an expired
            // one is closed as the store closes a dismissal — cancelled, never completed.
            HumanItemState::Answered | HumanItemState::Dismissed | HumanItemState::Expired => {
                Self::Dismissed
            }
        }
    }
}

fn projected_path(journal: &Path) -> PathBuf {
    journal.with_file_name("projected.json")
}

/// What a task was projected as: the state it last reached, and the content it
/// was first projected with — which the store binds its projection to, so every
/// later state is projected with that same content.
// llmlint: ignore-block[invalid_states_unrepresentable] a private record of what the store accepted: its title, body and priority are copied from a HumanItem whose decoder refused a blank title and `none`, and the store's own ProjectionTitle refused them again before anything was recorded.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    state: Projected,
    title: String,
    body: String,
    priority: super::Priority,
    /// The repositories it was first projected with: a plan-owned task's plan's, which the
    /// store routes and classifies it by. Absent for a task no plan owns, and in a record an
    /// earlier build wrote, which projected none.
    // llmlint: ignore[changed_behavior_has_e2e] a record an earlier build wrote is one the store accepted with no repositories — a planless task, or one whose task source was its plan's own — so reading it as none replays exactly what was accepted; `a_record_an_earlier_build_wrote_reads_as_projected_with_no_repositories` holds the decoding, and the replay journeys drive the reread.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    repositories: Vec<onetaskgraph_plugin_api::Repository>,
    /// The reason a dismissal was last projected with, which a later note replaces. Absent
    /// from any other state, and from a record an earlier build wrote: such a dismissal is
    /// projected once more, which the store answers from its own terminal record.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    reason: Option<String>,
}
// llmlint: ignore-end[invalid_states_unrepresentable]

/// Each task's last projected state, by item id. A record that is not one is
/// said and read as empty: every task is then projected again, which the store's
/// intent answers without a second ticket.
fn projected(journal: &Path) -> BTreeMap<String, Record> {
    let path = projected_path(journal);
    let Ok(bytes) = std::fs::read(&path) else {
        return BTreeMap::new();
    };
    // llmlint: ignore[changed_behavior_has_e2e] no build writes a partial record: `record` replaces the file whole through `write_atomic`, so a garbled one is a hand edit; reading it as empty replays every task, the path `tasks_project_once_into_the_task_source_and_questions_never_do` drives after a record the host refused.
    serde_json::from_slice(&bytes).unwrap_or_else(|why| {
        eprintln!(
            "onepipeline: {} is not a projection record ({why}); every task is projected again",
            path.display()
        );
        BTreeMap::new()
    })
}

/// The file beside the journal keeping what each owed task waits for, and when the last
/// recovery pass ran.
pub(crate) const RETRIES_FILE: &str = "projection-retries.json";

/// The variable naming, in seconds, how often a recovery pass may run on a host.
pub(crate) const RECOVERY_ENV: &str = "ONEPIPELINE_HUMAN_ITEM_RECOVERY_SECONDS";

/// The variable naming, in seconds, the first backoff of an owed task.
pub(crate) const RETRY_ENV: &str = "ONEPIPELINE_HUMAN_ITEM_RETRY_SECONDS";

/// How often a recovery pass may run on a host: ten minutes.
const RECOVERY_EVERY: Duration = Duration::from_secs(600);

/// How long a task waits for its first recovery attempt after a failed try: ten minutes,
/// doubling with each failure after it.
const FIRST_RETRY: Duration = Duration::from_secs(600);

/// How many first backoffs the longest wait is: 144, so twenty-four hours at the shipped ten
/// minutes.
const RETRY_CEILING: u32 = 144;

/// How many tasks one recovery pass tries at most.
pub(crate) const PASS_TAKES: usize = 3;

/// The wait of a task no recovery pass tries again: a moment that never comes, so the build
/// before this one leaves it alone too.
const GIVEN_UP: u64 = u64::MAX;

/// The failure in a row at which a task the store will not create is given up. The store
/// refuses one whose create it may have sent and cannot find, for as long as it cannot find
/// it; what it looks through can lag an issue GitHub has filed by minutes, and the waits
/// before a third try are half an hour.
const GIVEN_UP_AFTER: u32 = 3;

/// A wait named by `env`, as given, else `default`. Never scaled by the test time scale: a
/// journey that reaches one of these waits names its own value, or moves its clock on.
fn named_or(env: &str, default: Duration) -> Duration {
    crate::checkwatch::seconds_env(env, default.as_secs_f64())
}

fn millis(wait: Duration) -> u64 {
    u64::try_from(wait.as_millis()).unwrap_or(u64::MAX)
}

/// How long a task waits before its `failures`th recovery attempt: the first backoff,
/// doubled with each failure after the first, to the ceiling.
fn backoff(failures: u32) -> u64 {
    let first = millis(named_or(RETRY_ENV, FIRST_RETRY));
    let doublings = failures.saturating_sub(1).min(31);
    first
        .saturating_mul(1u64 << doublings)
        .min(first.saturating_mul(u64::from(RETRY_CEILING)))
}

/// The content a task was first tried with, kept from that try on whether or not it
/// succeeded, so every later try sends what the store bound its intent to.
// llmlint: ignore-block[invalid_states_unrepresentable] a private record of content this process built from a HumanItem whose decoder refused a blank title, and that `title` checked against the store's own ProjectionTitle before it was kept; it is checked again when it is read back.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Kept {
    title: String,
    body: String,
    priority: super::Priority,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    repositories: Vec<onetaskgraph_plugin_api::Repository>,
}
// llmlint: ignore-end[invalid_states_unrepresentable]

/// What one owed task waits for.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Owed {
    /// The content of its first try; absent where that try failed before it had any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    content: Option<Kept>,
    /// How many tries in a row have failed.
    #[serde(default)]
    failures: u32,
    /// When a recovery pass may next try it, in Unix milliseconds.
    #[serde(default)]
    due_ms: u64,
}

/// [`RETRIES_FILE`]'s content.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Retries {
    /// When the last recovery pass on this host started, in Unix milliseconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    passed_ms: Option<u64>,
    /// Each owed task's wait, by item id.
    #[serde(default)]
    tasks: BTreeMap<String, Owed>,
}

fn retries_path(journal: &Path) -> PathBuf {
    journal.with_file_name(RETRIES_FILE)
}

/// What [`RETRIES_FILE`] holds. One that is not that is said and read as empty: every owed
/// task is then due, and its content built again.
fn retries(journal: &Path) -> Retries {
    let path = retries_path(journal);
    let Ok(bytes) = std::fs::read(&path) else {
        return Retries::default();
    };
    // llmlint: ignore[changed_behavior_has_e2e] no build writes a partial file: `with_retries` replaces it whole through `write_atomic`, so a garbled one is a hand edit; reading it as empty makes every owed task due, the path the recovery journeys drive for a task no try has stamped.
    serde_json::from_slice(&bytes).unwrap_or_else(|why| {
        eprintln!(
            "onepipeline: {} is not a projection retry record ({why}); every owed task is due",
            path.display()
        );
        Retries::default()
    })
}

/// Change [`RETRIES_FILE`] by `change`, read and written whole under a lock of its own, as
/// the projection record is. `None` where the lock could not be taken or the change could not
/// be written, each of which is said: a change not kept is not answered as if it were.
fn with_retries<T>(journal: &Path, change: impl FnOnce(&mut Retries) -> T) -> Option<T> {
    let lock = retries_path(journal).with_extension("lock");
    let _held = match crate::sys::open_locked_append(&lock) {
        Ok(held) => held,
        // llmlint: ignore[changed_behavior_has_e2e] a lock beside the record that cannot be opened is a host fault no journey can stage while the journal beside it stays writable; the task's wait is then unkept, so it is due at the next pass, the path a task no try stamped takes.
        Err(why) => {
            eprintln!(
                "onepipeline: {} could not be locked ({why}); what owed projections wait for \
                 is not kept by this write",
                lock.display()
            );
            return None;
        }
    };
    let mut held = retries(journal);
    let answer = change(&mut held);
    if let Err(why) = crate::ledger::write_atomic(
        &retries_path(journal),
        &serde_json::to_vec(&held).unwrap_or_default(),
        crate::ledger::Durability::Record,
    ) {
        eprintln!(
            "onepipeline: {} could not be written ({why}); what owed projections wait for is \
             not kept by this write",
            retries_path(journal).display()
        );
        return None;
    }
    Some(answer)
}

/// Whether [`claim_pass`] would claim a pass now, asked without its lock: what a command
/// asks before it leaves a process running for one.
pub(crate) fn pass_due(journal: &Path) -> bool {
    let every = millis(named_or(RECOVERY_ENV, RECOVERY_EVERY));
    retries(journal)
        .passed_ms
        .is_none_or(|at| crate::sys::now_millis().saturating_sub(at) >= every)
}

/// Claim this host's recovery pass, if one is due: none has run within the interval. Answers
/// the owed tasks among `items` it tries, due longest first — every one of them, so a pass
/// a rate limit ends early still leaves the rest due. A claim that could not be kept claims
/// nothing, so a host whose record cannot be written runs no pass rather than one a process.
pub(crate) fn claim_pass(journal: &Path, items: &[HumanItem]) -> Option<Vec<HumanItem>> {
    let owed = pending(journal, items.iter());
    let every = millis(named_or(RECOVERY_ENV, RECOVERY_EVERY));
    with_retries(journal, |held| {
        let now = crate::sys::now_millis();
        if held
            .passed_ms
            .is_some_and(|at| now.saturating_sub(at) < every)
        {
            return None;
        }
        held.passed_ms = Some(now);
        // A wait kept for a task no longer owed is nobody's.
        held.tasks
            .retain(|id, _| owed.iter().any(|item| item.id == *id));
        let mut due: Vec<(u64, HumanItem)> = owed
            .into_iter()
            .map(|item| {
                let at = held.tasks.get(&item.id).map_or(0, |owed| owed.due_ms);
                (at, item)
            })
            .filter(|(at, _)| *at <= now)
            .collect();
        due.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.id.cmp(&b.1.id)));
        Some(due.into_iter().map(|(_, item)| item).collect())
    })
    .flatten()
}

/// Stamp a try of `id` as begun: due for the backoff its next failure earns, so a pass
/// elsewhere leaves it alone while it is in flight, and keeping `content` where nothing was
/// kept of it yet.
fn begun(journal: &Path, id: &str, content: Option<Kept>) {
    with_retries(journal, |held| {
        let owed = held.tasks.entry(id.to_owned()).or_default();
        if owed.content.is_none() {
            owed.content = content;
        }
        owed.due_ms = crate::sys::now_millis().saturating_add(backoff(owed.failures + 1));
    });
}

/// Count a failed try of `id`: the count its next backoff doubles from. One whose create the
/// store will not send again is given up at its [`GIVEN_UP_AFTER`]th.
fn failed(journal: &Path, id: &str, kind: FailureKind) {
    with_retries(journal, |held| {
        let owed = held.tasks.entry(id.to_owned()).or_default();
        owed.failures = owed.failures.saturating_add(1);
        if kind == FailureKind::NoSecondCreate && owed.failures >= GIVEN_UP_AFTER {
            owed.due_ms = GIVEN_UP;
        }
    });
}

/// Forget `id`'s wait: what it owed is recorded as projected.
fn delivered(journal: &Path, id: &str) {
    with_retries(journal, |held| held.tasks.remove(id));
}

/// Whether a task is projected as a dismissal: dismissed by a person, or expired.
fn dismissed(state: HumanItemState) -> bool {
    matches!(state, HumanItemState::Dismissed | HumanItemState::Expired)
}

/// The reason a task's state is projected with: a dismissal's or an expiry's, and only those.
fn dismissal_reason(item: &HumanItem) -> Option<&str> {
    item.resolution
        .as_ref()
        .filter(|_| dismissed(item.state))
        .and_then(|r| r.reason.as_deref())
}

/// The open tasks among `items` that the board does not hold, and since when: one never
/// projected since it was raised, and one projected as resolved since it was opened again.
pub(crate) fn unheld<'a>(
    journal: &Path,
    items: impl Iterator<Item = &'a HumanItem>,
) -> Vec<super::present::Unheld> {
    let (done, waits) = (projected(journal), retries(journal).tasks);
    items
        .filter(|item| item.kind == HumanItemKind::Task && item.state == HumanItemState::Open)
        .filter_map(|item| {
            let since = match done.get(&item.id).map(|record| record.state) {
                Some(Projected::Open) => return None,
                Some(Projected::Completed | Projected::Dismissed) => &item.updated_at,
                None => &item.created_at,
            };
            Some(super::present::Unheld {
                id: item.id.clone(),
                title: item.title.clone(),
                since: since.clone(),
                given_up: waits
                    .get(&item.id)
                    .is_some_and(|owed| owed.due_ms == GIVEN_UP),
            })
        })
        .collect()
}

/// Hold this host's one board write at a time, for `write`. Processes left running finish
/// side by side, and two of them at one task would otherwise send its states out of order.
/// Where the lock cannot be taken that is said and `write` runs all the same: the store's own
/// intent is what keeps a task from being created twice.
pub(crate) fn one_at_a_time<T>(journal: &Path, write: impl FnOnce() -> T) -> T {
    let lock = journal.with_file_name("projecting.lock");
    let _held = crate::sys::open_locked_append(&lock).map_err(|why| {
        eprintln!(
            "onepipeline: {} could not be locked ({why}); the board is written without waiting \
             for another process writing to it",
            lock.display()
        );
    });
    write()
}

/// The tasks whose projection is owed.
pub(crate) fn pending<'a>(
    journal: &Path,
    items: impl Iterator<Item = &'a HumanItem>,
) -> Vec<HumanItem> {
    let done = projected(journal);
    items
        .filter(|item| item.kind == HumanItemKind::Task)
        // Ahead of what was projected — or projected open with no tracker bound on
        // the item, whose binding the store answers again rather than filing anew.
        .filter(|item| {
            let record = done.get(&item.id);
            record.map(|r| r.state) != Some(Projected::of(item.state))
                || (item.state == HumanItemState::Open && item.tracker.is_none())
                || (dismissed(item.state)
                    && record.and_then(|r| r.reason.as_deref()) != dismissal_reason(item))
        })
        .cloned()
        .collect()
}

/// The content `item` is projected with, and whether this try built it: what it was first
/// projected as — the record's copy — else what its first try kept, else the item as the
/// journal recorded it when its tracker was bound, or as it stands, with its plan's reach
/// added when a plan owns it.
fn content(
    root: &Path,
    dir: &Path,
    journal: &Path,
    item: &HumanItem,
) -> Result<(Content, bool), String> {
    if let Some(r) = projected(journal).remove(&item.id) {
        return Ok((
            Content {
                title: title(r.title)?,
                body: r.body,
                priority: r.priority,
                repositories: r.repositories,
            },
            false,
        ));
    }
    if let Some(kept) = retries(journal)
        .tasks
        .remove(&item.id)
        .and_then(|owed| owed.content)
    {
        return Ok((
            Content {
                title: title(kept.title)?,
                body: kept.body,
                priority: kept.priority,
                repositories: kept.repositories,
            },
            false,
        ));
    }
    let bound = super::live::first_tracked(journal, &item.id);
    let first = bound.as_ref().unwrap_or(item);
    let mut content = Content {
        title: title(first.title.clone())?,
        body: first.body.clone(),
        priority: first.priority,
        repositories: Vec::new(),
    };
    if let Some(plan) = &item.owner.plan {
        let reach = match kept_reach(root, item.owner.run.as_deref(), plan) {
            Some(reach) => reach,
            None => plan_reach(dir, plan)?,
        };
        content.body = with_plan_link(
            &content.body,
            plan,
            reach.url.as_ref().map(|url| url.as_str()),
        );
        content.repositories = reach.repositories;
    }
    Ok((content, true))
}

/// What a projected task carries, fixed at its first projection: the store binds its
/// intent to it, so every later state is projected with this same content.
struct Content {
    title: onetaskgraph_core::task_projection::ProjectionTitle,
    body: String,
    priority: super::Priority,
    repositories: Vec<onetaskgraph_plugin_api::Repository>,
}

fn title(spelled: String) -> Result<onetaskgraph_core::task_projection::ProjectionTitle, String> {
    onetaskgraph_core::task_projection::ProjectionTitle::new(spelled)
        .map_err(|e| format!("the task's title is not one the store accepts: {e}"))
}

/// The plan `plan` names, read where it is held. Refused rather than projected without
/// it: a task projected with no repositories is classified public, so a private plan's
/// task would land on a public board.
fn plan_reach(dir: &Path, plan: &str) -> Result<crate::taskgraph::PlanReach, String> {
    let id: crate::taskgraph::QualifiedId = plan
        .parse()
        .map_err(|e: crate::error::Error| format!("its plan {plan} is not one to read: {e}"))?;
    crate::taskgraph::Store::at(dir)
        .plan_reach(&id)
        .map_err(|e| format!("its plan {plan} could not be read: {e}"))
}

/// The file in a run's directory keeping where its plan reached when it launched.
const REACH_FILE: &str = "plan-reach.json";

/// Where a run's plan reached when the run read it at launch.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct KeptReach {
    /// The plan's qualified id.
    plan: crate::taskgraph::QualifiedId,
    /// The address its project answered at, where it answered one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    url: Option<onetaskgraph_core::task_projection::TrackerUrl>,
    /// Every repository its live tasks named, each once, sorted by origin.
    #[serde(default)]
    repositories: Vec<onetaskgraph_plugin_api::Repository>,
}

/// Keep, in `paths`' run, where its plan `plan` reached when the launch read it: what a human
/// task of the run is filed with, so projecting one reads the plan no more. Best effort: a
/// reach not kept is read from the plan, once, at the task's first try.
pub(crate) fn keep_reach(
    paths: &crate::ledger::RunPaths,
    plan: &crate::taskgraph::QualifiedId,
    reach: &crate::taskgraph::PlanReach,
) {
    let kept = KeptReach {
        plan: plan.clone(),
        url: reach.url.clone(),
        repositories: reach.repositories.clone(),
    };
    let path = paths.dir.join(REACH_FILE);
    // llmlint: ignore[changed_behavior_has_e2e] the run directory was written a moment before by the launch record's own write, so a refusal here is a host fault no journey stages apart from that one; the task then reads its plan once at its first try, the path a task no run holds takes, which `human_board_projection` drives.
    if let Err(why) = crate::ledger::write_atomic(
        &path,
        &serde_json::to_vec(&kept).unwrap_or_default(),
        crate::ledger::Durability::Record,
    ) {
        eprintln!(
            "onepipeline: where plan {plan} reaches could not be kept at {} ({why}); a human \
             task of it reads the plan at its first projection",
            path.display()
        );
    }
}

/// Where `plan` reached as a run on this host read it at launch: `run`'s, where it kept one,
/// else any run's of the same plan.
fn kept_reach(root: &Path, run: Option<&str>, plan: &str) -> Option<crate::taskgraph::PlanReach> {
    let read = |dir: &Path| -> Option<crate::taskgraph::PlanReach> {
        let kept: KeptReach =
            serde_json::from_slice(&std::fs::read(dir.join(REACH_FILE)).ok()?).ok()?;
        (kept.plan.as_str() == plan).then_some(crate::taskgraph::PlanReach {
            url: kept.url,
            repositories: kept.repositories,
        })
    };
    run.and_then(|run| read(&crate::ledger::RunPaths::under(root, run).dir))
        .or_else(|| {
            crate::ledger::all_runs(root)
                .runs
                .iter()
                .find_map(|paths| read(&paths.dir))
        })
}

/// `body` with a closing line linking the plan that owns it: its address where the plan's
/// source gives one, else its qualified id.
fn with_plan_link(body: &str, plan: &str, url: Option<&str>) -> String {
    let link = url.map_or_else(|| format!("`{plan}`"), |url| format!("[{plan}]({url})"));
    // A body is never blank: both the raise and the journal's decoder refuse one.
    format!("{}\n\nPlan: {link}", body.trim_end())
}

/// A task's tracker binding, and the record that it was projected.
pub(crate) struct Bound {
    pub(crate) tracker: HumanItemTracker,
    record: Record,
}

/// Which way a try failed: a rate limit ends a recovery pass, every other failure does not.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FailureKind {
    Refused,
    RateLimited,
    /// The store may have sent the task's create and finds nothing it filed, so it sends none.
    NoSecondCreate,
}

/// Why a try failed, and which way.
pub(crate) struct Failure {
    pub(crate) why: String,
    pub(crate) kind: FailureKind,
}

impl From<String> for Failure {
    fn from(why: String) -> Self {
        Self {
            why,
            kind: FailureKind::Refused,
        }
    }
}

/// What a try that failed leaves `id` to: the next recovery pass, from when its wait is kept
/// to, or a person.
pub(crate) fn next_try(journal: &Path, id: &str) -> String {
    match retries(journal).tasks.get(id).map(|owed| owed.due_ms) {
        Some(GIVEN_UP) => format!("it is not tried again on its own: {TO_DO}"),
        Some(due) => format!(
            "it is projected again when it is next written, or by a recovery pass from {}",
            crate::sys::rfc3339_from_millis(due)
        ),
        None => "it is projected again when it is next written, or by a recovery pass".to_owned(),
    }
}

/// What a person does about a task given up.
pub(crate) const TO_DO: &str = "look for it on the board, which may have filed it, and where it \
                                is not there dismiss it here and raise it again under a new \
                                dedup key";

/// Tries of tasks into one `task_source`, as the store configured from `dir` places them:
/// one engine for all of them, built at the first.
pub(crate) struct Projector<'a> {
    root: &'a Path,
    dir: &'a Path,
    journal: &'a Path,
    source: &'a str,
    engine: Option<(onetaskgraph_core::Engine, tokio::runtime::Runtime)>,
}

impl<'a> Projector<'a> {
    /// Tries into `source`, of the tasks of `journal`, under the runs root `root`.
    pub(crate) fn new(root: &'a Path, dir: &'a Path, journal: &'a Path, source: &'a str) -> Self {
        Self {
            root,
            dir,
            journal,
            source,
            engine: None,
        }
    }

    pub(crate) fn journal(&self) -> &Path {
        self.journal
    }

    pub(crate) fn source(&self) -> &str {
        self.source
    }

    /// The store's engine and the runtime its calls run on. Where the boundary is active it
    /// carries the linked `onevcs` as its write policy, as every other store write of this
    /// crate does, so a repository's visibility is read in process, from the answer `onevcs`
    /// keeps, and never by starting a process; its term scope is every private identity the host
    /// knows, the scope the store's own policy derived.
    fn engine(&mut self) -> Result<&(onetaskgraph_core::Engine, tokio::runtime::Runtime), String> {
        if self.engine.is_none() {
            let mut built = crate::taskgraph::Store::at(self.dir)
                .engine(&Default::default())
                .map_err(|e| e.to_string())?;
            if built.engine.boundary_active() {
                built.engine = built
                    .engine
                    .with_write_policy(std::sync::Arc::new(crate::boundary::WritePolicy))
                    .with_term_scope(None);
            }
            let runtime = crate::taskgraph::runtime().map_err(|e| e.to_string())?;
            self.engine = Some((built.engine, runtime));
        }
        Ok(self.engine.as_ref().expect("built just above"))
    }

    /// Try `item` once: its wait stamped first and its content kept at its first try, then
    /// the store asked, then what it answered recorded. Answers its tracker binding.
    pub(crate) fn attempt(&mut self, item: &HumanItem) -> Result<HumanItemTracker, Failure> {
        let content = content(self.root, self.dir, self.journal, item);
        let kept = match &content {
            Ok((content, true)) => Some(Kept {
                title: content.title.as_str().to_owned(),
                body: content.body.clone(),
                priority: content.priority,
                repositories: content.repositories.clone(),
            }),
            _ => None,
        };
        begun(self.journal, &item.id, kept);
        let sent = content
            .map_err(Failure::from)
            .and_then(|(content, _)| self.send(item, content));
        match sent {
            Ok(bound) => {
                let tracker = bound.tracker.clone();
                if record_entry(self.journal, &item.id, bound.record) {
                    delivered(self.journal, &item.id);
                }
                Ok(tracker)
            }
            Err(failure) => {
                failed(self.journal, &item.id, failure.kind);
                Err(failure)
            }
        }
    }

    /// Project one task with `content` into the source, as the store places it.
    fn send(&mut self, item: &HumanItem, content: Content) -> Result<Bound, Failure> {
        use onetaskgraph_core::task_projection as wire;
        let refused = |what: &str, why: String| {
            Failure::from(format!(
                "the task's {what} is not one the store accepts: {why}"
            ))
        };
        let request = wire::HumanTaskProjection {
            schema_version: wire::ProjectionVersion,
            item_id: wire::ExternalItemId::new(item.id.clone()).map_err(|e| refused("id", e))?,
            owner: wire::ProjectionOwner {
                session: wire::SessionId::new(item.owner.session.clone())
                    .map_err(|e| refused("owner session", e))?,
                run: item
                    .owner
                    .run
                    .clone()
                    .map(wire::RunId::new)
                    .transpose()
                    .map_err(|e| refused("owner run", e))?,
                plan: item
                    .owner
                    .plan
                    .clone()
                    .map(wire::PlanId::new)
                    .transpose()
                    .map_err(|e| refused("owner plan", e))?,
            },
            title: content.title.clone(),
            body: content.body.clone(),
            priority: content.priority,
            repositories: content.repositories.clone(),
            // Placed by the task source's own configured project wherever it routes: the
            // plan's project is in the plans source, which a human task never lands in.
            project: None,
            source: onetaskgraph_plugin_api::SourceName::new(self.source)
                .map_err(|e| refused("task_source", e.to_string()))?,
            state: match Projected::of(item.state) {
                Projected::Open => wire::ProjectionState::Open,
                Projected::Completed => wire::ProjectionState::Completed,
                Projected::Dismissed => wire::ProjectionState::Dismissed,
            },
            reason: dismissal_reason(item).map(str::to_owned),
        };
        let (engine, runtime) = self.engine().map_err(Failure::from)?;
        // Ahead of the store, which asks about one repository at a time.
        if engine.boundary_active() {
            let named: Vec<&str> = content.repositories.iter().map(|r| r.as_str()).collect();
            crate::boundary::current(&named);
        }
        let bound = runtime
            .block_on(engine.project_human(&request, &crate::sys::hostname()))
            .map_err(|e| Failure {
                kind: if crate::writeback::engine_rate_limited(&e) {
                    FailureKind::RateLimited
                } else if no_second_create(&e) {
                    FailureKind::NoSecondCreate
                } else {
                    FailureKind::Refused
                },
                why: e.to_string(),
            })?;
        Ok(Bound {
            tracker: HumanItemTracker {
                task: bound.task().to_string(),
                url: bound.url().to_string(),
            },
            record: Record {
                state: Projected::of(item.state),
                title: content.title.as_str().to_owned(),
                body: content.body,
                priority: content.priority,
                repositories: content.repositories,
                reason: dismissal_reason(item).map(str::to_owned),
            },
        })
    }
}

/// Whether `error` is the store's refusal to create a task its intent says it may have
/// created already. It gives that no kind of its own, so its words are read: where they
/// change, a task is retried for ever rather than given up, which
/// `tests/host_actions`'s board journey fails on.
fn no_second_create(error: &onetaskgraph_core::EngineError) -> bool {
    matches!(
        error,
        onetaskgraph_core::EngineError::ProjectionRefused { message, .. }
            if message.contains("no second create was sent")
    )
}

/// Add `id`'s record to the projection record, read, changed and written whole under a
/// lock of its own. Every writer of every process projects outside the journal's lock, so
/// two recording at once each wrote back the record it had read, and the later dropped the
/// other's entry — a task then projected again with its content rebuilt from its plan.
///
/// No journey drives this: it would need two processes to record in the same instant, which
/// nothing outside them can time, so a journey would pass or fail by the host's scheduling.
/// `writers_recording_at_once_lose_none_of_each_others_entries` drives it instead, eight
/// writers over the real lock and file at once, and loses entries with the lock taken out;
/// `human_board_projection`'s journeys drive the concurrent drivers it was seen under.
fn record_entry(journal: &Path, id: &str, entry: Record) -> bool {
    let lock = projected_path(journal).with_extension("lock");
    let _held = match crate::sys::open_locked_append(&lock) {
        Ok(held) => held,
        // llmlint: ignore[changed_behavior_has_e2e] a lock beside the record that cannot be opened is a host fault no journey can stage while the record beside it stays writable; it leaves the task unrecorded, the replay path the refused-record journeys drive.
        Err(why) => {
            eprintln!(
                "onepipeline: {id} was projected and that could not be recorded ({} could not \
                 be locked: {why}); its next write or a recovery pass projects it again, which \
                 the store answers without a second task",
                lock.display()
            );
            return false;
        }
    };
    let mut done = projected(journal);
    done.insert(id.to_owned(), entry);
    if let Err(why) = crate::ledger::write_atomic(
        &projected_path(journal),
        &serde_json::to_vec(&done).unwrap_or_default(),
        crate::ledger::Durability::Record,
    ) {
        eprintln!(
            "onepipeline: {id} was projected and that could not be recorded ({why}); its next \
             write or a recovery pass projects it again, which the store answers without a \
             second task"
        );
        return false;
    }
    true
}

#[cfg(test)]
mod tests {
    use super::with_plan_link;

    /// Writers recording different tasks at once each keep the others' entries: the record
    /// is read and written under its lock, and an unlocked read-modify-write lost entries to
    /// whichever writer wrote last.
    #[test]
    fn writers_recording_at_once_lose_none_of_each_others_entries() {
        let dir = std::env::temp_dir().join(format!(
            "onepipeline-projection-record-{}",
            crate::sys::pid()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("a scratch directory");
        let journal = dir.join("journal.jsonl");
        let entry = || super::Record {
            state: super::Projected::Open,
            title: "Sign off".into(),
            body: "Say it may go.".into(),
            priority: super::super::Priority::Low,
            repositories: Vec::new(),
            reason: None,
        };
        std::thread::scope(|scope| {
            for writer in 0..8 {
                let journal = &journal;
                scope.spawn(move || {
                    for n in 0..25 {
                        super::record_entry(journal, &format!("hi-{writer}-{n}"), entry());
                    }
                });
            }
        });
        let recorded = super::projected(&journal);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(
            recorded.len(),
            8 * 25,
            "entries were lost: {:?}",
            recorded.keys()
        );
    }

    #[test]
    fn a_plan_link_follows_the_body_and_names_the_plan_by_its_address_or_its_id() {
        assert_eq!(
            with_plan_link("Approve it.\n", "plans:I_1", Some("https://example.test/1")),
            "Approve it.\n\nPlan: [plans:I_1](https://example.test/1)"
        );
        assert_eq!(
            with_plan_link("Approve it.", "local:plan", None),
            "Approve it.\n\nPlan: `local:plan`"
        );
    }

    #[test]
    fn a_record_an_earlier_build_wrote_reads_as_projected_with_no_repositories() {
        let earlier = r#"{"state":"open","title":"Decide","body":"Why.","priority":"high"}"#;
        let record: super::Record = serde_json::from_str(earlier).unwrap();
        assert!(record.repositories.is_empty());
        assert_eq!(serde_json::to_string(&record).unwrap(), earlier);
    }
}
