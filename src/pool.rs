//! The sibling's worktree pool, as the scheduler reads it.
//!
//! `onevcs` keeps warm worktree slots per identity and admits sessions past them
//! up to an overflow bound, both sized by the host in its `workspaces.yml`. A
//! finite overflow means an identity can be **full**, and a session open against
//! a full identity is refused with [`onevcs::Error::PoolExhausted`] rather than
//! made to wait. Nothing about git enters here — every call is the linked
//! library's — and this crate adds no vocabulary of its own: the pool, the
//! overflow, the bound and what `0` and `unlimited` mean are the sibling's.
//!
//! What the scheduler does with that is three things. **Before** a queued
//! lifecycle node comes forward it asks [`onevcs::workspace_capacity`] with the
//! same request the dispatch would open with, and holds the node under
//! [`WorkspaceHold`] rather than dispatching into a refusal — a dispatch that
//! went ahead would spend the node's whole boundary budget on refusals and
//! settle it `failed` for a host being busy. The read is **advisory**: a read
//! that fails holds nothing, because `open` is authoritative and refuses on its
//! own account. **After** a refusal the read could not foresee — the race
//! between the read and the open, which nothing closes — the node is handed back
//! to the queue at no cost, and held on the refusal's own reading until the
//! next paced re-read; a re-dispatch refused this way keeps what it stood on,
//! which [`Workspaces::resuming`] hands back to the dispatch that resumes it,
//! so no refusal on any attempt of any node settles it or spends a boundary
//! attempt. And **while** any node is held, the wait is surfaced
//! non-blocking on the cadence a release wait is, and capacity is re-read on a
//! paced timer as well as on every pass: a session another run closes is not an
//! event this run sees.
//!
//! A node reopening the directory an earlier session worked in is held as well
//! while a dispatch of **this run** still in flight opened its session there,
//! whatever the read says. That dispatch closes its session before it leaves
//! flight, and its close returns the slot before it has finished tearing the
//! checkout down: a read in that window finds the slot free, and an open in it is
//! refused as an error no class marks as the host's, which would settle the node
//! `failed`. Held until the dispatch leaves flight, the node is asked again only
//! once the close is over.
//!
//! The hold sits **beside** the executor's host-wide `capacity()` — slots, load,
//! memory — and is never folded into it: one is what this host can run, the
//! other is what one repository identity can place.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use onevcs::{
    Bound, Ineligibility, IneligibleSlot, SessionRequest, SessionToken, WorkspaceCapacity,
};
use serde_json::{json, Value};

use crate::channel::Surface;
use crate::error::Result;
use crate::journal::Journal;
use crate::ledger::RunPaths;

/// The kind a held node's wait is surfaced under.
pub const WAIT_SURFACE_KIND: &str = "workspace-wait";

/// The word a `node-requeued` record carries for a node the identity's pool
/// refused a session to.
pub const EXHAUSTED_REASON: &str = "workspace-exhausted";

/// The word a `node-held` entry carries for this hold.
pub(crate) const HOLD_KIND: &str = "workspace";

/// The `node-requeued` a refused open is recorded as, in the shape the
/// divergence record fixes: the reason, the sibling's own account bounded as
/// every payload text is, and — for a re-dispatch that keeps its pin through
/// the queue — the branch the wait is against and the attempt it interrupted.
/// A first attempt has no pin and its record carries neither.
pub(crate) fn requeue_payload(
    because: &str,
    pinned: Option<(&str, std::num::NonZeroU32)>,
) -> serde_json::Map<String, Value> {
    let mut payload = crate::journal::payload(&[
        ("reason", json!(EXHAUSTED_REASON)),
        ("detail", json!(crate::engine::bounded(because))),
    ]);
    if let Some((branch, attempt)) = pinned {
        payload.insert("branch".to_owned(), json!(branch));
        payload.insert("attempt".to_owned(), json!(attempt));
    }
    payload
}

/// The environment variable bounding how often a held node's identity is
/// re-read for capacity when nothing else has moved.
pub const POLL_ENV: &str = "ONEPIPELINE_WORKSPACE_POLL_SECONDS";

/// How often a held node's identity is re-read when nothing overrides it.
///
/// A minute, and never longer — the bound every other answer the loop owes on a
/// clock is held to, and the same one the release watch's probe runs under. The
/// read is a survey of the identity's own records on this host, so it costs no
/// process and no network; what paces it is that a session another run closes
/// is not an event this run sees, and a re-read is how it finds out.
pub const DEFAULT_POLL_SECONDS: u64 = 60;

/// What a `workspace` hold carries: the identity's capacity as it was read.
///
/// The read's own numbers and nothing derived from them — a reader working out
/// why a node is waiting wants the pool the request resolved to, how many slots
/// exist and how many of those are idle or being maintained, and the overflow
/// bound with how much of it is spent. `in_use` is not carried because the
/// three that are, and `slots`, already say it; the holders themselves are the
/// sibling's to name, which the surface says how to ask for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct WorkspaceHold {
    /// The identity key the request resolved to.
    pub identity: String,
    /// The pool size the request resolves to.
    pub pool: u32,
    /// How many slots exist, whatever their state.
    pub slots: u32,
    /// How many of them are idle.
    pub idle: u32,
    /// How many a live maintenance run claims.
    pub maintaining: u32,
    /// The overflow bound the request resolves to.
    pub overflow: Bound,
    /// How many sessions of the identity are open under `runs/`, which is what
    /// the overflow bound counts.
    pub overflow_in_use: u32,
}

impl WorkspaceHold {
    /// The hold one capacity reading stands for.
    pub(crate) fn of(capacity: &WorkspaceCapacity) -> Self {
        Self {
            identity: capacity.identity.clone(),
            pool: capacity.pool,
            slots: capacity.slots,
            idle: capacity.idle,
            maintaining: capacity.maintaining,
            overflow: capacity.overflow,
            overflow_in_use: capacity.overflow_in_use,
        }
    }

    /// The `node-held` entry, as the divergence record fixes it: the bound is
    /// the sibling's own spelling, `"unlimited"` or the number.
    pub(crate) fn payload(&self) -> Value {
        json!({
            "kind": HOLD_KIND,
            "identity": self.identity,
            "pool": self.pool,
            "slots": self.slots,
            "idle": self.idle,
            "maintaining": self.maintaining,
            "overflow": self.overflow,
            "overflow_in_use": self.overflow_in_use,
        })
    }

    /// One `node-held` entry read back, or `None` for an entry that is not
    /// this hold or that this build cannot read whole.
    pub(crate) fn of_payload(entry: &Value) -> Option<Self> {
        if entry.get("kind")?.as_str()? != HOLD_KIND {
            return None;
        }
        let count = |key: &str| -> Option<u32> { u32::try_from(entry.get(key)?.as_u64()?).ok() };
        Some(Self {
            identity: entry.get("identity")?.as_str()?.to_owned(),
            pool: count("pool")?,
            slots: count("slots")?,
            idle: count("idle")?,
            maintaining: count("maintaining")?,
            overflow: serde_json::from_value(entry.get("overflow")?.clone()).ok()?,
            overflow_in_use: count("overflow_in_use")?,
        })
    }

    /// The numbers, on one line, as a view and the surface both say them.
    pub(crate) fn describe(&self) -> String {
        format!(
            "pool {} ({} slot(s): {} idle, {} maintaining), overflow {} with {} in use",
            self.pool, self.slots, self.idle, self.maintaining, self.overflow, self.overflow_in_use
        )
    }
}

/// One capacity reading a node is held on: the hold it records, and the idle slots the
/// reading would not let this node's request take, each with the sibling's reason.
///
/// The slots are beside the hold rather than in it because the `workspace` entry is
/// fixed by the contract to the reading's numbers, and a hold is diffed pass to pass
/// against the entry it wrote: what the slots add is said in the `workspace-wait` text,
/// where the numbers already are.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Reading {
    pub hold: WorkspaceHold,
    /// Every slot nobody is in that `hold.idle` does not count, which only the text says.
    pub ineligible: Vec<IneligibleSlot>,
}

impl Reading {
    pub(crate) fn of(capacity: &WorkspaceCapacity) -> Self {
        Self {
            hold: WorkspaceHold::of(capacity),
            ineligible: capacity.ineligible.clone(),
        }
    }
}

/// The idle slots a held node's request cannot take, as the `workspace-wait` text says
/// them: `None` where the reading names none.
fn unusable(ineligible: &[IneligibleSlot]) -> Option<String> {
    if ineligible.is_empty() {
        return None;
    }
    let each: Vec<String> = ineligible
        .iter()
        .map(|slot| {
            let why = match &slot.reason {
                Ineligibility::OtherLender { execution_checkout } => format!(
                    "bound to another execution checkout, {}",
                    execution_checkout.display()
                ),
                // llmlint: ignore-block[changed_behavior_has_e2e] these three render the same typed
                // reading the `OtherLender` arm above does, through the one function
                // `lifecycle::a_node_held_beside_an_idle_slot_it_cannot_take_is_told_which_slot_and_why`
                // drives end to end, and none of them can be put on a hold through an interface:
                // `onevcs` refuses to close a session a process still works in, so a slot is passed
                // over for one only when a session's record ended without a close, and a broken
                // slot is counted by `admits` and `admitted`, so it never holds a node itself.
                // `pool::tests::the_wait_surface_names_each_slot_the_request_cannot_take_and_why`
                // holds each word.
                Ineligibility::HeldByProcess { pids } => format!(
                    "held by a live process ({})",
                    pids.iter()
                        .map(|pid| format!("pid {pid}"))
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
                Ineligibility::Broken { detail } => {
                    format!("broken, recreated by the open that takes it — {detail}")
                }
                Ineligibility::NoLender { detail } => {
                    format!("broken with no lender, recreated by the open that takes it — {detail}")
                }
            };
            // llmlint: ignore-end[changed_behavior_has_e2e]
            format!("slot {}: {why}", slot.number)
        })
        .collect();
    Some(each.join("; "))
}

/// Whether one node's session would be placed now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Admission {
    /// It would: the dispatch goes ahead, and this pass has counted it.
    Admitted,
    /// It would not, on this reading: the node is held under it, and
    /// [`Workspaces::held`] carries the reading.
    Held,
    /// The identity could not be asked — unregistered, or a record that would
    /// not read. The dispatch goes ahead exactly as before there was a pool,
    /// because `open` is what decides and refuses on its own account, with the
    /// sibling's own reason.
    ///
    /// **Never a reading that found room.** The sibling refuses an unreadable
    /// session record rather than counting the slot it names as free, and this
    /// carries that refusal through rather than dropping it: the pass says what
    /// it could not read, on stderr, so a host whose sessions directory has gone
    /// is not a host whose pool reads have merely gone quiet.
    Unread,
}

/// What the loop knows about the workspaces its lifecycle nodes wait on.
///
/// One value for the whole run, threaded through the pass the way the release
/// watch is: the per-pass count of dispatches per identity, the nodes held and
/// why, the refusals still standing, and when each held node's wait was last
/// surfaced.
pub(crate) struct Workspaces {
    /// The nodes dispatched onto each identity whose session has not been seen
    /// to open yet, by node.
    ///
    /// A dispatch opens its session on its own thread, so the reading a second
    /// node of the same identity takes — in the same pass, or on the next one a
    /// second later — does not see the first's session yet, and two nodes
    /// leaving on one reading of a single free slot is exactly the refusal the
    /// read exists to prevent. So the loop keeps its own view of what it has
    /// placed and not yet seen placed, decrements the reading's `admits` by it,
    /// and trusts a reading whole only where it has nothing outstanding on that
    /// identity. An entry ends when the session's opening is relayed, or when
    /// the node leaves flight without one.
    placing: BTreeMap<String, String>,
    /// The directory the session of each dispatch of this run in flight opened in, by
    /// node: from the session's opening being relayed until the node leaves flight,
    /// which is after that session's close has finished.
    occupied: BTreeMap<String, PathBuf>,
    /// The directory each earlier session a reopening request names worked in, read
    /// off its record once it reads, by token.
    earlier: BTreeMap<SessionToken, PathBuf>,
    /// The nodes held this pass, and the reading each is held on.
    held: BTreeMap<String, WorkspaceHold>,
    /// The idle slots each node held this pass cannot take, where its reading named
    /// any: what its `workspace-wait` says beside the numbers.
    unusable: BTreeMap<String, Vec<IneligibleSlot>>,
    /// The nodes whose open the identity refused, held on the refusal's own
    /// reading until the next paced re-read comes due.
    ///
    /// A refusal is the newest thing known about the identity — newer than any
    /// read, since it is what the open met — so a pass that re-read straight
    /// away and found room would dispatch into the same refusal again, and a
    /// pass that found none would say what the refusal already said. Either
    /// way the next read is the paced one.
    refused: BTreeMap<String, (Instant, Reading)>,
    /// Where each refused re-dispatch stood, for the dispatch that resumes it.
    ///
    /// A first attempt refused has nothing behind it and is absent here: it
    /// resumes from the plan's own node. A later one is pinned to the branch
    /// the attempt before preserved, and the queue would not know to pin it
    /// there — so what the loop had in hand travels through the queue beside
    /// the hold, and the node leaves on it. Kept until the node leaves.
    resuming: BTreeMap<String, Box<crate::lifecycle::Continuation>>,
    /// When the identities were last read for a held node.
    read_at: Option<Instant>,
    /// How often a held node's identity is re-read.
    every: Duration,
    /// When each held node's wait is surfaced again, on the release hold's
    /// cadence.
    surfaced: crate::release::Resurfacing,
}

impl Workspaces {
    pub(crate) fn new() -> Self {
        Self {
            placing: BTreeMap::new(),
            occupied: BTreeMap::new(),
            earlier: BTreeMap::new(),
            held: BTreeMap::new(),
            unusable: BTreeMap::new(),
            refused: BTreeMap::new(),
            resuming: BTreeMap::new(),
            read_at: None,
            every: Duration::from_secs(poll_seconds()),
            surfaced: crate::release::Resurfacing::new(),
        }
    }

    /// Open a pass: forget the last pass's holds, and every placement whose
    /// node is no longer in flight. What is held this pass is decided by the
    /// reads this pass makes.
    pub(crate) fn begin_pass(&mut self, in_flight: impl Fn(&str) -> bool) {
        self.held.clear();
        self.unusable.clear();
        self.placing.retain(|node, _| in_flight(node));
        self.occupied.retain(|node, _| in_flight(node));
    }

    /// The session `node`'s dispatch opened, in `worktree`, has been seen: it is on
    /// the identity's own records now, so a reading counts it, and the directory is
    /// this run's until the node leaves flight.
    pub(crate) fn placed(&mut self, node: &str, worktree: Option<PathBuf>) {
        self.placing.remove(node);
        if let Some(worktree) = worktree {
            self.occupied.insert(node.to_owned(), worktree);
        }
    }

    /// Whether `node`'s session, asked for by `request`, would be placed now.
    ///
    /// Reads the identity fresh for every node asked — the pass is the unit of
    /// freshness, and a node held on a stale reading is a node held a pass too
    /// long — then applies this pass's own dispatches over the reading.
    pub(crate) fn admit(&mut self, node: &str, request: &SessionRequest) -> Admission {
        // A refusal the identity made stands until the paced re-read.
        if let Some((at, reading)) = self.refused.get(node) {
            if at.elapsed() < self.every {
                self.hold(node, reading.clone());
                return Admission::Held;
            }
            self.refused.remove(node);
        }
        let capacity = match crate::vcs::workspace_capacity(request) {
            Ok(capacity) => capacity,
            Err(why) => {
                eprintln!(
                    "onepipeline: cannot read what the '{}' workspace admits, so '{node}' is \
                     dispatched without that reading and its own open decides: {why}",
                    request.repo
                );
                return Admission::Unread;
            }
        };
        self.read_at = Some(Instant::now());
        let already = u32::try_from(
            self.placing
                .values()
                .filter(|identity| **identity == capacity.identity)
                .count(),
        )
        .unwrap_or(u32::MAX);
        // Asked whatever the reading says, so the earlier directory is read while
        // nothing is tearing it down.
        let reopens = self.reopens_occupied(node, request);
        // The reading is what the open would meet, so it is trusted whole where
        // the loop has nothing outstanding on the identity — a pinned branch an
        // open session already holds is admitted without a slot, and only the
        // reading knows that. Past that, what is left is the headroom the
        // reading counted, less what the loop has placed and not yet seen, and
        // nothing is placed where this run's own close may still be under way.
        let admitted =
            capacity.admitted && (already == 0 || capacity.admits.admits(already)) && !reopens;
        if !admitted {
            self.hold(node, Reading::of(&capacity));
            return Admission::Held;
        }
        self.placing.insert(node.to_owned(), capacity.identity);
        Admission::Admitted
    }

    /// Whether `request` reopens the directory a dispatch of this run other than
    /// `node`'s, still in flight, opened its session in: a reading cannot see that
    /// session's close still under way there. See the module note.
    ///
    /// The earlier session's directory is read off its record the first time the
    /// request is asked about, which is before anything of this run has worked there
    /// in all but a restored run, and kept. A record that will not read — as one does
    /// while its directory is being torn down — is read again on the next ask, and
    /// until it has read the request is held for as long as any dispatch of this run
    /// occupies a directory at all: at worst a pass behind the one that frees it.
    fn reopens_occupied(&mut self, node: &str, request: &SessionRequest) -> bool {
        let Some(token) = request.worktree_of.as_ref() else {
            return false;
        };
        if !self.earlier.contains_key(token) {
            if let Some(session) = crate::vcs::working_session(token) {
                self.earlier.insert(token.clone(), session.worktree);
            }
        }
        let mut others = self
            .occupied
            .iter()
            .filter(|(other, _)| other.as_str() != node)
            .map(|(_, worktree)| worktree);
        match self.earlier.get(token) {
            Some(earlier) => others.any(|worktree| worktree == earlier),
            None => others.next().is_some(),
        }
    }

    /// Hold `node` this pass on `reading`, its slots kept apart from the hold so the
    /// `workspace` entry the engine diffs stays the reading's numbers alone.
    fn hold(&mut self, node: &str, reading: Reading) {
        self.held.insert(node.to_owned(), reading.hold);
        if reading.ineligible.is_empty() {
            self.unusable.remove(node);
        } else {
            self.unusable.insert(node.to_owned(), reading.ineligible);
        }
    }

    /// `node`'s open was just refused: hold it on the reading taken after the
    /// refusal until the next paced read — where there is one; a read that
    /// failed holds nothing, and the node is queued again — and keep where it
    /// stood, for the dispatch that resumes it.
    pub(crate) fn refused(
        &mut self,
        node: &str,
        reading: Option<Reading>,
        resume: Option<Box<crate::lifecycle::Continuation>>,
    ) {
        if let Some(reading) = reading {
            self.refused
                .insert(node.to_owned(), (Instant::now(), reading));
        }
        match resume {
            Some(continuation) => self.resuming.insert(node.to_owned(), continuation),
            None => self.resuming.remove(node),
        };
    }

    /// Where `node` would resume from, left in place: what its next dispatch is composed
    /// from, for a reader that is not that dispatch — the plan-edit hook.
    pub(crate) fn pending(&self, node: &str) -> Option<&crate::lifecycle::Continuation> {
        self.resuming.get(node).map(std::convert::AsRef::as_ref)
    }

    /// Where `node` resumes from, taken for the dispatch about to leave on it:
    /// `None` for a node that starts from the plan's own node.
    pub(crate) fn resuming(&mut self, node: &str) -> Option<Box<crate::lifecycle::Continuation>> {
        self.resuming.remove(node)
    }

    /// The dispatch did not leave after all — the node was held — so what it
    /// would have resumed from is kept for the pass it does.
    pub(crate) fn keep_resuming(
        &mut self,
        node: &str,
        resume: Option<Box<crate::lifecycle::Continuation>>,
    ) {
        if let Some(continuation) = resume {
            self.resuming.insert(node.to_owned(), continuation);
        }
    }

    /// The nodes held this pass, and the reading each is held on.
    pub(crate) fn held(&self) -> &BTreeMap<String, WorkspaceHold> {
        &self.held
    }

    /// How long the loop may wait before a held identity is due to be re-read.
    ///
    /// `Duration::MAX` where nothing is held, so a run with no pool business
    /// waits on the channel alone.
    pub(crate) fn next_read(&self) -> Duration {
        if self.held.is_empty() && self.refused.is_empty() {
            return Duration::MAX;
        }
        let until = |since: Instant| self.every.saturating_sub(since.elapsed());
        let refusals = self.refused.values().map(|(at, _)| until(*at));
        let reads = self.read_at.map(until).into_iter();
        refusals.chain(reads).min().unwrap_or(Duration::ZERO)
    }

    /// Surface every held node's wait that is due, and forget the nodes no
    /// longer held so a wait that ends is not repeated after it.
    ///
    /// Non-blocking, on the cadence a release wait is surfaced at — queued when
    /// the hold begins and when its reading changes, and an unchanged one again
    /// only once the last is read, on [`crate::release::Resurfacing`]'s
    /// doubling interval. What changes is the hold's reading, the identity and
    /// its numbers, which carry no clock. The hold is
    /// the scheduler's, and a blocking surface would hold the same subtree
    /// twice while reading, in every planner view, as a decision somebody has to
    /// answer before the run can move. This one is a report — the decision it
    /// informs is whether to keep waiting, close a session somewhere, or resize
    /// the identity.
    pub(crate) fn surface_waits(&mut self, paths: &RunPaths, journal: &mut Journal) -> Result<()> {
        for (node, hold) in &self.held {
            let content = format!("{}\u{1f}{}", hold.identity, hold.describe());
            if !self.surfaced.due(paths, node, &content) {
                continue;
            }
            let unusable = self.unusable.get(node).and_then(|slots| unusable(slots));
            let surface = wait_surface(node, hold, unusable.as_deref());
            let queued = crate::engine::raised(paths, journal, surface)?;
            self.surfaced.queued(node, content, &queued);
        }
        let held = &self.held;
        self.surfaced.retain(|node| held.contains_key(node));
        Ok(())
    }
}

/// The surface a held node's wait raises, naming beside the numbers each idle slot its
/// request cannot take and why.
fn wait_surface(node: &str, hold: &WorkspaceHold, unusable: Option<&str>) -> Surface {
    let unusable = unusable
        .map(|slots| format!(", and the idle slot(s) it cannot take are {slots}"))
        .unwrap_or_default();
    Surface { domain: None,
        id: 0,
        kind: WAIT_SURFACE_KIND.to_owned(),
        message: format!(
            "node '{node}' is held: the '{identity}' workspace admits no more sessions now — \
             {numbers}{unusable}. `onevcs pool status {identity}` names the holders. Nothing times this \
             out and nothing will fail the node: it dispatches the pass the identity admits \
             it. Close a session, raise pool or overflow for this identity in the host's \
             workspaces.yml, or stop the run.",
            identity = hold.identity,
            numbers = hold.describe(),
        ),
        source: crate::channel::source::PROPOSAL.to_owned(),
        blocking: false,
        queued_at: crate::sys::now_millis(),
        abandoned: false,
        asker: None,
        workstream: Some(node.to_owned()),
        correlation: None,
        declined_ruling: None,
    }
}

/// How often a held node's identity is re-read.
fn poll_seconds() -> u64 {
    std::env::var(POLL_ENV)
        .ok()
        .and_then(|value| value.parse().ok())
        .filter(|seconds| *seconds > 0)
        .unwrap_or(DEFAULT_POLL_SECONDS)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn a_hold() -> WorkspaceHold {
        WorkspaceHold {
            identity: "github.com/owner/service".into(),
            pool: 1,
            slots: 1,
            idle: 0,
            maintaining: 0,
            overflow: Bound::Bounded(0),
            overflow_in_use: 0,
        }
    }

    /// The hold's entry is what the divergence record fixes, and it reads back
    /// whole — with the bound in the sibling's own spelling both ways.
    #[test]
    fn the_hold_entry_is_what_the_divergence_record_fixes_and_round_trips() {
        let record = std::fs::read_to_string(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("docs/contract-divergences.md"),
        )
        .expect("the divergence record reads");
        let entry = record
            .split("\n## ")
            .find(|entry| entry.starts_with("82."))
            .expect("the divergence record still carries entry 82");
        let block = entry
            .split("```json")
            .nth(1)
            .and_then(|rest| rest.split("```").next())
            .expect("entry 82 carries the json block this test drives");
        let block: Value = serde_json::from_str(block).expect("entry 82's block is JSON");

        let written = block["hold"].clone();
        let hold = WorkspaceHold::of_payload(&written).expect("entry 82's hold entry reads");
        assert_eq!(
            hold.payload(),
            written,
            "entry 82's hold entry does not round-trip as written"
        );
        assert_eq!(block["surface_kind"], json!(WAIT_SURFACE_KIND));
        assert_eq!(block["requeue"]["reason"], json!(EXHAUSTED_REASON));
        // The requeue carries the fields the entry names and no others: a first
        // attempt's the two, a pinned re-dispatch's those and the pin.
        let fields = |payload: serde_json::Map<String, Value>| -> Vec<String> {
            payload.keys().cloned().collect()
        };
        let named = |key: &str| -> Vec<String> {
            serde_json::from_value(block["requeue"][key].clone()).expect("a field list")
        };
        let mut unpinned = fields(requeue_payload("pool exhausted", None));
        unpinned.sort();
        let mut first = named("fields");
        first.sort();
        assert_eq!(unpinned, first);
        let pinned = requeue_payload(
            "pool exhausted",
            Some((
                "onepipeline/service",
                std::num::NonZeroU32::new(2).expect("two"),
            )),
        );
        assert_eq!(pinned["reason"], json!(EXHAUSTED_REASON));
        assert_eq!(pinned["branch"], json!("onepipeline/service"));
        assert_eq!(pinned["attempt"], json!(2));
        let mut all = fields(pinned.clone());
        all.sort();
        let mut both = named("fields");
        both.extend(named("pinned_fields"));
        both.sort();
        assert_eq!(all, both);
        // And the registered `node-requeued` document names both shapes: the
        // entry's two fields are what every writer writes, the pin's two are
        // named and optional — a document that merely tolerated them as unknown
        // keys would say nothing about a pinned record — and each shape is
        // admitted as this crate writes it.
        let registry = crate::event::registry();
        let id = crate::payload::schema_of(crate::event::PipelineKind::NodeRequeued);
        let document = registry.schema(&id).expect("node-requeued is registered");
        let required: Vec<String> =
            serde_json::from_value(document["required"].clone()).expect("required keys");
        for key in named("fields") {
            assert!(
                required.contains(&key),
                "`{key}` is not required: {document}"
            );
        }
        for key in named("pinned_fields") {
            assert!(
                document["properties"].get(&key).is_some(),
                "the document does not name the pin's `{key}`: {document}"
            );
            assert!(
                !required.contains(&key),
                "the pin's `{key}` is required: {document}"
            );
        }
        for shape in [requeue_payload("pool exhausted", None), pinned] {
            registry
                .check(&id, &Value::Object(shape.clone()))
                .unwrap_or_else(|refusal| {
                    panic!("the document refuses a requeue this crate writes: {refusal}\n{shape:?}")
                });
        }

        let unlimited = WorkspaceHold {
            overflow: Bound::Unlimited,
            ..a_hold()
        };
        assert_eq!(unlimited.payload()["overflow"], json!("unlimited"));
        assert_eq!(
            WorkspaceHold::of_payload(&unlimited.payload()),
            Some(unlimited)
        );
        // Another hold's entry is not this one, nor is one missing a number.
        assert_eq!(
            WorkspaceHold::of_payload(&json!({"kind": "release", "awaiting": []})),
            None
        );
        let mut short = a_hold().payload();
        short.as_object_mut().expect("an object").remove("idle");
        assert_eq!(WorkspaceHold::of_payload(&short), None);
    }

    /// The surface names the identity, the numbers, the sibling's verb that
    /// names the holders, and that nothing times it out.
    #[test]
    fn the_wait_surface_says_what_a_reader_needs_and_blocks_nothing() {
        let surface = wait_surface("service", &a_hold(), None);
        assert_eq!(surface.kind, WAIT_SURFACE_KIND);
        assert!(!surface.blocking);
        assert_eq!(surface.workstream.as_deref(), Some("service"));
        for names in [
            "'github.com/owner/service' workspace admits no more sessions",
            "pool 1 (1 slot(s): 0 idle, 0 maintaining), overflow 0 with 0 in use",
            "onevcs pool status github.com/owner/service",
            "Nothing times this out",
        ] {
            assert!(
                surface.message.contains(names),
                "the surface does not say {names:?}: {}",
                surface.message
            );
        }
    }

    /// Each idle slot the reading would not let the request take is named with the
    /// sibling's reason, beside the numbers; a reading that names none adds nothing.
    #[test]
    fn the_wait_surface_names_each_slot_the_request_cannot_take_and_why() {
        let slots = [
            IneligibleSlot {
                number: 1,
                reason: Ineligibility::OtherLender {
                    execution_checkout: "/srv/primary".into(),
                },
            },
            IneligibleSlot {
                number: 2,
                reason: Ineligibility::HeldByProcess { pids: vec![41, 42] },
            },
            IneligibleSlot {
                number: 3,
                reason: Ineligibility::Broken {
                    detail: "no clone".into(),
                },
            },
            IneligibleSlot {
                number: 4,
                reason: Ineligibility::NoLender {
                    detail: "no record".into(),
                },
            },
        ];
        let said = unusable(&slots).expect("four slots are named");
        let surface = wait_surface("service", &a_hold(), Some(&said));
        for names in [
            "0 in use, and the idle slot(s) it cannot take are slot 1: bound to another \
             execution checkout, /srv/primary; slot 2: held by a live process (pid 41, pid 42); \
             slot 3: broken, recreated by the open that takes it — no clone; slot 4: broken \
             with no lender, recreated by the open that takes it — no record.",
            "onevcs pool status github.com/owner/service",
        ] {
            assert!(
                surface.message.contains(names),
                "the surface does not say {names:?}: {}",
                surface.message
            );
        }
        assert_eq!(unusable(&[]), None);
    }

    /// The poll bound falls back to the shipped one rather than to zero or to
    /// no bound at all — on `release::tests`' terms, and held here structurally
    /// for the same reason that one is: the journeys set the knob to a usable
    /// value to drive the re-read, and a value nothing can wait on has no
    /// journey, since the behaviour it selects is the shipped minute.
    #[test]
    fn an_unusable_poll_bound_falls_back_to_the_shipped_one() {
        let _held = crate::vcs::scratch_home_held();
        for unusable in ["0", "", "soon", "-1"] {
            std::env::set_var(POLL_ENV, unusable);
            assert_eq!(
                poll_seconds(),
                DEFAULT_POLL_SECONDS,
                "{POLL_ENV}={unusable:?}"
            );
        }
        std::env::set_var(POLL_ENV, "7");
        assert_eq!(poll_seconds(), 7);
        assert_eq!(Workspaces::new().every, Duration::from_secs(7));
        std::env::remove_var(POLL_ENV);
        assert_eq!(poll_seconds(), DEFAULT_POLL_SECONDS);
    }

    /// A refusal stands until the paced read comes due, and the next read is
    /// timed from it; nothing held means nothing to wait for.
    #[test]
    fn a_refusal_holds_the_node_until_the_paced_read_and_paces_the_wait() {
        let mut workspaces = Workspaces::new();
        assert_eq!(workspaces.next_read(), Duration::MAX);
        workspaces.every = Duration::from_secs(3_600);
        workspaces.refused(
            "service",
            Some(Reading {
                hold: a_hold(),
                ineligible: Vec::new(),
            }),
            None,
        );
        let request = SessionRequest {
            placement: Default::default(),
            resume_bundle: None,
            repo: "nowhere".into(),
            branch: None,
            branch_name: None,
            branch_prefix: None,
            base: None,
            execution_checkout: None,
            pool: None,
            overflow: None,
            labels: Default::default(),
            refuse_conflicts: false,
            caller_merges_base: false,
            worktree_of: None,
        };
        // Held on the refusal's reading, with no read made: the request names
        // an identity no registry holds, which a read would have refused.
        workspaces.begin_pass(|_| false);
        assert_eq!(workspaces.admit("service", &request), Admission::Held);
        assert_eq!(workspaces.held().get("service"), Some(&a_hold()));
        assert!(workspaces.next_read() <= Duration::from_secs(3_600));
        assert!(workspaces.next_read() > Duration::from_secs(3_000));
    }

    /// A reopening request is held only while another dispatch of this run in flight works
    /// in the directory it reopens — and, while its earlier session's record will not read,
    /// while another works anywhere — and never on its own node's session or once that
    /// dispatch has left flight. The journey `redo_conversation`'s
    /// `redone_drafts_that_worked_in_one_slot_take_it_in_turn_each_continuing_its_conversation`
    /// drives the hold through the binary; the record that will not read is reached there
    /// only inside the sibling's teardown, which nothing outside it can place.
    #[test]
    fn a_reopening_request_waits_for_this_runs_dispatch_in_its_directory_to_leave_flight() {
        let _home = crate::vcs::scratch_home_held();
        let root = std::env::temp_dir().join(format!("onepipeline-reopen-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("a scratch state root");
        std::env::set_var("ONEVCS_HOME", &root);
        let request = |token: &str| SessionRequest {
            placement: Default::default(),
            resume_bundle: None,
            repo: "nowhere".into(),
            branch: None,
            branch_name: None,
            branch_prefix: None,
            base: None,
            execution_checkout: None,
            pool: None,
            overflow: None,
            labels: Default::default(),
            refuse_conflicts: false,
            caller_merges_base: false,
            worktree_of: Some(SessionToken(token.to_owned())),
        };
        let slot = PathBuf::from("/w/pool/1/worktree");
        let mut workspaces = Workspaces::new();
        assert!(!workspaces.reopens_occupied("b", &request("s-unrecorded")));
        workspaces.placed("a", Some(slot.clone()));
        // No record of the earlier session reads here, so anything occupied holds it.
        assert!(workspaces.reopens_occupied("b", &request("s-unrecorded")));
        assert!(!workspaces.reopens_occupied("a", &request("s-unrecorded")));
        workspaces.earlier.insert(
            SessionToken("s-elsewhere".to_owned()),
            PathBuf::from("/w/runs/s-2/worktree"),
        );
        workspaces
            .earlier
            .insert(SessionToken("s-there".to_owned()), slot);
        assert!(!workspaces.reopens_occupied("b", &request("s-elsewhere")));
        assert!(workspaces.reopens_occupied("b", &request("s-there")));
        assert!(!workspaces.reopens_occupied(
            "b",
            &SessionRequest {
                worktree_of: None,
                ..request("s-there")
            }
        ));
        workspaces.begin_pass(|node| node != "a");
        assert!(!workspaces.reopens_occupied("b", &request("s-there")));
        assert!(!workspaces.reopens_occupied("b", &request("s-unrecorded")));
        std::env::remove_var("ONEVCS_HOME");
        let _ = std::fs::remove_dir_all(&root);
    }
}
