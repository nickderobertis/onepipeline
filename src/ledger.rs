//! The run ledger: where a run's durable state lives, and who may write it.
//!
//! One directory per run under the runs root. The launch record says who owns
//! the run and how to relaunch it; the ownership lock is what makes the driving
//! process a single writer; the journal beside them is the merged event store.
//!
//! Writes that a reader could catch half-finished are atomic — written to a
//! temporary beside the target and renamed over it — because every view here
//! reads a live run's directory while its driver is writing to it. An append
//! cannot be written that way, since the file is everything already recorded, so
//! it holds the file's exclusive lock instead: it heals a fragment a dead writer
//! left before it writes, reports what that cost, and takes its own bytes back
//! off the file when the write fails.
//!
//! # How a record here is read, and what that costs
//!
//! **A field this build does not know is ignored, not refused.** These records
//! are this crate's own — written by some build of it and read back by another,
//! never by a person — so the reader that meets an unfamiliar key is meeting a
//! build that is not this one, which is a fact about versions and not a typo to
//! catch. Refusing it takes away the *whole* record over one key, and a run root
//! whose launch record cannot be read is a run that vanishes from the view an
//! operator opens to see what is running on their host. Read permissively,
//! adding a field can never break a reader again — no per-version migration, no
//! compatibility shim.
//!
//! This is the opposite rule from the one that governs a **plan**, an
//! **executor-rules file**, a **launch config**, or a **reply envelope**. Those
//! are external input — a document somebody wrote — where an unknown key is a
//! typo and dropping it silently is how an operator finds out their setting did
//! nothing. Those types keep `deny_unknown_fields`, and the [`Filters`] block
//! nested in [`LaunchRecord`] is one of them: it is the same type an operator
//! writes in a launch config, so it stays closed, and a key added inside that
//! block is not covered by the paragraph above.
//!
//! **A record this build genuinely cannot read is still reported.** Permissive
//! is not silent: a document that is not JSON, one torn mid-write, or one
//! missing a field this build requires still comes back as an error naming the
//! file and the reason, and [`Survey::of`](crate::views::Survey::of) puts it on
//! the reader's `run root(s) skipped` list. The distinction is the journal's
//! own: unreadable is reported, unfamiliar is ignored, and neither is ever
//! dropped on the floor.
//!
//! **So retire a field or a variant, never delete one.** Permissive parsing
//! fixes the additive half only: a record naming something whose *meaning* this
//! build removed is one it cannot act on however leniently it parses, and that
//! loss is accepted rather than engineered around. What stops it is keeping a
//! retired field or variant recognised and **inert**: leave it declared, stop
//! writing it, `#[serde(default, skip_serializing_if = …)]` so it is omitted
//! from anything written now, and say in its doc comment that it is retired.
//! A build that reads it then goes on reading every record already on disk.

// llmlint: ignore-file[invalid_states_unrepresentable] a run id, a host name, and a
// timestamp are `String`s in these records because each one is a *serialized* field: the
// launch record and the lock are JSON a human reads and another process parses, and every
// reader — including one written against an older build — has to accept what is there
// rather than what this build would mint. `docs/contract.md` names no `RunId`, so a
// newtype would also be a public vocabulary the contract did not ask for. What is
// enforced instead is the thing that matters: `owned_by` is the one place ownership is
// decided, and `unknown` is never anybody's.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fs;
use std::io;
use std::num::{NonZeroU32, NonZeroU64};
use std::path::{Path, PathBuf};

use crate::error::{Error, Result};
use crate::filter::Filters;
use crate::sys;

// Every byte of a run's ledger this process reads is counted through the two
// functions below, and the counter they reach is `crate::loopstats`'s rather than
// a second one kept here.
//
// Accounting rather than a promise. What it is *for* is holding a bounded read
// bounded: a run's summary served from its own document reads that document and
// stats the journal, while one that has to be folded reads the entire store — and
// the difference between those two is the whole reason the document exists. That
// is a property to be **measured** rather than inferred from a clock, and this is
// what measures it.
//
// One account rather than two, because a driver launched to report what its loop
// cost writes that same number out as `store_bytes`. Two counters here would not
// fail by disagreeing — nobody compares them — but by a reader being added to one
// and not the other, leaving the number the checks hold and the number the host is
// told describing different sets of reads.

/// What this thread's share of that counter stands at.
///
/// Read by the tests that hold the bounded read bounded, and by nothing else —
/// a number this crate acted on would be a second account of a run's cost, and
/// there is no second account here to keep true. Per thread rather than per
/// process for the reason [`crate::loopstats::store_bytes`] gives: a check
/// measuring a delta wants the reads it performed, not the ones a test beside it
/// performed at the same time.
#[cfg(test)]
pub(crate) fn bytes_read() -> u64 {
    crate::loopstats::store_bytes()
}

/// Count what a read just cost.
fn counted<T>(bytes: usize, read: T) -> T {
    crate::loopstats::store_read(bytes as u64);
    // And, where a view is deciding one node's landing while this happens, the
    // same read again under that node's name: a store read that is per-node
    // work is exactly what the render bound forbids, and only the scope it
    // happened inside can tell the two apart.
    crate::rendercost::store_read(bytes as u64);
    read
}

/// The environment variable that moves the runs root.
pub const RUNS_DIR_ENV: &str = "ONEPIPELINE_RUNS_DIR";

/// The runs root when the environment names none.
pub const DEFAULT_RUNS_DIR: &str = "runs";

/// The runs root this process reads and writes.
pub fn runs_root() -> PathBuf {
    std::env::var_os(RUNS_DIR_ENV)
        .map(PathBuf::from)
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| PathBuf::from(DEFAULT_RUNS_DIR))
}

/// Where one run's durable state lives.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunPaths {
    /// The run id, as every command and view names it.
    pub run: String,
    /// The run's own directory.
    pub dir: PathBuf,
}

/// The longest run id the engine can mint, in characters.
///
/// A run id is one directory name under the runs root, and no filesystem this ships on
/// (`NAME_MAX` on Linux and macOS, a path component on Windows) holds a name longer than 255,
/// so a longer id never becomes a run. A label value may be as long, so a run launched for
/// another can carry `parent=<that run's id>` whatever its length.
pub(crate) const MAX_RUN_ID_CHARS: usize = 255;

/// Whether a run id names one directory under the runs root and nothing else.
///
/// A run id is external input on every verb that takes one, and — since
/// cross-DAG references carry one — inside plan files too. It is joined onto the
/// runs root, so a separator, a `..`, or an absolute path would read and write
/// *outside* the ledger this process was pointed at: `onepipeline status
/// ../../elsewhere` would render another root's run, and a plan naming
/// `run:../../elsewhere#node` would resolve its schedule against one.
///
/// One segment, and nothing that navigates. `mint_run_id` already produces only
/// this alphabet; this is the boundary for the ids that arrive from outside.
pub fn is_valid_run_id(run: &str) -> bool {
    !run.is_empty()
        && run != "."
        && run != ".."
        && !run.contains('/')
        && !run.contains('\\')
        && !Path::new(run).is_absolute()
        && Path::new(run).components().count() == 1
}

/// One producer-supplied name, as a single path segment.
///
/// Everything outside `[A-Za-z0-9._-]` becomes a `-`, and a name that is empty
/// or navigates gets one of its own: a segment built from a stranger's string
/// has to be a *name*, never a path, and `..` is the shortest path there is.
fn path_segment(name: &str) -> String {
    let mapped: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.' {
                c
            } else {
                '-'
            }
        })
        .collect();
    if mapped.is_empty() || mapped.chars().all(|c| c == '.') {
        return "unnamed".to_string();
    }
    mapped
}

impl RunPaths {
    /// The paths for `run` under the process's runs root.
    pub fn new(run: &str) -> Self {
        Self::under(&runs_root(), run)
    }

    /// The paths for `run` under an explicit root.
    pub fn under(root: &Path, run: &str) -> Self {
        Self {
            run: run.to_string(),
            dir: root.join(run),
        }
    }

    /// Whether this run has a directory at all.
    pub fn exists(&self) -> bool {
        self.dir.is_dir()
    }

    /// Create the run's directory and the two subdirectories a run always has.
    ///
    /// The dispatch registry among them, and empty is the answer it is created to
    /// be able to give: a reader that meets no registry at all cannot tell a run
    /// with nothing running from one whose record of what it is running has gone,
    /// and refuses. So a run has one from the moment it exists, and its absence
    /// afterwards means something took it away.
    pub fn create(&self) -> Result<()> {
        for dir in [self.channel_dir(), self.dispatches()] {
            fs::create_dir_all(&dir).map_err(|e| Error::Ledger {
                path: dir,
                source: e,
            })?;
        }
        Ok(())
    }

    /// The merged three-stream event store.
    pub fn journal(&self) -> PathBuf {
        self.dir.join("events.jsonl")
    }

    /// The launch record: who owns the run, and what to relaunch it with.
    pub fn launch(&self) -> PathBuf {
        self.dir.join("launch.json")
    }

    /// The plan the run was launched with.
    pub fn plan(&self) -> PathBuf {
        self.dir.join("plan.json")
    }

    /// The run's summary document: the row a bounded listing reads instead of
    /// this run's whole journal.
    ///
    /// Beside [`plan`](Self::plan) and the run's result, and for the same
    /// reason: it is a derived record of the run, kept where the run's own state
    /// is kept, so a run thrown away takes it with it. See
    /// [`summary::RunSummary`](crate::summary::RunSummary).
    pub fn summary(&self) -> PathBuf {
        self.dir.join("summary.json")
    }

    /// What the run is for and the repositories it works in, beside
    /// [`summary`](Self::summary) and written by whoever writes that. See
    /// [`aim::Aim`](crate::aim::Aim).
    pub(crate) fn aim(&self) -> PathBuf {
        self.dir.join("aim.json")
    }

    /// The last review comments this host knows of the run's open change requests. See
    /// [`review_known::Known`](crate::review_known::Known).
    pub(crate) fn review_comments(&self) -> PathBuf {
        self.dir.join("review-comments.json")
    }

    /// The marker a driver keeps while its pool-maintenance sweep is running.
    ///
    /// Written when the sweep's thread starts and taken back when it is joined,
    /// so `status` — another process — can say a maintenance is in progress
    /// without the driver having to be asked. A derived record of the run's
    /// own, kept where its state is kept, for the checkpoint's reason.
    pub(crate) fn maintenance(&self) -> PathBuf {
        self.dir.join("maintenance.json")
    }

    /// The run's fold checkpoint: what a reader resumes a fold from instead of
    /// replaying this run's whole journal.
    ///
    /// Beside [`summary`](Self::summary) and for the same reason: it is a derived
    /// record of the run, kept where the run's own state is kept, so a run thrown
    /// away takes it with it. See [`checkpoint`](crate::checkpoint).
    ///
    /// Crate-visible, unlike its neighbours here: `docs/contract.md` names six
    /// members of this type and says nothing else on it is contracted, and this
    /// document is read and written by one private module — so publishing the
    /// path would be a promise nobody asked for about a cache.
    pub(crate) fn checkpoint(&self) -> PathBuf {
        self.dir.join("checkpoint.json")
    }

    /// The run's **member liveness**: each in-flight dispatch member's latest
    /// heartbeat, overwritten in place rather than journalled. See
    /// [`crate::heartbeat`].
    pub(crate) fn liveness(&self) -> PathBuf {
        self.dir.join("liveness.json")
    }

    /// The directory holding one record per live **watch** of this run.
    ///
    /// A directory of small records rather than one document, for the reason
    /// [`dispatches`](Self::dispatches) is one: any number of watches may sit on
    /// one run at once and they start and end independently, so a single file
    /// would be read, edited, and rewritten by several of them and a lost update
    /// there is a watch nothing can find.
    ///
    /// Crate-visible, like [`checkpoint`](Self::checkpoint) and unlike its
    /// neighbours here: `docs/contract.md` names six members of this type, and a
    /// reader of these records reaches them through
    /// [`views::Watchers::of`](crate::views::Watchers::of) rather than by
    /// composing a path — so publishing the directory would be a second promise
    /// about the same documents.
    pub(crate) fn watchers(&self) -> PathBuf {
        self.dir.join("watchers")
    }

    /// One watch's record, named by the process holding it and a value unique to
    /// that watch.
    ///
    /// Both halves are load-bearing. The pid alone is not a name: several watches
    /// of one run may run in one process, and two of them would write one entry
    /// with the first to end taking the survivor's record away. And a pid the
    /// kernel has handed round again is not its predecessor, so a name that were
    /// only a pid would let a new watch land on an old record — which is why
    /// staleness is decided by a record's *content* and never by its name.
    pub(crate) fn watcher(&self, pid: u32, nonce: &str) -> PathBuf {
        self.watchers().join(format!("{pid}-{nonce}.json"))
    }

    /// The directory each live watch's **terms** are recorded in, one document
    /// per lease under the lease's own file name.
    ///
    /// Beside `watchers/` rather than inside it, because a build before the terms
    /// record reads every file in that directory closed as a lease, and a second
    /// shape there would read to it as a record it cannot parse. Private for the
    /// reason [`watchers`](Self::watchers) is.
    pub(crate) fn watch_terms(&self) -> PathBuf {
        self.dir.join("watch-terms")
    }

    /// The directory the launching session's acknowledgements of this run are
    /// kept in, one document each.
    pub(crate) fn acknowledgements(&self) -> PathBuf {
        self.dir.join("acknowledgements")
    }

    /// The single-writer ownership lock the engine verbs hold.
    pub fn lock(&self) -> PathBuf {
        self.dir.join("owner.lock")
    }

    /// Where a **detached** driver's own output goes.
    ///
    /// A file rather than a pipe, because the process that would read the pipe
    /// is the launcher, and `--detach` means the launcher is about to exit. A
    /// driver holding the write end of a pipe nobody holds the read end of dies
    /// on its first line of output — and it dies mid-run, leaving a run whose
    /// graph never settles and whose driver is gone.
    pub fn driver_log(&self) -> PathBuf {
        self.dir.join("driver.log")
    }

    /// The channel's transport state.
    pub fn channel_dir(&self) -> PathBuf {
        self.dir.join("channel")
    }

    /// Where this run keeps its own copy of the evidence its dispatches left.
    ///
    /// Run-**owned**: a sibling's report lives in that library's scratch, which
    /// is a directory this crate neither chooses nor can attest, and a reader
    /// that opened whatever a journal line pointed at would be an
    /// arbitrary-file reader driven by whatever wrote to the journal. So the
    /// evidence is copied here as it is ingested, and every reader afterwards
    /// opens only what is under this directory.
    pub fn reports_dir(&self) -> PathBuf {
        self.dir.join("reports")
    }

    /// This run's copy of one relayed settlement's report.
    ///
    /// Named from the producing stream and its sequence number, which identify
    /// the settlement and nothing else — so a reader derives the name rather
    /// than following a path, and both sides agree without either trusting one.
    /// The stream is written as a single sanitised segment: it is a producer's
    /// string, and joining one raw is how a name becomes a path.
    pub fn report_for(&self, stream: &str, seq: u64) -> PathBuf {
        self.reports_dir()
            .join(format!("{}-{seq}.json", path_segment(stream)))
    }

    /// A file within the channel's transport state.
    pub fn channel(&self, name: &str) -> PathBuf {
        self.channel_dir().join(name)
    }

    /// The run's recorded result, rewritten whenever a driver closes out.
    ///
    /// One document, at the run's own root: the frontier is continuous, so what
    /// the ledger records is where the whole graph has got to.
    pub fn result(&self) -> PathBuf {
        self.dir.join("result.json")
    }

    /// The dispatch ownership registry: one record per process this run has
    /// work running in.
    ///
    /// A directory of small records rather than one document, because its
    /// writers are the run's dispatch threads and they start and finish
    /// independently: a single file would be read, edited, and rewritten by
    /// several of them at once, and a lost update there is a live dispatch no
    /// later stop can find.
    pub fn dispatches(&self) -> PathBuf {
        self.dir.join("dispatches")
    }

    /// One dispatch's record, named by the process it runs in and the claim that
    /// wrote it.
    ///
    /// Named from a pid because a pid is always a safe file name and a node id is
    /// not: an id is plan text, required to be non-empty and unique and nothing
    /// else, so joining one raw is how a name becomes a path — and sanitising it
    /// would map two distinct nodes onto one record.
    ///
    /// A pid alone is **not** an identity, which is the other half. A run's
    /// dispatches can share one process: that is what the library backend is —
    /// several nodes running concurrently inside the driver — so two live
    /// dispatches would write one entry, the second would overwrite the first,
    /// and the first to end would take the survivor's registration with it,
    /// leaving a live dispatch nothing could find. `claim` is what tells them
    /// apart, and it is unique for the life of the process that mints it.
    pub fn dispatch(&self, pid: u32, claim: u64) -> PathBuf {
        self.dispatches().join(format!("{pid}-{claim}.json"))
    }

    /// Every process a teardown of this run signalled and then saw end. See
    /// [`ended_by_teardown`].
    pub(crate) fn ended(&self) -> PathBuf {
        self.dir.join("ended.jsonl")
    }
}

/// A run root this build refused, and the reason it gave.
///
/// A rejection, never an absence. A reader who is told nothing is there acts on
/// "nothing is running"; a reader who is told which directory was refused and
/// why can fix it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Skipped {
    /// The directory that was refused.
    pub path: PathBuf,
    /// Why, in the words the reader needs to act on it.
    pub reason: String,
}

/// Every run a root records, and every run root under it that records none.
///
/// The two halves are returned together because dropping the second is what
/// made an unreadable root indistinguishable from an empty one: a host with
/// thirty run roots on it rendered as a host with nothing running.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct RunIndex {
    /// The runs the root records, in id order.
    pub runs: Vec<RunPaths>,
    /// The run roots it refused, in path order.
    pub skipped: Vec<Skipped>,
}

/// Every run the root records, in id order, and every run root it refused.
///
/// A directory under the runs root is a *claim* to be a run, and one this build
/// cannot read is a claim it is rejecting — so it comes back named. A plain file
/// beside the runs is not such a claim and is passed over silently: nothing ever
/// said it was a run.
pub fn all_runs(root: &Path) -> RunIndex {
    let mut index = RunIndex::default();
    // llmlint: ignore-block[changed_behavior_has_e2e] a runs root that exists and will not
    // open, and an entry the filesystem lists and then refuses to describe, are host
    // conditions no portable journey can set. The arm a user reaches — a run root with no
    // launch record — is driven in `tests/e2e/views.rs`.
    let entries = match fs::read_dir(root) {
        Ok(entries) => entries,
        // A root nobody has written to yet holds nothing to reject, which is the
        // one reading of an empty view that is honest. Anything else is a root
        // this process was pointed at and could not read, and reporting that as
        // "no runs recorded" is the lie this whole index exists to stop.
        Err(error) if error.kind() == io::ErrorKind::NotFound => return index,
        Err(error) => {
            index.skipped.push(Skipped {
                path: root.to_path_buf(),
                reason: format!("the runs root cannot be read: {error}"),
            });
            return index;
        }
    };
    for entry in entries {
        let entry = match entry {
            Ok(entry) => entry,
            Err(error) => {
                index.skipped.push(Skipped {
                    path: root.to_path_buf(),
                    reason: format!("an entry under the runs root cannot be read: {error}"),
                });
                continue;
            }
        };
        let path = entry.path();
        // Asked for, rather than tested with `is_dir`: that helper answers
        // `false` both for "not a directory" and for "this host would not say",
        // and reading the second as the first is the collapse this whole index
        // exists to undo — the entry would be dropped as though it had never
        // claimed to be a run.
        let about = match fs::metadata(&path) {
            Ok(about) => about,
            // Gone between the listing and the look. A run swept while this scan
            // was running is not a root to make any claim about.
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => {
                index.skipped.push(Skipped {
                    path,
                    reason: format!("this host will not describe it: {error}"),
                });
                continue;
            }
        };
        // llmlint: ignore-end[changed_behavior_has_e2e]
        if !about.is_dir() {
            continue;
        }
        // llmlint: ignore-block[changed_behavior_has_e2e] a directory name that is not text
        // is not portably creatable — Windows refuses one outright — and no run id this
        // crate mints is one. What lands here is a directory an operator left beside the
        // runs, which this arm names rather than drops.
        let Ok(name) = entry.file_name().into_string() else {
            index.skipped.push(Skipped {
                path,
                reason: "its name is not text this host can read, so no run id names it".into(),
            });
            continue;
        };
        // llmlint: ignore-end[changed_behavior_has_e2e]
        // The flows a runs root holds sit in one directory of their own beside
        // the runs, and it is no claim to be a run.
        if name == crate::flow::FLOWS_DIR {
            continue;
        }
        // Nor is the host's human-item store, which sits beside the runs it
        // reads rather than being one of them.
        if Some(name.as_str()) == crate::human_items::JOURNAL_PATH.split('/').next() {
            continue;
        }
        let paths = RunPaths::under(root, &name);
        let launch = paths.launch();
        let named = launch
            .file_name()
            .map_or_else(|| "launch record".into(), |name| name.to_string_lossy());
        // Every answer kept apart, for the same reason as above: absent, present
        // as something that is not a record, and unreadable are three different
        // things to tell a reader, and `is_file` says `false` to all three.
        let refused = match fs::metadata(&launch) {
            Ok(about) if about.is_file() => None,
            Ok(_) => Some(format!(
                "its {named} is not a file, so it records no launch"
            )),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Some(format!(
                "no {named}: a run root records the launch that owns it"
            )),
            // llmlint: ignore-block[changed_behavior_has_e2e] a launch record this host
            // lists and will not describe is a host condition no portable journey can set.
            // The two answers a user reaches are both driven in `tests/e2e/views.rs`.
            Err(error) => Some(format!("its {named} cannot be read: {error}")),
            // llmlint: ignore-end[changed_behavior_has_e2e]
        };
        if let Some(reason) = refused {
            index.skipped.push(Skipped {
                path: paths.dir,
                reason,
            });
            continue;
        }
        index.runs.push(paths);
    }
    index.runs.sort_by(|a, b| a.run.cmp(&b.run));
    index.skipped.sort_by(|a, b| a.path.cmp(&b.path));
    index
}

/// Whether a path field carries nothing, for the records that omit it then.
fn is_unset(path: &Path) -> bool {
    path.as_os_str().is_empty()
}

/// What a launch record naming no launcher launched under.
///
/// The same word [`sys::launcher`] answers when this host's environment says
/// nothing, so a record that predates the key and one written where nothing
/// could attribute the launch read alike — which is what they are.
fn unattributed_launcher() -> String {
    sys::UNKNOWN_LAUNCHER.to_string()
}

/// The `onemessagebus` configuration a launch record carries: the document as
/// the record holds it, and the configuration this build runs the channel under.
///
/// The document is the linked bus's `Config`, and a later bus can require a
/// field an earlier one did not have — `onemessagebus` 0.7 made every codec name
/// its `select` and its `frames`. A record written before that is still the
/// record of a run that happened, and every view, `results`, the run-end hooks
/// and `adopt` have to read it. So a codec field the linked bus **requires**
/// that the record does not carry is taken as **empty** — `""`, `{}`, `[]` by
/// the type that bus's own schema gives it — when the runtime configuration is
/// built, with no per-version migration: nothing this engine does with the
/// configuration reads a codec, since interpreting one is a host's `serve`.
/// A `serve` that resolves such a codec meets the empty field where the bus
/// checks it, and is refused naming it (`codecs.<name>.select is not a
/// dot-separated object path`, `codecs.<name>.frames is empty`).
///
/// What the record said is what it keeps saying: [`Serialize`] writes the
/// recorded document byte for byte, so a record `adopt` rewrites for its own
/// fields carries its bus configuration exactly as it was launched.
///
/// A run launched before `onemessagebus` 0.11 removed validators may have named
/// some under `validators:`. That key is left out of the runtime configuration,
/// as a missing codec field is filled in, so the run stays readable; what it
/// declared is remembered, because an offer those validators would have judged
/// cannot be judged by this engine and is refused (see
/// [`RecordedBusConfig::launched_with_validators`]).
#[derive(Debug, Clone, PartialEq)]
pub struct RecordedBusConfig {
    recorded: serde_json::Value,
    config: onemessagebus::Config,
    launched_with_validators: bool,
}

impl RecordedBusConfig {
    /// The configuration this build runs the channel under.
    #[must_use]
    pub fn config(&self) -> &onemessagebus::Config {
        &self.config
    }

    /// Whether the recorded document declares validators: a run launched under
    /// a bus that judged its offers with them, which this engine no longer runs.
    pub(crate) fn launched_with_validators(&self) -> bool {
        self.launched_with_validators
    }
}

impl From<onemessagebus::Config> for RecordedBusConfig {
    fn from(config: onemessagebus::Config) -> Self {
        let recorded = serde_json::to_value(&config)
            .unwrap_or_else(|_| unreachable!("a bus configuration serializes"));
        Self {
            recorded,
            config,
            launched_with_validators: false,
        }
    }
}

impl Serialize for RecordedBusConfig {
    fn serialize<S: serde::Serializer>(
        &self,
        serializer: S,
    ) -> std::result::Result<S::Ok, S::Error> {
        self.recorded.serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for RecordedBusConfig {
    fn deserialize<D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> std::result::Result<Self, D::Error> {
        let recorded = serde_json::Value::deserialize(deserializer)?;
        let mut completed = recorded.clone();
        // The key the bus before 0.11 judged offers by: kept in the record, left
        // out of the configuration this build runs, and remembered whenever it is
        // there. Every bus that had the key omitted it when it named nothing, so a
        // record carrying it was launched with validators, whatever it holds.
        let launched_with_validators = completed
            .as_object_mut()
            .and_then(|fields| fields.remove("validators"))
            .is_some();
        if let Some(codecs) = completed
            .get_mut("codecs")
            .and_then(serde_json::Value::as_object_mut)
        {
            for codec in codecs
                .values_mut()
                .filter_map(serde_json::Value::as_object_mut)
            {
                for (field, empty) in codec_required_empties() {
                    codec.entry(field.clone()).or_insert_with(|| empty.clone());
                }
            }
        }
        let config = serde_json::from_value(completed).map_err(serde::de::Error::custom)?;
        Ok(Self {
            recorded,
            config,
            launched_with_validators,
        })
    }
}

/// Every field the linked bus's codec configuration requires, with the empty
/// value of the type its JSON Schema gives it — read from that schema, so a field
/// a later bus requires is covered without this crate naming it.
fn codec_required_empties() -> &'static serde_json::Map<String, serde_json::Value> {
    static EMPTIES: std::sync::OnceLock<serde_json::Map<String, serde_json::Value>> =
        std::sync::OnceLock::new();
    EMPTIES.get_or_init(|| {
        let schema = schemars::schema_for!(onemessagebus::CodecConfig).to_value();
        let resolved = |property: &serde_json::Value| -> Option<serde_json::Value> {
            match property.get("$ref").and_then(serde_json::Value::as_str) {
                Some(reference) => schema.pointer(reference.trim_start_matches('#')).cloned(),
                None => Some(property.clone()),
            }
        };
        let empty_of = |kind: &str| match kind {
            "string" => Some(serde_json::Value::String(String::new())),
            "object" => Some(serde_json::Value::Object(serde_json::Map::new())),
            "array" => Some(serde_json::Value::Array(Vec::new())),
            _ => None,
        };
        schema
            .get("required")
            .and_then(serde_json::Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(serde_json::Value::as_str)
            .filter_map(|field| {
                let property = resolved(schema.pointer(&format!("/properties/{field}"))?)?;
                let empty = empty_of(property.get("type")?.as_str()?)?;
                Some((field.to_owned(), empty))
            })
            .collect()
    })
}

/// The `launch.json` version written where a label value is longer than the 64 characters
/// every release through 0.123.0 reads.
///
/// A record written before this version existed declares none, and reads as version 1: the
/// field is omitted wherever every label value fits that bound, so such a record is written
/// byte for byte as before. Where a value is longer the record says so with `2`. This build
/// reads both and refuses any other version at the read, naming the two it reads.
pub(crate) const LAUNCH_LONG_LABEL_SCHEMA_VERSION: u32 = 2;

/// The version a launch record carrying `labels` declares: none while every value fits the
/// 64-character rule, [`LAUNCH_LONG_LABEL_SCHEMA_VERSION`] where one does not.
pub(crate) fn launch_version_for(labels: &BTreeMap<String, String>) -> Option<u32> {
    crate::labels::outgrows_v1(labels.values().map(String::as_str))
        .then_some(LAUNCH_LONG_LABEL_SCHEMA_VERSION)
}

/// Read a launch record's declared version, refusing one this build does not read.
fn launch_version<'de, D: serde::Deserializer<'de>>(
    reader: D,
) -> std::result::Result<Option<u32>, D::Error> {
    match Option::<u32>::deserialize(reader)? {
        version @ (None | Some(1 | LAUNCH_LONG_LABEL_SCHEMA_VERSION)) => Ok(version),
        Some(found) => Err(serde::de::Error::custom(format!(
            "unsupported launch schema_version {found}: this build reads \
             {LAUNCH_LONG_LABEL_SCHEMA_VERSION} and 1"
        ))),
    }
}

/// What `start` recorded about a run, and what `adopt` replays it from.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LaunchRecord {
    /// The record's declared version: absent (version 1) on every record whose label values
    /// all fit 64 characters, and [`LAUNCH_LONG_LABEL_SCHEMA_VERSION`] where one is longer —
    /// see [`launch_version_for`]. Any other version is refused at the read.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "launch_version"
    )]
    pub schema_version: Option<u32>,
    /// The run id.
    pub run_id: String,
    /// The qualified onetaskgraph project id the run was launched with.
    ///
    /// The plan's **definition** lives in that store; what this run executes is
    /// the graph projected from its own journal, so this names where the plan
    /// came from and is never re-read to decide what the run is doing.
    ///
    /// Empty on a record written before the store was where a plan came from —
    /// one that named a plan file instead — and omitted when empty, like every
    /// other field added to this record after it shipped, so a run an earlier
    /// build launched is still a run this one can read, adopt, and report on.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub project: String,
    /// Opaque labels recorded at launch.
    #[serde(
        default,
        skip_serializing_if = "BTreeMap::is_empty",
        deserialize_with = "crate::labels::launch_labels"
    )]
    pub labels: BTreeMap<String, String>,
    /// Explicit qualified project group, or none.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::labels::launch_group"
    )]
    pub group: Option<String>,
    /// The project the launched one was copied from, or none: its recorded copy origin, or,
    /// where it records none, the one project of a private folder that links to it.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::labels::launch_group"
    )]
    pub project_origin: Option<String>,
    /// The run whose process started this one, and its node where one did, or none for a run
    /// started outside any run of this runs root. Read from `start`'s environment and kept by
    /// `adopt`. Omitted when absent, so every record written before it reads unchanged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub launched_by: Option<LaunchedBy>,
    /// The directory every member of this run works in.
    ///
    /// The launch directory, made absolute once — at `start`, by the process
    /// the operator ran — and replayed verbatim by `adopt`. It reaches
    /// `oneagentgraph` as the run's `dir`, which is the `--cwd` each harness is
    /// given, so a relative value would resolve against whichever process
    /// happened to spawn the graph rather than against the directory the
    /// operator launched from, and `start` and `adopt` would name two different
    /// places for one run.
    ///
    /// Empty only on a record written before this field existed; the launcher
    /// then falls back to its own working directory, which is what it did then.
    /// Omitted when empty, like every other field added to this record after
    /// it shipped, so a build that predates it still reads what it wrote.
    #[serde(default, skip_serializing_if = "is_unset")]
    pub dir: PathBuf,
    /// The dag-scope agent-graph config launched as this run's observer.
    ///
    /// Absent when the launch named none, which is the shipped default: no
    /// agent is required to execute a plan. Read it through
    /// [`observer_graph`](Self::observer_graph) rather than testing this field —
    /// the serialized shape omits an absent value, and the one place that turns
    /// "omitted" back into "there is none" is that accessor.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub graph: String,
    /// The `oneagentgraph` run this run's observer graph is, as that library
    /// minted it — **not** this run's id, which names something else entirely.
    ///
    /// Written after the launch that produced it, and rewritten by every
    /// `adopt`, because an adoption starts a fresh graph run with an id of its
    /// own. It is how a later `onepipeline next` — a different process, with no
    /// handle on the observer — addresses the run's check-in clocks. Empty when no
    /// observer graph was launched.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub graph_run: String,
    /// Every `oneagentgraph` run this run's observer graph has been, oldest
    /// first, ending with the one [`graph_run`](Self::graph_run) names.
    ///
    /// A different question from that field, and it becomes one the moment an
    /// observer is replaced: `graph_run` says what to address **now** — the
    /// clocks a later `next` restarts — while this says what has watched the
    /// run at all. A graph run that ended is still the producer of every
    /// envelope it wrote, and once `graph_run` has moved past it a reader
    /// meeting one of its records in the merged store has nothing else to tell
    /// this run's observer from one of its node dispatches.
    ///
    /// Written by [`watched_by`](Self::watched_by), which is the one writer of
    /// both fields, so the two cannot come apart. Omitted when empty, like every
    /// other field added to this record after it shipped, so a build that
    /// predates it still reads what it wrote.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub observer_runs: Vec<String>,
    /// Why nothing is starting this run's observer graph again, or empty while
    /// something still would.
    ///
    /// The driver's own statement, which is stronger evidence than any probe of
    /// the graph run beside it: a driver that has stopped restarting knows the
    /// run is not going to be watched again, where
    /// [`agentgraph::graph_run_ended`] can only report what this host can prove.
    /// So it is what a view reads first — see
    /// [`views`](crate::views) — and it is cleared by
    /// [`watched_by`](Self::watched_by), because whatever ended the last
    /// observer is not true of the one now watching.
    ///
    /// Empty on every record written before this field existed, which reads as
    /// the run those builds always had: one whose observer nothing was going to
    /// restart, and which said so by leaving this unset.
    ///
    /// [`agentgraph::graph_run_ended`]: crate::agentgraph::graph_run_ended
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub observer_ending: String,
    /// The default node-scope agent-graph config every dispatch launches.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub node_graph: String,
    /// The agent-graph config a lifecycle node's change request body is drafted
    /// by, when the launch named one.
    ///
    /// Absent when it named none, which is the shipped default: this crate ships
    /// the flag and not the document, so a launch that says nothing drafts
    /// nothing. Read it through [`pr_author_graph`](Self::pr_author_graph)
    /// rather than testing this field, for the reason [`graph`](Self::graph) is
    /// read through its own accessor. Omitted when empty, like every other field
    /// added to this record after it shipped, so a build that predates it still
    /// reads what it wrote.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub pr_author_graph: String,
    /// The agent-graph config a review comment's reply is drafted by, when the
    /// launch named one.
    ///
    /// Absent when it named none, which is the shipped default: every reply a
    /// rework owes then stays owed and surfaced, and a `decline` is refused. Read
    /// it through [`review_reply_graph`](Self::review_reply_graph). Omitted when
    /// empty, like every other field added to this record after it shipped, so a
    /// build that predates it still reads what it wrote.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub review_reply_graph: String,
    /// The command every op that introduces or changes a node's task is offered
    /// to before it is applied, when the launch named one.
    ///
    /// **Resolved once, at the launch**, out of the flag, the environment, and
    /// the launch config in that order — so an `adopt` replays the validator its
    /// launch resolved rather than re-reading an environment that has since
    /// moved. Absent when the launch named none, which is the shipped default
    /// and is exactly the behaviour every run had before this field existed.
    /// Read it through [`node_validator`](Self::node_validator) rather than
    /// testing this field, for the reason [`graph`](Self::graph) is read through
    /// its own accessor. Omitted when empty, like every other field added to
    /// this record after it shipped, so a build that predates it still reads
    /// what it wrote.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub node_validator: String,
    /// The command a whole reply envelope is reviewed by before any of its
    /// edits is committed, when the launch named one.
    ///
    /// **Resolved once, at the launch**, out of the flag, the environment, and
    /// the launch config in that order — so an `adopt`, and a `reply` typed in
    /// another shell, use the reviewer this run was launched under rather than
    /// whatever the reading process's own environment says. Absent when the
    /// launch named none, which is the shipped default and is exactly the
    /// behaviour every run had before this field existed. Read it through
    /// [`envelope_reviewer`](Self::envelope_reviewer) rather than testing this
    /// field, for the reason [`graph`](Self::graph) is read through its own
    /// accessor. Omitted when empty, like every other field added to this record
    /// after it shipped, so a build that predates it still reads what it wrote.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub envelope_reviewer: String,
    /// The command whose output fingerprints the bar this run's envelope
    /// reviewer judges against, when the launch named one.
    ///
    /// **Resolved once, at the launch**, out of the flag, the environment, and
    /// the launch config in that order. What it prints is read each time a pass
    /// is looked for rather than here, so a bar that moves between two envelopes
    /// of one run runs the reviewer again. Read it through
    /// [`envelope_reviewer_bar`](Self::envelope_reviewer_bar). Omitted when empty,
    /// like every other field added to this record after it shipped.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub envelope_reviewer_bar: String,
    /// The launcher, as the environment reported it.
    ///
    /// Defaulted to [`sys::UNKNOWN_LAUNCHER`] on a record that carries no such
    /// key, which is the answer a record carrying an *empty* one already gives:
    /// an unattributed launch. **Always written**, unlike every optional field
    /// above — this build knows its own launcher — so the default is a
    /// concession to what somebody else wrote rather than a shape this crate
    /// produces. Refusing it cost a whole view: a third of the run roots on one
    /// host had been written before this key existed, and every one of them read
    /// as `missing field \`launcher\`` on the view an operator opens to see what
    /// is running — 141 refusals burying the live verdict under them.
    #[serde(default = "unattributed_launcher")]
    pub launcher: String,
    /// The launching session. A view labels a foreign one by
    /// [`sys::session_digest`], never by this value.
    ///
    /// Defaulted to **empty** on a record that carries no such key, and empty is
    /// already the unattributed launch every view renders `[unknown]` — see
    /// [`owner_label`](Self::owner_label). So a record written before this key
    /// existed and one written where nothing could attribute the launch read
    /// alike, which is what they are: neither says who owns the run, and an
    /// unattributed run is nobody's. The default states nothing rather than
    /// naming a session, because a reader that took the *reading* process's
    /// session for the record's would hand a stranger's run every command
    /// ownership guards.
    #[serde(default)]
    pub session: String,
    /// The driver process, or `0` on a record that names none.
    ///
    /// Read through [`driver_pid`](Self::driver_pid) rather than tested here.
    /// A pid is one third of a claim — see [`started`](Self::started) — and a
    /// defaulted one has no stamp beside it by construction, so nothing that
    /// acts on a pid may act on this one. `0` is never a driver on any platform
    /// this builds for, which is what makes it the honest default: it is the
    /// value `start` itself writes in the moment before
    /// [`driven_by_this_process`](Self::driven_by_this_process) claims the run.
    #[serde(default)]
    pub pid: u32,
    /// The host that pid is meaningful on, or empty on a record that names none.
    ///
    /// Read through [`recorded_host`](Self::recorded_host), which is where empty
    /// becomes "this record does not say" again. A reader must not claim a host
    /// the record does not name: a pid means nothing across machines, so a
    /// nameless host resolves toward *not this one* and the pid beside it is
    /// left alone.
    #[serde(default)]
    pub host: String,
    /// That driver's own process start token, as [`sys::process_start_token`]
    /// read it when it claimed the run.
    ///
    /// The same proof, and for the same reason, as the ownership lock's and the
    /// registry's: the pid says *which* process and this says it is still that
    /// one. This record outlives every driver it names — a driver that died
    /// leaves its pid sitting here until something adopts the run — so by the
    /// time a `stop` reads it the host may have handed that pid to a stranger,
    /// and a teardown aimed at it would end work this run never started.
    ///
    /// Written only by [`driven_by_this_process`](Self::driven_by_this_process),
    /// which writes all three fields together: a pid recorded without the stamp
    /// beside it is a pid no later reader may act on.
    ///
    /// Empty when this host would not say, and on a record written before the
    /// field existed. Omitted when empty, like every other field added to this
    /// record after it shipped, so a build that predates it still reads what it
    /// wrote. Empty is **not** a match — see [`sys::StartToken::matches`].
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub started: String,
    /// When the run was launched, or empty on a record that does not say.
    ///
    /// Read through [`launched_at`](Self::launched_at), which serves the absence
    /// **absent**. Never an instant standing in for one: a launch nobody
    /// recorded is a different fact from a launch recorded at the epoch, and
    /// only the second is a measurement. A reader handed epoch zero here would
    /// report every record that predates this key as a run launched in 1970 and
    /// age it accordingly.
    #[serde(default)]
    pub started_at: String,
    /// The retired `--heartbeat-interval` an earlier engine recorded, or `0` on a
    /// record that names none, which every launch now is. Nothing reads it; it
    /// stays so a run already on disk reads and round-trips as it was written.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub heartbeat_interval: u64,
    /// The write-back's per-item budget, in seconds, or `0` on a record that
    /// names none.
    ///
    /// Resolved at launch out of the flag, the environment, and the launch
    /// config in that order. An `adopt --writeback-item-budget` replaces it;
    /// adoption otherwise keeps it and ignores the environment. Read through [`item_budget`](Self::item_budget), which is
    /// where `0` becomes "the record does not say" again: the shipped default,
    /// [`cli::DEFAULT_WRITEBACK_ITEM_BUDGET_SECONDS`] — and never a budget of
    /// zero, which is no budget at all. Defaulted so a record written before
    /// this field existed still reads, and resolves to that default.
    ///
    /// [`cli::DEFAULT_WRITEBACK_ITEM_BUDGET_SECONDS`]: crate::cli::DEFAULT_WRITEBACK_ITEM_BUDGET_SECONDS
    #[serde(default)]
    pub writeback_item_budget: u64,
    /// The command this run fires once when it ends with every node `done`, when
    /// the launch named one.
    ///
    /// **Resolved once, at the launch**, out of the flag and the launch config in
    /// that order, and replayed by every driver that adopts the run — `adopt`
    /// takes none of its own. Read it through
    /// [`success_hook`](Self::success_hook). Omitted when empty, like every other
    /// field added to this record after it shipped, so a record written by a
    /// build that predates it reads as naming no hook, and fires none.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub success_hook: String,
    /// The command this run fires once when it ends any other way, when the
    /// launch named one. Resolved, replayed and omitted exactly as
    /// [`success_hook`](Self::success_hook) is.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub failure_hook: String,
    /// How long a run-end hook is awaited, in seconds, or `0` on a record that
    /// names no hook.
    ///
    /// Retained only beside a hook, because it bounds nothing else: a launch
    /// naming no hook writes the record it always wrote. Read through
    /// [`hook_timeout`](Self::hook_timeout), which is where `0` becomes the
    /// shipped default and never a timeout that ends a hook before it begins.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub hook_timeout: u64,
    /// The command this run runs immediately before every node-scope dispatch,
    /// whose stdout adds environment to that one child launch, when the launch
    /// named one.
    ///
    /// **Resolved once, at the launch**, out of the flag and the launch config in
    /// that order, and replayed by every driver that adopts the run — `adopt`
    /// takes none of its own. Read it through
    /// [`dispatch_env_hook`](Self::dispatch_env_hook). Omitted when empty, like
    /// every other field added to this record after it shipped, so a record
    /// written by a build that predates it reads as naming no hook, and runs none.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub dispatch_env_hook: String,
    /// How long the dispatch-env hook is awaited, in seconds, or `0` on a record
    /// that names no such hook.
    ///
    /// Retained only beside the hook it bounds, as
    /// [`hook_timeout`](Self::hook_timeout) is. Read through
    /// [`dispatch_env_hook_timeout`](Self::dispatch_env_hook_timeout), which is
    /// where `0` becomes the shipped default and never a timeout that ends the
    /// hook before it begins.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub dispatch_env_hook_timeout: u64,
    /// Opaque overrides replayed on the dag-scope graph launch.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dag_sets: Vec<String>,
    /// Opaque overrides replayed on every node-scope graph launch.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub node_sets: Vec<String>,
    /// How many times a fresh driver has been attached by `adopt`.
    #[serde(default)]
    pub adoptions: u32,
    /// What this launch said about its run's events: the two source filters it
    /// passes through, and the read-time profiles it defines.
    ///
    /// Retained here rather than derived per command because both halves outlive
    /// the launching process: `adopt` replays the source filters onto the graphs
    /// it restarts, and every later `next` and `monitor` — different processes,
    /// with no handle on the launch — reads through the profiles this run was
    /// given. Omitted when empty, like every other field added to this record
    /// after it shipped, so a build that predates it still reads what it wrote.
    #[serde(default, skip_serializing_if = "Filters::is_empty")]
    pub filters: Filters,
    /// The `onemessagebus` configuration this run's channel is kept under, when
    /// the launch named one.
    ///
    /// The document as the launch read and checked it — its transport the local
    /// one with no directory of its own, its profile `planner-channel` — retained
    /// whole rather than as the path it was read from, so a `reply` typed in
    /// another shell, a later the host bus server, and every driver that adopts the
    /// run enforce the configuration the run was launched under rather than
    /// whatever that file says now. Omitted when absent, so a record written
    /// before this field existed reads as a run under the profile as declared.
    ///
    /// Read **best-effort** ([`RecordedBusConfig`]): a codec the record
    /// describes without a field the linked bus requires only since the record
    /// was written reads with that field empty, and the document is written back
    /// exactly as it was recorded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bus_config: Option<RecordedBusConfig>,
    /// The pool-maintenance schedule this run's idle driver sweeps on, when the
    /// launch named one.
    ///
    /// **Resolved once, at the launch**, out of the flag and the launch config in
    /// that order, and retained as the document the launch read and checked —
    /// as [`bus_config`](Self::bus_config) is — so every driver that adopts the
    /// run sweeps on the schedule the run was launched under rather than on
    /// whatever that file says now; `adopt` takes no flag of its own. Omitted
    /// when absent, so a record written before this field existed reads as a
    /// run naming no schedule, and sweeps nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub maintenance_config: Option<crate::maintenance::MaintenanceConfig>,
    /// The minijinja template the branch a lifecycle node's session cuts is named
    /// from, or empty on a record that names none.
    ///
    /// **Resolved once, at the launch**, out of the flag, the environment, the
    /// launch config and the shipped default in that order, and replayed by every
    /// driver that adopts the run — `adopt` takes none of its own — so a run's
    /// branches cannot come to say something else because a different shell
    /// adopted it. Empty is a launch that named none, whose branches are the ones
    /// `onevcs` derives; and it is what a record written before this field existed
    /// reads as, because that launch proposed no name either. Read it through
    /// [`branch_template`](Self::branch_template). Omitted when empty.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub branch_template: String,
    /// The host's template root this run was launched with, absolute, or empty
    /// on a record that names none.
    ///
    /// **Resolved once, at the launch**, out of the flag, the environment and
    /// the launch config in that order, and replayed by every driver that
    /// adopts the run — `adopt` takes none of its own. Empty is what a record
    /// written before this field existed reads as. Omitted when empty.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub template_root: String,
    /// Whether this run's plan was held, at its launch, to its agent nodes being
    /// the renderings their provenance records (contract C7).
    ///
    /// Resolved once, at the launch, as [`template_root`](Self::template_root)
    /// is, and replayed by `adopt`. `false` is what a record written before this
    /// field existed reads as. Omitted when `false`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub require_rendered: bool,
    /// The hook every node a live edit introduces or changes is offered to, when
    /// the launch named one.
    ///
    /// **Resolved once, at the launch**, out of `--plan-edit-hook` and the launch
    /// config's `plan_edit_hook` in that order, and replayed by every driver that
    /// adopts the run — `adopt` takes none of its own. Absent is what a record
    /// written before this field existed reads as, which is a run whose edits
    /// are offered to no hook. Omitted when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan_edit_hook: Option<crate::filter::PlanEditHook>,
    /// The run's oneharness pointer file — every harness run under every
    /// launch this run starts appends one line to it saying where its session
    /// went — absolute, as the engine names it to each launch.
    ///
    /// Written at the launch, and filled in by the first adoption of a record
    /// that predates the field, which reads as none: an older run recorded
    /// nothing about where its sessions are, and a reader is told so rather
    /// than handed a path nothing wrote to. The file itself is
    /// [`RunPaths::oneharness_sessions`], which is where this crate's own
    /// reader looks whatever the record says; this is the fact, retained for a
    /// reader that holds the record and not the paths. See [`crate::agents`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub oneharness_sessions: Option<PathBuf>,
    /// The flow this run was launched in, or empty for a run that belongs to
    /// none.
    ///
    /// Written by `start` alone, and only where `ONEPIPELINE_FLOW` named a live
    /// flow of the launching session under this runs root; everything else is a
    /// run of no flow. While that flow is live, a qualifying watch of it counts
    /// as watching this run — divergence entry 114 states the rule. Omitted when
    /// empty, like every other field added to this record after it shipped, so
    /// every record written before it reads unchanged.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub flow: String,
    /// The run's public id: what it is named by wherever the destination is not private —
    /// the run id itself where the linked `onevcs`'s public-output check passes it, and
    /// otherwise `run-` and twelve hex digits of its SHA-256.
    ///
    /// **Decided once, at the launch**, where the id is minted, and replayed by every driver
    /// that adopts the run. Empty on a record written before this field existed, which reads
    /// the same derivation over its id. Omitted when empty.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub public_id: String,
    /// Whether the plan's own name failed the same check at the launch, so a destination
    /// that is not private carries the [public id](Self::public_id) in its place. `false` is
    /// what a record written before this field existed reads as. Omitted when `false`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub name_withheld: bool,
    /// The nodes `start --redo` named, sorted: each dispatched again on the branch its
    /// stored `done` settlement records rather than continued. Kept so a reader of the run
    /// can say which launch redid them; an `adopt` resumes from the run's journal, where a
    /// redone node's new settlement already stands, so it dispatches none of them again.
    /// Omitted when empty, so every record written before it reads unchanged.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub redo: Vec<String>,
    /// Whether `start --keep-changed` (or the launch config's `keep_changed`) told this launch
    /// to continue every `done` node whose task changed since it settled rather than redo it.
    /// Omitted when `false`, so every record written before it reads unchanged.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub keep_changed: bool,
    /// The launch config's `writeback` block: what the settlement write-back shows a node that
    /// stopped for review as. Decided once, at the launch, and replayed by every driver that
    /// adopts the run, which reads no launch config. Omitted when empty, so every record
    /// written before it reads unchanged — as naming neither setting, which is `in-review`.
    #[serde(
        default,
        skip_serializing_if = "crate::filter::WritebackConfig::is_empty"
    )]
    pub writeback: crate::filter::WritebackConfig,
    /// Every node this launch redid although its store held it `done`, in plan order, with
    /// why: named by `--redo`, its task changed, or a done dependent of a redone node.
    /// Decided once, at the launch, and replayed by an adoption, which reads no store.
    /// Omitted when empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub redone: Vec<Redone>,
    /// The content digest of each node's task as this launch read it from its store, by node
    /// id — `sha256:` and 64 lowercase hex digits, the linked `onetaskgraph`'s own digest type: what each settlement this run records carries as its `task_digest`, so the next
    /// launch can tell a task changed since the node ran. Omitted when empty.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub task_digests: BTreeMap<String, onetaskgraph_core::Sha256Digest>,
    /// Every value of a node the plan authored that this launch resolved — a relative
    /// `agent_graph`, a node's or a step's, made absolute against the launch directory — by
    /// node id and then by the JSON pointer into the node's plan form: what the write-back
    /// puts back on the node's task wherever the run still holds the resolved value, so a
    /// launch never changes the task's content digest by projecting a path of one checkout.
    /// Omitted when empty.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub authored: Authored,
    /// Each node's dependencies as its last `done` settlement before this run consumed them,
    /// as the launch read them off the node's stored settlement's `inputs`: by node id, then
    /// by each dependency's lineage root, the run that dependency's settlement named then, or
    /// `null` for one that named none. A node absent here never settled `done`, or settled it
    /// before settlements recorded their inputs. What `status --json` reads each node's changed
    /// dependencies against, and what a settlement this run writes short of `done` carries
    /// forward. Decided once, at the launch. Omitted when empty.
    // llmlint: ignore[invalid_states_unrepresentable] node ids and run ids, the plain `String`s every field of this record carries them as; the store boundary held each run id to `is_valid_run_id` before the launch recorded it.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub inputs: BTreeMap<String, BTreeMap<String, Option<String>>>,
    /// The digest of each node's stored body an earlier run's live edit wrote, by node id, as
    /// this launch read it: what the write-back keeps under `onepipeline.body_digest` while the
    /// node still says that body. Omitted when empty.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub engine_bodies: BTreeMap<String, onetaskgraph_core::Sha256Digest>,
    /// Every unchanged review draft stacked on a draft this launch reworks in place, in plan
    /// order: continued `done` and restacked onto that draft's new head once it publishes,
    /// rather than redone. Decided once, at the launch. Omitted when empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub restacked: Vec<Restacked>,
    /// Every task the plan withdrew whose change request this launch closed, or whose change
    /// landed, in the order the store answered them. Omitted when empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub withdrawn: Vec<WithdrawnNode>,
    /// Every task put back in the plan after its draft was closed as withdrawn, in plan order:
    /// run as new work, its closed change request left closed. Omitted when empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub restored: Vec<Restored>,
    /// The launch config's `resume_compact_above_tokens`: the context size above which a redone
    /// draft's continued worker conversation is compacted before its first turn. Omitted when
    /// unset, which compacts nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resume_compact_above_tokens: Option<std::num::NonZeroU64>,
    /// How each node redone because its task changed carries on the work it already published,
    /// by node id: a review draft reworked in place, or a follow-on change. Decided once, at the
    /// launch, and replayed by an adoption, which reads no store. Omitted when empty.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub carried: BTreeMap<String, Carried>,
}

/// The run, and the node of it where one did, whose process started another run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LaunchedBy {
    /// The run whose process ran `start`.
    pub run_id: String,
    /// The node whose command or dispatch ran `start`; absent when no node did, as under a
    /// run-end hook.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node_id: Option<String>,
}

/// One unchanged review draft a launch restacks onto a draft it reworks in place.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Restacked {
    /// The restacked node.
    pub node: String,
    /// The redone node it is restacked onto, directly or through another restacked draft.
    pub of: String,
}

/// One withdrawn task a launch closed the change request of, or left alone because its change
/// landed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WithdrawnNode {
    /// The withdrawn task's node id.
    pub node: String,
    /// The change request its settlement records; absent only for a change that landed with
    /// none recorded, which names its landing commit instead.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub change_url: Option<String>,
    /// The commit a landed change reached its base at, where its record names one: beside the
    /// change request where both are recorded, and in its place where none is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub landing_commit: Option<String>,
    /// What the launch found to do with it.
    pub closed: WithdrawnClose,
    /// What deleting its head branch found to do; absent for a change that landed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<BranchRemoved>,
}

/// What a launch did with a withdrawn node's change request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum WithdrawnClose {
    /// It was open, and the launch closed it.
    Closed,
    /// It was closed already.
    AlreadyClosed,
    /// Its change landed, so nothing was closed.
    Landed,
}

/// What deleting a withdrawn node's head branch found to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum BranchRemoved {
    /// It was deleted from the origin and from everywhere this host held it.
    Deleted,
    /// Nothing held it any more.
    AlreadyGone,
}

/// One task a launch runs as new work because it was put back after its draft was closed as
/// withdrawn.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Restored {
    /// The restored node.
    pub node: String,
    /// The change request its withdrawal closed, which stays closed.
    pub withdrawn_change_url: String,
}

/// Each node's resolved values, as [`LaunchRecord::authored`] keeps them.
pub type Authored = BTreeMap<String, BTreeMap<String, AuthoredValue>>;

/// One value a plan authored that its launch resolved.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AuthoredValue {
    /// The value as the plan authored it.
    pub authored: String,
    /// The value the launch resolved it to, which the run's plan carries.
    pub resolved: String,
}

/// One node a launch redid although its store held it `done`, and why.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Redone {
    /// The node.
    pub node: String,
    /// Why it was redone.
    #[serde(flatten)]
    pub reason: RedoReason,
    /// Whether it is redone as a follow-on change: its task changed after its change landed,
    /// so it cuts a fresh branch from a base carrying the landed work and opens a new change
    /// request. Omitted when `false`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub follow_on: bool,
}

/// What a node redone because its task changed carries on: the `## Task change` section its
/// dispatch's task ends with, and — for a draft reworked in place — the change request it
/// republishes onto and the earlier dispatch it continues.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Carried {
    /// The section, up to the branch's net diff, which the dispatch appends once its session
    /// can read it: see `edits::task_change_section`.
    pub task_change: String,
    /// Which of the two carries this is.
    pub on: CarriedOn,
}

/// What a node redone because its task changed carries on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub enum CarriedOn {
    /// An unlanded review draft, reworked in place on its branch.
    InPlace {
        /// The open change request it republishes onto, its title held against its net diff
        /// as a rework's is.
        change_url: String,
        /// Whether its worker continues the earlier dispatch's conversation, and which.
        conversation: Conversation,
    },
    /// A landed change, carried on as a follow-on change on a fresh branch and a new change
    /// request.
    FollowOn,
}

/// Whether a draft reworked in place continues its earlier worker conversation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub enum Conversation {
    /// The earlier dispatch whose directory it reopens and whose conversation it continues.
    Resumes(Resumes),
    /// Why it starts a new one: the settling run's record names no dispatch to continue.
    Fresh(String),
}

/// The earlier dispatch a redone draft continues: the `onevcs` session its worker worked in and
/// the `oneagentgraph` run that worker's conversation is in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Resumes {
    /// The session token its `session-opened` recorded.
    pub session: String,
    /// The graph run its dispatch started.
    pub graph_run: String,
}

impl Carried {
    /// Whether this carries on a draft reworked in place, rather than a landed change.
    pub fn in_place(&self) -> bool {
        matches!(self.on, CarriedOn::InPlace { .. })
    }

    /// The change request a draft reworked in place republishes onto.
    pub fn change_url(&self) -> Option<&str> {
        match &self.on {
            CarriedOn::InPlace { change_url, .. } => Some(change_url),
            CarriedOn::FollowOn => None,
        }
    }

    /// The earlier dispatch a draft reworked in place continues, where it continues one.
    pub fn resumes(&self) -> Option<&Resumes> {
        match &self.on {
            CarriedOn::InPlace {
                conversation: Conversation::Resumes(resumes),
                ..
            } => Some(resumes),
            _ => None,
        }
    }
}

/// Why a launch redid a node its store held `done`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "reason", rename_all = "kebab-case")]
pub enum RedoReason {
    /// `start --redo` named it.
    Named,
    /// Its task's content digest is not the `task_digest` its settlement records.
    Changed,
    /// It depends, directly or not, on a node the launch redid, which `of` names.
    Dependent {
        /// The redone node it was redone with: one `--redo` named or one that changed.
        of: String,
    },
}

impl LaunchRecord {
    /// What node `node`, redone because its task changed, carries on, where this launch redid
    /// it so.
    pub(crate) fn carried(&self, node: &str) -> Option<&Carried> {
        self.carried.get(node)
    }

    /// Record that **this** process is now the run's driver.
    ///
    /// The one writer of the three fields that name a driver, because they are
    /// one fact and a record carrying two of them is a pid nothing can act on:
    /// a `stop` reading a pid with no stamp beside it cannot tell the driver it
    /// was written for from whatever the host has since given that pid to. Every
    /// path that claims a run — the launch, the driver a detached launch
    /// retains, and each adoption — goes through here.
    pub fn driven_by_this_process(&mut self) {
        self.pid = sys::pid();
        self.host = sys::hostname();
        self.started = sys::process_start_token(self.pid)
            .map(|token| token.recorded().to_string())
            .unwrap_or_default();
    }

    /// Record the observer graph run that is watching this run now.
    ///
    /// The one writer of [`graph_run`](Self::graph_run),
    /// [`observer_runs`](Self::observer_runs) and
    /// [`observer_ending`](Self::observer_ending), because they are one fact
    /// about one graph: what to address, what has watched, and whether anything
    /// still will. Every path that starts an observer — the launch, the driver a
    /// detached launch retains, each adoption, and each restart — goes through
    /// here, so a record naming a graph run that is not in its own history is a
    /// shape this crate cannot write.
    ///
    /// An empty id is a graph that started without announcing itself, which is
    /// the one case that leaves nothing to address: it moves the field, because
    /// the old address is not this observer's, and adds nothing to the history,
    /// because there is nothing to add.
    pub fn watched_by(&mut self, graph_run: String) {
        self.graph_run = graph_run;
        if !self.graph_run.is_empty() {
            self.observer_runs.push(self.graph_run.clone());
        }
        // Whatever stopped the observer before this one is not true of this one.
        self.observer_ending.clear();
    }

    /// The observer graph this run was launched with, when it was launched with
    /// one.
    ///
    /// The record is a serialized schema and an absent string field is written
    /// as no field at all, so the absence arrives back as an empty one. This is
    /// where that becomes an [`Option`] again, so no caller decides for itself
    /// what an empty graph reference means.
    pub fn observer_graph(&self) -> Option<&str> {
        (!self.graph.is_empty()).then_some(self.graph.as_str())
    }

    /// The graph this run drafts change request bodies with, when it was
    /// launched with one.
    ///
    /// The same reading [`observer_graph`](Self::observer_graph) has, for the
    /// same reason: an absent string field is written as no field at all, and
    /// this is the one place that absence becomes "there is none" again.
    pub fn pr_author_graph(&self) -> Option<&str> {
        (!self.pr_author_graph.is_empty()).then_some(self.pr_author_graph.as_str())
    }

    /// The reply drafter's graph this launch named, or `None` when it named none.
    pub fn review_reply_graph(&self) -> Option<&str> {
        (!self.review_reply_graph.is_empty()).then_some(self.review_reply_graph.as_str())
    }

    /// The node validator this run was launched with, when it was launched with
    /// one.
    ///
    /// The same reading [`observer_graph`](Self::observer_graph) has, and for
    /// the same reason: an absent string field is written as no field at all,
    /// and this is the one place that absence becomes "there is none" again.
    pub fn node_validator(&self) -> Option<&str> {
        (!self.node_validator.is_empty()).then_some(self.node_validator.as_str())
    }

    /// The envelope reviewer this run was launched with, when it was launched
    /// with one.
    ///
    /// The same reading [`observer_graph`](Self::observer_graph) has, and for
    /// the same reason: an absent string field is written as no field at all,
    /// and this is the one place that absence becomes "there is none" again.
    pub fn envelope_reviewer(&self) -> Option<&str> {
        (!self.envelope_reviewer.is_empty()).then_some(self.envelope_reviewer.as_str())
    }

    /// The bar this run's envelope reviewer judges against, when the launch
    /// named one — read as [`envelope_reviewer`](Self::envelope_reviewer) is.
    pub fn envelope_reviewer_bar(&self) -> Option<&str> {
        (!self.envelope_reviewer_bar.is_empty()).then_some(self.envelope_reviewer_bar.as_str())
    }

    /// Whether `session` is the session that launched this run.
    ///
    /// An unattributed launch is nobody's, including the reader's — a
    /// provenance-less run never displays as the caller's, and never accepts a
    /// command that ownership guards.
    pub fn owned_by(&self, session: &str) -> bool {
        owned_by(&self.session, session)
    }

    /// How a view names this run's owner.
    pub fn owner_label(&self, session: &str) -> String {
        owner_label(&self.launcher, &self.session, session)
    }

    /// The driver pid this record names, when it names one a reader may act on.
    ///
    /// `None` for the `0` a record carrying no pid defaults to, and a
    /// [`NonZeroU32`] so that no later reader can put it back: `0` is never a
    /// driver on any platform this builds for, so the one value that would be a
    /// nonsense pid is not a value this answer has. A pid is one third of a
    /// claim — which process, on which host, and the stamp saying it
    /// is still that process, all written together by
    /// [`driven_by_this_process`](Self::driven_by_this_process) — so a defaulted
    /// pid has no stamp beside it by construction and no reader may act on it:
    /// not the liveness readings, which would report a live run's driver dead on
    /// the strength of a pid nobody wrote, and not the stop path, which refuses
    /// an unstamped claim outright and would otherwise be aiming a teardown at
    /// whatever this host has given pid `0` a meaning of.
    pub fn driver_pid(&self) -> Option<NonZeroU32> {
        NonZeroU32::new(self.pid)
    }

    /// The stamp that proves the pid this record names, when it carries one.
    ///
    /// The third of the claim [`driver_pid`](Self::driver_pid) is one third of,
    /// served the way the other two are: an absent or unwritten stamp arrives
    /// back as an empty string, and this is the one place that becomes "there
    /// is none" again. What a reader does with `None` is its own affair — a
    /// stop leaves the pid alone, a liveness reading resolves toward live —
    /// but neither may read an empty stamp as agreeing with anything.
    pub fn driver_stamp(&self) -> Option<&str> {
        (!self.started.is_empty()).then_some(self.started.as_str())
    }

    /// The host this record names, when it names one.
    ///
    /// The same reading [`observer_graph`](Self::observer_graph) has: an absent
    /// string field arrives back as an empty one, and this is the one place that
    /// becomes "there is none" again. A reader must not claim a host the record
    /// does not name — the pid beside it would then be read as this machine's.
    pub fn recorded_host(&self) -> Option<&str> {
        (!self.host.is_empty()).then_some(self.host.as_str())
    }

    /// When the run was launched, when the record says.
    ///
    /// Reported **absent** rather than as an instant: a launch instant nobody
    /// recorded is a different fact from one recorded at the epoch, and only the
    /// second is a measurement. This is the one place that decision is made, so
    /// no caller invents a date for a record that carries none.
    pub fn launched_at(&self) -> Option<&str> {
        (!self.started_at.is_empty()).then_some(self.started_at.as_str())
    }

    /// The write-back's per-item budget this launch recorded, in seconds, when
    /// it recorded one.
    ///
    /// `None` for the `0` a record carrying no budget defaults to, and the
    /// caller takes the shipped default —
    /// [`cli::DEFAULT_WRITEBACK_ITEM_BUDGET_SECONDS`]. A [`NonZeroU64`] so that
    /// no later reader can put zero back: a budget of zero seconds per item is
    /// no budget at all, leaving the floor as the whole deadline for every plan
    /// — the outgrown minute the setting exists to end.
    ///
    /// [`cli::DEFAULT_WRITEBACK_ITEM_BUDGET_SECONDS`]: crate::cli::DEFAULT_WRITEBACK_ITEM_BUDGET_SECONDS
    pub fn item_budget(&self) -> Option<NonZeroU64> {
        NonZeroU64::new(self.writeback_item_budget)
    }

    /// The success hook this run was launched with, when it was launched with
    /// one.
    ///
    /// The same reading [`observer_graph`](Self::observer_graph) has, and for
    /// the same reason: an absent string field is written as no field at all,
    /// and this is the one place that absence becomes "there is none" again.
    pub fn success_hook(&self) -> Option<&str> {
        (!self.success_hook.is_empty()).then_some(self.success_hook.as_str())
    }

    /// The failure hook this run was launched with, when it was launched with
    /// one. Read as [`success_hook`](Self::success_hook) is.
    pub fn failure_hook(&self) -> Option<&str> {
        (!self.failure_hook.is_empty()).then_some(self.failure_hook.as_str())
    }

    /// How long this run's hooks are awaited.
    ///
    /// The shipped default,
    /// [`cli::DEFAULT_HOOK_TIMEOUT_SECONDS`], for the `0` a record naming no
    /// timeout defaults to — and a [`NonZeroU64`], so no later reader can put a
    /// timeout of zero back.
    ///
    /// [`cli::DEFAULT_HOOK_TIMEOUT_SECONDS`]: crate::cli::DEFAULT_HOOK_TIMEOUT_SECONDS
    pub fn hook_timeout(&self) -> NonZeroU64 {
        NonZeroU64::new(self.hook_timeout).unwrap_or(crate::cli::DEFAULT_HOOK_TIMEOUT_SECONDS)
    }

    /// The dispatch-env hook this run was launched with, when it was launched
    /// with one. Read as [`success_hook`](Self::success_hook) is.
    pub fn dispatch_env_hook(&self) -> Option<&str> {
        (!self.dispatch_env_hook.is_empty()).then_some(self.dispatch_env_hook.as_str())
    }

    /// The branch-name template this run was launched with, when it was
    /// launched with one. Read as [`success_hook`](Self::success_hook) is.
    pub fn branch_template(&self) -> Option<&str> {
        (!self.branch_template.is_empty()).then_some(self.branch_template.as_str())
    }

    /// How long this run's dispatch-env hook is awaited.
    ///
    /// The shipped default, [`cli::DEFAULT_DISPATCH_ENV_HOOK_TIMEOUT_SECONDS`],
    /// for the `0` a record naming no timeout defaults to — and a
    /// [`NonZeroU64`], so no later reader can put a timeout of zero back.
    ///
    /// [`cli::DEFAULT_DISPATCH_ENV_HOOK_TIMEOUT_SECONDS`]: crate::cli::DEFAULT_DISPATCH_ENV_HOOK_TIMEOUT_SECONDS
    pub fn dispatch_env_hook_timeout(&self) -> NonZeroU64 {
        NonZeroU64::new(self.dispatch_env_hook_timeout)
            .unwrap_or(crate::cli::DEFAULT_DISPATCH_ENV_HOOK_TIMEOUT_SECONDS)
    }
}

/// Whether a count this record carries is the `0` that stands for "the record
/// does not say", so the field is omitted rather than written.
fn is_zero(value: &u64) -> bool {
    *value == 0
}

/// Whether a recorded session attributes a launch to anybody at all.
///
/// Two spellings of the same nothing: `unknown`, which is what
/// [`sys::launching_session`] answers where the environment identifies nobody,
/// and **empty**, which is what a record carrying no `session` key defaults to
/// and what a launcher that wrote a blank one recorded. Reading them apart would
/// make a run written before the key existed *ownable* by whichever reader also
/// had no session.
pub(crate) fn attributed(recorded: &str) -> bool {
    !recorded.is_empty() && recorded != sys::UNKNOWN_LAUNCHER
}

/// Whether `reader` is the session a launch was recorded under.
///
/// A free function rather than a method, because two documents carry that
/// recorded session — the launch record, and the summary document a listing
/// reads instead of it — and one reading over both is what keeps a run from
/// being this session's on one view and nobody's on the other.
pub(crate) fn owned_by(recorded: &str, reader: &str) -> bool {
    attributed(recorded) && recorded == reader
}

/// How a view names the owner of a launch recorded under `recorded`.
///
/// The counterpart of [`owned_by`], shared by both documents for the same
/// reason.
pub(crate) fn owner_label(launcher: &str, recorded: &str, reader: &str) -> String {
    if !attributed(recorded) {
        "[unknown]".to_string()
    } else if recorded == reader {
        "[mine]".to_string()
    } else {
        format!("[{launcher}:{}]", sys::session_digest(recorded))
    }
}

/// How long a read of a published document the filesystem refuses is tried
/// again before the refusal is reported as the filesystem said it.
///
/// Every document here is published by [`write_atomic`]'s rename, and Windows
/// refuses an open that lands while that rename is replacing the destination —
/// answering access denied rather than handing over either document — for as
/// long as anything still holds the one being replaced. What the name holds a
/// moment later is the answer; a refusal that outlasts this is not that. The
/// same patience [`LOCK_READ_PATIENCE`] gives a lock, for the same reason.
const PUBLISHED_READ_PATIENCE: std::time::Duration = std::time::Duration::from_secs(1);

/// Read a document [`write_atomic`] publishes, past the moment a replacement
/// refuses the open.
///
/// Only a refusal is tried again: a document that is absent, or bytes that are
/// not text, are the answer the first time.
// llmlint: ignore-block[changed_behavior_has_e2e] no host this suite's journeys run on
// under a credential-free tier refuses an open mid-rename on demand: Linux never does, and
// Windows does only when a replacement and a reader happen to meet, which is how the
// host-sized listing journey met it rather than something it can arrange. The block covers
// `read_json` and `read_json_opt` below, whose only change is to read through this: every
// command's document reads come through them, so each journey drives the success; the refusal is
// induced at the real open in `a_published_document_read_mid_replacement_is_read_whole_rather_than_missed`,
// beside a real writer, and one that does not end in
// `a_published_document_the_host_goes_on_refusing_is_reported_as_the_refusal`.
fn read_published(path: &Path) -> io::Result<String> {
    let deadline = std::time::Instant::now() + PUBLISHED_READ_PATIENCE;
    loop {
        match disk::read(path) {
            Err(e)
                if e.kind() == io::ErrorKind::PermissionDenied
                    && std::time::Instant::now() < deadline =>
            {
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            read => return read,
        }
    }
}

/// Read a JSON document, refusing anything the type does not accept.
pub fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T> {
    let _span = crate::spans::reading(path);
    let text = read_published(path).map_err(|e| Error::Ledger {
        path: path.to_path_buf(),
        source: e,
    })?;
    counted(text.len(), ());
    serde_json::from_str(&text).map_err(|e| Error::Invalid(format!("{}: {e}", path.display())))
}

/// Read a JSON document, or `None` when it is absent or unreadable.
///
/// Used only where the contract says an unreadable input withholds a verdict
/// rather than ending the read: a view must still render the rest of a run.
pub fn read_json_opt<T: serde::de::DeserializeOwned>(path: &Path) -> Option<T> {
    let _span = crate::spans::reading(path);
    read_published(path)
        .ok()
        .map(|text| counted(text.len(), text))
        .and_then(|text| serde_json::from_str(&text).ok())
}
// llmlint: ignore-end[changed_behavior_has_e2e]

/// Write a JSON document so no reader can observe it half-written.
///
/// Callers use [`Durability::Record`] so a checkpoint or launch record is durable
/// even when a derived summary happens to use the same helper.
pub fn write_json<T: Serialize>(path: &Path, value: &T) -> Result<()> {
    let body = serde_json::to_string_pretty(value)
        .map_err(|e| Error::Invalid(format!("{}: {e}", path.display())))?;
    write_atomic(path, body.as_bytes(), Durability::Record)
}

/// [`write_json`] for a derived document a lost write costs nothing durable:
/// published by the same rename, with no disk sync.
///
/// For the files a journal append or a relayed beat rewrites. The summary and the
/// append receipt are caches a reader checks against the journal before it trusts
/// them, and the journal they follow is not synced either, so syncing them bought
/// no durability the record itself has. The liveness file is not rebuilt from the
/// journal: losing it loses only the beats since the journal last carried one, and
/// the next beat writes it again. Each sync cost every relayed record its share of
/// the host's sync latency on a thread that writes them one at a time.
pub fn write_json_derived<T: Serialize>(path: &Path, value: &T) -> Result<()> {
    let body = serde_json::to_string_pretty(value)
        .map_err(|e| Error::Invalid(format!("{}: {e}", path.display())))?;
    write_atomic(path, body.as_bytes(), Durability::Projection)
}

/// What a write is asked to survive, beyond the reader it is already safe from.
///
/// Every write through [`write_atomic`] is published by a rename. A directory
/// listing can see the temporary sibling, but a reader opening the destination
/// sees the previous file or the whole new one. What differs is a *host* that stops:
/// a file nothing else can reconstruct has to be on the disk before the write
/// returns, and a file that is rebuilt as soon as its run is relaunched does not.
#[derive(Clone, Copy, Debug)]
pub enum Durability {
    /// Sync contents before rename and the directory entry after it. A successful
    /// return leaves the new destination durable across a host stop.
    Record,
    /// Rename without disk syncs; the run journal rebuilds this file after a crash.
    Projection,
}

impl Durability {
    fn syncs(self) -> bool {
        match self {
            Self::Record => true,
            Self::Projection => false,
        }
    }
}

/// Write bytes so no reader can observe them half-written, and carry them as far
/// towards the disk as `durability` asks.
pub fn write_atomic(path: &Path, bytes: &[u8], durability: Durability) -> Result<()> {
    let ledger = |e: io::Error| Error::Ledger {
        path: path.to_path_buf(),
        source: e,
    };
    let parent = directory_of(path);
    let mut missing = Vec::new();
    if durability.syncs() {
        let mut dir = parent;
        while !dir.try_exists().map_err(ledger)? {
            missing.push(dir);
            dir = directory_of(dir);
        }
    }
    fs::create_dir_all(parent).map_err(ledger)?;
    for created in missing.into_iter().rev() {
        disk::sync_entry(directory_of(created)).map_err(ledger)?;
    }
    let temp = temporary(path);
    let published = publish(&temp, path, parent, bytes, durability);
    // llmlint: ignore-block[changed_behavior_has_e2e] No CLI exposes failed temporary
    // cleanup. Unit tests induce host refusals at the real filesystem calls and check
    // that the destination is named and no temporary remains.
    if published.is_err() {
        // A failed write must not leave a temporary in a listed directory.
        let _ = fs::remove_file(&temp);
    }
    // llmlint: ignore-end[changed_behavior_has_e2e]
    published.map_err(ledger)
}

/// The directory `path` is named in.
///
/// A bare relative name's parent is `""`, which no host will open; the directory it
/// means is this process's own, and `.` is how that one is named.
fn directory_of(path: &Path) -> &Path {
    match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent,
        _ => Path::new("."),
    }
}

/// Each synchronous writer has its own temporary, even within one process.
fn temporary(path: &Path) -> PathBuf {
    path.with_extension(format!(
        "tmp.{}.{:?}",
        sys::pid(),
        std::thread::current().id()
    ))
}

/// Publish one temporary, recording host calls through [`disk`] for the unit tests.
fn publish(
    temp: &Path,
    path: &Path,
    parent: &Path,
    bytes: &[u8],
    durability: Durability,
) -> io::Result<()> {
    use io::Write as _;
    let mut file = fs::File::create(temp)?;
    file.write_all(bytes)?;
    file.flush()?;
    if durability.syncs() {
        disk::sync_contents(&file)?;
    }
    disk::publish(temp, path)?;
    if durability.syncs() {
        disk::sync_entry(parent)?;
    }
    Ok(())
}

/// Record host calls in unit tests; production calls the filesystem directly.
pub(crate) mod disk {
    #[cfg(test)]
    use std::cell::RefCell;
    use std::{fs, io, path::Path};

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub(crate) enum Step {
        Contents,
        Publish,
        Entry,
        Read,
    }

    pub(super) fn sync_contents(file: &fs::File) -> io::Result<()> {
        record(Step::Contents)?;
        file.sync_all()
    }

    pub(super) fn publish(temp: &Path, path: &Path) -> io::Result<()> {
        record(Step::Publish)?;
        fs::rename(temp, path)
    }

    pub(super) fn read(path: &Path) -> io::Result<String> {
        record(Step::Read)?;
        fs::read_to_string(path)
    }

    pub(super) fn sync_entry(dir: &Path) -> io::Result<()> {
        record(Step::Entry)?;
        synced(dir)
    }

    #[cfg(unix)]
    fn synced(dir: &Path) -> io::Result<()> {
        fs::File::open(dir)?.sync_all()
    }

    #[cfg(windows)]
    fn synced(dir: &Path) -> io::Result<()> {
        use std::os::windows::fs::OpenOptionsExt as _;
        use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_BACKUP_SEMANTICS;

        fs::OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
            .open(dir)?
            .sync_all()
    }

    #[cfg(not(test))]
    fn record(_step: Step) -> io::Result<()> {
        Ok(())
    }

    // The watch this thread's writes record into, while one is installed. Per
    // thread, so a test that installs one reads its own writes and not another
    // test's running beside it.
    #[cfg(test)]
    thread_local! {
        static WATCHED: RefCell<Option<Watched>> = const { RefCell::new(None) };
    }

    #[cfg(test)]
    struct Watched {
        asked: Vec<Step>,
        refusing: Option<Step>,
        /// How many more occurrences of the refused step are refused.
        refusals: usize,
    }

    #[cfg(test)]
    fn record(step: Step) -> io::Result<()> {
        WATCHED.with_borrow_mut(|watched| {
            let Some(watched) = watched.as_mut() else {
                return Ok(());
            };
            watched.asked.push(step);
            if watched.refusing == Some(step) && watched.refusals > 0 {
                watched.refusals -= 1;
                // The kind Windows gives an open that lands mid-replacement, and
                // the one a host that will not sync or rename gives too.
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    format!("this host will not {step:?} for the test that asked"),
                ));
            }
            Ok(())
        })
    }

    #[cfg(test)]
    pub(crate) struct Watch;

    /// Watch this thread's writes and reads, refusing every occurrence of the selected step.
    ///
    /// Panics on a watch already installed on this thread rather than replacing
    /// it: the steps read back would be a mix of two writes, which is a test
    /// passing on somebody else's evidence.
    #[cfg(test)]
    pub(crate) fn watching(refusing: Option<Step>) -> Watch {
        refusing_times(refusing, usize::MAX)
    }

    /// Watch this thread's writes and reads, refusing only the first `times`
    /// occurrences of `step` — a refusal the host stops giving, as Windows stops
    /// refusing a destination once the rename replacing it is done.
    #[cfg(test)]
    pub(crate) fn refusing(step: Step, times: usize) -> Watch {
        refusing_times(Some(step), times)
    }

    #[cfg(test)]
    fn refusing_times(refusing: Option<Step>, refusals: usize) -> Watch {
        WATCHED.with_borrow_mut(|watched| {
            assert!(
                watched.is_none(),
                "a watch is already installed on this thread"
            );
            *watched = Some(Watched {
                asked: Vec::new(),
                refusing,
                refusals,
            });
        });
        Watch
    }

    #[cfg(test)]
    impl Watch {
        pub(crate) fn asked(&self) -> Vec<Step> {
            WATCHED.with_borrow(|watched| {
                watched
                    .as_ref()
                    .expect("this watch is installed")
                    .asked
                    .clone()
            })
        }
    }

    #[cfg(test)]
    impl Drop for Watch {
        fn drop(&mut self) {
            WATCHED.with_borrow_mut(|watched| *watched = None);
        }
    }
}

/// A record fragment an append found at the end of a file and discarded.
///
/// A writer that dies mid-record — the disk it was writing to ran out, the
/// process it was in was killed — leaves bytes that are not a whole line. The
/// next append heals the file back to its last record boundary, and this is the
/// account of what that cost: the loss is *reported* rather than quietly
/// repaired, because a store that silently patches itself is a store whose own
/// record of a run is wrong with nothing saying so.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TornTail {
    /// When the append that met the fragment healed the file.
    pub at: String,
    /// Where the fragment began: the offset just past the last terminated
    /// record.
    pub offset: u64,
    /// How many bytes were discarded.
    pub bytes: u64,
    /// The process that healed it.
    pub healed_by: u32,
}

/// Where the fragments healed out of one append-only file are recorded.
///
/// Beside the file itself rather than inside it: the journal's own kinds are a
/// closed set the contract names, so a loss cannot be written there as an event,
/// and a reader that had to interpret a non-record line in the store would be
/// reading the very ambiguity this is about.
pub fn torn_tail_log(path: &Path) -> PathBuf {
    let mut name = path.file_name().map_or_else(
        || std::ffi::OsString::from("torn"),
        std::ffi::OsStr::to_os_string,
    );
    name.push(".torn");
    path.with_file_name(name)
}

/// Every fragment an append has healed out of one file, oldest first.
///
// llmlint: ignore[boundary_inputs_validated] the loss log is not external input: it is
// written by `report_torn_tail` in this build and by nothing else, and `TornTail` is a
// record of this crate's own, read by the module rule above — a key this build does not
// know is ignored, and a line that is not a record at all is dropped rather than taking
// the file with it. What a lenient read costs is one loss going unmentioned; what
// refusing would cost is the whole run's record, taken away over the file that exists to
// report a loss — which is the rule `read_json_opt` above already states for every ledger
// record this crate wrote.
pub fn torn_tails(path: &Path) -> Vec<TornTail> {
    // llmlint: ignore-block[no_panics_on_recoverable_errors] a line of this log the build cannot read costs that one loss going unmentioned; refusing the read would take away the whole account of what a run lost, over the file that exists to report a loss.
    read_lines(&torn_tail_log(path))
        .iter()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect()
    // llmlint: ignore-end[no_panics_on_recoverable_errors]
}

/// One line of an append-only file, and where in the file it is.
///
/// The terminator is carried because it is the only signal a store holds that a
/// writer finished: a final line with no `\n` reads exactly like a terminated
/// one through [`str::lines`], which is how a torn record used to reach a reader
/// as an ordinary one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Record {
    /// The 1-based line number, counting every line including the blank ones.
    pub line: usize,
    /// Where the line begins in the file.
    pub offset: u64,
    /// The line, without its terminator.
    ///
    /// Decoded leniently: a record torn mid-character is not UTF-8, and what it
    /// decodes to is a line no reader can parse — which is what it is.
    pub text: String,
    /// How many bytes of the file the line is, without its terminator.
    ///
    /// Not `text.len()`: a lossy decoding is not the same length as what it was
    /// decoded from, and a view that reported a loss's size from the decoding
    /// would be describing its own reading rather than the file.
    pub bytes: u64,
    /// Whether the line ended with a newline. A final line without one is a
    /// record whose writer did not finish it.
    pub terminated: bool,
}

/// Append one line to a durable append-only file.
///
/// Three things happen under one exclusive lock, and each of them is about a
/// writer that failed rather than about the ordinary case:
///
/// - **Heal.** A file that does not end in `\n` ends in a fragment a dead writer
///   left. It is truncated back to just past the last terminator *before*
///   anything is appended, so a whole record is never glued onto half of one —
///   the measured shape of this loss was a line holding a fragment and, after
///   it, the complete record that reported the death of the process that left
///   the fragment. The discarded bytes are reported, never silently repaired.
/// - **One `write_all` of the record and its terminator**, never `writeln!`:
///   that macro writes the text and the newline as two calls, and a run's
///   journal is appended by several processes at once. A second appender landing
///   between the two tears the record in half.
/// - **Roll back.** `write_all` loops on short writes, and a full disk answers
///   the first `write(2)` with a partial count: those bytes are in the file
///   before the retry returns the error. The length is captured before the write
///   and restored after a failure, so an append that fails leaves the file on
///   the record boundary it started on.
///
/// The lock is what makes the first and third safe: a truncation by a writer
/// that excluded nobody destroys a record another writer appended in between,
/// which is the loss this exists to stop.
// llmlint: ignore[names_match_behavior] the healing is not a side effect beside the
// append, it is what appending to a store a writer died in the middle of *means* here —
// and there is deliberately no variant that skips it, because one would glue a whole
// record onto half of one again. The loss log is that heal's report rather than a second
// output a caller chooses. A name carrying both would be describing the two failures this
// function exists to survive rather than the operation every caller asks for.
#[cfg(test)]
pub fn append_line(path: &Path, line: &str) -> Result<()> {
    append_line_healed(path, line).map(|_| ())
}

/// [`append_line`], answering **how many bytes the heal in front of it
/// discarded**.
///
/// Zero where there was no fragment, which is every append but the one after a
/// writer died mid-record.
///
/// The journal writer is the one caller that has to know. It keeps the run's
/// summary current by *counting*: the document is stamped with the bytes of the
/// store it has accounted for, and every append moves that count up by the
/// record it just wrote. A heal moves it **down**, by bytes the record does not
/// replace — and a writer that did not hear about it goes on counting from an
/// offset the file no longer has a record boundary at, which is
/// the one thing a reader folding from that offset needs. Every other caller appends to a
/// file nothing accounts for and takes the shorter form above.
///
/// An append that failed still reports nothing: the error is what happened, and
/// the heal in front of it is recorded in the loss log either way. What the
/// writer does then is leave its count alone, which reads as stale — a fold,
/// never a wrong answer.
pub fn append_line_healed(path: &Path, line: &str) -> Result<u64> {
    let (healed, appended) = append_line_locked(path, line);
    if let Some(torn) = &healed {
        report_torn_tail(path, torn);
    }
    appended.map(|()| healed.map_or(0, |torn| torn.bytes))
}

/// The append itself: what it healed, and whether it wrote.
///
/// Two answers rather than one, because a heal and a failed write happen on the
/// same call and the loss must be reported either way — an append that healed a
/// fragment and then failed on a disk that is still full has still discarded the
/// fragment.
fn append_line_locked(path: &Path, line: &str) -> (Option<TornTail>, Result<()>) {
    let (torn, opened) = open_healed(path);
    let mut file = match opened {
        Ok(file) => file,
        Err(e) => return (torn, Err(e)),
    };
    let appended = write_record(path, &mut file, line);
    (torn, appended)
}

/// [`open_healed`] for a caller that holds the handle across a read and its
/// append — the human-item writer, which judges an action against the journal
/// it is about to extend — reporting what it healed as every appender does.
pub(crate) fn open_healed_for_append(path: &Path) -> Result<fs::File> {
    let (healed, opened) = open_healed(path);
    if let Some(torn) = &healed {
        report_torn_tail(path, torn);
    }
    opened
}

/// Open an append-only file as its only appender, healed of any fragment a dead
/// writer left: what was healed, and the handle.
///
/// Two answers rather than one, because a heal and a failed open happen on the
/// same call and the loss must be reported either way — an open that healed a
/// fragment and then could not read the file's own tail has still discarded the
/// fragment.
fn open_healed(path: &Path) -> (Option<TornTail>, Result<fs::File>) {
    let ledger = |e: io::Error| Error::Ledger {
        path: path.to_path_buf(),
        source: e,
    };
    if let Some(parent) = path.parent() {
        if let Err(e) = fs::create_dir_all(parent) {
            return (None, Err(ledger(e)));
        }
    }
    let mut file = match sys::open_locked_append(path) {
        Ok(file) => file,
        Err(e) => return (None, Err(ledger(e))),
    };
    match heal_tail(&mut file) {
        Ok(torn) => (torn, Ok(file)),
        Err(e) => (None, Err(ledger(e))),
    }
}

/// Write one record at the end of a healed, locked handle, or leave the file on
/// the boundary the write started on.
fn write_record(path: &Path, file: &mut fs::File, line: &str) -> Result<()> {
    use std::io::{Seek, SeekFrom, Write};

    let ledger = |e: io::Error| Error::Ledger {
        path: path.to_path_buf(),
        source: e,
    };
    // To the end explicitly rather than on the strength of the open mode: one of
    // the two platforms hands back a plain write handle, because an append-only
    // one cannot be truncated and truncating is half of what happens above. The
    // answer is the boundary this append starts on, which is what a failure
    // restores.
    let boundary = file.seek(SeekFrom::End(0)).map_err(ledger)?;
    crate::ordering::journal_held(path, line)?;
    let receipt = crate::appendstamp::before(path, file);
    let written =
        crate::sys::append_all(file, format!("{line}\n").as_bytes()).and_then(|()| file.flush());
    match written {
        Ok(()) => {
            crate::appendstamp::after(path, file, receipt);
            Ok(())
        }
        Err(e) => {
            // Whatever of the record reached the file goes back off it. A
            // failure to undo leaves the original failure as the one reported:
            // it is the one that says what went wrong with the host, and a
            // second error naming the same disk would displace it.
            //
            // llmlint: ignore-block[no_panics_on_recoverable_errors] a second error naming the disk the write already named would displace the one that says what happened; the undo is best-effort by design.
            // llmlint: ignore-block[changed_behavior_has_e2e] no journey reaches this: a host that refuses to truncate a descriptor this function owns refused the write before it too, and that is the error handed back.
            let _ = file.set_len(boundary);
            // llmlint: ignore-end[changed_behavior_has_e2e]
            // llmlint: ignore-end[no_panics_on_recoverable_errors]
            Err(ledger(e))
        }
    }
}

/// Truncate a fragment a dead writer left, and say what was discarded.
///
/// Called with the file's exclusive lock already held, so nothing is appending
/// while the tail is read and cut.
fn heal_tail(file: &mut fs::File) -> io::Result<Option<TornTail>> {
    use std::io::{Read, Seek, SeekFrom};

    let length = file.metadata()?.len();
    if length == 0 {
        return Ok(None);
    }
    let mut last = [0u8; 1];
    file.seek(SeekFrom::Start(length - 1))?;
    file.read_exact(&mut last)?;
    if last[0] == b'\n' {
        return Ok(None);
    }
    // Backwards a chunk at a time: a run's journal reaches megabytes, and the
    // fragment is at the end of it.
    const CHUNK: u64 = 64 * 1024;
    let mut buffer = vec![0u8; CHUNK as usize];
    let mut end = length;
    let mut boundary = 0;
    while end > 0 {
        let start = end.saturating_sub(CHUNK);
        let size = (end - start) as usize;
        file.seek(SeekFrom::Start(start))?;
        file.read_exact(&mut buffer[..size])?;
        if let Some(at) = buffer[..size].iter().rposition(|byte| *byte == b'\n') {
            boundary = start + at as u64 + 1;
            break;
        }
        end = start;
    }
    file.set_len(boundary)?;
    Ok(Some(TornTail {
        at: sys::now_rfc3339(),
        offset: boundary,
        bytes: length - boundary,
        healed_by: sys::pid(),
    }))
}

/// Report a healed fragment: durably beside the file, and on stderr.
///
/// Durably, because stderr on a detached run is a log nobody opens, and the
/// whole point is that a reader of the run can see what the run lost — see
/// [`torn_tail_log`]. On stderr as well, because the process that heals is often
/// the one a person is watching.
// llmlint: ignore-block[no_panics_on_recoverable_errors] every failure below is
// deliberately dropped, and the reason is the same one each time: the loss is already on
// stderr by the line above, and the append that healed the file **succeeded**. Failing it
// because the *report* of a heal could not be written would turn a store this process put
// back together into a run that could not record anything — the loss the whole of this
// exists to stop, arrived at through its own diagnostics.
fn report_torn_tail(path: &Path, torn: &TornTail) {
    eprintln!(
        "onepipeline: {}: discarded a {}-byte record fragment at byte {}, left by a writer \
         that did not finish it; the record it was is lost",
        path.display(),
        torn.bytes,
        torn.offset
    );
    let Ok(line) = serde_json::to_string(torn) else {
        return;
    };
    // The log of tears is appended through the same locked path, and its own
    // heal is reported on stderr alone: recording it would need a log of its
    // own, and that recursion has no end. A failed write is not propagated —
    // the loss is already on stderr, and the append that healed the file
    // succeeded.
    let (healed, _) = append_line_locked(&torn_tail_log(path), &line);
    if let Some(torn) = healed {
        eprintln!(
            "onepipeline: {}: discarded a {}-byte fragment of the loss log itself",
            torn_tail_log(path).display(),
            torn.bytes
        );
    }
}
// llmlint: ignore-end[no_panics_on_recoverable_errors]

/// Every line of an append-only file, with where it is and whether its writer
/// finished it, or nothing when the file does not exist yet.
///
/// Read as **bytes** and decoded a line at a time, which is not a detail: a
/// record torn mid-character leaves a byte sequence that is not UTF-8, and
/// decoding the file whole would fail on it and hand back an empty store — every
/// view of that run rendering as a run that recorded nothing, over one bad byte
/// at the end. Decoded per line, the tear is one unreadable line and every whole
/// record before it survives; the replacement characters it decodes to are what
/// makes it unreadable, which is what it is. The offsets stay the file's own,
/// because they are counted off the bytes rather than off the decoding.
///
/// A file this process cannot open reads as one that is not there. That is the
/// rule every ledger reader here follows — [`read_json_opt`] states it — and it
/// is what lets a view render a live run rather than refuse it over one input.
// llmlint: ignore[changed_behavior_has_e2e] the per-line decoding is three lines of one function, and `tests/e2e/journal.rs` drives them through the compiled binary against the store where a tear actually happens. Its other callers — the channel queue, the replies, the commands — differ only in the path they hand it, so a journey each would be the same three lines tested four times; the unit test below holds the decoding itself.
pub fn read_records(path: &Path) -> Vec<Record> {
    let _span = crate::spans::reading(path);
    // llmlint: ignore-block[no_panics_on_recoverable_errors] the leniency is the documented rule above and predates this reader; changing it changes every ledger reader in the crate — the channel queue, the replies, the commands — rather than this one.
    let Ok(bytes) = fs::read(path) else {
        return Vec::new();
    };
    // llmlint: ignore-end[no_panics_on_recoverable_errors]
    counted(bytes.len(), ());
    crate::loopstats::journal_read(path, 0, bytes.len() as u64);
    #[cfg(test)]
    crate::readprobe::read(path, 0, bytes.len() as u64);
    records_of(&bytes, 0)
}

/// Split read bytes into records, numbering and placing them from `base`.
///
/// One splitter for the whole file and for a tail of it, so a record read either
/// way is the same record: the decoding, the terminator, and the byte count are
/// decided here and in no second place.
fn records_of(bytes: &[u8], base: u64) -> Vec<Record> {
    let mut records = Vec::new();
    let mut offset = base;
    for (index, line) in bytes.split_inclusive(|byte| *byte == b'\n').enumerate() {
        let terminated = line.ends_with(b"\n");
        let text = String::from_utf8_lossy(line)
            .trim_end_matches('\n')
            .trim_end_matches('\r')
            .to_string();
        let bytes = line.len() as u64 - u64::from(terminated);
        records.push(Record {
            line: index + 1,
            offset,
            text,
            bytes,
            terminated,
        });
        offset += line.len() as u64;
    }
    records
}

/// One line of a run's journal as the bus [`Reader`](onemessagebus::Reader) read
/// it, and where in the file it is.
///
/// The journal's envelope lines are decoded by that reader and by nothing here:
/// a line it read whole carries the envelope, and any other line carries only its
/// place, for a caller deciding what a line that is not an envelope is.
pub(crate) struct EnvelopeLine {
    /// The 1-based line number, counted from where the read began.
    pub(crate) line: usize,
    /// Where the line begins in the file.
    pub(crate) offset: u64,
    /// How many bytes of the file the line is, without its terminator.
    pub(crate) bytes: u64,
    /// Whether a newline ended it: the reader's own torn report is the one line
    /// that is `false`.
    pub(crate) terminated: bool,
    /// The envelope, where the reader read the line as a whole one.
    pub(crate) envelope: Option<crate::event::Envelope>,
}

impl EnvelopeLine {
    /// The line's own bytes, decoded leniently and without a trailing `\r`, or
    /// `None` where they could not be read again.
    ///
    /// Asked only of a line the reader did not read as an envelope — a torn tail
    /// or a refused line — which is rare, so it is read again from the file
    /// rather than held for every line of every read. A reread that fails is not
    /// an empty line: the reader refused bytes that were there.
    pub(crate) fn text(&self, path: &Path) -> Option<String> {
        read_range(path, self.offset, self.bytes).map(|bytes| {
            String::from_utf8_lossy(&bytes)
                .trim_end_matches('\r')
                .to_string()
        })
    }
}

/// Every line of a run's journal from its first `from` bytes, as the bus reader
/// read each one, or nothing where the file cannot be read from there.
///
/// The ordinary decoder of journal envelope lines; the trusted append-range
/// reader below shares its envelope serde implementation but omits its boundary
/// probe. `from` is a record boundary; a file that does not exist, cannot be opened,
/// or is shorter than `from` reads as holding nothing past it, which is the rule
/// every ledger reader here follows.
pub(crate) fn read_envelope_lines(path: &Path, from: u64) -> Vec<EnvelopeLine> {
    let _span = crate::spans::reading(path);
    // llmlint: ignore-block[no_panics_on_recoverable_errors] the same leniency every
    // ledger reader here follows, stated on `read_records` above: a file this process
    // cannot open reads as one that is not there.
    let Ok(reader) = crate::vocabulary::Reader::open_at(path, from) else {
        return Vec::new();
    };
    // llmlint: ignore-end[no_panics_on_recoverable_errors]
    let mut lines = Vec::new();
    let mut start = from;
    for (index, reading) in reader.enumerate() {
        let line = index + 1;
        match reading {
            onemessagebus::Reading::Record(record) => {
                lines.push(EnvelopeLine {
                    line,
                    offset: start,
                    bytes: record.position - start - 1,
                    terminated: true,
                    envelope: Some(record.envelope),
                });
                start = record.position;
            }
            onemessagebus::Reading::Refused(refused) => {
                lines.push(EnvelopeLine {
                    line,
                    offset: refused.at,
                    bytes: refused.position - refused.at - 1,
                    terminated: true,
                    envelope: None,
                });
                start = refused.position;
            }
            onemessagebus::Reading::Torn(torn) => {
                lines.push(EnvelopeLine {
                    line,
                    offset: torn.at,
                    bytes: torn.bytes,
                    terminated: false,
                    envelope: None,
                });
                start = torn.at + torn.bytes;
            }
        }
    }
    crate::loopstats::journal_read(path, from, start - from);
    #[cfg(test)]
    crate::readprobe::read(path, from, start - from);
    counted(usize::try_from(start - from).unwrap_or(usize::MAX), lines)
}

/// Decode a range starting at a boundary already established by a retained
/// view. Unlike `Reader::open_at`, this does not read the byte before `from`:
/// the append receipt establishes continuity and the cursor supplies the boundary.
/// Envelope validation still belongs to the vocabulary's serde implementation.
pub(crate) fn read_appended_envelope_lines(path: &Path, from: u64, len: u64) -> Vec<EnvelopeLine> {
    let _span = crate::spans::reading(path);
    let Some(bytes) = read_range(path, from, len) else {
        return Vec::new();
    };
    records_of(&bytes, from)
        .into_iter()
        .map(|record| EnvelopeLine {
            line: record.line,
            offset: record.offset,
            bytes: record.bytes,
            terminated: record.terminated,
            envelope: record
                .terminated
                .then(|| {
                    let start = (record.offset - from) as usize;
                    serde_json::from_slice(&bytes[start..start + record.bytes as usize]).ok()
                })
                .flatten(),
        })
        .collect()
}

/// The **raw bytes** of a byte range of a file, or `None` where the file does not
/// hold all of them.
///
/// The one reader here that hands back bytes rather than records, and it exists
/// because a checkpoint's marker is corroborated against the journal's own bytes:
/// a record decoded into a [`Record`] has been through `from_utf8_lossy` and had
/// its terminator trimmed, so a digest taken over that is a digest of the
/// decoding rather than of the file. `None` for a file that cannot be opened or
/// that is shorter than the range asked for, which is the same answer a marker
/// the journal cannot corroborate gets.
///
/// Counted like every other read here — see the note at the head of this file.
pub(crate) fn read_range(path: &Path, from: u64, len: u64) -> Option<Vec<u8>> {
    let _span = crate::spans::reading(path);
    use std::io::{Read, Seek, SeekFrom};
    let mut file = fs::File::open(path).ok()?;
    file.seek(SeekFrom::Start(from)).ok()?;
    let want = usize::try_from(len).ok()?;
    let mut bytes = vec![0u8; want];
    file.read_exact(&mut bytes).ok()?;
    crate::loopstats::journal_read(path, from, len);
    #[cfg(test)]
    crate::readprobe::read(path, from, len);
    Some(counted(bytes.len(), bytes))
}

/// Every line of an append-only file, or nothing when it does not exist yet.
pub fn read_lines(path: &Path) -> Vec<String> {
    read_records(path)
        .into_iter()
        .filter(|record| !record.text.trim().is_empty())
        .map(|record| record.text)
        .collect()
}

/// Who holds a run's single-writer lock.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LockRecord {
    /// The holding process.
    pub pid: u32,
    /// The host that pid is meaningful on.
    pub host: String,
    /// When it was taken.
    pub acquired_at: String,
    /// What the holder is doing, for the refusal message.
    pub verb: String,
    /// The holder's own process start token, as
    /// [`sys::process_start_token`] read it when the lock was taken.
    ///
    /// The pid beside it says *which* process; this says it is still that
    /// process. A pid is reused, so a lock left behind by a driver that died two
    /// days ago names a pid the host may since have handed to something else —
    /// and a view reading the pid alone renders that as a live dispatch. Compared
    /// for equality against a fresh reading and never parsed.
    ///
    /// Empty when this host would not say, and on a record written before the
    /// field existed. Omitted when empty, like every other field added to a
    /// record after it shipped. Empty is **not** a match: it leaves a reader
    /// unable to prove the holder either way, which is the answer it has.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub started: String,
}

/// Take `path` as this process's claim, or report who holds it.
///
/// [`OwnershipLock`]'s own acquisition: a run has one writer, and this is the
/// file that says which process it is.
///
/// Taking a claim nobody holds is exclusive, because creating a file exclusively
/// is what the filesystem decides — and the file is created **with** its record
/// already in it, so no reader ever finds the lock without a holder to name. See
/// [`create_exclusively_filled`] for the operation that gives both on each
/// platform. Reclaiming the claim of a holder this host can prove is gone — which is what `adopt` recovers a dead driver's run by, and
/// what a `reply` takes a dead driver's queue over by — is exclusive for the same
/// reason: the reclaim is contended for by creating a file exclusively, and only
/// the process that created it may put its own record where the dead one was.
/// See [`reclaim`] for the shape, and why two processes that both proved the
/// same holder dead at the same instant cannot both end up holding the run.
fn claim_or_report_the_holder(path: &Path, run: &str, verb: &str) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| Error::Ledger {
            path: parent.to_path_buf(),
            source: e,
        })?;
    }
    let record = LockRecord {
        pid: sys::pid(),
        host: sys::hostname(),
        acquired_at: sys::now_rfc3339(),
        verb: verb.to_string(),
        started: sys::process_start_token(sys::pid())
            .map(|token| token.recorded().to_string())
            .unwrap_or_default(),
    };
    let body = serde_json::to_string(&record)
        .map_err(|e| Error::Invalid(format!("{}: {e}", path.display())))?;

    loop {
        if create_exclusively_filled(path, &body)? {
            return Ok(());
        }
        let held = match read_lock_file(path)? {
            LockFile::Record(held) => held,
            // Let go between the create that found it and this read, so there
            // is nobody to report: it is taken the way a lock nobody holds is.
            LockFile::Absent => continue,
            // An unreadable lock is still a claim. Refusing is the safe
            // reading: the alternative is a second writer on a run
            // whose first writer cannot be identified.
            LockFile::Unreadable => return Err(unreadable_lock(path, run)),
        };
        // A holder on this host that this host can prove is gone leaves a lock
        // nothing will release. Reclaim it — or report whoever did. Its pid alone
        // is not that proof: a host that has given the pid to another process
        // since answers it live, and is told apart by the stamp the holder wrote,
        // the same reading `adopt` judged the run's driver over by.
        if !(held.host == sys::hostname() && sys::claim_on(held.pid, &held.started).is_over()) {
            return Err(locked_by(run, &held));
        }
        match reclaim(path, &held, &body, verb == DRIVE_VERB)? {
            Reclaimed::Won => return Ok(()),
            Reclaimed::HeldBy(holder) => return Err(locked_by(run, &holder)),
            Reclaimed::Unreadable(at) => return Err(unreadable_lock(&at, run)),
            Reclaimed::Unsettled(at, reclaimer) => {
                return Err(unsettled_claim(&at, run, &reclaimer))
            }
            // The lock was let go while this process was contending for it,
            // so there is nobody to reclaim it from: it is taken the way a
            // lock nobody holds is taken, exclusively.
            Reclaimed::Released => {}
        }
    }
}

/// How a reclaim of a dead holder's lock ended for the process that attempted it.
enum Reclaimed {
    /// This process's record is now the lock.
    Won,
    /// Another process holds the run, or is taking it over at this instant.
    HeldBy(LockRecord),
    /// A claim on the run exists that this build cannot read, at this path.
    Unreadable(PathBuf),
    /// A live process is taking the run over — its entry is at this path — and
    /// has not put its record where the dead one is, so the lock names nobody
    /// who is driving the run.
    Unsettled(PathBuf, LockRecord),
    /// The lock was released while this process was contending for it.
    Released,
}

/// What the lock path holds, told apart three ways because a reclaim answers
/// each differently.
enum LockFile {
    Record(LockRecord),
    Absent,
    /// Bytes that are not a record this build reads.
    Unreadable,
}

/// How long a read of a lock the filesystem refuses is tried again before the
/// refusal is reported as the filesystem said it.
///
/// A refusal is not a record nobody can read. Windows refuses to open a name
/// whose deletion is pending — answering access denied rather than not found —
/// for as long as another process still has it open, and the reclaim takes its
/// entries away while its losers are reading them; what the name holds a moment
/// later is the answer. A refusal that outlasts this is not that.
const LOCK_READ_PATIENCE: std::time::Duration = std::time::Duration::from_secs(1);

fn read_lock_file(path: &Path) -> Result<LockFile> {
    let deadline = std::time::Instant::now() + LOCK_READ_PATIENCE;
    loop {
        match fs::read_to_string(path) {
            Ok(text) => {
                return Ok(match serde_json::from_str(&counted(text.len(), text)) {
                    Ok(record) => LockFile::Record(record),
                    Err(_) => LockFile::Unreadable,
                })
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(LockFile::Absent),
            Err(_) if std::time::Instant::now() < deadline => {
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            Err(e) => {
                return Err(Error::Ledger {
                    path: path.to_path_buf(),
                    source: e,
                })
            }
        }
    }
}

/// Whether the run's ownership lock may still be held by `pid` on `host`.
///
/// Every uncertainty answers `true`, because what this decides is whether that
/// process has released the run: a lock this build cannot read, and one the
/// filesystem will not open, are each a claim it cannot rule out. Only a lock
/// that is gone, or one naming another holder, says the process holds nothing.
pub(crate) fn lock_may_be_held_by(paths: &RunPaths, host: &str, pid: u32) -> bool {
    match read_lock_file(&paths.lock()) {
        Ok(LockFile::Absent) => false,
        Ok(LockFile::Record(held)) => held.host == host && held.pid == pid,
        Ok(LockFile::Unreadable) | Err(_) => true,
    }
}

/// Put this process's record where a dead holder's is, or say who got there
/// first.
///
/// Two processes that both read `dead` and both proved it gone would, each
/// writing its own record and reading it back, each be able to read its own —
/// the moment the driver of a run dies with two replies queued behind it is
/// exactly the moment two processes do that, and the run's queue was then
/// reconciled twice. So the write is never what decides. The dead record is
/// replaced by the process that **created its reclaim entry**, exclusively — a
/// file named after the dead record, so every process that proved *that* record
/// dead contends under one name and the filesystem picks one — and that process
/// re-reads the lock before it writes, so a record already put there by an
/// earlier winner is reported rather than overwritten. A loser reads the winner's
/// record — waiting up to [`RECLAIM_PATIENCE`] for it while the winner's entry
/// says it is on the way — and reports it as the holder: it never writes. A
/// loser that would **drive** the run — a takeover — waits for as long as the
/// winner lives, because what it exits with names the run's driver and the
/// lock is what says who that is. Any other loser still short of the lock past
/// that bound is told the winner is taking the run over, never that it holds
/// it, because the lock does not name it.
///
/// The entries are numbered, and a number is stepped over only when the process
/// that created it is one this host can prove is gone with the dead record still
/// in place — the shape [`Handover`] describes, keyed to one dead record. A
/// reclaimer that dies between creating its entry and writing the lock therefore
/// costs the next one a name, not the run. The winner takes the entries away
/// once its record is the lock, and never before: with the dead record gone
/// from the path, a late contender that creates a fresh entry re-reads the lock,
/// finds the winner, and reports it.
///
/// The dead record is replaced by [`write_atomic`]'s rename rather than by a
/// link, because the name is already there to replace: `rename(2)` on Linux and
/// macOS, and the replacing `MoveFileExW` or `SetFileInformationByHandle` that
/// `std::fs::rename` is on Windows, swap which complete file the name refers to,
/// so a reader finds the dead record or the winner's and never part of either.
/// A rename is not exclusive on any of the three, and needs not be here: only
/// the process that created the entry makes it.
fn reclaim(path: &Path, dead: &LockRecord, body: &str, driving: bool) -> Result<Reclaimed> {
    let key = reclaim_key(dead);
    let mut number = 1u64;
    let patience = std::time::Instant::now() + RECLAIM_PATIENCE;
    loop {
        let entry = reclaim_entry(path, &key, number);
        if create_exclusively_filled(&entry, body)? {
            // This process alone may replace `dead` — provided it is still
            // what the path holds, which is what an earlier winner changes.
            let outcome = match read_lock_file(path) {
                Ok(LockFile::Record(now)) if now == *dead => {
                    write_atomic(path, body.as_bytes(), Durability::Record).map(|()| Reclaimed::Won)
                }
                Ok(LockFile::Record(now)) => Ok(Reclaimed::HeldBy(now)),
                Ok(LockFile::Absent) => Ok(Reclaimed::Released),
                Ok(LockFile::Unreadable) => Ok(Reclaimed::Unreadable(path.to_path_buf())),
                Err(refused) => Err(refused),
            };
            // Either way this process is done contending, so the entries go: a
            // live creator's entry left behind would name it the holder of a run
            // it never took.
            for done in 1..=number {
                let _ = fs::remove_file(reclaim_entry(path, &key, done));
            }
            return outcome;
        }
        // Another process created this number. If the lock has moved on, it is
        // that process's — or its successor's — and is reported as it stands.
        // llmlint: ignore-block[changed_behavior_has_e2e] the states below are a
        // reclaimer dying, or the run being let go, between one filesystem operation
        // and the next, and no journey can place a subprocess there; the unit tests
        // beside this file put the entries in place by hand, which needs the private
        // names this file owns. What a user reaches — two replies taking one dead
        // driver's run over — is driven in `tests/e2e/driver.rs`.
        match read_lock_file(path)? {
            LockFile::Record(now) if now == *dead => {}
            LockFile::Record(now) => return Ok(Reclaimed::HeldBy(now)),
            LockFile::Absent => return Ok(Reclaimed::Released),
            LockFile::Unreadable => return Ok(Reclaimed::Unreadable(path.to_path_buf())),
        }
        // The dead record was still in place, so whoever created this number
        // is between that and writing the lock — or died there.
        match read_lock_file(&entry)? {
            LockFile::Record(reclaimer)
                if reclaimer.host == sys::hostname()
                    && !sys::process_may_be_live(reclaimer.pid) =>
            {
                number += 1;
            }
            // A live reclaimer about to write the lock: give it the moment it
            // needs, so what this process reports is the lock the run is left
            // with rather than a record the lock does not name yet.
            LockFile::Record(_) if std::time::Instant::now() < patience => {
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            // A takeover that would drive the run waits it out for as long as
            // the reclaimer lives: it exits naming whoever drives the run, so it
            // answers only once the lock names somebody — or takes the run
            // itself, by the step above, if the reclaimer dies first.
            LockFile::Record(_) if driving => {
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            // Any other claim stops waiting there. The lock still names the dead
            // holder, so the reclaimer is not named as driving the run: what is
            // known is only that it is taking the run over.
            LockFile::Record(reclaimer) => return Ok(Reclaimed::Unsettled(entry, reclaimer)),
            // Gone since the create was refused: its creator has written the
            // lock and taken the entries away. The next look at the lock
            // finds that record.
            LockFile::Absent => {}
            LockFile::Unreadable => return Ok(Reclaimed::Unreadable(entry)),
        }
        // llmlint: ignore-end[changed_behavior_has_e2e]
    }
}

/// How long a reclaim that lost to a live reclaimer waits for the winner's record
/// to be the lock before it answers that the run is part-way through a takeover.
///
/// The winner is one read and one write away from the lock, so the wait is
/// normally a few milliseconds; a loser that answered at once would leave, beside
/// a refusal naming the winner, a lock still naming the dead driver — and every
/// view reading it then calls the run undriven. The bound is for a winner stopped
/// in that window, and is a takeover's only while the winner lives: see
/// [`reclaim`].
const RECLAIM_PATIENCE: std::time::Duration = std::time::Duration::from_secs(3);

/// Create `path` exclusively, **with** `body` already in it.
///
/// One operation rather than a create followed by a write, because what a
/// contender learns from a lock or an entry is who created it, and it reads the
/// file at exactly the moment its creator would be between the two — which a
/// reader on Linux finds thousands of times in a few thousand claims, and one on
/// Windows found in the race it lost. So the body is written to a name only this
/// process uses and *linked* to `path`: the link is refused where `path` exists,
/// and where it is not refused `path` was never observable empty. `Ok(true)`
/// when this process created it, `Ok(false)` when something already had.
///
/// The link is **exclusive and atomic in one call** on every platform the merge
/// path runs: `link(2)` on Linux and macOS, which fails with `EEXIST` where the
/// name exists, and `CreateHardLinkW` on Windows, which fails with
/// `ERROR_ALREADY_EXISTS` — and on all three the name, once it appears, is a
/// second name for a file that was already complete. Neither nearer call gives
/// both: `create_new` followed by a write is exclusive and exposes the name empty
/// in between, and a rename exposes no partial file and replaces whatever holds
/// the name.
fn create_exclusively_filled(path: &Path, body: &str) -> Result<bool> {
    static NONCE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let ledger = |e: io::Error| Error::Ledger {
        path: path.to_path_buf(),
        source: e,
    };
    let mut name = path
        .file_name()
        .map(OsStr::to_os_string)
        .unwrap_or_default();
    name.push(format!(
        ".tmp.{}.{}",
        sys::pid(),
        NONCE.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    let temp = path.with_file_name(name);
    if let Err(e) = fs::write(&temp, body) {
        let _ = fs::remove_file(&temp);
        return Err(ledger(e));
    }
    let linked = match fs::hard_link(&temp, path) {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Ok(false),
        Err(e) => Err(ledger(e)),
    };
    let _ = fs::remove_file(&temp);
    linked
}

/// The name every reclaim of one dead record contends under.
///
/// Spelled from the record itself — the pid, the instant it was taken, and the
/// start token beside it — so two processes that read the same record derive the
/// same name without agreeing on anything else, and two records never share one.
fn reclaim_key(dead: &LockRecord) -> String {
    let plain =
        |text: &str| -> String { text.chars().filter(char::is_ascii_alphanumeric).collect() };
    format!(
        "{}-{}-{}",
        dead.pid,
        plain(&dead.acquired_at),
        plain(&dead.started)
    )
}

/// One numbered entry of one dead record's reclaim, beside the lock it is for.
fn reclaim_entry(path: &Path, key: &str, number: u64) -> PathBuf {
    let mut name = path
        .file_name()
        .map(OsStr::to_os_string)
        .unwrap_or_default();
    name.push(format!(".reclaim.{key}.{number}"));
    path.with_file_name(name)
}

fn locked_by(run: &str, holder: &LockRecord) -> Error {
    Error::Locked {
        run: run.to_string(),
        pid: holder.pid,
        host: holder.host.clone(),
        verb: holder.verb.clone(),
    }
}

/// What a claim refused over a lock nobody can be named as holding says, as the
/// source of the [`Error::Ledger`] that reports it.
///
/// Not an [`Error::Locked`]: that names a holding process, and the one thing
/// known here is that no process can be named. Reporting one as pid 0 sent
/// whoever read the refusal looking for a process that does not exist.
#[derive(Debug)]
struct UnreadableLock {
    run: String,
}

impl std::fmt::Display for UnreadableLock {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "run '{}' is claimed by an unreadable lock: what it holds is not a record this \
             build can read, so no process can be named as its holder",
            self.run
        )
    }
}

impl std::error::Error for UnreadableLock {}

fn unreadable_lock(path: &Path, run: &str) -> Error {
    Error::Ledger {
        path: path.to_path_buf(),
        source: io::Error::new(
            io::ErrorKind::InvalidData,
            UnreadableLock {
                run: run.to_string(),
            },
        ),
    }
}

/// What a claim refused over a run another process is part-way through taking
/// over says, as the source of the [`Error::Ledger`] that reports it.
///
/// Not an [`Error::Locked`], for the reason [`UnreadableLock`] is not: the lock
/// still names the dead holder, so no process can be named as holding the run —
/// and naming the one taking it over as its driver is a claim the lock does not
/// back.
#[derive(Debug)]
struct UnsettledClaim {
    run: String,
    taking_over: LockRecord,
}

impl std::fmt::Display for UnsettledClaim {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "run '{}' is part-way through being taken over: pid {} on {} ({}) is taking it \
             over and has not claimed the lock yet, so no process can be named as its holder",
            self.run, self.taking_over.pid, self.taking_over.host, self.taking_over.verb
        )
    }
}

impl std::error::Error for UnsettledClaim {}

fn unsettled_claim(entry: &Path, run: &str, taking_over: &LockRecord) -> Error {
    Error::Ledger {
        path: entry.to_path_buf(),
        source: io::Error::new(
            io::ErrorKind::WouldBlock,
            UnsettledClaim {
                run: run.to_string(),
                taking_over: taking_over.clone(),
            },
        ),
    }
}

/// Whether `error` refused a claim over a run no process can be named as holding
/// — a lock nobody can read, or one a live process is part-way through taking
/// over. Either is still a claim on the run, and answered as one.
pub(crate) fn is_unnamed_claim(error: &Error) -> bool {
    is_unreadable_lock(error)
        || matches!(
            error,
            Error::Ledger { source, .. }
                if source.get_ref().is_some_and(|inner| inner.is::<UnsettledClaim>())
        )
}

/// Whether `error` refused a claim over a lock nobody can be named as holding —
/// which is still a claim on the run, and answered as one.
pub(crate) fn is_unreadable_lock(error: &Error) -> bool {
    matches!(
        error,
        Error::Ledger { source, .. }
            if source.get_ref().is_some_and(|inner| inner.is::<UnreadableLock>())
    )
}

/// The gate that makes **accepting a command** and **letting the run go** two
/// things that cannot interleave.
///
/// A departing owner reads the command queue and, finding it empty, releases the
/// run; a submitter asks whether anything is driving the run and, finding one,
/// queues behind it. Interleaved, those two produce the outcome neither party
/// would accept: an envelope accepted onto the queue of a run whose owner has
/// just left. **No absence of I/O closes that** — the window is a preemption, not
/// a duration — so both parties hold this across their pair, and one of the two
/// orders happens instead.
///
/// What it deliberately does *not* guard is applying an edit: what it serializes
/// is a file read and a file remove, so a holder is never inside a subprocess, a
/// conversation or a graph fold. A party that cannot take it does neither of its
/// two things and says so.
///
/// # What arbitrates it
///
/// The gate is the **highest-numbered entry that exists**, and its holder is
/// whoever created that entry. Taking it means creating the number above the
/// highest one seen, exclusively — so two parties that looked at the same moment
/// and picked the same number meet **on one path**, where the filesystem decides:
/// exactly one create succeeds, and the other looks again and finds a live holder
/// to wait for.
///
/// That is the whole of it, and the two things it does not do are why it holds:
///
/// * **Nothing is ever numbered above a holder that is alive.** A number above
///   the top is taken only when the top's holder is one this host can prove is
///   gone, and every uncertainty — another host's entry, a body that cannot be
///   read, a listing that cannot be read — counts as alive.
/// * **No party ever removes an entry it did not create.** A dead holder's entry
///   is left exactly where it is and stepped *over*, so there is no moment at
///   which one process is deleting a file another has just taken. Stale entries
///   are the residue of a process dying inside a two-file-operation section; they
///   cost a name each and block nobody.
///
/// A name carrying its maker's own clock could do neither. Clocks disagree
/// between machines, and one process can read its own before another and write it
/// after, so a party arriving later could sort below the holder and both would
/// read themselves in. A name carrying the maker's *identity* beside the number
/// is worse still: two parties picking one number then create two different
/// paths, and the filesystem is never asked to arbitrate at all.
#[derive(Debug)]
pub(crate) struct Handover {
    /// The entry this process created, which nothing else ever removes.
    entry: PathBuf,
}

/// Where the entries live: one directory per run, beside its channel.
fn handover_entries(paths: &RunPaths) -> PathBuf {
    paths.channel("handover")
}

/// The verb a `reply` writes into a run's ownership lock while it applies what
/// the run's driver did not.
///
/// Read as well as written: it is how one reply taking a run over tells itself
/// from a driver driving it, and the two answer differently.
pub(crate) const REPLY_VERB: &str = "reply";

/// The verb a driver writes into a run's ownership lock while it drives it.
pub(crate) const DRIVE_VERB: &str = "drive";

/// How long a party waits for a **live holder** before refusing.
///
/// A bound on patience and never a licence: what waits it out is a peer inside a
/// section of two file operations, so reaching it means something is wrong with
/// that peer rather than that the wait is over. Time establishes nothing about
/// whether a holder is still inside — a live process can be stopped for as long
/// as anyone likes — so the answer here is that the gate was **not taken**, and
/// every caller's job is to do nothing that needed it.
const HANDOVER_PATIENCE: std::time::Duration = std::time::Duration::from_secs(30);

/// How many times one attempt will lose the race for a number before it reports
/// the gate untaken.
const NUMBERS_TRIED: usize = 1_000;

// llmlint: ignore-block[changed_behavior_has_e2e] what a journey can drive of this is
// driven: `driver::an_edit_that_cannot_be_gated_is_refused_and_nothing_reaches_the_queue`
// and `driver::a_driver_that_cannot_be_gated_on_its_way_out_leaves_the_run_claimed` are
// real runs meeting a gate this host cannot take. What no journey can drive is which party
// is inside the section when the other arrives, or which of two writes lands first: both
// are decided in microseconds inside two processes, and no CLI input places anything
// there. Those are driven instead by the cases beside this code in `tests` — two parties
// that looked at one gate, an arrival while another is inside, a holder this host knows is
// gone, and three it cannot account for — and from both sides at once by
// `engine::tests::a_submission_either_reaches_the_departing_owners_queue_or_finds_the_run_free`.
impl Handover {
    /// Hold the gate for this run, or report that this process is not inside it.
    pub(crate) fn hold(paths: &RunPaths) -> Result<Self> {
        Self::hold_within(paths, HANDOVER_PATIENCE)
    }

    /// The same, with the patience stated — which is how a test drives a
    /// contention that outlasts it without waiting out the shipped bound.
    pub(crate) fn hold_within(paths: &RunPaths, patience: std::time::Duration) -> Result<Self> {
        let dir = handover_entries(paths);
        fs::create_dir_all(&dir).map_err(|e| not_taken(&paths.run, &e.to_string()))?;
        let host = sys::hostname();
        let deadline = std::time::Instant::now() + patience;
        for _ in 0..NUMBERS_TRIED {
            let top = highest_entry_in(&dir).map_err(|e| not_taken(&paths.run, &e.to_string()))?;
            // Somebody holds the gate, so far as this process can establish —
            // and everything it cannot establish counts as somebody.
            if top.is_some_and(|top| !holder_is_gone(&dir, top, &host)) {
                if std::time::Instant::now() >= deadline {
                    return Err(not_taken(
                        &paths.run,
                        &format!(
                            "it has been held for {}s by a party this process cannot show \
                             has gone",
                            patience.as_secs()
                        ),
                    ));
                }
                std::thread::sleep(std::time::Duration::from_millis(5));
                continue;
            }
            // A gate numbered to the ceiling is one nothing can be taken above,
            // which is the refusal every other way of not getting in gives rather
            // than a number that wraps. It is also what an entry this build
            // cannot place reads as, so this is the arm that answers those.
            let Some(below) = top.unwrap_or(0).checked_add(1).map(|_| top.unwrap_or(0)) else {
                return Err(not_taken(
                    &paths.run,
                    "its order is at the highest number this build can write",
                ));
            };
            match Self::take_above(paths, &dir, below, sys::pid(), &host)? {
                Some(held) => return Ok(held),
                // The number went to somebody else between the look and the
                // write, which is the race this shape exists to arbitrate: look
                // again, and find the party that won it.
                None => continue,
            }
        }
        Err(not_taken(
            &paths.run,
            &format!("{NUMBERS_TRIED} numbers in its order were taken while this process looked"),
        ))
    }

    /// One attempt to take the number above `observed`, as `pid` of `host`.
    ///
    /// `None` where another party took that number first — which is the whole
    /// arbitration, and is why the number alone names the file: two parties that
    /// looked at the same moment write to **one path**, and the filesystem says
    /// which of them holds it. The identity goes in the body, where it tells a
    /// later waiter whether this holder is still there; in the name it would give
    /// each party a path of its own and arbitrate nothing.
    ///
    /// Takes the identity rather than reading it, so that a test can be two
    /// parties that looked at one gate.
    fn take_above(
        paths: &RunPaths,
        dir: &Path,
        observed: u64,
        pid: u32,
        host: &str,
    ) -> Result<Option<Self>> {
        let entry = dir.join(entry_named(observed + 1));
        let mut file = match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&entry)
        {
            Ok(file) => file,
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => return Ok(None),
            Err(e) => return Err(not_taken(&paths.run, &e.to_string())),
        };
        use std::io::Write;
        if let Err(e) = file.write_all(body_of_entry(pid, host).as_bytes()) {
            // An entry whose body never landed is one no waiter can read an
            // identity out of, and so one they all wait on for ever. It goes with
            // the attempt that failed to write it — this process created it, so
            // this process is the one that may.
            drop(file);
            let _ = fs::remove_file(&entry);
            return Err(not_taken(&paths.run, &e.to_string()));
        }
        Ok(Some(Self { entry }))
    }
}

// llmlint: ignore-end[changed_behavior_has_e2e]

/// The highest-numbered entry in the gate, or `None` where nobody is in it.
///
/// A name outside the shape [`entry_named`] writes is **not** passed over: it is
/// a claim this build cannot read, and the answer to a claim it cannot read is
/// the same as to one it can — somebody is in there. So it reports the highest
/// number it did read, and [`holder_is_gone`] answers that such a holder is not
/// one this host can show has gone.
fn highest_entry_in(dir: &Path) -> Result<Option<u64>> {
    let listing = fs::read_dir(dir).map_err(|e| Error::Ledger {
        path: dir.to_path_buf(),
        source: e,
    })?;
    let mut highest: Option<u64> = None;
    let mut a_name_this_build_did_not_write = false;
    for entry in listing {
        let name = entry
            .map_err(|e| Error::Ledger {
                path: dir.to_path_buf(),
                source: e,
            })?
            .file_name();
        match number_of_entry(Path::new(&name)) {
            Some(number) => highest = Some(highest.map_or(number, |high: u64| high.max(number))),
            None => a_name_this_build_did_not_write = true,
        }
    }
    match (highest, a_name_this_build_did_not_write) {
        // Something is in the gate that this build cannot place. It is not
        // stepped over: `u64::MAX` is a holder no number can be taken above and
        // no host can show has gone, so every party waits and then refuses.
        (_, true) => Ok(Some(u64::MAX)),
        (highest, false) => Ok(highest),
    }
}

/// Whether the holder of entry `number` is one **this host** can prove is gone.
///
/// Every uncertainty answers `false`, because the only thing this decides is
/// whether a party may number itself above that holder: a body it cannot read, an
/// identity it cannot parse, and an entry another host wrote are each a holder it
/// cannot rule out. A pid is only the host that issued it to judge.
fn holder_is_gone(dir: &Path, number: u64, this_host: &str) -> bool {
    let Ok(body) = fs::read_to_string(dir.join(entry_named(number))) else {
        return false;
    };
    let Some((pid, host)) = identity_of_body(&body) else {
        return false;
    };
    host == this_host && !sys::process_may_be_live(pid)
}

/// One entry's name: the number it holds in the gate's order, and nothing else.
///
/// **Nothing else on purpose.** The name is the path two parties picking the same
/// number contend on, so anything in it that differs between them — an identity,
/// a clock reading — would give each a path of its own and leave the race
/// unarbitrated.
fn entry_named(number: u64) -> String {
    format!("{number:020}")
}

/// The number an entry's name holds, or `None` for a name outside that shape.
fn number_of_entry(entry: &Path) -> Option<u64> {
    let name = entry.file_name()?.to_str()?;
    (name.len() == 20 && name.bytes().all(|byte| byte.is_ascii_digit()))
        .then(|| name.parse().ok())
        .flatten()
}

/// What an entry carries: who holds it, for a waiter deciding whether they are
/// still there, and for an operator reading one left behind.
fn body_of_entry(pid: u32, host: &str) -> String {
    format!("{pid} {host}")
}

/// The identity an entry's body carries, or `None` for a body this build cannot
/// read — which is a holder it cannot show has gone.
fn identity_of_body(body: &str) -> Option<(u32, &str)> {
    let (pid, host) = body.trim().split_once(' ')?;
    Some((pid.parse().ok()?, host))
}

/// The one answer a party that is not inside the gate gets, whatever kept it
/// out: what it must not do, and why.
fn not_taken(run: &str, because: &str) -> Error {
    Error::Refused(format!(
        "the handover gate of run '{run}' could not be taken, so nothing was accepted onto \
         its command queue and nothing was released: {because}. This process is not inside \
         the gate, and going on without it is what would let an edit be accepted by a run \
         whose owner has already left"
    ))
}

impl Drop for Handover {
    /// Takes away the entry this process created, and never another's.
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.entry);
    }
}

/// The run's ownership lock, released when this value is dropped.
///
/// The process driving a run is the only writer of its graph and its journal's
/// graph records, and this is what makes that true across processes: the lock
/// file is created exclusively, so a second writer loses the race rather than
/// interleaving with the first.
#[derive(Debug)]
pub struct OwnershipLock {
    path: PathBuf,
    /// Whether this value still holds the lock. A lock released by hand does
    /// not release again on drop.
    held: bool,
}

impl OwnershipLock {
    /// Take the run's lock, or report who holds it.
    ///
    /// A lock whose holder this host can prove is gone is reclaimed: a driver
    /// that died mid-run must not leave its run unwritable forever, which is
    /// the state `adopt` exists to recover from.
    pub fn acquire(paths: &RunPaths, verb: &str) -> Result<Self> {
        let path = paths.lock();
        claim_or_report_the_holder(&path, &paths.run, verb)?;
        Ok(Self { path, held: true })
    }

    /// Release the lock now rather than at the end of the scope.
    pub fn release(mut self) {
        self.remove();
    }

    /// Stop holding the lock **without** releasing the run.
    ///
    /// What a writer does when it cannot hand the run over safely: releasing it
    /// there is the one thing that would let an edit be accepted by a run whose
    /// owner has gone, and this leaves the claim standing instead. The record
    /// then names a process that is about to end, which the next writer reclaims
    /// on the spot — so the run is recovered by the same path that recovers one
    /// whose driver died, rather than by nothing.
    pub(crate) fn abandon(mut self) {
        self.held = false;
    }

    fn remove(&mut self) {
        if self.held {
            let _ = fs::remove_file(&self.path);
            self.held = false;
        }
    }
}

impl Drop for OwnershipLock {
    fn drop(&mut self) {
        self.remove();
    }
}

/// One live dispatch's claim on the process it is running in.
///
/// The registry answers a question neither the launch record nor the ownership
/// lock can: *what is this run actually running, and where*. Both of those name
/// a **driver**, and a driver is not the work — it starts the work, and when it
/// dies the work it started is reparented away and outlives it, findable by
/// nothing that descends from a pid either record holds. That is a live dispatch
/// a stop cannot reach and an operator is told is over.
///
/// Written by the machine running the dispatch, which is the one that knows
/// which process the work is in, and removed when that dispatch ends. Every
/// field is required, the stamp included: a record that cannot prove its own pid
/// is not a weaker entry but an unusable one, and the type is what stops one
/// being written or read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DispatchRecord {
    /// The node this dispatch is running.
    pub node: String,
    /// The process the work is running in.
    pub pid: u32,
    /// The host that pid is meaningful on.
    pub host: String,
    /// When the dispatch was recorded.
    pub dispatched_at: String,
    /// That process's own start token, as [`sys::process_start_token`] read it
    /// when the dispatch started.
    ///
    /// The same proof, and for the same reason, as the ownership lock's: the pid
    /// says *which* process and this says it is still that one. A record outlives
    /// the driver that wrote it — that is the case it exists for — so by the time
    /// anything reads it the host may have handed the pid to a stranger, and a
    /// teardown aimed at that would end work this run never started.
    pub started: String,
}

impl DispatchRecord {
    /// Whether this entry is one a reader may act on.
    ///
    /// An empty stamp parses and proves nothing, which is the one state the
    /// field's type cannot rule out. A registry holding one cannot say whether
    /// the pid beside it is still this run's work, and *cannot say* is the answer
    /// this registry exists to stop being read as *nothing is running*.
    fn is_usable(&self) -> bool {
        !self.started.trim().is_empty()
    }
}

/// A dispatch's entry in the registry, removed when this value is dropped.
///
/// RAII for the same reason [`OwnershipLock`] is: a dispatch ends in more ways
/// than it settles, and every one of them drops this. The single ending that
/// leaves the entry behind is the process itself dying, which is exactly when a
/// stop needs it.
#[derive(Debug)]
pub struct DispatchClaim {
    path: PathBuf,
    /// What this claim recorded, so it removes its **own** entry and never a
    /// later dispatch's: the host reissues pids, and a record keyed by one is
    /// only this dispatch's while the process behind it is.
    started: String,
}

impl Drop for DispatchClaim {
    fn drop(&mut self) {
        let ours = read_json_opt::<DispatchRecord>(&self.path)
            .is_some_and(|held| held.started == self.started);
        if ours {
            let _ = fs::remove_file(&self.path);
        }
    }
}

/// Record that this run is running `node` in `pid`, on this host, or refuse.
///
/// A **trust boundary**, not bookkeeping. The registry is the only record of
/// where a run's work actually is, so a dispatch this run cannot register is a
/// process nothing will ever find: not the operator reading a view, and not the
/// `stop` they run when they need the work to end. Continuing anyway would buy
/// one dispatch at the price of the guarantee every later stop rests on — so the
/// caller is given the failure and ends the dispatch with it.
///
/// Two ways to fail, and both are refusals rather than empty entries. A host that
/// will not say when `pid` started leaves nothing that could prove the pid is
/// still this process, and an entry a reader cannot act on is one that would make
/// a later stop refuse instead. A write that did not land — or landed as
/// something other than what was written — is the same absence with a file in the
/// way, so what was written is read back before the claim is handed over.
pub fn claim_dispatch(paths: &RunPaths, node: &str, pid: u32) -> Result<DispatchClaim> {
    // Unique for the life of this process, which is what separates two dispatches
    // running inside it. Across processes the pid separates them, and across a
    // pid this host has reissued the stamp does.
    static CLAIMED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let claim = CLAIMED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let Some(started) = sys::process_start_token(pid) else {
        return Err(Error::Refused(format!(
            "run '{}': node '{node}': this host will not say when pid {pid} started, so its \
             dispatch cannot be recorded as running there and nothing could prove that pid is \
             still this run's work",
            paths.run
        )));
    };
    let record = DispatchRecord {
        node: node.to_string(),
        pid,
        host: sys::hostname(),
        dispatched_at: sys::now_rfc3339(),
        started: started.recorded().to_string(),
    };
    let path = paths.dispatch(pid, claim);
    write_dispatch(paths, &path, claim, &record)?;
    // Read back through the same reader a stop uses, because what this promises
    // its caller is not that a write returned but that the registry now holds an
    // entry that reader will act on.
    //
    // llmlint: ignore-block[changed_behavior_has_e2e] a write that lands as something other
    // than what was written is a filesystem lying to a process, not anything a user can type
    // or a suite can arrange: every fault a journey *can* set — no directory, a file where
    // one has to be, an entry rewritten afterwards — fails earlier, in branches
    // `a_dispatch_this_run_cannot_record_is_refused_and_does_not_run` and
    // `stopping_a_run_whose_registry_cannot_be_read_refuses_and_leaves_the_run_retryable`
    // drive end to end. What this arm adds is that the promise is checked rather than
    // assumed, and `a_dispatch_the_registry_cannot_record_is_refused` holds the refusal it
    // produces against the real filesystem.
    match read_json::<DispatchRecord>(&path) {
        Ok(held) if held == record => Ok(DispatchClaim {
            path,
            started: record.started,
        }),
        Ok(_) | Err(_) => Err(Error::Refused(format!(
            "run '{}': node '{node}': its dispatch in pid {pid} was written to {} and did not \
             read back as itself, so the run cannot say where that work is",
            paths.run,
            path.display()
        ))),
    } // llmlint: ignore-end[changed_behavior_has_e2e]
}

/// Write one registry entry so no reader can catch it half-written.
///
/// Renamed into the registry from a temporary **outside** it, which is the whole
/// difference from [`write_atomic`]: every file in that directory is an entry a
/// reader acts on, and a reader is now entitled to fail on one it cannot read. A
/// temporary written beside its target would be a half-written entry in the set,
/// and a `stop` racing a dispatch would refuse over this crate's own scratch.
fn write_dispatch(
    paths: &RunPaths,
    path: &Path,
    claim: u64,
    record: &DispatchRecord,
) -> Result<()> {
    let body = serde_json::to_string_pretty(record)
        .map_err(|e| Error::Invalid(format!("{}: {e}", path.display())))?;
    let ledger = |at: &Path| {
        let at = at.to_path_buf();
        move |source: io::Error| Error::Ledger { path: at, source }
    };
    fs::create_dir_all(paths.dispatches()).map_err(ledger(&paths.dispatches()))?;
    // Named from the claim as well as the process, for the reason
    // [`RunPaths::dispatch`] gives: two dispatches inside one process would
    // otherwise write one another's temporary, and a reader is entitled to fail
    // on an entry it cannot parse.
    let temp = paths
        .dir
        .join(format!("dispatch-{}-{claim}.tmp", record.pid));
    fs::write(&temp, body.as_bytes()).map_err(ledger(&temp))?;
    fs::rename(&temp, path).map_err(ledger(path))
}

/// Every dispatch this run has recorded, in pid order — or why this build cannot
/// say.
///
/// Errors are **preserved**, never flattened into an empty registry, and that is
/// this reader's whole job. "Nothing is registered" and "what is registered
/// cannot be read" are opposite answers for the caller that acts on them: the
/// first says a run has no work running, and the second says nobody knows — and a
/// stop that read the second as the first would report a run ended over work it
/// never looked for. So a registry that is not there, a directory this host will
/// not enumerate, an entry that cannot be read, one carrying a field this build
/// does not know, and one whose stamp proves nothing are all failures with the
/// path that caused them.
///
/// An entry that was listed and is gone when it is read is the one exception: its
/// dispatch ended and took its record with it, so there is nothing left to name.
///
/// Ordered because a caller acts on them — a teardown signals what they name —
/// and a directory listing comes in whatever order the host gives.
pub fn dispatches_of(paths: &RunPaths) -> Result<Vec<DispatchRecord>> {
    let registry = paths.dispatches();
    let listed = fs::read_dir(&registry).map_err(|source| Error::Ledger {
        path: registry.clone(),
        source,
    })?;
    let mut found = Vec::new();
    for entry in listed {
        // llmlint: ignore-block[changed_behavior_has_e2e] an enumeration that fails *part way* is
        // the host withdrawing a directory it has already begun to list — a condition no
        // portable journey can set, and one this reader answers exactly as it answers the
        // directory it could not open at all, which
        // `stopping_a_run_whose_registry_cannot_be_read_refuses_and_leaves_the_run_retryable`
        // drives end to end for both the missing registry and the entry it cannot read.
        let entry = entry.map_err(|source| Error::Ledger {
            path: registry.clone(),
            source,
        })?; // llmlint: ignore-end[changed_behavior_has_e2e]
        let held: DispatchRecord = match read_json(&entry.path()) {
            Err(Error::Ledger { source, .. }) if source.kind() == io::ErrorKind::NotFound => {
                continue
            }
            read => read?,
        };
        if !held.is_usable() {
            return Err(Error::Invalid(format!(
                "{}: the dispatch it records carries no start token, so nothing says pid {} is \
                 still this run's work",
                entry.path().display(),
                held.pid
            )));
        }
        found.push(held);
    }
    found.sort_by_key(|held| held.pid);
    Ok(found)
}

/// A start stamp a record carried: never blank, because a blank one proves
/// nothing about any process — the same reading the registry gives one.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub(crate) struct Stamp(String);

impl Stamp {
    /// The stamp a record carried, where it carried one.
    pub(crate) fn of(recorded: &str) -> Option<Self> {
        (!recorded.trim().is_empty()).then(|| Self(recorded.to_string()))
    }

    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for Stamp {
    type Error = String;

    fn try_from(recorded: String) -> std::result::Result<Self, String> {
        Self::of(&recorded).ok_or_else(|| "a blank start stamp names no process".to_string())
    }
}

impl From<Stamp> for String {
    fn from(stamp: Stamp) -> Self {
        stamp.0
    }
}

/// Which of a run's records named a process.
///
/// Each is named by what its record fixed when it was written, never by what the
/// pid it names is now, because a reissue is that pid naming another process:
/// the launch record and the lock by the pid they were written for, and a
/// dispatch by that pid, its node and the instant it was recorded. The pid is
/// what makes a claim one process — two dispatches of one node can be recorded
/// in one millisecond, and one driver process can hold several entries, so only
/// entries naming the same pid under the same stamp share a claim, and those
/// name the same process.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub(crate) enum ClaimedBy {
    /// The launch record, naming its driver.
    LaunchRecord { pid: u32 },
    /// The ownership lock, naming its holder.
    OwnershipLock { pid: u32 },
    /// One dispatch's registry entry.
    ///
    /// `pid` is required rather than optional-when-empty, and that is the
    /// compatibility decision: a line without it could only be read as naming
    /// every pid, which is the collision it was added to end, or none, which is
    /// what refusing the line already does. A refused line leaves the claim
    /// judged on its stamp alone, as it was before this record existed.
    Dispatch {
        pid: u32,
        node: String,
        dispatched_at: String,
    },
}

/// One line of [`RunPaths::ended`]: a process a teardown of this run proved and
/// then saw end, as the claim that named it and the stamp that proved it.
///
/// Strict on read like every record here, so a line a newer or foreign writer
/// left does not parse; [`ended_by_teardown`] says what that costs.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Ended {
    pub claim: ClaimedBy,
    pub started: Stamp,
}

/// Record that a teardown of this run ended each of `ended`.
///
/// Why a teardown keeps this at all: the records that name a run's processes
/// outlive them. A dispatch's registry entry is removed by the dispatch's own
/// thread, and a teardown ends the driver that thread lives in, so the entry is
/// left naming a pid the host is free to hand on — and Windows does, within
/// seconds. The next stop or shutdown then meets a live pid whose stamp disagrees
/// with the record, and with nothing else to go on it has to decline it as a
/// claim it cannot place. This is the something else: *this run ended that
/// process*, which is what makes a later stranger on its pid a reissue rather
/// than a record gone wrong.
pub(crate) fn record_ended(paths: &RunPaths, ended: &[Ended]) -> Result<()> {
    for one in ended {
        let line = serde_json::to_string(one)
            .map_err(|e| Error::Invalid(format!("{}: {e}", paths.ended().display())))?;
        append_line_healed(&paths.ended(), &line)?;
    }
    Ok(())
}

/// Every claim a teardown of this run recorded as having ended, with the stamp
/// it proved.
///
/// The claim as well as the stamp, because a stamp names only when a process
/// started: two dispatches can start in one clock tick, and a later driver can
/// carry an ended one's stamp at another pid.
///
/// Read toward *not ended*, never the other way: a record that is not there, a
/// file this host will not read, and a line that does not parse all leave a
/// claim to be judged on its stamp alone, which is exactly what a teardown did
/// before this record existed. So a read that fails is said on stderr and costs
/// only the difference this record makes.
pub(crate) fn ended_by_teardown(paths: &RunPaths) -> std::collections::BTreeSet<Ended> {
    let path = paths.ended();
    match fs::read_to_string(&path) {
        Ok(text) => text
            .lines()
            .filter_map(|line| serde_json::from_str::<Ended>(line).ok())
            .collect(),
        Err(why) if why.kind() == io::ErrorKind::NotFound => std::collections::BTreeSet::new(),
        Err(why) => {
            eprintln!(
                "onepipeline: run '{}': {} could not be read — {why}; a pid a teardown of \
                 this run already ended is judged on its stamp alone",
                paths.run,
                path.display()
            );
            std::collections::BTreeSet::new()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{body_of_entry, entry_named, identity_of_body, number_of_entry, Handover};
    use std::time::Duration;

    /// A run directory of this test's own, emptied first.
    fn gate_scratch(name: &str) -> RunPaths {
        let dir = std::env::temp_dir().join(format!("onepipeline-gate-{name}-{}", sys::pid()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("channel")).expect("a run directory");
        RunPaths {
            run: name.to_owned(),
            dir,
        }
    }

    /// Every entry the gate is holding, by number.
    fn entries_in(paths: &RunPaths) -> Vec<u64> {
        let mut numbers: Vec<u64> = std::fs::read_dir(paths.channel("handover"))
            .expect("the gate's entries")
            .filter_map(|entry| number_of_entry(std::path::Path::new(&entry.ok()?.file_name())))
            .collect();
        numbers.sort_unstable();
        numbers
    }

    /// **Two parties that looked at the same gate do not both enter it.**
    ///
    /// This is the interleaving no ordering by name survives and no sequential
    /// test reaches: both parties look while the gate is empty, and only then
    /// does either write. A name carrying its maker's identity beside the number
    /// gives each of them a path of its own — so both creates succeed, both are
    /// numbered 1, and whichever sorts lower reads itself in while the other is
    /// already inside. The number alone is the name here, so the two meet on one
    /// path and the filesystem says which of them holds it.
    ///
    /// The identities are the test's rather than this process's, because one
    /// process cannot be two — and it is exactly two *identities* picking one
    /// number that the broken shape let through.
    #[test]
    fn two_parties_that_looked_at_the_same_gate_do_not_both_enter_it() {
        let paths = gate_scratch("looked-together");
        let dir = paths.channel("handover");
        std::fs::create_dir_all(&dir).expect("the gate's entries");

        // Both look, and both see a gate nobody is in. Neither has written yet:
        // this is the moment the second party is paused in.
        let the_first_looked = super::highest_entry_in(&dir).expect("the gate reads");
        let the_second_looked = super::highest_entry_in(&dir).expect("the gate reads");
        assert_eq!((the_first_looked, the_second_looked), (None, None));

        let first = Handover::take_above(&paths, &dir, 0, 200, "this-host")
            .expect("the first party's write is answered")
            .expect("the first party takes the gate");
        let second = Handover::take_above(&paths, &dir, 0, 100, "this-host")
            .expect("the second party's write is answered");

        assert!(
            second.is_none(),
            "two parties took the same number, so both are inside the gate: {:?}",
            entries_in(&paths)
        );
        assert_eq!(
            entries_in(&paths),
            vec![1],
            "the gate holds an entry no party is accountable for"
        );
        // And the party that lost the race finds a holder rather than a way in.
        Handover::hold_within(&paths, Duration::from_millis(50))
            .expect_err("the gate another party is inside is not taken");

        drop(first);
        std::fs::remove_dir_all(&paths.dir).ok();
    }

    /// **A party arriving while another is inside is numbered above it**, and a
    /// holder nothing can show has gone is never stepped over.
    #[test]
    fn a_party_arriving_while_another_is_inside_does_not_get_in() {
        let paths = gate_scratch("late-arrival");
        let inside = Handover::hold(&paths).expect("this thread is inside the gate");
        assert_eq!(entries_in(&paths), vec![1]);

        Handover::hold_within(&paths, Duration::from_millis(50))
            .expect_err("a gate another party is inside is not taken");
        assert_eq!(
            entries_in(&paths),
            vec![1],
            "an arrival numbered itself over a holder that is alive"
        );

        // And once the holder lets go, the next party is let in — above the
        // entry it left, never in place of it.
        drop(inside);
        let next = Handover::hold(&paths).expect("the gate is free once its holder lets go");
        drop(next);
        std::fs::remove_dir_all(&paths.dir).ok();
    }

    /// A holder this host can prove is gone is **stepped over**, not removed.
    ///
    /// Removing it is what would let one party delete a file another has just
    /// taken; the number above it is free, so nothing needs to be removed. The
    /// entry a process that died inside the section leaves behind costs a name
    /// and blocks nobody.
    #[test]
    fn a_holder_this_host_knows_is_gone_is_stepped_over_rather_than_removed() {
        let paths = gate_scratch("holder-gone");
        let dir = paths.channel("handover");
        std::fs::create_dir_all(&dir).expect("the gate's entries");
        std::fs::write(dir.join(entry_named(1)), body_of_entry(0, &sys::hostname()))
            .expect("the entry a holder that died left behind");

        let held = Handover::hold_within(&paths, Duration::from_millis(50))
            .expect("a gate whose holder is gone is taken");
        assert_eq!(
            entries_in(&paths),
            vec![1, 2],
            "the entry of the holder that is gone was removed rather than stepped over"
        );
        // And it is a gate like any other once taken.
        Handover::hold_within(&paths, Duration::from_millis(50))
            .expect_err("the gate is held, so a second party is refused");
        drop(held);
        std::fs::remove_dir_all(&paths.dir).ok();
    }

    /// A holder this host **cannot** show has gone is waited on, whatever it is.
    ///
    /// Another host's pid, a body this build cannot read, and a name outside the
    /// shape it writes are each a claim it cannot rule out — and the answer to a
    /// claim it cannot rule out is the one it gives a live holder.
    #[test]
    fn a_holder_this_host_cannot_account_for_is_waited_on_rather_than_stepped_over() {
        for (what, name, body) in [
            (
                "another host's",
                entry_named(1),
                body_of_entry(0, "somewhere-else"),
            ),
            (
                "an unreadable body",
                entry_named(1),
                "not an identity".to_owned(),
            ),
            (
                "a name from outside this build",
                "handover.lock".to_owned(),
                String::new(),
            ),
        ] {
            let paths = gate_scratch("holder-unknown");
            let dir = paths.channel("handover");
            std::fs::create_dir_all(&dir).expect("the gate's entries");
            std::fs::write(dir.join(&name), &body).expect("the entry is written");

            Handover::hold_within(&paths, Duration::from_millis(50))
                .err()
                .unwrap_or_else(|| {
                    panic!("a gate held by {what} was taken, so two parties are inside it")
                });
            std::fs::remove_dir_all(&paths.dir).ok();
        }
    }

    /// The entry's name and body are written by one pair of functions and read by
    /// another, so the two are held to each other here rather than by a reader
    /// noticing.
    #[test]
    fn a_gate_entrys_name_carries_its_number_and_its_body_the_holder() {
        assert_eq!(
            number_of_entry(std::path::Path::new(&entry_named(1))),
            Some(1)
        );
        assert_eq!(
            identity_of_body(&body_of_entry(4242, "a-host")),
            Some((4242, "a-host"))
        );
        // Numbers compare as text in the order they are handed out, which is what
        // makes the highest entry the holder.
        assert!(entry_named(2) > entry_named(1));
        assert!(entry_named(10) > entry_named(2));
        assert!(entry_named(u64::MAX) > entry_named(1_000_000));

        // A name or a body this build did not write is read as neither.
        for stranger in [
            "handover.lock",
            "1",
            "0000000000000000000x",
            "-0000000000000000001",
        ] {
            assert_eq!(
                number_of_entry(std::path::Path::new(stranger)),
                None,
                "'{stranger}' was read as a name this build wrote"
            );
        }
        for stranger in ["", "notanumber a-host", "4242"] {
            assert_eq!(
                identity_of_body(stranger),
                None,
                "'{stranger}' was read as an identity this build wrote"
            );
        }
    }

    use super::*;

    /// A line of the ended record whose stamp is blank, or that names no claim,
    /// is refused at the parse, so no reader can hold it as a process that ended.
    #[test]
    fn an_ended_line_with_a_blank_stamp_no_claim_or_a_pidless_dispatch_does_not_parse() {
        let whole = r#"{"claim":{"launch-record":{"pid":7}},"started":"linux-proc-stat:1"}"#;
        assert!(
            serde_json::from_str::<Ended>(whole).is_ok(),
            "a whole line was refused"
        );
        for refused in [
            r#"{"claim":{"launch-record":{"pid":7}},"started":""}"#,
            r#"{"claim":{"launch-record":{"pid":7}},"started":"   "}"#,
            r#"{"started":"linux-proc-stat:1"}"#,
            r#"{"claim":{"a-record-this-build-does-not-know":{}},"started":"linux-proc-stat:1"}"#,
            // A dispatch named without the pid its entry was written for, as an
            // earlier build of this record wrote it: it names no one process.
            r#"{"claim":{"dispatch":{"node":"build","dispatched_at":"2026-09-25T00:00:00.000Z"}},"started":"linux-proc-stat:1"}"#,
        ] {
            assert!(
                serde_json::from_str::<Ended>(refused).is_err(),
                "{refused} was read as a process that ended"
            );
        }
    }

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("onepipeline-ledger-{name}-{}", sys::pid()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("a scratch root");
        dir
    }

    /// The record a launch that declared no filters writes is the record every
    /// build before the block existed wrote.
    ///
    /// Checked at the wire rather than through the types: `Filters::default()`
    /// and an explicit `"filters": {}` are the same value in Rust whatever the
    /// serializer does, but writing the empty block out would make a record this
    /// build wrote unreadable to a build that predates the field — which is the
    /// one thing an added field must not do — and would have every reader
    /// branching on a key that is always present and usually meaningless.
    #[test]
    fn a_launch_that_declared_no_filters_writes_the_record_it_always_wrote() {
        let record = LaunchRecord {
            filters: Filters::default(),
            ..a_record()
        };
        let text = serde_json::to_string(&record).expect("it serialises");
        assert!(
            !text.contains("filters"),
            "an empty filters block reached the record: {text}"
        );
        assert_eq!(
            serde_json::from_str::<LaunchRecord>(&text).expect("it re-parses"),
            record
        );

        // Which is the same thing as saying a record written *before* the field
        // existed still reads, as the launch it was: nothing filtered, and the
        // shipped profiles to read through. Spelled as its own document rather
        // than inferred from the omission above, because that is the file on
        // disk this build has to keep opening.
        let older = serde_json::json!({
            "run_id": "demo",
            "plan": "plan.json",
            "node_graph": "graphs/node-scope.yaml",
            "launcher": "claude-code",
            "session": "a-session",
            "pid": 1,
            "host": "h",
            "started_at": "2026-08-15T00:00:00.000Z",
            "heartbeat_interval": 1800,
        });
        let read: LaunchRecord =
            serde_json::from_value(older).expect("a record predating the field still reads");
        assert!(read.filters.is_empty());
    }

    /// A record that *did* declare filters carries every one of them back.
    #[test]
    fn a_launchs_filters_survive_the_record_they_are_retained_in() {
        let declared = Filters {
            agentgraph: Some(
                crate::filter::EventFilter::parse(r#"{"exclude": [{"kind": "turn-*"}]}"#)
                    .expect("a filter"),
            ),
            vcs: Some(
                crate::filter::EventFilter::parse(r#"{"include": [{"kind": "gate-*"}]}"#)
                    .expect("a filter"),
            ),
            profiles: [(
                "planner".to_string(),
                crate::filter::EventFilter::parse(r#"{"include": [{"source": "pipeline"}]}"#)
                    .expect("a filter"),
            )]
            .into_iter()
            .collect(),
        };
        let record = LaunchRecord {
            filters: declared.clone(),
            ..a_record()
        };
        let text = serde_json::to_string(&record).expect("it serialises");
        let read: LaunchRecord = serde_json::from_str(&text).expect("it re-parses");
        assert_eq!(read.filters, declared);
        assert_eq!(read, record);
    }

    /// A launch record holding a label value past 64 characters declares version 2, and the
    /// checked-in golden is exactly what this build writes for one.
    #[test]
    fn a_version_2_launch_record_is_the_golden_and_round_trips_byte_for_byte() {
        const GOLDEN: &str = include_str!("../tests/golden/launch-v2.json");
        let read: LaunchRecord = serde_json::from_str(GOLDEN).expect("version 2 reads");
        assert_eq!(read.schema_version, Some(LAUNCH_LONG_LABEL_SCHEMA_VERSION));
        assert_eq!(read.schema_version, launch_version_for(&read.labels));
        assert_eq!(read.labels["parent"].chars().count(), MAX_RUN_ID_CHARS);
        assert_eq!(
            serde_json::to_string_pretty(&read)
                .expect("it serialises")
                .trim(),
            GOLDEN.trim(),
            "launch.json version 2 changed shape. If that was deliberate, bump its version \
             and update tests/golden/launch-v2.json together"
        );
        assert_eq!(
            launch_version_for(&BTreeMap::from([("parent".into(), "r".repeat(64))])),
            None
        );
    }

    /// A launch record with nothing said about its events.
    fn a_record() -> LaunchRecord {
        LaunchRecord {
            schema_version: None,
            run_id: "demo".into(),
            project: "plans:demo".into(),
            labels: Default::default(),
            group: None,
            project_origin: None,
            launched_by: None,
            dir: PathBuf::from("/tmp/launch"),
            graph: String::new(),
            graph_run: String::new(),
            observer_runs: Vec::new(),
            observer_ending: String::new(),
            node_graph: "graphs/node-scope.yaml".into(),
            pr_author_graph: String::new(),
            review_reply_graph: String::new(),
            node_validator: String::new(),
            envelope_reviewer: String::new(),
            launcher: "claude-code".into(),
            session: "a-session".into(),
            pid: 1,
            host: "h".into(),
            started: "Fri Aug 15 00:00:00 2026".into(),
            started_at: sys::now_rfc3339(),
            heartbeat_interval: 1_800,
            writeback_item_budget: 10,
            success_hook: "./scripts/follow-up.sh".into(),
            failure_hook: "./scripts/report-failure.sh".into(),
            hook_timeout: 45,
            dispatch_env_hook: "./scripts/dispatch-env.sh".into(),
            dispatch_env_hook_timeout: 20,
            dag_sets: Vec::new(),
            node_sets: Vec::new(),
            adoptions: 0,
            filters: Filters::default(),
            bus_config: Default::default(),
            maintenance_config: None,
            branch_template: String::new(),
            template_root: String::new(),
            require_rendered: false,
            plan_edit_hook: None,
            oneharness_sessions: None,
            flow: String::new(),
            envelope_reviewer_bar: Default::default(),
            public_id: String::new(),
            name_withheld: false,
            redo: Vec::new(),
            keep_changed: false,
            writeback: crate::filter::WritebackConfig::default(),
            redone: Vec::new(),
            task_digests: std::collections::BTreeMap::new(),
            authored: std::collections::BTreeMap::new(),
            inputs: std::collections::BTreeMap::new(),
            engine_bodies: std::collections::BTreeMap::new(),
            restacked: Vec::new(),
            withdrawn: Vec::new(),
            restored: Vec::new(),
            resume_compact_above_tokens: None,
            carried: BTreeMap::new(),
        }
    }

    /// A driver is claimed as three facts at once, and a record that predates
    /// the stamp is read as proving nothing rather than as proving its pid.
    ///
    /// The pid and the stamp are one claim: a `stop` reading a pid with nothing
    /// beside it cannot tell the driver the record was written for from whatever
    /// the host has since handed that pid to, so the writer that records one
    /// records both. The compatibility half is the same promise every field
    /// added to this record makes — an older document still reads — and the
    /// answer it must give is the *empty* stamp, which never matches.
    #[test]
    fn claiming_a_run_records_the_stamp_that_proves_its_pid_and_an_older_record_carries_none() {
        let mut record = a_record();
        record.driven_by_this_process();
        assert_eq!(record.pid, sys::pid());
        assert_eq!(record.host, sys::hostname());
        assert!(
            sys::process_start_token(sys::pid())
                .expect("this host says when a process started")
                .matches(&record.started),
            "a run claimed by this process recorded a stamp that does not prove it"
        );
        let text = serde_json::to_string(&record).expect("it serialises");
        assert_eq!(
            serde_json::from_str::<LaunchRecord>(&text).expect("it re-parses"),
            record
        );

        // A record written before the field existed, which is the file on disk
        // this build has to keep opening.
        let older = serde_json::json!({
            "run_id": "demo",
            "plan": "plan.json",
            "node_graph": "graphs/node-scope.yaml",
            "launcher": "claude-code",
            "session": "a-session",
            "pid": sys::pid(),
            "host": sys::hostname(),
            "started_at": "2026-08-15T00:00:00.000Z",
            "heartbeat_interval": 1800,
        });
        let read: LaunchRecord =
            serde_json::from_value(older).expect("a record predating the stamp still reads");
        assert!(read.started.is_empty());
        assert!(
            !sys::process_start_token(sys::pid())
                .expect("this host says when a process started")
                .matches(&read.started),
            "a record carrying no stamp proved a live pid"
        );

        // And a record that carries none writes none, so a build that predates
        // the field still reads what this one wrote.
        let text = serde_json::to_string(&LaunchRecord {
            started: String::new(),
            ..a_record()
        })
        .expect("it serialises");
        assert!(
            !text.contains("started\""),
            "an empty stamp reached the record: {text}"
        );
    }

    /// The five keys a record on this host was written before, each absent on its
    /// own and then all five at once — read off disk, as the reader meets them.
    ///
    /// The same incident [`launcher`](LaunchRecord::launcher) records, and the
    /// rest of it: 141 of 443 run roots on one host hold a record written before
    /// one or more of these keys existed, and every one of them was refused by
    /// name — so a third of that host's history was invisible to the view an
    /// operator opens to see what is running. One field of six was repaired
    /// then; these are the other five.
    ///
    /// What each absence **means** is asserted beside the read, because a lenient
    /// reader that fabricates a value is the failure this must not become: the
    /// default stands for *the record does not say*, and every reading of it says
    /// so. Each assertion here fails if the value were invented — a session that
    /// named somebody, a pid a reader would probe, a host a reader would claim,
    /// an instant nobody measured, a check-in that fires every zero seconds, a
    /// write-back budget of zero seconds per item, a run-end or dispatch-env
    /// hook nobody named, or a hook timeout of zero.
    #[test]
    fn a_launch_record_written_before_any_of_these_eleven_keys_still_reads() {
        /// Every key added to this record after it shipped whose absence this
        /// reader has to answer for.
        const HISTORICAL: [&str; 11] = [
            "session",
            "pid",
            "host",
            "started_at",
            "heartbeat_interval",
            "writeback_item_budget",
            "success_hook",
            "failure_hook",
            "hook_timeout",
            "dispatch_env_hook",
            "dispatch_env_hook_timeout",
        ];
        let root = scratch("historical-launch");
        let whole = serde_json::to_value(a_record()).expect("a record this build writes");

        // Each shape written where a run root keeps one, and read back the way
        // every view reads it: off the file, through the ledger's own reader.
        let read_one = |name: &str, without: &[&str]| -> LaunchRecord {
            let mut document = whole.clone();
            let fields = document.as_object_mut().expect("a launch record");
            for key in without {
                assert!(
                    fields.remove(*key).is_some(),
                    "the record this build writes carries no `{key}` to take away"
                );
            }
            let dir = root.join(name);
            fs::create_dir_all(&dir).expect("a run root");
            let launch = dir.join("launch.json");
            fs::write(&launch, document.to_string()).expect("a record an older build wrote");
            read_json::<LaunchRecord>(&launch).unwrap_or_else(|error| {
                panic!("a record written before `{without:?}` existed was refused: {error}")
            })
        };

        for key in HISTORICAL {
            let read = read_one(key, &[key]);
            // Everything the record still says, it still says: the default
            // answers for the missing key and for nothing beside it.
            assert_eq!(read.run_id, "demo");
            match key {
                "session" => {
                    assert!(read.session.is_empty(), "a session was invented: {read:?}");
                    assert!(
                        !read.owned_by(""),
                        "a record naming no session was owned by a reader that names none either"
                    );
                    assert_eq!(read.owner_label("a-session"), "[unknown]");
                }
                "pid" => {
                    assert_eq!(read.pid, 0);
                    assert_eq!(
                        read.driver_pid(),
                        None,
                        "a pid nobody wrote was served as one a reader may act on"
                    );
                }
                "host" => {
                    assert!(read.host.is_empty());
                    assert_eq!(
                        read.recorded_host(),
                        None,
                        "a host nobody named was served as one"
                    );
                }
                "started_at" => {
                    assert_eq!(
                        read.launched_at(),
                        None,
                        "a launch instant nobody recorded was served as an instant"
                    );
                }
                "heartbeat_interval" => {
                    assert_eq!(read.heartbeat_interval, 0);
                }
                "writeback_item_budget" => {
                    assert_eq!(read.writeback_item_budget, 0);
                    assert_eq!(
                        read.item_budget(),
                        None,
                        "a record naming no budget produced a per-item budget"
                    );
                    assert_eq!(
                        read.item_budget().map(NonZeroU64::get),
                        None,
                        "a zero-second budget was served as one"
                    );
                }
                "success_hook" => {
                    assert_eq!(read.success_hook(), None, "a success hook was invented");
                    assert_eq!(read.failure_hook(), Some("./scripts/report-failure.sh"));
                }
                "failure_hook" => {
                    assert_eq!(read.failure_hook(), None, "a failure hook was invented");
                    assert_eq!(read.success_hook(), Some("./scripts/follow-up.sh"));
                }
                "hook_timeout" => {
                    assert_eq!(read.hook_timeout, 0);
                    assert_eq!(
                        read.hook_timeout(),
                        crate::cli::DEFAULT_HOOK_TIMEOUT_SECONDS,
                        "a record naming no timeout was not given the shipped one"
                    );
                }
                "dispatch_env_hook" => {
                    assert_eq!(
                        read.dispatch_env_hook(),
                        None,
                        "a dispatch-env hook was invented"
                    );
                    assert_eq!(read.success_hook(), Some("./scripts/follow-up.sh"));
                }
                "dispatch_env_hook_timeout" => {
                    assert_eq!(read.dispatch_env_hook_timeout, 0);
                    assert_eq!(
                        read.dispatch_env_hook_timeout(),
                        crate::cli::DEFAULT_DISPATCH_ENV_HOOK_TIMEOUT_SECONDS,
                        "a record naming no dispatch-env timeout was not given the shipped one"
                    );
                }
                other => unreachable!("{other} is not one of the eleven"),
            }
        }

        // And the record 141 roots on that host actually hold: none of the
        // eleven.
        let oldest = read_one("all-eleven", &HISTORICAL);
        assert_eq!(oldest.success_hook(), None);
        assert_eq!(oldest.failure_hook(), None);
        assert_eq!(
            oldest.hook_timeout(),
            crate::cli::DEFAULT_HOOK_TIMEOUT_SECONDS
        );
        assert_eq!(oldest.dispatch_env_hook(), None);
        assert_eq!(
            oldest.dispatch_env_hook_timeout(),
            crate::cli::DEFAULT_DISPATCH_ENV_HOOK_TIMEOUT_SECONDS
        );
        assert!(oldest.session.is_empty());
        assert_eq!(oldest.owner_label("a-session"), "[unknown]");
        assert!(!oldest.owned_by(sys::UNKNOWN_LAUNCHER));
        assert_eq!(oldest.driver_pid(), None);
        assert_eq!(oldest.recorded_host(), None);
        assert_eq!(oldest.launched_at(), None);
        assert_eq!(oldest.item_budget(), None);
        // What it does say, it still says — the run it names most of all, since
        // a row a reader cannot key is a row that reaches nobody.
        assert_eq!(oldest.run_id, "demo");
        assert_eq!(oldest.launcher, "claude-code");
        assert_eq!(oldest.node_graph, "graphs/node-scope.yaml");

        // A record that carries the eleven reads them, so none of the defaults
        // above is standing in front of a value somebody wrote.
        let whole = read_one("whole", &[]);
        assert_eq!(whole.success_hook(), Some("./scripts/follow-up.sh"));
        assert_eq!(whole.failure_hook(), Some("./scripts/report-failure.sh"));
        assert_eq!(whole.hook_timeout(), NonZeroU64::new(45).expect("nonzero"));
        assert_eq!(whole.dispatch_env_hook(), Some("./scripts/dispatch-env.sh"));
        assert_eq!(
            whole.dispatch_env_hook_timeout(),
            NonZeroU64::new(20).expect("nonzero")
        );
        assert_eq!(whole.session, "a-session");
        assert_eq!(whole.driver_pid(), NonZeroU32::new(1));
        assert_eq!(whole.recorded_host(), Some("h"));
        assert!(whole.launched_at().is_some());
        assert_eq!(whole.heartbeat_interval, 1_800);
        assert_eq!(whole.item_budget(), NonZeroU64::new(10));
    }

    /// A run's journal has several appenders at once — the launcher relaying its
    /// driver's stream, and the engine loop's own writer — so a record has to reach the
    /// file whole. Written as concurrent appenders because that is the only way
    /// the tearing shows: each opens its own descriptor, exactly as the separate
    /// processes do.
    #[test]
    fn concurrent_appenders_each_land_a_whole_line() {
        let root = scratch("append");
        let path = root.join("events.jsonl");
        const WRITERS: usize = 8;
        const EACH: usize = 60;

        std::thread::scope(|scope| {
            for writer in 0..WRITERS {
                let path = path.clone();
                scope.spawn(move || {
                    for n in 0..EACH {
                        let line = serde_json::json!({
                            "writer": writer,
                            "seq": n,
                            // Long enough that a torn write is not hidden by the
                            // kernel's small-write behaviour.
                            "payload": "x".repeat(512),
                        })
                        .to_string();
                        append_line(&path, &line).expect("the line is appended");
                    }
                });
            }
        });

        let lines = read_lines(&path);
        assert_eq!(lines.len(), WRITERS * EACH, "a record was torn or lost");
        for line in &lines {
            serde_json::from_str::<serde_json::Value>(line)
                .unwrap_or_else(|e| panic!("a torn record reached the file: {e}: {line}"));
        }
        fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn a_lock_refuses_a_second_writer_and_names_the_first() {
        let root = scratch("lock");
        let paths = RunPaths::under(&root, "demo");
        paths.create().expect("the run directory");

        let first = OwnershipLock::acquire(&paths, "start").expect("the first writer wins");
        let second = OwnershipLock::acquire(&paths, "adopt");
        match second {
            Err(Error::Locked { run, pid, verb, .. }) => {
                assert_eq!(run, "demo");
                assert_eq!(pid, sys::pid());
                assert_eq!(verb, "start");
            }
            other => panic!("a second writer was not refused: {other:?}"),
        }

        first.release();
        OwnershipLock::acquire(&paths, "adopt").expect("the lock was released");
        fs::remove_dir_all(&root).ok();
    }

    /// Every verb takes a run id, and a plan's cross-DAG reference carries one.
    /// It is joined onto the runs root, so anything that navigates reaches a
    /// ledger this process was never pointed at.
    #[test]
    fn a_run_id_names_one_directory_and_never_a_path() {
        for good in ["demo", "run-2", "a_b", "tracked-release", "R1"] {
            assert!(is_valid_run_id(good), "{good} was refused");
        }
        for bad in [
            "",
            ".",
            "..",
            "../elsewhere",
            "../../elsewhere",
            "a/b",
            "a\\b",
            "/absolute",
            "./here",
        ] {
            assert!(!is_valid_run_id(bad), "{bad:?} was accepted");
        }
    }

    #[test]
    fn a_lock_whose_holder_is_proved_gone_is_reclaimed() {
        let root = scratch("stale");
        let paths = RunPaths::under(&root, "demo");
        paths.create().expect("the run directory");

        let dead = sys::reaped_pid();

        write_json(
            &paths.lock(),
            &LockRecord {
                pid: dead,
                host: sys::hostname(),
                acquired_at: sys::now_rfc3339(),
                verb: "start".to_string(),
                started: String::new(),
            },
        )
        .expect("a stale lock");

        OwnershipLock::acquire(&paths, "start").expect("a dead holder's lock is reclaimed");
        fs::remove_dir_all(&root).ok();
    }

    fn a_dead_holders_lock(paths: &RunPaths) -> LockRecord {
        let dead = LockRecord {
            pid: sys::reaped_pid(),
            host: sys::hostname(),
            acquired_at: sys::now_rfc3339(),
            verb: "drive".to_string(),
            started: String::new(),
        };
        write_json(&paths.lock(), &dead).expect("a dead holder's lock");
        dead
    }

    fn reclaim_entries_beside(paths: &RunPaths) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(&paths.dir)
            .expect("the run directory lists")
            .map(|entry| {
                entry
                    .expect("an entry")
                    .file_name()
                    .to_string_lossy()
                    .into_owned()
            })
            .filter(|name| name.contains(".reclaim."))
            .collect();
        names.sort();
        names
    }

    /// Several processes proving one holder dead at the same instant is the
    /// state a run's driver dying with replies queued behind it puts them in, and
    /// what came of it once was both replies taking the run over and one edit
    /// committed twice. Real contenders — threads doing the real filesystem
    /// operations, released together — against one dead lock, over enough rounds
    /// that a reclaim which merely narrows the window is caught: exactly one of
    /// them holds the lock afterwards and every other one is told who does.
    #[test]
    fn racing_reclaimers_of_one_dead_lock_leave_exactly_one_holder() {
        const CONTENDERS: usize = 16;
        const ROUNDS: usize = 25;
        let root = scratch("reclaim-race");
        let paths = RunPaths::under(&root, "demo");
        paths.create().expect("the run directory");

        for round in 0..ROUNDS {
            a_dead_holders_lock(&paths);
            let gate = std::sync::Arc::new(std::sync::Barrier::new(CONTENDERS));
            let outcomes: Vec<Result<OwnershipLock>> = (0..CONTENDERS)
                .map(|_| {
                    let gate = gate.clone();
                    let paths = paths.clone();
                    std::thread::spawn(move || {
                        gate.wait();
                        OwnershipLock::acquire(&paths, "reply")
                    })
                })
                .collect::<Vec<_>>()
                .into_iter()
                .map(|contender| contender.join().expect("a contender finishes"))
                .collect();

            let winners = outcomes.iter().filter(|outcome| outcome.is_ok()).count();
            assert_eq!(
                winners, 1,
                "round {round}: {winners} contenders each believe they hold the run"
            );
            for lost in outcomes.iter().filter_map(|outcome| outcome.as_ref().err()) {
                match lost {
                    Error::Locked {
                        pid, host, verb, ..
                    } => {
                        assert_eq!(*pid, sys::pid(), "round {round}: {lost}");
                        assert_eq!(*host, sys::hostname(), "round {round}: {lost}");
                        assert_eq!(verb, "reply", "round {round}: {lost}");
                    }
                    other => {
                        panic!("round {round}: a loser was not told who holds the run: {other}")
                    }
                }
            }
            let held: LockRecord = read_json(&paths.lock()).expect("the lock reads back");
            assert_eq!(
                held.pid,
                sys::pid(),
                "round {round}: the lock does not name the winner"
            );
            assert_eq!(
                reclaim_entries_beside(&paths),
                Vec::<String>::new(),
                "round {round}: the reclaim left its entries behind"
            );
            // Drop the winner's lock, which releases it, so the next round
            // starts from a dead holder's lock and not a live one.
            drop(outcomes);
        }
        fs::remove_dir_all(&root).ok();
    }

    /// A lock's name is never visible before the record it carries is whole.
    ///
    /// A reader that finds the name and cannot read a record in it has nobody to
    /// report, and a loser of the lock that reports nobody names no process to look
    /// at. So a reader watching the name while it is taken and let go, over and over,
    /// reads either no lock or a complete record — never an empty or a partial one.
    #[test]
    fn a_lock_is_never_observable_before_its_record_is_complete() {
        const CLAIMS: usize = 500;
        let root = scratch("lock-observed");
        let paths = RunPaths::under(&root, "demo");
        paths.create().expect("the run directory");
        let taking = std::sync::atomic::AtomicBool::new(true);

        let incomplete = std::thread::scope(|scope| {
            let observer = scope.spawn(|| {
                let mut incomplete = Vec::new();
                while taking.load(std::sync::atomic::Ordering::Relaxed) {
                    if let Ok(text) = fs::read_to_string(paths.lock()) {
                        if serde_json::from_str::<LockRecord>(&text).is_err() {
                            incomplete.push(text);
                        }
                    }
                }
                incomplete
            });
            for _ in 0..CLAIMS {
                OwnershipLock::acquire(&paths, "drive")
                    .expect("a lock nobody holds is taken")
                    .release();
            }
            taking.store(false, std::sync::atomic::Ordering::Relaxed);
            observer.join().expect("the observer finishes")
        });

        assert!(
            incomplete.is_empty(),
            "a reader found the lock's name before its record was complete, {} times: {:?}",
            incomplete.len(),
            incomplete.iter().take(3).collect::<Vec<_>>()
        );
        fs::remove_dir_all(&root).ok();
    }

    /// A reclaimer that died between creating its entry and writing the lock
    /// costs the next reclaimer a name, not the run.
    #[test]
    fn a_dead_reclaimers_entry_is_stepped_over_and_taken_away() {
        let root = scratch("reclaim-stale");
        let paths = RunPaths::under(&root, "demo");
        paths.create().expect("the run directory");
        let dead = a_dead_holders_lock(&paths);

        let key = reclaim_key(&dead);
        let abandoned = reclaim_entry(&paths.lock(), &key, 1);
        write_json(
            &abandoned,
            &LockRecord {
                pid: sys::reaped_pid(),
                host: sys::hostname(),
                acquired_at: sys::now_rfc3339(),
                verb: "reply".to_string(),
                started: String::new(),
            },
        )
        .expect("an entry a reclaimer died holding");

        let held = OwnershipLock::acquire(&paths, "adopt")
            .expect("a dead reclaimer's entry does not keep the run from being reclaimed");
        let record: LockRecord = read_json(&paths.lock()).expect("the lock reads back");
        assert_eq!(record.pid, sys::pid());
        assert_eq!(record.verb, "adopt");
        assert!(
            !abandoned.exists(),
            "the dead reclaimer's entry was left behind"
        );
        assert_eq!(reclaim_entries_beside(&paths), Vec::<String>::new());
        held.release();
        fs::remove_dir_all(&root).ok();
    }

    /// A reclaimer paused between creating its entry and writing the lock for
    /// longer than [`RECLAIM_PATIENCE`] is **not** named as driving the run: the
    /// lock still names the dead holder, so the loser refuses without a holder —
    /// a claim on the run, answered as one — and names the process taking the run
    /// over only as that.
    #[test]
    fn a_reclaimer_paused_past_the_patience_is_not_named_as_the_holder() {
        let root = scratch("reclaim-paused");
        let paths = RunPaths::under(&root, "demo");
        paths.create().expect("the run directory");
        let dead = a_dead_holders_lock(&paths);

        let key = reclaim_key(&dead);
        let taking_over = reclaim_entry(&paths.lock(), &key, 1);
        write_json(
            &taking_over,
            &LockRecord {
                pid: sys::pid(),
                host: sys::hostname(),
                acquired_at: sys::now_rfc3339(),
                verb: "reply".to_string(),
                started: String::new(),
            },
        )
        .expect("an entry a live reclaimer holds, and never writes the lock past");

        let began = std::time::Instant::now();
        match OwnershipLock::acquire(&paths, "adopt") {
            Err(unsettled) if is_unnamed_claim(&unsettled) => {
                let said = unsettled.to_string();
                assert!(
                    said.contains(&format!("pid {}", sys::pid())) && said.contains("taking"),
                    "the refusal did not say which process is taking the run over: {said}"
                );
                assert!(
                    !said.contains("being written by"),
                    "the refusal named the reclaimer as the run's holder: {said}"
                );
            }
            other => {
                panic!("a reclaimer the lock does not name was reported as the holder: {other:?}")
            }
        }
        assert!(
            began.elapsed() >= RECLAIM_PATIENCE,
            "the loser answered before the reclaimer had its patience"
        );
        let untouched: LockRecord = read_json(&paths.lock()).expect("the lock reads back");
        assert_eq!(untouched, dead, "the loser wrote the lock");
        assert!(
            taking_over.exists(),
            "the loser took away an entry it did not create"
        );
        fs::remove_dir_all(&root).ok();
    }

    /// A takeover that loses to a live reclaimer paused **longer than
    /// [`RECLAIM_PATIENCE`]** has not answered while the lock still names the
    /// dead driver, and once the winner's record is the lock it names exactly
    /// that driver.
    #[test]
    fn a_losing_takeover_waits_out_a_paused_winner_and_names_the_driver_the_lock_records() {
        let root = scratch("reclaim-drive-paused");
        let paths = RunPaths::under(&root, "demo");
        paths.create().expect("the run directory");
        let dead = a_dead_holders_lock(&paths);

        let taking_over = reclaim_entry(&paths.lock(), &reclaim_key(&dead), 1);
        let entry = LockRecord {
            pid: sys::pid(),
            host: sys::hostname(),
            acquired_at: sys::now_rfc3339(),
            verb: DRIVE_VERB.to_string(),
            started: String::new(),
        };
        write_json(&taking_over, &entry).expect("a paused winner's entry");

        let loser = {
            let paths = paths.clone();
            std::thread::spawn(move || OwnershipLock::acquire(&paths, DRIVE_VERB).map(drop))
        };
        std::thread::sleep(RECLAIM_PATIENCE + std::time::Duration::from_secs(1));
        assert!(
            !loser.is_finished(),
            "the losing takeover answered while the lock still named the dead driver"
        );
        let unchanged: LockRecord = read_json(&paths.lock()).expect("the lock reads back");
        assert_eq!(unchanged, dead, "the loser wrote the lock");

        // The winner resumes: its record becomes the lock, and its entry goes.
        let won = LockRecord {
            acquired_at: sys::now_rfc3339(),
            ..entry
        };
        write_json(&paths.lock(), &won).expect("the winner's record");
        fs::remove_file(&taking_over).expect("the winner takes its entry away");

        match loser.join().expect("the losing takeover") {
            Err(Error::Locked {
                pid, host, verb, ..
            }) => {
                assert_eq!(
                    (pid, host, verb),
                    (won.pid, won.host.clone(), won.verb.clone())
                );
            }
            other => panic!("the losing takeover did not name the lock's driver: {other:?}"),
        }
        let left: LockRecord = read_json(&paths.lock()).expect("the lock reads back");
        assert_eq!(left, won, "the loser wrote the lock");
        fs::remove_dir_all(&root).ok();
    }

    /// A takeover waiting on a paused winner that then dies is not stranded: it
    /// steps over the dead reclaimer's entry and takes the run itself.
    ///
    /// **Unix**, because the reclaimer it waits on is a real process it ends —
    /// `sleep`, spawned and killed here — and that command has no Windows
    /// spelling; the stepping over itself is
    /// `a_dead_reclaimers_entry_is_stepped_over_and_taken_away`, which runs
    /// everywhere.
    #[cfg(unix)]
    #[test]
    fn a_losing_takeover_recovers_the_run_when_the_paused_winner_dies() {
        let root = scratch("reclaim-drive-dies");
        let paths = RunPaths::under(&root, "demo");
        paths.create().expect("the run directory");
        let dead = a_dead_holders_lock(&paths);

        let mut winner = std::process::Command::new("sleep")
            .arg("60")
            .spawn()
            .expect("a process to stand for the paused winner");
        let taking_over = reclaim_entry(&paths.lock(), &reclaim_key(&dead), 1);
        write_json(
            &taking_over,
            &LockRecord {
                pid: winner.id(),
                host: sys::hostname(),
                acquired_at: sys::now_rfc3339(),
                verb: DRIVE_VERB.to_string(),
                started: String::new(),
            },
        )
        .expect("a paused winner's entry");

        let loser = {
            let paths = paths.clone();
            std::thread::spawn(move || OwnershipLock::acquire(&paths, DRIVE_VERB))
        };
        std::thread::sleep(RECLAIM_PATIENCE + std::time::Duration::from_secs(1));
        winner.kill().expect("the winner ends");
        winner.wait().expect("the winner is reaped");

        let held = loser
            .join()
            .expect("the losing takeover")
            .expect("a takeover whose winner died takes the run");
        let record: LockRecord = read_json(&paths.lock()).expect("the lock reads back");
        assert_eq!((record.pid, record.verb.as_str()), (sys::pid(), DRIVE_VERB));
        assert_eq!(reclaim_entries_beside(&paths), Vec::<String>::new());
        held.release();
        fs::remove_dir_all(&root).ok();
    }

    /// A loser to a live reclaimer reports the lock the winner leaves, not the
    /// winner's entry, once the winner has written it: so the refusal never
    /// names a holder the lock does not.
    #[test]
    fn a_loser_to_a_live_reclaimer_reports_the_lock_it_writes() {
        let root = scratch("reclaim-settles");
        let paths = RunPaths::under(&root, "demo");
        paths.create().expect("the run directory");
        let dead = a_dead_holders_lock(&paths);

        let taking_over = reclaim_entry(&paths.lock(), &reclaim_key(&dead), 1);
        let entry = LockRecord {
            pid: sys::pid(),
            host: sys::hostname(),
            acquired_at: sys::now_rfc3339(),
            verb: "entry".to_string(),
            started: String::new(),
        };
        write_json(&taking_over, &entry).expect("an entry a live reclaimer holds");
        let won = LockRecord {
            verb: "drive".to_string(),
            ..entry
        };
        let winner = {
            let (lock, won) = (paths.lock(), won.clone());
            std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_millis(100));
                write_json(&lock, &won).expect("the winner's record");
                fs::remove_file(&taking_over).expect("the winner takes its entry away");
            })
        };

        let began = std::time::Instant::now();
        match OwnershipLock::acquire(&paths, "adopt") {
            Err(Error::Locked { pid, verb, .. }) => {
                assert_eq!(pid, won.pid);
                assert_eq!(verb, "drive", "the loser named the entry, not the lock");
            }
            other => panic!("a run being taken over was not reported as held: {other:?}"),
        }
        assert!(
            began.elapsed() < RECLAIM_PATIENCE,
            "the loser waited out its whole patience for a winner that wrote the lock"
        );
        winner.join().expect("the winner");
        let left: LockRecord = read_json(&paths.lock()).expect("the lock reads back");
        assert_eq!(left, won, "the loser wrote the lock");
        fs::remove_dir_all(&root).ok();
    }

    /// An entry this build cannot read is a claim on the run, for the reason an
    /// unreadable lock is.
    #[test]
    fn an_unreadable_reclaim_entry_is_still_a_claim() {
        let root = scratch("reclaim-unreadable");
        let paths = RunPaths::under(&root, "demo");
        paths.create().expect("the run directory");
        let dead = a_dead_holders_lock(&paths);
        let entry = reclaim_entry(&paths.lock(), &reclaim_key(&dead), 1);
        fs::write(&entry, "not json at all").expect("a corrupt entry");

        match OwnershipLock::acquire(&paths, "adopt") {
            Err(unreadable) if is_unreadable_lock(&unreadable) => {
                assert!(
                    matches!(&unreadable, Error::Ledger { path, .. } if *path == entry),
                    "the refusal did not name the entry nobody can read: {unreadable}"
                );
            }
            other => panic!("an unreadable entry was not reported as one: {other:?}"),
        }
        let untouched: LockRecord = read_json(&paths.lock()).expect("the lock reads back");
        assert_eq!(untouched, dead);
        fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn an_unreadable_lock_is_still_a_claim() {
        let root = scratch("unreadable");
        let paths = RunPaths::under(&root, "demo");
        paths.create().expect("the run directory");
        fs::write(paths.lock(), "not json at all").expect("a corrupt lock");

        match OwnershipLock::acquire(&paths, "start") {
            Err(unreadable) if is_unreadable_lock(&unreadable) => {
                let said = unreadable.to_string();
                assert!(said.contains("an unreadable lock"), "{said}");
                assert!(said.contains("'demo'"), "{said}");
                assert!(
                    !said.contains("pid 0"),
                    "a holder nobody wrote was named: {said}"
                );
                assert!(
                    matches!(&unreadable, Error::Ledger { path, .. } if *path == paths.lock()),
                    "the refusal did not name the lock nobody can read: {said}"
                );
            }
            other => panic!("an unreadable lock was not reported as one: {other:?}"),
        }
        assert_eq!(
            fs::read_to_string(paths.lock()).expect("the lock is still there"),
            "not json at all",
            "a claim nobody can read was overwritten"
        );
        fs::remove_dir_all(&root).ok();
    }

    /// A lock the filesystem refuses to open for a moment is not a lock nobody
    /// can read: once it opens, the holder it names is the holder reported.
    ///
    /// The moment is a mode taken away and given back, which is what this host can
    /// arrange; what it stands for is a name another process is part way through
    /// replacing or taking away, which Windows refuses to open while it does.
    #[cfg(unix)]
    #[test]
    fn a_lock_the_filesystem_refuses_for_a_moment_names_its_holder_once_it_opens() {
        use std::os::unix::fs::PermissionsExt;
        let root = scratch("lock-refused-briefly");
        let paths = RunPaths::under(&root, "demo");
        paths.create().expect("the run directory");
        let holder = LockRecord {
            pid: sys::pid(),
            host: sys::hostname(),
            acquired_at: sys::now_rfc3339(),
            verb: "drive".to_string(),
            started: String::new(),
        };
        write_json(&paths.lock(), &holder).expect("a live holder's lock");
        fs::set_permissions(paths.lock(), fs::Permissions::from_mode(0o000))
            .expect("the lock's mode is taken away");
        assert!(
            fs::read(paths.lock()).is_err(),
            "this process reads a file whose mode refuses it, so the refusal this is about \
             cannot be arranged here"
        );

        let refused = std::thread::scope(|scope| {
            scope.spawn(|| {
                std::thread::sleep(std::time::Duration::from_millis(100));
                fs::set_permissions(paths.lock(), fs::Permissions::from_mode(0o644))
                    .expect("the lock's mode is given back");
            });
            OwnershipLock::acquire(&paths, "reply")
        });

        match refused {
            Err(Error::Locked {
                pid, host, verb, ..
            }) => {
                assert_eq!(pid, holder.pid);
                assert_eq!(host, holder.host);
                assert_eq!(verb, "drive");
            }
            other => {
                panic!("a lock refused for a moment was not reported by its holder: {other:?}")
            }
        }
        fs::remove_dir_all(&root).ok();
    }

    /// A lock the filesystem goes on refusing is reported as that refusal: not
    /// as a holder, and not as a record nobody can read, because nothing was read.
    #[test]
    fn a_lock_the_filesystem_goes_on_refusing_is_reported_as_the_refusal() {
        let root = scratch("lock-refused");
        let paths = RunPaths::under(&root, "demo");
        paths.create().expect("the run directory");
        fs::create_dir(paths.lock()).expect("something that is not a file holds the name");

        match OwnershipLock::acquire(&paths, "start") {
            Err(refused @ Error::Ledger { .. }) if !is_unreadable_lock(&refused) => {
                assert!(
                    matches!(&refused, Error::Ledger { path, .. } if *path == paths.lock()),
                    "the refusal did not name the lock: {refused}"
                );
            }
            other => panic!("a lock the filesystem refuses was not reported as that: {other:?}"),
        }
        assert!(paths.lock().is_dir(), "what held the name was replaced");
        fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn an_unknown_launch_is_nobodys_run() {
        let record = LaunchRecord {
            schema_version: None,
            run_id: "demo".into(),
            project: "plans:demo".into(),
            labels: Default::default(),
            group: None,
            project_origin: None,
            launched_by: None,
            dir: PathBuf::from("/tmp/launch"),
            graph: "graphs/dag-scope.yaml".into(),
            graph_run: String::new(),
            observer_runs: Vec::new(),
            observer_ending: String::new(),
            node_graph: String::new(),
            pr_author_graph: String::new(),
            review_reply_graph: String::new(),
            node_validator: String::new(),
            envelope_reviewer: String::new(),
            launcher: sys::UNKNOWN_LAUNCHER.into(),
            session: sys::UNKNOWN_LAUNCHER.into(),
            pid: 1,
            host: "h".into(),
            started: String::new(),
            started_at: sys::now_rfc3339(),
            heartbeat_interval: 1,
            writeback_item_budget: 0,
            success_hook: String::new(),
            failure_hook: String::new(),
            hook_timeout: 0,
            dispatch_env_hook: String::new(),
            dispatch_env_hook_timeout: 0,
            dag_sets: Vec::new(),
            node_sets: Vec::new(),
            adoptions: 0,
            filters: Filters::default(),
            bus_config: Default::default(),
            maintenance_config: None,
            branch_template: String::new(),
            template_root: String::new(),
            require_rendered: false,
            plan_edit_hook: None,
            oneharness_sessions: None,
            flow: String::new(),
            envelope_reviewer_bar: Default::default(),
            public_id: String::new(),
            name_withheld: false,
            redo: Vec::new(),
            keep_changed: false,
            writeback: crate::filter::WritebackConfig::default(),
            redone: Vec::new(),
            task_digests: std::collections::BTreeMap::new(),
            authored: std::collections::BTreeMap::new(),
            inputs: std::collections::BTreeMap::new(),
            engine_bodies: std::collections::BTreeMap::new(),
            restacked: Vec::new(),
            withdrawn: Vec::new(),
            restored: Vec::new(),
            resume_compact_above_tokens: None,
            carried: BTreeMap::new(),
        };
        assert!(!record.owned_by(sys::UNKNOWN_LAUNCHER));
        assert_eq!(record.owner_label("anyone"), "[unknown]");
    }

    #[test]
    fn a_foreign_owner_is_labelled_without_naming_the_session() {
        let record = LaunchRecord {
            schema_version: None,
            run_id: "demo".into(),
            project: "plans:demo".into(),
            labels: Default::default(),
            group: None,
            project_origin: None,
            launched_by: None,
            dir: PathBuf::from("/tmp/launch"),
            graph: "graphs/dag-scope.yaml".into(),
            graph_run: String::new(),
            observer_runs: Vec::new(),
            observer_ending: String::new(),
            node_graph: String::new(),
            pr_author_graph: String::new(),
            review_reply_graph: String::new(),
            node_validator: String::new(),
            envelope_reviewer: String::new(),
            launcher: "claude-code".into(),
            session: "secret-session-id".into(),
            pid: 1,
            host: "h".into(),
            started: String::new(),
            started_at: sys::now_rfc3339(),
            heartbeat_interval: 1,
            writeback_item_budget: 0,
            success_hook: String::new(),
            failure_hook: String::new(),
            hook_timeout: 0,
            dispatch_env_hook: String::new(),
            dispatch_env_hook_timeout: 0,
            dag_sets: Vec::new(),
            node_sets: Vec::new(),
            adoptions: 0,
            filters: Filters::default(),
            bus_config: Default::default(),
            maintenance_config: None,
            branch_template: String::new(),
            template_root: String::new(),
            require_rendered: false,
            plan_edit_hook: None,
            oneharness_sessions: None,
            flow: String::new(),
            envelope_reviewer_bar: Default::default(),
            public_id: String::new(),
            name_withheld: false,
            redo: Vec::new(),
            keep_changed: false,
            writeback: crate::filter::WritebackConfig::default(),
            redone: Vec::new(),
            task_digests: std::collections::BTreeMap::new(),
            authored: std::collections::BTreeMap::new(),
            inputs: std::collections::BTreeMap::new(),
            engine_bodies: std::collections::BTreeMap::new(),
            restacked: Vec::new(),
            withdrawn: Vec::new(),
            restored: Vec::new(),
            resume_compact_above_tokens: None,
            carried: BTreeMap::new(),
        };
        let label = record.owner_label("mine");
        assert!(!label.contains("secret-session-id"), "{label} leaks the id");
        assert!(label.starts_with("[claude-code:"));
        assert_eq!(record.owner_label("secret-session-id"), "[mine]");
        assert!(record.owned_by("secret-session-id"));
    }

    #[test]
    fn an_atomic_write_leaves_no_temporary_behind() {
        let root = scratch("atomic");
        let target = root.join("nested").join("record.json");
        write_json(&target, &serde_json::json!({"ok": true})).expect("written");
        let value: serde_json::Value = read_json(&target).expect("read back");
        assert_eq!(value["ok"], serde_json::json!(true));
        let leftovers: Vec<_> = fs::read_dir(root.join("nested"))
            .expect("the directory")
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().contains("tmp"))
            .collect();
        assert!(leftovers.is_empty(), "a temporary survived the rename");
        fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn appended_lines_read_back_in_order_and_skip_blanks() {
        // A scratch name of its own: `scratch` derives the directory from the
        // process, so two tests naming one share it — and these two run at once,
        // which made the concurrent-appender count above fail on this test's
        // writes rather than on a torn record.
        let root = scratch("append-order");
        let path = root.join("queue.jsonl");
        assert!(read_lines(&path).is_empty());
        append_line(&path, "first").expect("appended");
        append_line(&path, "").expect("appended");
        append_line(&path, "second").expect("appended");
        assert_eq!(read_lines(&path), vec!["first", "second"]);
        fs::remove_dir_all(&root).ok();
    }

    /// A record's own position and terminator survive the read.
    ///
    /// `str::lines` discards the one signal a store holds that a writer
    /// finished: a final line with no `\n` reads exactly like a terminated one,
    /// which is how a torn record used to reach a reader as an ordinary one.
    #[test]
    fn a_record_carries_where_it_is_and_whether_its_writer_finished_it() {
        let root = scratch("records");
        let path = root.join("events.jsonl");
        fs::write(&path, "first\n\nsecond\nhalf").expect("the file is written");

        let records = read_records(&path);
        assert_eq!(records.len(), 4);
        assert_eq!(records[0].offset, 0);
        assert_eq!(records[2].text, "second");
        assert_eq!(records[2].offset, 7);
        assert!(records[2].terminated);
        assert_eq!(records[3].text, "half");
        assert_eq!(records[3].offset, 14);
        assert!(
            !records[3].terminated,
            "a fragment read as a record its writer had finished"
        );
        // The blank line is still skipped by every reader that only wants the
        // records, which is what `read_lines` has always answered.
        assert_eq!(read_lines(&path), vec!["first", "second", "half"]);
        fs::remove_dir_all(&root).ok();
    }

    /// A file torn mid-character is read for the records it holds.
    ///
    /// A record cut in the middle of a multi-byte character is not UTF-8, and
    /// decoding the file whole failed on it — so *every* reader here, the
    /// channel's queue and its replies as much as the journal, handed back an
    /// empty file over one bad byte at the end of it. Per line, the tear costs
    /// itself and nothing before it, and the offsets stay the file's own.
    #[test]
    fn a_file_torn_mid_character_still_reads_back_the_records_before_the_tear() {
        let root = scratch("lossy");
        let path = root.join("queue.jsonl");
        fs::create_dir_all(&root).ok();
        let mut bytes = b"{\"first\":1}\n{\"second\":2}\n{\"third\":".to_vec();
        // The first byte of a three-byte character, and nothing after it.
        bytes.push(0xE2);
        fs::write(&path, &bytes).expect("the file is written");

        let records = read_records(&path);
        assert_eq!(
            records.len(),
            3,
            "the tear took the file with it: {records:?}"
        );
        assert_eq!(records[0].text, "{\"first\":1}");
        assert_eq!(records[1].text, "{\"second\":2}");
        assert_eq!(records[2].offset, 25);
        assert_eq!(
            records[2].bytes, 10,
            "the loss was measured in the reading rather than in the file"
        );
        assert!(!records[2].terminated);
        assert_eq!(read_lines(&path).len(), 3);
        fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn a_published_document_replaces_its_destination_and_leaves_no_temporary_behind() {
        for durability in [Durability::Record, Durability::Projection] {
            let root = scratch(&format!("publish-{durability:?}"));
            let path = root.join("board.md");
            let temp = temporary(&path);
            fs::write(&path, "the document before").expect("a destination to replace");

            write_atomic(&path, b"the document after", durability).expect("it is published");

            assert_eq!(
                fs::read_to_string(&path).expect("the destination reads"),
                "the document after",
                "{durability:?} did not replace the document it published over"
            );
            assert!(
                !temp.exists(),
                "{durability:?} left the temporary the rename published: {}",
                temp.display()
            );
            fs::remove_dir_all(&root).ok();
        }
    }

    #[test]
    fn concurrent_writers_to_one_destination_publish_only_whole_documents() {
        use std::sync::Barrier;

        let root = scratch("concurrent-publish");
        let path = root.join("board.md");
        let before = vec![b'A'; 256 * 1024];
        let after = vec![b'B'; 256 * 1024];
        fs::write(&path, &before).expect("the first document exists");
        let start = Barrier::new(3);

        std::thread::scope(|scope| {
            let first = scope.spawn(|| {
                start.wait();
                for _ in 0..40 {
                    write_atomic(&path, &before, Durability::Projection).expect("first writer");
                    std::thread::yield_now();
                }
            });
            let second = scope.spawn(|| {
                start.wait();
                for _ in 0..40 {
                    write_atomic(&path, &after, Durability::Projection).expect("second writer");
                    std::thread::yield_now();
                }
            });
            start.wait();
            let mut reads = 0;
            while !first.is_finished() || !second.is_finished() {
                // Through the reader every published document is read with, which
                // waits out an open Windows refuses mid-replacement.
                let seen = read_published(&path)
                    .unwrap_or_else(|e| panic!("the published document reads: {e:?}"))
                    .into_bytes();
                // A run lock serializes write-back phases for one run, so no CLI
                // journey can aim two phases at one shadow path. These real
                // threads exercise the shared writer at that filesystem boundary.
                assert!(
                    seen == before || seen == after,
                    "a reader saw a partial document of {} bytes",
                    seen.len()
                );
                reads += 1;
                std::thread::yield_now();
            }
            first.join().expect("first writer completed");
            second.join().expect("second writer completed");
            assert!(reads > 0, "the reader did not overlap the writers");
        });
        fs::remove_dir_all(&root).ok();
    }

    /// A reader beside a writer replacing one document reads a whole one each
    /// time, however many of its opens the host refuses mid-replacement.
    ///
    /// Windows refuses an open that lands while a rename replaces the destination
    /// — the `cross (windows-latest)` failures of this module's concurrent-writer
    /// test and of the host-sized listing journey, each `Access is denied` on a
    /// document being republished. Linux never refuses that open, so the reader's
    /// opens are refused at the real call, as that host refuses them, while a real
    /// writer goes on replacing the file under it.
    #[test]
    fn a_published_document_read_mid_replacement_is_read_whole_rather_than_missed() {
        let root = scratch("read-mid-replacement");
        let path = root.join("checkpoint.json");
        let documents = [
            serde_json::json!({"written": "before", "pad": "a".repeat(64 * 1024)}),
            serde_json::json!({"written": "after", "pad": "b".repeat(64 * 1024)}),
        ];
        write_json(&path, &documents[0]).expect("the first document exists");
        let replacing = std::sync::atomic::AtomicBool::new(true);
        // Stops the writer however the reads end, so a read that fails ends the
        // test with its message rather than leaving the scope waiting on a
        // writer that never stops.
        struct Stops<'a>(&'a std::sync::atomic::AtomicBool);
        impl Drop for Stops<'_> {
            fn drop(&mut self) {
                self.0.store(false, std::sync::atomic::Ordering::Relaxed);
            }
        }

        std::thread::scope(|scope| {
            let writer = scope.spawn(|| {
                let mut replaced = 0_usize;
                while replacing.load(std::sync::atomic::Ordering::Relaxed) {
                    write_atomic(
                        &path,
                        documents[replaced % 2].to_string().as_bytes(),
                        Durability::Projection,
                    )
                    .expect("the writer replaces the document");
                    replaced += 1;
                }
                replaced
            });
            let stops = Stops(&replacing);
            for _ in 0..50 {
                let watch = disk::refusing(disk::Step::Read, 2);
                let read = read_json_opt::<serde_json::Value>(&path);
                let strict = read_json::<serde_json::Value>(&path);
                let asked = watch.asked();
                drop(watch);
                for (how, seen) in [("read_json_opt", read), ("read_json", strict.ok())] {
                    assert!(
                        seen.as_ref().is_some_and(|seen| documents.contains(seen)),
                        "{how} read a document mid-replacement as {:?} rather than a \
                         whole one",
                        seen.map(|seen| seen["written"].clone())
                    );
                }
                assert_eq!(
                    asked.len(),
                    4,
                    "the two refused opens were not each tried again: {asked:?}"
                );
            }
            drop(stops);
            assert!(
                writer.join().expect("the writer completed") > 0,
                "the writer never replaced the document the reads were beside"
            );
        });
        fs::remove_dir_all(&root).ok();
    }

    /// A refusal that outlasts a replacement is the host's answer, reported as
    /// it gave it and naming the document, rather than waited on for ever.
    #[test]
    fn a_published_document_the_host_goes_on_refusing_is_reported_as_the_refusal() {
        let root = scratch("read-refused");
        let path = root.join("launch.json");
        write_json(&path, &serde_json::json!({"ok": true})).expect("a document");

        let watch = disk::watching(Some(disk::Step::Read));
        let began = std::time::Instant::now();
        let strict = read_json::<serde_json::Value>(&path);
        let missed = read_json_opt::<serde_json::Value>(&path);
        drop(watch);

        match strict {
            Err(Error::Ledger {
                path: named,
                source,
            }) if named == path && source.kind() == io::ErrorKind::PermissionDenied => {}
            other => panic!("a refusal that did not end was not reported as it: {other:?}"),
        }
        assert!(missed.is_none(), "a refused read produced a document");
        assert!(
            began.elapsed() >= PUBLISHED_READ_PATIENCE * 2,
            "a refusal was given up on before the replacement it could be had ended"
        );
        fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn a_refused_rename_is_reported_leaves_no_temporary_and_keeps_the_destination() {
        for durability in [Durability::Record, Durability::Projection] {
            let root = scratch(&format!("unpublishable-{durability:?}"));
            let path = root.join("board.md");
            let temp = temporary(&path);
            fs::create_dir_all(&path).expect("a destination no rename can replace");
            fs::write(path.join("kept.md"), "what the destination held").expect("it holds one");

            let refused = write_atomic(&path, b"the document that cannot land", durability);

            let Err(Error::Ledger { path: named, .. }) = refused else {
                panic!("{durability:?} did not report a rename onto a directory: {refused:?}");
            };
            assert_eq!(
                named, path,
                "the refusal named something other than the destination"
            );
            assert!(
                !temp.exists(),
                "{durability:?} left the temporary of a write it could not publish: {}",
                temp.display()
            );
            assert_eq!(
                fs::read_to_string(path.join("kept.md")).expect("the destination reads"),
                "what the destination held"
            );
            fs::remove_dir_all(&root).ok();
        }
    }

    /// A CLI caller cannot pre-place an obstruction at a temporary name chosen
    /// from the writer's pid and thread id; this test can name it directly.
    #[test]
    fn a_temporary_this_host_will_not_open_is_reported_and_leaves_the_destination_alone() {
        let root = scratch("unopenable");
        let path = root.join("board.md");
        let temp = temporary(&path);
        fs::write(&path, "the document before").expect("a destination to leave alone");
        fs::create_dir_all(&temp).expect("a temporary name no file can take");

        let refused = write_atomic(&path, b"the document never written", Durability::Record);

        assert!(
            matches!(refused, Err(Error::Ledger { .. })),
            "a temporary that could not be opened was not reported: {refused:?}"
        );
        assert_eq!(
            fs::read_to_string(&path).expect("the destination reads"),
            "the document before",
            "the destination moved for a write that never reached it"
        );
        assert!(
            temp.is_dir(),
            "the clearing removed something this write did not put there"
        );
        fs::remove_dir_all(&root).ok();
    }

    /// A record reaches the disk on both sides of the rename that publishes it:
    /// its contents before, and the directory entry that names them after.
    ///
    /// The order is the whole of what [`Durability::Record`] promises, and the
    /// promise is about a host that stops between two of those steps — which
    /// nothing here can arrange. So what is read back is what this write asked
    /// the host for, recorded by `disk` as each call was made against the real
    /// filesystem, through `write_atomic` rather than by reading it.
    #[test]
    fn a_record_is_synced_before_its_rename_and_its_entry_after_it() {
        let root = scratch("record-reaches-the-disk");
        let path = root.join("checkpoint.json");

        let watch = disk::watching(None);
        write_atomic(&path, b"the record", Durability::Record).expect("it is published");
        let asked = watch.asked();
        drop(watch);

        assert_eq!(
            asked,
            vec![disk::Step::Contents, disk::Step::Publish, disk::Step::Entry],
            "a record did not reach the disk on both sides of the rename that published it"
        );
        assert_eq!(
            fs::read_to_string(&path).expect("the destination reads"),
            "the record"
        );
        fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn a_record_syncs_each_new_parent_entry_before_publishing() {
        let root = scratch("new-record-parents");
        let path = root.join("one").join("two").join("checkpoint.json");

        let watch = disk::watching(None);
        write_atomic(&path, b"the record", Durability::Record).expect("it is published");
        let asked = watch.asked();
        drop(watch);

        // A crash between directory creation and publication cannot be induced in a
        // process test. Record the real filesystem calls instead: without either
        // parent sync this order loses an Entry before Contents.
        assert_eq!(
            asked,
            vec![
                disk::Step::Entry,
                disk::Step::Entry,
                disk::Step::Contents,
                disk::Step::Publish,
                disk::Step::Entry,
            ],
            "a new parent was not synced before its record was published"
        );
        assert_eq!(
            fs::read_to_string(&path).expect("the destination reads"),
            "the record"
        );
        fs::remove_dir_all(&root).ok();
    }

    /// Relative, because that is where a new parent's own parent is `""` rather
    /// than a directory: the sync has to be asked of `.`, which is what it names.
    #[test]
    fn a_record_under_a_new_relative_parent_syncs_the_working_directory_entry() {
        struct Removed(PathBuf);
        impl Drop for Removed {
            fn drop(&mut self) {
                fs::remove_dir_all(&self.0).ok();
            }
        }
        let dir = PathBuf::from(format!(
            ".onepipeline-ledger-relative-{}-{:?}",
            sys::pid(),
            std::thread::current().id()
        ));
        let _removed = Removed(dir.clone());
        let path = dir.join("checkpoint.json");

        let watch = disk::watching(None);
        write_atomic(&path, b"the record", Durability::Record).expect("it is published");
        let asked = watch.asked();
        drop(watch);

        assert_eq!(
            asked,
            vec![
                disk::Step::Entry,
                disk::Step::Contents,
                disk::Step::Publish,
                disk::Step::Entry,
            ],
            "a new relative parent was not synced before its record was published"
        );
        assert_eq!(
            fs::read_to_string(&path).expect("the destination reads"),
            "the record"
        );
    }

    #[test]
    fn a_refused_new_parent_sync_reports_the_destination() {
        let root = scratch("refused-new-parent");
        let path = root.join("new").join("checkpoint.json");
        let temp = temporary(&path);

        // No host process can be made to lose a directory sync on demand. The
        // watcher refuses the actual sync call; omitting that call would return Ok.
        let watch = disk::watching(Some(disk::Step::Entry));
        let reported = write_atomic(&path, b"the record", Durability::Record);
        let asked = watch.asked();
        drop(watch);

        assert_eq!(
            asked,
            vec![disk::Step::Entry],
            "the parent sync was skipped"
        );
        let Err(Error::Ledger { path: named, .. }) = reported else {
            panic!("a refused parent sync was not reported: {reported:?}");
        };
        assert_eq!(named, path);
        assert!(!path.exists(), "a failed write published its destination");
        assert!(!temp.exists(), "a failed write left its temporary");
        fs::remove_dir_all(&root).ok();
    }

    /// A projection is published by the rename and nothing else.
    ///
    /// Not an optimisation left unstated: the shadow store is rewritten from the
    /// run's journal whenever the run is relaunched, so a sync per document buys
    /// durability for a file that is rebuilt anyway — about a hundred of them per
    /// write-back pass. A CLI reader can check the published bytes, but cannot
    /// observe the absence of sync calls; this watcher records those real calls.
    #[test]
    fn a_projection_is_published_by_its_rename_alone() {
        let root = scratch("projection-reaches-no-disk");
        let path = root.join("000-node.md");

        let watch = disk::watching(None);
        write_atomic(&path, b"the projection", Durability::Projection).expect("it is published");
        let asked = watch.asked();
        drop(watch);

        assert_eq!(
            asked,
            vec![disk::Step::Publish],
            "a projection asked the disk for more than the rename that publishes it"
        );
        assert_eq!(
            fs::read_to_string(&path).expect("the destination reads"),
            "the projection"
        );
        fs::remove_dir_all(&root).ok();
    }

    /// The destination each refusal leaves: one refused before the rename keeps
    /// the record it replaced, and one refused after it holds the new record the
    /// rename already published, whose durability the failure leaves unconfirmed.
    #[test]
    fn a_sync_the_host_refuses_is_a_failed_write_that_leaves_no_temporary() {
        for (refused, left) in [
            (disk::Step::Contents, "the record before"),
            (disk::Step::Entry, "the record"),
        ] {
            let root = scratch(&format!("refused-{refused:?}"));
            let path = root.join("checkpoint.json");
            let temp = temporary(&path);
            fs::write(&path, "the record before").expect("a record to replace");

            let watch = disk::watching(Some(refused));
            let reported = write_atomic(&path, b"the record", Durability::Record);
            drop(watch);

            let Err(Error::Ledger { path: named, .. }) = reported else {
                panic!("a refused {refused:?} was not reported as a failed write: {reported:?}");
            };
            assert_eq!(
                named, path,
                "a refused {refused:?} named something other than the destination"
            );
            assert!(
                !temp.exists(),
                "a refused {refused:?} left the temporary of a write that failed: {}",
                temp.display()
            );
            assert_eq!(
                fs::read_to_string(&path).expect("the destination reads"),
                left,
                "a refused {refused:?} left the wrong record at the destination"
            );
            fs::remove_dir_all(&root).ok();
        }
    }

    /// A fragment a dead writer left is cut back to the last boundary, and what
    /// it cost is recorded beside the store rather than quietly repaired.
    #[test]
    fn an_append_heals_a_fragment_and_records_what_it_discarded() {
        let root = scratch("heal");
        let path = root.join("events.jsonl");
        append_line(&path, "first").expect("appended");
        let whole = fs::read_to_string(&path).expect("the file reads");
        fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .and_then(|mut file| std::io::Write::write_all(&mut file, b"{\"half\":"))
            .expect("the fragment is written");

        append_line(&path, "second").expect("appended");

        assert_eq!(
            fs::read_to_string(&path).expect("the file reads"),
            format!("{whole}second\n"),
            "the heal cut into a whole record, or left the fragment in"
        );
        let recorded = torn_tails(&path);
        assert_eq!(recorded.len(), 1, "{recorded:?}");
        assert_eq!(recorded[0].offset, whole.len() as u64);
        assert_eq!(recorded[0].bytes, 8);
        assert_eq!(recorded[0].healed_by, sys::pid());
        // The next append meets a store that ends on a boundary and records
        // nothing further: healing is not something a reader sees twice.
        append_line(&path, "third").expect("appended");
        assert_eq!(torn_tails(&path).len(), 1);
        fs::remove_dir_all(&root).ok();
    }

    /// A store whose *whole* content is one unterminated fragment.
    ///
    /// The measured shape of this loss: sixteen kilobytes with no newline in
    /// them at all. There is no boundary to cut back to but the start of the
    /// file, and the whole of what is discarded is reported.
    #[test]
    fn a_store_that_is_nothing_but_a_fragment_heals_to_empty_and_says_so() {
        let root = scratch("heal-whole");
        let path = root.join("events.jsonl");
        fs::write(&path, "x".repeat(70 * 1024)).expect("the fragment is written");

        append_line(&path, "first").expect("appended");

        assert_eq!(
            fs::read_to_string(&path).expect("the file reads"),
            "first\n"
        );
        let recorded = torn_tails(&path);
        assert_eq!(recorded.len(), 1, "{recorded:?}");
        assert_eq!(recorded[0].offset, 0);
        assert_eq!(recorded[0].bytes, 70 * 1024);
        fs::remove_dir_all(&root).ok();
    }

    /// The log of tears is named from the store it is about, and reads as
    /// nothing when there has never been one.
    #[test]
    fn a_store_that_lost_nothing_records_nothing() {
        let root = scratch("torn-absent");
        let path = root.join("events.jsonl");
        assert_eq!(
            torn_tail_log(&path),
            root.join("events.jsonl.torn"),
            "the loss log is not beside the store it is about"
        );
        assert!(torn_tails(&path).is_empty());
        append_line(&path, "first").expect("appended");
        assert!(
            torn_tails(&path).is_empty(),
            "an append that healed nothing reported a loss"
        );
        fs::remove_dir_all(&root).ok();
    }

    /// A runs root holding flows lists exactly its runs, and names no skipped
    /// root for the directory the flows are kept in: it is no claim to be a run.
    #[test]
    fn a_runs_root_holding_flows_lists_exactly_its_runs() {
        let root = scratch("index-flows");
        for name in ["b-run", "a-run"] {
            let paths = RunPaths::under(&root, name);
            paths.create().expect("a run directory");
            write_json(&paths.launch(), &serde_json::json!({})).expect("a launch record");
        }
        let flow = crate::flow::paths(&root, "plan");
        fs::create_dir_all(flow.channel_dir()).expect("a flow's channel");
        fs::create_dir_all(flow.watchers()).expect("a flow's leases");
        write_json(
            &flow.dir.join("flow.json"),
            &serde_json::json!({"flow_id": "plan"}),
        )
        .expect("a flow record");

        let index = all_runs(&root);
        assert_eq!(
            index
                .runs
                .iter()
                .map(|run| run.run.as_str())
                .collect::<Vec<_>>(),
            ["a-run", "b-run"]
        );
        assert!(index.skipped.is_empty(), "{:?}", index.skipped);
        fs::remove_dir_all(&root).ok();
    }

    /// A directory that is not a run is a **rejection**, and it comes back named.
    ///
    /// The reading it replaces: the same root reported two runs and said nothing
    /// at all about the third directory, so a reader could not tell a root that
    /// holds nothing from one whose contents were refused.
    #[test]
    fn only_directories_with_a_launch_record_are_runs_and_the_rest_are_named() {
        let root = scratch("index");
        for name in ["b-run", "a-run"] {
            let paths = RunPaths::under(&root, name);
            paths.create().expect("a run directory");
            write_json(&paths.launch(), &serde_json::json!({})).expect("a launch record");
        }
        fs::create_dir_all(root.join("scratch")).expect("a directory that records no run");
        fs::write(root.join("notes.txt"), "not a run root").expect("a file beside the runs");
        // A launch record that is there and is not a record: absent and "present
        // as something else" are different things to tell a reader.
        fs::create_dir_all(RunPaths::under(&root, "impostor").launch())
            .expect("a launch record that is a directory");

        let index = all_runs(&root);
        let ids: Vec<String> = index.runs.iter().map(|r| r.run.clone()).collect();
        assert_eq!(ids, vec!["a-run".to_string(), "b-run".to_string()]);
        // Each directory is named with its own reason; the file never claimed to
        // be a run, so nothing is claimed about it either.
        let refused: Vec<(PathBuf, String)> = index
            .skipped
            .iter()
            .map(|root| (root.path.clone(), root.reason.clone()))
            .collect();
        assert_eq!(refused.len(), 2, "{refused:?}");
        assert_eq!(refused[0].0, root.join("impostor"));
        assert!(refused[0].1.contains("is not a file"), "{refused:?}");
        assert_eq!(refused[1].0, root.join("scratch"));
        assert!(refused[1].1.contains("no launch.json"), "{refused:?}");

        // A root nobody has written to holds nothing to reject.
        assert_eq!(all_runs(&root.join("missing")), RunIndex::default());
        fs::remove_dir_all(&root).ok();
    }

    /// The lock names the process *and* proves it is still that process.
    ///
    /// A pid alone is what a two-day-old lock has, and a pid the host has since
    /// reused answers a liveness probe as alive — which is how a dead run's
    /// dispatches were rendered as a live fleet.
    #[test]
    fn a_lock_records_the_holders_start_token_beside_its_pid() {
        let root = scratch("stamp");
        let paths = RunPaths::under(&root, "demo");
        paths.create().expect("the run directory");

        let held = OwnershipLock::acquire(&paths, "drive").expect("the lock is taken");
        let record: LockRecord = read_json(&paths.lock()).expect("the lock reads back");
        assert_eq!(record.pid, sys::pid());
        assert!(
            sys::process_start_token(sys::pid())
                .expect("this host says when a process started")
                .matches(&record.started),
            "the lock's stamp is not this process's own start"
        );
        assert!(!record.started.is_empty());
        held.release();
        fs::remove_dir_all(&root).ok();
    }

    /// A dispatch claims the process its work is in, and gives the claim up when
    /// the dispatch ends.
    ///
    /// The registry's whole contract in one place: while a dispatch is running
    /// the run says which process it is running in and proves that pid is still
    /// that process, and the moment the dispatch ends — however it ends, because
    /// the claim is given up by being dropped — the run stops saying so. A
    /// registry that kept the entry would send a later stop at whatever the host
    /// had handed the pid to next.
    #[test]
    fn a_dispatch_claims_the_process_it_runs_in_and_gives_it_up_when_it_ends() {
        let root = scratch("dispatches");
        let paths = RunPaths::under(&root, "demo");
        paths.create().expect("the run directory");
        assert!(
            dispatches_of(&paths)
                .expect("a run that has dispatched nothing has an empty registry")
                .is_empty(),
            "a run that has dispatched nothing claimed a process"
        );

        let claim = claim_dispatch(&paths, "build", sys::pid()).expect("the dispatch is recorded");
        let recorded = dispatches_of(&paths).expect("the registry reads");
        assert_eq!(recorded.len(), 1, "{recorded:?}");
        assert_eq!(recorded[0].node, "build");
        assert_eq!(recorded[0].pid, sys::pid());
        assert_eq!(recorded[0].host, sys::hostname());
        assert!(
            sys::process_start_token(sys::pid())
                .expect("this host says when a process started")
                .matches(&recorded[0].started),
            "the entry's stamp is not this process's own start: {recorded:?}"
        );

        drop(claim);
        assert!(
            dispatches_of(&paths)
                .expect("the registry reads")
                .is_empty(),
            "a dispatch that ended left the run claiming its process"
        );
        fs::remove_dir_all(&root).ok();
    }

    /// Two dispatches inside one process are two entries, and each ends alone.
    ///
    /// The library backend runs a node's dispatch **in the driver**, so a run at
    /// any concurrency above one has several live dispatches sharing a pid. Keyed
    /// by pid alone they were one entry: the second overwrote the first, and
    /// whichever ended first took the survivor's registration with it — leaving a
    /// live dispatch nothing could find, which is the failure this registry
    /// exists to make impossible.
    #[test]
    fn two_dispatches_in_one_process_are_two_entries_and_each_ends_alone() {
        let root = scratch("dispatches-shared-process");
        let paths = RunPaths::under(&root, "demo");
        paths.create().expect("the run directory");

        let first = claim_dispatch(&paths, "first", sys::pid()).expect("the first is recorded");
        let second = claim_dispatch(&paths, "second", sys::pid()).expect("the second is recorded");
        let nodes = |paths: &RunPaths| {
            let mut named: Vec<String> = dispatches_of(paths)
                .expect("the registry reads")
                .into_iter()
                .map(|held| held.node)
                .collect();
            named.sort();
            named
        };
        assert_eq!(
            nodes(&paths),
            vec!["first".to_string(), "second".to_string()],
            "two dispatches in one process did not record two entries"
        );

        drop(first);
        assert_eq!(
            nodes(&paths),
            vec!["second".to_string()],
            "a dispatch that ended took a live one's registration with it"
        );
        drop(second);
        assert!(dispatches_of(&paths)
            .expect("the registry reads")
            .is_empty());
        fs::remove_dir_all(&root).ok();
    }

    /// A claim removes its **own** entry and never the one that replaced it.
    ///
    /// The host reissues pids, so the entry under one is this dispatch's only
    /// while the process behind it is. A claim that removed the file by name
    /// would, on the ordering that matters — a dispatch ending just as a later
    /// one starts in a pid the host has recycled — delete a live dispatch's
    /// entry and leave that process findable by nothing.
    #[test]
    fn a_claim_that_ends_leaves_a_later_dispatchs_entry_alone() {
        let root = scratch("dispatches-reused");
        let paths = RunPaths::under(&root, "demo");
        paths.create().expect("the run directory");

        let first = claim_dispatch(&paths, "build", sys::pid()).expect("the dispatch is recorded");
        // The same pid, claimed again by what stands in here for a later process
        // wearing it: the entry is rewritten with a start this one does not have.
        write_json(
            &paths.dispatch(sys::pid(), 0),
            &DispatchRecord {
                started: "the process that took it, which is not the first one".into(),
                ..dispatches_of(&paths).expect("the registry reads")[0].clone()
            },
        )
        .expect("the entry is rewritten");

        drop(first);
        let recorded = dispatches_of(&paths).expect("the registry reads");
        assert_eq!(
            recorded.len(),
            1,
            "a dispatch that ended removed an entry it did not write: {recorded:?}"
        );
        fs::remove_dir_all(&root).ok();
    }

    /// Every entry, in pid order.
    ///
    /// Ordered because a teardown acts on them, and a directory listing comes in
    /// whatever order the host gives — so a run's stop would reach its processes
    /// in a different order each time it was asked.
    #[test]
    fn the_registry_reads_in_pid_order() {
        let root = scratch("dispatches-order");
        let paths = RunPaths::under(&root, "demo");
        paths.create().expect("the run directory");
        for (node, pid) in [("later", 900_u32), ("earlier", 90), ("middle", 300)] {
            write_json(
                &paths.dispatch(pid, 0),
                &DispatchRecord {
                    node: node.to_string(),
                    pid,
                    host: sys::hostname(),
                    dispatched_at: sys::now_rfc3339(),
                    started: "a start this host once reported".into(),
                },
            )
            .expect("an entry");
        }

        let read: Vec<u32> = dispatches_of(&paths)
            .expect("the registry reads")
            .iter()
            .map(|held| held.pid)
            .collect();
        assert_eq!(read, vec![90, 300, 900]);
        fs::remove_dir_all(&root).ok();
    }

    /// A dispatch that ends while the registry is being read takes its record with
    /// it between the listing and the read, and the rest of the registry still reads.
    ///
    /// A link to nothing is that entry held still: the directory lists it and
    /// reading it finds no file.
    #[cfg(unix)]
    #[test]
    fn an_entry_gone_between_the_listing_and_the_read_is_a_dispatch_that_ended() {
        let root = scratch("dispatches-ended");
        let paths = RunPaths::under(&root, "demo");
        paths.create().expect("the run directory");
        let running = DispatchRecord {
            node: "build".into(),
            pid: 4_242,
            host: sys::hostname(),
            dispatched_at: sys::now_rfc3339(),
            started: "a start this host once reported".into(),
        };
        write_json(&paths.dispatch(running.pid, 0), &running).expect("an entry");
        std::os::unix::fs::symlink(root.join("removed"), paths.dispatch(90, 0))
            .expect("an entry that lists and does not read");

        assert_eq!(
            dispatches_of(&paths).expect("the registry reads without the ended dispatch"),
            vec![running]
        );
        fs::remove_dir_all(&root).ok();
    }

    /// Every way a registry can fail to be read is a failure, and none of them
    /// is an empty registry.
    ///
    /// "Nothing is registered" and "what is registered cannot be read" are
    /// opposite answers for the caller that acts on them, and this reader's whole
    /// job is to keep them apart: the first says a run has no work running, the
    /// second says nobody knows. Each of these was once the same empty vector.
    ///
    /// A field this build does not know is **not** one of them, and that is the
    /// first thing asserted below: an entry from another build of this crate is a
    /// live process a stop has to reach, and refusing the whole registry over a
    /// key is how a run's work becomes unreachable.
    #[test]
    fn a_registry_this_build_cannot_read_is_reported_and_never_read_as_an_empty_one() {
        let root = scratch("dispatches-unreadable");
        let paths = RunPaths::under(&root, "demo");
        paths.create().expect("the run directory");
        let usable = DispatchRecord {
            node: "build".into(),
            pid: 4_242,
            host: sys::hostname(),
            dispatched_at: sys::now_rfc3339(),
            started: "a start this host once reported".into(),
        };

        fs::write(
            paths.dispatch(usable.pid, 0),
            serde_json::to_string(&serde_json::json!({
                "node": usable.node,
                "pid": usable.pid,
                "host": usable.host,
                "dispatched_at": usable.dispatched_at,
                "started": usable.started,
                "reaped_by": "a build that came later",
            }))
            .expect("an entry from a newer writer"),
        )
        .expect("an entry");
        assert_eq!(
            dispatches_of(&paths).expect("an entry from a newer writer reads"),
            vec![usable.clone()],
            "an entry carrying a field this build does not know took the whole registry with it"
        );

        for (what, entry) in [
            (
                "a record that is not JSON at all",
                "not an entry".to_string(),
            ),
            (
                "a record missing the stamp entirely",
                serde_json::to_string(&serde_json::json!({
                    "node": usable.node,
                    "pid": usable.pid,
                    "host": usable.host,
                    "dispatched_at": usable.dispatched_at,
                }))
                .expect("an entry from a writer that recorded no stamp"),
            ),
            (
                "a record whose stamp proves nothing",
                serde_json::to_string(&DispatchRecord {
                    started: String::new(),
                    ..usable.clone()
                })
                .expect("an unstamped entry"),
            ),
        ] {
            fs::write(paths.dispatch(usable.pid, 0), entry).expect("an entry");
            let refused =
                dispatches_of(&paths).expect_err(&format!("{what} was read as a registry"));
            assert!(
                refused.to_string().contains(&usable.pid.to_string()),
                "the refusal over {what} does not name what caused it: {refused}"
            );
        }

        // And the registry that is not there at all. Every run this build creates
        // has one, so its absence is something having taken it away — which is
        // not the same fact as a run that has dispatched nothing, and answering
        // it the same way is what this reader refuses to do.
        fs::remove_dir_all(paths.dispatches()).expect("the registry is taken away");
        let refused = dispatches_of(&paths)
            .expect_err("a registry that is not there was read as a run with nothing running");
        assert!(
            refused
                .to_string()
                .contains(&paths.dispatches().display().to_string()),
            "the refusal does not name the registry it could not read: {refused}"
        );
        fs::remove_dir_all(&root).ok();
    }

    /// A dispatch this run cannot record is a dispatch this run does not run.
    ///
    /// The claim is the trust boundary, not bookkeeping around one: an entry
    /// that was not written is a process no view will show and no stop will
    /// reach, on a run whose own records say it has nothing running. So the
    /// caller is handed the failure — both ways it can happen — and ends the
    /// dispatch with it rather than running work nothing can find.
    #[test]
    fn a_dispatch_the_registry_cannot_record_is_refused() {
        let root = scratch("dispatches-unwritable");
        let paths = RunPaths::under(&root, "demo");
        paths.create().expect("the run directory");

        // A host that will not say when the process started: nothing could prove
        // that pid is still this run's work, so there is no entry to write.
        let reaped = sys::reaped_pid();
        let refused = claim_dispatch(&paths, "build", reaped)
            .expect_err("a dispatch nothing can stamp was recorded anyway");
        assert!(
            refused.to_string().contains(&reaped.to_string()),
            "the refusal does not name the process it could not stamp: {refused}"
        );

        // And a registry that cannot be written at all, with a file where its
        // directory has to go — a host that is otherwise perfectly healthy.
        fs::remove_dir_all(paths.dispatches()).expect("the registry is taken away");
        fs::write(paths.dispatches(), "not a directory").expect("something in the way");
        let refused = claim_dispatch(&paths, "build", sys::pid())
            .expect_err("a claim that could not be written was reported as held");
        assert!(
            refused
                .to_string()
                .contains(&paths.dispatches().display().to_string()),
            "the refusal does not name what it could not write: {refused}"
        );
        fs::remove_dir_all(&root).ok();
    }

    /// A lock written before the stamp existed still reads, and still round-trips
    /// without gaining a field it never had.
    #[test]
    fn a_lock_without_a_start_token_reads_and_is_written_back_without_one() {
        let record: LockRecord = serde_json::from_str(
            r#"{"pid":1,"host":"h","acquired_at":"2026-01-01T00:00:00.000Z","verb":"drive"}"#,
        )
        .expect("a lock from a build that predates the stamp");
        assert!(record.started.is_empty());
        let written = serde_json::to_string(&record).expect("it serializes");
        assert!(!written.contains("started"), "{written}");
    }

    /// A launch record an older build wrote, whose bus configuration's codec
    /// predates `select` and `frames`: the real one under `tests/recorded/launch/`.
    const OLDER_RECORD: &str =
        include_str!("../tests/recorded/launch/otg-closed-state-writes-status.json");

    fn older_record() -> (LaunchRecord, serde_json::Value) {
        let recorded: serde_json::Value =
            serde_json::from_str(OLDER_RECORD).expect("the older record is JSON");
        let codec = &recorded["bus_config"]["codecs"]["onejudge"];
        assert!(codec.get("select").is_none() && codec.get("frames").is_none());
        let record: LaunchRecord =
            serde_json::from_str(OLDER_RECORD).expect("the older record is read");
        (record, recorded)
    }

    /// The codec fields the linked bus requires and the older record does not
    /// carry are read as empty, and the record is written back as it was.
    #[test]
    fn an_older_records_bus_config_reads_with_its_missing_codec_fields_empty() {
        let (record, recorded) = older_record();
        let bus = record
            .bus_config
            .as_ref()
            .expect("the record names a bus config");
        let codec = &bus.config().codecs[&"onejudge".parse().expect("a codec name")];
        assert_eq!(codec.select, "");
        assert!(codec.frames.is_empty());
        assert_eq!(codec.reply_window_seconds.map(NonZeroU64::get), Some(3000));
        assert!(bus.launched_with_validators());
        assert_eq!(
            serde_json::to_value(&record).expect("the record serializes")["bus_config"],
            recorded["bus_config"],
            "the bus configuration was not written back as recorded"
        );
        // A configuration this build launched is written as the bus writes it.
        let launched = RecordedBusConfig::from(bus.config().clone());
        assert_eq!(
            serde_json::to_value(&launched).expect("it serializes"),
            serde_json::to_value(bus.config()).expect("it serializes")
        );
    }

    /// A record whose bus configuration carries `validators` was launched with
    /// them whatever the key holds, and is written back holding exactly that; one
    /// without the key was not.
    #[test]
    fn a_recorded_validators_key_marks_the_run_launched_with_them_whatever_it_holds() {
        for declared in [
            serde_json::json!([]),
            serde_json::Value::Null,
            serde_json::json!("not a list"),
        ] {
            let mut recorded: serde_json::Value =
                serde_json::from_str(OLDER_RECORD).expect("the older record is JSON");
            recorded["bus_config"]["validators"] = declared.clone();
            let record: LaunchRecord =
                serde_json::from_value(recorded.clone()).expect("the record is read");
            let bus = record.bus_config.as_ref().expect("a bus config");
            assert!(bus.launched_with_validators(), "{declared}");
            assert_eq!(
                serde_json::to_value(&record).expect("it serializes")["bus_config"],
                recorded["bus_config"]
            );
        }
        let mut recorded: serde_json::Value =
            serde_json::from_str(OLDER_RECORD).expect("the older record is JSON");
        recorded["bus_config"]
            .as_object_mut()
            .expect("a bus config object")
            .remove("validators");
        let record: LaunchRecord = serde_json::from_value(recorded).expect("the record is read");
        assert!(!record
            .bus_config
            .expect("a bus config")
            .launched_with_validators());
    }

    /// A record whose bus configuration is not one at all is still refused, and
    /// says why: best-effort covers a field a later bus requires, not garbage.
    #[test]
    fn a_bus_config_that_is_not_one_is_still_refused() {
        let mut recorded: serde_json::Value =
            serde_json::from_str(OLDER_RECORD).expect("the older record is JSON");
        recorded["bus_config"]["codecs"]["onejudge"]["select"] = serde_json::json!(7);
        let refused = serde_json::from_value::<LaunchRecord>(recorded)
            .expect_err("a codec whose select is not a string");
        assert!(refused.to_string().contains("invalid type"), "{refused}");
    }

    /// A `serve` that resolves the older record's codec — the bus's own
    /// `ConfiguredCodec::new`, which `Bus::serve` is driven through — is refused
    /// naming the field the record did not carry, and the same codec with that
    /// field described is served.
    #[test]
    fn a_serve_resolving_an_older_records_codec_is_refused_naming_the_field() {
        let (record, _) = older_record();
        let config = record.bus_config.expect("a bus config").config().clone();
        let name: onemessagebus::CodecName = "onejudge".parse().expect("a codec name");
        let codec = config.codecs[&name].clone();
        let refused = onemessagebus::ConfiguredCodec::new(name.clone(), codec.clone())
            .expect_err("a codec the record did not fully describe");
        assert_eq!(
            refused,
            "codecs.onejudge.select is not a dot-separated object path"
        );

        let selected = onemessagebus::CodecConfig {
            select: "op".to_owned(),
            ..codec.clone()
        };
        let refused = onemessagebus::ConfiguredCodec::new(name.clone(), selected.clone())
            .expect_err("a codec naming no frames");
        assert_eq!(refused, "codecs.onejudge.frames is empty");

        let described = onemessagebus::CodecConfig {
            frames: [(
                "judge".to_owned(),
                onemessagebus::FrameConfig {
                    schema: crate::channel::layout::SURFACE_SCHEMA,
                    bindings: vec![onemessagebus::Binding {
                        when: None,
                        action: onemessagebus::BindingAction::Refuse {
                            message: "not here".to_owned(),
                        },
                    }],
                },
            )]
            .into(),
            ..selected
        };
        let mut served = onemessagebus::ConfiguredCodec::new(name, described)
            .expect("the codec, fully described, resolves");
        let dir = scratch("older-codec-serve");
        let bus = onemessagebus::Config::local(&dir, Some(crate::channel::layout::PLANNER_CHANNEL))
            .resolve(
                &onemessagebus::Layouts::new()
                    .with(std::sync::Arc::new(crate::channel::layout::PlannerChannel)),
                &onemessagebus::TransportKinds::builtin(),
            )
            .expect("the channel resolves");
        let mut written = Vec::new();
        bus.serve(
            &crate::channel::layout::SURFACES
                .parse()
                .expect("a queue name"),
            &mut served,
            &onemessagebus::ServeOptions::default(),
            Box::new(std::io::Cursor::new(Vec::new())),
            &mut written,
        )
        .expect("the resolved codec is served");
        let _ = fs::remove_dir_all(&dir);
    }
}
