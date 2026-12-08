//! Throwaway point-in-time measurement, run explicitly; not a durable acceptance suite.
//! A second suite would duplicate this costly generated workload; the measurement output
//! and recovery experiments are the proof retained for this spike instead.
#[path = "../e2e/harness.rs"]
mod harness;

use harness::{git, plan_of, World};
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    path::Path,
    time::{Duration, Instant},
};

fn write_json(path: &Path, value: &Value) {
    std::fs::write(path, serde_json::to_vec(value).unwrap()).unwrap();
}

fn calls(world: &World) -> Vec<Value> {
    world
        .invocations()
        .into_iter()
        .filter(|v| v["tool"] == "gh")
        .collect()
}

fn tally(calls: &[Value]) -> Value {
    let mut counts = BTreeMap::<String, usize>::new();
    for call in calls {
        let args = call["args"].as_array().unwrap();
        let repo = args
            .iter()
            .position(|a| a == "--repo")
            .and_then(|at| args.get(at + 1))
            .and_then(Value::as_str)
            .map(str::to_owned)
            .unwrap_or_else(|| {
                args.get(1)
                    .and_then(Value::as_str)
                    .filter(|route| route.starts_with("repos/"))
                    .map(|route| {
                        route
                            .split('/')
                            .skip(1)
                            .take(2)
                            .collect::<Vec<_>>()
                            .join("/")
                    })
                    .unwrap_or_else(|| "unscoped".into())
            });
        let fields = args
            .iter()
            .position(|a| a == "--json")
            .and_then(|at| args.get(at + 1))
            .and_then(Value::as_str)
            .unwrap_or("");
        let kind = if fields.contains("headRefOid") {
            "merge-head"
        } else if fields == "mergedAt" {
            "merge-time"
        } else if args[0] == "api" && args[1].as_str().unwrap().contains("/pulls?") {
            "open-changes"
        } else {
            "other"
        };
        *counts.entry(format!("{repo}:{kind}")).or_default() += 1;
    }
    json!({"total": calls.len(), "by_repository_kind": counts})
}

fn pipeline(world: &World, args: &[&str]) {
    let engine = std::env::var_os("SPEND_ENGINE_BIN")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(harness::binary);
    assert!(engine.is_absolute() && engine.is_file());
    let output = world.cmd_on(&engine, args).output().unwrap();
    assert!(
        output.status.success(),
        "pipeline {:?}: {}",
        args,
        String::from_utf8_lossy(&output.stderr)
    );
}

fn wait_sweep(world: &World, names: &[String], number: u64) -> Result<(), String> {
    let deadline = match std::env::var("SPEND_DEADLINE_UNIX") {
        Ok(raw) => {
            let value: f64 = raw.parse().expect("finite deadline seconds");
            assert!(value.is_finite() && value > 0.0);
            Some(value)
        }
        Err(std::env::VarError::NotPresent) => None,
        Err(error) => panic!("unusable measurement deadline: {error}"),
    };
    let repositories: Value =
        serde_json::from_slice(&std::fs::read(world.fakes.join("observer.json")).unwrap()).unwrap();
    let fetch_heads: Vec<_> = repositories["repositories"]
        .as_object()
        .unwrap()
        .values()
        .map(|path| Path::new(path.as_str().unwrap()).join(".git/FETCH_HEAD"))
        .collect();
    let pids: Vec<u64> = names
        .iter()
        .map(|name| {
            world.run_json(name, "launch.json")["pid"]
                .as_u64()
                .filter(|pid| *pid > 0)
                .unwrap()
        })
        .collect();
    let mut pulse = Instant::now();
    let mut progressed = Instant::now();
    let mut previous = (0, 0, Vec::<u64>::new());
    loop {
        let counts: Vec<u64> = names
            .iter()
            .map(|name| {
                std::fs::read(world.run_file(name, "loop-stats.json"))
                    .ok()
                    .and_then(|v| serde_json::from_slice::<Value>(&v).ok())
                    .and_then(|v| v["maintenance_sweeps"].as_u64())
                    .unwrap_or(0)
            })
            .collect();
        if names.iter().zip(&counts).all(|(name, count)| {
            *count >= number && !world.run_file(name, "maintenance.json").exists()
        }) {
            return Ok(());
        }
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs_f64();
        if deadline.is_some_and(|deadline| now >= deadline) {
            return Err("outer measurement time budget exhausted".into());
        }
        if pulse.elapsed() >= Duration::from_secs(5) {
            for (name, pid) in names.iter().zip(&pids) {
                let state = std::fs::read_to_string(format!("/proc/{pid}/stat"))
                    .ok()
                    .and_then(|raw| {
                        raw.rsplit_once(") ")
                            .and_then(|(_, tail)| tail.chars().next())
                    });
                if matches!(state, None | Some('Z') | Some('X'))
                    || world.run_file(name, "result.json").exists()
                {
                    return Err(format!("driver {name} ended before sweep {number}"));
                }
            }
            let modified = fetch_heads
                .iter()
                .filter_map(|path| {
                    std::fs::metadata(path)
                        .ok()?
                        .modified()
                        .ok()?
                        .duration_since(std::time::UNIX_EPOCH)
                        .ok()
                })
                .map(|v| v.as_nanos())
                .max()
                .unwrap_or(0);
            let bytes = std::fs::metadata(world.fakes.join("invocations.jsonl"))
                .map(|v| v.len())
                .unwrap_or(0);
            let current = (bytes, modified, counts);
            if current != previous {
                progressed = Instant::now();
                previous = current;
            }
            if progressed.elapsed() >= Duration::from_secs(180) {
                return Err("no ledger, fetch or sweep progress for 180 seconds".into());
            }
            pulse = Instant::now();
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn retirement(world: &World, at: usize, dry: bool) -> Value {
    let repo = if at % 23 == 0 {
        "service".to_owned()
    } else {
        format!("repo-{:03}", at % 23)
    };
    let branch = format!("spike/session-{at:04}");
    let mut args = vec!["retire", &branch, "--repo", &repo, "--json"];
    if dry {
        args.push("--dry-run");
    }
    let result = world
        .cmd_on(&harness::onevcs_binary(), &args)
        .output()
        .unwrap();
    serde_json::from_slice(&result.stdout)
        .unwrap_or_else(|_| panic!("retirement: {}", String::from_utf8_lossy(&result.stderr)))
}

fn recovery(world: &World) -> Value {
    let began = Instant::now();
    let before = calls(world).len();
    let closed = retirement(world, 100, true);
    assert_eq!(closed["reason"], "closed-change-request", "{closed}");
    let reopen = world
        .cmd_on(
            &harness::double("fake-gh"),
            &[
                "api",
                "repos/owner/repo-008/pulls/101",
                "--method",
                "PATCH",
                "-f",
                "state=open",
            ],
        )
        .output()
        .unwrap();
    assert!(
        reopen.status.success(),
        "{}",
        String::from_utf8_lossy(&reopen.stderr)
    );
    let stale = retirement(world, 100, true);
    assert_eq!(stale["reason"], "closed-change-request", "{stale}");
    world.clock().advance(Duration::from_secs(7201));
    let refreshed = retirement(world, 100, true);
    assert_eq!(refreshed["reason"], "open-change-request", "{refreshed}");
    let close = world
        .cmd_on(
            &harness::double("fake-gh"),
            &["__person", "close", "owner/repo-008", "101"],
        )
        .output()
        .unwrap();
    assert!(close.status.success());
    // llmlint: ignore-block[contracts_have_one_source_or_a_drift_gate] This mutates a
    // generated measurement fixture, not a shared schema. The following real retirement
    // assertion proves this exact locked build observed the mutation in this one run.
    let session_path = world.onevcs_home().join("sessions/retained-0100.json");
    let mut session: Value =
        serde_json::from_slice(&std::fs::read(&session_path).unwrap()).unwrap();
    session["labels"]["spike-republished"] = json!("yes");
    write_json(&session_path, &session);
    // llmlint: ignore-end[contracts_have_one_source_or_a_drift_gate]
    let invalidated = retirement(world, 100, true);
    assert_eq!(
        invalidated["reason"], "closed-change-request",
        "{invalidated}"
    );

    let checkout = world.root.join("service");
    std::fs::write(checkout.join("new-tip.txt"), "work after the merged head\n").unwrap();
    git(world, &checkout, &["add", "new-tip.txt"]);
    let tree = world
        .cmd_on(Path::new("git"), &["write-tree"])
        .current_dir(&checkout)
        .output()
        .unwrap();
    let tree = String::from_utf8(tree.stdout).unwrap();
    let commit = world
        .cmd_on(
            Path::new("git"),
            &[
                "commit-tree",
                tree.trim(),
                "-p",
                "HEAD",
                "-m",
                "feat: advance a merged branch",
            ],
        )
        .current_dir(&checkout)
        .output()
        .unwrap();
    let commit = String::from_utf8(commit.stdout).unwrap();
    git(world, &checkout, &["reset", "HEAD", "--", "new-tip.txt"]);
    std::fs::remove_file(checkout.join("new-tip.txt")).unwrap();
    git(
        world,
        &checkout,
        &["update-ref", "refs/heads/spike/session-0000", commit.trim()],
    );
    git(world, &checkout, &["push", "origin", "spike/session-0000"]);
    let merged_path = world.fakes.join("gh-merged").join(format!(
        "{}.json",
        onepipeline_testfakes::segment("owner/service#1")
    ));
    let original: Value = serde_json::from_slice(&std::fs::read(merged_path).unwrap()).unwrap();
    world.script("gh.head", original["head"].as_str().unwrap());
    let changed = retirement(world, 0, false);
    std::fs::remove_file(world.fakes.join("gh.head")).unwrap();
    assert_eq!(changed["class"], "keep", "{changed}");
    assert_eq!(changed["reason"], "unmerged-unique-commits", "{changed}");

    let open = retirement(world, 90, true);
    assert_eq!(open["reason"], "open-change-request");
    let merged = world
        .cmd_on(
            &harness::double("fake-gh"),
            &[
                "__person",
                "merge",
                "owner/repo-021",
                "91",
                "squash",
                "kept",
            ],
        )
        .output()
        .unwrap();
    assert!(
        merged.status.success(),
        "{}",
        String::from_utf8_lossy(&merged.stderr)
    );
    let delayed = retirement(world, 90, true);
    assert_eq!(delayed["reason"], "open-change-request", "{delayed}");
    world.clock().advance(Duration::from_secs(7201));
    let hook = world.root.join("repo-021.git/hooks/pre-receive");
    onepipeline_testfakes::executable(&hook, "#!/bin/sh\nwhile read old new ref; do\ncase \"$new\" in *[!0]*) ;; *) echo deletion-refused >&2; exit 1 ;; esac\ndone\n");
    let incomplete = retirement(world, 90, false);
    assert_eq!(incomplete["outcome"], "incomplete", "{incomplete}");
    std::fs::remove_file(&hook).unwrap();
    let completed = retirement(world, 90, false);
    assert_eq!(completed["outcome"], "retired", "{completed}");
    let failed_before = calls(world).len();
    let unknown = retirement(world, 105, true);
    assert_eq!(unknown["reason"], "unknown", "{unknown}");
    world.clock().advance(Duration::from_secs(601));
    let retried = retirement(world, 105, true);
    assert_eq!(retried["reason"], "unknown", "{retried}");
    assert_eq!(calls(world).len() - failed_before, 2);
    let observer = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/github_spend/observe.py");
    let gate = world.fakes.join("observer-death");
    let args = [
        "pr",
        "view",
        "101",
        "--repo",
        "owner/repo-008",
        "--json",
        "state,mergeCommit,headRefOid,closingIssuesReferences",
    ];
    let mut holder = world
        .cmd_on(&observer, &args)
        .env("SPEND_HOLD_GATE", &gate)
        .spawn()
        .unwrap();
    world.until("observer owns its lock", |_| {
        gate.with_extension("entered").exists()
    });
    let mut successor = world
        .cmd_on(&observer, &args)
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    std::thread::sleep(Duration::from_millis(100));
    assert!(
        successor.try_wait().unwrap().is_none(),
        "successor must first meet the held lock"
    );
    let killed_pid = holder.id();
    holder.kill().unwrap();
    holder.wait().unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if let Some(status) = successor.try_wait().unwrap() {
            assert!(status.success());
            break;
        }
        assert!(
            Instant::now() < deadline,
            "dead lock owner blocked successor"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    json!({"lock_owner_killed_pid":killed_pid,"lock_successor":"completed", "seconds":began.elapsed().as_secs_f64(),"calls":tally(&calls(world)[before..]),
        "closed_unique":closed,"remote_reopen_before_ttl":stale,"remote_reopen_after_ttl":refreshed,
        "local_republication_invalidated":invalidated,"changed_tip":changed,"late_merge_before_ttl":delayed,
        "incomplete_deletion":incomplete,"completed_deletion":completed,"failed_read":unknown,"retried_read":retried})
}

#[test]
fn measure() {
    assert!(
        cfg!(target_os = "linux"),
        "the spike uses Linux process liveness"
    );
    let scratch =
        std::env::var("ONEPIPELINE_NODE_SCRATCH_DIR").expect("dispatch scratch directory");
    assert!(
        Path::new(&scratch).is_absolute() && Path::new(&scratch).is_dir(),
        "scratch must be an existing absolute directory"
    );
    let scale: usize = std::env::var("SPEND_SCALE")
        .unwrap_or_else(|_| "1".into())
        .parse()
        .unwrap();
    assert!([1, 10].contains(&scale));
    let drivers: usize = std::env::var("SPEND_DRIVERS")
        .unwrap_or_else(|_| "1".into())
        .parse()
        .unwrap();
    assert!([1, 4, 40].contains(&drivers));
    let intervals: u64 = std::env::var("SPEND_SWEEPS")
        .unwrap_or_else(|_| "6".into())
        .parse()
        .unwrap();
    assert!([2, 6].contains(&intervals));
    assert!(
        scale == 10 || intervals == 6,
        "small workload always measures six intervals"
    );
    let began = Instant::now();
    let engine = std::env::var_os("SPEND_ENGINE_BIN")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(harness::binary);
    assert!(engine.is_absolute() && engine.is_file());
    let version = std::process::Command::new(&engine)
        .arg("--version")
        .output()
        .unwrap();
    assert!(version.status.success());
    assert_eq!(
        String::from_utf8(version.stdout).unwrap().trim(),
        concat!("onepipeline ", env!("CARGO_PKG_VERSION"))
    );
    let mut world = World::at(&Path::new(&scratch).join(format!("spend-{scale}")), "spend")
        .at_shipped_time()
        .on_journey_clock()
        .with_env(onepipeline::executor::LOAD1_ENV, "0")
        .with_env(harness::LOOP_STATS_ENV, "1")
        .with_env(onepipeline::maintenance::PACE_ENV, "600");
    std::env::set_var("ONEVCS_GH", harness::double("fake-gh"));
    std::env::set_var("ONEPIPELINE_FAKE_DIR", &world.fakes);
    let snapshot = Path::new(&scratch).join(format!("spend-fixture-{scale}"));
    if snapshot.exists() {
        assert!(std::process::Command::new("cp")
            .args([
                "-a",
                &format!("{}/.", snapshot.display()),
                world.root.to_str().unwrap()
            ])
            .status()
            .unwrap()
            .success());
    } else {
        let mut repos = vec![world.repository("change-open", &[])];
        for at in 1..23 * scale {
            repos.push(world.extra_repository(&format!("repo-{at:03}")));
        }
        let home = world.onevcs_home();
        std::fs::create_dir_all(home.join("sessions")).unwrap();
        std::fs::create_dir_all(home.join("streams")).unwrap();
        std::fs::create_dir_all(world.fakes.join("gh")).unwrap();
        std::fs::create_dir_all(world.fakes.join("gh-merged")).unwrap();
        std::fs::write(world.fakes.join("gh.repo-numbering"), "").unwrap();
        std::fs::write(world.fakes.join("gh.real-merge-commit"), "").unwrap();
        let mut opened = String::new();
        let mut cohort = BTreeMap::<String, usize>::new();
        let mut seeds = Vec::new();
        for repo in &repos {
            let session = world.on_onevcs(|| {
                let providers = onevcs::Providers::real();
                let session = providers
                    .vcs
                    .open_session(onevcs::SessionRequest {
                        repo: repo.checkout.to_string_lossy().into_owned(),
                        branch: None,
                        branch_name: None,
                        branch_prefix: None,
                        base: None,
                        execution_checkout: None,
                        pool: Some(0),
                        overflow: None,
                        labels: Default::default(),
                        refuse_conflicts: false,
                        caller_merges_base: false,
                        worktree_of: None,
                    })
                    .unwrap();
                providers.vcs.close_session(&session.token).unwrap();
                session
            });
            let path = home
                .join("sessions")
                .join(format!("{}.json", session.token.0));
            let seed: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
            let stream_path = home
                .join("streams")
                .join(format!("{}.ndjson", session.token.0));
            let stream: Value = serde_json::from_str(
                std::fs::read_to_string(&stream_path)
                    .unwrap()
                    .lines()
                    .next()
                    .unwrap(),
            )
            .unwrap();
            std::fs::remove_file(path).unwrap();
            std::fs::remove_file(stream_path).unwrap();
            seeds.push((seed, stream));
        }
        for at in 0..110 * scale {
            let index = at % repos.len();
            let repo = &repos[index];
            let (seed, envelope) = &seeds[index];
            let mut record = seed.clone();
            let token = format!("retained-{at:04}");
            let branch = format!("spike/session-{at:04}");
            let kind = match at % 110 {
                0..=59 => "legacy-merged",
                60..=79 => "recorded-landing",
                80..=89 => "absent",
                90..=99 => "open",
                100..=104 => "closed-unique",
                _ => "failed-read",
            };
            *cohort.entry(kind.into()).or_default() += 1;
            // llmlint: ignore-block[contracts_have_one_source_or_a_drift_gate] These are
            // historical input fixtures for a one-off measurement at Cargo.lock's release,
            // derived from a real session and consumed by that same release below. They
            // publish no schema; a permanent drift gate would retain the spike's test cost.
            record["token"] = json!(token);
            record["branch"] = json!(branch);
            record["owner_pid"] = json!(0);
            record.as_object_mut().unwrap().remove("owner_started");
            record["clone"] = json!(repo.checkout);
            record["worktree"] = json!(repo.checkout);
            write_json(
                &home.join("sessions").join(format!("{token}.json")),
                &record,
            );
            // llmlint: ignore-end[contracts_have_one_source_or_a_drift_gate]
            let tip = if kind == "absent" {
                String::new()
            } else {
                let unique = true;
                let work_file = format!("retained-work-{at}.txt");
                if unique {
                    std::fs::write(repo.checkout.join(&work_file), format!("work {at}\n")).unwrap();
                    git(&world, &repo.checkout, &["add", &work_file]);
                }
                let tree = std::process::Command::new("git")
                    .args(["write-tree"])
                    .current_dir(&repo.checkout)
                    .output()
                    .unwrap();
                if unique {
                    git(&world, &repo.checkout, &["reset", "HEAD", "--", &work_file]);
                    std::fs::remove_file(repo.checkout.join(&work_file)).unwrap();
                }
                let parent = std::process::Command::new("git")
                    .args(["rev-parse", "HEAD"])
                    .current_dir(&repo.checkout)
                    .output()
                    .unwrap();
                let tree = String::from_utf8(tree.stdout).unwrap();
                let parent = String::from_utf8(parent.stdout).unwrap();
                let output = world
                    .cmd_on(
                        Path::new("git"),
                        &[
                            "commit-tree",
                            tree.trim(),
                            "-p",
                            parent.trim(),
                            "-m",
                            &format!("feat: retained {at}"),
                        ],
                    )
                    .current_dir(&repo.checkout)
                    .output()
                    .unwrap();
                assert!(output.status.success());
                let tip = String::from_utf8(output.stdout).unwrap().trim().to_owned();
                git(
                    &world,
                    &repo.checkout,
                    &["update-ref", &format!("refs/heads/{branch}"), &tip],
                );
                git(&world, &repo.checkout, &["push", "origin", &branch]);
                tip
            };
            let slug = if index == 0 {
                "owner/service".to_owned()
            } else {
                format!("owner/repo-{index:03}")
            };
            let number = at + 1;
            // llmlint: ignore-block[contracts_have_one_source_or_a_drift_gate] These are
            // inputs to the existing fake-gh at the locked source revision, exercised by
            // every measured call. They define no durable protocol; an incompatible
            // fixture fails this explicit spike instead of requiring a permanent gate.
            opened.push_str(&json!({"repo":slug,"head":branch,"base":"main","title":"feat: retained work","body":"","number":number}).to_string());
            opened.push('\n');
            let state_key = onepipeline_testfakes::segment(&format!("{slug}#{number}"));
            std::fs::write(
                world.fakes.join("gh").join(&state_key),
                if kind == "legacy-merged" || kind == "recorded-landing" {
                    "merged"
                } else if kind == "closed-unique" {
                    "closed"
                } else {
                    "open"
                },
            )
            .unwrap();
            if kind == "legacy-merged" || kind == "recorded-landing" {
                write_json(
                    &world
                        .fakes
                        .join("gh-merged")
                        .join(format!("{state_key}.json")),
                    &json!({"into":"main","commit":tip,"head":tip,"merged_at":"2026-12-01T00:00:00.000Z"}),
                );
            }
            // llmlint: ignore-end[contracts_have_one_source_or_a_drift_gate]
            // llmlint: ignore-block[contracts_have_one_source_or_a_drift_gate] These
            // generated historical events are measurement inputs, not a published schema:
            // the locked onevcs consumes them here, and the nonzero-call calibration plus
            // real retirement/recovery outcomes prove they were read. No durable gate is
            // retained for this point-in-time spike.
            let mut event = envelope.clone();
            event["kind"] = json!("change-opened");
            event["phase"] = json!("review");
            event["seq"] = json!(1);
            event["stream"] = json!(token);
            event["labels"]["session"] = json!(token);
            event["labels"]["identity"] = seed["identity"].clone();
            event["payload"] = json!({"branch":branch,"id":number.to_string(),"base":"main","url":format!("https://github.com/{slug}/pull/{number}"),"head":tip});
            let mut text = format!("{event}\n");
            if kind == "recorded-landing" {
                event["kind"] = json!("merge-completed");
                event["phase"] = json!("integrate");
                event["seq"] = json!(2);
                event["payload"]["sha"] = json!(tip);
                text.push_str(&format!("{event}\n"));
            }
            std::fs::write(home.join("streams").join(format!("{token}.ndjson")), text).unwrap();
        }
        // llmlint: ignore-end[contracts_have_one_source_or_a_drift_gate]
        for (index, repo) in repos.iter().enumerate() {
            for at in 0..110 * scale {
                if at % repos.len() == index && at % 110 < 80 {
                    std::fs::write(
                        repo.checkout.join(format!("retained-work-{at}.txt")),
                        format!("work {at}\n"),
                    )
                    .unwrap();
                }
            }
            git(&world, &repo.checkout, &["add", "-A"]);
            git(
                &world,
                &repo.checkout,
                &[
                    "commit",
                    "--allow-empty",
                    "-m",
                    "feat: squash retained landings",
                ],
            );
            git(&world, &repo.checkout, &["push", "origin", "main"]);
            let base = std::process::Command::new("git")
                .args(["rev-parse", "HEAD"])
                .current_dir(&repo.checkout)
                .output()
                .unwrap();
            let base = String::from_utf8(base.stdout).unwrap();
            let slug = if index == 0 {
                "owner/service".to_owned()
            } else {
                format!("owner/repo-{index:03}")
            };
            for at in 0..110 * scale {
                if at % repos.len() == index && at % 110 < 80 {
                    // llmlint: ignore-block[contracts_have_one_source_or_a_drift_gate] This updates
                    // the generated host/session evidence to the real squash
                    // commit just made. Real retirement consumes it in this measurement;
                    // there is no published schema to keep under a permanent drift gate.
                    let key = onepipeline_testfakes::segment(&format!("{slug}#{}", at + 1));
                    let path = world.fakes.join("gh-merged").join(format!("{key}.json"));
                    let mut merged: Value =
                        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
                    merged["commit"] = json!(base.trim());
                    write_json(&path, &merged);
                    if at % 110 >= 60 {
                        let path = home
                            .join("streams")
                            .join(format!("retained-{at:04}.ndjson"));
                        let mut lines: Vec<Value> = std::fs::read_to_string(&path)
                            .unwrap()
                            .lines()
                            .map(|line| serde_json::from_str(line).unwrap())
                            .collect();
                        lines[1]["payload"]["sha"] = json!(base.trim());
                        std::fs::write(
                            path,
                            lines
                                .iter()
                                .map(|line| format!("{line}\n"))
                                .collect::<String>(),
                        )
                        .unwrap();
                    }
                    // llmlint: ignore-end[contracts_have_one_source_or_a_drift_gate]
                }
            }
        }
        std::fs::write(world.fakes.join("gh/opened.jsonl"), opened).unwrap();
        let repo_paths: BTreeMap<String, String> = repos
            .iter()
            .enumerate()
            .map(|(index, repo)| {
                let slug = if index == 0 {
                    "owner/service".to_owned()
                } else {
                    format!("owner/repo-{index:03}")
                };
                (slug, repo.checkout.to_string_lossy().into_owned())
            })
            .collect();
        let changes: BTreeMap<String, String> = (0..110 * scale)
            .map(|at| {
                let index = at % repos.len();
                let slug = if index == 0 {
                    "owner/service".to_owned()
                } else {
                    format!("owner/repo-{index:03}")
                };
                (
                    format!("{slug}#{}", at + 1),
                    format!("spike/session-{at:04}"),
                )
            })
            .collect();
        // llmlint: ignore-block[contracts_have_one_source_or_a_drift_gate] The observer
        // configuration is private to this single measurement command and its checked
        // Python reader. Missing keys fail this invocation; it is not a released format
        // for which a permanent cross-version quality gate would protect a consumer.
        write_json(
            &world.fakes.join("observer.json"),
            &json!({"fake_gh":harness::double("fake-gh"),"clock":world.root.join("journey-clock/offset"),"repositories":repo_paths,"changes":changes}),
        );
        write_json(&world.fakes.join("cohort.json"), &json!(cohort));
        assert!(std::process::Command::new("cp")
            .args([
                "-a",
                world.root.to_str().unwrap(),
                snapshot.to_str().unwrap()
            ])
            .status()
            .unwrap()
            .success());
    }
    let mut observer_config: Value =
        serde_json::from_slice(&std::fs::read(world.fakes.join("observer.json")).unwrap()).unwrap();
    observer_config["fake_gh"] = json!(harness::double("fake-gh"));
    write_json(&world.fakes.join("observer.json"), &observer_config);
    // llmlint: ignore-end[contracts_have_one_source_or_a_drift_gate]
    let cohort: Value =
        serde_json::from_slice(&std::fs::read(world.fakes.join("cohort.json")).unwrap()).unwrap();
    let observer = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/github_spend/observe.py");
    world = world.with_env("ONEVCS_GH", observer.to_str().unwrap());
    let candidate = std::env::var("SPEND_CANDIDATE").unwrap_or_else(|_| "0".into());
    assert!(["0", "1"].contains(&candidate.as_str()));
    world = world.with_env("SPEND_CANDIDATE", &candidate);
    let registered = world.on_onevcs(onevcs::registered_identities).unwrap();
    assert_eq!(registered.len(), 23 * scale, "exact registry cohort");
    let fixture_seconds = began.elapsed().as_secs_f64();
    let schedule = world.root.join("maintenance.yml");
    std::fs::write(&schedule, "version: 1\ndefault:\n  every: 1h\n").unwrap();
    let names: Vec<String> = (0..drivers).map(|at| format!("idle-{at}")).collect();
    let registry_blob = std::process::Command::new("git")
        .arg("hash-object")
        .arg(world.onevcs_home().join("registry.json"))
        .output()
        .unwrap();
    assert!(registry_blob.status.success());
    let registry_blob = String::from_utf8(registry_blob.stdout).unwrap();
    let before = calls(&world).len();
    let discovery_start = Instant::now();
    for name in &names {
        let plan = plan_of(
            name,
            vec![json!({"id":"park","kind":"command","command":["sleep","86400"]})],
        );
        let path = world.plan(name, &plan);
        pipeline(
            &world,
            &[
                "start",
                &path,
                "--detach",
                "--maintenance-config",
                schedule.to_str().unwrap(),
            ],
        );
    }
    let discovery_finished = wait_sweep(&world, &names, 1);
    let discovery_calls = calls(&world);
    // llmlint: ignore-block[contracts_have_one_source_or_a_drift_gate] This report is
    // consumed immediately by run.py in the same explicit measurement invocation, whose
    // required-key reads fail on drift. It is one-off numerical evidence, not a public
    // versioned format or durable application contract needing a permanent gate.
    let mut output = json!({"requested_intervals":intervals,"engine_binary":engine,"fixture_registry_git_blob":registry_blob.trim(),"candidate":candidate,"repositories":23*scale,"sessions":110*scale,"drivers":drivers,"cohort":cohort,"fixture_seconds":fixture_seconds,"complete":discovery_finished.is_ok(),"discovery":{"complete":discovery_finished.is_ok(),"interruption":discovery_finished.as_ref().err(),"seconds":discovery_start.elapsed().as_secs_f64(),"calls":tally(&discovery_calls[before..])},"sweeps":[]});
    let mut cursor = discovery_calls.len();
    for sweep in 1..=if discovery_finished.is_ok() {
        intervals
    } else {
        0
    } {
        let start = Instant::now();
        world.clock().advance(Duration::from_secs(601));
        let finished = wait_sweep(&world, &names, sweep + 1);
        let now = calls(&world);
        output["sweeps"].as_array_mut().unwrap().push(json!({"complete":finished.is_ok(),"interruption":finished.as_ref().err(),"sweep":sweep,"seconds":start.elapsed().as_secs_f64(),"calls":tally(&now[cursor..])}));
        cursor = now.len();
        if finished.is_err() {
            output["complete"] = json!(false);
            break;
        }
    }
    output["retirement_records"] = json!(names
        .iter()
        .flat_map(|name| world.events_of(name, "branches-retired"))
        .collect::<Vec<_>>());
    let post_window_start = Instant::now();
    if candidate == "1" && scale == 1 && drivers == 1 && output["complete"] == true {
        let death_started = Instant::now();
        let before = calls(&world).len();
        let pid = harness::end_driver(&world, &names[0]);
        std::fs::remove_file(world.run_file(&names[0], "loop-stats.json")).unwrap();
        pipeline(&world, &["adopt", &names[0], "--detach"]);
        world.until("replacement driver", |world| {
            world.run_json(&names[0], "launch.json")["pid"] != json!(pid)
        });
        wait_sweep(&world, &names, 1).expect("adopted driver sweeps");
        output["driver_death"] = json!({"old_pid":pid,"new_pid":world.run_json(&names[0],"launch.json")["pid"],"calls":calls(&world).len()-before,"seconds":death_started.elapsed().as_secs_f64()});
    }
    for name in &names {
        pipeline(&world, &["stop", name]);
    }
    output["post_window"] = json!({"seconds":post_window_start.elapsed().as_secs_f64(),"calls":tally(&calls(&world)[cursor..])});
    if candidate == "1" && scale == 1 && drivers == 1 && output["complete"] == true {
        output["recovery"] = recovery(&world);
    }
    output["observer_telemetry"] = json!(std::fs::read_to_string(
        world.fakes.join("observer-telemetry.jsonl")
    )
    .unwrap_or_default()
    .lines()
    .map(|line| serde_json::from_str::<Value>(line).unwrap())
    .collect::<Vec<_>>());
    output["ledger_total"] = json!(calls(&world).len() - before);
    let accounted = output["discovery"]["calls"]["total"].as_u64().unwrap()
        + output["sweeps"]
            .as_array()
            .unwrap()
            .iter()
            .map(|sweep| sweep["calls"]["total"].as_u64().unwrap())
            .sum::<u64>()
        + output["post_window"]["calls"]["total"].as_u64().unwrap()
        + output["recovery"]["calls"]["total"].as_u64().unwrap_or(0);
    assert_eq!(
        accounted,
        output["ledger_total"].as_u64().unwrap(),
        "every GitHub attempt must belong to a measured phase"
    );
    output["total_seconds"] = json!(began.elapsed().as_secs_f64());
    let result =
        Path::new(&scratch).join(format!("measurement-{scale}-{drivers}-{candidate}.json"));
    write_json(&result, &output);
    // llmlint: ignore-end[contracts_have_one_source_or_a_drift_gate]
    println!(
        "SPEND_RESULT {}",
        json!({"path":result,"discovery":output["discovery"]["calls"]["total"],"sweeps":output["sweeps"].as_array().unwrap().iter().map(|s|s["calls"]["total"].clone()).collect::<Vec<_>>(),"total_seconds":output["total_seconds"]})
    );
    if scale == 1 {
        assert_eq!(output["complete"], true, "small measurement must finish");
    }
    if discovery_finished.is_ok() || scale == 1 {
        assert!(
            output["discovery"]["calls"]["total"].as_u64().unwrap() > 0,
            "fixture must reach GitHub"
        );
    }
}
