//! A write-back store call that keeps outlasting its deadline, driven end to end against the
//! compiled binary and the real store it links, through the scripted source that holds one call
//! of each attempt until the journey lets it go.
//!
//! Before this, a call that could never finish inside its deadline was cancelled and asked again
//! under the same deadline on the retry schedule, for ever: one run made 306 identical copies in
//! twelve hours, each repeating the store's whole fixed cost, and its log said so once. What these
//! journeys hold is the rule that replaced it (`src/writeback.rs`'s `Overruns`): each consecutive
//! overrun of one call doubles that call's next deadline — 2, 4, then 8 times what it would get —
//! the fourth is recorded as a `refused` line of kind `deadline-overrun` and raised once with the
//! planner, and nothing asks again until the run's graph changes, when the call gets the capped
//! deadline and an overrun is refused again at once. A call that answers inside its deadline ends
//! its streak, and every failing streak is stated on the driver's standard error as it grows.
//!
//! Every deadline is read from what the driver records — the refusal its projection record
//! carries, which names the seconds it allowed — and never from elapsed time: the journeys run on
//! a journey's clock that carries the binary's backstops (`World::on_journey_clock_with_backstops`),
//! and move it to each held call's deadline rather than sitting one out, at the world's time scale
//! (`harness::TIME_SCALE`), where the floor and the default per-item budget are the shipped
//! figures times that scale.

// llmlint: ignore-file[e2e_not_mocked] `World` substitutes `oneagentgraph` at its subprocess
// boundary and nothing inside the crate under test, which is driven as a real compiled binary.
// The scripted source serves every call out of the real `local-md` plugin and adds only a hold in
// front of one call, so what the store answers is the real store's own. `harness.rs` carries the
// same suppression and the full rationale.

use std::time::Duration;

use serde_json::{json, Value};

use crate::harness::{
    agent, end_driver, plan_of, scaled_secs_by, Rendezvous, World, RENDEZVOUS_SECONDS_ENV,
    SCRIPTED_KEY, TIME_SCALE,
};
use crate::linear_writeback::projection_records;

/// The floor every read and a project key's write are allowed, at the world's scale.
fn floor() -> u64 {
    scaled_secs_by(
        TIME_SCALE,
        onepipeline::cli::WRITEBACK_COMMAND_FLOOR_SECONDS,
    )
}

/// What a write of one item is allowed — a one-item copy or a targeted update: the floor and one
/// item's default budget, at the world's scale.
fn one_item() -> u64 {
    floor()
        + scaled_secs_by(
            TIME_SCALE,
            onepipeline::cli::DEFAULT_WRITEBACK_ITEM_BUDGET_SECONDS.get(),
        )
}

/// The deadline multiples the rule gives four consecutive overruns of one call.
const DOUBLING: [u64; 4] = [1, 2, 4, 8];

/// The driver's log, or nothing yet.
fn log(world: &World, run: &str) -> String {
    std::fs::read_to_string(world.run_file(run, "driver.log")).unwrap_or_default()
}

/// The seconds a failed record line says `call` was allowed and outlasted, where that is how its
/// attempt ended.
fn overran_by(record: &Value, call: &str) -> Option<u64> {
    let reason = record["reason"].as_str()?;
    let rest = reason.strip_prefix(&format!("{call} exceeded "))?;
    rest.split(' ').next()?.parse().ok()
}

/// Every record line of an attempt `call` overran in, in order.
fn overruns(world: &World, run: &str, call: &str) -> Vec<Value> {
    projection_records(world, run)
        .into_iter()
        .filter(|record| overran_by(record, call).is_some())
        .collect()
}

/// The planner surfaces raised for a `deadline-overrun` stop.
fn stop_surfaces(world: &World, run: &str) -> Vec<String> {
    world
        .events_of(run, "planner-surface-queued")
        .iter()
        .filter_map(|event| event["payload"]["message"].as_str().map(str::to_owned))
        .filter(|message| message.contains("kind: deadline-overrun"))
        .collect()
}

/// A run whose next projection makes the held call, and the hold that meets it.
struct Overrunning {
    world: World,
    run: String,
    project: String,
    /// The store call a refusal names.
    call: &'static str,
    /// What the call is allowed before any overrun, in seconds.
    base: u64,
    holding: Rendezvous,
    /// The deadline wait the binary schedules for the held call on the journey's clock.
    wait: &'static str,
    /// How many of those had been scheduled before the held call could be reached.
    seen: usize,
    /// What the world's fixtures need kept for as long as the run is.
    _kept: Vec<Box<dyn std::any::Any>>,
}

impl Overrunning {
    /// Let `times` attempts' held call overrun, one at a time: met at the hold, its deadline
    /// passed on the journey's clock, and the failed record line it ends in awaited. Answers the
    /// seconds each was allowed, as its record says.
    fn overrun(&mut self, times: usize) -> Vec<u64> {
        let clock = self.world.clock();
        let mut allowed = Vec::new();
        for _ in 0..times {
            let before = overruns(&self.world, &self.run, self.call).len();
            let held = self.holding.arrived();
            // The held call's deadline is the last one scheduled since the journey last looked:
            // the attempt is held inside it, so nothing after it is scheduled meanwhile.
            let seen = self.seen;
            self.world
                .until(&format!("{} to schedule its deadline", self.call), |_| {
                    clock.waits_for(self.wait).len() > seen
                });
            let waits = clock.waits_for(self.wait);
            self.seen = waits.len();
            let deadline = waits.last().expect("a deadline was scheduled").clone();
            clock.advance_to(deadline.due_ms());
            self.world.until(
                &format!("the overrun of {} to be recorded", self.call),
                |world| overruns(world, &self.run, self.call).len() > before,
            );
            held.release();
            let record = overruns(&self.world, &self.run, self.call)
                .pop()
                .expect("the overrun's record");
            assert_eq!(
                deadline.ms / 1_000,
                overran_by(&record, self.call).expect("an overrun"),
                "the deadline the driver scheduled is not the one its record names: {record}"
            );
            allowed.push(overran_by(&record, self.call).expect("an overrun"));
        }
        allowed
    }

    /// Assert the last overrun was recorded as the stop, and that nothing asks the store again
    /// over twice the retry schedule's ceiling while the graph stays as it is.
    fn stays_stopped(&self) {
        let last = overruns(&self.world, &self.run, self.call)
            .pop()
            .expect("overrun records");
        assert_eq!(last["class"], "refused", "{last}");
        assert_eq!(last["kind"], "deadline-overrun", "{last}");
        let attempts = projection_records(&self.world, &self.run).len();
        self.world
            .clock()
            .pass_through(Duration::from_secs(2 * scaled_secs_by(TIME_SCALE, 60) + 5));
        assert!(
            self.holding.arrived_now().is_none(),
            "{} was asked again with the graph unchanged:\n{}",
            self.call,
            log(&self.world, &self.run)
        );
        assert_eq!(
            projection_records(&self.world, &self.run).len(),
            attempts,
            "a projection was attempted again with the graph unchanged"
        );
    }
}

/// Wait until the run's one held node is dispatched and the board says it is running: the graph
/// a journey's own change is the only one to move from here.
fn the_held_node_is_on_the_board(world: &World, run: &str, project: &str) {
    world.until("the held node to be dispatched", |world| {
        !world.events_of(run, "node-dispatched").is_empty()
    });
    world.until_store("the held node to reach the board running", |world| {
        world.store_tasks(project).iter().any(|task| {
            task["item"]["metadata"]["onepipeline.id"] == "work"
                && task["item"]["status"]["category"] == "in-progress"
        })
    });
}

/// A world through the scripted source, on a journey's clock carrying backstops, whose plan holds
/// one node — `work`, held open — so the run is live for as long as the journey needs.
fn a_held_run(name: &str, run: &str) -> (World, String) {
    let world = World::new(name).on_journey_clock_with_backstops();
    world.script("work.wait", "hold");
    let project = world.plan(run, &plan_of(run, vec![agent("work", &[])]));
    let world = world
        .through_scripted_source()
        .with_env(RENDEZVOUS_SECONDS_ENV, "600");
    (world, project)
}

/// [`a_held_run`], launched, with its held node on the board.
fn a_launched_held_run(name: &str, run: &str) -> (World, String) {
    let (world, project) = a_held_run(name, run);
    world.run(&["start", &project, "--detach"]).exited(0);
    the_held_node_is_on_the_board(&world, run, &project);
    (world, project)
}

/// Add one node behind the held one, whose item a members-only copy creates.
fn add(world: &World, run: &str, node: &str) {
    world
        .run_with_stdin(
            &["reply", run],
            &json!({"version": 2, "commands": [{"op": "add", "node": agent(node, &["work"])}]})
                .to_string(),
        )
        .exited(0);
}

/// Send the held node a note, which its item's next targeted update carries — without waiting
/// for the reply, which waits on what the note's projection is held at.
fn note(world: &World, run: &str, text: &str) {
    use std::io::Write as _;
    let mut child = world
        .cmd(&["reply", run])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .expect("the reply starts");
    let envelope = json!({
        "version": 2,
        "commands": [{"op": "note", "id": "work", "addressee": "worker", "text": text,
                      "deliver": "next"}]
    });
    child
        .stdin
        .take()
        .expect("stdin is piped")
        .write_all(envelope.to_string().as_bytes())
        .expect("the envelope is written");
    std::thread::spawn(move || {
        let _ = child.wait();
    });
}

/// `project-copy`: the copy creating an added node's item, held at the destination lookup it
/// makes before anything is written — so no intent to create stands behind a cancelled copy.
fn a_copy(name: &str) -> Overrunning {
    let run = "overruncopy";
    let (world, project) = a_launched_held_run(name, run);
    let holding = world.store_holds("query_tasks");
    let seen = world.clock().waits_for("deadline:store-call").len();
    add(&world, run, "added");
    Overrunning {
        world,
        run: run.to_owned(),
        project,
        call: "project-copy",
        base: one_item(),
        holding,
        wait: "deadline:store-call",
        seen,
        _kept: Vec::new(),
    }
}

/// `task-update`: the targeted update a note on the held node's item sends.
fn an_update(name: &str) -> Overrunning {
    let run = "overrunupdate";
    let (world, project) = a_launched_held_run(name, run);
    let holding = world.store_holds("update_task");
    let seen = world.clock().waits_for("deadline:store-call").len();
    note(&world, run, "held past every deadline");
    Overrunning {
        world,
        run: run.to_owned(),
        project,
        call: "task-update",
        base: one_item(),
        holding,
        wait: "deadline:store-call",
        seen,
        _kept: Vec::new(),
    }
}

/// `project-metadata-set`: the run's claim on its project, which an adopting driver writes as
/// its own once the item writes before it have landed.
fn a_claim(name: &str) -> Overrunning {
    let run = "overrunclaim";
    let (world, project) = a_launched_held_run(name, run);
    end_driver(&world, run);
    let holding = world.store_holds("set_project_metadata");
    let seen = world.clock().waits_for("deadline:store-call").len();
    world.run(&["adopt", run, "--detach"]).exited(0);
    Overrunning {
        world,
        run: run.to_owned(),
        project,
        call: "project-metadata-set",
        base: floor(),
        holding,
        wait: "deadline:store-call",
        seen,
        _kept: Vec::new(),
    }
}

/// `task-show`: the read of an item the landed baseline does not hold, by its own id — which an
/// adopting driver makes of every item when the run's directory holds no baseline, as the
/// directory of a run launched by a build from before the baseline does
/// (`docs/contract-divergences.md` entry 93: a driver of a later build adopting the run).
fn a_member_read(name: &str) -> Overrunning {
    let run = "overrunshow";
    let (world, project) = a_launched_held_run(name, run);
    end_driver(&world, run);
    // llmlint: ignore[tests_mirror_real_usage] no command of this build leaves a run's directory
    // without its landed baseline; the directory a build from before the baseline launched is
    // in exactly that state, and adopting it with this build is the real path to `task-show`.
    // Removing the file is how this journey reaches that directory without an older binary.
    std::fs::remove_file(world.run_file(run, onepipeline::cli::WRITEBACK_LANDED_FILE))
        .expect("the landed baseline is taken away");
    let holding = world.store_holds("get_task");
    let seen = world.clock().waits_for("deadline:store-call").len();
    world.run(&["adopt", run, "--detach"]).exited(0);
    Overrunning {
        world,
        run: run.to_owned(),
        project,
        call: "task-show",
        base: floor(),
        holding,
        wait: "deadline:store-call",
        seen,
        _kept: Vec::new(),
    }
}

/// `project-show`: the read of the home a routed live add makes when the source it routes to
/// holds no member project yet, after the copy that said so.
fn a_home_read(name: &str) -> Overrunning {
    use crate::multi_source::{a_routed_world, filed, on, read_plan_tasks, HOME, ROUTED};
    let run = "overrunhome";
    let world = a_routed_world(name)
        .on_journey_clock_with_backstops()
        .through_scripted_source()
        .with_env(RENDEZVOUS_SECONDS_ENV, "600");
    let kept: Vec<Box<dyn std::any::Any>> = vec![
        Box::new(world.repository("local-direct", &[])),
        Box::new(world.extra_repository("engine")),
    ];
    world.script("core.work", "core wrote this\n");
    world.script("core.wait", "hold");
    let project = filed(&world, run, &plan_of(run, vec![on(HOME, "core", &[])]));
    world.run(&["start", &project, "--detach"]).exited(0);
    world.until_store("the core dispatch to reach the board", |world| {
        read_plan_tasks(world, &project)
            .is_ok_and(|tasks| !tasks["core"]["item"]["metadata"]["onepipeline.dispatch"].is_null())
    });
    let holding = world.store_holds("get_project");
    let seen = world.clock().waits_for("deadline:store-call").len();
    let mut extra = on(ROUTED, "extra", &[]);
    extra["parked"] = json!(true);
    world
        .run_with_stdin(
            &["reply", run],
            &json!({"version": 3, "commands": [{"op": "add", "node": extra}]}).to_string(),
        )
        .exited(0);
    Overrunning {
        world,
        run: run.to_owned(),
        project,
        call: "project-show",
        base: floor(),
        holding,
        wait: "deadline:store-call",
        seen,
        _kept: kept,
    }
}

/// `store-open`: building the attempt's store, held at each connection's handshake after the
/// launch's own plan read — through the opening's own timeout rather than a store call's.
fn an_opening(name: &str) -> Overrunning {
    let run = "overrunopen";
    let (world, project) = a_held_run(name, run);
    let holding = world.rendezvous(&format!("{SCRIPTED_KEY}.initialize"));
    let mut start = world
        .cmd(&["start", &project, "--detach"])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .expect("the launch starts");
    holding.arrived().release();
    let launched = start.wait().expect("the launch ends");
    assert!(launched.success(), "the launch exited {launched}");
    Overrunning {
        world,
        run: run.to_owned(),
        project,
        call: "store-open",
        base: floor(),
        holding,
        wait: "deadline:store-open",
        seen: 0,
        _kept: Vec::new(),
    }
}

/// One store call that overruns on every attempt: its deadline doubles from its own, it stops
/// after the fourth overrun with a `deadline-overrun` refusal, and it is not asked again while
/// the graph is unchanged.
fn always_overrunning(mut held: Overrunning) {
    let allowed = held.overrun(4);
    assert_eq!(
        allowed,
        DOUBLING.map(|times| times * held.base).to_vec(),
        "{}'s deadlines did not double from its own:\n{}",
        held.call,
        log(&held.world, &held.run)
    );
    let records = overruns(&held.world, &held.run, held.call);
    assert_eq!(records.len(), 4, "{records:#?}");
    for earlier in &records[..3] {
        assert_ne!(
            earlier["class"], "refused",
            "an overrun before the fourth was recorded as the stop: {earlier}"
        );
    }
    held.stays_stopped();
    held.world.until("the stop to reach the planner", |world| {
        !stop_surfaces(world, &held.run).is_empty()
    });
    let surfaces = stop_surfaces(&held.world, &held.run);
    assert_eq!(surfaces.len(), 1, "{surfaces:#?}");
    assert!(surfaces[0].contains(held.call), "{}", surfaces[0]);
}

// llmlint: ignore-block[expensive_tests_stay_behind_their_own_edge] each journey drives
// `writeback`, `engine` and `taskgraph` together through the compiled binary and the real store
// it links, so the narrowest edge it can honestly sit behind is the crate itself, which is this
// target's; a narrower project would declare the same dependency and skip nothing. The same
// grounds as the block over `mod writeback_overrun` in `tests/e2e/main.rs`.
#[test]
fn a_copy_that_always_overruns_stops_after_its_fourth_deadline() {
    always_overrunning(a_copy("overrun-every-copy"));
}

#[test]
fn an_update_that_always_overruns_stops_after_its_fourth_deadline() {
    always_overrunning(an_update("overrun-every-update"));
}

#[test]
fn a_claim_write_that_always_overruns_stops_after_its_fourth_deadline() {
    always_overrunning(a_claim("overrun-every-claim"));
}

#[test]
fn a_member_read_that_always_overruns_stops_after_its_fourth_deadline() {
    always_overrunning(a_member_read("overrun-every-member-read"));
}

#[test]
fn a_home_read_that_always_overruns_stops_after_its_fourth_deadline() {
    always_overrunning(a_home_read("overrun-every-home-read"));
}

#[test]
fn a_store_that_never_opens_in_time_stops_after_its_fourth_deadline() {
    always_overrunning(an_opening("overrun-every-opening"));
}

/// The journey #1992 asks for, at the debug time scale: a copy that always outlasts any deadline
/// is attempted exactly four times, each allowed twice the one before from the one-item deadline;
/// the fourth is recorded as a `deadline-overrun` refusal and raised once with the planner,
/// naming the copy, the time spent and how to give it more room; nothing asks again while the
/// graph is unchanged; and a later change to the graph brings exactly one more attempt, at the
/// eightfold deadline, refused at once and raised no further. The driver's standard error names
/// every overrun's count and the deadline the next attempt gets.
#[test]
fn a_copy_that_never_lands_is_stopped_raised_once_and_tried_once_more_when_the_graph_changes() {
    let mut held = a_copy("overrun-copy-stops");
    let base = held.base;
    let allowed = held.overrun(4);
    assert_eq!(allowed, DOUBLING.map(|times| times * base).to_vec());
    held.stays_stopped();
    let copies = |world: &World, run: &str| {
        projection_records(world, run)
            .into_iter()
            .filter(|record| record["calls"]["project-copy"].as_u64().is_some())
            .count()
    };
    assert_eq!(
        copies(&held.world, &held.run),
        4,
        "the copy was not attempted exactly four times"
    );
    let (world, run, project) = (&held.world, held.run.as_str(), held.project.as_str());

    // One line per overrun, each naming its count and the deadline the next attempt gets; the
    // stopping one says it is not retried until the graph changes.
    let said = log(world, run);
    for (count, next) in [(1, 2 * base), (2, 4 * base), (3, 8 * base)] {
        let times = if count == 1 { "time" } else { "times" };
        assert!(
            said.lines().any(|line| line.contains(&format!(
                "project-copy overran its deadline {count} consecutive {times} since"
            )) && line
                .ends_with(&format!("the next attempt gives it {next} seconds"))),
            "no line for overrun {count}:\n{said}"
        );
    }
    let elapsed: u64 = DOUBLING.iter().map(|times| times * base).sum();
    assert!(
        said.lines().any(|line| line.contains(&format!(
            "write-back for '{project}': project-copy overran its deadline 4 consecutive times \
             since"
        )) && line.contains(&format!("{elapsed} seconds in all"))
            && line.contains("it is not retried until the run's graph changes")
            && line.ends_with(&format!("and then gets {} seconds", 8 * base))),
        "no stopping line naming the eightfold next deadline:\n{said}"
    );

    // The fourth attempt's record line, and the one surface the planner holds for it.
    let last = overruns(world, run, "project-copy")
        .pop()
        .expect("the stopping record");
    assert_eq!(
        (last["class"].as_str(), last["kind"].as_str()),
        (Some("refused"), Some("deadline-overrun")),
        "{last}"
    );
    world.until("the stop to reach the planner", |world| {
        !stop_surfaces(world, run).is_empty()
    });
    let surfaces = stop_surfaces(world, run);
    assert_eq!(surfaces.len(), 1, "{surfaces:#?}");
    let surface = &surfaces[0];
    for named in [
        "project-copy",
        &format!("{elapsed} seconds in all"),
        "--writeback-item-budget",
    ] {
        assert!(
            surface.contains(named),
            "the surface does not name {named}: {surface}"
        );
    }

    // A change to the run's graph brings one more attempt, at the eightfold deadline, which is
    // refused again at once and raised no further.
    let before = projection_records(world, run).len();
    note(world, run, "the graph moved on");
    let again = held.overrun(1);
    assert_eq!(again, vec![8 * base], "{}", log(&held.world, &held.run));
    let (world, run) = (&held.world, held.run.as_str());
    let last = overruns(world, run, "project-copy")
        .pop()
        .expect("the attempt after the change");
    assert_eq!(
        (last["class"].as_str(), last["kind"].as_str()),
        (Some("refused"), Some("deadline-overrun")),
        "{last}"
    );
    held.stays_stopped();
    assert_eq!(copies(&held.world, &held.run), 5);
    let attempts: Vec<Value> = projection_records(&held.world, &held.run)
        .into_iter()
        .skip(before)
        .filter(|record| record["calls"]["project-copy"].as_u64().is_some())
        .collect();
    assert_eq!(attempts.len(), 1, "{attempts:#?}");
    assert_eq!(
        stop_surfaces(&held.world, &held.run).len(),
        1,
        "a refusal after the stop was raised again"
    );
}

/// Hold the copy's next attempt past `held_for` seconds and let it go, inside its deadline:
/// answers the seconds that attempt was allowed.
fn land_inside(held: &mut Overrunning, held_for: u64) -> u64 {
    let clock = held.world.clock();
    let arrival = held.holding.arrived();
    let seen = held.seen;
    held.world.until("the copy to schedule its deadline", |_| {
        clock.waits_for(held.wait).len() > seen
    });
    let waits = clock.waits_for(held.wait);
    held.seen = waits.len();
    let deadline = waits.last().expect("a deadline").clone();
    assert!(
        held_for * 1_000 < deadline.ms,
        "the hold outlasts the deadline"
    );
    clock.advance(Duration::from_secs(held_for));
    clock.settle();
    held.world.store_stops_holding("query_tasks");
    arrival.release();
    deadline.ms / 1_000
}

/// The item `node` of the run's project, as the real store holds it, once it is there.
fn on_the_board(world: &World, project: &str, node: &str) -> bool {
    world
        .store_tasks(project)
        .iter()
        .any(|task| task["item"]["metadata"]["onepipeline.id"] == node)
}

/// A copy that needs more than its one-item deadline but less than twice it lands on its second
/// attempt in the same driver, with no `deadline-overrun` record — and an overrun after that
/// success starts a new streak, at the one-item deadline again.
#[test]
fn a_copy_slower_than_its_deadline_lands_on_the_doubled_one_and_its_streak_ends() {
    let mut held = a_copy("overrun-copy-lands-second");
    let base = held.base;
    let driver = held.world.run_json(&held.run, "launch.json")["pid"].clone();
    assert_eq!(held.overrun(1), vec![base]);
    let allowed = land_inside(&mut held, base * 3 / 2);
    assert_eq!(allowed, 2 * base);
    let (world, run, project) = (&held.world, held.run.clone(), held.project.clone());
    world.until_store("the added item to land", |world| {
        on_the_board(world, &project, "added")
    });
    assert_eq!(
        world.run_json(&run, "launch.json")["pid"],
        driver,
        "relaunched"
    );
    assert!(
        projection_records(world, &run)
            .iter()
            .all(|record| record["kind"] != "deadline-overrun"),
        "{:#?}",
        projection_records(world, &run)
    );
    assert!(
        log(world, &run).contains("write-back recovered for"),
        "{}",
        log(world, &run)
    );

    // A further overrun of the copy, after it landed, is the first of a new streak.
    held.holding = held.world.store_holds("query_tasks");
    held.seen = held.world.clock().waits_for(held.wait).len();
    add(&held.world, &held.run, "added2");
    assert_eq!(held.overrun(1), vec![base]);
    let said = log(&held.world, &held.run);
    assert_eq!(
        said.matches("project-copy overran its deadline 1 consecutive time since")
            .count(),
        2,
        "{said}"
    );
}

/// A copy that needs more than four times its one-item deadline but less than eight times it is
/// allowed one, two, four and eight times that deadline, and lands on the fourth attempt in the
/// same driver: no `deadline-overrun` record and no stop raised with the planner.
#[test]
fn a_copy_needing_seven_times_its_deadline_lands_on_the_fourth_attempt() {
    let mut held = a_copy("overrun-copy-lands-fourth");
    let base = held.base;
    let driver = held.world.run_json(&held.run, "launch.json")["pid"].clone();
    let mut allowed = held.overrun(3);
    allowed.push(land_inside(&mut held, base * 7));
    assert_eq!(allowed, DOUBLING.map(|times| times * base).to_vec());
    let (world, run, project) = (&held.world, held.run.as_str(), held.project.as_str());
    world.until_store("the added item to land", |world| {
        on_the_board(world, project, "added")
    });
    assert_eq!(
        world.run_json(run, "launch.json")["pid"],
        driver,
        "relaunched"
    );
    assert!(
        projection_records(world, run)
            .iter()
            .all(|record| record["kind"] != "deadline-overrun"),
        "{:#?}",
        projection_records(world, run)
    );
    assert!(stop_surfaces(world, run).is_empty());
    assert!(
        log(world, run).contains("write-back recovered for"),
        "{}",
        log(world, run)
    );
}

/// A copy that was stopped, and then lands at the eightfold deadline once the graph changes, has
/// ended its streak: a later overrun of it starts again at the one-item deadline, and a second
/// stop is raised with the planner afresh, since what the first one stopped has landed.
#[test]
fn a_stopped_copy_that_then_lands_starts_afresh_and_is_raised_again_when_it_stops_again() {
    let mut held = a_copy("overrun-copy-rearms");
    let base = held.base;
    assert_eq!(held.overrun(4), DOUBLING.map(|times| times * base).to_vec());
    held.stays_stopped();
    let run = held.run.clone();
    held.world
        .until("the first stop to reach the planner", |world| {
            stop_surfaces(world, &run).len() == 1
        });

    // A change to the graph brings the copy again, at the eightfold deadline, and it lands.
    note(&held.world, &held.run, "the graph moved on");
    assert_eq!(land_inside(&mut held, base * 7), 8 * base);
    let project = held.project.clone();
    held.world.until_store("the added item to land", |world| {
        on_the_board(world, &project, "added")
    });

    // A further copy that overruns is the first of a new streak, and its stop is raised again.
    held.holding = held.world.store_holds("query_tasks");
    held.seen = held.world.clock().waits_for(held.wait).len();
    add(&held.world, &held.run, "added2");
    assert_eq!(held.overrun(4), DOUBLING.map(|times| times * base).to_vec());
    held.stays_stopped();
    held.world
        .until("the second stop to reach the planner", |world| {
            stop_surfaces(world, &run).len() == 2
        });
    let said = log(&held.world, &held.run);
    assert_eq!(
        said.matches("project-copy overran its deadline 1 consecutive time since")
            .count(),
        2,
        "{said}"
    );
}

/// A call that overruns, then fails for another reason inside its deadline, then overruns again
/// starts that last overrun at its own deadline, as the first of a new streak.
#[test]
fn an_answer_inside_the_deadline_ends_an_overrun_streak() {
    let mut held = an_update("overrun-update-resets");
    let base = held.base;
    assert_eq!(held.overrun(1), vec![base]);
    // The next attempt's update is let go at once and then refused as unavailable — a failure
    // the retry schedule asks again, answered well inside the doubled deadline — and the one
    // after it is held again. The source meets the hold before it reads a refusal.
    held.world.store_refuses_once(
        "update_task",
        &json!({"kind": "unavailable", "message": "the store is down for a moment"}),
    );
    let answered = held.holding.arrived();
    let clock = held.world.clock();
    let seen = held.seen;
    held.world
        .until("the update to schedule its deadline", |_| {
            clock.waits_for(held.wait).len() > seen
        });
    let waits = clock.waits_for(held.wait);
    held.seen = waits.len();
    assert_eq!(
        waits.last().expect("a deadline").ms / 1_000,
        2 * base,
        "the attempt after one overrun was not given twice the deadline"
    );
    answered.release();
    let run = held.run.clone();
    held.world
        .until("the unavailable update to be recorded", |world| {
            projection_records(world, &run)
                .iter()
                .any(|record| record["kind"] == "unavailable")
        });
    assert_eq!(held.overrun(1), vec![base]);
    let said = log(&held.world, &held.run);
    assert_eq!(
        said.matches("task-update overran its deadline 1 consecutive time since")
            .count(),
        2,
        "{said}"
    );
    assert!(
        !said.contains("task-update overran its deadline 2 consecutive"),
        "{said}"
    );
}

/// A streak of nine failures that are not overruns states its length at counts 1, 2, 4 and 8 on
/// the driver's standard error, and the attempt that lands after it names nine failed attempts.
#[test]
fn a_long_failing_streak_is_stated_as_it_grows_and_when_it_ends() {
    let run = "overrunstreak";
    let (world, project) = a_launched_held_run("overrun-streak-lines", run);
    world.store_refuses(
        "update_task",
        &json!({"kind": "unavailable", "message": "the store is down"}),
    );
    note(&world, run, "carried through nine failures");
    let failed = |world: &World| {
        projection_records(world, run)
            .iter()
            .filter(|record| record["kind"] == "unavailable")
            .count()
    };
    // The schedule's first four waits pass on their own inside a few seconds; from the fifth
    // failure on, each is the ceiling, which the journey's clock is moved through — and the
    // ninth's is long enough to stop refusing inside it.
    let clock = world.clock();
    for count in 1..=9 {
        world.until(&format!("failure {count}"), |world| failed(world) >= count);
        if count == 9 {
            world.store_stops_refusing("update_task");
        }
        if count >= 5 {
            clock.pass(&["wait:write-back-retry"]);
        }
    }
    world.until("the streak to end", |world| {
        log(world, run).contains("write-back recovered for")
    });
    assert_eq!(failed(&world), 9, "{:#?}", projection_records(&world, run));
    let said = log(&world, run);
    for count in [1, 2, 4, 8] {
        let attempts = if count == 1 {
            "attempt has failed"
        } else {
            "attempts have failed"
        };
        assert!(
            said.contains(&format!(
                "write-back for '{project}': {count} consecutive {attempts} since"
            )),
            "no line for failure {count}:\n{said}"
        );
    }
    for count in [3, 5, 6, 7, 9] {
        assert!(
            !said.contains(&format!("{count} consecutive attempts have failed")),
            "a line for failure {count}:\n{said}"
        );
    }
    assert!(
        said.contains(&format!(
            "write-back recovered for '{project}' after 9 failed attempts since"
        )),
        "{said}"
    );
}
// llmlint: ignore-end[expensive_tests_stay_behind_their_own_edge]
