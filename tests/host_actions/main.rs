//! The commands that act for a person — `human-items report`, `raise` and `answer`, `plan
//! check`, `start --detach` and `reply` — over a synthetic host, a live driver and one GitHub
//! that answers as late as GitHub does.
//!
//! - `journeys`: what they refuse, leave behind and wait for, under no time.
//! - `measured`: what each asks GitHub, which a pull request counts, and how long each takes at
//!   this host's size, which a push to main times. Each writes a record under
//!   `target/budget-records/` that `budgets.yaml` is checked from.
//!
//! Linux only: the host, the profiler and the loopback's own ending are that kernel's.

#![cfg(target_os = "linux")]

#[path = "../host_history/command_queue.rs"]
mod command_queue;
#[path = "../journal_workload/generate.rs"]
#[allow(dead_code)] // what the journal workload reads of a generated run, and this does not
mod generate;
#[path = "../host_history/host.rs"]
#[allow(dead_code)] // what the profiler reads of a host, and this does not
mod host;
mod journeys;
mod measured;
#[path = "../host_history/profile.rs"]
#[allow(dead_code)] // the traced execution and the driver's window, which these take neither of
mod profile;
#[path = "../stop_verdict/strace.rs"]
#[allow(dead_code)] // `profile` names it, and nothing here counts a call
mod strace;
mod world;
