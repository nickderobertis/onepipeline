//! `onepipeline unpublished` and `stop-guard --unpublished` — whether a manager
//! session still owes a preserved branch, decided in process over the linked
//! `onevcs`.
//!
//! Every journey drives the compiled binary over a real `ONEVCS_HOME`, a real
//! origin on disk and real git: branches are cut, worked, closed, landed,
//! preserved and swept by the real `onevcs` verbs, and every session carries the
//! labels a run's sessions carry. Nothing inside either crate is substituted. The
//! one stand-in is `World`'s `oneagentgraph` double, for the journey whose claim
//! is about a printed landing command running this host's drafter.
//!
//! The stop-guard journeys run in an environment whose
//! `ONEPIPELINE_LAUNCHER_SESSION` names *another* session, as `stop_guard.rs`'s
//! do, so an answer about the payload's session is one the environment could not
//! have given.

// llmlint: ignore-file[e2e_not_mocked] the crate under test is driven as a real compiled
// binary over the real `onevcs` library and binary, real git and a real origin on disk.
// `oneagentgraph` is substituted at its subprocess boundary by `World`, so the landing
// journey states a drafting outcome rather than paying for a model turn; `harness.rs`
// carries the same suppression and the full rationale.

use std::path::{Path, PathBuf};

use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::harness::{git, onevcs_binary, Repository, Run, World};

/// The manager session whose runs' sessions these journeys label.
const MANAGER: &str = "manager-under-test";

/// Another manager's session on the same host.
const OTHER: &str = "another-manager";

/// The session a stop hook's environment carries: never the one asked about.
const INHERITED: &str = "the-managers-session";

/// The listing's exit statuses, as entry 120 states them.
const NOTHING_COUNTED: i32 = 0;
const COUNTED: i32 = 7;
const UNANSWERED: i32 = 1;
const REFUSED: i32 = 2;

/// A host with one registered repository whose publication lands with git alone.
fn host(name: &str) -> (World, Repository) {
    let world = World::new(name);
    let repository = world.repository("local-direct", &[]);
    (world, repository)
}

/// Run the real `onevcs` binary against this world and answer its stdout.
fn onevcs(world: &World, args: &[&str]) -> String {
    let output = world
        .cmd_on(&onevcs_binary(), args)
        .output()
        .expect("onevcs runs");
    assert!(
        output.status.success(),
        "onevcs {args:?} failed: {}\n{}",
        String::from_utf8_lossy(&output.stderr),
        String::from_utf8_lossy(&output.stdout)
    );
    String::from_utf8_lossy(&output.stdout).into_owned()
}

/// Open a session on `branch` labelled as a run of `launcher` opens one, and
/// answer its token and worktree.
fn open(world: &World, branch: &str, launcher: &str) -> (String, PathBuf) {
    let opened = onevcs(
        world,
        &[
            "session",
            "open",
            "service",
            "--branch",
            branch,
            "--label",
            &format!("launcher={launcher}"),
            "--label",
            "run=fixture-run",
            "--label",
            &format!("node={}", branch.replace('/', "-")),
        ],
    );
    let opened: Value = serde_json::from_str(opened.trim()).expect("session open answers JSON");
    (
        opened["token"].as_str().expect("a token").to_owned(),
        PathBuf::from(opened["worktree"].as_str().expect("a worktree")),
    )
}

/// Commit one file in `worktree` and answer the new tip.
fn commit(world: &World, worktree: &Path, file: &str, contents: &str, subject: &str) -> String {
    let path = worktree.join(file);
    std::fs::create_dir_all(path.parent().expect("a parent")).expect("a directory");
    std::fs::write(&path, contents).expect("the work is written");
    git(world, worktree, &["add", "-A"]);
    git(world, worktree, &["commit", "-q", "-m", subject]);
    git(world, worktree, &["rev-parse", "HEAD"])
        .trim()
        .to_owned()
}

/// Open, commit one file, close: a session that left its work preserved.
fn worked(
    world: &World,
    branch: &str,
    launcher: &str,
    file: &str,
    contents: &str,
    subject: &str,
) -> (String, String) {
    let (token, worktree) = open(world, branch, launcher);
    let tip = commit(world, &worktree, file, contents, subject);
    onevcs(world, &["session", "close", &token]);
    (token, tip)
}

/// Land `branch` onto the base through the real `onevcs publish-branch`.
fn land(world: &World, branch: &str) {
    onevcs(world, &["publish-branch", branch, "--repo", "service"]);
}

/// A session opened by **this process** through the linked library, and kept: its
/// owner is alive, so `onevcs` reports the branch held.
fn held_session(world: &World, repository: &Repository, branch: &str) -> onevcs::Session {
    let session = world.on_onevcs(|| {
        onevcs::Providers::real()
            .vcs
            .open_session(onevcs::SessionRequest {
                placement: Default::default(),
                resume_bundle: None,
                repo: repository.checkout.to_string_lossy().into_owned(),
                branch: Some(branch.to_owned()),
                branch_name: None,
                branch_prefix: None,
                base: None,
                execution_checkout: None,
                pool: None,
                overflow: None,
                labels: [
                    ("launcher".to_owned(), MANAGER.to_owned()),
                    ("run".to_owned(), "fixture-run".to_owned()),
                ]
                .into_iter()
                .collect(),
                refuse_conflicts: false,
                caller_merges_base: false,
                worktree_of: None,
            })
            .expect("a live session opens")
    });
    commit(
        world,
        &session.worktree,
        "live.txt",
        "live\n",
        "feat: live work",
    );
    session
}

/// `unpublished … --format json`, read back as the document.
fn listed(world: &World, args: &[&str]) -> (Run, Value) {
    let mut argv = vec!["unpublished", "--format", "json"];
    argv.extend_from_slice(args);
    let run = world.run(&argv);
    let document = serde_json::from_str(run.stdout.trim()).unwrap_or_else(|error| {
        panic!(
            "`onepipeline {}` wrote no document ({error}):\n{}\n{}",
            argv.join(" "),
            run.stdout,
            run.stderr
        )
    });
    (run, document)
}

/// The row for `branch`, or a failure naming what was there.
fn row<'a>(document: &'a Value, branch: &str) -> &'a Value {
    document["rows"]
        .as_array()
        .expect("rows")
        .iter()
        .find(|row| row["branch"] == branch)
        .unwrap_or_else(|| panic!("no row for {branch}: {document:#}"))
}

/// Every branch the document lists.
fn branches(document: &Value) -> Vec<String> {
    document["rows"]
        .as_array()
        .expect("rows")
        .iter()
        .map(|row| row["branch"].as_str().expect("a branch").to_owned())
        .collect()
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Where `session`'s acknowledgements are kept by default under this world.
fn acknowledgement_file(world: &World, session: &str) -> PathBuf {
    world
        .state_home()
        .join("onepipeline/unpublished/acknowledged")
        .join(format!("{}.json", hex(&Sha256::digest(session.as_bytes()))))
}

/// Acknowledge `branch` for [`MANAGER`].
fn acknowledge(world: &World, branch: &str, reason: &str) -> Run {
    world.run(&[
        "unpublished",
        "--acknowledge",
        branch,
        "--reason",
        reason,
        "--session",
        MANAGER,
    ])
}

/// Every own branch landed, retirable, in flight or acknowledged at its tip owes
/// nothing — and another launcher's unlanded branch is never this manager's.
#[test]
fn a_session_whose_every_branch_is_landed_retirable_in_flight_or_acknowledged_owes_nothing() {
    let (world, repository) = host("unpub-none");
    worked(
        &world,
        "work/landed",
        MANAGER,
        "landed.txt",
        "landed\n",
        "feat: landed",
    );
    land(&world, "work/landed");
    worked(
        &world,
        "work/retirable",
        MANAGER,
        "same.txt",
        "same\n",
        "feat: same",
    );
    worked(
        &world,
        "work/retirable-twin",
        MANAGER,
        "same.txt",
        "same\n",
        "feat: same again",
    );
    land(&world, "work/retirable-twin");
    worked(
        &world,
        "work/acknowledged",
        MANAGER,
        "ack.txt",
        "ack\n",
        "feat: kept spike",
    );
    worked(
        &world,
        "work/theirs",
        OTHER,
        "theirs.txt",
        "theirs\n",
        "feat: theirs",
    );
    let _live = held_session(&world, &repository, "work/live");

    // Before the acknowledgement, the one unlanded branch is owed.
    let (run, before) = listed(&world, &["--session", MANAGER]);
    run.exited(COUNTED);
    assert_eq!(before["verdict"], "owed");
    assert_eq!(row(&before, "work/acknowledged")["counted"], true);

    acknowledge(&world, "work/acknowledged", "kept as the spike's evidence")
        .exited(NOTHING_COUNTED);

    let (run, document) = listed(&world, &["--session", MANAGER]);
    run.exited(NOTHING_COUNTED);
    assert_eq!(document["verdict"], "none", "{document:#}");
    assert_eq!(
        document["target"],
        json!({"kind": "session", "session": MANAGER})
    );
    let names = branches(&document);
    for absent in [
        "work/landed",
        "work/retirable",
        "work/retirable-twin",
        "work/theirs",
    ] {
        assert!(
            !names.contains(&absent.to_owned()),
            "{absent} is listed: {document:#}"
        );
    }
    let live = row(&document, "work/live");
    assert_eq!(live["in_flight"], true);
    assert_eq!(live["counted"], false);
    let acknowledged = row(&document, "work/acknowledged");
    assert_eq!(acknowledged["counted"], false);
    assert_eq!(
        acknowledged["acknowledgement"]["reason"],
        "kept as the spike's evidence"
    );
    assert_eq!(acknowledged["acknowledgement"]["tip"], acknowledged["tip"]);
    assert_eq!(acknowledged["manager_session"], MANAGER);
    assert_eq!(acknowledged["run"], "fixture-run");
    assert_eq!(acknowledged["disk"], Value::Null);

    // The other manager's branch is owed — to the other manager.
    let (run, theirs) = listed(&world, &["--session", OTHER]);
    run.exited(COUNTED);
    assert_eq!(branches(&theirs), vec!["work/theirs".to_owned()]);

    // And the text form says the same, with a summary line last.
    let text = world.run(&["unpublished", "--session", MANAGER]);
    text.exited(NOTHING_COUNTED);
    let last = text.stdout.lines().last().expect("a summary line");
    assert!(last.starts_with("none: 0 counted of 2"), "{}", text.stdout);
    assert!(text.stdout.contains("in flight"), "{}", text.stdout);
    assert!(text
        .stdout
        .contains("acknowledged: kept as the spike's evidence"));
}

/// Unlanded, `unknown` and `in-part` branches are each owed, and so is one
/// acknowledged at a tip it has since moved past.
#[test]
fn unlanded_unknown_in_part_and_moved_branches_are_owed() {
    let (world, _repository) = host("unpub-owed");
    worked(&world, "work/no", MANAGER, "no.txt", "no\n", "feat: no");
    worked(
        &world,
        "work/unknown",
        MANAGER,
        "u.txt",
        "mine\n",
        "feat: retry u",
    );
    worked(
        &world,
        "work/unknown-other",
        OTHER,
        "u.txt",
        "theirs\n",
        "feat: retry u",
    );
    land(&world, "work/unknown-other");
    worked(
        &world,
        "work/in-part",
        MANAGER,
        "p.txt",
        "one\n",
        "feat: part",
    );
    land(&world, "work/in-part");
    let (token, worktree) = open(&world, "work/in-part", MANAGER);
    commit(&world, &worktree, "p-more.txt", "two\n", "feat: part more");
    onevcs(&world, &["session", "close", &token]);
    worked(&world, "work/moved", MANAGER, "m.txt", "m\n", "feat: moved");
    acknowledge(&world, "work/moved", "left for later").exited(COUNTED);
    let (_, acknowledged) = listed(&world, &["--session", MANAGER]);
    assert_eq!(row(&acknowledged, "work/moved")["counted"], false);
    let (token, worktree) = open(&world, "work/moved", MANAGER);
    commit(&world, &worktree, "m2.txt", "more\n", "feat: moved on");
    onevcs(&world, &["session", "close", &token]);

    let (run, document) = listed(&world, &["--session", MANAGER]);
    run.exited(COUNTED);
    assert_eq!(document["verdict"], "owed", "{document:#}");
    for (branch, state) in [
        ("work/no", "no"),
        ("work/unknown", "unknown"),
        ("work/in-part", "in-part"),
        ("work/moved", "no"),
    ] {
        let row = row(&document, branch);
        assert_eq!(row["landed"]["state"], state, "{branch}: {row:#}");
        assert_eq!(row["counted"], true, "{branch}");
        assert_eq!(row["in_flight"], false, "{branch}");
        assert_eq!(row["acknowledgement"], Value::Null, "{branch}");
        assert_eq!(row["land_command"][0], "onepipeline", "{branch}");
    }
    // The acknowledgement is still on file; it simply no longer stands.
    let file: Value = serde_json::from_str(
        &std::fs::read_to_string(acknowledgement_file(&world, MANAGER)).expect("the file"),
    )
    .expect("JSON");
    assert_eq!(file["acknowledged"][0]["branch"], "work/moved");
    assert_ne!(
        file["acknowledged"][0]["tip"],
        row(&document, "work/moved")["tip"]
    );

    // The text form lists each counted branch with its landing and acknowledging
    // commands, and says no drafter is configured.
    let text = world.run(&["unpublished", "--session", MANAGER]);
    text.exited(COUNTED);
    for branch in ["work/no", "work/unknown", "work/in-part", "work/moved"] {
        assert!(
            text.stdout
                .contains(&format!("onepipeline unpublished --acknowledge {branch} ")),
            "{branch}:\n{}",
            text.stdout
        );
    }
    assert!(text.stdout.contains("land it:"), "{}", text.stdout);
    assert!(
        text.stdout.contains("no drafter is configured"),
        "{}",
        text.stdout
    );
    assert!(text
        .stdout
        .lines()
        .last()
        .expect("summary")
        .starts_with("owed: 4 counted"));
}

/// A branch a landed retry superseded is listed with its evidence and the
/// `onevcs reclaim` line first, and still counts.
#[test]
fn a_superseded_branch_is_listed_with_its_evidence_and_reclaim_line() {
    let (world, repository) = host("unpub-superseded");
    worked(&world, "work/first", MANAGER, "s.txt", "first\n", "feat: s");
    worked(
        &world,
        "work/first-retry",
        MANAGER,
        "s.txt",
        "second\n",
        "feat: s retried",
    );
    land(&world, "work/first-retry");
    let landing = git(&world, &repository.origin, &["rev-parse", "main"])
        .trim()
        .to_owned();
    onevcs(
        &world,
        &[
            "supersede",
            "work/first",
            "--repo",
            "service",
            "--by",
            "work/first-retry",
            "--landing",
            &landing,
            "--label",
            "node=n-first",
        ],
    );
    let (_, document) = listed(&world, &["--session", MANAGER]);
    let superseded = row(&document, "work/first");
    assert_eq!(superseded["retirement"]["class"], "superseded-with-changes");
    assert_eq!(superseded["counted"], true);
    let text = world.run(&["unpublished", "--session", MANAGER]);
    text.exited(COUNTED);
    let lines: Vec<&str> = text.stdout.lines().collect();
    let at = lines
        .iter()
        .position(|line| line.starts_with("work/first ["))
        .expect("the counted row's heading");
    assert!(lines[at + 1].contains("superseded by:   work/first-retry (node n-first)"));
    assert!(lines[at + 2].contains("differs in:      s.txt"));
    assert!(
        lines[at + 3].contains("reclaim it:      onevcs reclaim work/first --repo"),
        "{}",
        text.stdout
    );
}

/// A recovery read that fails, and a row returned without the session's
/// launcher label, are each `unanswered` — exit 1, never `none`.
#[test]
fn a_failed_read_and_a_filter_that_did_not_filter_are_unanswered() {
    let (world, _repository) = host("unpub-unanswered");
    // Another manager continued this manager's branch: the newest record naming
    // it is theirs, so the row the label filter returns carries their label.
    worked(&world, "work/shared", MANAGER, "a.txt", "a\n", "feat: a");
    worked(&world, "work/shared", OTHER, "b.txt", "b\n", "feat: b");
    let (run, document) = listed(&world, &["--session", MANAGER]);
    run.exited(UNANSWERED);
    assert_eq!(document["verdict"], "unanswered", "{document:#}");
    let said = document["unresolved"].to_string();
    assert!(said.contains("the filter did not filter"), "{said}");
    let text = world.run(&["unpublished", "--session", MANAGER]);
    text.exited(UNANSWERED).err_has("the filter did not filter");
    assert!(text
        .stdout
        .lines()
        .last()
        .expect("summary")
        .starts_with("unanswered:"));

    // The registry the read starts from cannot be read.
    std::fs::write(world.onevcs_home().join("registry.json"), "not json").expect("written");
    let (run, document) = listed(&world, &["--session", MANAGER]);
    run.exited(UNANSWERED);
    assert_eq!(document["verdict"], "unanswered");
    assert_eq!(document["rows"], json!([]));
    assert!(
        document["unresolved"][0]
            .as_str()
            .expect("a line")
            .starts_with("the recovery read failed"),
        "{document:#}"
    );
}

/// `--host` lists every identity; `--token` exactly the named sessions'; an
/// unknown token is refused as onevcs refuses it.
#[test]
fn the_host_and_token_targets_list_what_they_name() {
    let (world, _repository) = host("unpub-targets");
    world.extra_repository("engine");
    let (mine, _) = worked(&world, "work/mine", MANAGER, "a.txt", "a\n", "feat: a");
    let (theirs, _) = worked(&world, "work/theirs", OTHER, "b.txt", "b\n", "feat: b");
    let opened = onevcs(
        &world,
        &[
            "session",
            "open",
            "engine",
            "--branch",
            "work/engine",
            "--label",
            "launcher=x",
        ],
    );
    let opened: Value = serde_json::from_str(opened.trim()).expect("JSON");
    commit(
        &world,
        Path::new(opened["worktree"].as_str().expect("worktree")),
        "e.txt",
        "e\n",
        "feat: e",
    );
    onevcs(
        &world,
        &["session", "close", opened["token"].as_str().expect("token")],
    );

    let (run, everything) = listed(&world, &["--host"]);
    run.exited(COUNTED);
    assert_eq!(everything["target"], json!({"kind": "host"}));
    let mut all = branches(&everything);
    all.sort();
    assert_eq!(all, ["work/engine", "work/mine", "work/theirs"]);
    let identities: std::collections::BTreeSet<&str> = everything["rows"]
        .as_array()
        .expect("rows")
        .iter()
        .map(|row| row["identity"].as_str().expect("identity"))
        .collect();
    assert_eq!(identities.len(), 2, "{everything:#}");

    let (run, named) = listed(&world, &["--token", &mine]);
    run.exited(COUNTED);
    assert_eq!(named["target"], json!({"kind": "tokens", "tokens": [mine]}));
    assert_eq!(branches(&named), ["work/mine"]);
    let (run, both) = listed(&world, &["--token", &mine, "--token", &theirs]);
    run.exited(COUNTED);
    let mut named = branches(&both);
    named.sort();
    assert_eq!(named, ["work/mine", "work/theirs"]);

    // The host and token targets apply the environment's manager's acknowledgements,
    // and none when the environment names no manager.
    world
        .run(&[
            "unpublished",
            "--acknowledge",
            "work/mine",
            "--reason",
            "seen by this shell's manager",
        ])
        .exited(NOTHING_COUNTED);
    for target in [vec!["--host"], vec!["--token", mine.as_str()]] {
        let (_, document) = listed(&world, &target);
        assert_eq!(
            row(&document, "work/mine")["acknowledgement"]["reason"],
            "seen by this shell's manager",
            "{target:?}"
        );
        let mut argv = vec!["unpublished", "--format", "json"];
        argv.extend(target.iter().copied());
        let output = world
            .cmd(&argv)
            .env("ONEPIPELINE_LAUNCHER_SESSION", "")
            .output()
            .expect("the binary runs");
        let document: Value = serde_json::from_slice(&output.stdout).expect("a document");
        assert_eq!(row(&document, "work/mine")["counted"], true, "{target:?}");
        assert_eq!(row(&document, "work/mine")["acknowledgement"], Value::Null);
    }

    world
        .run(&["unpublished", "--token", "s-000000000000"])
        .exited(REFUSED)
        .err_has("no session record on this host names s-000000000000");
    // And alongside a token that is there, still refused rather than narrowed.
    world
        .run(&["unpublished", "--token", &mine, "--token", "s-000000000000"])
        .exited(REFUSED);
    // A named session whose record is there and cannot be read is refused as well,
    // naming the record onevcs could not read.
    std::fs::write(
        world
            .onevcs_home()
            .join("sessions")
            .join(format!("{mine}.json")),
        "not a record",
    )
    .expect("written");
    world
        .run(&["unpublished", "--token", &mine])
        .exited(REFUSED)
        .err_has(&format!("{mine}.json"));
}

/// Allocated bytes of a fresh file of `size` bytes, as the filesystem reports them.
#[cfg(unix)]
fn allocated(path: &Path) -> u64 {
    use std::os::unix::fs::MetadataExt;
    std::fs::symlink_metadata(path).expect("metadata").blocks() * 512
}

/// `--disk` reads a real worktree's run root and build output in allocated bytes,
/// and never follows a symbolic link out of it.
#[cfg(unix)]
#[test]
fn disk_reads_the_run_root_and_build_output_without_following_a_link() {
    let (world, _repository) = host("unpub-disk");
    let (_, worktree) = open(&world, "work/built", MANAGER);
    commit(&world, &worktree, "src.txt", "src\n", "feat: built");
    std::fs::create_dir_all(worktree.join("target/debug")).expect("target");
    std::fs::write(worktree.join("target/debug/artifact"), vec![7_u8; 200_000]).expect("a build");
    std::fs::create_dir_all(worktree.join("node_modules")).expect("node_modules");
    std::fs::write(worktree.join("node_modules/pkg.js"), vec![1_u8; 50_000]).expect("a module");
    // A link to a much larger tree outside the run root, under the worktree and
    // as a build-output name: neither is followed.
    let outside = world.root.join("outside");
    std::fs::create_dir_all(&outside).expect("outside");
    std::fs::write(outside.join("huge"), vec![9_u8; 4_000_000]).expect("a large file");
    std::os::unix::fs::symlink(&outside, worktree.join("linked")).expect("a link");
    std::os::unix::fs::symlink(&outside, worktree.join("dist")).expect("a linked dist");

    let (run, document) = listed(&world, &["--session", MANAGER, "--disk"]);
    run.exited(COUNTED);
    let disk = &row(&document, "work/built")["disk"];
    let run_root = worktree.parent().expect("the run root");
    assert_eq!(disk["run_root"], run_root.display().to_string());
    let target = allocated(&worktree.join("target/debug/artifact"));
    let modules = allocated(&worktree.join("node_modules/pkg.js"));
    assert_eq!(disk["build_output"]["target"], target);
    assert_eq!(disk["build_output"]["node_modules"], modules);
    assert!(disk["build_output"].get("dist").is_none(), "{disk}");
    let bytes = disk["run_root_bytes"].as_u64().expect("a reading");
    assert!(bytes >= target + modules, "{disk}");
    assert!(
        bytes < allocated(&outside.join("huge")),
        "the reading followed the link out of the run root: {disk}"
    );
    // The text listing states the same reading.
    let text = world.run(&["unpublished", "--session", MANAGER, "--disk"]);
    text.exited(COUNTED);
    assert!(
        text.stdout.contains(&format!(
            "    disk: run root {} {bytes} bytes; build output node_modules={modules} \
             target={target}\n",
            run_root.display()
        )),
        "{}",
        text.stdout
    );
    // Without `--disk`, no reading at all.
    let (_, plain) = listed(&world, &["--session", MANAGER]);
    assert_eq!(row(&plain, "work/built")["disk"], Value::Null);
    assert!(!world
        .run(&["unpublished", "--session", MANAGER])
        .stdout
        .contains("disk:"));
}

/// The file's bytes, or `None` where it does not exist.
fn bytes_of(path: &Path) -> Option<Vec<u8>> {
    std::fs::read(path).ok()
}

/// Every refusal `--acknowledge` makes is exit 2 with the file untouched — absent
/// when it did not exist, byte-for-byte when it did — and an acknowledgement
/// answers as the session listing does: 7 while another branch counts, 0 once none
/// does.
#[test]
fn acknowledge_refuses_before_writing_and_answers_as_the_session_listing() {
    let (world, _repository) = host("unpub-ack");
    world.extra_repository("engine");
    worked(&world, "work/a", MANAGER, "a.txt", "a\n", "feat: a");
    worked(&world, "work/b", MANAGER, "b.txt", "b\n", "feat: b");
    worked(&world, "work/twice", OTHER, "t.txt", "t\n", "feat: t");
    let opened = onevcs(
        &world,
        &["session", "open", "engine", "--branch", "work/twice"],
    );
    let opened: Value = serde_json::from_str(opened.trim()).expect("JSON");
    commit(
        &world,
        Path::new(opened["worktree"].as_str().expect("worktree")),
        "t.txt",
        "t2\n",
        "feat: t2",
    );
    onevcs(
        &world,
        &["session", "close", opened["token"].as_str().expect("token")],
    );
    let file = acknowledgement_file(&world, MANAGER);

    let refusals = |world: &World, expected: Option<&[u8]>| {
        for (args, said) in [
            (
                vec![
                    "--acknowledge",
                    "work/a",
                    "--reason",
                    "",
                    "--session",
                    MANAGER,
                ],
                "no visible",
            ),
            (
                vec![
                    "--acknowledge",
                    "work/a",
                    "--reason",
                    "  ",
                    "--session",
                    MANAGER,
                ],
                "no visible",
            ),
            (
                vec![
                    "--acknowledge",
                    "work/a",
                    "--reason",
                    "two\nlines",
                    "--session",
                    MANAGER,
                ],
                "not visible text on one line",
            ),
            (
                vec![
                    "--acknowledge",
                    "work/a",
                    "--reason",
                    "\u{2066}",
                    "--session",
                    MANAGER,
                ],
                "no visible",
            ),
            (
                vec![
                    "--acknowledge",
                    "work/a",
                    "--reason",
                    "kept\u{e000}",
                    "--session",
                    MANAGER,
                ],
                "not visible text on one line",
            ),
            (
                vec![
                    "--acknowledge",
                    "work/nowhere",
                    "--reason",
                    "r",
                    "--session",
                    MANAGER,
                ],
                "no row",
            ),
            (
                vec![
                    "--acknowledge",
                    "work/twice",
                    "--reason",
                    "r",
                    "--session",
                    MANAGER,
                ],
                "--repo",
            ),
            (
                vec![
                    "--acknowledge",
                    "work/a",
                    "--reason",
                    "r",
                    "--session",
                    "  ",
                ],
                "no manager session",
            ),
        ] {
            let mut argv = vec!["unpublished"];
            argv.extend(args.iter().copied());
            world.run(&argv).exited(REFUSED).err_has(said);
            assert_eq!(
                bytes_of(&file).as_deref(),
                expected,
                "{argv:?} touched the file"
            );
        }
        // A session nothing identifies: no `--session`, and none in the environment.
        world
            .cmd(&["unpublished", "--acknowledge", "work/a", "--reason", "r"])
            .env("ONEPIPELINE_LAUNCHER_SESSION", "")
            .output()
            .map(|output| {
                assert_eq!(output.status.code(), Some(REFUSED));
                assert!(String::from_utf8_lossy(&output.stderr).contains("no manager session"));
            })
            .expect("the binary runs");
        assert_eq!(bytes_of(&file).as_deref(), expected);
    };
    refusals(&world, None);

    acknowledge(&world, "work/a", "kept on purpose").exited(COUNTED);
    let written = bytes_of(&file).expect("the file is written");
    refusals(&world, Some(&written));

    let last = acknowledge(&world, "work/b", "also kept");
    last.exited(NOTHING_COUNTED)
        .out_has("acknowledged work/b [")
        .out_has("none: 0 counted of 2");
    let document: Value =
        serde_json::from_slice(&bytes_of(&file).expect("the file")).expect("JSON");
    assert_eq!(document["version"], 1);
    let entries = document["acknowledged"].as_array().expect("entries");
    assert_eq!(entries.len(), 2, "{document:#}");
    for entry in entries {
        let keys: Vec<&String> = entry.as_object().expect("an entry").keys().collect();
        assert_eq!(keys, ["branch", "identity", "tip", "reason", "at"]);
    }
    // Acknowledging a branch again replaces its entry and keeps the others.
    acknowledge(&world, "work/a", "kept, and said again").exited(NOTHING_COUNTED);
    let document: Value =
        serde_json::from_slice(&bytes_of(&file).expect("the file")).expect("JSON");
    let entries = document["acknowledged"].as_array().expect("entries");
    let reasons: std::collections::BTreeMap<&str, &str> = entries
        .iter()
        .map(|entry| {
            (
                entry["branch"].as_str().expect("a branch"),
                entry["reason"].as_str().expect("a reason"),
            )
        })
        .collect();
    assert_eq!(entries.len(), 2, "{document:#}");
    assert_eq!(
        reasons,
        std::collections::BTreeMap::from([
            ("work/a", "kept, and said again"),
            ("work/b", "also kept")
        ])
    );

    // `--repo` names one of the two identities holding `work/twice`.
    let (_, host) = listed(&world, &["--host"]);
    let identity = host["rows"]
        .as_array()
        .expect("rows")
        .iter()
        .find(|row| row["branch"] == "work/twice" && row["manager_session"] == OTHER)
        .expect("the service copy")["identity"]
        .as_str()
        .expect("identity")
        .to_owned();
    world
        .run(&[
            "unpublished",
            "--acknowledge",
            "work/twice",
            "--reason",
            "theirs, seen",
            "--repo",
            &identity,
            "--session",
            MANAGER,
        ])
        .exited(NOTHING_COUNTED)
        .out_has(&format!("acknowledged work/twice [{identity}]"));
    // A registered alias names the identity too; a repository nothing registers is
    // refused, the file untouched.
    world
        .run(&[
            "unpublished",
            "--acknowledge",
            "work/twice",
            "--reason",
            "the engine copy, seen",
            "--repo",
            "engine",
            "--session",
            MANAGER,
        ])
        .exited(NOTHING_COUNTED)
        .out_has("acknowledged work/twice [github.com/owner/engine]");
    let before = bytes_of(&file);
    world
        .run(&[
            "unpublished",
            "--acknowledge",
            "work/twice",
            "--reason",
            "r",
            "--repo",
            "no-such-repo",
            "--session",
            MANAGER,
        ])
        .exited(REFUSED)
        .err_has("--repo no-such-repo");
    assert_eq!(bytes_of(&file), before);

    // The host's preserved branches cannot be read at all: nothing is acknowledged.
    std::fs::write(world.onevcs_home().join("registry.json"), "not json").expect("written");
    acknowledge(&world, "work/a", "kept")
        .exited(REFUSED)
        .err_has("could not be read, so nothing was acknowledged");
    assert_eq!(bytes_of(&file), before);
}

/// An acknowledgement file ai-orchestrator wrote — its version-1 format, its
/// two-space indentation — is honoured exactly as written.
#[test]
fn an_acknowledgement_file_the_consumer_wrote_is_honoured_as_written() {
    let (world, _repository) = host("unpub-adopted");
    let (_, tip) = worked(&world, "work/kept", MANAGER, "k.txt", "k\n", "feat: k");
    let (_, document) = listed(&world, &["--session", MANAGER]);
    let identity = row(&document, "work/kept")["identity"]
        .as_str()
        .expect("identity")
        .to_owned();
    // Byte for byte what `json.dumps(document, indent=2) + "\n"` writes.
    let written = format!(
        "{{\n  \"version\": 1,\n  \"acknowledged\": [\n    {{\n      \"branch\": \"work/kept\",\n      \
         \"identity\": \"{identity}\",\n      \"tip\": \"{tip}\",\n      \"reason\": \"kept by \
         the plan\",\n      \"at\": \"2026-09-30T08:15:00Z\"\n    }}\n  ]\n}}\n"
    );
    let file = acknowledgement_file(&world, MANAGER);
    std::fs::create_dir_all(file.parent().expect("parent")).expect("dir");
    std::fs::write(&file, &written).expect("written");

    let (run, document) = listed(&world, &["--session", MANAGER]);
    run.exited(NOTHING_COUNTED);
    assert_eq!(document["unresolved"], json!([]));
    assert_eq!(
        row(&document, "work/kept")["acknowledgement"],
        json!({"branch": "work/kept", "identity": identity, "tip": tip,
               "reason": "kept by the plan", "at": "2026-09-30T08:15:00Z"})
    );
    assert_eq!(std::fs::read_to_string(&file).expect("unchanged"), written);
}

/// A malformed entry, a duplicated pair and a file of another version each apply
/// no acknowledgement — the branch counts — and each says so.
#[test]
fn a_malformed_entry_a_duplicate_and_another_version_apply_nothing_and_say_so() {
    let (world, _repository) = host("unpub-faults");
    let (_, tip) = worked(&world, "work/kept", MANAGER, "k.txt", "k\n", "feat: k");
    let (_, document) = listed(&world, &["--session", MANAGER]);
    let identity = row(&document, "work/kept")["identity"].clone();
    let entry = |reason: &str, at: &str, tip: &str| json!({"branch": "work/kept", "identity": identity, "tip": tip, "reason": reason, "at": at});
    let file = acknowledgement_file(&world, MANAGER);
    std::fs::create_dir_all(file.parent().expect("parent")).expect("dir");
    for (document, said) in [
        (
            json!({"version": 1, "acknowledged": [entry("ok", "2026-09-30 08:15:00", &tip)]}),
            "was left out",
        ),
        (
            json!({"version": 1, "acknowledged": [entry("two\nlines", "2026-09-30T08:15:00Z", &tip)]}),
            "was left out",
        ),
        (
            json!({"version": 1, "acknowledged": [entry("ok", "2026-09-30T08:15:00Z", "XYZ")]}),
            "was left out",
        ),
        (
            json!({"version": 1, "acknowledged": [{"branch": "work/kept"}]}),
            "is not an acknowledgement",
        ),
        (
            json!({"version": 1, "acknowledged": [{"branch": "", "identity": identity,
                "tip": tip, "reason": "ok", "at": "2026-09-30T08:15:00Z"}]}),
            "it names no branch or no identity",
        ),
        (
            json!({"version": 1, "acknowledged": [
                entry("one", "2026-09-30T08:15:00Z", &tip),
                entry("two", "2026-09-30T08:16:00Z", &tip)]}),
            "none of them applies",
        ),
        (
            json!({"version": 1, "acknowledged": [
                entry("one", "2026-09-30T08:15:00Z", &tip),
                entry("two", "not a stamp", &tip)]}),
            "none of them applies",
        ),
        (
            json!({"version": 2, "acknowledged": [entry("ok", "2026-09-30T08:15:00Z", &tip)]}),
            "not a version 1 acknowledgement file",
        ),
        (json!({"version": 1}), "carries no `acknowledged` array"),
        (
            json!({"version": 1, "acknowledged": {"work/kept": entry("ok", "2026-09-30T08:15:00Z", &tip)}}),
            "carries no `acknowledged` array",
        ),
        (
            json!({"version": 1, "acknowledged": [entry("ok", "2026-09-30T08:15:00Z", &tip)], "extra": 1}),
            "a field the format does not name",
        ),
    ] {
        std::fs::write(&file, document.to_string()).expect("written");
        let (run, listing) = listed(&world, &["--session", MANAGER]);
        run.exited(COUNTED);
        assert_eq!(row(&listing, "work/kept")["counted"], true, "{document}");
        assert!(
            listing["unresolved"].to_string().contains(said),
            "{document} did not say {said:?}: {listing:#}"
        );
        world
            .run(&["unpublished", "--session", MANAGER])
            .exited(COUNTED)
            .err_has(said);
    }

    // A file that is there and cannot be read: honoured while readable, and once its
    // read fails, nothing applies and that is said.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let good =
            json!({"version": 1, "acknowledged": [entry("ok", "2026-09-30T08:15:00Z", &tip)]});
        std::fs::write(&file, good.to_string()).expect("written");
        let (run, honoured) = listed(&world, &["--session", MANAGER]);
        run.exited(NOTHING_COUNTED);
        assert_eq!(row(&honoured, "work/kept")["counted"], false);
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o000)).expect("locked");
        let (run, listing) = listed(&world, &["--session", MANAGER]);
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).expect("unlocked");
        run.exited(COUNTED);
        assert_eq!(row(&listing, "work/kept")["counted"], true);
        assert!(
            listing["unresolved"]
                .to_string()
                .contains("applies no acknowledgement, so every branch counts"),
            "{listing:#}"
        );
    }
}

/// Set the modification time of everything under `root` to `ago` in the past,
/// without following a link.
#[cfg(unix)]
fn aged(root: &Path, ago: std::time::Duration) {
    let when = std::time::SystemTime::now() - ago;
    let mut pending = vec![root.to_path_buf()];
    while let Some(path) = pending.pop() {
        let meta = std::fs::symlink_metadata(&path).expect("metadata");
        if meta.file_type().is_symlink() {
            continue;
        }
        if meta.is_dir() {
            for entry in std::fs::read_dir(&path).expect("a directory") {
                pending.push(entry.expect("an entry").path());
            }
        }
        if let Ok(handle) = std::fs::File::open(&path) {
            let _ = handle.set_modified(when);
        }
    }
}

/// A claude-code `Stop` payload for `session`.
fn payload(session: &str, continuation: bool) -> String {
    json!({
        "session_id": session,
        "stop_hook_active": continuation,
        "hook_event_name": "Stop",
        "transcript_path": "/dev/null",
        "cwd": "/",
    })
    .to_string()
}

/// The guard's world: the host seen under the session a hook's environment
/// carries.
fn guard_world(owner: &World) -> World {
    owner.as_session(INHERITED)
}

/// `stop-guard --format claude-code` with `extra` flags over `session`'s payload.
fn stop(world: &World, extra: &[&str], session: &str, continuation: bool) -> Run {
    let mut argv = vec!["stop-guard", "--format", "claude-code"];
    argv.extend_from_slice(extra);
    world.run_with_stdin(&argv, &payload(session, continuation))
}

/// The block reason a claude-code rendering carries, or `None` for silence.
fn blocked(run: &Run) -> Option<String> {
    let trimmed = run.stdout.trim();
    if trimmed.is_empty() {
        return None;
    }
    let decision: Value = serde_json::from_str(trimmed).expect("one decision object");
    assert_eq!(decision["decision"], "block", "{decision}");
    Some(decision["reason"].as_str().expect("a reason").to_owned())
}

/// A closed, launcher-labelled branch preserved on its origin and swept past the
/// age floor is still this manager's: the listing owes it and the native Stop hook
/// blocks naming it, with the real session and its labels still on record.
#[cfg(unix)]
#[test]
fn a_swept_preserved_branch_still_blocks_its_manager() {
    let (world, _repository) = host("unpub-swept");
    let (token, _) = worked(&world, "work/preserved", MANAGER, "p.txt", "p\n", "feat: p");
    onevcs(&world, &["preserve", "work/preserved", "--repo", "service"]);
    aged(
        &world.onevcs_home(),
        std::time::Duration::from_secs(5 * 3600),
    );
    onevcs(&world, &["sweep", "--min-age-hours", "4"]);

    let holders: Value =
        serde_json::from_str(onevcs(&world, &["session", "holders", "service", "--json"]).trim())
            .expect("holders JSON");
    let record = holders
        .as_array()
        .expect("holders")
        .iter()
        .find(|holder| holder["token"] == token.as_str())
        .unwrap_or_else(|| panic!("the swept session's record is gone: {holders:#}"));
    assert_eq!(record["labels"]["launcher"], MANAGER);

    let (run, document) = listed(&world, &["--session", MANAGER]);
    run.exited(COUNTED);
    assert_eq!(row(&document, "work/preserved")["counted"], true);
    let guard = guard_world(&world);
    let reason = blocked(
        &stop(&guard, &["--unpublished"], MANAGER, false)
            .exited(0)
            .clone_run(),
    )
    .expect("the guard blocks");
    assert!(reason.contains("work/preserved"), "{reason}");
}

/// A borrowed run's fields, so a journey can keep one after asserting on it.
trait CloneRun {
    fn clone_run(&self) -> Run;
}

impl CloneRun for Run {
    fn clone_run(&self) -> Run {
        Run {
            code: self.code,
            stdout: self.stdout.clone(),
            stderr: self.stderr.clone(),
            args: self.args.clone(),
            world: self.world.clone(),
        }
    }
}

/// The native Stop hook: a block naming the owed branch; silence once nothing is
/// owed; a block — never a warning or silence — when the read is unanswered; a
/// continuation over an unchanged listing standing aside; and without
/// `--unpublished`, exactly the guard it was before.
#[test]
fn the_stop_hook_blocks_on_owed_and_unanswered_and_is_silent_on_none() {
    let (world, _repository) = host("unpub-guard");
    let guard = guard_world(&world);
    // Nothing owed yet.
    let quiet = stop(&guard, &["--unpublished"], MANAGER, false);
    quiet.exited(0);
    assert_eq!(quiet.stdout, "", "{}", quiet.stderr);

    worked(&world, "work/owed", MANAGER, "o.txt", "o\n", "feat: o");
    let first = stop(&guard, &["--unpublished"], MANAGER, false);
    first.exited(0);
    let reason = blocked(&first).expect("an owed branch blocks");
    assert!(reason.contains("work/owed"), "{reason}");
    assert!(reason.contains("owed: 1 counted"), "{reason}");
    let listing = world.run(&["unpublished", "--session", MANAGER]);
    assert_eq!(reason, listing.stdout, "the reason is the text listing");
    let memory = world
        .state_home()
        .join("onepipeline/stop-guard")
        .join(format!(
            "{}.unpublished",
            hex(&Sha256::digest(MANAGER.as_bytes()))
        ));
    assert!(memory.is_file(), "the block was not remembered");

    // A continuation over the same listing stands aside.
    let again = stop(&guard, &["--unpublished"], MANAGER, true);
    again.exited(0);
    assert_eq!(again.stdout, "");

    // A continuation whose listing moved blocks again, on the new listing, and the
    // memory now holds that one.
    let remembered = std::fs::read_to_string(&memory).expect("the memory");
    worked(
        &world,
        "work/second",
        MANAGER,
        "s.txt",
        "s\n",
        "feat: second",
    );
    let moved = blocked(
        &stop(&guard, &["--unpublished"], MANAGER, true)
            .exited(0)
            .clone_run(),
    )
    .expect("a moved listing blocks again");
    assert!(
        moved.contains("work/owed") && moved.contains("work/second"),
        "{moved}"
    );
    assert_ne!(
        std::fs::read_to_string(&memory).expect("the memory"),
        remembered
    );
    acknowledge(&world, "work/second", "kept too").exited(COUNTED);

    // Without `--unpublished`, the guard is what it always was: nothing this
    // session owns is unwatched, so it is silent — byte for byte the empty output
    // of a host with no preserved branch at all.
    let (empty, _repository) = host("unpub-guard-empty");
    let empty_guard = guard_world(&empty);
    for guard in [&guard, &empty_guard] {
        let plain = stop(guard, &[], MANAGER, false);
        plain.exited(0);
        assert_eq!(plain.stdout, "");
        assert_eq!(plain.stderr, "");
    }

    // Acknowledged, nothing is owed: silence, and the memory is removed.
    acknowledge(&world, "work/owed", "kept").exited(NOTHING_COUNTED);
    let none = stop(&guard, &["--unpublished"], MANAGER, false);
    none.exited(0);
    assert_eq!(none.stdout, "");
    assert!(!memory.exists());

    // An unreadable registry is unanswered, which blocks naming why.
    std::fs::write(world.onevcs_home().join("registry.json"), "not json").expect("written");
    let unanswered = stop(&guard, &["--unpublished"], MANAGER, false);
    unanswered.exited(0);
    let reason = blocked(&unanswered).expect("an unanswered read blocks");
    assert!(reason.contains("is unanswered"), "{reason}");
    assert!(reason.contains("the recovery read failed"), "{reason}");
    assert!(!unanswered.stdout.contains("systemMessage"));
    let continued = stop(&guard, &["--unpublished"], MANAGER, true);
    assert_eq!(
        continued.stdout, "",
        "an unchanged unanswered reason stands aside"
    );
}

/// A run nothing watches, held open by its dispatch.
fn held_run(world: &World, name: &str) -> String {
    crate::stop_guard::held(world, name)
}

/// The two halves combine strongest-wins: either one's block refuses the stop,
/// and with both, the reason names both.
#[test]
fn the_unpublished_decision_and_unwatched_combine_strongest_wins() {
    let (world, _repository) = host("unpub-combine");
    world.script("build.wait", "hold");
    let session = world.session.clone();
    let guard = guard_world(&world);

    // Owed, nothing unwatched: the branch.
    worked(&world, "work/owed", &session, "o.txt", "o\n", "feat: o");
    let reason = blocked(
        &stop(&guard, &["--unpublished"], &session, false)
            .exited(0)
            .clone_run(),
    )
    .expect("blocks");
    assert!(reason.contains("work/owed"), "{reason}");

    // Both: the run and the branch.
    let run = held_run(&world, "unpubcombine");
    let reason = blocked(
        &stop(&guard, &["--unpublished"], &session, false)
            .exited(0)
            .clone_run(),
    )
    .expect("blocks");
    assert!(
        reason.contains("work/owed") && reason.contains(&run),
        "{reason}"
    );

    // Nothing owed, the run unwatched: still the run.
    acknowledge_for(&world, &session, "work/owed");
    let reason = blocked(
        &stop(&guard, &["--unpublished"], &session, false)
            .exited(0)
            .clone_run(),
    )
    .expect("the unwatched run still blocks");
    assert!(
        reason.contains(&run) && !reason.contains("work/owed"),
        "{reason}"
    );
    world.release("build.go");
}

fn acknowledge_for(world: &World, session: &str, branch: &str) {
    world
        .run(&[
            "unpublished",
            "--acknowledge",
            branch,
            "--reason",
            "seen",
            "--session",
            session,
        ])
        .exited(NOTHING_COUNTED);
}

/// What one traced process did: the threads and processes it created, and the
/// programs it executed.
#[cfg(target_os = "linux")]
#[derive(Default)]
struct Traced {
    threads: Vec<u32>,
    children: Vec<u32>,
    executed: Vec<String>,
}

/// Run `argv` under `strace -ff`, one trace file per thread or process, and answer
/// the guard's program name and the programs its **direct** children executed.
///
/// Parentage is the point: `git` starts helpers of its own — a shell for a local
/// transport, `git-upload-pack` — and those are `git`'s, not the guard's.
#[cfg(target_os = "linux")]
fn spawned_by_the_guard(
    world: &World,
    argv: &[&str],
    stdin: &str,
    into: &Path,
) -> (String, Vec<String>) {
    use std::io::Write;
    std::fs::create_dir_all(into).expect("a trace directory");
    let prefix = into.join("trace");
    let inner = world.cmd(argv);
    let mut traced = onepipeline_testfakes::profile::process::Command::new("strace");
    traced
        .args([
            "-ff",
            "-qq",
            "-e",
            "trace=execve,clone,clone3,fork,vfork",
            "-o",
        ])
        .arg(&prefix)
        .arg(inner.get_program())
        .args(inner.get_args())
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    for (key, value) in inner.get_envs() {
        match value {
            Some(value) => traced.env(key, value),
            None => traced.env_remove(key),
        };
    }
    let mut child = traced.spawn().unwrap_or_else(|error| {
        panic!(
            "this journey's claim is what the guard spawned, and the tracer would not run: \
             strace: {error}. Install strace, or run the suite where ptrace is permitted."
        )
    });
    child
        .stdin
        .take()
        .expect("stdin")
        .write_all(stdin.as_bytes())
        .expect("the payload is written");
    let output = child.wait_with_output().expect("the tracer runs");
    assert!(output.status.success(), "{output:?}");
    let mut processes: std::collections::BTreeMap<u32, Traced> = Default::default();
    for entry in std::fs::read_dir(into).expect("the traces") {
        let path = entry.expect("a trace").path();
        let Some(pid) = path
            .extension()
            .and_then(|pid| pid.to_str())
            .and_then(|pid| pid.parse::<u32>().ok())
        else {
            continue;
        };
        let mut traced = Traced::default();
        for line in std::fs::read_to_string(&path).expect("a trace").lines() {
            let result = line
                .rsplit_once("= ")
                .and_then(|(_, n)| n.trim().parse::<u32>().ok());
            if line.starts_with("execve(\"") && line.trim_end().ends_with("= 0") {
                let program = line.split('"').nth(1).expect("a path");
                traced.executed.push(
                    Path::new(program)
                        .file_name()
                        .expect("a file name")
                        .to_string_lossy()
                        .into_owned(),
                );
            } else if ["clone(", "clone3(", "fork(", "vfork("]
                .iter()
                .any(|call| line.starts_with(call))
            {
                if let Some(created) = result {
                    if line.contains("CLONE_THREAD") {
                        traced.threads.push(created);
                    } else {
                        traced.children.push(created);
                    }
                }
            }
        }
        processes.insert(pid, traced);
    }
    let guard_program = Path::new(inner.get_program())
        .file_name()
        .expect("a file name")
        .to_string_lossy()
        .into_owned();
    let root = processes
        .iter()
        .find(|(_, traced)| traced.executed.first() == Some(&guard_program))
        .map(|(pid, _)| *pid)
        .unwrap_or_else(|| panic!("no traced process executed {guard_program}"));
    let mut group = vec![root];
    let mut at = 0;
    while at < group.len() {
        let threads = processes[&group[at]].threads.clone();
        group.extend(threads);
        at += 1;
    }
    let mut programs = Vec::new();
    for member in &group {
        for child in &processes[member].children {
            if let Some(child) = processes.get(child) {
                programs.extend(child.executed.iter().cloned());
            }
        }
    }
    (guard_program, programs)
}

/// Through the real guard the unpublished decision runs in the guard's own
/// process: the only programs it starts are the `git` the linked onevcs read runs —
/// no shell, no Python, no `onepipeline`, no helper.
#[cfg(target_os = "linux")]
#[test]
fn the_guard_decides_in_its_own_process_starting_only_git() {
    let (world, _repository) = host("unpub-traced");
    worked(&world, "work/owed", MANAGER, "o.txt", "o\n", "feat: o");
    let guard = guard_world(&world);
    let _ = std::fs::remove_dir_all(world.onevcs_home().join("cache"));
    let argv = ["stop-guard", "--format", "claude-code", "--unpublished"];
    let (_, programs) = spawned_by_the_guard(
        &guard,
        &argv,
        &payload(MANAGER, false),
        &world.root.join("guard-trace"),
    );
    assert!(
        programs.iter().any(|program| program == "git"),
        "the positive control: the onevcs read runs git, and the trace saw none: {programs:?}"
    );
    let others: Vec<&String> = programs.iter().filter(|p| *p != "git").collect();
    assert!(
        others.is_empty(),
        "the guard started something other than git: {others:?}"
    );
    println!("  the guard's direct children executed: {programs:?}");
}

/// Make `path` a FIFO whose one reader is answered `contents` only `delay` after it
/// opened it — a read that is measurably slow because the reader waits on it, with
/// nothing substituted. Answers the thread that writes it.
#[cfg(unix)]
fn slow_file(
    path: &Path,
    contents: String,
    delay: std::time::Duration,
) -> std::thread::JoinHandle<()> {
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::OpenOptionsExt;
    std::fs::create_dir_all(path.parent().expect("parent")).expect("dir");
    let _ = std::fs::remove_file(path);
    let name = std::ffi::CString::new(path.as_os_str().as_bytes()).expect("a C path");
    // SAFETY: `mkfifo` reads the NUL-terminated path and nothing else.
    assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0, "mkfifo");
    let path = path.to_path_buf();
    std::thread::spawn(move || {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(120);
        let mut file = loop {
            match std::fs::OpenOptions::new()
                .write(true)
                .custom_flags(libc::O_NONBLOCK)
                .open(&path)
            {
                Ok(file) => break file,
                Err(_) if std::time::Instant::now() < deadline => {
                    onepipeline_testfakes::profile::thread::sleep(
                        std::time::Duration::from_millis(5),
                    );
                }
                Err(error) => panic!("nothing opened {} to read: {error}", path.display()),
            }
        };
        onepipeline_testfakes::profile::thread::sleep(delay);
        use std::io::Write;
        file.write_all(contents.as_bytes())
            .expect("the answer is written");
    })
}

/// `stop-guard --format claude-code --unpublished` fed `stdin`, as exit code,
/// stdout and stderr, with nothing read from the world afterwards.
#[cfg(unix)]
fn undumped(world: &World, stdin: &str) -> (i32, String, String) {
    use std::io::Write;
    let mut child = world
        .cmd(&["stop-guard", "--format", "claude-code", "--unpublished"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("the guard starts");
    child
        .stdin
        .take()
        .expect("stdin")
        .write_all(stdin.as_bytes())
        .expect("the payload is written");
    let output = child.wait_with_output().expect("the guard runs");
    (
        output.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

/// Through the real guard the unpublished decision and the `unwatched` check run
/// concurrently: with each half made measurably slow, the guard's wall time follows
/// the slower half rather than their sum.
#[cfg(unix)]
#[test]
fn the_two_halves_run_concurrently() {
    const DELAY: std::time::Duration = std::time::Duration::from_secs(2);
    let (world, _repository) = host("unpub-concurrent");
    worked(&world, "work/owed", MANAGER, "o.txt", "o\n", "feat: o");
    let guard = guard_world(&world);
    // A real run, settled and closed so no driver is left to read its launch record
    // before the guard does: the `unwatched` half reads that record, made slow by
    // serving its own bytes late.
    let slow = crate::unwatched::settled_and_closed(&world, "slowrun");
    let launch = world.runs.join(&slow).join("launch.json");
    let recorded = std::fs::read_to_string(&launch).expect("the run's launch record");
    let acknowledgements = acknowledgement_file(&world, MANAGER);
    let empty = r#"{"version":1,"acknowledged":[]}"#.to_owned();
    let timed = |unwatched: bool, unpublished: bool| {
        // llmlint: ignore-block[tests_mirror_real_usage] what this journey must show is
        // the guard's wall time with each half made measurably slow, and no interface
        // the guard reads through can be asked to answer late; each FIFO serves the
        // record's own unchanged bytes after a delay, so the real guard reads the real
        // record and only the timing of that one read is staged.
        let writers: Vec<_> = [
            unwatched.then(|| slow_file(&launch, recorded.clone(), DELAY)),
            unpublished.then(|| slow_file(&acknowledgements, empty.clone(), DELAY)),
        ]
        .into_iter()
        .flatten()
        .collect();
        // llmlint: ignore-end[tests_mirror_real_usage]
        let started = std::time::Instant::now();
        // Run directly rather than through `World::run`, whose record of the world
        // afterwards would read the FIFO a second time with nobody left to answer.
        let output = undumped(&guard, &payload(MANAGER, false));
        let took = started.elapsed();
        assert_eq!(output.0, 0);
        let run = Run {
            code: output.0,
            stdout: output.1,
            stderr: output.2,
            args: "stop-guard --format claude-code --unpublished".to_owned(),
            world: String::new(),
        };
        assert!(blocked(&run).is_some_and(|reason| reason.contains("work/owed")));
        for writer in writers {
            writer.join().expect("the writer finished");
        }
        let _ = std::fs::remove_file(&launch);
        std::fs::write(&launch, &recorded).expect("the launch record is restored");
        let _ = std::fs::remove_file(&acknowledgements);
        took
    };
    let base = timed(false, false);
    let unwatched = timed(true, false);
    let unpublished = timed(false, true);
    let both = timed(true, true);
    println!(
        "  base {base:?}, slow unwatched {unwatched:?}, slow unpublished {unpublished:?}, both \
         {both:?}"
    );
    assert!(
        unwatched >= DELAY && unpublished >= DELAY,
        "each half was made slow"
    );
    assert!(both >= DELAY, "{both:?}");
    // Against the slower half rather than against `unwatched + unpublished - base`: the
    // halves are not equally costly — the decision reads a registry, the `unwatched`
    // check one empty runs root — so a guard that overlaps them takes the slower one's
    // time, and the sum's prediction undershoots that by whatever the costlier half
    // spends past the cheaper one, which a loaded host stretches past `DELAY / 2`.
    // Summed halves still exceed this bound by `DELAY` less the cheaper half's slack.
    assert!(
        both < unwatched.max(unpublished) + DELAY / 2,
        "the guard took {both:?}, the sum of its halves rather than the slower one: base \
         {base:?}, unwatched {unwatched:?}, unpublished {unpublished:?}"
    );
}

/// Split a line a shell would read into its words: bare words, words in single
/// quotes, and a backslash-escaped character — the forms the listing prints, a
/// quote inside a quoted word being `'\''`.
fn shell_words(line: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut word = String::new();
    let mut quoted = false;
    let mut started = false;
    let mut escaped = false;
    for c in line.chars() {
        if escaped {
            word.push(c);
            escaped = false;
            continue;
        }
        match (quoted, c) {
            (false, '\'') | (true, '\'') => {
                quoted = !quoted;
                started = true;
            }
            (false, '\\') => {
                escaped = true;
                started = true;
            }
            (false, ' ') => {
                if started {
                    words.push(std::mem::take(&mut word));
                    started = false;
                }
            }
            (_, c) => {
                word.push(c);
                started = true;
            }
        }
    }
    if started {
        words.push(word);
    }
    words
}

/// The `land it:` command printed for `branch` in a text listing.
fn land_line(text: &str, branch: &str) -> Vec<String> {
    let lines: Vec<&str> = text.lines().collect();
    let at = lines
        .iter()
        .position(|line| line.starts_with(&format!("{branch} [")))
        .unwrap_or_else(|| panic!("no counted heading for {branch}:\n{text}"));
    let line = lines[at + 1..]
        .iter()
        .find_map(|line| line.trim_start().strip_prefix("land it:"))
        .unwrap_or_else(|| panic!("no landing command for {branch}:\n{text}"));
    shell_words(line.trim())
}

/// Every printed landing command runs this host's drafter or declines it out loud:
/// none is a bare onevcs `publish-branch`/`recover`, and none is a onepipeline
/// publication verb without `--pr-author-graph` or `--no-draft`.
fn assert_every_landing_drafts_or_declines(text: &str) {
    for line in text.lines() {
        let Some(command) = line.trim_start().strip_prefix("land it:") else {
            continue;
        };
        let words = shell_words(command.trim());
        assert!(
            !(words[0] == "onevcs" && ["publish-branch", "recover"].contains(&words[1].as_str())),
            "a bare onevcs landing: {line}"
        );
        if words[0] == "onepipeline" {
            assert!(
                words
                    .iter()
                    .any(|w| w == "--pr-author-graph" || w == "--no-draft"),
                "a publication verb with neither flag: {line}"
            );
        }
    }
}

/// A printed landing command, run exactly as printed from another directory, opens
/// the change request with the drafter's body — through `unpublished
/// --pr-author-graph` and through `stop-guard --unpublished-pr-author-graph`. Without a
/// graph it declines the draft and the listing says so.
#[test]
fn a_printed_landing_command_runs_this_hosts_drafter() {
    let world = World::new("unpub-drafted");
    let repository = world.repository("change-open", &[]);
    // The library commits the marker in this process, so this world's git config
    // carries the identity the binary's own commands get from their environment.
    let config = std::fs::read_to_string(world.gitconfig()).expect("the world's git config");
    std::fs::write(
        world.gitconfig(),
        format!("{config}[user]\n\tname = Unpublished\n\temail = unpublished@example.invalid\n"),
    )
    .expect("an identity");
    // A step that did not finish: preserved with its incomplete-step marker, which
    // onevcs lands with `recover` rather than `publish-branch`.
    world.on_onevcs(|| {
        let vcs = onevcs::Providers::real().vcs;
        let session = vcs
            .open_session(onevcs::SessionRequest {
                placement: Default::default(),
                resume_bundle: None,
                repo: repository.checkout.to_string_lossy().into_owned(),
                branch: Some("work/third".to_owned()),
                branch_name: None,
                branch_prefix: None,
                base: None,
                execution_checkout: None,
                pool: None,
                overflow: None,
                labels: [("launcher".to_owned(), MANAGER.to_owned())]
                    .into_iter()
                    .collect(),
                refuse_conflicts: false,
                caller_merges_base: false,
                worktree_of: None,
            })
            .expect("a session opens");
        commit(&world, &session.worktree, "t.txt", "t\n", "feat: third");
        // Work the step had not committed when it stopped: what the marker goes on.
        std::fs::write(session.worktree.join("t-more.txt"), "unfinished\n")
            .expect("unfinished work");
        vcs.preserve(&session, onevcs::Provenance::IncompleteStep)
            .expect("the incomplete step is preserved");
        vcs.close_session(&session.token)
            .expect("the session closes");
    });
    worked(&world, "work/first", MANAGER, "f.txt", "f\n", "feat: first");
    worked(
        &world,
        "work/second",
        MANAGER,
        "s.txt",
        "s\n",
        "feat: second",
    );
    world.script(
        "pr-author.body",
        "## What\nDrafted for the unpublished branch.\n",
    );
    let graph = PathBuf::from(world.pr_author_graph());
    let graphs = graph.parent().expect("the graph's directory").to_path_buf();
    let elsewhere = world.root.join("elsewhere");
    std::fs::create_dir_all(&elsewhere).expect("another directory");

    // Without a graph: `--no-draft`, said out loud.
    let plain = world.run(&["unpublished", "--session", MANAGER]);
    plain.exited(COUNTED).out_has("no drafter is configured");
    assert!(land_line(&plain.stdout, "work/first").contains(&"--no-draft".to_owned()));
    assert_every_landing_drafts_or_declines(&plain.stdout);

    // A graph that is not a readable file is refused before anything is read.
    world
        .run(&[
            "unpublished",
            "--session",
            MANAGER,
            "--pr-author-graph",
            "no-such.yaml",
        ])
        .exited(REFUSED)
        .err_has("not a readable file");

    // Named relatively from the graph's own directory, printed absolute.
    let listing = world.run_from(
        &graphs,
        &[
            "unpublished",
            "--session",
            MANAGER,
            "--pr-author-graph",
            "pr-author.yaml",
        ],
    );
    listing.exited(COUNTED);
    assert_every_landing_drafts_or_declines(&listing.stdout);
    let printed = land_line(&listing.stdout, "work/first");
    assert_eq!(
        &printed[..2],
        ["onepipeline", "publish-branch"],
        "{printed:?}"
    );
    assert_eq!(
        printed[printed.len() - 2..],
        ["--pr-author-graph".to_owned(), graph.display().to_string()]
    );
    let ran = world.run_from(
        &elsewhere,
        &printed[1..].iter().map(String::as_str).collect::<Vec<_>>(),
    );
    ran.exited(0);

    // And through the guard.
    let guard = guard_world(&world);
    let graph_flag = graph.display().to_string();
    let reason = blocked(
        &stop(
            &guard,
            &[
                "--unpublished",
                "--unpublished-pr-author-graph",
                &graph_flag,
            ],
            MANAGER,
            false,
        )
        .exited(0)
        .clone_run(),
    )
    .expect("the second branch is still owed");
    assert_every_landing_drafts_or_declines(&reason);
    let printed = land_line(&reason, "work/second");
    assert!(
        printed.contains(&"--pr-author-graph".to_owned()),
        "{printed:?}"
    );
    world
        .run_from(
            &elsewhere,
            &printed[1..].iter().map(String::as_str).collect::<Vec<_>>(),
        )
        .exited(0);

    // The incomplete step's printed command is `repo-recover`, run as printed.
    let listing = world.run_from(
        &graphs,
        &[
            "unpublished",
            "--session",
            MANAGER,
            "--pr-author-graph",
            "pr-author.yaml",
        ],
    );
    assert_every_landing_drafts_or_declines(&listing.stdout);
    let printed = land_line(&listing.stdout, "work/third");
    assert_eq!(
        &printed[..2],
        ["onepipeline", "repo-recover"],
        "{printed:?}"
    );
    assert!(
        printed.contains(&"--pr-author-graph".to_owned()),
        "{printed:?}"
    );
    world
        .run_from(
            &elsewhere,
            &printed[1..].iter().map(String::as_str).collect::<Vec<_>>(),
        )
        .exited(0);

    let opened = world.changes_opened();
    assert_eq!(opened.len(), 3, "{opened:#?}");
    for change in &opened {
        assert_eq!(
            change["body"], "## What\nDrafted for the unpublished branch.",
            "{change:#}"
        );
    }
}

/// The synopsis entry 120, the contract's discard amendment and `docs/stop-guard.md` state is
/// the verb's own.
#[test]
fn the_documented_synopsis_is_the_verbs_own() {
    let world = World::new("unpub-synopsis");
    let help = world.run(&["unpublished", "--help"]);
    help.exited(0);
    let page =
        std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("docs/stop-guard.md"))
            .expect("the page");
    let stated: String = page
        .lines()
        .filter(|line| line.starts_with("onepipeline unpublished "))
        .collect::<Vec<_>>()
        .join(" ");
    assert_eq!(
        crate::stop_guard::flags_of(&stated),
        crate::stop_guard::flags_of(&help.stdout),
        "{stated}\n{}",
        help.stdout
    );
    let register = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("docs/contract-divergences.md"),
    )
    .expect("the register");
    let entry = register.split("\n## 120.").nth(1).expect("entry 120");
    let proposed: String = entry
        .split("**Proposal")
        .nth(1)
        .and_then(|rest| rest.split("and amend entry 85").next())
        .expect("the proposal")
        .to_owned();
    // Entry 120 proposed the listing and its acknowledgement; the discard form is the
    // contract's own, so its synopsis is read from the last amendment that states it whole.
    let contract =
        std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("docs/contract.md"))
            .expect("the contract");
    let discard = contract
        .split("**A discard takes only the runs carrying a label.**")
        .nth(1)
        .and_then(|rest| rest.split("`onepipeline unpublished --project").nth(1))
        .and_then(|rest| rest.split('`').next())
        .map(|synopsis| format!("--project{synopsis}"))
        .expect("the discard amendment's synopsis");
    let mut documented = crate::stop_guard::flags_of(&proposed);
    documented.extend(crate::stop_guard::flags_of(&discard));
    assert_eq!(
        documented,
        crate::stop_guard::flags_of(&help.stdout),
        "{proposed}\n{discard}"
    );
}

/// The guard's warning, under Claude Code's rendering, or a failure naming what it
/// said instead.
fn warned(run: &Run) -> String {
    let decision: Value = serde_json::from_str(run.stdout.trim())
        .unwrap_or_else(|_| panic!("no decision object: {:?}", run.stdout));
    assert!(decision.get("decision").is_none(), "{decision}");
    decision["systemMessage"]
        .as_str()
        .unwrap_or_else(|| panic!("no warning: {decision}"))
        .to_owned()
}

/// The unpublished decision's memory follows the guard's rule for its own: a block
/// it cannot record, a memory it cannot read on a continuation and one it cannot
/// remove are each one warning naming what it would have refused on — never a
/// block it could not bound, and never silence.
#[test]
fn a_memory_the_guard_cannot_keep_warns_and_never_blocks_unbounded() {
    let (world, _repository) = host("unpub-memory");
    worked(&world, "work/owed", MANAGER, "o.txt", "o\n", "feat: o");
    let digest = hex(&Sha256::digest(MANAGER.as_bytes()));

    // The memory's directory is a file: nothing can be recorded under it.
    let blocked_state = world.root.join("state-file");
    std::fs::create_dir_all(blocked_state.join("onepipeline")).expect("a state root");
    std::fs::write(blocked_state.join("onepipeline/stop-guard"), "a file").expect("a file");
    let guard =
        guard_world(&world).with_env("XDG_STATE_HOME", &blocked_state.display().to_string());
    let said = warned(
        &stop(&guard, &["--unpublished"], MANAGER, false)
            .exited(0)
            .clone_run(),
    );
    assert!(
        said.contains("owes a preserved branch and this stop was not refused")
            && said.contains("could not record what it would block on")
            && said.contains("work/owed"),
        "{said}"
    );

    // The memory is a directory: a continuation cannot read what was last blocked on.
    let state = world.root.join("state-dir");
    let memory = state
        .join("onepipeline/stop-guard")
        .join(format!("{digest}.unpublished"));
    std::fs::create_dir_all(memory.join("in-the-way")).expect("a directory in the way");
    let guard = guard_world(&world).with_env("XDG_STATE_HOME", &state.display().to_string());
    let said = warned(
        &stop(&guard, &["--unpublished"], MANAGER, true)
            .exited(0)
            .clone_run(),
    );
    assert!(
        said.contains("could not read what it last blocked on") && said.contains("work/owed"),
        "{said}"
    );

    // Nothing owed, and that same memory cannot be removed: a warning that says so.
    acknowledge(&world, "work/owed", "kept").exited(NOTHING_COUNTED);
    let acknowledged = acknowledgement_file(&world, MANAGER)
        .parent()
        .expect("the acknowledgements directory")
        .display()
        .to_string();
    let said = warned(
        &stop(
            &guard,
            &[
                "--unpublished",
                "--unpublished-acknowledgements",
                &acknowledged,
            ],
            MANAGER,
            false,
        )
        .exited(0)
        .clone_run(),
    );
    assert!(
        said.contains("owes no preserved branch, but the guard could not remove"),
        "{said}"
    );
}

/// A run root that is gone and a directory under one that cannot be read are each
/// said, and the reading of the first is `null` rather than a measured zero.
#[cfg(unix)]
#[test]
fn disk_says_what_it_could_not_measure() {
    let (world, _repository) = host("unpub-disk-faults");
    let (gone, _) = worked(&world, "work/gone", MANAGER, "g.txt", "g\n", "feat: gone");
    let (_, worktree) = open(&world, "work/locked", MANAGER);
    commit(&world, &worktree, "l.txt", "l\n", "feat: locked");
    // A worktree replaced by a link to a tree outside its run root, which holds
    // build output of its own: none of it is measured.
    let (_, swapped) = open(&world, "work/swapped", MANAGER);
    commit(&world, &swapped, "w.txt", "w\n", "feat: swapped");
    let outside = world.root.join("outside-worktree");
    std::fs::create_dir_all(outside.join("target")).expect("outside build output");
    std::fs::write(outside.join("target/big"), vec![3_u8; 1_000_000]).expect("a build");
    std::fs::remove_dir_all(&swapped).expect("the worktree is moved away");
    std::os::unix::fs::symlink(&outside, &swapped).expect("a link in its place");
    let (_, document) = listed(&world, &["--session", MANAGER, "--disk"]);
    let removed = PathBuf::from(
        row(&document, "work/gone")["disk"]["run_root"]
            .as_str()
            .expect("a run root"),
    );
    assert!(removed.ends_with(&gone), "{removed:?}");
    std::fs::remove_dir_all(&removed).expect("the run root is removed");
    let locked = worktree.join("private");
    std::fs::create_dir_all(&locked).expect("a directory");
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).expect("locked");

    let (run, document) = listed(&world, &["--session", MANAGER, "--disk"]);
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).expect("unlocked");
    run.exited(COUNTED);
    let disk = &row(&document, "work/gone")["disk"];
    assert_eq!(disk["run_root"], removed.display().to_string());
    assert_eq!(disk["run_root_bytes"], Value::Null, "{disk}");
    let said = document["unresolved"].to_string();
    assert!(
        said.contains("is not a directory, so its disk was not measured"),
        "{said}"
    );
    assert!(
        said.contains("could not be read while measuring disk"),
        "{said}"
    );
    assert!(row(&document, "work/locked")["disk"]["run_root_bytes"].is_u64());
    let linked = &row(&document, "work/swapped")["disk"];
    assert_eq!(linked["build_output"], json!({}), "{linked}");
    assert!(
        linked["run_root_bytes"].as_u64().expect("a reading") < 1_000_000,
        "the reading followed the worktree link: {linked}"
    );
    assert!(
        said.contains("is a symbolic link, so its build output was not measured"),
        "{said}"
    );
}

/// An existing acknowledgement file this build cannot read whole, and a directory
/// nothing can be written in, are refused with nothing written.
#[test]
fn acknowledge_refuses_a_file_it_cannot_read_whole_or_a_directory_it_cannot_write() {
    let (world, _repository) = host("unpub-ack-faults");
    worked(&world, "work/a", MANAGER, "a.txt", "a\n", "feat: a");
    let file = acknowledgement_file(&world, MANAGER);
    std::fs::create_dir_all(file.parent().expect("parent")).expect("dir");
    for (written, said) in [
        ("not json".to_owned(), "repair or remove it"),
        (
            json!({"version": 1}).to_string(),
            "carries no `acknowledged` array",
        ),
        (
            json!({"version": 1, "acknowledged": {}}).to_string(),
            "carries no `acknowledged` array",
        ),
        (
            json!({"version": 1, "acknowledged": [], "extra": 1}).to_string(),
            "a field the format does not name",
        ),
        (
            json!({"version": 1, "acknowledged": [{"branch": "work/a"}]}).to_string(),
            "an entry cannot be read",
        ),
        (
            json!({"version": 1, "acknowledged": [{"branch": "work/a", "identity": "x",
                "tip": "not-a-tip", "reason": "ok", "at": "2026-09-30T08:15:00Z"}]})
            .to_string(),
            "is not an acknowledgement",
        ),
    ] {
        std::fs::write(&file, &written).expect("written");
        acknowledge(&world, "work/a", "kept")
            .exited(REFUSED)
            .err_has(said);
        assert_eq!(std::fs::read_to_string(&file).expect("unchanged"), written);
    }

    // A directory that is there and refuses every write: nothing is read from it, and
    // nothing can be put in it.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let read_only = world.root.join("read-only");
        std::fs::create_dir_all(&read_only).expect("a directory");
        std::fs::set_permissions(&read_only, std::fs::Permissions::from_mode(0o555))
            .expect("read-only");
        let refused = world.run(&[
            "unpublished",
            "--acknowledge",
            "work/a",
            "--reason",
            "kept",
            "--session",
            MANAGER,
            "--acknowledgements",
            &read_only.display().to_string(),
        ]);
        std::fs::set_permissions(&read_only, std::fs::Permissions::from_mode(0o755))
            .expect("writable again");
        refused.exited(REFUSED).err_has("could not be written");
        assert_eq!(
            std::fs::read_dir(&read_only)
                .expect("the directory")
                .count(),
            0,
            "a partial file was left behind"
        );
    }
}

/// A guard asked to name a drafting graph that is not a readable file blocks naming
/// why, exit 0, as an unanswered decision does; and one with no state root to read
/// acknowledgements or keep its memory under says so rather than passing silently.
#[test]
fn a_guard_that_cannot_configure_its_decision_says_why() {
    let (world, _repository) = host("unpub-guard-config");
    worked(&world, "work/owed", MANAGER, "o.txt", "o\n", "feat: o");
    let guard = guard_world(&world);
    let missing = world.root.join("no-such-graph.yaml").display().to_string();
    let reason = blocked(
        &stop(
            &guard,
            &["--unpublished", "--unpublished-pr-author-graph", &missing],
            MANAGER,
            false,
        )
        .exited(0)
        .clone_run(),
    )
    .expect("an unusable graph blocks");
    assert!(
        reason.contains("could not be answered") && reason.contains("not a readable file"),
        "{reason}"
    );

    // No absolute state root at all: nothing to read acknowledgements under, and
    // nowhere to keep a memory. The decision is unanswered, so it blocks naming why —
    // on the first stop and on its continuation alike, because no memory says the
    // reason is unchanged.
    let rootless = guard_world(&world)
        .with_env("XDG_STATE_HOME", "relative/state")
        .with_env("HOME", "relative-home")
        .with_env("USERPROFILE", "relative-home");
    for continuation in [false, true] {
        let reason = blocked(
            &stop(&rootless, &["--unpublished"], MANAGER, continuation)
                .exited(0)
                .clone_run(),
        )
        .unwrap_or_else(|| panic!("no state root blocks (continuation {continuation})"));
        assert!(
            reason.contains("could not be answered")
                && reason
                    .contains("neither XDG_STATE_HOME nor a home directory names a state root"),
            "{reason}"
        );
    }
}

/// An unanswered decision blocks however the guard's memory fares: a block it
/// cannot record, and a continuation whose memory it cannot read, still refuse the
/// stop naming why — while a continuation over an unchanged unanswered reason it
/// did read stands aside.
#[test]
fn an_unanswered_decision_blocks_even_when_its_memory_cannot_be_kept() {
    let (world, _repository) = host("unpub-unanswered-memory");
    worked(&world, "work/owed", MANAGER, "o.txt", "o\n", "feat: o");
    std::fs::write(world.onevcs_home().join("registry.json"), "not json").expect("unreadable");
    let digest = hex(&Sha256::digest(MANAGER.as_bytes()));

    // The memory's directory is a file: nothing can be recorded under it.
    let blocked_state = world.root.join("state-file");
    std::fs::create_dir_all(blocked_state.join("onepipeline")).expect("a state root");
    std::fs::write(blocked_state.join("onepipeline/stop-guard"), "a file").expect("a file");
    let guard =
        guard_world(&world).with_env("XDG_STATE_HOME", &blocked_state.display().to_string());
    let reason = blocked(
        &stop(&guard, &["--unpublished"], MANAGER, false)
            .exited(0)
            .clone_run(),
    )
    .expect("an unanswered decision blocks though its block cannot be recorded");
    assert!(
        reason.contains("is unanswered") && reason.contains("could not record"),
        "{reason}"
    );

    // The memory is a directory: a continuation cannot read what was last blocked on.
    let state = world.root.join("state-dir");
    let memory = state
        .join("onepipeline/stop-guard")
        .join(format!("{digest}.unpublished"));
    std::fs::create_dir_all(memory.join("in-the-way")).expect("a directory in the way");
    let guard = guard_world(&world).with_env("XDG_STATE_HOME", &state.display().to_string());
    let reason = blocked(
        &stop(&guard, &["--unpublished"], MANAGER, true)
            .exited(0)
            .clone_run(),
    )
    .expect("an unanswered continuation blocks though its memory cannot be read");
    assert!(
        reason.contains("is unanswered")
            && reason.contains("could not read what it last blocked on"),
        "{reason}"
    );

    // With a memory it can keep, the unchanged unanswered reason it read stands aside.
    let kept = world.root.join("state-kept");
    let guard = guard_world(&world).with_env("XDG_STATE_HOME", &kept.display().to_string());
    assert!(blocked(
        &stop(&guard, &["--unpublished"], MANAGER, false)
            .exited(0)
            .clone_run()
    )
    .is_some());
    let continued = stop(&guard, &["--unpublished"], MANAGER, true)
        .exited(0)
        .clone_run();
    assert_eq!(
        continued.stdout, "",
        "an unchanged unanswered reason it read stands aside"
    );
}

/// The acknowledging command a listing prints, run exactly as printed with its
/// reason filled in, records where that listing reads — a custom directory
/// included — and the next listing stops counting the branch.
#[test]
fn a_printed_acknowledging_command_records_where_its_listing_reads() {
    let (world, _repository) = host("unpub-ack-printed");
    worked(&world, "work/left", MANAGER, "l.txt", "l\n", "feat: left");
    // A directory a shell would split or end a quote at, unless the printed command
    // quotes it.
    let custom = world.root.join("custom acknowledgements (it's here)");
    let custom_flag = custom.display().to_string();
    let listing = world.run(&[
        "unpublished",
        "--session",
        MANAGER,
        "--acknowledgements",
        &custom_flag,
    ]);
    listing.exited(COUNTED);
    let line = listing
        .stdout
        .lines()
        .find_map(|line| line.trim_start().strip_prefix("or acknowledge:"))
        .expect("an acknowledging command");
    let filled = line
        .trim()
        .replace("\"<why it is deliberately left>\"", "'left on purpose'");
    let words = shell_words(&filled);
    assert_eq!(&words[..3], ["onepipeline", "unpublished", "--acknowledge"]);
    assert!(words.contains(&custom_flag), "{filled}");
    // Run by a real shell, exactly as a person pastes it: `onepipeline` on its PATH
    // is the build under test, and the world's environment is the command's.
    let bin = world.root.join("bin");
    std::fs::create_dir_all(&bin).expect("a bin directory");
    #[cfg(unix)]
    std::os::unix::fs::symlink(crate::harness::binary(), bin.join("onepipeline"))
        .expect("the binary on PATH");
    let inner = world.cmd(&[]);
    let mut shell = onepipeline_testfakes::profile::process::Command::new("sh");
    shell.arg("-c").arg(&filled);
    for (key, value) in inner.get_envs() {
        match value {
            Some(value) => shell.env(key, value),
            None => shell.env_remove(key),
        };
    }
    let path = inner
        .get_envs()
        .find(|(key, _)| *key == "PATH")
        .and_then(|(_, value)| value)
        .map(std::ffi::OsStr::to_owned)
        .unwrap_or_default();
    let mut joined = std::ffi::OsString::from(&bin);
    joined.push(":");
    joined.push(path);
    let ran = shell.env("PATH", joined).output().expect("sh runs");
    assert_eq!(
        ran.status.code(),
        Some(NOTHING_COUNTED),
        "{}",
        String::from_utf8_lossy(&ran.stderr)
    );
    let (run, after) = listed(
        &world,
        &["--session", MANAGER, "--acknowledgements", &custom_flag],
    );
    run.exited(NOTHING_COUNTED);
    assert_eq!(
        row(&after, "work/left")["acknowledgement"]["reason"],
        "left on purpose"
    );
    // The default directory was never written: there the branch still counts.
    let (run, default) = listed(&world, &["--session", MANAGER]);
    run.exited(COUNTED);
    assert_eq!(row(&default, "work/left")["counted"], true);
}

/// Every combination the verbs' flags do not mean together is refused as a usage
/// error naming the flag, before anything is read or written.
#[test]
fn flags_that_mean_nothing_together_are_refused() {
    let world = World::new("unpub-usage");
    let file = acknowledgement_file(&world, MANAGER);
    for (args, named) in [
        (
            vec!["stop-guard", "--unpublished-acknowledgements", "/d"],
            "--unpublished",
        ),
        (
            vec!["stop-guard", "--unpublished-pr-author-graph", "/g"],
            "--unpublished",
        ),
        (vec!["unpublished", "--session", "m", "--host"], "--host"),
        (
            vec!["unpublished", "--session", "m", "--token", "s-1"],
            "--token",
        ),
        (vec!["unpublished", "--host", "--token", "s-1"], "--token"),
        (
            vec![
                "unpublished",
                "--host",
                "--acknowledge",
                "b",
                "--reason",
                "r",
            ],
            "--acknowledge",
        ),
        (
            vec![
                "unpublished",
                "--token",
                "s-1",
                "--acknowledge",
                "b",
                "--reason",
                "r",
            ],
            "--acknowledge",
        ),
        (
            vec![
                "unpublished",
                "--format",
                "json",
                "--acknowledge",
                "b",
                "--reason",
                "r",
            ],
            "--format",
        ),
        (
            vec![
                "unpublished",
                "--disk",
                "--acknowledge",
                "b",
                "--reason",
                "r",
            ],
            "--disk",
        ),
        (
            vec!["unpublished", "--acknowledge", "b", "--session", MANAGER],
            "--reason",
        ),
        (vec!["unpublished", "--reason", "r"], "--acknowledge"),
        (vec!["unpublished", "--repo", "service"], "--acknowledge"),
        // A project's branches are discarded, or said to be, and listed no other way.
        (vec!["unpublished", "--project", "plans:board"], "--discard"),
        (vec!["unpublished", "--discard"], "--project"),
        (vec!["unpublished", "--dry-run"], "--discard"),
        (vec!["unpublished", "--label", "kind=spikes"], "--discard"),
        (
            vec![
                "unpublished",
                "--project",
                "plans:board",
                "--label",
                "kind=spikes",
            ],
            "--discard",
        ),
        (
            vec![
                "unpublished",
                "--project",
                "plans:board",
                "--discard",
                "--host",
            ],
            "--host",
        ),
        (
            vec![
                "unpublished",
                "--project",
                "plans:board",
                "--discard",
                "--session",
                MANAGER,
            ],
            "--session",
        ),
        (
            vec![
                "unpublished",
                "--project",
                "plans:board",
                "--discard",
                "--format",
                "json",
            ],
            "--format",
        ),
    ] {
        let refused = world.run(&args);
        refused.exited(crate::harness::USAGE_ERROR).err_has(named);
        assert_eq!(refused.stdout, "", "{args:?}");
        assert!(!file.exists(), "{args:?} wrote an acknowledgement");
    }
}

/// A lifecycle node that keeps its branch on the origin rather than landing it.
fn kept_node(id: &str) -> Value {
    let mut node = crate::harness::lifecycle(id, &[]);
    node["publish"] = json!("preserve");
    node
}

/// The branch each of `run`'s sessions preserved, as the host listing names it.
fn preserved_by(document: &Value, run: &str) -> Vec<String> {
    let mut named: Vec<String> = document["rows"]
        .as_array()
        .expect("rows")
        .iter()
        .filter(|row| row["run"] == run)
        .map(|row| row["branch"].as_str().expect("a branch").to_owned())
        .collect();
    named.sort();
    named
}

/// `unpublished --project <ID> --discard` takes exactly the preserved branches of the runs
/// whose recorded group is that project: two runs of one project and one of another each
/// preserve a branch, and one of the first project's is checked out in the registered checkout,
/// which `onevcs reclaim --discard` refuses. The dry run names both of the first project's
/// branches with what would become of each, discards nothing and exits as the real run would;
/// the real run discards the one, keeps the refused one naming onevcs's refusal and the
/// command that discards it, exits non-zero, and leaves the other project's branch. Once only
/// branches onevcs discards remain it discards each and exits 0, and then — its runs naming no
/// branch, as a project with no runs names none — it lists nothing and exits 0, with and
/// without `--dry-run`.
#[test]
fn a_projects_preserved_branches_are_discarded_or_kept_with_onevcs_refusal() {
    let (world, repository) = host("unpub-discard");
    for id in ["first", "other"] {
        world.script(&format!("{id}.work-anew"), &format!("{id}'s change"));
    }
    let first = world.plan(
        "discard-first",
        &crate::harness::plan_of("discard-first", vec![kept_node("first")]),
    );
    let other = world.plan(
        "discard-other",
        &crate::harness::plan_of("discard-other", vec![kept_node("other")]),
    );
    for (project, extra) in [(&first, None), (&first, Some("--fresh")), (&other, None)] {
        let mut args = vec!["start", project.as_str(), "--attach"];
        args.extend(extra);
        world.run_from(&world.project, &args).exited(0);
    }
    // A branch a session of a run this runs root holds no record of preserved — another root's,
    // or none at all — is never listed for any project here.
    worked(&world, "work/stray", MANAGER, "s.txt", "s\n", "feat: s");
    let (_, listing) = listed(&world, &["--host"]);
    let (one, two, theirs) = (
        preserved_by(&listing, "discard-first"),
        preserved_by(&listing, "discard-first-2"),
        preserved_by(&listing, "discard-other"),
    );
    assert_eq!(
        (one.len(), two.len(), theirs.len()),
        (1, 1, 1),
        "{listing:#}"
    );
    let (refused, discardable) = (one[0].clone(), two[0].clone());
    let identity = row(&listing, &refused)["identity"]
        .as_str()
        .expect("an identity")
        .to_owned();

    // The refused one is checked out in the registered checkout.
    git(
        &world,
        &repository.checkout,
        &["fetch", "-q", "origin", &format!("{refused}:{refused}")],
    );
    git(&world, &repository.checkout, &["checkout", "-q", &refused]);

    let dry = world.run(&["unpublished", "--project", &first, "--discard", "--dry-run"]);
    dry.exited(COUNTED)
        .out_has(&format!(
            "would discard {discardable} [{identity}] (run discard-first-2)"
        ))
        .out_has(&format!(
            "would keep {refused} [{identity}] (run discard-first): `onevcs reclaim --discard` \
             refuses it as keep / checked-out"
        ))
        .out_has(&format!(
            "onevcs reclaim {refused} --repo {identity} --discard"
        ))
        .out_lacks(&theirs[0])
        .out_lacks("work/stray");
    assert_eq!(dry.stdout.lines().count(), 2, "{}", dry.stdout);
    let (_, unchanged) = listed(&world, &["--host"]);
    assert_eq!(
        branches(&unchanged).len(),
        4,
        "a dry run discarded something"
    );

    let real = world.run(&["unpublished", "--project", &first, "--discard"]);
    real.exited(COUNTED)
        .out_has(&format!(
            "discarded {discardable} [{identity}] (run discard-first-2)"
        ))
        .out_has(&format!(
            "kept {refused} [{identity}] (run discard-first): `onevcs reclaim --discard` refuses \
             it as keep / checked-out"
        ))
        .out_lacks(&theirs[0])
        .out_lacks("work/stray");
    assert_eq!(real.stdout.lines().count(), 2, "{}", real.stdout);
    let (_, after) = listed(&world, &["--host"]);
    let mut left = branches(&after);
    left.sort();
    let mut expected = vec![refused.clone(), theirs[0].clone(), "work/stray".to_owned()];
    expected.sort();
    assert_eq!(left, expected, "{after:#}");
    let on_origin = git(&world, &repository.origin, &["branch", "--list"]);
    assert!(!on_origin.contains(&discardable), "{on_origin}");

    // A project no run belongs to lists nothing, with and without a dry run.
    for extra in [None, Some("--dry-run")] {
        let mut args = vec![
            "unpublished".to_owned(),
            "--project".to_owned(),
            format!("{}:no-such-board", crate::harness::STORE_SOURCE),
            "--discard".to_owned(),
        ];
        args.extend(extra.map(str::to_owned));
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        let none = world.run(&args);
        none.exited(NOTHING_COUNTED);
        assert!(none.stdout.is_empty(), "{extra:?}: {}", none.stdout);
    }

    // A run's recorded group is its effective one: relabelled into the first project, the other
    // project's run is that project's, and its branch is listed for it.
    world
        .run(&["label", "discard-other", "--group", &first])
        .exited(0);
    world
        .run(&["unpublished", "--project", &first, "--discard", "--dry-run"])
        .exited(COUNTED)
        .out_has(&format!(
            "would discard {} [{identity}] (run discard-other)",
            theirs[0]
        ))
        .out_has(&format!(
            "would keep {refused} [{identity}] (run discard-first)"
        ));

    // A run whose record cannot be read is said, never guessed: nothing is listed, and what was
    // not read makes the answer unanswered rather than nothing.
    // llmlint: ignore-block[tests_mirror_real_usage] a run record a host left half-written is a
    // fault on disk no verb produces; it is arranged on the record itself, and the discard that
    // reads it is the compiled CLI's own.
    let record = world.run_file("discard-other", "launch.json");
    let intact = std::fs::read(&record).expect("the record is read");
    std::fs::write(&record, "not json").expect("the record is spoiled");
    // llmlint: ignore-end[tests_mirror_real_usage]
    let unread = world.run(&[
        "unpublished",
        "--project",
        &format!("{}:no-such-board", crate::harness::STORE_SOURCE),
        "--discard",
    ]);
    unread
        .exited(UNANSWERED)
        .err_has("the record of run 'discard-other' could not be read");
    assert!(unread.stdout.is_empty(), "{}", unread.stdout);
    // llmlint: ignore-block[tests_mirror_real_usage] the fault arranged above, taken back off the
    // record it was arranged on, so the discards below read the run as a host left it.
    std::fs::write(&record, intact).expect("the record is restored");
    // llmlint: ignore-end[tests_mirror_real_usage]

    // Once the refused branch is checked out no longer, every branch the project's runs name is
    // one onevcs discards: the dry run says so and exits 0, the real run discards each with one
    // line and exits 0, and run again — its runs naming no branch now — it lists nothing and
    // exits 0, with and without a dry run.
    git(&world, &repository.checkout, &["checkout", "-q", "-"]);
    let dischargeable = [
        format!("{refused} [{identity}] (run discard-first)"),
        format!("{} [{identity}] (run discard-other)", theirs[0]),
    ];
    let dry = world.run(&["unpublished", "--project", &first, "--discard", "--dry-run"]);
    dry.exited(NOTHING_COUNTED);
    for branch in &dischargeable {
        dry.out_has(&format!("would discard {branch}"));
    }
    assert_eq!(dry.stdout.lines().count(), 2, "{}", dry.stdout);
    let real = world.run(&["unpublished", "--project", &first, "--discard"]);
    real.exited(NOTHING_COUNTED);
    for branch in &dischargeable {
        real.out_has(&format!("discarded {branch}"));
    }
    assert_eq!(real.stdout.lines().count(), 2, "{}", real.stdout);
    let (_, emptied) = listed(&world, &["--host"]);
    assert_eq!(branches(&emptied), ["work/stray"], "{emptied:#}");
    for extra in [None, Some("--dry-run")] {
        let mut args = vec!["unpublished", "--project", first.as_str(), "--discard"];
        args.extend(extra);
        let again = world.run(&args);
        again.exited(NOTHING_COUNTED);
        assert!(again.stdout.is_empty(), "{extra:?}: {}", again.stdout);
    }
}

// llmlint: ignore-block[expensive_tests_stay_behind_their_own_edge] this journey drives the
// discard of the one before it over the same host, listing and run helpers of this module, and
// reads nothing that suite does not; a project of its own would rebuild the same binary behind
// the same inputs to run one more case of one verb.
/// A discard naming labels takes only the project's runs carrying every pair, as `label` last
/// left them. Two runs of one project, `kind=spikes` and `kind=main`, and a `kind=spikes` run of
/// another each preserve a branch: `--label kind=spikes` takes the first alone, and a bad pair,
/// a repeated key or an unreadable record takes none. Relabelled, a run is taken by what it
/// carries now.
#[test]
fn a_discard_naming_labels_takes_only_the_projects_runs_carrying_every_one() {
    let (world, repository) = host("unpub-discard-label");
    for id in ["ours", "theirs"] {
        world.script(&format!("{id}.work-anew"), &format!("{id}'s change"));
    }
    let board = world.plan(
        "label-board",
        &crate::harness::plan_of("label-board", vec![kept_node("ours")]),
    );
    let elsewhere = world.plan(
        "label-elsewhere",
        &crate::harness::plan_of("label-elsewhere", vec![kept_node("theirs")]),
    );
    for (project, labels) in [
        (&board, &["kind=spikes", "topic=cleanup"][..]),
        (&board, &["kind=main"][..]),
        (&elsewhere, &["kind=spikes"][..]),
    ] {
        let mut args = vec!["start", project.as_str(), "--attach", "--fresh"];
        for label in labels {
            args.extend(["--label", label]);
        }
        world.run_from(&world.project, &args).exited(0);
    }
    let (_, listing) = listed(&world, &["--host"]);
    let [spike, main, foreign] = ["label-board", "label-board-2", "label-elsewhere"].map(|run| {
        let preserved = preserved_by(&listing, run);
        assert_eq!(preserved.len(), 1, "{run}: {listing:#}");
        let identity = row(&listing, &preserved[0])["identity"]
            .as_str()
            .expect("an identity");
        (
            preserved[0].clone(),
            format!("{} [{identity}] (run {run})", preserved[0]),
        )
    });
    let on_origin = |expected: &[&(String, String)]| {
        let held = git(&world, &repository.origin, &["branch", "--list"]);
        let held: Vec<&str> = held.split_whitespace().collect();
        for branch in [&spike, &main, &foreign] {
            assert_eq!(
                held.contains(&branch.0.as_str()),
                expected.contains(&branch),
                "{}: {held:?}",
                branch.0
            );
        }
    };
    let discard = |extra: &[&str]| {
        let mut args = vec!["unpublished", "--project", board.as_str(), "--discard"];
        args.extend(extra);
        world.run(&args)
    };
    let would_discard = |extra: &[&str], expected: &[&(String, String)]| {
        let mut args = vec!["--dry-run"];
        args.extend(extra);
        let dry = discard(&args);
        dry.exited(NOTHING_COUNTED);
        let mut lines: Vec<&str> = dry.stdout.lines().collect();
        lines.sort_unstable();
        let mut wanted: Vec<String> = expected
            .iter()
            .map(|branch| format!("would discard {}", branch.1))
            .collect();
        wanted.sort();
        assert_eq!(lines, wanted, "{extra:?}");
    };
    let spikes = ["--label", "kind=spikes"];

    for (pairs, why) in [
        (&["--label", "kind"][..], "expected KEY=VALUE"),
        (&["--label", "Kind=spikes"][..], "invalid label key 'Kind'"),
        (&["--label", "kind="][..], "invalid label 'kind'"),
        (
            &["--label", "kind=spikes", "--label", "kind=main"][..],
            "duplicate label key 'kind'",
        ),
    ] {
        let refused = discard(pairs);
        refused.exited(crate::harness::USAGE_ERROR).err_has(why);
        assert_eq!(refused.stdout, "", "{pairs:?}");
    }

    // llmlint: ignore-block[tests_mirror_real_usage] a run record a host left half-written is a
    // fault on disk no verb produces; it is arranged on the record itself, and the discard that
    // reads it is the compiled CLI's own.
    let record = world.run_file("label-board", "launch.json");
    let intact = std::fs::read(&record).expect("the record is read");
    std::fs::write(&record, "not json").expect("the record is spoiled");
    let labelled = discard(&spikes);
    let unlabelled = discard(&["--dry-run"]);
    std::fs::write(&record, intact).expect("the record is restored");
    // llmlint: ignore-end[tests_mirror_real_usage]
    labelled
        .exited(UNANSWERED)
        .err_has("the record of run 'label-board' could not be read");
    assert_eq!(labelled.stdout, "");
    assert_eq!(labelled.stderr, unlabelled.stderr);
    on_origin(&[&spike, &main, &foreign]);

    let relabel = |run: &str, overlay: &[&str]| {
        let mut args = vec!["label", run];
        args.extend(overlay);
        world.run(&args).exited(0);
    };
    relabel("label-board-2", &spikes);
    would_discard(&spikes, &[&spike, &main]);
    would_discard(
        &["--label", "kind=spikes", "--label", "topic=cleanup"],
        &[&spike],
    );
    relabel("label-board-2", &[]);
    relabel("label-board", &["--unlabel", "kind"]);
    would_discard(&spikes, &[]);
    relabel("label-board", &[]);

    would_discard(&spikes, &[&spike]);
    on_origin(&[&spike, &main, &foreign]);
    let real = discard(&spikes);
    real.exited(NOTHING_COUNTED);
    assert_eq!(real.stdout, format!("discarded {}\n", spike.1));
    on_origin(&[&main, &foreign]);

    relabel("label-elsewhere", &["--group", &board]);
    let moved = discard(&spikes);
    moved.exited(NOTHING_COUNTED);
    assert_eq!(moved.stdout, format!("discarded {}\n", foreign.1));
    on_origin(&[&main]);
}
// llmlint: ignore-end[expensive_tests_stay_behind_their_own_edge]
