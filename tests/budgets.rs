//! `budgets.yaml` and the commands behind its budgets, held to the checker that reads them:
//! `onebudgetspec-core`, the library the `onebudgetspec` binary is built from, at the release
//! `justfile` installs that binary at.
//!
//! What is held here is everything around the journeys a budget's figure comes from — each
//! file loading as the budget it states, a result a journey writes being one the checker
//! parses as a value, and each command refusing to report a measurement it did not take.
//!
//! `host-view-time` is held here the same way: its entry, its command — which runs no
//! journey at all, only reads the record `scripts/host-view-measure.mjs` leaves — reporting
//! that record and refusing one it cannot vouch for, and the measurement refusing to record a
//! read that failed. So are the three store-operation budgets, whose one reporter reads the
//! records the e2e tier's store journeys leave.

#[cfg(unix)]
#[path = "e2e/budget_result.rs"]
mod budget_result;

use std::path::PathBuf;

use onebudgetspec_core::{Direction, Measure};
#[cfg(unix)]
use onebudgetspec_core::{Selection, Verdict};

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

#[cfg(unix)]
fn scratch(name: &str) -> PathBuf {
    let dir =
        std::env::temp_dir().join(format!("onepipeline-budgets-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("a scratch directory");
    dir
}

/// The checker library linked here is the release `just budgets` installs, so what this file
/// proves of it is true of the binary that measures.
#[test]
fn the_linked_checker_is_the_release_the_justfile_installs() {
    let justfile = std::fs::read_to_string(root().join("justfile")).expect("the justfile reads");
    let installed = justfile
        .lines()
        .find_map(|line| line.strip_prefix("onebudgetspec-version := "))
        .map(|version| version.trim().trim_matches('"').to_owned())
        .expect("the justfile names the onebudgetspec release it installs");
    let lock = std::fs::read_to_string(root().join("Cargo.lock")).expect("the lock reads");
    let linked = lock
        .split("[[package]]")
        .find(|package| package.contains("name = \"onebudgetspec-core\""))
        .and_then(|package| {
            package
                .lines()
                .find_map(|line| line.strip_prefix("version = "))
                .map(|version| version.trim_matches('"').to_owned())
        })
        .expect("the lock resolves onebudgetspec-core");
    assert_eq!(installed, linked);
}

/// What a journey writes through `budget_result` is a value to the checker: measured through
/// the library's own `check`, over a budget whose command writes exactly the result a journey
/// builds. That command is a POSIX shell line, so it runs where a shell does.
#[cfg(unix)]
#[test]
fn the_result_the_journey_writes_is_a_value_the_checker_measures() {
    let dir = scratch("result");
    let written = budget_result::reported(3, "three requests for the second attempt").to_string();
    std::fs::write(dir.join("result.json"), &written).expect("the result is staged");
    std::fs::write(
        dir.join("budgets.yaml"),
        "schema_version: 1\nbudgets:\n  - id: staged\n    measure: reported\n    \
         command: [\"sh\", \"-c\", \"cat result.json > \\\"$ONEBUDGETSPEC_RESULT\\\"\"]\n    \
         unit: requests\n    direction: max\n    threshold: 2\n",
    )
    .expect("a budgets file");
    let loaded = onebudgetspec_core::load(&[dir.join("budgets.yaml")], false)
        .unwrap_or_else(|error| panic!("the staged budgets file does not load: {error}"));
    let report = loaded
        .select(&Selection::default())
        .expect("every budget is selected")
        .check();
    let [result] = report.results.as_slice() else {
        panic!("one budget, one result: {:?}", report.results);
    };
    assert_eq!(result.error, None, "the checker could not read {written}");
    assert_eq!(result.actual, Some(3.0));
    assert_eq!(result.verdict, Verdict::Over);
    assert_eq!(
        result.detail.as_deref(),
        Some("three requests for the second attempt")
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// The budget command `script`, run with `just` standing in for the journey it hands to:
/// `behaviour` is the stand-in's shell body, and `result` the file the command is told to write
/// to, if any.
#[cfg(unix)]
fn command_for(
    script: &str,
    name: &str,
    behaviour: &str,
    result: Option<&std::path::Path>,
) -> std::process::Output {
    use std::os::unix::fs::PermissionsExt;

    let dir = scratch(name);
    let just = dir.join("just");
    std::fs::write(&just, format!("#!/bin/sh\n{behaviour}\n")).expect("a stand-in just");
    std::fs::set_permissions(&just, std::fs::Permissions::from_mode(0o755))
        .expect("the stand-in is executable");
    let path = std::env::join_paths(std::iter::once(dir.clone()).chain(std::env::split_paths(
        &std::env::var_os("PATH").unwrap_or_default(),
    )))
    .expect("a PATH");
    let mut run = std::process::Command::new("bash");
    run.arg(root().join(script))
        .current_dir(root())
        .env("PATH", path)
        .env_remove("ONEBUDGETSPEC_RESULT");
    if let Some(result) = result {
        run.env("ONEBUDGETSPEC_RESULT", result);
    }
    run.output().expect("the budget command runs")
}

/// The view budget, as `budgets.yaml` registers it: one `onepipeline host` read, reported by
/// its command off the record the host-view journeys write, at most 100 milliseconds.
#[test]
fn the_budgets_file_registers_the_host_view_budget() {
    let loaded = onebudgetspec_core::load(&[root().join("budgets.yaml")], false)
        .unwrap_or_else(|error| panic!("budgets.yaml does not load: {error}"));
    let budget = loaded
        .files()
        .iter()
        .flat_map(|file| &file.contents.budgets)
        .find(|budget| budget.id == "host-view-time")
        .expect("budgets.yaml registers host-view-time");
    assert_eq!(budget.measure, Measure::Reported);
    assert_eq!(budget.unit, "milliseconds");
    assert_eq!(budget.direction, Direction::Max);
    assert!(
        (budget.threshold - 100.0).abs() < f64::EPSILON,
        "{}",
        budget.threshold
    );
    assert_eq!(
        budget.command,
        [
            "node",
            "scripts/host-view-budget.mjs",
            "target/budget-records/host-view.json"
        ],
        "the budget's command is not the committed reporter"
    );
    // It times the release binary `test-linux`'s install proof builds, so the gate's
    // `just budgets`, which builds none, leaves it to `just host-view-budget` there.
    assert_eq!(budget.labels, ["release-binary"]);
    let justfile = std::fs::read_to_string(root().join("justfile")).expect("the justfile reads");
    assert!(justfile.contains("check budgets.yaml --exclude-label release-binary"));
    assert!(justfile.contains("onebudgetspec check budgets.yaml --id host-view-time"));
    let proof =
        std::fs::read_to_string(root().join("scripts/install-proof.sh")).expect("install-proof.sh");
    assert!(proof.contains("just host-view-budget \"$root/bin/onepipeline\""));
}

/// The check-visibility quota budget, as `budgets.yaml` registers it: reported by its command
/// off the record the e2e tier's workload journey writes, at most 250 quota units, unlabelled,
/// and read by the `budgets` target only after that tier has written the record — which the
/// tier declares among its outputs.
#[test]
fn the_budgets_file_registers_the_check_visibility_quota_budget() {
    let loaded = onebudgetspec_core::load(&[root().join("budgets.yaml")], false)
        .unwrap_or_else(|error| panic!("budgets.yaml does not load: {error}"));
    let budget = loaded
        .files()
        .iter()
        .flat_map(|file| &file.contents.budgets)
        .find(|budget| budget.id == "check-visibility-github-quota")
        .expect("budgets.yaml registers check-visibility-github-quota");
    assert_eq!(budget.measure, Measure::Reported);
    assert_eq!(budget.unit, "quota-units");
    assert_eq!(budget.direction, Direction::Max);
    assert!(
        (budget.threshold - 250.0).abs() < f64::EPSILON,
        "{}",
        budget.threshold
    );
    assert_eq!(
        budget.command,
        [
            "bash",
            "scripts/check-visibility-quota-budget.sh",
            "target/budget-records/check-visibility-quota.json",
        ],
        "the budget's command is not the committed reporter"
    );
    assert!(budget.labels.is_empty(), "{:?}", budget.labels);
    let journeys = std::fs::read_to_string(root().join("tests/e2e/check_visibility.rs"))
        .expect("the journeys");
    assert!(journeys.contains(
        "#[test]\nfn the_check_visibility_workload_reads_at_its_cadence_and_records_what_it_spent()"
    ));
    let project: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(root().join("project.json")).expect("project.json"),
    )
    .expect("project.json parses");
    assert!(project["targets"]["budgets"]["inputs"]
        .as_array()
        .expect("the budgets target names its inputs")
        .contains(&serde_json::json!(
            "{workspaceRoot}/scripts/check-visibility-quota-budget.*"
        )));
    let record = &budget.command[2];
    assert!(
        journeys.contains(&format!("pub(crate) const RECORD: &str = \"{record}\";")),
        "the workload journey writes a record other than {record}"
    );
    let e2e: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(root().join("tests/e2e/project.json"))
            .expect("tests/e2e/project.json"),
    )
    .expect("tests/e2e/project.json parses");
    assert!(
        e2e["targets"]["test"]["outputs"]
            .as_array()
            .expect("the e2e tier names its outputs")
            .contains(&serde_json::json!(format!("{{workspaceRoot}}/{record}"))),
        "the e2e tier's outputs leave out {record}"
    );
}

/// The review round's quota budget, as `budgets.yaml` registers it: reported by its command off
/// the record the e2e tier's busy-round journey writes, at most 175 quota units, and read by the
/// `budgets` target only after that tier has written the record — a record the tier declares
/// among its outputs, so a cached replay of it restores the file the reporter reads.
#[test]
fn the_budgets_file_registers_the_review_round_quota_budget() {
    let loaded = onebudgetspec_core::load(&[root().join("budgets.yaml")], false)
        .unwrap_or_else(|error| panic!("budgets.yaml does not load: {error}"));
    let budget = loaded
        .files()
        .iter()
        .flat_map(|file| &file.contents.budgets)
        .find(|budget| budget.id == "review-round-github-quota")
        .expect("budgets.yaml registers review-round-github-quota");
    assert_eq!(budget.measure, Measure::Reported);
    assert_eq!(budget.unit, "quota-units");
    assert_eq!(budget.direction, Direction::Max);
    assert!(
        (budget.threshold - 175.0).abs() < f64::EPSILON,
        "{}",
        budget.threshold
    );
    assert_eq!(
        budget.command,
        [
            "bash",
            "scripts/review-round-quota-budget.sh",
            "target/budget-records/review-round-quota.json",
        ],
        "the budget's command is not the committed reporter"
    );
    assert!(budget.labels.is_empty(), "{:?}", budget.labels);
    let journeys =
        std::fs::read_to_string(root().join("tests/e2e/review_round.rs")).expect("the journeys");
    assert!(journeys.contains(
        "#[test]\nfn the_busy_review_round_ends_answered_and_true_and_records_what_it_spent()"
    ));
    let project: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(root().join("project.json")).expect("project.json"),
    )
    .expect("project.json parses");
    let target = &project["targets"]["budgets"];
    assert!(target["dependsOn"][0]["projects"]
        .as_array()
        .expect("the budgets target depends on the e2e tier")
        .contains(&serde_json::json!("onepipeline-e2e")));
    assert!(target["inputs"]
        .as_array()
        .expect("the budgets target names its inputs")
        .contains(&serde_json::json!(
            "{workspaceRoot}/scripts/review-round-quota-budget.*"
        )));
    let record = &budget.command[2];
    assert!(
        journeys.contains(&format!("pub(crate) const RECORD: &str = \"{record}\";")),
        "the busy-round journey writes a record other than {record}"
    );
    let e2e: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(root().join("tests/e2e/project.json"))
            .expect("tests/e2e/project.json"),
    )
    .expect("tests/e2e/project.json parses");
    assert!(
        e2e["targets"]["test"]["outputs"]
            .as_array()
            .expect("the e2e tier names its outputs")
            .contains(&serde_json::json!(format!("{{workspaceRoot}}/{record}"))),
        "the e2e tier's outputs leave out {record}, so a cached replay of it restores no record"
    );
}

/// The reporter, run from `cwd` with the result going to `result` when one is named.
#[cfg(unix)]
fn host_view_report(
    cwd: &std::path::Path,
    result: Option<&std::path::Path>,
) -> std::process::Output {
    let mut command = std::process::Command::new("node");
    command
        .arg(root().join("scripts/host-view-budget.mjs"))
        .current_dir(cwd)
        .env_remove("ONEBUDGETSPEC_RESULT");
    if let Some(result) = result {
        command.env("ONEBUDGETSPEC_RESULT", result);
    }
    command.output().expect("node runs the committed reporter")
}

/// A record shaped as `scripts/host-view-measure.mjs` writes one.
#[cfg(unix)]
fn host_view_record() -> serde_json::Value {
    let breakdown = |live_fold_ms: f64| {
        serde_json::json!({
            "list_ms": 0.4, "launch_and_summary_ms": 1.8,
            "registry_ms": 0.2, "pid_proofs_ms": 0.3, "decide_ended_ms": 0.2,
            "live_fold_ms": live_fold_ms, "cold_fold_ms": null, "free_space_ms": 0.1,
            "render_ms": 0.1, "process_start_ms": 1.0, "exit_ms": 1.0, "live_runs_folded": 3,
            "live_journal_bytes": 568_855, "cold_journal_bytes": 1000, "read_bytes": 3000,
        })
    };
    serde_json::json!({
        "schema_version": 1,
        "binary": "/usr/local/bin/onepipeline",
        "runs_root": {"run_roots": 100, "live_dispatches": 5, "stale_entries": 4},
        "steady": {
            "built_by": "ci.yml install job: cargo install --path . --locked",
            "strip_guard": "stripped",
            "reads_ms": [12.5, 31.0, 9.5, 14.0, 13.0],
            "median_ms": 13.0,
            "load1": 2.5,
            "breakdown": breakdown(4.0),
            "ended_journals_unreadable": true,
        },
        "cold": {"read_ms": 3600.0, "breakdown": breakdown(9.0), "generation_ms": 4000.0},
        "scaling": {
            "sizes": [
                {"run_roots": 100, "ended_runs": 88, "reads_ms": [10.0], "median_ms": 10.0, "load1": 2.5,
                 "ended_journal_bytes_opened": 0, "runs_opened": ["live-0", "live-1", "live-2"]},
                {"run_roots": 400, "ended_runs": 361, "reads_ms": [18.0], "median_ms": 18.0, "load1": 2.5,
                 "ended_journal_bytes_opened": 0, "runs_opened": ["live-0", "live-1", "live-2"]},
                {"run_roots": 800, "ended_runs": 725, "reads_ms": [30.0], "median_ms": 30.0, "load1": 2.5,
                 "ended_journal_bytes_opened": 0, "runs_opened": ["live-0", "live-1", "live-2"]},
            ],
            "increments": [
                {"from": 100, "to": 400, "ms_per_ended_run": 0.03},
                {"from": 400, "to": 800, "ms_per_ended_run": 0.03},
            ],
        },
    })
}

/// The reporter reports only what the measurement recorded: the median steady single read as
/// the value, and the rest — the slowest read among it — as detail. A record that is missing, that
/// the measurement did not write, that names no binary or no step that built it, or that
/// fails the strip guard is refused,
/// and so is a run outside the checker — never a value nobody measured.
#[cfg(unix)]
#[test]
fn the_host_view_reporter_reports_the_median_steady_read_of_the_record_alone() {
    let dir = scratch("host-view-report");
    let record = dir.join("target/budget-records/host-view.json");
    std::fs::create_dir_all(record.parent().expect("a directory")).expect("the record's directory");
    let result = dir.join("result.json");

    let mut malformed: Vec<Option<String>> =
        vec![None, Some("{".to_owned()), Some("{}".to_owned())];
    for (path, value) in [
        ("/schema_version", serde_json::json!(2)),
        ("/steady/strip_guard", serde_json::json!("unstripped")),
        ("/steady/built_by", serde_json::json!("")),
        ("/binary", serde_json::json!(null)),
        ("/steady/reads_ms", serde_json::json!([])),
        ("/steady/reads_ms", serde_json::json!([12.0, -1.0])),
        ("/steady/reads_ms", serde_json::json!(["12"])),
        (
            "/steady/reads_ms",
            serde_json::json!([12.0, 13.0, 14.0, 15.0]),
        ),
        (
            "/steady/ended_journals_unreadable",
            serde_json::json!(false),
        ),
        ("/runs_root/run_roots", serde_json::json!(50)),
        ("/runs_root/live_dispatches", serde_json::json!(0)),
        ("/runs_root/stale_entries", serde_json::json!(null)),
        ("/cold/read_ms", serde_json::json!("slow")),
        ("/cold", serde_json::json!(null)),
        ("/steady/breakdown/live_fold_ms", serde_json::json!(-4.0)),
        (
            "/steady/breakdown/live_runs_folded",
            serde_json::json!("three"),
        ),
        ("/steady/median_ms", serde_json::json!("13")),
        ("/steady/load1", serde_json::json!(-1.0)),
        ("/scaling/sizes", serde_json::json!("all of them")),
        ("/scaling/sizes/0/median_ms", serde_json::json!(null)),
        ("/scaling/sizes/2/run_roots", serde_json::json!(1600)),
        ("/scaling/sizes/0/run_roots", serde_json::json!("100")),
        ("/scaling/sizes/1/run_roots", serde_json::json!([400])),
        ("/scaling/sizes/1/reads_ms", serde_json::json!([])),
        (
            "/scaling/sizes/1/ended_journal_bytes_opened",
            serde_json::json!(null),
        ),
        (
            "/scaling/sizes/2/ended_journal_bytes_opened",
            serde_json::json!(-1),
        ),
        ("/scaling/sizes/0/runs_opened", serde_json::json!("live-0")),
        ("/scaling/sizes/2/runs_opened", serde_json::json!([""])),
        ("/scaling/increments/1/to", serde_json::json!(1600)),
        (
            "/scaling/increments/0/ms_per_ended_run",
            serde_json::json!(null),
        ),
    ] {
        let mut held = host_view_record();
        *held.pointer_mut(path).expect("a field") = value;
        malformed.push(Some(held.to_string()));
    }
    // A breakdown that lacks a figure — one written or read under another name — too.
    let mut renamed = host_view_record();
    let breakdown = renamed["steady"]["breakdown"]
        .as_object_mut()
        .expect("a breakdown");
    let figure = breakdown.remove("list_ms").expect("a figure");
    breakdown.insert("listing_ms".to_owned(), figure);
    malformed.push(Some(renamed.to_string()));
    // A steady read that omits its median or its load, rather than writing null.
    for key in ["median_ms", "load1"] {
        let mut missing = host_view_record();
        missing["steady"]
            .as_object_mut()
            .expect("a steady read")
            .remove(key)
            .expect("a figure");
        malformed.push(Some(missing.to_string()));
    }
    for body in malformed {
        let _ = std::fs::remove_file(&record);
        if let Some(body) = &body {
            std::fs::write(&record, body).expect("a record");
        }
        let output = host_view_report(&dir, Some(&result));
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(!output.status.success(), "{body:?} was reported: {stderr}");
        assert!(!result.exists(), "a refused record reported a value");
        assert!(
            stderr.contains("target/budget-records/host-view.json")
                && stderr.contains("just host-view-budget BINARY"),
            "{stderr}"
        );
    }

    std::fs::write(&record, host_view_record().to_string()).expect("a record");
    let outside = host_view_report(&dir, None);
    assert!(!outside.status.success());
    assert!(
        String::from_utf8_lossy(&outside.stderr).contains("ONEBUDGETSPEC_RESULT is missing"),
        "{}",
        String::from_utf8_lossy(&outside.stderr)
    );

    // A result that cannot be written is a failure, and names what to fix.
    let unwritable = host_view_report(&dir, Some(&dir));
    assert!(!unwritable.status.success());
    assert!(
        String::from_utf8_lossy(&unwritable.stderr)
            .contains("ensure ONEBUDGETSPEC_RESULT names a writable file"),
        "{}",
        String::from_utf8_lossy(&unwritable.stderr)
    );

    let reported = host_view_report(&dir, Some(&result));
    assert!(
        reported.status.success(),
        "{}",
        String::from_utf8_lossy(&reported.stderr)
    );
    let result: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&result).expect("a result")).expect("JSON");
    assert_eq!(
        result["value"], 13.0,
        "the median single read is the value, not the slowest: {result}"
    );
    let detail = result["detail"].as_str().expect("a detail");

    // A kernel with no per-task I/O accounting counted no bytes: the report says that, not zero.
    let mut uncounted = host_view_record();
    *uncounted
        .pointer_mut("/cold/breakdown/read_bytes")
        .expect("the cold read's byte count") = serde_json::Value::Null;
    std::fs::write(&record, uncounted.to_string()).expect("a record");
    let uncounted_result = dir.join("uncounted.json");
    let reported = host_view_report(&dir, Some(&uncounted_result));
    assert!(
        reported.status.success(),
        "{}",
        String::from_utf8_lossy(&reported.stderr)
    );
    let uncounted: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&uncounted_result).expect("a result"))
            .expect("JSON");
    let says = uncounted["detail"].as_str().expect("a detail");
    assert!(
        says.contains("bytes read not counted by this kernel") && !says.contains(" 0 bytes read"),
        "{says}"
    );
    std::fs::write(&record, host_view_record().to_string()).expect("a record");
    for expected in [
        "median of 5 steady single reads of",
        "12.5, 31.0, 9.5, 14.0, 13.0 ms; slowest 31.0 ms (reported, not the budget)",
        "reads of /usr/local/bin/onepipeline (built by ci.yml install job: cargo install \
         --path . --locked)",
        "listing the root 0.4 ms",
        "folding 3 live run(s)",
        "every ended run's journal unreadable to the reads",
        "cold read (every ended run's derived documents absent): 3600.0 ms",
        "400 roots median 18.0 ms (18.0 ms), 0 ended-journal bytes opened, \
         journals of 3 run(s) opened: live-0, live-1, live-2",
        "800 roots median 30.0 ms",
        "30.0 µs per ended run 100→400",
    ] {
        assert!(
            detail.contains(expected),
            "the detail lacks {expected:?}: {detail}"
        );
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// `host-view-time` as `budgets.yaml` registers it, checked by the linked checker over a record
/// holding `reads`: the verdict the budget gives those five steady reads.
#[cfg(unix)]
fn host_view_verdict(name: &str, reads: [f64; 5]) -> (Verdict, Option<f64>) {
    let dir = scratch(name);
    std::fs::copy(root().join("budgets.yaml"), dir.join("budgets.yaml")).expect("the budgets file");
    // The committed reporter, beside this checkout's locked packages, which it imports its SDK
    // from. A copy rather than a link: the reporter runs only when invoked by its own path.
    std::fs::create_dir_all(dir.join("scripts")).expect("a scripts directory");
    std::fs::copy(
        root().join("scripts/host-view-budget.mjs"),
        dir.join("scripts/host-view-budget.mjs"),
    )
    .expect("the reporter is copied");
    std::os::unix::fs::symlink(root().join("node_modules"), dir.join("node_modules"))
        .expect("the locked packages are linked");
    let record = dir.join("target/budget-records/host-view.json");
    std::fs::create_dir_all(record.parent().expect("a directory")).expect("the record's directory");
    let mut held = host_view_record();
    held["steady"]["reads_ms"] = serde_json::json!(reads);
    std::fs::write(&record, held.to_string()).expect("a record");
    let loaded = onebudgetspec_core::load(&[dir.join("budgets.yaml")], false)
        .unwrap_or_else(|error| panic!("budgets.yaml does not load: {error}"));
    let report = loaded
        .select(&Selection {
            ids: vec!["host-view-time".to_owned()],
            ..Selection::default()
        })
        .expect("host-view-time is selected")
        .check();
    let [result] = report.results.as_slice() else {
        panic!("one budget, one result: {:?}", report.results);
    };
    assert_eq!(result.error, None, "the checker could not read {reads:?}");
    let _ = std::fs::remove_dir_all(&dir);
    (result.verdict, result.actual)
}

/// How the budget aggregates five reads, over records whose reads are written here rather
/// than measured: test-linux run 43002330270's five reads, one held up by the job's other
/// targets at load 8.4 on 4 cores, are within it, while five reads over 100 ms, or three over
/// with two fast, are over it. That a measured read of a genuinely slower binary fails it is
/// `tests/e2e/host_view.rs`'s `the_budget_fails_a_measured_host_read_slower_than_its_threshold`.
#[cfg(unix)]
#[test]
fn the_host_view_budget_aggregates_reads_by_their_median_not_their_slowest() {
    assert_eq!(
        host_view_verdict("host-view-loaded", [120.8, 77.5, 70.4, 75.4, 85.1]),
        (Verdict::Within, Some(77.5)),
        "one read the runner's load delayed failed the budget"
    );
    assert_eq!(
        host_view_verdict("host-view-all-over", [101.2, 104.9, 102.3, 140.0, 103.1]),
        (Verdict::Over, Some(103.1)),
        "five reads over the threshold passed"
    );
    assert_eq!(
        host_view_verdict("host-view-most-over", [21.0, 104.0, 22.0, 108.0, 101.0]),
        (Verdict::Over, Some(101.0)),
        "three of five reads over the threshold passed"
    );
}

/// The budget's measurement and the journeys that hold the view correct read one root, from
/// one generator: what the release binary is timed over is what this suite's build is proved
/// over. And the measurement refuses to run without the binary it times.
#[test]
fn the_host_view_measurement_and_journeys_share_one_generator() {
    let generator = "tests/e2e/host_view_fixture.mjs";
    assert!(root().join(generator).is_file());
    let measure = std::fs::read_to_string(root().join("scripts/host-view-measure.mjs"))
        .expect("the measurement reads");
    assert!(measure.contains(&format!("from \"../{generator}\"")));
    let journeys =
        std::fs::read_to_string(root().join("tests/e2e/host_view.rs")).expect("the journeys read");
    assert!(journeys.contains(&format!("const GENERATOR: &str = \"{generator}\";")));

    let unasked = std::process::Command::new("node")
        .arg(root().join("scripts/host-view-measure.mjs"))
        .output()
        .expect("node runs the measurement");
    assert_eq!(unasked.status.code(), Some(2));
    assert!(
        String::from_utf8_lossy(&unasked.stderr)
            .contains("usage: node scripts/host-view-measure.mjs BINARY"),
        "{}",
        String::from_utf8_lossy(&unasked.stderr)
    );
}

/// The measurement records a read only when the read answered: a binary that fails, one that
/// exits 0 having recorded no phases, one whose phase line is empty, not JSON or stamped
/// with no time, one carrying a phase or quantity of the wrong shape, and one repeating a
/// row each fail the measurement naming what to do next, and none leaves a record
/// behind; nor does one whose fixture cannot be removed afterwards. Linux only,
/// as the measurement is: its fixture proves its live dispatches' procfs start tokens.
#[cfg(target_os = "linux")]
#[test]
fn the_host_view_measurement_records_nothing_from_a_read_that_failed() {
    use std::os::unix::fs::PermissionsExt;

    let dir = scratch("host-view-measure");
    // Its own record: the default path is the one `install-smoke`'s `host-view-budget` writes,
    // and Nx runs that target beside this one.
    let record = dir.join("records/host-view.json");
    std::fs::create_dir_all(record.parent().expect("a directory")).expect("a record directory");
    // A read that recorded its phases and answered with a dispatch row and a gone entry
    // each twice: a repeat is a wrong answer, and must not be merged into a
    // right-looking one. The answer is written out rather than this tree's binary's
    // with rows repeated, since that binary's cold read over the whole fixture is
    // minutes of a debug build, more under coverage, for a refusal of the answer alone.
    let repeating = concat!(
        "echo \"{\\\"marks_unix_ns\\\":{\\\"run\\\":1,\\\"flushed\\\":2},\\\"phases\\\":{},\\\"quantities\\\":{},\\\"read_bytes\\\":0}\" > \"$ONEPIPELINE_HOST_PHASES\"\n",
        "row='{\"run\":\"live-0\",\"node\":\"work\",\"launcher\":\"x\",\"age_ms\":1,\"proof\":\"held\",\"unproven\":null}'\n",
        "gone='{\"run\":\"stale-0\",\"node\":\"work\",\"reason\":\"pid gone\"}'\n",
        "echo \"{\\\"schema_version\\\":1,\\\"host\\\":\\\"host-view-fixture\\\",\\\"root\\\":\\\"$ONEPIPELINE_RUNS_DIR\\\",\\\"root_error\\\":null,\\\"free_space\\\":[],\\\"dispatches\\\":[$row,$row],\\\"gone\\\":[$gone,$gone],\\\"skipped\\\":[]}\"",
    );
    // Each measurement generates its own fixture before the read it refuses, so all of
    // them start before any is waited on.
    let mut measuring = Vec::new();
    for (name, body, says) in [
        ("failing", "echo refused >&2; exit 3", &["exited 3"][..]),
        ("silent", "echo '{}'", &["recorded no phase line"]),
        (
            "hollow",
            "echo '{}' > \"$ONEPIPELINE_HOST_PHASES\"",
            &["lacks its marks, phases, quantities or read bytes"],
        ),
        (
            "malformed",
            "echo 'not json' > \"$ONEPIPELINE_HOST_PHASES\"",
            &["the read's phase line is not JSON"],
        ),
        (
            "unmarked",
            "echo '{\"marks_unix_ns\":{\"run\":0,\"flushed\":1},\"phases\":{},\"quantities\":{},\"read_bytes\":0}' > \"$ONEPIPELINE_HOST_PHASES\"",
            &["the read's `run` mark is not a time: 0"],
        ),
        (
            "mistimed",
            "echo '{\"marks_unix_ns\":{\"run\":1,\"flushed\":2},\"phases\":{\"list\":{\"wall_ms\":\"fast\",\"count\":1}},\"quantities\":{},\"read_bytes\":0}' > \"$ONEPIPELINE_HOST_PHASES\"",
            &["the read's phase list is not a timing: {\"wall_ms\":\"fast\",\"count\":1}"],
        ),
        (
            "miscounted",
            "echo '{\"marks_unix_ns\":{\"run\":1,\"flushed\":2},\"phases\":{},\"quantities\":{\"live-journal-bytes\":-1},\"read_bytes\":0}' > \"$ONEPIPELINE_HOST_PHASES\"",
            &["the read's quantity live-journal-bytes is not a count: -1"],
        ),
        (
            "repeating",
            repeating,
            &["dispatch row live-0/work repeats", "gone entry stale-0/work repeats"],
        ),
    ] {
        let binary = dir.join(name);
        std::fs::write(&binary, format!("#!/bin/sh\n{body}\n")).expect("a stand-in binary");
        std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o755))
            .expect("executable");
        let child = std::process::Command::new("node")
            .arg(root().join("scripts/host-view-measure.mjs"))
            .arg(&binary)
            .arg(&record)
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .expect("node runs the measurement");
        measuring.push((name, says, child));
    }
    for (name, says, child) in measuring {
        let measured = child.wait_with_output().expect("the measurement ends");
        let stderr = String::from_utf8_lossy(&measured.stderr);
        assert_eq!(measured.status.code(), Some(1), "{name}: {stderr}");
        assert!(
            stderr.contains("host-view-measure: the cold read")
                && says.iter().all(|said| stderr.contains(said))
                && stderr.contains("next: pass an installed release build"),
            "{name}: {stderr}"
        );
        assert!(
            !record.exists(),
            "{name}: a failed measurement wrote the record"
        );
    }

    // A fixture that cannot be removed afterwards fails the measurement, naming the
    // fixture and how to remove it: here its read locks the directory it was made in.
    let tmp = dir.join("tmp");
    std::fs::create_dir_all(&tmp).expect("a temporary directory");
    let locking = dir.join("locking");
    std::fs::write(&locking, format!("#!/bin/sh\nchmod 0500 {tmp:?}\nexit 3\n"))
        .expect("a stand-in binary");
    std::fs::set_permissions(&locking, std::fs::Permissions::from_mode(0o755)).expect("executable");
    let measured = std::process::Command::new("node")
        .arg(root().join("scripts/host-view-measure.mjs"))
        .arg(&locking)
        .arg(&record)
        .env("TMPDIR", &tmp)
        .output()
        .expect("node runs the measurement");
    std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o755)).expect("unlocked");
    let stderr = String::from_utf8_lossy(&measured.stderr);
    assert_eq!(measured.status.code(), Some(1), "{stderr}");
    assert!(
        stderr.contains("host-view-measure: the fixture under ")
            && stderr.contains("could not be removed (")
            && stderr.contains("next: run `chmod -R u+rwX "),
        "{stderr}"
    );

    // A live dispatch's process that cannot start says why, from the spawn itself: its
    // PATH holds the tracer, which is asked first, and no `sleep`.
    let node = std::process::Command::new("node")
        .args(["-p", "process.execPath"])
        .output()
        .expect("node runs");
    let no_sleep = dir.join("no-sleep");
    std::fs::create_dir_all(&no_sleep).expect("a PATH");
    let strace = std::process::Command::new("sh")
        .args(["-c", "command -v strace"])
        .output()
        .expect("sh answers");
    std::os::unix::fs::symlink(
        String::from_utf8_lossy(&strace.stdout).trim(),
        no_sleep.join("strace"),
    )
    .expect("strace on the PATH");
    let measured = std::process::Command::new(String::from_utf8_lossy(&node.stdout).trim())
        .arg(root().join("scripts/host-view-measure.mjs"))
        .arg(env!("CARGO_BIN_EXE_onepipeline"))
        .arg(&record)
        .env("PATH", &no_sleep)
        .output()
        .expect("node runs the measurement");
    let stderr = String::from_utf8_lossy(&measured.stderr);
    assert_eq!(measured.status.code(), Some(1), "{stderr}");
    assert!(
        stderr.contains("`sleep` could not be started to hold a live dispatch: could not run:")
            && stderr.contains("ENOENT"),
        "{stderr}"
    );

    // A record that cannot be written is refused before anything is measured.
    let file = dir.join("a-file");
    std::fs::write(&file, "not a directory").expect("a file");
    let measured = std::process::Command::new("node")
        .arg(root().join("scripts/host-view-measure.mjs"))
        .arg(env!("CARGO_BIN_EXE_onepipeline"))
        .arg(file.join("host-view.json"))
        .output()
        .expect("node runs the measurement");
    let stderr = String::from_utf8_lossy(&measured.stderr);
    assert_eq!(measured.status.code(), Some(1), "{stderr}");
    assert!(
        stderr.contains("the record cannot be written under")
            && stderr.contains("name another record path as the second argument"),
        "{stderr}"
    );

    // A tracer that cannot run is named, with what makes it run, not the read's remedy,
    // and before the fixture is generated and read.
    let sleep_only = dir.join("sleep-only");
    std::fs::create_dir_all(&sleep_only).expect("a PATH");
    let sleep = std::process::Command::new("sh")
        .args(["-c", "command -v sleep"])
        .output()
        .expect("sh answers");
    std::os::unix::fs::symlink(
        String::from_utf8_lossy(&sleep.stdout).trim(),
        sleep_only.join("sleep"),
    )
    .expect("sleep on the PATH");
    let measured = std::process::Command::new(String::from_utf8_lossy(&node.stdout).trim())
        .arg(root().join("scripts/host-view-measure.mjs"))
        .arg(env!("CARGO_BIN_EXE_onepipeline"))
        .arg(dir.join("traced/host-view.json"))
        .env("PATH", &sleep_only)
        .output()
        .expect("node runs the measurement");
    let stderr = String::from_utf8_lossy(&measured.stderr);
    assert_eq!(measured.status.code(), Some(1), "{stderr}");
    assert!(
        stderr.contains("host-view-measure: the tracer: `strace` could not run")
            && stderr.contains("next: install `strace` on PATH")
            && !dir.join("traced/host-view.json").exists(),
        "{stderr}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// What one tracer-driven read through `scripts/host-view-trace.mjs` answers, over
/// `sh -c script` in `dir`: the journals it opened and refused, and what holding it to a
/// steady read (`old` ended, `live-0` live) answered or refused, and whether a refusal
/// was the tracer's own.
#[cfg(target_os = "linux")]
fn traced_opens(dir: &std::path::Path, script: &str, env: &[(&str, String)]) -> serde_json::Value {
    let module = root().join("scripts/host-view-trace.mjs");
    let driver = format!(
        r#"import {{ journalOpens, steadyOpens }} from {module:?};
const out = {{}};
try {{
  const seen = journalOpens("sh", ["-c", process.argv[1]], "trace.out");
  out.opened = Object.fromEntries(seen.opened);
  out.refused = [...seen.refused].sort();
  out.steady = steadyOpens(seen, ["old"], ["live-0"], "read");
}} catch (error) {{
  out.error = error.message;
  out.tracer = error.tracer === true;
}}
console.log(JSON.stringify(out));"#,
        module = module.display().to_string()
    );
    // Found on this process's PATH, so a case may hand the driver another.
    let node = std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
        .map(|dir| dir.join("node"))
        .find(|node| node.is_file())
        .expect("node on PATH");
    let mut command = std::process::Command::new(node);
    command
        .args(["--input-type=module", "-e", &driver, script])
        .current_dir(dir)
        .envs(env.iter().map(|(key, value)| (key, value)));
    let output = command.output().expect("node runs the tracer module");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).expect("the driver's JSON")
}

/// The measurement's record says from the kernel which journals each scaling read opened:
/// `scripts/host-view-trace.mjs` runs a real process under the real `strace` and counts the
/// bytes it read from each run's journal, through any call that hands bytes over, including from
/// many processes reading at once, whose calls the tracer splits. A read that opened or merely tried an ended run's journal, or opened
/// other runs' than the live ones, is refused, naming them; so is a traced command that failed,
/// a tracer that would not run or left no trace, and a trace with a call it cannot account for.
#[cfg(target_os = "linux")]
#[test]
fn the_host_view_measurement_counts_the_journals_a_traced_read_opened() {
    use std::os::unix::fs::PermissionsExt;

    let dir = scratch("host-view-trace");
    let journal = |run: &str| dir.join(run).join("events.jsonl");
    for (run, body) in [("live-0", "a live record\n"), ("old", "an ended record\n")] {
        std::fs::create_dir_all(dir.join(run)).expect("a run root");
        std::fs::write(journal(run), body).expect("a journal");
    }
    std::fs::write(dir.join("other.txt"), "not a journal\n").expect("a file");
    let live_bytes = "a live record\n".len() as u64;
    let unreadable = |yes: bool| {
        std::fs::set_permissions(
            journal("old"),
            std::fs::Permissions::from_mode(if yes { 0o000 } else { 0o644 }),
        )
        .expect("the ended journal's mode");
    };

    // Steady: the live journal read, the ended one never reached.
    let steady = traced_opens(&dir, "cat live-0/events.jsonl other.txt", &[]);
    assert_eq!(
        steady["opened"],
        serde_json::json!({"live-0": live_bytes}),
        "{steady}"
    );
    assert_eq!(
        steady["steady"],
        serde_json::json!({"ended_journal_bytes_opened": 0, "runs_opened": ["live-0"]}),
        "{steady}"
    );

    // A journal opened by a path relative to its own run root is that run's.
    let relative = traced_opens(&dir, "cd live-0 && cat events.jsonl", &[]);
    assert_eq!(
        relative["opened"],
        serde_json::json!({"live-0": live_bytes}),
        "{relative}"
    );

    // A journal under a name the tracer had to escape cannot be read back to its run: refused.
    std::fs::create_dir_all(dir.join("we\u{1}ird")).expect("a run root");
    std::fs::write(dir.join("we\u{1}ird/events.jsonl"), "x\n").expect("a journal");
    let escaped = traced_opens(&dir, "cat we*ird/events.jsonl", &[]);
    assert!(
        escaped["error"].as_str().is_some_and(
            |error| error.contains("a journal path strace escaped cannot be read back")
        ),
        "{escaped}"
    );

    // Twenty readers at once: every byte each read is counted, whichever calls the tracer split.
    let many = traced_opens(
        &dir,
        "for i in $(seq 20); do cat live-0/events.jsonl & done; wait",
        &[],
    );
    assert_eq!(
        many["opened"],
        serde_json::json!({"live-0": 20 * live_bytes}),
        "{many}"
    );

    // An ended journal tried and refused by its mode is refused, as is one opened and read.
    unreadable(true);
    let tried = traced_opens(
        &dir,
        "cat live-0/events.jsonl; cat old/events.jsonl 2>/dev/null; true",
        &[],
    );
    assert_eq!(tried["refused"], serde_json::json!(["old"]), "{tried}");
    assert!(
        tried["error"]
            .as_str()
            .is_some_and(|error| error.contains("tried to open ended runs' journals: old")),
        "{tried}"
    );
    unreadable(false);
    let read = traced_opens(&dir, "cat live-0/events.jsonl old/events.jsonl", &[]);
    assert_eq!(
        read["opened"]["old"],
        serde_json::json!("an ended record\n".len()),
        "{read}"
    );
    assert!(
        read["error"]
            .as_str()
            .is_some_and(|error| error.contains("ended runs' journals: old")),
        "{read}"
    );

    // A read that opened no live journal is not the live runs' read.
    let none = traced_opens(&dir, "cat other.txt", &[]);
    assert!(
        none["error"].as_str().is_some_and(
            |error| error.contains("opened the journals of no run, not the live runs live-0")
        ),
        "{none}"
    );

    // Every call that hands over a file's bytes counts as a `read` does, whichever the reader
    // chose: uutils `cat`, Ubuntu 26.04's, reaches a pipe through `splice` alone.
    let traced_call = |call: &str| {
        traced_opens(
            &dir,
            &format!(
                "python3 -I -c \"import os, mmap; f = os.open('live-0/events.jsonl', os.O_RDONLY); \
                 r, w = os.pipe(); {call}\""
            ),
            &[],
        )
    };
    for call in [
        "os.pread(f, 64, 0)",
        "os.readv(f, [bytearray(64)])",
        "os.preadv(f, [bytearray(64)], 0)",
        "os.splice(f, w, 64)",
        "os.sendfile(w, f, 0, 64)",
        "os.copy_file_range(f, os.open('copied.out', os.O_WRONLY | os.O_CREAT), 64)",
    ] {
        let read = traced_call(call);
        assert_eq!(
            read["opened"],
            serde_json::json!({"live-0": live_bytes}),
            "{call}: {read}"
        );
    }

    // A mapped journal is read with no call to count, which is no reading rather than zero.
    let mapped = traced_call("mmap.mmap(f, 0, prot=mmap.PROT_READ).read(64)");
    assert!(
        mapped["error"].as_str().is_some_and(|error| error
            .contains("live-0's journal was mapped, so the bytes read cannot be counted"))
            && mapped.get("opened").is_none(),
        "{mapped}"
    );

    // An open a reader was killed inside has no result to read it by, so it is no observation.
    let fifo = dir.join("live-1");
    std::fs::create_dir_all(&fifo).expect("a run root");
    let made = std::process::Command::new("mkfifo")
        .arg(fifo.join("events.jsonl"))
        .status()
        .expect("mkfifo runs");
    assert!(made.success());
    // Killed once the reader is blocked in the open itself, rather than after a fixed
    // pause a loaded runner can outlast before `cat` reaches it.
    let killed = traced_opens(
        &dir,
        "cat live-1/events.jsonl & p=$!; i=0; \
         until grep -qE 'partner|fifo' /proc/$p/wchan 2>/dev/null || [ $i -ge 3000 ]; \
         do i=$((i+1)); sleep 0.01; done; kill -9 $p; true",
        &[],
    );
    assert!(
        killed["error"]
            .as_str()
            .is_some_and(|error| error.contains("a traced call on live-1's journal has no result")),
        "{killed}"
    );

    // A traced command that failed answers nothing.
    let failed = traced_opens(&dir, "cat live-0/events.jsonl; exit 3", &[]);
    assert!(
        failed["error"]
            .as_str()
            .is_some_and(|error| error.contains("exited 3"))
            && failed["tracer"] == false,
        "{failed}"
    );

    // Neither does a tracer that is not there, one that refuses, one that leaves no trace, or a
    // trace that cannot be what a traced read did. The stand-in tracer writes `FAKE_TRACE`'s
    // file where `-o` asks, or refuses where it names none.
    let fake = dir.join("bin");
    std::fs::create_dir_all(&fake).expect("a bin directory");
    std::fs::write(
        fake.join("strace"),
        "#!/bin/sh\n[ -n \"$FAKE_TRACE\" ] || { echo 'strace: ptrace refused' >&2; exit 1; }\n\
         while [ \"$1\" != -o ]; do shift; done\n\
         [ \"$FAKE_TRACE\" = none ] || cp \"$FAKE_TRACE\" \"$2\"\n",
    )
    .expect("a stand-in tracer");
    std::fs::set_permissions(fake.join("strace"), std::fs::Permissions::from_mode(0o755))
        .expect("executable");
    let path = format!(
        "{}:{}",
        fake.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let absent = traced_opens(
        &dir,
        "true",
        &[("PATH", dir.join("nothing").display().to_string())],
    );
    assert!(
        absent["error"]
            .as_str()
            .is_some_and(|error| error.contains("`strace` could not run"))
            && absent["tracer"] == true,
        "{absent}"
    );
    let refused = traced_opens(&dir, "true", &[("PATH", path.clone())]);
    assert!(
        refused["error"]
            .as_str()
            .is_some_and(|error| error.contains("exited 1: strace: ptrace refused"))
            && refused["tracer"] == true,
        "{refused}"
    );
    let open = "1 openat(AT_FDCWD</r>, \"live-0/events.jsonl\", O_RDONLY";
    for (name, trace, says) in [
        ("none", None, "the tracer left no trace"),
        (
            "unannotated",
            Some("1 openat(AT_FDCWD, \"live-0/events.jsonl\", O_RDONLY) = 3\n".to_owned()),
            "a traced call names a journal unreadably",
        ),
        (
            "no-open",
            Some("1 read(0</dev/null>, \"\", 64) = 0\n".to_owned()),
            "recorded no open",
        ),
        (
            "orphan",
            Some(format!("{open}) = 3\n2 <... read resumed>\"x\", 64) = 1\n")),
            "a call resumed that never began",
        ),
        (
            "cut",
            Some(format!("{open} <unfinished ...>\n")),
            "a traced call on a journal never finished",
        ),
        (
            "threadless",
            Some(format!(
                "{open}) = 3\nopenat(AT_FDCWD</r>, \"other.txt\", O_RDONLY) = 4\n"
            )),
            "a traced line names no thread",
        ),
    ] {
        let fixture = match trace {
            Some(trace) => {
                let file = dir.join(format!("{name}.trace"));
                std::fs::write(&file, trace).expect("a trace");
                file.display().to_string()
            }
            None => "none".to_owned(),
        };
        let answered = traced_opens(
            &dir,
            "true",
            &[("PATH", path.clone()), ("FAKE_TRACE", fixture)],
        );
        assert!(
            answered["error"]
                .as_str()
                .is_some_and(|error| error.contains(says)),
            "{name}: {answered}"
        );
    }

    // `strace` pads a thread's id to five columns (`%-5u`), so on a host whose pids are short —
    // a fresh CI runner's — a line reads `812   openat(`. Written as `strace -f -o` writes
    // it for pids 812 and 9041, one call split across them, it is still the live run's read.
    let short = dir.join("short-pids.trace");
    std::fs::write(
        &short,
        "812   openat(AT_FDCWD</r>, \"/r/live-0/events.jsonl\", O_RDONLY|O_CLOEXEC <unfinished ...>\n\
         9041  openat(AT_FDCWD</r>, \"/r/other.txt\", O_RDONLY|O_CLOEXEC) = 4</r/other.txt>\n\
         812   <... openat resumed>) = 3</r/live-0/events.jsonl>\n\
         812   read(3</r/live-0/events.jsonl>, \"a live record\\n\", 8192) = 14\n\
         812   read(3</r/live-0/events.jsonl>, \"\", 8192) = 0\n",
    )
    .expect("a trace");
    let padded = traced_opens(
        &dir,
        "true",
        &[
            ("PATH", path.clone()),
            ("FAKE_TRACE", short.display().to_string()),
        ],
    );
    assert_eq!(
        padded["steady"],
        serde_json::json!({"ended_journal_bytes_opened": 0, "runs_opened": ["live-0"]}),
        "{padded}"
    );
    assert_eq!(
        padded["opened"],
        serde_json::json!({"live-0": live_bytes}),
        "{padded}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// The strip guard reads the binary itself, so a debug build passed for the release one is
/// named as what it is and the reporter refuses its record. A guard, not provenance: that is
/// the step the record names as having built the binary.
#[cfg(target_os = "linux")]
#[test]
fn the_host_view_strip_guard_reads_the_binary() {
    let dir = scratch("host-view-build");
    let guard = |binary: &std::path::Path| -> String {
        let read = std::process::Command::new("node")
            .args(["--input-type=module", "-e"])
            .arg(format!(
                "import {{ stripGuardOf }} from {:?}; console.log(stripGuardOf(process.argv[1]))",
                root()
                    .join("scripts/host-view-budget.mjs")
                    .display()
                    .to_string()
            ))
            .arg(binary)
            .output()
            .expect("node reads the strip guard");
        assert!(
            read.status.success(),
            "{}",
            String::from_utf8_lossy(&read.stderr)
        );
        String::from_utf8_lossy(&read.stdout).trim().to_owned()
    };
    let debug = std::path::Path::new(env!("CARGO_BIN_EXE_onepipeline"));
    assert_eq!(guard(debug), "unstripped");
    // Stripped as the release profile's `strip = true` leaves it.
    let stripped = dir.join("onepipeline");
    std::fs::copy(debug, &stripped).expect("a copy of the binary");
    let strip = std::process::Command::new("strip")
        .arg(&stripped)
        .status()
        .expect("binutils' strip runs");
    assert!(strip.success());
    assert_eq!(guard(&stripped), "stripped");
    let script = dir.join("onepipeline.sh");
    std::fs::write(&script, "#!/bin/sh\n").expect("a script");
    assert_eq!(guard(&script), "not an ELF executable");

    // A section table that does not hold together is refused, never read past.
    let elf = std::fs::read(&stripped).expect("the stripped binary reads");
    let le64 = |at: usize| u64::from_le_bytes(elf[at..at + 8].try_into().expect("8 bytes"));
    let table = usize::try_from(le64(0x28)).expect("an offset");
    let strings = table + 64 * usize::from(u16::from_le_bytes([elf[0x3e], elf[0x3f]]));
    let past_end = (elf.len() as u64 + 1).to_le_bytes();
    let malformed: [(&str, usize, &[u8]); 5] = [
        ("section header size", 0x3a, &[32, 0]),
        ("string-table index", 0x3e, &[0xff, 0xff]),
        ("section table offset", 0x28, &past_end),
        ("string-table extent", strings + 0x20, &past_end),
        ("section name", table + 64, &[0xff, 0xff, 0xff, 0x7f]),
    ];
    for (what, at, bytes) in malformed {
        let mut broken = elf.clone();
        broken[at..at + bytes.len()].copy_from_slice(bytes);
        let path = dir.join("malformed");
        std::fs::write(&path, &broken).expect("a malformed copy");
        assert_eq!(guard(&path), "not an ELF executable", "a malformed {what}");
    }

    // And a record of the unstripped build is one the reporter refuses.
    let record = dir.join("target/budget-records/host-view.json");
    std::fs::create_dir_all(record.parent().expect("a parent")).expect("the record's directory");
    let mut held = host_view_record();
    held["steady"]["strip_guard"] = serde_json::json!("unstripped");
    std::fs::write(&record, held.to_string()).expect("a record");
    let result = dir.join("result.json");
    let refused = host_view_report(&dir, Some(&result));
    assert!(!refused.status.success());
    assert!(
        String::from_utf8_lossy(&refused.stderr).contains("steady.strip_guard must be stripped")
    );
}

/// CreateProcess searches the Windows system directory before PATH, where
/// bash.exe can be the WSL launcher. Resolve the POSIX shell explicitly, as
/// tests/linked_engines.rs does, so the script supplies the exit and streams.
/// https://learn.microsoft.com/en-us/windows/win32/api/processthreadsapi/nf-processthreadsapi-createprocessw
fn budget_bash_on(path: &std::ffi::OsStr, system_root: Option<&std::ffi::OsStr>) -> PathBuf {
    let windows_dir = system_root.map(|root| root.to_string_lossy().to_lowercase());
    std::env::split_paths(path)
        .filter(|dir| {
            windows_dir.as_ref().is_none_or(|root| {
                !dir.to_string_lossy()
                    .to_lowercase()
                    .starts_with(root.as_str())
            })
        })
        .flat_map(|dir| ["bash", "bash.exe"].map(|name| dir.join(name)))
        .find(|candidate| candidate.is_file())
        .expect("a bash on PATH outside the Windows system directory runs the budget script")
}

fn settlement_budget_without_result(bash: &std::path::Path) -> std::process::Output {
    std::process::Command::new(bash)
        .current_dir(root())
        .arg("scripts/settlement-latency-budget.sh")
        .env_remove("ONEBUDGETSPEC_RESULT")
        .output()
        .expect("the real measurement command runs")
}

/// Impose CreateProcessW's system-directory precedence with a real launcher
/// refusing before the script, then drive the real budget script with the
/// explicitly resolved shell. No native Windows installation is required.
#[cfg(unix)]
#[test]
fn the_budget_script_runs_with_a_system_bash_launcher_present() {
    use std::os::unix::fs::PermissionsExt;
    let dir = scratch("settlement-system-bash");
    let system = dir.join("Windows/System32");
    let shell = dir.join("git/bin");
    std::fs::create_dir_all(&system).unwrap();
    std::fs::create_dir_all(&shell).unwrap();
    let launcher = system.join("bash");
    std::fs::write(
        &launcher,
        "#!/bin/sh\necho 'Windows Subsystem for Linux has no installed distributions.'\nexit 1\n",
    )
    .unwrap();
    std::fs::set_permissions(&launcher, std::fs::Permissions::from_mode(0o755)).unwrap();
    let real = budget_bash_on(&std::env::var_os("PATH").unwrap_or_default(), None);
    std::os::unix::fs::symlink(real, shell.join("bash")).unwrap();
    let refused = settlement_budget_without_result(&launcher);
    assert_eq!(refused.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&refused.stdout).contains("no installed distributions"));
    let path = std::env::join_paths([system, shell]).unwrap();
    let selected = budget_bash_on(&path, Some(dir.join("Windows").as_os_str()));
    let output = settlement_budget_without_result(&selected);
    assert_eq!(
        output.status.code(),
        Some(2),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(String::from_utf8_lossy(&output.stderr).contains("ONEBUDGETSPEC_RESULT is not set"));
    std::fs::remove_dir_all(dir).unwrap();
}

/// The settlement's original 1000 ms bound remains a reported, gated budget.
#[test]
fn the_settlement_latency_budget_uses_the_journeys_journal_stamps() {
    let loaded = onebudgetspec_core::load(&[root().join("budgets.yaml")], false)
        .expect("the budget file loads under the pinned checker");
    let budget = loaded
        .files()
        .iter()
        .flat_map(|file| &file.contents.budgets)
        .find(|budget| budget.id == "settlement-readability-latency")
        .expect("the settlement latency remains registered");
    assert_eq!(budget.measure, Measure::Reported);
    assert_eq!(budget.unit, "milliseconds");
    assert_eq!(budget.direction, Direction::Max);
    assert!((budget.threshold - 1000.0).abs() < f64::EPSILON);
    assert_eq!(budget.command, ["just", "settlement-latency-budget"]);
    let journey = std::fs::read_to_string(root().join("tests/e2e/loopcost.rs"))
        .expect("the measurement journey");
    assert!(journey.contains(
        "#[test]\nfn the_settlement_readability_latency_is_reported_from_its_journal_stamps()"
    ));
    let bash = budget_bash_on(
        &std::env::var_os("PATH").unwrap_or_default(),
        std::env::var_os("SystemRoot").as_deref(),
    );
    let output = settlement_budget_without_result(&bash);
    assert_eq!(
        output.status.code(),
        Some(2),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(String::from_utf8_lossy(&output.stderr).contains("ONEBUDGETSPEC_RESULT is not set"));
}

/// The script is the real subprocess under test; its external producer stands
/// in only for failure to produce an output, as the existing Linear command test does.
#[cfg(unix)]
#[test]
fn the_settlement_budget_command_refuses_a_missing_result_and_propagates_failures() {
    let dir = scratch("settlement-script-results");
    let script = "scripts/settlement-latency-budget.sh";
    let result = dir.join("result.json");
    let silent = command_for(script, "settlement-silent", "exit 0", Some(&result));
    assert_eq!(silent.status.code(), Some(1));
    let detail = String::from_utf8_lossy(&silent.stderr);
    assert!(
        detail.contains("wrote no measured budget result"),
        "{detail}"
    );
    assert!(
        detail.contains("verify ONEBUDGETSPEC_RESULT reaches the test process"),
        "{detail}"
    );
    let failed = command_for(script, "settlement-failed", "exit 7", Some(&result));
    assert_eq!(failed.status.code(), Some(7));
    let wrote = command_for(
        script,
        "settlement-wrote",
        r#"[ "$1" = test-e2e ] && [ "$2" = 'test(=loopcost::the_settlement_readability_latency_is_reported_from_its_journal_stamps)' ] && [ $# -eq 2 ] && printf '{"value":43,"detail":"journal stamps"}' > "$ONEBUDGETSPEC_RESULT""#,
        Some(&result),
    );
    assert_eq!(
        wrote.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&wrote.stderr)
    );
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(
            &std::fs::read_to_string(result).expect("the result")
        )
        .expect("the reported measurement")["value"],
        43
    );
    std::fs::remove_dir_all(dir).expect("the command fixture is removed");
}

/// The three store-operation budgets, each as `budgets.yaml` registers it with the workload it
/// states: reported in store operations by the one reporter off the records the e2e tier's
/// store journeys leave — records the tier declares among its outputs — naming no backend, and
/// with the Linear request budget they replace gone.
#[test]
fn the_budgets_file_registers_the_store_operation_budgets() {
    let loaded = onebudgetspec_core::load(&[root().join("budgets.yaml")], false)
        .unwrap_or_else(|error| panic!("budgets.yaml does not load: {error}"));
    let budgets: Vec<_> = loaded
        .files()
        .iter()
        .flat_map(|file| &file.contents.budgets)
        .collect();
    assert!(
        budgets
            .iter()
            .all(|budget| budget.id != "linear-requests-per-writeback-settlement"),
        "the Linear request budget is still registered"
    );
    let journeys =
        std::fs::read_to_string(root().join("tests/e2e/store.rs")).expect("the journeys read");
    let reporter = std::fs::read_to_string(root().join("scripts/store-operations-budget.mjs"))
        .expect("the reporter reads");
    for (id, threshold, workload) in [
        (
            "source-hold-store-operations-per-hour",
            5.0,
            &[
                "20-task plan",
                "3 tasks each with one opaque edge",
                "a reset 30 minutes out during the first half hour and none during the second",
                "ONEPIPELINE_SOURCE_POLL_SECONDS=1",
            ][..],
        ),
        (
            "store-operations-per-dispatch",
            1.0,
            &["20-task plan", "no holds", "20 dispatches counted"][..],
        ),
        (
            "store-operations-per-settlement",
            1.0,
            &["five consecutive settlement write-backs including the first"][..],
        ),
    ] {
        let budget = budgets
            .iter()
            .find(|budget| budget.id == id)
            .unwrap_or_else(|| panic!("budgets.yaml registers no {id}"));
        assert_eq!(budget.measure, Measure::Reported, "{id}");
        assert_eq!(budget.unit, "operations", "{id}");
        assert_eq!(budget.direction, Direction::Max, "{id}");
        assert!(
            (budget.threshold - threshold).abs() < f64::EPSILON,
            "{id}: {}",
            budget.threshold
        );
        assert_eq!(
            budget.command,
            [
                "node".to_owned(),
                "scripts/store-operations-budget.mjs".to_owned(),
                format!("target/budget-records/store-operations/{id}.json"),
            ],
            "{id}'s command is not the committed reporter"
        );
        assert!(budget.labels.is_empty(), "{id}: {:?}", budget.labels);
        // A folded scalar: its lines are joined by single spaces.
        let description = budget.description.as_deref().unwrap_or_default();
        for said in workload {
            assert!(
                description.contains(said),
                "{id} does not state its workload {said:?}: {description}"
            );
        }
        let lower = description.to_lowercase();
        for backend in ["linear", "github", "jira"] {
            assert!(!lower.contains(backend), "{id} names the backend {backend}");
        }
        assert!(
            reporter.contains(&format!("\"{id}\":")),
            "the reporter knows no {id}"
        );
    }
    for journey in [
        "a_held_hour_asks_the_store_what_its_reset_and_backoff_schedule_and_nothing_more",
        "each_dispatch_and_settlement_of_a_twenty_task_run_records_the_store_operations_it_asked_for",
    ] {
        assert!(
            journeys.contains(&format!("#[test]\nfn {journey}()")),
            "tests/e2e/store.rs holds no journey {journey}"
        );
        assert!(
            reporter.contains(&format!("store::{journey}")),
            "the reporter names another journey than {journey}"
        );
    }
    let records = "target/budget-records/store-operations";
    assert!(reporter.contains(&format!("const directory = \"{records}\";")));
    assert!(journeys.contains(&format!(
        "const STORE_OPERATIONS_RECORDS: &str = \"{records}\";"
    )));
    let e2e: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(root().join("tests/e2e/project.json"))
            .expect("tests/e2e/project.json"),
    )
    .expect("tests/e2e/project.json parses");
    assert!(
        e2e["targets"]["test"]["outputs"]
            .as_array()
            .expect("the e2e tier names its outputs")
            .contains(&serde_json::json!(format!(
                "{{workspaceRoot}}/{records}/*.json"
            ))),
        "the e2e tier's outputs leave out the {records}/*.json records its budget reads"
    );
    let project: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(root().join("project.json")).expect("project.json"),
    )
    .expect("project.json parses");
    assert!(project["targets"]["budgets"]["inputs"]
        .as_array()
        .expect("the budgets target names its inputs")
        .contains(&serde_json::json!(
            "{workspaceRoot}/scripts/store-operations-budget.mjs"
        )));
}

/// The store-operation reporter, run from `cwd` for `budget`, the result going to `result`
/// when one is named.
#[cfg(unix)]
fn store_operations_report(
    cwd: &std::path::Path,
    budget: Option<&str>,
    result: Option<&std::path::Path>,
) -> std::process::Output {
    let mut command = std::process::Command::new("node");
    command
        .arg(root().join("scripts/store-operations-budget.mjs"))
        .current_dir(cwd)
        .env_remove("ONEBUDGETSPEC_RESULT")
        .env_remove("ONEBUDGETSPEC_BUDGET_ID");
    if let Some(budget) = budget {
        command.env("ONEBUDGETSPEC_BUDGET_ID", budget);
    }
    if let Some(result) = result {
        command.env("ONEBUDGETSPEC_RESULT", result);
    }
    command.output().expect("node runs the committed reporter")
}

/// The records the store journeys write, shaped as they write them.
#[cfg(unix)]
fn store_operations_records() -> Vec<(&'static str, serde_json::Value)> {
    let pass = |after: u64, by: &str, wait: u64| {
        serde_json::json!({"at_ms": 1_000 + after, "after_launch_ms": after,
            "operations": {"task-dependencies": 1}, "nodes": ["held-1"], "by": by,
            "wait_intervals": wait, "gap_ms": wait * 1_000 + 200})
    };
    let attempts = serde_json::json!([
        {"projection_at": "2026-10-24T14:12:44.069Z", "items": 20,
         "shared": {"end-command": 1, "project-metadata-set": 1}},
        {"projection_at": "2026-10-24T14:12:45.037Z", "items": 4, "shared": {"end-command": 1}},
    ]);
    let one = |node: String| serde_json::json!({"node": node, "operations": {"task-update": 1}, "total": 1});
    let mut dispatches: Vec<serde_json::Value> =
        (1..=20).map(|i| one(format!("task-{i:02}"))).collect();
    dispatches[7] = serde_json::json!({"node": "task-08",
        "operations": {"task-update": 1, "task": 1}, "total": 2});
    vec![
        (
            "source-hold-store-operations-per-hour",
            serde_json::json!({
                "schema_version": 1, "budget": "source-hold-store-operations-per-hour",
                "workload": {"tasks": 20, "held_nodes": 3, "private_sources": 1,
                    "poll_seconds": 1, "hour_intervals": 60, "reset_after_intervals": 30},
                "launched_at_ms": 1_000, "window": {"from_ms": 3_000, "to_ms": 61_000},
                "first_after_hour_ms": 64_000,
                "passes": [pass(31_000, "reset", 1), pass(32_200, "backoff", 2),
                    pass(34_400, "backoff", 4), pass(38_600, "backoff", 8),
                    pass(46_800, "backoff", 16)],
                "operations": {"task-dependencies": 5}, "per_source": {"vault": 5},
                "per_node": {"held-1": 5, "held-2": 0, "held-3": 0},
                "fixed_interval": {"basis": "arithmetic", "interval_s": 1, "passes": 60,
                    "held_nodes": 3, "operations": 180},
                "total": 5,
            }),
        ),
        (
            "store-operations-per-dispatch",
            serde_json::json!({
                "schema_version": 1, "budget": "store-operations-per-dispatch",
                "workload": {"tasks": 20, "holds": 0, "concurrency": 4},
                "dispatches": dispatches, "attempts": attempts,
                "launch": {"project": 1, "tasks": 1, "task-dependencies": 20},
                "launch_claim": {"task-update": 20},
            }),
        ),
        (
            "store-operations-per-settlement",
            serde_json::json!({
                "schema_version": 1, "budget": "store-operations-per-settlement",
                "workload": {"tasks": 20, "holds": 0, "concurrency": 4},
                "settlements": (1..=5).map(|i| {
                    let mut settled = one(format!("task-{i:02}"));
                    settled["ordinal"] = serde_json::json!(i);
                    settled
                }).collect::<Vec<_>>(),
                "attempts": attempts,
            }),
        ),
    ]
}

/// The reporter reports each budget from its own record alone: the held hour's total, the
/// costliest dispatch, the costliest of five settlements, each with its detail by kind and the
/// write-back attempts' shared overhead beside it. A record missing, another budget's, or one
/// whose totals do not add up is refused, and so is a run naming no budget or outside the
/// checker — never a value nobody measured.
#[cfg(unix)]
#[test]
fn the_store_operations_reporter_reports_each_budget_from_its_record_alone() {
    let dir = scratch("store-operations-report");
    let records = dir.join("target/budget-records/store-operations");
    std::fs::create_dir_all(&records).expect("the records' directory");
    let stderr =
        |output: &std::process::Output| String::from_utf8_lossy(&output.stderr).into_owned();
    let write = |id: &str, record: &serde_json::Value| {
        std::fs::write(records.join(format!("{id}.json")), record.to_string())
            .expect("a record is staged");
    };
    let result = dir.join("result.json");

    // Nothing recorded yet: refused, naming the journey that records it.
    let missing =
        store_operations_report(&dir, Some("store-operations-per-dispatch"), Some(&result));
    assert_eq!(missing.status.code(), Some(1), "{}", stderr(&missing));
    assert!(
        stderr(&missing).contains("missing")
            && stderr(&missing).contains("each_dispatch_and_settlement_of_a_twenty_task_run"),
        "{}",
        stderr(&missing)
    );

    for (id, record) in store_operations_records() {
        write(id, &record);
    }
    for (id, value, said) in [
        (
            "source-hold-store-operations-per-hour",
            5.0,
            "1 re-read at a reset and 4 on backoff; per source vault 5",
        ),
        (
            "store-operations-per-dispatch",
            2.0,
            "2 write-back attempts spent end-command 2, project-metadata-set 1",
        ),
        (
            "store-operations-per-settlement",
            1.0,
            "the run's first settlement 1, then 1, 1, 1, 1",
        ),
    ] {
        let _ = std::fs::remove_file(&result);
        let reported = store_operations_report(&dir, Some(id), Some(&result));
        assert_eq!(
            reported.status.code(),
            Some(0),
            "{id}: {}",
            stderr(&reported)
        );
        let written: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&result).expect("the result is written"))
                .expect("the result is JSON");
        assert_eq!(written["value"].as_f64(), Some(value), "{id}: {written}");
        let detail = written["detail"].as_str().expect("a detail");
        assert!(detail.contains(said), "{id}: {detail}");
    }

    // Refused: another budget's record, totals that do not add up, no budget named, and a
    // run outside the checker.
    let records_of = store_operations_records();
    let mut foreign = records_of[1].1.clone();
    foreign["budget"] = serde_json::json!("store-operations-per-settlement");
    write("store-operations-per-dispatch", &foreign);
    let refused =
        store_operations_report(&dir, Some("store-operations-per-dispatch"), Some(&result));
    assert_eq!(refused.status.code(), Some(1), "{}", stderr(&refused));
    assert!(
        stderr(&refused).contains("not store-operations-per-dispatch's"),
        "{}",
        stderr(&refused)
    );
    let mut unsummed = records_of[0].1.clone();
    unsummed["total"] = serde_json::json!(4);
    write("source-hold-store-operations-per-hour", &unsummed);
    let refused = store_operations_report(
        &dir,
        Some("source-hold-store-operations-per-hour"),
        Some(&result),
    );
    assert_eq!(refused.status.code(), Some(1), "{}", stderr(&refused));
    assert!(
        stderr(&refused).contains("total is not the sum"),
        "{}",
        stderr(&refused)
    );
    // A figure taken at another workload, a per-node split that does not add up, and a
    // fixed-interval comparison whose arithmetic does not hold are each refused by name.
    for (path, value, said) in [
        (
            "/workload/held_nodes",
            serde_json::json!(2),
            "workload.held_nodes is 2",
        ),
        (
            "/per_node/held-2",
            serde_json::json!(1),
            "per_node does not sum to total",
        ),
        (
            "/fixed_interval/operations",
            serde_json::json!(170),
            "not its passes times its held nodes",
        ),
        (
            "/passes",
            serde_json::json!([]),
            "passes must list the hour's re-reads",
        ),
        (
            "/per_source",
            serde_json::json!({"vault": 3, "archive": 2}),
            "must name the workload's 1 private source",
        ),
        (
            "/first_after_hour_ms",
            serde_json::json!(60_000),
            "first_after_hour_ms must fall after the hour",
        ),
    ] {
        let mut wrong = records_of[0].1.clone();
        *wrong.pointer_mut(path).expect("a field of the record") = value;
        write("source-hold-store-operations-per-hour", &wrong);
        let refused = store_operations_report(
            &dir,
            Some("source-hold-store-operations-per-hour"),
            Some(&result),
        );
        assert_eq!(refused.status.code(), Some(1), "{}", stderr(&refused));
        assert!(
            stderr(&refused).contains(said),
            "{path}: {}",
            stderr(&refused)
        );
    }
    let mut repeated = records_of[1].1.clone();
    repeated["dispatches"][1]["node"] = serde_json::json!("task-01");
    write("store-operations-per-dispatch", &repeated);
    let refused =
        store_operations_report(&dir, Some("store-operations-per-dispatch"), Some(&result));
    assert_eq!(refused.status.code(), Some(1), "{}", stderr(&refused));
    assert!(
        stderr(&refused).contains("dispatches names a node more than once"),
        "{}",
        stderr(&refused)
    );
    let mut elsewhere = records_of[2].1.clone();
    elsewhere["workload"]["tasks"] = serde_json::json!(5);
    write("store-operations-per-settlement", &elsewhere);
    let refused =
        store_operations_report(&dir, Some("store-operations-per-settlement"), Some(&result));
    assert_eq!(refused.status.code(), Some(1), "{}", stderr(&refused));
    assert!(
        stderr(&refused).contains("workload.tasks is 5"),
        "{}",
        stderr(&refused)
    );
    // A name the reporters' object only inherits is no budget either.
    let inherited = store_operations_report(&dir, Some("constructor"), Some(&result));
    assert_eq!(inherited.status.code(), Some(1), "{}", stderr(&inherited));
    assert!(
        stderr(&inherited).contains("\"constructor\" names none of"),
        "{}",
        stderr(&inherited)
    );
    let unnamed = store_operations_report(&dir, None, Some(&result));
    assert_eq!(unnamed.status.code(), Some(1), "{}", stderr(&unnamed));
    assert!(
        stderr(&unnamed).contains("ONEBUDGETSPEC_BUDGET_ID"),
        "{}",
        stderr(&unnamed)
    );
    write("store-operations-per-settlement", &records_of[2].1);
    let outside = store_operations_report(&dir, Some("store-operations-per-settlement"), None);
    assert_eq!(outside.status.code(), Some(1), "{}", stderr(&outside));
    assert!(
        stderr(&outside).contains("ONEBUDGETSPEC_RESULT is missing"),
        "{}",
        stderr(&outside)
    );
    // A result that cannot be written is a failure, never a value reported elsewhere.
    let unwritable = dir.join("absent/result.json");
    let unwritten = store_operations_report(
        &dir,
        Some("store-operations-per-settlement"),
        Some(&unwritable),
    );
    assert_eq!(unwritten.status.code(), Some(1), "{}", stderr(&unwritten));
    assert!(
        stderr(&unwritten).contains("ENOENT"),
        "{}",
        stderr(&unwritten)
    );
    assert!(!unwritable.exists(), "a result was written");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Every record the reporter cannot vouch for is refused, naming what is wrong and reporting
/// nothing: a count that is not one, an operation map that is not one, an hour that is not the
/// workload's, a dispatch or settlement list that is not the run's, a file that cannot be read,
/// is not JSON, or is of another schema.
#[cfg(unix)]
#[test]
fn the_store_operations_reporter_refuses_every_record_it_cannot_vouch_for() {
    type Mutation = fn(&mut serde_json::Value);
    let dir = scratch("store-operations-refusals");
    let records = dir.join("target/budget-records/store-operations");
    std::fs::create_dir_all(&records).expect("the records' directory");
    let result = dir.join("result.json");
    let staged = store_operations_records();
    let cases: Vec<(usize, Mutation, &str)> = vec![
        (
            0,
            |r| r["total"] = serde_json::json!(-1),
            "total must be a nonnegative integer",
        ),
        (
            0,
            |r| r["passes"][0]["operations"] = serde_json::json!([]),
            "must map each operation kind",
        ),
        (
            0,
            |r| r["window"]["to_ms"] = serde_json::json!(50_000),
            "window.to_ms is not an hour",
        ),
        (
            0,
            |r| r["window"]["from_ms"] = serde_json::json!(70_000),
            "window.from_ms must fall",
        ),
        (
            0,
            |r| r["passes"][1]["by"] = serde_json::json!("other"),
            "by must be reset or backoff",
        ),
        (
            0,
            |r| r["passes"][0]["by"] = serde_json::json!("backoff"),
            "first re-read must be at the reset",
        ),
        (
            0,
            |r| r["passes"][0]["at_ms"] = serde_json::json!(100_000),
            "falls outside the hour",
        ),
        (
            0,
            |r| r["passes"][0]["after_launch_ms"] = serde_json::json!(5),
            "is not its instant less the launch",
        ),
        (
            0,
            |r| r["fixed_interval"]["basis"] = serde_json::json!("measured"),
            "basis must be arithmetic",
        ),
        (
            0,
            |r| r["window"]["from_ms"] = serde_json::json!(40_000),
            "the reset the launch's read learned of",
        ),
        (
            0,
            |r| r["passes"][1]["gap_ms"] = serde_json::json!(5_000),
            "passes[1].gap_ms is not the time to the re-read after it",
        ),
        (
            0,
            |r| r["passes"][1]["wait_intervals"] = serde_json::json!(4),
            "passes[1].gap_ms is shorter than the wait",
        ),
        (
            0,
            |r| r["passes"][2]["at_ms"] = serde_json::json!(32_000),
            "passes[1] does not come before the re-read after it",
        ),
        (
            0,
            |r| r["per_node"] = serde_json::json!({"held-1": 5}),
            "must name each of the 3 held nodes",
        ),
        (
            0,
            |r| {
                r.as_object_mut().expect("a record").remove("workload");
            },
            "workload is missing",
        ),
        (
            0,
            |r| {
                r.as_object_mut().expect("a record").remove("window");
            },
            "window is missing",
        ),
        (
            0,
            |r| r["per_source"] = serde_json::json!({"vault": 4}),
            "per_source does not sum to total",
        ),
        (
            0,
            |r| {
                r.as_object_mut()
                    .expect("a record")
                    .remove("fixed_interval");
            },
            "fixed_interval is missing",
        ),
        (
            0,
            |r| r["fixed_interval"]["interval_s"] = serde_json::json!(60),
            "interval_s must be the workload's poll interval",
        ),
        (
            0,
            |r| r["fixed_interval"]["passes"] = serde_json::json!(59),
            "must re-read every held node once an interval",
        ),
        (
            0,
            |r| r["fixed_interval"]["held_nodes"] = serde_json::json!(2),
            "must re-read every held node once an interval",
        ),
        (
            1,
            |r| r["dispatches"][0]["node"] = serde_json::json!(""),
            "dispatches[0].node must name a node",
        ),
        (
            2,
            |r| r["settlements"][0]["node"] = serde_json::json!(7),
            "settlements[0].node must name a node",
        ),
        (
            1,
            |r| {
                r["dispatches"].as_array_mut().expect("dispatches").pop();
            },
            "must list the run's 20 dispatches",
        ),
        (
            1,
            |r| r["dispatches"][0]["total"] = serde_json::json!(3),
            "total is not the sum of its operations",
        ),
        (
            1,
            |r| r["attempts"] = serde_json::json!([]),
            "attempts must be a nonempty list",
        ),
        (
            1,
            |r| r["attempts"][0]["items"] = serde_json::json!(-1),
            "items must be a nonnegative integer",
        ),
        (
            1,
            |r| r["launch_claim"] = serde_json::json!([]),
            "must map each operation kind",
        ),
        (
            2,
            |r| {
                r["settlements"].as_array_mut().expect("settlements").pop();
            },
            "must list five consecutive settlements",
        ),
        (
            2,
            |r| r["settlements"][1]["ordinal"] = serde_json::json!(3),
            "ordinal must be 2",
        ),
        (
            2,
            |r| r["settlements"][1]["node"] = serde_json::json!("task-01"),
            "settlements names a node more than once",
        ),
        (
            2,
            |r| r["settlements"][0]["total"] = serde_json::json!(2),
            "total is not the sum of its operations",
        ),
        (
            2,
            |r| r["schema_version"] = serde_json::json!(2),
            "schema_version must be 1",
        ),
    ];
    let stderr =
        |output: &std::process::Output| String::from_utf8_lossy(&output.stderr).into_owned();
    for (index, mutate, said) in cases {
        let (id, record) = &staged[index];
        let mut wrong = record.clone();
        mutate(&mut wrong);
        std::fs::write(records.join(format!("{id}.json")), wrong.to_string()).expect("staged");
        let _ = std::fs::remove_file(&result);
        let refused = store_operations_report(&dir, Some(id), Some(&result));
        assert_eq!(
            refused.status.code(),
            Some(1),
            "{id} {said}: {}",
            stderr(&refused)
        );
        assert!(
            stderr(&refused).contains(said),
            "{id}: wanted {said:?}: {}",
            stderr(&refused)
        );
        assert!(!result.exists(), "{id} {said}: a value was reported");
    }
    // Not JSON, and a record that cannot be read as a file at all.
    let id = "store-operations-per-dispatch";
    let path = records.join(format!("{id}.json"));
    std::fs::write(&path, "{").expect("staged");
    let refused = store_operations_report(&dir, Some(id), Some(&result));
    assert_eq!(refused.status.code(), Some(1), "{}", stderr(&refused));
    assert!(
        stderr(&refused).contains("unreadable:"),
        "{}",
        stderr(&refused)
    );
    std::fs::remove_file(&path).expect("removed");
    std::fs::create_dir(&path).expect("a directory where the record goes");
    let refused = store_operations_report(&dir, Some(id), Some(&result));
    assert_eq!(refused.status.code(), Some(1), "{}", stderr(&refused));
    assert!(
        stderr(&refused).contains("unreadable:"),
        "{}",
        stderr(&refused)
    );
    assert!(!result.exists(), "a value was reported");
    let _ = std::fs::remove_dir_all(&dir);
}

/// `scripts/check-visibility-quota-budget.sh` over a record staged under `cwd`.
#[cfg(unix)]
fn check_visibility_report(
    cwd: &std::path::Path,
    result: Option<&std::path::Path>,
) -> std::process::Output {
    let mut command = std::process::Command::new("bash");
    command
        .arg(root().join("scripts/check-visibility-quota-budget.sh"))
        .current_dir(cwd)
        .env_remove("ONEBUDGETSPEC_RESULT");
    if let Some(result) = result {
        command.env("ONEBUDGETSPEC_RESULT", result);
    }
    command.output().expect("bash runs the committed reporter")
}

/// A record shaped as the workload journey writes it.
#[cfg(unix)]
fn check_visibility_record() -> serde_json::Value {
    serde_json::json!({
        "schema_version": 2,
        "workload": {"changes": 12, "repositories": 3, "followed_changes": 6,
                     "running_checks_per_followed_change": 3, "running_minutes": 20,
                     "held_nodes": 2, "held_hours": 3, "drafted_repositories": 3,
                     "scale": 1000.0},
        "phases": [
            {"phase": "follow", "calls": [
                {"at_ms": 10, "repo": "owner/service", "changes": ["1", "2"],
                 "graphql_points": 1, "rest_requests": 0},
                {"at_ms": 80, "repo": "owner/service", "changes": ["1"],
                 "graphql_points": 1, "rest_requests": 0},
            ]},
            {"phase": "holdup", "calls": [
                {"at_ms": 20, "query": "listing", "graphql_points": 1, "rest_requests": 0},
                {"at_ms": 30, "query": "standings", "graphql_points": 1, "rest_requests": 0},
            ]},
            {"phase": "comments", "calls": [
                {"at_ms": 40, "repo": "owner/service", "changes": ["1", "2"],
                 "graphql_points": 1, "rest_requests": 0},
            ]},
        ],
    })
}

/// The check-visibility reporter charges the record it is handed and reports the follow,
/// holdup and comment reads apart; it refuses a missing record, one that is not the stated workload, a
/// call with no charge, and a run outside the checker.
#[cfg(unix)]
#[test]
fn the_check_visibility_reporter_charges_its_record_and_refuses_what_it_cannot_vouch_for() {
    let dir = scratch("check-visibility-report");
    let records = dir.join("target/budget-records");
    std::fs::create_dir_all(&records).expect("the records' directory");
    let record = records.join("check-visibility-quota.json");
    let result = dir.join("result.json");
    let stderr =
        |output: &std::process::Output| String::from_utf8_lossy(&output.stderr).into_owned();

    let missing = check_visibility_report(&dir, Some(&result));
    assert_eq!(missing.status.code(), Some(1), "{}", stderr(&missing));
    assert!(
        stderr(&missing).contains("missing")
            && stderr(&missing).contains("the_check_visibility_workload_reads_at_its_cadence"),
        "{}",
        stderr(&missing)
    );

    std::fs::write(&record, check_visibility_record().to_string()).expect("a record");
    let reported = check_visibility_report(&dir, Some(&result));
    assert_eq!(reported.status.code(), Some(0), "{}", stderr(&reported));
    let written: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&result).expect("the result is written"))
            .expect("the result is JSON");
    assert_eq!(written["value"].as_f64(), Some(5.0), "{written}");
    let detail = written["detail"].as_str().expect("a detail");
    assert!(
        detail.contains("follow reads: 2 calls, 2 GraphQL points, 0 REST requests")
            && detail.contains("holdup reads: 1 reads in 2 queries, 2 GraphQL points")
            && detail.contains("comment reads: 1 calls, 1 GraphQL points, 0 REST requests"),
        "{detail}"
    );

    // A REST request is charged one unit beside each GraphQL point, in either phase.
    let mut with_rest = check_visibility_record();
    with_rest["phases"][0]["calls"][0]["rest_requests"] = serde_json::json!(2);
    with_rest["phases"][1]["calls"][1]["rest_requests"] = serde_json::json!(3);
    std::fs::write(&record, with_rest.to_string()).expect("a record");
    let reported = check_visibility_report(&dir, Some(&result));
    assert_eq!(reported.status.code(), Some(0), "{}", stderr(&reported));
    let written: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&result).expect("the result is written"))
            .expect("the result is JSON");
    assert_eq!(written["value"].as_f64(), Some(10.0), "{written}");
    let detail = written["detail"].as_str().expect("a detail");
    assert!(
        detail.contains("follow reads: 2 calls, 2 GraphQL points, 2 REST requests")
            && detail
                .contains("holdup reads: 1 reads in 2 queries, 2 GraphQL points, 3 REST requests"),
        "{detail}"
    );

    let mut other = check_visibility_record();
    other["workload"]["changes"] = serde_json::json!(11);
    std::fs::write(&record, other.to_string()).expect("a record");
    let refused = check_visibility_report(&dir, Some(&result));
    assert_eq!(refused.status.code(), Some(1));
    assert!(
        stderr(&refused).contains("workload.changes must be 12"),
        "{}",
        stderr(&refused)
    );

    let mut uncharged = check_visibility_record();
    uncharged["phases"][0]["calls"][0]
        .as_object_mut()
        .expect("a call")
        .remove("graphql_points");
    std::fs::write(&record, uncharged.to_string()).expect("a record");
    let refused = check_visibility_report(&dir, Some(&result));
    assert_eq!(refused.status.code(), Some(1));
    assert!(
        stderr(&refused).contains("graphql_points"),
        "{}",
        stderr(&refused)
    );

    // Every other record it cannot vouch for, each refused naming what is wrong.
    let staged = |change: &dyn Fn(&mut serde_json::Value)| {
        let mut held = check_visibility_record();
        change(&mut held);
        held.to_string()
    };
    for (text, said) in [
        ("{not json".to_owned(), "unreadable"),
        (
            staged(&|held| held["schema_version"] = serde_json::json!(1)),
            "schema_version must be 2",
        ),
        (
            staged(&|held| held["workload"]["extra"] = serde_json::json!(1)),
            "workload names more",
        ),
        (
            staged(&|held| {
                let phases = held["phases"].as_array_mut().expect("phases");
                phases.reverse();
            }),
            "phases must be follow, holdup, comments",
        ),
        (
            staged(&|held| held["phases"][1]["calls"] = serde_json::json!([])),
            "must not be empty",
        ),
        (
            staged(&|held| held["phases"][0]["calls"][0]["rest_requests"] = serde_json::json!(-1)),
            "rest_requests must be a nonnegative integer",
        ),
        (
            staged(&|held| held["phases"][1]["calls"][0]["query"] = serde_json::json!("other")),
            "query must be listing or standings",
        ),
        (
            staged(&|held| {
                held["phases"][0]["calls"][0]
                    .as_object_mut()
                    .expect("a call")
                    .remove("repo");
            }),
            "repo must name the repository read",
        ),
    ] {
        std::fs::write(&record, text).expect("a record");
        let refused = check_visibility_report(&dir, Some(&result));
        assert_eq!(
            refused.status.code(),
            Some(1),
            "{said}: {}",
            stderr(&refused)
        );
        assert!(
            stderr(&refused).contains(said),
            "{said}: {}",
            stderr(&refused)
        );
    }

    // A result it cannot write is a failure that says how to run it.
    std::fs::write(&record, check_visibility_record().to_string()).expect("a record");
    let unwritable = check_visibility_report(&dir, Some(&dir.join("absent/result.json")));
    assert_eq!(unwritable.status.code(), Some(1), "{}", stderr(&unwritable));
    assert!(
        stderr(&unwritable).contains("next:"),
        "{}",
        stderr(&unwritable)
    );

    let outside = check_visibility_report(&dir, None);
    assert_eq!(outside.status.code(), Some(2), "{}", stderr(&outside));
    assert!(stderr(&outside).contains("ONEBUDGETSPEC_RESULT is not set"));
}

/// Both human-item request budgets are registered as their task states them, run the one
/// committed reporter over the record the e2e tier's workload journey writes, and that record is
/// among the outputs of the target the root `budgets` target depends on.
#[test]
fn the_budgets_file_registers_the_human_item_request_budgets() {
    let loaded = onebudgetspec_core::load(&[root().join("budgets.yaml")], false)
        .unwrap_or_else(|error| panic!("budgets.yaml does not load: {error}"));
    let record = "target/budget-records/human-item-write-quota.json";
    for (id, figure, threshold) in [
        ("human-item-add-github-requests", "add", 4.0),
        ("human-item-retry-pass-github-requests", "retry", 6.0),
    ] {
        let budget = loaded
            .files()
            .iter()
            .flat_map(|file| &file.contents.budgets)
            .find(|budget| budget.id == id)
            .unwrap_or_else(|| panic!("budgets.yaml registers {id}"));
        assert_eq!(budget.measure, Measure::Reported, "{id}");
        assert_eq!(budget.unit, "requests", "{id}");
        assert_eq!(budget.direction, Direction::Max, "{id}");
        assert!((budget.threshold - threshold).abs() < f64::EPSILON, "{id}");
        assert_eq!(
            budget.command,
            [
                "node",
                "scripts/human-item-write-quota-budget.mjs",
                record,
                figure
            ],
            "{id}"
        );
        assert!(budget.labels.is_empty(), "{id}: {:?}", budget.labels);
    }
    let journeys = std::fs::read_to_string(root().join("tests/e2e/human_board_projection.rs"))
        .expect("the journeys");
    assert!(journeys.contains(&format!("pub(crate) const RECORD: &str = \"{record}\";")));
    let project: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(root().join("project.json")).expect("project.json"),
    )
    .expect("project.json parses");
    assert!(project["targets"]["budgets"]["inputs"]
        .as_array()
        .expect("the budgets target names its inputs")
        .contains(&serde_json::json!(
            "{workspaceRoot}/scripts/human-item-write-quota-budget.mjs"
        )));
    let e2e: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(root().join("tests/e2e/project.json"))
            .expect("tests/e2e/project.json"),
    )
    .expect("tests/e2e/project.json parses");
    assert!(e2e["targets"]["test"]["outputs"]
        .as_array()
        .expect("the e2e tier names its outputs")
        .contains(&serde_json::json!(format!("{{workspaceRoot}}/{record}"))));
}

/// `scripts/human-item-write-quota-budget.mjs`, reporting `figure` from the record at `record`.
#[cfg(unix)]
fn human_item_report(
    record: &std::path::Path,
    figure: &str,
    result: Option<&std::path::Path>,
) -> std::process::Output {
    let mut command = std::process::Command::new("node");
    command
        .arg(root().join("scripts/human-item-write-quota-budget.mjs"))
        .arg(record)
        .arg(figure)
        .current_dir(root())
        .env_remove("ONEBUDGETSPEC_RESULT");
    if let Some(result) = result {
        command.env("ONEBUDGETSPEC_RESULT", result);
    }
    command.output().expect("node runs the committed reporter")
}

/// A record shaped as the workload journey writes it.
#[cfg(unix)]
fn human_item_record() -> serde_json::Value {
    let step = |step: &str, requests: u64, visibility: &[&str]| {
        serde_json::json!({
            "step": step, "loopback_requests": requests, "plan_reads": 0,
            "board_field_reads": 0, "board_writes": requests, "lookups": 0,
            "tasks_attempted": 1, "earlier_failed_attempts": 0, "boundary_processes": 0,
            "visibility_reads": visibility,
        })
    };
    serde_json::json!({
        "schema_version": 1,
        "workload": {"failed_tasks": 100, "repositories": 10, "declared": "public",
                     "raised_repositories": 3},
        "steps": [
            step("raise", 4, &["repos/owner/r0"]),
            step("question", 7, &[]),
            step("answer", 1, &[]),
            step("pass", 3, &[]),
        ],
    })
}

/// The human-item reporter sums the steps each figure names — the loopback's requests and
/// `onevcs`'s visibility reads — and nothing else; it refuses a missing record, one that is not
/// the stated workload, a step missing a count, an unknown figure, and a run outside the checker.
#[cfg(unix)]
#[test]
fn the_human_item_reporter_sums_its_figures_steps_and_refuses_what_it_cannot_vouch_for() {
    let dir = scratch("human-item-report");
    let record = dir.join("human-item-write-quota.json");
    let result = dir.join("result.json");
    let stderr =
        |output: &std::process::Output| String::from_utf8_lossy(&output.stderr).into_owned();
    let value = |figure: &str| -> serde_json::Value {
        let _ = std::fs::remove_file(&result);
        let reported = human_item_report(&record, figure, Some(&result));
        assert_eq!(reported.status.code(), Some(0), "{}", stderr(&reported));
        serde_json::from_str(&std::fs::read_to_string(&result).expect("the result is written"))
            .expect("the result is JSON")
    };

    let missing = human_item_report(&record, "add", Some(&result));
    assert_eq!(missing.status.code(), Some(1), "{}", stderr(&missing));
    assert!(stderr(&missing).contains("missing"), "{}", stderr(&missing));

    std::fs::write(&record, human_item_record().to_string()).expect("a record");
    // The raise's 4 and its 1 visibility read, and the answer's 1; the question is context.
    let add = value("add");
    assert_eq!(add["value"].as_f64(), Some(6.0), "{add}");
    let detail = add["detail"].as_str().expect("a detail");
    assert!(
        detail.contains("visibility reads repos/owner/r0")
            && detail.contains("context, not charged — question: 7 requests"),
        "{detail}"
    );
    let retry = value("retry");
    assert_eq!(retry["value"].as_f64(), Some(3.0), "{retry}");

    let staged = |change: &dyn Fn(&mut serde_json::Value)| {
        let mut held = human_item_record();
        change(&mut held);
        held.to_string()
    };
    for (text, said) in [
        ("{not json".to_owned(), "unreadable"),
        (
            staged(&|held| held["schema_version"] = serde_json::json!(2)),
            "schema_version must be 1",
        ),
        (
            staged(&|held| {
                held.as_object_mut()
                    .expect("the record")
                    .remove("schema_version");
            }),
            "schema_version must be 1",
        ),
        (
            staged(&|held| held["workload"] = serde_json::json!(null)),
            "workload must be given",
        ),
        (
            staged(&|held| {
                held.as_object_mut().expect("the record").remove("workload");
            }),
            "workload must be given",
        ),
        (
            staged(&|held| held["workload"]["failed_tasks"] = serde_json::json!(99)),
            "workload.failed_tasks must be 100",
        ),
        (
            staged(&|held| held["workload"]["extra"] = serde_json::json!(1)),
            "workload names more",
        ),
        (
            staged(&|held| {
                held["steps"].as_array_mut().expect("steps").reverse();
            }),
            "steps must be raise, question, answer, pass",
        ),
        (
            staged(&|held| held["steps"][0]["step"] = serde_json::json!(["raise"])),
            "steps must be raise, question, answer, pass",
        ),
        (
            staged(&|held| {
                held["steps"][0]
                    .as_object_mut()
                    .expect("a step")
                    .remove("lookups");
            }),
            "steps[0].lookups",
        ),
        (
            staged(&|held| held["steps"][3]["visibility_reads"] = serde_json::json!([""])),
            "steps[3].visibility_reads",
        ),
    ] {
        std::fs::write(&record, text).expect("a record");
        let refused = human_item_report(&record, "add", Some(&result));
        assert_eq!(refused.status.code(), Some(1), "{said}");
        assert!(
            stderr(&refused).contains(said),
            "{said}: {}",
            stderr(&refused)
        );
    }

    // A record that is there and cannot be read is said as unreadable, not missing.
    let directory = dir.join("a-directory-record.json");
    std::fs::create_dir_all(&directory).expect("a directory where the record goes");
    let unreadable = human_item_report(&directory, "add", Some(&result));
    assert_eq!(unreadable.status.code(), Some(1));
    assert!(
        stderr(&unreadable).contains("unreadable: EISDIR"),
        "{}",
        stderr(&unreadable)
    );

    std::fs::write(&record, human_item_record().to_string()).expect("a record");
    for named in ["both", "constructor", "toString"] {
        let unknown = human_item_report(&record, named, Some(&result));
        assert_eq!(unknown.status.code(), Some(1), "{named}");
        assert!(
            stderr(&unknown).contains("add or retry"),
            "{named}: {}",
            stderr(&unknown)
        );
    }
    let outside = human_item_report(&record, "add", None);
    assert_eq!(outside.status.code(), Some(1));
    assert!(
        stderr(&outside).contains("ONEBUDGETSPEC_RESULT is missing"),
        "{}",
        stderr(&outside)
    );
    let _ = std::fs::remove_dir_all(&dir);
}
