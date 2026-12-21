//! The settlement write-back against a `linear` destination, driven end to end: the compiled
//! binary reads its plan out of a Linear project and writes every settlement back to it through
//! the Linear plugin the engine links, configured with the per-kind `status_mapping` an
//! ai-orchestrator launch's `onetaskgraph.yaml` carries. Linear itself is
//! `tests/e2e/linear_loopback.rs`, a GraphQL endpoint on `127.0.0.1` that logs every request
//! it is sent, which is what each attempt's cost is read off.
//!
//! The plan holds two nodes at concurrency one: `anchor`, whose dispatch is held for the whole
//! journey so the run stays live, and `work`, which never dispatches and is settled from
//! evidence over and over — `done`, then `failed`, then `done` again — each settlement to a status
//! and a settlement record the one before it did not carry, and each projected in an attempt of
//! its own.

// llmlint: ignore-file[e2e_not_mocked] `World` substitutes `oneagentgraph` at its subprocess
// boundary and nothing inside the crate under test, which is driven as a real compiled binary.
// Linear is the loopback endpoint beside this file — real HTTP on a real socket, reached by the
// real Linear plugin — because an offline check may not reach the hosted API. `harness.rs`
// carries the same suppression and the full rationale.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::harness::{World, STORE_SOURCE};
use crate::linear_loopback::{described, metadata_of, Fault, Linear, Operation, PATIENCE, PROJECT};

/// What the write-back's worker says on a journey's clock when it is idle, with nothing left to
/// attempt.
const IDLE: [&str; 1] = ["wait:write-back-idle"];

/// What it says idle, or waiting out a retry.
const RETRYING: [&str; 3] = [
    "wait:write-back-idle",
    "wait:write-back-retry",
    "wait:store-asked",
];

/// The source the launch directory's `onetaskgraph.yaml` names the loopback Linear as.
pub(super) const SOURCE: &str = "tracker";

/// The variable that source reads its key from.
pub(super) const KEY_ENV: &str = "ONEPIPELINE_LOOPBACK_LINEAR_KEY";

/// The per-kind mapping, exactly as an ai-orchestrator launch's tracked `onetaskgraph.yaml`
/// states it, indented as it sits under the source's `config`.
const MAPPING: &str = "      status_mapping:
        backlog:     { task: Proposed,        project: Proposal }
        draft:       { task: Backlog,         project: Idea }
        todo:        { task: Todo,            project: Planned }
        queued:      { task: Queued,          project: Accepted }
        in-progress: In Progress
        unknown:     { task: Needs Attention, project: Blocked }
        done:        { task: Done,            project: Completed }
        cancelled:   Canceled
";

/// The team's workflow states, by Linear's `WorkflowState.type`. `Needs Attention` is not among
/// them: a journey adds it once the run is under way, as a person would in Linear's settings.
pub(super) const STATES: &[(&str, &str)] = &[
    ("Proposed", "backlog"),
    ("Backlog", "backlog"),
    ("Todo", "unstarted"),
    ("Queued", "unstarted"),
    ("In Progress", "started"),
    ("Done", "completed"),
    ("Canceled", "canceled"),
];

/// The workspace's project statuses: a vocabulary of their own, sharing two names with the
/// team's states and no more.
pub(super) const STATUSES: &[(&str, &str)] = &[
    ("Proposal", "backlog"),
    ("Idea", "backlog"),
    ("Planned", "planned"),
    ("Accepted", "planned"),
    ("In Progress", "started"),
    ("Blocked", "started"),
    ("Completed", "completed"),
    ("Canceled", "canceled"),
];

/// The settlement record's key on a destination item.
pub(super) const SETTLEMENT: &str = "onepipeline.settlement";

/// One run against the loopback Linear: the world, the endpoint, the issue each node lives in,
/// and the directory the launch ran from, whose `onetaskgraph.yaml` every write-back reads.
struct Scenario {
    world: World,
    linear: Linear,
    run: String,
    anchor: String,
    work: String,
    launch: PathBuf,
    /// Whether its processes run on a journey's clock, which is where the worker says it is at
    /// rest; off one, rest is a quiet stretch.
    clocked: bool,
}

fn task_text(id: &str) -> String {
    format!("## What\nDo {id}.\n\n## Why\nSo the run can settle.\n\n## Acceptance criteria\n- {id} is done.")
}

/// The store configuration a launch directory holds: one `linear` source over the loopback.
pub(super) fn configuration(linear: &Linear) -> String {
    format!(
        "sources:\n  {SOURCE}:\n    plugin: linear\n    config:\n      api_key_env: {KEY_ENV}\n      \
         team: {}\n      endpoint: {}\n{MAPPING}",
        crate::linear_loopback::TEAM,
        linear.endpoint()
    )
}

/// Launch a run of the two-node plan held in the loopback's project, from a directory whose
/// `onetaskgraph.yaml` is the only store configuration any command of it reads, and wait for
/// its first projection to come to rest: `anchor` in progress and `work` queued, each carrying
/// the run's own metadata.
fn launched_with_states(name: &str, extra: &[&str], states: &[(&str, &str)]) -> Scenario {
    launched_configured(name, extra, states, false)
}

fn launched_configured(
    name: &str,
    extra: &[&str],
    states: &[(&str, &str)],
    boundary: bool,
) -> Scenario {
    // On a journey's clock: the worker says there when it comes to rest. Its backstops stay on
    // the host's clock, so moving the clock through a retry cannot expire a call in flight.
    launched_on(
        name,
        World::new(name).on_journey_clock(),
        extra,
        states,
        boundary,
    )
}

/// [`launched_configured`] on the host's clock alone, resting on a quiet stretch: for the journey
/// that swaps the configuration for a FIFO, which runs as it did before any journey had a clock.
/// On a journey's clock a recovery read met a store-open bound on macOS that it never meets
/// off one (runs 45367881636 and 45396723607); it proves a backstop on the host's clock and
/// moves no clock, so it keeps the host's.
#[cfg(unix)]
fn launched_on_the_hosts_clock(
    name: &str,
    extra: &[&str],
    states: &[(&str, &str)],
    boundary: bool,
) -> Scenario {
    launched_on(name, World::new(name), extra, states, boundary)
}

/// [`launched_configured`], with the worker's backstops on the journey's clock too: for a
/// journey proving a store call's deadline, which it moves the clock past.
fn launched_carrying_backstops(
    name: &str,
    extra: &[&str],
    states: &[(&str, &str)],
    boundary: bool,
) -> Scenario {
    launched_on(
        name,
        World::new(name).on_journey_clock_with_backstops(),
        extra,
        states,
        boundary,
    )
}

fn launched_on(
    name: &str,
    world: World,
    extra: &[&str],
    states: &[(&str, &str)],
    boundary: bool,
) -> Scenario {
    let world = world.with_env(KEY_ENV, "a-loopback-key");
    world.script("anchor.wait", "hold");
    let linear = Linear::serve(
        states,
        STATUSES,
        name,
        &described(
            "",
            &json!({
                "onepipeline.schema_version": onepipeline::plan::PLAN_SCHEMA_VERSION,
                "onepipeline.concurrency": 1,
                "onepipeline.goal": {"text": format!("Deliver {name}")},
            }),
        ),
        "Planned",
    );
    let issue = |id: &str| {
        linear.file(
            &format!("chore: {id}"),
            &described(
                &task_text(id),
                &json!({"onepipeline.id": id, "onepipeline.persona": "engineer"}),
            ),
            "Todo",
        )
    };
    let anchor = issue("anchor");
    let work = issue("work");
    let launch = world.root.join("launch-directory");
    std::fs::create_dir_all(&launch).expect("a launch directory");
    let mut config = configuration(&linear);
    if boundary {
        std::fs::create_dir_all(world.store()).expect("the boundary source's root");
        let quote =
            |path: &Path| serde_json::to_string(&path.to_string_lossy()).expect("a quoted path");
        config.push_str(&format!(
            "  boundary:\n    plugin: subprocess\n    config:\n      command: {}\n      deadline_ms: 120000\n      settings:\n        root: {}\n        script: {}\n        key: {}\n",
            quote(&crate::harness::double("scripted-source")), quote(&world.store()),
            quote(&world.fakes), crate::harness::SCRIPTED_KEY,
        ));
    }
    std::fs::write(launch.join("onetaskgraph.yaml"), config)
        .expect("the launch directory's store configuration");

    let project = format!("{SOURCE}:{PROJECT}");
    let mut args = vec!["start", project.as_str(), "--detach"];
    args.extend_from_slice(extra);
    let start = from_the_launch_directory(&world, &launch, &args);
    world.run_on(start, "start --detach").exited(0);
    // A run is named for its plan, and this plan's name is its project's.
    let run = name.to_owned();
    let clocked = world
        .environment
        .iter()
        .any(|(key, _)| key == crate::harness::CLOCK_ENV);
    let scenario = Scenario {
        world,
        linear,
        run,
        anchor,
        work,
        launch,
        clocked,
    };
    scenario.until(
        "the claim and the running node to reach Linear",
        |scenario| {
            scenario.linear.state_of(&scenario.anchor) == "In Progress"
                && scenario.linear.state_of(&scenario.work) == "Queued"
        },
    );
    scenario.at_rest("the launch's projections");
    assert_eq!(
        scenario
            .linear
            .log()
            .iter()
            .filter(|request| request.operation.resolves())
            .count(),
        1,
        "the first worker attempt must resolve exactly once"
    );
    scenario
}

/// A command whose store is configured by the launch directory's `onetaskgraph.yaml` alone:
/// every setting this world's commands carry for their own plans source is taken away.
pub(super) fn from_the_launch_directory(
    world: &World,
    dir: &Path,
    args: &[&str],
) -> onepipeline_testfakes::profile::process::Command {
    let mut command = world.cmd(args);
    // This journey's file is the only source configuration: inherited host settings
    // must not introduce another source, endpoint or credential into the measurement.
    for (key, _) in std::env::vars_os() {
        if key.to_string_lossy().starts_with("ONETASKGRAPH_") {
            command.env_remove(key);
        }
    }
    command
        .current_dir(dir)
        .env_remove("ONETASKGRAPH_DEFAULT_SOURCES")
        .env_remove(format!(
            "ONETASKGRAPH_SOURCES__{}__PLUGIN",
            STORE_SOURCE.to_uppercase()
        ))
        .env_remove(crate::harness::store_root_env());
    command
}

/// What one attempt sent Linear, and how it ended.
struct Spent {
    requests: Vec<crate::linear_loopback::Request>,
    records: Vec<Value>,
}

impl Spent {
    fn of(&self, operation: Operation) -> usize {
        self.requests
            .iter()
            .filter(|request| request.operation == operation)
            .count()
    }

    fn resolutions(&self) -> usize {
        self.requests
            .iter()
            .filter(|request| request.operation.resolves())
            .count()
    }

    /// The `issueUpdate` this stretch sent `issue`, which there has to be exactly one of.
    fn update_of(&self, issue: &str) -> &Value {
        let updates: Vec<&Value> = self
            .requests
            .iter()
            .filter(|request| {
                request.operation == Operation::IssueUpdate && request.variables["id"] == issue
            })
            .map(|request| &request.variables["input"])
            .collect();
        match updates.as_slice() {
            [one] => one,
            other => panic!("expected one issueUpdate of {issue}, found {other:?}"),
        }
    }
}

impl Scenario {
    fn until(&self, what: &str, mut ready: impl FnMut(&Self) -> bool) {
        let deadline = Instant::now() + PATIENCE;
        while !ready(self) {
            assert!(
                Instant::now() < deadline,
                "{what} did not happen; Linear was sent {:?}\nthe runs root held:\n{}",
                self.linear
                    .log()
                    .iter()
                    .map(|request| request.operation)
                    .collect::<Vec<_>>(),
                self.world.dump()
            );
            onepipeline_testfakes::profile::thread::sleep(Duration::from_millis(50));
        }
    }

    fn records(&self) -> Vec<Value> {
        std::fs::read_to_string(
            self.world
                .run_file(&self.run, onepipeline::cli::WRITEBACK_PROJECTIONS_FILE),
        )
        .map(|text| {
            text.lines()
                .map(|line| serde_json::from_str(line).expect("a record line is JSON"))
                .collect()
        })
        .unwrap_or_default()
    }

    /// How many times the write-back's worker has said one of `rest` on the journey's clock.
    fn rests(&self, rest: &[&str]) -> usize {
        if !self.clocked {
            return 0;
        }
        self.world
            .clock()
            .waits()
            .iter()
            .filter(|wait| rest.contains(&wait.wait.as_str()))
            .count()
    }

    /// Wait until the write-back has said one of `rest` more than `rested` times, the last of
    /// them after its last store call: every attempt schedules each call's deadline on the
    /// journey's clock before making it, so a rest said after the last of them is one no
    /// attempt is under way behind. A retry the worker waits out where `rest` does not count it
    /// is moved through on the journey's clock, as the schedule would in time.
    fn at_rest_since(&self, rested: usize, what: &str, rest: &[&str]) {
        if !self.clocked {
            self.quiet(what);
            return;
        }
        let clock = self.world.clock();
        self.until(
            &format!("the write-back to come to rest after {what}"),
            |scenario| {
                let waits = clock.waits();
                let said =
                    |wait: &crate::harness::ScheduledWait| rest.contains(&wait.wait.as_str());
                let last_rest = waits.iter().rposition(said);
                let last_call = waits.iter().rposition(|wait| {
                    wait.wait.starts_with("deadline:") && !wait.wait.contains("close-out")
                });
                if scenario.rests(rest) > rested && last_rest > last_call {
                    return true;
                }
                if let Some(retry) = clock.standing(&["wait:write-back-retry"]) {
                    clock.advance_to(retry.due_ms());
                }
                false
            },
        );
    }

    /// Wait until neither Linear nor the run's record has moved for a second and a half: rest
    /// for a scenario on the host's clock, where the worker says nothing of it.
    fn quiet(&self, what: &str) {
        let deadline = Instant::now() + PATIENCE;
        loop {
            let sent = self.linear.log().len();
            let recorded = self.records().len();
            onepipeline_testfakes::profile::thread::sleep(Duration::from_millis(1_500));
            if self.linear.log().len() == sent && self.records().len() == recorded {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "the write-back did not go quiet after {what}; the runs root held:\n{}",
                self.world.dump()
            );
        }
    }

    /// Wait until the write-back is at rest: idle, with nothing left to attempt.
    fn at_rest(&self, what: &str) {
        self.at_rest_since(0, what, &IDLE);
    }

    /// Send the run one reply, and answer what Linear was sent and the run recorded from then
    /// until the write-back came to rest again, once `landed` holds.
    fn replied(&self, what: &str, command: &Value, landed: impl FnMut(&Self) -> bool) -> Spent {
        self.replied_until(what, command, landed, &IDLE)
    }

    /// [`Scenario::replied`], ending once the worker is idle or waiting out a retry: for an
    /// attempt that keeps failing until the journey puts its cause right.
    fn replied_until_retrying(
        &self,
        what: &str,
        command: &Value,
        landed: impl FnMut(&Self) -> bool,
    ) -> Spent {
        self.replied_until(what, command, landed, &RETRYING)
    }

    fn replied_until(
        &self,
        what: &str,
        command: &Value,
        landed: impl FnMut(&Self) -> bool,
        rest: &[&str],
    ) -> Spent {
        let sent = self.linear.log().len();
        let recorded = self.records().len();
        let rested = self.rests(rest);
        self.reply(command);
        self.until(what, landed);
        self.at_rest_since(rested, what, rest);
        Spent {
            requests: self.linear.log()[sent..].to_vec(),
            records: self.records()[recorded..].to_vec(),
        }
    }

    /// [`Scenario::replied`], for a reply whose attempt makes a store call the journey holds
    /// until its deadline: the call scheduled `deadline` is found as the attempt makes it, and
    /// the journey's clock is moved to its end rather than that deadline being waited out.
    fn replied_past(
        &self,
        what: &str,
        command: &Value,
        deadline: Duration,
        landed: impl FnMut(&Self) -> bool,
    ) -> Spent {
        let sent = self.linear.log().len();
        let recorded = self.records().len();
        let rested = self.rests(&IDLE);
        let clock = self.world.clock();
        let scheduled = clock.waits().len();
        self.reply(command);
        let mut held = None;
        self.until(&format!("the held call's deadline, for {what}"), |_| {
            held = clock.waits()[scheduled..]
                .iter()
                .find(|wait| {
                    wait.wait == "deadline:store-call"
                        && u128::from(wait.ms) == deadline.as_millis()
                })
                .cloned();
            held.is_some()
        });
        clock.advance_to(held.expect("a deadline").due_ms());
        self.until(what, landed);
        self.at_rest_since(rested, what, &IDLE);
        Spent {
            requests: self.linear.log()[sent..].to_vec(),
            records: self.records()[recorded..].to_vec(),
        }
    }

    fn reply(&self, command: &Value) {
        self.world
            .run_with_stdin(
                &["reply", &self.run],
                &json!({"version": 2, "commands": [command]}).to_string(),
            )
            .exited(0);
    }

    /// The settlement evidence one issue's metadata slot now carries.
    fn evidence_on(&self, issue: &str) -> Option<String> {
        metadata_of(&self.linear.description_of(issue))
            .get(SETTLEMENT)
            .and_then(|settlement| settlement["detail"].as_str())
            .map(str::to_owned)
    }

    /// What the run's landed baseline says `work` holds: its word and its settlement evidence.
    fn landed_work(&self) -> (Value, Value) {
        let landed = self
            .world
            .run_json(&self.run, onepipeline::cli::WRITEBACK_LANDED_FILE);
        let work = &landed["items"]["work"];
        (
            work["status"].clone(),
            work["metadata"][SETTLEMENT]["detail"].clone(),
        )
    }

    /// Let the held dispatch go, so the run settles and its driver leaves.
    fn finish(&self) {
        self.linear.release();
        self.world.release("anchor.go");
        self.world.until("the run to settle", |world| {
            world.run_file(&self.run, "result.json").is_file()
        });
    }
}

fn settle(outcome: &str, evidence: &str) -> Value {
    json!({"op": "settle", "id": "work", "outcome": outcome, "evidence": evidence})
}

fn note(text: &str) -> Value {
    json!({"op": "note", "id": "anchor", "addressee": "worker", "text": text, "deliver": "next"})
}

/// The name the per-kind mapping gives a task at the word a settlement projects.
fn mapped(outcome: &str) -> &'static str {
    match outcome {
        "done" => "Done",
        // `failed` has no category of its own and is written `unknown`.
        "failed" => "Needs Attention",
        other => panic!("no settlement outcome {other}"),
    }
}

/// Six consecutive settlements of `work`, each projected in an attempt of its own, each landing
/// its own status and settlement record and never an earlier one's: the mutation Linear recorded
/// for it carries that settlement's state and evidence, the run's landed baseline says the same,
/// and the shadow snapshot under the run's write-back root holds that settlement's values.
/// `each` is handed every settlement's step and what its attempt sent, once all of that holds;
/// what is answered is how many requests Linear was sent for each attempt.
fn six_settlements(scenario: &Scenario, mut each: impl FnMut(usize, &Spent)) -> Vec<usize> {
    let mut costs = Vec::new();
    for (step, outcome) in ["done", "failed", "done", "failed", "done", "failed"]
        .into_iter()
        .enumerate()
    {
        let evidence = format!("settlement {step}: the operator saw it {outcome}");
        let spent = scenario.replied(
            &format!("settlement {step} to reach Linear"),
            &settle(outcome, &evidence),
            |scenario| {
                scenario.linear.state_of(&scenario.work) == mapped(outcome)
                    && scenario.evidence_on(&scenario.work).as_deref() == Some(evidence.as_str())
            },
        );
        assert_eq!(
            spent.records.len(),
            1,
            "settlement {step} was not projected in one attempt of its own: {:?}",
            spent.records
        );
        assert_eq!(
            spent.records[0]["outcome"], "projected",
            "{:?}",
            spent.records
        );
        assert_eq!(
            spent.records[0]["items"],
            json!(["work"]),
            "{:?}",
            spent.records
        );

        let written = spent.update_of(&scenario.work);
        assert_eq!(
            written["stateId"]
                .as_str()
                .and_then(|state| scenario.linear.state_named(state)),
            Some(mapped(outcome).to_owned()),
            "settlement {step}'s mutation does not carry its own status: {written}"
        );
        let carried = written["description"]
            .as_str()
            .map(metadata_of)
            .unwrap_or_default();
        assert_eq!(
            carried[SETTLEMENT]["detail"], evidence,
            "settlement {step}'s mutation does not carry its own settlement record: {written}"
        );
        assert!(
            written["description"]
                .as_str()
                .is_some_and(|description| description
                    .starts_with(&crate::linear_loopback::linear_stores(&task_text("work")))),
            "settlement {step}'s mutation did not keep the issue's content as Linear stores it: \
             {written}"
        );
        assert_eq!(
            scenario.landed_work(),
            (json!(outcome), json!(evidence)),
            "the landed baseline does not hold settlement {step}"
        );
        let shadow = scenario
            .world
            .run_file(&scenario.run, "writeback")
            .join("tasks")
            .join(
                format!("{SOURCE}:{PROJECT}")
                    .bytes()
                    .map(|byte| format!("{byte:02x}"))
                    .collect::<String>(),
            )
            .join("776f726b.md");
        let text = std::fs::read_to_string(&shadow)
            .unwrap_or_else(|error| panic!("{}: {error}", shadow.display()));
        assert!(
            text.contains(&evidence),
            "the shadow kept old metadata: {text}"
        );
        assert!(
            text.contains(&format!("status: {outcome}")),
            "the shadow kept old status: {text}"
        );
        each(step, &spent);
        costs.push(spent.requests.len());
    }
    costs
}

/// The team's states with `Needs Attention` among them, so every name the mapping writes is
/// known from the run's first resolution read.
fn every_mapped_state() -> Vec<(&'static str, &'static str)> {
    let mut states = STATES.to_vec();
    states.push(("Needs Attention", "started"));
    states
}

// llmlint: ignore-block[expensive_tests_stay_behind_their_own_edge] the journeys below read a
// plan from a hosted source and write settlements through the linked hosted plugins,
// exercising `taskgraph`, `writeback`, `edits` and `driver` together, so the crate is the
// narrowest edge they can honestly sit behind — the grounds `mod multi_source` records in
// `main.rs`. Each runs on a journey's clock, and the one holding a write past its deadline moves
// that clock past it rather than waiting the floor out.
/// Six consecutive settlements, each landing its own current values ([`six_settlements`]), on
/// one store: each attempt sends one read of the issue — the description its metadata is merged
/// into, which keeps whatever a person wrote there — and then one `issueUpdate`, no read after
/// it, and no resolution read, because every name it writes was resolved by the run's first
/// attempt. Its vocabulary
/// is present before launch; the failure journey separately adds a state after the cache fills
/// and proves that one refresh finds it.
#[test]
fn consecutive_linear_settlements_each_land_their_own_status_and_metadata_in_their_own_attempt() {
    let scenario = launched_with_states("linear-settlements", &[], &every_mapped_state());
    six_settlements(&scenario, |step, spent| {
        let sent: Vec<Operation> = spent
            .requests
            .iter()
            .map(|request| request.operation)
            .collect();
        assert!(
            spent.of(Operation::Issue) == 1
                && spent.of(Operation::IssueUpdate) == 1
                && spent.resolutions() <= 1
                && sent.len() == 2 + spent.resolutions(),
            "settlement {step} sent Linear more than one read of the issue, one write and at \
             most one resolution: {sent:?}"
        );
        assert_eq!(
            spent.resolutions(),
            0,
            "a reused store resolved again: {sent:?}"
        );
        // The write's own answer is what Linear stores, so the read is the one the metadata is
        // merged into, and nothing reads the issue after it is written.
        assert_eq!(
            sent,
            [Operation::Issue, Operation::IssueUpdate],
            "settlement {step} read the issue after writing its metadata: {sent:?}"
        );
    });
    scenario.finish();
}

/// Each way a Linear call fails leaves the next attempt landing the values current when it is
/// made: a connection Linear closes mid-read is retried on the schedule, a write Linear refuses
/// — one carrying only metadata, and one carrying a state — is attempted again when the graph
/// next changes, a write held past its deadline is cancelled and the attempt after it lands, and
/// an attempt made while the launch directory's `onetaskgraph.yaml` cannot be read is recorded as
/// that failure, with the attempt after its repair landing.
#[test]
fn a_linear_destination_lands_current_values_after_each_way_a_call_fails() {
    let scenario = launched_carrying_backstops(
        "linear-failures",
        &["--writeback-item-budget", "1"],
        STATES,
        true,
    );
    let opened = scenario.world.store_asked("initialize");
    scenario.linear.add_state("Needs Attention", "started");

    // A connection closed mid-read: transient, so retried on the schedule, and the retry lands.
    scenario.linear.fail_next(Operation::Issue, Fault::Drop);
    let spent = scenario.replied(
        "a settlement after a dropped connection to reach Linear",
        &settle("done", "after a dropped connection"),
        |scenario| {
            scenario.evidence_on(&scenario.work).as_deref() == Some("after a dropped connection")
        },
    );
    assert_eq!(
        outcomes(&spent),
        ["failed", "projected"],
        "{:?}",
        spent.records
    );
    assert_eq!(scenario.linear.state_of(&scenario.work), "Done");
    assert_eq!(
        spent.resolutions(),
        0,
        "a network failure rebuilt the store"
    );

    // A metadata-only write Linear refuses: not retried on a timer, attempted again with the
    // next change, which lands both.
    scenario
        .linear
        .fail_next(Operation::IssueUpdate, Fault::Refuse);
    let refused = scenario.replied(
        "a refused note to be recorded",
        &note("a note Linear refused the first time"),
        |scenario| {
            scenario
                .records()
                .last()
                .is_some_and(|record| record["outcome"] == "failed")
        },
    );
    assert_eq!(outcomes(&refused), ["failed"], "{:?}", refused.records);
    assert_eq!(
        refused.records[0]["class"], "refused",
        "{:?}",
        refused.records
    );
    let landed = scenario.replied(
        "the change after a refused metadata write to reach Linear",
        &settle("failed", "after a refused metadata write"),
        |scenario| {
            scenario.evidence_on(&scenario.work).as_deref()
                == Some("after a refused metadata write")
                && scenario
                    .linear
                    .description_of(&scenario.anchor)
                    .contains("a note Linear refused the first time")
        },
    );
    assert_eq!(outcomes(&landed), ["projected"], "{:?}", landed.records);
    assert_eq!(scenario.linear.state_of(&scenario.work), "Needs Attention");
    assert_eq!(
        landed.resolutions(),
        1,
        "the newly added state needs one refresh"
    );

    // A write carrying a state that Linear refuses: the next change lands the state and the
    // evidence the refused one carried, beside its own.
    scenario
        .linear
        .fail_next(Operation::IssueUpdate, Fault::Refuse);
    scenario.replied(
        "a refused status write to be recorded",
        &settle("done", "a status Linear refused the first time"),
        |scenario| {
            scenario
                .records()
                .last()
                .is_some_and(|record| record["outcome"] == "failed")
        },
    );
    assert_eq!(scenario.linear.state_of(&scenario.work), "Needs Attention");
    let landed = scenario.replied(
        "the change after a refused status write to reach Linear",
        &note("a note after a refused status write"),
        |scenario| {
            scenario.linear.state_of(&scenario.work) == "Done"
                && scenario.evidence_on(&scenario.work).as_deref()
                    == Some("a status Linear refused the first time")
        },
    );
    assert_eq!(outcomes(&landed), ["projected"], "{:?}", landed.records);
    assert_eq!(
        landed.resolutions(),
        1,
        "a refused held vocabulary id needs one refresh"
    );

    // A network failure after a mutation carried a cached state id invalidates that
    // vocabulary, while a metadata-only mutation failure leaves it reusable.
    scenario
        .linear
        .fail_next(Operation::IssueUpdate, Fault::Drop);
    let dropped_state = scenario.replied(
        "a dropped status mutation to be retried",
        &settle("failed", "after a dropped status mutation"),
        |scenario| {
            scenario.evidence_on(&scenario.work).as_deref()
                == Some("after a dropped status mutation")
        },
    );
    assert_eq!(outcomes(&dropped_state), ["failed", "projected"]);
    assert_eq!(
        dropped_state.resolutions(),
        1,
        "a failed cached state id needs one refresh"
    );
    scenario
        .linear
        .fail_next(Operation::IssueUpdate, Fault::Drop);
    let dropped_metadata = scenario.replied(
        "a dropped metadata mutation to be retried",
        &note("after a dropped metadata mutation"),
        |scenario| {
            scenario
                .linear
                .description_of(&scenario.anchor)
                .contains("after a dropped metadata mutation")
        },
    );
    assert_eq!(outcomes(&dropped_metadata), ["failed", "projected"]);
    assert_eq!(
        dropped_metadata.resolutions(),
        0,
        "metadata failures keep the vocabulary"
    );

    // The shadow filesystem can fail independently of the destination. Record the failure
    // and replace its old contents once the directory is writable again.
    // llmlint: ignore-block[tests_mirror_real_usage] a shadow write fails only when the
    // filesystem under the run directory does (a full disk, a lost permission), and no command
    // of the binary produces that. Obstructing the directory is that fault, injected at the
    // filesystem; the binary is still driven only through `reply`, and what is asserted is its
    // record and what reached Linear.
    let tasks = scenario
        .world
        .run_file(&scenario.run, "writeback")
        .join("tasks");
    let saved = tasks.with_file_name("saved-tasks");
    std::fs::rename(&tasks, &saved).expect("the old shadow is retained for recovery");
    std::fs::write(&tasks, "a file prevents writing the shadow directory")
        .expect("block the shadow");
    let shadow_failed = scenario.replied_until_retrying(
        "a shadow failure to be recorded",
        &settle("done", "while the shadow was unwritable"),
        |scenario| {
            scenario.records().iter().any(|record| {
                record["reason"]
                    .as_str()
                    .is_some_and(|reason| reason.contains("cannot refresh the shadow store"))
            })
        },
    );
    assert!(shadow_failed
        .records
        .iter()
        .any(|record| record["outcome"] == "failed"));
    std::fs::remove_file(&tasks).expect("remove the obstruction");
    std::fs::rename(&saved, &tasks).expect("restore the shadow directory");
    // llmlint: ignore-end[tests_mirror_real_usage]
    // The streak the obstruction started retries until it lands what it was carrying, which the
    // journey's clock is moved through, so the reply below is attempted on its own.
    scenario.at_rest("the shadow's repair");
    let shadow_repaired = scenario.replied(
        "the shadow repair to carry current values",
        &settle("failed", "after repairing the shadow"),
        |scenario| {
            scenario.evidence_on(&scenario.work).as_deref() == Some("after repairing the shadow")
        },
    );
    assert_eq!(outcomes(&shadow_repaired), ["projected"]);
    assert_eq!(
        shadow_repaired.resolutions(),
        0,
        "a filesystem failure does not poison the engine"
    );

    assert_eq!(
        scenario.world.store_asked("initialize"),
        opened,
        "refused writes, network errors and shadow failures must reuse every source"
    );

    // A configuration that cannot be read: recorded as that failure, and the attempt after its
    // repair lands what changed meanwhile.
    let document = scenario.launch.join("onetaskgraph.yaml");
    let configured = std::fs::read_to_string(&document).expect("the configuration reads");
    std::fs::remove_file(&document).expect("the configuration is taken away");
    std::fs::create_dir(&document).expect("a directory stands in its place");
    let unread = scenario.replied(
        "an attempt over an unreadable configuration to be recorded",
        &settle("done", "while the configuration could not be read"),
        |scenario| {
            scenario.records().last().is_some_and(|record| {
                record["outcome"] == "failed" && record["kind"] == "config-read"
            })
        },
    );
    assert!(
        unread.requests.is_empty(),
        "an unreadable configuration reached Linear"
    );
    std::fs::remove_dir(&document).expect("the directory is taken away");
    std::fs::write(&document, &configured).expect("the configuration is put right");
    let repaired = scenario.replied(
        "the change after the repair to reach Linear",
        &note("a note once the configuration was put right"),
        |scenario| {
            scenario.evidence_on(&scenario.work).as_deref()
                == Some("while the configuration could not be read")
                && scenario.linear.state_of(&scenario.work) == "Done"
        },
    );
    assert_eq!(outcomes(&repaired), ["projected"], "{:?}", repaired.records);
    // The new store is what `initialize` counts; it resolves nothing again, because every
    // instance of one Linear tracker in a process shares the vocabulary one of them read
    // (`onetaskgraph-linear` 0.14.12's `shared` module).
    assert_eq!(
        repaired.resolutions(),
        0,
        "a rebuilt store shares the vocabulary its tracker already read in this process"
    );
    assert_eq!(
        scenario.world.store_asked("initialize"),
        opened + 1,
        "a repaired configuration needs a new store"
    );

    // A write held past its deadline — the floor and one item's budget of a second — is
    // cancelled, and the attempt after it lands: the journey's clock is moved to that deadline.
    scenario
        .linear
        .fail_next(Operation::IssueUpdate, Fault::Hold);
    let floor = scenario
        .world
        .scaled_secs(onepipeline::cli::WRITEBACK_COMMAND_FLOOR_SECONDS);
    let cancelled = scenario.replied_past(
        "a write held past its deadline to be cancelled and then landed",
        &settle("failed", "after a write held past its deadline"),
        Duration::from_secs(floor + 1),
        |scenario| {
            scenario.evidence_on(&scenario.work).as_deref()
                == Some("after a write held past its deadline")
        },
    );
    assert_eq!(
        outcomes(&cancelled),
        ["failed", "projected"],
        "{:?}",
        cancelled.records
    );
    assert!(
        cancelled.records[0]["reason"]
            .as_str()
            .is_some_and(|reason| reason.contains("task-update")),
        "the cancelled attempt does not name the call it cancelled: {:?}",
        cancelled.records
    );
    assert_eq!(scenario.linear.state_of(&scenario.work), "Needs Attention");
    assert_eq!(
        cancelled.resolutions(),
        0,
        "a rebuilt store shares the vocabulary its tracker already read in this process"
    );
    assert_eq!(
        scenario.world.store_asked("initialize"),
        opened + 2,
        "the cancelled store must be rebuilt"
    );
    scenario.finish();
}

/// Valid configuration changes take effect on the next attempt. Rewriting the same
/// resolved content, even with different comments, retains the rebuilt store.
#[test]
fn valid_configuration_edits_rebuild_only_when_resolved_content_changes() {
    let mut states = STATES.to_vec();
    states.push(("Needs Attention", "unstarted"));
    states.push(("Finished", "completed"));
    let scenario = launched_configured("configuration-content", &[], &states, true);
    let opened = scenario.world.store_asked("initialize");
    let document = scenario.launch.join("onetaskgraph.yaml");
    let original = std::fs::read_to_string(&document).expect("the original mapping");
    let changed = original.replace(
        "{ task: Done,            project: Completed }",
        "{ task: Finished,        project: Completed }",
    );
    assert_ne!(
        changed, original,
        "the mapping edit must change resolved content"
    );
    std::fs::write(&document, &changed).expect("a valid mapping edit");
    let changed_attempt = scenario.replied(
        "the edited mapping to take effect",
        &settle("done", "under the edited mapping"),
        |scenario| {
            scenario.evidence_on(&scenario.work).as_deref() == Some("under the edited mapping")
        },
    );
    assert_eq!(outcomes(&changed_attempt), ["projected"]);
    assert_eq!(scenario.linear.state_of(&scenario.work), "Finished");
    assert_eq!(
        changed_attempt.resolutions(),
        0,
        "a rebuilt store shares the vocabulary its tracker already read in this process"
    );
    assert_eq!(scenario.world.store_asked("initialize"), opened + 1);
    std::fs::write(
        &document,
        format!("# A comment changes the file, not its configuration.\n{changed}"),
    )
    .expect("rewrite the same resolved content");
    let unchanged_attempt = scenario.replied(
        "the unchanged configuration to reuse its store",
        &settle("failed", "under unchanged resolved content"),
        |scenario| {
            scenario.evidence_on(&scenario.work).as_deref()
                == Some("under unchanged resolved content")
        },
    );
    assert_eq!(outcomes(&unchanged_attempt), ["projected"]);
    assert_eq!(scenario.linear.state_of(&scenario.work), "Needs Attention");
    assert_eq!(unchanged_attempt.resolutions(), 0);
    assert_eq!(scenario.world.store_asked("initialize"), opened + 1);
    scenario.finish();
}

/// A store holding a source it could not build keeps that source unavailable for as long as it
/// lives, so the worker discards it after the attempt, and the attempt after the source's root
/// returns builds it again on a store it then keeps. The destination is unaffected throughout:
/// every attempt lands on Linear.
#[test]
fn a_store_holding_a_source_it_could_not_build_is_rebuilt_once_the_source_returns() {
    let mut states = STATES.to_vec();
    states.push(("Needs Attention", "unstarted"));
    let scenario = launched_configured("unbuilt-source", &[], &states, true);
    let opened = scenario.world.store_asked("initialize");
    let document = scenario.launch.join("onetaskgraph.yaml");
    let root = scenario.world.root.join("spare-board");
    let mut configured = std::fs::read_to_string(&document).expect("the launch's configuration");
    configured.push_str(&format!(
        "  spare:\n    plugin: local-md\n    config:\n      root: {}\n",
        serde_json::to_string(&root.to_string_lossy()).expect("a quoted path")
    ));
    std::fs::write(&document, configured).expect("a source whose root is not there yet");

    let gone = scenario.replied(
        "a settlement while a source cannot be built",
        &settle("done", "while the spare source was gone"),
        |scenario| {
            scenario.evidence_on(&scenario.work).as_deref()
                == Some("while the spare source was gone")
        },
    );
    assert_eq!(outcomes(&gone), ["projected"], "{:?}", gone.records);
    assert_eq!(scenario.linear.state_of(&scenario.work), "Done");
    assert_eq!(
        gone.resolutions(),
        0,
        "a rebuilt store shares the vocabulary its tracker already read in this process"
    );
    assert_eq!(
        scenario.world.store_asked("initialize"),
        opened + 1,
        "an edited configuration needs a new store"
    );

    std::fs::create_dir_all(&root).expect("the spare source's root returns");
    let returned = scenario.replied(
        "a settlement once the source's root returned",
        &settle("failed", "once the spare source returned"),
        |scenario| {
            scenario.evidence_on(&scenario.work).as_deref()
                == Some("once the spare source returned")
        },
    );
    assert_eq!(outcomes(&returned), ["projected"], "{:?}", returned.records);
    assert_eq!(scenario.linear.state_of(&scenario.work), "Needs Attention");
    assert_eq!(
        returned.resolutions(),
        0,
        "a rebuilt store shares the vocabulary its tracker already read in this process"
    );
    assert_eq!(
        scenario.world.store_asked("initialize"),
        opened + 2,
        "a store holding a source it could not build was kept for the next attempt"
    );

    let kept = scenario.replied(
        "a settlement on the store whose sources all built",
        &settle("done", "on the store whose sources all built"),
        |scenario| {
            scenario.evidence_on(&scenario.work).as_deref()
                == Some("on the store whose sources all built")
        },
    );
    assert_eq!(outcomes(&kept), ["projected"], "{:?}", kept.records);
    assert_eq!(scenario.linear.state_of(&scenario.work), "Done");
    assert_eq!(
        kept.resolutions(),
        0,
        "a store whose sources all built was discarded"
    );
    assert_eq!(scenario.world.store_asked("initialize"), opened + 2);
    scenario.finish();
}

/// A real filesystem read stalled at a FIFO cannot hold the retained worker past its
/// configuration deadline. Its next attempt starts new sources and lands the current snapshot.
///
/// The readable configuration is renamed back over the FIFO while the stalled read still holds
/// the FIFO open: the retry the deadline schedules comes a scaled quarter-second later, and a
/// restore made after the deadline raced it on macOS (run 45588374756), the retry reading a
/// configuration that was missing or empty and naming no source.
#[cfg(unix)]
#[test]
fn a_retained_stores_blocked_configuration_read_is_bounded_and_rebuilt() {
    let mut states = STATES.to_vec();
    states.push(("Needs Attention", "unstarted"));
    let scenario = launched_on_the_hosts_clock("configuration-read-deadline", &[], &states, true);
    let opened = scenario.world.store_asked("initialize");
    let document = scenario.launch.join("onetaskgraph.yaml");
    let configured = std::fs::read_to_string(&document).expect("readable configuration");
    std::fs::remove_file(&document).expect("replace configuration with a FIFO");
    assert!(
        onepipeline_testfakes::profile::process::Command::new("mkfifo")
            .arg(&document)
            .status()
            .expect("create the filesystem FIFO")
            .success()
    );
    let sent = scenario.linear.log().len();
    let recorded = scenario.records().len();
    scenario.reply(&settle("done", "after a blocked configuration read"));
    let (opened_fifo, received) = std::sync::mpsc::channel();
    let fifo = document.clone();
    let writer = std::thread::spawn(move || {
        let file = std::fs::OpenOptions::new()
            .write(true)
            .open(fifo)
            .expect("the configuration reader meets the FIFO writer");
        let _ = opened_fifo.send(file);
    });
    let held = received
        .recv_timeout(Duration::from_secs(10))
        .expect("the retained-store validation must open the FIFO");
    writer.join().expect("the writer thread finished");
    assert_eq!(
        scenario.linear.log().len(),
        sent,
        "a blocked configuration reached Linear"
    );
    // The stalled read holds the FIFO itself, so the path is free to name the whole configuration
    // again: renamed over the FIFO, it is never missing or partly written for any later read.
    let restored = document.with_extension("restored");
    std::fs::write(&restored, configured).expect("write the readable configuration aside");
    std::fs::rename(&restored, &document).expect("restore the readable configuration");
    let mut deadline = None;
    scenario.until("the configuration read deadline", |scenario| {
        deadline = scenario.records()[recorded..].iter().position(|record| {
            record["outcome"] == "failed"
                && record["reason"].as_str().is_some_and(|reason| {
                    reason.contains(&format!(
                        "store-open exceeded {} seconds",
                        crate::harness::scaled_secs_by(
                            crate::harness::TIME_SCALE,
                            onepipeline::cli::WRITEBACK_COMMAND_FLOOR_SECONDS
                        )
                    ))
                })
        });
        deadline.is_some()
    });
    let deadline = recorded + deadline.expect("the deadline was recorded");
    assert_eq!(
        scenario.records()[deadline]["calls"],
        json!({}),
        "a blocked configuration reached Linear"
    );
    // The check's overrun begins a `store-open` streak, so the fresh store the next attempt
    // builds is given twice the floor.
    let floor = crate::harness::scaled_secs_by(
        crate::harness::TIME_SCALE,
        onepipeline::cli::WRITEBACK_COMMAND_FLOOR_SECONDS,
    );
    let said = std::fs::read_to_string(scenario.world.run_file(&scenario.run, "driver.log"))
        .unwrap_or_default();
    assert!(
        said.lines().any(|line| line
            .contains("store-open overran its deadline 1 consecutive time since")
            && line.ends_with(&format!("the next attempt gives it {} seconds", 2 * floor))),
        "the blocked check did not begin a store-open streak:\n{said}"
    );
    drop(held);
    scenario.replied(
        "the configuration deadline recovery",
        &note("readable again"),
        |scenario| {
            scenario.evidence_on(&scenario.work).as_deref()
                == Some("after a blocked configuration read")
                && scenario.linear.state_of(&scenario.work) == "Done"
        },
    );
    // Every attempt after the deadline is a recovery, the retry it scheduled among them.
    let repaired = Spent {
        requests: scenario.linear.log()[sent..].to_vec(),
        records: scenario.records()[deadline + 1..].to_vec(),
    };
    assert!(
        !repaired.records.is_empty()
            && outcomes(&repaired)
                .iter()
                .all(|outcome| *outcome == "projected"),
        "every recovery snapshot must land: {:?}",
        repaired.records
    );
    assert_eq!(
        repaired.resolutions(),
        0,
        "a rebuilt store shares the vocabulary its tracker already read in this process"
    );
    assert_eq!(
        scenario.world.store_asked("initialize"),
        opened + 1,
        "the timed-out validation must discard the store"
    );
    scenario.finish();
}

fn outcomes(spent: &Spent) -> Vec<&str> {
    spent
        .records
        .iter()
        .filter_map(|record| record["outcome"].as_str())
        .collect()
}

/// A plugin-agnostic command-end failure or cancellation discards the store. Every subsequent
/// attempt lands its current values on a new source, which reads no Linear vocabulary again:
/// every instance of one tracker in a process shares the one already read.
#[test]
fn command_end_refusal_and_timeout_rebuild_the_workers_store() {
    let mut states = STATES.to_vec();
    states.push(("Needs Attention", "started"));
    let scenario = launched_carrying_backstops("command-end-recovery", &[], &states, true);
    let opened = || scenario.world.store_asked("initialize");
    let before = opened();
    scenario.world.store_refuses_once(
        "end_command",
        &json!({"kind":"refused", "message":"command snapshot refused"}),
    );
    let refused = scenario.replied(
        "the command-end refusal to be reported",
        &settle("done", "before command-end refusal"),
        |scenario| {
            std::fs::read_to_string(scenario.world.run_file(&scenario.run, "driver.log")).is_ok_and(
                |log| {
                    log.contains("end-command failed") && log.contains("command snapshot refused")
                },
            )
        },
    );
    assert_eq!(outcomes(&refused), ["projected"]);
    assert!(refused.records[0]["reason"].is_null());
    assert!(refused.records[0]["class"].is_null());
    let recovered = scenario.replied(
        "the change after command-end refusal to land",
        &settle("failed", "after command-end refusal"),
        |scenario| {
            scenario.evidence_on(&scenario.work).as_deref() == Some("after command-end refusal")
        },
    );
    assert_eq!(outcomes(&recovered), ["projected"]);
    assert_eq!(
        recovered.resolutions(),
        0,
        "a rebuilt store shares the vocabulary its tracker already read in this process"
    );
    assert_eq!(
        opened(),
        before + 1,
        "the boundary source must also be rebuilt"
    );

    scenario
        .linear
        .fail_next(Operation::IssueUpdate, Fault::Refuse);
    scenario.world.store_refuses_once(
        "end_command",
        &json!({"kind":"unavailable", "message":"ending after a refused write"}),
    );
    let failed_write = scenario.replied(
        "a failed write and command end to be reported independently",
        &settle("done", "a refused write before failed command end"),
        |scenario| {
            std::fs::read_to_string(scenario.world.run_file(&scenario.run, "driver.log"))
                .is_ok_and(|log| log.contains("ending after a refused write"))
        },
    );
    assert_eq!(outcomes(&failed_write), ["failed"]);
    assert_eq!(failed_write.records[0]["class"], "refused");
    assert!(failed_write.records[0]["reason"]
        .as_str()
        .is_some_and(|reason| reason.contains("task-update") && !reason.contains("end-command")));
    let recovered = scenario.replied(
        "the values after the failed write to reach a rebuilt store",
        &note("after the write and command end both failed"),
        |scenario| {
            scenario.evidence_on(&scenario.work).as_deref()
                == Some("a refused write before failed command end")
        },
    );
    assert_eq!(outcomes(&recovered), ["projected"]);
    assert_eq!(
        recovered.resolutions(),
        1,
        "the refused write carried a held state id, which drops the vocabulary its tracker \
         shares, so the rebuilt store reads it once"
    );
    assert_eq!(opened(), before + 2);

    let hold_name = format!("{}.end_command", crate::harness::SCRIPTED_KEY);
    let meeting = scenario.world.rendezvous(&hold_name);
    let recorded = scenario.records().len();
    scenario.reply(&settle("failed", "before command-end deadline"));
    let held = meeting.arrived();
    // The held end of the command is cancelled at the floor the driver scheduled it, which the
    // journey's clock is moved to.
    let clock = scenario.world.clock();
    let ending = clock.last_for("deadline:end-command");
    assert_eq!(
        ending.ms,
        scenario
            .world
            .scaled_secs(onepipeline::cli::WRITEBACK_COMMAND_FLOOR_SECONDS)
            * 1_000,
        "{ending:?}"
    );
    clock.advance_to(ending.due_ms());
    scenario.until("the command-end deadline to be reported", |scenario| {
        std::fs::read_to_string(scenario.world.run_file(&scenario.run, "driver.log"))
            .is_ok_and(|log| log.contains("end-command exceeded"))
            && scenario.records().len() > recorded
    });
    let cancelled = &scenario.records()[recorded..];
    assert_eq!(cancelled.len(), 1);
    assert_eq!(cancelled[0]["outcome"], "projected");
    assert!(cancelled[0]["reason"].is_null());
    scenario.world.unscript(&format!("{hold_name}.rendezvous"));
    held.release();
    scenario.at_rest("the command-end deadline");
    let before = opened();
    let recovered = scenario.replied(
        "the change after command-end cancellation to land",
        &settle("done", "after command-end deadline"),
        |scenario| {
            scenario.evidence_on(&scenario.work).as_deref() == Some("after command-end deadline")
        },
    );
    assert_eq!(outcomes(&recovered), ["projected"]);
    assert_eq!(
        recovered.resolutions(),
        0,
        "a rebuilt store shares the vocabulary its tracker already read in this process"
    );
    assert_eq!(opened(), before + 1);
    scenario.finish();
}

/// Completed projection records, excluding an append's unfinished final line.
pub(super) fn projection_records(world: &World, run: &str) -> Vec<Value> {
    let path = world.run_file(run, onepipeline::cli::WRITEBACK_PROJECTIONS_FILE);
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Vec::new(),
        Err(error) => panic!("{} cannot be read: {error}", path.display()),
    };
    text.split_inclusive('\n')
        .filter(|line| line.ends_with('\n'))
        .map(|line| serde_json::from_str(line).expect("a completed projection record"))
        .collect()
}

/// The record for this mutation must be newer than its submission and name its item.
pub(super) fn projection_completed_after(
    world: &World,
    run: &str,
    before: usize,
    id: &str,
) -> bool {
    let records = projection_records(world, run);
    records.iter().skip(before).any(|record| {
        record["outcome"] == "projected"
            && record["items"]
                .as_array()
                .is_some_and(|items| items.len() == 1 && items[0] == id)
    })
}

#[test]
fn a_previous_projection_does_not_answer_for_a_write_held_in_the_source() {
    let world = World::new("projection-held-record").through_scripted_source();
    world.script("anchor.wait", "hold");
    let run = "held-record";
    let path = world.plan(
        run,
        &crate::harness::plan_of(
            run,
            vec![
                crate::harness::agent("anchor", &[]),
                crate::harness::human("approve", &[]),
            ],
        ),
    );
    world.run(&["start", &path, "--detach"]).exited(0);
    world.until(
        "the claim and the dispatch/waiting projection to finish",
        |world| projection_records(world, run).len() >= 2,
    );
    let before = projection_records(&world, run).len();
    let meeting = world.store_holds("update_task");
    world.run(&["attest", run, "approve"]).exited(0);
    let held = meeting.arrived();
    assert!(
        !projection_completed_after(&world, run, before, "approve"),
        "an earlier projected record answered while the new write was held"
    );
    world.store_stops_holding("update_task");
    held.release();
    world.until("this approval's projection to finish", |world| {
        projection_completed_after(world, run, before, "approve")
    });
    world.release("anchor.go");
    world.until("the run to settle", |world| {
        world.run_file(run, "result.json").is_file()
    });
}

/// The loopback GitHub GraphQL endpoint `tests/e2e/github_loopback.py` serves, for as long as
/// this is held. Snapshots are read from the same server that accepts mutations,
/// so a reader never holds a filesystem handle across the server’s next write.
pub(super) struct GitHubEndpoint {
    child: onepipeline_testfakes::profile::process::Child,
    // Only the refusal regression holds this decoy snapshot without delete sharing.
    _held_state: Option<std::fs::File>,
    pub(super) url: String,
}

impl GitHubEndpoint {
    /// Serve the board under `world`, seeding each issue named in `seeded` with that caller
    /// metadata beside its own.
    pub(super) fn serve(world: &World, seeded: &Value) -> Self {
        Self::serve_with_replace_refusal(world, seeded, false)
    }

    fn serve_with_replace_refusal(world: &World, seeded: &Value, refuse_replace: bool) -> Self {
        Self::start(world, seeded, refuse_replace, None, None, None).listening(world)
    }

    /// Serve the board under `world` with the numbered issues and boards `issues` states, in
    /// the shape `github_loopback.py`'s `GITHUB_LOOPBACK_ISSUES` reads.
    pub(super) fn serve_issues(world: &World, issues: &Value) -> Self {
        Self::start(world, &json!({}), false, None, Some(issues), None).listening(world)
    }

    /// Serve the board under `world` with its plan reshaped as `plan` states, in the shape
    /// `github_loopback.py`'s `GITHUB_LOOPBACK_PLAN` reads.
    pub(super) fn serve_plan(world: &World, plan: &Value) -> Self {
        Self::start(world, &json!({}), false, None, None, Some(plan)).listening(world)
    }

    /// Answer every later Status write of the plan's home with `fault`: `refuse`, `fail`,
    /// `fail-once` or `pass`.
    pub(super) fn home_fault(&self, fault: &str) {
        self.post("/home-fault", &json!({"fault": fault}));
    }

    /// The GraphQL endpoint the source of board `number` names, so the request log says which
    /// board sent each request.
    pub(super) fn board(&self, number: u64) -> String {
        format!("{}/board/{number}/graphql", self.url.trim())
    }

    /// Answer the next Status write of a numbered card with `fault`: `refuse`, `fail-once`,
    /// `transient` or `hold`.
    pub(super) fn fault(&self, fault: &str) {
        self.faults(&[fault]);
    }

    /// Answer the next Status writes of numbered cards with `faults`, one each, in order.
    pub(super) fn faults(&self, faults: &[&str]) {
        self.post("/fault", &json!({"status": faults}));
    }

    /// Answer the next writes of a named task's issue or card with `faults`, one each, in order:
    /// `fail-once`, `close` or `rate-limit`.
    pub(super) fn task_faults(&self, faults: &[&str]) {
        self.post("/task-fault", &json!({"writes": faults}));
    }

    /// Every GraphQL request the board answered with a non-success status or closed
    /// unanswered, each with the `status` it was sent — `null` for a closed one.
    pub(super) fn unanswered(&self) -> Vec<Value> {
        self.state()["unanswered"]
            .as_array()
            .expect("the board's state lists its unanswered requests")
            .clone()
    }

    /// Answer the next reads of numbered issues by reference with `reads`, one each, in order:
    /// `pass`, or `refuse`.
    pub(super) fn reads(&self, reads: &[&str]) {
        self.post("/reads", &json!({"reads": reads}));
    }

    /// Let every held Status write go.
    pub(super) fn release(&self) {
        self.post("/release", &json!({}));
    }

    fn post(&self, path: &str, body: &Value) {
        use std::io::{Read, Write};
        let address = self
            .url
            .trim()
            .strip_prefix("http://")
            .expect("a loopback URL");
        let mut socket = std::net::TcpStream::connect(address).expect("the endpoint listens");
        socket
            .set_read_timeout(Some(Duration::from_secs(120)))
            .expect("a read backstop");
        let body = body.to_string();
        write!(
            socket,
            "POST {path} HTTP/1.0\r\nHost: {address}\r\nContent-Type: application/json\r\n\
             Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
        .expect("the control request");
        let mut response = String::new();
        socket
            .read_to_string(&mut response)
            .expect("the control response");
        assert!(response.starts_with("HTTP/1.0 200 "), "{response}");
    }

    /// Start the endpoint without waiting for it to publish its URL; `publish_hold` names the
    /// directory its publication stops in until `go` appears there.
    fn start(
        world: &World,
        seeded: &Value,
        refuse_replace: bool,
        publish_hold: Option<&Path>,
        issues: Option<&Value>,
        plan: Option<&Value>,
    ) -> StartedEndpoint {
        let dir = world.root.join("github-endpoint");
        std::fs::create_dir_all(&dir).expect("endpoint directory");
        let seed = dir.join("seeded.json");
        std::fs::write(&seed, seeded.to_string()).expect("seeded metadata");
        let numbered = issues.map(|issues| {
            let path = dir.join("issues.json");
            std::fs::write(&path, issues.to_string()).expect("the numbered issues");
            path
        });
        let shaped = plan.map(|plan| {
            let path = dir.join("plan.json");
            std::fs::write(&path, plan.to_string()).expect("the plan's shape");
            path
        });
        let held_state = refuse_replace.then(|| {
            let mut options = std::fs::OpenOptions::new();
            options.read(true).write(true).create_new(true);
            #[cfg(windows)]
            {
                use std::os::windows::fs::OpenOptionsExt;
                use windows_sys::Win32::Storage::FileSystem::{FILE_SHARE_READ, FILE_SHARE_WRITE};
                options.share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE);
            }
            options
                .open(dir.join("state.json"))
                .expect("the regression reader holds the existing snapshot")
        });
        let mut command = onepipeline_testfakes::profile::process::Command::new("python3");
        // llmlint: ignore-block[tests_mirror_real_usage] the dispatch explicitly requires a
        // Microsoft-documented Windows semantic imposed through an OS seam on Linux. An existing
        // snapshot is held without delete sharing for this endpoint's lifetime; only os.replace
        // is refused. The real server and real HTTP mutations/snapshots run unchanged.
        if refuse_replace {
            // CreateFileW: an open handle without FILE_SHARE_DELETE refuses a rename.
            // https://learn.microsoft.com/en-us/windows/win32/api/fileapi/nf-fileapi-createfilew
            command.args([
                "-c",
                r#"
import os, runpy, sys
replace = os.replace
def sharing_refusal(source, destination):
    if os.path.basename(destination) == 'state.json':
        raise PermissionError(13, 'held without FILE_SHARE_DELETE', destination)
    return replace(source, destination)
os.replace = sharing_refusal
sys.argv = sys.argv[1:]
runpy.run_path(sys.argv[0], run_name='__main__')
"#,
            ]);
        }
        // llmlint: ignore-end[tests_mirror_real_usage]
        if let Some(hold) = publish_hold {
            command.env("GITHUB_LOOPBACK_PUBLISH_HOLD", hold);
        }
        if let Some(numbered) = &numbered {
            command.env("GITHUB_LOOPBACK_ISSUES", numbered);
        }
        if let Some(shaped) = &shaped {
            command.env("GITHUB_LOOPBACK_PLAN", shaped);
        }
        let child = command
            .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/e2e/github_loopback.py"))
            .arg(&dir)
            .arg(&seed)
            .spawn()
            .expect("loopback endpoint starts");
        StartedEndpoint {
            child,
            held_state,
            dir,
        }
    }

    pub(super) fn state(&self) -> Value {
        use std::io::{Read, Write};
        let address = self
            .url
            .trim()
            .strip_prefix("http://")
            .expect("a loopback URL");
        let mut socket = std::net::TcpStream::connect(address).expect("the endpoint listens");
        socket
            .set_read_timeout(Some(Duration::from_secs(120)))
            .expect("a read backstop");
        write!(
            socket,
            "GET /state HTTP/1.0\r\nHost: {address}\r\nConnection: close\r\n\r\n"
        )
        .expect("the snapshot request");
        let mut response = String::new();
        socket
            .read_to_string(&mut response)
            .expect("the endpoint snapshot");
        let (headers, body) = response.split_once("\r\n\r\n").expect("an HTTP response");
        assert!(headers.starts_with("HTTP/1.0 200 "), "{response}");
        serde_json::from_str(body).expect("endpoint JSON")
    }
}

/// A started endpoint whose URL has not been read yet.
struct StartedEndpoint {
    child: onepipeline_testfakes::profile::process::Child,
    held_state: Option<std::fs::File>,
    dir: PathBuf,
}

impl StartedEndpoint {
    fn endpoint_file(&self) -> PathBuf {
        self.dir.join("endpoint")
    }

    /// Wait for the endpoint to publish its URL and read it. The endpoint renames the whole URL
    /// into place, so the file existing is the URL being complete.
    fn listening(mut self, world: &World) -> GitHubEndpoint {
        let endpoint = self.endpoint_file();
        world.until("the GitHub endpoint to listen", |_| {
            self.assert_running("listening");
            endpoint.is_file()
        });
        let url = std::fs::read_to_string(&endpoint).expect("endpoint URL");
        GitHubEndpoint {
            child: self.child,
            _held_state: self.held_state,
            url,
        }
    }

    fn assert_running(&mut self, before: &str) {
        assert!(
            self.child
                .try_wait()
                .expect("the endpoint process is readable")
                .is_none(),
            "the GitHub endpoint exited before {before}"
        );
    }
}

impl Drop for GitHubEndpoint {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// The loopback endpoint's URL is never readable half-written: held between writing the first
/// half of the URL and the rest, the endpoint shows a reader no `endpoint` file at all, and once
/// released the file it shows is the whole `http://` URL the endpoint answers on.
#[test]
fn the_github_endpoint_url_is_readable_only_once_completely_written() {
    let world = World::new("github-endpoint-publication");
    let hold = world.root.join("publish-hold");
    std::fs::create_dir_all(&hold).expect("publication hold directory");
    let mut started = GitHubEndpoint::start(&world, &json!({}), false, Some(&hold), None, None);
    world.until("the endpoint's publication to be held", |_| {
        started.assert_running("its publication was held");
        hold.join("held").is_file()
    });
    let endpoint = started.endpoint_file();
    assert!(
        !endpoint.exists(),
        "a reader found the endpoint file while its URL was half-written: {:?}",
        std::fs::read_to_string(&endpoint)
    );
    std::fs::write(hold.join("go"), "").expect("the publication is released");
    let served = started.listening(&world);
    let port = served
        .url
        .strip_prefix("http://127.0.0.1:")
        .unwrap_or_else(|| panic!("a whole loopback URL, not {:?}", served.url));
    port.parse::<u16>()
        .unwrap_or_else(|_| panic!("a whole port, not {port:?}"));
    assert_eq!(served.state()["issues"]["work"]["status"], "Todo");
}

/// A reused GitHub Projects source must release its command snapshot: a metadata-only
/// settlement keeps both a person's new body and a Status move made since the previous one.
/// A board snapshot still follows real HTTP mutations when Windows refuses
/// replacing a file held without FILE_SHARE_DELETE (CreateFileW, linked above).
#[test]
fn github_snapshots_and_mutations_do_not_replace_an_open_state_file() {
    let world = World::new("github-sharing-refusal");
    let served = GitHubEndpoint::serve_with_replace_refusal(&world, &json!({}), true);
    assert_eq!(served.state()["issues"]["work"]["status"], "Todo");
    let output = onepipeline_testfakes::profile::process::Command::new("python3")
        .args([
            "-c",
            r#"
import json, sys, urllib.request, urllib.error
base = sys.argv[1]
for status in ['Queued', 'Done']:
    data = json.dumps({'body':'changed through HTTP', 'status':status}).encode()
    urllib.request.urlopen(urllib.request.Request(base + '/human', data=data)).read()
    snapshot = json.loads(urllib.request.urlopen(base + '/state').read())
    assert snapshot['issues']['work']['status'] == status
try:
    urllib.request.urlopen(base + '/missing').read()
except urllib.error.HTTPError as error:
    assert error.code == 404
else:
    raise AssertionError('an unknown route was accepted')
"#,
            served.url.trim(),
        ])
        .output()
        .expect("HTTP requests reach the real fixture server");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(served.state()["issues"]["work"]["status"], "Done");
    assert_eq!(
        served.state()["issues"]["work"]["body"],
        "changed through HTTP"
    );
}

#[test]
fn a_reused_github_store_keeps_body_edits_and_status_moves_between_settlements() {
    let world = World::new("github-command-boundary")
        .with_env("ONEPIPELINE_LOOPBACK_BOARD_TOKEN", "loopback-token");
    world.script("anchor.wait", "hold");
    let served = GitHubEndpoint::serve(&world, &json!({}));
    let endpoint = served.url.clone();
    let rejected = onepipeline_testfakes::profile::process::Command::new("python3").args(["-c", r#"
import json, sys, urllib.request, urllib.error
base = sys.argv[1]
invalid = [
    ("/graphql", [], {}),
    ("/graphql", {"query": 1, "variables": {}}, {}),
    ("/graphql", {"query": "query {}", "variables": []}, {}),
    ("/human", {"body": "edit", "status": "Queued", "extra": True}, {}),
    ("/human", {"body": 1, "status": "Queued"}, {}),
    ("/human", {"body": "edit", "status": "Missing"}, {}),
    ("/graphql", {"query": "mutation {updateIssue(input:$input){issue{id}}}",
                  "variables": {"input": {"id": "missing", "body": "wrong"}}}, {}),
    ("/graphql", {"query": "mutation {updateProjectV2ItemFieldValue(input:$input){projectV2Item{id}}}",
                  "variables": {"input": {"projectId": "BOARD", "itemId": "ITEM-work", "fieldId": "STATUS",
                                           "value": {"singleSelectOptionId": "Missing"}}}}, {}),
    ("/graphql", {}, {"Content-Length": "262145"}),
]
for path, body, headers in invalid:
    request = urllib.request.Request(base + path, data=json.dumps(body).encode(), headers=headers)
    try:
        urllib.request.urlopen(request).read()
    except urllib.error.HTTPError as error:
        assert error.code == 400, error.code
    else:
        raise AssertionError("invalid input was accepted")
def graphql(query, variables):
    request = urllib.request.Request(base + "/graphql", data=json.dumps({"query":query,"variables":variables}).encode())
    return json.loads(urllib.request.urlopen(request).read())["data"]
mutation = "mutation {updateIssue(input:$input){issue{id}}}"
graphql(mutation, {"input":{"id":"work","title":"edited title"}})
assert graphql("query {node(id:$id){id}}", {"id":"work"})["node"]["title"] == "edited title"
graphql(mutation, {"input":{"id":"work","title":"work"}})
"#, &endpoint]).status().expect("invalid requests reach the loopback boundary");
    assert!(
        rejected.success(),
        "the loopback must refuse malformed requests before a valid run"
    );
    let launch = world.root.join("github-launch");
    std::fs::create_dir_all(&launch).expect("launch directory");
    std::fs::write(launch.join("onetaskgraph.yaml"), format!(
        "sources:\n  board:\n    plugin: github-projects\n    config:\n      owner: generic\n      project_number: 1\n      token_env: ONEPIPELINE_LOOPBACK_BOARD_TOKEN\n      endpoint: {endpoint}/graphql\n      status_mapping:\n        todo: Todo\n        queued: Queued\n        in-progress: In Progress\n        unknown: Needs Attention\n        done: Done\n        cancelled: Canceled\n"
    )).expect("store configuration");
    let started = from_the_launch_directory(&world, &launch, &["start", "board:plan", "--detach"]);
    world.run_on(started, "start --detach").exited(0);
    let run = "github-edits";
    let read = || served.state();
    world.until("the launch projections", |_| {
        read()["issues"]["anchor"]["status"] == "In Progress"
    });
    let reply = |commands: Vec<Value>, evidence| {
        world
            .run_with_stdin(
                &["reply", run],
                &json!({"version": 2, "commands": commands}).to_string(),
            )
            .exited(0);
        world.until("the settlement metadata to land", |_| {
            read()["issues"]["work"]["body"]
                .as_str()
                .is_some_and(|body| body.contains(evidence))
        });
        world.until("the projection record to land", |world| {
            std::fs::read_to_string(
                world.run_file(run, onepipeline::cli::WRITEBACK_PROJECTIONS_FILE),
            )
            .is_ok_and(|text| {
                text.lines()
                    .last()
                    .is_some_and(|line| line.contains("projected"))
            })
        });
        onepipeline_testfakes::profile::thread::sleep(Duration::from_millis(1500));
    };
    reply(
        vec![settle("failed", "first board settlement")],
        "first board settlement",
    );
    let body = read()["issues"]["work"]["body"]
        .as_str()
        .expect("body")
        .to_owned();
    let edited = format!("A person's edit above the task.\n{body}");
    let human = onepipeline_testfakes::profile::process::Command::new("python3").args(["-c",
        "import sys, urllib.request; urllib.request.urlopen(urllib.request.Request(sys.argv[1], data=sys.argv[2].encode(), headers={'Content-Type':'application/json'})).read()",
        &format!("{endpoint}/human"), &json!({"body": edited, "status": "Queued"}).to_string()
    ]).status().expect("person's edit reaches the endpoint");
    assert!(human.success());
    let mut second = settle("done", "second board settlement");
    second["id"] = json!("other");
    let mut work_note = note("a note beside the second board settlement");
    work_note["id"] = json!("work");
    reply(
        vec![second, work_note],
        "a note beside the second board settlement",
    );
    let current = read();
    assert!(
        current["issues"]["work"]["body"]
            .as_str()
            .is_some_and(|body| body.starts_with("A person's edit above the task.")),
        "{current}"
    );
    assert_eq!(current["issues"]["work"]["status"], "Queued", "{current}");
    world.release("anchor.go");
    world.until("the run to settle", |world| {
        world.run_file(run, "result.json").is_file()
    });
}

/// The `Host` value the adopting host files a follow-up with, under the key and path its
/// `followups` source projects onto the board.
const FOLLOW_UP_HOST: &str = "build-box-7.example";

/// Every board-field write in `requests` to one item, in order: the field's id and the value
/// written, `Value::Null` for a clear. The batched field-update document is refused by the
/// endpoint, so a write the store batched fails the journey rather than passing unread here.
fn field_writes(requests: &[Value], item: &str) -> Vec<(String, Value)> {
    let mut writes = Vec::new();
    for request in requests {
        let query = request["query"].as_str().unwrap_or_default();
        let variables = &request["variables"];
        let inputs: Vec<(&Value, bool)> = if query.contains("updateProjectV2ItemFieldValue(") {
            vec![(&variables["input"], false)]
        } else if query.contains("clearProjectV2ItemFieldValue(") {
            vec![(&variables["input"], true)]
        } else {
            Vec::new()
        };
        for (input, clear) in inputs {
            if input["itemId"] == format!("ITEM-{item}") {
                let value = if clear {
                    Value::Null
                } else {
                    input["value"].clone()
                };
                writes.push((
                    input["fieldId"].as_str().unwrap_or_default().to_owned(),
                    value,
                ));
            }
        }
    }
    writes
}

fn body_writes(requests: &[Value], issue: &str) -> Vec<String> {
    requests
        .iter()
        .filter(|request| {
            request["query"]
                .as_str()
                .is_some_and(|query| query.contains("updateIssue("))
                && request["variables"]["input"]["id"] == issue
        })
        .filter_map(|request| {
            request["variables"]["input"]["body"]
                .as_str()
                .map(str::to_owned)
        })
        .collect()
}

/// A plan held on a GitHub board whose source projects `orchestrator.follow-up.host` onto the
/// board's `Host` text field — the `metadata_fields` entry the adopting host's `followups` source
/// ships — is read by the engine without refusal, and settled through it. Each settlement's
/// write-back reaches its own item through the linked store, and neither writes `Host`: the field
/// follows the value only when a write changes it, and a settlement changes no
/// `orchestrator.follow-up` — the copy that files a follow-up is what puts it there. The log's
/// reader is shown able to see a `Host` write, so its silence is evidence.
#[test]
fn a_github_source_projecting_a_follow_ups_host_is_read_and_settled_without_writing_host() {
    let world = World::new("github-host-field")
        .with_env("ONEPIPELINE_LOOPBACK_BOARD_TOKEN", "loopback-token");
    world.script("anchor.wait", "hold");
    let served = GitHubEndpoint::serve(
        &world,
        &json!({"work": {"orchestrator.follow-up": {"host": FOLLOW_UP_HOST}}}),
    );
    let launch = world.root.join("github-launch");
    std::fs::create_dir_all(&launch).expect("launch directory");
    std::fs::write(launch.join("onetaskgraph.yaml"), format!(
        "sources:\n  board:\n    plugin: github-projects\n    config:\n      owner: generic\n      project_number: 1\n      token_env: ONEPIPELINE_LOOPBACK_BOARD_TOKEN\n      endpoint: {}/graphql\n      metadata_fields: [{{field: Host, key: orchestrator.follow-up, path: [host]}}]\n      status_mapping:\n        todo: Todo\n        queued: Queued\n        in-progress: In Progress\n        unknown: Needs Attention\n        done: Done\n        cancelled: Canceled\n",
        served.url
    )).expect("store configuration");
    let started = from_the_launch_directory(&world, &launch, &["start", "board:plan", "--detach"]);
    world.run_on(started, "start --detach").exited(0);
    let run = "github-edits";
    world.until("the launch projections", |_| {
        let state = served.state();
        state["issues"]["anchor"]["status"] == "In Progress"
            && ["work", "other"]
                .iter()
                .all(|id| state["issues"][id]["status"] == "Queued")
    });
    world.until("the launch projection to finish", |world| {
        projection_completed_after(world, run, 0, "anchor")
    });
    let requests = || {
        served.state()["requests"]
            .as_array()
            .expect("a request log")
            .clone()
    };
    let settled = |id: &str| -> (String, Vec<Value>) {
        let sent = requests().len();
        let before = projection_records(&world, run).len();
        let evidence = format!("{id} settled on the board");
        let mut command = settle("done", &evidence);
        command["id"] = json!(id);
        world
            .run_with_stdin(
                &["reply", run],
                &json!({"version": 2, "commands": [command]}).to_string(),
            )
            .exited(0);
        world.until("the settlement to land", |_| {
            let state = served.state();
            state["issues"][id]["status"] == "Done"
                && state["issues"][id]["body"]
                    .as_str()
                    .is_some_and(|body| body.contains(&evidence))
        });
        world.until("this settlement's projection record to land", |world| {
            projection_completed_after(world, run, before, id)
        });
        (evidence, requests()[sent..].to_vec())
    };

    for id in ["work", "other"] {
        let (evidence, spent) = settled(id);
        assert_eq!(
            field_writes(&spent, id),
            [("STATUS".to_owned(), json!({"singleSelectOptionId": "Done"}))],
            "{id}'s settlement must move its Status and write no other board field"
        );
        assert!(
            body_writes(&spent, id)
                .iter()
                .any(|body| body.contains(&evidence)),
            "{id}'s settlement evidence never reached its issue: {spent:?}"
        );
    }
    let state = served.state();
    let log = requests();
    for id in ["anchor", "work", "other"] {
        assert!(
            field_writes(&log, id)
                .iter()
                .all(|(field, _)| field != "HOST"),
            "the run wrote {id}'s Host field: {:?}",
            field_writes(&log, id)
        );
        assert_eq!(state["issues"][id]["host"], Value::Null, "{state}");
    }
    assert!(
        state["issues"]["work"]["body"]
            .as_str()
            .is_some_and(|body| body.contains(FOLLOW_UP_HOST)),
        "the follow-up's own host value must survive its settlement: {state}"
    );

    world.release("anchor.go");
    world.until("the run to settle", |world| {
        world.run_file(run, "result.json").is_file()
    });

    // The reader above is not blind to a Host write: one sent as the store sends a lone field
    // write is read back as what it set.
    let wrote = onepipeline_testfakes::profile::process::Command::new("python3").args(["-c", r#"
import json, sys, urllib.request
host = {"projectId": "BOARD", "itemId": "ITEM-other", "fieldId": "HOST", "value": {"text": sys.argv[2]}}
query = "mutation($input:UpdateProjectV2ItemFieldValueInput!){updateProjectV2ItemFieldValue(input:$input){projectV2Item{id}}}"
body = json.dumps({"query": query, "variables": {"input": host}}).encode()
urllib.request.urlopen(urllib.request.Request(sys.argv[1] + "/graphql", data=body)).read()
"#, &served.url, FOLLOW_UP_HOST]).status().expect("the Host write reaches the endpoint");
    assert!(wrote.success());
    assert_eq!(
        field_writes(&requests(), "other").last(),
        Some(&("HOST".to_owned(), json!({"text": FOLLOW_UP_HOST})))
    );
    assert_eq!(served.state()["issues"]["other"]["host"], FOLLOW_UP_HOST);
}

/// A run whose home is a Linear project marks that project `done` once its one node has settled
/// and the run reached `SETTLED`: one `projectUpdate` carrying only `statusId`, the workspace's
/// status the per-kind mapping gives a project's `done`, after which nothing more is written —
/// no member project, and no issue beyond the settlement — and one `home-status` record.
#[test]
fn a_settled_run_marks_its_linear_home_done_with_one_status_write() {
    let name = "linear-home";
    let world = World::new(name).with_env(KEY_ENV, "a-loopback-key");
    let linear = Linear::serve(
        STATES,
        STATUSES,
        name,
        &described(
            "",
            &json!({
                "onepipeline.schema_version": onepipeline::plan::PLAN_SCHEMA_VERSION,
                "onepipeline.concurrency": 1,
                "onepipeline.goal": {"text": format!("Deliver {name}")},
            }),
        ),
        "In Progress",
    );
    let only = linear.file(
        "chore: only",
        &described(
            &task_text("only"),
            &json!({"onepipeline.id": "only", "onepipeline.persona": "engineer"}),
        ),
        "Todo",
    );
    let launch = world.root.join("launch-directory");
    std::fs::create_dir_all(&launch).expect("a launch directory");
    std::fs::write(launch.join("onetaskgraph.yaml"), configuration(&linear))
        .expect("the launch directory's store configuration");
    let project = format!("{SOURCE}:{PROJECT}");
    let start = from_the_launch_directory(&world, &launch, &["start", &project, "--detach"]);
    world.run_on(start, "start --detach").exited(0);
    world.until("the run to settle and record its home", |world| {
        !world.events_of(name, "home-status").is_empty()
            && !world.events_of(name, "driver-exited").is_empty()
    });

    // So a failure names the write that left the status it saw.
    let status_writes: Vec<(usize, Option<String>)> = linear
        .log()
        .iter()
        .enumerate()
        .filter(|(_, request)| {
            request.operation == Operation::IssueUpdate && request.variables["id"] == only.as_str()
        })
        .filter_map(|(at, request)| {
            request.variables["input"]["stateId"]
                .as_str()
                .map(|state| (at, linear.state_named(state)))
        })
        .collect();
    assert_eq!(
        linear.state_of(&only),
        "Done",
        "the issue's status writes, as (request, state set), the last of which left the status seen: {status_writes:?}. A projection's write comes from writeback::worker -> writeback::project -> Engine::copy -> Linear IssueUpdate, and a landing's closure from writeback::closer; the journal says which ran. Requests name each operation and its input: {:#?}\nprojections: {}\njournal: {:#?}",
        linear.log(),
        std::fs::read_to_string(world.run_file(name, "writeback-projections.jsonl"))
            .unwrap_or_default(),
        world.journal(name),
    );
    assert_eq!(linear.project_status(), "Completed");
    let log = linear.log();
    let written: Vec<usize> = log
        .iter()
        .enumerate()
        .filter(|(_, request)| {
            request.operation == Operation::ProjectUpdate
                && request.variables["input"].get("statusId").is_some()
        })
        .map(|(at, _)| at)
        .collect();
    assert_eq!(written.len(), 1, "{log:#?}");
    assert_eq!(
        log[written[0]].variables,
        json!({"id": PROJECT, "input": {"statusId": linear.status_id("Completed")}})
    );
    for request in &log[written[0] + 1..] {
        assert!(
            !matches!(
                request.operation,
                Operation::IssueUpdate | Operation::ProjectUpdate
            ),
            "the run wrote Linear after its home: {request:#?}"
        );
    }
    let homes = world.events_of(name, "home-status");
    assert_eq!(homes.len(), 1, "{homes:#?}");
    assert_eq!(
        homes[0]["payload"],
        json!({
            "project": project, "outcome": "written",
            "status": {"category": "done", "name": "Completed"}, "class": null, "reason": null,
        })
    );
    world
        .run(&["results", name])
        .exited(0)
        .out_has(&format!("home {project} — written: Completed"));
}

/// The `metadata_fields` mapping an ai-orchestrator host's Linear source carries for its
/// follow-up tickets, indented as it sits under the source's `config`: each entry shown in an
/// item's collapsed `Fields` section, read from the `orchestrator.follow-up` record.
const FOLLOW_UP_FIELDS: &str = "      metadata_fields:
        - { field: Host, key: orchestrator.follow-up, path: [host] }
        - { field: Owning runs, key: orchestrator.follow-up, path: [runs] }
";

/// A run homed in a Linear project whose source is configured with `metadata_fields`, launched
/// from that configuration with an issue carrying the record those fields read, to its settled
/// end. Answers the world, the loopback, the issue, and the `start` command's own output.
fn launched_with_fields(name: &str, fields: &str) -> (World, Linear, String, crate::harness::Run) {
    let world = World::new(name).with_env(KEY_ENV, "a-loopback-key");
    let linear = Linear::serve(
        STATES,
        STATUSES,
        name,
        &described(
            "",
            &json!({
                "onepipeline.schema_version": onepipeline::plan::PLAN_SCHEMA_VERSION,
                "onepipeline.concurrency": 1,
                "onepipeline.goal": {"text": format!("Deliver {name}")},
            }),
        ),
        "In Progress",
    );
    let only = linear.file(
        "chore: only",
        &described(
            &task_text("only"),
            &json!({
                "onepipeline.id": "only",
                "onepipeline.persona": "engineer",
                "orchestrator.follow-up": {
                    "host": "ai-orchestrator",
                    "runs": ["run-one", "run-two"],
                },
            }),
        ),
        "Todo",
    );
    let launch = world.root.join("launch-directory");
    std::fs::create_dir_all(&launch).expect("a launch directory");
    std::fs::write(
        launch.join("onetaskgraph.yaml"),
        format!("{}{fields}", configuration(&linear)),
    )
    .expect("the launch directory's store configuration");
    let project = format!("{SOURCE}:{PROJECT}");
    let start = from_the_launch_directory(&world, &launch, &["start", &project, "--detach"]);
    let started = world.run_on(start, "start --detach");
    (world, linear, only, started)
}

/// A host whose Linear source carries a `metadata_fields` mapping — the configuration an
/// ai-orchestrator host's store writes its follow-up tickets' fields through — launches its plan
/// from that configuration without refusal, and the run settles its one node: the issue moves to
/// `Done`, and the write-back that moved it sent the issue's metadata shown in its collapsed
/// `Fields` section, one line for the host and one per owning run, directly before the collapsed
/// metadata block that stays the record's one home.
#[test]
fn a_linear_source_configured_with_metadata_fields_launches_and_shows_them_on_write_back() {
    let name = "linear-metadata-fields";
    let (world, linear, only, started) = launched_with_fields(name, FOLLOW_UP_FIELDS);
    started.exited(0);
    world.until("the run to settle", |world| {
        world.run_file(name, "result.json").is_file()
    });
    let result = world.run_json(name, "result.json");
    let status = result["nodes"]
        .as_array()
        .expect("nodes")
        .iter()
        .find(|held| held["id"] == "only")
        .map(|held| held["status"].clone());
    assert_eq!(status, Some(json!("done")), "{result}");
    world.until("the settlement to reach Linear", |_| {
        linear.state_of(&only) == "Done"
    });

    let log = linear.log();
    let written: Vec<&str> = log
        .iter()
        .filter(|request| {
            request.operation == Operation::IssueUpdate && request.variables["id"] == only.as_str()
        })
        .filter_map(|request| request.variables["input"]["description"].as_str())
        .collect();
    let last = written
        .last()
        .unwrap_or_else(|| panic!("no write-back sent {only} a description: {log:#?}"));
    assert!(
        !last.contains("<!--"),
        "the write-back's description holds an HTML comment Linear shows as text:\n{last}"
    );
    for shown in [
        "+++ Fields\n",
        "\n\n+++ onetaskgraph metadata\n\n`onetaskgraph.fields`\n\n`",
        "**Host**",
        "ai-orchestrator",
        "**Owning runs**",
        "run-one",
        "run-two",
    ] {
        assert!(
            last.contains(shown),
            "the write-back's description does not show {shown:?}:\n{last}"
        );
    }
    let held = metadata_of(&linear.description_of(&only));
    assert_eq!(
        held["orchestrator.follow-up"],
        json!({"host": "ai-orchestrator", "runs": ["run-one", "run-two"]}),
        "the metadata block no longer holds the follow-up record: {held:?}"
    );
}

/// A `metadata_fields` entry the store cannot stand — one reading a key under the namespace the
/// store reserves — refuses the launch before any run starts, naming the entry, rather than
/// launching a plan whose write-backs would show nothing.
#[test]
fn a_linear_source_with_an_unusable_metadata_fields_entry_refuses_the_launch_naming_it() {
    let name = "linear-metadata-fields-refused";
    let (world, linear, only, refused) = launched_with_fields(
        name,
        "      metadata_fields:\n        - { field: Host, key: onetaskgraph.host }\n",
    );
    assert_ne!(
        refused.code, 0,
        "a launch over an unusable entry started:\n{}",
        refused.stdout
    );
    let said = format!("{}{}", refused.stdout, refused.stderr);
    assert!(
        said.contains("metadata_fields[0]"),
        "the refusal does not name the entry:\n{said}"
    );
    assert!(
        !world.run_file(name, "result.json").is_file(),
        "a refused launch left a run behind"
    );
    assert_eq!(linear.state_of(&only), "Todo", "{:#?}", linear.log());
}

/// A live edit creates a public view from a private Linear home, and the home records it in
/// its public projection map. The home is read back as Linear stored it, so this path writes
/// no rewritten content and does not reach onetaskgraph #3781's follow-up write; the copy
/// journey after it does.
#[test]
fn a_private_linear_home_keeps_public_projections_after_a_live_add() {
    let name = "linear-private-projections";
    let (world, _private, _public) = crate::publication_boundary::mixed_world(name);
    let onevcs = crate::harness::onevcs_binary()
        .to_string_lossy()
        .into_owned();
    let world = world
        .with_env(KEY_ENV, "a-loopback-key")
        .with_env(
            "ONETASKGRAPH_WRITE_POLICY__CHECK_COMMAND",
            &format!("{onevcs},boundary,check,--destination,public,--input,-"),
        )
        .with_env(
            "ONETASKGRAPH_WRITE_POLICY__VISIBILITY_COMMAND",
            &format!("{onevcs},boundary,inspect,--input,-,--json"),
        );
    world.script("anchor.wait", "hold");
    let linear = Linear::serve(
        &every_mapped_state(),
        STATUSES,
        name,
        &described(
            "## Plan\n- Keep this home private.",
            &json!({
                "onetaskgraph.classification": "private",
                "onepipeline.schema_version": onepipeline::plan::PLAN_SCHEMA_VERSION,
                "onepipeline.concurrency": 1,
                "onepipeline.goal": {"text": "Deliver the plan"},
            }),
        ),
        "Planned",
    );
    linear.file(
        "chore: anchor",
        &described(
            &task_text("anchor"),
            &json!({"onepipeline.id": "anchor", "onepipeline.persona": "engineer",
            "onetaskgraph.classification": "private"}),
        ),
        "Todo",
    );
    let launch = world.root.join("launch-directory");
    let views = world.root.join("views-store");
    std::fs::create_dir_all(&launch).unwrap();
    std::fs::create_dir_all(&views).unwrap();
    let config = configuration(&linear).replacen("    plugin: linear", "    visibility: private\n    routes:\n      - to: views\n        repositories: [github.com/owner/library]\n    plugin: linear", 1);
    std::fs::write(launch.join("onetaskgraph.yaml"), format!(
        "{config}  views:\n    plugin: local-md\n    visibility: public\n    config:\n      root: {views:?}\n"
    )).unwrap();
    let project = format!("{SOURCE}:{PROJECT}");
    let start = from_the_launch_directory(&world, &launch, &["start", &project, "--detach"]);
    world.run_on(start, "start private Linear home").exited(0);
    world.until("the anchor to dispatch", |world| {
        !world.events_of(name, "node-dispatched").is_empty()
    });
    let mut node = crate::harness::agent("examples", &[]);
    node["repo"] = json!("github.com/owner/library");
    node["classification"] = json!("public");
    node["parked"] = json!(true);
    world
        .run_with_stdin(
            &["reply", name],
            &json!({"version": 3,
        "commands": [{"op": "add", "node": node}]})
            .to_string(),
        )
        .exited(0);
    world.until("the live addition's write-back to finish", |world| {
        projection_records(world, name).iter().any(|record| {
            record["outcome"] == "projected" && record.to_string().contains("examples")
        })
    });
    let home = linear.project_content();
    let metadata = metadata_of(&home);
    let map = metadata
        .get("onetaskgraph.public_projections")
        .unwrap_or_else(|| {
            panic!(
                "no public projections in {home}; records: {:?}; requests: {:?}",
                projection_records(&world, name),
                linear.log()
            )
        });
    assert_eq!(map["schema_version"], 1, "{home}");
    let tasks = map["tasks"]
        .as_array()
        .expect("the private home's public projections");
    assert_eq!(tasks.len(), 1, "{home}");
    assert!(
        tasks[0]["task"].as_str().unwrap().starts_with("tracker:"),
        "{home}"
    );
    let projection = tasks[0]["projection"].as_str().unwrap();
    let native = projection
        .strip_prefix("views:")
        .expect("a public view in views");
    let view = std::fs::read_to_string(views.join("tasks").join(format!("{native}.md")))
        .expect("the recorded public projection exists");
    assert!(view.contains("examples"), "{view}");
    let canonical = linear
        .issues()
        .into_iter()
        .find(|(_, _, description)| metadata_of(description)["onepipeline.id"] == "examples")
        .expect("the new task exists canonically in Linear");
    assert_eq!(
        tasks[0]["task"],
        format!("{SOURCE}:{}", canonical.0),
        "{home}"
    );
    assert!(home.contains("* Keep this home private."), "{home}");
    let held = world.run_json(name, "writeback-landed.json");
    assert!(held["items"].get("examples").is_some(), "{held}");
    world.release("anchor.go");
}

/// A mixed plan whose private home's Markdown Linear rewrites is copied into a private Linear
/// source through the full copy of the store this crate links — the entry point the engine's own
/// copies call. Its public task is projected into a public view while the home is filed, so the
/// home's projection map is written after the home was created, and Linear's rewrite of the home
/// makes the store write it once more to record what Linear holds: that follow-up write keeps the
/// map (onetaskgraph #3781). The engine's own write-back never hands Linear a home it has not
/// already read back as Linear stored it, so this seam stands in for its path.
#[test]
fn a_private_linear_home_copied_through_the_linked_store_keeps_its_public_projections() {
    let (world, _private, _public) =
        crate::publication_boundary::mixed_world("linear-private-projections-copy");
    let onevcs = crate::harness::onevcs_binary()
        .to_string_lossy()
        .into_owned();
    let draft = world.root.join("draft-store");
    let views = world.root.join("views-store");
    std::fs::create_dir_all(&views).unwrap();
    let world = world
        .with_env("ONETASKGRAPH_SOURCES__DRAFT__PLUGIN", "local-md")
        .with_env("ONETASKGRAPH_SOURCES__DRAFT__VISIBILITY", "private")
        .with_env(
            "ONETASKGRAPH_SOURCES__DRAFT__CONFIG__ROOT",
            &draft.to_string_lossy(),
        )
        .with_env(
            "ONETASKGRAPH_WRITE_POLICY__CHECK_COMMAND",
            &format!("{onevcs},boundary,check,--destination,public,--input,-"),
        )
        .with_env(
            "ONETASKGRAPH_WRITE_POLICY__VISIBILITY_COMMAND",
            &format!("{onevcs},boundary,inspect,--input,-,--json"),
        );
    let linear = Linear::serve_empty(&every_mapped_state(), STATUSES);
    let config = configuration(&linear).replacen(
        "    plugin: linear",
        "    visibility: private\n    routes:\n      - to: views\n        repositories: \
         [github.com/owner/library]\n    plugin: linear",
        1,
    );
    std::fs::write(
        world.root.join("onetaskgraph.yaml"),
        format!(
            "{config}  views:\n    plugin: local-md\n    visibility: public\n    config:\n      \
             root: {views:?}\n"
        ),
    )
    .unwrap();

    // The draft: a parked private task in the private repository homes the plan privately, and
    // a public task in the public repository is routed to the public view. The home's body is a
    // bullet list, which Linear stores as `* ` bullets.
    let mut inner = crate::publication_boundary::producer("inner", &[]);
    inner["repo"] = json!("github.com/owner/service");
    inner["classification"] = json!("private");
    inner["parked"] = json!(true);
    let mut examples = crate::publication_boundary::public("examples", &[]);
    examples["repo"] = json!("github.com/owner/library");
    let plan = crate::publication_boundary::mixed_plan("copied", vec![inner, examples], vec![]);
    let drafted = world.plan_in(&draft, "copied", &plan);
    let identifier = drafted
        .strip_prefix(&format!("{STORE_SOURCE}:"))
        .expect("a project of the draft root")
        .to_owned();
    let home = draft.join("projects").join(format!("{identifier}.md"));
    let mut held = std::fs::read_to_string(&home).unwrap();
    held.push_str("## Plan\n- Keep this home private.\n");
    std::fs::write(&home, held).unwrap();

    let item = crate::harness::global(&format!("draft:{identifier}"));
    let report = world.on_onevcs(|| {
        world.store_call_with(&[(KEY_ENV, "a-loopback-key")], |engine| async move {
            engine
                .copy(&onetaskgraph_core::CopyRequest {
                    items: onetaskgraph_core::CopyItems::new(vec![item]).expect("one item"),
                    scope: onetaskgraph_core::CopyScope::Projects {
                        tasks: true,
                        documents: false,
                    },
                    destination: onetaskgraph_plugin_api::SourceName::new(SOURCE)
                        .expect("a source name"),
                    status_policy: onetaskgraph_core::StatusPolicy::Source,
                    target_task: None,
                    into: None,
                    match_by: None,
                    recreate: false,
                    create: false,
                    dry_run: false,
                    comments: false,
                    no_link: false,
                    expect: None,
                    statuses: Vec::new(),
                    conditions: onetaskgraph_core::CopyConditions::default(),
                })
                .await
                .unwrap_or_else(|error| panic!("the linked store copies the plan: {error}"))
        })
    });
    assert!(!report.items.is_empty(), "{report:?}");

    // Linear rewrote the home, so the store wrote it again after the map was recorded.
    let home = linear.project_content();
    assert!(home.contains("* Keep this home private."), "{home}");
    let updates = linear
        .log()
        .iter()
        .filter(|request| request.operation == Operation::ProjectUpdate)
        .count();
    assert!(updates >= 2, "{:#?}", linear.log());
    let map = metadata_of(&home)
        .get("onetaskgraph.public_projections")
        .cloned()
        .unwrap_or_else(|| {
            panic!(
                "no public projections in {home}; requests: {:#?}",
                linear.log()
            )
        });
    assert_eq!(map["schema_version"], 1, "{home}");
    let tasks = map["tasks"]
        .as_array()
        .expect("the home's public projections");
    assert_eq!(tasks.len(), 1, "{home}");
    let canonical = linear
        .issues()
        .into_iter()
        .find(|(_, _, description)| metadata_of(description)["onepipeline.id"] == "examples")
        .expect("the public task is canonical in Linear");
    assert_eq!(
        tasks[0]["task"],
        format!("{SOURCE}:{}", canonical.0),
        "{home}"
    );
    let native = tasks[0]["projection"]
        .as_str()
        .and_then(|projection| projection.strip_prefix("views:"))
        .expect("a public view in views");
    let view = std::fs::read_to_string(views.join("tasks").join(format!("{native}.md")))
        .expect("the recorded public projection exists");
    assert!(view.contains("examples"), "{view}");
}

// llmlint: ignore-end[expensive_tests_stay_behind_their_own_edge]

/// Same-record sections stay on their own record when a private Linear home projects public work
/// to GitHub: a fragment alone as dispatched, and the public issue's own URL on the board, the one
/// form that scrolls when it is clicked inside that issue.
// llmlint: ignore[expensive_tests_stay_behind_their_own_edge] this single compiled-CLI journey composes taskgraph reads, store copy, driver dispatch and write-back across Linear and GitHub, so the existing e2e crate is its narrowest code edge, as for the hosted-source journeys above; measured at 3.72 seconds.
#[test]
fn a_private_linear_home_keeps_section_links_on_their_record_in_dispatch_and_on_the_public_board() {
    let name = "linear-private-sections";
    let (world, _private, _public) = crate::publication_boundary::mixed_world(name);
    let onevcs = crate::harness::onevcs_binary()
        .to_string_lossy()
        .into_owned();
    let world = world
        .with_env(KEY_ENV, "loopback-key")
        .with_env("ONETASKGRAPH_SOURCES__PLANS__VISIBILITY", "private")
        .with_env("ONEPIPELINE_LOOPBACK_BOARD_TOKEN", "loopback-token")
        .with_env(
            "ONETASKGRAPH_WRITE_POLICY__CHECK_COMMAND",
            &format!("{onevcs},boundary,check,--destination,public,--input,-"),
        )
        .with_env(
            "ONETASKGRAPH_WRITE_POLICY__VISIBILITY_COMMAND",
            &format!("{onevcs},boundary,inspect,--input,-,--json"),
        );
    world.script("examples.wait", "hold");
    let linear = Linear::serve_empty(&every_mapped_state(), STATUSES);
    let body = "## What\nShip examples.\n\nRead [the budget](#budget-details).\n\n## Budget details\nUse one request.\n\n## Why\nKeep links private.\n\n## Acceptance criteria\n- The examples ship.";
    let github = crate::private_github_home::GitHub::serve(
        &world,
        &json!({
            "owner": "owner", "repositories": {"owner/library": "public"},
            "boards": {"2": {"public": true}}, "issues": []
        }),
    );
    let launch = world.root.clone();
    let config = configuration(&linear).replacen("    plugin: linear",
        "    visibility: private\n    routes:\n      - to: site\n        repositories: [github.com/owner/library]\n    plugin: linear", 1);
    std::fs::write(launch.join("onetaskgraph.yaml"), format!(
        "{config}  site:\n    plugin: github-projects\n    visibility: public\n    config:\n      owner: owner\n      project_number: 2\n      repository: owner/library\n      token_env: ONEPIPELINE_LOOPBACK_BOARD_TOKEN\n      endpoint: {}\n      status_mapping:\n        todo: Todo\n        queued: Queued\n        in-progress: In Progress\n        unknown: Needs Attention\n        done: Done\n        cancelled: Canceled\n", github.board(2))).unwrap();
    let mut anchor = crate::harness::agent("anchor", &[]);
    anchor["repo"] = json!("github.com/owner/service");
    anchor["classification"] = json!("private");
    anchor["parked"] = json!(true);
    anchor["title"] = json!("chore: anchor");
    let mut node = crate::harness::agent("examples", &[]);
    node["repo"] = json!("github.com/owner/library");
    node["classification"] = json!("public");
    node["task"] = json!(body);
    node["title"] = json!("fix: examples");
    let plan = crate::publication_boundary::mixed_plan(name, vec![anchor, node], vec![]);
    let draft = world.plan(name, &plan);
    let item = crate::harness::global(&draft);
    // The host files its draft through the real store before launching the canonical plan.
    // The store owns Linear's section rendering, including its fallback without a heading id.
    world.on_onevcs(|| {
        world.store_call_with(
            &[
                (KEY_ENV, "loopback-key"),
                ("ONEPIPELINE_LOOPBACK_BOARD_TOKEN", "loopback-token"),
            ],
            |engine| async move {
                engine
                    .copy(&onetaskgraph_core::CopyRequest {
                        items: onetaskgraph_core::CopyItems::new(vec![item]).expect("one draft"),
                        scope: onetaskgraph_core::CopyScope::Projects {
                            tasks: true,
                            documents: false,
                        },
                        destination: onetaskgraph_plugin_api::SourceName::new(SOURCE).unwrap(),
                        status_policy: onetaskgraph_core::StatusPolicy::Source,
                        target_task: None,
                        into: None,
                        match_by: None,
                        recreate: false,
                        create: false,
                        dry_run: false,
                        comments: false,
                        no_link: false,
                        expect: None,
                        statuses: Vec::new(),
                        conditions: onetaskgraph_core::CopyConditions::default(),
                    })
                    .await
                    .expect("the linked store files the plan in private Linear")
            },
        )
    });
    let canonical = linear
        .issues()
        .into_iter()
        .find(|(_, _, description)| metadata_of(description)["onepipeline.id"] == "examples")
        .expect("the public task has a private canonical record")
        .0;
    let start = from_the_launch_directory(
        &world,
        &launch,
        &[
            "start",
            &format!("{SOURCE}:{}", linear.project_id()),
            "--detach",
        ],
    );
    world
        .run_on(start, "start copied private Linear sections")
        .exited(0);
    world.until("public GitHub projection", |_| {
        github.state()["issues"]
            .as_object()
            .unwrap()
            .values()
            .any(|issue| {
                issue["body"]
                    .as_str()
                    .is_some_and(|body| body.contains("Ship examples."))
            })
    });
    world.until("public task to dispatch", |world| {
        !crate::publication_boundary::tasks_of(world, "examples").is_empty()
    });
    let tasks = crate::publication_boundary::tasks_of(&world, "examples");
    let dispatched = tasks.last().unwrap();
    assert!(
        dispatched.contains("[the budget](#budget-details)"),
        "{dispatched}"
    );
    world.until("the engine write-back to land", |world| {
        projection_records(world, name)
            .iter()
            .any(|record| record["outcome"] == "projected")
    });
    let state = github.state();
    let (public, number) = state["boards"]["2"]["items"]
        .as_array()
        .expect("the public board has items")
        .iter()
        .find_map(|item| {
            let issue = state["items"][item.as_str()?]["content"].as_str()?;
            let body = state["issues"][issue]["body"].as_str()?;
            body.contains("Ship examples.")
                .then_some((body, state["issues"][issue]["number"].as_u64()?))
        })
        .unwrap();
    assert!(
        public.contains(&format!(
            "[the budget](https://www.github.com/owner/library/issues/{number}#user-content-budget-details)"
        )),
        "{public}"
    );
    for text in [dispatched.as_str(), public] {
        assert!(
            !text.contains(&canonical),
            "private canonical id leaked: {text}"
        );
        assert!(!text.contains("linear.app"), "private URL leaked: {text}");
        assert!(
            !text.contains(&format!("{SOURCE}:")),
            "private source leaked: {text}"
        );
    }
    world.release("examples.go");
}
