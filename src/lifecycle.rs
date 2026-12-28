//! Lifecycle nodes: composing a `onevcs` session with the dispatches that work
//! in it.
//!
//! A lifecycle node names a `repo`, so its work happens on an isolated branch
//! and is published through that repository's registered policy. This module is
//! the composition and nothing more — the branch, the worktree, and the
//! publication are all `onevcs`'s, and the dispatch inside them is
//! `oneagentgraph`'s. Nothing here verifies the change: that is the repository's
//! own merge path, at the publishing push.
//!
//! Several `steps` share one branch and run **serially in topological order**,
//! because concurrent writers cannot safely share a worktree.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::mpsc::Sender;
use std::time::{Duration, Instant};

use onevcs::SessionRequest;

use crate::controls::NodeControls;
use crate::engine::{self, Message, Settlement};
use crate::event::{Envelope, Labels};
use crate::executor::{DispatchRequest, Executor, WorkspaceSpec};
use crate::filter::EventFilter;
use crate::graph::NodeStatus;
use crate::ledger::RunPaths;
use crate::plan::{Node, NodeKind, Step};

/// The persona that drafts a change request's body.
pub const PR_AUTHOR_PERSONA: &str = "pr-author";

// llmlint: ignore-block[invalid_states_unrepresentable] the graph references below are the
// same validated, launch-recorded strings the engine carries — the launch record's own
// fields, read off it strictly and passed straight back into oneagentgraph's transparent
// ConfigRef. Another newtype would duplicate that sibling type and widen this
// path-resolution change across unrelated composition.
/// What this run's launch decides about a lifecycle node's dispatches.
///
/// One value rather than three parameters, and it is the launch record's own
/// three: every one of them is read off the record the loop read **strictly** at
/// the start of the pass, so a dispatch cannot pick up a config this build could
/// not honour by re-reading `launch.json` leniently where nothing can refuse it.
#[derive(Debug, Clone, Default)]
pub struct Launch {
    /// The default node-scope agent-graph config every dispatch launches, unless
    /// the node or the step names one of its own.
    pub node_graph: String,
    /// The agent graph a change request's body is drafted by, when the launch
    /// named one. `None` is the shipped default: this crate ships the flag, not
    /// the document, and a launch that names no graph drafts nothing.
    pub pr_author_graph: Option<String>,
    /// What every followed `onevcs` session's stream is read through.
    pub vcs_filter: Option<EventFilter>,
    /// What a branch a session cuts is named from, when the launch named a
    /// template — or why the run's records could not say. `None` proposes no
    /// name, and `onevcs` derives one.
    pub branch_naming: Option<crate::branchname::RunNaming>,
    /// The note deliveries the loop has handed off and not yet recorded, which
    /// a re-dispatch waits for before it reads the notes it is composed with.
    pub(crate) notes_in_flight: engine::DeliveriesInFlight,
    /// Whether a publication waits for the loop's claim check before it is made: every run
    /// launched from a store, whose project a driver claims, and none an older record names
    /// no project for.
    pub(crate) publication_gated: bool,
    /// The change request a republication adopts without watching its checks.
    pub(crate) review_change: Option<String>,
    /// Where a readjusted draft's change request is moved after its push, with the Stack
    /// block it then carries.
    pub(crate) readjusting: Option<Box<crate::readjust::Retarget>>,
    /// What the publication boundary tells and gives this node's dispatches: the run's
    /// term scope, which every check its closeout asks derives its terms from, and in a
    /// mixed plan its side of the boundary.
    pub(crate) boundary: crate::boundary::Dispatching,
    /// What the node's launch decided it carries on from earlier work.
    pub(crate) carrying: Carrying,
    /// The launch config's `resume_compact_above_tokens`, which a continued worker
    /// conversation is compacted above.
    pub(crate) compact_above_tokens: Option<std::num::NonZeroU64>,
    /// The subject this dispatch's publication lands under, which a `retitle` the loop
    /// judges while the dispatch runs moves.
    pub(crate) subject: Subject,
}

/// The subject a lifecycle dispatch's publication lands under, shared between the
/// dispatch's thread and the loop that judges a `retitle` of its node.
///
/// The node a dispatch carries is the graph's as it was when the dispatch started, so
/// a title the graph takes later reaches the publication only through here. Each
/// attempt's closeout **fixes** it at the last moment before anything is written
/// under it, and from then on a new title reaches the subject that lands only through
/// a change request the host already holds — a `local-direct` squash commit made
/// under the old one cannot take it, and a `retitle` arriving then is refused rather
/// than reported applied. A loop judging a `retitle` holds it locked for as long as
/// the retitle writes, so a closeout fixing it waits for that write and reads it; the
/// closeout holds it locked from fixing it until its own write of that title onto a
/// change request is over, and a `retitle` meeting it locked then is refused rather
/// than written where the closeout's write would replace it.
#[derive(Debug, Clone, Default)]
pub(crate) struct Subject(std::sync::Arc<std::sync::Mutex<SubjectState>>);

/// The title a dispatch's publication is to land under, and whether this attempt's
/// publication has taken it yet.
#[derive(Debug, Default)]
pub(crate) struct SubjectState {
    /// Where the dispatch was started with a title or a `retitle` gave it one since,
    /// that title, which outranks the copy the dispatch's node carries.
    title: Option<String>,
    /// How far this attempt's publication has got with it.
    taken: Taken,
}

/// Whether an attempt's publication has taken its subject.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum Taken {
    /// Not yet: a new title still reaches everything the publication writes.
    #[default]
    Ahead,
    /// Taken, and reachable afterwards only through a change request the host holds.
    Fixed,
}

impl Subject {
    pub(crate) fn new(title: Option<String>) -> Self {
        Self(std::sync::Arc::new(std::sync::Mutex::new(SubjectState {
            title,
            taken: Taken::Ahead,
        })))
    }

    /// Lock it: a closeout fixing it waits while a `retitle` holds the guard, which is
    /// what keeps a title written then from missing the publication.
    pub(crate) fn hold(&self) -> std::sync::MutexGuard<'_, SubjectState> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Lock it if nothing else holds it: `None` while a closeout is writing the title
    /// it fixed, which a `retitle` written meanwhile would be overwritten by.
    pub(crate) fn try_hold(&self) -> Option<std::sync::MutexGuard<'_, SubjectState>> {
        match self.0.try_lock() {
            Ok(held) => Some(held),
            Err(std::sync::TryLockError::Poisoned(poisoned)) => Some(poisoned.into_inner()),
            Err(std::sync::TryLockError::WouldBlock) => None,
        }
    }

    /// Open it again for a new attempt: the attempt before it published nothing that
    /// landed, or there would be no new attempt, so a new title can still reach the
    /// next publication.
    fn reopen(&self) {
        self.hold().taken = Taken::Ahead;
    }
}

impl SubjectState {
    pub(crate) fn fixed(&self) -> bool {
        self.taken == Taken::Fixed
    }

    pub(crate) fn retitle(&mut self, title: &str) {
        self.title = Some(title.to_owned());
    }

    /// Fix the subject for this attempt's publication, answering the title it lands
    /// under: a retitle's, else `planned`.
    fn fix(&mut self, planned: Option<&str>) -> Option<String> {
        self.taken = Taken::Fixed;
        self.title.clone().or_else(|| planned.map(str::to_owned))
    }
}

/// What a lifecycle node's dispatch carries on from work published before its run.
#[derive(Debug, Clone, Default)]
pub(crate) enum Carrying {
    /// Nothing: its work as the plan states it.
    #[default]
    Nothing,
    /// A node its launch redid because its task changed — the `## Task change` section its task
    /// ends with, and for a draft reworked in place the change request and the earlier dispatch
    /// — on every dispatch of it but a restack.
    Carried(crate::ledger::Carried),
    /// A task put back after its draft was closed as withdrawn, which runs as new work on a
    /// branch of its own beside the deleted one.
    Restored,
}

impl Carrying {
    /// What a node redone because its task changed carries on, where it is one.
    fn carried(&self) -> Option<&crate::ledger::Carried> {
        match self {
            Self::Carried(carried) => Some(carried),
            Self::Nothing | Self::Restored => None,
        }
    }
}

/// Run one lifecycle node to settlement, re-dispatching it while its
/// publication fails in a way that leaves the work behind.
///
/// A publication that ends `checks-failed`, `checks-unsettled`, `push-rejected`,
/// `pushed-unverified`, or `sync-conflict` did not reject the node — it rejected
/// the **tree** the node produced, and that tree is still on the branch the
/// session handed back (`pushed-unverified` more than the rest: that one is
/// already on the origin, and what a further attempt re-reads is the merge path
/// rather than the push). There
/// is nothing left in the run that would ever look at it again: the node settles
/// `failed`, its dependents never start, and an operator hand-builds a
/// replacement node out of the settlement's detail. So the node is asked again
/// instead, on that same branch, with the diagnosis in its hands.
///
/// Bounded, because a check that will never pass would otherwise be answered by
/// an unbounded series of dispatches, each of them producing the same tree and
/// paying for the same refusal. The node that spends the budget settles `failed`
/// saying how many attempts were made and what each one ended with, which is what
/// tells a reader the difference between a failure and a loop.
///
/// One refusal is never asked again, whatever the budget: a push the merge path
/// turned down for a tool or a credential **this host** is missing. No edit to
/// the tree installs anything on the host, so it settles `failed` under
/// `infrastructure-failure` at once, carrying the branch, its head and the hook's
/// remediation — see [`failed_publication`].
#[allow(
    clippy::too_many_arguments,
    reason = "one node's whole execution: the executor, the run, the launch, the node, \
              its cross-repository references, its cancellation, where to report, and \
              where a refused re-dispatch resumes from"
)]
pub fn execute(
    executor: &dyn Executor,
    paths: &RunPaths,
    launch: &Launch,
    node: &Node,
    references: &[crate::plan::CrossRepoReference],
    stack: Option<&crate::stack::Stack>,
    course: Course<'_>,
    cancel: &crate::executor::CancellationToken,
    tx: &Sender<Message>,
    ended: &engine::EndedDispatches,
    resume: Option<Continuation>,
) -> engine::Ending {
    let mut placed = Placed {
        stack: stack.map(|stack| Box::new(stack.settled(&BTreeMap::new()))),
        restacking: matches!(course, Course::Restack),
        ..Placed::default()
    };
    match execute_placed(
        executor,
        paths,
        launch,
        node,
        references,
        stack,
        course,
        cancel,
        tx,
        ended,
        resume,
        &mut placed,
    ) {
        engine::Ending::Settled(settlement) => {
            engine::Ending::Settled(Box::new(placed.stamp(*settlement)))
        }
        ending => ending,
    }
}

/// What a lifecycle node's attempts learnt about where it was placed, which every
/// settlement of the node carries whichever path reached it.
///
/// Read as each attempt goes — the base its session opened on, the commit its
/// branch stood at before the session closed, the change request it holds — and
/// stamped onto the settlement [`execute`] returns, so a failure settled after a
/// spent re-dispatch budget names them exactly as a success does.
// llmlint: ignore-end[invalid_states_unrepresentable]
// llmlint: ignore-block[invalid_states_unrepresentable] `base`, `head` and `change_url` hold
// what goes onto `Settlement`'s own `Option<String>` fields of those names and are read
// nowhere else: a newtype here would be unwrapped at the one place it is read.
#[derive(Debug, Default)]
struct Placed {
    /// The base the node's session opened on, once one did.
    base: Option<String>,
    /// The commit the node's branch stood at after its closeout published it,
    /// read before its session closed. A dispatch that ended before its closeout
    /// says where its branch stands itself, and nothing here adds to that.
    head: Option<String>,
    /// The change request a session of the node opened, which a settlement that
    /// did not finish the node names.
    change_url: Option<String>,
    /// The stack it was drafted on, where it had stack parents.
    stack: Option<Box<crate::payload::SettledStack>>,
    /// Whether this execution is a restack of the node.
    restacking: bool,
    /// Whether any attempt dispatched an agent: what a restack's settlement
    /// reports it did.
    agent_dispatched: bool,
}
// llmlint: ignore-end[invalid_states_unrepresentable]
// llmlint: ignore-block[invalid_states_unrepresentable] the graph references below are the
// same validated, launch-recorded strings the engine carries — the launch record's own
// fields, read off it strictly and passed straight back into oneagentgraph's transparent
// ConfigRef. Another newtype would duplicate that sibling type and widen this
// path-resolution change across unrelated composition.

impl Placed {
    /// `settlement`, with what it did not say itself filled in from here.
    fn stamp(&self, settlement: Settlement) -> Settlement {
        Settlement {
            base: settlement.base.clone().or_else(|| self.base.clone()),
            head: settlement.head.clone().or_else(|| self.head.clone()),
            // Only where the node did not finish: a failed or cancelled node is the
            // one whose change request no publication outcome named, and the one a
            // reader has to be sent to.
            change_url: settlement.change_url.clone().or_else(|| {
                (settlement.status != NodeStatus::Done)
                    .then(|| self.change_url.clone())
                    .flatten()
            }),
            stack: settlement.stack.clone().or_else(|| self.stack.clone()),
            restacked: self.restacking.then_some(engine::Restacked {
                agent_dispatched: self.agent_dispatched,
            }),
            ..settlement
        }
    }
}

#[allow(
    clippy::too_many_arguments,
    reason = "`execute`'s own context, and where what its attempts learn is kept"
)]
fn execute_placed(
    executor: &dyn Executor,
    paths: &RunPaths,
    launch: &Launch,
    node: &Node,
    references: &[crate::plan::CrossRepoReference],
    stack: Option<&crate::stack::Stack>,
    course: Course<'_>,
    cancel: &crate::executor::CancellationToken,
    tx: &Sender<Message>,
    ended: &engine::EndedDispatches,
    resume: Option<Continuation>,
    placed: &mut Placed,
) -> engine::Ending {
    let launched = node;
    // Where the loop starts: at the first attempt, with nothing behind it, or
    // where a refused re-dispatch left it — the same attempt, on the same
    // preserved branch, with the same endings behind it.
    //
    // `endings`: what each attempt's publication ended with, in order, for the
    // settlement that stops the loop. One word per attempt: the last attempt's
    // own reason leads the detail as it always has, and a detail carrying three
    // sibling diagnostics in full would carry none of them — every payload text
    // this crate writes is bounded. `published`: the commit the branch stood at
    // when the previous attempt published it. `notes`: the manager's notes each
    // attempt is composed with. The first attempt is composed with none: what
    // it was owed rode in as the node's own `context`, and a note delivered into
    // a conversation it has not opened yet cannot exist. Every attempt after it
    // is composed with what the attempt before it was — read off the run's
    // record, which is the one place both the delivery and this thread can see.
    // `on_remote`: where the branch stands on its remote, which the next attempt
    // is told so that its repair grows that commit rather than rewriting it.
    // `last_preserved`: the failure the attempt before this one preserved, once
    // there is one. `conflicted`: the attempts whose dispatch was handed the
    // branch's conflict with its base, for the decision a spent budget raises.
    let (
        attempts,
        mut node,
        mut attempt,
        mut endings,
        mut published,
        mut on_remote,
        mut notes,
        mut last_preserved,
        mut conflicted,
    ) = match resume {
        None => (
            engine::publication_attempts(),
            std::borrow::Cow::Borrowed(node),
            std::num::NonZeroU32::MIN,
            Vec::new(),
            None,
            OnRemote::Never,
            Vec::new(),
            None,
            Conflicted::default(),
        ),
        Some(continuation) => (
            continuation.attempts,
            std::borrow::Cow::Owned(continuation.node),
            continuation.attempt,
            continuation.endings,
            continuation.published,
            continuation.on_remote,
            continuation.notes,
            Some(continuation.preserved),
            continuation.conflicted,
        ),
    };
    loop {
        // llmlint: ignore[changed_behavior_has_e2e] a journey reaching this needs a
        // `local-direct` push the merge path refuses once and then lets through, with the
        // second attempt's worker held — a hook verb the suite's `hook.sh` does not have, for
        // one line. `tests::a_subject_fixed_by_a_publication_is_opened_again_for_the_next_
        // attempt` holds the reopening, and `tests/e2e/rework.rs` drives the fix it undoes.
        launch.subject.reopen();
        let attempted = attempt_once(
            executor, paths, launch, &node, references, stack, course, &notes, cancel, tx, ended,
            attempt, placed,
        );
        // A sealed attempt's live area outlives none of it: its sessions are recorded
        // and its plaintext removed, however the attempt ended.
        crate::sealed::record_sessions(paths, &node.id);
        crate::sealed::leave(&paths.run, &node.id);
        crate::sealed::published(&paths.run, &node.id);
        let preserved = match attempted {
            Attempt::Settled(settlement) => return engine::Ending::Settled(settlement),
            Attempt::Preserving(mut preserved) => {
                // An attempt that armed nothing carries the latest one before it
                // that did, so the settlement a spent budget writes on it still
                // says the change had been armed — a red check on the change the
                // re-dispatch republished is not where the arm is read.
                if preserved.armed.is_none() {
                    preserved.armed_before = last_preserved.as_ref().and_then(|last| {
                        last.armed
                            .as_ref()
                            .map(|sentence| {
                                format!("Attempt {}: {sentence}", attempt.get().saturating_sub(1))
                            })
                            .or_else(|| last.armed_before.clone())
                    });
                }
                preserved
            }
            // The identity admitted no session, so the node goes back to the
            // queue at no cost — on any attempt. A first attempt has nothing
            // behind it. A later one has the branch the attempt before
            // preserved, and the queue would not know to pin it there, so it
            // goes back with everything this loop had in hand and the dispatch
            // that resumes it starts here again: same attempt, same branch, no
            // settlement in between, and never a `retry` for a host that was
            // merely too busy.
            Attempt::Exhausted(refusal) => {
                let mut refusal = *refusal;
                refusal.resume = last_preserved.map(|preserved| {
                    Box::new(Continuation {
                        node: node.into_owned(),
                        attempt,
                        attempts,
                        endings,
                        published,
                        // llmlint: ignore[changed_behavior_has_e2e] carried rather than composed: the
                        // resumed attempt runs the node composed above, diagnosis and all, which
                        // `an_exhausted_identity_at_a_publication_redispatch_keeps_the_pin_and_resumes_on_it`
                        // drives. This is read only by an attempt after the resumed one, so a journey
                        // needs a full pool and two more failed publications in one run; the value
                        // crosses by move, exactly as `published` beside it does.
                        on_remote,
                        notes,
                        preserved,
                        // llmlint: ignore[changed_behavior_has_e2e] carried by move for
                        // `on_remote`'s reason above: a journey needs a full pool at a
                        // conflicted re-dispatch and two more unconcluded attempts after it.
                        conflicted,
                    })
                });
                return engine::Ending::Exhausted(refusal);
            }
        };
        endings.push(preserved.outcome);
        conflicted.read(&preserved);
        // A dispatch handed an unfinished merge that it did not conclude cannot
        // move the branch — git commits nothing over unmerged paths — so the same
        // commit published twice says nothing about whether the refusal is the
        // branch's. It is: the conflict is the branch's, every attempt is handed
        // it again, and the budget is what bounds that.
        let unconcluded =
            preserved.handed.is_some() && preserved.outcome == crate::vcs::Preserving::SyncConflict;
        if let Some(same) =
            republished(published.as_deref(), &preserved.tip).filter(|_| !unconcluded)
        {
            return engine::Ending::Settled(Box::new(republished_the_same_commit(
                &node.id, &preserved, &endings, &same, attempt,
            )));
        }
        published = match &preserved.tip {
            crate::vcs::SessionTip::At(commit) => Some(commit.as_str().to_owned()),
            // The branch stands where the attempt before it left it, which is
            // what the next attempt is compared against.
            crate::vcs::SessionTip::Unmoved => published,
            // Nothing is known about where it stands, so there is nothing for
            // the next attempt to be compared against.
            crate::vcs::SessionTip::Unknown => None,
        };
        on_remote = on_remote.after(preserved.outcome, published.as_deref());
        // Two reasons to stop, and one settlement for both: the budget is spent,
        // or the run is being stopped. A cancelled run must not be given another
        // dispatch — the teardown is on its way to reap it, and the node would
        // then settle as the cancellation rather than as the publication failure
        // that is the useful half of what happened.
        if attempt >= attempts || cancel.is_cancelled() {
            // A budget spent on a conflict the worker was handed and did not
            // conclude is the one ending here that is a decision rather than a
            // report: the work went back to the worker every attempt it could,
            // so what is left is the supervisor's. Not for a cancelled run,
            // which stopped asking rather than ran out of answers.
            // llmlint: ignore[changed_behavior_has_e2e] a journey would have to stop the run
            // inside the instant between a conflicted publication's refusal and this check;
            // the predicate is the one the settlement beside it already reads, and the
            // finding it guards is driven by `a_conflict_the_worker_never_concludes_*`.
            if !cancel.is_cancelled() {
                if let Some(unconverged) = conflicted.unconverged(&node, &preserved) {
                    let _ = tx.send(Message::SessionConflicted(Box::new(unconverged)));
                }
            }
            return engine::Ending::Settled(Box::new(stopped_retrying(
                &node.id, &preserved, &endings,
            )));
        }
        attempt = attempt.saturating_add(1);
        // What the conversation that just ended was shown, and what reached the
        // node while nothing of it was live: both are composed into the attempt
        // that replaces it, and the record of that dispatch names them, so a
        // ruling issued during one attempt is in the hands of the judge that
        // rules on the next. Read here, once, and handed to both the record and
        // the composition, so the two cannot name different notes.
        notes = match carried_into_redispatch(
            paths,
            &node.id,
            &launch.notes_in_flight,
            engine::DELIVERY_RECORD_PATIENCE,
        ) {
            Ok(notes) => notes,
            // A record this build cannot read is refused rather than read past:
            // continuing without the notes would compose the very dispatch this
            // fold exists to prevent, and saying so is the one honest answer.
            //
            // llmlint: ignore-block[changed_behavior_has_e2e] no invocation a user can
            // type reaches this arm: the records the fold refuses are this crate's own,
            // and its writers check what they write, so reaching it means a journal
            // edited by hand — which would prove the fixture rather than the code. The
            // refusal itself is held by `note::tests`, which drives the fold over such a
            // record; what this arm adds is the settlement, which is `stopped_retrying`'s
            // shape with the fold's own sentence as its detail.
            Err(why) => {
                return engine::Ending::Settled(Box::new(not_dispatched_again(
                    &node.id,
                    &preserved,
                    &why.to_string(),
                )));
            } // llmlint: ignore-end[changed_behavior_has_e2e]
        };
        // Another `node-dispatched` rather than a kind of its own, so a reader
        // counting dispatches sees the retry without a second word to learn.
        let _ = tx.send(Message::Redispatched(Box::new(engine::Redispatch {
            node: node.id.clone(),
            attempt,
            attempts,
            reason: format!("{}: {}", preserved.outcome.outcome(), preserved.reason),
            carried: notes.clone(),
            composed_at: crate::sys::now_millis(),
        })));
        node = std::borrow::Cow::Owned(continued(
            launched, &preserved, &on_remote, attempt, attempts, &endings,
        ));
        last_preserved = Some(*preserved);
    }
}

/// The notes a re-dispatch of `node` is composed with, read off the run's record
/// once no note delivery to `node` is still on its way there — or, after
/// `patience`, from the record as it stands, saying so on the driver's output.
///
/// The conversation that just ended answered every note it was offered before it
/// ended, but the loop journals each answer on its own thread and in its own
/// time: read before that, the record lacks a note the worker had already read,
/// and the attempt that continues its work starts without it.
fn carried_into_redispatch(
    paths: &RunPaths,
    node: &str,
    notes_in_flight: &engine::DeliveriesInFlight,
    patience: Duration,
) -> crate::error::Result<Vec<crate::note::RecordedNote>> {
    // llmlint: ignore-block[changed_behavior_has_e2e] what this closes is an ordering of two threads'
    // scheduling, which no CLI journey can force. `tests/note`'s
    // `a_note_a_dispatch_read_survives_the_engines_own_redispatch_of_the_node` drives this
    // path end to end through the binary, and failed through it under CPU contention
    // before this change;
    // `a_redispatch_waits_for_an_answered_delivery_to_reach_the_record` and
    // `a_redispatch_whose_delivery_never_arrives_is_composed_from_the_record_after_its_patience`
    // force the wait and its patience by construction.
    if !notes_in_flight.recorded_for(node, patience) {
        eprintln!(
            "onepipeline: node '{node}': a note delivered to it was still not on the run's \
             record after {}s, so its re-dispatch is composed from the record as it stands",
            patience.as_secs()
        );
    }
    // llmlint: ignore-end[changed_behavior_has_e2e]
    crate::note::standing_for(paths, node)
        .and_then(|standing| crate::note::drain_carried(paths, node, standing))
        .map(|standing| standing.notes())
}

/// Where a lifecycle node's execution stood when its identity refused the
/// session a re-dispatch would have opened: everything [`execute`]'s loop had in
/// hand, so that the dispatch that resumes it continues the **same attempt on
/// the same preserved branch** rather than starting from the plan's node.
///
/// The loop keeps one beside the node's `workspace` hold and hands it back to
/// [`execute`] the pass the identity admits the node. Nothing is settled in
/// between, and no boundary attempt is spent: the pin the attempt before wrote
/// is the continuation's to keep, not a person's to re-issue through `retry`.
/// What the resumed attempt is composed with is re-read at the resume — the
/// notes are the one thing that can change while the node waits — and the rest
/// is carried as it was.
pub(crate) struct Continuation {
    /// The node as the refused attempt composed it: pinned to the preserved
    /// branch and carrying the diagnosis.
    pub node: Node,
    /// Which attempt the refused open was, and which the resumed dispatch
    /// still is.
    pub attempt: std::num::NonZeroU32,
    /// The budget the loop was started under.
    pub attempts: std::num::NonZeroU32,
    /// The notes the attempt is composed with, replaced at the resume by what
    /// the record then says.
    pub notes: Vec<crate::note::RecordedNote>,
    endings: Vec<crate::vcs::Preserving>,
    published: Option<String>,
    on_remote: OnRemote,
    preserved: Preserved,
    conflicted: Conflicted,
}

impl Continuation {
    /// The re-dispatch a red verdict read after a deferred republication owes: the
    /// node's next attempt on its same branch, carrying the failed checks as its
    /// refusal exactly as a `checks-failed` publication's re-dispatch carries them.
    pub(crate) fn red_verdict(node: &Node, branch: &str, head: &str, failed: &[String]) -> Self {
        let attempts = engine::publication_attempts();
        let attempt = std::num::NonZeroU32::MIN.saturating_add(1).min(attempts);
        let preserved = Preserved {
            branch: branch.to_owned(),
            outcome: crate::vcs::Preserving::ChecksFailed,
            reason: engine::bounded(&crate::views::one_line(&format!(
                "the required checks on {head} concluded red, as a later trigger read them: {}",
                failed.join(", ")
            ))),
            evidence: Vec::new(),
            body_aside: None,
            tip: crate::vcs::SessionTip::Unknown,
            handed: None,
            armed: None,
            armed_before: None,
        };
        let on_remote = OnRemote::At(head.to_owned());
        let endings = vec![crate::vcs::Preserving::ChecksFailed];
        Self {
            node: continued(node, &preserved, &on_remote, attempt, attempts, &endings),
            attempt,
            attempts,
            notes: Vec::new(),
            endings,
            published: Some(head.to_owned()),
            on_remote,
            preserved,
            conflicted: Conflicted::default(),
        }
    }

    /// The preserved branch the resumed attempt is pinned to.
    pub(crate) fn branch(&self) -> &str {
        &self.preserved.branch
    }

    /// The re-dispatch this continuation makes again, as the record names one:
    /// the same attempt of the same budget answering the same failure.
    pub(crate) fn redispatch(&self) -> engine::Redispatch {
        engine::Redispatch {
            node: self.node.id.clone(),
            attempt: self.attempt,
            attempts: self.attempts,
            reason: format!(
                "{}: {}",
                self.preserved.outcome.outcome(),
                self.preserved.reason
            ),
            carried: self.notes.clone(),
            // Made again by the loop just before it spawns the dispatch, so
            // this is the instant the resumed attempt is composed.
            composed_at: crate::sys::now_millis(),
        }
    }
}

/// The settlement of a node whose re-dispatch onto its preserved branch could
/// not be composed, saying why and where the work is.
///
/// A record this build could not read the notes off is not the tree being
/// rejected, so it does not settle under a publication word; what a reader has
/// to act on is the branch, which the settlement pins for a `retry` to continue.
fn not_dispatched_again(node: &str, preserved: &Preserved, why: &str) -> Settlement {
    Settlement {
        detail: Some(format!(
            "the node was not dispatched again: {why}. The branch {} still carries the \
             work; re-issue any note the earlier attempt was given and `retry` the node",
            preserved.branch
        )),
        branch: Some(preserved.branch.clone()),
        ..Settlement::plain(
            node,
            NodeStatus::Failed,
            Some(engine::INFRASTRUCTURE_FAILURE),
        )
    }
}

#[allow(
    clippy::too_many_arguments,
    reason = "one attempt's whole context, which is `execute`'s own — see the reason there"
)]
fn attempt_once(
    executor: &dyn Executor,
    paths: &RunPaths,
    launch: &Launch,
    node: &Node,
    references: &[crate::plan::CrossRepoReference],
    stack: Option<&crate::stack::Stack>,
    course: Course<'_>,
    notes: &[crate::note::RecordedNote],
    cancel: &crate::executor::CancellationToken,
    tx: &Sender<Message>,
    ended: &engine::EndedDispatches,
    attempt: std::num::NonZeroU32,
    placed: &mut Placed,
) -> Attempt {
    let run = paths.run.as_str();
    let vcs_filter = launch.vcs_filter.as_ref();
    let request = match crate::vcs::request_for(node) {
        Some(request) => request,
        None => {
            return Attempt::settled(Settlement {
                detail: Some("a lifecycle node needs a repo".into()),
                ..Settlement::plain(&node.id, NodeStatus::Failed, Some(engine::INVALID_NODE))
            })
        }
    };

    // A node that declared no steps has one dispatch and no step, so nothing
    // stamps a `step` label the plan never wrote.
    let declared_steps = node.steps.is_some();
    // Every step's controls are narrowed here, before a session exists: a
    // workstream that cannot dispatch one of its steps must not first cut a
    // branch and run the steps before it, because that leaves work on a branch
    // for a node that was never going to finish.
    // llmlint: ignore-block[changed_behavior_has_e2e] what this arm newly carries — a
    // step whose declaration no dispatch can run under — is refused by `graph::validate`
    // at `start` and at every live edit, so only a graph
    // folded from a journal an *earlier build* wrote reaches it. Reaching that end to
    // end means writing that journal by hand, which proves the fixture rather than the
    // code, and deleting the arm would reinstate the silent default this control exists
    // to remove. Held instead by the unit test below, which drives the real
    // `LocalExecutor`; the step cycle this arm already reported keeps its own journey.
    let steps = match dispatchable_steps(node) {
        Ok(steps) => steps,
        Err(reason) => {
            return Attempt::settled(Settlement {
                detail: Some(reason),
                ..Settlement::plain(&node.id, NodeStatus::Failed, Some(engine::INVALID_NODE))
            })
        }
    }; // llmlint: ignore-end[changed_behavior_has_e2e]

    // When this dispatch began, which is what tells its commits from ones an
    // earlier dispatch left in a worktree the session took up again. The second
    // it fell in is waited out before the first session opens, so that nothing
    // this dispatch writes shares a stamp with what was there before it.
    let began = std::time::SystemTime::now();
    let mut session: Option<onevcs::SessionToken> = None;
    // The session's own stream, followed from the moment there is a token to
    // follow, so the publication that comes after the steps is visible while it
    // runs rather than only once it is over.
    let mut stream: Option<crate::vcs::Follower> = None;
    // The one worktree this node's dispatches work in, once its session has
    // opened one. See where it is read: every dispatch after the first runs
    // *there* rather than opening a session beside it.
    let mut worktree: Option<std::path::PathBuf> = None;
    // And what a publication of that session measures its branch against, taken
    // from the same read: asking again at publication would ask the sibling a
    // question it has already answered, on a path where the answer cannot have
    // changed and a failure could not happen — a publication that succeeded is a
    // record that was readable.
    let mut base: Option<String> = None;
    // Where in the run the session's own envelopes belong. The node, not a
    // step: a session outlives every step that wrote in it, and the publication
    // that follows them belongs to none.
    let whose = engine::dispatch_labels(run, &node.id, None, node.persona.as_deref());
    let mut branch: Option<String> = node.branch.clone();
    // An export's consumer starts from the export: one neutral commit on the public
    // base, made the first time it is asked for and answered from the run's record
    // every time after. Its session continues that branch, so nothing here ever falls
    // back to the default base, and a refused export refuses the node before any
    // dispatch, in the export's own neutral words.
    if let (Some(pinned), Some(export)) = (&branch, launch.boundary.export()) {
        let held = crate::boundary::pinned_to_its_export(paths, export, pinned);
        if !matches!(held, Ok(true)) {
            return Attempt::settled(Settlement {
                detail: Some(held.err().unwrap_or_else(|| {
                    "an export's consumer is pinned to a branch that is not its export, and its \
                     session starts from its export or not at all"
                        .to_owned()
                })),
                ..Settlement::plain(
                    &node.id,
                    NodeStatus::Failed,
                    Some(engine::INFRASTRUCTURE_FAILURE),
                )
            });
        }
    }
    if let (None, Some(export)) = (&branch, launch.boundary.export()) {
        match crate::boundary::ensure_export(paths, export, &launch.boundary.term_scope) {
            Ok(exported) => branch = Some(exported),
            Err(why) => {
                return Attempt::settled(Settlement {
                    detail: Some(why),
                    ..Settlement::plain(
                        &node.id,
                        NodeStatus::Failed,
                        Some(engine::INFRASTRUCTURE_FAILURE),
                    )
                })
            }
        }
    }
    // The steps the preserved branch already carries, plus the ones this attempt
    // adds. Carried forward whole, because the branch a later attempt preserves
    // is the same branch: a step skipped on one attempt is still on it.
    // The merge this attempt's session opened with, when its dispatch was
    // handed one: the first step's, since that is the dispatch that opens the
    // session and every later step works in the same worktree.
    let mut handed: Option<onevcs::OpenConflict> = None;
    let mut completed: Vec<String> = node
        .resume
        .as_ref()
        .map(|resume| resume.completed_steps.clone())
        .unwrap_or_default();

    // A restack's first attempt opens the node's own branch on its stack base
    // itself, rather than through a dispatch: `onevcs` merges the base's new head
    // in at the open, and an agent is dispatched only where that merge stopped on
    // a conflict. A later attempt — its publication refused — is a re-dispatch on
    // the same branch like any other, and runs the steps below.
    let restacking = matches!(course, Course::Restack) && attempt == std::num::NonZeroU32::MIN;
    // Whether the node's own merge needed an agent, which is what decides whether
    // its content changed and so whether its publication drafts.
    let mut merged_by_agent = false;
    if restacking {
        match restack_open(
            executor, paths, launch, node, references, stack, &steps, notes, cancel, tx, ended,
            attempt, placed,
        ) {
            Ok(opened) => {
                merged_by_agent = opened.merged_by_agent;
                worktree = Some(opened.session.worktree.clone());
                base = Some(opened.session.base.clone());
                placed.base = base.clone();
                branch = Some(opened.session.branch.clone());
                handed = opened.session.conflict.clone();
                stream = crate::vcs::follow(
                    &opened.session.token,
                    vcs_filter,
                    relay_into(tx, whose.clone()),
                );
                session = Some(opened.session.token.clone());
                if let Some(settled) = opened.settled {
                    check_criteria(node, worktree.as_deref(), tx);
                    end_session(stream, tx, session.as_ref(), &whose, vcs_filter);
                    return Attempt::settled(Settlement { branch, ..settled });
                }
            }
            Err(ended) => return *ended,
        }
    }
    // A held sealed branch released by its item: the bundle the domain store keeps is
    // reopened in a fresh live area and exported again, and no step is dispatched.
    let held = crate::sealed::held::read(run, &node.id).filter(|_| !restacking);
    if let Some(held) = &held {
        match reopen_held(paths, node, &request, held, &whose, attempt) {
            Ok(opened) => {
                worktree = Some(opened.worktree.clone());
                base = Some(opened.base.clone());
                placed.base = base.clone();
                branch = Some(opened.branch.clone());
                stream =
                    crate::vcs::follow(&opened.token, vcs_filter, relay_into(tx, whose.clone()));
                session = Some(opened.token.clone());
            }
            Err(why) => {
                eprintln!(
                    "onepipeline: node '{}': its held branch could not be reopened: {why}",
                    node.id
                );
                return Attempt::settled(Settlement::plain(
                    &node.id,
                    NodeStatus::Failed,
                    Some(engine::INFRASTRUCTURE_FAILURE),
                ));
            }
        }
    }
    let steps_now: &[(Step, NodeControls)] = if restacking || held.is_some() {
        &[]
    } else {
        &steps
    };

    // A node its launch redid because its task changed carries the `## Task change` section on
    // its task. A draft reworked in place opens its session here, before its first step, so the
    // section can give the branch's net diff against its base as the session holds it — and so
    // the session names the earlier dispatch's directory, where its conversation was filed.
    let carried = launch.carrying.carried().filter(|_| !restacking);
    let mut task_change: Option<String> =
        carried.map(|carried| carried.task_change.trim_end().to_owned());
    let mut opening_merge: Option<crate::plan::MergeInProgress> = None;
    // Held for the attempt: its worker dispatches continue the earlier conversation until it
    // ends, whichever way it ends.
    let mut _continuing: Option<Continuing> = None;
    if let Some(carried) = carried.filter(|carried| carried.in_place() && worktree.is_none()) {
        match open_in_place(node, run, carried, tx) {
            Ok(opened) => {
                match continues_from(carried, &opened.session, launch.compact_above_tokens) {
                    Ok(continues) => {
                        crate::executor::continue_conversation(run, &node.id, Some(continues));
                        _continuing = Some(Continuing {
                            run: run.to_owned(),
                            node: node.id.clone(),
                        });
                    }
                    Err(reason) => {
                        let _ = tx.send(Message::ConversationFresh(Box::new(
                            crate::payload::ConversationFresh {
                                node: node.id.clone(),
                                reason,
                            },
                        )));
                    }
                }
                worktree = Some(opened.session.worktree.clone());
                base = Some(opened.session.base.clone());
                placed.base = base.clone();
                branch = Some(opened.session.branch.clone());
                handed = opened.session.conflict.clone();
                opening_merge = crate::vcs::merge_in_progress(&opened.session);
                stream = crate::vcs::follow(
                    &opened.session.token,
                    vcs_filter,
                    relay_into(tx, whose.clone()),
                );
                session = Some(opened.session.token.clone());
                task_change = Some(format!(
                    "{}\n\n{}",
                    carried.task_change.trim_end(),
                    net_diff_said(
                        &opened.session.base,
                        &opened.net_diff,
                        "as the branch stands before this dispatch"
                    )
                ));
            }
            Err(ended) => return *ended,
        }
    }

    for (step, controls) in steps_now {
        if declared_steps && completed.iter().any(|id| id == &step.id) {
            // Already on the preserved branch. Re-running it would redo work the
            // branch carries, which for a step that opened a change is not
            // idempotent.
            continue;
        }
        if step.kind == NodeKind::Human {
            // A ready human step needs a person, and the workstream holds its
            // branch until one acts. The harness never infers that it happened.
            // The session stays open for them and the follow does not: dropping
            // it here ends a process that would otherwise read a stream nobody
            // is waiting for, for as long as the driver lives.
            //
            // Read against its criteria here, because this is where the node
            // settles and the person about to act is the reader a finding is
            // for: a branch that contradicts the bar is worth knowing *before*
            // an approval, not after. And it is the only place: the attempt that
            // follows an attestation dispatches nothing where the human step was
            // last, so it opens no session and has no branch in hand to read.
            check_criteria(node, worktree.as_deref(), tx);
            return Attempt::settled(Settlement {
                branch,
                completed_steps: completed,
                ..Settlement::plain(&node.id, NodeStatus::Waiting, None)
            });
        }
        if step.expects_no_diff {
            continue;
        }
        // Every step after the first names the branch the first opened, which
        // is what makes them one workstream rather than several beside it.
        //
        // Once there is such a branch the name this node proposed has been cut —
        // it *is* that branch, suffixed or not — so the proposal goes with it:
        // `onevcs` refuses a request naming a branch to continue and a name to cut.
        let request = match &branch {
            Some(continued) => SessionRequest {
                branch: Some(continued.clone()),
                branch_name: None,
                ..request.clone()
            },
            // The branch is about to be cut, so this — and not the node's start,
            // which a human-first or no-diff node passes without cutting one — is
            // where the template has to name it. One that cannot is settled before
            // any session opens: nothing has run, so there is no work to lose, and
            // the branch is never cut under some other name.
            // A public node of a mixed plan, and an export producer, cut a neutral name
            // in place of the plan-derived one: what names the plan or its nodes is
            // exactly what neither may carry.
            None if launch.boundary.branch_name().is_some() => SessionRequest {
                branch_name: launch.boundary.branch_name().map(str::to_owned),
                ..request.clone()
            },
            None => {
                match crate::vcs::opening_for(request.clone(), node, launch.branch_naming.as_ref())
                {
                    // A follow-on change, and a task put back after its draft was closed, is a
                    // branch of its own beside the one whose work landed or was withdrawn, so
                    // the name it proposes says so rather than taking that branch's name again
                    // once it is gone.
                    Ok(mut opening) => {
                        let beside = match &launch.carrying {
                            Carrying::Restored => Some("restored"),
                            Carrying::Carried(carried) if !carried.in_place() => Some("follow-on"),
                            Carrying::Carried(_) | Carrying::Nothing => None,
                        };
                        if let (Some(beside), Some(proposed)) = (beside, &opening.branch_name) {
                            opening.branch_name = Some(format!("{proposed}-{beside}"));
                        }
                        opening
                    }
                    Err(why) => {
                        return Attempt::settled(Settlement {
                            detail: Some(why),
                            ..Settlement::plain(
                                &node.id,
                                NodeStatus::Failed,
                                Some(engine::INFRASTRUCTURE_FAILURE),
                            )
                        })
                    }
                }
            }
        };
        // And works in the worktree the first step's session opened, rather than
        // asking for a session of its own. `onevcs` cuts every session its own
        // clone from the execution checkout, so a second session on the same
        // branch starts from the base with none of the earlier steps' work — and
        // opening it reclaims the first session's workspace, uncommitted work
        // and all. Steps are serial by construction, so one worktree is what
        // "several steps share one branch" has always meant.
        let workspace = match &worktree {
            Some(dir) => WorkspaceSpec::Path(dir.clone()),
            None => WorkspaceSpec::VcsSession(request.clone()),
        };
        let graph = engine::node_graph(
            step.agent_graph.as_ref().or(node.agent_graph.as_ref()),
            &launch.node_graph,
        );
        // What the node's worker is told, stack and all: the stack parents it is
        // drafted on and the base it is drafted against, after its own task.
        let rework = match course {
            Course::Rework(rework) => rework.section.as_deref(),
            Course::Work | Course::Restack => None,
        };
        let task = with_stack(
            crate::composition::with_rework(
                step.rendered_task_carrying(node, references, notes),
                rework,
            ),
            stack,
        );
        // What the step's own dispatch is given: the same task, composed by the one function
        // the plan-edit hook is shown it through, boundary section and all.
        let dispatched = crate::composition::step(
            step,
            node,
            references,
            notes,
            rework,
            stack,
            launch.boundary.section(),
        );
        let dispatched = match &task_change {
            Some(section) => format!("{}\n\n{section}\n", dispatched.trim_end()),
            None => dispatched,
        };
        // The merge the session this node opened itself stopped on, handed to its first step
        // as the executor hands one it opened.
        let dispatched = match opening_merge.take() {
            Some(merge) => crate::plan::with_merge_in_progress(&dispatched, &merge),
            None => dispatched,
        };
        // The stack base is assembled before the session that is cut from it
        // opens, and only by the step that opens it: every later step works in
        // that session's worktree.
        if worktree.is_none() {
            if let Some(
                assembling @ crate::stack::Stack::OnStackBase {
                    root,
                    branch,
                    parents,
                },
            ) = stack
            {
                let merging = Merging {
                    graph: &graph,
                    task: &task,
                    persona: step.persona.as_deref(),
                    controls: controls.clone(),
                };
                match assemble(
                    executor,
                    paths,
                    node,
                    (root, branch, parents.as_slice()),
                    &merging,
                    cancel,
                    tx,
                    ended,
                    attempt,
                ) {
                    Ok((assembled, dispatched)) => {
                        let heads = assembled
                            .parents
                            .iter()
                            .map(|parent| (parent.branch.clone(), parent.head.0.clone()))
                            .collect();
                        placed.stack = Some(Box::new(assembling.settled(&heads)));
                        placed.agent_dispatched |= dispatched;
                    }
                    Err(ended) => return *ended,
                }
            }
        }
        let build = |attempt| DispatchRequest {
            graph: graph.clone(),
            task: dispatched.clone(),
            labels: engine::dispatch_labels(
                run,
                &node.id,
                declared_steps.then_some(step.id.as_str()),
                step.persona.as_deref(),
            ),
            controls: controls.clone(),
            workspace: workspace.clone(),
            cancel: cancel.clone(),
            attempt,
        };
        if worktree.is_none() {
            crate::vcs::wait_out_the_second(began);
        }
        let drained = match engine::attempt(executor, node, cancel, tx, &build, ended, attempt) {
            engine::Attempted::Drained(drained) => *drained,
            engine::Attempted::Exhausted(refusal) => return Attempt::Exhausted(Box::new(refusal)),
        };
        placed.agent_dispatched = true;
        // The session the dispatch opened is what publication needs, whether or
        // not the step succeeded: a cancelled step's commits are preserved on
        // the branch it left behind.
        session = drained.session.or(session);
        branch = drained.branch.or(branch);
        handed = drained.conflict.map(|conflict| *conflict).or(handed);
        if stream.is_none() {
            if let Some(token) = &session {
                let opened = crate::vcs::working_session(token);
                worktree = opened.as_ref().map(|open| open.worktree.clone());
                base = opened.map(|open| open.base);
                placed.base = base.clone().or_else(|| placed.base.take());
                stream = crate::vcs::follow(token, vcs_filter, relay_into(tx, whose.clone()));
            }
        }
        if drained.settlement.status != NodeStatus::Done {
            // The node is settling on this, so the branch it settles on is read
            // against its own criteria before the session that holds it goes.
            check_criteria(node, worktree.as_deref(), tx);
            // Where a human reads the change request the worker opened, on a node
            // that settles without publishing — a task that failed, a dispatch
            // that was cancelled or died — so `results` shows where the work is.
            // The engine names it where the dispatch handed a session back; a
            // later step's dispatch runs in a worktree and hands back none, so
            // the session this node holds is asked here.
            let change_url = drained
                .settlement
                .change_url
                .clone()
                .or_else(|| session.as_ref().and_then(crate::vcs::change_opened_in));
            // A sealed node settles on outcome words alone: no prose of its dispatch's
            // reaches the journal.
            let sealed = crate::sealed::current(run, &node.id).is_some();
            end_session(stream, tx, session.as_ref(), &whose, vcs_filter);
            let mut settlement = drained.settlement;
            if sealed {
                settlement.detail = None;
            }
            return Attempt::settled(Settlement {
                branch,
                completed_steps: completed,
                change_url,
                ..settlement
            });
        }
        if declared_steps {
            completed.push(step.id.clone());
        }
    }

    let Some(mut token) = session else {
        // Every step declared no diff, so there is nothing to publish and the
        // node settles on the existing no-changes outcome.
        return Attempt::settled(Settlement {
            branch,
            ..Settlement::plain(&node.id, NodeStatus::Done, Some(engine::NO_CHANGES))
        });
    };

    // A sealed node's work leaves only through its domain's `branch` export: what
    // crosses is the screened tree as one commit on the base, published from a shared
    // session on that branch; a failed export holds the branch in the domain store.
    if let Some(live) = crate::sealed::current(run, &node.id) {
        let saved = held.as_ref().map(|held| held.history_ids.clone());
        match sealed_closeout(
            paths,
            node,
            &live,
            &token,
            worktree.as_deref(),
            saved,
            cancel,
        ) {
            SealedCloseout::Released(released) => {
                end_session(stream.take(), tx, Some(&token), &whose, vcs_filter);
                drop(live);
                crate::sealed::record_sessions(paths, &node.id);
                crate::sealed::leave(run, &node.id);
                crate::sealed::held::forget(run, &node.id);
                let reopened = crate::executor::open_session(
                    &SessionRequest {
                        branch: Some(released.branch.clone()),
                        branch_name: None,
                        ..request.clone()
                    },
                    &whose,
                );
                match reopened {
                    Ok(opened) => {
                        stream = crate::vcs::follow(
                            &opened.token,
                            vcs_filter,
                            relay_into(tx, whose.clone()),
                        );
                        worktree = Some(opened.worktree.clone());
                        base = Some(opened.base.clone());
                        placed.base = base.clone();
                        branch = Some(opened.branch.clone());
                        token = opened.token;
                        crate::sealed::released(run, &node.id, &released.commit);
                    }
                    Err(why) => {
                        return Attempt::settled(Settlement {
                            branch: Some(released.branch),
                            detail: Some(format!(
                                "the released branch could not be opened to publish: {why}"
                            )),
                            ..Settlement::plain(
                                &node.id,
                                NodeStatus::Failed,
                                Some(engine::INFRASTRUCTURE_FAILURE),
                            )
                        });
                    }
                }
            }
            SealedCloseout::Settled(settlement) => {
                // Closed by the closeout itself, which kept its bundle.
                if let Some(stream) = stream.take() {
                    let _ = stream.finish();
                }
                return Attempt::settled(Settlement {
                    branch,
                    ..*settlement
                });
            }
        }
    }

    // A node whose work is kept rather than landed has a closeout of its own,
    // which spends no drafter and no publication and ends its session itself.
    if node.publish == crate::plan::Publish::Preserve {
        return preserve(
            node,
            Opened {
                worktree: worktree.as_deref(),
                base: base.as_deref(),
                began,
                token: &token,
                branch,
            },
            stream,
            tx,
            &whose,
            vcs_filter,
            &launch.boundary.term_scope,
        );
    }

    // What the publication drafts: a restack whose own merge was clean changed
    // nothing of the node's content and drafts nothing, and a rework's checks its
    // title against the change it now makes.
    let closeout = match course {
        Course::Restack if restacking && !merged_by_agent => Closeout::Untouched,
        Course::Rework(rework) => Closeout::Reworked(rework),
        Course::Restack | Course::Work => Closeout::Drafted,
    };
    // The publication is one of the things the run's claim is read for: the loop's next pass
    // reads it once for all it starts, and a run that has taken the project over leaves this
    // node's work kept on its branch, unpublished.
    // A rework's republication asks first whether its change request is still open: one
    // a person merged after the rework was dispatched is refused before anything is pushed.
    if let (Course::Rework(_), Some(change)) = (course, launch.review_change.as_deref()) {
        if engine::merged_during_rework(tx, &node.id, change) {
            return keep_unpublished(
                node,
                Opened {
                    worktree: worktree.as_deref(),
                    base: base.as_deref(),
                    began,
                    token: &token,
                    branch,
                },
                stream,
                tx,
                &whose,
                vcs_filter,
                &launch.boundary.term_scope,
                Unpublished::MergedDuringRework(change),
            );
        }
    }
    if launch.publication_gated && !engine::publication_cleared(tx, &node.id) {
        return withhold(
            node,
            Opened {
                worktree: worktree.as_deref(),
                base: base.as_deref(),
                began,
                token: &token,
                branch,
            },
            stream,
            tx,
            &whose,
            vcs_filter,
            &launch.boundary.term_scope,
        );
    }
    // A finished, accepted node whose publication opens no change request, still
    // waiting on a release it adopted early: there is no change request to hold as
    // a draft, so its branch is held unlanded on the origin instead, and nothing
    // is drafted or published.
    if let Some(awaiting) = release_hold(
        node,
        references,
        worktree.as_deref(),
        base.as_deref(),
        began,
    ) {
        return hold_for_release(
            node,
            awaiting,
            Opened {
                worktree: worktree.as_deref(),
                base: base.as_deref(),
                began,
                token: &token,
                branch,
            },
            stream,
            tx,
            &whose,
            vcs_filter,
            &launch.boundary.term_scope,
        );
    }
    let mut attempted = publish(
        executor,
        paths,
        launch,
        node,
        references,
        stack,
        worktree.as_deref(),
        base.as_deref(),
        began,
        cancel,
        tx,
        ended,
        &token,
        branch,
        attempt,
        closeout,
    );
    if let Attempt::Preserving(preserved) = &mut attempted {
        preserved.handed = handed;
    }
    // Only where this attempt is the node's answer. A publication that failed
    // leaving the work on its branch is asked again, and reporting a criterion
    // against every attempt of a node that is still being re-dispatched would
    // put three findings on the queue for one branch nobody has settled on yet.
    if matches!(attempted, Attempt::Settled(_)) {
        check_criteria(node, worktree.as_deref(), tx);
    }
    // Where the published branch stands and which change request a session of
    // this node opened, read while the session is still open: a settlement this
    // attempt did not reach — one after a spent re-dispatch budget among them —
    // names both. Read off the worktree and the session's own stream, so it asks
    // the host nothing more.
    //
    // The commit the publication pushed first: a publication that merged its base
    // again as it synced gave the origin a commit the worktree never held.
    placed.head = crate::vcs::pushed_head_in(&token)
        .or_else(|| worktree.as_deref().and_then(crate::vcs::worktree_head))
        .or_else(|| placed.head.take());
    placed.change_url = crate::vcs::change_opened_in(&token).or_else(|| placed.change_url.take());
    end_session(stream, tx, Some(&token), &whose, vcs_filter);
    attempted
}

/// Reopen node `node`'s held sealed branch: a live area of its domain for this
/// attempt, and a sealed session there resumed from the bundle its store keeps.
fn reopen_held(
    paths: &RunPaths,
    node: &Node,
    request: &SessionRequest,
    held: &crate::sealed::held::Held,
    whose: &Labels,
    attempt: std::num::NonZeroU32,
) -> crate::error::Result<onevcs::Session> {
    let sessions = crate::sealed::sessions_of(paths, &node.id).ok_or_else(|| {
        crate::error::Error::Invalid("the held branch names no sealed configuration".into())
    })?;
    let live = crate::sealed::enter(
        &paths.run,
        &node.id,
        u64::from(attempt.get()),
        &held.domain,
        || {
            crate::sealed::send::domain_at(&held.domain, &sessions.config)
                .map(|domain| (domain, sessions.config.clone()))
        },
    )?;
    let mut request = SessionRequest {
        branch: None,
        branch_name: None,
        ..request.clone()
    };
    crate::sealed::place(&mut request, &live, whose)?;
    crate::executor::open_session(&request, whose)
}

/// How a sealed node's closeout came out.
pub(crate) enum SealedCloseout {
    /// Its screened tree crossed: published from here as any branch is.
    Released(onevcs::Released),
    /// It settles now, its session closed.
    Settled(Box<Settlement>),
}

/// A sealed node's `branch` export at closeout: released on a pass; on a fail its
/// session closed unreleased, the bundle kept in the domain store and its plaintext
/// removed, the node settled `export-held` with the text-free item raised; cancelled
/// before it is prepared, its session closed as a cancelled dispatch's is. Every
/// settlement here carries outcome words and no prose of the node's.
fn sealed_closeout(
    paths: &RunPaths,
    node: &Node,
    live: &crate::sealed::Live,
    token: &onevcs::SessionToken,
    worktree: Option<&std::path::Path>,
    saved: Option<Vec<String>>,
    cancel: &crate::executor::CancellationToken,
) -> SealedCloseout {
    let closed = |status: NodeStatus, outcome: Option<&str>| {
        let _ = crate::vcs::session_close(token);
        SealedCloseout::Settled(Box::new(Settlement::plain(&node.id, status, outcome)))
    };
    let failed = |outcome: &str| closed(NodeStatus::Failed, Some(outcome));
    let Some(worktree) = worktree else {
        return failed(engine::INFRASTRUCTURE_FAILURE);
    };
    let title = node.title.clone().unwrap_or_else(|| node.id.clone());
    // A re-export reads the sessions its held content came from.
    let mut history_ids = saved.unwrap_or_else(|| live.history_ids());
    let before = crate::sealed::command::BeforeExport {
        paths,
        node: &node.id,
        live,
        worktree,
        cancel,
    };
    let (verdict, held_by) =
        match crate::sealed::export::branch(&before, token, &title, &mut history_ids) {
            Ok(crate::sealed::export::Branch::Released(released)) => {
                return SealedCloseout::Released(released)
            }
            Ok(crate::sealed::export::Branch::Held(verdict, held_by)) => (verdict, held_by),
            Ok(crate::sealed::export::Branch::Cancelled) => {
                return closed(NodeStatus::Cancelled, None)
            }
            Err(_) => return failed(engine::INFRASTRUCTURE_FAILURE),
        };
    crate::sealed::hold(paths, node, live, token, &verdict, held_by, history_ids)
}

/// What a lifecycle node's execution is, beyond its own task.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Course<'a> {
    /// Its work, dispatched as the plan states it.
    Work,
    /// A rework's replacement: its work, published onto the change request
    /// already open from its branch, with its title checked against the change.
    Rework(&'a Reworking),
    /// A restack: its branch brought onto its stack parents' new heads by a
    /// merge, an agent dispatched only to conclude a conflict.
    Restack,
}

/// A draft reworked in place's worker dispatches continuing its earlier conversation, for as
/// long as this is held.
struct Continuing {
    run: String,
    node: String,
}

impl Drop for Continuing {
    fn drop(&mut self) {
        crate::executor::continue_conversation(&self.run, &self.node, None);
    }
}

/// The earlier conversation a draft reworked in place continues, or why its worker starts a new
/// one: its launch found no earlier dispatch to continue, or `onevcs` did not reopen that
/// dispatch's directory — a conversation is continued only from the directory it was filed
/// under.
fn continues_from(
    carried: &crate::ledger::Carried,
    session: &onevcs::Session,
    compact_above_tokens: Option<std::num::NonZeroU64>,
) -> std::result::Result<oneagentgraph::run::Continues, String> {
    let resumes = match &carried.on {
        crate::ledger::CarriedOn::InPlace {
            conversation: crate::ledger::Conversation::Resumes(resumes),
            ..
        } => resumes,
        crate::ledger::CarriedOn::InPlace {
            conversation: crate::ledger::Conversation::Fresh(why),
            ..
        } => return Err(why.clone()),
        // llmlint: ignore[changed_behavior_has_e2e] the lifecycle opens in place only a node carried in place, so a follow-on never reaches here; said rather than continued.
        crate::ledger::CarriedOn::FollowOn => {
            return Err("a follow-on change continues no earlier conversation".to_owned())
        }
    };
    match &session.worktree_reuse {
        Some(onevcs::WorktreeReuse::Reused { .. }) => {}
        Some(onevcs::WorktreeReuse::Declined { reason, .. }) => {
            return Err(format!(
                "onevcs declined to reopen the earlier dispatch's directory: {reason}"
            ));
        }
        // llmlint: ignore[changed_behavior_has_e2e] `onevcs` 0.70.0 answers every open naming `worktree_of` with one of the two arms above; an answer naming neither is a sibling that did not take the field, said rather than guessed at.
        None => {
            return Err(
                "onevcs did not say whether it reopened the earlier dispatch's directory"
                    .to_owned(),
            );
        }
    }
    // llmlint: ignore[changed_behavior_has_e2e] the graph run is the `run_id` `oneagentgraph` itself stamped on the settling run's relayed envelopes, which its own `RunId` minted, so only a journal edited by hand names one it refuses; `a_reworked_draft_continues_only_a_conversation_whose_directory_was_reused` holds the fresh start it falls back to.
    let run = oneagentgraph::run::RunId::parse(&resumes.graph_run).map_err(|why| {
        format!(
            "the earlier dispatch's graph run {:?} is not one this run can continue: {why}",
            resumes.graph_run
        )
    })?;
    Ok(oneagentgraph::run::Continues {
        run,
        compact_above_tokens: compact_above_tokens.map(std::num::NonZeroU64::get),
    })
}

/// The session a draft reworked in place opened before its first step, and the branch's net
/// diff against its base as that session holds it.
struct InPlaceOpened {
    session: onevcs::Session,
    net_diff: std::result::Result<String, String>,
}

/// Open a draft reworked in place's session on the branch it is pinned to, naming the earlier
/// dispatch's session as `worktree_of` where its launch found one, and read the branch's net
/// diff there.
///
/// Opened by the lifecycle rather than the executor, as a restack's is, because the section
/// its task ends with gives that diff, and the task is composed before the executor runs. A
/// refusal for a full identity — or for the earlier directory another session holds — is the
/// same exhausted refusal the executor answers with, so the node is held under `workspace`.
fn open_in_place(
    node: &Node,
    run: &str,
    carried: &crate::ledger::Carried,
    tx: &Sender<Message>,
) -> std::result::Result<InPlaceOpened, Box<Attempt>> {
    let failed = |why: String| {
        Box::new(Attempt::settled(Settlement {
            detail: Some(crate::views::one_line(&why)),
            branch: node.branch.clone(),
            ..Settlement::plain(
                &node.id,
                NodeStatus::Failed,
                Some(engine::INFRASTRUCTURE_FAILURE),
            )
        }))
    };
    // llmlint: ignore[changed_behavior_has_e2e] a launch reworks in place only a node naming a `repo` it pinned to its settled branch, so the request always exists.
    let Some(mut request) = crate::vcs::request_for(node) else {
        return Err(failed("the node names no repository to rework".to_owned()));
    };
    request.branch_name = None;
    request.worktree_of = carried
        .resumes()
        .map(|resumes| onevcs::SessionToken(resumes.session.clone()));
    let labels = engine::dispatch_labels(run, &node.id, None, node.persona.as_deref());
    let session = match crate::executor::open_session(&request, &labels) {
        Ok(session) => session,
        Err(error) if crate::vcs::session_open_exhausted(&error) => {
            // llmlint: ignore-block[changed_behavior_has_e2e] the identity's capacity read admitted this node a pass ago, so only a session another run opened in that instant refuses it here — a race no journey can place.
            let Some(whose) = crate::graph::NodeRef::of(node) else {
                return Err(failed(error.to_string()));
            };
            return Err(Box::new(Attempt::Exhausted(Box::new(
                engine::WorkspaceRefusal {
                    node: whose,
                    because: error.to_string(),
                    resume: None,
                },
            ))));
            // llmlint: ignore-end[changed_behavior_has_e2e]
        }
        // llmlint: ignore[changed_behavior_has_e2e] `onevcs` refusing, for any reason but room, an open of the branch this launch just found held is the registry or the repository breaking between the launch's read and this dispatch — the case `restack_open`'s identical arm documents, which no journey can time; it settles as the infrastructure failure every other refused open does, its branch named.
        Err(error) => return Err(failed(error.to_string())),
    };
    let provision_failed = crate::vcs::provision_failure_in(&session.token, &labels);
    if let Some(envelope) = provision_failed {
        let _ = tx.send(Message::Event(Box::new(envelope)));
    }
    let net_diff = crate::vcs::net_diff(&session.worktree, &session.base);
    Ok(InPlaceOpened { session, net_diff })
}

/// The session a restack's first attempt opened, and what that took.
struct RestackOpened {
    /// The node's own session, on its branch, with its stack base merged in.
    session: onevcs::Session,
    /// Whether the node's own merge stopped on a conflict an agent concluded.
    merged_by_agent: bool,
    /// The settlement, where the agent concluding that merge did not succeed.
    settled: Option<Settlement>,
}

/// Open a restack's session: its stack base advanced first, where it has one,
/// and the node's own branch opened on its base with that base's new head merged
/// in — by `onevcs`, at the open, and never by a rebase: each draft's diff against
/// its base stays its own.
///
/// A merge that stopped on a conflict is handed to the node's own worker, in
/// that session, with the merge-in-progress task — the stack base's through
/// [`assemble`], the node's own here.
#[allow(
    clippy::too_many_arguments,
    reason = "one attempt's whole context, which is `attempt_once`'s own"
)]
fn restack_open(
    executor: &dyn Executor,
    paths: &RunPaths,
    launch: &Launch,
    node: &Node,
    references: &[crate::plan::CrossRepoReference],
    stack: Option<&crate::stack::Stack>,
    steps: &[(Step, NodeControls)],
    notes: &[crate::note::RecordedNote],
    cancel: &crate::executor::CancellationToken,
    tx: &Sender<Message>,
    ended: &engine::EndedDispatches,
    attempt: std::num::NonZeroU32,
    placed: &mut Placed,
) -> std::result::Result<RestackOpened, Box<Attempt>> {
    let failed = |why: String| {
        Box::new(Attempt::settled(Settlement {
            detail: Some(crate::views::one_line(&format!(
                "the restack could not open the node's branch: {why}"
            ))),
            branch: node.branch.clone(),
            ..Settlement::plain(
                &node.id,
                NodeStatus::Failed,
                Some(engine::INFRASTRUCTURE_FAILURE),
            )
        }))
    };
    // llmlint: ignore-block[changed_behavior_has_e2e] the engine starts a restack only for a
    // node naming a `repo` and settled with a branch, and every node it validated has a step
    // to dispatch: neither arm is a state a plan can put a restack in.
    let (Some(mut request), Some((step, controls))) =
        (crate::vcs::request_for(node), steps.first())
    else {
        return Err(failed(
            "the node names no repository or step to restack".into(),
        ));
    }; // llmlint: ignore-end[changed_behavior_has_e2e]
    request.branch_name = None;
    // The restack merges a cleanly merging base in itself, below, so the open need not
    // ask the host whether the base requires an up-to-date branch.
    request.caller_merges_base = true;
    let graph = engine::node_graph(
        step.agent_graph.as_ref().or(node.agent_graph.as_ref()),
        &launch.node_graph,
    );
    let task = with_stack(step.rendered_task_carrying(node, references, notes), stack);
    if let Some(
        assembling @ crate::stack::Stack::OnStackBase {
            root,
            branch,
            parents,
        },
    ) = stack
    {
        let merging = Merging {
            graph: &graph,
            task: &task,
            persona: step.persona.as_deref(),
            // llmlint: ignore[changed_behavior_has_e2e] the restack hands the one
            // `conclude_merges` the same `Merging` a first dispatch does, and what that
            // function launches its worker with is driven over a conflicting stack base in
            // `tests/e2e/node_skills.rs`. Reaching it from here as well takes a reworked
            // parent whose restack conflicts — `tests/e2e/rework.rs`'s whole world — to
            // prove again the one line that copies these controls.
            controls: controls.clone(),
        };
        // llmlint: ignore[changed_behavior_has_e2e] the stack base advanced here is the very
        // `assemble` a first placement runs, and every ending of it — advanced, conflicted and
        // concluded by the worker, conflicted and failed — is driven by `tests/e2e/
        // stacked_drafts.rs`; the restack's own advance is driven by `tests/e2e/rework.rs`'s
        // `a_rework_restacks_every_draft_stacked_on_it_by_merges_alone`.
        let (assembled, dispatched) = assemble(
            executor,
            paths,
            node,
            (root, branch, parents.as_slice()),
            &merging,
            cancel,
            tx,
            ended,
            attempt,
        )?;
        let heads = assembled
            .parents
            .iter()
            .map(|parent| (parent.branch.clone(), parent.head.0.clone()))
            .collect();
        placed.stack = Some(Box::new(assembling.settled(&heads)));
        placed.agent_dispatched |= dispatched;
    }
    let labels = engine::dispatch_labels(&paths.run, &node.id, None, node.persona.as_deref());
    // llmlint: ignore[changed_behavior_has_e2e] an open `onevcs` refuses for a branch a
    // node settled on and the run just saw pushed is a pool another run filled in the
    // instant after this pass admitted it, or a state root that changed under the call —
    // neither a journey can time. What a restack refused later, by its publication, is the
    // retry-on-the-same-branch loop every lifecycle node runs, driven by `tests/e2e/
    // lifecycle.rs`.
    let mut session = crate::executor::open_session(&request, &labels)
        .map_err(|error| failed(error.to_string()))?;
    // Told to the manager whether or not a worker is dispatched below, and read
    // from the stream directly because this session's record is opened by no handle.
    let provision_failed = crate::vcs::provision_failure_in(&session.token, &labels);
    let provisioning = provision_failed
        .as_ref()
        .and_then(crate::provisioning::Failure::of);
    if let Some(envelope) = provision_failed {
        let _ = tx.send(Message::Event(Box::new(envelope)));
    }
    // A restack brings its base in whatever the identity's base-merge policy says: a
    // session that opened clean on a base whose head its branch does not carry — an open
    // told the restack merges a clean base itself merges only on a conflict — has that
    // head merged here, its conflict handed on exactly as one the open stopped on.
    if session.conflict.is_none() {
        session.conflict = crate::vcs::bring_base_in(&session).map_err(failed)?;
    }
    let Some(merge) = crate::vcs::merge_in_progress(&session) else {
        return Ok(RestackOpened {
            session,
            merged_by_agent: false,
            settled: None,
        });
    };
    let task = crate::plan::with_merge_in_progress(&task, &merge);
    let task = match &provisioning {
        Some(failure) => crate::provisioning::with_section(&task, failure),
        None => task,
    };
    let declared_steps = node.steps.is_some();
    let build = |attempt| DispatchRequest {
        graph: graph.clone(),
        task: task.clone(),
        labels: engine::dispatch_labels(
            &paths.run,
            &node.id,
            declared_steps.then_some(step.id.as_str()),
            step.persona.as_deref(),
        ),
        controls: controls.clone(),
        workspace: WorkspaceSpec::Path(session.worktree.clone()),
        cancel: cancel.clone(),
        attempt,
    };
    placed.agent_dispatched = true;
    let drained = match engine::attempt(executor, node, cancel, tx, &build, ended, attempt) {
        engine::Attempted::Drained(drained) => *drained,
        // llmlint: ignore[changed_behavior_has_e2e] an exhausted pool is a session open's
        // refusal, and this dispatch opens none: it runs in the worktree of the session the
        // restack already opened.
        engine::Attempted::Exhausted(refusal) => {
            return Err(Box::new(Attempt::Exhausted(Box::new(refusal))))
        }
    };
    let settled = (drained.settlement.status != NodeStatus::Done).then_some(drained.settlement);
    Ok(RestackOpened {
        session,
        merged_by_agent: true,
        settled,
    })
}

/// `task`, with the Stack section after it where the node has stack parents.
fn with_stack(task: String, stack: Option<&crate::stack::Stack>) -> String {
    match stack {
        Some(stack) => format!("{task}\n\n{}", stack.task_section()),
        None => task,
    }
}

/// Write `stack`'s block onto the change request the session holds: appended
/// where its description holds none, in place of the one it holds otherwise, and
/// nothing else in the description touched. `known` is that change request as the
/// closeout already read or wrote it; only where it holds none is the host asked.
///
/// Through `onevcs`'s `describe_change` with no title, so the title stands as the
/// publication left it. A session holding no change request — a publication that
/// opened none — has nothing to write onto, and a description already holding
/// this very block is not written again. A host that refused the read or the
/// write leaves the description as it was and says so on the driver's output: the
/// publication is what the node settles on, and it has already been made.
fn write_stack_block(
    node: &Node,
    token: &onevcs::SessionToken,
    known: Option<onevcs::SessionChange>,
    stack: &crate::stack::Stack,
    term_scope: &onevcs::TermScope,
) {
    // llmlint: ignore-block[changed_behavior_has_e2e] neither arm has a journey that reaches
    // it alone. A node with a stack parent is on a repository whose changes stay open, and
    // every publication of one that answered opened or adopted a change request, so `None`
    // is a host that lost it between the two calls. A read refused here needs the host to
    // fail this one call and answer the publication just before it, and the fake host's
    // outage counts calls from the run's start. The write's refusal beside it is driven by
    // `a_stack_block_the_host_will_not_take_leaves_the_publication_as_it_settled`.
    let change = match known.map_or_else(
        || crate::vcs::session_change(token),
        |known| Ok(Some(known)),
    ) {
        Ok(Some(change)) => change,
        Ok(None) => return,
        Err(error) => {
            eprintln!(
                "onepipeline: node '{}': its change request's Stack block was not written: {error}",
                node.id
            );
            return;
        }
    }; // llmlint: ignore-end[changed_behavior_has_e2e]
    let described = crate::stack::splice(&change.body, &stack.block());
    if described == change.body {
        return;
    }
    if let Err(error) = crate::vcs::describe_change(token, None, &described, term_scope) {
        eprintln!(
            "onepipeline: node '{}': the Stack block was not written onto {}: {error}",
            node.id, change.url
        );
    }
}

/// What the node's worker is dispatched with when it is handed its stack base's
/// merge: the dispatch its first step would have made, in the stack base's
/// session instead of its own.
struct Merging<'a> {
    graph: &'a oneagentgraph::config::ConfigRef,
    task: &'a str,
    persona: Option<&'a str>,
    controls: crate::controls::NodeControls,
}

/// Assemble the stack base `branch` on `root` from `parents`, handing any merge
/// that stops on a conflict to the node's own worker and assembling again once it
/// concludes.
///
/// Bounded at one conclusion per merge the assembly makes — the root's and each
/// parent's — because a stack base whose every merge was concluded has nothing
/// left to stop on, so a further conflict is a worker that did not conclude one.
/// Every ending that is not the assembled base is the node's settlement: the
/// worker's own where its dispatch did not succeed, and `infrastructure-failure`
/// naming the stack base otherwise. Nothing of the node's own session exists yet,
/// so none of them carries a base or a head.
#[allow(
    clippy::too_many_arguments,
    reason = "one assembly inside one attempt, which needs that attempt's executor, run, node, \
              stack base, dispatch, cancellation, event stream and attempt number"
)]
fn assemble(
    executor: &dyn Executor,
    paths: &RunPaths,
    node: &Node,
    (root, branch, parents): (&str, &str, &[crate::stack::Parent]),
    merging: &Merging<'_>,
    cancel: &crate::executor::CancellationToken,
    tx: &Sender<Message>,
    ended: &engine::EndedDispatches,
    attempt: std::num::NonZeroU32,
) -> Result<(onevcs::StackBase, bool), Box<Attempt>> {
    let failed = |why: String| {
        Box::new(Attempt::settled(Settlement {
            detail: Some(format!(
                "the stack base {branch} could not be assembled from {}: {why}",
                parents
                    .iter()
                    .map(|parent| parent.branch.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            )),
            ..Settlement::plain(
                &node.id,
                NodeStatus::Failed,
                Some(engine::INFRASTRUCTURE_FAILURE),
            )
        }))
    };
    // llmlint: ignore-block[changed_behavior_has_e2e] a node reaches here only through its
    // own lifecycle execution, which `execute` enters for a node naming a `repo` and nothing
    // else; the arm is the type's, not a path any plan can take.
    let Some(repo) = node.repo.clone() else {
        return Err(failed(
            "the node names no repository to assemble it in".into(),
        ));
    }; // llmlint: ignore-end[changed_behavior_has_e2e]
    let request = onevcs::StackBaseRequest {
        repo,
        branch: branch.to_owned(),
        root: root.to_owned(),
        parents: parents.iter().map(|parent| parent.branch.clone()).collect(),
        labels: BTreeMap::from([
            (
                crate::executor::SESSION_RUN_LABEL.to_owned(),
                paths.run.clone(),
            ),
            (
                crate::executor::SESSION_NODE_LABEL.to_owned(),
                node.id.clone(),
            ),
        ]),
    };
    let mut concluded = 0;
    loop {
        let assembled = match crate::vcs::assemble_stack_base(&request) {
            Ok(assembled) => assembled,
            Err(error) => return Err(failed(error.to_string())),
        };
        let (session, conflict) = match &assembled.outcome {
            onevcs::StackBaseOutcome::Created
            | onevcs::StackBaseOutcome::Advanced
            | onevcs::StackBaseOutcome::Unchanged => return Ok((assembled, concluded > 0)),
            onevcs::StackBaseOutcome::Conflicted { session, conflict } => (session, conflict),
            // llmlint: ignore-block[changed_behavior_has_e2e] `StackBaseOutcome` is
            // `#[non_exhaustive]`, and the linked release answers the four outcomes above
            // and no other; this arm is for a later release's, which no journey can produce.
            other => {
                return Err(failed(format!(
                    "onevcs answered {other:?}, which this build cannot read"
                )))
            } // llmlint: ignore-end[changed_behavior_has_e2e]
        };
        if concluded > parents.len() {
            return Err(failed(format!(
                "its merge conflicted again after the worker was handed {concluded} merge(s) \
                 to conclude, so the conflict is still in session {}",
                session.0
            )));
        }
        concluded += 1;
        // llmlint: ignore-block[changed_behavior_has_e2e] the record `onevcs` just wrote for
        // the session it just answered with: unreadable only where the state root changed
        // underneath this call, which no journey can arrange between two library calls.
        let Some(mut opened) = crate::vcs::working_session(session) else {
            return Err(failed(format!(
                "the merge conflicted, and session {} that holds it could not be read",
                session.0
            )));
        }; // llmlint: ignore-end[changed_behavior_has_e2e]
        opened.conflict = Some(conflict.clone());
        let task = match crate::vcs::merge_in_progress(&opened) {
            Some(merge) => crate::plan::with_merge_in_progress(merging.task, &merge),
            None => merging.task.to_owned(),
        };
        let build = |attempt| DispatchRequest {
            graph: merging.graph.clone(),
            task: task.clone(),
            labels: engine::dispatch_labels(&paths.run, &node.id, None, merging.persona),
            controls: merging.controls.clone(),
            workspace: WorkspaceSpec::Path(opened.worktree.clone()),
            cancel: cancel.clone(),
            attempt,
        };
        let drained = match engine::attempt(executor, node, cancel, tx, &build, ended, attempt) {
            engine::Attempted::Drained(drained) => *drained,
            // llmlint: ignore[changed_behavior_has_e2e] an exhausted pool is a session open's
            // refusal, and this dispatch opens none: it runs in the worktree of the session
            // `onevcs` already opened for the stack base.
            engine::Attempted::Exhausted(refusal) => {
                return Err(Box::new(Attempt::Exhausted(Box::new(refusal))))
            }
        };
        if drained.settlement.status != NodeStatus::Done {
            return Err(Box::new(Attempt::settled(drained.settlement)));
        }
    }
}

/// Hand [`crate::criteria`]'s reading of this node's branch to the loop.
///
/// **When**, which is all this call site decides. Every caller is a settlement
/// `attempt_once` has already made, so nothing here can change one; and it is
/// once per settlement rather than once per node, which differ only for a
/// workstream held at a human step and dispatched again afterwards — two
/// settlements, and not the same branch between them.
///
/// No worktree is no branch to read: every step declared no diff, the session
/// never opened, or the remaining steps were all done on a previous attempt.
/// Silence rather than an unread answer — nothing was named that could not be
/// read.
fn check_criteria(node: &Node, worktree: Option<&std::path::Path>, tx: &Sender<Message>) {
    // Both halves of "there is something to read, on behalf of somebody": a
    // branch in hand, and a node the graph carries to report it against.
    let (Some(worktree), Some(whose)) = (worktree, crate::graph::NodeRef::of(node)) else {
        return;
    };
    for check in crate::criteria::checkable_of(node) {
        let answer = crate::criteria::answer(worktree, &check);
        let _ = tx.send(Message::CriterionChecked(Box::new(
            engine::CriterionChecked {
                node: whose.clone(),
                check,
                answer,
            },
        )));
    }
}

/// What a finished session left for its closeout: where its work is, and when the
/// dispatch that made it began.
struct Opened<'a> {
    /// The session's worktree, where its record named one.
    worktree: Option<&'a std::path::Path>,
    /// What the session's branch is measured against, where its record named it.
    base: Option<&'a str>,
    /// When this attempt's first dispatch began.
    began: std::time::SystemTime,
    /// The session whose branch is kept, and whose stream the closeout reads
    /// through once it has closed.
    token: &'a onevcs::SessionToken,
    /// The branch the dispatch reported, where it reported one.
    branch: Option<String>,
}

/// Keep the branch rather than land it: the closeout of a node declared
/// `publish: "preserve"`.
///
/// No drafter runs and nothing is published. The branch is read against its
/// criteria while it is in hand, and a branch level with its base settles exactly
/// as it would under a publication. Otherwise the session is **closed first** —
/// which commits whatever its worktree still holds and hands the branch back to
/// the execution checkout, so nothing the worker left is missing from what is
/// kept — and the branch is then put on the identity's origin with
/// `onevcs::preserve`, before the session's stream is read through, so the
/// sibling's own `branch-preserved` record reaches the run's journal with the
/// rest of the session.
///
/// **Nothing is preserved from a session that has not closed.** `onevcs` refuses
/// a close while a process is still working inside the session, and a refusal
/// that answers differently a moment later is the ordinary case — the dispatch
/// that has just ended is reaped a moment after. So a refused close is asked
/// again, for the grace the relay already gives one, and only a closed session's
/// branch is pushed: pushed while the session was still open, it would miss
/// whatever the close then commits, and the head the node settles on would not
/// be the branch's tip. A session still refusing when the grace is spent settles
/// `failed` under [`engine::INFRASTRUCTURE_FAILURE`], naming the refusal, with
/// nothing pushed.
///
/// The node settles `done` under [`engine::PRESERVED`], naming the branch, the
/// commit it stands at and what the push found to do. A preservation the sibling
/// refuses settles `failed` under [`engine::INFRASTRUCTURE_FAILURE`] — the host,
/// not the work, is what stood in the way — naming the branch, the commit the
/// work stands at on it, and the sibling's own sentence; the branch itself is
/// still where the close handed it back, so nothing is lost.
fn preserve(
    node: &Node,
    opened: Opened<'_>,
    stream: Option<crate::vcs::Follower>,
    tx: &Sender<Message>,
    whose: &Labels,
    filter: Option<&EventFilter>,
    term_scope: &onevcs::TermScope,
) -> Attempt {
    let Opened {
        worktree,
        base,
        began,
        token,
        branch,
    } = opened;
    // The settlement below is this node's answer whatever it is, and the branch
    // is only readable until the close releases the worktree.
    check_criteria(node, worktree, tx);
    if let Some(level) = worktree
        .zip(base)
        .and_then(|(worktree, base)| crate::vcs::level_with_base(worktree, base, began))
    {
        let settled = level_branch_settlement(node, &level, branch);
        end_session(stream, tx, Some(token), whose, filter);
        return settled;
    }
    let branch = branch.or_else(|| crate::vcs::working_session(token).map(|open| open.branch));
    // What the worker committed, read while the worktree is still there: the
    // close below adds a commit only where the tree still held something, and
    // says which when it does.
    let committed = worktree.and_then(crate::vcs::worktree_head);
    let answered = close_and_keep(
        node,
        token,
        branch.as_deref(),
        stream,
        tx,
        whose,
        filter,
        term_scope,
    );
    match answered {
        Ok(preserved) => {
            let remote = crate::vcs::preservation_word(preserved.outcome);
            let at = preserved.commit.as_deref().unwrap_or("its tip");
            let reached = match (preserved.outcome, preserved.remote.as_deref()) {
                (onevcs::Preservation::NoRemote, _) | (_, None) => {
                    "the identity has no origin, so it is on this host only".to_owned()
                }
                (onevcs::Preservation::Pushed, Some(origin)) => format!("pushed to {origin}"),
                (onevcs::Preservation::AlreadyOnOrigin, Some(origin)) => {
                    format!("{origin} already carried it")
                }
            };
            Attempt::settled(Settlement {
                detail: Some(crate::views::one_line(&format!(
                    "kept on {} at {at} ({remote}): {reached}. Nothing was drafted or published, \
                     and the branch does not land",
                    preserved.branch
                ))),
                head: preserved.commit.as_deref().and_then(crate::vcs::usable),
                branch: Some(preserved.branch),
                remote: Some(preserved.outcome),
                ..Settlement::plain(&node.id, NodeStatus::Done, Some(engine::PRESERVED))
            })
        }
        Err(why) => {
            let head = match crate::vcs::session_tip(token) {
                crate::vcs::SessionTip::At(commit) => Some(commit.as_str().to_owned()),
                crate::vcs::SessionTip::Unmoved | crate::vcs::SessionTip::Unknown => committed,
            };
            let name = branch.as_deref().unwrap_or("the session's branch");
            let at = head
                .as_deref()
                .map(|head| format!(" at {head}"))
                .unwrap_or_default();
            Attempt::settled(Settlement {
                detail: Some(crate::views::one_line(&format!(
                    "onevcs could not preserve {name}: {why}. The work stays on the local branch \
                     {name}{at}; `onevcs preserve {name}` puts it on the origin once that is fixed"
                ))),
                branch,
                head,
                ..Settlement::plain(
                    &node.id,
                    NodeStatus::Failed,
                    Some(engine::INFRASTRUCTURE_FAILURE),
                )
            })
        }
    }
}

/// Whether this node's finished work is **held unlanded** for a release rather than
/// published: what it still awaits, where it is.
///
/// Three conditions, each read at the one moment it decides anything. The branch
/// is not level with its base — a level one has nothing to hold and settles as a
/// publication would. Its publication opens no change request: the node's own
/// `merge_policy` where it states one, else its identity's policy as `onevcs`
/// resolves it, put to the one predicate the loader uses, so the two cannot read
/// one policy two ways. And a release it adopted early is still out, asked last
/// and only of such a node, so a change-request node's publication asks exactly
/// what it always asked, when it always asked it.
///
/// A policy this build cannot read is `None`: the publication goes ahead with its
/// reason and `onevcs` decides, so a pin that is still temporary is never landed on
/// this crate's guess.
fn release_hold(
    node: &Node,
    references: &[crate::plan::CrossRepoReference],
    worktree: Option<&std::path::Path>,
    base: Option<&str>,
    began: std::time::SystemTime,
) -> Option<crate::release::Awaiting> {
    if references.is_empty() {
        return None;
    }
    if worktree
        .zip(base)
        .and_then(|(worktree, base)| crate::vcs::level_with_base(worktree, base, began))
        .is_some()
    {
        return None;
    }
    let policy = match node.merge_policy {
        Some(stated) => stated,
        None => match {
            let repo = node.repo.as_deref()?;
            crate::spans::within("onevcs:rules_check", || onevcs::rules_check(repo))
        }
        .map_err(|error| error.to_string())
        // No policy resolves only where the repository's own declaration could not
        // be read, which its publication refuses too; its state names why. A
        // declaration unreadable at dispatch is refused as the session opens, so
        // this is one broken on the base mid-dispatch, and it is handed to `onevcs`
        // as the `Err` arm below hands any unreadable policy.
        .and_then(|checked| match checked.policy {
            Some(resolved) => Ok(resolved.publication),
            None => Err(format!("{:?}", checked.declaration)),
        }) {
            Ok(policy) => policy,
            // llmlint: ignore[changed_behavior_has_e2e] a session for this identity was
            // just opened and its dispatch accepted, both of which read the same registry
            // and rules file; an identity that resolved then and not now is a host edited
            // mid-dispatch, and the arm hands the decision to `onevcs`'s own publication
            // exactly as this closeout did before the hold existed.
            Err(error) => {
                eprintln!(
                    "onepipeline: node '{}': its publication policy could not be read ({error}), \
                     so it publishes with its release reason and onevcs decides",
                    node.id
                );
                return None;
            }
        },
    };
    if crate::destination::opens_a_change_request(policy) {
        return None;
    }
    crate::release::awaiting(references)
}

/// Hold a finished node's branch **unlanded** on its identity's origin until the
/// release it awaits exists: the closeout of a node [`release_hold`] answered for.
///
/// Reached only where a change-request publication would have been — the worker
/// finished and its judge accepted the work — and through the same close-then-push
/// [`preserve`] keeps a branch by: nothing lands on the base, no change request
/// opens, and `onevcs` publish is not called, because it refuses a draft under a
/// policy that opens no change request. The identity's merge path does not run
/// here: `onevcs::preserve` pushes the branch ref without it, and it runs once, at
/// landing, over the re-pinned tree.
///
/// The node settles `complete-but-held` under [`crate::vcs::HELD_FOR_RELEASE`],
/// naming the release, its branch, the commit it stands at and what the push
/// found to do, with the releases it awaits as data. The release arriving
/// re-dispatches it on that branch with the arrival note, and that publication
/// carries no reason and lands. A preservation `onevcs` refuses settles `failed`
/// under [`engine::INFRASTRUCTURE_FAILURE`], exactly as [`preserve`]'s does.
#[allow(
    clippy::too_many_arguments,
    reason = "`preserve`'s own context, and what the node awaits"
)]
fn hold_for_release(
    node: &Node,
    awaiting: crate::release::Awaiting,
    opened: Opened<'_>,
    stream: Option<crate::vcs::Follower>,
    tx: &Sender<Message>,
    whose: &Labels,
    filter: Option<&EventFilter>,
    term_scope: &onevcs::TermScope,
) -> Attempt {
    let Opened {
        worktree,
        token,
        branch,
        ..
    } = opened;
    check_criteria(node, worktree, tx);
    let branch = branch.or_else(|| crate::vcs::working_session(token).map(|open| open.branch));
    let committed = worktree.and_then(crate::vcs::worktree_head);
    let answered = close_and_keep(
        node,
        token,
        branch.as_deref(),
        stream,
        tx,
        whose,
        filter,
        term_scope,
    );
    match answered {
        Ok(preserved) => {
            let head = preserved
                .commit
                .as_deref()
                .and_then(crate::vcs::usable)
                .or(committed);
            Attempt::settled(Settlement {
                detail: Some(crate::views::one_line(&crate::release::held_detail(
                    &awaiting.first,
                    &preserved.branch,
                    head.as_deref().unwrap_or("its tip"),
                    preserved.outcome,
                ))),
                head,
                branch: Some(preserved.branch),
                remote: Some(preserved.outcome),
                awaiting: awaiting.releases,
                ..Settlement::plain(
                    &node.id,
                    NodeStatus::CompleteHeld,
                    Some(crate::vcs::HELD_FOR_RELEASE),
                )
            })
        }
        Err(why) => {
            let head = match crate::vcs::session_tip(token) {
                crate::vcs::SessionTip::At(commit) => Some(commit.as_str().to_owned()),
                crate::vcs::SessionTip::Unmoved | crate::vcs::SessionTip::Unknown => committed,
            };
            let name = branch.as_deref().unwrap_or("the session's branch");
            let at = head
                .as_deref()
                .map(|head| format!(" at {head}"))
                .unwrap_or_default();
            Attempt::settled(Settlement {
                detail: Some(crate::views::one_line(&format!(
                    "onevcs could not preserve {name} to hold it for its release: {why}. The work \
                     stays on the local branch {name}{at}; `onevcs preserve {name}` puts it on \
                     the origin once that is fixed"
                ))),
                branch,
                head,
                ..Settlement::plain(
                    &node.id,
                    NodeStatus::Failed,
                    Some(engine::INFRASTRUCTURE_FAILURE),
                )
            })
        }
    }
}

/// Close a lifecycle node's session and put its branch on the identity's origin, then read
/// the session's stream through: what [`preserve`] keeps a branch by, and what [`withhold`]
/// leaves one by for the run that took the project over.
///
/// A refused close is asked again for the relay's grace, and only a closed session's branch is
/// pushed — see [`preserve`] for why.
#[allow(
    clippy::too_many_arguments,
    reason = "the session to close (its node, token and branch), the stream and relay context \
              its events are read through (the follower, the sender, the labels and the \
              filter), and the run's term scope the push is checked under are each what \
              `preserve` and `withhold` already hold apart; bundling them would only move the \
              same list one indirection away"
)]
fn close_and_keep(
    node: &Node,
    token: &onevcs::SessionToken,
    branch: Option<&str>,
    stream: Option<crate::vcs::Follower>,
    tx: &Sender<Message>,
    whose: &Labels,
    filter: Option<&EventFilter>,
    term_scope: &onevcs::TermScope,
) -> std::result::Result<onevcs::Preserved, String> {
    let followed_through = stream.map(crate::vcs::Follower::finish).unwrap_or_default();
    let mut refused = close(Some(token));
    let deadline = Instant::now() + TERMINATOR_GRACE;
    while refused.is_some() && Instant::now() < deadline {
        std::thread::sleep(TERMINATOR_POLL);
        refused = close(Some(token));
    }
    let answered = match (&refused, branch, node.repo.as_deref()) {
        (Some(why), _, _) => Err(format!(
            "the session would not close ({why}), so nothing was pushed from it"
        )),
        (None, Some(branch), Some(repo)) => crate::vcs::preserve_branch(repo, branch, term_scope),
        // llmlint: ignore[changed_behavior_has_e2e] every session `onevcs` opens names
        // its branch and every lifecycle node names its `repo`, so no invocation reaches
        // a kept branch with neither; it settles as the infrastructure failure it would
        // be rather than behind an unwrap.
        (None, _, _) => Err("the session named no branch to preserve".to_owned()),
    };
    relay_session_events(tx, Some(token), whose, followed_through, filter, refused);
    answered
}

/// Settle a node whose publication the run's claim check withheld: another run took the
/// project over, so nothing is drafted or published, the branch is put on the origin for that
/// run to continue, and the node settles `cancelled` saying where its work is.
///
/// `cancelled` rather than `failed`: nothing about the work was refused, and a launch reading
/// the settlement back pins the node to the branch it names, as it pins any dispatch that left
/// one.
fn withhold(
    node: &Node,
    opened: Opened<'_>,
    stream: Option<crate::vcs::Follower>,
    tx: &Sender<Message>,
    whose: &Labels,
    filter: Option<&EventFilter>,
    term_scope: &onevcs::TermScope,
) -> Attempt {
    keep_unpublished(
        node,
        opened,
        stream,
        tx,
        whose,
        filter,
        term_scope,
        Unpublished::TakenOver,
    )
}

/// Why a node's work is kept on its branch rather than published.
#[derive(Debug, Clone, Copy)]
enum Unpublished<'a> {
    /// Another run took the project over.
    TakenOver,
    /// The node's change request merged while its rework ran.
    MergedDuringRework(&'a str),
}

/// Put a node's work on the origin unpublished, and settle it as `why` says.
#[allow(
    clippy::too_many_arguments,
    reason = "`withhold`'s own context, and why the work is kept"
)]
fn keep_unpublished(
    node: &Node,
    opened: Opened<'_>,
    stream: Option<crate::vcs::Follower>,
    tx: &Sender<Message>,
    whose: &Labels,
    filter: Option<&EventFilter>,
    term_scope: &onevcs::TermScope,
    why: Unpublished<'_>,
) -> Attempt {
    let Opened {
        worktree,
        token,
        branch,
        ..
    } = opened;
    let branch = branch.or_else(|| crate::vcs::working_session(token).map(|open| open.branch));
    let committed = worktree.and_then(crate::vcs::worktree_head);
    let answered = close_and_keep(
        node,
        token,
        branch.as_deref(),
        stream,
        tx,
        whose,
        filter,
        term_scope,
    );
    let name = branch.as_deref().unwrap_or("the session's branch");
    let because = match why {
        Unpublished::TakenOver => {
            "another run took the project over before this node published".to_owned()
        }
        Unpublished::MergedDuringRework(change) => format!(
            "its change request {change} was merged while this rework ran, so nothing was \
             published and no change request was opened; build on the landed work with an `add`"
        ),
    };
    let (status, outcome) = match why {
        Unpublished::TakenOver => (NodeStatus::Cancelled, None),
        Unpublished::MergedDuringRework(_) => (
            NodeStatus::Failed,
            Some(crate::readjust::MERGED_DURING_REWORK_OUTCOME),
        ),
    };
    let (detail, head, remote) = match answered {
        Ok(preserved) if matches!(why, Unpublished::MergedDuringRework(_)) => (
            format!(
                "not published: {because}. Its work is kept on {} ({})",
                preserved.branch,
                crate::vcs::preservation_word(preserved.outcome)
            ),
            preserved
                .commit
                .as_deref()
                .and_then(crate::vcs::usable)
                .or(committed),
            Some(preserved.outcome),
        ),
        Ok(preserved) => (
            format!(
                "not published: another run took the project over before this node published, \
                 so its work is kept on {} ({}) for that run to continue",
                preserved.branch,
                crate::vcs::preservation_word(preserved.outcome)
            ),
            preserved
                .commit
                .as_deref()
                .and_then(crate::vcs::usable)
                .or(committed),
            Some(preserved.outcome),
        ),
        Err(refused) => (
            format!(
                "not published: {because}; onevcs could not put {name} on the origin \
                 ({refused}), so the work stays on the local branch {name}"
            ),
            committed,
            None,
        ),
    };
    Attempt::settled(Settlement {
        detail: Some(crate::views::one_line(&detail)),
        head,
        branch,
        remote,
        ..Settlement::plain(&node.id, status, outcome)
    })
}

/// Draft the change request's body, write it onto the change request the
/// session already holds, and publish through `onevcs`.
///
/// The order is divergence entry 69's, and the steps below run in it.
#[allow(
    clippy::too_many_arguments,
    reason = "publication needs the dispatch context (executor, the run's paths, what its \
              launch decided, the node, cancellation, and the event stream) as well as what \
              the steps left behind (the session token, its branch, the worktree and base \
              its record named, and when the dispatch began); the first six are the node's \
              own dispatch identity and bundling them would only move the same list one \
              indirection away"
)]
fn publish(
    executor: &dyn Executor,
    paths: &RunPaths,
    launch: &Launch,
    node: &Node,
    references: &[crate::plan::CrossRepoReference],
    stack: Option<&crate::stack::Stack>,
    worktree: Option<&std::path::Path>,
    base: Option<&str>,
    began: std::time::SystemTime,
    cancel: &crate::executor::CancellationToken,
    tx: &Sender<Message>,
    ended: &engine::EndedDispatches,
    token: &onevcs::SessionToken,
    branch: Option<String>,
    attempt: std::num::NonZeroU32,
    closeout: Closeout<'_>,
) -> Attempt {
    // A branch level with its base has nothing to draft a body for and nothing
    // to push, so neither is spent on it. Asked of the session's own record —
    // the worktree it opened and the base it measures against — and only where
    // both were read: a session whose record could not be read publishes as it
    // always did, and the sibling answers `NothingToPublish` after the drafting
    // dispatch has run, which is what this read exists to get ahead of.
    if let Some(level) = worktree
        .zip(base)
        .and_then(|(worktree, base)| crate::vcs::level_with_base(worktree, base, began))
    {
        return level_branch_settlement(node, &level, branch);
    }
    // A level branch is answered above before the host is asked anything, because
    // there is nothing to publish whatever the session holds: a change request the
    // worker opened from a branch that never diverged carries no diff for this
    // closeout to describe, and it is left exactly as the worker left it.
    // Asked next, because the answer decides which closeout this is. The rule
    // is about the **branch**: any change request open from the session's branch
    // into its base is finished here, whether the worker opened it as a draft or
    // an earlier attempt of this node opened it and this attempt is continuing.
    //
    // A host that could not be asked has not said the session holds nothing, so
    // that is said out loud rather than read as `None`: the publication below
    // asks the same host again and settles on its own words.
    let clean_republication =
        matches!(closeout, Closeout::Untouched) && launch.review_change.is_some();
    let held = match if clean_republication {
        Ok(None)
    } else {
        crate::vcs::session_change(token)
    } {
        Ok(held) => held,
        Err(error) => {
            eprintln!(
                "onepipeline: node '{}': onevcs could not say whether session {} holds a change \
                 request, so the closeout publishes as it always has: {error}",
                node.id, token.0
            );
            None
        }
    };
    // Whether it was this session's worker that drafted it, read before this
    // closeout writes anything of its own onto the same stream.
    let worker_drafted = held.is_some() && crate::vcs::change_drafted_in(token);
    // What a rework's drafter is shown beside the task: the title the change
    // request carries now, and the patch the change makes against its base after
    // this rework — the hunks, not a summary of them.
    let reworked = match closeout {
        Closeout::Reworked(rework) => Some(ReworkDrafting {
            rework: rework.section.clone(),
            title: node
                .title
                .clone()
                .or_else(|| held.as_ref().map(|change| change.title.clone()))
                .unwrap_or_default(),
            base: base.unwrap_or_default().to_owned(),
            net_diff: match worktree.zip(base) {
                Some((worktree, base)) => crate::vcs::net_diff(worktree, base),
                None => Err("the session's record named no worktree and base to read it in".into()),
            },
        }),
        Closeout::Drafted | Closeout::Untouched => None,
    };
    // The plan's own body wins outright and spends no dispatch: a planner who
    // wrote the change request has already done the drafting. A restack whose
    // merge needed no agent drafts nothing either: its content did not change,
    // so its body and its title stand as they are.
    let drafting = if matches!(closeout, Closeout::Untouched) {
        None
    } else {
        match node.body.clone() {
            Some(body) => Some(Drafting::Planned(body)),
            // `None` is a launch that named no drafting graph, which drafts nothing
            // and is not a failure: this crate ships the flag, not the document.
            None => drafted(
                executor,
                paths,
                launch,
                node,
                stack,
                reworked.as_ref(),
                worktree,
                held.as_ref(),
                cancel,
                tx,
                ended,
                attempt,
            )
            .map(Drafting::Drafted),
        }
    };
    // The subject is fixed here, after the drafting dispatch and before anything is
    // written under it: the latest point a `retitle` can still reach every write below.
    // Held until this closeout's own write of the title onto a change request the host
    // holds is over, so a `retitle` written there in between cannot be overwritten by it.
    let mut fixing = launch.subject.hold();
    let subject = fixing.fix(node.title.as_deref());
    let retitled_node;
    let node = if subject == node.title {
        node
    } else {
        retitled_node = Node {
            title: subject,
            ..node.clone()
        };
        &retitled_node
    };
    // Which title a rework's change request carries, decided before anything is
    // written: the op's, else the drafter's valid `replaced` one, else the one it
    // has — said to be unverified wherever nothing checked it.
    let titled = match closeout {
        Closeout::Reworked(rework) => Some(rework_title(node, rework, drafting.as_ref())),
        Closeout::Drafted | Closeout::Untouched => None,
    };
    let (body, undrafted) = match drafting {
        None => (None, None),
        Some(Drafting::Planned(body)) | Some(Drafting::Drafted(Drafted::Body(body, _))) => {
            (Some(body), None)
        }
        Some(Drafting::Drafted(Drafted::Undrafted(ending))) => (None, Some(ending)),
    };
    // Said twice, and only where a drafting dispatch was configured and
    // attempted: in the run's own record at the moment it happened, and on the
    // node's settlement, where a planner reading `results` is shown it without
    // opening the store. Without either, a bodyless change request cannot say
    // whether the drafter ran and failed or was never wired at all — and those
    // need different fixes.
    //
    // On the settlement whatever the publication went on to do, not only where
    // it succeeded: what the drafter did is true either way, and a reader
    // looking for it must not have to know which failure came first. The
    // publication's own reason leads there, because that is what settled the
    // node.
    let undrafted = undrafted.map(|ending| {
        let why = ending.why();
        let _ = tx.send(Message::BodyNotDrafted(Box::new(engine::UndraftedBody {
            node: node.id.clone(),
            ending,
        })));
        why
    });
    // Written **onto** the change request the session holds, under the node's
    // own title, before the publication adopts it: a body handed to `publish` is
    // written only where the publication opens the change request, which here
    // it never does. `true` is a description the host now carries. A write the
    // host refused leaves the description as the worker left it, and the
    // settlement says so beside the publication's own words, exactly as a
    // drafting failure is said — the body exists, and the reader is owed the
    // reason it is not on the change request.
    // A rework's title is the one decided above, written with the body — or on
    // its own over the description the host holds, where the op stated one and
    // nothing was drafted to write with it.
    let title = match &titled {
        Some(Titled::Changed { to, .. }) => Some(to.as_str()),
        _ => node.title.as_deref(),
    };
    let rewritten = match (&held, &body, &titled) {
        (Some(change), Some(body), _) => Some((change, body.as_str())),
        (Some(change), None, Some(Titled::Changed { .. })) => Some((change, change.body.as_str())),
        _ => None,
    };
    // The change request as this closeout last read or wrote it, which the Stack block
    // below is spliced into rather than read a third time: a publication adopting a change
    // request it did not open writes nothing onto its description.
    let mut known = held.clone();
    let (described, undescribed) = match rewritten {
        Some((change, written)) => {
            match crate::vcs::describe_change(token, title, written, &launch.boundary.term_scope) {
                Ok(after) => {
                    known = Some(after);
                    (body.is_some(), None)
                }
                Err(error) => {
                    let why = format!(
                        "the drafted description was not written onto {}: {error}",
                        change.url
                    );
                    eprintln!("onepipeline: node '{}': {why}", node.id);
                    (false, Some(why))
                }
            }
        }
        None => (false, None),
    };
    drop(fixing);
    if let (Some(titled), Some(change)) = (titled, &held) {
        report_title(node, titled, change, undescribed.as_deref(), tx);
    }
    // One aside beside a publication's own words, and **not** only an undrafted
    // body: a body that was not drafted, or one that was drafted and could not
    // be written onto the change request. Never both — the second needs a body
    // the first says there is none of.
    let body_aside = undrafted.or(undescribed);
    // Through the one composition, so every place a publication's own words and
    // this aside are put together agrees about the order and the punctuation —
    // including the failure paths below, which compose the same two values from
    // a different function.
    let with_aside = |detail: String| compose(&detail, body_aside.as_deref());
    // The residual: a publication this crate can say nothing more about than
    // that it failed. Every failure `onevcs` names a kind for goes through
    // `failed_publication` below instead, which is where the word and the routing
    // are decided together.
    let publication_failed = |detail: String| {
        Attempt::settled(Settlement {
            branch: branch.clone(),
            detail: Some(with_aside(detail)),
            ..Settlement::plain(
                &node.id,
                NodeStatus::Failed,
                Some(crate::vcs::Failure::RESIDUAL),
            )
        })
    };

    // Whether this node's temporary git pin is still temporary, asked at the one
    // moment it decides anything. A node with no reference block — every node that
    // is not fast-adoption, and every fast one whose dependencies land where it
    // does — has nothing to ask about and gets `None`, which is the publication
    // this crate has always made. The release reason wins over the plan's own
    // `draft`: a draft a release will lift holds the run, and one the plan asked
    // for holds nothing, so where both apply the node settles on the first.
    let awaiting = crate::release::awaiting(references);
    let draft = awaiting
        .as_ref()
        .map(|awaiting| awaiting.reason.clone())
        .or_else(|| node.draft.then(|| crate::release::held_reason(&node.id)));
    // No body where the session already holds the change request: the
    // description was written above, and a publication writes a body only where
    // it opens the change request.
    let opening_body = if held.is_some() {
        None
    } else {
        body.as_deref()
    };
    let publication = publish_rereading_the_merge_path(
        node,
        token,
        opening_body,
        draft.as_ref(),
        cancel,
        &launch.boundary.term_scope,
        launch.review_change.as_deref(),
    );
    // The Stack block, written by the engine itself onto every change request a
    // publication of a stacked node leaves — failed ones included, since the
    // change request outlives the attempt and a re-dispatch publishes onto it.
    if publication.answered.is_ok() && !clean_republication {
        if let Some(stack) = stack {
            write_stack_block(node, token, known, stack, &launch.boundary.term_scope);
        }
    }
    match publication.answered {
        Ok(published) => {
            // A publication that did not land is an ending of the publication,
            // not a refused request: `onevcs` draws that line itself, in
            // `PublishOutcome::Failed`, and this crate reads its line rather
            // than a second one. The reason is the sibling's own — what turned
            // the publication down, and what it said — and it is what the node
            // settles with, or what a re-dispatch carries back to the worker.
            if let onevcs::PublishOutcome::Failed {
                kind,
                reason,
                retained,
                ..
            } = &published.outcome
            {
                // The push reached the remote and the reads behind it are spent.
                // Settled here rather than routed with the four the tree was
                // rejected by: there is nothing about the tree to fix, and the
                // node says what it is — where the work is, what commit it is at,
                // and what stopped the read — instead of being asked for again.
                if crate::vcs::failure_of(*kind) == crate::vcs::Failure::Cancelled {
                    return cancelled_publication(
                        &node.id,
                        token,
                        branch.or_else(|| Some(published.branch.clone())),
                        reason,
                        body_aside.clone(),
                    );
                }
                if crate::vcs::failure_of(*kind) == crate::vcs::Failure::Unread {
                    return unread_merge_path(
                        &node.id,
                        token,
                        branch.or_else(|| Some(published.branch.clone())),
                        reason,
                        publication.reads,
                        body_aside.clone(),
                    );
                }
                // A change whose merge a read left armed and that did not land
                // in the reads after it routes exactly as its word always has —
                // a red check back to the worker, a bound spent as the
                // `checks-unsettled` it is — and says beside `onevcs`'s own
                // sentence that it was armed and how long it was read.
                let armed = publication
                    .armed
                    .as_ref()
                    .map(|change| armed_detail(change, publication.reads));
                let reason = match &armed {
                    Some(sentence) => format!("{reason}. {sentence}"),
                    None => reason.clone(),
                };
                let mut failed = failed_publication(
                    &node.id,
                    token,
                    branch.or_else(|| Some(published.branch.clone())),
                    *kind,
                    &reason,
                    retained.as_ref(),
                    body_aside.clone(),
                );
                if let Attempt::Preserving(preserved) = &mut failed {
                    preserved.armed = armed;
                }
                return failed;
            }
            let labels =
                engine::dispatch_labels(&paths.run, &node.id, None, node.persona.as_deref());
            let _ = tx.send(Message::Event(Box::new(crate::vcs::published_event(
                &published, &labels,
            ))));
            // What a `no-changes` compared against. It is the one outcome whose
            // word says nothing a reader can act on — a worker that wrote
            // nothing, a worker whose change was already on the base, and a base
            // that has since taken the work another way all settle identically,
            // and only the ref separates them. The base is the session's own,
            // because a node naming none took the identity's default and this
            // crate never saw it; a session whose record could not be read has
            // none, and the settlement then says what it always did rather than
            // naming a ref nothing established.
            let compared = match published.outcome {
                // Composed out of two of the sibling's own strings and stripped
                // of controls on the way, by the same rule every view applies to
                // a relayed value it renders — see `views::one_line`. A
                // settlement's detail is read back on one line, and this is where
                // this crate makes one out of somebody else's.
                onevcs::PublishOutcome::NothingToPublish => base.map(|base| {
                    crate::views::one_line(&format!(
                        "compared against {base}: {} carries nothing it does not",
                        published.branch
                    ))
                }),
                _ => None,
            };
            // A change the host is holding as a draft says why, on the line a
            // settlement is read back on. It leads whatever else the settlement
            // had to say for the reason a publication's own reason leads a
            // drafting failure: this is what the node settled as.
            let left_as_draft = matches!(published.outcome, onevcs::PublishOutcome::ChangeDraft(_));
            let drafted = left_as_draft
                .then(|| draft.as_ref().map(crate::release::drafted_detail))
                .flatten();
            // A green change kept as a draft for its user's review says so, and
            // how it is lifted, for the same reason: it is what the node settled as.
            let kept_for_review = matches!(
                published.outcome,
                onevcs::PublishOutcome::ChangeReviewDraft(_)
            )
            .then(|| review_draft_detail(token));
            // And a change request the session already held says what the
            // publication answered for it — the one sentence that tells such a
            // node from one that published afresh, since the outcome word is
            // deliberately the same.
            let finished = held.as_ref().map(|change| {
                finished_detail(change, worker_drafted, described, &published.outcome)
            });
            // What the draft lifecycle recorded on the session's stream that the
            // outcome word does not carry: a draft lifted before its checks ran,
            // and required checks that were skipped rather than passed.
            let lifted_early = crate::vcs::lifted_early_in(token).then(|| LIFTED_EARLY.to_owned());
            let skipped = skipped_detail(&crate::vcs::skipped_required_in(token));
            // A change whose merge an elapsed wait left armed and a later read
            // then saw land says so, and how many reads that took.
            let armed = publication
                .armed
                .as_ref()
                .map(|change| armed_detail(change, publication.reads));
            // A readjusted draft's change request moves onto its new base only after its
            // push, so the host never shows a diff the push has not made its own.
            let retarget = || {
                let readjusted = launch.readjusting.as_deref().map(|retarget| {
                    crate::readjust::retarget(retarget).map_err(|error| error.to_string())
                });
                let failed = readjusted
                    .as_ref()
                    .and_then(|answer| answer.as_ref().err())
                    .map(|why| {
                        format!("its change request was not moved onto its new base: {why}")
                    });
                (readjusted, failed)
            };
            // A tree-identical republication of a review draft has nothing for the
            // publication to push past the merge the restack made, so that merge head is
            // put on the origin onto the same change request, and its verdict is owed.
            if let (onevcs::PublishOutcome::NothingToPublish, Some(change), Some(repo)) = (
                &published.outcome,
                launch.review_change.as_deref(),
                node.repo.as_deref(),
            ) {
                let preserved = crate::vcs::preserve_branch(
                    repo,
                    &published.branch,
                    &launch.boundary.term_scope,
                );
                let preserved = match preserved {
                    Ok(preserved) => preserved,
                    // The merge head is not on the origin, so the draft was not brought up
                    // to date: the restack failed, and the draft stays owed one.
                    Err(why) => {
                        return publication_failed(format!(
                            "review draft {change} had nothing new to publish, and its merge \
                             head was not put on the origin: {why}"
                        ));
                    }
                };
                let (readjusted, retarget_failed) = retarget();
                let pushed = format!(
                    "review draft {change} was pushed at its merge head ({}); its check verdict \
                     is outstanding until the next trigger",
                    crate::vcs::preservation_word(preserved.outcome)
                );
                let detail: Vec<String> = [Some(pushed), retarget_failed]
                    .into_iter()
                    .flatten()
                    .collect();
                return Attempt::settled(Settlement {
                    detail: Some(with_aside(detail.join(". "))),
                    branch: branch.or_else(|| Some(published.branch.clone())),
                    change_url: Some(change.to_owned()),
                    outcome: Some(crate::vcs::REVIEW_DRAFTED_UNCHECKED.to_owned()),
                    landing: Some(crate::graph::Landing::Unlanded),
                    head: preserved.commit.as_deref().and_then(crate::vcs::usable),
                    readjusted,
                    ..Settlement::plain(&node.id, NodeStatus::Done, None)
                });
            }
            let (readjusted, retarget_failed) = retarget();
            let detail: Vec<String> = [
                retarget_failed,
                unchecked_detail(&published.outcome),
                armed,
                drafted,
                kept_for_review,
                finished,
                lifted_early,
                skipped,
                compared,
            ]
            .into_iter()
            .flatten()
            .collect();
            Attempt::settled(Settlement {
                // What the node settles on is its publication, exactly as
                // before; a drafting failure only ever adds words to it.
                detail: (!detail.is_empty())
                    .then(|| with_aside(detail.join(". ")))
                    .or_else(|| body_aside.clone()),
                // The branch the publication says carried the change, where a
                // dispatch reported none: they are the same branch, and the
                // sibling is the one that knows it.
                branch: branch.or_else(|| Some(published.branch.clone())),
                change_url: crate::vcs::change_url(&published.outcome),
                // Every ending has its own name. A branch whose base already
                // carries it settles `no-changes` rather than a bare
                // "published", which is what let a node whose worker wrote
                // nothing report as one that landed work.
                outcome: Some(crate::vcs::outcome_of(&published.outcome).to_owned()),
                // The node is done either way — publishing is the whole of what
                // the plan asked of it — so whether the change *landed* is
                // carried beside the status rather than folded into it. Taken
                // from what the publication answered and never from the policy
                // it ran under: an identity that asks the host to merge
                // immediately still has to be observed doing it.
                landing: crate::vcs::landing_of(&published.outcome),
                readjusted,
                // **Complete, and not `done`.** Every step ran and the branch is
                // published, so nothing here failed and nothing is left for this
                // run to ask a worker for; what is left is a release outside it.
                // Settled `done`, the node's dependents would start on work that
                // cannot land and the run would report finished with the git pin
                // it launched against sitting in an open change — which is the
                // one ending fast adoption must not have.
                // What a draft held for its releases still awaits, as data beside
                // the detail a person reads — on that settlement and no other.
                awaiting: match drafted_status(&published.outcome, draft.as_ref()) {
                    NodeStatus::CompleteDraft => awaiting
                        .map(|awaiting| awaiting.releases)
                        .unwrap_or_default(),
                    _ => Vec::new(),
                },
                ..Settlement::plain(
                    &node.id,
                    drafted_status(&published.outcome, draft.as_ref()),
                    None,
                )
            })
        }
        // llmlint: ignore[changed_behavior_has_e2e] this arm is `onevcs` refusing the
        // call outright, which no double can produce: the fake host answers a publish
        // request, and the one refusal this crate can provoke — a title the sibling
        // will not commit under — is caught before any dispatch runs, by
        // `a_title_the_sibling_will_not_commit_under_is_refused_before_any_dispatch`.
        // What the arm does with a drafting failure is not its own composition either:
        // it is the same `publication_failed` the outcome arm above takes, which
        // `a_publication_its_merge_path_refuses_settles_the_node_failed_by_name` drives
        // end to end beside an undrafted body.
        // The one refusal of the call itself that is a preserving ending: the
        // session opened with its base's merge in progress and the worker did
        // not conclude it, so `onevcs` refused before committing or pushing
        // anything. The branch is where the session found it, and the next
        // attempt is handed the same conflict to conclude — the publication
        // budget, and nothing else, is what bounds that.
        Err(crate::vcs::PublishRefused::MergeUnfinished(reason)) => match branch {
            Some(branch) => Attempt::Preserving(Box::new(Preserved {
                branch,
                outcome: crate::vcs::Preserving::SyncConflict,
                reason: engine::bounded(&crate::views::one_line(&reason)),
                evidence: crate::vcs::evidence_in(token),
                body_aside: body_aside.clone(),
                tip: crate::vcs::session_tip(token),
                handed: None,
                armed: None,
                armed_before: None,
            })),
            // llmlint: ignore[changed_behavior_has_e2e] a session that opened with a merge
            // in progress is one continuing an existing branch, and the dispatch that opened
            // it named that branch, so no invocation reaches a publication with a merge
            // unfinished and no branch in hand; it settles as the residual it would be.
            None => publication_failed(reason),
        },
        // The draft this republication names is another branch's by this host's record:
        // nothing was pushed, and the planner is told rather than the draft published
        // some other way.
        Err(crate::vcs::PublishRefused::NotThisDraft { change, reason }) => {
            let _ = tx.send(Message::Raise(Box::new(not_this_draft_surface(
                &node.id,
                change.as_str(),
                &reason,
            ))));
            publication_failed(format!(
                "the republication onto {change} was refused, and nothing was pushed: {reason}"
            ))
        }
        Err(crate::vcs::PublishRefused::Refused(error)) => publication_failed(error.to_string()),
    }
}

/// The planner's report of a republication refused because the draft it names carries
/// another branch than the node's.
fn not_this_draft_surface(node: &str, change: &str, reason: &str) -> crate::channel::Surface {
    crate::channel::Surface {
        domain: None,
        id: 0,
        kind: crate::channel::SurfaceKind::FINDING.into(),
        message: format!(
            "node '{node}' was to republish onto its review draft {change}, and this host's \
             newest record says that change request carries another branch, so nothing was \
             pushed and nothing was published in its place: {}. Say how the node goes on — \
             a `retry` naming the branch to continue, or a `settle`.",
            engine::bounded(&crate::views::one_line(reason))
        ),
        source: crate::channel::source::RECONCILER.into(),
        blocking: false,
        queued_at: crate::sys::now_millis(),
        abandoned: false,
        asker: None,
        workstream: Some(node.to_owned()),
        correlation: None,
        declined_ruling: None,
    }
}

/// The settlement of a node whose branch is level with its base, split on
/// whether this dispatch wrote a commit rather than on the ahead-count alone.
///
/// Three situations are zero commits ahead, and the ahead-count reads all three
/// as one. The node **declared** it expects no diff: the success `engine::NO_CHANGES`
/// is documented for, and the word it settles under. This dispatch **wrote a
/// commit** the branch carries and the base already has it: the second reading
/// of that same word — a publication whose base already carried the branch —
/// and a legitimate success, which is why the split is on the commit.
/// Split on the count alone, it would be reported as the third: the declaration
/// absent and the dispatch having committed nothing, which is a worker asked for
/// a change that produced none. That one settles `failed` under
/// [`engine::EMPTY_BRANCH`], naming the branch and what it was measured against,
/// so a manager decides — a retry carrying the declaration accepts it as the
/// deterministic success that declaration is, and an amended task sends it back
/// to produce a diff. Settled `done` under the no-change word, as it used to be,
/// the modelling error was invisible in every view.
///
/// The detail says what was compared, exactly as the `NothingToPublish` arm of
/// [`publish`] does for the same word: `no-changes` alone covers a worker that
/// wrote nothing and a branch measured against itself, and only the ref tells
/// them apart.
fn level_branch_settlement(
    node: &Node,
    level: &crate::vcs::LevelBranch,
    branch: Option<String>,
) -> Attempt {
    let branch = branch.unwrap_or_else(|| level.branch.clone());
    let compared = format!(
        "compared against {}: {branch} carries nothing it does not",
        level.base
    );
    let carried = level.wrote == crate::vcs::Wrote::ACommitTheBaseCarries;
    if node.expects_no_diff || carried {
        let detail = if carried {
            format!(
                "{compared}; the base already carries what this dispatch committed to it, so \
                 there was nothing to draft or publish"
            )
        } else {
            compared
        };
        return Attempt::settled(Settlement {
            branch: Some(branch),
            detail: Some(crate::views::one_line(&detail)),
            ..Settlement::plain(&node.id, NodeStatus::Done, Some(engine::NO_CHANGES))
        });
    }
    Attempt::settled(Settlement {
        branch: Some(branch.clone()),
        detail: Some(crate::views::one_line(&format!(
            "{compared}. This dispatch committed nothing to it and the node does not declare \
             `expects_no_diff`, so nothing was drafted or published. If no diff was ever \
             expected, retry the node with `expects_no_diff: true`, which settles it done \
             without a dispatch; otherwise amend its task and retry it to produce one"
        ))),
        ..Settlement::plain(&node.id, NodeStatus::Failed, Some(engine::EMPTY_BRANCH))
    })
}

/// The status a publication settles its node at.
///
/// Read off what the publication **answered** rather than off the reason that was
/// asked for, because the two can differ: a host that would not draft the change
/// is a change that can land, and reporting it as held back would leave a landable
/// pin reported as safe. The reason decides only *which* draft a drafted change
/// is: one a release will arrive to lift holds the run, and one the plan asked
/// to leave for a person holds nothing — nothing in the run will ever lift it,
/// so the node is `done` and its dependents proceed.
///
/// A green change kept as a draft for its user's review is `done`: its work is
/// finished and verified, and what is left is a person's review, which nothing in
/// the run waits for.
fn drafted_status(
    outcome: &onevcs::PublishOutcome,
    reason: Option<&onevcs::DraftReason>,
) -> NodeStatus {
    match (outcome, reason) {
        (
            onevcs::PublishOutcome::ChangeDraft(_),
            Some(onevcs::DraftReason::AwaitingRelease { .. }),
        ) => NodeStatus::CompleteDraft,
        (onevcs::PublishOutcome::ChangeDraft(_), _) => NodeStatus::Done,
        (onevcs::PublishOutcome::ChangeReviewDraft(_), _) => NodeStatus::Done,
        (onevcs::PublishOutcome::ChangeReviewDraftUnchecked(_), _) => NodeStatus::Done,
        (
            onevcs::PublishOutcome::Merged(_)
            | onevcs::PublishOutcome::ChangeOpen(_)
            | onevcs::PublishOutcome::Queued(_)
            | onevcs::PublishOutcome::NothingToPublish
            | onevcs::PublishOutcome::Failed { .. },
            _,
        ) => NodeStatus::Done,
    }
}

/// The review draft whose verdict the next trigger still owes.
fn unchecked_detail(outcome: &onevcs::PublishOutcome) -> Option<String> {
    let onevcs::PublishOutcome::ChangeReviewDraftUnchecked(url) = outcome else {
        return None;
    };
    Some(format!(
        "review draft {url} was pushed; its check verdict is outstanding until the next trigger"
    ))
}

/// The sentence a node settled `change-review-draft` carries: its checks are
/// green, the change request is kept as a draft for its user's review, and how
/// that user lifts it.
fn review_draft_detail(token: &onevcs::SessionToken) -> String {
    format!(
        "the required checks are green and the change request is kept as a draft for its \
         user's review: lift it on the host or with `onevcs change ready {}`",
        token.0
    )
}

/// The sentence a node carries when `onevcs` lifted its draft before any required
/// check had run on it, with nothing on its head still running, and said so.
const LIFTED_EARLY: &str = "the required checks did not start on the draft, so it was lifted \
                            before its checks were green";

/// The sentence naming the required checks that concluded **skipped** — accepted by
/// the host's merge path, and never passed — or nothing where none was.
fn skipped_detail(skipped: &[String]) -> Option<String> {
    let names: Vec<String> = skipped
        .iter()
        .map(|name| format!("`{}`", crate::views::one_line(name)))
        .collect();
    match names.as_slice() {
        [] => None,
        [one] => Some(format!(
            "the required check {one} concluded skipped: it did not run, so it is not counted \
             as passed"
        )),
        many => Some(format!(
            "the required checks {} concluded skipped: they did not run, so they are not \
             counted as passed",
            many.join(", ")
        )),
    }
}

/// What the closeout did to a change request the session already held, in the
/// one sentence a settlement carries about it.
///
/// Three facts and no more, each read off what happened rather than off what was
/// asked: who opened it — this session's worker, as a draft; an earlier
/// publication of this same branch that left it as one; or one that left it
/// open — whether the drafted description reached it, and what the publication
/// **answered** for a draft: lifted, lifted and merged, kept as a draft for its
/// user's review, or left as the draft the plan asked for. The closeout lifts
/// nothing itself — `onevcs`'s draft lifecycle decides — so the sentence says what
/// that decided rather than assuming a lift. Written once so `results` and
/// `status` read the same words.
fn finished_detail(
    change: &onevcs::SessionChange,
    worker_drafted: bool,
    described: bool,
    answered: &onevcs::PublishOutcome,
) -> String {
    let opened = match (change.draft, worker_drafted) {
        (true, true) => "the worker opened the change request as a draft",
        (true, false) => "an earlier publication of this branch left the change request as a draft",
        (false, _) => {
            "the change request was already open from an earlier publication of this branch"
        }
    };
    let description = if described {
        "the closeout wrote the drafted description onto it"
    } else {
        "the closeout left the description as the worker left it"
    };
    let lifted = match (change.draft, answered) {
        (false, _) => "",
        (true, onevcs::PublishOutcome::ChangeDraft(_)) => " and left it as a draft",
        (true, onevcs::PublishOutcome::ChangeReviewDraft(_)) => {
            ", and the publication kept it as a draft for its user's review"
        }
        (true, onevcs::PublishOutcome::ChangeReviewDraftUnchecked(_)) => {
            ", and the publication pushed into it without reading its checks"
        }
        (true, onevcs::PublishOutcome::Merged(_)) => {
            ", and the publication lifted it out of its draft and merged it"
        }
        (true, onevcs::PublishOutcome::ChangeOpen(_) | onevcs::PublishOutcome::Queued(_)) => {
            ", and the publication lifted it out of its draft"
        }
        (
            true,
            onevcs::PublishOutcome::NothingToPublish | onevcs::PublishOutcome::Failed { .. },
        ) => "",
    };
    format!("{opened}; {description}{lifted}")
}

/// One publication, and how many reads of the merge path it took to answer.
struct Published {
    /// What the last read answered, which is the publication the node settles on.
    answered: std::result::Result<onevcs::Publication, crate::vcs::PublishRefused>,
    /// How many reads were made, for the settlement a spent budget writes. One
    /// on every path but the re-read, which is every publication that answered
    /// the first time it was asked.
    reads: std::num::NonZeroU32,
    /// The change request a read left `checks-unsettled` with its merge
    /// **armed**, if one did, so the reads after it watched that change rather
    /// than the agent being sent back to it.
    armed: Option<onevcs::Url>,
}

/// The sentence a node carries when a read found its change's merge armed: which
/// change, that it was armed, and how many reads of the merge path the
/// publication took.
fn armed_detail(change: &onevcs::Url, reads: std::num::NonZeroU32) -> String {
    format!(
        "the wait for the checks of {change} elapsed with none of them red and its merge armed, \
         so the merge path was read {reads} time{} rather than the worker being sent back",
        if reads.get() == 1 { "" } else { "s" }
    )
}

/// Publish, and where the push reached the remote with the merge path unread,
/// **re-read that path** rather than sending the agent back to the tree.
///
/// The one publication failure whose fix is not more work: the push landed, and
/// re-dispatching the agent buys a fresh clone and a fresh gate to re-push what
/// the remote already carries.
///
/// The re-read is [`crate::vcs::publish`] on the **same session**, which for a
/// branch already on the remote is `onevcs`'s own guidance for this state and is a
/// read of the host rather than a second push. Nothing here asks a host anything
/// itself: a second route to a change request's state would be host knowledge
/// regrown in the composition layer.
///
/// A publication that ended `checks-unsettled` with its change's merge **armed**
/// is re-read the same way: nothing is red, the host lands the change once its
/// required checks pass, and publishing the same session again is `onevcs`'s own
/// guidance for watching it. A worker sent back to it would spend a dispatch on a
/// change that is on its way to landing.
///
/// Bounded by [`engine::merge_path_reads`]. Whatever a read answers is what the
/// node settles on, and the routing that follows is the one that word has always
/// had.
fn publish_rereading_the_merge_path(
    node: &Node,
    token: &onevcs::SessionToken,
    body: Option<&str>,
    draft: Option<&onevcs::DraftReason>,
    cancel: &crate::executor::CancellationToken,
    term_scope: &onevcs::TermScope,
    review_change: Option<&str>,
) -> Published {
    let publish = || {
        if let Some(change) = review_change.filter(|_| draft.is_none()) {
            return crate::vcs::republish(
                token,
                node.merge_policy,
                node.title.as_deref(),
                body,
                change,
                cancel,
                term_scope,
            );
        }
        crate::vcs::publish(
            token,
            node.merge_policy,
            node.title.as_deref(),
            body,
            draft,
            cancel,
            term_scope,
        )
    };
    let budget = engine::merge_path_reads();
    let mut backoff = engine::merge_path_backoff();
    let mut reads = std::num::NonZeroU32::MIN;
    let mut answered = publish();
    let mut armed = left_armed(&answered);
    while reads < budget
        && (still_unread(&answered) || left_armed(&answered).is_some())
        && waited(backoff, cancel)
    {
        backoff = engine::doubled(backoff);
        reads = reads.saturating_add(1);
        answered = publish();
        armed = left_armed(&answered).or(armed);
    }
    Published {
        answered,
        reads,
        armed,
    }
}

/// Wait out one backoff, answering `false` if the run was stopped instead.
///
/// In steps rather than one sleep because the backoff doubles to two minutes, and
/// a teardown held open that long by a poll of somebody else's API is the thing
/// the cancellation is for.
fn waited(backoff: std::time::Duration, cancel: &crate::executor::CancellationToken) -> bool {
    /// How often the wait looks up. Short enough that a stop is not felt as a
    /// pause, long enough that waiting out a two-minute backoff is not a spin.
    const STEP: std::time::Duration = std::time::Duration::from_millis(50);

    // On the journey's clock where a debug build runs on one, so a journey moves the clock
    // past the backoff rather than sitting it out.
    crate::timescale::scheduled("wait:merge-path", backoff);
    let until = crate::timescale::now() + backoff;
    loop {
        if cancel.is_cancelled() {
            return false;
        }
        let left = until.saturating_duration_since(crate::timescale::now());
        if left.is_zero() {
            return true;
        }
        std::thread::sleep(crate::timescale::slice(left.min(STEP)));
    }
}

/// Whether a publication ended with its push on the remote and the path behind it
/// unread — the one ending another read of the host could answer.
///
/// A publication `onevcs` **refused** is not one: the sibling draws the line
/// between a request it would not take and a publication that ran and did not
/// land, and a refusal is the first of those. Nothing about it says a push reached
/// anything, so re-reading it would ask the host about work that may never have
/// left this machine. It settles as the residual, exactly as it always did.
fn still_unread(
    answered: &std::result::Result<onevcs::Publication, crate::vcs::PublishRefused>,
) -> bool {
    let Ok(published) = answered else {
        return false;
    };
    matches!(
        &published.outcome,
        onevcs::PublishOutcome::Failed { kind, .. }
            if crate::vcs::failure_of(*kind) == crate::vcs::Failure::Unread
    )
}

/// The change a publication left `checks-unsettled` with its merge armed, if it
/// did — the wait elapsed with no required check red, and the host lands the
/// change once they pass. An unarmed `checks-unsettled` is not one: nothing is
/// carrying that change any further, so it routes as it always has.
fn left_armed(
    answered: &std::result::Result<onevcs::Publication, crate::vcs::PublishRefused>,
) -> Option<onevcs::Url> {
    match answered {
        Ok(onevcs::Publication {
            outcome:
                onevcs::PublishOutcome::Failed {
                    kind: onevcs::FailureKind::ChecksUnsettled,
                    armed: Some(armed),
                    ..
                },
            ..
        }) => Some(armed.change.clone()),
        _ => None,
    }
}

/// The settlement of a node whose publication its own cancellation stopped.
///
/// `cancelled`, the status every stopped dispatch settles under, and **not**
/// re-dispatched: the stop is the manager's decision about the node, and the
/// attempt after it is the `retry` they ask for or none. What a retry continues
/// is said beside it — the branch, which `onevcs` left on its remote, and the
/// commit it stands at — and `reason` is the sibling's own sentence naming what
/// the publication was waiting on when it stopped.
fn cancelled_publication(
    node: &str,
    token: &onevcs::SessionToken,
    branch: Option<String>,
    reason: &str,
    body_aside: Option<String>,
) -> Attempt {
    Attempt::settled(Settlement {
        branch,
        head: session_head(token),
        detail: Some(compose(&format!("onevcs: {reason}"), body_aside.as_deref())),
        ..Settlement::plain(node, NodeStatus::Cancelled, None)
    })
}

/// The commit a session's branch stands at, where its record says one.
///
/// What a settlement that leaves the branch for somebody else to continue names
/// beside it, so a `retry` knows where it starts from without asking the host.
fn session_head(token: &onevcs::SessionToken) -> Option<String> {
    match crate::vcs::session_tip(token) {
        crate::vcs::SessionTip::At(commit) => Some(commit.as_str().to_owned()),
        crate::vcs::SessionTip::Unmoved | crate::vcs::SessionTip::Unknown => None,
    }
}

/// The settlement of a node whose work reached the remote and whose merge path
/// the reads never answered.
///
/// **Not re-dispatched**: nothing rejected the tree, so asking a worker again
/// would republish what the origin already carries. `reason` is `onevcs`'s own
/// sentence, which names the branch, the commit, what stopped the read, and the
/// `publish-branch` that lands it once the host is back.
fn unread_merge_path(
    node: &str,
    token: &onevcs::SessionToken,
    branch: Option<String>,
    reason: &str,
    reads: std::num::NonZeroU32,
    body_aside: Option<String>,
) -> Attempt {
    let how_many = format!(
        "the merge path was read {reads} time{} and never answered",
        if reads.get() == 1 { "" } else { "s" }
    );
    Attempt::settled(Settlement {
        branch,
        head: crate::vcs::branch_head_in(token),
        detail: Some(compose(
            &format!("onevcs: {reason}. {how_many}"),
            body_aside.as_deref(),
        )),
        ..Settlement::plain(node, NodeStatus::Failed, Some(crate::vcs::Failure::UNREAD))
    })
}

/// How one attempt at a lifecycle node ended.
///
/// Two cases, and the split is the whole of the routing: a settlement is the
/// node's answer and the loop stops on it, and a publication that failed leaving
/// the work on its branch is an attempt rather than an answer. Cases rather than
/// a settlement a caller inspects afterwards, because everything a continuation
/// needs exists only on the second and would otherwise be `Option`s on every
/// settlement this crate makes.
enum Attempt {
    Settled(Box<Settlement>),
    Preserving(Box<Preserved>),
    /// The identity admitted no session, before any step ran.
    Exhausted(Box<engine::WorkspaceRefusal>),
}

impl Attempt {
    /// One settled attempt, boxed as the other case is: a settlement is much the
    /// larger of the two, and an enum carrying it inline would move that whole
    /// value through every return between here and the loop.
    fn settled(settlement: Settlement) -> Self {
        Self::Settled(Box::new(settlement))
    }
}

/// A publication that failed and handed its branch back.
///
/// What the *next* attempt is dispatched with, and what the settlement says if
/// there is no next attempt — the same four values serve both, because a budget
/// that runs out has to report exactly the failure it stopped re-dispatching.
struct Preserved {
    branch: String,
    outcome: crate::vcs::Preserving,
    /// Already bounded and folded onto one line, because it reaches a reader
    /// through an envelope payload and a settlement detail, both of which are
    /// read back a line at a time.
    reason: String,
    evidence: Vec<crate::vcs::Evidence>,
    /// What this attempt has to say about the change request's body beside the
    /// publication's own words — that none was drafted, or that one was and the
    /// host refused to write it — carried so that the settlement a spent budget
    /// writes says it exactly as one that settled straight away does.
    body_aside: Option<String>,
    /// Where the session left this branch, which is the tip that was published.
    ///
    /// Read off `onevcs`'s own record of the session — the library that made the
    /// commit is the one that knows what it is at — so comparing two attempts is
    /// comparing two of its answers rather than a second account of a branch
    /// grown here. Three cases rather than an absent commit, because
    /// [`SessionTip::Unmoved`] is evidence the branch did not move and
    /// [`SessionTip::Unknown`] is the absence of evidence either way.
    ///
    /// [`SessionTip::Unmoved`]: crate::vcs::SessionTip::Unmoved
    /// [`SessionTip::Unknown`]: crate::vcs::SessionTip::Unknown
    tip: crate::vcs::SessionTip,
    /// The merge this attempt's session opened with, when it opened with one and
    /// the attempt's dispatch was handed it to conclude.
    handed: Option<onevcs::OpenConflict>,
    /// What this attempt's own publication says of a change whose merge a read
    /// left armed — [`armed_detail`]'s sentence — when one did. It is already part
    /// of `reason`; this is the copy a later attempt carries.
    armed: Option<String>,
    /// The latest **earlier** attempt's armed sentence, numbered, when this attempt
    /// itself armed nothing — filled by the retry loop, which is what knows the
    /// attempts before this one — so a settlement written on this attempt still
    /// says the change had been armed and how many reads that took.
    armed_before: Option<String>,
}

/// The dispatches of one node that were handed its branch's conflict with the
/// base, carried across every attempt of the publication-retry loop.
#[derive(Debug, Clone, Default)]
struct Conflicted {
    dispatches: u32,
    /// The finding names this one's paths: the base may have moved between
    /// attempts, so an earlier dispatch's conflict can be stale.
    last: Option<onevcs::OpenConflict>,
}

impl Conflicted {
    fn read(&mut self, preserved: &Preserved) {
        if let Some(conflict) = &preserved.handed {
            self.dispatches = self.dispatches.saturating_add(1);
            self.last = Some(conflict.clone());
        }
    }

    // llmlint: ignore[changed_behavior_has_e2e] both answers that raise or withhold the
    // finding after a spent budget are driven end to end — raised by
    // `a_conflict_the_worker_never_concludes_spends_the_budget_and_then_asks`, withheld by
    // `a_publication_conflict_is_redispatched_into_the_merge_and_concluded`; a conflicted
    // dispatch whose *last* refusal is another word needs a merge path that refuses only
    // after a conclusion, and is held by `a_spent_budget_asks_only_about_a_conflict_still_standing`.
    /// The decision to put to the supervisor once the budget is spent on a
    /// conflict the node's dispatches were handed and did not conclude: the
    /// attempt that stopped the loop ended `sync-conflict`, and at least one of
    /// the node's dispatches was dispatched into the merge. `None` otherwise — a
    /// node whose last refusal is about something else is settled under that
    /// word and asks nothing new.
    fn unconverged(&self, node: &Node, preserved: &Preserved) -> Option<engine::SessionConflict> {
        if preserved.outcome != crate::vcs::Preserving::SyncConflict {
            return None;
        }
        let last = self.last.as_ref()?;
        Some(engine::SessionConflict {
            node: crate::graph::NodeRef::of(node)?,
            dispatched: self.dispatches,
            branch: preserved.branch.clone(),
            paths: last.paths.clone(),
            because: preserved.reason.clone(),
        })
    }
}

/// Where a preserved branch stands on its remote, as far as this node's
/// publications say.
///
/// Apart from the loop's `published`, which is where each attempt *left* the
/// branch: a push the merge path refused, or a base that would not sync, never
/// reached the remote, so the commit such an attempt left is not the one the
/// remote holds. Telling the next worker it was would send its repair on top of
/// a commit the remote does not carry, and its push would be refused
/// `non-fast-forward` exactly as an amended one is.
#[derive(Debug, Clone, PartialEq, Eq)]
enum OnRemote {
    /// A publication pushed the branch and it stands at this commit.
    At(String),
    /// A publication pushed the branch, and nothing says at which commit.
    Unknown,
    /// No publication of this node is known to have pushed the branch.
    Never,
}

impl OnRemote {
    /// Where the branch stands once an attempt ended `outcome`, the branch
    /// then standing at `published`.
    fn after(self, outcome: crate::vcs::Preserving, published: Option<&str>) -> Self {
        match outcome {
            // The host's checks were read, so the push that opened them landed.
            crate::vcs::Preserving::ChecksFailed | crate::vcs::Preserving::ChecksUnsettled => {
                published.map_or(Self::Unknown, |commit| Self::At(commit.to_owned()))
            }
            // Refused before anything reached the remote, which still holds
            // whatever an earlier attempt pushed.
            //
            // `push-rejected` is driven by
            // `a_redispatch_after_a_refused_push_is_told_the_commit_the_remote_still_holds`,
            // and `sync-conflict` by
            // `a_publication_conflict_is_redispatched_into_the_merge_and_concluded`, whose
            // re-dispatch is handed the diagnosis beside the conflict it opens with.
            crate::vcs::Preserving::PushRejected | crate::vcs::Preserving::SyncConflict => self,
        }
    }
}

/// Settle or continue one failed publication.
///
/// Preserving is **two** conditions and not one. The failure has to be a kind a
/// further attempt could answer — [`crate::vcs::failure_of`] decides that — and
/// the branch has to still exist outside the session, which is `onevcs`'s
/// [`Retention`](onevcs::Retention) answer: a session's clone is disposable, so a
/// branch the execution checkout refused went with it and there is nothing left
/// to continue. Sending a node back to work on a branch nobody kept would cut a
/// fresh one from the base and republish an empty tree, reporting a recovery that
/// recovered nothing.
#[allow(
    clippy::too_many_arguments,
    reason = "the failure's own five values — which kind, what it said, what became of the \
              branch, which branch, and which node — plus the session the evidence is read \
              off and the drafting ending the settlement carries either way. Bundling them \
              would name a struct whose only constructor is this call site"
)]
fn failed_publication(
    node: &str,
    token: &onevcs::SessionToken,
    branch: Option<String>,
    kind: onevcs::FailureKind,
    reason: &str,
    retained: Option<&onevcs::Retention>,
    body_aside: Option<String>,
) -> Attempt {
    let failure = crate::vcs::failure_of(kind);
    let handed_back = matches!(retained, Some(onevcs::Retention::HandedBack(_)));
    let settled = || {
        Attempt::settled(Settlement {
            branch: branch.clone(),
            detail: Some(compose(&format!("onevcs: {reason}"), body_aside.as_deref())),
            ..Settlement::plain(node, NodeStatus::Failed, Some(failure.outcome()))
        })
    };
    match (failure, handed_back, branch.clone()) {
        (crate::vcs::Failure::Preserving(outcome), true, Some(branch)) => {
            Attempt::Preserving(Box::new(Preserved {
                branch,
                outcome,
                reason: engine::bounded(&crate::views::one_line(reason)),
                evidence: crate::vcs::evidence_in(token),
                body_aside,
                tip: crate::vcs::session_tip(token),
                // Filled by `attempt_once`, which is what knows what its
                // dispatch was handed.
                handed: None,
                // Filled by `publish` and the retry loop respectively.
                armed: None,
                armed_before: None,
            }))
        }
        // The host refused, not the work: no edit to the tree installs the tool
        // the hook wants, so a further attempt on the branch is spent for nothing.
        // Settled once, whatever the budget has left, with the head beside the
        // branch so a `retry` after the install has somewhere to continue from.
        (crate::vcs::Failure::HostPrerequisite, _, _) => Attempt::settled(Settlement {
            branch: branch.clone(),
            head: session_head(token),
            detail: Some(compose(&format!("onevcs: {reason}"), body_aside.as_deref())),
            ..Settlement::plain(node, NodeStatus::Failed, Some(failure.outcome()))
        }),
        // llmlint: ignore-block[changed_behavior_has_e2e] this arm covers two cases and
        // only one of them is new. The **terminal** one — a failure no further attempt can
        // answer — is driven end to end by
        // `a_publication_onevcs_refuses_outright_settles_the_residual_and_is_not_retried`,
        // which asserts the residual word and that the node was dispatched exactly once. It
        // reaches the arm through a hosted identity this build has no `RemoteHost` for,
        // because a repository's own verification no longer produces a terminal kind at all:
        // `onevcs` 0.11.0 runs no gate, and the merge path refusing a push is `push-rejected`,
        // which is preserving. The other case is a preserving failure whose branch the
        // execution checkout refused: `onevcs` hands a branch back on every failure it can and
        // reports `Refused` only when that copy itself failed — a checkout that could not be
        // written to — which no double here injects and which the hook script deliberately
        // keeps out of the repository. Reaching it would mean breaking the checkout
        // mid-publication, which proves the fixture rather than this arm, and what it does is
        // exactly what the terminal case does.
        _ => settled(),
        // llmlint: ignore-end[changed_behavior_has_e2e]
    }
}

/// A publication's own words and what is to be said about the body, in that
/// order.
///
/// Written once because three settlements compose the pair, and three spellings
/// of it would come to disagree about the order or the punctuation.
fn compose(detail: &str, body_aside: Option<&str>) -> String {
    match body_aside {
        Some(why) => format!("{detail}. {why}"),
        None => detail.to_owned(),
    }
}

/// The commit an attempt republished, where the attempt before it published one
/// and this one left the branch at the same place.
///
/// Named for the **tip** and not for the tree, because that is what is compared:
/// two commits carrying identical trees are two commits, and this answers `None`
/// for them, which is the safe direction. `None` too where nothing is known — a
/// record that could not be read is not evidence that a branch did not move, and
/// the attempt is spent exactly as it was before any of this existed.
fn republished(published: Option<&str>, tip: &crate::vcs::SessionTip) -> Option<String> {
    let published = published?;
    match tip {
        // The same commit, named twice.
        crate::vcs::SessionTip::At(commit) => {
            (commit.as_str() == published).then(|| published.to_owned())
        }
        // A session that committed nothing left the branch at what the attempt
        // before it published.
        crate::vcs::SessionTip::Unmoved => Some(published.to_owned()),
        crate::vcs::SessionTip::Unknown => None,
    }
}

/// The settlement of a node whose attempt republished the commit its previous
/// attempt published — the branch did not move, so its tree did not either.
///
/// **The residual and not the failure's own word.** Each of the four preserving
/// words says something about the branch, and the branch is not what refused
/// this; [`Failure::Terminal`] is the ending whose meaning covers it. The attempt
/// is handed back rather than spent, and the settlement says how much is left.
///
/// [`Failure::Terminal`]: crate::vcs::Failure::Terminal
fn republished_the_same_commit(
    node: &str,
    preserved: &Preserved,
    endings: &[crate::vcs::Preserving],
    head: &str,
    attempt: std::num::NonZeroU32,
) -> Settlement {
    let attempts = engine::publication_attempts();
    // The attempt this settles on is given back, so what it cost the budget is
    // every attempt *before* it.
    let unspent = attempts
        .get()
        .saturating_sub(attempt.get().saturating_sub(1));
    let roll_up = format!(
        "{count} publication attempt{plural} on {branch} published the same commit, {head}, \
         and ended {endings}: the refusal is not about the branch, so no further attempt on \
         it could answer differently. {unspent} of {attempts} publication attempts are \
         unspent",
        count = endings.len(),
        plural = if endings.len() == 1 { "" } else { "s" },
        branch = preserved.branch,
        endings = endings
            .iter()
            .map(|ending| ending.outcome())
            .collect::<Vec<_>>()
            .join(", "),
    );
    Settlement {
        branch: Some(preserved.branch.clone()),
        head: Some(head.to_owned()),
        detail: Some(compose(
            &format!("onevcs: {}. {roll_up}", reason_with_arm(preserved)),
            preserved.body_aside.as_deref(),
        )),
        ..Settlement::plain(
            node,
            NodeStatus::Failed,
            Some(crate::vcs::Failure::RESIDUAL),
        )
    }
}

/// The last attempt's reason, followed by what an earlier attempt said of an
/// armed merge where this one armed nothing.
fn reason_with_arm(preserved: &Preserved) -> String {
    match &preserved.armed_before {
        Some(before) => format!("{}. {before}", preserved.reason),
        None => preserved.reason.clone(),
    }
}

/// The settlement of a node that will not be dispatched again — because its
/// publication budget is spent, or because the run is being cancelled before it
/// could be. Both endings settle as the publication failure, so both are written
/// here.
///
/// The **last** failure's word, because that is the one standing in the way, over
/// a roll-up of every attempt: without it a reader sees one failure and cannot
/// tell it from a node that failed once — which is the difference between "fix
/// this check" and "this check is never going to pass".
fn stopped_retrying(
    node: &str,
    preserved: &Preserved,
    endings: &[crate::vcs::Preserving],
) -> Settlement {
    let each: Vec<String> = endings
        .iter()
        .enumerate()
        .map(|(index, ending)| format!("{} {}", index + 1, ending.outcome()))
        .collect();
    let roll_up = format!(
        "{} publication attempt{} on {}: {}",
        endings.len(),
        if endings.len() == 1 { "" } else { "s" },
        preserved.branch,
        each.join(", ")
    );
    Settlement {
        branch: Some(preserved.branch.clone()),
        detail: Some(compose(
            &format!("onevcs: {}. {roll_up}", reason_with_arm(preserved)),
            preserved.body_aside.as_deref(),
        )),
        // **No step** is recorded as completed, and that is the same rule the
        // re-dispatch was made under seen from the other end. The branch carries
        // a tree the merge path rejected, so a `retry` that skipped the steps it
        // already holds would publish that tree again unaltered and meet the same
        // refusal — the ending this whole loop exists to avoid, reached by hand
        // instead of automatically.
        ..Settlement::plain(node, NodeStatus::Failed, Some(preserved.outcome.outcome()))
    }
}

/// The node the next attempt is dispatched as.
///
/// Three changes and no others, made to the node **as it was launched** rather
/// than to the attempt before. It is **pinned to the preserved branch**, so the
/// session `onevcs` opens continues that branch from its own tip rather than
/// cutting a second one beside committed work. It records **no step as
/// completed**, so every step runs again — against the tree that was rejected,
/// which is the tree that has to change; a continuation that skipped the steps
/// the branch already carries would republish it unaltered and meet the same
/// refusal, which is the one failure this must not have. And it carries the
/// **diagnosis** as its node context, so the worker meets the failure rather than
/// having to go and find it.
///
/// The planner's own note **survives** it, above the diagnosis: this attempt is
/// the engine's continuation of the dispatch that note was composed into, not a
/// dispatch anybody asked for, so a ruling the first attempt was given is not
/// spent by a retry nobody issued. It is the launched node's context that is
/// kept, because the attempt before carried the diagnosis of the one before it,
/// and each diagnosis already names every ending so far.
fn continued(
    launched: &Node,
    preserved: &Preserved,
    on_remote: &OnRemote,
    attempt: std::num::NonZeroU32,
    attempts: std::num::NonZeroU32,
    endings: &[crate::vcs::Preserving],
) -> Node {
    let diagnosis = diagnosis(preserved, on_remote, attempt, attempts, endings);
    let context = match launched.context.as_deref().map(str::trim) {
        Some(note) if !note.is_empty() => format!("{note}\n\n{diagnosis}"),
        _ => diagnosis,
    };
    Node {
        branch: Some(preserved.branch.clone()),
        resume: None,
        context: Some(context),
        ..launched.clone()
    }
}

/// What the next attempt is told about the one before it.
///
/// The failure's own reason and a pointer to every artifact its publication
/// recorded — the check's log, the push's output, the conflict's hunks — by id,
/// because the artifact is somebody else's megabytes and what a worker needs is
/// the fetch that gets it. Named as *observed state* by the section it is
/// rendered into, so a worker cannot read a failure report as a new bar to clear.
///
/// And where the branch stands on its remote, with the one rule that follows from
/// it: the repair is new commits on top. A worker once fixed both refusals it was
/// handed by amending the two commits already pushed, and the publishing push was
/// refused `non-fast-forward` with the correct tree stranded on the host.
fn diagnosis(
    preserved: &Preserved,
    on_remote: &OnRemote,
    attempt: std::num::NonZeroU32,
    attempts: std::num::NonZeroU32,
    endings: &[crate::vcs::Preserving],
) -> String {
    let mut note = format!(
        "The previous attempt's publication failed and its branch was preserved. This is \
         attempt {attempt} of {attempts}, and it continues that same branch — {branch} — so \
         the tree that was rejected is the tree this dispatch starts from. Change what the \
         failure below is about; republishing it unaltered meets the same refusal.\n\n\
         The publication ended `{ending}`, and `onevcs` said:\n\n{reason}\n",
        branch = preserved.branch,
        ending = preserved.outcome.outcome(),
        reason = preserved.reason,
    );
    if endings.len() > 1 {
        let each: Vec<&str> = endings.iter().map(|ending| ending.outcome()).collect();
        note.push_str(&format!(
            "\nEvery attempt so far ended: {}.\n",
            each.join(", ")
        ));
    }
    let (standing, onto) = match on_remote {
        OnRemote::At(commit) => (
            format!("This branch is published on its remote at `{commit}`."),
            format!("`{commit}`"),
        ),
        // llmlint: ignore-block[changed_behavior_has_e2e] a pushed branch whose commit is
        // unknown is a session stream this crate could not read, and no journey reaches it
        // with a worker left to tell: the one way a run breaks a stream — a repository hook,
        // as `a_session_stream_that_cannot_be_read_is_reported_and_does_not_fail_the_node`
        // does — also refuses the next `session open`, so the re-dispatch this sentence is
        // composed for never reaches a worker. The unit test beside `diagnosis` holds it.
        OnRemote::Unknown => (
            "This branch was published to its remote, but the commit it stands at there is \
             not known."
                .to_owned(),
            "whatever commit the remote holds".to_owned(),
        ),
        // llmlint: ignore-end[changed_behavior_has_e2e]
        OnRemote::Never => (
            "No attempt so far is known to have published this branch to its remote, so no \
             commit of it is known to be there."
                .to_owned(),
            "whatever commit of it the remote may already hold".to_owned(),
        ),
    };
    note.push_str(&format!(
        "\n{standing} The repair goes on as new commits on top of {onto} — never as an \
         amend, a rebase, a squash or a force-push of commits already on the remote, which \
         the publishing push refuses as non-fast-forward.\n"
    ));
    if !preserved.evidence.is_empty() {
        note.push_str(
            "\nThe publication recorded this evidence, each fetched with \
             `onevcs artifact cat ID`:\n",
        );
        for evidence in &preserved.evidence {
            note.push_str(&format!("- {} — {}\n", evidence.kind.0, evidence.id.0));
        }
    }
    note
}

/// The task a drafting dispatch is given, ahead of the node's own — or, drafted
/// out of band, ahead of what the branch says about itself.
///
/// Byte for byte what it has always been. The consumer host used to read it, and
/// each of the literals below, out of this binary to hold an out-of-band drafter of
/// its own to the same prompt; `onepipeline publish-branch` and `repo-recover` are
/// that drafter now, composing it in [`out_of_band_drafting_task`], so nothing
/// reads it from outside. Each stays a constant on a line of its own because
/// `tests/contract.rs` holds them to entry 69 of `docs/contract-divergences.md`.
const DRAFTING_TASK: &str = "Read this branch's diff and write the change request's body, \
     following the repository's own template. The task this branch delivered:";

/// The heading under which a drafting dispatch is shown the change request its
/// session already holds. Only there: a session holding none gets no section.
const CHANGE_REQUEST_HEADING: &str = "## Change request";

/// The line under that heading saying whether the worker is holding the change
/// request as a draft, followed by `yes` or `no`.
const HELD_AS_DRAFT_LINE: &str = "Held as a draft by the worker:";

/// The heading under which the change request's description is shown to the
/// drafter as the worker left it, verbatim — or [`NO_DESCRIPTION`].
const DESCRIPTION_HEADING: &str = "### Description as the worker left it";

const NO_DESCRIPTION: &str = "(the worker left no description)";

/// The heading every drafting dispatch is told how to read the worker's
/// transcript under: the verb, with this run's and this node's ids substituted,
/// and the two environment variables that verb reads.
const WORKER_TRANSCRIPT_HEADING: &str = "## Worker transcript";

/// What a lifecycle node's publication drafts.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Closeout<'a> {
    /// A first publication, or a republication whose content changed: drafted
    /// as every publication is.
    Drafted,
    /// A rework's: drafted, and its title held against the change's net diff.
    Reworked(&'a Reworking),
    /// A restack whose merge needed no agent: the content did not change, so it is
    /// published as it stands, its body and its title untouched.
    Untouched,
}

/// What a rework's publication knows of the rework it publishes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Reworking {
    /// Whether the op stated the title, which then outranks the drafter's.
    pub(crate) title_stated: bool,
    /// The `## Rework` section its worker and drafter are composed with, after the node's
    /// own task; `None` for a draft its launch reworks in place, which no op asked of.
    pub(crate) section: Option<String>,
}

/// What a rework's drafting dispatch is shown beside the task.
struct ReworkDrafting {
    /// The `## Rework` section its worker was composed with, shown after the task.
    rework: Option<String>,
    /// The title the change request carries now.
    title: String,
    /// The branch the change is drafted against.
    base: String,
    /// The change's patch against that base, or why it could not be read.
    net_diff: std::result::Result<String, String>,
}

// Named once, because a drafter is told to answer under the last of them and a
// journey reads each section back by its heading.
const CURRENT_TITLE_HEADING: &str = "## Current title";
const NET_DIFF_HEADING: &str = "## Net diff";
const TITLE_CHECK_HEADING: &str = "## Title check";

/// A branch's net diff against its base, as a task section says it: the capped patch in a
/// fenced `diff` block, `standing` saying when it was read, or why it carries none or could not
/// be read. The one wording a rework's drafting and a redone draft's `## Task change` share.
fn net_diff_said(
    base: &str,
    net_diff: &std::result::Result<String, String>,
    standing: &str,
) -> String {
    match net_diff {
        // llmlint: ignore[changed_behavior_has_e2e] a branch level with its base is
        // settled by `publish` before any drafting is composed, so a rework reaches here
        // with an empty patch only where its worktree changes cancel out uncommitted —
        // said rather than shown as an empty fence. `a_net_diff_is_the_whole_change_
        // against_its_base_and_leaves_the_index_alone` holds what the patch is.
        Ok(patch) if patch.trim().is_empty() => {
            "The branch carries no change against its base.".to_owned()
        }
        Ok(patch) => format!(
            "The patch this change makes against its base `{base}`, {standing}:\n\n```diff\n{}\n```",
            patch.trim_end()
        ),
        // llmlint: ignore[changed_behavior_has_e2e] a worktree git cannot diff is a
        // session `onevcs` handed over broken; `a_net_diff_is_the_whole_change_against_
        // its_base_and_leaves_the_index_alone` holds the refusal it is said from.
        Err(why) => format!("The net diff could not be read: {why}"),
    }
}

impl ReworkDrafting {
    /// The sections a rework's drafting task ends with: the current title, the
    /// net diff, and the `title_check` it is asked to answer.
    fn section(&self) -> String {
        let diff = net_diff_said(
            &self.base,
            &self.net_diff,
            "as the branch stands after this rework",
        );
        format!(
            "{CURRENT_TITLE_HEADING}\n\n{title}\n\n{NET_DIFF_HEADING}\n\n{diff}\n\n\
             {TITLE_CHECK_HEADING}\n\nThis change request was reworked, so its title may no \
             longer say what it does. Beside `body`, answer `title_check`: \
             `{{\"verdict\": \"keeps\"}}` when the current title above still describes the net \
             diff, or `{{\"verdict\": \"replaced\", \"title\": \"<subject>\"}}` with a Conventional \
             Commit subject of at most {limit} characters when it does not.",
            title = self.title,
            limit = onevcs::provenance::SUBJECT_LIMIT,
        )
    }
}

/// What a publication's closeout had to write as the change request's body.
enum Drafting {
    /// The plan's own.
    Planned(String),
    /// What the drafting dispatch ended with.
    Drafted(Drafted),
}

/// The title a rework's change request is left with.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Titled {
    /// The one it carries, which the drafter's `keeps` verified.
    Kept,
    /// A new one, and who decided it.
    Changed {
        to: String,
        by: crate::payload::RetitledBy,
    },
    /// The one it carries, which nothing verified, and why.
    Unverified(String),
}

/// What a body drafter's `title_check` said, read and held to the title rule.
#[derive(Debug, Clone, PartialEq, Eq)]
enum TitleCheck {
    /// The current title still describes the net change.
    Keeps,
    /// It does not, and this subject does.
    Replaced(String),
}

/// A drafter's `title_check` as the wire carries it: a verdict, and the subject a
/// `replaced` names — closed, so a field this build does not read, or a `keeps`
/// naming a title, is refused rather than passed over.
#[derive(Debug, serde::Deserialize)]
#[serde(tag = "verdict", rename_all = "lowercase", deny_unknown_fields)]
enum TitleCheckWire {
    /// The current title still describes the net change.
    Keeps {},
    /// It does not, and this subject does.
    Replaced {
        /// The subject, held to the title rule where it is read.
        title: String,
    },
}

/// Read a drafter's `title_check` through [`TitleCheckWire`], or say what is wrong
/// with it — a verdict neither of the two named as such, anything else in the
/// deserializer's own words, and a `replaced` subject the title rule refuses.
fn title_check_of(check: Option<&serde_json::Value>) -> std::result::Result<TitleCheck, String> {
    let Some(check) = check else {
        return Err("the drafter's answer carried no `title_check`".to_owned());
    };
    let read = serde_json::from_value::<TitleCheckWire>(check.clone()).map_err(|error| {
        match check.get("verdict").and_then(serde_json::Value::as_str) {
            Some(verdict) if !matches!(verdict, "keeps" | "replaced") => format!(
                "the drafter's `title_check` verdict {verdict:?} is neither `keeps` nor \
                 `replaced`"
            ),
            // llmlint: ignore[changed_behavior_has_e2e] a `title_check` the wire type refuses
            // for its shape rather than its verdict — an extra field, a `keeps` naming a
            // title, a `replaced` naming none — is held by `the_title_check_and_the_net_diff_
            // cap_are_entry_121s`; the journey drives the verdict and the subject a drafter
            // answers wrongly, which settle the same way through this function.
            _ => format!("the drafter's `title_check` is not one this build reads: {error}"),
        }
    })?;
    match read {
        TitleCheckWire::Keeps {} => Ok(TitleCheck::Keeps),
        TitleCheckWire::Replaced { title } => crate::graph::validate_subject(&title)
            .map(|()| TitleCheck::Replaced(title.trim().to_owned()))
            .map_err(|why| {
                format!(
                    "the drafter's `title_check` replaced the title with {title:?}, which the \
                     title rule refuses: {why}"
                )
            }),
    }
}

/// The title a rework's change request is left with: the op's where it stated
/// one; else the drafter's valid `replaced` subject; else the one it carries —
/// verified by a `keeps`, and unverified wherever the drafting was unavailable
/// or its answer carried no valid `title_check`.
fn rework_title(node: &Node, rework: &Reworking, drafting: Option<&Drafting>) -> Titled {
    if rework.title_stated {
        if let Some(title) = &node.title {
            return Titled::Changed {
                to: title.clone(),
                by: crate::payload::RetitledBy::Op,
            };
        }
    }
    match drafting {
        None => Titled::Unverified("no body drafter is configured".to_owned()),
        Some(Drafting::Planned(_)) => Titled::Unverified(
            "the plan states the body, so no drafter read the net change".to_owned(),
        ),
        Some(Drafting::Drafted(Drafted::Undrafted(ending))) => Titled::Unverified(ending.why()),
        Some(Drafting::Drafted(Drafted::Body(_, check))) => match title_check_of(check.as_ref()) {
            Ok(TitleCheck::Keeps) => Titled::Kept,
            Ok(TitleCheck::Replaced(to)) => Titled::Changed {
                to,
                by: crate::payload::RetitledBy::Drafter,
            },
            Err(why) => Titled::Unverified(why),
        },
    }
}

/// Hand what became of a rework's title to the loop: a retitle where the host
/// took a new one, and an unverified title where nothing checked the one it kept
/// — or where the host refused the new one, which leaves the old one standing
/// with nothing saying it still describes the change. A new title that is the
/// one the change request already carries changed nothing, and records nothing.
fn report_title(
    node: &Node,
    titled: Titled,
    held: &onevcs::SessionChange,
    refused: Option<&str>,
    tx: &Sender<Message>,
) {
    let titled = match (titled, refused) {
        (Titled::Changed { to, .. }, Some(why)) if to != held.title => {
            Titled::Unverified(format!("the host did not take the title {to:?}: {why}"))
        }
        (titled, _) => titled,
    };
    match titled {
        Titled::Changed { to, by } if to != held.title => {
            let _ = tx.send(Message::ChangeRetitled(Box::new(
                crate::payload::ChangeRetitled {
                    node: node.id.clone(),
                    from: held.title.clone(),
                    to,
                    by,
                },
            )));
        }
        Titled::Changed { .. } | Titled::Kept => {}
        Titled::Unverified(reason) => {
            let _ = tx.send(Message::TitleUnverified(Box::new(
                engine::UnverifiedTitle {
                    unverified: crate::payload::TitleUnverified {
                        node: node.id.clone(),
                        title: held.title.clone(),
                        reason: engine::bounded(&crate::views::one_line(&reason)),
                    },
                    change_url: held.url.clone(),
                },
            )));
        }
    }
}

/// The whole task one drafting dispatch is given.
///
/// One composition, in a fixed order, every heading a `##` so it sits beside the
/// headings the rendered task already carries: the opening sentence, the node's
/// task as every drafting dispatch already gets it, the change request the
/// session holds — only where it holds one — and how to read the worker's
/// transcript. The last is always there, because what evidence the worker
/// produced, and when, is the worker's to decide and the drafter's to find: a
/// demonstration change request it opened, a comment a bot posted, a check it
/// triggered.
fn drafting_task(
    node: &Node,
    run: &str,
    held: Option<&onevcs::SessionChange>,
    stack: Option<&crate::stack::Stack>,
    reworked: Option<&ReworkDrafting>,
) -> String {
    let mut task = format!(
        "{DRAFTING_TASK}\n\n{}",
        crate::composition::with_rework(
            node.rendered_task(),
            reworked.and_then(|reworked| reworked.rework.as_deref())
        )
    );
    if let Some(stack) = stack {
        task.push_str(&format!("\n\n{}", stack.drafting_section()));
    }
    if let Some(reworked) = reworked {
        task.push_str(&format!("\n\n{}", reworked.section()));
    }
    if let Some(change) = held {
        let description = if change.body.trim().is_empty() {
            NO_DESCRIPTION
        } else {
            change.body.as_str()
        };
        task.push_str(&format!(
            "\n\n{CHANGE_REQUEST_HEADING}\n{url}\n{HELD_AS_DRAFT_LINE} {held}\n\n\
             {DESCRIPTION_HEADING}\n{description}",
            url = change.url,
            held = if change.draft { "yes" } else { "no" },
        ));
    }
    task.push_str(&format!(
        "\n\n{WORKER_TRANSCRIPT_HEADING}\n\
         `onepipeline transcript {run} {node}` renders every tool call the worker made on this \
         branch and what each returned; `{run_env}` and `{runs_dir_env}` in this dispatch's \
         environment are what that command reads. Read it to find evidence the worker \
         produced that belongs in the description — a demonstration change request it opened, \
         a comment a bot posted, a check it triggered.",
        node = node.id,
        run_env = crate::agentgraph::RUN_ID_ENV,
        runs_dir_env = crate::agentgraph::RUNS_DIR_ENV,
    ));
    task
}

/// The whole task a drafting dispatch is given **out of band**, by `onepipeline
/// publish-branch` or `repo-recover` rather than by a run's closeout.
///
/// [`drafting_task`]'s composition with the one thing a landing outside a run
/// does not have replaced. The run path appends the node's rendered task, an
/// operator's own statement of what the work is for; there is no node here, so
/// what is appended instead is what the branch says about itself — its name, its
/// base, and the full commit messages of `<base>..<branch>`, oldest first — and
/// the text says those are a record of what was done rather than of why it
/// mattered, because a drafter told to source `## Why` from the task would
/// otherwise invent one. There is no `## Change request` section and no `##
/// Worker transcript` section: there is no session and no run to read either from.
pub(crate) fn out_of_band_drafting_task(branch: &str, base: &str, commits: &str) -> String {
    let mut task = format!(
        "{DRAFTING_TASK}\n\n\
         This branch is `{branch}`, and its base is `{base}`. It is being drafted out of band, \
         away from any run that could hand you the task it was dispatched under, so what \
         follows is not an operator's statement of what the work is for. It is what the branch \
         says about its own work: the full commit messages of `{base}..{branch}`, oldest \
         first, as their authors wrote them.\n\n\
         Read them as a record of what was done. Write `## What` honestly from the diff, \
         whatever those messages hold. Take `## Why` only from what they actually say about \
         why the work mattered; where they say nothing about that, let `## Why` be thin — one \
         honest sentence, or the plain fact that the branch's own record does not say. A thin \
         `## Why` is a correct outcome here. A `## Why` you invented is not.\n\n"
    );
    if commits.trim().is_empty() {
        task.push_str(
            "The branch carries no commit its base does not, so its diff is the only record \
             there is of what it did.\n",
        );
    } else {
        task.push_str(&format!(
            "The commit messages of `{base}..{branch}`, oldest first:\n\n{}\n",
            commits.trim_end()
        ));
    }
    task
}

/// What one drafting dispatch ended as.
///
/// A body or an ending that is not one, because **every** ending here leaves the
/// publication to proceed with no body: the two are what a change request opens
/// with, not whether it opens.
pub(crate) enum Drafted {
    /// It drafted the change request's body, and the `title_check` it answered
    /// beside it where it answered one.
    Body(String, Option<serde_json::Value>),
    /// It ended with none, and which of the three endings it was.
    Undrafted(Undrafted),
}

/// A drafting dispatch that produced no body, and how.
///
/// Three endings kept apart rather than one "it did not work", because they need
/// three different fixes: a graph that will not start or will not finish, one
/// whose answers the schema refuses, and one that answers inside the schema with
/// nothing in it. A run that had just wired a drafter could tell none of them
/// from a launch that had wired no drafter at all.
pub(crate) enum Undrafted {
    /// It could not be run, or it ran and did not succeed — in its own words.
    ///
    /// One ending rather than three: a dispatch that never started, one that
    /// failed, and one that was cancelled differ in the reason they carry and in
    /// nothing else a publication carrying no body either way can act on.
    Dispatch(String),
    /// It succeeded, and the schema it was validated against refused every
    /// answer it made.
    SchemaRefused,
    /// It succeeded and there was no body in what it answered with.
    ///
    /// The widest of the three on purpose. It is where a dispatch lands that
    /// succeeded and had nothing refused: one that answered inside its schema
    /// and put nothing in it, one no schema was asked of, and one whose reports
    /// this run holds no readable copy of. They differ in nothing a reader acts
    /// on differently — a drafter that succeeded and produced no prose is the
    /// same fix in each — and none of them is a schema to correct, which is
    /// what keeps them out of [`SchemaRefused`](Self::SchemaRefused).
    Bodyless,
}

impl Undrafted {
    /// The ending, as the event names it.
    pub(crate) fn ending(&self) -> &'static str {
        match self {
            Self::Dispatch(_) => "dispatch-failed",
            Self::SchemaRefused => "schema-refused",
            Self::Bodyless => "no-body",
        }
    }

    /// Why the change request opened with no body, in the words a planner reads
    /// off `results`.
    pub(crate) fn why(&self) -> String {
        match self {
            Self::Dispatch(reason) => {
                format!("the change request's body was not drafted: {reason}")
            }
            Self::SchemaRefused => "the change request's body was not drafted: the drafting \
                 dispatch answered nothing the schema it was validated against accepted"
                .to_owned(),
            Self::Bodyless => "the change request's body was not drafted: the drafting \
                 dispatch succeeded and there was no body in what it answered with"
                .to_owned(),
        }
    }
}

/// One post-verification dispatch drafting the change request's body, when the
/// launch named a graph to draft it with and the node carries none of its own.
///
/// It runs **after** the branch has been verified and is not on the publication
/// path: every way it can end badly leaves the change request to open with no
/// body, and the node settles on its publication as before. That is the whole
/// point of running it here rather than making it a step. What each of those
/// ways *was* is [`Undrafted`], reported beside the publication rather than
/// folded into it.
///
/// It runs in the node's **own** worktree, which is the only place the diff it is
/// asked to read exists: a session of its own would be a fresh clone cut from the
/// base, carrying nothing this node wrote — and opening one reclaims the session
/// still holding the work. So a node with no worktree to run it in drafts
/// nothing, out loud, rather than dispatching an agent to read an empty diff.
///
/// `None` is the one ending that is not a failure and is not reported: a launch
/// that named no drafting graph. This crate ships the flag, not the document, so
/// naming none is the shipped default and there is nothing to say about it. A
/// node carrying its own `body` never reaches here at all.
#[allow(
    clippy::too_many_arguments,
    reason = "the draft is a dispatch inside one lifecycle execution and needs that \
              execution's executor, the run's own paths, what its launch decided, the node, \
              the workspace, the change request the session holds, cancellation, and the \
              event stream"
)]
fn drafted(
    executor: &dyn Executor,
    paths: &RunPaths,
    launch: &Launch,
    node: &Node,
    stack: Option<&crate::stack::Stack>,
    reworked: Option<&ReworkDrafting>,
    worktree: Option<&std::path::Path>,
    held: Option<&onevcs::SessionChange>,
    cancel: &crate::executor::CancellationToken,
    tx: &Sender<Message>,
    ended: &engine::EndedDispatches,
    attempt: std::num::NonZeroU32,
) -> Option<Drafted> {
    let graph = launch.pr_author_graph.as_deref()?;
    let Some(worktree) = worktree else {
        // A dispatch that was configured and could not be run at all, which is
        // the same ending as one the executor refused: it is said out loud, as
        // it always was, and now recorded as well.
        let why = "there was no worktree to read this branch's diff in";
        eprintln!(
            "onepipeline: node '{}': no worktree to draft its change request in, \
             so it publishes with no body",
            node.id
        );
        return Some(Drafted::Undrafted(Undrafted::Dispatch(why.to_owned())));
    };
    let (drafted, handle) = draft(
        executor,
        DispatchRequest {
            graph: oneagentgraph::config::ConfigRef(graph.to_owned()),
            // A public node of a mixed plan's drafter is handed nothing of the run beyond
            // the node itself: its run is named by the variable its environment carries
            // rather than spelled out, and it reads the same boundary section its worker
            // did, since what it drafts is public.
            task: if let Some(commit) = crate::sealed::released_commit(&paths.run, &node.id) {
                // A sealed node's change request is drafted from the exported branch
                // alone: never its task's transcript, which is its domain's.
                crate::sealed::drafting_task(worktree, &commit, node)
            } else if launch.boundary.is_public() {
                crate::boundary::with_section(
                    drafting_task(
                        node,
                        &format!("${}", crate::agentgraph::RUN_ID_ENV),
                        held,
                        stack,
                        reworked,
                    ),
                    launch.boundary.section(),
                )
            } else {
                drafting_task(node, &paths.run, held, stack, reworked)
            },
            labels: engine::dispatch_labels(&paths.run, &node.id, None, Some(PR_AUTHOR_PERSONA)),
            // None of the node's own: the drafting dispatch is not the node's work,
            // and a turn budget written for that work would be spent twice — once on
            // it and once here — if this dispatch inherited it.
            controls: NodeControls::default(),
            workspace: WorkspaceSpec::Path(worktree.to_path_buf()),
            cancel: cancel.clone(),
            // The node's own attempt: the drafting is part of it, and the record
            // holds no `node-dispatched` of the drafting's own.
            attempt,
        },
        paths,
        &mut |envelope| {
            let _ = tx.send(Message::Event(Box::new(envelope)));
        },
    );
    // Kept until the node settles, for the reason `EndedDispatches` gives: this
    // dispatch registered itself under the node like any other.
    if let Some(handle) = handle {
        ended.keep(handle);
    }
    // Out loud for every dispatch ending rather than one of them, because the
    // reason does not distinguish between them: a launch that named a drafting
    // graph and silently drafted nothing is indistinguishable from one that named
    // none, and the change request it opens carries no sign of it either way.
    // Which ending a given failure takes depends on where the dispatch runs — a
    // graph the runner refuses is a refusal to the caller that launched it in its
    // own process and a settlement to the one that gave it a process of its own —
    // and an operator reading stderr must not be told only on the arms one
    // deployment happens to reach.
    if let Drafted::Undrafted(Undrafted::Dispatch(why)) = &drafted {
        eprintln!(
            "onepipeline: node '{}': {why}, so it publishes with no body",
            node.id
        );
    }
    Some(drafted)
}

/// Run one drafting dispatch and read the body it drafted — the one drafter this
/// crate has, reached from a run's closeout and from the out-of-band landing verbs
/// alike.
///
/// Every envelope the dispatch relays is **ingested** here — its report retained
/// under `paths` — and then handed to `relay`, which is the caller's to put
/// wherever its stream goes. The body is the first retained member result that
/// both conformed to the schema and is non-empty ([`crate::report::drafted`]), and
/// every other ending is one of the three [`Undrafted`] ones, said by nothing
/// here: which words a failure is reported in belongs to the caller.
///
/// The handle comes back — `None` only where the dispatch never started — so a
/// caller whose run registered it can keep it until its node settles.
pub(crate) fn draft(
    executor: &dyn Executor,
    request: DispatchRequest,
    paths: &RunPaths,
    relay: &mut dyn FnMut(Envelope),
) -> (Drafted, Option<Box<dyn crate::executor::DispatchHandle>>) {
    let mut handle = match executor.dispatch(request) {
        Ok(handle) => handle,
        Err(error) => {
            return (
                Drafted::Undrafted(Undrafted::Dispatch(format!(
                    "the drafting dispatch could not start: {error}"
                ))),
                None,
            )
        }
    };
    let mut retained = Vec::new();
    for envelope in handle.events() {
        // A line off this stream that will not parse costs that line and nothing
        // more: what the loop is looking for is a `member-settled` naming a
        // retained report, and a drafting run that never produces one already
        // publishes with no body two lines below. Skipping is therefore the same
        // ending an unreadable stream would reach by any other route, reported
        // the same way.
        // llmlint: ignore[changed_behavior_has_e2e] no double can produce this: the
        // envelopes come off the real `oneagentgraph`'s own stdout, which is well-formed
        // by construction, and there is no fault-injection seam here to drive one through.
        // The ending it falls back to — a dispatch that yields no body, and a publication
        // that proceeds without one — is driven end to end by
        // `a_drafting_graph_the_runner_refuses_still_publishes_the_change_request`.
        let Ok(envelope) = envelope else { continue };
        // **Ingest**, and the same ingest the engine performs on the envelopes
        // this relays to it: the line is arriving on the stdout of a process
        // this crate started, which is the one moment the path it names carries
        // the producer's authority rather than the journal's. What is read
        // below is that copy, at a path derived from the settlement — this
        // crate never opens the path a producer named.
        crate::report::retain(paths, &envelope);
        if envelope.source == crate::event::Source::Agentgraph
            && envelope.kind.0 == crate::report::MEMBER_SETTLED
        {
            retained.push(paths.report_for(&envelope.stream, envelope.seq));
        }
        relay(envelope);
    }
    // llmlint: ignore-block[changed_behavior_has_e2e] the last arm below is reached by a
    // dispatch that failed and by one that was cancelled; the first has a journey of its
    // own in `tests/e2e/lifecycle.rs` and the second has none because it is not separately
    // reachable. Nothing cancels a drafting dispatch except the node's own token being
    // flipped, which happens when the run is being stopped — and a run whose driver is
    // being torn down has no publication left to protect, so a journey claiming "it
    // published anyway" would be asserting the opposite of what a stop means. Deleting the
    // arm is not the alternative either: it is the same `_` a failed settlement takes.
    let waited = handle.wait();
    let drafted = match waited {
        Ok(outcome) if outcome.succeeded => {
            // Every report the dispatch retained, read as **one** answer: a
            // fallback chain records a candidate per identity it tried, and
            // which report an entry landed in is not the reader's business.
            let kept: Vec<serde_json::Value> = retained
                .iter()
                .filter_map(|kept| crate::report::read(kept))
                .collect();
            match crate::report::drafted(&kept) {
                crate::report::Drafted::Body(body) => {
                    Drafted::Body(body, crate::report::title_check(&kept))
                }
                crate::report::Drafted::SchemaRefused => {
                    Drafted::Undrafted(Undrafted::SchemaRefused)
                }
                crate::report::Drafted::Bodyless => Drafted::Undrafted(Undrafted::Bodyless),
            }
        }
        Ok(outcome) => Drafted::Undrafted(Undrafted::Dispatch(format!(
            "the drafting dispatch settled without succeeding: {}",
            first_line(&outcome.detail)
        ))),
        Err(error) => Drafted::Undrafted(Undrafted::Dispatch(format!(
            "the drafting dispatch could not be waited on: {error}"
        ))),
    }; // llmlint: ignore-end[changed_behavior_has_e2e]
    (drafted, Some(handle))
}

/// A dispatch's own words, as one bounded line of a settlement detail.
///
/// The reason a dispatch gives is its stderr, which is many lines of a sibling's
/// diagnostics; what belongs beside a publication is the first of them, held to
/// the same bound every other payload text this crate writes is held to.
fn first_line(detail: &str) -> String {
    match detail.lines().find(|line| !line.trim().is_empty()) {
        Some(line) => engine::bounded(line.trim()),
        None => "it reported nothing".to_owned(),
    }
}
// llmlint: ignore-end[invalid_states_unrepresentable]

/// Put every envelope a followed session writes into the merged stream.
fn relay_into(tx: &Sender<Message>, node: Labels) -> Box<dyn Fn(Envelope) + Send> {
    let tx = tx.clone();
    Box::new(move |mut envelope| {
        stamp(&mut envelope.labels, &node);
        let _ = tx.send(Message::Event(Box::new(envelope)));
    })
}

/// Say which node a session's envelope belongs to, where its producer could not.
///
/// `onevcs` stamps what it knows, and a session does not know it is a graph
/// node: the crate that opened it does. Without this a whole publication —
/// push, change request, merge — lands in the merged store belonging to no node,
/// so every per-node view reads it as work that happened to nobody.
///
/// An enricher, so it never rewrites: a key the producer stamped stands.
pub(crate) fn stamp(labels: &mut Labels, known: &Labels) {
    labels.run_id = labels.run_id.take().or_else(|| known.run_id.clone());
    labels.node = labels.node.take().or_else(|| known.node.clone());
    labels.persona = labels.persona.take().or_else(|| known.persona.clone());
}

/// How long ending a session waits for the terminator its stream ends with.
///
/// Nothing in the ordinary case: a session whose terminator is written answers on
/// the first read. The grace bounds the case where none is.
const TERMINATOR_GRACE: Duration = Duration::from_secs(5);

/// How often that wait re-reads the stream, and re-asks a close that refused.
const TERMINATOR_POLL: Duration = Duration::from_millis(250);

/// Close the session, and collect what its stream said.
///
/// **The follow ends first, and the close comes after it.** `onevcs` refuses to
/// release a session while any live process is working inside its run root, and
/// the follow's own poll asks the library whether the session closed — a call
/// that shells out to `git` in that session's clone. Closed first, as this once
/// was, the close raced the follow's own children and lost intermittently: the
/// session stayed open and the refusal was the only account of why.
///
/// Closing is still what writes the session's last record, so a follow can end
/// having relayed everything but the tail, and the stream is read again
/// afterwards from the point it reached. **Again, rather than once more**: every
/// way a read can go badly hands back an empty batch, so one read made the last
/// record conditional on that read having gone well, and a node settled in
/// silence with a hole in its record.
fn end_session(
    stream: Option<crate::vcs::Follower>,
    tx: &Sender<Message>,
    token: Option<&onevcs::SessionToken>,
    node: &Labels,
    filter: Option<&EventFilter>,
) {
    // Empty from either side is the whole stream still to read: no follow was
    // started, or one was and relayed nothing.
    let followed_through = stream.map(crate::vcs::Follower::finish).unwrap_or_default();
    let refused = close(token);
    relay_session_events(tx, token, node, followed_through, filter, refused);
}

/// Fold the part of the session's stream nothing has relayed into the merged one.
///
/// `onevcs` records the commits and the publication against the session, the
/// merge path's own verdict on the `push` among them; without this the merged
/// store would carry a lifecycle node's settlement with none of the evidence
/// behind it. `followed_through` is the highest `seq` the follow already relayed
/// **per stream**, so a record arrives **once**: each stream is numbered
/// monotonically and resumes its series across the processes that write to it,
/// which makes those marks the whole of the bookkeeping. Per stream and not one
/// mark over all of them, because reading one session hands back the identity's
/// release records as well as the session's own, in a series of their own.
fn relay_session_events(
    tx: &Sender<Message>,
    token: Option<&onevcs::SessionToken>,
    node: &Labels,
    followed_through: crate::vcs::Watermarks,
    filter: Option<&EventFilter>,
    refused: Option<String>,
) {
    let Some(token) = token else { return };
    let relay = relay_into(tx, node.clone());
    // Carried across the reads rather than re-derived from each: what stops a
    // record arriving twice is the mark the relay left on it, and a second read of
    // a stream hands back everything the first one did.
    let mut relayed = followed_through;
    let mut refused = refused;
    let deadline = Instant::now() + TERMINATOR_GRACE;
    // llmlint: ignore-block[changed_behavior_has_e2e] every lifecycle journey drives the
    // first pass. A second one needs a stream that gains its last record late or never,
    // which no plan can ask for — `a_session_whose_terminator_arrives_late_still_relays_it_and_one_with_none_says_so`
    // holds both, against a real stream through the real reader.
    loop {
        // The same filter the follow was opened with: this read covers the tail of
        // the *same* stream, so a run that filtered what it followed and not what
        // it caught up on would relay events it said it did not want, for no
        // reason but which side of a settlement they landed on.
        let read = crate::vcs::events(token, filter);
        // Asked of the whole read rather than of what this pass relays: the follow
        // may have relayed the terminator already, and what the wait is for is a
        // session that has *ended*, however its last record reached the store.
        let ended = read.iter().any(crate::vcs::is_terminator);
        for envelope in beyond(read, &relayed) {
            relayed.reached(&envelope);
            relay(envelope);
        }
        if ended {
            return;
        }
        if Instant::now() >= deadline {
            // The one thing a reader of the merged store cannot work out for
            // itself: the records are all there and the last one is missing, which
            // is indistinguishable from a publication still running.
            eprintln!(
                "onepipeline: session {} ended with no `session-closed` record{}",
                token.0,
                refused
                    .map(|why| format!("; its close refused: {why}"))
                    .unwrap_or_default()
            );
            return;
        }
        // Asked again only where the ask before it refused, and only after the read
        // above found no terminator — so a close that emitted one and then failed is
        // never asked to emit a second. `onevcs` refuses a close over a live process
        // working inside the run root, which is exactly what the dispatch that has
        // just finished is until the host reaps it: a refusal that answers
        // differently a moment later, and the only one that leaves a session with no
        // last record at all.
        if refused.is_some() {
            refused = close(Some(token));
        }
        std::thread::sleep(TERMINATOR_POLL);
    }
    // llmlint: ignore-end[changed_behavior_has_e2e]
}

/// The part of what a read handed back that a follow did not already relay.
///
/// Empty marks are the whole of it — no follow was started, or one was and
/// relayed nothing — which is a stream still to read rather than a stream that
/// held nothing. Otherwise everything numbered past the mark **its own stream**
/// stands at, and nothing at or below it: a record relayed twice is the same
/// defect as one lost, seen from the other side.
fn beyond(envelopes: Vec<Envelope>, followed_through: &crate::vcs::Watermarks) -> Vec<Envelope> {
    envelopes
        .into_iter()
        .filter(|envelope| followed_through.beyond(envelope))
        .collect()
}

/// Close the session, and answer with what refused it.
///
/// Still best effort where it mattered — the refusal settles no node, so a node
/// that already failed is not reported as a different failure because its cleanup
/// also failed. It is kept because it is the one thing that explains a stream with
/// no terminator on it.
fn close(token: Option<&onevcs::SessionToken>) -> Option<String> {
    crate::vcs::session_close(token?)
        .err()
        .map(|refusal| refusal.to_string())
}

/// A node's steps in dispatch order, each with the controls its dispatch runs
/// under, or why the node has none it can run.
///
/// One function for both refusals a workstream can carry before it starts — a
/// dependency cycle among its steps, and a step whose declaration no dispatch
/// can honour — because they cost the same thing if they are found late: a
/// branch cut for a node that was never going to finish.
fn dispatchable_steps(node: &Node) -> std::result::Result<Vec<(Step, NodeControls)>, String> {
    ordered_steps(node)?
        .into_iter()
        .map(|step| {
            NodeControls::of_step_in(node, &step)
                .map(|controls| (step.clone(), controls))
                .map_err(|why| format!("node '{}': step '{}': {why}", node.id, step.id))
        })
        .collect()
}

/// A node's steps in topological order, or why they have none.
///
/// Steps share one branch and run serially, so the order is a total one: ties
/// are broken by the order the plan wrote them, which keeps a workstream
/// reproducible.
pub fn ordered_steps(node: &Node) -> std::result::Result<Vec<Step>, String> {
    let Some(steps) = &node.steps else {
        // A lifecycle node with no steps is one implicit step: its own persona
        // and task, on its own branch.
        return Ok(vec![Step {
            id: node.id.clone(),
            kind: node.kind,
            task: node.task.clone(),
            persona: node.persona.clone(),
            deps: Vec::new(),
            max_turns: node.max_turns,
            expects_no_diff: node.expects_no_diff,
            executor: node.executor.clone(),
            agent_graph: node.agent_graph.clone(),
        }]);
    };

    let by_id: BTreeMap<&str, &Step> = steps.iter().map(|s| (s.id.as_str(), s)).collect();
    let mut settled: BTreeSet<&str> = BTreeSet::new();
    let mut order: Vec<Step> = Vec::new();
    while order.len() < steps.len() {
        let mut progressed = false;
        for step in steps {
            if settled.contains(step.id.as_str()) {
                continue;
            }
            if step
                .deps
                .iter()
                .all(|dep| settled.contains(dep.as_str()) || !by_id.contains_key(dep.as_str()))
            {
                settled.insert(step.id.as_str());
                order.push(step.clone());
                progressed = true;
            }
        }
        if !progressed {
            return Err(format!(
                "node '{}': its steps have a dependency cycle",
                node.id
            ));
        }
    }
    Ok(order)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A subject a publication fixed refuses nothing itself but says so, carries a
    /// retitle into the next fix, and is open again once a new attempt starts.
    #[test]
    fn a_subject_fixed_by_a_publication_is_opened_again_for_the_next_attempt() {
        let subject = Subject::new(Some("feat: ship a".into()));
        assert!(!subject.hold().fixed());
        assert_eq!(subject.hold().fix(None).as_deref(), Some("feat: ship a"));
        assert!(subject.hold().fixed());
        let writing = subject.hold();
        assert!(subject.try_hold().is_none());
        drop(writing);
        subject
            .try_hold()
            .expect("free once the closeout's write is over")
            .retitle("fix(a): say what a does");
        subject.reopen();
        assert!(!subject.hold().fixed());
        assert_eq!(
            subject.hold().fix(Some("feat: ship a")).as_deref(),
            Some("fix(a): say what a does")
        );
        assert_eq!(
            Subject::default()
                .hold()
                .fix(Some("feat: planned"))
                .as_deref(),
            Some("feat: planned")
        );
    }

    /// A draft reworked in place continues its earlier conversation only where its launch found
    /// one and `onevcs` reused the directory it was filed under; otherwise it says why it does
    /// not, quoting `onevcs`'s reason for a declined directory.
    #[test]
    fn a_reworked_draft_continues_only_a_conversation_whose_directory_was_reused() {
        let carried = |resumes: Option<&str>| crate::ledger::Carried {
            task_change: "## Task change".into(),
            on: crate::ledger::CarriedOn::InPlace {
                change_url: "https://host/pull/1".into(),
                conversation: match resumes {
                    Some(graph_run) => {
                        crate::ledger::Conversation::Resumes(crate::ledger::Resumes {
                            session: "s-earlier".into(),
                            graph_run: graph_run.into(),
                        })
                    }
                    None => {
                        crate::ledger::Conversation::Fresh("the run is not on this host".into())
                    }
                },
            },
        };
        let session = |reuse: Option<onevcs::WorktreeReuse>| onevcs::Session {
            sealed_bundle: None,
            token: onevcs::SessionToken("s-now".into()),
            worktree: "/work".into(),
            branch: "me/a".into(),
            base: "main".into(),
            conflict: None,
            worktree_reuse: reuse,
        };
        let reused = Some(onevcs::WorktreeReuse::Reused {
            session: onevcs::SessionToken("s-earlier".into()),
            worktree: "/work".into(),
        });
        let continues = continues_from(
            &carried(Some("node-scope-1-2")),
            &session(reused.clone()),
            std::num::NonZeroU64::new(9000),
        )
        .expect("continued");
        assert_eq!(continues.run.as_str(), "node-scope-1-2");
        assert_eq!(continues.compact_above_tokens, Some(9000));
        let fresh =
            |carried, session| continues_from(&carried, &session, None).expect_err("a fresh start");
        assert_eq!(
            fresh(carried(None), session(reused.clone())),
            "the run is not on this host"
        );
        let declined = fresh(
            carried(Some("node-scope-1-2")),
            session(Some(onevcs::WorktreeReuse::Declined {
                session: onevcs::SessionToken("s-earlier".into()),
                reason: "the pool is 0".into(),
            })),
        );
        assert!(declined.ends_with(": the pool is 0"), "{declined}");
        assert!(fresh(carried(Some("node-scope-1-2")), session(None)).contains("did not say"));
        assert!(fresh(carried(Some("../not a run")), session(reused)).contains("not one this run"));
    }

    fn redispatch_scratch(name: &str) -> RunPaths {
        let root = std::env::temp_dir().join(format!(
            "onepipeline-redispatch-{name}-{}",
            crate::sys::pid()
        ));
        let _ = std::fs::remove_dir_all(&root);
        let paths = RunPaths::under(&root, "demo");
        paths.create().expect("the run directory");
        paths
    }

    /// The commit the loop journals once a conversation answered the note it
    /// was offered.
    fn record_delivery(paths: &RunPaths, text: &str) {
        let reached = crate::note::Reached::Worker { turn: None };
        crate::journal::Journal::open(paths)
            .emit(
                crate::journal::PipelineKind::EditCommitted,
                crate::journal::labels(&paths.run, None),
                crate::journal::payload(&[(
                    "operations",
                    serde_json::json!([crate::edits::Operation::NoteDelivered {
                        node: "build".into(),
                        addressee: crate::note::Addressee::Worker,
                        text: text.parse().expect("a usable note"),
                        criterion: None,
                        shown_to: reached.shown_at_delivery().to_vec(),
                        routed_to: reached.routed_to().to_vec(),
                        reached,
                        envelope: None,
                        index: None,
                        provenance: crate::provenance::Provenance::Manager,
                        offer: None,
                        undelivered: None,
                    }]),
                )]),
            )
            .expect("the delivery is journalled");
    }

    /// A re-dispatch is composed only once a delivery to its node that is still
    /// on its way to the record has arrived there.
    ///
    /// The order a busy loop produces, by construction: the conversation has
    /// answered — the delivery is outstanding — and the commit is not written
    /// until the composing thread has been started and left to run. Composed
    /// from the record as it stood, the attempt would carry nothing.
    #[test]
    fn a_redispatch_waits_for_an_answered_delivery_to_reach_the_record() {
        let paths = redispatch_scratch("waits");
        let in_flight = engine::DeliveriesInFlight::default();
        let pending = in_flight.begin(&BTreeSet::from(["build".to_owned()]));
        let carried = std::thread::scope(|scope| {
            let composing = scope.spawn(|| {
                carried_into_redispatch(&paths, "build", &in_flight, Duration::from_secs(30))
            });
            std::thread::sleep(Duration::from_millis(200));
            assert!(
                !composing.is_finished(),
                "the re-dispatch was composed while a delivery to its node was still on its \
                 way to the record"
            );
            record_delivery(&paths, "stop editing src/old.rs");
            drop(pending);
            composing.join().expect("the composition returns")
        })
        .expect("the record reads");
        assert_eq!(
            carried
                .iter()
                .map(|note| note.text.as_str())
                .collect::<Vec<_>>(),
            ["stop editing src/old.rs"],
            "the re-dispatch did not carry the note its node's conversation read"
        );
        let _ = std::fs::remove_dir_all(paths.dir.parent().expect("the runs root"));
    }

    /// A delivery that never reaches the record costs a re-dispatch its patience
    /// and no more: it is then composed from the record as it stands.
    #[test]
    fn a_redispatch_whose_delivery_never_arrives_is_composed_from_the_record_after_its_patience() {
        let paths = redispatch_scratch("patience");
        record_delivery(&paths, "an earlier ruling");
        let in_flight = engine::DeliveriesInFlight::default();
        let _never_answered = in_flight.begin(&BTreeSet::from(["build".to_owned()]));
        let began = Instant::now();
        let carried =
            carried_into_redispatch(&paths, "build", &in_flight, Duration::from_millis(100))
                .expect("the record reads");
        assert!(
            began.elapsed() >= Duration::from_millis(100),
            "the re-dispatch did not wait for the delivery at all"
        );
        assert_eq!(
            carried
                .iter()
                .map(|note| note.text.as_str())
                .collect::<Vec<_>>(),
            ["an earlier ruling"],
            "the re-dispatch was not composed from the record as it stands"
        );
        let _ = std::fs::remove_dir_all(paths.dir.parent().expect("the runs root"));
    }

    /// The three drafts a publication can end in are told apart by status as well
    /// as by word: one awaiting a release holds the run, one the plan asked for and
    /// one kept green for its user's review do not.
    #[test]
    fn a_green_change_kept_for_review_settles_done_and_only_a_release_awaiting_draft_holds() {
        let url = || onevcs::Url::parse("https://github.com/owner/service/pull/7").expect("a url");
        let awaiting = onevcs::DraftReason::AwaitingRelease {
            awaiting: "github.com/owner/engine".to_owned(),
            target: "crate".parse().expect("a target name"),
            reference: "onevcs/s-1".to_owned(),
            because: "pinned to a branch until the engine releases".to_owned(),
        };
        let held = crate::release::held_reason("service");
        assert_eq!(
            drafted_status(&onevcs::PublishOutcome::ChangeDraft(url()), Some(&awaiting)),
            NodeStatus::CompleteDraft
        );
        assert_eq!(
            drafted_status(&onevcs::PublishOutcome::ChangeDraft(url()), Some(&held)),
            NodeStatus::Done
        );
        assert_eq!(
            drafted_status(&onevcs::PublishOutcome::ChangeReviewDraft(url()), None),
            NodeStatus::Done
        );
        assert_eq!(
            drafted_status(&onevcs::PublishOutcome::ChangeOpen(url()), None),
            NodeStatus::Done
        );
        // A deferred republication is done at its push; the next trigger reads its verdict.
        assert_eq!(
            drafted_status(
                &onevcs::PublishOutcome::ChangeReviewDraftUnchecked(url()),
                None
            ),
            NodeStatus::Done
        );
        // Only the unchecked review draft carries an outstanding verdict detail.
        for settles in [
            onevcs::PublishOutcome::ChangeOpen(url()),
            onevcs::PublishOutcome::ChangeReviewDraft(url()),
            onevcs::PublishOutcome::NothingToPublish,
        ] {
            assert_eq!(unchecked_detail(&settles), None, "{settles:?}");
        }
        let said = unchecked_detail(&onevcs::PublishOutcome::ChangeReviewDraftUnchecked(url()))
            .expect("an unchecked review draft names its outstanding verdict");
        assert!(
            said.contains("verdict is outstanding")
                && said.contains("https://github.com/owner/service/pull/7"),
            "the outstanding verdict does not name its change request: {said}"
        );
    }

    /// What the closeout says about a draft the session held is what the
    /// publication **answered**, never a lift it assumed.
    #[test]
    fn a_held_draft_is_described_by_what_the_publication_answered() {
        let url = || onevcs::Url::parse("https://github.com/owner/service/pull/7").expect("a url");
        let draft = onevcs::SessionChange {
            url: url(),
            id: onevcs::ChangeId("7".to_owned()),
            base: "main".to_owned(),
            draft: true,
            title: "wip".to_owned(),
            body: String::new(),
        };
        let said = |outcome: onevcs::PublishOutcome| finished_detail(&draft, true, true, &outcome);
        let opening = "the worker opened the change request as a draft; the closeout wrote the \
                       drafted description onto it";
        assert_eq!(
            said(onevcs::PublishOutcome::ChangeReviewDraft(url())),
            format!("{opening}, and the publication kept it as a draft for its user's review")
        );
        assert_eq!(
            said(onevcs::PublishOutcome::ChangeOpen(url())),
            format!("{opening}, and the publication lifted it out of its draft")
        );
        assert_eq!(
            said(onevcs::PublishOutcome::Merged(onevcs::Sha("abc".into()))),
            format!("{opening}, and the publication lifted it out of its draft and merged it")
        );
        assert_eq!(
            said(onevcs::PublishOutcome::ChangeDraft(url())),
            format!("{opening} and left it as a draft")
        );
        for outcome in [
            onevcs::PublishOutcome::ChangeReviewDraft(url()),
            onevcs::PublishOutcome::ChangeOpen(url()),
            onevcs::PublishOutcome::Merged(onevcs::Sha("abc".into())),
        ] {
            assert!(!said(outcome).contains("marked it ready"));
        }
    }

    /// A skipped required check is named, and never as passed.
    #[test]
    fn skipped_required_checks_are_named_as_skipped() {
        assert_eq!(skipped_detail(&[]), None);
        assert_eq!(
            skipped_detail(&["lint".to_owned()]).as_deref(),
            Some("the required check `lint` concluded skipped: it did not run, so it is not counted as passed")
        );
        assert_eq!(
            skipped_detail(&["lint".to_owned(), "test (linux)".to_owned()]).as_deref(),
            Some(
                "the required checks `lint`, `test (linux)` concluded skipped: they did not run, \
                 so they are not counted as passed"
            )
        );
    }

    /// What an attempt left the branch at decides whether it republished, and the
    /// three answers are three different things.
    ///
    /// The two an e2e drives — a session that committed nothing over a tree its
    /// worker did not change, and one that committed something new — are in
    /// `tests/e2e/lifecycle.rs`. The third is not reachable through the binary:
    /// the hook that makes a session's stream unreadable runs on every
    /// publishing push, so a run cannot be driven to a *later* attempt that
    /// cannot say where the branch is while an earlier one could. It is the one
    /// answer that must not be read as either of the others, so it is stated
    /// here.
    #[test]
    fn a_tip_nothing_could_read_is_not_evidence_that_the_branch_did_not_move() {
        let commit = |sha: &str| crate::vcs::Commit::of(sha).expect("a commit this crate carries");
        let published = Some("c0ffee");
        assert_eq!(
            republished(published, &crate::vcs::SessionTip::At(commit("c0ffee"))),
            Some("c0ffee".to_string()),
            "the same commit, published twice, was read as two"
        );
        assert_eq!(
            republished(published, &crate::vcs::SessionTip::At(commit("decaf"))),
            None,
            "a branch that moved was read as one that stood still"
        );
        assert_eq!(
            republished(published, &crate::vcs::SessionTip::Unmoved),
            Some("c0ffee".to_string()),
            "a session that committed nothing moved the branch it did not touch"
        );
        assert_eq!(
            republished(published, &crate::vcs::SessionTip::Unknown),
            None,
            "a record nothing could read was taken as proof the branch stood still"
        );
        // And nothing to compare against is nothing to conclude, whatever this
        // attempt says: the first attempt of every node arrives here.
        assert_eq!(republished(None, &crate::vcs::SessionTip::Unmoved), None);
    }

    /// The attempt that continues a preserved branch keeps the note the node was
    /// launched with, above the diagnosis — and keeps the *launched* node's, so a
    /// third attempt carries one diagnosis rather than a stack of them.
    ///
    /// The half an e2e cannot hold still: `tests/note/` drives the continuation
    /// against a real conversation and reads the task it was handed, but a
    /// third attempt on a host whose check flips is scheduling rather than a
    /// claim, so which diagnosis a later attempt carries is stated here.
    #[test]
    fn a_continuation_keeps_the_launched_note_and_carries_one_diagnosis() {
        let launched = Node {
            id: "service".into(),
            context: Some("the reviewer asked for a smaller diff".into()),
            ..Node::default()
        };
        let preserved = |reason: &str| Preserved {
            branch: "feat/service".into(),
            outcome: crate::vcs::Preserving::ChecksFailed,
            reason: reason.into(),
            evidence: Vec::new(),
            body_aside: None,
            tip: crate::vcs::SessionTip::Unknown,
            handed: None,
            armed: None,
            armed_before: None,
        };
        let two = std::num::NonZeroU32::new(2).expect("two");
        let three = std::num::NonZeroU32::new(3).expect("three");
        let endings = [
            crate::vcs::Preserving::ChecksFailed,
            crate::vcs::Preserving::ChecksFailed,
        ];

        let second = continued(
            &launched,
            &preserved("llmlint red"),
            &OnRemote::Unknown,
            two,
            three,
            &endings[..1],
        );
        let context = second
            .context
            .as_deref()
            .expect("the continuation carries context");
        assert!(
            context.starts_with("the reviewer asked for a smaller diff\n\n"),
            "the launched note does not lead the continuation's context:\n{context}"
        );
        assert!(context.contains("attempt 2 of 3") && context.contains("llmlint red"));
        assert_eq!(second.branch.as_deref(), Some("feat/service"));
        assert!(second.resume.is_none());

        // The third is composed from the launched node too, not from the second:
        // one note, one diagnosis, and the endings so far named inside it.
        let third = continued(
            &launched,
            &preserved("llmlint still red"),
            &OnRemote::Unknown,
            three,
            three,
            &endings,
        );
        let context = third
            .context
            .as_deref()
            .expect("the continuation carries context");
        assert_eq!(
            context
                .matches("the reviewer asked for a smaller diff")
                .count(),
            1
        );
        assert_eq!(
            context
                .matches("The previous attempt's publication failed")
                .count(),
            1
        );
        assert!(!context.contains("llmlint red\n"), "{context}");
        assert!(context.contains("attempt 3 of 3") && context.contains("llmlint still red"));
        assert!(
            context.contains("Every attempt so far ended: checks-failed, checks-failed."),
            "{context}"
        );

        // And a node launched with no note carries the diagnosis alone.
        let bare = continued(
            &Node::default(),
            &preserved("red"),
            &OnRemote::Unknown,
            two,
            three,
            &endings[..1],
        );
        assert!(bare
            .context
            .as_deref()
            .is_some_and(|context| context.starts_with("The previous attempt's publication")));
    }

    /// A worker is never handed a commit the engine does not know is on the
    /// remote, and is handed the rule whether or not it knows one.
    #[test]
    fn a_diagnosis_names_the_commit_on_the_remote_and_the_rule_that_grows_it() {
        let preserved = Preserved {
            branch: "feat/service".into(),
            outcome: crate::vcs::Preserving::ChecksFailed,
            reason: "llmlint red".into(),
            evidence: vec![crate::vcs::Evidence {
                kind: crate::event::EventKind("change-check".into()),
                id: crate::event::ArtifactId("sha256-log".into()),
            }],
            body_aside: None,
            tip: crate::vcs::SessionTip::Unknown,
            handed: None,
            armed: None,
            armed_before: None,
        };
        let two = std::num::NonZeroU32::new(2).expect("two");
        let three = std::num::NonZeroU32::new(3).expect("three");
        let endings = [
            crate::vcs::Preserving::PushRejected,
            crate::vcs::Preserving::ChecksFailed,
        ];
        let rule = "The repair goes on as new commits on top of";
        let never = "never as an amend, a rebase, a squash or a force-push of commits \
                     already on the remote";
        let told = |on_remote: &OnRemote| {
            continued(
                &Node::default(),
                &preserved,
                on_remote,
                two,
                three,
                &endings,
            )
            .context
            .expect("the continuation carries context")
        };

        let known = told(&OnRemote::At("c0ffee".into()));
        assert!(
            known.contains("This branch is published on its remote at `c0ffee`."),
            "{known}"
        );
        assert!(known.contains(&format!("{rule} `c0ffee`")), "{known}");
        let unknown = told(&OnRemote::Unknown);
        assert!(
            unknown.contains("the commit it stands at there is not known"),
            "{unknown}"
        );
        let unpushed = told(&OnRemote::Never);
        assert!(
            unpushed.contains("No attempt so far is known to have published this branch"),
            "{unpushed}"
        );
        for context in [&known, &unknown, &unpushed] {
            assert!(
                context.contains(rule) && context.contains(never),
                "{context}"
            );
            for said in [
                "feat/service",
                "attempt 2 of 3",
                "`checks-failed`",
                "llmlint red",
                "Every attempt so far ended: push-rejected, checks-failed.",
                "- change-check — sha256-log",
            ] {
                assert!(context.contains(said), "{said:?} is gone:\n{context}");
            }
        }
        for context in [&unknown, &unpushed] {
            assert!(!context.contains("c0ffee"), "{context}");
        }
    }

    /// Only a publication whose push landed moves what the remote holds: the
    /// incident's second attempt amended the commit the first had pushed, was
    /// refused, and the attempt after it is owed the first's commit — not the
    /// amended one the refused push never delivered.
    #[test]
    fn only_a_push_that_landed_moves_what_the_remote_holds() {
        let pushed = OnRemote::Never.after(crate::vcs::Preserving::ChecksFailed, Some("c0ffee"));
        assert_eq!(pushed, OnRemote::At("c0ffee".into()));
        assert_eq!(
            pushed
                .clone()
                .after(crate::vcs::Preserving::PushRejected, Some("amended")),
            pushed
        );
        assert_eq!(
            pushed
                .clone()
                .after(crate::vcs::Preserving::SyncConflict, Some("amended")),
            pushed
        );
        assert_eq!(
            OnRemote::Never.after(crate::vcs::Preserving::PushRejected, Some("c0ffee")),
            OnRemote::Never
        );
        assert_eq!(
            pushed.after(crate::vcs::Preserving::ChecksUnsettled, None),
            OnRemote::Unknown
        );
    }

    /// The endings this module emits and the endings the contract names are one
    /// set.
    ///
    /// The wire spellings are stated twice — in `docs/contract.md`'s pr-author
    /// paragraph and in [`Undrafted::ending`] — and only one of them is
    /// compiled, so the document needs a gate the way the closed set of kinds
    /// has one in `tests/contract.rs`. It cannot live there: the type is private
    /// to this module, and a public one would widen the surface past what the
    /// contract names.
    #[test]
    fn every_ending_this_module_emits_is_one_the_contract_names() {
        let contract = std::fs::read_to_string(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("docs/contract.md"),
        )
        .expect("the contract ships");
        let endings = [
            Undrafted::Dispatch(String::new()),
            Undrafted::SchemaRefused,
            Undrafted::Bodyless,
        ];
        for ending in &endings {
            assert!(
                contract.contains(&format!("`{}`", ending.ending())),
                "docs/contract.md does not name the `{}` ending this module emits",
                ending.ending()
            );
        }

        // And the other direction: a spelling the document carries and nothing
        // emits is a promise nobody keeps. The contract lists them in one
        // clause, so the clause is read and its backticked tokens compared with
        // the set above rather than the whole document searched.
        let clause = contract
            .split_once("carrying `ending` —")
            .expect("the contract lists the endings `body-not-drafted` carries")
            .1
            .split_once("— and `detail`")
            .expect("the clause ends where the detail begins")
            .0;
        let listed: Vec<&str> = clause.split('`').skip(1).step_by(2).collect();
        assert_eq!(
            listed,
            endings
                .iter()
                .map(Undrafted::ending)
                .collect::<Vec<&'static str>>(),
            "the contract's endings are not the ones this module emits"
        );

        // The sentences a reader is given are each the ending's own, so two
        // endings cannot arrive under one set of words.
        let why: std::collections::BTreeSet<String> = endings.iter().map(Undrafted::why).collect();
        assert_eq!(why.len(), endings.len(), "two endings say the same thing");
    }

    /// The README summarises the same set, so it is gated the same way.
    ///
    /// It is a third copy of the endings — the enum, the contract, and the
    /// user-facing prose — and the first two already hold each other. Left
    /// ungated the README is the one that goes quietly stale: nothing compiles
    /// it, and a reader meeting an ending it does not list has no way to know
    /// which of the two is behind.
    #[test]
    fn the_readmes_ending_summary_is_the_set_this_module_emits() {
        let raw = std::fs::read_to_string(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("README.md"),
        )
        .expect("the README ships");
        // Wrapped prose, so match on its words rather than its line breaks.
        let readme = raw.split_whitespace().collect::<Vec<_>>().join(" ");
        let clause = readme
            .split_once("under one of three endings —")
            .expect("the README summarises the endings a drafting dispatch can reach")
            .1
            .split_once("— and the node's own settlement")
            .expect("the clause ends where the settlement's own half begins")
            .0;
        let listed: Vec<&str> = clause.split('`').skip(1).step_by(2).collect();
        assert_eq!(
            listed,
            [
                Undrafted::Dispatch(String::new()),
                Undrafted::SchemaRefused,
                Undrafted::Bodyless,
            ]
            .iter()
            .map(Undrafted::ending)
            .collect::<Vec<&'static str>>(),
            "the README's endings are not the ones this module emits"
        );
    }

    /// The literals the drafting task is composed from, and the environment
    /// names every dispatch carries, are exactly what divergence entry 69 names.
    ///
    /// Private vocabulary, so `tests/contract.rs` cannot reach it and the entry
    /// is the only place it is written down beside the code — and the consumer
    /// host reads each literal out of this binary to hold its own drafter to the
    /// same prompt, so one reworded here without the record moving is a prompt
    /// two hosts no longer share. Held both ways: the entry's words are the
    /// constants, and the composed task carries each of them where the entry
    /// says it does.
    #[test]
    fn the_drafting_task_and_the_dispatch_environment_are_what_the_divergence_record_names() {
        let record = std::fs::read_to_string(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("docs/contract-divergences.md"),
        )
        .expect("the divergence record ships");
        let entry = record
            .split("\n## ")
            .find(|entry| entry.starts_with("69."))
            .expect("the record still carries entry 69");
        let block: serde_json::Value = entry
            .split("```json")
            .nth(1)
            .and_then(|rest| rest.split("```").next())
            .and_then(|block| serde_json::from_str(block).ok())
            .expect("entry 69 carries the json block this test drives");

        let task = &block["drafting_task"];
        for (key, constant) in [
            ("opening", DRAFTING_TASK),
            ("change_request_heading", CHANGE_REQUEST_HEADING),
            ("held_as_draft_line", HELD_AS_DRAFT_LINE),
            ("description_heading", DESCRIPTION_HEADING),
            ("no_description", NO_DESCRIPTION),
            ("worker_transcript_heading", WORKER_TRANSCRIPT_HEADING),
        ] {
            assert_eq!(
                task[key].as_str(),
                Some(constant),
                "entry 69's `{key}` is not the literal this build composes with"
            );
        }
        let environment: Vec<String> =
            serde_json::from_value(block["environment"].clone()).expect("entry 69 names the names");
        assert_eq!(
            environment,
            vec![
                crate::agentgraph::SESSION_ENV.to_string(),
                crate::agentgraph::RUNS_DIR_ENV.to_string()
            ],
            "entry 69 names environment variables this build does not compose"
        );

        // And the composition itself, in the order the entry states: a session
        // holding a change request gets every section, and one holding none
        // gets the opening, the task, and the transcript alone.
        let node = lifecycle(None);
        let held = onevcs::SessionChange {
            url: onevcs::Url::parse("https://github.com/owner/service/pull/7").expect("a url"),
            id: onevcs::ChangeId("7".to_owned()),
            base: "main".to_owned(),
            draft: true,
            title: "wip: the worker's".to_owned(),
            body: String::new(),
        };
        let with = drafting_task(&node, "run-1", Some(&held), None, None);
        let without = drafting_task(&node, "run-1", None, None, None);
        assert!(with.starts_with(DRAFTING_TASK) && without.starts_with(DRAFTING_TASK));
        let positions: Vec<usize> = [
            DRAFTING_TASK,
            CHANGE_REQUEST_HEADING,
            HELD_AS_DRAFT_LINE,
            DESCRIPTION_HEADING,
            NO_DESCRIPTION,
            WORKER_TRANSCRIPT_HEADING,
        ]
        .iter()
        .map(|literal| {
            with.find(literal)
                .unwrap_or_else(|| panic!("the composed task lacks {literal:?}:\n{with}"))
        })
        .collect();
        assert!(
            positions.windows(2).all(|pair| pair[0] < pair[1]),
            "the sections are out of order:\n{with}"
        );
        assert!(with.contains(&format!(
            "{CHANGE_REQUEST_HEADING}\n{}\n{HELD_AS_DRAFT_LINE} yes",
            held.url
        )));
        assert!(with.contains("`onepipeline transcript run-1 service`"));
        assert!(
            !without.contains(CHANGE_REQUEST_HEADING)
                && without.contains(WORKER_TRANSCRIPT_HEADING),
            "a session holding no change request was shown one:\n{without}"
        );
        // The described body goes in verbatim, and a worker that left one is not
        // told it left none.
        let described = drafting_task(
            &node,
            "run-1",
            Some(&onevcs::SessionChange {
                body: "## What\nHalf written.".to_owned(),
                draft: false,
                ..held
            }),
            None,
            None,
        );
        assert!(described.contains(&format!("{DESCRIPTION_HEADING}\n## What\nHalf written.")));
        assert!(described.contains(&format!("{HELD_AS_DRAFT_LINE} no")));
        assert!(!described.contains(NO_DESCRIPTION));
    }

    /// A branch level with its base settles on whether this dispatch wrote a
    /// commit, and on the declaration, rather than on the ahead-count alone.
    ///
    /// The three situations `level_branch_settlement` tells apart, driven through
    /// the real function on a session's own reading. The two the engine reaches
    /// end to end — an empty branch nothing declared, and a branch the base took
    /// — are `tests/e2e/lifecycle.rs`'s; the declared one is held here, because
    /// the engine settles a declared node before any dispatch and only a direct
    /// `execute` can put one in front of this arm.
    #[test]
    fn a_level_branch_settles_on_the_commit_and_the_declaration_rather_than_the_count() {
        let level = |wrote: crate::vcs::Wrote| crate::vcs::LevelBranch {
            branch: "work/service".into(),
            base: "origin/main".into(),
            wrote,
        };
        let (nothing, a_commit) = (
            crate::vcs::Wrote::Nothing,
            crate::vcs::Wrote::ACommitTheBaseCarries,
        );
        let settled = |node: &Node, level: &crate::vcs::LevelBranch| match level_branch_settlement(
            node, level, None,
        ) {
            Attempt::Settled(settlement) => *settlement,
            Attempt::Preserving(_) | Attempt::Exhausted(_) => {
                panic!("a level branch is an answer, not an attempt")
            }
        };
        let node = lifecycle(None);

        // Nothing declared and nothing committed: the modelling error, named.
        let empty = settled(&node, &level(nothing));
        assert_eq!(empty.status, NodeStatus::Failed);
        assert_eq!(empty.outcome.as_deref(), Some(engine::EMPTY_BRANCH));
        assert_eq!(empty.branch.as_deref(), Some("work/service"));
        let detail = empty.detail.expect("the settlement says why");
        for claim in [
            "compared against origin/main: work/service carries nothing it does not",
            "committed nothing",
            "does not declare `expects_no_diff`",
            "nothing was drafted or published",
            "retry the node with `expects_no_diff: true`",
        ] {
            assert!(detail.contains(claim), "{detail}");
        }

        // The base already carries a commit the dispatch wrote: the second
        // reading of `no-changes`, and a success whatever the node declares.
        for declared in [false, true] {
            let node = Node {
                expects_no_diff: declared,
                ..node.clone()
            };
            let carried = settled(&node, &level(a_commit));
            assert_eq!(carried.status, NodeStatus::Done, "declared: {declared}");
            assert_eq!(carried.outcome.as_deref(), Some(engine::NO_CHANGES));
            let detail = carried
                .detail
                .expect("the settlement says what it compared");
            assert!(detail.contains("compared against origin/main"), "{detail}");
            assert!(
                detail.contains("already carries what this dispatch committed"),
                "{detail}"
            );
        }

        // Declared, and nothing committed: the first reading, as documented.
        let declared = settled(
            &Node {
                expects_no_diff: true,
                ..node
            },
            &level(nothing),
        );
        assert_eq!(declared.status, NodeStatus::Done);
        assert_eq!(declared.outcome.as_deref(), Some(engine::NO_CHANGES));
        assert_eq!(
            declared.detail.as_deref(),
            Some("compared against origin/main: work/service carries nothing it does not")
        );
        // The branch the caller knew wins over the one the read named.
        let named =
            match level_branch_settlement(&lifecycle(None), &level(nothing), Some("kept".into())) {
                Attempt::Settled(settlement) => settlement.branch,
                Attempt::Preserving(_) | Attempt::Exhausted(_) => unreachable!(),
            };
        assert_eq!(named.as_deref(), Some("kept"));
    }

    /// A workstream refuses before it cuts a branch.
    ///
    /// The step's declaration is one no dispatch can run under, and it is found
    /// while the node is still a document: nothing here opens a session, so the
    /// refusal cannot leave commits on a branch for a node that was never going
    /// to finish. `execute` reports it through the arm a step cycle already
    /// takes.
    #[test]
    fn a_step_whose_budget_no_dispatch_can_run_under_stops_the_workstream() {
        let node = Node {
            id: "service".into(),
            repo: Some("owner/service".into()),
            steps: Some(vec![
                Step {
                    max_turns: Some(45),
                    ..step("implement", &[])
                },
                Step {
                    max_turns: Some(0),
                    ..step("review", &["implement"])
                },
            ]),
            ..Node::default()
        };
        let why = dispatchable_steps(&node)
            .expect_err("a step that can take no turn is not dispatchable");
        assert!(why.contains("node 'service': step 'review':"), "{why}");
        assert!(why.contains("no turn at all"), "{why}");

        // And the workstream itself stops there. The repository is one nothing
        // has registered, so if this refusal came any later the failure would be
        // `onevcs`'s — which is the same as saying a branch would already exist
        // for a node that was never going to finish. The executor is the real
        // one for the same reason: a regression here would go looking for
        // `oneagentgraph` rather than quietly running the step.
        let (tx, rx) = std::sync::mpsc::channel();
        let engine::Ending::Settled(settlement) = execute(
            &crate::executor::LocalExecutor,
            &RunPaths::under(std::path::Path::new("/nowhere"), "demo"),
            &Launch {
                node_graph: "graphs/node-scope.yaml".into(),
                ..Launch::default()
            },
            &node,
            &[],
            None,
            Course::Work,
            &crate::executor::CancellationToken::new(),
            &tx,
            &engine::EndedDispatches::none(),
            None,
        ) else {
            panic!("the refusal comes before any session is asked for")
        };
        assert_eq!(settlement.status, NodeStatus::Failed);
        assert_eq!(settlement.outcome.as_deref(), Some("invalid-node"));
        let detail = settlement.detail.expect("the settlement says why");
        assert!(detail.contains("step 'review'"), "{detail}");
        assert!(detail.contains("no turn at all"), "{detail}");
        assert_eq!(
            rx.try_iter().count(),
            0,
            "a workstream that could not dispatch a step opened a session anyway"
        );

        // The step that *can* run keeps the budget it declared, narrowed.
        let node = Node {
            steps: Some(vec![Step {
                max_turns: Some(45),
                ..step("implement", &[])
            }]),
            ..node
        };
        let dispatchable = dispatchable_steps(&node).expect("45 is a budget a step can run under");
        assert_eq!(
            dispatchable[0].1.max_turns,
            std::num::NonZeroU32::new(45),
            "the step's own budget did not survive the conversion"
        );
    }

    /// A spent budget asks about the conflict only where the last refusal is that
    /// conflict and some dispatch was handed it — not where the worker concluded
    /// it and the publication then failed for something else, and not where no
    /// dispatch was ever handed one.
    #[test]
    fn a_spent_budget_asks_only_about_a_conflict_still_standing() {
        let node = Node {
            id: "service".into(),
            ..Node::default()
        };
        let ended = |outcome| Preserved {
            branch: "feat/service".into(),
            outcome,
            reason: "sync conflict".into(),
            evidence: Vec::new(),
            body_aside: None,
            tip: crate::vcs::SessionTip::Unknown,
            handed: Some(onevcs::OpenConflict {
                paths: vec!["a.md".into()],
                base_commit: "b".repeat(40),
                branch_tip: "t".repeat(40),
            }),
            armed: None,
            armed_before: None,
        };
        let mut conflicted = Conflicted::default();
        let never = conflicted.unconverged(&node, &ended(crate::vcs::Preserving::SyncConflict));
        assert!(never.is_none(), "nothing was counted yet");

        conflicted.read(&ended(crate::vcs::Preserving::SyncConflict));
        conflicted.read(&ended(crate::vcs::Preserving::SyncConflict));
        let asked = conflicted
            .unconverged(&node, &ended(crate::vcs::Preserving::SyncConflict))
            .expect("a conflict still standing is asked about");
        assert_eq!(asked.dispatched, 2);
        assert_eq!(asked.paths, vec!["a.md".to_owned()]);
        assert_eq!(asked.branch, "feat/service");

        assert!(conflicted
            .unconverged(&node, &ended(crate::vcs::Preserving::ChecksFailed))
            .is_none());
    }

    fn step(id: &str, deps: &[&str]) -> Step {
        Step {
            id: id.into(),
            persona: Some("engineer".into()),
            task: Some("## What\ndo it".into()),
            deps: deps.iter().map(|d| (*d).to_string()).collect(),
            ..Step::default()
        }
    }

    fn lifecycle(steps: Option<Vec<Step>>) -> Node {
        Node {
            id: "service".into(),
            repo: Some("owner/repo".into()),
            persona: steps.is_none().then(|| "engineer".into()),
            task: steps.is_none().then(|| "## What\nship".into()),
            steps,
            ..Node::default()
        }
    }

    #[test]
    fn steps_run_serially_in_topological_order() {
        let node = lifecycle(Some(vec![
            step("publish", &["review"]),
            step("implement", &[]),
            step("review", &["implement"]),
        ]));
        let order: Vec<String> = ordered_steps(&node)
            .expect("the steps order")
            .into_iter()
            .map(|s| s.id)
            .collect();
        assert_eq!(order, vec!["implement", "review", "publish"]);
    }

    #[test]
    fn steps_with_a_cycle_are_reported_rather_than_run_in_some_order() {
        let node = lifecycle(Some(vec![step("a", &["b"]), step("b", &["a"])]));
        let message = ordered_steps(&node).unwrap_err();
        assert!(message.contains("dependency cycle"), "{message}");
    }

    #[test]
    fn a_lifecycle_node_with_no_steps_is_one_implicit_step() {
        let node = lifecycle(None);
        let steps = ordered_steps(&node).expect("one implicit step");
        assert_eq!(steps.len(), 1);
        assert_eq!(steps[0].id, "service");
        assert_eq!(steps[0].persona.as_deref(), Some("engineer"));
    }

    /// The record a follow ended one read short of, relayed exactly once — and
    /// counted against **its own** stream.
    ///
    /// The window this covers is inside a library call now — closing a session
    /// flips its record and only then writes `session-closed`, and the follow
    /// reads and only then asks whether the session closed — so it cannot be
    /// forced from an e2e the way a delayed subprocess once could. This is the
    /// arithmetic that makes "once" true either way, held on its own.
    ///
    /// Two streams rather than one, because reading a session hands back two:
    /// its own records, and the identity's release records that name its
    /// landing, numbered in a series of their own over every session in that
    /// repository. Under one mark over both, a release numbered higher than the
    /// session had reached would hide the session's next record — a relayed
    /// record lost, silently.
    #[test]
    fn relays_only_what_the_follow_did_not_counting_each_stream_on_its_own() {
        let wrote = |stream: &str, seq: u64| Envelope {
            v: crate::event::ENVELOPE_VERSION,
            ts: "2026-01-01T00:00:00.000Z".into(),
            stream: stream.to_owned(),
            seq,
            source: crate::event::Source::Vcs,
            kind: crate::event::EventKind("session-closed".into()),
            dimensions: Default::default(),
            labels: Labels::default(),
            payload: serde_json::Map::new(),
            artifacts: Vec::new(),
        };
        let session: Vec<Envelope> = (1..=4).map(|seq| wrote("s-1", seq)).collect();

        // A follow that reached the third record leaves the tail and nothing
        // else: re-reading the whole stream would put the first three in twice.
        let mut reached = crate::vcs::Watermarks::default();
        for envelope in &session[..3] {
            reached.reached(envelope);
        }
        let tail = beyond(session.clone(), &reached);
        assert_eq!(tail.iter().map(|e| e.seq).collect::<Vec<_>>(), vec![4]);

        // A follow that ended having relayed everything leaves nothing.
        reached.reached(&session[3]);
        assert!(beyond(session.clone(), &reached).is_empty());

        // A release the same read handed back is another stream's record, so a
        // mark four records into the session's says nothing about it.
        let released = wrote("releases-0a1b2c3d4e5f", 2);
        assert_eq!(
            beyond(vec![released.clone()], &reached)
                .iter()
                .map(|e| e.stream.clone())
                .collect::<Vec<_>>(),
            vec!["releases-0a1b2c3d4e5f".to_owned()],
            "a release was hidden by how far the session's own stream had got"
        );
        // And once it has been relayed, the session's tail is still relayable
        // from the mark it stands at rather than from that release's.
        reached.reached(&released);
        assert!(beyond(vec![released], &reached).is_empty());
        assert_eq!(
            beyond(vec![wrote("s-1", 5)], &reached)
                .iter()
                .map(|e| e.seq)
                .collect::<Vec<_>>(),
            vec![5]
        );

        // And a follow that relayed nothing at all leaves the whole stream,
        // which is a stream still to read rather than a stream that held
        // nothing.
        assert_eq!(
            beyond(session, &crate::vcs::Watermarks::default())
                .iter()
                .map(|e| e.seq)
                .collect::<Vec<_>>(),
            vec![1, 2, 3, 4]
        );
    }

    /// A terminator written after the follow ended still reaches the merged
    /// store, and a session that never writes one is **said** rather than left as
    /// a hole in it.
    ///
    /// Driven against the stream **file**, because that is what decides: no
    /// journey can make a real close write its terminator late or not at all. The
    /// sibling is not doubled — the reader under test is its own.
    ///
    /// One test for all three cases: `ONEVCS_HOME` is process-global.
    #[test]
    fn a_session_whose_terminator_arrives_late_still_relays_it_and_one_with_none_says_so() {
        let _home = crate::vcs::scratch_home_held();
        let root =
            std::env::temp_dir().join(format!("onepipeline-terminator-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("streams")).expect("a scratch state root");
        std::env::set_var("ONEVCS_HOME", &root);

        let record = |token: &str, seq: u64, kind: &str| {
            serde_json::json!({
                "v": crate::event::ENVELOPE_VERSION,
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
        let path = |token: &str| root.join("streams").join(format!("{token}.ndjson"));
        let write = |token: &str, body: &str| {
            std::fs::write(path(token), body).expect("the stream is written");
        };
        // What the loop put in the merged store, in the order it put it there —
        // which is where a record relayed twice shows up as well as one lost.
        let relayed = |rx: &std::sync::mpsc::Receiver<Message>| {
            let mut kinds = Vec::new();
            while let Ok(message) = rx.try_recv() {
                if let Message::Event(envelope) = message {
                    kinds.push(envelope.kind.0.clone());
                }
            }
            kinds
        };
        let end = |token: &str, tx: &Sender<Message>| {
            end_session(
                None,
                tx,
                Some(&onevcs::SessionToken(token.to_owned())),
                &Labels::default(),
                None,
            );
        };

        // A stream that already carries its terminator is read once and answered
        // on: the wait below must cost an ordinary settlement nothing.
        let closed = "s-terminated";
        write(
            closed,
            &format!(
                "{}\n{}\n",
                record(closed, 1, "push"),
                record(closed, 2, "session-closed")
            ),
        );
        let (tx, rx) = std::sync::mpsc::channel();
        let began = Instant::now();
        end(closed, &tx);
        assert_eq!(relayed(&rx), vec!["push", "session-closed"]);
        assert!(
            began.elapsed() < TERMINATOR_GRACE,
            "a session that had already ended was waited on anyway"
        );

        // A terminator the first read did not find. Before this it was lost: the
        // one read had been made, and nothing afterwards reads a session's stream.
        let late = "s-latelyclosed";
        let pushed = record(late, 1, "push");
        let ended = record(late, 2, "session-closed");
        write(late, &format!("{pushed}\n"));
        let writing = {
            let path = path(late);
            std::thread::spawn(move || {
                std::thread::sleep(TERMINATOR_POLL * 2);
                std::fs::write(&path, format!("{pushed}\n{ended}\n"))
                    .expect("the terminator is written");
            })
        };
        let (tx, rx) = std::sync::mpsc::channel();
        end(late, &tx);
        writing.join().expect("the writer finishes");
        assert_eq!(
            relayed(&rx),
            vec!["push", "session-closed"],
            "a terminator written after the first read never reached the merged store"
        );

        // And one that never arrives: bounded, so a node cannot hang on its own
        // cleanup, and the records before it relayed exactly once however many
        // reads the wait made.
        let never = "s-neverclosed";
        write(never, &format!("{}\n", record(never, 1, "push")));
        let (tx, rx) = std::sync::mpsc::channel();
        let began = Instant::now();
        end(never, &tx);
        assert!(
            began.elapsed() >= TERMINATOR_GRACE,
            "the wait for a terminator gave up early"
        );
        assert_eq!(
            relayed(&rx),
            vec!["push"],
            "a re-read handed the same record back a second time"
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_step_ordering_ignores_a_dependency_on_something_outside_the_node() {
        let node = lifecycle(Some(vec![step("only", &["elsewhere"])]));
        let steps = ordered_steps(&node).expect("an outside reference does not deadlock");
        assert_eq!(steps.len(), 1);
    }

    /// The `title_check` verdicts and the net diff's cap entry 121 states are the
    /// ones a rework's publication reads and shows.
    #[test]
    fn the_title_check_and_the_net_diff_cap_are_entry_121s() {
        let record = include_str!("../docs/contract-divergences.md");
        let block: serde_json::Value = record
            .split("\n## ")
            .find(|entry| entry.starts_with("121."))
            .and_then(|entry| entry.split("```json").nth(1))
            .and_then(|rest| rest.split("```").next())
            .map(|block| serde_json::from_str(block).expect("entry 121's block is JSON"))
            .expect("the record carries entry 121's block");
        assert_eq!(
            block["net_diff_cap_bytes"],
            serde_json::json!(crate::vcs::NET_DIFF_CAP)
        );
        assert_eq!(
            title_check_of(Some(&block["title_check"])),
            Ok(TitleCheck::Replaced(
                "feat(reader): retry a failed plan read".to_owned()
            ))
        );
        for verdict in block["title_check_verdicts"]
            .as_array()
            .expect("the verdicts")
        {
            let check = match verdict.as_str() {
                Some("keeps") => serde_json::json!({"verdict": "keeps"}),
                _ => serde_json::json!({"verdict": verdict, "title": "fix: x"}),
            };
            assert!(title_check_of(Some(&check)).is_ok(), "{verdict}");
        }
        // Closed: a field it does not declare, a `keeps` naming a title, a
        // `replaced` naming none, and a verdict that is not a word are refused.
        for refused in [
            serde_json::json!({"verdict": "keeps", "because": "it does"}),
            serde_json::json!({"verdict": "keeps", "title": "fix: x"}),
            serde_json::json!({"verdict": "replaced"}),
            serde_json::json!({"verdict": 7}),
            serde_json::json!({"verdict": "replaced", "title": 7}),
            serde_json::json!("keeps"),
        ] {
            assert!(title_check_of(Some(&refused)).is_err(), "{refused}");
        }
        assert!(title_check_of(Some(&serde_json::json!({"verdict": "maybe"}))).is_err());
        assert!(title_check_of(None).is_err());
        assert!(title_check_of(Some(
            &serde_json::json!({"verdict": "replaced", "title": "nope"})
        ))
        .is_err());
    }
}
