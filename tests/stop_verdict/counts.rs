//! What one counted call did, observed rather than timed: the git executions git's
//! counting shim saw, and the processes the binary itself started, read from `strace`.
//!
//! Parentage is the point of the process count: `git` starts helpers of its own, and
//! those are git's, not the binary's. So only the binary's **direct** children are
//! counted, across every thread of its process.
//!
//! [`EXPECTED`] is the one statement of what each counted call does. A change that moves
//! a count fails [`assert_expected`] naming the call and both numbers, and updates the
//! number here in its own diff.
//!
//! Files read are the binary's own threads' read-only opens under the workload's root — the
//! fixture host's onevcs home, repositories, sessions and run roots — which is the data the
//! stop hook scans. Opens outside it (the dynamic loader, `/etc/gitconfig`, `/proc`) depend on
//! the host, and so does one inside it: a clone's `.git/branches`, which git's templates create
//! on some versions (2.43 here) and not on CI's runner, so it is opened 27 times at scale 1 and
//! 6 times on the host shape on one host and never on the other (runs 44989805907 and
//! 45011807472). Every other read is the same on both.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Output, Stdio};

use crate::strace;

/// One call's counts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Counts {
    /// Git executions through the counting shim on `PATH`.
    pub git: u64,
    /// Processes the binary started directly, every one of its threads included.
    pub processes: u64,
    /// Files and directories the binary's own threads opened to read under the workload's
    /// root, a clone's `.git/branches` aside.
    pub files: u64,
}

/// One counted call: what it is, what it did, and the programs its children ran.
#[derive(Debug, Clone)]
pub(super) struct Observed {
    pub call: String,
    pub counts: Counts,
    pub programs: Vec<String>,
}

/// What [`traced`] read off one call's traces.
pub(super) struct Trace {
    /// The program each direct child executed, one entry per child.
    pub programs: Vec<String>,
    /// The opens [`Counts::files`] counts.
    pub files: u64,
}

const fn counts(git: u64, processes: u64, files: u64) -> Counts {
    Counts {
        git,
        processes,
        files,
    }
}

/// Every counted call, in the order the journey makes them, and what it does.
///
/// `onevcs` 0.69.1 reads the configuration files git would read before it keeps a read's
/// answer for the process, to refuse one an include or an output-reshaping setting could
/// move: the host's `.gitconfig` and each checkout's `.git/config`. That is 76 more opens at scale 1 and 20 on the host shape,
/// all of them git configuration, with the git executions and processes unchanged.
///
/// `onevcs` 0.76.2 answers a merge that plainly changes nothing in process, reading the trees
/// either side changed rather than starting `git merge-tree`, so a cold read starts 4 git
/// processes at scale 1 where it started 55, and 3 on the host shape where it started 11; the
/// files read move with it by no more than a dozen either way. Every verdict is the one the
/// earlier counts gave, and 0.76.1 still counts the earlier numbers.
///
/// `onevcs` 0.78.1 links `git2` 0.22, whose libgit2 2.0 reads a repository's `.git/config` once
/// more each time it opens one: 127 more opens at scale 1 and 75 to 142 on the host shape, every
/// one of them that file, with the git executions and processes unchanged.
///
/// `onevcs` 0.81.1 keeps which session opened each change request in its recovery cache, and the
/// host-wide listing reads that one file (`streams-addresses.json`) once.
pub(super) const EXPECTED: [(&str, Counts); 11] = [
    ("scale-1 none cold stop-guard", counts(4, 4, 6655)),
    ("scale-1 none warm stop-guard", counts(1, 1, 2937)),
    ("scale-1 owed cold stop-guard", counts(4, 4, 6654)),
    ("scale-1 owed warm stop-guard", counts(1, 1, 2936)),
    ("scale-1 unreadable cold stop-guard", counts(0, 0, 50)),
    ("scale-1 unreadable warm stop-guard", counts(0, 0, 50)),
    ("host-shaped unpublished --host", counts(3, 3, 4565)),
    ("host-shaped unpublished --acknowledge", counts(3, 3, 5753)),
    ("host-shaped none stop-guard", counts(3, 3, 4054)),
    ("host-shaped owed stop-guard", counts(3, 3, 4054)),
    ("host-shaped unreadable stop-guard", counts(0, 0, 50)),
];

/// Fail, naming every call whose counts moved with its observed and expected numbers.
pub(super) fn assert_expected(observed: &[Observed]) {
    let calls: Vec<&str> = observed.iter().map(|seen| seen.call.as_str()).collect();
    let expected: Vec<&str> = EXPECTED.iter().map(|(call, _)| *call).collect();
    assert_eq!(
        calls, expected,
        "the counted calls are not the ones EXPECTED names"
    );
    let mut moved = Vec::new();
    for (seen, (_, want)) in observed.iter().zip(EXPECTED) {
        let mut programs: BTreeMap<&str, usize> = BTreeMap::new();
        for program in &seen.programs {
            *programs.entry(program.as_str()).or_default() += 1;
        }
        eprintln!(
            "stop-verdict counted {}: {} git execution(s), {} process(es) {programs:?}, {} \
             file(s) read",
            seen.call, seen.counts.git, seen.counts.processes, seen.counts.files
        );
        for (what, got, wanted) in [
            ("git execution(s)", seen.counts.git, want.git),
            ("process(es) started", seen.counts.processes, want.processes),
            ("file(s) read", seen.counts.files, want.files),
        ] {
            if got != wanted {
                moved.push(format!(
                    "{}: observed {got} {what}, expected {wanted} (children ran {programs:?})",
                    seen.call
                ));
            }
        }
    }
    assert!(
        moved.is_empty(),
        "the stop hook's counted calls moved; a change that means to move a count updates its \
         expected number in tests/stop_verdict/counts.rs:\n{}",
        moved.join("\n")
    );
}

/// Run `command` under `strace -ff` into `into`, with `stdin` written to it, and answer its
/// output and what its traces show, its reads counted under `workload` alone.
pub(super) fn traced(
    command: &Command,
    stdin: Option<&[u8]>,
    into: &Path,
    workload: &Path,
) -> (Output, Trace) {
    let mut strace = strace::under(command, &[], into);
    strace
        .stdin(if stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = strace.spawn().unwrap_or_else(|error| {
        panic!(
            "the counted calls run under strace, which would not start: {error}. Install strace \
             (`just _strace-preflight` names how), or run where ptrace is permitted"
        )
    });
    if let Some(stdin) = stdin {
        child
            .stdin
            .take()
            .expect("stdin")
            .write_all(stdin)
            .expect("the payload is written");
    }
    let output = child.wait_with_output().expect("the tracer runs");
    let program = Path::new(command.get_program())
        .file_name()
        .expect("a program name")
        .to_string_lossy()
        .into_owned();
    let calls = strace::read(into, &program);
    let trace = Trace {
        files: calls
            .opened
            .iter()
            .filter(|open| counted_read(&open.path, workload))
            .count() as u64,
        programs: calls
            .started
            .into_iter()
            .map(|child| child.program)
            .collect(),
    };
    (output, trace)
}

/// Whether one read-only open is a read [`Counts::files`] counts.
fn counted_read(path: &str, workload: &Path) -> bool {
    path.starts_with(&format!("{}/", workload.display()))
        && !path.ends_with("/.git/branches")
        && !path.contains("/.git/branches/")
}
