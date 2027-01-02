//! The runs a release before this one drove and listed, listed by this build, and this
//! build's by that release.
//!
//! This build keeps what `goals` prints of a run in a file of its own, `aim.json`, and
//! leaves the nodes a rework replaced out of the run's `summary.json`, whose shape and
//! version stand. So a run an older release wrote has no `aim.json` and a count too many:
//! it is folded once and both are written. And a run this build wrote is one that release
//! lists from the summary it has always read, folding nothing because of this build.
//!
//! The release is the one this work's own host ran as it started, installed from npm as
//! that host installs it. Without npm, or with a registry it cannot reach, this fails; it
//! never skips.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use onepipeline_testfakes::profile::process::Command;
use serde_json::{json, Value};

use crate::harness::{agent, binary, lifecycle, plan_of, World};

/// The release this host ran when the work started.
pub(crate) const INSTALLED: &str = "0.142.0";

/// That release's `onepipeline`, installed once from npm, where a later run finds it, and refused unless it reports
/// [`INSTALLED`].
pub(crate) fn installed() -> &'static Path {
    static PROGRAM: OnceLock<PathBuf> = OnceLock::new();
    PROGRAM.get_or_init(|| {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target/release-compat")
            .join(format!("npm-{INSTALLED}"));
        std::fs::create_dir_all(&root).expect("a directory to install into");
        let package = format!("onepipeline-cli@{INSTALLED}");
        let output = Command::new("npm")
            .args(["install", "--no-audit", "--no-fund", "--prefix"])
            .arg(&root)
            .arg(&package)
            .output()
            .unwrap_or_else(|failure| {
                panic!("this journey installs {package} with npm, which did not start: {failure}")
            });
        assert!(
            output.status.success(),
            "npm could not install {package}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let program = root.join("node_modules/.bin/onepipeline");
        let reported = Command::new(&program)
            .arg("--version")
            .output()
            .expect("the release's launcher runs");
        assert_eq!(
            String::from_utf8_lossy(&reported.stdout).trim(),
            format!("onepipeline {INSTALLED}"),
            "{} is not the {INSTALLED} release",
            program.display()
        );
        program
    })
}

/// What one listing printed, and how many times it read a run's journal.
struct Listing {
    text: String,
    journals: u64,
}

fn list(world: &World, program: &Path, verb: &str) -> Listing {
    let spans = world.root.join(format!("spans-{verb}"));
    let _ = std::fs::remove_dir_all(&spans);
    std::fs::create_dir_all(&spans).expect("a directory");
    let output = world
        .cmd_on(program, &[verb])
        .env("ONEPIPELINE_PROFILE_SPANS", &spans)
        .output()
        .expect("the listing runs");
    assert!(
        output.status.success(),
        "{verb}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let record = std::fs::read_dir(&spans).expect("a record").next();
    let record = std::fs::read(record.expect("one").expect("one").path()).expect("a record");
    let record: Value = serde_json::from_slice(&record).expect("JSON");
    let threads = record["threads"].as_array().into_iter().flatten();
    let journals = threads
        .chain([&record])
        .filter_map(|thread| thread["spans"].as_array())
        .flatten()
        .filter(|span| span["name"] == "journal:read")
        .filter_map(|span| span["count"].as_u64())
        .sum();
    Listing {
        text: String::from_utf8(output.stdout).expect("text"),
        journals,
    }
}

/// Each run's tally as `runs` prints it.
fn tallies(listing: &Listing) -> BTreeMap<String, String> {
    listing
        .text
        .lines()
        .filter_map(|line| line.strip_prefix("* "))
        .map(|row| {
            let run = row.split(' ').next().expect("a run").to_owned();
            let from = row.find(" done").expect("a tally");
            let start = row[..from].rfind(' ').expect("a count") + 1;
            let end = row[start..].find("  ").expect("a word after it") + start;
            (run, row[start..end].to_owned())
        })
        .collect()
}

/// Each run's goal, tally and repositories as `goals` prints them.
fn aims(listing: &Listing) -> BTreeMap<String, Vec<String>> {
    let lines: Vec<&str> = listing.text.lines().collect();
    let starts = (0..lines.len()).filter(|at| {
        let line = lines[*at];
        !line.starts_with("==") && !line.starts_with(' ')
    });
    starts
        .map(|at| {
            let of = lines[at + 1..]
                .iter()
                .take_while(|line| line.starts_with("  "))
                .map(|line| line.trim().to_owned());
            let run = lines[at].split(' ').next().expect("a run").to_owned();
            (run, of.collect())
        })
        .collect()
}

/// Drive a run of two review drafts with `program`, rework the first, and settle a second
/// run of no repository beside it.
fn drive(world: &World, program: &Path, name: &str) {
    let on = |arguments: &[&str]| {
        let output = world.cmd_on(program, arguments).output().expect("it runs");
        assert!(
            output.status.success(),
            "{}: {}\n{}",
            arguments.join(" "),
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    };
    for node in ["a", "b"] {
        world.script(&format!("{node}.work"), &format!("{name}'s {node}\n"));
    }
    world.script("a-rework-1.work", &format!("{name}'s a, as asked\n"));
    world.script("a-rework-1.work-file", "a");
    let mut plan = plan_of(name, vec![lifecycle("a", &[]), lifecycle("b", &[])]);
    plan["concurrency"] = json!(1);
    on(&["start", &world.plan(name, &plan), "--attach"]);
    let envelope = world.root.join(format!("{name}.json"));
    let rework = json!({"version": 3, "commands": [{"op": "rework", "id": "a",
        "reason": "a reviewer asked for it on the draft", "instruction": "say what was asked",
        "comments": [{"id": "101",
            "url": "https://github.com/owner/service/pull/1#discussion_r101"}]}]});
    std::fs::write(&envelope, rework.to_string()).expect("an envelope");
    let replied = world
        .cmd_on(program, &["reply", name])
        .stdin(std::fs::File::open(&envelope).expect("an envelope"))
        .output()
        .expect("it runs");
    assert!(
        replied.status.success(),
        "{}",
        String::from_utf8_lossy(&replied.stderr)
    );
    on(&["adopt", name]);
    let plain = format!("{name}-plain");
    let project = world.plan(&plain, &plan_of(&plain, vec![agent("only", &[])]));
    on(&["start", &project, "--attach"]);
}

/// This build lists what the release before it wrote with each run's right goal,
/// repositories and counts, each journal folded for that once; that release lists what this
/// build has written and listed with the same facts, and folds none of it.
#[test]
fn each_build_lists_the_runs_the_other_wrote() {
    let world = World::new("stored-runs").with_env("ONEVCS_BRANCH_PREFIX", "me/");
    world.repository("change-open", &[]);
    std::fs::write(
        world.onevcs_home().join("rules.yml"),
        "version: 3\nrules: []\ndefault:\n  publication: change-open\n  approvals: required\n",
    )
    .expect("the rules file is written");
    world.script("gh.checks", "lint completed success required");
    let (release, own) = (installed(), binary());

    let expected = |name: &str| {
        let counts = [(name.to_owned(), "2/2 done, 2 not landed".to_owned())];
        let plain = [(format!("{name}-plain"), "1/1 done".to_owned())];
        counts.into_iter().chain(plain)
    };
    let aimed = |tallies: &BTreeMap<String, String>| -> BTreeMap<String, Vec<String>> {
        let of = |(run, tally): (&String, &String)| {
            let mut lines = vec![format!("Deliver {run}"), tally.clone()];
            if !run.ends_with("-plain") {
                lines.push("identities: service".to_owned());
            }
            (run.clone(), lines)
        };
        tallies.iter().map(of).collect()
    };

    drive(&world, release, "theirs");
    // What makes the fold needed: that release counts the node the rework replaced.
    let before = tallies(&list(&world, release, "runs"));
    assert_eq!(before["theirs"], "2/2 done, 3 not landed");
    assert!(!world.run_file("theirs", "aim.json").exists());

    let first = list(&world, &own, "runs");
    let theirs: BTreeMap<String, String> = expected("theirs").collect();
    assert_eq!(tallies(&first), theirs);
    assert!(first.journals > 0, "a count was corrected with no fold");
    for verb in ["goals", "runs", "goals"] {
        let listed = list(&world, &own, verb);
        assert_eq!(listed.journals, 0, "{verb} folded a run again");
        match verb {
            "runs" => assert_eq!(tallies(&listed), theirs),
            _ => assert_eq!(aims(&listed), aimed(&theirs)),
        }
    }

    drive(&world, &own, "ours");
    let all: BTreeMap<String, String> = expected("ours").chain(theirs).collect();
    assert_eq!(tallies(&list(&world, &own, "runs")), all);
    let summaries = || {
        let read = |run: &String| std::fs::read(world.run_file(run, "summary.json"));
        let each = all.keys().map(|run| read(run).expect("a summary"));
        each.collect::<Vec<_>>()
    };
    let written = summaries();
    let runs = list(&world, release, "runs");
    assert_eq!(tallies(&runs), all);
    assert_eq!(
        runs.journals, 0,
        "{INSTALLED} folded a run this build listed"
    );
    // That release's `goals` has always read every run's journal; what it may not do is take
    // a summary of this build's for one it has to fold again and write over.
    let goals = list(&world, release, "goals");
    assert_eq!(aims(&goals), aimed(&all));
    assert!(summaries() == written, "{INSTALLED} wrote a summary again");
}
