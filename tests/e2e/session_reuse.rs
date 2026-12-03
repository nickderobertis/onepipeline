//! A node pinned to a branch a stopped run left work on.
//!
//! A retry arrives as the same pin the run before it carried, and `onevcs` keeps
//! that run's session: the clone, the worktree, and the branch the work is
//! committed on. Taking it up is the sibling's decision and `onevcs` 0.4.2 is
//! where it makes it — below that pin every retry of a stranded node was refused
//! before it dispatched, with the work sitting on a branch no plan could reach.
//! What this file holds is that the engine *linked* against a sibling that takes
//! the session up, which is a fact about `Cargo.lock` rather than about any code
//! here: the first journey fails on the lockfile alone.
//!
//! The second journey is the boundary. Reuse is narrow on purpose — one open
//! record, on this identity, this branch, this base, this execution checkout,
//! with its run root still on disk and nobody holding it — and everything else
//! falls through to cutting a session the ordinary way. Two of those shapes are
//! what most of the stranded branches were actually in — a session its owner
//! closed, and a branch somebody landed by hand — and cutting a session the
//! ordinary way used to refuse both. `onevcs` 0.8.0 continues an existing branch
//! from its own tip instead, so the fresh session lands on the work rather than
//! beside it; that too is a fact about `Cargo.lock`, and it is asserted here as
//! the sibling decides it because widening the rule was the sibling's to do and
//! not this crate's.
//!
//! Offline and hermetic, like every journey beside it: a bare repository on disk
//! is the origin and the identity publishes `local-direct`, so no host is asked
//! for anything.
//!
// llmlint: ignore-file[e2e_not_mocked] `onevcs` is not substituted: it is the linked
// library under the compiled binary, and its own released executable builds the state
// each journey starts from. `oneagentgraph` is the double, because what is under test is
// which session a dispatch runs in rather than what the dispatch writes.

use onepipeline_testfakes::profile::process::{Command, Stdio};
use std::path::Path;

use serde_json::{json, Value};

use crate::harness::{git, lifecycle, onevcs_binary, plan_of, World, GIT_EMAIL, GIT_WHO};
use onevcs::Session;

// Reached only from the stopped-run journey below, which is `#[cfg(unix)]` for
// the reason stated there.
#[cfg(unix)]
use crate::harness::abandonable_hook_script;
#[cfg(unix)]
use std::path::PathBuf;

#[cfg(unix)]
const STRANDED: &str = "feature/stranded";

/// Why a run settled the way it did, as the sibling itself said it.
///
/// `result.json` records the status and the outcome and not a word of the reason,
/// and the reason here *is* the sibling's refusal — so this is what a failing
/// assertion below prints instead of a bare mismatch.
fn why(world: &World, run: &str) -> String {
    let settled: Vec<String> = world
        .events_of(run, "node-settled")
        .iter()
        .map(|event| {
            format!(
                "{} {} {}: {}",
                event["labels"]["node"],
                event["payload"]["status"],
                event["payload"]["outcome"],
                event["payload"]["detail"]
            )
        })
        .collect();
    format!("what the nodes settled on:\n  {}", settled.join("\n  "))
}

/// The **sibling's own** record of the session a run opened, or `Null` if it never
/// opened one.
///
/// Told apart from this crate's `session-opened` — which it writes beside the
/// sibling's for the merged stream — by the fields only the repository side knows:
/// the clone it cut, and whether the session was taken up rather than cut.
///
/// The *last* of them, because a session that is taken up keeps the stream the run
/// before it was writing: this run relays that stream from its start, so the
/// opening the stopped run made is in this run's journal too, ahead of the one
/// this run made.
fn opened(world: &World, run: &str) -> Value {
    world
        .journal(run)
        .into_iter()
        .rfind(|event| {
            event["source"] == "vcs"
                && event["kind"] == "session-opened"
                && event["payload"]["clone"].is_string()
        })
        .unwrap_or(Value::Null)
}

/// The released `onevcs` executable, run against this world's state root.
///
/// The same build the binary under test links — `harness::onevcs_binary` builds
/// the version `Cargo.lock` pins — so the state these journeys start from is the
/// state the sibling itself writes, rather than a shape this suite believes it
/// writes.
fn onevcs(world: &World, args: &[&str]) -> String {
    let (code, out, err) = ran(world, args);
    assert_eq!(code, Some(0), "onevcs {args:?} failed: {err}{out}");
    out
}

/// The same command, for a verb this journey needs to be *refused*.
///
/// Answers what it said, which is where the refusal is: a command that succeeded
/// is the failure, and it fails here rather than several assertions later.
fn onevcs_refusal(world: &World, args: &[&str]) -> String {
    let (code, out, err) = ran(world, args);
    assert_ne!(code, Some(0), "onevcs {args:?} was not refused: {out}{err}");
    err
}

fn ran(world: &World, args: &[&str]) -> (Option<i32>, String, String) {
    let output = Command::new(onevcs_binary())
        .args(args)
        .env("ONEVCS_HOME", world.onevcs_home())
        .env("GIT_CONFIG_GLOBAL", world.gitconfig())
        .env("GIT_AUTHOR_NAME", GIT_WHO)
        .env("GIT_AUTHOR_EMAIL", GIT_EMAIL)
        .env("GIT_COMMITTER_NAME", GIT_WHO)
        .env("GIT_COMMITTER_EMAIL", GIT_EMAIL)
        .stdin(Stdio::null())
        .output()
        .expect("the onevcs binary runs");
    (
        output.status.code(),
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

/// A session opened by a process that has since exited.
///
/// Which is what makes its holder *stale* rather than live: a launch meeting a
/// live one is refused by the identity interlock — a different rule, tested in
/// `concurrency.rs` — and every journey here is about what happens after that.
fn abandoned_session(world: &World, branch: &str) -> Session {
    let printed = onevcs(world, &["session", "open", "service", "--branch", branch]);
    serde_json::from_str(printed.trim())
        .unwrap_or_else(|e| panic!("`onevcs session open` did not print a session: {e}: {printed}"))
}

/// The run root a session was cut under.
///
/// Derived rather than reported: a [`Session`] names the worktree, and the run
/// root is what `onevcs` cuts that worktree inside.
fn run_root(session: &Session) -> &Path {
    session
        .worktree
        .parent()
        .expect("a session worktree sits inside its run root")
}

/// Hold a run root's occupancy lease exclusively, as a reclamation probing that
/// directory holds it.
///
/// This is the one state a journey cannot ask the sibling's own command line for:
/// a lease is deliberately one the OS releases with the process, so no verb holds
/// one past its own exit and no sequence of them leaves a run root occupied. The
/// file is therefore locked here, and its *name* is computed the way `onevcs`
/// computes it — `run:<run root>`, SHA-256'd, under the state root's `locks/` —
/// because the module that names it is private to the sibling.
///
/// A restated name is only worth having while something proves it is still the
/// right one, so this does not trust it twice over. The file has to already exist,
/// which catches a rename; and the sibling is then asked, through its own
/// `session adopt`, to take the session up — the same lease `resumable` consults,
/// asked by the public verb built on it. A refusal is the proof that what this
/// holds is what decides occupancy. Should `onevcs` move that decision to another
/// lock, the adoption succeeds and this says so, rather than leaving the journeys
/// below holding a file nothing consults and asserting nothing.
// llmlint: ignore-block[tests_mirror_real_usage] this function alone, for the reason
// above: no command leaves a run root occupied, so there is no interface to reach it
// through. Every journey below drives the compiled binary.
fn hold_lease(world: &World, session: &Session) -> std::fs::File {
    use sha2::{Digest, Sha256};
    let lease = format!("run:{}", run_root(session).display());
    let digest: String = Sha256::digest(lease.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let path = world
        .onevcs_home()
        .join("locks")
        .join(format!("{digest}.lock"));
    assert!(
        path.is_file(),
        "onevcs keeps no lease for {lease} at {}; the lock it names a run root's \
         occupancy after has moved, and this journey is no longer holding one",
        path.display()
    );
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(&path)
        .unwrap_or_else(|e| panic!("cannot open the lease at {}: {e}", path.display()));
    assert!(
        matches!(fs4::fs_std::FileExt::try_lock_exclusive(&file), Ok(true)),
        "the lease at {} is already held, so this journey never made the run root occupied",
        path.display()
    );
    let refused = onevcs_refusal(world, &["session", "adopt", &session.token.0]);
    assert!(
        refused.contains("is occupied by another process"),
        "the sibling took up a session whose lease this journey holds, so {} is not \
         the lock occupancy is decided by: {refused}",
        path.display()
    );
    file
}
// llmlint: ignore-end[tests_mirror_real_usage]

/// Run one lifecycle node to settlement, pinned to `branch` or naming none.
///
/// Answers what the run settled and the sibling's own record of the session it
/// worked in, which is what says whether a session was taken up or cut.
fn dispatched(world: &World, case: &str, branch: Option<&str>) -> (Value, Value) {
    world.script(&format!("{case}.work"), &format!("{case} wrote this\n"));
    let mut node = lifecycle(case, &[]);
    if let Some(branch) = branch {
        node["branch"] = json!(branch);
    }
    let path = world.plan(case, &plan_of(case, vec![node]));
    world.run(&["start", &path, "--attach"]).settled();
    world.until("the run to settle", |world| {
        world.run_file(case, "result.json").is_file()
    });
    (world.run_json(case, "result.json"), opened(world, case))
}

/// The sibling's own `session holders --json` row for session `token`.
fn holder_of(world: &World, token: &str) -> Value {
    let printed = onevcs(world, &["session", "holders", "service", "--json"]);
    let held: Value = serde_json::from_str(printed.trim()).unwrap_or_else(|e| {
        panic!("`onevcs session holders --json` printed no JSON: {e}: {printed}")
    });
    held.as_array()
        .into_iter()
        .flatten()
        .find(|row| row["token"].as_str() == Some(token))
        .cloned()
        .unwrap_or_else(|| panic!("no holder of `service` is session {token}: {printed}"))
}

/// Launch run `case` detached with its one node held inside its dispatch, read the
/// sibling's `session holders --json` row for the session that node opened **while
/// it is working**, then let it go and answer the run's result once it settles,
/// with that row.
///
/// Read in flight because that is the only time the row is there to read once the
/// work lands: `onevcs` retires a landed branch as its session closes, and a closed
/// session whose run root is gone is spent — nobody is left to answer for it — so
/// the holders listing no longer names it.
fn held_in_flight(world: &World, case: &str, node: Value) -> (Value, Value) {
    let key = node["id"].as_str().expect("the node has an id").to_owned();
    world.script(&format!("{key}.wait"), "hold");
    let path = world.plan(case, &plan_of(case, vec![node]));
    world.run(&["start", &path, "--detach"]).exited(0);
    // The token off the `session-opened` this crate writes as the dispatch starts,
    // which is on the journal while the node works; the sibling's own is relayed
    // off its stream later.
    let token = |world: &World| {
        world
            .events_of(case, "session-opened")
            .into_iter()
            .rev()
            .find_map(|event| event["payload"]["token"].as_str().map(str::to_owned))
    };
    world.until(&format!("{case}'s session to be a holder"), |world| {
        token(world).is_some_and(|token| {
            onevcs(world, &["session", "holders", "service", "--json"]).contains(&token)
        })
    });
    let holder = holder_of(world, &token(world).expect("a token"));
    world.release(&format!("{key}.go"));
    world.until("the run to settle", |world| {
        world.run_file(case, "result.json").is_file()
    });
    (world.run_json(case, "result.json"), holder)
}

// llmlint: ignore-block[expensive_tests_stay_behind_their_own_edge] this journey lives
// beside the other session journeys in this file, which is where a reader looks for one
// and what `just test-e2e` already runs on its own. What it exercises is the seam in
// `src/executor.rs` that opens a node's session and the `onevcs` calls behind
// `src/vcs.rs`, both of which any change under `src/` can move — the stamping it asserts
// on is four lines at that seam — so a project edged narrower than the crate would drop
// it out of `nx affected` for the very changes it exists to catch, which is the ground
// `tests/e2e/unwatched.rs` and the blocks in `tests/e2e/views.rs` carry for their own.
/// Every session a node opens says whose it is on the sibling's own record: the
/// run, the node, and the session that launched the run — fresh, in a pooled
/// slot, and from a launch nothing attributed, which names no launcher at all
/// rather than an empty one.
#[test]
fn a_nodes_session_names_its_run_its_node_and_the_session_that_launched_it() {
    let world = World::new("session-labels");
    let _repo = world.repository("local-direct", &[]);

    world.script("labelled.work", "labelled wrote this\n");
    let (settled, holder) = held_in_flight(&world, "labelled", lifecycle("labelled", &[]));
    assert_eq!(
        settled["nodes"][0]["status"],
        "done",
        "{settled}\n{}",
        why(&world, "labelled")
    );
    assert_eq!(
        holder["labels"],
        json!({"run": "labelled", "node": "labelled", "launcher": world.session}),
        "the fresh session does not say which run, node and launch opened it"
    );

    // A pooled slot is opened through the same seam and says the same.
    world.script("pooled.work", "pooled wrote this\n");
    let mut pooled = lifecycle("pooled", &[]);
    pooled["pool"] = json!(1);
    let (settled, slot) = held_in_flight(&world, "pooled", pooled);
    assert_eq!(
        settled["nodes"][0]["status"],
        "done",
        "{settled}\n{}",
        why(&world, "pooled")
    );
    assert!(
        Path::new(slot["worktree"].as_str().unwrap_or_default())
            .components()
            .any(|part| part.as_os_str() == "pool"),
        "the pooled node's session was not placed in a pool slot: {slot}"
    );
    assert_eq!(
        slot["labels"],
        json!({"run": "pooled", "node": "pooled", "launcher": world.session}),
        "the pooled slot's session does not say which run, node and launch opened it"
    );

    // A launch made where nothing names a launching session: the binary records a
    // blank `ONEPIPELINE_LAUNCHER_SESSION` as `unknown`, so this is the arm that
    // `ledger::attributed` refuses on that word rather than on an empty string.
    let anonymous = world
        .as_session("ignored")
        .with_env("ONEPIPELINE_LAUNCHER_SESSION", "");
    anonymous.script("anonymous.work", "anonymous wrote this\n");
    let (settled, holder) = held_in_flight(&anonymous, "anonymous", lifecycle("anonymous", &[]));
    assert_eq!(
        settled["nodes"][0]["status"],
        "done",
        "{settled}\n{}",
        why(&world, "anonymous")
    );
    assert_eq!(
        holder["labels"],
        json!({"run": "anonymous", "node": "anonymous"}),
        "a launch nothing attributed stamped a launcher on its node's session"
    );

    // And nothing else opened one: the observer graph works in no session, so every
    // session the sibling opened on the identity is one of the three nodes' own —
    // read off the openings it recorded on its own streams, which outlive the
    // sessions' records being spent.
    let mut nodes: Vec<String> = ["labelled", "pooled", "anonymous"]
        .into_iter()
        .flat_map(|run| world.journal(run))
        .filter(|event| {
            event["source"] == "vcs"
                && event["kind"] == "session-opened"
                && event["payload"]["clone"].is_string()
        })
        .map(|event| {
            event["labels"]["node"]
                .as_str()
                .unwrap_or("<unlabelled>")
                .to_owned()
        })
        .collect();
    nodes.sort_unstable();
    assert_eq!(
        nodes,
        ["anonymous", "labelled", "pooled"],
        "a session opened for something other than a node"
    );
}
// llmlint: ignore-end[expensive_tests_stay_behind_their_own_edge]

/// How long the publication under a stopped run is given to leave.
///
/// Neither platform's stop can be refused — `SIGKILL` on one, `taskkill /F` on
/// the other — so this is not a wait for the work to wind down; it is only the
/// slack a loaded machine needs between the stop and the last process leaving.
/// Generous on purpose — past it the journey fails rather than releasing the
/// rendezvous into the race it exists to close.
///
/// Unix-only with the rest of the stop, for the reason the journey below states.
#[cfg(unix)]
const PUBLICATION_STOPS_WITHIN: std::time::Duration = std::time::Duration::from_secs(30);

/// Start a run's owner in a **process group of its own**, so the sweep below has
/// a handle on everything it starts that does not also name this test runner.
///
/// [`process_group`]: std::os::unix::process::CommandExt::process_group
#[cfg(unix)]
fn in_a_group_of_its_own(command: &mut Command) {
    use std::os::unix::process::CommandExt;
    command.process_group(0);
}

/// What a process lister wrote, once it has said it succeeded.
///
/// The exit status is checked and not merely the bytes, because of what the two
/// readers below do with an empty answer: [`holders_of`] reporting nothing is how
/// the sweep in [`stop_the_publication`] concludes that the publication has
/// stopped, and [`process_table`] returning nothing is a tree with no branches to
/// signal. A lister that failed writes nothing to standard output either, so
/// taking its bytes unasked turns "this host could not answer" into "there is
/// nothing there" — and the journey then passes at exactly the point it exists to
/// prove something.
///
/// Rows that do not parse are still dropped by the callers, and deliberately: a
/// header line or two columns run together must not cost a read the rows it got
/// right. That is a statement about the *shape* of an answer this host gave;
/// this is about whether it gave one at all.
///
/// Unix-only with both of its callers, for the reason the journey below states.
#[cfg(unix)]
fn listed_by(mut lister: Command, what: &str) -> String {
    let listed = lister.output().expect("the host lists its process table");
    assert!(
        listed.status.success(),
        "{what} answered {:?} rather than listing this host's processes, so nothing below can \
         tell a publication that has stopped from one this journey cannot see: {}{}",
        listed.status.code(),
        String::from_utf8_lossy(&listed.stdout),
        String::from_utf8_lossy(&listed.stderr)
    );
    String::from_utf8_lossy(&listed.stdout).into_owned()
}

/// The host's own process table, as `(pid, parent, group)`.
///
/// Read from `ps` rather than assumed, and every row that does not parse is
/// dropped rather than failing the read: a platform that prefixes a header or
/// runs two columns together must not cost this journey the rows it got right.
///
/// `-ww` for the reason [`holders_of`] gives, and here too so both reads of the
/// table are the same read.
#[cfg(unix)]
fn process_table() -> Vec<(u32, u32, i32)> {
    let mut lister = Command::new("ps");
    lister.args(["-ww", "-eo", "pid=,ppid=,pgid="]);
    listed_by(lister, "ps -eo pid=,ppid=,pgid=")
        .lines()
        .filter_map(|row| {
            let mut column = row.split_whitespace();
            Some((
                column.next()?.parse().ok()?,
                column.next()?.parse().ok()?,
                column.next()?.parse().ok()?,
            ))
        })
        .collect()
}

/// Every process group the tree under `root` is spread across, `root`'s own
/// included.
///
/// Groups rather than pids, because of what is being reached for: `onevcs`
/// starts the publishing `git` with `process_group(0)` — deliberately, so one
/// handle covers a transport it restarts whenever the connection drops — and the
/// `pre-push` hook git runs is inside *that* group. A signal to the owner's
/// group alone reaches neither, which is the whole of the defect this fixes.
///
/// Read **before** anything is signalled: an orphan is reparented the moment its
/// parent goes, and the descent that finds it is broken along with it.
#[cfg(unix)]
fn groups_under(root: u32) -> Vec<i32> {
    let table = process_table();
    let mut tree = vec![root];
    // The table is unordered, so a child can be listed before its parent; sweep
    // until a pass adds nothing rather than trusting one walk of it.
    loop {
        let grown: Vec<u32> = table
            .iter()
            .filter(|(pid, parent, _)| tree.contains(parent) && !tree.contains(pid))
            .map(|(pid, _, _)| *pid)
            .collect();
        if grown.is_empty() {
            break;
        }
        tree.extend(grown);
    }
    let mut groups: Vec<i32> = table
        .iter()
        .filter(|(pid, _, _)| tree.contains(pid))
        .map(|(_, _, group)| *group)
        .collect();
    groups.sort_unstable();
    groups.dedup();
    groups
}

/// Whether a process group still holds anything this process may signal.
///
/// Signal `0` sends nothing and asks only that question, so `ESRCH` back from it
/// is the kernel saying the group is empty.
#[cfg(unix)]
fn group_holds_anything(group: i32) -> bool {
    // SAFETY: `killpg` takes a group id and a signal and reports failure in its
    // return value; nothing is borrowed, and signal 0 sends nothing at all.
    unsafe { libc::killpg(group, 0) == 0 }
}

/// Stop a run **and the whole publication running under it**, and do not return
/// while any of it is still alive.
///
/// A publication is a tree, not a process — the owner starts a worker, the worker
/// calls `onevcs`, `onevcs` runs `git push`, and git runs the `pre-push` hook
/// this journey is holding — so [`onepipeline_testfakes::profile::process::Child::kill`], which signals the
/// one pid it was given, leaves the push alive to land once the rendezvous is
/// released. Three things make this stop mean what the journey says instead.
///
/// The **moment**: it waits until the hook is actually holding a push.
/// `merge-queued` is published before the push it precedes, so stopping on that
/// alone can land anywhere in the publication, with the hook yet to come.
///
/// The **reach**: every group the tree is spread across, not the owner's alone,
/// because `onevcs` detaches git into a group of its own. See [`groups_under`].
///
/// The **check**: signal delivery is asynchronous, so returning before the last
/// process has left would put the release back in the race this closes.
///
/// Unix-only, and there is no arm beside it — the journey below says why, and
/// carries the same gate.
#[cfg(unix)]
fn stop_the_publication(
    world: &World,
    owner: &mut onepipeline_testfakes::profile::process::Child,
    rendezvous: &Path,
) {
    let held = rendezvous.to_string_lossy().into_owned();
    world.until("the pre-push hook to take hold of the publication", |_| {
        !holders_of(&held).is_empty()
    });
    let groups = groups_under(owner.id());
    for group in &groups {
        // SAFETY: as in `group_holds_anything`. Every group here belongs to a
        // process descended from this journey's own owner, which was put in a
        // group of its own precisely so that this set cannot reach the runner.
        unsafe { libc::killpg(*group, libc::SIGKILL) };
    }
    owner.wait().expect("the stopped run's owner exits");

    let deadline = std::time::Instant::now() + PUBLICATION_STOPS_WITHIN;
    while std::time::Instant::now() < deadline {
        if !groups.iter().copied().any(group_holds_anything) && holders_of(&held).is_empty() {
            return;
        }
        onepipeline_testfakes::profile::thread::sleep(std::time::Duration::from_millis(50));
    }
    panic!(
        "the stopped run's publication is still running {PUBLICATION_STOPS_WITHIN:?} after \
         every process group under it was signalled, so releasing the rendezvous below would \
         let the push it was stopped in the middle of finish after all; the groups were \
         {groups:?} and {} process(es) still hold {held}",
        holders_of(&held).len()
    );
}

/// The pids whose command line names `rendezvous` — this world's blocked
/// `pre-push` hook, and nothing else, because the path carries the world's own
/// scratch directory in it.
///
/// The path is the whole of the match, and the hook's *name* is not: `install_hook`
/// writes the hook as `exec` over the verb, so what git leaves running is the
/// verb's own argv — `sh .../hook.sh wait-for .../push.go` — with `pre-push`
/// nowhere in it.
///
/// `-ww` because the path sits at the *end* of that argv and the default width is
/// not the same promise on both platforms: macOS's BSD `ps` still cuts the row at
/// 79 columns, inside a world's scratch path, where Linux's `procps` writes an
/// unbounded line. Asking for every column removes the difference.
#[cfg(unix)]
fn holders_of(rendezvous: &str) -> Vec<u32> {
    let mut lister = Command::new("ps");
    lister.args(["-ww", "-eo", "pid=,args="]);
    listed_by(lister, "ps -eo pid=,args=")
        .lines()
        .filter(|row| row.contains(rendezvous))
        .filter_map(|row| row.split_whitespace().next()?.parse().ok())
        .collect()
}

/// A run stopped mid-publication, and the retry that lands the work it stranded.
///
/// What is asserted is the landing rather than the mechanism: a retry pinned to
/// the stopped run's branch may take that run's session up or continue a fresh
/// one from the branch tip, and the sibling has shipped both.
///
/// **Unix-only for what it asserts on:** stopping a publication here is a sweep
/// of the host's own process table and of the groups under the stopped run —
/// [`process_table`], [`groups_under`], [`holders_of`], all of them `ps` and a
/// process group — and none of that has a Windows spelling to assert against. The
/// hold is
/// [`harness::abandonable_hook_script`](crate::harness::abandonable_hook_script)
/// rather than the releasing one for the same reason: a release on drop would let
/// the push through before the sweep has read what the stop left behind. Windows
/// gives up a run stopped mid-publication, the work it strands, and the retry that
/// continues the session; `main` ran it there over `onevcs`'s *gate*, a direct
/// child of the stopped process rather than git's grandchild.
/// A run stopped in the middle of its publication, with its work committed on
/// the branch the plan pinned and its session still open — the state a retry
/// pinned to that branch takes up.
///
/// A `pre-push` hook the journey holds is how a run is stopped *mid-publication*:
/// `onevcs` commits the worktree onto the branch before it pushes, so by the time
/// the repository's merge path is running the work is on the branch and the
/// session is the only thing that still knows where. Answers the repository, the
/// clone the stopped run cut, and the token of the session it left open.
#[cfg(unix)]
fn a_run_stopped_mid_publication(world: &World) -> (crate::harness::Repository, PathBuf, String) {
    let go = world.fakes.join("push.go");
    let held = abandonable_hook_script(world, &go);
    let repo = world.repository(
        "local-direct",
        &held.iter().map(String::as_str).collect::<Vec<_>>(),
    );
    world.script("service.work", "the worker wrote this\n");

    let mut stopped = lifecycle("service", &[]);
    stopped["branch"] = json!(STRANDED);
    let path = world.plan("stopped", &plan_of("stopped", vec![stopped]));
    let mut launch = world.cmd(&["start", &path, "--attach"]);
    launch.stdout(Stdio::piped()).stderr(Stdio::piped());
    in_a_group_of_its_own(&mut launch);
    let mut owner = launch.spawn().expect("the stopped run's owner starts");
    world.own_group(owner.id());
    world.until("the publication to reach its merge path", |world| {
        world
            .journal("stopped")
            .iter()
            .any(|event| event["source"] == "vcs" && event["kind"] == "merge-queued")
    });
    let stranded = opened(world, "stopped");
    let stranded = stranded["payload"]["token"]
        .as_str()
        .unwrap_or_else(|| {
            panic!(
                "the stopped run opened no session\n{}",
                why(world, "stopped")
            )
        })
        .to_owned();
    let clone = PathBuf::from(
        opened(world, "stopped")["payload"]["clone"]
            .as_str()
            .expect("the sibling named the clone it cut"),
    );
    stop_the_publication(world, &mut owner, &go);

    // What it left, which is the whole reason a retry used to be refused: a branch
    // carrying a commit its base does not.
    let ahead = git(
        world,
        &clone,
        &["log", "--format=%s", &format!("origin/main..{STRANDED}")],
    );
    assert_eq!(
        ahead.lines().collect::<Vec<_>>(),
        vec![format!("chore: preserve work on {STRANDED}")],
        "the stopped run left nothing on {STRANDED} for its retry to inherit"
    );
    world.release("push.go");
    (repo, clone, stranded)
}

// llmlint: ignore-block[expensive_tests_stay_behind_their_own_edge] this journey lives
// beside the other session journeys in this file, on the same grounds as the block above:
// it exercises `src/executor.rs`'s session seam and the `onevcs` calls behind `src/vcs.rs`
// through a retry, each of which any change under `src/` can move, so a project edged
// narrower than the crate would drop it out of `nx affected` for the changes it catches.
#[cfg(unix)]
#[test]
fn a_retry_lands_the_work_a_stopped_run_left_on_the_branch_it_pinned() {
    let world = World::new("session-reuse-adopt");
    let (repo, _clone, stranded) = a_run_stopped_mid_publication(&world);

    world.script("continuation.work", "and then the worker wrote this\n");
    let mut retry = lifecycle("continuation", &[]);
    retry["branch"] = json!(STRANDED);
    let (result, holder) = held_in_flight(&world, "retry", retry);
    assert_eq!(
        result["nodes"][0]["status"],
        "done",
        "{result}\n{}",
        why(&world, "retry")
    );
    assert_eq!(
        result["nodes"][0]["outcome"],
        "merged",
        "{result}\n{}",
        why(&world, "retry")
    );

    // On the branch the plan pinned, which is where the stopped run's commit is.
    // Taking that run's session up and continuing a fresh one from the branch tip
    // are both ways to get there and the sibling has shipped both, so what is
    // asserted is the reaching rather than the mechanism.
    let taken = opened(&world, "retry");
    assert_eq!(
        taken["payload"]["branch"].as_str(),
        Some(STRANDED),
        "the retry did not work on the branch the plan pinned, so nothing it did \
         could reach the work session {stranded} left there: {taken}"
    );
    let _ = &stranded;
    // Whichever way the sibling reached it, the session the retry worked in says
    // it is the retry's — its run and its node — and not the stopped run's.
    assert_eq!(
        holder["labels"],
        json!({"run": "retry", "node": "continuation", "launcher": world.session}),
        "the retry's session does not name the retried node"
    );

    // And what that buys, which is the only thing an operator cares about: the
    // work the stopped run stranded reached the base, beside the retry's own.
    assert_eq!(
        repo.base_file("service.md").as_deref().map(str::trim),
        Some("the worker wrote this"),
        "the stranded work never reached the base"
    );
    assert_eq!(
        repo.base_file("continuation.md").as_deref().map(str::trim),
        Some("and then the worker wrote this"),
        "the retry's own work never reached the base"
    );
    assert_eq!(
        repo.base_commits(&world),
        vec![
            "feat: ship continuation".to_string(),
            "chore: seed the repository".to_string(),
        ],
        "the base did not advance by exactly the retry's publication"
    );
}
// llmlint: ignore-end[expensive_tests_stay_behind_their_own_edge]

/// A retry that takes up a stopped run's session and writes nothing is not
/// credited with the commit that run left in the worktree.
///
/// The worktree a session takes up again keeps its reflog, and in it is the
/// commit the stopped run's publication preserved there. Somebody lands that
/// commit on the base by hand, so the retry finds its pinned branch level with
/// the base — and its own worker writes nothing. Read off the whole reflog, the
/// retry was settled `done` claiming the base already carried what *it*
/// committed; read off the entries since its own dispatch began, it committed
/// nothing and fails as the empty branch it left.
///
/// Unix-only for [`a_retry_lands_the_work_a_stopped_run_left_on_the_branch_it_pinned`]'s
/// reason: stranding a session is a stop mid-publication.
#[cfg(unix)]
#[test]
fn a_retry_that_takes_up_a_stranded_session_is_not_credited_with_its_commit() {
    let world = World::new("session-reuse-credit");
    let (repo, clone, stranded) = a_run_stopped_mid_publication(&world);

    // Somebody lands the stranded commit on the base by hand, from the clone
    // that holds it: the pinned branch is now level with `main`.
    git(
        &world,
        &clone,
        &[
            "push",
            "-q",
            "origin",
            &format!("{STRANDED}:refs/heads/main"),
        ],
    );
    assert_eq!(
        repo.base_file("service.md").as_deref().map(str::trim),
        Some("the worker wrote this"),
        "the stranded work was not landed by hand"
    );

    // The retry, pinned to that branch, with a worker that writes nothing.
    let mut retry = lifecycle("continuation", &[]);
    retry["branch"] = json!(STRANDED);
    let path = world.plan("retry", &plan_of("retry", vec![retry]));
    world.run(&["start", &path, "--attach"]).settled();
    world.until("the retry to settle", |world| {
        world.run_file("retry", "result.json").is_file()
    });
    let taken = opened(&world, "retry");
    assert_eq!(
        taken["payload"]["branch"].as_str(),
        Some(STRANDED),
        "the retry did not work on the branch the plan pinned: {taken}"
    );
    let _ = &stranded;

    let node = world.run_json("retry", "result.json")["nodes"][0].clone();
    assert_eq!(node["status"], "failed", "{node}\n{}", why(&world, "retry"));
    assert_eq!(node["outcome"], "empty-branch", "{node}");
    let detail = world.events_of("retry", "node-settled")[0]["payload"]["detail"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    assert!(detail.contains("committed nothing"), "{detail}");
    assert!(
        !detail.contains("already carries what this dispatch committed"),
        "the retry was credited with the stopped run's commit: {detail}"
    );
    // And the base did not move for it: nothing was published.
    assert_eq!(
        repo.base_commits(&world),
        vec![
            format!("chore: preserve work on {STRANDED}"),
            "chore: seed the repository".to_string(),
        ],
        "the retry published something"
    );
}

/// Everything reuse does *not* cover, in the order the sibling decides it.
///
/// All six fall through to cutting a session the ordinary way, which is not a
/// refusal and never was. What separates them is what the fresh session is cut
/// *onto*: four name a branch nothing carries yet and get one cut from the base,
/// and the last two name one that already exists — a session its owner closed,
/// and a branch somebody landed by hand — and are continued from its own tip.
/// Those two are here because they are the shapes most of the stranded branches
/// were in, and until `onevcs` 0.8.0 both were refused outright with the work
/// sitting where no plan could reach it. Asserted as they are rather than
/// changed: what a pin whose branch already carries work may do is the sibling's
/// rule.
#[test]
fn every_other_shape_cuts_a_fresh_session_onto_its_branch_or_from_the_base() {
    let world = World::new("session-reuse-fallbacks");
    let repo = world.repository("local-direct", &[]);

    // A session nothing ever came back for, opened before the first run below so
    // that run's own opening runs the sibling's housekeeping over it. What that
    // housekeeping does with it is case 2, and since `onevcs` 0.15.6 the answer
    // is *nothing*.
    let swept = abandoned_session(&world, "feature/swept");
    // Occupied, as a session a dispatch is working in is: `onevcs session open`
    // prints a token and exits, so the fixture alone has nobody left to answer for
    // it and is the one shape a live dispatch never has.
    #[cfg(unix)]
    let mut occupant = crate::harness::occupy(&world, run_root(&swept));

    // 1. Occupied. Somebody has taken the run root against the world, so the
    //    session cannot be taken up and a fresh one is cut instead.
    let occupied = abandoned_session(&world, "feature/occupied");
    let lease = hold_lease(&world, &occupied);
    let (settled, session) = dispatched(&world, "occupied", Some("feature/occupied"));
    assert_eq!(
        settled["nodes"][0]["status"],
        "done",
        "{settled}\n{}",
        why(&world, "occupied")
    );
    assert_ne!(
        session["payload"]["token"].as_str(),
        Some(occupied.token.0.as_str()),
        "a run root somebody else is holding was taken up anyway: {session}"
    );
    drop(lease);

    // 2. Gone. The record still names a run root; the directory is not there, and
    //    with it goes every place the branch could have been continued.
    //
    //    The sweep is this journey's, because since `onevcs` 0.15.6 the sibling
    //    will not do it: case 1's opening ran its reclamation over this host with
    //    the session above sitting open in it and left that run root standing.
    //    Asserted first, both because it is the fix this build links and because
    //    the fall-through below is only a fair test once the removal is the one
    //    thing that reached the directory.
    //
    //    Unix-only: occupancy is a process's working directory, which Windows
    //    exposes no supported way to ask about.
    #[cfg(unix)]
    {
        assert!(
            run_root(&swept).is_dir(),
            "the sibling reclaimed the run root of a session still open at {}: a \
             session opened from the command line answers stale the moment that \
             command exits, and reading stale as nobody is in here deletes live \
             dispatches",
            run_root(&swept).display()
        );
        // And the record, which is what a reclamation consults: a run root is kept
        // only while an open record names it.
        let held = onevcs(&world, &["session", "holders", "service"]);
        assert!(
            held.contains(&swept.token.0),
            "the sibling forgot the record of a session a process is working \
             inside: {held}"
        );
        occupant.kill().expect("the run root's occupant is ended");
        occupant.wait().expect("the run root's occupant exits");
    }
    // llmlint: ignore-block[tests_mirror_real_usage] there is no user-facing verb
    // for "this run root is no longer on the host": what case 2 is about is a
    // record naming a directory a person, a backup, or a full disk removed, so the
    // fixture is the removal itself. Every other step of this journey is the
    // compiled binary and the real sibling.
    std::fs::remove_dir_all(run_root(&swept)).unwrap_or_else(|e| {
        panic!(
            "the run root at {} could not be swept: {e}",
            run_root(&swept).display()
        )
    }); // llmlint: ignore-end[tests_mirror_real_usage]
    let (settled, session) = dispatched(&world, "swept", Some("feature/swept"));
    assert_eq!(
        settled["nodes"][0]["status"],
        "done",
        "{settled}\n{}",
        why(&world, "swept")
    );
    assert_ne!(
        session["payload"]["token"].as_str(),
        Some(swept.token.0.as_str()),
        "a session whose run root is gone was taken up: {session}"
    );

    // 3. Ambiguous. Two open sessions answer to one branch — which is the state a
    //    host that cut them before this rule existed is in — and nothing here can
    //    choose between them, so neither is taken up. Built the way it arises: the
    //    second is cut while the first is occupied.
    let first = abandoned_session(&world, "feature/ambiguous");
    let lease = hold_lease(&world, &first);
    let second = abandoned_session(&world, "feature/ambiguous");
    drop(lease);
    assert_ne!(
        first.token, second.token,
        "the second opening took up the first session, so there is no ambiguity to test"
    );
    let (settled, session) = dispatched(&world, "ambiguous", Some("feature/ambiguous"));
    assert_eq!(
        settled["nodes"][0]["status"],
        "done",
        "{settled}\n{}",
        why(&world, "ambiguous")
    );
    let taken = session["payload"]["token"].as_str();
    assert!(
        taken != Some(first.token.0.as_str()) && taken != Some(second.token.0.as_str()),
        "one of two sessions answering to the same branch was taken up: {session}"
    );

    // 4. Unpinned. A node naming no branch is asking for a name of its own, and a
    //    session it might have inherited is not one it asked for.
    let unpinned = abandoned_session(&world, "feature/unpinned");
    let (settled, session) = dispatched(&world, "unpinned", None);
    assert_eq!(
        settled["nodes"][0]["status"],
        "done",
        "{settled}\n{}",
        why(&world, "unpinned")
    );
    assert_ne!(
        session["payload"]["token"].as_str(),
        Some(unpinned.token.0.as_str()),
        "a node that pinned nothing inherited somebody else's branch: {session}"
    );
    // Its own name: the one the shipped branch-name template renders for a task
    // with no key, `<plan name>/<node id>`.
    assert_eq!(
        session["payload"]["branch"].as_str(),
        Some("unpinned/unpinned"),
        "a node that pinned nothing did not get a name of its own: {session}"
    );

    // 5. A predecessor that was **closed**. Closing is the statement that a
    //    session is finished: the branch goes back to the execution checkout and
    //    the record is spent, so the retry meets the branch and not the session.
    //    A fresh session is cut — and `onevcs` 0.8.0 cuts it *onto that branch*,
    //    continuing the work rather than refusing a pin it cannot honour.
    let finished = abandoned_session(&world, "feature/closed");
    std::fs::write(
        finished.worktree.join("left-behind.md"),
        "the work somebody left\n",
    )
    .expect("the finished work is written");
    git(&world, &finished.worktree, &["add", "-A"]);
    // llmlint: ignore-block[expensive_tests_stay_behind_their_own_edge] this diff changes only how an existing
    // journey waits, not where it lives. It drives the session the engine opens and closes through `onevcs` under `src/`, and
    // `nx.base.json`'s `noteJourneySource` — the one separately edged test project's input —
    // itself begins `{workspaceRoot}/src/**/*`, so a narrower edge would drop it out of
    // `nx affected` for the changes it exists to catch.
    // Without git's own housekeeping: since git 2.47 a commit ends by starting
    // `git maintenance run --auto --detach`, which daemonizes *inside this
    // worktree* before it decides whether there is anything to do — and the
    // close below rightly refuses a run root a process is still working in.
    git(
        &world,
        &finished.worktree,
        &[
            "-c",
            "maintenance.auto=false",
            "commit",
            "-m",
            "feat: what the closed session did",
        ],
    );
    // llmlint: ignore-end[expensive_tests_stay_behind_their_own_edge]
    onevcs(&world, &["session", "close", &finished.token.0]);
    let (settled, session) = dispatched(&world, "closed", Some("feature/closed"));
    assert_eq!(
        settled["nodes"][0]["status"],
        "done",
        "{settled}\n{}",
        why(&world, "closed")
    );
    assert_ne!(
        session["payload"]["token"].as_str(),
        Some(finished.token.0.as_str()),
        "a session its owner closed was taken up rather than replaced: {session}"
    );
    // Continued rather than cut afresh, which is the whole difference: both the
    // closed session's commit and this run's own reached the base.
    assert_eq!(
        repo.base_file("left-behind.md").as_deref().map(str::trim),
        Some("the work somebody left"),
        "the closed session's work never reached the base, so the pin was not \
         continued:\n{}",
        why(&world, "closed")
    );
    assert_eq!(
        repo.base_file("closed.md").as_deref().map(str::trim),
        Some("closed wrote this"),
        "the run's own work never reached the base:\n{}",
        why(&world, "closed")
    );

    // 6. No session at all. A branch somebody finished by hand is work no record
    //    points at, which is the other half of what a swept run root leaves —
    //    and it is continued for the same reason: the branch exists, so it is
    //    where the work goes.
    let handmade = world.root.join("by-hand");
    git(
        &world,
        &repo.checkout,
        &[
            "worktree",
            "add",
            "-b",
            "feature/handmade",
            &handmade.to_string_lossy(),
            "main",
        ],
    );
    std::fs::write(
        handmade.join("by-hand.md"),
        "somebody finished this by hand\n",
    )
    .expect("the hand-finished work is written");
    git(&world, &handmade, &["add", "-A"]);
    git(
        &world,
        &handmade,
        &["commit", "-m", "feat: finished by hand"],
    );
    git(
        &world,
        &repo.checkout,
        &["worktree", "remove", &handmade.to_string_lossy()],
    );
    let (settled, _) = dispatched(&world, "handmade", Some("feature/handmade"));
    assert_eq!(
        settled["nodes"][0]["status"],
        "done",
        "{settled}\n{}",
        why(&world, "handmade")
    );
    assert_eq!(
        repo.base_file("by-hand.md").as_deref().map(str::trim),
        Some("somebody finished this by hand"),
        "the hand-finished work never reached the base, so the pin was not \
         continued:\n{}",
        why(&world, "handmade")
    );
    assert_eq!(
        repo.base_file("handmade.md").as_deref().map(str::trim),
        Some("handmade wrote this"),
        "the run's own work never reached the base:\n{}",
        why(&world, "handmade")
    );
}
