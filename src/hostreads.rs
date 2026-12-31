//! The `spike-host-reads` prototype, off unless [`SWITCH`] is set, so one build answers
//! both as it does today and as the spike proposes. Nothing here lands as it is.
//!
//! `HOST_READS_LANDINGS=FILE` is the spike's stub, for either side: the first command
//! records each landing answer there and the next takes it from there, which sets the cost
//! of onevcs's reads apart. `HOST_READS_REVIEWS=FILE` does the same for GitHub's comments.
//! `HOST_READS_CACHE=DIR` is where the prototype keeps what a landed version would keep
//! beside each run.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{mpsc, Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::ledger::RunPaths;
use crate::summary::RunSummary;

const SWITCH: &str = "HOST_READS_PROTOTYPE";

pub(crate) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os(SWITCH).is_some_and(|set| set == "1"))
}

fn named(variable: &str) -> Option<PathBuf> {
    std::env::var_os(variable).map(PathBuf::from)
}

fn held<T>(lock: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    lock.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn json_at<T: serde::de::DeserializeOwned>(path: &Path) -> Option<T> {
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}

fn put(path: &Path, value: &impl Serialize) {
    if let (Some(dir), Ok(text)) = (path.parent(), serde_json::to_vec(value)) {
        let part = path.with_extension(format!("part{}", std::process::id()));
        let _ = std::fs::create_dir_all(dir);
        let _ = std::fs::write(&part, text).and_then(|()| std::fs::rename(&part, path));
    }
}

/// As a driver takes its run: few allocator arenas, so what a thread frees the next one uses.
/// glibc gives each thread an arena of its own, up to eight a core, and keeps what each freed.
/// A driver alone: a short command's threads contend for the two, and `unpublished` took thrice as long.
fn few_arenas() {
    #[cfg(target_os = "linux")]
    if on() {
        // SAFETY: a setting of the allocator, made before any thread is started.
        unsafe { libc::mallopt(libc::M_ARENA_MAX, 2) };
    }
}

static DRIVING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// This process holds a run: what it reads costs its memory for as long as the run lives.
pub(crate) fn drives() {
    DRIVING.store(true, std::sync::atomic::Ordering::SeqCst);
    few_arenas();
}

/// How many threads beside its own a landing pass may take: none in a driver, whose passes
/// nobody waits at a prompt for and whose every thread parses the host's streams again.
pub(crate) fn helpers(most: usize) -> usize {
    if on() && DRIVING.load(std::sync::atomic::Ordering::SeqCst) { 0 } else { most }
}

/// [`trim`] as a driver begins to wait, at most once in five seconds.
pub(crate) fn trim_while_waiting() {
    static LAST: Mutex<Option<Instant>> = Mutex::new(None);
    let mut last = held(&LAST);
    if on() && last.is_none_or(|at| at.elapsed() > Duration::from_secs(5)) {
        *last = Some(Instant::now());
        trim();
    }
}

/// Hand back what a burst freed: after a landing pass or a maintenance sweep.
pub(crate) fn trim() {
    #[cfg(target_os = "linux")]
    if on() && DRIVING.load(std::sync::atomic::Ordering::SeqCst) {
        // SAFETY: returns free pages to the kernel and touches no live allocation.
        unsafe { libc::malloc_trim(0) };
    }
}

// ---- landings ----------------------------------------------------------------------------

type Told = Result<onevcs::Landed, String>;
type Asked = (String, String);

/// What this process has already asked, for the rows a listing renders side by side.
static READ: Mutex<BTreeMap<Asked, Told>> = Mutex::new(BTreeMap::new());

fn stub() -> Option<&'static Mutex<BTreeMap<String, Told>>> {
    static STUB: OnceLock<Option<Mutex<BTreeMap<String, Told>>>> = OnceLock::new();
    STUB.get_or_init(|| named("HOST_READS_LANDINGS").map(|path| Mutex::new(json_at(&path).unwrap_or_default()))).as_ref()
}

/// [`onevcs::landing_statuses`], past the stub and what a listing asked ahead.
pub(crate) fn landing_statuses(references: &[&str], repo: &str) -> onevcs::Result<Vec<onevcs::Result<onevcs::Landed>>> {
    let back = |told: Told| told.map_err(|reason| onevcs::Error::Invalid { reason });
    if on() {
        let read = held(&READ);
        let all: Option<Vec<Told>> = references.iter().map(|branch| read.get(&(repo.to_owned(), (*branch).to_owned())).cloned()).collect();
        if let Some(all) = all {
            return Ok(all.into_iter().map(back).collect());
        }
    }
    let Some(stub) = stub() else { return onevcs::landing_statuses(references, repo) };
    let key = |branch: &str| format!("{repo} {branch}");
    let all: Option<Vec<Told>> = {
        let known = held(stub);
        references.iter().map(|branch| known.get(&key(branch)).cloned()).collect()
    };
    if let Some(all) = all {
        return Ok(all.into_iter().map(back).collect());
    }
    let answered = onevcs::landing_statuses(references, repo)?;
    let mut known = held(stub);
    for (branch, told) in references.iter().zip(&answered) {
        known.insert(key(branch), told.as_ref().map(Clone::clone).map_err(ToString::to_string));
    }
    if let Some(path) = named("HOST_READS_LANDINGS") {
        put(&path, &*known);
    }
    Ok(answered)
}

/// Ask every landing a listing will render, each repository once, before a row is drawn:
/// today each run asks for itself, so a repository is read once for each run owing in it.
fn ask_ahead(summaries: &[&RunSummary]) {
    let mut asked: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    for landing in summaries.iter().flat_map(|summary| summary.landings.values()) {
        if landing.drafted || landing.landing == "landed" {
            continue;
        }
        if let (Some(repo), Some(branch)) = (landing.repo.as_deref(), landing.branch.as_deref()) {
            asked.entry(repo).or_default().insert(branch);
        }
    }
    let asked: Vec<(&str, Vec<&str>)> = asked.into_iter().map(|(repo, branches)| (repo, branches.into_iter().collect())).collect();
    // Few at once: until onevcs answers from an index, each read parses every stream there is.
    let answers = shared(&asked, 4, |(repo, branches)| crate::spans::within("onevcs:landing_statuses", || landing_statuses(branches, repo)));
    let mut read = held(&READ);
    for ((repo, branches), answer) in asked.iter().zip(answers) {
        for (at, branch) in branches.iter().enumerate() {
            let told = match &answer {
                Ok(each) => each[at].as_ref().map(Clone::clone).map_err(ToString::to_string),
                Err(refused) => Err(refused.to_string()),
            };
            read.insert(((*repo).to_owned(), (*branch).to_owned()), told);
        }
    }
}

/// `work` of each of `items` over a few threads, in order.
pub(crate) fn shared<T: Sync, R: Send>(items: &[T], threads: usize, work: impl Fn(&T) -> R + Sync) -> Vec<R> {
    let next = std::sync::atomic::AtomicUsize::new(0);
    let mut done: Vec<(usize, R)> = std::thread::scope(|scope| {
        let threads: Vec<_> = (0..threads.min(items.len()))
            .map(|_| {
                scope.spawn(|| {
                    let mut mine = Vec::new();
                    loop {
                        let at = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        let Some(item) = items.get(at) else { break };
                        mine.push((at, work(item)));
                    }
                    mine
                })
            })
            .collect();
        threads.into_iter().flat_map(|thread| thread.join().expect("a reader")).collect()
    });
    done.sort_by_key(|(at, _)| *at);
    done.into_iter().map(|(_, answer)| answer).collect()
}

/// Whether a settled session's records are worth reading again: only once its own stream or a
/// release record has been written since this process last read them, for nothing else adds to
/// what a relay hands on. A session not yet landed costs a landing read each time it is read.
/// A landed version asks onevcs, which owns these files; the prototype looks at them itself.
pub(crate) fn worth_relaying(token: &str) -> bool {
    type Stamp = Vec<(PathBuf, u64, Option<std::time::SystemTime>)>;
    static SEEN: Mutex<BTreeMap<String, Stamp>> = Mutex::new(BTreeMap::new());
    if !on() {
        return true;
    }
    let home = named("ONEVCS_HOME").or_else(|| named("HOME").map(|home| home.join(".onevcs")));
    let Some(streams) = home.map(|home| home.join("streams")) else { return true };
    let releases = std::fs::read_dir(&streams).into_iter().flatten().flatten().map(|entry| entry.path()).filter(|path| path.file_name().is_some_and(|name| name.to_string_lossy().starts_with("releases-")));
    let mut now: Stamp = releases.chain([streams.join(format!("{token}.ndjson"))]).map(|path| {
        let about = std::fs::metadata(&path).ok();
        (path, about.as_ref().map_or(0, std::fs::Metadata::len), about.and_then(|about| about.modified().ok()))
    }).collect();
    now.sort();
    let mut seen = held(&SEEN);
    if seen.get(token) == Some(&now) {
        return false;
    }
    seen.insert(token.to_owned(), now);
    true
}

// ---- listings ----------------------------------------------------------------------------

/// Draw each summary's lines over a few threads, its landings asked ahead, in order.
pub(crate) fn rows(summaries: &[&RunSummary], draw: impl Fn(&RunSummary) -> String + Sync) -> Vec<String> {
    ask_ahead(summaries);
    shared(summaries, 4, |summary| draw(summary))
}

/// What `goals` prints that no bounded document carries: a landed version keeps these two
/// on `summary.json`, written by whoever writes that.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub(crate) struct Aim {
    len: u64,
    mtime: u64,
    pub(crate) goal: String,
    pub(crate) identities: Vec<String>,
}

pub(crate) fn aim(paths: &RunPaths, summary: &RunSummary) -> Aim {
    let kept = named("HOST_READS_CACHE").map(|dir| dir.join("aims").join(format!("{}.json", paths.run)));
    if let Some(aim) = kept.as_deref().and_then(json_at::<Aim>).filter(|aim| (aim.len, aim.mtime) == (summary.journal_len, summary.journal_mtime_ms)) {
        return aim;
    }
    let state = crate::checkpoint::fold_and_checkpoint(paths);
    let mut identities: Vec<String> = state.graph.iter().filter_map(|node| node.repo.clone()).collect();
    identities.sort_unstable();
    identities.dedup();
    let goal = state.plan.as_ref().and_then(|plan| plan.goal.as_ref()).map_or_else(|| crate::plan::NO_GOAL.to_string(), |goal| goal.text.clone());
    let aim = Aim { len: summary.journal_len, mtime: summary.journal_mtime_ms, goal, identities };
    if let Some(kept) = kept {
        put(&kept, &aim);
    }
    aim
}

// ---- one run's channel -------------------------------------------------------------------

/// A channel log's records, parsed once a process for as long as the file is the same.
pub(crate) fn log_once(path: &Path, read: impl FnOnce() -> Vec<(Value, onemessagebus::Position)>) -> Arc<Vec<(Value, onemessagebus::Position)>> {
    type Kept = HashMap<PathBuf, ((u64, Option<std::time::SystemTime>), Arc<Vec<(Value, onemessagebus::Position)>>)>;
    static KEPT: OnceLock<Mutex<Kept>> = OnceLock::new();
    let stamp = std::fs::metadata(path).map_or((0, None), |about| (about.len(), about.modified().ok()));
    let kept = KEPT.get_or_init(Mutex::default);
    if let Some((_, records)) = held(kept).get(path).filter(|(was, _)| *was == stamp) {
        return Arc::clone(records);
    }
    let records = Arc::new(read());
    held(kept).insert(path.to_owned(), (stamp, Arc::clone(&records)));
    records
}

// ---- review comments ---------------------------------------------------------------------

type Comments = Result<onevcs::ReviewRead, String>;

static ASKED: Mutex<BTreeMap<String, (Instant, mpsc::Receiver<Comments>)>> = Mutex::new(BTreeMap::new());

fn ask_host(url: &str) -> Comments {
    let known = named("HOST_READS_REVIEWS");
    let key = url.to_owned();
    if let Some(read) = known.as_deref().and_then(json_at::<BTreeMap<String, onevcs::ReviewRead>>).and_then(|mut all| all.remove(&key)) {
        return Ok(read);
    }
    let read = onevcs::review_comments(&onevcs::Providers::real(), &onevcs::ChangeRef::Url(url.to_owned()), None).map_err(|why| why.to_string());
    if let (Some(path), Ok(read)) = (known, &read) {
        static WRITING: Mutex<()> = Mutex::new(());
        let _one = held(&WRITING);
        let mut all: BTreeMap<String, onevcs::ReviewRead> = json_at(&path).unwrap_or_default();
        all.insert(key, read.clone());
        put(&path, &all);
    }
    read
}

/// Start each draft's read before anything else is read, all at once.
pub(crate) fn ask_reviews_ahead<'a>(urls: impl Iterator<Item = &'a str>) {
    for url in urls {
        let (tell, told) = mpsc::channel();
        let asked = url.to_owned();
        std::thread::spawn(move || tell.send(ask_host(&asked)));
        held(&ASKED).insert(url.to_owned(), (Instant::now(), told));
    }
}

/// One change's comments: today's read, or the one asked ahead. `HOST_READS_REVIEW_WAIT_MS`
/// bounds how long a view waits for the host from when it asked; past it the view goes on
/// with what `HOST_READS_CACHE` last held for the change.
pub(crate) fn review_comments(url: &str) -> Comments {
    let kept = named("HOST_READS_CACHE").map(|dir| dir.join("reviews").join(format!("{}.json", url.replace(['/', ':'], "_"))));
    let Some((began, told)) = held(&ASKED).remove(url) else { return ask_host(url) };
    let wait = std::env::var("HOST_READS_REVIEW_WAIT_MS").ok().and_then(|ms| ms.parse().ok()).map_or(Duration::MAX, Duration::from_millis);
    let last = || kept.as_deref().and_then(json_at::<onevcs::ReviewRead>);
    let answer = match told.recv_timeout(wait.saturating_sub(began.elapsed()).min(Duration::from_secs(3_600))) {
        Ok(answer) => answer,
        Err(_) => match last() {
            Some(read) => return Ok(read),
            None => told.recv().unwrap_or_else(|_| Err("the read ended without an answer".into())),
        },
    };
    if let (Some(kept), Ok(read)) = (&kept, &answer) {
        put(kept, read);
    }
    answer
}

/// The records of a run's journal that decide what `results` prints, from one read of it.
pub(crate) fn decisive(paths: &RunPaths) -> Vec<crate::event::Envelope> {
    crate::journal_selected::decisive_records(&paths.journal())
}

pub(crate) fn summaries(runs: &[RunPaths]) -> Vec<crate::Result<RunSummary>> {
    shared(runs, 4, RunSummary::of)
}
