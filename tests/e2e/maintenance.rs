//! The pool-maintenance schedule, driven through the real linked `onevcs`.
//!
//! Every journey here runs over a scratch state root holding a pooled identity
//! with a real idle slot — cut by a real session opened and closed through the
//! linked library — and a `workspaces.yml` naming a `maintain` command that
//! writes a marker into the slot's worktree. What is asserted is the sibling's
//! own account, read through its own commands: `onevcs pool status` for the
//! stamp the schedule is a function of, and the marker for what ran.
//!
//! **How many sweeps a driver made is the driver's own count.** The identities a
//! sweep visits come off `onevcs::registered_identities`, so nothing is spawned
//! per sweep any more and there is no call record to count; and a sweep that
//! finds every slot not due is invisible by design — it writes no journal record
//! and moves no stamp. So the number comes from `loop-stats.json`, the driver's
//! report of what its reconcile loop did, which is where the release probes it
//! asks are already counted.
//!
// llmlint: ignore-file[e2e_not_mocked] the sibling under test is *not* substituted:
// `onevcs` is the library this crate links, and every answer these journeys read is
// the linked release's own. `oneagentgraph` is still the double, because what these
// journeys are about is the idle capacity beside a dispatch and a real agent turn is
// a paid one.

use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use crate::harness::{agent, onevcs_binary, plan_of, repo_file, Run, World, REFUSED, USAGE_ERROR};

/// The identity the world's `service` checkout registers as.
const SERVICE_IDENTITY: &str = "github.com/owner/service";

/// The pace the paced journeys run under: every second, so a second sweep is
/// something a journey can wait for rather than a thing that happens next week.
const FAST_PACE: &str = "1";

/// A pace for a journey that asserts on the journal after its run has closed.
///
/// A driver that closes while a sweep is in flight records that sweep as cut
/// short, so such a journey needs its release to land, and its node to finish,
/// before the next sweep falls due. Under [`FAST_PACE`] that window is the second
/// less the sweep it follows, and on a Windows runner a release took all of it:
/// run 39129002719 journaled a third sweep begun as the node finished. Three
/// seconds leaves that latency twice over.
const CLOSING_PACE: &str = "3";

/// A world whose driver names its pool-maintenance schedule and reports what its
/// reconcile loop did.
///
/// `pace` is [`onepipeline::maintenance::PACE_ENV`], or `None` for the shipped
/// default.
fn pooled_world(name: &str, pace: Option<&str>) -> World {
    // Held still: the host's own load is its neighbours' — every other journey
    // this suite runs at once — and a driver reading it as no free slot withholds
    // exactly what these journeys exist to see.
    let mut world = World::new(name)
        .with_env(onepipeline::executor::LOAD1_ENV, "0")
        .with_env(crate::harness::LOOP_STATS_ENV, "1");
    if let Some(pace) = pace {
        world = world.with_env(onepipeline::maintenance::PACE_ENV, pace);
    }
    world
}

/// How many pool-maintenance sweeps `run`'s driver has started.
///
/// The driver's own count, waited for rather than read optimistically: a driver
/// writes its counts on its first wait, so a read taken before that is a read of
/// a file that is not there yet rather than a driver that has swept nothing.
fn sweeps(world: &World, run: &str) -> u64 {
    crate::harness::reporting(world, run);
    crate::harness::counts(world, run).maintenance_sweeps
}

/// One of this suite's script fixtures, written into the world's scratch as the
/// executable this platform runs it as.
///
/// A `.bat` on Windows, with CRLF for the reason `harness::write_hook_script`
/// gives; the POSIX script everywhere else, marked executable.
pub(crate) fn interpreted_script(world: &World, stem: &str) -> String {
    #[cfg(windows)]
    {
        let path = world.root.join(format!("{stem}.bat"));
        let body = std::fs::read_to_string(repo_file(&format!("tests/e2e/{stem}.bat")))
            .expect("the fixture ships");
        std::fs::write(&path, body.replace('\n', "\r\n")).expect("the script is written");
        path.to_string_lossy().into_owned()
    }
    #[cfg(not(windows))]
    {
        let path = world.root.join(format!("{stem}.sh"));
        onepipeline_testfakes::executable(
            &path,
            std::fs::read(repo_file(&format!("tests/e2e/{stem}.sh"))).expect("the fixture ships"),
        );
        path.to_string_lossy().into_owned()
    }
}

/// Size the host's pools and name the `service` identity's `maintain` command:
/// one warm slot, no overflow, and the marker-writing script — holding on
/// `hold` where a journey names one — under a generous bound. Every other
/// identity takes the shipped default, which names no maintenance at all.
pub(crate) fn pooled_with_maintenance(world: &World, hold: Option<&Path>) {
    pooled_with_maintenance_bounded(world, hold, "120s");
}

/// The same, under the bound given.
fn pooled_with_maintenance_bounded(world: &World, hold: Option<&Path>, timeout: &str) {
    let maintain = interpreted_script(world, "maintain");
    let mut command = vec![maintain];
    if let Some(hold) = hold {
        command.push(hold.to_string_lossy().into_owned());
    }
    pooled_with_command(
        world,
        &serde_json::to_string(&command).expect("an argv serializes"),
        timeout,
    );
}

/// Size the host's pools and name the `service` identity's `maintain` command
/// verbatim, as the argv's JSON.
fn pooled_with_command(world: &World, command: &str, timeout: &str) {
    pooled_with_commands(world, &[("service", command)], timeout);
}

pub(crate) fn pooled_with_commands(world: &World, named: &[(&str, &str)], timeout: &str) {
    let mut document = "version: 1\nrules:\n".to_owned();
    for (name, command) in named {
        document.push_str(&format!(
            "  - match: {{host: github.com, owner: owner, name: {name}}}\n    pool: 1\n    \
             overflow: 0\n    maintain:\n      command: {command}\n      timeout: {timeout}\n"
        ));
    }
    std::fs::write(world.onevcs_home().join("workspaces.yml"), document)
        .expect("the workspaces file is written");
}

/// Cut the identity's one slot: a real session opened and closed through the
/// linked library, which is the only thing that places a slot under a pool.
pub(crate) fn cut_a_slot(world: &World, checkout: &Path) {
    world.on_onevcs(|| {
        let vcs = onevcs::Providers::real().vcs;
        let session = vcs
            .open_session(onevcs::SessionRequest {
                placement: Default::default(),
                resume_bundle: None,
                repo: checkout.to_string_lossy().into_owned(),
                branch: None,
                branch_name: None,
                branch_prefix: None,
                base: None,
                execution_checkout: None,
                pool: None,
                overflow: None,
                labels: Default::default(),
                refuse_conflicts: false,
                caller_merges_base: false,
                worktree_of: None,
            })
            .expect("a session opens on the pooled identity");
        vcs.close_session(&session.token)
            .expect("the session closes and hands the slot back");
    });
}

/// A schedule file with the given default `every`, and the rules given verbatim.
fn schedule(world: &World, name: &str, every: &str, rules: &str) -> String {
    let path = world.root.join(format!("{name}.yml"));
    std::fs::write(
        &path,
        format!("version: 1\ndefault:\n  every: {every}\n{rules}"),
    )
    .expect("the schedule is written");
    path.to_string_lossy().into_owned()
}

fn pool_status_of(world: &World, repo: &str) -> Value {
    let output = world
        .cmd_on(&onevcs_binary(), &["pool", "status", repo, "--json"])
        .output()
        .expect("onevcs runs");
    assert!(
        output.status.success(),
        "onevcs pool status refused: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).expect("the status is JSON")
}

fn the_slot(world: &World) -> Value {
    the_slot_of(world, "service")
}

fn the_slot_of(world: &World, repo: &str) -> Value {
    let status = pool_status_of(world, repo);
    let slots = status["slots"].as_array().expect("slots");
    assert_eq!(slots.len(), 1, "{status}");
    slots[0].clone()
}

/// Everything the maintain command has left in the slot's worktree, one line per
/// run of it.
fn marker_text(world: &World, repo: &str) -> String {
    let worktree = Path::new(
        the_slot_of(world, repo)["path"]
            .as_str()
            .expect("a slot path"),
    )
    .join("worktree");
    std::fs::read_to_string(worktree.join("maintained.log")).unwrap_or_default()
}

fn marker_lines(world: &World) -> usize {
    marker_text(world, "service").lines().count()
}

/// Every `pool-maintenance` record one run wrote.
pub(crate) fn records(world: &World, run: &str) -> Vec<Value> {
    world.events_of(run, "pool-maintenance")
}

/// Whether the driver's marker of a live sweep is on disk.
fn sweeping(world: &World, run: &str) -> bool {
    world.run_file(run, "maintenance.json").is_file()
}

/// Launch a run detached whose one direct node holds until released, on a
/// plan at `concurrency`, with the extra flags given.
fn held_run(world: &World, name: &str, concurrency: u64, extra: &[&str]) -> Run {
    world.script(&format!("{name}-build.wait"), "hold");
    let mut plan = plan_of(name, vec![agent(&format!("{name}-build"), &[])]);
    plan["concurrency"] = json!(concurrency);
    let path = world.plan(name, &plan);
    let mut args = vec!["start", path.as_str(), "--detach"];
    args.extend_from_slice(extra);
    world.run(&args)
}

/// Let a held run's node go, and wait for the run to settle.
fn release(world: &World, name: &str) {
    world.release(&format!("{name}-build.go"));
    world.until("the released run to settle", |world| {
        world.run_file(name, "result.json").is_file()
    });
}

/// Wait until `run`'s driver has made at least `n` sweeps.
fn until_sweeps(world: &World, run: &str, n: u64) {
    world.until(
        &format!("{run}'s driver to have swept the registry {n} time(s)"),
        |world| sweeps(world, run) >= n,
    );
}

/// The schedule is persistent rather than per run, and the driver's idle
/// capacity is what pays for it.
///
/// One slot, due because it has never been maintained. An idle driver — one
/// dispatch held, on a plan with room for two — sweeps on the schedule: the
/// marker appears, the sibling's `pool status` carries `last_maintained`, the
/// run's journal carries one `pool-maintenance` record with the slot's outcome,
/// and `status` names the sweep while its thread is live. Further idle ticks
/// inside `every` sweep the registry again — the driver's own sweep count says
/// so — and run nothing and write nothing. A fresh driver launched inside `every`
/// of the recorded stamp runs nothing and writes nothing, and one launched after
/// `every` has elapsed maintains the slot again: the only state is the slot's.
#[test]
fn an_idle_driver_maintains_a_due_slot_once_and_a_fresh_driver_inside_every_runs_nothing() {
    let world = pooled_world("maintenance-idle", Some(FAST_PACE));
    let repo = world.repository("local-direct", &[]);
    let hold = world.root.join("maintain.go");
    pooled_with_maintenance(&world, Some(&hold));
    cut_a_slot(&world, &repo.checkout);
    assert_eq!(the_slot(&world)["last_maintained"], Value::Null);
    let thirty = schedule(&world, "thirty", "30s", "");

    // The first driver: idle beside its one held dispatch.
    held_run(&world, "first", 2, &["--maintenance-config", &thirty]).exited(0);
    let launch = world.run_json("first", "launch.json");
    assert_eq!(launch["maintenance_config"]["version"], 1, "{launch}");
    assert_eq!(
        launch["maintenance_config"]["default"]["every"], "30s",
        "{launch}"
    );
    assert!(
        launch["maintenance_config"].get("rules").is_none(),
        "{launch}"
    );

    // The sweep starts, and its command holds: `status` names it, and the
    // sibling reports the slot claimed for maintenance.
    world.until("the driver's sweep to be live", |world| {
        sweeping(world, "first")
    });
    world.until("the sibling to report the slot maintaining", |world| {
        the_slot(world)["state"]["state"] == "maintaining"
    });
    world
        .run(&["status", "first"])
        .exited(0)
        .out_has("pool maintenance: a sweep of the host's worktree pools is in progress");
    assert!(records(&world, "first").is_empty(), "{}", world.dump());

    // Released, the command writes its marker and the sweep ends with one
    // record carrying the slot's outcome.
    std::fs::write(&hold, "go").expect("the hold is released");
    world.until("the maintenance record", |world| {
        !records(world, "first").is_empty()
    });
    let record = &records(&world, "first")[0];
    let identities = record["payload"]["identities"]
        .as_array()
        .expect("identities");
    assert_eq!(identities.len(), 1, "{record}");
    assert_eq!(identities[0]["identity"], SERVICE_IDENTITY, "{record}");
    assert_eq!(identities[0]["every"], "30s", "{record}");
    let slots = identities[0]["outcome"]["slots"].as_array().expect("slots");
    assert_eq!(slots.len(), 1, "{record}");
    assert_eq!(slots[0]["number"], 1, "{record}");
    assert_eq!(
        slots[0]["outcome"]["ran"]["outcome"], "succeeded",
        "{record}"
    );
    assert!(
        slots[0]["outcome"]["ran"]["duration_ms"].is_u64(),
        "{record}"
    );
    assert!(record["payload"].get("error").is_none(), "{record}");
    assert_eq!(marker_lines(&world), 1);
    let slot = the_slot(&world);
    assert!(slot["last_maintained"].is_string(), "{slot}");
    assert_eq!(slot["last_outcome"], "succeeded", "{slot}");
    assert_eq!(slot["state"]["state"], "idle", "{slot}");
    // Polled rather than read once: the pace is one second and the sweep above
    // held for longer, so the next idle pass may already have started a
    // not-due sweep by the time `status` is asked, and names it while it is live.
    world.until("`status` to stop naming a sweep", |world| {
        !sweeping(world, "first") && {
            let status = world.run(&["status", "first"]);
            !status.exited(0).stdout.contains("pool maintenance")
        }
    });
    world
        .run(&["results", "first"])
        .exited(0)
        .out_has("pool maintenance: last sweep that did something started")
        .out_has(&format!(
            "{SERVICE_IDENTITY} (every 30s): slot 1 ran — succeeded in"
        ));

    // Further idle ticks inside `every`: the registry is swept again, and the
    // sibling answers not-due — nothing runs, nothing is written.
    let swept = sweeps(&world, "first");
    until_sweeps(&world, "first", swept + 2);
    assert_eq!(marker_lines(&world), 1);
    assert_eq!(records(&world, "first").len(), 1, "{}", world.dump());
    let stamped = the_slot(&world)["last_maintained"].clone();
    release(&world, "first");
    assert_eq!(records(&world, "first").len(), 1, "{}", world.dump());
    world
        .run(&["results", "first"])
        .exited(0)
        .out_has(&format!("{SERVICE_IDENTITY} (every 30s): slot 1 ran"));

    // A fresh driver inside `every` of the recorded stamp: it sweeps, and the
    // slot's own stamp says not due.
    let hour = schedule(&world, "hour", "1h", "");
    held_run(&world, "second", 2, &["--maintenance-config", &hour]).exited(0);
    let swept = sweeps(&world, "second");
    until_sweeps(&world, "second", swept + 2);
    assert!(records(&world, "second").is_empty(), "{}", world.dump());
    assert_eq!(marker_lines(&world), 1);
    assert_eq!(the_slot(&world)["last_maintained"], stamped);
    release(&world, "second");
    assert!(records(&world, "second").is_empty(), "{}", world.dump());

    // And one launched after `every` has elapsed maintains the slot again.
    let second = schedule(&world, "second", "1s", "");
    onepipeline_testfakes::profile::thread::sleep(std::time::Duration::from_millis(1_100));
    held_run(&world, "third", 2, &["--maintenance-config", &second]).exited(0);
    world.until("the third driver's record", |world| {
        !records(world, "third").is_empty()
    });
    assert_eq!(marker_lines(&world), 2);
    assert_ne!(the_slot(&world)["last_maintained"], stamped);
    release(&world, "third");
}
// llmlint: ignore-block[expensive_tests_stay_behind_their_own_edge] This
// src/maintenance.rs journey has no narrower Nx edge: noteJourneySource includes src/**/*,
// and the two real drivers it paces read `maintenance`, `pool` and the linked `onevcs`
// together, so the crate is the narrowest edge it can honestly sit behind.

/// Two drivers idle at once on one state root maintain the slot once between
/// them: the second meets the first inside the identity and is answered
/// `claimed`, writing no record of a run.
#[test]
fn two_drivers_idle_at_once_maintain_the_slot_once_between_them() {
    let world = pooled_world("maintenance-two", Some(FAST_PACE));
    let repo = world.repository("local-direct", &[]);
    let hold = world.root.join("maintain.go");
    pooled_with_maintenance(&world, Some(&hold));
    cut_a_slot(&world, &repo.checkout);
    let thirty = schedule(&world, "thirty", "30s", "");

    held_run(&world, "one", 2, &["--maintenance-config", &thirty]).exited(0);
    world.until("the first driver to claim the slot", |world| {
        the_slot(world)["state"]["state"] == "maintaining"
    });
    held_run(&world, "two", 2, &["--maintenance-config", &thirty]).exited(0);
    world.until("the second driver to be answered claimed", |world| {
        !records(world, "two").is_empty()
    });
    let claimed = &records(&world, "two")[0];
    let identities = claimed["payload"]["identities"]
        .as_array()
        .expect("identities");
    assert_eq!(identities.len(), 1, "{claimed}");
    assert_eq!(identities[0]["identity"], SERVICE_IDENTITY, "{claimed}");
    assert!(
        identities[0]["outcome"]["claimed"]["by_pid"].is_u64(),
        "{claimed}"
    );
    assert_eq!(marker_lines(&world), 0);

    std::fs::write(&hold, "go").expect("the hold is released");
    world.until("the first driver's record", |world| {
        !records(world, "one").is_empty()
    });
    let ran = &records(&world, "one")[0];
    assert_eq!(
        ran["payload"]["identities"][0]["outcome"]["slots"][0]["outcome"]["ran"]["outcome"],
        "succeeded",
        "{ran}"
    );
    assert_eq!(marker_lines(&world), 1);
    world
        .run(&["results", "two"])
        .exited(0)
        .out_has("claimed — another pool maintain (pid");

    // Never twice: however many further sweeps either driver makes, the slot's
    // command ran once. A sweep answered not-due writes no record, so every
    // other record either run holds is a sweep that met the other inside the
    // identity — `claimed`. Not *when* it met it: `onevcs` takes the identity's
    // lock before it asks whether any slot is due, so a sweep that finds nothing
    // due still holds it, and a sweep of either driver can be answered `claimed`
    // long after the slot was maintained.
    //
    // Further sweeps are counted per driver, because each keeps its own account
    // of what its loop did, and waited for **together** rather than in turn: two
    // waits in sequence take twice the wall-clock of one, and what this then
    // asserts is that the slot was not maintained again, which stops being true
    // the moment `every` elapses. A wait whose length decides its own assertion
    // is a wait that passes on an idle host and fails on a loaded one.
    let before: Vec<u64> = ["one", "two"]
        .iter()
        .map(|driver| sweeps(&world, driver))
        .collect();
    world.until(
        "both drivers to have swept the registry twice more",
        |world| {
            ["one", "two"]
                .iter()
                .zip(&before)
                .all(|(driver, swept)| sweeps(world, driver) >= swept + 2)
        },
    );
    assert_eq!(marker_lines(&world), 1);
    let (mut ran, mut claimed) = (0, 0);
    for met in records(&world, "one")
        .into_iter()
        .chain(records(&world, "two"))
    {
        let outcome = &met["payload"]["identities"][0]["outcome"];
        if outcome["claimed"].is_object() {
            claimed += 1;
        } else {
            assert_eq!(
                outcome["slots"][0]["outcome"]["ran"]["outcome"],
                "succeeded",
                "{}",
                world.dump()
            );
            ran += 1;
        }
    }
    assert_eq!(
        ran,
        1,
        "the slot was maintained {ran} times: {}",
        world.dump()
    );
    assert!(claimed >= 1, "{}", world.dump());
    release(&world, "one");
    release(&world, "two");
}
// llmlint: ignore-end[expensive_tests_stay_behind_their_own_edge]

/// Maintenance is withheld — no thread, no process, no record — while a pass is
/// not idle: the run at its own concurrency ceiling, or the local executor
/// reporting no free slot. And a launch naming no schedule sweeps nothing,
/// whatever its capacity.
#[test]
fn maintenance_is_withheld_at_the_ceiling_without_a_free_slot_and_under_no_schedule() {
    let world = pooled_world("maintenance-withheld", Some(FAST_PACE)).on_journey_clock();
    let repo = world.repository("local-direct", &[]);
    pooled_with_maintenance(&world, None);
    cut_a_slot(&world, &repo.checkout);
    let thirty = schedule(&world, "thirty", "30s", "");

    // Long enough for several paces to have come and gone — on the journey's clock, which the
    // driver measures its pace on, so each window is moved through rather than sat out.
    let paces = std::time::Duration::from_secs(4);
    let clock = world.clock();

    // At the ceiling: one dispatch on a plan that admits one.
    held_run(&world, "ceiling", 1, &["--maintenance-config", &thirty]).exited(0);
    world.until("the dispatch", |world| {
        !world.events_of("ceiling", "node-dispatched").is_empty()
    });
    clock.pass_through(paces);
    assert_eq!(
        sweeps(&world, "ceiling"),
        0,
        "a driver at its ceiling swept the registry"
    );
    assert!(!sweeping(&world, "ceiling"));
    assert_eq!(marker_lines(&world), 0);
    release(&world, "ceiling");
    assert_eq!(sweeps(&world, "ceiling"), 0);
    assert!(records(&world, "ceiling").is_empty(), "{}", world.dump());

    // No free slot: a load average of every core the host has, which the
    // executor reports as no slot free — the dispatch still falls back onto the
    // local executor, and the sweep does not.
    let cores = std::thread::available_parallelism().map_or(1, std::num::NonZeroUsize::get);
    let mut full = world.as_session(&world.session);
    full.environment.push((
        onepipeline::executor::LOAD1_ENV.to_owned(),
        cores.to_string(),
    ));
    held_run(&full, "full", 2, &["--maintenance-config", &thirty]).exited(0);
    full.until("the dispatch", |world| {
        !world.events_of("full", "node-dispatched").is_empty()
    });
    clock.pass_through(paces);
    assert_eq!(
        sweeps(&full, "full"),
        0,
        "a driver with no free slot swept the registry"
    );
    assert!(!sweeping(&full, "full"));
    assert_eq!(marker_lines(&full), 0);
    release(&full, "full");
    assert!(records(&full, "full").is_empty(), "{}", full.dump());

    // No schedule: nothing, whatever the capacity.
    held_run(&world, "unscheduled", 2, &[]).exited(0);
    let launch = world.run_json("unscheduled", "launch.json");
    assert!(launch.get("maintenance_config").is_none(), "{launch}");
    world.until("the dispatch", |world| {
        !world.events_of("unscheduled", "node-dispatched").is_empty()
    });
    clock.pass_through(paces);
    assert_eq!(
        sweeps(&world, "unscheduled"),
        0,
        "a driver naming no schedule swept the registry"
    );
    assert!(!sweeping(&world, "unscheduled"));
    assert_eq!(marker_lines(&world), 0);
    release(&world, "unscheduled");
    assert!(
        records(&world, "unscheduled").is_empty(),
        "{}",
        world.dump()
    );
    world
        .run(&["results", "unscheduled"])
        .exited(0)
        .out_lacks("pool maintenance");
    assert_eq!(the_slot(&world)["last_maintained"], Value::Null);
}

/// Successive sweeps respect the driver's in-memory pace: with every identity
/// answering not-due the first sweep finishes at once, and the idle passes that
/// follow inside the shipped pace start no second thread and sweep the registry
/// no second time — read off the driver's own pass and sweep counts rather than
/// a clock.
///
/// Also the identity that names no maintain command: it is visited inside the
/// one thread and skipped, with no process and no record for it.
#[test]
fn idle_passes_inside_the_pace_sweep_no_second_time_and_an_unmaintained_identity_is_skipped() {
    let world =
        pooled_world("maintenance-pace", None).with_env(crate::harness::LOOP_STATS_ENV, "1");
    let repo = world.repository("local-direct", &[]);
    let other = world.extra_repository("other");
    pooled_with_maintenance(&world, None);
    cut_a_slot(&world, &repo.checkout);
    // Stamped by the sibling's own verb, so the driver's first sweep finds every
    // slot not due.
    let stamped = world
        .cmd_on(&onevcs_binary(), &["pool", "maintain", "service"])
        .output()
        .expect("onevcs runs");
    assert!(
        stamped.status.success(),
        "{}",
        String::from_utf8_lossy(&stamped.stderr)
    );
    assert_eq!(marker_lines(&world), 1);
    let _ = other;
    let hour = schedule(&world, "hour", "1h", "");

    held_run(&world, "paced", 2, &["--maintenance-config", &hour]).exited(0);
    until_sweeps(&world, "paced", 1);
    world.until("the sweep to end", |world| !sweeping(world, "paced"));
    crate::harness::reporting(&world, "paced");
    let before = crate::harness::counts(&world, "paced");

    // Idle passes, each provoked by a channel command the loop consumes and
    // then sits idle after.
    for nth in 0..3 {
        world
            .run_with_stdin(
                &["reply", "paced"],
                &json!({"version": 2, "commands": [
                    {"op": "note", "id": "paced-build", "addressee": "worker",
                     "text": format!("idle pass {nth}"), "deliver": "next"}
                ]})
                .to_string(),
            )
            .exited(0);
        world.until("the loop to pass again", |world| {
            crate::harness::counts(world, "paced").since(before).passes > nth
        });
    }
    assert!(
        crate::harness::counts(&world, "paced").since(before).passes >= 3,
        "{:?}",
        crate::harness::counts(&world, "paced")
    );
    assert_eq!(
        sweeps(&world, "paced"),
        1,
        "the idle passes inside the pace swept again"
    );
    assert!(records(&world, "paced").is_empty(), "{}", world.dump());
    assert_eq!(marker_lines(&world), 1);
    release(&world, "paced");
    assert_eq!(sweeps(&world, "paced"), 1);
    assert!(records(&world, "paced").is_empty(), "{}", world.dump());
}

/// A rule's `every` beats the default for the identity it matches, resolved
/// through the linked sibling's matcher: a default measured in days and a rule
/// of one second for `service` maintains the slot the rule names.
#[test]
fn a_rules_every_beats_the_default_for_the_identity_it_matches() {
    let world = pooled_world("maintenance-rule", Some(FAST_PACE));
    let repo = world.repository("local-direct", &[]);
    pooled_with_maintenance(&world, None);
    cut_a_slot(&world, &repo.checkout);
    // Stamped now, so only a cadence shorter than the default reaches it.
    let stamped = world
        .cmd_on(&onevcs_binary(), &["pool", "maintain", "service"])
        .output()
        .expect("onevcs runs");
    assert!(stamped.status.success());
    assert_eq!(marker_lines(&world), 1);

    // The default would never reach it; a rule for another identity says
    // nothing about it; the rule that matches it does.
    let ruled = schedule(
        &world,
        "ruled",
        "7d",
        "rules:\n  - match: {host: github.com, owner: owner, name: other}\n    every: 1s\n  - \
         match: {host: github.com, owner: owner, name: service}\n    every: 1s\n",
    );
    onepipeline_testfakes::profile::thread::sleep(std::time::Duration::from_millis(1_100));
    held_run(&world, "ruled", 2, &["--maintenance-config", &ruled]).exited(0);
    let launch = world.run_json("ruled", "launch.json");
    assert_eq!(
        launch["maintenance_config"]["rules"][1]["match"],
        json!({"host": "github.com", "owner": "owner", "name": "service"}),
        "{launch}"
    );
    world.until("the record", |world| !records(world, "ruled").is_empty());
    let record = &records(&world, "ruled")[0];
    assert_eq!(
        record["payload"]["identities"][0]["every"], "1s",
        "{record}"
    );
    assert_eq!(marker_lines(&world), 2);
    release(&world, "ruled");

    // And under the default alone the slot is left as it is.
    let unruled = schedule(&world, "unruled", "7d", "");
    held_run(&world, "unruled", 2, &["--maintenance-config", &unruled]).exited(0);
    let swept = sweeps(&world, "unruled");
    until_sweeps(&world, "unruled", swept + 2);
    assert!(records(&world, "unruled").is_empty(), "{}", world.dump());
    assert_eq!(marker_lines(&world), 2);
    release(&world, "unruled");
}

// llmlint: ignore-block[expensive_tests_stay_behind_their_own_edge] this journey proves
// the crate's own launch-config versioning in `src/filter.rs` and the driver's maintenance
// wiring, which any change under `src/` can move, so no project edged narrower than the
// crate could honestly run it.
/// The flag and the key: the flag beats the config even when blank, a blank key
/// names none, the parsed document is retained and replayed by `adopt` — which
/// takes no flag — and a document this build does not accept is refused before
/// a run is minted, naming the key at fault.
#[test]
fn the_flag_beats_the_key_a_blank_names_none_and_a_bad_schedule_is_refused_before_a_run() {
    let world = pooled_world("maintenance-launch", None);
    let repo = world.repository("local-direct", &[]);
    pooled_with_maintenance(&world, None);
    cut_a_slot(&world, &repo.checkout);
    let at = onepipeline::filter::LAUNCH_CONFIG_SCHEMA_VERSION;
    let hour = schedule(&world, "hour", "1h", "");
    let config = world.root.join("launch.yaml");
    std::fs::write(
        &config,
        format!("schema_version: {at}\nmaintenance_config: {hour:?}\n"),
    )
    .expect("the config is written");
    let config = config.to_string_lossy().into_owned();
    let plan = |name: &str| world.plan(name, &plan_of(name, vec![agent("build", &[])]));

    // A blank flag names none over the config's schedule.
    let path = plan("blanked");
    world
        .run(&[
            "start",
            &path,
            "--attach",
            "--launch-config",
            &config,
            "--maintenance-config",
            "",
        ])
        .exited(0)
        .settled();
    assert!(
        world
            .run_json("blanked", "launch.json")
            .get("maintenance_config")
            .is_none(),
        "{}",
        world.dump()
    );

    // The config alone names it, retained as the parsed document. Hold its
    // dispatch until the driver sweeps: on a busy host a quick dispatch can
    // finish before the first idle pass. Closing out then waits for the sweep
    // it started and its record.
    let path = plan("configured");
    let meeting = world.rendezvous("build");
    let configured = world
        .cmd(&["start", &path, "--attach", "--launch-config", &config])
        .spawn()
        .expect("configured run starts");
    let held = meeting.arrived();
    until_sweeps(&world, "configured", 1);
    held.release();
    crate::harness::ended(configured);
    world.unscript("build.rendezvous");
    let launch = world.run_json("configured", "launch.json");
    assert_eq!(
        launch["maintenance_config"],
        json!({"version": 1, "default": {"every": "1h"}}),
        "{launch}"
    );
    assert_eq!(sweeps(&world, "configured"), 1, "{}", world.dump());
    assert_eq!(records(&world, "configured").len(), 1, "{}", world.dump());
    assert_eq!(marker_lines(&world), 1);
    assert!(!sweeping(&world, "configured"));

    // A blank key names none, as a blank flag does.
    let blank = world.root.join("blank.yaml");
    std::fs::write(
        &blank,
        format!("schema_version: {at}\nmaintenance_config: \"  \"\n"),
    )
    .expect("the config is written");
    let path = plan("blankkey");
    world
        .run(&[
            "start",
            &path,
            "--attach",
            "--launch-config",
            &blank.to_string_lossy(),
        ])
        .exited(0)
        .settled();
    assert!(world
        .run_json("blankkey", "launch.json")
        .get("maintenance_config")
        .is_none());

    // Refused before a run is minted, naming the key at fault, by either spelling.
    let path = plan("refused");
    let bad = |name: &str, body: &str| -> String {
        let path = world.root.join(format!("{name}.yml"));
        std::fs::write(&path, body).expect("the schedule is written");
        path.to_string_lossy().into_owned()
    };
    for (document, names) in [
        (
            bad(
                "unknown",
                "version: 1\ndefault:\n  every: 7d\nat: \"03:00\"\n",
            ),
            "unknown field `at`",
        ),
        (
            bad("versioned", "version: 2\ndefault:\n  every: 7d\n"),
            "`version` is 2",
        ),
        (
            bad(
                "unmatched",
                "version: 1\ndefault:\n  every: 7d\nrules:\n  - match: {}\n    every: 1d\n",
            ),
            "`match` names no field",
        ),
        (
            bad("spanless", "version: 1\ndefault:\n  every: 7x\n"),
            "`every`",
        ),
        // `<<` is an ordinary key, so a schedule merging another mapping in names it.
        (
            bad(
                "merged",
                "version: 1\ndefault:\n  every: 7d\n<<: {rules: []}\n",
            ),
            "unknown field `<<`",
        ),
        // Refused before any key exists, so it says where in the file instead.
        (
            bad("unclosed", "[\n"),
            "unclosed bracket '[' at line 1, column 1",
        ),
    ] {
        world
            .run_from(
                &world.project,
                &["start", &path, "--maintenance-config", &document],
            )
            .exited(REFUSED)
            .err_has("--maintenance-config")
            .err_has(names);
        let keyed = world.root.join("keyed.yaml");
        std::fs::write(
            &keyed,
            format!("schema_version: {at}\nmaintenance_config: {document:?}\n"),
        )
        .expect("the config is written");
        world
            .run_from(
                &world.project,
                &["start", &path, "--launch-config", &keyed.to_string_lossy()],
            )
            .exited(REFUSED)
            .err_has("maintenance_config")
            .err_has(names);
    }
    // And the key under every schema version before the one it arrived at,
    // refused by name and pointed at the version that admits it.
    let arrived = 9;
    for earlier in onepipeline::filter::LAUNCH_CONFIG_SCHEMA_VERSIONS_READ
        .iter()
        .filter(|version| **version < arrived)
    {
        let early = world.root.join(format!("early-{earlier}.yaml"));
        std::fs::write(
            &early,
            format!("schema_version: {earlier}\nmaintenance_config: {hour:?}\n"),
        )
        .expect("the config is written");
        world
            .run_from(
                &world.project,
                &["start", &path, "--launch-config", &early.to_string_lossy()],
            )
            .exited(REFUSED)
            .err_has(&format!(
                "`maintenance_config` is a schema {arrived} key and this config declares \
                 schema_version {earlier}"
            ));
    }
    assert!(!world.run_file("refused", "launch.json").is_file());

    // `adopt` takes no flag, and replays what the record retained: the adopting
    // driver sweeps on the launch's schedule.
    world
        .run(&["adopt", "configured", "--maintenance-config", &hour])
        .exited(USAGE_ERROR)
        .err_has("--maintenance-config");
    let path = world.plan(
        "adopted",
        &plan_of(
            "adopted",
            vec![
                crate::harness::human("approve", &[]),
                agent("build", &["approve"]),
            ],
        ),
    );
    world
        .run(&["start", &path, "--attach", "--launch-config", &config])
        .settled();
    // A fresh run, so a fresh driver and a fresh account of what its loop did.
    assert_eq!(
        sweeps(&world, "adopted"),
        0,
        "a run paused on a human gate swept the registry"
    );
    // The driver the paused launch handed its run to is ended, as a host going down would end
    // it, so the attestation leaves the run for the adoption below.
    world.paused_and_ended("adopted");
    world.run(&["attest", "adopted", "approve"]).exited(0);
    let meeting = world.rendezvous("build");
    let adopting = world
        .cmd(&["adopt", "adopted"])
        .spawn()
        .expect("adopt starts");
    let held = meeting.arrived();
    // The adopting driver is a second process, and the counts are one process's
    // own: it opens the account at nothing and sweeps once.
    until_sweeps(&world, "adopted", 1);
    held.release();
    crate::harness::ended(adopting);
    assert_eq!(
        world.run_json("adopted", "launch.json")["maintenance_config"]["default"]["every"],
        "1h"
    );
} // llmlint: ignore-end[expensive_tests_stay_behind_their_own_edge]

/// What a sweep records when it could not do its work — each one record, each
/// named by `results`: a maintain command that failed, one that timed out under
/// the identity's own bound, an identity the sibling could not maintain, a
/// repository whose maintenance configuration could not be read, and a host
/// whose identities could not be enumerated at all.
// llmlint: ignore-block[expensive_tests_stay_behind_their_own_edge] This
// src/maintenance.rs journey has no narrower Nx edge: noteJourneySource includes src/**/*.
#[test]
fn a_failed_or_timed_out_command_an_unmaintainable_identity_and_an_unlistable_host_are_recorded() {
    let world = pooled_world("maintenance-failures", Some(FAST_PACE))
        .with_env("ONEPIPELINE_E2E_MAINTAIN_EXIT", "3");
    let repo = world.repository("local-direct", &[]);
    pooled_with_maintenance(&world, None);
    cut_a_slot(&world, &repo.checkout);
    let second = schedule(&world, "second", "1s", "");
    // The failing run's own `every`, longer than its phase can last. Its driver
    // sweeps at the fast pace for as long as its node is held, so under `second`
    // a phase that outlasted one second — two subprocesses on a slow host do —
    // ran the command again, and its marker was read as the timed-out one's.
    let hourly = schedule(&world, "hourly", "1h", "");

    // A command that failed: recorded as the sibling records it, and — the
    // attempt being what is stamped — not run again inside `every`.
    held_run(&world, "failing", 2, &["--maintenance-config", &hourly]).exited(0);
    world.until("the record of the failure", |world| {
        !records(world, "failing").is_empty()
    });
    let failed = &records(&world, "failing")[0];
    assert_eq!(
        failed["payload"]["identities"][0]["outcome"]["slots"][0]["outcome"]["ran"]["outcome"],
        json!({"failed": {"exit": 3}}),
        "{failed}"
    );
    assert_eq!(marker_lines(&world), 1);
    assert_eq!(
        the_slot(&world)["last_outcome"],
        json!({"failed": {"exit": 3}})
    );
    world
        .run(&["results", "failing"])
        .exited(0)
        .out_has(&format!(
            "{SERVICE_IDENTITY} (every 1h): slot 1 ran — failed (exit 3) in"
        ));
    release(&world, "failing");
    // That run's driver tried the slot again each time `every` came round until
    // it was let go, so how many markers it left is the host's pace, not this
    // journey's: what the later sections hold is that none of them adds one.
    let attempted = marker_lines(&world);

    // A command that timed out under the identity's own bound: a hold nothing
    // releases, bounded at a second.
    let hold = world.root.join("never.go");
    pooled_with_maintenance_bounded(&world, Some(&hold), "1s");
    onepipeline_testfakes::profile::thread::sleep(std::time::Duration::from_millis(1_100));
    held_run(&world, "timing", 2, &["--maintenance-config", &second]).exited(0);
    world.until("the record of the timeout", |world| {
        !records(world, "timing").is_empty()
    });
    let timed = &records(&world, "timing")[0];
    assert_eq!(
        timed["payload"]["identities"][0]["outcome"]["slots"][0]["outcome"]["ran"]["outcome"],
        "timed-out",
        "{timed}"
    );
    assert_eq!(
        marker_lines(&world),
        attempted,
        "a timed-out command wrote its marker"
    );
    world
        .run(&["results", "timing"])
        .exited(0)
        .out_has(&format!(
            "{SERVICE_IDENTITY} (every 1s): slot 1 ran — timed out in"
        ));
    release(&world, "timing");

    // An identity the sibling could not maintain: a workspaces file it refuses —
    // a `maintain.command` that is the empty sequence, which names no program to
    // spawn — is that identity's error, and the sweep's one record carries it,
    // naming the key an operator edits.
    pooled_with_command(&world, "[]", "120s");
    onepipeline_testfakes::profile::thread::sleep(std::time::Duration::from_millis(1_100));
    held_run(
        &world,
        "unmaintainable",
        2,
        &["--maintenance-config", &second],
    )
    .exited(0);
    world.until("the record of the refusal", |world| {
        !records(world, "unmaintainable").is_empty()
    });
    let refused = &records(&world, "unmaintainable")[0];
    let identity = &refused["payload"]["identities"][0];
    assert_eq!(identity["identity"], SERVICE_IDENTITY, "{refused}");
    assert!(identity.get("outcome").is_none(), "{refused}");
    let error = identity["error"].as_str().expect("an error");
    assert!(error.contains("maintain.command"), "{refused}");
    assert!(error.contains("empty list"), "{refused}");
    world
        .run(&["results", "unmaintainable"])
        .exited(0)
        .out_has(&format!("{SERVICE_IDENTITY} (every 1s): failed — "));
    release(&world, "unmaintainable");

    // A repository whose own `onevcs.toml` the sibling cannot parse: nothing
    // ran, and no host rule stands in for it, so the identity answers that its
    // maintenance configuration is unreadable — a refusal the sweep records in
    // the sibling's own shape rather than drops as the schedule working.
    pooled_with_maintenance(&world, None);
    let document = repo.checkout.join("onevcs.toml");
    std::fs::write(&document, "[pool\n").expect("an unparseable onevcs.toml");
    held_run(&world, "unreadable", 2, &["--maintenance-config", &second]).exited(0);
    world.until("the record of the unreadable configuration", |world| {
        !records(world, "unreadable").is_empty()
    });
    let unreadable = &records(&world, "unreadable")[0];
    let identity = &unreadable["payload"]["identities"][0];
    assert_eq!(identity["identity"], SERVICE_IDENTITY, "{unreadable}");
    assert!(
        identity["outcome"]["maintenance-unreadable"]["reason"]
            .as_str()
            .is_some_and(|reason| !reason.is_empty()),
        "{unreadable}"
    );
    assert_eq!(
        marker_lines(&world),
        attempted,
        "an unreadable configuration ran"
    );
    world
        .run(&["results", "unreadable"])
        .exited(0)
        .out_has(&format!("{SERVICE_IDENTITY} — maintenance unreadable: "));
    std::fs::remove_file(&document).expect("the document is taken away");
    release(&world, "unreadable");

    // A host whose registered identities could not be enumerated: the registry
    // the sibling keys them by is not a document it can read while the sweep
    // asks, and the record says so with no identity at all.
    //
    // Made unreadable after the dispatch is placed and put back before the run is
    // let go, because that one document is what every other thing a run does over
    // a repository resolves through — so a world that never had it would have no
    // run to sweep beside.
    //
    // llmlint: ignore-block[tests_mirror_real_usage] the registry is written to directly
    // because no command of the sibling's leaves a host with one it cannot read: every
    // verb that writes that document writes a valid one, and `register` is how a host
    // arrives at a *readable* registry rather than this. What is arranged is the state a
    // truncated write or a half-restored state root hands the loader, which is the state
    // the sweep's refusal exists for; everything asserted about it is read back off the
    // compiled binary — its own journal record and its own `results`.
    pooled_with_maintenance(&world, None);
    let registry = world.onevcs_home().join("registry.json");
    let saved = std::fs::read_to_string(&registry).expect("the host has a registry");
    held_run(&world, "unlistable", 2, &["--maintenance-config", &second]).exited(0);
    world.until("the dispatch", |world| {
        !world.events_of("unlistable", "node-dispatched").is_empty()
    });
    std::fs::write(&registry, "{ not a registry").expect("the registry is made unreadable");
    let failed = |record: &Value| record["payload"].get("error").is_some();
    world.until("the record of the enumeration failure", |world| {
        records(world, "unlistable").iter().any(failed)
    });
    let unlisted = records(&world, "unlistable")
        .into_iter()
        .find(failed)
        .expect("the record of the enumeration failure");
    assert_eq!(unlisted["payload"]["identities"], json!([]), "{unlisted}");
    let error = unlisted["payload"]["error"].as_str().expect("an error");
    assert!(
        error.contains("registered identities could not be read"),
        "{unlisted}"
    );
    // Read back while the registry is still unreadable, so the last sweep that
    // did something is this one.
    world
        .run(&["results", "unlistable"])
        .exited(0)
        .out_has("the host's identities could not be enumerated:");
    std::fs::write(&registry, &saved).expect("the registry is put back");
    release(&world, "unlistable");
} // llmlint: ignore-end[tests_mirror_real_usage]

/// A slot something else holds right now is reported **busy**, and one whose
/// worktree is gone is reported **broken**.
///
/// The one distinction `onevcs` added the `unavailable` outcome for: a healthy
/// slot a later sweep finds clear, against a clone, worktree or record that is
/// not usable and that nothing waiting clears. Reported as breakage, a busy pool
/// sends a supervisor looking for damaged worktrees on a host where nothing is
/// wrong, so the two are driven apart here rather than only held apart in a unit
/// test.
///
/// The slot's occupancy lease is taken by this journey, for the reason
/// `session_reuse.rs` gives for taking a run root's. The name is computed the
/// way `onevcs` computes it and the file has to already exist, which catches a
/// rename; and what proves it is still the lock occupancy is decided by is the
/// outcome itself — a sweep that claimed the slot anyway would run the command
/// and be recorded as having run it.
// llmlint: ignore-block[tests_mirror_real_usage] the lease alone, for the reason above:
// there is no command that leaves a slot occupied past its own exit, so there is no
// interface to reach this state through. Everything else here is the compiled binary
// driven the way a host drives it.
#[test]
fn a_slot_another_process_holds_is_busy_and_one_whose_worktree_is_gone_is_broken() {
    use sha2::{Digest, Sha256};

    let world = pooled_world("maintenance-busy", Some(FAST_PACE));
    let repo = world.repository("local-direct", &[]);
    pooled_with_maintenance(&world, None);
    cut_a_slot(&world, &repo.checkout);
    let slot = the_slot(&world);
    let run_root = slot["path"].as_str().expect("a slot path").to_owned();

    let lease = format!("run:{run_root}");
    let digest: String = Sha256::digest(lease.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let path: PathBuf = world
        .onevcs_home()
        .join("locks")
        .join(format!("{digest}.lock"));
    assert!(
        path.is_file(),
        "onevcs keeps no lease for {lease} at {}; the lock it names a slot's occupancy \
         after has moved, and this journey is no longer holding one",
        path.display()
    );
    let held = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(&path)
        .unwrap_or_else(|e| panic!("cannot open the lease at {}: {e}", path.display()));
    assert!(
        matches!(fs4::fs_std::FileExt::try_lock_exclusive(&held), Ok(true)),
        "the lease at {} is already held, so this journey never made the slot busy",
        path.display()
    );

    assert_eq!(slot["last_maintained"], Value::Null, "{slot}");
    let second = schedule(&world, "busy", "1s", "");
    held_run(&world, "busy", 2, &["--maintenance-config", &second]).exited(0);
    world.until("the record of the busy slot", |world| {
        !records(world, "busy").is_empty()
    });
    let record = &records(&world, "busy")[0];
    let outcome = &record["payload"]["identities"][0]["outcome"]["slots"][0]["outcome"];
    let holder = outcome["unavailable"]["holder"]
        .as_str()
        .unwrap_or_else(|| panic!("the slot was not reported unavailable: {record}"));
    assert!(holder.contains("working in it"), "{record}");
    assert!(outcome.get("broken").is_none(), "{record}");
    assert!(outcome.get("ran").is_none(), "{record}");

    world
        .run(&["results", "busy"])
        .exited(0)
        .out_has(&format!(
            "{SERVICE_IDENTITY} (every 1s): slot 1 kept: busy — "
        ))
        .out_lacks("kept: broken");

    // Nothing ran, nothing was stamped, and the sibling still calls the slot
    // healthy — which is what separates busy from broken.
    assert_eq!(marker_lines(&world), 0);
    let after = the_slot(&world);
    assert_eq!(after["last_maintained"], Value::Null, "{after}");
    assert_eq!(after["state"]["state"], "idle", "{after}");

    drop(held);
    world.until("the slot to be maintained once the lease goes", |world| {
        marker_lines(world) == 1
    });

    // The other half of the distinction, arranged the way a host arrives at it and
    // not by forging a record: the slot's worktree is gone — a scratch directory
    // cleaned out, a clone that never finished — so the next sweep that finds the
    // slot due finds it unusable and says broken rather than busy. Nothing waiting
    // clears this one, which is what the two words are for.
    //
    // The schedule is every second, so a later sweep may be running its command
    // inside the worktree at this moment. Windows refuses to remove a directory a
    // live process has open, where Linux unlinks it under the process, so the
    // removal is retried until no sweep holds it rather than taken once.
    let worktree = Path::new(&run_root).join("worktree");
    world.until("the slot's worktree to be removed", |_| {
        std::fs::remove_dir_all(&worktree).is_ok() || !worktree.exists()
    });
    let broke = |record: &Value| {
        record["payload"]["identities"][0]["outcome"]["slots"][0]["outcome"]
            .get("broken")
            .is_some()
    };
    world.until("the record of the broken slot", |world| {
        records(world, "busy").iter().any(broke)
    });
    let record = records(&world, "busy")
        .into_iter()
        .find(broke)
        .expect("the record of the broken slot");
    let reason = record["payload"]["identities"][0]["outcome"]["slots"][0]["outcome"]["broken"]
        ["reason"]
        .as_str()
        .expect("a reason");
    assert!(reason.contains("worktree"), "{record}");
    world
        .run(&["results", "busy"])
        .exited(0)
        .out_has(&format!(
            "{SERVICE_IDENTITY} (every 1s): slot 1 kept: broken — "
        ))
        .out_lacks("kept: busy");
    release(&world, "busy");
} // llmlint: ignore-end[tests_mirror_real_usage]

#[test]
fn every_registered_identity_is_discovered_and_maintained_in_one_sweep() {
    let world = pooled_world("maintenance-identities", Some(FAST_PACE));
    let service = world.repository("local-direct", &[]);
    let other = world.extra_repository("other");
    let third = world.extra_repository("third");
    let maintain = interpreted_script(&world, "maintain");
    let command = serde_json::to_string(&[maintain.as_str()]).expect("an argv serializes");
    pooled_with_commands(
        &world,
        &[
            ("service", command.as_str()),
            ("other", command.as_str()),
            ("third", command.as_str()),
        ],
        "120s",
    );
    for checkout in [&service.checkout, &other.checkout, &third.checkout] {
        cut_a_slot(&world, checkout);
    }

    let second = schedule(&world, "all", "1s", "");
    held_run(&world, "all", 2, &["--maintenance-config", &second]).exited(0);
    world.until("the record of the sweep", |world| {
        !records(world, "all").is_empty()
    });
    let record = &records(&world, "all")[0];
    let identities = record["payload"]["identities"]
        .as_array()
        .expect("identities");
    assert_eq!(
        identities
            .iter()
            .map(|entry| entry["identity"].as_str().expect("a key"))
            .collect::<Vec<_>>(),
        [
            "github.com/owner/other",
            SERVICE_IDENTITY,
            "github.com/owner/third"
        ],
        "{record}"
    );
    for entry in identities {
        assert_eq!(
            entry["outcome"]["slots"][0]["outcome"]["ran"]["outcome"], "succeeded",
            "{record}"
        );
    }
    for repo in ["service", "other", "third"] {
        assert_eq!(
            marker_text(&world, repo).lines().count(),
            1,
            "{repo} was not maintained"
        );
        let slot = the_slot_of(&world, repo);
        assert!(slot["last_maintained"].is_string(), "{repo}: {slot}");
    }
    release(&world, "all");
}

/// A driver closing out stops its sweep at the next identity boundary: it waits
/// for the identity in progress and begins no other, and journals the cut.
///
/// Three identities, each held in the pool pass until the journey lets it go. The
/// run's one node is released while the sweep is inside the first, `other`, and the
/// journey lets that identity go only once the closing driver has raised its sweep's
/// stop: `other` was then maintained to its end, the two after it were never begun —
/// though nothing would have held them — and both records say so in `cut_short`: the
/// maintenance naming the two it did not reach, the retirement pass it never began
/// naming all three. `results` renders the cut.
#[test]
fn a_closing_driver_stops_its_sweep_after_the_identity_in_progress() {
    // llmlint: ignore-block[tests_mirror_real_usage] the interleaving is the property: no
    // user-facing input can place a driver's close inside an identity's maintenance. The
    // failpoint only orders the real binary over the real linked sibling, and every outcome is
    // asserted on the binary's own records.
    let stopping = crate::harness::Rendezvous::failpoint();
    // On the journey's clock, which the driver measures its pace and its recheck on: a pace
    // that came due on a pass that was not idle is asked again a minute on, which the journey
    // moves the clock through rather than sitting out.
    let world = pooled_world("maintenance-closing", Some(FAST_PACE))
        .on_journey_clock()
        .with_env(STOP_GATE, &stopping.address());
    // llmlint: ignore-end[tests_mirror_real_usage]
    let service = world.repository("local-direct", &[]);
    let other = world.extra_repository("other");
    let third = world.extra_repository("third");
    let maintain = interpreted_script(&world, "maintain");
    // Every identity's maintenance waits for this path, which the journey writes once the
    // driver has begun closing.
    let go = world.root.join("maintain.go");
    let command = serde_json::to_string(&[maintain.as_str(), &go.to_string_lossy()])
        .expect("an argv serializes");
    pooled_with_commands(
        &world,
        &[
            ("service", command.as_str()),
            ("other", command.as_str()),
            ("third", command.as_str()),
        ],
        "120s",
    );
    for checkout in [&service.checkout, &other.checkout, &third.checkout] {
        cut_a_slot(&world, checkout);
    }

    let every = schedule(&world, "closing", "1s", "");
    held_run(&world, "closing", 2, &["--maintenance-config", &every]).exited(0);
    let paces = world.clock().passing(&["wait:maintenance-pace"]);
    world.until("the sweep to be inside its first identity", |world| {
        the_slot_of(world, "other")["state"]["state"] == "maintaining"
    });
    drop(paces);
    assert_eq!(marker_text(&world, "other").lines().count(), 0);

    world.release("closing-build.go");
    // The driver closes with `other` still in progress: its stop is raised, and only then is
    // `other` let go.
    let stop = stopping.arrived();
    assert!(
        !world.run_file("closing", "result.json").is_file(),
        "the run's result came before its driver stopped the sweep"
    );
    stop.release();
    std::fs::write(&go, "").expect("the identities are let go");
    world.until("the closing run's result", |world| {
        world.run_file("closing", "result.json").is_file()
    });
    assert!(!world.events_of("closing", "node-settled").is_empty());

    // The identity in progress ran to its end; the two after it never began.
    assert_eq!(
        marker_text(&world, "other").lines().count(),
        1,
        "other's maintenance was abandoned partway"
    );
    for repo in ["service", "third"] {
        assert_eq!(
            marker_text(&world, repo).lines().count(),
            0,
            "{repo} was begun after the driver began closing"
        );
        assert!(
            the_slot_of(&world, repo)["last_maintained"].is_null(),
            "{repo} was maintained after the driver began closing"
        );
    }

    let recorded = records(&world, "closing");
    assert_eq!(recorded.len(), 1, "{}", world.dump());
    let payload = &recorded[0]["payload"];
    assert_eq!(
        payload["identities"]
            .as_array()
            .expect("identities")
            .iter()
            .map(|entry| entry["identity"].as_str().expect("a key"))
            .collect::<Vec<_>>(),
        ["github.com/owner/other"],
        "{payload}"
    );
    assert_eq!(
        payload["identities"][0]["outcome"]["slots"][0]["outcome"]["ran"]["outcome"], "succeeded",
        "{payload}"
    );
    assert_eq!(
        payload["cut_short"],
        json!({
            "reason": "driver-closing",
            "unreached": [SERVICE_IDENTITY, "github.com/owner/third"],
        }),
        "{payload}"
    );

    let retirement = world.events_of("closing", "branches-retired");
    assert_eq!(retirement.len(), 1, "{}", world.dump());
    assert_eq!(
        retirement[0]["payload"],
        json!({
            "retired": [],
            "failed": [],
            "cut_short": {
                "reason": "driver-closing",
                "unreached": ["github.com/owner/other", SERVICE_IDENTITY, "github.com/owner/third"],
            },
        })
    );
    assert!(
        !sweeping(&world, "closing"),
        "the marker outlived the driver"
    );

    world.run(&["results", "closing"]).exited(0).out_has(
        "the sweep was cut short as the driver closed, and did not reach: \
         github.com/owner/service, github.com/owner/third",
    );
}

/// A non-empty command is spawned with the program and the argument the document
/// named, and neither is mangled on the way.
///
/// `maintain.command` is an argv — a program beside its arguments — spawned with no
/// shell, and what a journey has to see is that both elements arrive. So the
/// argument is a path **with a space in it**, and the program's only way past its
/// own wait is to have received that path byte for byte as one argument: split on
/// the space, or quoted, or shell-expanded, it would be a program waiting for a
/// file nothing will ever write, which the sibling records as a maintenance that
/// failed rather than one that ran.
///
/// Read off the sibling's own account in both directions — the slot claimed for
/// maintenance while the program waits, and a run that succeeded once the path is
/// written — so the claim rests on what the spawn did rather than on anything the
/// program was made to print about itself.
#[test]
fn a_non_empty_command_runs_with_the_program_and_argument_the_document_named() {
    let world = pooled_world("maintenance-argv", Some(FAST_PACE));
    let repo = world.repository("local-direct", &[]);
    let hold = world.root.join("release this sweep.go");
    pooled_with_maintenance(&world, Some(&hold));
    cut_a_slot(&world, &repo.checkout);
    let second = schedule(&world, "argv", "1s", "");
    held_run(&world, "argv", 2, &["--maintenance-config", &second]).exited(0);

    world.until("the sibling to report the slot maintaining", |world| {
        the_slot(world)["state"]["state"] == "maintaining"
    });
    assert_eq!(marker_lines(&world), 0);
    assert!(records(&world, "argv").is_empty(), "{}", world.dump());

    std::fs::write(&hold, "go").expect("the hold is released");
    world.until("the record of the run", |world| {
        !records(world, "argv").is_empty()
    });
    let record = &records(&world, "argv")[0];
    assert_eq!(
        record["payload"]["identities"][0]["outcome"]["slots"][0]["outcome"]["ran"]["outcome"],
        "succeeded",
        "{record}"
    );
    assert_eq!(marker_lines(&world), 1);
    release(&world, "argv");
}
/// The silent half of the record clause: `in-use`, `no-slots` and
/// `no-maintain-command` journal nothing. Closing the session is the control — the
/// same driver then journals a run — so the silence is the outcomes' and not a
/// driver that never records.
#[test]
fn a_sweep_answered_in_use_no_slots_and_no_command_journals_nothing() {
    let world = pooled_world("maintenance-quiet", Some(FAST_PACE));
    let service = world.repository("local-direct", &[]);
    let _other = world.extra_repository("other");
    let _third = world.extra_repository("third");
    let maintain = interpreted_script(&world, "maintain");
    let command = serde_json::to_string(&[maintain.as_str()]).expect("an argv serializes");
    pooled_with_commands(
        &world,
        &[("service", command.as_str()), ("other", command.as_str())],
        "120s",
    );
    cut_a_slot(&world, &service.checkout);
    let token = world.on_onevcs(|| {
        onevcs::Providers::real()
            .vcs
            .open_session(onevcs::SessionRequest {
                placement: Default::default(),
                resume_bundle: None,
                repo: service.checkout.to_string_lossy().into_owned(),
                branch: None,
                branch_name: None,
                branch_prefix: None,
                base: None,
                execution_checkout: None,
                pool: None,
                overflow: None,
                labels: Default::default(),
                refuse_conflicts: false,
                caller_merges_base: false,
                worktree_of: None,
            })
            .expect("a session opens into the slot")
            .token
    });
    assert_eq!(the_slot(&world)["state"]["state"], "in-use");
    assert_eq!(the_slot(&world)["last_maintained"], Value::Null);

    let every = schedule(&world, "quiet", "1s", "");
    held_run(&world, "quiet", 2, &["--maintenance-config", &every]).exited(0);
    // A third sweep begun is what proves the second ended: a driver runs one at a
    // time and takes up a sweep's reports before it starts the next. Not the marker
    // going, which is no sign to wait for here: a sweep that outlasts the one-second
    // pace is followed at once by the next one's marker, and on a Windows runner
    // (run 42632429580, 67 sweeps) no poll ever landed between the two.
    until_sweeps(&world, "quiet", 3);
    assert!(records(&world, "quiet").is_empty(), "{}", world.dump());
    assert_eq!(marker_lines(&world), 0);
    assert_eq!(the_slot(&world)["state"]["state"], "in-use");

    world.on_onevcs(|| {
        onevcs::Providers::real()
            .vcs
            .close_session(&token)
            .expect("the session closes and hands the slot back")
    });
    world.until("the record of the slot once it is free", |world| {
        !records(world, "quiet").is_empty()
    });
    let record = &records(&world, "quiet")[0];
    let identities = record["payload"]["identities"]
        .as_array()
        .expect("identities");
    assert_eq!(
        identities.len(),
        1,
        "only the identity that ran is written: {record}"
    );
    assert_eq!(identities[0]["identity"], SERVICE_IDENTITY, "{record}");
    assert_eq!(
        identities[0]["outcome"]["slots"][0]["outcome"]["ran"]["outcome"], "succeeded",
        "{record}"
    );
    release(&world, "quiet");
}

/// A sweep over session records this host cannot read records that refusal
/// rather than maintaining a slot as though no session held it.
///
/// `pool_maintain` reads the host's open sessions to decide whether a due slot is
/// free; a listing it could not make is not a listing of none, and a sweep that
/// read it as one would run a command in a worktree a session may be working in.
/// So each of the two unreadable states — the sessions directory not a directory,
/// and one record in it not a document — is met by a due slot and a maintain
/// command, and the sweep's record carries the identity's error naming the session
/// records, with nothing run and nothing stamped. Put back, the next sweep
/// maintains the slot, so what the refusal named was the records.
///
/// Broken after the dispatch is placed and mended before the run is let go, as the
/// unlistable-registry journey does, because opening that dispatch reads the same
/// records.
// llmlint: ignore-block[tests_mirror_real_usage] no verb of the sibling's leaves session
// records unreadable, so the state root is written directly.
#[test]
fn a_sweep_over_session_records_it_cannot_read_records_the_refusal_and_runs_nothing() {
    let world = pooled_world("maintenance-unreadable", Some(FAST_PACE));
    let repo = world.repository("local-direct", &[]);
    pooled_with_maintenance(&world, None);
    cut_a_slot(&world, &repo.checkout);
    // Read off the worktree rather than through `pool status`, which refuses the
    // same records the sweep does.
    let marker = Path::new(the_slot(&world)["path"].as_str().expect("a slot path"))
        .join("worktree")
        .join("maintained.log");
    let ran = || {
        std::fs::read_to_string(&marker)
            .unwrap_or_default()
            .lines()
            .count()
    };
    let every = schedule(&world, "unreadable", "1s", "");
    let sessions = world.onevcs_home().join("sessions");
    let aside = world.onevcs_home().join("sessions.aside");
    let record = sessions.join("s-unreadable.json");
    let refused = |record: &Value| {
        record["payload"]["identities"]
            .as_array()
            .is_some_and(|identities| identities.iter().any(|entry| entry.get("error").is_some()))
    };

    for (run, directory) in [("unreadable-directory", true), ("unreadable-record", false)] {
        held_run(&world, run, 2, &["--maintenance-config", &every]).exited(0);
        world.until("the dispatch", |world| {
            !world.events_of(run, "node-dispatched").is_empty()
        });
        if directory {
            std::fs::rename(&sessions, &aside).expect("the sessions directory moves aside");
            std::fs::write(&sessions, "this is not a directory")
                .expect("a file takes the sessions directory's place");
        } else {
            std::fs::write(&record, "{ not a session record")
                .expect("the unreadable record is written");
        }
        // A sweep live across the break read the records whole and may still be
        // running the command it rightly chose; every sweep after its marker goes
        // meets the break, so the count is taken there.
        world.until("the sweep live across the break to end", |world| {
            !sweeping(world, run)
        });
        let before = ran();
        world.until("the record of the refusal", |world| {
            records(world, run).iter().any(refused)
        });
        let met = records(&world, run)
            .into_iter()
            .find(|record| refused(record))
            .expect("the record of the refusal");
        let entry = &met["payload"]["identities"][0];
        assert_eq!(entry["identity"], SERVICE_IDENTITY, "{met}");
        assert!(entry.get("outcome").is_none(), "{met}");
        let error = entry["error"].as_str().expect("an error");
        assert!(error.contains("session"), "{met}");
        assert_eq!(ran(), before, "a command ran in the slot: {met}");
        if directory {
            std::fs::remove_file(&sessions).expect("the file in the directory's place goes");
            std::fs::rename(&aside, &sessions).expect("the sessions directory comes back");
        } else {
            std::fs::remove_file(&record).expect("the unreadable record goes");
        }
        release(&world, run);
    }

    let before = ran();
    held_run(&world, "readable", 2, &["--maintenance-config", &every]).exited(0);
    world.until("the slot to be maintained", |_| ran() > before);
    release(&world, "readable");
}
// llmlint: ignore-end[tests_mirror_real_usage]
// llmlint: ignore-end[expensive_tests_stay_behind_their_own_edge]

/// A pass on which no sweep is due reads neither the registry, nor the session
/// records, nor the workspaces document, and starts no sweep.
///
/// A sweep is what reads all three and lists the slots, and the one sweep the
/// pace allows has ended before the window opens. All three are then made
/// unreadable, so a pass that read any of them would meet the break, and a
/// sweep that met it would journal the refusal. Passes driven across the window
/// with the driver's own sweep count unmoved, nothing journalled and nothing
/// about any of the three in the driver's log are passes that never looked.
// llmlint: ignore-block[expensive_tests_stay_behind_their_own_edge] This
// src/maintenance.rs journey has no narrower Nx edge: noteJourneySource includes src/**/*.
// llmlint: ignore-block[tests_mirror_real_usage] no verb of the sibling's leaves the
// registry, the session records or the workspaces document unreadable, so the state root
// is written directly; the passes, the count and the log are the compiled driver's own.
#[test]
fn a_pass_with_no_sweep_due_reads_no_registry_sessions_or_workspaces_document() {
    let world = pooled_world("maintenance-no-listing", None);
    let repo = world.repository("local-direct", &[]);
    pooled_with_maintenance(&world, None);
    cut_a_slot(&world, &repo.checkout);
    let stamped = world
        .cmd_on(&onevcs_binary(), &["pool", "maintain", "service"])
        .output()
        .expect("onevcs runs");
    assert!(
        stamped.status.success(),
        "{}",
        String::from_utf8_lossy(&stamped.stderr)
    );
    let hour = schedule(&world, "hour", "1h", "");
    held_run(&world, "listless", 2, &["--maintenance-config", &hour]).exited(0);
    until_sweeps(&world, "listless", 1);
    world.until("the sweep to end", |world| !sweeping(world, "listless"));

    let registry = world.onevcs_home().join("registry.json");
    let saved = std::fs::read_to_string(&registry).expect("the host has a registry");
    let sessions = world.onevcs_home().join("sessions");
    let aside = world.onevcs_home().join("sessions.aside");
    let workspaces = world.onevcs_home().join("workspaces.yml");
    let configured = std::fs::read_to_string(&workspaces).expect("the host has a workspaces file");
    let log = world.run_file("listless", "driver.log");
    let logged = std::fs::read_to_string(&log).unwrap_or_default().len();
    let before = crate::harness::counts(&world, "listless");
    std::fs::write(&registry, "{ not a registry").expect("the registry is made unreadable");
    std::fs::rename(&sessions, &aside).expect("the sessions directory moves aside");
    std::fs::write(&sessions, "this is not a directory")
        .expect("a file takes the sessions directory's place");
    std::fs::write(&workspaces, "version: [").expect("the workspaces file is made unreadable");

    // Idle passes, each provoked by a channel command the loop consumes and then
    // sits idle after, across a window rather than a burst.
    let window = std::time::Instant::now();
    let mut nth = 0;
    while nth < 5 || window.elapsed() < std::time::Duration::from_secs(3) {
        world
            .run_with_stdin(
                &["reply", "listless"],
                &json!({"version": 2, "commands": [
                    {"op": "note", "id": "listless-build", "addressee": "worker",
                     "text": format!("idle pass {nth}"), "deliver": "next"}
                ]})
                .to_string(),
            )
            .exited(0);
        world.until("the loop to pass again", |world| {
            crate::harness::counts(world, "listless")
                .since(before)
                .passes
                > nth
        });
        nth += 1;
    }
    let did = crate::harness::counts(&world, "listless").since(before);
    let said = std::fs::read_to_string(&log).unwrap_or_default();
    std::fs::remove_file(&sessions).expect("the file in the directory's place goes");
    std::fs::rename(&aside, &sessions).expect("the sessions directory comes back");
    std::fs::write(&registry, &saved).expect("the registry is put back");
    std::fs::write(&workspaces, &configured).expect("the workspaces file is put back");

    assert!(did.passes >= 5, "{did:?}");
    assert_eq!(
        did.maintenance_sweeps, 0,
        "a pass inside the pace swept: {did:?}"
    );
    assert!(records(&world, "listless").is_empty(), "{}", world.dump());
    let since = &said[logged.min(said.len())..];
    assert!(
        !["registry", "session", "workspaces"]
            .iter()
            .any(|broken| since.contains(broken)),
        "a pass with no sweep due read what was broken:\n{since}"
    );
    release(&world, "listless");
}
// llmlint: ignore-end[tests_mirror_real_usage]
// llmlint: ignore-end[expensive_tests_stay_behind_their_own_edge]

/// Size each named identity's pool, naming a host `maintain` only where one is
/// given: `(name, slots, host command as argv JSON)`.
fn sized_pools(world: &World, pools: &[(&str, u64, Option<&str>)]) {
    let mut document = "version: 1\nrules:\n".to_owned();
    for (name, slots, command) in pools {
        document.push_str(&format!(
            "  - match: {{host: github.com, owner: owner, name: {name}}}\n    pool: {slots}\n    \
             overflow: 0\n"
        ));
        if let Some(command) = command {
            document.push_str(&format!(
                "    maintain:\n      command: {command}\n      timeout: 120s\n"
            ));
        }
    }
    std::fs::write(world.onevcs_home().join("workspaces.yml"), document)
        .expect("the workspaces file is written");
}

/// Commit the repository's own maintenance into its base: `tools/maintain.sh`,
/// the `declared_maintain.sh` fixture, and `onevcs.toml` as given, pushed so every
/// slot cut afterwards carries the script.
#[cfg(unix)]
fn declare(world: &World, checkout: &Path, declaration: &str) {
    let tools = checkout.join("tools");
    std::fs::create_dir_all(&tools).expect("a tools directory");
    onepipeline_testfakes::executable(
        &tools.join("maintain.sh"),
        std::fs::read(repo_file("tests/e2e/declared_maintain.sh")).expect("the fixture ships"),
    );
    std::fs::write(checkout.join("onevcs.toml"), declaration).expect("the declaration is written");
    crate::harness::git(world, checkout, &["add", "-A"]);
    crate::harness::git(
        world,
        checkout,
        &["commit", "-m", "chore: declare the pool maintenance"],
    );
    crate::harness::git(world, checkout, &["push", "origin", "main"]);
}

#[cfg(unix)]
fn declaring(args: &[&str]) -> String {
    let mut argv = vec!["tools/maintain.sh"];
    argv.extend_from_slice(args);
    format!(
        "schema_version = 1\n\n[pool.maintain]\ncommand = {}\ntimeout = \"2m\"\n",
        serde_json::to_string(&argv).expect("an argv serializes")
    )
}

/// Cut `n` slots for the identity: `n` real sessions open at once, then closed,
/// each handing its slot back to the pool.
#[cfg(unix)]
fn cut_slots(world: &World, checkout: &Path, n: usize) {
    world.on_onevcs(|| {
        let vcs = onevcs::Providers::real().vcs;
        let tokens: Vec<_> = (0..n)
            .map(|_| {
                vcs.open_session(onevcs::SessionRequest {
                    placement: Default::default(),
                    resume_bundle: None,
                    repo: checkout.to_string_lossy().into_owned(),
                    branch: None,
                    branch_name: None,
                    branch_prefix: None,
                    base: None,
                    execution_checkout: None,
                    pool: None,
                    overflow: None,
                    labels: Default::default(),
                    refuse_conflicts: false,
                    caller_merges_base: false,
                    worktree_of: None,
                })
                .expect("a session opens on the pooled identity")
                .token
            })
            .collect();
        for token in &tokens {
            vcs.close_session(token)
                .expect("the session closes and hands the slot back");
        }
    });
}

/// Every slot's worktree of the identity, by slot number.
#[cfg(unix)]
fn worktrees(world: &World, repo: &str) -> Vec<PathBuf> {
    let status = pool_status_of(world, repo);
    let mut slots: Vec<(u64, PathBuf)> = status["slots"]
        .as_array()
        .expect("slots")
        .iter()
        .map(|slot| {
            (
                slot["number"].as_u64().expect("a slot number"),
                Path::new(slot["path"].as_str().expect("a slot path")).join("worktree"),
            )
        })
        .collect();
    slots.sort();
    slots.into_iter().map(|(_, worktree)| worktree).collect()
}

/// Write `mebibytes` of ordinary, non-sparse files under the worktree's `scratch/`.
#[cfg(unix)]
fn scratch(worktree: &Path, mebibytes: usize) {
    let dir = worktree.join("scratch");
    std::fs::create_dir_all(&dir).expect("a scratch directory");
    let chunk: Vec<u8> = (0..1024 * 1024).map(|at| (at % 251) as u8 + 1).collect();
    for at in 0..mebibytes {
        std::fs::write(dir.join(format!("output-{at}.bin")), &chunk).expect("a scratch file");
    }
}

/// The allocated bytes under `root`, measured the way the sibling's `disk` is: every
/// entry without following links, each inode's blocks once.
#[cfg(unix)]
fn allocated(root: &Path) -> u64 {
    use std::os::unix::fs::MetadataExt;
    let mut seen = std::collections::HashSet::new();
    let mut pending = vec![root.to_path_buf()];
    let mut bytes = 0;
    while let Some(path) = pending.pop() {
        let metadata = std::fs::symlink_metadata(&path).expect("an entry reads");
        if !seen.insert((metadata.dev(), metadata.ino())) {
            continue;
        }
        bytes += metadata.blocks() * 512;
        if metadata.is_dir() {
            for entry in std::fs::read_dir(&path).expect("a directory lists") {
                pending.push(entry.expect("an entry").path());
            }
        }
    }
    bytes
}

/// `0.3 GiB`, as `results` spells a byte count.
#[cfg(unix)]
fn gib(bytes: u64) -> String {
    format!("{:.1} GiB", bytes as f64 / (1024.0 * 1024.0 * 1024.0))
}

#[cfg(unix)]
fn disk_of(record: &Value, identity: &str, number: u64) -> Value {
    let entry = record["payload"]["identities"]
        .as_array()
        .expect("identities")
        .iter()
        .find(|entry| entry["identity"] == identity)
        .unwrap_or_else(|| panic!("{identity} is not in the record: {record}"));
    entry["outcome"]["slots"]
        .as_array()
        .expect("slots")
        .iter()
        .find(|slot| slot["number"] == number)
        .unwrap_or_else(|| panic!("slot {number} of {identity} is not in the record: {record}"))
        ["outcome"]["ran"]["disk"]
        .clone()
}

/// What a `disk` freed: `before_bytes - after_bytes`, signed.
#[cfg(unix)]
fn dropped(disk: &Value) -> i128 {
    i128::from(disk["before_bytes"].as_u64().expect("before_bytes"))
        - i128::from(disk["after_bytes"].as_u64().expect("after_bytes"))
}

#[cfg(unix)]
fn line_under_header(results: &str) -> Option<&str> {
    let mut lines = results.lines();
    lines.find(|line| line.starts_with("  pool maintenance: last sweep that did something"))?;
    lines.next()
}

/// A sweep runs each repository's own declared maintenance, and `results` says
/// how much it freed.
///
/// Three pooled slots across two identities that declare, in a real `onevcs.toml`,
/// a script they track which removes the ordinary files the journey wrote into each
/// worktree — sized so `other` frees more than `service` across its two slots — and
/// a third identity that declares nothing under a host naming no `maintain`, with the
/// same files in its slot. One sweep removes the declared identities' files and
/// journals one record whose every slot carries the sibling's `disk`, its drop equal
/// to the one this journey measures itself; the third's files stay and it is in
/// neither the record nor the summary. `results` prints the summary directly under
/// the sweep's header — the total, the slots that freed, and each identity by its
/// last path segment, largest first — and the per-identity slot lines as before.
///
/// Unix: the sibling measures allocated blocks only there, and answers `null`
/// elsewhere, so there is no freed figure for a Windows leg to read.
// llmlint: ignore-block[expensive_tests_stay_behind_their_own_edge] This
// src/maintenance.rs journey has no narrower Nx edge: noteJourneySource includes src/**/*.
#[cfg(unix)]
#[test]
fn a_sweep_runs_each_repositorys_declared_maintenance_and_results_says_what_it_freed() {
    let world = pooled_world("maintenance-declared", Some(FAST_PACE));
    let service = world.repository("local-direct", &[]);
    let other = world.extra_repository("other");
    let third = world.extra_repository("third");
    sized_pools(
        &world,
        &[("service", 2, None), ("other", 1, None), ("third", 1, None)],
    );
    declare(&world, &service.checkout, &declaring(&[]));
    declare(&world, &other.checkout, &declaring(&[]));
    cut_slots(&world, &service.checkout, 2);
    cut_slots(&world, &other.checkout, 1);
    cut_slots(&world, &third.checkout, 1);

    let service_slots = worktrees(&world, "service");
    assert_eq!(service_slots.len(), 2);
    scratch(&service_slots[0], 64);
    scratch(&service_slots[1], 48);
    let other_slot = &worktrees(&world, "other")[0];
    scratch(other_slot, 220);
    let third_slot = &worktrees(&world, "third")[0];
    scratch(third_slot, 8);
    let maintained = [
        (SERVICE_IDENTITY, 1, &service_slots[0]),
        (SERVICE_IDENTITY, 2, &service_slots[1]),
        ("github.com/owner/other", 1, other_slot),
    ];
    let before: Vec<u64> = maintained
        .iter()
        .map(|(_, _, worktree)| allocated(worktree))
        .collect();

    let hour = schedule(&world, "declared", "1h", "");
    held_run(&world, "declared", 2, &["--maintenance-config", &hour]).exited(0);
    world.until("the record of the sweep", |world| {
        !records(world, "declared").is_empty()
    });
    release(&world, "declared");
    let all = records(&world, "declared");
    assert_eq!(all.len(), 1, "{}", world.dump());
    let record = &all[0];

    for (_, _, worktree) in &maintained {
        assert!(!worktree.join("scratch").exists(), "{}", worktree.display());
    }
    assert!(
        third_slot.join("scratch/output-0.bin").is_file(),
        "an identity declaring nothing was maintained"
    );
    let identities: Vec<&str> = record["payload"]["identities"]
        .as_array()
        .expect("identities")
        .iter()
        .map(|entry| entry["identity"].as_str().expect("a key"))
        .collect();
    assert_eq!(
        identities,
        ["github.com/owner/other", SERVICE_IDENTITY],
        "{record}"
    );
    let mut freed: Vec<(&str, u64)> = Vec::new();
    for ((identity, number, worktree), before) in maintained.iter().zip(&before) {
        let measured = i128::from(*before) - i128::from(allocated(worktree));
        let disk = disk_of(record, identity, *number);
        assert_eq!(
            dropped(&disk),
            measured,
            "slot {number} of {identity}: {record}"
        );
        assert!(measured > 0, "slot {number} of {identity} freed nothing");
        let name = identity.rsplit('/').next().expect("a segment");
        match freed.iter_mut().find(|(seen, _)| *seen == name) {
            Some((_, sum)) => *sum += measured as u64,
            None => freed.push((name, measured as u64)),
        }
    }
    freed.sort_by_key(|(_, bytes)| std::cmp::Reverse(*bytes));
    assert_eq!(freed[0].0, "other", "the journey's sizes put other first");
    let total: u64 = freed.iter().map(|(_, bytes)| bytes).sum();
    let summary = format!(
        "  pool maintenance: freed {} across 3 slot(s) ({})",
        gib(total),
        freed
            .iter()
            .map(|(name, bytes)| format!("{name} {}", gib(*bytes)))
            .collect::<Vec<_>>()
            .join(", ")
    );
    let results = world.run(&["results", "declared"]);
    results
        .exited(0)
        .out_has(&format!(
            "{SERVICE_IDENTITY} (every 1h): slot 1 ran — succeeded in"
        ))
        .out_has("; slot 2 ran — succeeded in")
        .out_has("github.com/owner/other (every 1h): slot 1 ran — succeeded in");
    assert_eq!(
        line_under_header(&results.stdout),
        Some(summary.as_str()),
        "{}",
        results.stdout
    );
    assert!(!results.stdout.contains("third"), "{}", results.stdout);
}
// llmlint: ignore-end[expensive_tests_stay_behind_their_own_edge]

/// Puts a directory's permissions back however the journey ends, so the world's
/// scratch can be removed.
#[cfg(unix)]
struct Unlocked(PathBuf);

#[cfg(unix)]
impl Drop for Unlocked {
    fn drop(&mut self) {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&self.0, std::fs::Permissions::from_mode(0o755));
    }
}

/// A slot that grew, and one the sibling could not measure, free nothing; the
/// other slots' reductions still sum, count and order as before.
///
/// Two identities, two slots each. In `service` one slot's files are removed and
/// the other's maintenance writes more than it holds; in `other` one slot's files
/// are removed and the other carries a directory nobody may read, so the
/// sibling's measure of that worktree fails and its `disk` is `null`. The record
/// carries both as they happened, and `results`' summary counts exactly the two
/// slots that shrank, with their sum and in their order.
// llmlint: ignore-block[expensive_tests_stay_behind_their_own_edge] This
// src/maintenance.rs journey has no narrower Nx edge: noteJourneySource includes src/**/*.
#[cfg(unix)]
#[test]
fn a_slot_that_grew_or_could_not_be_measured_frees_nothing_in_the_summary() {
    use std::os::unix::fs::PermissionsExt;
    let world = pooled_world("maintenance-unfreed", Some(FAST_PACE));
    let service = world.repository("local-direct", &[]);
    let other = world.extra_repository("other");
    sized_pools(&world, &[("service", 2, None), ("other", 2, None)]);
    declare(&world, &service.checkout, &declaring(&[]));
    declare(&world, &other.checkout, &declaring(&[]));
    cut_slots(&world, &service.checkout, 2);
    cut_slots(&world, &other.checkout, 2);

    let service_slots = worktrees(&world, "service");
    let other_slots = worktrees(&world, "other");
    scratch(&service_slots[0], 80);
    std::fs::write(
        service_slots[1].join("grow.bytes"),
        (40 * 1024 * 1024).to_string(),
    )
    .expect("the growth is asked for");
    scratch(&other_slots[0], 150);
    scratch(&other_slots[1], 30);
    let locked = other_slots[1].join("locked");
    std::fs::create_dir_all(&locked).expect("a directory to lock");
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000))
        .expect("the directory is locked");
    let unlocked = Unlocked(locked);
    let shrinking_before = [allocated(&service_slots[0]), allocated(&other_slots[0])];

    let hour = schedule(&world, "unfreed", "1h", "");
    held_run(&world, "unfreed", 2, &["--maintenance-config", &hour]).exited(0);
    world.until("the record of the sweep", |world| {
        !records(world, "unfreed").is_empty()
    });
    release(&world, "unfreed");
    drop(unlocked);
    let all = records(&world, "unfreed");
    assert_eq!(all.len(), 1, "{}", world.dump());
    let record = &all[0];

    let grew = disk_of(record, SERVICE_IDENTITY, 2);
    assert!(dropped(&grew) < 0, "the slot did not grow: {record}");
    assert_eq!(
        disk_of(record, "github.com/owner/other", 2),
        Value::Null,
        "{record}"
    );
    assert!(
        !other_slots[1].join("scratch").exists(),
        "the command did not run"
    );
    let service_freed = disk_of(record, SERVICE_IDENTITY, 1);
    let other_freed = disk_of(record, "github.com/owner/other", 1);
    assert_eq!(
        dropped(&service_freed),
        i128::from(shrinking_before[0]) - i128::from(allocated(&service_slots[0])),
        "{record}"
    );
    assert_eq!(
        dropped(&other_freed),
        i128::from(shrinking_before[1]) - i128::from(allocated(&other_slots[0])),
        "{record}"
    );
    let (service_freed, other_freed) =
        (dropped(&service_freed) as u64, dropped(&other_freed) as u64);
    assert!(
        other_freed > service_freed,
        "the journey's sizes put other first"
    );
    let summary = format!(
        "  pool maintenance: freed {} across 2 slot(s) (other {}, service {})",
        gib(service_freed + other_freed),
        gib(other_freed),
        gib(service_freed)
    );
    let results = world.run(&["results", "unfreed"]);
    results.exited(0);
    assert_eq!(
        line_under_header(&results.stdout),
        Some(summary.as_str()),
        "{}",
        results.stdout
    );
}
// llmlint: ignore-end[expensive_tests_stay_behind_their_own_edge]

/// A sweep over idle slots whose identities declare nothing, under a host naming
/// no `maintain`, journals nothing: nothing ran and nothing went wrong.
///
/// The release can land inside a sweep the pace began after the second one ended.
/// That sweep is cut short, and the contract has a pass cut short write its record
/// "even where it would otherwise write nothing" — so where one is written, it is
/// that cut and names no identity. The cut itself is
/// `a_closing_driver_journals_the_cut_of_a_sweep_over_identities_that_declare_nothing`'s.
// llmlint: ignore-block[expensive_tests_stay_behind_their_own_edge] This
// src/maintenance.rs journey has no narrower Nx edge: noteJourneySource includes src/**/*.
#[test]
fn a_sweep_over_identities_that_declare_nothing_journals_nothing() {
    let world = pooled_world("maintenance-undeclared", Some(CLOSING_PACE));
    let service = world.repository("local-direct", &[]);
    let other = world.extra_repository("other");
    sized_pools(&world, &[("service", 1, None), ("other", 1, None)]);
    cut_a_slot(&world, &service.checkout);
    cut_a_slot(&world, &other.checkout);

    let every = schedule(&world, "undeclared", "1s", "");
    held_run(&world, "undeclared", 2, &["--maintenance-config", &every]).exited(0);
    until_sweeps(&world, "undeclared", 2);
    world.until("the second sweep to end", |world| {
        !sweeping(world, "undeclared")
    });
    release(&world, "undeclared");
    let recorded = records(&world, "undeclared");
    assert!(recorded.len() <= 1, "{}", world.dump());
    for record in &recorded {
        assert_eq!(record["payload"]["identities"], json!([]), "{record}");
        assert_eq!(
            record["payload"]["cut_short"]["reason"], "driver-closing",
            "a sweep that was not cut short was recorded: {record}"
        );
    }
    for repo in ["service", "other"] {
        assert_eq!(the_slot_of(&world, repo)["last_maintained"], Value::Null);
    }
    let results = world.run(&["results", "undeclared"]);
    let stdout = &results.exited(0).stdout;
    if recorded.is_empty() {
        assert!(!stdout.contains("pool maintenance"), "{stdout}");
    } else {
        assert!(!stdout.contains("(every "), "{stdout}");
        assert!(
            stdout.contains("the sweep was cut short as the driver closed"),
            "{stdout}"
        );
    }
}
// llmlint: ignore-end[expensive_tests_stay_behind_their_own_edge]

/// The failpoint a driver's first sweep meets inside its first identity.
const IDENTITY_GATE: &str = "ONEPIPELINE_TEST_MAINTENANCE_IDENTITY_GATE";

/// The failpoint a driver meets the first time it raises a sweep's stop.
const STOP_GATE: &str = "ONEPIPELINE_TEST_MAINTENANCE_STOP_GATE";

/// A sweep over identities that declare nothing, caught in progress by its driver
/// closing, journals the cut and nothing else: no identity, and every identity it
/// never began named in `cut_short` — the contract's "a pass cut short writes its
/// record even where it would otherwise write nothing".
///
/// The sweep is held inside its first identity, `other`, until the driver has
/// raised its stop, so the cut lands at that boundary on every host however fast
/// it runs. `other` then answers that it declares nothing, `service` is never
/// begun, and the retirement pass is never begun either; `results` renders the cut.
// llmlint: ignore-block[expensive_tests_stay_behind_their_own_edge] This
// src/maintenance.rs journey has no narrower Nx edge: noteJourneySource includes src/**/*.
#[test]
fn a_closing_driver_journals_the_cut_of_a_sweep_over_identities_that_declare_nothing() {
    // llmlint: ignore-block[tests_mirror_real_usage] the interleaving is the property: no
    // user-facing input can place a driver's close inside a sweep over identities that
    // declare nothing, which answer at once. The failpoints only order the real binary over
    // the real linked sibling, and every outcome is asserted on the binary's own records.
    let inside = crate::harness::Rendezvous::failpoint();
    let stopping = crate::harness::Rendezvous::failpoint();
    let relayed = crate::harness::Rendezvous::failpoint();
    let world = pooled_world("maintenance-undeclared-cut", Some(FAST_PACE))
        .with_env(IDENTITY_GATE, &inside.address())
        .with_env(STOP_GATE, &stopping.address())
        .with_env(
            "ONEPIPELINE_TEST_SETTLEMENT_RELAYED_GATE",
            &relayed.address(),
        );
    // llmlint: ignore-end[tests_mirror_real_usage]
    let service = world.repository("local-direct", &[]);
    let other = world.extra_repository("other");
    sized_pools(&world, &[("service", 1, None), ("other", 1, None)]);
    cut_a_slot(&world, &service.checkout);
    cut_a_slot(&world, &other.checkout);

    let every = schedule(&world, "cut", "1s", "");
    held_run(&world, "cut", 2, &["--maintenance-config", &every]).exited(0);
    let held = inside.arrived();
    assert!(sweeping(&world, "cut"), "{}", world.dump());
    world.release("cut-build.go");
    // The loop has its settlement, but the relay cannot forward the sweep's
    // reports. Joining the sweep must suffice to put those reports on the
    // loop's receiver before close-out drains it.
    let relay_held = relayed.arrived();
    stopping.arrived().release();
    held.release();
    world.until("the cut run's result", |world| {
        world.run_file("cut", "result.json").is_file()
    });

    relay_held.release();
    let recorded = records(&world, "cut");
    assert_eq!(recorded.len(), 1, "{}", world.dump());
    let payload = &recorded[0]["payload"];
    assert_eq!(payload["identities"], json!([]), "{payload}");
    assert_eq!(
        payload["cut_short"],
        json!({"reason": "driver-closing", "unreached": [SERVICE_IDENTITY]}),
        "{payload}"
    );
    let retirement = world.events_of("cut", "branches-retired");
    assert_eq!(retirement.len(), 1, "{}", world.dump());
    assert_eq!(
        retirement[0]["payload"],
        json!({
            "retired": [],
            "failed": [],
            "cut_short": {
                "reason": "driver-closing",
                "unreached": ["github.com/owner/other", SERVICE_IDENTITY],
            },
        })
    );
    for repo in ["service", "other"] {
        assert_eq!(the_slot_of(&world, repo)["last_maintained"], Value::Null);
    }
    assert!(!sweeping(&world, "cut"), "the marker outlived the driver");
    world.run(&["results", "cut"]).exited(0).out_has(
        "the sweep was cut short as the driver closed, and did not reach: \
         github.com/owner/service",
    );
}
// llmlint: ignore-end[expensive_tests_stay_behind_their_own_edge]

/// The failpoint a retirement pass meets at every identity, once it has asked the
/// loop what the run names there and before it has the answer.
const NAMES_GATE: &str = "ONEPIPELINE_TEST_RETIREMENT_NAMES_GATE";

/// A driver closing while its sweep's retirement pass waits on it for what the run
/// names cuts that pass at the identity it was asking about, and journals the cut:
/// nothing retired, nothing failed, that identity in `cut_short`.
///
/// The sweep is held inside its one identity's maintenance until the driver,
/// closing as its run settles, has raised the sweep's stop; the pass that follows
/// asks a loop that has stopped reading its channel, on every host however fast
/// either side runs. A pass that waited for an answer there would hold the closing
/// driver for good; the run's result and the journal say the driver closed.
// llmlint: ignore-block[expensive_tests_stay_behind_their_own_edge] This
// src/maintenance.rs journey has no narrower Nx edge: noteJourneySource includes src/**/*.
#[test]
fn a_closing_driver_cuts_a_retirement_pass_waiting_on_what_the_run_names() {
    // llmlint: ignore-block[tests_mirror_real_usage] the interleaving is the property: no
    // user-facing input can place a driver's close between its sweep's maintenance and that
    // sweep's retirement pass asking what the run names. The failpoints only order the real
    // binary over the real linked sibling, and every outcome is asserted on the binary's own
    // records.
    let inside = crate::harness::Rendezvous::failpoint();
    let stopping = crate::harness::Rendezvous::failpoint();
    let asking = crate::harness::Rendezvous::failpoint();
    let world = pooled_world("maintenance-names-cut", Some(FAST_PACE))
        .with_env(IDENTITY_GATE, &inside.address())
        .with_env(STOP_GATE, &stopping.address())
        .with_env(NAMES_GATE, &asking.address());
    // llmlint: ignore-end[tests_mirror_real_usage]
    let service = world.repository("local-direct", &[]);
    sized_pools(&world, &[("service", 1, None)]);
    cut_a_slot(&world, &service.checkout);

    let every = schedule(&world, "named", "1s", "");
    held_run(&world, "named", 2, &["--maintenance-config", &every]).exited(0);
    let held =
        inside.arrived_within_a_step(&world, "the sweep to hold inside service's maintenance");
    world.release("named-build.go");
    let stop =
        stopping.arrived_within_a_step(&world, "the closing driver to raise its sweep's stop");
    held.release();
    asking
        .arrived_within_a_step(
            &world,
            "the retirement pass to ask the closing driver what the run names",
        )
        .release();
    stop.release();
    world.until("the named run's result", |world| {
        world.run_file("named", "result.json").is_file()
    });

    // The maintenance it was held inside finished uncut — a cut one writes its record
    // regardless — and of an identity declaring nothing it records nothing: only the
    // retirement pass was cut.
    assert!(records(&world, "named").is_empty(), "{}", world.dump());
    let retirement = world.events_of("named", "branches-retired");
    assert_eq!(retirement.len(), 1, "{}", world.dump());
    assert_eq!(
        retirement[0]["payload"],
        json!({
            "retired": [],
            "failed": [],
            "cut_short": {"reason": "driver-closing", "unreached": [SERVICE_IDENTITY]},
        })
    );
    assert!(!sweeping(&world, "named"), "the marker outlived the driver");
}
// llmlint: ignore-end[expensive_tests_stay_behind_their_own_edge]

/// A sweep whose only activity is a declared command that succeeds and frees
/// nothing journals one record carrying that `succeeded`, and `results` prints no
/// summary line for it.
// llmlint: ignore-block[expensive_tests_stay_behind_their_own_edge] This
// src/maintenance.rs journey has no narrower Nx edge: noteJourneySource includes src/**/*.
#[cfg(unix)]
#[test]
fn a_declared_command_that_frees_nothing_is_recorded_with_no_summary() {
    let world = pooled_world("maintenance-nothing-freed", Some(FAST_PACE));
    let service = world.repository("local-direct", &[]);
    sized_pools(&world, &[("service", 1, None)]);
    declare(&world, &service.checkout, &declaring(&[]));
    cut_a_slot(&world, &service.checkout);

    let hour = schedule(&world, "nothing", "1h", "");
    held_run(&world, "nothing", 2, &["--maintenance-config", &hour]).exited(0);
    world.until("the record of the sweep", |world| {
        !records(world, "nothing").is_empty()
    });
    release(&world, "nothing");
    let all = records(&world, "nothing");
    assert_eq!(all.len(), 1, "{}", world.dump());
    let ran = &all[0]["payload"]["identities"][0]["outcome"]["slots"][0]["outcome"]["ran"];
    assert_eq!(ran["outcome"], "succeeded", "{}", all[0]);
    assert!(dropped(&ran["disk"]) <= 0, "{}", all[0]);
    let results = world.run(&["results", "nothing"]);
    results.exited(0).out_has(&format!(
        "{SERVICE_IDENTITY} (every 1h): slot 1 ran — succeeded in"
    ));
    assert!(
        !results.stdout.contains("pool maintenance: freed"),
        "{}",
        results.stdout
    );
}
// llmlint: ignore-end[expensive_tests_stay_behind_their_own_edge]

/// A sweep whose declared command fails journals one record carrying the
/// failure, as the sibling reports it.
// llmlint: ignore-block[expensive_tests_stay_behind_their_own_edge] This
// src/maintenance.rs journey has no narrower Nx edge: noteJourneySource includes src/**/*.
#[cfg(unix)]
#[test]
fn a_declared_command_that_fails_is_recorded_as_failed() {
    let world = pooled_world("maintenance-declared-fails", Some(FAST_PACE));
    let service = world.repository("local-direct", &[]);
    sized_pools(&world, &[("service", 1, None)]);
    declare(&world, &service.checkout, &declaring(&["3"]));
    cut_a_slot(&world, &service.checkout);

    let hour = schedule(&world, "fails", "1h", "");
    held_run(&world, "fails", 2, &["--maintenance-config", &hour]).exited(0);
    world.until("the record of the sweep", |world| {
        !records(world, "fails").is_empty()
    });
    release(&world, "fails");
    let all = records(&world, "fails");
    assert_eq!(all.len(), 1, "{}", world.dump());
    assert_eq!(
        all[0]["payload"]["identities"][0]["outcome"]["slots"][0]["outcome"]["ran"]["outcome"],
        json!({"failed": {"exit": 3}}),
        "{}",
        all[0]
    );
    world.run(&["results", "fails"]).exited(0).out_has(&format!(
        "{SERVICE_IDENTITY} (every 1h): slot 1 ran — failed (exit 3) in"
    ));
}
// llmlint: ignore-end[expensive_tests_stay_behind_their_own_edge]

/// A repository whose `onevcs.toml` does not parse has nothing run for it — not
/// even the command its host names — and the sweep journals one record carrying
/// `maintenance-unreadable` with the sibling's reason, which `results` prints on
/// that identity's line.
// llmlint: ignore-block[expensive_tests_stay_behind_their_own_edge] This
// src/maintenance.rs journey has no narrower Nx edge: noteJourneySource includes src/**/*.
#[test]
fn a_malformed_declaration_is_recorded_unreadable_and_the_host_command_does_not_run() {
    let world = pooled_world("maintenance-unreadable", Some(FAST_PACE));
    let service = world.repository("local-direct", &[]);
    let maintain = interpreted_script(&world, "maintain");
    let host = serde_json::to_string(&[maintain.as_str()]).expect("an argv serializes");
    sized_pools(&world, &[("service", 1, Some(host.as_str()))]);
    // The slot is cut before the declaration breaks: onevcs refuses to open a
    // session on a repository whose declaration it cannot read, so a pool can only
    // hold a slot whose repository's base was broken after the slot was cut.
    cut_a_slot(&world, &service.checkout);
    std::fs::write(
        service.checkout.join("onevcs.toml"),
        "schema_version = 1\n\n[pool.maintain]\ncommand = 5\n",
    )
    .expect("the declaration is written");
    crate::harness::git(&world, &service.checkout, &["add", "-A"]);
    crate::harness::git(
        &world,
        &service.checkout,
        &["commit", "-m", "chore: declare a malformed maintenance"],
    );

    let hour = schedule(&world, "unreadable", "1h", "");
    held_run(&world, "unreadable", 2, &["--maintenance-config", &hour]).exited(0);
    world.until("the record of the sweep", |world| {
        !records(world, "unreadable").is_empty()
    });
    let record = records(&world, "unreadable")[0].clone();
    let entry = &record["payload"]["identities"][0];
    assert_eq!(entry["identity"], SERVICE_IDENTITY, "{record}");
    let reason = entry["outcome"]["maintenance-unreadable"]["reason"]
        .as_str()
        .unwrap_or_else(|| panic!("no unreadable outcome: {record}"))
        .to_owned();
    assert!(reason.contains("onevcs.toml"), "{reason}");
    assert_eq!(marker_lines(&world), 0, "the host's command ran");
    assert_eq!(the_slot(&world)["last_maintained"], Value::Null);
    release(&world, "unreadable");
    world
        .run(&["results", "unreadable"])
        .exited(0)
        .out_has(&format!(
            "      {SERVICE_IDENTITY} — maintenance unreadable: {}\n",
            reason
                .chars()
                .map(|c| if c.is_control() { ' ' } else { c })
                .collect::<String>()
        ));
}
// llmlint: ignore-end[expensive_tests_stay_behind_their_own_edge]

/// Both halves of the maintain fixture answer the same way: what one platform's
/// half names, the other's names too, so a name added to one alone fails here
/// rather than on the other platform's leg with nothing pointing at the fixture.
// llmlint: ignore-block[tests_mirror_real_usage] the subject is the suite's own
// scaffolding — that its two halves agree — which no platform can execute both sides
// of; the fixture itself is run the way its caller runs it, as the maintain command
// `onevcs` spawns, in this module's journeys.
#[test]
fn both_halves_of_each_fixture_take_the_same_arguments() {
    for (sh, bat, marks) in [(
        "maintain.sh",
        "maintain.bat",
        [
            "maintained.log",
            "ONEPIPELINE_E2E_MAINTAIN_EXIT",
            "ONEPIPELINE_E2E_MAINTAIN_SLEEP",
        ],
    )] {
        let shell = std::fs::read_to_string(repo_file(&format!("tests/e2e/{sh}")))
            .expect("the shell half ships");
        let batch = std::fs::read_to_string(repo_file(&format!("tests/e2e/{bat}")))
            .expect("the batch half ships");
        for mark in marks {
            assert!(shell.contains(mark), "{sh} no longer names {mark}");
            assert!(batch.contains(mark), "{bat} no longer names {mark}");
        }
    }
} // llmlint: ignore-end[tests_mirror_real_usage]

/// The journeys in this module share the `e2e` group at one thread, and never run
/// beside a rate journey — `loopcost`'s and `adoption`'s, which count loop passes
/// across a window — because each of those takes the whole group.
///
/// Held as the runner reads it: no override decides this module's threads, every
/// override that does asks for the group's whole cap, and the assignment puts
/// every test of this binary into the group. A later edit giving this module its
/// own group, or a whole-group journey fewer threads, fails here rather than as a
/// rate journey that is slow on one platform's leg; `tests/nextest_runs.rs` shows
/// the same arrangement keeping them apart through nextest's own scheduling.
// llmlint: ignore-block[tests_mirror_real_usage] the subject is the runner's
// configuration, which only nextest executes; running nextest from inside a test
// it is running is the nesting `.config/nextest.toml` already declines.
#[test]
fn the_maintenance_journeys_never_share_a_whole_group_journeys_run() {
    let text = std::fs::read_to_string(repo_file(".config/nextest.toml"))
        .expect("the runner's configuration ships");
    let config: toml::Value = toml::from_str(&text).expect("the configuration parses");
    let groups = config["test-groups"]
        .as_table()
        .expect("the configuration declares test groups");
    assert_eq!(
        groups.keys().collect::<Vec<_>>(),
        ["e2e"],
        "a second group runs beside the e2e group's whole-group journeys"
    );
    let cap = groups["e2e"]["max-threads"]
        .as_integer()
        .expect("the e2e group has a cap");
    let overrides = config["profile"]["default"]["overrides"]
        .as_array()
        .expect("the default profile has overrides");
    let filter = |entry: &toml::Value| entry["filter"].as_str().unwrap_or_default().to_owned();
    assert!(
        module_path!().ends_with("::maintenance"),
        "this test no longer names the module it holds: {}",
        module_path!()
    );
    for entry in overrides {
        assert!(
            !filter(entry).contains("maintenance"),
            "an override names this module, so something other than the group decides its \
             threads or group: {entry}"
        );
        if let Some(threads) = entry.get("threads-required") {
            assert_eq!(
                threads.as_integer(),
                Some(cap),
                "a journey asks for part of the group, so a maintenance journey can run \
                 beside it: {entry}"
            );
        }
    }
    let grouped = overrides
        .iter()
        .find(|entry| entry.get("test-group").is_some())
        .expect("an override assigns the e2e group");
    assert_eq!(grouped["test-group"].as_str(), Some("e2e"));
    assert!(
        filter(grouped)
            .split(" or ")
            .any(|term| term == "binary(e2e)"),
        "the first group assignment no longer takes every test of this binary: {grouped}"
    );
} // llmlint: ignore-end[tests_mirror_real_usage]

/// The rate journeys take the whole of the `e2e` group too, so on the four-core
/// Windows leg nothing shares the machine with the window each one counts passes
/// across.
///
/// Held as the runner reads it — the override naming them at the group's cap,
/// with no earlier one deciding their threads — and each journey the override
/// names still exists under that name. nextest refuses a `binary()` that matches nothing but accepts a `test(=…)`
/// that does, so a renamed rate journey would quietly lose its override.
// llmlint: ignore-block[tests_mirror_real_usage] the subject is the runner's
// configuration, which only nextest executes; running nextest from inside a test
// it is running is the nesting `.config/nextest.toml` already declines.
#[test]
fn the_rate_journeys_take_the_whole_group() {
    const RATE_JOURNEYS: [(&str, &str); 4] = [
        (
            "adoption",
            "a_held_release_is_asked_about_on_its_own_interval_however_fast_the_loop_runs",
        ),
        (
            "loopcost",
            "a_converged_run_does_no_scheduling_work_while_it_records_nothing",
        ),
        (
            "loopcost",
            "an_idle_pass_does_not_grow_with_the_run_it_is_idling_on",
        ),
        (
            "loopcost",
            "another_runs_ledger_is_read_on_its_own_interval_and_not_on_the_loops",
        ),
    ];
    let text = std::fs::read_to_string(repo_file(".config/nextest.toml"))
        .expect("the runner's configuration ships");
    let config: toml::Value = toml::from_str(&text).expect("the configuration parses");
    let cap = config["test-groups"]["e2e"]["max-threads"]
        .as_integer()
        .expect("the e2e group has a cap");
    let overrides = config["profile"]["default"]["overrides"]
        .as_array()
        .expect("the default profile has overrides");
    let filter = |entry: &toml::Value| entry["filter"].as_str().unwrap_or_default().to_owned();
    let terms: Vec<String> = RATE_JOURNEYS
        .iter()
        .map(|(module, name)| format!("test(={module}::{name})"))
        .collect();
    let required = overrides
        .iter()
        .find(|entry| filter(entry).contains(&terms[0]))
        .expect("an override names the rate journeys");
    assert_eq!(
        filter(required),
        format!("binary(e2e) and ({})", terms.join(" or "))
    );
    assert_eq!(
        required
            .get("threads-required")
            .and_then(toml::Value::as_integer),
        Some(cap)
    );
    for (module, name) in RATE_JOURNEYS {
        let source = std::fs::read_to_string(repo_file(&format!("tests/e2e/{module}.rs")))
            .expect("the rate journey's module ships");
        assert!(
            source.contains(&format!("\nfn {name}() {{")),
            "{module}::{name} is no longer a journey, so the override naming it holds nothing"
        );
    }
    // No earlier override decides these journeys' threads: the one before it
    // names the host-sized journeys.
    for earlier in overrides
        .iter()
        .take_while(|entry| filter(entry) != filter(required))
    {
        if earlier.get("threads-required").is_some() {
            assert_eq!(filter(earlier), "test(/a_host_sized/)", "{earlier}");
        }
    }
} // llmlint: ignore-end[tests_mirror_real_usage]
