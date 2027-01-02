//! The host facts the engine reads: the clock, process liveness, and who is
//! asking.
//!
//! Everything here is deliberately small and total. A run's ledger records
//! timestamps and pids, and every view that reports `DRIVER DEAD` or `PARKED`
//! resolves them through this module, so an unanswerable question resolves
//! toward "still working" here rather than in each caller.

#[cfg(unix)]
use crate::spans::Timed as _;
use std::time::{Duration, Instant};

/// The environment variable naming the launching session, when the harness
/// exports one.
pub const LAUNCHER_SESSION_ENV: &str = "ONEPIPELINE_LAUNCHER_SESSION";

/// The environment variable naming the launcher itself.
pub const LAUNCHER_ENV: &str = "ONEPIPELINE_LAUNCHER";

/// What a run's owner is recorded as when nothing identifies the launcher.
pub const UNKNOWN_LAUNCHER: &str = "unknown";

/// Milliseconds since the Unix epoch.
///
/// A clock before the epoch reads as `0` rather than panicking: a run whose host
/// clock is wrong should still be observable. On a journey's clock
/// (`crate::timescale::CLOCK_ENV`), the moment that clock says, so every record a run stamps
/// agrees with the waits it measured there.
pub fn now_millis() -> u64 {
    crate::timescale::wall_millis()
}

/// Now, as the envelope's RFC 3339 millisecond-precision UTC timestamp.
pub fn now_rfc3339() -> String {
    rfc3339_from_millis(now_millis())
}

/// Render epoch milliseconds as RFC 3339, millisecond precision, UTC.
///
/// Written out rather than taken from a date crate because this is the only
/// calendar arithmetic the crate does, and the envelope fixes the one format it
/// has to produce.
pub fn rfc3339_from_millis(millis: u64) -> String {
    let secs = millis / 1_000;
    let ms = millis % 1_000;
    let days = i64::try_from(secs / 86_400).unwrap_or(0);
    let sod = secs % 86_400;
    let (year, month, day) = civil_from_days(days);
    let (hour, minute, second) = (sod / 3_600, (sod % 3_600) / 60, sod % 60);
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.{ms:03}Z")
}

/// Howard Hinnant's `civil_from_days`: days since 1970-01-01 to a Gregorian
/// date.
fn civil_from_days(days: i64) -> (i64, u64, u64) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };
    // Both are in range by construction: `m` is 1..=12 and `d` is 1..=31.
    (year, m as u64, d as u64)
}

/// This process's id.
pub fn pid() -> u32 {
    std::process::id()
}

/// This host's name, as the ledger records it.
///
/// A pid means nothing across machines, so every ownership and liveness verdict
/// is qualified by the host that recorded it.
pub fn hostname() -> String {
    for key in ["HOSTNAME", "COMPUTERNAME"] {
        if let Ok(value) = std::env::var(key) {
            if !value.is_empty() {
                return value;
            }
        }
    }
    std::fs::read_to_string("/etc/hostname")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "localhost".to_string())
}

/// What a teardown established about the processes it was aimed at.
///
/// Six outcomes because they call for six different things from the caller,
/// and collapsing any two of them is how a stop reports a completion nobody
/// achieved. [`Refused`](Self::Refused) is the one which only a platform
/// that signals processes one at a time can establish, and so exists only where
/// one does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Teardown {
    /// A tree was there and every process in it was reached.
    ///
    /// Signalled, not *proved gone*: `kill` reports that the signal was
    /// delivered, and a process may take a moment over it. What this rules out
    /// is the failure that matters — a process nobody aimed at.
    /// [`stop_and_confirm`] is the liveness probe that settles the rest, and a
    /// caller that reports a stop to a person has to run it: a teardown that
    /// signalled a tree still standing is a run the operator has been told is
    /// over.
    Signalled,
    /// There was **nothing to aim at**: every process the walk named was
    /// already gone, so no signal reached anything.
    ///
    /// Deliberately not [`Signalled`](Self::Signalled), which is what it was
    /// once folded into. The two are opposite answers to the question a caller
    /// is actually asking — *did this end the run's work?* — and reading "there
    /// was nothing running" as "the tree was reached" is how a `stop` reports
    /// having ended a dispatch it never found. Neither is a failure: a run whose
    /// work is already over has nothing left to end.
    NothingToStop,
    /// Live pids were found, but every readable recorded identity disagreed
    /// with the process now holding it. Nothing was safe to signal.
    IdentityDeclined,
    /// The teardown never began — this host gave no listing the tree could be
    /// read from, or the program that ends it could not be run — so **nothing**
    /// was signalled and the run is exactly as it was.
    ///
    /// Deliberately not a half-teardown: a descendant is reparented the moment
    /// its parent dies, so signalling the root alone would put everything under
    /// it permanently beyond descent — the only handle a later stop has on them.
    /// Untouched, the same ask works once the host answers.
    NotAttempted,
    /// The teardown began, part of the tree took the signal, and at least one
    /// process in it is still running: one it could not signal, or — where the
    /// caller asked for the probe — one it signalled that has not gone.
    ///
    /// The run is *not* untouched and retrying will not necessarily help: what
    /// is left is a process this user may not touch, or one that took the ask
    /// and stayed, and either way it is still running. The caller has to say so
    /// rather than report any of the other outcomes.
    PartlySignalled,
    /// The teardown began and **every** ask was refused: nothing was signalled,
    /// and every process it aimed at that was still there is one this user may
    /// not signal.
    ///
    /// Deliberately not [`PartlySignalled`](Self::PartlySignalled), which says
    /// part of the tree took the signal — and so tells an operator that some of
    /// the run came down, which is exactly what did not happen here. Nothing
    /// came down. Deliberately not [`NotAttempted`](Self::NotAttempted) either,
    /// though nothing was signalled on that path too: that one promises the
    /// same ask works once the host answers, and here the host did answer and
    /// the ask itself is what was refused, so making it again as this user
    /// changes nothing. The whole tree is still running and ending it takes the
    /// user that owns it.
    ///
    /// Unix-only, because establishing it takes an answer per process and the
    /// Windows arm's one ask does not give one: a `taskkill /T` that was
    /// refused has in general already ended the part of the tree it walked
    /// before it met the refusal, which is
    /// [`PartlySignalled`](Self::PartlySignalled). A variant that platform
    /// could never construct would be an outcome an operator there was told to
    /// read for and would never see.
    #[cfg(unix)]
    Refused,
}

/// How firmly a process is asked to stop.
///
/// Both reach the whole descendant tree; the difference is only how firmly each
/// asks — and only where the host has two ways of asking. Unix does: `SIGTERM`
/// and `SIGKILL`. Windows does not, for the processes a run is made of, so the
/// Windows arm reads this as one mode; the `platform_stop` there records what it
/// checked before deciding that.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stop {
    /// Ask it to stop and let it record its own abandonment first.
    Politely,
    /// Take it down.
    Now,
}

/// Ask a process on **this** host, and everything it started, to stop.
///
/// One place for both callers, so a platform is not fixed in only one of them;
/// the signal is the caller's decision and the only difference.
///
/// The boundary is **descent** — every process this one started, however deep,
/// and nothing else. Not the process group: the paid agent puts itself in one of
/// its own, so a group teardown sweeps the middle of the tree and leaves the leaf
/// orphaned and still writing. Not one pid, for the same reason. And nothing
/// wider: a process that is legitimately a child of something else is not a
/// descendant, and ending it would be ending work this run does not own.
///
/// Best-effort about *individual* processes: one already gone, or one this user
/// may not signal, is not an error here — the caller's next liveness probe
/// decides whether the stop landed. It is **not** best-effort about the tree: a
/// host that gives no trustworthy listing gets [`Teardown::NotAttempted`] and no
/// signals at all, because a teardown that cannot see what it must end has to
/// say so rather than end half of it.
///
/// On Unix a child started after the table was read is not missed: the tree is
/// frozen, shown stopped, and listed again until a listing finds nothing new,
/// and only then signalled — see the Unix `platform_stop`. On Windows the table
/// is read once, so a child started between that reading and the signals is
/// still missed: a known platform limitation, not yet closed there.
pub fn stop(pid: u32, how: Stop) -> Teardown {
    let (established, _, _, discovery) = platform_stop(&[pid], how);
    as_discovered(established, discovery)
}

/// What a teardown may claim once it is known whether its discovery finished:
/// a tree it signalled whole is only partly signalled if it stopped looking
/// before the listings settled. The one rule [`stop`] and [`confirmed`] both
/// apply, so neither can report a clean stop the other would refuse.
fn as_discovered(established: Teardown, discovery: Discovery) -> Teardown {
    match (established, discovery) {
        (Teardown::Signalled, Discovery::Incomplete) => Teardown::PartlySignalled,
        (established, _) => established,
    }
}

/// Ask several trees to stop **together**, and then watch until they are gone.
///
/// Two things [`stop`] leaves to its caller. *Together*, because one listing
/// decides every tree: a root signalled before the next is walked has already
/// reparented its children beyond descent. *Watched*, because
/// [`Teardown::Signalled`] is a delivered signal rather than a process that has
/// exited — and what is watched is the set that was aimed at, read before
/// anything was signalled, since afterwards there is no tree left to descend. A
/// tree still standing when `patience` runs out is
/// [`Teardown::PartlySignalled`].
///
/// Beside that answer, which of `pids` this teardown's own signal was delivered
/// to. The answer is about the whole tree, and a caller that records what *it*
/// ended needs it per root: a root that went of its own accord before its ask
/// was in a tree reported [`Teardown::Signalled`] all the same, and was not ended
/// by this teardown.
pub fn stop_and_confirm(pids: &[u32], how: Stop, patience: Duration) -> (Teardown, Vec<u32>) {
    let (established, aimed, delivered, discovery) = platform_stop(pids, how);
    let roots = delivered
        .into_iter()
        .filter(|pid| pids.contains(pid))
        .collect();
    (
        confirmed(established, discovery, || gone_within(&aimed, patience)),
        roots,
    )
}

/// What the bounded liveness probe makes of what one round of signalling
/// established.
///
/// Split out of [`stop_and_confirm`] so the decision can be driven where every
/// platform this crate builds for runs it: what a teardown's own answer becomes
/// once the tree has been watched is a question about this fold, and the two
/// inputs it turns on — a platform's `established` and a platform's answer about
/// what is still running — are the two things a host decides for itself. The
/// probe is the caller's, so this is the whole of the decision.
///
/// **Both** signalled answers are confirmed, and that is the correction. A
/// teardown asks about each process in the tree separately and a tree-kill ends
/// descendants as it walks, so an ask aimed at a descendant its own root already
/// ended meets a process that is terminated and has not yet gone — which is
/// [`Teardown::PartlySignalled`] on the strength of a liveness answer taken
/// microseconds after the signal. Returning that outright skipped the bounded
/// confirmation in exactly the case the confirmation was written for, and
/// reported a run whose tree was in fact reached as one only partly stopped.
/// What settles it is the same question `patience` was always there to ask: is
/// any of it still there a moment later.
///
/// The other three keep their own answers, because the confirmation has nothing
/// to add to them. [`Teardown::NotAttempted`] and [`Teardown::Refused`] both say
/// **nothing was signalled** — the distinction [`Teardown::PartlySignalled`]
/// draws against them is the whole point of having three variants, and a tree
/// that went away by itself while nobody signalled it is not a stop this
/// teardown made. [`Teardown::NothingToStop`] found no tree to watch.
// llmlint: ignore-block[changed_behavior_has_e2e] the arm this change adds cannot be
// reached by a journey on either platform, which is why the fold is split out at all. A
// `platform_stop` that answers `PartlySignalled` needs either a process this user may not
// signal standing beside one that takes the ask — not a thing to go and make — or the
// Windows tree-kill racing its own descendant to exit, which no test can ask a host for.
// So the decision is driven from the answers, in
// `a_descendant_the_tree_kill_already_ended_is_a_clean_stop` and
// `a_tree_still_standing_when_the_patience_runs_out_is_still_a_refusal`, both on no cfg;
// the reachable arms around it are driven end to end against a real tree in
// `a_confirmed_stop_answers_only_once_every_descendant_is_gone` and
// `a_stop_that_watches_reports_a_tree_that_took_the_ask_and_stayed`, and through the
// binary in `tests/e2e/driver.rs`.
fn confirmed(established: Teardown, discovery: Discovery, gone: impl FnOnce() -> bool) -> Teardown {
    let confirmed = match established {
        // A tree that is gone within the patience was reached, however the
        // per-process asks read at the instant they were made; one still
        // standing when it runs out is the run the operator has to be told is
        // still running. And a tree whose discovery did not finish is never
        // confirmed clean, however soon what was found is gone: the probe
        // watches only what was found, and what was not found is exactly what
        // may still be running.
        Teardown::Signalled | Teardown::PartlySignalled => {
            if gone() {
                Teardown::Signalled
            } else {
                Teardown::PartlySignalled
            }
        }
        established => established,
    };
    as_discovered(confirmed, discovery)
}
// llmlint: ignore-end[changed_behavior_has_e2e]

/// Whether every process in `aimed` is gone before `patience` runs out.
///
/// Polled rather than waited on: these are not this process's children, so there
/// is nothing to wait for — the only question a host answers about somebody
/// else's process is whether it is still there.
fn gone_within(aimed: &[u32], patience: Duration) -> bool {
    // Saturating rather than added: `patience` is a caller's value, and an
    // instant that cannot be represented is a wait this platform cannot end
    // early rather than a reason to take the process down.
    let deadline = Instant::now().checked_add(patience);
    loop {
        if !aimed.iter().any(|pid| process_may_be_live(*pid)) {
            return true;
        }
        if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
            return false;
        }
        std::thread::sleep(PROBE_POLL);
    }
}

/// How often the liveness probe asks again.
///
/// Short enough that an ordinary teardown returns as soon as its tree is gone
/// rather than at some interval's convenience, and long enough that a stop
/// waiting out a wedged process is not a busy loop against `kill`.
const PROBE_POLL: Duration = Duration::from_millis(20);

/// The roots a teardown may aim at, in the order they are signalled.
///
/// `0` is no process, and this process is one a teardown must never turn on
/// itself: a stop is called from the command doing the stopping. Neither is a
/// tree left unreached, which is what the answer is about — a set that empties
/// to nothing here is [`Teardown::NothingToStop`].
fn aimable(roots: &[u32]) -> Vec<u32> {
    let mut aimed: Vec<u32> = Vec::new();
    for root in roots
        .iter()
        .copied()
        .filter(|pid| *pid != 0 && *pid != self::pid())
    {
        if !aimed.contains(&root) {
            aimed.push(root);
        }
    }
    aimed
}

/// The test failpoint a teardown meets once it has listed the tree it is about
/// to signal, before it signals any of it.
const STOP_LISTED_GATE_ENV: &str = "ONEPIPELINE_TEST_STOP_LISTED_GATE";

/// Meet [`STOP_LISTED_GATE_ENV`]: a journey holds a teardown here so what the
/// run starts after the listing is placed on the far side of it. Nothing at all
/// where the variable is unset.
fn listed() {
    let _ = crate::ordering::meet(STOP_LISTED_GATE_ENV);
}

/// The test failpoint a teardown meets once its discovery has answered, before
/// it signals anything.
#[cfg(unix)]
const STOP_DISCOVERED_GATE_ENV: &str = "ONEPIPELINE_TEST_STOP_DISCOVERED_GATE";

/// Meet [`STOP_DISCOVERED_GATE_ENV`]: a journey holds a teardown here so what a
/// process its discovery could not hold starts is placed after the last listing.
/// Nothing at all where the variable is unset.
#[cfg(unix)]
fn discovered() {
    let _ = crate::ordering::meet(STOP_DISCOVERED_GATE_ENV);
}

/// What one round of signalling established, the pids it aimed at, the pids its
/// signal was delivered to, and whether what it aimed at is the whole tree.
type Signalling = (Teardown, Vec<u32>, Vec<u32>, Discovery);

/// Whether a teardown found every process in the tree it signalled.
///
/// Carried beside what the signals established rather than folded into it,
/// because the confirmation after them only watches the pids that were found:
/// a teardown that stopped looking before its listings settled can watch every
/// one of those go and still have left a process nobody found running, and
/// that must reach the caller as a stop that did not finish.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Discovery {
    /// The last listing found nothing the teardown did not already hold.
    Complete,
    /// The teardown signalled before a listing had settled: one was refused,
    /// or it ran out of [`FREEZE_BOUND`] while the tree was still growing.
    Incomplete,
}

/// The processes a teardown has paused, let go again when this is dropped —
/// on every way out of the teardown, a panic included.
///
/// A paused process reads as running to every view and ends nothing, and a
/// teardown that returned with one still paused would leave it so for good.
#[cfg(unix)]
struct Paused(Vec<u32>);

#[cfg(unix)]
impl Drop for Paused {
    fn drop(&mut self) {
        for pid in &self.0 {
            let _ = signal_one(*pid, libc::SIGCONT);
        }
    }
}

/// How long a teardown keeps freezing what each new listing finds before it
/// signals what it has.
///
/// A frozen process starts nothing, so the listings settle as soon as the tree
/// is frozen, which is a listing or two. What this bounds is a tree with a
/// process in it that does not stop — one this user may not stop, or one that
/// took the signal and runs on — and that may keep starting more: the teardown
/// signals what it found rather than waiting on it, and answers that its
/// discovery did not finish.
#[cfg(unix)]
const FREEZE_BOUND: Duration = Duration::from_secs(2);

/// How long discovery waits before asking again whether what it paused has
/// stopped: a stop signal takes effect when its target is next scheduled, which
/// is a moment rather than at once.
#[cfg(unix)]
const STOPPED_POLL: Duration = Duration::from_millis(5);

#[cfg(unix)]
fn platform_stop(roots: &[u32], how: Stop) -> Signalling {
    let signal = match how {
        Stop::Politely => libc::SIGTERM,
        Stop::Now => libc::SIGKILL,
    };
    let mut aimed = aimable(roots);
    if aimed.is_empty() {
        return (
            Teardown::NothingToStop,
            aimed,
            Vec::new(),
            Discovery::Complete,
        );
    }
    // The table is read **before** anything is signalled: a process whose parent
    // has died is reparented at once, so a table read after any root is gone no
    // longer descends to what was under it.
    let Some(table) = process_table() else {
        return (
            Teardown::NotAttempted,
            Vec::new(),
            Vec::new(),
            Discovery::Incomplete,
        );
    };
    listed();
    aim_at_descent(&mut aimed, &table, self::pid());
    leave_the_group_it_freezes(&aimed);
    // Frozen before anything is signalled, and listed again until a listing
    // finds nothing new. One listing is a moment old by the time its signals go
    // out, and a dispatch that starts its next turn inside that moment starts a
    // process no walk of it found: the dispatch dies of the signal, the turn is
    // handed to `init`, and it runs on — spending what the stop was asked to
    // stop. A stopped process starts nothing, and a stopped parent is still the
    // parent of what it did start, so once the tree is frozen a listing is
    // complete. A stop signal that was delivered is not yet a stopped process,
    // so a listing counts only once the host shows every process it descends
    // from as stopped. Nothing outside descent is frozen, and every process that
    // is frozen is let go again once it has been signalled, by `Paused`.
    let mut frozen = Paused(Vec::new());
    let discovery = discover(
        &mut aimed,
        &mut frozen.0,
        Instant::now().checked_add(FREEZE_BOUND),
        |pid| signal_one(pid, libc::SIGSTOP) == Reached::Delivered,
        all_stopped,
        process_table,
    );
    discovered();
    // Every answer is kept: one process this user may not signal is one still
    // running, and a teardown that reported the tree as reached anyway would be
    // the same false completion in a smaller place. And a walk that found
    // nothing but processes already gone reached no tree at all, which is the
    // answer a caller reports as such rather than as a stop it made.
    let answers: Vec<Reached> = aimed.iter().map(|pid| signal_one(*pid, signal)).collect();
    // The signal waits on a stopped process until it runs again, so letting
    // the tree go is what delivers it.
    drop(frozen);
    let delivered = aimed
        .iter()
        .zip(&answers)
        .filter(|(_, answer)| **answer == Reached::Delivered)
        .map(|(pid, _)| *pid)
        .collect();
    (established(&answers), aimed, delivered, discovery)
}

/// Put this process in a process group of its own when it shares one with any
/// process in `aimed`, before any of them is frozen.
///
/// A stop run from inside the run it ends inherits that run's group, and the
/// teardown then freezes members of that group. If the group is orphaned while
/// a member is stopped — the last process outside it with a child inside it
/// exits, such as the `start --detach` launcher that is the driver's parent —
/// POSIX has the kernel send `SIGHUP` and `SIGCONT` to every member, and a stop
/// still in the group ends on that `SIGHUP` before it has answered. Out of the
/// group, the stop is not one of the members the kernel signals, and what it
/// froze is still signalled by the stop as before.
///
/// Only a shared group is left. A stop typed at a terminal, or started by
/// anything outside the run, keeps the group it was started in and the job
/// control that comes with it.
#[cfg(unix)]
fn leave_the_group_it_freezes(aimed: &[u32]) {
    // SAFETY: `getpgrp` takes nothing and cannot fail.
    let mine = unsafe { libc::getpgrp() };
    // SAFETY: `getpgid` takes a pid and touches no memory. A pid it cannot
    // answer for gives `-1`, which is never this process's group.
    let shared = aimed.iter().any(|pid| {
        libc::pid_t::try_from(*pid).is_ok_and(|pid| unsafe { libc::getpgid(pid) } == mine)
    });
    if shared {
        // SAFETY: `setpgid(0, 0)` makes the caller lead a new group of its own.
        // It fails only for a session leader, and a session leader already
        // leads its own group, which nothing in the run inherited from above it.
        unsafe { libc::setpgid(0, 0) };
    }
}

/// Pause everything in `aimed`, wait until the host shows all of it stopped,
/// list again, and add what the listing finds, until a listing finds nothing
/// new — and say whether it got there.
///
/// Every pid `pause` reports paused is recorded in `paused`, which the caller
/// holds for letting them go. `pause` is asked again on every round, since a
/// delivered stop signal is not a stopped process: what `stopped` cannot show
/// stopped is asked again, and no listing is taken until it can. Discovery is
/// [`Discovery::Incomplete`] when a listing is refused, and when `deadline`
/// passes first — while what was paused has not all been shown stopped, or while
/// the tree is still growing: in both the caller signals what it has, and what it
/// does not have is what may still be running. Takes its pausing, its check and
/// its listing so the decision can be driven to each of its ends, the deadline
/// above all — a process that takes the signal and runs on is one a real host
/// gives only to a fixture that traces it.
#[cfg(unix)]
fn discover(
    aimed: &mut Vec<u32>,
    paused: &mut Vec<u32>,
    deadline: Option<Instant>,
    mut pause: impl FnMut(u32) -> bool,
    mut stopped: impl FnMut(&[u32]) -> bool,
    mut list: impl FnMut() -> Option<Vec<(u32, u32)>>,
) -> Discovery {
    loop {
        for pid in aimed.iter() {
            if pause(*pid) && !paused.contains(pid) {
                paused.push(*pid);
            }
        }
        if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
            return Discovery::Incomplete;
        }
        if !stopped(aimed) {
            std::thread::sleep(STOPPED_POLL);
            continue;
        }
        let Some(table) = list() else {
            return Discovery::Incomplete;
        };
        let found = aimed.len();
        aim_at_descent(aimed, &table, self::pid());
        if aimed.len() == found {
            return Discovery::Complete;
        }
    }
}

/// Whether the host shows every process in `pids` that is still there as
/// stopped, and so starting nothing — and `false` whenever it cannot say.
///
/// A process that has exited is stopped for this purpose, and so is one that
/// has exited and not been reaped. One that is there but which this user may
/// not signal is never shown stopped by anything this did, so it is `false`
/// for as long as it runs. Only a group stop counts: a process held by a tracer
/// is one the tracer may let go at any moment. On Linux every thread is asked,
/// because a process's other threads are still running until the last of them
/// has taken the stop.
#[cfg(unix)]
fn all_stopped(pids: &[u32]) -> bool {
    let there: Vec<u32> = pids
        .iter()
        .copied()
        .filter(|pid| signal_one(*pid, 0) != Reached::Absent)
        .collect();
    if there.is_empty() {
        return true;
    }
    let ids = there
        .iter()
        .map(u32::to_string)
        .collect::<Vec<_>>()
        .join(",");
    crate::rendercost::process_spawned("ps");
    let mut asked = std::process::Command::new("ps");
    #[cfg(target_os = "linux")]
    asked.arg("-L");
    // `ps -p` fails when none of its ids is a process any more, which is also
    // the answer of a `ps` that could not start or could not run: asked again
    // next round.
    let Some(answered) = asked
        .args(["-o", "pid=,stat=", "-p", &ids])
        .stderr(std::process::Stdio::null())
        .timed_output()
        .ok()
        .filter(|answered| answered.status.success())
    else {
        return false;
    };
    let Ok(text) = String::from_utf8(answered.stdout) else {
        return false;
    };
    let mut shown: Vec<u32> = Vec::new();
    for line in text.lines().filter(|line| !line.trim().is_empty()) {
        let mut columns = line.split_whitespace();
        let (Some(Ok(pid)), Some(state), None) = (
            columns.next().map(str::parse::<u32>),
            columns.next(),
            columns.next(),
        ) else {
            return false;
        };
        if !matches!(state.chars().next(), Some('T' | 'Z' | 'X')) {
            return false;
        }
        shown.push(pid);
    }
    // One the answer leaves out is stopped only if it has gone since: still
    // there and unshown is not a process anybody can say has stopped.
    there
        .iter()
        .all(|pid| shown.contains(pid) || signal_one(*pid, 0) == Reached::Absent)
}

/// Add to `aimed` every process `table` shows descended from what it already
/// holds — but never `me`, nor anything reached only through it.
///
/// The roots stay first and in their order, so what is signalled first is
/// what would otherwise go on starting more. Every member is walked, not the
/// roots alone, so a member whose parent exited before it was frozen still
/// reaches what it starts afterwards. `me` is the stopping process: a stop run
/// from inside the tree it ends — an agent of the run stopping its own run —
/// must not freeze itself, which would leave it and the whole run stopped for
/// good, nor end itself before it has signalled the rest. What it started is
/// the `ps` it lists with, a new one every listing, so not walking through it
/// is also what lets the listings settle. A stop that is the roots' *parent*
/// is above the walk and changes nothing about it.
#[cfg(unix)]
fn aim_at_descent(aimed: &mut Vec<u32>, table: &[(u32, u32)], me: u32) {
    // Without its own row, `me` is a process no walk reaches, and so is
    // everything it started.
    let without_me: Vec<(u32, u32)> = table
        .iter()
        .copied()
        .filter(|(pid, _)| *pid != me)
        .collect();
    let mut walked = 0;
    while walked < aimed.len() {
        for descendant in descended_from(&without_me, aimed[walked]) {
            if !aimed.contains(&descendant) {
                aimed.push(descendant);
            }
        }
        walked += 1;
    }
}

/// What the answers from one round of signalling establish about the tree.
///
/// Split out of [`platform_stop`] for the reason the Windows arm's
/// `taskkill_established` is: the case this fold exists to get right cannot be
/// manufactured. A teardown that was refused everything needs a process this
/// user may not signal, and going and making one would be a worse thing than
/// the bug being checked for, so the fold is driven from the answers instead —
/// the same answers a real round of signalling hands it.
///
/// Refusal and delivery are read separately because a tree can hold both, and
/// what the pair of them reaches is four different things to tell an operator.
/// Some refused beside some delivered is [`Teardown::PartlySignalled`] — part of
/// the run came down and part of it is still running. **Every** ask refused is
/// [`Teardown::Refused`]: none of it came down, and calling that partly
/// signalled would tell the operator some of it had and stop them looking, which
/// is the false completion this whole seam exists to remove. Nothing refused and
/// something delivered is the whole tree reached, [`Teardown::Signalled`], and
/// neither of the two is a walk that met only processes already gone:
/// [`Teardown::NothingToStop`].
#[cfg(unix)]
fn established(answers: &[Reached]) -> Teardown {
    let refused = answers.contains(&Reached::Refused);
    let delivered = answers.contains(&Reached::Delivered);
    match (refused, delivered) {
        (true, true) => Teardown::PartlySignalled,
        (true, false) => Teardown::Refused,
        (false, true) => Teardown::Signalled,
        (false, false) => Teardown::NothingToStop,
    }
}

/// What one process did with the signal it was sent.
///
/// Three answers rather than a `bool`, because the teardown's own answer is
/// built from them and two of them used to be one: a process that took the
/// signal and one that was no longer there both count as *reached*, and only the
/// first is a tree this stop ended. Folding them together is what let a teardown
/// that found nothing report the same outcome as one that ended a run.
#[cfg(unix)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Reached {
    /// This user's signal was delivered to a process that was there.
    Delivered,
    /// There was no such process: it exited between the listing and the signal,
    /// or the walk named an id nothing holds.
    Absent,
    /// A process still running that this teardown may not signal.
    Refused,
}

/// Signal one process, and refuse every id that is not one.
///
/// `kill` reads a non-positive pid as a **broadcast**: `0` is the caller's whole
/// process group, `-1` is every process it may signal, and a negative id is
/// another group. None of those is a process this walk found, and any of them
/// would take down far more than the run — the launcher's own group includes
/// whatever started it. The walk's ids come from parsing a `ps` listing, which
/// is external input, so the guard is here at the one place a signal is sent
/// rather than only where the ids are read.
///
/// The answer is what makes the teardown's own answer honest. `ESRCH` — no such
/// process — is not a failure: it exited between the listing and the signal, and
/// there is nothing left in it to end. It is not a stop this teardown made
/// either, which is why it is [`Reached::Absent`] and not
/// [`Reached::Delivered`]. Anything else, `EPERM` above all, is a process still
/// running that this user may not touch, and a teardown reporting that as
/// reached would be claiming a completion it was refused.
#[cfg(unix)]
fn signal_one(pid: u32, signal: i32) -> Reached {
    let Ok(raw) = i32::try_from(pid) else {
        return Reached::Refused;
    };
    if raw <= 0 {
        return Reached::Refused;
    }
    // SAFETY: `kill` takes a pid and a signal number and touches no memory this
    // call owns. `raw` is positive, so this addresses one process.
    if unsafe { libc::kill(raw, signal) } == 0 {
        return Reached::Delivered;
    }
    if std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH) {
        return Reached::Absent;
    }
    Reached::Refused
}

/// Every process descended from `pid` in one listing, however deep.
///
/// Takes the table rather than reading one, because a teardown aimed at more
/// than one root must walk them all over the **same** snapshot: a table read
/// again after another root has been signalled describes a host where that
/// root's children have already been reparented away.
///
/// An empty set means the process started nothing. That a host would not say at
/// all is the caller's question — [`process_table`] answers `None` for it — and
/// the two must never be read as one, because anything under an unknown tree is
/// about to be orphaned.
///
/// Walked in whatever order the frontier gives — the caller needs the *set*. A
/// pid already found is never queued again, which is what makes a table
/// reporting a cycle terminate rather than hang a teardown.
///
/// One walk for both platforms, because descent is the boundary [`stop`]
/// promises everywhere and a second implementation would be that boundary fixed
/// in one of them. What a *link* in the table means is the platform's own
/// question, and each [`process_table`] answers it before this is handed one.
fn descended_from(table: &[(u32, u32)], pid: u32) -> Vec<u32> {
    let mut found: Vec<u32> = Vec::new();
    let mut frontier = vec![pid];
    while let Some(parent) = frontier.pop() {
        for (child, _) in table.iter().filter(|(_, ppid)| *ppid == parent) {
            if *child != pid && !found.contains(child) {
                found.push(*child);
                frontier.push(*child);
            }
        }
    }
    found
}

/// This host's `(pid, parent pid)` pairs, or `None` when it gave no listing this
/// can be trusted to have read.
///
/// Through `ps`, the one answer every Unix gives — Linux has `/proc` and macOS
/// does not, and a second implementation is a platform fixed in only one of them.
///
/// External input deciding who gets signalled, so nothing about it is read
/// leniently. A `ps` that cannot run, that exits non-zero, that writes bytes
/// this cannot decode, or that writes a row this cannot read is not a listing:
/// the answer is `None`, and the caller is told the tree is unknown rather than
/// handed part of one. A dropped row could be the descendant that matters, and
/// the whole point of the walk is that the process it misses is the expensive
/// one.
#[cfg(unix)]
fn process_table() -> Option<Vec<(u32, u32)>> {
    crate::rendercost::process_spawned("ps");
    let listed = std::process::Command::new("ps")
        .args(["-A", "-o", "pid=,ppid="])
        .stderr(std::process::Stdio::null())
        .timed_output()
        .ok()?;
    if !listed.status.success() {
        return None;
    }
    parse_table(&String::from_utf8(listed.stdout).ok()?)
}

/// The `(pid, parent pid)` pairs a listing holds, or `None` if any line of it is
/// not one.
///
/// Separate from running `ps` so the rows can be read without a process and
/// without a `PATH`: what a listing may contain is a question about text, and
/// answering it by rewriting this process's environment would race every other
/// test that spawns something.
///
/// `pid=,ppid=` suppresses the headers, so every non-blank line is meant to be
/// exactly two ids and anything else means this is not the listing that was
/// asked for. A row claiming pid `0` counts as unreadable too: no process a
/// teardown may signal has that id — to `kill` it means the caller's whole
/// process group — so a listing offering one is not describing this host.
#[cfg(unix)]
fn parse_table(listed: &str) -> Option<Vec<(u32, u32)>> {
    listed
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| {
            let mut columns = line.split_whitespace();
            let pid: u32 = columns.next()?.parse().ok()?;
            let parent: u32 = columns.next()?.parse().ok()?;
            (columns.next().is_none() && pid != 0).then_some((pid, parent))
        })
        .collect()
}

/// `how` is deliberately unread here; see the note on `/F` below.
///
/// The roots are filtered to the ones this host says are still there **before**
/// any of them is asked to end, which is this platform's answer to the question
/// the Unix arm reads off `ESRCH`: a `taskkill` aimed at a tree that is already
/// gone reached nothing, and reporting that as a stop is the false completion
/// this seam exists to remove.
///
/// The tree is then **enumerated**, as the Unix arm enumerates it, and what
/// comes back is the set the caller is handed. `taskkill /T` walks descent
/// itself and still does under each descendant — this does not replace it — but
/// that walk is the program's and its result is never reported back, so a set
/// built from the roots alone leaves [`stop_and_confirm`] watching the pids a
/// run's records name and nothing under them: a teardown that answers while a
/// descendant is still running, which here is a process still holding every
/// inheritable handle its parent held. Asking each of them separately also
/// reaches a subtree orphaned while `taskkill` was walking, which its own
/// snapshot cannot. The roots themselves are asked **alone**, and the note
/// beside the asks says why: a `/T` ends the leaves first, and the driver is a
/// root that must not outlive the work it started.
///
/// Read **before** anything is asked to end, for the reason the Unix arm gives:
/// a process whose parent has gone is beyond descent from the root.
// llmlint: ignore-block[changed_behavior_has_e2e] this arm is `#[cfg(windows)]`, so its e2e can
// only run where it compiles: `the_owner_stops_its_own_run_without_force` and
// `stopping_a_run_whose_work_is_over_says_there_was_nothing_to_stop` are on no cfg and drive a
// real `stop` there, and `a_confirmed_stop_answers_only_once_every_descendant_is_gone` holds the
// enumeration below on both platforms.
#[cfg(windows)]
fn platform_stop(roots: &[u32], _how: Stop) -> Signalling {
    let aimed_roots: Vec<u32> = aimable(roots)
        .into_iter()
        .filter(|pid| platform_process_may_be_live(*pid))
        .collect();
    if aimed_roots.is_empty() {
        return (
            Teardown::NothingToStop,
            aimed_roots,
            Vec::new(),
            Discovery::Complete,
        );
    }
    let Some(table) = process_table() else {
        return (
            Teardown::NotAttempted,
            Vec::new(),
            Vec::new(),
            Discovery::Incomplete,
        );
    };
    listed();
    let mut tree = aimed_roots.clone();
    for root in &aimed_roots {
        tree.extend(descended_from(&table, *root));
    }
    // What descent found is held to exactly the rule the roots were: never `0`,
    // never this process, each named once, and asked only where this host still
    // says there is something there. A descendant that went between the listing
    // and here is one the walk raced to exit rather than one left running, which
    // is the same reading the Unix arm takes off `ESRCH`.
    let aimed: Vec<u32> = aimable(&tree)
        .into_iter()
        .filter(|pid| platform_process_may_be_live(*pid))
        .collect();
    if aimed.is_empty() {
        return (
            Teardown::NothingToStop,
            aimed,
            Vec::new(),
            Discovery::Complete,
        );
    }
    // Every process is asked separately, because `taskkill` takes one root, and
    // the answers are folded the way a teardown of several trees has to be: one
    // tree untouched beside one that was signalled is a run that is neither
    // intact nor ended, which is what [`Teardown::PartlySignalled`] says. The
    // roots come first, so what is left has stopped growing while its members are
    // taken down — and each root is asked **alone**, because `taskkill /T` ends
    // a tree from the leaves up and a root asked that way is the last of its
    // tree to go. The run's driver is a root, and a driver that outlives the
    // dispatch it started by even a moment sees that dispatch end and drops the
    // registry entry it held for it: the one record a view reads a stopped
    // run's work off, left behind on Unix by a `SIGTERM` the driver takes first
    // and taken away here by a driver still standing over a dispatch `taskkill`
    // had already ended. What descends from a root is in `aimed` already, off
    // the listing above, and keeps the tree ask: a leaf under it that started
    // since the listing is what `/T` still reaches there.
    let mut walked = true;
    let mut attempted = false;
    let mut delivered = Vec::new();
    for pid in &aimed {
        let reach = if aimed_roots.contains(pid) {
            Reach::Alone
        } else {
            Reach::Tree
        };
        let ran = taskkill(*pid, reach);
        // Delivered only where `taskkill` itself succeeded: one that failed on a
        // process already gone ended nothing, whatever the fold makes of it.
        if matches!(&ran, Ok(status) if status.success()) {
            delivered.push(*pid);
        }
        match taskkill_established(ran, || platform_process_may_be_live(*pid)) {
            Teardown::Signalled => attempted = true,
            Teardown::PartlySignalled => {
                attempted = true;
                walked = false;
            }
            Teardown::NotAttempted => walked = false,
            // `taskkill_established` never answers it: everything this teardown
            // aimed at was live when it was filtered above. `IdentityDeclined`
            // is likewise established by the caller before teardown begins,
            // never by `taskkill_established`. `Teardown::Refused` is not an
            // arm here at all, because this platform cannot establish it — the
            // note on the variant says why.
            Teardown::NothingToStop | Teardown::IdentityDeclined => {}
        }
    }
    let established = match (walked, attempted) {
        (true, _) => Teardown::Signalled,
        (false, true) => Teardown::PartlySignalled,
        (false, false) => Teardown::NotAttempted,
    };
    // One listing and nothing after it, so what it found is all this arm can
    // know of; a root's child started since is the gap the Unix arm's freeze
    // closes, and this one does not yet.
    (established, aimed, delivered, Discovery::Complete)
}
// llmlint: ignore-end[changed_behavior_has_e2e]

/// How far one `taskkill` reaches.
///
/// The roots a teardown aims at are asked alone and their descendants as trees;
/// [`platform_stop`] says why the two differ.
#[cfg(windows)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Reach {
    /// The one process, and nothing under it.
    Alone,
    /// The process and every descendant `taskkill` finds under it.
    Tree,
}

/// Ask this platform to end one process, or one tree.
///
/// Split out of [`platform_stop`] so that the fold over several roots above
/// reads as the fold it is: this is the one ask, and everything about *how* it
/// asks — `/T` where the caller asks for a tree, and `/F` in both modes — is the
/// note inside it.
#[cfg(windows)]
fn taskkill(pid: u32, reach: Reach) -> std::io::Result<std::process::ExitStatus> {
    // `/T` for the tree — the same boundary the Unix arm walks the process table
    // for, which this platform offers outright — and only where the caller asks
    // for it: `/T` ends the leaves first, and the note on the roots in
    // [`platform_stop`] is why a root must not be asked that way.
    //
    // `/F` in **both** modes, which is not the distinction the other platform
    // draws, and the reason is a property of this one. Without `/F` `taskkill`
    // asks by posting `WM_CLOSE` to the target's top-level windows, and nothing
    // a run is made of has one: the driver, the graph it starts, and the harness
    // under that are console processes. Asked that way they answer `This process
    // can only be terminated forcefully (with /F option)` and every one of them
    // keeps running — which leaves a stop on this platform with no outcome that
    // is not a false report. Calling that a reached tree is the completion
    // nobody achieved that this seam exists to remove; calling it an unreached
    // one refuses every stop the platform can make. The test named
    // `a_polite_taskkill_cannot_end_a_console_process` holds that fact against
    // the real program.
    //
    // Nothing is given up by asking forcefully. The polite mode's promise is
    // that a process may record its own abandonment first, and it is `SIGTERM`
    // that carries it — a signal whose default action is to terminate, which
    // nothing a run is made of installs a handler for (the one handler this
    // crate has, [`on_interrupt`], is held across an out-of-band landing's
    // drafting turn only, and ends the process of the signal all the same). So
    // the grace this drops is grace no process here was taking.
    crate::rendercost::process_spawned("taskkill");
    let mut ask = std::process::Command::new("taskkill");
    ask.args(["/PID", &pid.to_string(), "/F"]);
    if reach == Reach::Tree {
        ask.arg("/T");
    }
    let _span = crate::spans::child(ask.get_program());
    ask.stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
}

/// What a run of `taskkill /T /F` established about the tree it was aimed at.
///
/// Separate from running it so all three answers can be proved without a process:
/// what a `taskkill` that ran and *failed* means is a question about this
/// mapping alone, and one of its cases is not one a suite can produce on demand
/// — it needs a process this user may not end, which is not a thing to go and
/// make.
///
/// The failure is read from `still_live` rather than from the exit status, and
/// that is the whole point of this mapping. `taskkill` answers **the same**
/// non-zero status for a process it was refused and for one that was not there
/// to end — `128` for both on the host
/// `a_taskkill_failure_does_not_say_which_failure_it_was` checks it on. So the
/// status can say *that* the teardown did not complete cleanly and can never say
/// which of the two it was, and the two call for opposite answers: a stop that
/// raced its own tree to exit reached everything there was to reach, while one
/// that was refused left a process running. Asking the platform afterwards
/// answers the question the variant actually poses, where reading the status
/// only guesses at it.
///
/// This platform reaches [`Teardown::PartlySignalled`] deliberately, rather than
/// leaving it a variant only the Unix arm constructs: `taskkill /T` ends the
/// tree as it walks it, so a run of it that was refused has in general ended
/// part of that tree, which is the one thing [`Teardown::NotAttempted`] promises
/// is not so. The only Windows outcome that establishes "nothing was touched" is
/// a `taskkill` that never ran at all.
///
/// The liveness asked about is the **root's**, which is the pid the ledger holds
/// and the only handle a later stop has. A root that is gone took its tree's
/// reachability with it — a descendant that outlived it is beyond descent on
/// either platform — so what this cannot separate is a refusal deeper in a tree
/// whose root died anyway, and no answer available here would give an operator a
/// different next step for it.
#[cfg(windows)]
fn taskkill_established(
    ran: std::io::Result<std::process::ExitStatus>,
    still_live: impl FnOnce() -> bool,
) -> Teardown {
    match ran {
        // `taskkill` walks the tree itself, so a run of it that succeeded
        // reached the same boundary the Unix arm enumerates.
        Ok(status) if status.success() => Teardown::Signalled,
        // It never ran, so nothing in the tree was touched — the same answer,
        // and for the same reason, as a `ps` that will not answer.
        Err(_) => Teardown::NotAttempted,
        // It ran and did not complete. Still there is a process this teardown
        // was refused; gone is the race every teardown runs against its own
        // tree, and the rule the Unix arm applies to `ESRCH`: nothing left to
        // reach is reached.
        Ok(_) if still_live() => Teardown::PartlySignalled,
        Ok(_) => Teardown::Signalled,
    }
}

/// This host's `(pid, parent pid)` pairs, or `None` when it gave no listing this
/// can be trusted to have read.
///
/// The question the Unix arm puts to `ps`, put here to a **toolhelp snapshot** —
/// the listing this platform gives without a program on a `PATH` the run being
/// torn down could have changed.
///
/// A parent link means less here. Windows records the id a process was created
/// by, never revises it, and reissues ids, so a listing can make a process the
/// child of one that ended long ago and whose id something unrelated now holds.
/// Descending that would aim a teardown at work this run never started, which
/// [`stop`] promises it will not do, so a link survives only where the two
/// creation times can order it. A dropped link leaves the row out, and descent
/// *through* that process still works: what names it as a parent is every other
/// row. What a link this host would not answer for costs is a descendant of a
/// process this teardown could not have opened, and so could not have ended.
// llmlint: ignore-block[invalid_states_unrepresentable] `(pid, parent)` is the pair the Unix
// arm has always handed `descended_from`, and that walk is one piece of code for both
// platforms — so a row type belongs to both arms or to neither, and introducing one on this
// one would fork the walk this change exists to share. `created_at`'s reading is compared
// only against another reading of itself, in the one expression that takes it.
#[cfg(windows)]
fn process_table() -> Option<Vec<(u32, u32)>> {
    let listed = toolhelp_snapshot()?;
    let created: Vec<(u32, Option<u64>)> = listed
        .iter()
        .map(|(pid, _)| (*pid, created_at(*pid)))
        .collect();
    let created_at_of = |pid: u32| {
        created
            .iter()
            .find(|(listed, _)| *listed == pid)
            .and_then(|(_, at)| *at)
    };
    Some(
        listed
            .iter()
            // llmlint: ignore[changed_behavior_has_e2e] the case this rejects is a reissued
            // id, which no test can produce: it takes the kernel handing a pid back out.
            .filter(
                |(pid, parent)| match (created_at_of(*pid), created_at_of(*parent)) {
                    (Some(child), Some(parent_at)) => child >= parent_at,
                    _ => false,
                },
            )
            .copied()
            .collect(),
    )
}

/// How many times a snapshot is asked for before this host is taken to have
/// refused one.
///
/// `CreateToolhelp32Snapshot` answers `ERROR_BAD_LENGTH` while the list it is
/// copying changes under it, and is documented as retryable on exactly that. A
/// teardown that read it as a refusal would answer [`Teardown::NotAttempted`] to
/// an operator because something else on the host started at the wrong moment.
/// Bounded, because a host that will not answer has to be reported rather than
/// spun on.
#[cfg(windows)]
const SNAPSHOT_TRIES: usize = 4;

/// Every `(pid, parent pid)` this host's process snapshot holds, or `None` if it
/// would not give one.
///
/// Read strictly, for the reason the Unix listing is: a snapshot that could not
/// be taken, one whose walk stopped on anything but running out of processes,
/// and one that does not hold the process reading it are each not a listing.
/// The caller is told the tree is unknown rather than handed part of one,
/// because the row that was dropped could be the descendant that matters and the
/// process a teardown misses is the expensive one.
#[cfg(windows)]
fn toolhelp_snapshot() -> Option<Vec<(u32, u32)>> {
    use windows_sys::Win32::Foundation::{CloseHandle, ERROR_BAD_LENGTH, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, TH32CS_SNAPPROCESS,
    };

    for _ in 0..SNAPSHOT_TRIES {
        // SAFETY: the flag is the documented one for a process list and the call
        // borrows nothing from this frame.
        let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
        if snapshot == INVALID_HANDLE_VALUE {
            // llmlint: ignore[changed_behavior_has_e2e] neither arm is a state a test can
            // ask for: `ERROR_BAD_LENGTH` is the host's own list moving under the call.
            if std::io::Error::last_os_error().raw_os_error() == Some(ERROR_BAD_LENGTH as i32) {
                continue;
            }
            return None;
        }
        let walked = walk_snapshot(snapshot);
        // SAFETY: the handle came from `CreateToolhelp32Snapshot` above and is
        // closed once, on every path out of this loop.
        unsafe { CloseHandle(snapshot) };
        return walked;
    }
    None
}

/// Read one snapshot from end to end.
///
/// Split out of [`toolhelp_snapshot`] so the handle is closed on one path
/// whatever the walk answers.
///
/// `ERROR_NO_MORE_FILES` is the one ending that means the whole list was read.
/// Anything else is a walk that stopped early, and the rows it did collect are
/// a partial listing rather than a short one.
#[cfg(windows)]
fn walk_snapshot(snapshot: windows_sys::Win32::Foundation::HANDLE) -> Option<Vec<(u32, u32)>> {
    use windows_sys::Win32::Foundation::ERROR_NO_MORE_FILES;
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        Process32FirstW, Process32NextW, PROCESSENTRY32W,
    };

    // SAFETY: `PROCESSENTRY32W` is a plain-data structure with no invalid bit
    // patterns, and the call below overwrites it before anything is read.
    let mut entry: PROCESSENTRY32W = unsafe { std::mem::zeroed() };
    entry.dwSize = u32::try_from(std::mem::size_of::<PROCESSENTRY32W>()).ok()?;
    let mut found: Vec<(u32, u32)> = Vec::new();
    // SAFETY: `snapshot` is a live snapshot handle and `entry` is owned by this
    // frame with its `dwSize` set, which is what the call requires of it.
    let mut more = unsafe { Process32FirstW(snapshot, &raw mut entry) };
    while more != 0 {
        found.push((entry.th32ProcessID, entry.th32ParentProcessID));
        // SAFETY: as above; `entry` is reused for every row by design.
        more = unsafe { Process32NextW(snapshot, &raw mut entry) };
    }
    // llmlint: ignore[changed_behavior_has_e2e] a walk that stops part-way needs the host's
    // own snapshot to fail mid-iteration, which nothing can ask it to do.
    if std::io::Error::last_os_error().raw_os_error() != Some(ERROR_NO_MORE_FILES as i32) {
        return None;
    }
    // llmlint: ignore[changed_behavior_has_e2e] a host that answered with somebody else's
    // process list is not a state a test can put it in.
    found
        .iter()
        .any(|(pid, _)| *pid == self::pid())
        .then_some(found)
}

/// When this host says a process was created, as the count the platform keeps it
/// in.
///
/// Read for one purpose — putting a claimed parent in order against its claimed
/// child in [`process_table`] — and deliberately not for liveness. A Windows
/// process *object* outlives the process while any handle to it is open, so a
/// creation time says a pid was issued then and never that it is still held;
/// [`process_start_token`] is the reading that pairs it with an exit check, and
/// this one must not be mistaken for it.
///
/// `None` is "this host would not say", which drops the link rather than
/// following it.
#[cfg(windows)]
fn created_at(pid: u32) -> Option<u64> {
    use windows_sys::Win32::Foundation::{CloseHandle, FILETIME};
    use windows_sys::Win32::System::Threading::{
        GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    };

    // SAFETY: `OpenProcess` returns a null handle on failure and a handle this
    // function closes on success; no borrowed memory crosses the boundary.
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if handle.is_null() {
        return None;
    }
    let mut created = FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    };
    let mut exited = created;
    let mut kernel = created;
    let mut user = created;
    // SAFETY: `handle` is a live handle and every out-parameter is a `FILETIME`
    // this frame owns for the duration of the call.
    let read = unsafe {
        GetProcessTimes(
            handle,
            &raw mut created,
            &raw mut exited,
            &raw mut kernel,
            &raw mut user,
        )
    };
    // SAFETY: the handle came from `OpenProcess` above and is closed once.
    unsafe { CloseHandle(handle) };
    (read != 0).then(|| u64::from(created.dwHighDateTime) << 32 | u64::from(created.dwLowDateTime))
}
// llmlint: ignore-end[invalid_states_unrepresentable]

/// Whether a process *may* be live on this host.
///
/// Deliberately asymmetric: `false` is a proof that the process is gone, and
/// every other answer — including one this host cannot take, such as a pid
/// recorded on another machine — is `true`. A view that sends a planner to tear
/// down live work is the worse error, so an unknown resolves toward "still
/// working".
pub fn process_may_be_live(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    platform_process_may_be_live(pid)
}

#[cfg(unix)]
fn platform_process_may_be_live(pid: u32) -> bool {
    let Ok(raw) = i32::try_from(pid) else {
        return true;
    };
    // SAFETY: `kill` with signal 0 performs the permission and existence checks
    // without delivering anything. It touches no memory this call owns.
    let rc = unsafe { libc::kill(raw, 0) };
    if rc == 0 {
        return true;
    }
    // ESRCH is the only proof of absence. EPERM means it exists and is
    // someone else's, and anything else is a question this host cannot answer.
    std::io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH)
}

#[cfg(windows)]
fn platform_process_may_be_live(pid: u32) -> bool {
    use windows_sys::Win32::Foundation::{CloseHandle, ERROR_INVALID_PARAMETER, WAIT_OBJECT_0};
    use windows_sys::Win32::System::Threading::{
        OpenProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE,
    };

    // SAFETY: `OpenProcess` returns a null handle on failure and a handle this
    // function closes on success; no borrowed memory crosses the boundary.
    let handle = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, pid) };
    if handle.is_null() {
        // A pid that never existed is rejected as an invalid parameter; every
        // other failure (a permission refusal, most of all) leaves the question
        // open, so it resolves toward live.
        return std::io::Error::last_os_error().raw_os_error()
            != Some(ERROR_INVALID_PARAMETER as i32);
    }
    // A process handle becomes signalled when — and only when — the process has
    // terminated, so a zero-millisecond wait is the whole question. Asked this
    // way rather than through `GetExitCodeProcess`, whose "still running" answer
    // is the sentinel `STILL_ACTIVE`, which is also the exit code `259` of a
    // process that has genuinely exited.
    //
    // SAFETY: `handle` is a live handle and a zero timeout returns immediately.
    let waited = unsafe { WaitForSingleObject(handle, 0) };
    // SAFETY: the handle came from `OpenProcess` above and is closed once.
    unsafe { CloseHandle(handle) };
    // `WAIT_OBJECT_0` is the one proof of absence: `WAIT_TIMEOUT` is a process
    // still running, and `WAIT_FAILED` is a question this host cannot answer.
    waited != WAIT_OBJECT_0
}

/// Whether a process has **terminated and is only waiting for its parent to reap
/// it**.
///
/// Asked separately because it is the one death both halves of the ordinary proof
/// report as life. A terminated child whose parent has not `wait`ed for it keeps
/// its pid — that is the whole reason the kernel keeps the entry — so
/// [`process_may_be_live`] answers `true` for it, and `/proc/<pid>/stat` still
/// carries the very start ticks [`process_start_token`] was read from, so a token
/// recorded while it was working still matches. Driven on a Linux host on
/// 2026-09-09: `state field: Z | start ticks: 176110055 | kill(pid,0) succeeded`.
/// Only the state field moves.
///
/// That matters most where it is most likely: a process killed by a parent that
/// then goes on running is a zombie until that parent reaps it or dies, which is
/// exactly what a watch killed out from under a supervisor looks like.
///
/// `true` only where this host **says so**. Every other answer — a process that
/// is running, a pid this host will not describe — is `false`, because this is a
/// reading of one specific state rather than a liveness verdict: a caller for
/// which the unknown resolves toward "gone" gets that from the token comparison
/// beside this, which needs the same unreadable record.
pub fn process_terminated_awaiting_parent(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    platform_process_terminated_awaiting_parent(pid)
}

/// From Linux's own process record: field 3 of `/proc/<pid>/stat`, which is `Z`
/// for a terminated process nobody has reaped.
///
/// Parsed from the final `)` for the reason [`platform_process_start_token`]
/// states — the parenthesized command in field 2 may itself hold spaces and
/// parentheses — after which the state is the first whitespace-separated value.
#[cfg(target_os = "linux")]
fn platform_process_terminated_awaiting_parent(pid: u32) -> bool {
    let Ok(stat) = std::fs::read_to_string(format!("/proc/{pid}/stat")) else {
        return false;
    };
    stat.rsplit_once(')')
        .and_then(|(_, after_command)| after_command.split_whitespace().next())
        == Some(ZOMBIE_STATE)
}

/// Through `ps` on the Unix targets without procfs, in the fixed environment a
/// start token read through `ps` uses and for the same reason: the reading has to
/// be a function of the process rather than of whoever is asking.
///
/// `state` is a code whose first character is the state itself and whose
/// remainder is the flags `ps` decorates it with, so a zombie is `Z` followed by
/// anything.
#[cfg(all(unix, not(target_os = "linux")))]
fn platform_process_terminated_awaiting_parent(pid: u32) -> bool {
    crate::rendercost::process_spawned("ps");
    let Ok(listed) = std::process::Command::new("ps")
        .args(["-p", &pid.to_string(), "-o", "state="])
        .env("TZ", "UTC")
        .env("LC_ALL", "C")
        .stderr(std::process::Stdio::null())
        .timed_output()
    else {
        return false;
    };
    if !listed.status.success() {
        return false;
    }
    String::from_utf8_lossy(&listed.stdout)
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .is_some_and(|state| state.starts_with(ZOMBIE_STATE))
}

/// Never on Windows, and not because the question is unanswerable there: a
/// terminated process is not a live one whoever still holds a handle to it, and
/// [`process_may_be_live`] already says so — it asks the handle, which becomes
/// signalled when and only when the process ends, so there is no state here that
/// reads as alive.
#[cfg(windows)]
fn platform_process_terminated_awaiting_parent(_pid: u32) -> bool {
    false
}

/// How a Unix host spells a terminated process its parent has not reaped.
#[cfg(unix)]
const ZOMBIE_STATE: &str = "Z";

/// What a host says about when one process started, kept as the opaque thing it
/// is.
///
/// A newtype rather than a `String` because there is exactly one operation on
/// it — asking whether a *recorded* token is this same process's — and every
/// other thing a string invites is a bug: it is not a time to parse, not an
/// order to sort by, and not text to render. The one comparison also carries the
/// rule that makes it a proof, which a bare `==` between two strings does not:
/// an **empty** recorded token never matches. Empty is what a lock written
/// before this field existed carries, and what a host that would not answer
/// leaves behind, and reading either as agreement would let two absences prove
/// each other.
#[derive(Debug, Clone)]
pub struct StartToken {
    recorded: String,
    /// The pid the legacy spelling is asked of, only when a record needs it.
    #[cfg(target_os = "linux")]
    pid: u32,
    /// `ps lstart` for that pid, asked **lazily**: a
    /// record carrying the procfs spelling is decided by procfs alone, and asking
    /// `ps` for every live pid regardless was the bulk of `onepipeline host`'s
    /// steady-state wall clock — one process spawned per live dispatch.
    #[cfg(target_os = "linux")]
    legacy_ps: std::cell::OnceCell<Option<String>>,
}

impl PartialEq for StartToken {
    fn eq(&self, other: &Self) -> bool {
        #[cfg(target_os = "linux")]
        {
            self.recorded == other.recorded && self.pid == other.pid
        }
        #[cfg(not(target_os = "linux"))]
        {
            self.recorded == other.recorded
        }
    }
}

impl Eq for StartToken {}

impl StartToken {
    /// The token as a record on disk carries it.
    pub fn recorded(&self) -> &str {
        &self.recorded
    }

    /// Whether a token recorded earlier is this same process's.
    ///
    /// The empty one is never anybody's, for the reason on the type.
    pub fn matches(&self, recorded: &str) -> bool {
        self.reads(recorded) == TokenReading::Same
    }

    /// How a token recorded earlier reads against this process's.
    pub(crate) fn reads(&self, recorded: &str) -> TokenReading {
        if recorded.is_empty() {
            return TokenReading::Different;
        }
        if self.recorded == recorded {
            return TokenReading::Same;
        }
        #[cfg(target_os = "linux")]
        {
            // A procfs token that differs is a different process; only a record
            // in the older `ps` spelling is worth a `ps`.
            if recorded.starts_with(PROC_STAT_TOKEN) {
                return TokenReading::Different;
            }
            let now = self
                .legacy_ps
                .get_or_init(|| ps_process_start_token(self.pid));
            legacy_reading(now.as_deref(), recorded)
        }
        #[cfg(target_os = "macos")]
        {
            macos_reading(&self.recorded, recorded)
        }
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        {
            TokenReading::Different
        }
    }
}

/// A macOS record that is not this process's token word for word. One in the
/// older spelling — `lstart` alone, written by a build before the microseconds
/// were — is the same where its second is this process's, at the one-second
/// resolution it was written to, so a run a previous build launched stays
/// stoppable; anything else is another process.
///
/// Pure, so it is compiled into every target's tests and held on hosts that are
/// not macOS too.
// llmlint: ignore[changed_behavior_has_e2e] what this tells apart is one pid handed to a second
// process inside the second the first started in, and no test can ask a host to reuse a pid that
// fast; every journey that records a start and reads it back runs through here on macOS, and
// `a_macos_start_token_tells_apart_two_starts_in_one_second` holds each spelling on every host.
#[cfg(any(test, target_os = "macos"))]
fn macos_reading(now: &str, recorded: &str) -> TokenReading {
    let legacy = !recorded.contains(START_MICROS);
    match now.split_once(START_MICROS) {
        Some((second, _)) if legacy && second == recorded => TokenReading::Same,
        _ => TokenReading::Different,
    }
}

/// What comparing a recorded start token with a process's own says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TokenReading {
    /// The same process, to the resolution the token is spelled at.
    Same,
    /// Another process: the host answered, in a spelling that does not drift,
    /// with a different start.
    Different,
    /// Neither can be said. Linux's `ps lstart` is boot time plus the process's
    /// start ticks, and boot time is recomputed from the wall clock at every
    /// read, so the same process can read a second apart, or further after the
    /// clock is stepped. A record in that spelling that no longer reads the same
    /// is therefore not proof its process ended. Linux's alone: the other
    /// platforms' tokens are stored starts that do not drift.
    #[cfg(target_os = "linux")]
    Inexact,
}

/// A record that is not procfs's spelling against what `ps` says now. One in
/// `ps lstart`'s is the same within the one second it is spelled to, and
/// otherwise [`TokenReading::Inexact`], never [`TokenReading::Different`]; one in
/// neither spelling is no start this host could have given, so it is different —
/// unless `ps` answers it word for word, when it proves neither and is inexact.
#[cfg(target_os = "linux")]
fn legacy_reading(now: Option<&str>, recorded: &str) -> TokenReading {
    match (now.and_then(lstart_seconds), lstart_seconds(recorded)) {
        (_, None) if now == Some(recorded) => TokenReading::Inexact,
        (_, None) => TokenReading::Different,
        _ if now == Some(recorded) => TokenReading::Same,
        (Some(now), Some(then)) if now.abs_diff(then) <= 1 => TokenReading::Same,
        _ => TokenReading::Inexact,
    }
}

/// Seconds since the epoch of a `ps -o lstart=` answer read in UTC and the C
/// locale, as `Sun Oct 11 19:23:36 2026`; `None` for anything else, a date that
/// does not exist or names the wrong weekday included, so a malformed record is
/// refused rather than normalized into some other second.
#[cfg(target_os = "linux")]
fn lstart_seconds(lstart: &str) -> Option<i64> {
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    // 1970-01-01 was a Thursday.
    const WEEKDAYS: [&str; 7] = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"];
    let fields: Vec<&str> = lstart.split_whitespace().collect();
    let [weekday, month, day, time, year] = fields.as_slice() else {
        return None;
    };
    let month = i64::try_from(MONTHS.iter().position(|name| name == month)? + 1).ok()?;
    let day: i64 = day.parse().ok()?;
    // No process on a Linux host started before the epoch, and four digits is
    // all `lstart` spells a year with.
    let year: i64 = year
        .parse()
        .ok()
        .filter(|year| (1970..=9999).contains(year))?;
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let days_in_month = match month {
        2 if leap => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    };
    let mut clock = time.split(':').map(str::parse::<i64>);
    let (Some(Ok(hours)), Some(Ok(minutes)), Some(Ok(seconds)), None) =
        (clock.next(), clock.next(), clock.next(), clock.next())
    else {
        return None;
    };
    if !(1..=days_in_month).contains(&day)
        || !(0..24).contains(&hours)
        || !(0..60).contains(&minutes)
        || !(0..60).contains(&seconds)
    {
        return None;
    }
    // Days from 1970-01-01 to the civil date, by Howard Hinnant's algorithm.
    let shifted = if month <= 2 { year - 1 } else { year };
    let era = shifted.div_euclid(400);
    let of_era = shifted - era * 400;
    let of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    let of_cycle = of_era * 365 + of_era / 4 - of_era / 100 + of_year;
    let days = era * 146_097 + of_cycle - 719_468;
    let named = usize::try_from(days.rem_euclid(7)).ok()?;
    (WEEKDAYS[named] == *weekday).then_some(days * 86_400 + hours * 3_600 + minutes * 60 + seconds)
}

/// When a process started, as an opaque token this host can compare a later
/// reading against.
///
/// The half of a liveness proof a pid alone cannot give. A pid is reused, so a
/// record naming one is evidence about the process that took it only while that
/// process is still the one holding it — and a record that has been sitting on
/// disk for two days is exactly where that stops being true. Recorded beside the
/// pid and compared for equality afterwards: the same host gets the same answer
/// for the same process and a different one for its successor.
///
/// The reading is a function of the **process**, never of who is reading it. One
/// process is written down by the driver that took the run's lock and read back
/// by whatever session goes looking, and those two share a host and nothing else
/// — not a working directory, not a login, not a `TZ`. A token that moved with
/// the reader's environment would make one live process disagree with itself,
/// which reads as a pid that has been handed to something else; see
/// [`platform_process_start_token`] for what that cost and how it is pinned.
///
/// Opaque on purpose — never parsed, never ordered, never rendered as a time.
/// What makes it a proof is that two readings agree, not what either one says.
///
/// `None` is "this host would not say", which is **neither** verdict: a caller
/// has an unproven row rather than a live one or a dead one, and reporting it as
/// either is the misreading this exists to stop.
pub fn process_start_token(pid: u32) -> Option<StartToken> {
    if pid == 0 {
        return None;
    }
    platform_process_start_token(pid)
}

/// What one record says about one pid on this host.
///
/// Shared by everything that acts on a recorded pid — a stop aiming a teardown,
/// an adoption deciding whether anything is still driving, a view saying
/// `DRIVER DEAD` — because a pid alone is one reading and each of those
/// deciding it separately is a second liveness to keep true. Windows in
/// particular hands a freed pid on within moments, and a suite spawning
/// processes at the rate this one does *observes* that: a driver that has
/// exited leaves its pid in the launch record, and by the time anything reads
/// it the host has given it to a stranger.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Claim {
    /// Still the process the record was written for: its stamp says so.
    Proved,
    /// Not a process at all — the pid is gone.
    Gone,
    /// A live process this host says is **not** the one the record named. The
    /// recorded process is over and its pid has been handed on, so there is
    /// nothing here to stop, nothing driving, and nothing unresolved either.
    Reissued,
    /// A live process whose record carries no stamp to compare — every record a
    /// build before the field existed wrote.
    Unstamped,
    /// A live process this host would not describe, so there was nothing to
    /// compare its record against.
    HostSilent,
    /// A live process whose record's start token is in a spelling that drifts
    /// and no longer reads the same: see [`TokenReading::Inexact`].
    #[cfg(target_os = "linux")]
    Inexact,
}

impl Claim {
    /// Whether the record's process is proved over: gone outright, or a pid
    /// the host has since given to somebody else. Neither of the two open
    /// answers is that — an unstamped or undescribed live pid resolves toward
    /// "still working", for the reason on [`process_may_be_live`].
    pub(crate) fn is_over(&self) -> bool {
        matches!(self, Self::Gone | Self::Reissued)
    }
}

/// Whether `pid` is still the process a record stamped `started` was written
/// for.
///
/// The order of the answers is the point. A stamp that matches is the only
/// proof, and everything else is read against whether the pid is a process at
/// all: one that is gone ends the question, and one that is live is either
/// somebody else's — the host answered with a different stamp — or a pid this
/// build has nothing to compare, which is *cannot say* rather than *nothing is
/// running there*.
pub(crate) fn claim_on(pid: u32, started: &str) -> Claim {
    let reading = process_start_token(pid).map(|token| token.reads(started));
    match reading {
        Some(TokenReading::Same) => Claim::Proved,
        _ if !process_may_be_live(pid) => Claim::Gone,
        #[cfg(target_os = "linux")]
        Some(TokenReading::Inexact) => Claim::Inexact,
        Some(TokenReading::Different) if !started.is_empty() => Claim::Reissued,
        Some(TokenReading::Different) => Claim::Unstamped,
        None => Claim::HostSilent,
    }
}

/// Directly from Linux's process record. Field 22 of `/proc/<pid>/stat` is the
/// process's start time in clock ticks after boot, so it is fixed at creation
/// and does not move when wall-clock discipline changes the relationship
/// between uptime and UTC.
///
/// This deliberately replaces the formerly shared Unix `ps lstart` reading on
/// Linux while leaving macOS on that path below. A single implementation cannot
/// serve both: macOS has no procfs, while Linux procps reconstructs `lstart` as
/// the current wall clock less elapsed uptime. That reconstruction was observed
/// to move backwards for one live pid, so equality made every old record decay.
/// Linux's kernel-relative value costs PID-reuse discrimination only at the
/// kernel clock-tick resolution (normally finer than `ps`'s one second); a pid
/// reused at the identical tick is the remaining indistinguishable case.
///
/// Parse from the final `)`: the parenthesized command in field 2 may itself
/// contain spaces or parentheses. After it, field 3 is the first whitespace
/// separated value, making field 22 index 19 in that suffix.
#[cfg(target_os = "linux")]
fn platform_process_start_token(pid: u32) -> Option<StartToken> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let after_command = stat.rsplit_once(')')?.1;
    let started = after_command.split_whitespace().nth(19)?;
    let recorded = started
        .parse::<u64>()
        .ok()
        .map(|ticks| format!("{PROC_STAT_TOKEN}{ticks}"))?;
    Some(StartToken {
        recorded,
        // Older Linux builds persisted `ps lstart`. Keep reading that spelling
        // so an in-flight pre-upgrade run remains stoppable. This compatibility
        // path inherits the old token's one-second PID-reuse resolution and
        // clock drift, but new records always use the stable procfs value.
        pid,
        legacy_ps: std::cell::OnceCell::new(),
    })
}

/// Through the kernel's own record on macOS, and through `ps` on the other
/// supported Unix targets, because none of them exposes Linux's procfs record.
///
/// **macOS starts no other program for it.** Reading `ps` means reading its
/// output to the end, and on macOS the end of a pipe is not this process's to
/// decide: the standard library makes a pipe and only then marks it
/// close-on-exec, because the platform has no `pipe2`, so a child another thread
/// of this process starts at that moment inherits the pipe's write end and holds
/// the read open for as long as it lives. A dispatch's registration asks for its
/// process's start while the run's other dispatches are being started, so a
/// sibling dispatch held open inherited that `ps`'s pipe and the registration
/// never returned — the dispatch was never read, and its node never settled. The
/// kernel answers the same fact with no child and no pipe: `proc_pidinfo`'s
/// `PROC_PIDTBSDINFO` start `timeval`, the one `ps` renders as `lstart`, and it
/// answers for a zombie too. Its second is spelled exactly as `ps -o lstart=`
/// spells it in UTC and the C locale — see [`lstart_spelling`] — so a record a
/// build that asked `ps` wrote still reads the same.
///
/// `lstart` is spelled to the second, which cannot tell apart two processes
/// started within one: a driver retained to displace another can take that
/// one's pid and its record would read as claimed before the driver had done
/// anything. So on macOS the kernel's microseconds of the same start follow the
/// second, see `kernel_start`. Where the kernel will not say there is no token:
/// a second alone would read as another process against the record this very
/// process wrote.
#[cfg(target_os = "macos")]
fn platform_process_start_token(pid: u32) -> Option<StartToken> {
    let (second, micros) = kernel_start(pid)?;
    let recorded = format!("{}{START_MICROS}{micros:06}", lstart_spelling(second)?);
    Some(StartToken { recorded })
}

/// On the Unix targets that are neither Linux nor macOS, `ps`'s `lstart`, which
/// those targets render from the process's stored start, so it stays fixed for
/// the life of the process. Their pipes are made close-on-exec atomically, so the
/// read ends when `ps` does.
///
/// **Asked in a fixed environment**, and that is what makes two readings
/// comparable at all. `lstart` is not a fact `ps` copies out; it is that fact
/// *rendered*, and `ps` renders it through the reader's own environment —
/// `localtime` for the zone, and on the BSDs `strftime("%c")` for the words. So
/// the same live process answers `Mon Aug 17 11:22:34 2026` to one reader and
/// `Mon Aug 17 07:22:34 2026` to another standing in a different `TZ`, and two
/// readings that disagree are what a caller comparing them reads as *a different
/// process*. That is not a hypothetical: a run adopted from one session and
/// looked at from another is two processes with two environments, and the view
/// that exists to say whether its dispatches are alive reported them dead.
/// Pinning the zone and locale on the child leaves the reading a function of the
/// process alone. These targets keep the one-second spelling.
///
/// Read strictly. A `ps` that cannot run, exits non-zero, or writes bytes this
/// cannot decode is not an answer, and neither is an empty line — a token
/// nothing produced would compare equal to another one nothing produced, which
/// would make two different processes prove each other. Neither is an answer of
/// **more than one line**: one process was asked about, and a host that wrote
/// anything beside its answer is one whose reading cannot be compared against a
/// reading taken when it was well. Folding that into one string would make a
/// live process disagree with its own recorded stamp, which a caller reads as a
/// pid handed to somebody else — the one verdict that must never come from the
/// host misbehaving rather than from the process ending.
#[cfg(all(unix, not(any(target_os = "linux", target_os = "macos"))))]
fn platform_process_start_token(pid: u32) -> Option<StartToken> {
    let recorded = ps_process_start_token(pid)?;
    Some(StartToken { recorded })
}

/// What a macOS start token carries between `lstart`'s second and the kernel's
/// microseconds of it.
#[cfg(any(test, target_os = "macos"))]
const START_MICROS: &str = " +0.";

/// `seconds` since the epoch as `ps -o lstart=` spells them in UTC and the C
/// locale — `strftime("%c")`, which is `%a %b %e %H:%M:%S %Y`, as
/// `Sun Oct 11 19:23:36 2026` and `Thu Jan  1 00:00:00 1970` — or `None` past
/// the four-digit years that spelling has.
///
/// Spelled here rather than asked of `ps`, for the reason on macOS's
/// [`platform_process_start_token`]; the inverse of Linux's `lstart_seconds`.
/// Pure, so it is compiled into every target's tests and held on hosts that are
/// not macOS too.
#[cfg(any(test, target_os = "macos"))]
fn lstart_spelling(seconds: u64) -> Option<String> {
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    // 1970-01-01 was a Thursday.
    const WEEKDAYS: [&str; 7] = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"];
    let days = i64::try_from(seconds / 86_400).ok()?;
    let of_day = seconds % 86_400;
    // The civil date of a day count from 1970-01-01, by Howard Hinnant's algorithm.
    let shifted = days + 719_468;
    let era = shifted.div_euclid(146_097);
    let of_era = shifted - era * 146_097;
    let year_of_era = (of_era - of_era / 1_460 + of_era / 36_524 - of_era / 146_096) / 365;
    let of_year = of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let from_march = (5 * of_year + 2) / 153;
    let day = of_year - (153 * from_march + 2) / 5 + 1;
    let month = if from_march < 10 {
        from_march + 3
    } else {
        from_march - 9
    };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    if year > 9_999 {
        return None;
    }
    let weekday = WEEKDAYS[usize::try_from(days.rem_euclid(7)).ok()?];
    let month = MONTHS[usize::try_from(month - 1).ok()?];
    Some(format!(
        "{weekday} {month} {day:>2} {:02}:{:02}:{:02} {year}",
        of_day / 3_600,
        of_day % 3_600 / 60,
        of_day % 60
    ))
}

/// The second and the microseconds of `pid`'s start the kernel recorded, or
/// `None` where it will not say: no such process, or an answer that is not the
/// whole record.
///
/// A non-zero `arg` is what asks this flavor to answer for a zombie as well:
/// XNU's `proc_pidinfo` looks among exited, unreaped processes for
/// `PROC_PIDTBSDINFO` only when it is set, and reads it for nothing else. With
/// it zero, a child that had already exited — a dispatch or a retained driver
/// that settled at once — had no token, so its claim was refused and a record
/// naming another process read as its own.
#[cfg(target_os = "macos")]
fn kernel_start(pid: u32) -> Option<(u64, u64)> {
    const FIND_ZOMBIE: u64 = 1;
    let pid = libc::c_int::try_from(pid).ok()?;
    let size = libc::c_int::try_from(std::mem::size_of::<libc::proc_bsdinfo>()).ok()?;
    let mut info = std::mem::MaybeUninit::<libc::proc_bsdinfo>::uninit();
    // SAFETY: `info` is writable storage of the flavor's struct and `size` is
    // its exact size, so the kernel writes nothing beyond it.
    let written = unsafe {
        libc::proc_pidinfo(
            pid,
            libc::PROC_PIDTBSDINFO,
            FIND_ZOMBIE,
            info.as_mut_ptr().cast(),
            size,
        )
    };
    // llmlint: ignore[changed_behavior_has_e2e] a short `proc_pidinfo` answer or a
    // microsecond field of a million or more is the kernel misreporting a process, not a state a
    // test can put it in; a process that is not there at all answers nothing, which every
    // journey that reads a dispatch that has gone drives.
    if written != size {
        return None;
    }
    // SAFETY: the kernel answered with the whole struct, so every field is set.
    let info = unsafe { info.assume_init() };
    (info.pbi_start_tvusec < 1_000_000).then_some((info.pbi_start_tvsec, info.pbi_start_tvusec))
}

/// How a Linux start token is spelled ahead of its clock ticks.
#[cfg(target_os = "linux")]
const PROC_STAT_TOKEN: &str = "linux-proc-stat:";

#[cfg(all(unix, not(target_os = "macos")))]
fn ps_process_start_token(pid: u32) -> Option<String> {
    crate::rendercost::process_spawned("ps");
    let listed = std::process::Command::new("ps")
        .args(["-p", &pid.to_string(), "-o", "lstart="])
        // `LC_ALL` rather than `LC_TIME`, because it is the one that overrides
        // whatever else the reader's environment sets.
        .env("TZ", "UTC")
        .env("LC_ALL", "C")
        .stderr(std::process::Stdio::null())
        .timed_output()
        .ok()?;
    if !listed.status.success() {
        return None;
    }
    one_line_answer(&String::from_utf8(listed.stdout).ok()?)
}

/// The one line `answer` holds once blank lines are set aside, or `None` where it
/// holds none or more than one: `ps -p PID` was asked about one process, and an
/// answer with anything beside that line is no answer at all, wherever the extra
/// line falls. Taking either line as the token would make a live process read as
/// another against its own record, for the reason on [`platform_process_start_token`].
///
/// Pure, so it is compiled into every target's tests and held on hosts that do not
/// ask `ps` too.
#[cfg(any(test, all(unix, not(target_os = "macos"))))]
fn one_line_answer(answer: &str) -> Option<String> {
    let mut lines = answer
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty());
    let token = lines.next()?.to_string();
    lines.next().is_none().then_some(token)
}

/// The creation time this platform keeps on the process itself, which is the
/// same fact `lstart` reports on the other one — asked together with whether the
/// process has actually exited, because here the creation time alone is not a
/// liveness proof.
///
/// A Windows process *object* outlives the process: while any handle to it is
/// still open, the pid keeps resolving and `GetProcessTimes` keeps answering
/// with the creation time of the run that has already ended. So the creation
/// time on its own says "a process by this pid was created then", not "a process
/// by this pid is running" — and a caller comparing it against a recorded token
/// would get a match for a dispatch that died two days ago. That is the exact
/// misreading this token exists to stop, so the exit is checked here rather than
/// left to the caller: a signalled handle means the process has terminated, and
/// a terminated process has no start to give.
///
/// The two rights are asked for together and a refusal of either is no answer at
/// all. Downgrading to whichever right was granted would hand back a creation
/// time this cannot pair with an exit check, which is the unproven half on its
/// own — and `None` is already the honest way to say a host will not answer.
#[cfg(windows)]
fn platform_process_start_token(pid: u32) -> Option<StartToken> {
    use windows_sys::Win32::Foundation::{CloseHandle, FILETIME, WAIT_TIMEOUT};
    use windows_sys::Win32::System::Threading::{
        GetProcessTimes, OpenProcess, WaitForSingleObject, PROCESS_QUERY_LIMITED_INFORMATION,
        PROCESS_SYNCHRONIZE,
    };

    // SAFETY: `OpenProcess` returns a null handle on failure and a handle this
    // function closes on success; no borrowed memory crosses the boundary.
    let handle = unsafe {
        OpenProcess(
            PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
            0,
            pid,
        )
    };
    if handle.is_null() {
        return None;
    }
    let mut created = FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    };
    let mut exited = created;
    let mut kernel = created;
    let mut user = created;
    // SAFETY: `handle` is a live handle and every out-parameter is a `FILETIME`
    // this frame owns for the duration of the call.
    let read = unsafe {
        GetProcessTimes(
            handle,
            &raw mut created,
            &raw mut exited,
            &raw mut kernel,
            &raw mut user,
        )
    };
    // Asked after the times and not before, so the last thing this knows about
    // the process is that it had not exited. Asked the way `process_may_be_live`
    // asks it, and for that function's reason: a process handle becomes signalled
    // when and only when the process has terminated, which `GetExitCodeProcess`
    // cannot say as cleanly because its "still running" sentinel `STILL_ACTIVE`
    // is also the genuine exit code 259.
    //
    // SAFETY: `handle` is a live handle and a zero timeout returns immediately.
    let waited = unsafe { WaitForSingleObject(handle, 0) };
    // SAFETY: the handle came from `OpenProcess` above and is closed once.
    unsafe { CloseHandle(handle) };
    // `WAIT_TIMEOUT` — still running — is the only answer that leaves a start to
    // report. `WAIT_OBJECT_0` is a process that has exited, and `WAIT_FAILED` is
    // a question this host would not take; neither is a proof of a live process,
    // and both resolve to "this host will not say".
    (read != 0 && waited == WAIT_TIMEOUT).then(|| filetime_token(&created))
}

/// A Windows creation time as a token records it.
#[cfg(windows)]
fn filetime_token(created: &windows_sys::Win32::Foundation::FILETIME) -> StartToken {
    StartToken {
        recorded: format!("{}:{}", created.dwHighDateTime, created.dwLowDateTime),
    }
}

/// When `child` started, read through the child this process spawned rather
/// than looked up by its pid — the reading a launcher compares the claim its
/// child writes against.
///
/// An unreaped child's pid names that child and nothing else, so on Unix the
/// pid is asked as any other is: a child that has exited and not been reaped
/// still answers with its start.
#[cfg(unix)]
pub(crate) fn child_start_token(child: &std::process::Child) -> Option<StartToken> {
    process_start_token(child.id())
}

/// When `child` started, read through the handle the child holds.
///
/// [`process_start_token`] answers nothing for a process that has exited, for
/// the liveness reason on its Windows reading. A launcher asks something else:
/// not whether its child still runs, but when it started, so that a record
/// naming the child's pid under some *other* start is not read as the child's
/// claim. A child that exits at once — one that refused, or one that claimed
/// and settled — has exited by the time its launcher looks, and a reading by pid
/// would leave that comparison with nothing to compare. The child's own handle
/// pins the process object, so its creation time is still that process's, and
/// is asked with no exit check.
#[cfg(windows)]
pub(crate) fn child_start_token(child: &std::process::Child) -> Option<StartToken> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Foundation::FILETIME;
    use windows_sys::Win32::System::Threading::GetProcessTimes;

    let mut created = FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    };
    let mut exited = created;
    let mut kernel = created;
    let mut user = created;
    // SAFETY: the handle is the child's own, open for as long as `child` is
    // borrowed, and every out-parameter is a `FILETIME` this frame owns for the
    // duration of the call.
    let read = unsafe {
        GetProcessTimes(
            child.as_raw_handle(),
            &raw mut created,
            &raw mut exited,
            &raw mut kernel,
            &raw mut user,
        )
    };
    (read != 0).then(|| filetime_token(&created))
}

/// Open an append-only file so this process is its **only** appender until the
/// handle is dropped.
///
/// Every append to a run's own ledger files goes through one choke point —
/// [`ledger::append_line_healed`](crate::ledger::append_line_healed) — and that
/// function both appends and, when it finds a fragment a dead writer left,
/// truncates it away. The channel's files are not among them: they are the bus's
/// queues, appended through its transport, which takes a lock of its own.
/// Truncation is what makes the exclusion load-bearing: a writer that took no
/// lock and truncated back to the last record boundary would destroy a *whole*
/// record a second writer had appended in between, which is exactly the loss the
/// healing exists to stop. So the lock is taken by every appender, on the same
/// handle the append is made through, and never on the healing path alone.
///
/// The handle is opened for reading too, because the appender has to look at the
/// file's own tail before it writes, and the caller writes through
/// [`append_all`] rather than relying on the open mode — the two platforms give
/// a truncatable handle in different ways, and only one of them can truncate an
/// append-only one.
///
/// The exclusion is between the appenders that take it, and between them only:
/// on both platforms a reader, or a process appending without this lock, opens
/// the file while the handle is held.
pub fn open_locked_append(path: &std::path::Path) -> std::io::Result<std::fs::File> {
    platform_open_locked_append(path)
}

/// [`open_locked_append`] without the wait: `None` while another appender holds
/// the file, so a caller can say it is about to wait before it does.
pub fn try_open_locked_append(path: &std::path::Path) -> std::io::Result<Option<std::fs::File>> {
    platform_try_open_locked_append(path)
}

/// Write all of `bytes` to a handle from [`open_locked_append`] at the end of
/// the file as it stands at the write, not where the handle last looked.
///
/// The lock excludes only the appenders that take it, so a process appending
/// without it may have grown the file since the caller sought to its end. The
/// Unix handle is opened to append, so each write lands at the end already; the
/// Windows one is a plain write handle, and is told the end in the write itself.
pub fn append_all(file: &mut std::fs::File, bytes: &[u8]) -> std::io::Result<()> {
    platform_append_all(file, bytes)
}

#[cfg(unix)]
fn platform_append_all(file: &mut std::fs::File, bytes: &[u8]) -> std::io::Result<()> {
    std::io::Write::write_all(file, bytes)
}

/// `WriteFile` given the offset `0xFFFFFFFF:0xFFFFFFFF` writes at the end of the
/// file, as a handle opened for `FILE_APPEND_DATA` would; `seek_write` passes the
/// offset in exactly those two halves. Each write is one such call, and
/// `write_all` is std's own, short writes and interruptions included.
#[cfg(windows)]
fn platform_append_all(file: &mut std::fs::File, bytes: &[u8]) -> std::io::Result<()> {
    struct AtEnd<'a>(&'a std::fs::File);

    impl std::io::Write for AtEnd<'_> {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            std::os::windows::fs::FileExt::seek_write(self.0, buf, u64::MAX)
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    std::io::Write::write_all(&mut AtEnd(file), bytes)
}

// llmlint: ignore-block[changed_behavior_has_e2e] the contended answer of both arms is
// what `tests/e2e/manager_landings.rs`'s two registration-lock journeys drive, by holding
// the lock while the compiled binary asks for it. What has no journey is an open or lock
// that fails outright, a host condition no portable journey stages, and the Windows arm's
// contention, for the reason the blocking Windows arm below gives: the holder that
// journey needs can only be written on Unix, and this host cannot link the Windows target
// to see a Windows journey pass or fail.
#[cfg(unix)]
fn platform_try_open_locked_append(
    path: &std::path::Path,
) -> std::io::Result<Option<std::fs::File>> {
    use std::os::unix::io::AsRawFd;

    let file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .read(true)
        .open(path)?;
    // SAFETY: the descriptor is one this function just opened and still owns, and
    // `flock` borrows no memory. A non-blocking request does not wait, so it has
    // no wait for a signal to interrupt.
    if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
        return Ok(Some(file));
    }
    let failed = std::io::Error::last_os_error();
    if failed.kind() == std::io::ErrorKind::WouldBlock {
        return Ok(None);
    }
    Err(failed)
}

/// One attempt at the exclusion the waiting arm below retries: the appender
/// lock held, or a sharing violation from a build that still excluded at the
/// open, is another appender holding the file.
#[cfg(windows)]
fn platform_try_open_locked_append(
    path: &std::path::Path,
) -> std::io::Result<Option<std::fs::File>> {
    use windows_sys::Win32::Foundation::ERROR_SHARING_VIOLATION;

    let file = match open_shared_for_append(path) {
        Ok(file) => file,
        Err(e) if e.raw_os_error() == Some(ERROR_SHARING_VIOLATION as i32) => return Ok(None),
        Err(e) => return Err(e),
    };
    Ok(try_lock_appender(&file)?.then_some(file))
}
// llmlint: ignore-end[changed_behavior_has_e2e]

/// `flock(2)`: an advisory exclusive lock, released when the description closes
/// — including when the process holding it dies, which is the case that matters
/// here, since a writer dying mid-record is what leaves the fragment.
///
/// Advisory means it excludes only the writers that take it, which is why
/// `append_line_healed` must stay the sole appender of those files. The runs root is host-local, so
/// the caveat about locks over NFS does not apply.
#[cfg(unix)]
fn platform_open_locked_append(path: &std::path::Path) -> std::io::Result<std::fs::File> {
    use std::os::unix::io::AsRawFd;

    let file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .read(true)
        .open(path)?;
    // SAFETY: as below; this request does not wait.
    if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
        return Ok(file);
    }
    let _waiting = crate::lockwaits::waiting(path);
    loop {
        // SAFETY: the descriptor is one this function just opened and still
        // owns, and `flock` borrows no memory.
        if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX) } == 0 {
            return Ok(file);
        }
        let failed = std::io::Error::last_os_error();
        // A signal delivered while waiting is not a refusal: keep waiting.
        if failed.kind() != std::io::ErrorKind::Interrupted {
            return Err(failed);
        }
    }
}

/// Windows has no advisory lock a reader can ignore: `LockFileEx` is
/// *mandatory*, so a range lock over the file's data would fail every view
/// reading a live run — the one thing this crate's readers must never do. The
/// lock is taken instead on one byte at [`APPENDER_LOCK_BYTE`], far past any end
/// a file of records reaches, which no reader and no write ever touches: it
/// excludes the appenders that ask for it and nothing else, as `flock` does.
///
/// The open itself excludes nobody. It shares reading and writing, so a reader,
/// and a process appending to the file without asking this crate — which Unix
/// has always admitted — open it while this handle is held; a share mode
/// admitting no second writer would refuse them for as long as the append, its
/// heal and its receipt take. Deletion is not shared: nothing removes or renames
/// a ledger file while it is being appended to.
///
/// A plain write handle rather than an append-only one: a handle opened for
/// appending alone cannot be truncated here — setting the end of a file needs
/// write access — and truncating the fragment is half of what the caller does.
/// The record itself goes through [`append_all`], which writes at the end of the
/// file as it stands at that write, so a foreign append that landed after the
/// caller looked at the tail is written after rather than over.
///
/// The lock held is the *contended* answer rather than a failure, and the wait
/// is bounded so an appender can never hang a view or a driver: past the
/// deadline the error is handed back as what it is. So is a sharing violation,
/// which an appender of a build that still excluded at the open hands back.
// llmlint: ignore-block[changed_behavior_has_e2e] the *uncontended* half of this arm is
// driven by every journey that appends, on the Windows leg of CI, which runs the same
// suite, and so is the shared open: `tests/e2e/journal.rs` appends from the test process
// while a held driver has the journal. What has no journey is the contended half, and the
// reason is that the holder a journey needs is a second writer this suite can only be on
// the platform it is written on: `tests/e2e/journal.rs` holds the store with `flock` and
// says so. A Windows journey authored here would be one nobody has ever seen pass or fail
// — this host cannot link that target, let alone run it — which is a worse thing to ship
// than a stated gap.
#[cfg(windows)]
fn platform_open_locked_append(path: &std::path::Path) -> std::io::Result<std::fs::File> {
    use windows_sys::Win32::Foundation::{ERROR_LOCK_VIOLATION, ERROR_SHARING_VIOLATION};

    /// How long an appender waits for the writer ahead of it.
    const DEADLINE: std::time::Duration = std::time::Duration::from_secs(30);

    let waiting_since = std::time::Instant::now();
    let mut waiting = None;
    loop {
        let attempt = open_shared_for_append(path).and_then(|file| {
            if try_lock_appender(&file)? {
                Ok(file)
            } else {
                Err(std::io::Error::from_raw_os_error(
                    ERROR_LOCK_VIOLATION as i32,
                ))
            }
        });
        match attempt {
            Err(e)
                if matches!(
                    e.raw_os_error(),
                    Some(code) if code == ERROR_SHARING_VIOLATION as i32
                        || code == ERROR_LOCK_VIOLATION as i32
                ) && waiting_since.elapsed() < DEADLINE =>
            {
                waiting.get_or_insert_with(|| crate::lockwaits::waiting(path));
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
            other => return other,
        }
    }
}

/// The one byte the Windows appender lock covers: the last offset a signed
/// 64-bit file position can name, which no file of records is ever long enough
/// to reach, so locking it blocks no read or write of the file's data.
#[cfg(windows)]
const APPENDER_LOCK_BYTE: u64 = i64::MAX as u64 - 1;

#[cfg(windows)]
fn open_shared_for_append(path: &std::path::Path) -> std::io::Result<std::fs::File> {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::{FILE_SHARE_READ, FILE_SHARE_WRITE};

    std::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .read(true)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .open(path)
}

/// Take the appender lock on `file` without waiting: `false` while another
/// handle holds it. Released when the handle closes, including when the process
/// holding it dies.
#[cfg(windows)]
fn try_lock_appender(file: &std::fs::File) -> std::io::Result<bool> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Foundation::ERROR_LOCK_VIOLATION;
    use windows_sys::Win32::Storage::FileSystem::{
        LockFileEx, LOCKFILE_EXCLUSIVE_LOCK, LOCKFILE_FAIL_IMMEDIATELY,
    };
    use windows_sys::Win32::System::IO::OVERLAPPED;

    let mut at = OVERLAPPED::default();
    at.Anonymous.Anonymous.Offset = APPENDER_LOCK_BYTE as u32;
    at.Anonymous.Anonymous.OffsetHigh = (APPENDER_LOCK_BYTE >> 32) as u32;
    // SAFETY: the handle is one the caller owns and keeps open across the call,
    // and `at` is a live OVERLAPPED that names the range; a synchronous handle
    // asked not to wait completes before the call returns, so nothing keeps it.
    let locked = unsafe {
        LockFileEx(
            file.as_raw_handle(),
            LOCKFILE_EXCLUSIVE_LOCK | LOCKFILE_FAIL_IMMEDIATELY,
            0,
            1,
            0,
            &raw mut at,
        )
    };
    if locked != 0 {
        return Ok(true);
    }
    let failed = std::io::Error::last_os_error();
    if failed.raw_os_error() == Some(ERROR_LOCK_VIOLATION as i32) {
        return Ok(false);
    }
    Err(failed)
}
// llmlint: ignore-end[changed_behavior_has_e2e]

/// Stop the processes this one starts from inheriting *its own* standard
/// handles.
///
/// Windows creates a process with `bInheritHandles`, which hands over every
/// inheritable handle the parent holds — not only the three the child is being
/// given. So a launcher whose own stdout is a pipe passes that pipe's write end
/// to the driver it starts, and to everything the driver starts in turn;
/// whoever is reading the pipe then waits not for the launcher but for the whole
/// tree. `start --detach` would return to its caller only once the run it
/// detached from had finished, which is the one thing detaching promises not to
/// do. Unix hands over exactly the descriptors it is told to, so there is
/// nothing to disown there.
///
/// Call this only where nothing further will be started that is meant to
/// inherit them: it is this process's whole answer, not one spawn's.
pub fn disown_standard_handles() {
    platform_disown_standard_handles();
}

/// Have a command start **in a process group of its own**, so what it becomes
/// outlives the process that started it.
///
/// A retained driver is started by a process that is about to exit — a launcher
/// returning to its shell, an API server answering a request — and a child
/// started in that process's group takes every signal the group takes: the
/// `SIGINT` a terminal sends its foreground group, and the `SIGHUP` a closing
/// session sends. A driver that died with its launcher would leave every run it
/// held reading `DRIVER DEAD` the moment the person who adopted it pressed
/// Ctrl-C. So it leads a group of its own, which is what `setsid(1)` gives a
/// daemon and what `setpgid(2)` gives a process without needing a program on
/// the host — [`CommandExt::process_group`] is POSIX and answers on macOS, where
/// `setsid` does not ship. A `stop` still reaches it: a teardown walks descent,
/// never the group, and the launch record names the driver's pid.
///
/// Windows has no process group in that sense; its counterpart is
/// `CREATE_NEW_PROCESS_GROUP`, which is what keeps a console's Ctrl-C from
/// reaching the child, and is what this asks for there.
///
/// [`CommandExt::process_group`]: std::os::unix::process::CommandExt::process_group
pub fn in_own_process_group(command: &mut std::process::Command) {
    platform_in_own_process_group(command);
}

/// Have `command` lead a session of its own: no terminal is its, and no signal to this
/// process's group reaches it. Elsewhere than Unix, a process group of its own, which is as
/// far apart as that platform sets a child.
#[cfg(unix)]
pub fn in_own_session(command: &mut std::process::Command) {
    use std::os::unix::process::CommandExt;
    // SAFETY: `setsid` is a system call that allocates nothing, so it may run between the
    // fork and the exec; a child just forked leads no group, so it is not refused.
    unsafe {
        command.pre_exec(|| match libc::setsid() {
            -1 => Err(std::io::Error::last_os_error()),
            _ => Ok(()),
        });
    }
}

#[cfg(not(unix))]
pub fn in_own_session(command: &mut std::process::Command) {
    in_own_process_group(command);
}

/// End this process, which [`in_own_session`] set apart, and every process it started.
pub fn end_own_session() -> ! {
    #[cfg(unix)]
    // SAFETY: `getpid`, `getpgrp` and `kill` take and touch no memory. The signal goes to the
    // group this process leads, and to nothing where it leads none.
    unsafe {
        if libc::getpgrp() == libc::getpid() {
            libc::kill(0, libc::SIGKILL);
        }
    }
    std::process::exit(0)
}

#[cfg(unix)]
fn platform_in_own_process_group(command: &mut std::process::Command) {
    use std::os::unix::process::CommandExt;
    command.process_group(0);
}

// llmlint: ignore-block[changed_behavior_has_e2e] the journey that proves the property —
// `driver::a_detached_adoptions_driver_outlives_its_launcher_and_the_interrupt_its_group_takes`
// — interrupts a process group with `killpg`, and the Windows counterpart of that is
// `GenerateConsoleCtrlEvent` on a console the test runner does not have, so no journey
// can send the Ctrl-C this flag is for. This arm is the platform's own documented
// counterpart of the Unix one: `CREATE_NEW_PROCESS_GROUP` is what stops a console's
// Ctrl-C reaching a child, and it is compiled by the Windows leg.
#[cfg(windows)]
fn platform_in_own_process_group(command: &mut std::process::Command) {
    use std::os::windows::process::CommandExt;
    use windows_sys::Win32::System::Threading::CREATE_NEW_PROCESS_GROUP;
    command.creation_flags(CREATE_NEW_PROCESS_GROUP);
}
// llmlint: ignore-end[changed_behavior_has_e2e]

#[cfg(unix)]
fn platform_disown_standard_handles() {}

#[cfg(windows)]
fn platform_disown_standard_handles() {
    use windows_sys::Win32::Foundation::{
        SetHandleInformation, HANDLE_FLAG_INHERIT, INVALID_HANDLE_VALUE,
    };
    use windows_sys::Win32::System::Console::{
        GetStdHandle, STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE,
    };

    for which in [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE] {
        // SAFETY: `GetStdHandle` returns a handle this process already owns, or
        // a null/invalid one it does not; neither borrows memory.
        let handle = unsafe { GetStdHandle(which) };
        if handle.is_null() || handle == INVALID_HANDLE_VALUE {
            // A process started without that stream has nothing to disown.
            continue;
        }
        // A handle whose flags cannot be changed is one no child could have
        // inherited anyway, so the failure is not worth a diagnostic — least of
        // all on the stream the diagnostic would go to.
        //
        // SAFETY: `handle` is a live handle this process owns, and the call
        // clears one flag on it.
        unsafe { SetHandleInformation(handle, HANDLE_FLAG_INHERIT, 0) };
    }
}

/// While held, a terminating signal of the ones `unix_interrupt::HELD` names runs
/// `then` before it ends the process.
///
/// The one handler anything in this crate installs, and it is bounded: it is
/// held across an out-of-band landing's drafting turn and nothing else, because
/// that turn has cut a worktree into a checkout it does not own, and a person
/// interrupting the landing from a terminal — or closing it — would otherwise
/// leave that checkout's worktree list naming a directory nobody removes. A run's own
/// processes still install none, which is what a `stop`'s `SIGTERM` relies on.
///
/// What the handler itself does is write the signal's number down a pipe — the
/// one async-signal-safe thing it needs — and a thread of this guard's reads it,
/// runs `then`, restores the default action and sends the process that same
/// signal, so it ends exactly as it would have with no handler at all: the
/// same status, seen by the same parent. A signal this process was started
/// ignoring stays ignored, because it would not have ended the process either.
/// Dropping the guard restores what was there before it.
///
/// On Windows the guard installs nothing: a console's Ctrl-C there is not a
/// signal this seam can hold, and the landing's cleanup is its drop alone.
pub(crate) struct OnInterrupt {
    #[cfg(unix)]
    held: Option<unix_interrupt::Held>,
}

/// Hold [`OnInterrupt`] until the guard is dropped, or say why it could not be.
pub(crate) fn on_interrupt(
    then: impl Fn() + Send + 'static,
) -> std::result::Result<OnInterrupt, String> {
    #[cfg(unix)]
    {
        unix_interrupt::hold(Box::new(then)).map(|held| OnInterrupt { held: Some(held) })
    }
    #[cfg(not(unix))]
    {
        drop(then);
        Ok(OnInterrupt {})
    }
}

impl Drop for OnInterrupt {
    fn drop(&mut self) {
        #[cfg(unix)]
        if let Some(held) = self.held.take() {
            held.release();
        }
    }
}

#[cfg(unix)]
mod unix_interrupt {
    use std::sync::atomic::{AtomicI32, Ordering};

    /// The endings a terminal, a closed session or a supervisor gives a landing.
    /// Each must terminate by default, because ending the process of it again is
    /// what [`hold`]'s reader restores the default action to do.
    pub(super) const HELD: [libc::c_int; 3] = [libc::SIGINT, libc::SIGTERM, libc::SIGHUP];

    /// The write end of the held guard's pipe, or `-1` while none is held — read
    /// by the handler, which may touch nothing but an atomic.
    static WAKE: AtomicI32 = AtomicI32::new(-1);

    /// One held guard: the pipe, the thread reading it, and what each signal's
    /// action was before, to put back.
    pub(super) struct Held {
        read: libc::c_int,
        write: libc::c_int,
        before: Vec<(libc::c_int, libc::sigaction)>,
        reader: Option<std::thread::JoinHandle<()>>,
    }

    /// The handler proper, and all it does is hand the signal to the reader: a
    /// handler may call only async-signal-safe functions, and removing a worktree
    /// runs git.
    extern "C" fn relay(signal: libc::c_int) {
        let fd = WAKE.load(Ordering::SeqCst);
        if fd >= 0 {
            // A signal number fits a byte on every platform this builds for, and
            // zero is never one — it is what `release` wakes the reader with.
            let byte = u8::try_from(signal).unwrap_or(u8::MAX);
            // SAFETY: `write` is async-signal-safe, `fd` is the pipe's write end
            // while `WAKE` names it, and the buffer is this frame's one byte.
            unsafe { libc::write(fd, (&raw const byte).cast(), 1) };
        }
    }

    pub(super) fn hold(then: Box<dyn Fn() + Send>) -> Result<Held, String> {
        let mut ends = [0 as libc::c_int; 2];
        // llmlint: ignore[changed_behavior_has_e2e] a pipe the kernel refuses has no
        // seam a journey can reach — it takes exhausting this process's descriptors
        // mid-landing. What it ends in is the ending a draft that cannot start
        // reaches, a landing with no body and the reason on stderr, which
        // `a_draft_that_cannot_start_hands_the_landing_to_onevcs_and_says_why` drives.
        // SAFETY: `ends` is two writable descriptors' worth of memory.
        if unsafe { libc::pipe(ends.as_mut_ptr()) } != 0 {
            return Err(format!(
                "no pipe for the interrupt handler: {}",
                std::io::Error::last_os_error()
            ));
        }
        let [read, write] = ends;
        for fd in ends {
            // SAFETY: both descriptors are this call's own, just opened; a child
            // this process starts must not inherit either.
            unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) };
        }
        if WAKE
            .compare_exchange(-1, write, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            close(read);
            close(write);
            return Err("an interrupt handler is already held".to_owned());
        }
        let reader = std::thread::Builder::new()
            .name("onepipeline-interrupt".into())
            .spawn(move || {
                let Some(signal) = next_signal(read) else {
                    return;
                };
                then();
                // SAFETY: putting a signal's default action back and sending it
                // to this process touch no memory; the default for every held
                // signal is to terminate, which is the ending being restored.
                unsafe {
                    libc::signal(signal, libc::SIG_DFL);
                    libc::kill(libc::getpid(), signal);
                }
                // Delivery to a process is asynchronous; this thread must not
                // return into a program that has been told to end.
                loop {
                    std::thread::park();
                }
            });
        let reader = match reader {
            Ok(reader) => reader,
            // llmlint: ignore[changed_behavior_has_e2e] a thread the host refuses to
            // start has no seam a journey can reach either, and ends in the same
            // could-not-start landing the journey named above drives.
            Err(error) => {
                WAKE.store(-1, Ordering::SeqCst);
                close(read);
                close(write);
                return Err(format!("no thread for the interrupt handler: {error}"));
            }
        };
        let mut before = Vec::new();
        for signal in HELD {
            // SAFETY: `sigaction` with a null new action only reads the current
            // one into memory this frame owns.
            let mut was: libc::sigaction = unsafe { std::mem::zeroed() };
            unsafe { libc::sigaction(signal, std::ptr::null(), &raw mut was) };
            if was.sa_sigaction == libc::SIG_IGN {
                continue;
            }
            // SAFETY: as above; the new action's handler is `relay`, which is
            // async-signal-safe, and its mask is empty.
            let mut now: libc::sigaction = unsafe { std::mem::zeroed() };
            now.sa_sigaction = relay as extern "C" fn(libc::c_int) as libc::sighandler_t;
            now.sa_flags = libc::SA_RESTART;
            unsafe {
                libc::sigemptyset(&raw mut now.sa_mask);
                libc::sigaction(signal, &raw const now, std::ptr::null_mut());
            }
            before.push((signal, was));
        }
        Ok(Held {
            read,
            write,
            before,
            reader: Some(reader),
        })
    }

    impl Held {
        /// Put every action back, then stop the reader and close the pipe.
        ///
        /// A signal that arrived before the actions went back has already been
        /// written down the pipe, so the reader sees it before the zero this
        /// wakes it with and the process still ends of it.
        pub(super) fn release(mut self) {
            for (signal, was) in &self.before {
                // SAFETY: `was` is the action `hold` read for this signal.
                unsafe { libc::sigaction(*signal, was, std::ptr::null_mut()) };
            }
            WAKE.store(-1, Ordering::SeqCst);
            let zero = 0u8;
            // SAFETY: `write` is this guard's own open descriptor.
            unsafe { libc::write(self.write, (&raw const zero).cast(), 1) };
            if let Some(reader) = self.reader.take() {
                let _ = reader.join();
            }
            close(self.read);
            close(self.write);
        }
    }

    /// The next signal written down the pipe, or `None` once `release` wrote the
    /// zero or the pipe could not be read.
    fn next_signal(read: libc::c_int) -> Option<libc::c_int> {
        loop {
            let mut byte = 0u8;
            // SAFETY: `read` is the guard's own read end, open until `release`
            // has joined this thread, and the buffer is one byte this frame owns.
            let got = unsafe { libc::read(read, (&raw mut byte).cast(), 1) };
            if got == 1 {
                return (byte != 0).then_some(libc::c_int::from(byte));
            }
            if got < 0 && std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted
            {
                continue;
            }
            return None;
        }
    }

    fn close(fd: libc::c_int) {
        // SAFETY: `fd` is a descriptor this module opened and closes once.
        unsafe { libc::close(fd) };
    }
}

/// From now on, send every SIGINT, SIGTERM and SIGHUP this process receives to
/// `child` instead of ending this process of it.
///
/// What `flow run` waits for its program under: the program is what the signal
/// was meant for, and the flow's ending is recorded only once the program has
/// ended of it. The handler does one async-signal-safe thing — `kill` — so no
/// thread or pipe is needed. A signal this process was started ignoring stays
/// ignored, because it would not have reached the program through this process
/// either. Never undone: the caller exits once `child` has.
///
/// On Windows nothing is installed: a console's Ctrl-C reaches every process
/// attached to it, the program among them.
pub(crate) fn forward_terminating_signals(child: u32) {
    #[cfg(unix)]
    unix_forward::to(child);
    #[cfg(not(unix))]
    let _ = child;
}

#[cfg(unix)]
mod unix_forward {
    use std::sync::atomic::{AtomicI32, Ordering};

    /// The program the signals go to, or `0` before one is named — read by the
    /// handler, which may touch nothing but an atomic.
    static CHILD: AtomicI32 = AtomicI32::new(0);

    extern "C" fn relay(signal: libc::c_int) {
        let child = CHILD.load(Ordering::SeqCst);
        if child > 0 {
            // SAFETY: `kill` is async-signal-safe and touches no memory.
            unsafe { libc::kill(child, signal) };
        }
    }

    pub(super) fn to(child: u32) {
        CHILD.store(libc::pid_t::try_from(child).unwrap_or(0), Ordering::SeqCst);
        for signal in super::unix_interrupt::HELD {
            // SAFETY: `sigaction` with a null new action only reads the current
            // one into memory this frame owns.
            let mut was: libc::sigaction = unsafe { std::mem::zeroed() };
            unsafe { libc::sigaction(signal, std::ptr::null(), &raw mut was) };
            if was.sa_sigaction == libc::SIG_IGN {
                continue;
            }
            // SAFETY: as above; the new action's handler is `relay`, which is
            // async-signal-safe, and its mask is empty.
            let mut now: libc::sigaction = unsafe { std::mem::zeroed() };
            now.sa_sigaction = relay as extern "C" fn(libc::c_int) as libc::sighandler_t;
            now.sa_flags = libc::SA_RESTART;
            unsafe {
                libc::sigemptyset(&raw mut now.sa_mask);
                libc::sigaction(signal, &raw const now, std::ptr::null_mut());
            }
        }
    }
}

/// The session that launched a run, as the harness's environment reports it.
///
/// Detected from the exported environment and never from process ancestry, and
/// never attributed to the reader: a launch nothing identifies is
/// [`UNKNOWN_LAUNCHER`], and an unknown run is nobody's.
pub fn launching_session() -> String {
    std::env::var(LAUNCHER_SESSION_ENV)
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| UNKNOWN_LAUNCHER.to_string())
}

/// The launcher that owns this session.
pub fn launcher() -> String {
    std::env::var(LAUNCHER_ENV)
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| UNKNOWN_LAUNCHER.to_string())
}

/// How another planner's session is labelled in a view.
///
/// The session id may be sensitive, so a foreign owner is named by a stable
/// digest of it rather than by the id itself. `[mine]` and `[unknown]` are the
/// two labels this never produces.
pub fn session_digest(session: &str) -> String {
    // FNV-1a: stable across processes and platforms, which is all a display
    // label needs. Nothing authenticates on this value.
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in session.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100_0000_01b3);
    }
    format!("{:08x}", (hash >> 32) as u32)
}

/// A pid this host can prove is gone.
///
/// Every `DRIVER DEAD` test needs one, and a pid picked out of the air is not
/// one: the kernel may have reused it. This spawns a real process and reaps it,
/// so the absence is proved rather than assumed. The child is this test binary
/// asked only to list its tests, which is portable and returns immediately.
#[cfg(test)]
pub(crate) fn reaped_pid() -> u32 {
    let mut child = std::process::Command::new(
        std::env::current_exe().expect("the test binary knows its own path"),
    )
    .args(["--list", "--format", "terse"])
    .stdout(std::process::Stdio::null())
    .stderr(std::process::Stdio::null())
    .spawn()
    .expect("the test binary starts");
    let pid = child.id();
    child.wait().expect("it exits");
    pid
}

// One exceptional event guard shared by the driver and its projection thread.
// A required publication/release read can satisfy it before the next board write.
static OWNERSHIP_CHECK_DUE: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

pub(crate) fn require_ownership_check() {
    OWNERSHIP_CHECK_DUE.store(true, std::sync::atomic::Ordering::SeqCst);
}

pub(crate) fn ownership_check_due() -> bool {
    OWNERSHIP_CHECK_DUE.load(std::sync::atomic::Ordering::SeqCst)
}

pub(crate) fn ownership_checked() {
    OWNERSHIP_CHECK_DUE.store(false, std::sync::atomic::Ordering::SeqCst);
}

/// SIGCONT is evidence that this process was suspended, rather than a timer
/// guessing at ownership. The handler only sets a lock-free atomic.
pub(crate) fn watch_resumption() -> std::result::Result<(), String> {
    #[cfg(unix)]
    {
        static INSTALLED: std::sync::OnceLock<std::result::Result<(), String>> =
            std::sync::OnceLock::new();
        extern "C" fn resumed(_: libc::c_int) {
            require_ownership_check();
        }
        INSTALLED
            .get_or_init(|| {
                // SAFETY: a zeroed sigaction has an empty mask; the handler touches
                // only the atomic above and remains installed for the process lifetime.
                let mut action: libc::sigaction = unsafe { std::mem::zeroed() };
                action.sa_sigaction = resumed as extern "C" fn(libc::c_int) as libc::sighandler_t;
                // llmlint: ignore[changed_behavior_has_e2e] SIGCONT is a fixed valid signal and this valid action has process-lifetime storage; only an OS fault can refuse installation, which cannot be induced through the CLI. Refusing the driver is safer than silently losing the event guard; the suspended-driver journey exercises successful installation.
                if unsafe {
                    libc::sigaction(libc::SIGCONT, &raw const action, std::ptr::null_mut())
                } != 0
                {
                    return Err(format!(
                        "cannot watch driver resumption: {}",
                        std::io::Error::last_os_error()
                    ));
                }
                Ok(())
            })
            .clone()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `ps lstart` is spelled to the second and drifts with the boot time Linux
    /// recomputes from the wall clock: a second apart is the same process, and
    /// further apart is something this host cannot say, never a different process.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_legacy_start_token_is_compared_to_its_second_and_never_read_as_another_process() {
        let recorded = "Sun Oct 11 19:23:36 2026";
        assert_eq!(lstart_seconds(recorded), Some(1_791_746_616));
        assert_eq!(lstart_seconds("Thu Jan  1 00:00:00 1970"), Some(0));
        assert_eq!(
            lstart_seconds("Thu Feb 29 12:00:00 2024"),
            Some(1_709_208_000)
        );
        for malformed in [
            "",
            "Sun Oct 11 19:23 2026",
            "Sun Okt 11 19:23:36 2026",
            "Mon Oct 11 19:23:36 2026",
            "Sat Feb 29 12:00:00 2025",
            "Sun Oct 11 24:00:00 2026",
            "Sun Oct 11 19:60:36 2026",
            "Sun Oct 11 19:23:60 2026",
            "Sun Oct 32 19:23:36 2026",
            "Thu Jan  1 00:00:00 99999999999999999",
            "Wed Dec 31 23:59:59 1969",
        ] {
            assert_eq!(lstart_seconds(malformed), None, "{malformed:?}");
        }
        for (now, reading) in [
            (Some(recorded), TokenReading::Same),
            (Some("Sun Oct 11 19:23:37 2026"), TokenReading::Same),
            (Some("Sun Oct 11 19:23:35 2026"), TokenReading::Same),
            (Some("Sun Oct 11 19:23:38 2026"), TokenReading::Inexact),
            (Some("Sun Oct 11 20:23:36 2026"), TokenReading::Inexact),
            (Some("not a time"), TokenReading::Inexact),
            (None, TokenReading::Inexact),
        ] {
            assert_eq!(legacy_reading(now, recorded), reading, "{now:?}");
        }
        assert_eq!(
            legacy_reading(Some(recorded), "a token in no spelling this host writes"),
            TokenReading::Different
        );
        // A malformed record proves nothing even when `ps` repeats it word for word,
        // and since `ps` did give it, it is not proof the process ended either.
        assert_eq!(
            legacy_reading(Some("not a time"), "not a time"),
            TokenReading::Inexact
        );
    }

    /// A macOS token is `lstart`'s second and the kernel's microseconds of it,
    /// so two processes started within one second read as two. A record a build
    /// before the microseconds wrote is `lstart` alone, and is still this
    /// process's where its second is.
    /// A `ps` that says more than the one line it was asked for has not answered,
    /// whichever side of the answer the extra line is on, and neither has one that
    /// said nothing; one line, however padded, is the answer.
    #[test]
    fn a_ps_start_answer_is_exactly_one_line_or_none() {
        let answer = "Sun Oct 11 19:23:36 2026";
        assert_eq!(
            one_line_answer(&format!("  {answer}  \n")).as_deref(),
            Some(answer)
        );
        assert_eq!(
            one_line_answer(&format!("\n{answer}\n\n")).as_deref(),
            Some(answer)
        );
        for over in [
            format!("a line nobody asked for\n{answer}\n"),
            format!("{answer}\na line nobody asked for\n"),
            format!("{answer}\n{answer}\n"),
        ] {
            assert_eq!(one_line_answer(&over), None, "{over:?} was read as a token");
        }
        for silent in ["", "\n", "   \n\n"] {
            assert_eq!(
                one_line_answer(silent),
                None,
                "{silent:?} was read as a token"
            );
        }
    }

    #[test]
    fn a_macos_start_token_tells_apart_two_starts_in_one_second() {
        let now = "Sun Oct 11 19:23:36 2026 +0.004211";
        for (recorded, reading) in [
            ("Sun Oct 11 19:23:36 2026", TokenReading::Same),
            (
                "Sun Oct 11 19:23:36 2026 +0.731052",
                TokenReading::Different,
            ),
            ("Sun Oct 11 19:23:37 2026", TokenReading::Different),
            (
                "a token in no spelling this host writes",
                TokenReading::Different,
            ),
        ] {
            assert_eq!(macos_reading(now, recorded), reading, "{recorded:?}");
        }
        #[cfg(target_os = "macos")]
        {
            let token = process_start_token(pid()).expect("this host says when a process started");
            assert!(
                token.recorded().contains(START_MICROS),
                "{:?} carries no microseconds",
                token.recorded()
            );
        }
    }

    /// A macOS token's second is spelled as `ps -o lstart=` spells it in UTC and
    /// the C locale, so a record a build that asked `ps` wrote reads the same as
    /// the kernel's answer for the same process: held against that format's
    /// spellings on every host, round-tripped through Linux's reader of the same
    /// spelling there, and against the host's own `ps` on macOS.
    #[test]
    fn a_start_second_is_spelled_as_ps_spells_lstart() {
        for (seconds, spelled) in [
            (0, "Thu Jan  1 00:00:00 1970"),
            (1_709_208_000, "Thu Feb 29 12:00:00 2024"),
            (1_791_746_616, "Sun Oct 11 19:23:36 2026"),
            (1_794_647_484, "Sat Nov 14 09:11:24 2026"),
            (253_402_300_799, "Fri Dec 31 23:59:59 9999"),
        ] {
            assert_eq!(
                lstart_spelling(seconds).as_deref(),
                Some(spelled),
                "{seconds}"
            );
        }
        assert_eq!(lstart_spelling(253_402_300_800), None);
        #[cfg(target_os = "linux")]
        for seconds in (0..4_102_444_800_u64).step_by(7_919_993) {
            let spelled = lstart_spelling(seconds).expect("a four-digit year");
            assert_eq!(
                lstart_seconds(&spelled).and_then(|read| u64::try_from(read).ok()),
                Some(seconds),
                "{spelled}"
            );
        }
        #[cfg(target_os = "macos")]
        {
            let listed = std::process::Command::new("ps")
                .args(["-p", &pid().to_string(), "-o", "lstart="])
                .env("TZ", "UTC")
                .env("LC_ALL", "C")
                .output()
                .expect("ps answers");
            let token = process_start_token(pid()).expect("this host says when a process started");
            assert_eq!(
                token
                    .recorded()
                    .split_once(START_MICROS)
                    .map(|(second, _)| second),
                Some(String::from_utf8_lossy(&listed.stdout).trim()),
            );
        }
    }

    /// A child that has exited and not been reaped still is the process its pid
    /// names, and is asked for its start exactly as it was while it ran: a
    /// dispatch or a retained driver that settles at once is claimed by that
    /// token, and one with none is refused or read by its pid alone.
    #[cfg(unix)]
    #[test]
    fn an_exited_unreaped_child_keeps_the_start_token_it_ran_under() {
        let mut child = std::process::Command::new("sh")
            .args(["-c", "exit 0"])
            .spawn()
            .expect("a child starts");
        let running = child_start_token(&child);
        let pid = libc::id_t::try_from(child.id()).expect("a pid fits an id_t");
        // SAFETY: an all-zero `siginfo_t` is a valid out-parameter, and
        // `WNOWAIT` leaves the child unreaped, so its pid is not handed on.
        let exited = unsafe {
            let mut info: libc::siginfo_t = std::mem::zeroed();
            libc::waitid(
                libc::P_PID,
                pid,
                &raw mut info,
                libc::WEXITED | libc::WNOWAIT,
            )
        };
        assert_eq!(exited, 0, "the child is waited on without being reaped");
        let zombie = child_start_token(&child).expect("an exited, unreaped child has a start");
        if let Some(running) = running {
            assert_eq!(zombie.recorded(), running.recorded());
        }
        #[cfg(target_os = "macos")]
        assert!(
            zombie.recorded().contains(START_MICROS),
            "{:?} carries no microseconds",
            zombie.recorded()
        );
        child.wait().expect("the child is reaped");
    }

    /// The signals entry 88 of the divergence register says an interrupted
    /// landing's cleanup covers are exactly the ones the guard holds — the drift
    /// gate between that sentence and `HELD`.
    #[cfg(unix)]
    #[test]
    fn the_register_names_exactly_the_signals_the_interrupt_guard_holds() {
        let register = include_str!("../docs/contract-divergences.md");
        let entry = &register[register
            .find("\n## 88. ")
            .expect("the register has entry 88")..];
        let said = entry
            .split_once("landing ended by ")
            .and_then(|(_, rest)| rest.split_once(" mid-draft"))
            .expect("entry 88 says which signals end a landing mid-draft")
            .0;
        let named: Vec<&str> = said
            .split('`')
            .filter(|word| word.starts_with("SIG"))
            .collect();
        let held: Vec<&str> = unix_interrupt::HELD
            .iter()
            .map(|signal| match *signal {
                libc::SIGINT => "SIGINT",
                libc::SIGTERM => "SIGTERM",
                libc::SIGHUP => "SIGHUP",
                other => panic!("the guard holds signal {other}, which this gate cannot name"),
            })
            .collect();
        assert_eq!(named, held, "entry 88 says {said:?}");
    }

    /// One interrupt guard at a time, and releasing it puts back exactly the
    /// action that was there before — the signal the landing is then sent ends
    /// it as it would have with no guard at all.
    #[cfg(unix)]
    #[test]
    fn an_interrupt_guard_is_held_once_and_released_to_what_was_there() {
        let action = || {
            // SAFETY: a null new action only reads the current one into memory
            // this frame owns.
            let mut was: libc::sigaction = unsafe { std::mem::zeroed() };
            unsafe { libc::sigaction(libc::SIGTERM, std::ptr::null(), &raw mut was) };
            was.sa_sigaction
        };
        let before = action();
        let held = on_interrupt(|| {}).expect("the guard is held");
        assert_ne!(action(), before, "holding the guard installed nothing");
        let refused = on_interrupt(|| {})
            .err()
            .expect("a second guard is refused");
        assert!(refused.contains("already held"), "{refused}");
        drop(held);
        assert_eq!(
            action(),
            before,
            "releasing the guard left its handler behind"
        );
        drop(on_interrupt(|| {}).expect("a released guard can be held again"));
    }

    #[test]
    fn the_epoch_renders_as_rfc3339_millis() {
        assert_eq!(rfc3339_from_millis(0), "1970-01-01T00:00:00.000Z");
    }

    #[test]
    fn a_known_instant_renders_with_its_milliseconds() {
        // 2026-08-08T13:29:45.678Z
        assert_eq!(
            rfc3339_from_millis(1_786_195_785_678),
            "2026-08-08T13:29:45.678Z"
        );
    }

    #[test]
    fn a_leap_day_is_not_skipped() {
        // 2024-02-29T00:00:00Z
        assert_eq!(
            rfc3339_from_millis(1_709_164_800_000),
            "2024-02-29T00:00:00.000Z"
        );
    }

    #[test]
    fn now_is_rendered_in_the_envelope_shape() {
        let now = now_rfc3339();
        assert_eq!(now.len(), 24, "{now} is not RFC 3339 millisecond UTC");
        assert!(now.ends_with('Z'), "{now} is not UTC");
    }

    #[test]
    fn this_process_is_live_and_pid_zero_is_not() {
        assert!(process_may_be_live(pid()));
        assert!(!process_may_be_live(0));
    }

    #[test]
    fn a_reaped_process_is_proved_gone() {
        let dead = reaped_pid();
        assert!(!process_may_be_live(dead), "pid {dead} was reaped");
    }

    /// The two things a start token has to do to be a proof: give one process
    /// the same answer twice, and give no answer at all for a pid nothing holds.
    ///
    /// The second is what stops a record two days old from proving a live
    /// dispatch: a pid the kernel has handed to something else answers with that
    /// process's start, which is not the one the record was written against.
    #[test]
    fn a_start_token_is_stable_for_one_process_and_absent_for_a_pid_nothing_holds() {
        let mine = process_start_token(pid()).expect("this host says when a process started");
        assert!(!mine.recorded().is_empty());
        assert_eq!(
            process_start_token(pid()),
            Some(mine.clone()),
            "one process gave two different start tokens"
        );
        assert!(mine.matches(mine.recorded()));
        // The two absences that must never prove each other.
        assert!(!mine.matches(""));
        assert!(!mine.matches("some other process's start"));
        let dead = reaped_pid();
        assert!(
            process_start_token(dead).is_none(),
            "pid {dead} was reaped and still answered with a start"
        );
        assert!(process_start_token(0).is_none());
    }

    /// The same absence, held under the one condition that makes a pid keep
    /// answering after its process is gone: a handle to the exited process still
    /// open.
    ///
    /// This is where the creation time stops being a liveness proof. Windows
    /// keeps the process *object* alive for as long as any handle to it is, so
    /// the pid still resolves and still reports the creation time of the run that
    /// already ended — a start token that matches the one recorded at launch, for
    /// a dispatch that is dead. [`reaped_pid`] does not pin that on its own: it
    /// drops its handle, and whether the pid is still answerable afterwards is
    /// the operating system's business rather than the test's. Here the handle is
    /// deliberately held for the whole assertion, so the exited process is
    /// guaranteed to be openable and the answer has to come from the exit check
    /// rather than from the pid having gone away.
    ///
    /// Not `#[cfg(windows)]`: the contract is the same everywhere — a process
    /// that has exited has no start to give — and a Unix host that started
    /// keeping something around after `wait` should fail here too.
    #[test]
    fn an_exited_process_gives_no_start_even_while_a_handle_to_it_is_held() {
        let mut child = std::process::Command::new(
            std::env::current_exe().expect("the test binary knows its own path"),
        )
        .args(["--list", "--format", "terse"])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .expect("the test binary starts");
        let dead = child.id();
        child.wait().expect("it exits");
        // `child` is *not* dropped before the assertions: on Windows dropping it
        // closes the last handle, which is exactly the crutch this test refuses.
        assert!(
            process_start_token(dead).is_none(),
            "pid {dead} has exited and still answered with a start"
        );
        assert!(
            !process_may_be_live(dead),
            "pid {dead} has exited and still read as live"
        );
        drop(child);
    }

    /// A stop reaches the leaf, not just the process whose pid it was given.
    ///
    /// The tree here is the shape a run actually makes — a driver, the graph it
    /// starts, and the paid agent that graph's harness starts. Every process is
    /// real and every pid is read off the kernel rather than assumed.
    ///
    /// The boundary is pinned from both sides by where the two bystanders sit.
    /// The tree is given a **process group of its own**, led by its root, and one
    /// bystander is started inside that group without being descended from it:
    /// a teardown that swept the group — the defect this exists to fix, which
    /// reached the group and left the leaf running — takes that bystander and is
    /// caught by it. The other bystander is outside the group as well as outside
    /// the tree, so a teardown that widened past the group is caught too. What
    /// gets through both is descent, which is the boundary [`stop`] promises.
    ///
    /// The group is made here rather than by the leaf detaching itself, which is
    /// what the real paid process does. That reads better and cost this suite
    /// the platform it most needed: detaching means `setsid`, `setsid(1)` is
    /// util-linux's, and macOS does not ship one — so the third level never
    /// started there, silently, and the whole tree this journey is about went
    /// unproven on the platform whose consumers were still being orphaned.
    /// `setpgid` through [`std::os::unix::process::CommandExt::process_group`]
    /// is POSIX, needs no program on the host, and leaves `stop` answering the
    /// same question.
    ///
    /// Unix-only because the tree is built with `sh` and read back through the
    /// process table. The Windows arm hands the same boundary to `taskkill /T`,
    /// which has always walked it.
    ///
    /// Driven for **each** mode by the two tests below rather than for one of
    /// them, because the mode decides the signal and a signal decides whether a
    /// process that is ignoring `SIGTERM` actually goes: asserting the tree only
    /// under `SIGKILL` would leave the polite walk — the one an operator's `stop`
    /// takes — proved nowhere.
    #[cfg(unix)]
    fn a_stop_reaches_the_whole_descendant_tree_and_not_the_process_beside_it(how: Stop) {
        use std::os::unix::process::CommandExt;

        // Each level prints its pid and then waits, so the test learns the tree
        // from the kernel. `exec 2>&1` folds the tree's own diagnostics into the
        // stream those pids arrive on: a level that cannot start is then a line
        // this fails on and quotes, rather than a level that never appears and
        // says nothing about why.
        let mut tree = std::process::Command::new("sh")
            .args([
                "-c",
                "exec 2>&1; echo $$; sh -c 'echo $$; sh -c \"echo \\$\\$; sleep 120\" & \
                 sleep 120' & sleep 120",
            ])
            .process_group(0)
            .stdout(std::process::Stdio::piped())
            .spawn()
            .expect("a process tree");
        let group = i32::try_from(tree.id()).expect("a pid is a process group id");
        // A process started beside the tree rather than under it, and outside
        // its process group as well. A teardown that widened past the group
        // would take this too.
        let mut beside = std::process::Command::new("sh")
            .args(["-c", "sleep 120"])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("a process beside the tree");
        // And one in the tree's own process group that the tree did not start.
        // This is the one a group teardown cannot avoid: it is what the group
        // holds beyond the run, and ending it would be ending work this run does
        // not own.
        let mut beside_in_group = std::process::Command::new("sh")
            .args(["-c", "sleep 120"])
            .process_group(group)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("a process in the tree's process group");

        let mut pids = Vec::new();
        {
            use std::io::BufRead;
            let out = std::io::BufReader::new(tree.stdout.take().expect("the tree reports itself"));
            for line in out.lines().take(3) {
                let line = line.expect("a reported pid");
                pids.push(
                    line.trim()
                        .parse::<u32>()
                        .unwrap_or_else(|_| panic!("the tree said {line:?} where a pid was due")),
                );
            }
        }
        assert_eq!(pids.len(), 3, "the tree did not report three levels");
        assert!(
            pids.iter().all(|pid| process_may_be_live(*pid)),
            "the tree was not running before it was stopped: {pids:?}"
        );

        stop(pids[0], how);
        // Reaped rather than waited on: a signalled child nobody has collected
        // is a zombie and a zombie answers a liveness probe as alive, but a
        // *blocking* wait on a root the stop missed would return only when the
        // fixture finished on its own — turning this journey's own failure into
        // a slow pass. The two below it are this process's grandchildren, so
        // nothing here can collect those; init does.
        let patience = std::time::Duration::from_secs(10);
        let reaped = ended_within(&mut tree, patience);
        let deadline = std::time::Instant::now() + patience;
        while std::time::Instant::now() < deadline
            && pids.iter().any(|pid| process_may_be_live(*pid))
        {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert!(
            reaped,
            "the stop never reached the root of the tree {pids:?}"
        );

        let surviving: Vec<u32> = pids
            .iter()
            .copied()
            .filter(|pid| process_may_be_live(*pid))
            .collect();
        assert!(
            surviving.is_empty(),
            "a stop left {surviving:?} of the tree {pids:?} running — the leaf is the paid one"
        );
        // Asked of the child handle rather than of [`process_may_be_live`], and
        // that is what makes these two assertions able to fail at all: these
        // bystanders are this process's own children, so one a stop signalled is
        // a zombie nobody has collected, and a zombie answers a liveness probe as
        // alive. Read that way, a teardown that took them both would still be
        // reported here as having left them alone.
        assert!(
            still_running(&mut beside),
            "a stop took a process that was beside the tree rather than under it"
        );
        assert!(
            still_running(&mut beside_in_group),
            "a stop took a process that shared the tree's process group without being descended \
             from it — the boundary a teardown ends is descent, not the group"
        );
        for bystander in [&mut beside, &mut beside_in_group] {
            let _ = bystander.kill();
            let _ = bystander.wait();
        }
    }

    /// The mode an operator's `stop` takes.
    #[cfg(unix)]
    #[test]
    fn a_polite_stop_reaches_the_whole_descendant_tree() {
        a_stop_reaches_the_whole_descendant_tree_and_not_the_process_beside_it(Stop::Politely);
    }

    /// The mode a cancelled dispatch takes, where the leaf is the paid process.
    #[cfg(unix)]
    #[test]
    fn a_forceful_stop_reaches_the_whole_descendant_tree() {
        a_stop_reaches_the_whole_descendant_tree_and_not_the_process_beside_it(Stop::Now);
    }

    /// Whether a child of this process has not ended, without waiting for it to.
    ///
    /// The bystanders' oracle. `try_wait` reaps, so it separates a process that
    /// is still running from one that was signalled and is lying about it as a
    /// zombie — which [`process_may_be_live`] cannot do, because a zombie is
    /// exactly a pid `kill(pid, 0)` still succeeds on.
    #[cfg(unix)]
    fn still_running(child: &mut std::process::Child) -> bool {
        matches!(child.try_wait(), Ok(None))
    }

    /// Whether `child` ends inside `patience`, reaping it if it does.
    ///
    /// Polled rather than waited on, and that is the point: a blocking `wait`
    /// on a process the stop failed to signal returns when the process finishes
    /// *on its own*, so the assertion after it passes — late, and for a reason
    /// that has nothing to do with the stop. Every one of these fixtures sleeps
    /// far longer than any teardown should take, so ending inside `patience` is
    /// only ever the signal landing.
    #[cfg(unix)]
    fn ended_within(child: &mut std::process::Child, patience: std::time::Duration) -> bool {
        let deadline = std::time::Instant::now() + patience;
        while std::time::Instant::now() < deadline {
            // Reaped here, because a signalled child nobody has waited on is a
            // zombie and a zombie answers a liveness probe as alive.
            if matches!(child.try_wait(), Ok(Some(_))) {
                return true;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        false
    }

    /// What a teardown aims at is descent from what it already holds — kept in
    /// order, roots first — and never the stopping process or what it started,
    /// while a stop that is the roots' own parent still reaches all of it.
    ///
    /// A stop run from inside the run it ends is a descendant of that run's
    /// roots, and the teardown freezes what it aims at: aiming at itself would
    /// leave it, and the run with it, stopped for good, and aiming at the `ps`
    /// it lists with would find a new process every listing. A member held
    /// from an earlier listing is walked too, so a process whose parent exited
    /// before it was frozen still reaches what it starts afterwards.
    #[cfg(unix)]
    #[test]
    fn a_teardown_aims_at_descent_and_never_at_the_stop_or_what_it_started() {
        // 10 is the root; 12 is the stop, under 11; 13 is its `ps`. 20 was
        // found under the root before and has since been handed to `init`.
        let table = [
            (10, 1),
            (11, 10),
            (12, 11),
            (13, 12),
            (14, 11),
            (15, 14),
            (20, 1),
            (21, 20),
        ];
        let mut aimed = vec![10, 20];
        aim_at_descent(&mut aimed, &table, 12);
        assert_eq!(aimed[..2], [10, 20], "the roots were not kept first");
        let mut rest = aimed[2..].to_vec();
        rest.sort_unstable();
        assert_eq!(rest, [11, 14, 15, 21]);
        // A stop that started the roots itself is above the walk, and reaches
        // all of it.
        let mut aimed = vec![11];
        aim_at_descent(&mut aimed, &table, 10);
        aimed.sort_unstable();
        assert_eq!(aimed, [11, 12, 13, 14, 15]);
    }

    /// A live process, a process already gone, and an id that is not a process
    /// each answer differently.
    ///
    /// The three answers the teardown's own answer is built from, and the reason
    /// they are three. `ESRCH` means the process exited between the listing and
    /// the signal, which is not a failure — treating it as one would make every
    /// ordinary race report an incomplete stop — and it is not a process this
    /// teardown ended either, which is the distinction that used to be missing. A
    /// non-positive id is not a process at all: to `kill` it is a broadcast, so
    /// it is refused rather than sent, and refusing to send is not reaching
    /// anything.
    #[cfg(unix)]
    #[test]
    fn a_signal_separates_a_process_it_reached_from_one_already_gone_and_from_a_broadcast() {
        // Signal `0` is the existence check, so this reaches a live process
        // without ending the suite that is running in it.
        assert_eq!(
            signal_one(pid(), 0),
            Reached::Delivered,
            "a live process was not reported as reached"
        );
        assert_eq!(
            signal_one(reaped_pid(), libc::SIGTERM),
            Reached::Absent,
            "a process that had already exited was reported as one this teardown ended"
        );
        assert_eq!(
            signal_one(0, libc::SIGTERM),
            Reached::Refused,
            "pid 0 was signalled, and to `kill` it is a whole process group"
        );
    }

    /// A teardown aimed at a tree that has already gone says there was nothing
    /// to stop, not that it stopped something.
    ///
    /// The whole of the second defect in one assertion: `stop` used to answer
    /// the same value here as it does for a run it actually ended, so `onepipeline
    /// stop` reported a clean teardown of a driver that had died hours earlier —
    /// and the dispatch tree that driver had orphaned kept running.
    ///
    /// Not `#[cfg(unix)]`: the contract is the same on both platforms.
    #[test]
    fn a_teardown_aimed_at_a_tree_that_has_already_gone_says_there_was_nothing_to_stop() {
        let dead = reaped_pid();
        assert!(
            !process_may_be_live(dead),
            "the reaped pid {dead} was still live, so this is not the case under test"
        );
        assert_eq!(
            stop(dead, Stop::Politely),
            Teardown::NothingToStop,
            "a stop that found nothing to aim at reported having reached a tree"
        );
        // The two ids a teardown never aims at, for the same reason.
        assert_eq!(stop(0, Stop::Politely), Teardown::NothingToStop);
        assert_eq!(stop(pid(), Stop::Politely), Teardown::NothingToStop);
    }

    /// What a teardown that was refused **everything** says, and the three
    /// answers it must not be confused with.
    ///
    /// Refusal and delivery used to be folded on `(true, _)`: refused, whatever
    /// else happened, answered `PartlySignalled`. So a teardown that delivered
    /// nothing at all — every process in the tree one this user may not signal —
    /// reported that part of the run had been signalled. An operator reads that
    /// as "some of it is coming down" and stops looking, which is the false
    /// completion this whole seam exists to remove, reproduced inside it.
    ///
    /// Driven through the fold rather than through real signals, for the reason
    /// the Windows arm's mapping is: a process this user may not signal is not a
    /// thing to go and make, and the mixed answer needs one of those standing
    /// beside a process that takes the ask.
    #[cfg(unix)]
    #[test]
    fn a_teardown_refused_by_everything_it_aimed_at_reports_no_signal_at_all() {
        assert_eq!(
            established(&[Reached::Refused, Reached::Refused]),
            Teardown::Refused,
            "a teardown that delivered nothing reported part of the tree signalled"
        );
        assert_eq!(
            established(&[Reached::Refused, Reached::Absent]),
            Teardown::Refused,
            "a process already gone was counted as a signal this teardown delivered"
        );
        // The three answers this one has to stay distinct from.
        assert_eq!(
            established(&[Reached::Refused, Reached::Delivered]),
            Teardown::PartlySignalled,
            "a tree part of which took the signal was not reported as partly signalled"
        );
        assert_eq!(
            established(&[Reached::Delivered, Reached::Absent]),
            Teardown::Signalled,
            "a tree every process of which was reached was not reported as reached"
        );
        assert_eq!(
            established(&[Reached::Absent, Reached::Absent]),
            Teardown::NothingToStop,
            "a walk that met nothing but processes already gone reported a stop it made"
        );
    }

    /// The same answer through the whole teardown, from the one refusal a suite
    /// can produce without a process it may not touch.
    ///
    /// [`signal_one`] refuses an id that is no process this host could hold —
    /// the walk's ids are parsed out of a `ps` listing, and a non-positive one
    /// would be a broadcast — and a refusal is a refusal however it was
    /// reached: nothing was signalled, and what the teardown says has to be
    /// that. Held here as well as at the fold because a fold that is right is
    /// worth nothing if [`stop`] does not return what it establishes.
    #[cfg(unix)]
    #[test]
    fn a_stop_that_could_signal_nothing_it_aimed_at_says_so() {
        assert_eq!(
            stop(u32::MAX, Stop::Politely),
            Teardown::Refused,
            "a stop that signalled nothing reported having reached part of a tree"
        );
    }

    /// A fixture tree this process does **not** own, and the pids it reports.
    ///
    /// Orphaned deliberately, and every probing test below needs it to be: a
    /// fixture left as this process's own child is reaped by nobody while a
    /// probe is watching it, and a signalled child nobody has collected is a
    /// zombie — which answers a liveness probe as alive. A teardown that ended
    /// such a tree would read as one that left it running, so the fixture would
    /// fail the test for a reason that is entirely the fixture's. `init` reaps
    /// what `init` adopts, so an orphan that is gone reads as gone. The
    /// intermediate shell exits at once and is collected here, which is what
    /// hands the tree over.
    ///
    /// `script` is the tree, each of whose levels echoes its own pid; `levels`
    /// is how many of those to wait for.
    #[cfg(unix)]
    fn orphaned(script: &str, levels: usize) -> Vec<u32> {
        use std::io::BufRead;

        let mut spawner = std::process::Command::new("sh")
            .args(["-c", &format!("{script} &")])
            .stdout(std::process::Stdio::piped())
            .spawn()
            .expect("a fixture tree");
        let reported = spawner.stdout.take().expect("the tree reports itself");
        let pids: Vec<u32> = std::io::BufReader::new(reported)
            .lines()
            .take(levels)
            .map(|line| {
                let line = line.expect("a reported pid");
                line.trim()
                    .parse()
                    .unwrap_or_else(|_| panic!("the tree said {line:?} where a pid was due"))
            })
            .collect();
        spawner.wait().expect("the shell that detached it exits");
        assert_eq!(
            pids.len(),
            levels,
            "the fixture reported {pids:?} where {levels} level(s) were due"
        );
        pids
    }

    /// A stop that signalled a tree waits to see it go, and says so when it
    /// does not.
    ///
    /// The probe [`Teardown::Signalled`] used to defer to a caller that never
    /// performed it. The process here takes the polite ask and stays — a real
    /// one with `SIGTERM` ignored, which is what a wedged worker looks like from
    /// outside — so a teardown reporting on the signal alone calls this a clean
    /// stop while the process is still burning a CPU. Asked again forcefully,
    /// the same process goes, and the answer changes with it.
    #[cfg(unix)]
    #[test]
    fn a_stop_that_watches_reports_a_tree_that_took_the_ask_and_stayed() {
        let deaf = orphaned("sh -c 'trap \"\" TERM; echo $$; sleep 120'", 1)[0];

        assert_eq!(
            stop_and_confirm(
                &[deaf],
                Stop::Politely,
                std::time::Duration::from_millis(300)
            ),
            (Teardown::PartlySignalled, vec![deaf]),
            "a stop watched pid {deaf} never go and still called it a clean stop"
        );
        assert!(
            process_may_be_live(deaf),
            "pid {deaf} ended on the polite ask, so the answer above proves nothing"
        );

        assert_eq!(
            stop_and_confirm(&[deaf], Stop::Now, std::time::Duration::from_secs(10)),
            (Teardown::Signalled, vec![deaf]),
            "a tree that went was not reported as reached"
        );
        assert!(
            !process_may_be_live(deaf),
            "the forceful ask left pid {deaf} running"
        );
    }

    /// A root that went before its ask is in the teardown's answer — the tree was
    /// reached, and nothing is left of it — but not among the roots this
    /// teardown's signal was delivered to, so a caller recording what *it* ended
    /// does not record that root.
    #[cfg(unix)]
    #[test]
    fn a_root_gone_before_its_ask_is_not_one_the_signal_was_delivered_to() {
        let mut gone = std::process::Command::new("true")
            .spawn()
            .expect("a process that exits at once");
        let went = gone.id();
        gone.wait().expect("it is reaped, so nothing holds its pid");
        let live = orphaned("sh -c 'echo $$; sleep 120'", 1)[0];

        assert_eq!(
            stop_and_confirm(&[went, live], Stop::Now, std::time::Duration::from_secs(10)),
            (Teardown::Signalled, vec![live]),
            "the root that went before its ask, pid {went}, was reported as signalled"
        );
        assert!(
            !process_may_be_live(live),
            "the forceful ask left pid {live} running"
        );
    }

    /// Several trees are read over one listing and ended together.
    ///
    /// What a `stop` aims at is every process this run's records name, and they
    /// are not one: a driver the launch record names and a driver the ownership
    /// lock names are two roots whenever the first has died and been taken over.
    /// Read one at a time, the second walk would happen with the first tree
    /// already dying — and a child whose parent has gone is reparented at once,
    /// beyond descent for ever.
    #[cfg(unix)]
    #[test]
    fn a_stop_aimed_at_several_roots_ends_every_tree_and_leaves_the_one_beside_them() {
        let trees: Vec<Vec<u32>> = (0..2)
            .map(|_| {
                orphaned(
                    "sh -c 'echo $$; sh -c \"echo \\$\\$; sleep 120\" & sleep 120'",
                    2,
                )
            })
            .collect();
        let beside = orphaned("sh -c 'echo $$; sleep 120'", 1)[0];
        let roots: Vec<u32> = trees.iter().map(|tree| tree[0]).collect();
        let every: Vec<u32> = trees.concat();
        assert!(
            every.iter().all(|pid| process_may_be_live(*pid)),
            "the trees {every:?} were not running before they were stopped"
        );

        assert_eq!(
            stop_and_confirm(&roots, Stop::Now, std::time::Duration::from_secs(10)),
            (Teardown::Signalled, roots.clone()),
            "a stop that ended {every:?} did not report reaching them"
        );
        let surviving: Vec<u32> = every
            .iter()
            .copied()
            .filter(|pid| process_may_be_live(*pid))
            .collect();
        assert!(
            surviving.is_empty(),
            "a stop of several trees left {surviving:?} of {every:?} running"
        );
        assert!(
            process_may_be_live(beside),
            "a stop of several trees took pid {beside}, which was under none of them"
        );
        stop(beside, Stop::Now);
    }

    /// A console process tree, and the pids of both its levels.
    ///
    /// The root runs `ping`, so it has a real descendant to be reached through
    /// — the shape a run makes, and the shape a teardown that stopped at the
    /// root would leave half of. Both levels are console processes with no
    /// window between them, which is the property every Windows fact below turns
    /// on.
    ///
    /// The leaf's pid is the one the tree reported for itself — see
    /// [`console_tree_of`] — which is this test's own oracle and deliberately not
    /// the crate's: `platform_stop` hands the tree to `taskkill /T` and never
    /// enumerates one, so a fixture that asked the crate where the leaf was would
    /// be asking the code under test to grade itself.
    #[cfg(windows)]
    fn console_tree() -> (std::process::Child, u32) {
        let (root, below) = console_tree_of(std::num::NonZeroUsize::MIN);
        (root, below[0])
    }

    /// A console process tree of `below` levels under its root — at least one, or
    /// there is no tree — and the pid of each of those levels, **as the tree
    /// itself reported them**.
    ///
    /// Every level is a `powershell` running [`LEVEL_SCRIPT`]: it starts the
    /// level under it — another of itself, or the `ping` leaf — announces that
    /// child's pid on its own stdout, and waits for it. The root's stdout is a
    /// pipe every level beneath inherits, so every announcement arrives on one
    /// stream and each is made by the process that started the level it names
    /// — the same shape the Unix fixtures take with `echo $$`. The leaf alone is
    /// kept off it, for the reason [`LEVEL_SCRIPT`] gives. What the stream does
    /// **not** promise is order: `Start-Process` returns with the child already
    /// running, so a deeper level's announcement can land ahead of the line
    /// naming the level above it. [`reported_levels`] is what reads the stream,
    /// and it says how.
    ///
    /// Nothing here asks the operating system where the tree is — `tests/AGENTS.md`
    /// says why — so there is no image name to tell a level from the
    /// `conhost.exe` beside it and no patience: the read blocks on the
    /// announcement alone.
    #[cfg(windows)]
    fn console_tree_of(below: std::num::NonZeroUsize) -> (std::process::Child, Vec<u32>) {
        let script = level_script();
        let mut root = std::process::Command::new("powershell")
            .args([
                "-NoProfile",
                "-ExecutionPolicy",
                "Bypass",
                "-File",
                &script.display().to_string(),
                &below.to_string(),
            ])
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("a console process tree");
        use std::io::BufRead;
        let mut lines =
            std::io::BufReader::new(root.stdout.take().expect("the tree reports itself")).lines();
        let pids = match reported_levels(&mut lines, below) {
            Ok(pids) => pids,
            Err(why) => abandon(root, &why),
        };
        // Every level still holds the pipe it inherited, so it is drained for as
        // long as the tree lasts rather than closed once the pids are in: a
        // level that wrote into a pipe nobody reads would fail or block on it,
        // which is a tree changing shape under a test that has not touched it
        // yet. The thread ends when the last writer does.
        std::thread::spawn(move || for _ in lines {});
        (root, pids)
    }

    /// One level of a fixture tree, as the `powershell` script each level runs.
    ///
    /// Given how many levels are still to start under it, it starts one — the
    /// `ping` leaf when it is the last, another of itself otherwise — and says
    /// which pid that is before it waits, on a line that names the level saying
    /// it: `level <n> started <pid>`, `n` being the count it was given, so the
    /// reader can place the line whenever it arrives and tell it from anything
    /// the leaf writes. A level that cannot start says why on the same stream,
    /// under the same `level <n>` prefix, and exits, so the fixture reading pids
    /// fails quoting the reason rather than blocking on a line that never comes.
    ///
    /// Each line is **one** write, its terminator included, and the leaf's output
    /// goes to a file of its own rather than down the pipe. Both are what keep a
    /// line whole: several processes write into that pipe, `WriteLine` writes the
    /// text and the newline as two, and `ping` writes its banner in pieces — so
    /// an announcement landed inside the banner on a Windows runner, as
    /// `Pinging 127.0.0.1 with 32 bytes of data:level 1 started <pid>`, and the
    /// reader waited out all 120 of `ping`'s replies for a line it had already
    /// been given. `-NoNewWindow` is
    /// what keeps every level a console process on the one console with the
    /// pipe inherited down the tree, and `-PassThru` is what hands the pid back.
    /// The script's own path is quoted by hand, because `Start-Process` joins
    /// its argument list with spaces and nothing else.
    #[cfg(windows)]
    const LEVEL_SCRIPT: &str = r#"
param([int]$below)
$ErrorActionPreference = 'Stop'
try {
  if ($below -gt 1) {
    $child = Start-Process -FilePath 'powershell' -ArgumentList @('-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', ('"' + $PSCommandPath + '"'), ($below - 1)) -PassThru -NoNewWindow
  } else {
    $child = Start-Process -FilePath 'ping' -ArgumentList @('-n', '120', '127.0.0.1') -PassThru -NoNewWindow -RedirectStandardOutput ([System.IO.Path]::GetTempFileName())
  }
  [Console]::Out.Write("level " + $below + " started " + $child.Id + "`r`n")
  [Console]::Out.Flush()
  $child.WaitForExit()
} catch {
  [Console]::Out.Write("level " + $below + " could not start the one below it: " + $_.Exception.Message + "`r`n")
  [Console]::Out.Flush()
  exit 1
}
"#;

    /// The pid of each level under the root, top-down, read off the tree's own
    /// announcements — or why they could not be.
    ///
    /// Placed by what each line says rather than by when it arrived: the level
    /// given `below` announces the one directly under the root and the level
    /// given `1` announces the leaf, and the stream carries them in whatever
    /// order the scheduler ran the levels. Only the levels write here, so a
    /// blank line is passed over and any other line that is not an announcement
    /// is a failure quoted whole: a level saying it could not start, or two
    /// writes run together, which is a line this cannot trust and must not wait
    /// past. So is a level heard twice, and a stream that ends before every
    /// level has spoken.
    ///
    /// Not `#[cfg(windows)]`: the fixture that reads through it is, but what it
    /// promises about order and about noise is held on every platform.
    fn reported_levels(
        lines: &mut dyn Iterator<Item = std::io::Result<String>>,
        below: std::num::NonZeroUsize,
    ) -> std::result::Result<Vec<u32>, String> {
        let mut heard: Vec<Option<u32>> = vec![None; below.get()];
        while heard.iter().any(Option::is_none) {
            let line = match lines.next() {
                Some(Ok(line)) => line,
                Some(Err(error)) => return Err(format!("the tree stopped reporting: {error}")),
                None => {
                    return Err(format!(
                        "the tree reported {} of its {below} levels and ended",
                        heard.iter().flatten().count()
                    ))
                }
            };
            if line.trim().is_empty() {
                continue;
            }
            let Some(said) = line.trim().strip_prefix("level ") else {
                return Err(format!(
                    "the tree said {line:?} where a level's pid was due"
                ));
            };
            let announced = said.split_once(" started ").and_then(|(level, pid)| {
                Some((level.parse::<usize>().ok()?, pid.parse::<u32>().ok()?))
            });
            let Some((level, pid)) = announced else {
                return Err(format!(
                    "the tree said {line:?} where a level's pid was due"
                ));
            };
            let Some(slot) = (1..=below.get())
                .contains(&level)
                .then(|| &mut heard[below.get() - level])
            else {
                return Err(format!(
                    "the tree announced level {level}, which it has no such level of"
                ));
            };
            if slot.is_some() {
                return Err(format!("the tree announced level {level} twice: {line:?}"));
            }
            *slot = Some(pid);
        }
        Ok(heard.into_iter().flatten().collect())
    }

    /// A stream in the order the scheduler happens to produce, not the order
    /// the tree is in.
    fn a_stream_of(lines: &[&str]) -> Vec<std::io::Result<String>> {
        lines.iter().map(|line| Ok((*line).to_owned())).collect()
    }

    /// The tree's levels are placed by what each announcement says, so a deeper
    /// level announcing before the one above it changes nothing about the
    /// answer.
    ///
    /// The stream is the one a root that is slow to announce produces: a blank
    /// line, the middle level naming the leaf, the root naming the middle, then
    /// whatever comes after.
    #[test]
    fn a_trees_levels_are_read_by_what_they_say_and_not_by_when_they_arrive() {
        let mut stream =
            a_stream_of(&["", "level 1 started 4242", "level 2 started 1717", ""]).into_iter();
        let levels = reported_levels(
            &mut stream,
            std::num::NonZeroUsize::new(2).expect("two levels"),
        )
        .expect("both levels were announced");
        assert_eq!(
            levels,
            vec![1717, 4242],
            "the levels were placed by arrival rather than by what they said"
        );
        assert!(
            stream.next().is_some(),
            "the reader went on past the last announcement it needed"
        );
    }

    /// A line under the `level` prefix that is not an announcement is a failure
    /// that quotes the line — the shape a level that could not start speaks in
    /// — and so is a stream that ends before every level has spoken.
    #[test]
    fn a_tree_that_misreports_or_stops_reporting_a_level_is_a_named_failure() {
        let two = std::num::NonZeroUsize::new(2).expect("two levels");
        let refused = reported_levels(
            &mut a_stream_of(&[
                "level 2 started 1717",
                "level 1 could not start the one below it: no such file",
            ])
            .into_iter(),
            two,
        )
        .expect_err("a level that could not start was read as a pid");
        assert!(
            refused.contains("could not start the one below it: no such file"),
            "the failure did not quote the level's own reason: {refused}"
        );

        let garbled = reported_levels(
            &mut a_stream_of(&["level 2 started 17x17"]).into_iter(),
            two,
        )
        .expect_err("a pid that is not one was accepted");
        assert!(
            garbled.contains("17x17"),
            "the failure did not quote the garbled line: {garbled}"
        );

        let ended = reported_levels(
            &mut a_stream_of(&["", "level 1 started 4242"]).into_iter(),
            two,
        )
        .expect_err("a stream that ended with a level unheard was read as complete");
        assert!(
            ended.contains("reported 1 of its 2 levels"),
            "the failure did not say how much of the tree had spoken: {ended}"
        );

        let elsewhere =
            reported_levels(&mut a_stream_of(&["level 3 started 4242"]).into_iter(), two)
                .expect_err("a level the tree does not have was accepted");
        assert!(
            elsewhere.contains("level 3"),
            "the failure did not name the level: {elsewhere}"
        );

        // Two writes run together — the Windows runner's failure, an announcement
        // landed inside `ping`'s banner — is a failure that quotes the line at
        // once, never a line passed over while the reader waits for one it has
        // already been given.
        let merged = reported_levels(
            &mut a_stream_of(&[
                "",
                "Pinging 127.0.0.1 with 32 bytes of data:level 1 started 4242",
                "Reply from 127.0.0.1: bytes=32 time<1ms TTL=128",
            ])
            .into_iter(),
            std::num::NonZeroUsize::MIN,
        )
        .expect_err("a merged announcement was read as a pid");
        assert!(
            merged.contains("of data:level 1 started 4242"),
            "the failure did not quote the merged line: {merged}"
        );

        let twice = reported_levels(
            &mut a_stream_of(&["level 1 started 4242", "level 1 started 4243"]).into_iter(),
            two,
        )
        .expect_err("a level heard twice was accepted");
        assert!(
            twice.contains("twice"),
            "the failure did not say the level was heard twice: {twice}"
        );
    }

    /// Where [`LEVEL_SCRIPT`] is on disk, written once per test process.
    ///
    /// A file rather than `-Command`, because each level starts the next with the
    /// same script and `$PSCommandPath` is how it names it — the nested quoting
    /// of a script that carries its own text as an argument is the alternative.
    #[cfg(windows)]
    fn level_script() -> std::path::PathBuf {
        static SCRIPT: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();
        SCRIPT
            .get_or_init(|| {
                let path = std::env::temp_dir()
                    .join(format!("onepipeline-sys-level-{}.ps1", std::process::id()));
                std::fs::write(&path, LEVEL_SCRIPT).expect("the level script is written");
                path
            })
            .clone()
    }

    /// End a fixture's whole tree and fail with what went wrong.
    ///
    /// The tree and not just its root: `Child::kill` ends one process, so a
    /// fixture that gave up on its root leaks the levels under it. `stop` is the
    /// crate's own code and is used here only to *clean up*, never as the oracle
    /// any assertion reads.
    #[cfg(windows)]
    fn abandon(mut root: std::process::Child, why: &str) -> ! {
        stop(root.id(), Stop::Now);
        let _ = root.kill();
        let _ = root.wait();
        panic!("{why}");
    }

    /// Whether every pid in `tree` is gone inside `patience`.
    #[cfg(windows)]
    fn all_ended_within(tree: &[u32], patience: std::time::Duration) -> bool {
        let deadline = std::time::Instant::now() + patience;
        while std::time::Instant::now() < deadline {
            if tree.iter().all(|pid| !platform_process_may_be_live(*pid)) {
                return true;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        false
    }

    /// `taskkill` without `/F` cannot end a console process, and says so.
    ///
    /// The fact `platform_stop` asks forcefully in **both** modes on the
    /// strength of. The polite ask is `WM_CLOSE` to a top-level window, and a
    /// run is made entirely of processes that have none — so asking that way
    /// ends nothing at all, rather than ending it less abruptly. Held against
    /// the real program because it is the whole reason this platform does not
    /// draw the distinction the other one does, and a reasoned answer to it was
    /// wrong once already.
    #[cfg(windows)]
    #[test]
    fn a_polite_taskkill_cannot_end_a_console_process() {
        let (mut root, leaf) = console_tree();
        let pid = root.id();

        let asked = std::process::Command::new("taskkill")
            .args(["/PID", &pid.to_string(), "/T"])
            .output()
            .expect("taskkill runs");
        let said = String::from_utf8_lossy(&asked.stderr).into_owned();
        assert!(
            !asked.status.success(),
            "a polite taskkill reported that it ended a console tree: {said}"
        );
        assert!(
            platform_process_may_be_live(pid) && platform_process_may_be_live(leaf),
            "the polite ask ended part of the console tree {pid}/{leaf} after all, so the \
             forceful ask below is not the only one that reaches it: {said}"
        );

        assert_eq!(
            stop(pid, Stop::Now),
            Teardown::Signalled,
            "the forceful ask did not reach the tree the polite one could not"
        );
        assert!(all_ended_within(
            &[pid, leaf],
            std::time::Duration::from_secs(10)
        ));
        let _ = root.wait();
    }

    /// A failed `taskkill` does not say *which* failure it was, so the answer
    /// cannot be read from its status.
    ///
    /// The reason [`taskkill_established`] asks the platform what is still
    /// running instead. These two outcomes call for opposite answers — a tree
    /// that had already exited was wholly reached, a process this teardown was
    /// refused was not — and this holds them side by side to show the exit
    /// status is the same for both. Asserted as an equality rather than against
    /// the literal `128`, because what makes the status unusable is that it does
    /// not separate them, not the particular number it collapses them onto.
    #[cfg(windows)]
    #[test]
    fn a_taskkill_failure_does_not_say_which_failure_it_was() {
        let (mut root, leaf) = console_tree();
        let pid = root.id();

        // A process still running that this ask cannot end.
        let refused = std::process::Command::new("taskkill")
            .args(["/PID", &pid.to_string(), "/T"])
            .output()
            .expect("taskkill runs");
        assert!(
            platform_process_may_be_live(pid),
            "the tree ended by itself"
        );

        // And one this host has proved is gone. Proved *before* the ask, not
        // after: a pid the host had already reissued would make this fixture
        // send a forceful teardown at whatever now holds it.
        let dead = reaped_pid();
        assert!(
            !platform_process_may_be_live(dead),
            "the reaped pid {dead} was still live"
        );
        let absent = std::process::Command::new("taskkill")
            .args(["/PID", &dead.to_string(), "/T", "/F"])
            .output()
            .expect("taskkill runs");

        assert!(
            !refused.status.success() && !absent.status.success(),
            "a taskkill reported success for a tree it did not end"
        );
        assert_eq!(
            refused.status.code(),
            absent.status.code(),
            "a taskkill that was refused a running process and one that found nothing to end \
             report different statuses, so the teardown could read the difference off the \
             status after all"
        );

        stop(pid, Stop::Now);
        assert!(all_ended_within(
            &[pid, leaf],
            std::time::Duration::from_secs(10)
        ));
        let _ = root.wait();
    }

    /// A stop reaches the leaf, not just the process whose pid it was given —
    /// on this platform too.
    ///
    /// The Windows half of the journey the Unix arm proves by walking a process
    /// table, and the one this fix is for: until it, a stop here ended nothing,
    /// because the only ask it made was one no console process could receive.
    /// Driven for **each** mode, because the mode used to decide whether the ask
    /// was deliverable at all, and the polite one — the mode an operator's `stop`
    /// takes — is the one that reached nothing.
    ///
    /// There is no bystander here as there is on Unix. `taskkill /T` is handed
    /// descent rather than given a set this walked, so what pins the boundary on
    /// this platform is the program's own contract, and the tree is what the
    /// teardown has to be shown to reach.
    #[cfg(windows)]
    fn a_stop_reaches_the_whole_console_tree(how: Stop) {
        let (mut root, leaf) = console_tree();
        let pid = root.id();
        assert!(
            platform_process_may_be_live(pid) && platform_process_may_be_live(leaf),
            "the tree {pid}/{leaf} was not running before it was stopped"
        );

        assert_eq!(
            stop(pid, how),
            Teardown::Signalled,
            "a stop that reached the tree {pid}/{leaf} did not report reaching it"
        );
        assert!(
            all_ended_within(&[pid, leaf], std::time::Duration::from_secs(10)),
            "a stop left part of the tree {pid}/{leaf} running — the leaf is the paid one"
        );
        let _ = root.wait();
    }

    /// The mode an operator's `stop` takes.
    #[cfg(windows)]
    #[test]
    fn a_polite_stop_reaches_the_whole_console_tree() {
        a_stop_reaches_the_whole_console_tree(Stop::Politely);
    }

    /// The mode a cancelled dispatch takes, where the leaf is the paid process.
    #[cfg(windows)]
    #[test]
    fn a_forceful_stop_reaches_the_whole_console_tree() {
        a_stop_reaches_the_whole_console_tree(Stop::Now);
    }

    /// Several trees are ended together on this platform too.
    ///
    /// What a `stop` aims at is every process the run's records name, and they
    /// are not one: a driver a record names, a driver the lock stamps, and each
    /// dispatch the registry says the work is running in. This platform hands
    /// each tree to `taskkill /T` separately, so what has to hold here is the
    /// **fold** — every ask made, every tree gone, and one answer over the lot of
    /// them. The Unix arm walks one process table for all of them instead, and
    /// `a_stop_aimed_at_several_roots_ends_every_tree_and_leaves_the_one_beside_them`
    /// is where that half is held.
    #[cfg(windows)]
    #[test]
    fn a_stop_aimed_at_several_console_trees_ends_every_one_of_them() {
        let (mut first, first_leaf) = console_tree();
        let (mut second, second_leaf) = console_tree();
        let roots = [first.id(), second.id()];
        let every = [first.id(), first_leaf, second.id(), second_leaf];
        assert!(
            every.iter().all(|pid| platform_process_may_be_live(*pid)),
            "the trees {every:?} were not running before they were stopped"
        );

        assert_eq!(
            stop_and_confirm(&roots, Stop::Now, std::time::Duration::from_secs(10)),
            (Teardown::Signalled, roots.to_vec()),
            "a stop that ended the trees {every:?} did not report reaching them"
        );
        assert!(
            all_ended_within(&every, std::time::Duration::from_secs(10)),
            "a stop of several trees left part of {every:?} running"
        );
        let _ = first.wait();
        let _ = second.wait();
    }

    /// The three answers a `taskkill` can establish, including both directions of
    /// the one its exit status cannot tell apart.
    ///
    /// The seam is a mapping so the case that matters is provable at all: a
    /// teardown genuinely refused a process needs one this user may not end, and
    /// going and making one would be a worse thing than the bug being checked
    /// for. Driven here instead, from the same failed status the ordinary race
    /// produces, so the two are separated by the one thing that does separate
    /// them — whether the process is still there.
    #[cfg(windows)]
    #[test]
    fn a_failed_taskkill_is_read_from_what_is_still_running_not_from_its_status() {
        use std::os::windows::process::ExitStatusExt;

        let exited = |code: u32| Ok(std::process::ExitStatus::from_raw(code));
        let never_asked = || panic!("liveness was asked about a teardown that settled without it");
        assert_eq!(
            taskkill_established(exited(0), never_asked),
            Teardown::Signalled,
            "a taskkill that walked the tree was not reported as having reached it"
        );
        assert_eq!(
            taskkill_established(
                Err(std::io::Error::from(std::io::ErrorKind::NotFound)),
                never_asked
            ),
            Teardown::NotAttempted,
            "a taskkill that never ran was reported as having touched the tree"
        );
        // The same status, and the opposite answer, on the strength of what the
        // platform says afterwards.
        assert_eq!(
            taskkill_established(exited(128), || true),
            Teardown::PartlySignalled,
            "a teardown that left a process running was reported as a clean stop"
        );
        assert_eq!(
            taskkill_established(exited(128), || false),
            Teardown::Signalled,
            "a tree that was already gone was reported as a process still to be found"
        );
    }

    /// A tree of real processes, and the pids of everything below its root.
    ///
    /// The shape a run makes — a driver, the graph it starts, and the paid agent
    /// under that — built out of what each platform has and reported by the tree
    /// itself rather than read through the crate's oracle. The Unix arm has
    /// every level print its own pid; the Windows arm has every level print the
    /// pid of the one it started, for the reason [`console_tree_of`] gives.
    ///
    /// The root is this process's own child, so the fixture can reap it. What is
    /// below it is not, and that is what makes a liveness probe on those pids
    /// mean something: a grandchild nobody can `wait` on is either running or
    /// gone, never a zombie answering for a process that has ended.
    #[cfg(unix)]
    fn a_tree_and_what_it_started() -> (std::process::Child, Vec<u32>) {
        // `exec 2>&1` folds the tree's own diagnostics into the stream the pids
        // arrive on: a level that cannot start is then a line this fails on and
        // quotes, rather than a level that never appears and says nothing about
        // why.
        let mut tree = std::process::Command::new("sh")
            .args([
                "-c",
                "exec 2>&1; echo $$; sh -c 'echo $$; sh -c \"echo \\$\\$; sleep 120\" & \
                 sleep 120' & sleep 120",
            ])
            .stdout(std::process::Stdio::piped())
            .spawn()
            .expect("a process tree");
        let mut pids: Vec<u32> = Vec::new();
        {
            use std::io::BufRead;
            let out = std::io::BufReader::new(tree.stdout.take().expect("the tree reports itself"));
            for line in out.lines().take(3) {
                let line = line.expect("a reported pid");
                pids.push(
                    line.trim()
                        .parse::<u32>()
                        .unwrap_or_else(|_| panic!("the tree said {line:?} where a pid was due")),
                );
            }
        }
        assert_eq!(pids.len(), 3, "the tree did not report three levels");
        assert_eq!(
            pids[0],
            tree.id(),
            "the shell replaced itself instead of starting the tree below it, so the pids below \
             are not this child's descendants"
        );
        (tree, pids[1..].to_vec())
    }

    /// The same tree, made of the console processes this platform builds one out
    /// of: `powershell` starting `powershell` starting `ping`, each level
    /// reporting the pid of the one it started.
    #[cfg(windows)]
    fn a_tree_and_what_it_started() -> (std::process::Child, Vec<u32>) {
        console_tree_of(std::num::NonZeroUsize::new(2).expect("two levels"))
    }

    /// This host's own listing descends from a real tree's root to its leaf.
    ///
    /// Not `#[cfg(unix)]`, and that is the point of it. The reader under
    /// [`descended_from`] is the platform's — `ps` on one, a toolhelp snapshot
    /// with its dangling parent links thrown away on the other — and the walk
    /// over what they hand back is one piece of code that has to get the same
    /// answer from both. A teardown that cannot see the leaf cannot end it,
    /// whichever of the two is failing to say where it is.
    ///
    /// The oracle is the tree's own: every pid asserted on was reported by the
    /// process holding it, so nothing here asks the code under test to say what
    /// the tree was.
    #[test]
    fn this_hosts_own_listing_descends_from_a_real_tree_to_its_leaf() {
        let (mut tree, below) = a_tree_and_what_it_started();
        let root = tree.id();

        let table = process_table().expect("this host lists its processes");
        let found = descended_from(&table, root);

        // Cleaned up before the assertion, so a listing that lost the tree does
        // not also leave it running.
        let missing: Vec<u32> = below
            .iter()
            .copied()
            .filter(|pid| !found.contains(pid))
            .collect();
        stop(root, Stop::Now);
        let _ = tree.wait();
        assert!(
            missing.is_empty(),
            "this host's listing did not descend from {root} to {missing:?}, so a teardown aimed \
             at that root would never have aimed at them either"
        );
    }

    /// A stop that watches answers only once every process under the root has
    /// gone.
    ///
    /// The whole of what a teardown's answer is worth. A caller reporting
    /// [`Teardown::Signalled`] to a person is saying the run's work is over, and
    /// a descendant still running is that work still running. It is also what a
    /// leaked test *is* on the platform whose CI leg counts them: a child
    /// inherits every inheritable handle its parent holds, one of those is the
    /// pipe the runner reads the test's output from, and a test that ended while
    /// a grandchild survived leaves that pipe short of the end for ever.
    ///
    /// Not `#[cfg(unix)]` and not `#[cfg(windows)]`: the two arms reach the tree
    /// by different means and promise the same thing, and the promise is what is
    /// held here. Watched through [`stop_and_confirm`] rather than [`stop`],
    /// because the promise is about *when the answer comes back* — a teardown
    /// whose descendants die a moment later is the one that leaks, and polling
    /// after the answer would pass for it.
    ///
    /// The root is reaped on a thread of its own while the stop watches, because
    /// the root here is this process's child and a signalled child nobody has
    /// collected is a zombie — which answers a liveness probe as alive. Nothing a
    /// real stop aims at is the stopping process's child; the reaper is what puts
    /// the fixture back in that position rather than a courtesy to it.
    #[test]
    fn a_confirmed_stop_answers_only_once_every_descendant_is_gone() {
        let (tree, below) = a_tree_and_what_it_started();
        let root = tree.id();
        assert!(
            below.iter().all(|pid| process_may_be_live(*pid)),
            "the tree {below:?} under {root} was not running before it was stopped"
        );
        let reaper = std::thread::spawn(move || {
            let mut tree = tree;
            let _ = tree.wait();
        });

        let (established, _) =
            stop_and_confirm(&[root], Stop::Now, std::time::Duration::from_secs(30));

        // Read the instant the answer came back, and only then clean up:
        // anything that outlived the stop is what this exists to catch, and a
        // second look after tidying would be looking at a different host.
        let surviving: Vec<u32> = below
            .iter()
            .copied()
            .filter(|pid| process_may_be_live(*pid))
            .collect();
        // Deepest first, because a process whose parent has gone is beyond
        // descent and this is the fixture's own last chance to reach it.
        for pid in below.iter().rev() {
            stop(*pid, Stop::Now);
        }
        stop(root, Stop::Now);
        reaper.join().expect("the fixture's root is reaped");

        assert_eq!(
            established,
            Teardown::Signalled,
            "a stop that watched the tree {below:?} under {root} did not report reaching it"
        );
        assert!(
            surviving.is_empty(),
            "a stop answered that it had reached the tree under {root} while {surviving:?} was \
             still running, so every caller that reports a stop to a person reports one that had \
             not happened yet"
        );
    }

    /// A tree the teardown reached is a clean stop, including when a descendant
    /// its root's tree-kill had already ended was still answering "live" when
    /// the ask reached it.
    ///
    /// The Windows race in one assertion, held on every platform this crate
    /// builds for. `taskkill /T` ends descendants as it walks, so the later ask
    /// aimed at one of them meets a process that is terminated and not yet gone,
    /// which is `PartlySignalled` — and `stop_and_confirm` returned that
    /// *immediately*, skipping the bounded confirmation written for exactly this
    /// race, so `onepipeline stop` refused a teardown it had completed.
    ///
    /// The probe is substituted and the decision is not: what a host says about
    /// a process is the platform's, and what a teardown concludes from it is
    /// this fold, which is the thing that was wrong.
    #[test]
    fn a_descendant_the_tree_kill_already_ended_is_a_clean_stop() {
        assert_eq!(
            confirmed(Teardown::PartlySignalled, Discovery::Complete, || true),
            Teardown::Signalled,
            "a teardown whose tree was gone within the patience refused a stop it had made"
        );
        assert_eq!(
            confirmed(Teardown::Signalled, Discovery::Complete, || true),
            Teardown::Signalled,
            "a teardown that reached its whole tree was not reported as one"
        );
    }

    /// Discovery reaches each of its ends, and pauses everything it found on the
    /// way to any of them.
    ///
    /// Settled: a listing that finds nothing new, taken only once everything
    /// paused is shown stopped. Incomplete: a listing the host refuses, a deadline
    /// passed while the tree is still growing, and a deadline passed while a
    /// process it paused — or could not pause — is not shown stopped. The last
    /// two need a host that will not settle, which a real one gives only to a
    /// process this user may not pause or one a tracer keeps running, so the
    /// pausing, the check and the listing are handed in.
    #[cfg(unix)]
    #[test]
    fn discovery_settles_or_says_it_did_not_and_pauses_what_it_found() {
        // The ends meant to settle get a deadline nothing reaches, so a host
        // whose short sleeps run long — a loaded Mac runner — cannot end them
        // first; only the ends meant to be ended by the deadline get a short one.
        let soon = || Instant::now().checked_add(std::time::Duration::from_millis(50));
        let patient = || Instant::now().checked_add(std::time::Duration::from_secs(60));
        let grown = vec![(10, 1), (11, 10), (12, 11)];
        let (mut aimed, mut paused) = (vec![10], Vec::new());
        let settled = discover(
            &mut aimed,
            &mut paused,
            patient(),
            |_| true,
            |_| true,
            || Some(grown.clone()),
        );
        assert_eq!(settled, Discovery::Complete);
        assert_eq!(
            (aimed.clone(), paused.clone()),
            (vec![10, 11, 12], vec![10, 11, 12])
        );

        let (mut aimed, mut paused) = (vec![10], Vec::new());
        let refused = discover(
            &mut aimed,
            &mut paused,
            patient(),
            |_| true,
            |_| true,
            || None,
        );
        assert_eq!(
            (refused, aimed, paused),
            (Discovery::Incomplete, vec![10], vec![10])
        );

        // A tree that grows at every listing never settles, so only the
        // deadline ends it: whatever was found by then is paused, and the
        // answer is that discovery did not finish.
        let mut next = 100;
        let mut growing = || {
            next += 1;
            Some((101..=next).map(|pid| (pid, 10)).chain([(10, 1)]).collect())
        };
        let (mut aimed, mut paused) = (vec![10], Vec::new());
        let bounded = discover(
            &mut aimed,
            &mut paused,
            soon(),
            |_| true,
            |_| true,
            &mut growing,
        );
        assert_eq!(bounded, Discovery::Incomplete);
        assert!(
            aimed.len() > 1,
            "the tree never grew, so the bound was not what ended it"
        );
        assert_eq!(
            paused, aimed,
            "something found before the bound was left unpaused"
        );

        // A process the pause did not reach is not recorded as paused, and is
        // never shown stopped, so no listing is taken and the deadline ends it.
        let (mut aimed, mut paused, mut listings) = (vec![10], Vec::new(), 0);
        let unpaused = discover(
            &mut aimed,
            &mut paused,
            soon(),
            |pid| pid != 10,
            |pids| !pids.contains(&10),
            || {
                listings += 1;
                Some(grown.clone())
            },
        );
        assert_eq!(unpaused, Discovery::Incomplete);
        assert_eq!(
            (aimed, paused, listings),
            (vec![10], Vec::new(), 0),
            "a pid the pause did not reach was recorded as paused, or listed past"
        );

        // A stop that was delivered and has not yet taken is waited on and
        // asked about again — every round pausing anew — and the listing is
        // taken only once it has, so what it shows is a frozen tree.
        let (mut aimed, mut paused, mut asked, mut pauses) = (vec![10], Vec::new(), 0, 0);
        let taken = discover(
            &mut aimed,
            &mut paused,
            patient(),
            |_| {
                pauses += 1;
                true
            },
            |_| {
                asked += 1;
                asked > 2
            },
            || Some(vec![(10, 1)]),
        );
        assert_eq!(taken, Discovery::Complete);
        assert_eq!((aimed, paused), (vec![10], vec![10]));
        assert_eq!(
            (asked, pauses),
            (3, 3),
            "a delivered stop was trusted as taken"
        );
    }

    /// A live process this user has not stopped is not shown stopped; one it
    /// has stopped is, and so is one that is gone.
    ///
    /// Asked of the host itself, because the answer is the host's: a child of
    /// this test, running, then stopped, then ended and reaped.
    #[cfg(unix)]
    #[test]
    fn a_process_is_shown_stopped_only_once_the_host_says_it_has_stopped() {
        let mut child = std::process::Command::new("sleep")
            .arg("30")
            .spawn()
            .expect("a child to ask about");
        let pid = child.id();
        assert!(!all_stopped(&[pid]), "a running process was shown stopped");
        assert_eq!(signal_one(pid, libc::SIGSTOP), Reached::Delivered);
        let deadline = Instant::now() + std::time::Duration::from_secs(10);
        while !all_stopped(&[pid]) {
            assert!(
                Instant::now() < deadline,
                "a stopped process was never shown stopped"
            );
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let _ = child.kill();
        let _ = child.wait();
        assert!(all_stopped(&[pid]), "a process that is gone was not");
        assert!(all_stopped(&[]));
    }

    /// A teardown whose discovery did not finish is never confirmed clean, even
    /// once everything it found is gone: what it did not find is what may
    /// still be running. And the answers that say nothing was signalled keep
    /// their own meaning.
    #[test]
    fn a_teardown_that_stopped_looking_is_never_confirmed_clean() {
        for established in [Teardown::Signalled, Teardown::PartlySignalled] {
            assert_eq!(
                confirmed(established, Discovery::Incomplete, || true),
                Teardown::PartlySignalled,
                "{established:?} over an unfinished discovery was confirmed as a clean stop"
            );
        }
        assert_eq!(
            confirmed(Teardown::NotAttempted, Discovery::Incomplete, || true),
            Teardown::NotAttempted
        );
    }

    /// A tree that is genuinely still standing when the confirmation runs out is
    /// still a refusal, and still says which kind of refusal it is.
    ///
    /// The other half of the correction above, and the reason the fold cannot
    /// simply answer `Signalled`. A process that took the ask and stayed, and one
    /// this user may not signal, are both a run that is still running; and
    /// "nothing was signalled" — a host that gave no listing, or a teardown every
    /// ask of which was refused — is a different thing to tell an operator than
    /// "part of it came down", which is why neither is confirmed into the other.
    #[test]
    fn a_tree_still_standing_when_the_patience_runs_out_is_still_a_refusal() {
        assert_eq!(
            confirmed(Teardown::PartlySignalled, Discovery::Complete, || false),
            Teardown::PartlySignalled,
            "a stop that left part of the run running reported a clean teardown"
        );
        assert_eq!(
            confirmed(Teardown::Signalled, Discovery::Complete, || false),
            Teardown::PartlySignalled,
            "a signalled tree that was still there when the patience ran out was reported as \
             gone"
        );
        // Nothing was signalled, so there is nothing for a liveness probe to
        // confirm: a tree that went away by itself is not a stop this teardown
        // made, and folding either of these into a signalled answer is the false
        // completion the whole seam exists to remove.
        //
        // Asserted one by one rather than over a list of the two, because the
        // second is a variant only one platform has: a list of them is a
        // *single-element* list where it does not, which is a clippy finding on
        // that platform alone — a lint failure the leg this whole change is
        // about was the only thing to see, after the leg that reads it here had
        // gone green.
        assert_eq!(
            confirmed(Teardown::NotAttempted, Discovery::Complete, || true),
            Teardown::NotAttempted,
            "a teardown that never began was reported as one that reached the tree"
        );
        #[cfg(unix)]
        assert_eq!(
            confirmed(Teardown::Refused, Discovery::Complete, || true),
            Teardown::Refused,
            "a teardown every ask of which was refused was reported as one that reached the tree"
        );
        assert_eq!(
            confirmed(Teardown::NothingToStop, Discovery::Complete, || true),
            Teardown::NothingToStop,
            "a teardown that found no tree to aim at was reported as one that ended a run"
        );
    }

    /// A listing this cannot read in full is not a listing it may act on.
    ///
    /// `pid=,ppid=` suppresses the headers, so every non-blank line is meant to
    /// be exactly two ids. Anything else means the answer is not the one that
    /// was asked for, and the caller is told the tree is unknown rather than
    /// handed part of one — a row that was dropped could be the descendant that
    /// matters, and the process a teardown misses is the expensive one.
    #[cfg(unix)]
    #[test]
    fn a_listing_with_a_row_it_cannot_read_is_no_listing_at_all() {
        assert_eq!(
            parse_table("11 10\n13 11\n"),
            Some(vec![(11, 10), (13, 11)]),
            "a listing every line of which is two ids was not read"
        );
        for unreadable in [
            "11 10\nnot-a-pid also-not\n13 11\n",
            "11 10\n14\n",
            "  PID  PPID\n11 10\n",
            "11 10 and-a-third\n",
        ] {
            assert_eq!(
                parse_table(unreadable),
                None,
                "a listing holding {unreadable:?} was read as a tree anyway"
            );
        }
    }

    /// Blank lines are not rows and cost nothing.
    #[cfg(unix)]
    #[test]
    fn a_blank_line_is_not_a_row_it_failed_to_read() {
        assert_eq!(
            parse_table("11 10\n\n13 11\n   \n"),
            Some(vec![(11, 10), (13, 11)])
        );
    }

    /// A listing that claims pid `0` is not describing this host.
    ///
    /// `kill(0, ...)` is not "no process" — it is the caller's **entire process
    /// group**, which here means the launcher and whatever it was started
    /// beside. The ids come from parsing external input, so a row claiming `0`
    /// is a row that would turn a teardown of one tree into a broadcast, and a
    /// listing offering one is not one this may act on.
    #[cfg(unix)]
    #[test]
    fn a_listing_that_claims_pid_zero_is_not_acted_on() {
        assert_eq!(
            parse_table("0 7\n7 1\n"),
            None,
            "a listing claiming pid 0 was read as a tree"
        );
    }

    #[test]
    fn a_foreign_session_is_labelled_by_a_stable_digest() {
        let first = session_digest("claude-code:3f9a1c2e");
        assert_eq!(first, session_digest("claude-code:3f9a1c2e"));
        assert_ne!(first, session_digest("claude-code:other"));
        assert_eq!(first.len(), 8);
    }

    #[test]
    fn the_host_always_names_itself() {
        assert!(!hostname().is_empty());
    }
}
