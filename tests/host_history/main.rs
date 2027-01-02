//! `just host-history`: what one host command, or a driver, costs, over a synthetic host of a
//! real one's size or a runs root the caller names. `--help` says how each verb is asked.
//!
//! Exit status: 0 for a record written, 1 when what was measured failed, or could not be
//! measured, and 2 for a call this program refuses. `exec` ends with its command's own.
//!
//! Linux only: every counter it reads is that kernel's.

// llmlint: ignore-file[new_command_or_client_gets_its_own_project] this is the one program of
// its own Nx project, `tests/host_history/project.json`.

#[cfg(target_os = "linux")]
mod attribute;
#[cfg(target_os = "linux")]
mod cli;
#[cfg(target_os = "linux")]
mod command_queue;
#[cfg(target_os = "linux")]
#[path = "../journal_workload/generate.rs"]
#[allow(dead_code)] // what the journal workload reads of a generated run, and this does not
mod generate;
#[cfg(target_os = "linux")]
mod host;
#[cfg(target_os = "linux")]
mod profile;
#[cfg(target_os = "linux")]
#[path = "../stop_verdict/strace.rs"]
#[allow(dead_code)] // the programs a counted call started, which only tests/stop_verdict names
mod strace;

#[cfg(target_os = "linux")]
fn main() -> std::process::ExitCode {
    cli::main()
}

#[cfg(not(target_os = "linux"))]
fn main() -> std::process::ExitCode {
    eprintln!("host-history: this reads counters only Linux keeps");
    std::process::ExitCode::from(2)
}
