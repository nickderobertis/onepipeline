//! `onepipeline` owns a task DAG, executes it over
//! [`oneagentgraph`](https://github.com/nickderobertis/oneagentgraph) and
//! [`onevcs`](https://github.com/nickderobertis/onevcs), and merges the three
//! libraries' event streams into one.
//!
//! Dependency direction is one-way: `onepipeline` → `{oneagentgraph, onevcs}`.
//! Agent, harness, and model selection stay in the first; repository identities,
//! sessions, and publication stay in the second. This crate composes them and
//! owns the DAG, its continuous execution, the planner channel, and the
//! [executor seam](executor) that decides *where* a dispatch runs.
//!
//! # The surface, and what is behind it
//!
//! Every public item here is named by
//! [`docs/contract.md`](../../../docs/contract.md) — the approved contract,
//! committed verbatim — and the engine implementing it is private, so a
//! consumer can only reach what the contract promised.
//! `tests/contract.rs` drives the fixtures out of that document through these
//! types, so the two cannot drift.
//!
//! A plan is not a file: it is one **project** of a
//! [`onetaskgraph`](https://github.com/nickderobertis/onetaskgraph) store, named
//! by its qualified id and read through that product's own binary. What this
//! crate owns is the run — its journal, its ledger, and the graph it projects
//! from them — and the plan's *definition* stays where the user already tracks
//! their work.
//!
//! A run's durable state is one directory: the plan it was launched with, the
//! merged event store every view reads, the run's own result, the channel's
//! transport, and — beside the store — the account of any record a writer left
//! half-written. The process driving the run is that ledger's **single writer**,
//! guarded by the run's ownership lock; everything else reads.
//!
//! Composition is by subprocess. The agents come from `oneagentgraph` and the
//! clones, publications, and change requests from `onevcs`, each reached
//! through its own CLI — so a build of either that still refuses will make the
//! dispatches this crate starts refuse too.
//!
//! Where the contract could not be compiled exactly as written, the code
//! compiles against what does exist and the divergence is recorded in
//! [`docs/contract-divergences.md`](../../../docs/contract-divergences.md) for
//! the planner who owns the contract. Every entry there has now been ruled on
//! and the contract amended to carry the ruling.

#![warn(missing_docs)]

pub mod agents;
pub mod branchname;
pub mod channel;
pub mod cli;
pub mod controls;
pub mod error;
pub mod event;
pub mod executor;
pub mod filter;
/// Human attention contract.
pub mod human_items;
pub mod journal;
pub mod maintenance;
pub mod note;
pub mod payload;
pub mod plan;
pub mod provenance;
pub mod report;
pub mod rules;
pub mod sealed;
pub mod skills;
pub mod telemetry;
pub mod templates;
pub mod verbs;
pub mod views;
pub mod vocabulary;

// The engine behind the contract's surface. These modules are private on
// purpose: `docs/contract.md` names the plan schema, the channel, the executor
// seam, the rules grammar, the views, and the report retention path, and a
// public item it does not name is a promise this crate did not make. The binary
// reaches them through [`run`](crate::run).
mod adoptable;
mod agentgraph;
mod aim;
mod appendstamp;
mod ask;
mod boundary;
mod changes;
mod checkouts;
mod checkpoint;
mod checkwatch;
mod closures;
mod commandstep;
mod composition;
mod concurrency;
mod continuation;
mod criteria;
mod criteria_groups;
mod crossdag;
mod destination;
mod discharge;
mod dispatchenv;
mod driver;
mod edits;
mod engine;
mod filewatch;
mod findings;
mod flow;
mod flowwatch;
mod freespace;
mod graph;
mod guard;
mod heartbeat;
mod home;
mod hookmigrate;
mod hooks;
mod hostphases;
mod hostview;
mod journal_heads;
mod journal_selected;
mod labels;
mod land;
mod ledger;
mod lifecycle;
mod lockwaits;
mod loopstats;
mod merge_path;
mod ordering;
mod plancheck;
mod planedit;
mod planoutputs;
mod planreview;
mod pool;
mod projection;
mod provisioning;
mod publicid;
mod readjust;
#[cfg(test)]
mod readprobe;
mod refusal;
mod release;
mod rendercost;
mod reply;
mod repofacts;
mod review;
mod review_fetch;
mod review_known;
mod review_refresh;
mod ruling;
mod shutdown;
mod spans;
mod stack;
mod stopguard;
mod storeops;
mod storerequests;
mod summary;
mod supersession;
mod sys;
mod taskgraph;
mod timescale;
mod trigger;
mod unanswered;
mod unpublished;
mod unwatched;
mod usage;
mod user_words;
mod vcs;
mod watch;
mod watchers;
mod withdrawal;
mod withdrawals;
mod writeback;
mod yaml;

pub use error::{Error, Result};

/// The release of this crate a consumer is linking.
///
/// A host that pins this engine and separately pins a reader of the run store it
/// writes has nothing else to hold the two to one another: the retention path
/// and the resolution path are the same promise only where both sides are the
/// same release, and this is how each side says which one it is.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Execute one parsed command line.
///
/// The binary is this function plus argument parsing and an exit code, so every
/// journey a user can reach is reachable from a test that drives the same
/// entry point the binary does.
pub fn run(cli: cli::Cli) -> Result<i32> {
    // The event registry is not built here: `event::registry` builds it the
    // first time a verb emits or checks a record, so a verb that does neither —
    // most short commands — never pays for its documents.
    let startup = spans::begin();
    hostphases::mark("run");
    // Reaching here *is* the proof that this process's executable answers this
    // crate's command line, which is what a dispatch given a process of its own
    // is retained with. Nothing else can know it: `current_exe` names whatever
    // program is running, and this crate is linked into programs that are not
    // this one.
    if let Ok(exe) = std::env::current_exe() {
        agentgraph::speaks_this_cli(exe);
    }
    // The flow this process was started in, read once and taken out of the
    // environment before anything could spawn: whatever this process starts
    // inherits none of it — a node dispatch above all — and the one child that
    // must carry it, a flow's program, is handed it explicitly.
    flow::take_inherited();
    // Every GitHub request this process makes is recorded under the verb it was started for.
    usage::set_verb(&cli.command);
    drop(startup);
    // A time scale this build reads and cannot use is refused before the verb it would
    // have scaled waits out anything.
    let answered = spans::within("dispatch", || {
        timescale::check().and_then(|()| driver::dispatch(cli))
    });
    spans::finish(
        answered
            .as_ref()
            .map_or_else(Error::exit_code, |code| *code),
    );
    answered
}

mod scratch;
