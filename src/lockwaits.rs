//! The locks this process waits for, each named while it waits and timed when it is over.
//!
//! A command that meets a lock another process holds waits for as long as it is held, and
//! said nothing: a `next` once took two minutes, and nothing recorded which lock it was. So
//! a wait here puts two things on the record and changes neither how long it lasts nor what
//! comes after it: once it has lasted [`SAID_AFTER`] the lock is named on standard error,
//! and when it is over its length is a `wait:lock:<lock>` span
//! ([`waited_elsewhere`](crate::spans::waited_elsewhere)).
//!
//! Three kinds of lock reach it:
//!
//! - **This crate's own**, a ledger file's appender lock, which [`waiting`] is held across.
//! - **onemessagebus's queue lock**, which that library takes inside each append and each
//!   exclusive section: [`NamingWaits`] is its local transport with the wait in front of
//!   each bracketed.
//! - **onevcs's**, taken inside that library's calls, which offer no hook. A
//!   [`calling_onevcs`] scope has the watching thread look, on Linux, at the kernel's own
//!   list of who waits for what (`/proc/locks`), so the file named is the one being waited
//!   on rather than one this crate believes onevcs takes. Elsewhere such a wait is named by
//!   onevcs alone and is no span.
//!
//! One thread per process serves them all, started at the first scope and asleep while none
//! is open.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use onemessagebus::{
    Batch, Changed, ConsumerName, DocumentName, Fingerprint, LocalTransport, Position, QueueName,
    Transport, TransportError,
};

/// How long a wait for a lock is silent.
const SAID_AFTER: Duration = Duration::from_millis(500);

/// How long a wait is before it is worth a span: an uncontended take is well inside it.
const WORTH_A_SPAN: Duration = Duration::from_millis(1);

/// How old a call into onevcs is before its locks are looked at: most are over by then, and
/// those cost no look at all.
const LOOKED_AT_AFTER: Duration = Duration::from_millis(50);

/// How often they are looked at after that: a tenth of the call's age, inside these bounds,
/// so a publication minutes long is not polled as a read is.
const LOOKED_AT_EVERY: (Duration, Duration) =
    (Duration::from_millis(25), Duration::from_millis(500));

/// One wait under way.
struct Wait {
    lock: PathBuf,
    began: Instant,
    said: bool,
}

/// What is being waited for, and the onevcs calls open.
#[derive(Default)]
struct Watched {
    next: u64,
    watching: bool,
    waits: BTreeMap<u64, Wait>,
    calls: BTreeMap<u64, Instant>,
    /// Each lock a look found a onevcs call waiting for, by its file.
    found: BTreeMap<PathBuf, Wait>,
    looked: Option<Instant>,
}

static WATCHED: Mutex<Option<Watched>> = Mutex::new(None);
static CHANGED: Condvar = Condvar::new();

fn held() -> MutexGuard<'static, Option<Watched>> {
    WATCHED.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Add to what is watched, starting the thread that watches where none runs, and answer the
/// entry's id.
fn enter(add: impl FnOnce(&mut Watched, u64)) -> u64 {
    let mut held = held();
    let watched = held.get_or_insert_with(Watched::default);
    let id = watched.next;
    watched.next += 1;
    add(watched, id);
    if !watched.watching {
        // A host that will start no thread names no wait, and every wait is still sat out.
        watched.watching = std::thread::Builder::new()
            .name("lock-waits".to_owned())
            .spawn(watch)
            .is_ok();
    }
    CHANGED.notify_one();
    id
}

/// A lock being waited for, until this is dropped.
#[must_use = "the wait is over when this is dropped"]
pub(crate) struct Waiting(u64);

/// Say that this thread is about to wait for the lock at `lock`.
pub(crate) fn waiting(lock: &Path) -> Waiting {
    let wait = Wait {
        lock: lock.to_owned(),
        began: Instant::now(),
        said: false,
    };
    Waiting(enter(|watched, id| {
        watched.waits.insert(id, wait);
    }))
}

impl Drop for Waiting {
    fn drop(&mut self) {
        let over = held()
            .as_mut()
            .and_then(|watched| watched.waits.remove(&self.0));
        if let Some(wait) = over {
            record(&wait, Instant::now());
        }
    }
}

/// A call into onevcs under way, until this is dropped.
#[must_use = "the call is over when this is dropped"]
pub(crate) struct Calling(u64);

/// Say that this thread is calling into onevcs, whose own locks it may wait for.
pub(crate) fn calling_onevcs() -> Calling {
    Calling(enter(|watched, id| {
        watched.calls.insert(id, Instant::now());
    }))
}

impl Drop for Calling {
    fn drop(&mut self) {
        let over = held().as_mut().map(|watched| {
            watched.calls.remove(&self.0);
            // With no call left, nothing found is still waited for.
            if watched.calls.is_empty() {
                watched.looked = None;
                std::mem::take(&mut watched.found)
            } else {
                BTreeMap::new()
            }
        });
        let now = Instant::now();
        for wait in over.iter().flat_map(BTreeMap::values) {
            record(wait, now);
        }
    }
}

/// Put a wait that is over in this process's span record.
fn record(wait: &Wait, now: Instant) {
    let waited = now.saturating_duration_since(wait.began);
    if waited >= WORTH_A_SPAN {
        let lock = wait.lock.file_stem().unwrap_or_default().to_string_lossy();
        crate::spans::waited_elsewhere(format!("wait:lock:{lock}"), waited);
    }
}

/// Name on standard error each wait old enough to be, and answer when the next will be.
fn say<'a>(waits: impl Iterator<Item = &'a mut Wait>, now: Instant) -> Option<Instant> {
    let mut next = None;
    for wait in waits.filter(|wait| !wait.said) {
        let due = wait.began + SAID_AFTER;
        if due <= now {
            wait.said = true;
            eprintln!(
                "onepipeline: waiting for the lock {}, which another process holds",
                wait.lock.display()
            );
        } else {
            next = Some(next.map_or(due, |next: Instant| next.min(due)));
        }
    }
    next
}

/// The watching thread: say what is due, look at onevcs's locks when that is due, and sleep
/// until something is.
fn watch() {
    let mut guard = held();
    loop {
        let now = Instant::now();
        let watched = guard.get_or_insert_with(Watched::default);
        let look_at = watched.calls.values().min().map(|oldest| {
            let (least, most) = LOOKED_AT_EVERY;
            let every = (now.saturating_duration_since(*oldest) / 10).clamp(least, most);
            watched
                .looked
                .map_or(*oldest + LOOKED_AT_AFTER, |looked| looked + every)
        });
        if look_at.is_some_and(|due| due <= now) {
            watched.looked = Some(now);
            drop(guard);
            let blocked = blocked_on();
            guard = held();
            let Some(watched) = guard.as_mut().filter(|watched| !watched.calls.is_empty()) else {
                continue;
            };
            let (still, over) = std::mem::take(&mut watched.found)
                .into_iter()
                .partition(|(lock, _)| blocked.iter().any(|(waited, _)| waited == lock));
            watched.found = still;
            for (lock, said_by_onevcs) in blocked {
                // This crate's own waits are in the same list, and are named already.
                if watched.waits.values().any(|wait| wait.lock == lock) {
                    continue;
                }
                watched.found.entry(lock.clone()).or_insert(Wait {
                    lock,
                    began: now,
                    said: said_by_onevcs,
                });
            }
            let over: BTreeMap<PathBuf, Wait> = over;
            for wait in over.values() {
                record(wait, now);
            }
            continue;
        }
        let waits = watched.waits.values_mut().chain(watched.found.values_mut());
        let due = say(waits, now).into_iter().chain(look_at).min();
        guard = match due {
            Some(due) => {
                CHANGED
                    .wait_timeout(guard, due.saturating_duration_since(now))
                    .unwrap_or_else(PoisonError::into_inner)
                    .0
            }
            None => CHANGED.wait(guard).unwrap_or_else(PoisonError::into_inner),
        };
    }
}

/// The lock file onevcs names itself while a read waits for it, a quarter of a second in:
/// its own words name the repository, so this crate adds none.
// llmlint: ignore[contracts_have_one_source_or_a_drift_gate] onevcs keeps this name in its private `checkout_reads` module and exports nothing for it. The held-lock journey of `tests/host_history` is the gate: it holds this file under the linked onevcs and refuses a `status` that waits without the lock's repository on standard error.
#[cfg(target_os = "linux")]
const SAID_BY_ONEVCS: &str = "onevcs-reads.lock";

/// The lock files a thread of this process is blocked on now, each with whether onevcs says
/// so itself. What cannot be read is no wait: this decides nothing but what is said.
#[cfg(target_os = "linux")]
fn blocked_on() -> Vec<(PathBuf, bool)> {
    use std::os::unix::fs::MetadataExt as _;
    let Ok(locks) = std::fs::read_to_string("/proc/locks") else {
        return Vec::new();
    };
    let waited = waited_inodes(&locks, std::process::id());
    if waited.is_empty() {
        return Vec::new();
    }
    // The waiting thread has the file open, so its path is among this process's own.
    let Ok(open) = std::fs::read_dir("/proc/self/fd") else {
        return Vec::new();
    };
    let mut blocked: Vec<(PathBuf, bool)> = open
        .flatten()
        .filter_map(|fd| {
            let inode = std::fs::metadata(fd.path()).ok()?.ino();
            let (_, shared) = waited.iter().find(|(waited, _)| *waited == inode)?;
            let lock = std::fs::read_link(fd.path()).ok()?;
            // A library's lock file, rather than a ledger this crate appends to.
            let named = lock
                .extension()
                .is_some_and(|extension| extension == "lock");
            let said = *shared && lock.file_name().is_some_and(|name| name == SAID_BY_ONEVCS);
            named.then_some((lock, said))
        })
        .collect();
    blocked.sort();
    blocked.dedup_by(|a, b| a.0 == b.0);
    blocked
}

#[cfg(not(target_os = "linux"))]
fn blocked_on() -> Vec<(PathBuf, bool)> {
    Vec::new()
}

/// Each inode `/proc/locks` says process `pid` is blocked on, with whether it waits to share
/// the lock: a waiter's line is `<n>: -> FLOCK ADVISORY READ <pid> <major>:<minor>:<inode>
/// <start> <end>`.
#[cfg_attr(
    not(target_os = "linux"),
    allow(dead_code, reason = "its unit test reads a list on every platform")
)]
fn waited_inodes(locks: &str, pid: u32) -> Vec<(u64, bool)> {
    locks
        .lines()
        .filter_map(|line| {
            let mut words = line
                .split_whitespace()
                .skip_while(|word| *word != "->")
                .skip(3);
            let shared = words.next()? == "READ";
            let waiter: u32 = words.next()?.parse().ok()?;
            let inode = words.next()?.rsplit(':').next()?.parse().ok()?;
            (waiter == pid).then_some((inode, shared))
        })
        .collect()
}

/// onemessagebus's local transport, each wait for a queue's lock named.
///
/// The library takes the lock inside [`append`](Transport::append) and
/// [`exclusive`](Transport::exclusive) and blocks there. An exclusive section says when the
/// lock is held — its body is running — so an append is made as a section of one append,
/// which is what the library's own is.
pub(crate) struct NamingWaits(LocalTransport);

/// The transport kind [`NamingWaits`] is opened under where a bus resolves its own.
pub(crate) const NAMING_WAITS: &str = "local-naming-waits";

impl NamingWaits {
    /// The local transport over `dir`.
    pub(crate) fn open(dir: PathBuf) -> Result<Arc<dyn Transport>, TransportError> {
        Ok(Arc::new(Self(LocalTransport::open(dir)?)))
    }
}

impl Transport for NamingWaits {
    fn append(&self, queue: &QueueName, record: &[u8]) -> Result<Position, TransportError> {
        let mut at = None;
        self.exclusive(queue, &mut |held| {
            at = Some(held.append(queue, record)?);
            Ok(())
        })?;
        Ok(at.expect("a section that succeeded appended"))
    }

    fn exclusive(
        &self,
        queue: &QueueName,
        body: &mut dyn FnMut(&dyn Transport) -> Result<(), TransportError>,
    ) -> Result<(), TransportError> {
        // llmlint: ignore[contracts_have_one_source_or_a_drift_gate] the library keeps where a queue's lock is to itself (`LocalTransport::lock_path`), and this path is only ever printed: nothing opens it. The held-lock journey of `tests/host_history` holds the file at this path and refuses a `next` that neither waits for it nor names it.
        let lock = self.0.dir().join(".lock").join(format!("{queue}.lock"));
        let mut waiting = Some(waiting(&lock));
        self.0.exclusive(queue, &mut |held| {
            drop(waiting.take());
            body(held)
        })
    }

    fn read(
        &self,
        queue: &QueueName,
        from: Option<&Position>,
        limit: usize,
    ) -> Result<Batch, TransportError> {
        self.0.read(queue, from, limit)
    }

    fn count(&self, queue: &QueueName) -> Result<u64, TransportError> {
        self.0.count(queue)
    }

    fn cursor(
        &self,
        queue: &QueueName,
        consumer: &ConsumerName,
    ) -> Result<Option<Position>, TransportError> {
        self.0.cursor(queue, consumer)
    }

    fn commit(
        &self,
        queue: &QueueName,
        consumer: &ConsumerName,
        at: &Position,
    ) -> Result<(), TransportError> {
        self.0.commit(queue, consumer, at)
    }

    fn fingerprint(&self, queue: &QueueName) -> Result<Fingerprint, TransportError> {
        self.0.fingerprint(queue)
    }

    fn wait_for_change(
        &self,
        queue: &QueueName,
        since: &Fingerprint,
        timeout: Duration,
    ) -> Result<Changed, TransportError> {
        self.0.wait_for_change(queue, since, timeout)
    }

    fn document(
        &self,
        queue: &QueueName,
        name: &DocumentName,
    ) -> Result<Option<Vec<u8>>, TransportError> {
        self.0.document(queue, name)
    }

    fn replace_document(
        &self,
        queue: &QueueName,
        name: &DocumentName,
        bytes: &[u8],
    ) -> Result<(), TransportError> {
        self.0.replace_document(queue, name, bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::waited_inodes;

    /// The kernel's list names holders and other processes' waiters beside this one's own.
    #[test]
    fn only_this_process_s_waiters_are_read_off_the_kernel_s_list() {
        let locks = "1: FLOCK  ADVISORY  WRITE 41 fd:00:900 0 EOF\n\
                     1: -> FLOCK  ADVISORY  READ 42 fd:00:900 0 EOF\n\
                     1: -> FLOCK  ADVISORY  WRITE 43 fd:00:900 0 EOF\n\
                     2: POSIX  ADVISORY  READ  42 00:1b:77 128 128\n\
                     3: FLOCK  ADVISORY  WRITE 44 fd:00:901 0 EOF\n\
                     3: -> FLOCK  ADVISORY  WRITE 42 fd:00:901 0 EOF\n";
        assert_eq!(waited_inodes(locks, 42), [(900, true), (901, false)]);
        assert!(waited_inodes("", 42).is_empty());
    }
}
