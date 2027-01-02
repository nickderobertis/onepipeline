//! Adoption: when a node launches relative to its dependencies' **releases**.
//!
//! Every journey here drives the real repository side. `onevcs` is a library this
//! crate calls, so nothing substitutes what a publication did, what a release
//! probe answered, or what an acknowledgement recorded: the probe is a real
//! script committed into a real repository and run as a real subprocess, and the
//! human step is the sibling's own `acknowledge` operation, called the way a
//! person's `onevcs release acknowledge` calls it.
//!
//! The three behaviours, one journey each: a plan naming neither field behaving
//! exactly as it did before there were fields, a fast-adoption node receiving its
//! reference block and then its arrival note, and a published-adoption node held
//! and then started when its dependency's release answers. A fourth drives the
//! two release **styles** side by side, and proves the only differences between
//! them are where the readiness answer comes from and what is reported.
//!
//! Three more are about the **record of a release** rather than about when a node
//! starts: the sibling's three release kinds reaching this run's store through
//! the one reader and the one address this crate has — a session token — a launch
//! filter keeping them out again, and a host that releases nothing holding the
//! store it always held.

// llmlint: ignore-file[e2e_not_mocked] the crate under test is driven as a real compiled
// binary, and the sibling these journeys are about — `onevcs` — is the real library, over
// real git, a real origin on disk, a real probe subprocess, and its own real acknowledge
// operation. `oneagentgraph` is substituted at its subprocess boundary so a journey states
// a dispatch outcome rather than paying for a model turn. `harness.rs` carries the same
// suppression and the full rationale.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::harness::{
    a_parked_run_is_read_as_driven, a_watch_armed_active_outlasts_the_run_turning_parked, agent,
    awaiting, counts, end_driver, human, lifecycle, plan_of, project_id, reporting, rows,
    until_parked, Counts, Repository, ScheduledWait, World, LOOP_STATS_ENV, REFUSED,
};
use crate::run_end_hooks::{hook, invocations, records, HOOK_TIMEOUT, RECORD_ENV};
use oneagentgraph::event::{session_label, SESSION_LABEL};
use onepipeline::plan::CROSS_REPO_REFERENCES_HEADING;
use serde_json::{json, Value};

/// The repository the *dependency* lands in, which is the one that releases.
const ENGINE: &str = "engine";

/// A release-targets document declaring one automated target for the engine
/// repository, answered by the probe the journey committed into it.
fn automated(script: &str) -> String {
    document(script, "")
}

/// The same document, with the engine's target declaring **what a consumer does**
/// when a release of it arrives.
///
/// Producer knowledge, and the whole point of the templated form: the pinning rule
/// lives in the repository that knows it rather than in a sentence its consumers'
/// engine composes for them. It guards on `version` because a consumer meets it at
/// two moments — before the release, pinned to a branch, and after it — and the
/// producer writes one template for both.
fn instructed(script: &str) -> String {
    format!(
        "{}\x20     adoption_instructions: \"{INSTRUCTION}\"\ndefault:\n\x20 adoption: fast\n",
        repositories(script)
    )
}

/// What the engine repository states about adopting its crate.
const INSTRUCTION: &str = "{% if version %}Raise the engine pin in [workspace.dependencies] to \
                           {{ version }}, not the twelve pins below it.{% else %}Pin engine by \
                           git at {{ branch }} until the release arrives.{% endif %}";

const SHARED_INSTRUCTION: &str = "Refresh the workspace lockfile.";

/// The same, plus a **human-step** target beside the automated one — a target no
/// probe can answer, whose version is whatever a person records afterwards.
fn both_styles(script: &str) -> String {
    document(
        script,
        &format!("    - name: wheel\n      style: human-step\n      action: \"{ACTION}\""),
    )
}

/// This host's release-targets document: what the engine repository releases, and
/// what every other repository adopts.
///
/// Written at the one conventional path under the state root, which is the only
/// place `onevcs` looks — deliberately not reachable through a key on the
/// registry, because every build already in the field refuses a key it does not
/// know and the first host to configure a release target would stop them all.
fn document(script: &str, extra: &str) -> String {
    let extra: String = extra.lines().map(|line| format!("{line}\n")).collect();
    format!(
        "{}{extra}default:\n\x20 adoption: fast\n",
        repositories(script)
    )
}

/// The same document, plus a **second** repository that releases: a journey about
/// a node awaiting more than one release needs two things to await.
fn two_that_release(engine: &str, other_alias: &str, other: &str) -> String {
    format!(
        "{}\x20 - match: {{host: github.com, owner: owner, name: {other_alias}}}\n\
         \x20   default_target: crate\n\
         \x20   targets:\n\
         \x20   - name: crate\n\
         \x20     style: automated\n\
         \x20     probe: {{script: {other}, timeout_seconds: 30}}\n\
         default:\n\x20 adoption: fast\n",
        repositories(engine),
    )
}

/// The same two-repository document, with **each** target declaring its own
/// instruction.
///
/// The second is written in the two-layer `{% extends "producer" %}` form
/// `onevcs` documents on the declaration and this build does not register, so it
/// is a template this host cannot finish rendering — which falls back to the
/// engine's own default rather than failing a dispatch over the sentence under a
/// table.
fn two_that_instruct(engine: &str, other_alias: &str, other: &str) -> String {
    format!(
        "{}\x20     adoption_instructions: \"{INSTRUCTION}\"\n\
         \x20 - match: {{host: github.com, owner: owner, name: {other_alias}}}\n\
         \x20   default_target: crate\n\
         \x20   targets:\n\
         \x20   - name: crate\n\
         \x20     style: automated\n\
         \x20     probe: {{script: {other}, timeout_seconds: 30}}\n\
         \x20     adoption_instructions: '{{% extends \"producer\" %}}'\n\
         default:\n\x20 adoption: fast\n",
        repositories(engine),
    )
}

/// Two releasing repositories that state the same instruction.
fn two_that_share_instruction(engine: &str, other_alias: &str, other: &str) -> String {
    format!(
        "{}\x20     adoption_instructions: \"{SHARED_INSTRUCTION}\"\n\
         \x20 - match: {{host: github.com, owner: owner, name: {other_alias}}}\n\
         \x20   default_target: crate\n\
         \x20   targets:\n\
         \x20   - name: crate\n\
         \x20     style: automated\n\
         \x20     probe: {{script: {other}, timeout_seconds: 30}}\n\
         \x20     adoption_instructions: \"{SHARED_INSTRUCTION}\"\n\
         default:\n\x20 adoption: fast\n",
        repositories(engine),
    )
}

/// The document's version and its one rule for the engine repository, up to but
/// not including whatever a journey states after them.
fn repositories(script: &str) -> String {
    format!(
        "version: 1\n\
         repositories:\n\
         \x20 - match: {{host: github.com, owner: owner, name: engine}}\n\
         \x20   default_target: crate\n\
         \x20   targets:\n\
         \x20   - name: crate\n\
         \x20     style: automated\n\
         \x20     probe: {{script: {script}, timeout_seconds: 30}}\n"
    )
}

/// What a person has to do for the human-step target, as the document states it
/// and as every rendering of the wait must carry it.
const ACTION: &str = "build the wheel and upload it to PyPI, then run onevcs release acknowledge";

/// A world with two repositories: the one that releases, and the one whose node
/// depends on it.
///
/// The dependency lands *outside* the consumer's repository, which is the whole
/// condition every behaviour here is keyed to.
pub(crate) fn two_repositories(world: &World) -> (Repository, Repository) {
    let consumer = world.repository("local-direct", &[]);
    let engine = world.extra_repository(ENGINE);
    (engine, consumer)
}

/// The consumer node: a lifecycle node in the *other* repository, depending on
/// the engine node.
pub(crate) fn consumer(adoption: Option<&str>) -> Value {
    let mut node = lifecycle("consumer", &["engine"]);
    if let Some(adoption) = adoption {
        node["adoption"] = json!(adoption);
    }
    node
}

/// Give a node the release targets it consumes, publishing through a change
/// request.
///
/// These worlds publish `local-direct` by default, where a `fast` node that
/// finishes before its release is held unlanded on its origin as
/// `complete-but-held` and lands on the release. The journeys that use this are
/// about what a held draft change request does instead — its reason, its lift —
/// so the node states a change-* policy of its own, as a planner writing one for
/// such a repository may.
fn consumes_publishing_a_change(node: &mut Value, targets: Value) {
    node["consumes"] = targets;
    node["merge_policy"] = json!("change-open");
}

/// The engine node: a lifecycle node in the repository that releases.
pub(crate) fn engine() -> Value {
    let mut node = lifecycle(ENGINE, &[]);
    node["repo"] = json!(ENGINE);
    node
}

/// Say what the probe answers from now on.
///
/// Whole or not at all, because the probe reads this file while a journey writes
/// it: a plain write truncates and then fills, and a probe that opens it in
/// between finds it there and holding nothing — which is neither the answer just
/// given nor the absent file that means no release. A rename is one step to every
/// reader, so a probe run gets the answer before or the answer after and never
/// half of either.
pub(crate) fn releases_at(answer: &Path, version: &str) {
    // Written whole, under a name no probe reads, and then moved onto the one
    // every probe does: what this avoids is a *reader* seeing half an answer, so
    // the file here is the complete one and the rename is the single step.
    let whole = answer.with_extension("next");
    std::fs::write(&whole, format!("{version}\n")).expect("the probe's answer is written");
    // Replacing a file another process holds open is refused rather than queued on
    // one of the two platforms this suite runs on, and a probe here opens this one
    // every poll. So the replacement is retried for longer than a probe run can
    // hold it, and says which file it could not replace if it never gets in.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    loop {
        match std::fs::rename(&whole, answer) {
            Ok(()) => return,
            Err(failure) if std::time::Instant::now() >= deadline => panic!(
                "the probe's answer {} could not replace the one before it: {failure}",
                answer.display()
            ),
            Err(_) => {
                onepipeline_testfakes::profile::thread::sleep(std::time::Duration::from_millis(20))
            }
        }
    }
}

/// The three kinds this crate emits reach a planner through the **shipped
/// profile with no filter change**, and the sibling's own relayed kind is in the
/// store beside them.
///
/// Two halves of one promise, and they are different halves. `release-wait`,
/// `release-arrived`, and `release-adopted` are this crate's own, so the shipped
/// `planner` profile — `include: [{source: pipeline}]` — admits them without
/// anybody editing a filter. `release-probed` is `onevcs`'s, so the same profile
/// leaves it out exactly as it leaves out every other sibling kind, and an
/// unfiltered read is where it is seen.
#[test]
fn the_three_release_kinds_reach_a_planner_through_the_shipped_profile() {
    let world = watching("adoption-profile");
    world.write_graphs();
    let (engine_repo, _consumer) = two_repositories(&world);
    let waiting_repo = world.extra_repository("tool");
    let (script, answer) = world.probe_in(&engine_repo, ENGINE);
    world.releases(&both_styles(&script));
    releases_at(&answer, "0.1.0");

    // One fast node, to be told when the release arrives, and one published node
    // awaiting the human-step target nobody will acknowledge, so its wait is
    // raised while the other's arrival is reported.
    world.script("consumer.turn-open", "");
    world.script("consumer.wait", "hold");
    let mut waiter = consumer(Some("published"));
    waiter["id"] = json!("waiter");
    waiter["repo"] = json!("tool");
    waiter["title"] = json!("feat: ship waiter");
    consumes_publishing_a_change(&mut waiter, json!({"engine": "wheel"}));
    let run = start(
        &world,
        "adoption-profile",
        vec![engine(), consumer(Some("fast")), waiter],
    );

    world.until("the consumer's turn to open", |world| {
        world
            .events_of(&run, "turn-started")
            .iter()
            .any(|event| event["labels"]["node"] == "consumer")
    });
    releases_at(&answer, "0.2.0");
    for kind in ["release-wait", "release-arrived", "release-adopted"] {
        world.until(&format!("a {kind} to be recorded"), |world| {
            !world.events_of(&run, kind).is_empty()
        });
    }

    // The shipped profile, which is what a reader naming none is given.
    let planner = world.run(&["monitor", &run]);
    planner.exited(0);
    for kind in ["release-wait", "release-arrived", "release-adopted"] {
        assert!(
            planner.stdout.contains(kind),
            "`{kind}` did not reach a planner reading through the shipped profile:\n{}",
            planner.stdout
        );
    }
    assert!(
        !planner.stdout.contains("release-probed"),
        "the planner profile admitted a sibling's kind, so it is not `source: pipeline`:\n{}",
        planner.stdout
    );

    // And the sibling's own kind is in the store, which an unfiltered read shows.
    world
        .run(&["monitor", &run, "--all"])
        .exited(0)
        .out_has("release-probed");

    world.release("consumer.go");
    world.run(&["stop", &run]).exited(0);
    let _ = waiting_repo;
}

/// The sibling's `release-probed` reaches this run's store **exactly as its
/// producer wrote it**.
///
/// Held against the sibling's own copy rather than against a shape restated here:
/// the same envelope is read back through `onevcs`'s own reader, out of the
/// session stream it was written on, and compared field by field with the one in
/// the merged store. The single documented difference is the `node` label, which
/// this crate stamps because the producer cannot know it — and which the contract
/// permits precisely because an enricher never rewrites a key the producer
/// stamped.
#[test]
fn the_siblings_release_probed_is_relayed_exactly_as_its_producer_wrote_it() {
    let world = watching("adoption-relay");
    world.write_graphs();
    let (engine_repo, _consumer) = two_repositories(&world);
    let (script, answer) = world.probe_in(&engine_repo, ENGINE);
    world.releases(&automated(&script));
    releases_at(&answer, "0.1.0");

    let run = start(&world, "adoption-relay", vec![engine()]);
    world.until("the engine to settle", |world| {
        !world.events_of(&run, "node-settled").is_empty()
    });

    // What the producer wrote, read through the producer's own reader.
    let token = session_of(&world, &run, ENGINE);
    let written: Vec<Value> = sibling_stream(&world, &token)
        .into_iter()
        .filter(|event| event["kind"] == "release-probed")
        .collect();
    assert_eq!(
        written.len(),
        1,
        "the publication's baseline capture probed once: {written:?}"
    );

    let relayed = world.events_of(&run, "release-probed");
    assert_eq!(relayed.len(), 1, "{relayed:?}");
    for field in [
        "v",
        "ts",
        "stream",
        "seq",
        "source",
        "kind",
        "phase",
        "payload",
        "artifacts",
    ] {
        assert_eq!(
            relayed[0][field], written[0][field],
            "the relay rewrote `{field}`"
        );
    }
    // It is the *session's* own record, numbered in that stream's series: the
    // publication captured its baselines while the follow was reading it.
    assert_eq!(relayed[0]["stream"], json!(token.0));
    // The one key the relay adds, and the only one: what the producer stamped is
    // still exactly what it stamped.
    assert_eq!(relayed[0]["labels"]["node"], json!("engine"));
    for (key, value) in written[0]["labels"]
        .as_object()
        .expect("the producer stamped labels")
    {
        assert_eq!(
            &relayed[0]["labels"][key], value,
            "the relay rewrote `{key}`"
        );
    }
}

/// The sibling's `release-observed` and `release-acknowledged` reach this run's
/// store, through the **public session reader** and one address this crate
/// already holds.
///
/// Both are recorded on the *identity's* own release record rather than on any
/// session's — a release happens long after the dispatch that produced the work
/// has ended, outside every session, which is why `release-observed` carries the
/// landing commit as the only thing that could correlate it. `onevcs` 0.14.0
/// makes that correlation itself: `EventStream::open_filtered` takes the session
/// token this crate already has and hands back the releases that carried *that
/// session's* landing beside the session's own records. So nothing here — in
/// `src/` or in this file — spells, derives, or knows the name of the second
/// stream, which is what `docs/contract-divergences.md` entry 40 refused to do.
///
/// Both kinds are produced for real: the first by the sibling's own
/// `release status`, the way a person's `onevcs release status` asks, and the
/// second by its own `acknowledge`. And the identity's record is **shared** by
/// every session in that repository, so a stranger's landing is put on it first:
/// what must reach this run is its own landing's releases and only those.
#[test]
fn the_siblings_other_two_release_kinds_reach_this_run_through_the_public_session_reader() {
    let world = watching("adoption-relayed-releases");
    world.write_graphs();
    let (engine_repo, _consumer) = two_repositories(&world);
    let (script, answer) = world.probe_in(&engine_repo, ENGINE);
    world.releases(&both_styles(&script));
    releases_at(&answer, "0.1.0");

    // Somebody else's work in the same repository, landed by a run of its own —
    // a run that is **still going** when this journey reads what it left, held
    // open by a node of its own exactly as the run below is.
    //
    // A finished run is not the same arrangement, and it is not one this journey
    // can be written against. `onevcs` forgets the record of a session whose
    // owner process has gone and whose run root nobody is inside, and the next
    // launch that asks who holds the engine repository — which is the launch of
    // the run below — is what forgets it. That record is what the sibling's
    // own reader resolves a session's landing through, so reading this session
    // after it went would hand back a stream with no releases correlated to it
    // at all: a release that was recorded, and a journey that could only report
    // it as one that never happened.
    let stranger = elsewhere_in_the_engine_repository();
    world.script("keeper.wait", "hold");
    let other_run = start(
        &world,
        "adoption-relayed-stranger",
        vec![stranger, crate::harness::agent("keeper", &[])],
    );
    world.until("the stranger's work to land", |world| {
        world
            .events_of(&other_run, "node-settled")
            .iter()
            .any(|event| event["labels"]["node"] == "stranger")
    });
    let strangers_landing = landing_commit(&world, &other_run, "stranger");
    let strangers_branch = branch_of(&world, &other_run, "stranger");
    let strangers_token = session_of(&world, &other_run, "stranger");

    // The run this journey is about: work that lands, and a node held on a
    // **human-step** release nobody has taken yet — so the run is still going
    // when the releases below happen, which is when they always happen.
    world.script("consumer.turn-open", "");
    world.script("consumer.wait", "hold");
    let mut waiting = consumer(Some("published"));
    consumes_publishing_a_change(&mut waiting, json!({"engine": "wheel"}));
    let run = start(&world, "adoption-relayed-releases", vec![engine(), waiting]);
    world.until("the engine to settle", |world| {
        world
            .events_of(&run, "node-settled")
            .iter()
            .any(|event| event["labels"]["node"] == "engine")
    });
    let token = session_of(&world, &run, ENGINE);
    let landed = branch_of(&world, &run, "engine");
    let landing = landing_commit(&world, &run, "engine");

    // A release the probe can see, asked about both landings: the automated
    // target answers for each, so the identity's record carries one apiece.
    releases_at(&answer, "0.2.0");
    for reference in [&strangers_branch, &landed] {
        let answered = world.on_onevcs(|| {
            onevcs::release_status(reference, None).expect("the sibling answers about the landing")
        });
        // Held where the release is made rather than only where it is read back:
        // every other answer this can give — not landed, not released, a probe
        // that could not answer — leaves the identity's record with nothing on it
        // for this landing, and a journey that noticed that later could only say
        // that a release had not arrived. Here it says which reference was not
        // released and what `onevcs` said instead.
        assert!(
            matches!(answered, onevcs::ReleaseStatus::Released { .. }),
            "the sibling did not read {reference} as released, so nothing recorded a release \
             of that landing: {answered:?}"
        );
    }
    // And the human step somebody records, which is the second kind — and the
    // one that ends the held node's wait.
    world.on_onevcs(|| {
        onevcs::acknowledge_release(
            &landed,
            &"wheel".parse().expect("a target name"),
            "1.0.0",
            false,
        )
        .expect("the release is acknowledged")
    });

    // Wait for both observations, not merely the first one to arrive. The
    // automated target is observed while the probe answers and the human step's
    // when it is acknowledged, and the two reach the run one after the other —
    // so waiting for *a* `release-observed` is satisfied by the crate's and
    // returns while the wheel's is still in flight, which is what the
    // assertions below then read. That is a wait weaker than what it guards,
    // and it failed this journey with `["crate"]` on a loaded host.
    let observed_targets = |world: &World| -> Vec<String> {
        world
            .events_of(&run, "release-observed")
            .iter()
            .filter_map(|event| event["payload"]["target"].as_str().map(str::to_string))
            .collect()
    };
    world.until("both targets' releases to reach the run", |world| {
        let targets = observed_targets(world);
        ["crate", "wheel"]
            .iter()
            .all(|target| targets.iter().any(|seen| seen == target))
            && !world.events_of(&run, "release-acknowledged").is_empty()
    });

    // Read back through the same public reader the run relays through, and held
    // field for field: what is in the store is what the producer wrote, with the
    // context the producer could not know filled in beside it.
    let written = sibling_stream(&world, &token);
    let observed = world.events_of(&run, "release-observed");
    let acknowledged = world.events_of(&run, "release-acknowledged");
    assert_eq!(
        acknowledged.len(),
        1,
        "the human step was acknowledged once: {acknowledged:?}"
    );
    for relayed in observed.iter().chain(&acknowledged) {
        let producers = written
            .iter()
            .find(|event| event["stream"] == relayed["stream"] && event["seq"] == relayed["seq"])
            .unwrap_or_else(|| panic!("the reader does not hand back {relayed:?}"));
        for field in [
            "v",
            "ts",
            "stream",
            "seq",
            "source",
            "kind",
            "phase",
            "payload",
            "artifacts",
        ] {
            assert_eq!(
                relayed[field], producers[field],
                "the relay rewrote `{field}`"
            );
        }
        assert_eq!(relayed["phase"], json!("release"));
        for (key, value) in producers["labels"]
            .as_object()
            .expect("the producer stamped labels")
        {
            assert_eq!(&relayed["labels"][key], value, "the relay rewrote `{key}`");
        }
        // The context the producer could not have: which run, and whose work the
        // release carried. Filled in beside what it stamped, never over it.
        assert_eq!(relayed["labels"]["run_id"], json!(run));
        assert_eq!(relayed["labels"]["node"], json!("engine"));
        // And it is *this* landing's release. The stranger's is on the same
        // record, one line away, and is not this run's.
        assert_eq!(relayed["payload"]["landing_commit"], json!(landing));
    }

    // Both targets answered for this landing: the machine one that was probed,
    // and the one a person took the step for.
    let targets: Vec<String> = observed
        .iter()
        .filter_map(|event| event["payload"]["target"].as_str().map(str::to_string))
        .collect();
    for target in ["crate", "wheel"] {
        assert!(
            targets.contains(&target.to_string()),
            "no release was observed for the {target} target: {targets:?}"
        );
    }

    // The stranger's release really was recorded, one line away on the same
    // identity's record: the absence below is a correlation that held rather
    // than a release that never happened.
    assert!(
        sibling_stream(&world, &strangers_token)
            .iter()
            .any(|event| {
                event["kind"] == "release-observed"
                    && event["payload"]["landing_commit"] == json!(strangers_landing)
            }),
        "nothing released the stranger's landing, so this journey proves nothing about \
         which landing a release belongs to"
    );

    // And it is absent from this run entirely — not relabelled, not filtered
    // later: never relayed.
    for event in world.journal(&run) {
        assert_ne!(
            event["payload"]["landing_commit"],
            json!(strangers_landing),
            "another landing's release reached this run: {event}"
        );
    }

    // The releases keep the record's own identity and numbering, which is not
    // the session's: `seq` is a series over every session in that repository.
    let streams: Vec<String> = observed
        .iter()
        .chain(&acknowledged)
        .filter_map(|event| event["stream"].as_str().map(str::to_string))
        .collect();
    assert!(
        streams.iter().all(|stream| *stream == streams[0]),
        "the releases were not relayed as one producer's stream: {streams:?}"
    );
    assert_ne!(
        streams[0], token.0,
        "a release was relayed as though the session had written it"
    );

    // And the probe stays exactly one record. It is written on the session's own
    // stream while the follow is reading it, so a second reader that counted it
    // again would report one ask as two.
    let probed = world.events_of(&run, "release-probed");
    assert_eq!(
        probed.len(),
        1,
        "the probe arrived more than once: {probed:?}"
    );
    assert_eq!(probed[0]["stream"], json!(token.0));
    no_record_arrived_twice(&world, &run);

    // A reader naming no profile sees them, because they are in the store.
    world
        .run(&["monitor", &run, "--all"])
        .exited(0)
        .out_has("release-observed")
        .out_has("release-acknowledged");

    world.release("consumer.go");
    world.release("keeper.go");
    world.run(&["stop", &run]).exited(0);
    world.run(&["stop", &other_run]).exited(0);
}

/// The repositories' own read locks, held as another process reading where their work landed
/// holds them, so a driver's read of its settled sessions stays open until these are dropped.
#[cfg(target_os = "linux")]
fn hold_reads(world: &World) -> Vec<std::fs::File> {
    std::fs::read_dir(world.onevcs_home().join("workspaces"))
        .expect("the repositories' directories")
        .map(|repository| {
            let path = repository.expect("one").path().join("onevcs-reads.lock");
            let mut options = std::fs::OpenOptions::new();
            let lock = options.create(true).truncate(false).write(true).open(path);
            let lock = lock.expect("a repository's lock");
            lock.lock().expect("the lock");
            lock
        })
        .collect()
}

/// A run named `name` whose first step landed work that has been released since, and whose
/// driver is reading that, held open until what this answers beside it is dropped.
#[cfg(target_os = "linux")]
fn reading_held_open(name: &str) -> (World, String, Vec<std::fs::File>) {
    // On the journey's clock, so that read comes due when this says so and not before.
    let world = World::new(name)
        .with_env("ONEPIPELINE_RELEASE_POLL_SECONDS", "600")
        .on_journey_clock();
    world.write_graphs();
    let (engine_repo, _consumer) = two_repositories(&world);
    let (script, answer) = world.probe_in(&engine_repo, ENGINE);
    world.releases(&automated(&script));
    releases_at(&answer, "0.1.0");
    world.script("keeper.wait", "hold");
    let keeper = crate::harness::agent("keeper", &[]);
    let run = start(&world, name, vec![engine(), keeper]);
    world.until("the engine to settle", |world| settled(world, &run, ENGINE));
    let landed = branch_of(&world, &run, ENGINE);
    releases_at(&answer, "0.2.0");
    let released = world.on_onevcs(|| onevcs::release_status(&landed, None).expect("an answer"));
    assert!(matches!(released, onevcs::ReleaseStatus::Released { .. }));

    let held = hold_reads(&world);
    world.clock().advance(std::time::Duration::from_secs(601));
    let driver = world.run_json(&run, "launch.json")["pid"].to_string();
    world.until("the driver's read to wait on the lock", |_| {
        let locks = std::fs::read_to_string("/proc/locks").expect("the kernel's locks");
        // `1: -> FLOCK  ADVISORY  WRITE 4242 08:01:99 0 EOF` is one that waits.
        locks.lines().any(|line| {
            let fields: Vec<&str> = line.split_whitespace().collect();
            fields.get(1) == Some(&"->") && fields.get(5) == Some(&driver.as_str())
        })
    });
    assert!(world.events_of(&run, "release-observed").is_empty());
    (world, run, held)
}

#[cfg(target_os = "linux")]
fn settled(world: &World, run: &str, node: &str) -> bool {
    let settled = world.events_of(run, "node-settled");
    settled.iter().any(|event| event["labels"]["node"] == node)
}

/// A run whose last step settles while its driver reads what was released of its work closes
/// out after that read, so the release is in the run's record, once, ahead of its ending.
#[cfg(target_os = "linux")]
#[test]
fn a_run_closes_out_after_the_release_read_its_driver_has_open() {
    let (world, run, held) = reading_held_open("adoption-read-close-out");
    world.release("keeper.go");
    world.until("the last step to settle", |world| {
        settled(world, &run, "keeper")
    });
    // Far longer than a run with nothing left to read takes to close out.
    std::thread::sleep(std::time::Duration::from_secs(2));
    let kinds = || -> Vec<String> {
        let journal = world.journal(&run);
        let kind = |event: &Value| event["kind"].as_str().expect("a kind").to_owned();
        journal.iter().map(kind).collect()
    };
    let before = kinds();
    assert_eq!(before.last().map(String::as_str), Some("node-settled"));
    drop(held);
    world.until_driver_exited(&run);
    let after = &kinds()[before.len()..];
    assert_eq!(after[0], "release-observed", "{after:?}");
    assert!(after.contains(&"driver-exited".to_owned()), "{after:?}");
    assert_eq!(world.events_of(&run, "release-observed").len(), 1);
    no_record_arrived_twice(&world, &run);
}

/// A driver stopped while it reads what was released of its run's work leaves without that
/// read, and loses nothing by it: the next driver relays the release, once.
#[cfg(target_os = "linux")]
#[test]
fn a_driver_stopped_with_its_release_read_open_leaves_the_release_to_the_next() {
    let (world, run, held) = reading_held_open("adoption-read-stopped");
    world.run(&["stop", &run]).exited(0);
    world.until_driver_exited(&run);
    assert!(world.events_of(&run, "release-observed").is_empty());
    drop(held);

    world.release("keeper.go");
    world.run(&["adopt", &run, "--detach"]).exited(0);
    world.until("the release to reach the run", |world| {
        !world.events_of(&run, "release-observed").is_empty()
    });
    world.until_driver_exited(&run);
    assert_eq!(world.events_of(&run, "release-observed").len(), 1);
    no_record_arrived_twice(&world, &run);
}

/// A branch two sessions have worked on has its release attributed through the
/// **newest** of them, not the one it superseded.
///
/// The shape a retry leaves behind: a run lands work on a pinned branch and
/// finishes, and a later run pinned to the same name continues it — so `onevcs`
/// cuts a *second* session onto that branch and records the first as superseded.
/// Two run clones of one branch name then exist, each holding a landing, and
/// only one of them is the work.
///
/// It is the dangerous half of the correlation and it is why this is a journey
/// rather than an assertion: what a release is measured against is the landing
/// the branch resolves to, so a reader answering from the superseded copy names
/// the *previous* landing — and a release of the newest work then correlates to
/// nothing and is silently never reported. Both directions are held: the release
/// that reaches the run carries the second landing and not the first, and the
/// superseded session's own record resolves to that same landing when it is read
/// through the sibling's public reader.
#[test]
fn a_release_of_retried_work_is_attributed_through_the_newest_session_of_its_branch() {
    let world = watching("adoption-retried-release");
    world.write_graphs();
    let (engine_repo, _consumer) = two_repositories(&world);
    let (script, answer) = world.probe_in(&engine_repo, ENGINE);
    world.releases(&automated(&script));
    releases_at(&answer, "0.1.0");

    // The run that goes first: it lands its work on a pinned branch and leaves
    // that branch — and the session that made it — behind, **still going** while
    // this journey reads what it left, held open by a node of its own.
    //
    // Held for the reason the stranger's run above is, and the reading below is
    // the one that needs it: `onevcs` forgets the record of a session whose
    // owner process has gone and whose run root nobody is inside, and the launch
    // that asks who holds the engine repository — the run below — is what
    // forgets it. That record is what the sibling's reader resolves a session's
    // landing through, so a superseded session read after its run went is handed
    // a stream with no releases correlated to it at all.
    //
    // Which of the two questions retains a record is not the same on every host.
    // Being *inside* a run root is a question a host has to be able to answer
    // about a process it did not start, and one that cannot answer it at all
    // reads every run root as empty — so there the owner process is the only
    // thing that can retain a record, and a run allowed to end takes the
    // superseded copy's answer with it. A held run is the one arrangement that
    // retains it wherever this journey runs.
    let mut stranded = lifecycle("stranded", &[]);
    stranded["repo"] = json!(ENGINE);
    stranded["branch"] = json!(RETRIED);
    world.script("keeper.wait", "hold");
    let first = start(
        &world,
        "adoption-retried-first",
        vec![stranded, crate::harness::agent("keeper", &[])],
    );
    world.until("the first attempt to land", |world| {
        world
            .events_of(&first, "node-settled")
            .iter()
            .any(|event| event["labels"]["node"] == "stranded")
    });
    let superseded = session_of(&world, &first, "stranded");
    let first_landing = landing_commit(&world, &first, "stranded");

    // The retry: the same branch, in a run of its own, which continues it by
    // cutting a **second** session onto its tip. Its own work, because a tree
    // its base already carries publishes nothing and would land no second time.
    world.script("consumer.turn-open", "");
    world.script("consumer.wait", "hold");
    let mut retried = engine();
    retried["branch"] = json!(RETRIED);
    let run = start(
        &world,
        "adoption-retried-release",
        vec![retried, consumer(Some("published"))],
    );
    world.until("the retry to land", |world| {
        world
            .events_of(&run, "node-settled")
            .iter()
            .any(|event| event["labels"]["node"] == ENGINE)
    });
    let newest = session_of(&world, &run, ENGINE);
    let landing = landing_commit(&world, &run, ENGINE);

    // Two sessions, one branch, two landings: the state this is about.
    assert_ne!(
        newest.0, superseded.0,
        "the retry took up the first run's session instead of continuing its branch, so \
         there is no superseded copy to answer from"
    );
    assert_ne!(
        landing, first_landing,
        "both runs landed the same commit, so no answer could tell them apart"
    );

    // The release happens, and it is the run's own watch that asks — the held
    // node is waiting on exactly this.
    releases_at(&answer, "0.2.0");
    world.until("a release-observed to reach the run", |world| {
        !world.events_of(&run, "release-observed").is_empty()
    });

    let observed = world.events_of(&run, "release-observed");
    for event in &observed {
        assert_eq!(
            event["payload"]["landing_commit"],
            json!(landing),
            "the release was correlated to the superseded copy's landing"
        );
        assert_ne!(event["payload"]["landing_commit"], json!(first_landing));
        assert_eq!(event["labels"]["node"], json!(ENGINE));
        assert_eq!(event["labels"]["run_id"], json!(run));
        assert_eq!(event["phase"], json!("release"));
    }
    no_record_arrived_twice(&world, &run);

    // And the other direction, at the seam the relay reads through: the
    // superseded session's own record resolves along its retry chain to the
    // newest, so a reader handed *either* token answers about the same landing.
    // A reader that stopped at the superseded record would answer that this
    // branch had not landed — which is the answer that invites re-running work
    // that already merged.
    for token in [&superseded, &newest] {
        assert!(
            sibling_stream(&world, token).iter().any(|event| {
                event["kind"] == "release-observed"
                    && event["payload"]["landing_commit"] == json!(landing)
            }),
            "the session {token:?} does not resolve to the landing its branch reached"
        );
    }

    world.release("consumer.go");
    world.release("keeper.go");
    world.run(&["stop", &run]).exited(0);
    world.run(&["stop", &first]).exited(0);
}

/// The branch two sessions work on, one after the other.
const RETRIED: &str = "feature/retried";

/// A launch whose `vcs` filter excludes the release kinds relays none of them,
/// and is otherwise the run it was.
///
/// The control an operator already has, through the seam the source filter
/// already crosses: the filter is handed to the sibling's own reader, which
/// applies it to the releases it correlated as well as to the session's own
/// records. Nothing new is declared anywhere to say so.
#[test]
fn a_launch_that_excludes_the_release_kinds_relays_none_of_them() {
    let world = watching("adoption-relay-excluded");
    world.write_graphs();
    let (engine_repo, _consumer) = two_repositories(&world);
    let (script, answer) = world.probe_in(&engine_repo, ENGINE);
    world.releases(&both_styles(&script));
    releases_at(&answer, "0.1.0");

    world.script("consumer.turn-open", "");
    world.script("consumer.wait", "hold");
    let mut waiting = consumer(Some("published"));
    consumes_publishing_a_change(&mut waiting, json!({"engine": "wheel"}));
    let run = start_with(
        &world,
        "adoption-relay-excluded",
        vec![engine(), waiting],
        &["--filter-vcs", r#"{"exclude": [{"kind": "release-*"}]}"#],
    );
    world.until("the engine to settle", |world| {
        world
            .events_of(&run, "node-settled")
            .iter()
            .any(|event| event["labels"]["node"] == "engine")
    });
    let token = session_of(&world, &run, ENGINE);
    let landed = branch_of(&world, &run, "engine");

    releases_at(&answer, "0.2.0");
    world.on_onevcs(|| {
        onevcs::release_status(&landed, None).expect("the sibling answers about the landing")
    });
    world.on_onevcs(|| {
        onevcs::acknowledge_release(
            &landed,
            &"wheel".parse().expect("a target name"),
            "1.0.0",
            false,
        )
        .expect("the release is acknowledged")
    });

    // The releases really happened, and the reader really reaches them: this is
    // a filter keeping them out rather than nothing having been written.
    let kinds: Vec<String> = sibling_stream(&world, &token)
        .into_iter()
        .filter_map(|event| event["kind"].as_str().map(str::to_string))
        .collect();
    for kind in ["release-probed", "release-observed", "release-acknowledged"] {
        assert!(
            kinds.contains(&kind.to_string()),
            "the sibling recorded no `{kind}`, so this journey proves nothing about a filter: \
             {kinds:?}"
        );
    }

    // The held node starting is this run having seen the acknowledgement, so
    // every pass that could have relayed one has run.
    world.until("the consumer's turn to open", |world| {
        world
            .events_of(&run, "turn-started")
            .iter()
            .any(|event| event["labels"]["node"] == "consumer")
    });
    for kind in ["release-probed", "release-observed", "release-acknowledged"] {
        assert!(
            world.events_of(&run, kind).is_empty(),
            "`{kind}` reached a store whose launch excluded it"
        );
    }
    // Narrowed, not silenced: the same session's other records are all there.
    assert!(
        !world.events_of(&run, "session-closed").is_empty(),
        "the filter silenced the session rather than narrowing it"
    );
    no_record_arrived_twice(&world, &run);

    world.release("consumer.go");
    world.run(&["stop", &run]).exited(0);
}

/// A node in the repository that releases, belonging to somebody else's run.
fn elsewhere_in_the_engine_repository() -> Value {
    let mut node = lifecycle("stranger", &[]);
    node["repo"] = json!(ENGINE);
    node
}

/// The `onevcs` session one node published from, as the run recorded it opening.
fn session_of(world: &World, run: &str, node: &str) -> onevcs::SessionToken {
    world
        .journal(run)
        .into_iter()
        .find(|event| {
            event["source"] == "vcs"
                && event["labels"]["node"] == node
                && event["payload"]["clone"].is_string()
        })
        .and_then(|event| event["payload"]["token"].as_str().map(str::to_string))
        .map(onevcs::SessionToken)
        .unwrap_or_else(|| panic!("nothing recorded the session {node} published from"))
}

/// No two records of one run's store are the same producer's same record.
///
/// A relayed record arriving twice is the same defect as one lost, seen from the
/// other side — and a run that reads one session through two readers is exactly
/// where it would happen. `(stream, seq)` is what says so: every producer numbers
/// its own stream monotonically, so one pair is one record.
fn no_record_arrived_twice(world: &World, run: &str) {
    let mut seen: std::collections::BTreeSet<(String, u64)> = std::collections::BTreeSet::new();
    for event in world.journal(run) {
        let Some(stream) = event["stream"].as_str() else {
            continue;
        };
        let Some(seq) = event["seq"].as_u64() else {
            continue;
        };
        assert!(
            seen.insert((stream.to_owned(), seq)),
            "{stream} #{seq} is in the store twice: {event}"
        );
    }
}

/// A plan whose `consumes` names something the node does not depend on is
/// refused where the plan is read, and told which key and why.
///
/// The refusal a planner actually meets: silently dropping the target would
/// launch the node against the wrong artifact and say nothing about it.
#[test]
fn a_plan_consuming_a_dependency_it_does_not_have_is_refused_by_name() {
    let world = World::new("adoption-refusal");
    let mut node = lifecycle("consumer", &["engine"]);
    node["consumes"] = json!({"packager": "crate"});
    let path = world.plan("refused", &plan_of("refused", vec![engine(), node]));
    world
        .run(&["start", &path, "--detach"])
        .exited(REFUSED)
        .err_has("node 'consumer'")
        .err_has("`consumes` names 'packager'")
        .err_has("not one of this node's deps");
}

/// A `published` node whose repository declares release targets but **not the one
/// it consumes** holds indefinitely, and says so: an unanswerable question is not
/// an answer that the release has happened.
///
/// A plan stating that at load is refused by onevcs's `consumes-undeclared-target`
/// (`adoption_check.rs`), so the run here launches while the host still declares the
/// target, and the host's declaration drops it before the run is adopted — the way a
/// live run comes to wait on a target nobody declares. `adopt` raises onevcs's rule
/// beside the wait and refuses nothing, so the wait below is what the node meets.
#[test]
fn a_target_this_host_cannot_name_holds_the_node_rather_than_releasing_it() {
    let world = watching("adoption-unanswerable");
    world.write_graphs();
    let (engine_repo, _consumer) = two_repositories(&world);
    let (script, answer) = world.probe_in(&engine_repo, ENGINE);
    world.releases(&document(
        &script,
        &format!(
            "\x20   - name: wheel\n\x20     style: automated\n\x20     \
             probe: {{script: {script}, timeout_seconds: 30}}"
        ),
    ));
    // A release is out and past the baseline, so nothing about the *release* is
    // what holds this node.
    releases_at(&answer, "9.9.9");

    world.script("engine.wait", "hold");
    let mut node = consumer(Some("published"));
    consumes_publishing_a_change(&mut node, json!({"engine": "wheel"}));
    let run = start(&world, "adoption-unanswerable", vec![engine(), node]);
    world.until("the producer to be dispatched", |world| {
        dispatched(world, &run, ENGINE)
    });
    // The host stops declaring `wheel`, and the run is adopted by a driver that reads
    // the declaration as it now stands.
    end_driver(&world, &run);
    world.releases(&automated(&script));
    world.run(&["adopt", &run, "--detach"]).exited(0);
    world.release("engine.go");
    // Waited for on the **record**, which is what this reads, rather than on the
    // surface beside it. `release::Waits::report` raises the surface first and
    // emits the record second — deliberately, so a reader holding the record
    // never reads an older surface — so waiting on the surface and then reading
    // the record is the one direction of that pair that can be caught in the
    // middle, and a record implies its surface where the reverse does not hold.
    world.until("the wait to be recorded", |world| {
        !awaiting(world, &run, "consumer").is_empty()
    });

    assert!(
        !dispatched(&world, &run, "consumer"),
        "a node awaiting a target this host cannot name was started anyway"
    );
    let entries = awaiting(&world, &run, "consumer");
    assert_eq!(entries.len(), 1, "{entries:?}");
    assert_eq!(
        entries[0]["target"],
        json!("wheel"),
        "the wait does not name the target the plan asked for"
    );
    assert_eq!(
        entries[0]["style"],
        json!(null),
        "a target this host declares nothing for was given a style"
    );
    assert_eq!(
        entries[0]["last_answer"],
        json!("not-answered"),
        "a question that could not be put was recorded as an answer"
    );
    let surface = wait_surface(&world, &run, "consumer");
    assert!(
        surface.contains("no release target this host can name"),
        "the surface does not say why nothing can answer:\n{surface}"
    );
    // A question that can never be put is the other shape a wait takes, and a
    // reader is owed the same thing about it: no record of this wait was written
    // before a surface had told somebody the same.
    every_wait_was_surfaced_before_it_was_recorded(&world, &run, "consumer");
    world.run(&["stop", &run]).exited(0);
}

/// A probe that **answered unusably** holds the node exactly as one that answered
/// "not yet" does, and is reported as the different thing it is.
///
/// The whole distinction, driven against a real probe: "not answered" never
/// releases a hold and is never recorded as "not released" anywhere — not in the
/// scheduler, not in the payload, and not in the surface a person reads.
#[test]
fn a_probe_that_could_not_answer_holds_the_node_and_is_never_read_as_not_released() {
    let world = watching("adoption-unanswered");
    world.write_graphs();
    let (engine_repo, _consumer) = two_repositories(&world);
    let (script, answer) = world.probe_in(&engine_repo, ENGINE);
    world.releases(&automated(&script));
    // A version at the landing, so the baseline the publication captures is one
    // a later answer can be compared against.
    releases_at(&answer, "0.1.0");

    let run = start(
        &world,
        "adoption-unanswered",
        vec![engine(), consumer(Some("published"))],
    );
    world.until("the probe's answer to reach the wait", |world| {
        answered(world, &run, "consumer") == Some("not-released".to_owned())
    });

    // Now the probe answers something that is not a version at all. The sibling
    // cannot say whether it carries the change, so it does not — and neither
    // does this run.
    releases_at(&answer, "whatever-the-nightly-was");
    world.until("the probe's failure to reach the wait", |world| {
        answered(world, &run, "consumer") == Some("not-answered".to_owned())
    });
    assert!(
        !dispatched(&world, &run, "consumer"),
        "a probe that could not answer started a node"
    );
    let surface = wait_surface(&world, &run, "consumer");
    assert!(
        surface.contains("last answer: not-answered"),
        "the surface reports a probe that could not answer as something else:\n{surface}"
    );
    assert!(
        !surface.contains("last answer: not-released"),
        "a probe that could not answer was read as a release that has not happened:\n{surface}"
    );
    // And the surface beside *every* record this run wrote said what that record
    // said — which is the same promise, held where a reader's timing cannot
    // decide whether it holds. The two asserts above read the newest of each and
    // agree only if the store is caught between the two appends of one report.
    every_wait_was_surfaced_before_it_was_recorded(&world, &run, "consumer");

    // And only a release starts it, which is what says the hold was the hold and
    // not the probe being broken.
    releases_at(&answer, "0.2.0");
    world.until("the release to start the held node", |world| {
        world.events_of(&run, "node-settled").len() == 2
    });
    for event in world.events_of(&run, "node-settled") {
        assert_ne!(
            event["payload"]["status"],
            json!("failed"),
            "a probe that could not answer failed a node: {event}"
        );
    }
}

/// `status` reports a node the driver holds for a release **as held**, naming
/// the release it awaits and how long it has waited — before any workspace or
/// queued reason — and stops the moment the release lets it go.
///
/// The defect this states: the view explained a ready node only by workspace
/// occupancy, so a node held on a release read `ready — queued for dispatch`
/// while the run's own `release-wait` records said it was waiting on a release,
/// and an operator went looking for a scheduler fault that did not exist. The
/// view is a separate process from the driver, so what it reads is the
/// `node-held` record the driver journalled — which is what this reads it off.
#[test]
fn status_names_the_release_a_held_node_awaits_rather_than_calling_it_queued() {
    let world = watching("adoption-held-status");
    world.write_graphs();
    let (engine_repo, _consumer) = two_repositories(&world);
    let (script, answer) = world.probe_in(&engine_repo, ENGINE);
    world.releases(&automated(&script));
    releases_at(&answer, "0.1.0");

    let run = start(
        &world,
        "adoption-held-status",
        vec![engine(), consumer(Some("published"))],
    );
    // Read through `status` alone, as a supervisor reads it: the hold opens once
    // the engine's work lands, so the view is polled until it reports the node.
    let consumer_line = |world: &World| {
        let status = world.run(&["status", &run]);
        status.exited(0);
        status
            .stdout
            .lines()
            .find(|line| line.trim_start().starts_with("consumer:"))
            .map(str::to_owned)
    };
    world.until("status to report the held node as held", |world| {
        consumer_line(world).is_some_and(|line| line.contains("consumer: held"))
    });
    let line = consumer_line(&world).expect("status reported the held node");
    assert!(
        line.contains("consumer: held — awaiting the published release of engine, waited "),
        "the held node does not read as held on the engine's release: {line:?}"
    );
    assert!(
        !line.contains("queued for dispatch") && !line.contains("workspace"),
        "the held node was explained by a slot or a workspace as well: {line:?}"
    );

    // The release lets it go, and the view stops saying it is held.
    releases_at(&answer, "0.2.0");
    world.until("status to stop reporting the node as held", |world| {
        !consumer_line(world).is_some_and(|line| line.contains("consumer: held"))
    });
}

/// A live driver holding its only remaining node on a published-release wait is
/// still driving the run when its journal goes quiet.
///
/// The wait is legitimate quiet: the driver goes on asking the probe, and an
/// unchanged hold is re-surfaced on a slowing cadence, so nothing is journalled
/// for long stretches. The run reads `PARKED` then, and every reader still calls
/// it driven — advice that names the live driver and `stop` rather than `adopt`,
/// an adoption refused, and a watch that does not end `nothing-driving` — and when
/// the release arrives that same driver lets the node go.
#[test]
// llmlint: ignore[expensive_tests_stay_behind_their_own_edge] about thirteen seconds, eight of them the watch's own deadline, which is what proves it did not end `nothing-driving`; and what the journey exercises is `release`, `views`, `driver` and `watch` together through the compiled binary, so the narrowest edge it can honestly sit behind is the crate itself, which is this target's — the same grounds as the parked journeys already in `mod driver` and `mod watch`. The unrelated dependency the target carries is the shared target's.
fn a_run_held_only_on_a_published_release_reads_parked_and_still_driven() {
    let world = watching("adoption-held-parked");
    world.write_graphs();
    let (engine_repo, _consumer) = two_repositories(&world);
    let (script, answer) = world.probe_in(&engine_repo, ENGINE);
    world.releases(&automated(&script));
    releases_at(&answer, "0.1.0");

    let run = start(
        &world,
        "adoption-held-parked",
        vec![engine(), consumer(Some("published"))],
    );
    world.until("the consumer to be held on the engine's release", |world| {
        world
            .run(&["status", &run])
            .stdout
            .contains("consumer: held — awaiting the published release of engine")
    });
    let driver = world.run_json(&run, "launch.json")["pid"].clone();

    until_parked(&world, &run);
    a_parked_run_is_read_as_driven(&world, &run);
    a_watch_armed_active_outlasts_the_run_turning_parked(&world, &run);

    // The driver nobody displaced is the one that sees the release and lets the
    // node go.
    releases_at(&answer, "0.2.0");
    world.until("the held node to be dispatched", |world| {
        world
            .events_of(&run, "node-dispatched")
            .iter()
            .any(|event| event["labels"]["node"] == "consumer")
    });
    assert_eq!(world.run_json(&run, "launch.json")["pid"], driver);
    assert!(world.events_of(&run, "driver-adopted").is_empty());
}

/// An answer this host **cannot read** is never read as a release that has not
/// happened — driven at the one state of the probe where the two readings meet.
///
/// The sibling journey to
/// [`a_probe_that_could_not_answer_holds_the_node_and_is_never_read_as_not_released`],
/// and the reason it exists is that this is where the distinction is *lossy*. A
/// probe that prints something unusable is unanswered all the way down; a probe
/// that prints **nothing** on exit 0 is `onevcs`'s spelling of "this target has no
/// release", and a host holding a baseline reports that as **not released**. So an
/// answer file that is there and empty — which is exactly what a write caught half
/// done leaves behind, on every platform, and which the slowest one loses most
/// often — would arrive at a reader as a release that has not happened rather than
/// as a question this host got nothing back from.
///
/// Nothing here needs a particular platform to reach it: the state is put there
/// outright rather than raced for, so the verdict lands the same everywhere the
/// suite runs.
#[test]
fn an_answer_this_host_cannot_read_is_never_read_as_a_release_that_has_not_happened() {
    let world = watching("adoption-unreadable");
    world.write_graphs();
    let (engine_repo, _consumer) = two_repositories(&world);
    let (script, answer) = world.probe_in(&engine_repo, ENGINE);
    world.releases(&automated(&script));
    // A version at the landing, so the baseline the publication captures is one a
    // later answer is compared against — which is the whole condition: with no
    // baseline there is nothing for "no release" to be reported as not past.
    releases_at(&answer, "0.1.0");

    let run = start(
        &world,
        "adoption-unreadable",
        vec![engine(), consumer(Some("published"))],
    );
    world.until("the probe's answer to reach the wait", |world| {
        answered(world, &run, "consumer") == Some("not-released".to_owned())
    });

    // The answer file, there and holding nothing. No release is spelled by the
    // file not being there at all, so this is a probe with nothing to say rather
    // than a target with nothing released.
    std::fs::write(&answer, "").expect("the half-written answer is left behind");
    world.until("the probe's failure to reach the wait", |world| {
        answered(world, &run, "consumer") == Some("not-answered".to_owned())
    });
    assert!(
        !dispatched(&world, &run, "consumer"),
        "a probe with no answer to give started a node"
    );
    let surface = wait_surface(&world, &run, "consumer");
    assert!(
        surface.contains("last answer: not-answered"),
        "the surface reports an answer this host cannot read as something else:\n{surface}"
    );
    assert!(
        !surface.contains("last answer: not-released"),
        "an answer this host cannot read was reported as a release that has not \
         happened:\n{surface}"
    );
    // And no record of this wait ever said it either, at any moment of the run —
    // the reading this journey refuses is one a reader's timing must not be able
    // to catch.
    every_wait_was_surfaced_before_it_was_recorded(&world, &run, "consumer");
    for event in world.events_of(&run, "release-wait") {
        for entry in event["payload"]["awaiting"]
            .as_array()
            .unwrap_or(&Vec::new())
        {
            assert_ne!(
                entry["last_answer"],
                json!("released"),
                "a probe with no answer to give released a hold: {event}"
            );
        }
    }

    // And the hold was the hold: a readable answer past the baseline starts it.
    releases_at(&answer, "0.2.0");
    world.until("the release to start the held node", |world| {
        world.events_of(&run, "node-settled").len() == 2
    });
    for event in world.events_of(&run, "node-settled") {
        assert_ne!(
            event["payload"]["status"],
            json!("failed"),
            "a probe with no answer to give failed a node: {event}"
        );
    }
}

/// A published node held on a landing that has **no release baseline** stays held
/// while the release it waits on is out, and is released by the acknowledgement a
/// person records through `onevcs` — and by nothing before it.
///
/// The #855 incident, whose hold never cleared on a release already on PyPI. A
/// baseline is what the dependency's publication captures as its change lands —
/// the version the target had then — and it is the only thing a later version is
/// compared against. Where the probe could not answer at the landing none is
/// captured, and a version the probe answers afterwards may or may not carry the
/// change, so `onevcs` answers *not answered* rather than guess — and a
/// `published` hold, which nothing times out, waited on that for ever. `onevcs`
/// 0.23.0 accepts an acknowledgement for an automated target's landing as it does
/// for a human step's, so the release a person can see is one this run can hear.
#[test]
fn a_published_node_held_on_a_landing_with_no_baseline_is_released_by_its_acknowledgement() {
    let world = watching("adoption-nobaseline");
    world.write_graphs();
    let (engine_repo, _consumer) = two_repositories(&world);
    let (script, answer) = world.probe_in(&engine_repo, ENGINE);
    world.releases(&automated(&script));
    // There and holding nothing, so the probe the engine's publication runs as its
    // change lands fails rather than answering, and no baseline is captured for
    // that landing. An answer that is merely not a version would not do: the probe
    // answered, and what it answered is recorded as the baseline.
    std::fs::write(&answer, "").expect("the probe is left with no answer to give");

    let run = start(
        &world,
        "adoption-nobaseline",
        vec![engine(), consumer(Some("published"))],
    );
    world.until("the engine to settle", |world| {
        world
            .events_of(&run, "node-settled")
            .iter()
            .any(|event| event["labels"]["node"] == "engine")
    });
    let landed = branch_of(&world, &run, "engine");

    // The release is out now, and the probe says so. With nothing captured at the
    // landing to compare it against, the sibling will not say this version carries
    // the change — which is the state this journey is about, so it is established
    // from the sibling itself rather than assumed.
    releases_at(&answer, "0.2.0");
    let printed = onevcs_release(&world, &["status", &landed, "--json"]);
    match serde_json::from_str::<onevcs::ReleaseStatus>(printed.trim()) {
        Ok(onevcs::ReleaseStatus::NotAnswered { reason }) => assert!(
            reason.contains("no baseline"),
            "the landing is unanswerable for some reason other than a missing baseline: {reason}"
        ),
        other => panic!("a landing with no baseline was answered as something else: {other:?}"),
    }

    // And the run holds on it. Two more of its own probe runs with the version in
    // place — the first could have started before the write — and the node is still
    // not dispatched, its wait answered `not-answered` rather than released.
    let asked = world.probe_runs(ENGINE);
    world.until("the run to ask about the released version", |world| {
        world.probe_runs(ENGINE) >= asked + 2
    });
    world.until("the wait to record the unanswerable landing", |world| {
        answered(world, &run, "consumer") == Some("not-answered".to_owned())
    });
    assert!(
        !dispatched(&world, &run, "consumer"),
        "a published node started on a landing no answer could say was released"
    );

    // The person who can see the release records it with `onevcs release
    // acknowledge` — and that is what starts the node.
    onevcs_release(
        &world,
        &[
            "acknowledge",
            &landed,
            "--target",
            "crate",
            "--version",
            "0.2.0",
        ],
    );
    world.until("the acknowledgement to start the held node", |world| {
        world.events_of(&run, "node-settled").len() == 2
    });
    assert!(dispatched(&world, &run, "consumer"));
    for event in world.events_of(&run, "node-settled") {
        assert_eq!(
            event["payload"]["status"],
            json!("done"),
            "a node held on a landing with no baseline did not finish: {event}"
        );
    }
}

/// An unusable poll or surface bound falls back to the shipped one rather than to
/// zero or to no bound at all, and the run behaves.
///
/// Zero is the reading that matters: a poll of zero spends the host on probes,
/// and a surface interval of zero raises the wait on every reconcile pass — which
/// is the one line this host's operating rules say may never be filtered.
#[test]
fn an_unusable_bound_leaves_the_run_behaving_as_the_shipped_one_does() {
    let world = watching("adoption-bounds")
        .with_env("ONEPIPELINE_RELEASE_POLL_SECONDS", "nonsense")
        .with_env("ONEPIPELINE_RELEASE_SURFACE_SECONDS", "0");
    world.write_graphs();
    let (engine_repo, _consumer) = two_repositories(&world);
    let (script, answer) = world.probe_in(&engine_repo, ENGINE);
    world.releases(&automated(&script));
    releases_at(&answer, "0.1.0");

    let run = start(
        &world,
        "adoption-bounds",
        vec![engine(), consumer(Some("published"))],
    );
    // The watch was not disabled: the hold is on and the wait is raised.
    world.until("the wait to be surfaced", |world| {
        !wait_surface(world, &run, "consumer").is_empty()
    });
    assert!(!dispatched(&world, &run, "consumer"));

    // Nor was it read as **zero**, which is the reading that matters: the
    // reconcile loop runs a pass every 25ms, so a surface interval of zero would
    // raise a wait nobody's answer changed again the pass after it was read, and
    // on every pass after that one read. So the probe's answer is let reach the
    // wait — a changed answer is surfaced whatever the interval — and the wait
    // is read, over the reads below, each of which is what a person waiting on
    // a held run actually does.
    world.until("the probe's answer to reach the wait", |world| {
        answered(world, &run, "consumer") == Some("not-released".to_owned())
    });
    let count = |world: &World| {
        world
            .events_of(&run, "planner-surface-queued")
            .into_iter()
            .filter(|event| event["payload"]["kind"] == "release-wait")
            .count()
    };
    let surfaced = count(&world);
    for _ in 0..2 {
        read_waits(&world, &run);
        world.run(&["status", &run]).exited(0);
    }
    assert_eq!(
        count(&world),
        surfaced,
        "an unusable surface bound was read as zero, so the wait was raised again once read"
    );
    world.run(&["stop", &run]).exited(0);
}

/// Every envelope the sibling wrote about one session, read back through
/// the sibling's own reader.
///
/// One reader and one address: the **session's** token, which this crate already
/// holds. `onevcs` joins the identity's own release record to the session whose
/// landing commit it names, so what comes back is that session's records and the
/// releases that carried its work — and nothing here spells, derives, or knows
/// the name of the second stream.
fn sibling_stream(world: &World, token: &onevcs::SessionToken) -> Vec<Value> {
    world.on_onevcs(|| {
        let mut stream = onevcs::EventStream::open(token)
            .unwrap_or_else(|error| panic!("the sibling's stream {token:?} reads: {error}"));
        stream
            .read()
            .expect("the sibling's own reader reads its own stream")
            .into_iter()
            .map(|envelope| serde_json::to_value(envelope).expect("an envelope serializes"))
            .collect()
    })
}

/// The task prose one node's dispatch was handed, read off the `--task` the
/// launch really carried.
///
/// Off the invocation rather than off the stream, because a journey that holds a
/// turn open asserts on the prose *while it is held* — and a held turn has not
/// reported an activity yet. The launch's own argv is what the dispatch was
/// composed with, which is exactly the question.
fn task_of(world: &World, node: &str) -> String {
    tasks_of(world, node).pop().unwrap_or_default()
}

/// The task prose every one of a node's dispatches was handed, in order.
fn tasks_of(world: &World, node: &str) -> Vec<String> {
    // Either shape a node's own prose takes here: `lifecycle`'s and `agent`'s.
    let mine = [
        format!("## What\nShip {node}."),
        format!("## What\nDo {node}."),
    ];
    world
        .invocations()
        .into_iter()
        .filter(|call| call["tool"] == "oneagentgraph")
        .filter_map(|call| crate::harness::task_handed(&call))
        .filter(|task| mine.iter().any(|prose| task.starts_with(prose)))
        .collect()
}

/// Whether a node has been dispatched at all.
fn dispatched(world: &World, run: &str, node: &str) -> bool {
    world
        .events_of(run, "node-dispatched")
        .iter()
        .any(|event| event["labels"]["node"] == node)
}

/// The answer the last `release-wait` recorded for the one release a node awaits.
///
/// `None` before any wait has been raised about it, which is a run that has not
/// got there yet rather than a wait with no answer — `not-answered` is a thing
/// the payload says out loud.
fn answered(world: &World, run: &str, node: &str) -> Option<String> {
    awaiting(world, run, node)
        .first()?
        .get("last_answer")?
        .as_str()
        .map(str::to_owned)
}

/// The text of the last release-wait surface raised about one node.
pub(crate) fn wait_surface(world: &World, run: &str, node: &str) -> String {
    world
        .events_of(run, "planner-surface-queued")
        .into_iter()
        .rfind(|event| {
            event["payload"]["kind"] == "release-wait" && event["labels"]["node"] == node
        })
        .map(|event| {
            event["payload"]["message"]
                .as_str()
                .unwrap_or_default()
                .to_owned()
        })
        .unwrap_or_default()
}

/// Every wait this run **recorded** about one node had already been surfaced,
/// saying the same thing, by the time the record was written.
///
/// Which is the promise held where a reader's timing cannot decide whether it
/// holds. The record and the surface are two appends saying one thing, so a
/// journey that reads the newest of each and hopes they agree only fails on a
/// host slow enough between the two to be caught in the middle. The order they
/// were written in is in the store afterwards, at any speed.
fn every_wait_was_surfaced_before_it_was_recorded(world: &World, run: &str, node: &str) {
    let mut surface = String::new();
    let mut recorded = 0usize;
    for event in world.journal(run) {
        if event["labels"]["node"] != json!(node) {
            continue;
        }
        match event["kind"].as_str().unwrap_or_default() {
            "planner-surface-queued" if event["payload"]["kind"] == json!("release-wait") => {
                surface = event["payload"]["message"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned();
            }
            "release-wait" => {
                recorded += 1;
                for entry in event["payload"]["awaiting"]
                    .as_array()
                    .unwrap_or(&Vec::new())
                {
                    let identity = entry["identity"].as_str().unwrap_or_default();
                    let named = match entry["target"].as_str() {
                        Some(target) => format!("{identity} {target}"),
                        None => identity.to_owned(),
                    };
                    let said = entry["last_answer"].as_str().unwrap_or_default();
                    let line = surface
                        .lines()
                        .find(|line| line.starts_with(&format!("- {named} ")))
                        .unwrap_or_default();
                    assert!(
                        line.ends_with(&format!("last answer: {said}")),
                        "'{node}' recorded {named} at '{said}', and the surface a reader had \
                         beside that record said something else:\n{surface}"
                    );
                }
            }
            _ => {}
        }
    }
    assert!(
        recorded > 0,
        "no wait was recorded about '{node}' at all, so this proved nothing"
    );
}

/// Start a run detached, so the journey can move the world under a live loop.
///
/// Every node writes a file, because a lifecycle node whose dispatch changed
/// nothing publishes nothing — and a dependency that never landed has no release
/// to ask about. What each of these journeys is keyed to is a *landing*, so each
/// node's work has to be real.
pub(crate) fn start(world: &World, name: &str, nodes: Vec<Value>) -> String {
    start_with(world, name, nodes, &[])
}

/// The same, for a launch that also declares something about its own events.
///
/// The source filter is a **launch** decision — declared once, before a session
/// is cut — so a journey about what a filter keeps out of the store has to state
/// it here rather than after the run is going.
pub(crate) fn start_with(world: &World, name: &str, nodes: Vec<Value>, extra: &[&str]) -> String {
    for node in &nodes {
        let id = node["id"].as_str().expect("every node has an id");
        // Named for the run as well as the node: two runs of one world publish
        // into one repository, and a second worker writing exactly what the
        // first already landed leaves a branch level with its base — which is a
        // failed node now, not a published one.
        world.script(
            &format!("{id}.work"),
            &format!("{id} did its work for {name}\n"),
        );
    }
    let path = world.plan(name, &plan_of(name, nodes));
    let mut argv: Vec<String> = vec!["start".to_owned(), path, "--detach".to_owned()];
    argv.extend(extra.iter().map(|arg| (*arg).to_owned()));
    world
        .run(&argv.iter().map(String::as_str).collect::<Vec<&str>>())
        .exited(0);
    name.to_string()
}

/// How often a journey here lets this host run **one** release's probe.
///
/// [`watching`] is what sets it, from here rather than beside it: a journey that
/// counts probe runs against this bound and a world that ran under another one
/// would agree on nothing.
const POLL_SECONDS: u64 = 1;

/// How many asks
/// [`nodes_awaiting_one_release_put_one_question_and_are_answered_together`]
/// counts before it judges the rate. Enough that a host spending the poll budget
/// once per waiting node has to have spent it faster than the budget allows, and
/// small enough that the window is a few seconds.
const ASKS: usize = 5;

/// A world whose release watch answers on this journey's timescale rather than on
/// an operator's.
///
/// The two bounds are the shipped ones — 60 seconds between probes, and 900
/// before an unchanged wait is surfaced again — which are right for a run that
/// waits days for a release and wrong for a test that has to see both happen.
/// Nothing else about the watch changes: one hold, indefinite, released only by
/// an answer of released, and an unchanged wait surfaced again only once the
/// last one has been read, at an interval that doubles from here to its fixed
/// four-hour ceiling — which is what [`read_waits`] does between waits.
pub(crate) fn watching(name: &str) -> World {
    World::new(name)
        .with_env(
            "ONEPIPELINE_RELEASE_POLL_SECONDS",
            &POLL_SECONDS.to_string(),
        )
        .with_env("ONEPIPELINE_RELEASE_SURFACE_SECONDS", "1")
}

/// Read every surface the run has waiting, as a supervisor does between two
/// looks at it.
///
/// An unchanged wait is queued again only once the one before it has been read
/// — divergence entry 99 — so a journey that watches a held node go on waiting
/// reads what it was told, exactly as a person would, rather than counting
/// repeats nobody read.
pub(crate) fn read_waits(world: &World, run: &str) {
    for _ in 0..64 {
        let read = world.run(&["next", run]);
        read.exited(0);
        if read.json()["status"] != json!("surface") {
            return;
        }
    }
    panic!("`next` never ran out of surfaces on {run}");
}

/// Wait until `run` has raised at least `at_least` waits for its consumer, reading each as a
/// supervisor does and, on a journey's clock, moving the clock to the moment the release
/// watch scheduled an unchanged wait to be raised again rather than sitting its doubling
/// interval out.
fn until_raised(world: &World, run: &str, at_least: usize, what: &str) {
    let clock = world.clock();
    world.until(what, |world| {
        read_waits(world, run);
        if waits_of(world, run, "consumer").len() >= at_least {
            return true;
        }
        if let Some(again) = clock.standing(&["wait:resurface"]) {
            clock.advance_to(again.due_ms());
        }
        false
    });
}

/// A plan naming neither new field produces exactly the run it produced before
/// there were fields: no reference block, no hold, and a task that is the node's
/// own prose and nothing else.
///
/// The compatibility promise, driven where it is actually at risk — a run over
/// **two repositories**, which is the shape that grows a reference block the
/// moment a node opts in. A host with no release-targets document at all is the
/// other half of it, and this journey is that too: no repository here has a
/// release target, so nothing releases, nothing is recorded about a release, and
/// the sessions this run followed end where they always ended.
#[test]
fn a_plan_naming_neither_field_runs_exactly_as_it_did() {
    let world = World::new("adoption-unchanged");
    world.write_graphs();
    let (_engine, _consumer) = two_repositories(&world);

    let run = start(&world, "adoption-unchanged", vec![engine(), consumer(None)]);
    world.until("both nodes to settle", |world| {
        world.events_of(&run, "node-settled").len() == 2
    });

    let task = task_of(&world, "consumer");
    assert!(
        !task.contains(CROSS_REPO_REFERENCES_HEADING),
        "a node naming no adoption gained a reference block: {task}"
    );
    assert_eq!(
        task,
        lifecycle("consumer", &["engine"])["task"]
            .as_str()
            .expect("the node states its task"),
        "the rendered task is not byte-identical to the node's own prose"
    );
    for kind in ["release-wait", "release-arrived", "release-adopted"] {
        assert!(
            world.events_of(&run, kind).is_empty(),
            "a plan naming neither field recorded a `{kind}`"
        );
    }
    // And nothing the *sibling* records about releases either: a repository with
    // no release targets releases nothing, so there is no probe to relay and no
    // release record to read — the store is the store this run always held.
    for kind in ["release-probed", "release-observed", "release-acknowledged"] {
        assert!(
            world.events_of(&run, kind).is_empty(),
            "a repository that releases nothing put a `{kind}` in the store"
        );
    }
    no_record_arrived_twice(&world, &run);
    // The run ended on its own, with both sessions closed: a follow that had
    // gone on reading for a release that cannot happen is a run that never
    // settles.
    assert_eq!(
        world.events_of(&run, "session-closed").len(),
        2,
        "a session this run followed did not close"
    );
    world.run(&["results", &run]).exited(0).out_has("merged");
    // Both settled `done` on a local-direct landing, and neither carries `awaiting`.
    crate::harness::no_awaiting(&world, &run, ENGINE);
    crate::harness::no_awaiting(&world, &run, "consumer");
}

/// A fast-adoption node launches on its dependency's **branch** readiness, is
/// handed the git references of the work it cannot yet pin a version to, and is
/// told — while it is still running — the moment the release arrives.
///
/// The whole arc in one journey, because the two halves are one promise: the
/// worker is given something to pin against *and* the correction that moves it
/// off that pin, without a person noticing and intervening.
#[test]
fn a_fast_node_pins_against_git_and_is_told_when_the_release_arrives() {
    let world = watching("adoption-fast");
    world.write_graphs();
    let (engine_repo, _consumer) = two_repositories(&world);
    let (script, answer) = world.probe_in(&engine_repo, ENGINE);
    // The engine declares what a consumer of it does, so both the block and the
    // note below carry the *producer's* own instruction rather than this
    // engine's default sentence.
    world.releases(&instructed(&script));
    // What is released when the engine's work lands, which is the baseline the
    // arrival is measured against.
    releases_at(&answer, "0.1.0");

    // The consumer's turn is held open, so the note has a running turn to reach.
    world.script("consumer.turn-open", "");
    world.script("consumer.wait", "hold");

    let run = start(
        &world,
        "adoption-fast",
        vec![engine(), consumer(Some("fast"))],
    );
    world.until("the consumer's turn to open", |world| {
        world
            .events_of(&run, "turn-started")
            .iter()
            .any(|event| event["labels"]["node"] == "consumer")
    });

    // It launched on the branch, not on a version: the block names the
    // repository, the branch, the landing commit, and the target.
    let task = task_of(&world, "consumer");
    let block = task
        .split_once(CROSS_REPO_REFERENCES_HEADING)
        .map(|(_, rest)| rest.to_owned())
        .unwrap_or_else(|| panic!("the dispatched task carries no reference block:\n{task}"));
    assert!(
        block.contains("| dependency | repository | branch | commit | release target | version |"),
        "the block carries no table:\n{block}"
    );
    let row = block
        .lines()
        .find(|line| line.starts_with("| engine |"))
        .unwrap_or_else(|| panic!("no row for the engine dependency:\n{block}"));
    let cells: Vec<&str> = row.trim_matches('|').split('|').map(str::trim).collect();
    assert_eq!(cells[1], "github.com/owner/engine", "row: {row}");
    assert!(!cells[2].is_empty(), "the branch cell is empty: {row}");
    assert_eq!(
        cells[3],
        landing_commit(&world, &run, "engine"),
        "the commit cell is not the landing the run observed: {row}"
    );
    assert_eq!(cells[4], "crate", "row: {row}");
    assert!(
        cells[5].is_empty(),
        "a node that launched before the release was shown a version: {row}"
    );
    assert!(
        task.contains("Pin against the git references below rather than against a version"),
        "the block does not say what it is for:\n{task}"
    );
    // And the block hands on the producer's own instruction, rendered for the
    // moment this node is in: no release yet, so the template's own no-version
    // side, naming the branch it was told to pin to.
    assert!(
        block.contains(&format!(
            "Pin engine by git at {branch} until the release arrives.",
            branch = cells[2]
        )),
        "the block does not carry the producer's own instruction:\n{block}"
    );
    assert!(
        !block.contains("Move from the git pin to that released version"),
        "a producer that declared an instruction still got the engine's default:\n{block}"
    );
    assert!(
        block.contains("This reports observed state and adds no acceptance criteria."),
        "the producer's instruction is not framed as observed state:\n{block}"
    );

    // Nothing has arrived yet: the probe answers exactly the baseline.
    assert!(
        world.events_of(&run, "release-adopted").is_empty(),
        "a note was delivered before any release arrived"
    );

    // The release happens. The still-running node is told, once, into its live
    // turn — no person, no reply, no dispatch of its own.
    releases_at(&answer, "0.2.0");
    world.until("the release to be adopted", |world| {
        !world.events_of(&run, "release-adopted").is_empty()
    });

    let arrived = world.events_of(&run, "release-arrived");
    assert_eq!(arrived.len(), 1, "{arrived:?}");
    assert_eq!(arrived[0]["payload"]["node"], json!("consumer"));
    assert_eq!(arrived[0]["payload"]["dep"], json!("engine"));
    assert_eq!(
        arrived[0]["payload"]["identity"],
        json!("github.com/owner/engine")
    );
    assert_eq!(arrived[0]["payload"]["target"], json!("crate"));
    assert_eq!(arrived[0]["payload"]["style"], json!("automated"));
    assert_eq!(arrived[0]["payload"]["version"], json!("0.2.0"));

    let adopted = world.events_of(&run, "release-adopted");
    assert_eq!(adopted.len(), 1, "the note was delivered more than once");
    assert_eq!(
        adopted[0]["payload"]["delivery"],
        json!("live"),
        "the note did not reach the running turn"
    );
    let versions = &adopted[0]["payload"]["versions"][0];
    assert_eq!(versions["identity"], json!("github.com/owner/engine"));
    assert_eq!(versions["target"], json!("crate"));
    assert_eq!(versions["version"], json!("0.2.0"));
    assert_eq!(versions["dep"], json!("engine"));
    // What the producer's template is rendered against is in the record, not the
    // rendering: that is what lets a fresh driver replay the note that was sent.
    assert_eq!(versions["instructions"], json!(INSTRUCTION));
    assert!(
        versions["branch"].is_string() && versions["commit"].is_string(),
        "the record cannot re-render the instruction it was sent with: {versions}"
    );

    // The lever really was pulled, and the sibling's own record of it reached the
    // merged store stamped with the node it was about.
    let interrupted = world.events_of(&run, "turn-interrupted");
    assert_eq!(interrupted.len(), 1, "{interrupted:?}");
    assert_eq!(interrupted[0]["payload"]["delivered"], json!(true));
    assert_eq!(interrupted[0]["labels"]["node"], json!("consumer"));
    // And it names the conversation its own producer stamped rather than the
    // dispatch's. This is the one kind that names a conversation and that no
    // dispatch produces, so `session.rs`'s drift gate excludes it and this is
    // where the label rule is held over an envelope that really exists: the
    // value is `"<stream>.<member>"`, computed by the producing library rather
    // than by a join that happens to agree on these ids.
    let stream = interrupted[0]["stream"]
        .as_str()
        .expect("an envelope names its stream");
    let member = interrupted[0]["labels"]["member"]
        .as_str()
        .expect("an interruption names the member it reached for");
    assert_eq!(
        interrupted[0]["labels"][SESSION_LABEL],
        json!(session_label(stream, member).expect("a stream and a member name one")),
        "the interruption reached the journal without the conversation its producer \
         stamped: {}",
        interrupted[0]
    );

    world.release("consumer.go");
    world.until("the run to settle", |world| {
        world.events_of(&run, "node-settled").len() == 2
    });

    // And the worker was told what the versions are, in a note that adds no bar.
    // Its own task prose cannot have carried this — it was rendered before the
    // release existed — so the redirection is the only way it got there.
    let note = redirected(&world, &run, "consumer");
    let stated = "Raise the engine pin in [workspace.dependencies] to 0.2.0, not the twelve \
                  pins below it.";
    assert!(
        note.contains("github.com/owner/engine — crate 0.2.0") && note.contains(stated),
        "the running turn was not told which version arrived, in the producer's own \
         words:\n{note}"
    );
    assert!(
        !note.contains("Move from the git pin to that released version"),
        "a producer that declared an instruction still got the engine's default:\n{note}"
    );
    // It still adds no bar: the producer's instruction is delivered inside the
    // frame that says so, in the note itself — a note redirected into a live turn
    // has no task section around it to borrow one from.
    let framed = note
        .find("This reports observed state and adds no acceptance criteria.")
        .unwrap_or_else(|| panic!("the arrival note states no observed-state frame:\n{note}"));
    let closed = note
        .find("none of it is a criterion of this node")
        .unwrap_or_else(|| panic!("the arrival note does not close the frame:\n{note}"));
    let instruction = note.find(stated).expect("the instruction is in the note");
    assert!(
        framed < instruction && instruction < closed,
        "the arrival note renders the instruction outside the frame:\n{note}"
    );
}

/// What one node's running turn was redirected with.
fn redirected(world: &World, run: &str, node: &str) -> String {
    world
        .journal(run)
        .into_iter()
        .rfind(|event| {
            event["labels"]["node"] == node
                && event["source"] == "agentgraph"
                && event["kind"] == "turn-activity"
                && event["payload"]["redirected"].is_string()
        })
        .map(|event| {
            event["payload"]["redirected"]
                .as_str()
                .unwrap_or_default()
                .to_owned()
        })
        .unwrap_or_default()
}

/// A fast-adoption node whose running turn has no lever is **not** told the note
/// reached one: the lever is really pulled, it really answers that there is no
/// turn, and the note is owed to the node's next dispatch instead.
///
/// The other half of `auto`, and the compatibility half: a harness with no
/// out-of-band turn control is what every `context` edit written before delivery
/// had modes ran under, and the note must be owed rather than lost. What a
/// deferred note then does — ride the next dispatch and be consumed by it — is
/// `a_deferred_arrival_note_rides_the_next_dispatch_and_is_consumed_by_it`, just
/// below.
#[test]
fn an_arrival_note_with_no_live_turn_to_reach_is_owed_to_the_next_dispatch() {
    let world = watching("adoption-deferred");
    world.write_graphs();
    let (engine_repo, _consumer) = two_repositories(&world);
    let (script, answer) = world.probe_in(&engine_repo, ENGINE);
    world.releases(&automated(&script));
    releases_at(&answer, "0.1.0");

    // A member on a harness with no out-of-band turn control: it runs, and there
    // is nothing to redirect.
    world.script("consumer.no-lever", "");
    world.script("consumer.turn-open", "");
    world.script("consumer.wait", "hold");
    let run = start(
        &world,
        "adoption-deferred",
        vec![engine(), consumer(Some("fast"))],
    );

    // After the engine has landed — so the baseline its publication captured is
    // the version that was out then rather than the one about to be — and after
    // the consumer's turn has opened, so what the note meets is a turn that
    // exists and has no lever rather than a dispatch that has not spoken yet.
    world.until("the consumer's turn to open", |world| {
        world
            .events_of(&run, "turn-started")
            .iter()
            .any(|event| event["labels"]["node"] == "consumer")
    });
    releases_at(&answer, "0.2.0");
    world.until("the release to be adopted", |world| {
        !world.events_of(&run, "release-adopted").is_empty()
    });

    let adopted = world.events_of(&run, "release-adopted");
    assert_eq!(adopted.len(), 1, "the note was delivered more than once");
    assert_eq!(
        adopted[0]["payload"]["delivery"],
        json!("next"),
        "a note with no turn to reach was recorded as having reached one"
    );
    // The lever was pulled and answered, which is what tells this apart from a
    // note nobody tried to deliver.
    let interrupted = world.events_of(&run, "turn-interrupted");
    assert_eq!(interrupted.len(), 1, "{interrupted:?}");
    assert_eq!(interrupted[0]["payload"]["delivered"], json!(false));
    assert_eq!(interrupted[0]["labels"]["node"], json!("consumer"));

    world.release("consumer.go");
    world.until("the run to settle", |world| {
        world.events_of(&run, "node-settled").len() == 2
    });
    // The turn that was running never saw it, and its own prose could not have
    // carried it — the task was rendered before the release existed.
    let dispatched = tasks_of(&world, "consumer");
    assert_eq!(dispatched.len(), 1, "{dispatched:?}");
    assert!(
        !dispatched[0].contains("0.2.0"),
        "a version that did not exist at launch reached the dispatch that launched:\n{}",
        dispatched[0]
    );
    assert!(redirected(&world, &run, "consumer").is_empty());
}

/// A `run:<id>#<node>` dependency is pinned against git like any other outside
/// the node's repository, and its row is read out of the **upstream run's own
/// ledger**.
///
/// It is out-of-repository whatever repository it lands in: the branch belongs to
/// another run, so the stack placement this crate makes from its own run's
/// settlements cannot reach it and a git pin is the only thing a worker can hold.
#[test]
fn a_cross_dag_dependency_is_pinned_against_git_and_named_from_the_upstreams_ledger() {
    // The host never lands the consumer's change request, so its publication reads the merge
    // path again on a doubling backoff before the run settles: waits the journey's clock is
    // moved through as they are scheduled. And each publication waits on its auto-merge for
    // onevcs's own checks bound, on onevcs's own clock, which no journey's moves: named short
    // through onevcs's setting.
    let world = watching("adoption-crossdag")
        .on_journey_clock()
        .with_env("ONEVCS_CHECKS_TIMEOUT_SECONDS", "0.2");
    let _backoffs = world.clock().passing(&["wait:merge-path"]);
    world.write_graphs();
    // The consumer opens a change request, so the temporary pin it is launched
    // against is held as a draft should it finish before the release; on an
    // identity that opens none it would be held unlanded instead. Which
    // repository the journey's own subject — a cross-DAG pin read off the
    // upstream run's ledger — belongs to is untouched by that.
    let (engine_repo, _consumer) = two_repositories_opening_a_change(&world);
    let (script, answer) = world.probe_in(&engine_repo, ENGINE);
    world.releases(&automated(&script));
    releases_at(&answer, "0.1.0");

    // The upstream lands the engine's work in a run of its own, and settles.
    let upstream = start(&world, "adoption-upstream", vec![engine()]);
    world.until("the upstream to settle", |world| {
        world.run_file(&upstream, "result.json").is_file()
    });

    // A second run, whose one node depends on that node of that run.
    let mut across = consumer(Some("fast"));
    across["deps"] = json!([format!("run:{upstream}#engine")]);
    across["consumes"] = json!({format!("run:{upstream}#engine"): "crate"});
    world.script("consumer.turn-open", "");
    world.script("consumer.wait", "hold");
    let run = start(&world, "adoption-crossdag", vec![across]);
    world.until("the consumer's turn to open", |world| {
        !world.events_of(&run, "turn-started").is_empty()
    });

    // The row is the upstream run's, read off its ledger: this run never
    // dispatched the engine and has no settlement of its own to read.
    let task = task_of(&world, "consumer");
    let row = task
        .lines()
        .find(|line| line.starts_with(&format!("| run:{upstream}#engine |")))
        .unwrap_or_else(|| panic!("no row for the cross-DAG dependency:\n{task}"))
        .to_owned();
    let cells: Vec<&str> = row.trim_matches('|').split('|').map(str::trim).collect();
    assert_eq!(cells[1], "github.com/owner/engine", "row: {row}");
    assert_eq!(
        cells[2],
        branch_of(&world, &upstream, "engine"),
        "the branch cell is not the branch the upstream published from: {row}"
    );
    assert_eq!(
        cells[3],
        landing_commit(&world, &upstream, "engine"),
        "the commit cell is not the landing the upstream observed: {row}"
    );
    assert_eq!(cells[4], "crate", "row: {row}");

    // And the release it is waiting on reaches it, named by the dependency the
    // plan wrote rather than by a node this graph has.
    releases_at(&answer, "0.2.0");
    world.until("the release to be adopted", |world| {
        !world.events_of(&run, "release-adopted").is_empty()
    });
    let arrived = world.events_of(&run, "release-arrived");
    assert_eq!(arrived.len(), 1, "{arrived:?}");
    assert_eq!(
        arrived[0]["payload"]["dep"],
        json!(format!("run:{upstream}#engine"))
    );
    assert_eq!(arrived[0]["payload"]["version"], json!("0.2.0"));

    world.release("consumer.go");
    world.until("the run to settle", |world| {
        !world.events_of(&run, "node-settled").is_empty()
    });
}

/// A delivery that was attempted and **broke** leaves the note owed rather than
/// recorded, and the node is told once the lever works again.
///
/// The one answer that is neither "it reached the turn" nor "there was no turn to
/// reach": a run that recorded the note as delivered when the lever failed would
/// never try again, and the worker would go on pinning against git with the
/// release out.
#[test]
fn a_delivery_that_broke_leaves_the_note_owed_and_is_tried_again() {
    let world = watching("adoption-lever-broken");
    world.write_graphs();
    let (engine_repo, _consumer) = two_repositories(&world);
    let (script, answer) = world.probe_in(&engine_repo, ENGINE);
    world.releases(&automated(&script));
    releases_at(&answer, "0.1.0");

    let broken = world.fakes.join("interrupt.fail");
    world.script("interrupt.fail", "");
    world.script("consumer.turn-open", "");
    world.script("consumer.wait", "hold");
    let run = start(
        &world,
        "adoption-lever-broken",
        vec![engine(), consumer(Some("fast"))],
    );
    world.until("the consumer's turn to open", |world| {
        world
            .events_of(&run, "turn-started")
            .iter()
            .any(|event| event["labels"]["node"] == "consumer")
    });

    releases_at(&answer, "0.2.0");
    // The release arrives and the delivery breaks: the arrival is reported, and
    // the adoption is not — because it has not happened.
    world.until("the release to arrive", |world| {
        !world.events_of(&run, "release-arrived").is_empty()
    });
    assert!(
        world.events_of(&run, "release-adopted").is_empty(),
        "a note whose delivery broke was recorded as delivered"
    );

    // Mend the lever, and the note this run still owes is delivered.
    std::fs::remove_file(&broken).expect("the broken lever is mended");
    world.until("the note to be delivered", |world| {
        !world.events_of(&run, "release-adopted").is_empty()
    });
    let adopted = world.events_of(&run, "release-adopted");
    assert_eq!(adopted.len(), 1, "the note was delivered more than once");
    assert_eq!(adopted[0]["payload"]["delivery"], json!("live"));

    world.release("consumer.go");
    world.until("the run to settle", |world| {
        world.events_of(&run, "node-settled").len() == 2
    });
    // Said with what the run recorded about the consumer's turns and the note, so
    // a failure names which half went missing — the redirection the turn read, or
    // the turn's own report of it reaching the store — rather than only that the
    // text was not there.
    let note = redirected(&world, &run, "consumer");
    assert!(
        note.contains("crate 0.2.0"),
        "the running turn did not report the note it was redirected with: {note:?}\n\
         the consumer's turn activity: {:?}\nthe note's record: {adopted:?}",
        world
            .journal(&run)
            .into_iter()
            .filter(
                |event| event["labels"]["node"] == "consumer" && event["kind"] == "turn-activity"
            )
            .map(|event| event["payload"]["redirected"].clone())
            .collect::<Vec<_>>(),
    );
}

/// The note a running turn could not take **rides the node's next dispatch**, and
/// is consumed by it.
///
/// The other half of the deferred delivery: the journey above proves the note is
/// *owed*, and this one proves the owing is honoured. What puts the node back on
/// the frontier is the pair the contract already documents for idling one and
/// picking it up again — `cancel` then `requeue` — and the second dispatch is
/// handed the note under `## Planner context`, disclaiming itself exactly as a
/// planner's own note does.
///
/// A direct agent node, so the second dispatch is a dispatch and nothing else:
/// a lifecycle node put back on the frontier re-opens a session and republishes a
/// branch its base already carries, which is a different journey's subject.
#[test]
fn a_deferred_arrival_note_rides_the_next_dispatch_and_is_consumed_by_it() {
    let world = watching("adoption-carried");
    world.write_graphs();
    let (engine_repo, _consumer) = two_repositories(&world);
    let (script, answer) = world.probe_in(&engine_repo, ENGINE);
    world.releases(&automated(&script));
    releases_at(&answer, "0.1.0");

    // No lever, so the note is deferred; and a second node held open beside it,
    // because the loop returns as soon as nothing can move and a requeue needs a
    // driver to pick it up.
    world.script("consumer.no-lever", "");
    world.script("consumer.turn-open", "");
    world.script("consumer.wait", "hold");
    world.script("keeper.wait", "hold");
    let mut carried = crate::harness::agent("consumer", &[ENGINE]);
    carried["adoption"] = json!("fast");
    let run = start(
        &world,
        "adoption-carried",
        vec![engine(), carried, crate::harness::agent("keeper", &[])],
    );

    world.until("the consumer's turn to open", |world| {
        world
            .events_of(&run, "turn-started")
            .iter()
            .any(|event| event["labels"]["node"] == "consumer")
    });
    releases_at(&answer, "0.2.0");
    world.until("the release to be adopted", |world| {
        !world.events_of(&run, "release-adopted").is_empty()
    });
    let adopted = world.events_of(&run, "release-adopted");
    assert_eq!(adopted[0]["payload"]["delivery"], json!("next"));

    // Idle it and put it back: what it is handed the second time is what the
    // note was owed to. `cancel` takes a node that is pending or running, so it
    // comes while the turn is still held; `requeue` refuses while the dispatch it
    // asked to stop is still in flight, so it is retried until that one has gone.
    let envelope = |commands: Value| json!({"version": 2, "commands": commands}).to_string();
    world
        .run_with_stdin(
            &["reply", &run],
            &envelope(json!([{"op": "cancel", "id": "consumer"}])),
        )
        .exited(0);
    world.release("consumer.go");
    world.until("the cancelled dispatch to have gone", |world| {
        world
            .run_with_stdin(
                &["reply", &run],
                &envelope(json!([{"op": "requeue", "id": "consumer"}])),
            )
            .code
            == 0
    });
    world.until("the node to be dispatched again", |world| {
        tasks_of(world, "consumer").len() == 2
    });

    let dispatched = tasks_of(&world, "consumer");
    assert!(
        dispatched[1].contains("## Planner context")
            && dispatched[1].contains("github.com/owner/engine — crate 0.2.0")
            && dispatched[1].contains("Move from the git pin to that released version"),
        "the next dispatch was not handed the note it was owed:\n{}",
        dispatched[1]
    );
    assert!(
        dispatched[1].contains("adds no acceptance criteria"),
        "the carried note did not disclaim itself:\n{}",
        dispatched[1]
    );
    assert!(
        !dispatched[0].contains("0.2.0"),
        "a version that did not exist at launch reached the dispatch that launched"
    );

    // And it carried exactly one dispatch: nothing owes it again.
    world.release("keeper.go");
    world.until("the run to settle", |world| {
        world.run_file(&run, "result.json").is_file()
    });
    assert_eq!(
        tasks_of(&world, "consumer")
            .iter()
            .filter(|task| task.contains("crate 0.2.0"))
            .count(),
        1,
        "the note outlived the dispatch that took it"
    );
}

/// A fast-adoption node whose dependency lands in its **own** repository gets no
/// reference block and waits for no release: the lifecycle already puts that
/// dependency's work under it, and nothing here changes that.
///
/// The other half of the fast-adoption promise, and the one that is easy to
/// break: the block exists for work a worker cannot reach from its own branch,
/// and a dependency in the same repository is exactly the work it can.
#[test]
fn a_dependency_inside_the_nodes_own_repository_is_not_pinned_against_git() {
    let world = watching("adoption-same-repo");
    world.write_graphs();
    let repository = world.repository("local-direct", &[]);
    let (script, answer) = world.probe_in(&repository, "service");
    // The consumer's *own* repository releases something, so nothing here is
    // spared a row by there being no release to wait for — which is what would
    // make this journey pass without proving anything.
    world.releases(&document(&script, "").replace("name: engine", "name: service"));
    releases_at(&answer, "0.1.0");
    let declares = world.on_onevcs(|| onevcs::release_targets("service"));
    assert!(
        declares.is_ok_and(|releases| !releases.targets.is_empty()),
        "this journey's own repository declares no release target, so it proves nothing"
    );

    let mut first = lifecycle("first", &[]);
    first["title"] = json!("feat: ship first");
    let mut second = lifecycle("second", &["first"]);
    second["title"] = json!("feat: ship second");
    second["adoption"] = json!("fast");
    let run = start(&world, "adoption-same-repo", vec![first, second]);
    world.until("both nodes to settle", |world| {
        world.events_of(&run, "node-settled").len() == 2
    });

    let task = task_of(&world, "second");
    assert!(
        !task.contains(CROSS_REPO_REFERENCES_HEADING),
        "a dependency in the node's own repository was rendered as a git pin:\n{task}"
    );
    for kind in ["release-wait", "release-arrived", "release-adopted"] {
        assert!(
            world.events_of(&run, kind).is_empty(),
            "a dependency in the node's own repository started a `{kind}`"
        );
    }
    // And both nodes' work reached the base, which is the second having been cut
    // from a base that already carried the first — the stacking this crate has
    // always done, unchanged.
    for node in ["first", "second"] {
        assert!(
            repository.base_file(&format!("{node}.md")).is_some(),
            "{node}'s work did not reach the base"
        );
    }
}

/// A published-adoption node is **not scheduled at all** while its
/// out-of-repository dependency is unreleased, and is started by nothing but an
/// answer of released.
#[test]
fn a_published_node_is_held_until_the_release_answers_and_by_nothing_else() {
    let world = watching("adoption-published");
    world.write_graphs();
    let (engine_repo, _consumer) = two_repositories(&world);
    let (script, answer) = world.probe_in(&engine_repo, ENGINE);
    // The engine declares what a consumer does with a release of it. A published
    // node never holds a git pin and is never sent an arrival note, so its
    // reference block is the only place that instruction — or the version it
    // names — can ever reach it.
    world.releases(&instructed(&script));
    releases_at(&answer, "0.1.0");

    let run = start(
        &world,
        "adoption-published",
        vec![engine(), consumer(Some("published"))],
    );
    world.until("the engine to settle", |world| {
        world
            .events_of(&run, "node-settled")
            .iter()
            .any(|event| event["labels"]["node"] == "engine")
    });
    // The wait is surfaced, and goes on being surfaced once the probe has
    // answered: a probe that ran and said the version has not moved is
    // `not-released`, which is an answer and still not a release.
    world.until("the probe's answer to reach the wait", |world| {
        answered(world, &run, "consumer") == Some("not-released".to_owned())
    });

    // Its dependency has settled `done`, so it is ready by every rule the graph
    // has — and it has not been dispatched, because the release has not arrived.
    assert!(
        !dispatched(&world, &run, "consumer"),
        "a published node was dispatched with its dependency unreleased"
    );
    let entries = awaiting(&world, &run, "consumer");
    assert_eq!(entries.len(), 1, "{entries:?}");
    assert_eq!(entries[0]["identity"], json!("github.com/owner/engine"));
    assert_eq!(entries[0]["target"], json!("crate"));
    assert_eq!(entries[0]["style"], json!("automated"));
    assert!(
        entries[0]["waited_seconds"].is_number() && entries[0]["since"].is_string(),
        "the wait does not say how long it has been: {entries:?}"
    );
    assert!(
        entries[0].get("action").is_none(),
        "an automated wait carries an action nobody has to perform: {entries:?}"
    );
    // And the hold itself is on the run's own record, naming which dependency's
    // release is holding it and nothing more: what that wait *is* — the identity,
    // the target, the style, how long it has been on — stays on `release-wait`,
    // which is the only account of it.
    let holds: Vec<Value> = world
        .events_of(&run, "node-held")
        .into_iter()
        .filter(|event| event["labels"]["node"] == "consumer")
        .collect();
    let hold = holds
        .last()
        .unwrap_or_else(|| panic!("a released hold was not reported: {holds:?}"));
    // The dependency that produces the release held it first, while that node was
    // still running; what holds it now is the release itself.
    assert_eq!(
        hold["payload"]["reasons"],
        json!([{ "kind": "release", "awaiting": [ENGINE] }]),
        "the hold does not name the dependency whose release it waits on: {holds:?}"
    );
    let entry = hold["payload"]["reasons"][0]
        .as_object()
        .expect("one reason");
    assert_eq!(
        entry.keys().collect::<Vec<&String>>(),
        vec!["kind", "awaiting"],
        "the hold copies the wait's own account of itself"
    );

    let surface = wait_surface(&world, &run, "consumer");
    assert!(
        surface.contains("automated release") && surface.contains("waiting on 1 release"),
        "the surface does not name what is awaited or how:\n{surface}"
    );
    assert!(
        surface.contains("Nothing times this out and nothing will fail the node"),
        "the surface does not say the wait is indefinite:\n{surface}"
    );

    // The wait is repeated rather than stated once, so it cannot go silent.
    world.until("the wait to be surfaced again", |world| {
        world
            .events_of(&run, "planner-surface-queued")
            .iter()
            .filter(|event| event["payload"]["kind"] == "release-wait")
            .count()
            > 1
    });
    // And nothing about the elapsed time started it.
    assert!(
        !dispatched(&world, &run, "consumer"),
        "waiting longer is what started a held node"
    );

    // Only the release does — and the node proceeds well inside the minute the
    // loop promises for one, because the answer wakes it rather than waiting for
    // an interval of the loop's own.
    let arrived = std::time::Instant::now();
    releases_at(&answer, "0.2.0");
    world.until("the held node to run", |world| {
        world.events_of(&run, "node-settled").len() == 2
    });
    let waited = arrived.elapsed();
    assert!(
        waited < std::time::Duration::from_secs(60),
        "a held node waited {waited:?} for a release that had arrived"
    );
    assert!(dispatched(&world, &run, "consumer"));
    // The hold cleared carrying what had been holding it.
    let unheld: Vec<Value> = world
        .events_of(&run, "node-unheld")
        .into_iter()
        .filter(|event| event["labels"]["node"] == "consumer")
        .collect();
    assert_eq!(unheld.len(), 1, "{unheld:?}");
    assert_eq!(
        unheld[0]["payload"]["released"],
        json!([{ "kind": "release", "awaiting": [ENGINE] }])
    );
    // It launched *after* the release, so its block names the version it is
    // building against rather than a git pin — and this is the only place that
    // version ever reaches it, because nothing sends a published node the arrival
    // note it never needed.
    let task = task_of(&world, "consumer");
    let block = task
        .split_once(CROSS_REPO_REFERENCES_HEADING)
        .map(|(_, rest)| rest.to_owned())
        .unwrap_or_else(|| panic!("a published node's task carries no reference block:\n{task}"));
    let row = block
        .lines()
        .find(|line| line.starts_with("| engine |"))
        .unwrap_or_else(|| panic!("no row for the engine dependency:\n{block}"));
    let cells: Vec<&str> = row.trim_matches('|').split('|').map(str::trim).collect();
    assert_eq!(cells[1], "github.com/owner/engine", "row: {row}");
    assert_eq!(cells[4], "crate", "row: {row}");
    assert_eq!(
        cells[5], "0.2.0",
        "a node that waited for the release was not told the version it got: {row}"
    );
    assert!(
        block.contains("those versions rather than against a git reference"),
        "a node whose dependency released was told it had launched without one:\n{block}"
    );
    assert!(
        block.contains(
            "Raise the engine pin in [workspace.dependencies] to 0.2.0, not the twelve pins \
             below it."
        ),
        "the producer's own instruction did not reach the published node:\n{block}"
    );
    assert!(
        block.contains("This reports observed state and adds no acceptance criteria."),
        "the producer's instruction is not framed as observed state:\n{block}"
    );
    // And no note: the arrival mechanism filters to fast adoption, correctly.
    assert!(
        world.events_of(&run, "release-adopted").is_empty(),
        "a published node, which never held a git pin, was told to move off one"
    );
    let settled = world.events_of(&run, "node-settled");
    for event in &settled {
        assert_ne!(
            event["payload"]["status"],
            json!("failed"),
            "a node the wait held was failed: {event}"
        );
    }
    // And its driver ends of itself — which is when a profiled driver writes the
    // `wait:release-poll` span that
    // `profiling::a_profiled_journeys_waits_are_recorded_under_what_they_waited_on` reads: its
    // lock is let go before that, and teardown would otherwise end the driver first.
    world.until_driver_exited(&run);
}

// llmlint: ignore-block[expensive_tests_stay_behind_their_own_edge] the edge this journey needs
// is the crate under test itself — its own release watch raising the wait, its own `next`
// withholding it, a real probe subprocess and a real `onevcs` publication — and the one
// separately edged test project's input begins at `{workspaceRoot}/src/**/*`, so a project of
// its own would declare the same dependency and skip nothing. It lives beside the hold journeys
// in this file, which is where a reader looks for one.
/// A wait surface queued about a hold is handed out while the hold is on, and
/// **withheld** once the hold has cleared — whether the pass that queued it or a
/// later one cleared it — so a reader is never sent after a hold that ended
/// before they got to the queue.
///
/// The defect this closes: a surface is written in the present tense and handed
/// out whenever a reader gets to it, and the queue holds a backlog. A wait queued
/// before a release arrived was still waiting after the node it described had
/// been unheld and dispatched, and a reader handed it minutes later went looking
/// for a hold that no longer existed. So delivery is **delayed across the
/// unhold** here: one wait is read while the node is held, the rest are left in
/// the queue while the release arrives and the node starts, and only then is the
/// queue drained.
#[test]
fn a_wait_queued_about_a_hold_that_has_since_cleared_is_withheld_from_the_reader() {
    let world = watching("adoption-stale-wait");
    world.write_graphs();
    let (engine_repo, _consumer) = two_repositories(&world);
    let (script, answer) = world.probe_in(&engine_repo, ENGINE);
    world.releases(&automated(&script));
    releases_at(&answer, "0.1.0");

    let run = start(
        &world,
        "adoption-stale-wait",
        vec![engine(), consumer(Some("published"))],
    );
    world.until("the probe's answer to reach the wait", |world| {
        answered(world, &run, "consumer") == Some("not-released".to_owned())
    });
    assert!(!dispatched(&world, &run, "consumer"));

    // A genuine hold raises its wait and the wait reaches a reader: the first
    // claim hands out the wait, recorded as delivered.
    let read = world.run(&["next", &run]);
    read.exited(0);
    assert_eq!(read.json()["status"], json!("surface"), "{}", read.stdout);
    assert_eq!(
        read.json()["surface"]["kind"],
        json!("release-wait"),
        "a held node's wait was not what the reader was handed: {}",
        read.stdout
    );
    assert_eq!(read.json()["surface"]["workstream"], json!("consumer"));
    assert!(
        !read.stderr.contains("withheld"),
        "a wait about a hold still on was withheld: {}",
        read.stderr
    );
    assert_eq!(
        delivered_waits(&world, &run).len(),
        1,
        "the delivered wait was not recorded as delivered"
    );

    // Every other wait queued so far is read too — the probe answering after
    // the first was queued made the hold say a second thing — so what is queued
    // next is queued behind every read.
    read_waits(&world, &run);
    let delivered = delivered_waits(&world, &run).len();

    // And goes on raising it: the wait is queued again behind the reads and
    // sits there unread while the node stays held — once, since an unchanged
    // wait is not queued again while one is unread.
    let read_after = queued_waits(&world, &run).len();
    world.until("the wait to be queued again after the read", |world| {
        queued_waits(world, &run).len() > read_after
    });
    assert!(!dispatched(&world, &run, "consumer"));

    // The release arrives while those waits sit unread; the hold clears and the
    // node starts. Every wait in the queue is now about a hold that is over.
    releases_at(&answer, "0.2.0");
    world.until("the held node to be unheld and dispatched", |world| {
        world
            .events_of(&run, "node-unheld")
            .iter()
            .any(|event| event["labels"]["node"] == "consumer")
            && dispatched(world, &run, "consumer")
    });
    let queued_before_the_start = queued_waits(&world, &run).len();
    assert!(
        queued_before_the_start > read_after,
        "the recurring wait was not in the queue when the hold cleared"
    );

    // Drained only now. Not one of the stale waits reaches the reader, and each
    // one withheld is said on stderr naming the record that ended the hold; what
    // else the run queued in the meantime is handed out exactly as before.
    let mut withheld = String::new();
    loop {
        let read = world.run(&["next", &run]);
        read.exited(0);
        withheld.push_str(&read.stderr);
        if read.json()["status"] != json!("surface") {
            break;
        }
        assert_ne!(
            read.json()["surface"]["kind"],
            json!("release-wait"),
            "a wait about a hold that had cleared was handed to the reader:\n{}",
            read.stdout
        );
    }
    assert!(
        withheld.contains("withheld a stale `release-wait` surface")
            && withheld.contains("node 'consumer' is not held any more")
            && (withheld.contains("`node-unheld`") || withheld.contains("`node-dispatched`")),
        "the withheld waits were not said, or not said with what ended the hold:\n{withheld}"
    );
    assert_eq!(
        withheld
            .matches("withheld a stale `release-wait` surface")
            .count(),
        queued_before_the_start - delivered,
        "not every wait queued before the hold cleared was withheld:\n{withheld}"
    );
    // The record agrees: the waits delivered while the node was held are the
    // only ones ever delivered, the withheld ones stand as queued and nothing
    // more, and nothing is left waiting for a reader.
    assert_eq!(
        delivered_waits(&world, &run).len(),
        delivered,
        "a stale wait was recorded as delivered: {:?}",
        delivered_waits(&world, &run)
    );
    assert!(
        !world
            .run(&["runs"])
            .exited(0)
            .stdout
            .contains("planner update(s) waiting"),
        "the withheld waits are still counted as unread"
    );

    world.until("the run to settle", |world| {
        world.events_of(&run, "node-settled").len() == 2
    });
    for event in world.events_of(&run, "node-settled") {
        assert_ne!(event["payload"]["status"], json!("failed"), "{event}");
    }
}

fn queued_waits(world: &World, run: &str) -> Vec<Value> {
    world
        .events_of(run, "planner-surface-queued")
        .into_iter()
        .filter(|event| {
            event["payload"]["kind"] == "release-wait" && event["labels"]["node"] == "consumer"
        })
        .collect()
}

fn delivered_waits(world: &World, run: &str) -> Vec<Value> {
    world
        .events_of(run, "planner-surfaced")
        .into_iter()
        .filter(|event| {
            event["payload"]["kind"] == "release-wait" && event["labels"]["node"] == "consumer"
        })
        .collect()
}
// llmlint: ignore-end[expensive_tests_stay_behind_their_own_edge]

// llmlint: ignore-block[expensive_tests_stay_behind_their_own_edge] the edge this asks
// for does not exist here, for the reason `driver.rs` and `views.rs` give: the one
// separately edged test project's input begins at `{workspaceRoot}/src/**/*`, so a journey
// behind it is invalidated by the same unrelated source changes. These three journeys are of
// the release hold in `src/release.rs` and `src/engine.rs`, driven through the reconcile loop, which any change
// under `src/` can move, and they live beside the forty-odd adoption journeys in this file,
// which is where a reader looks for one and what `just test-e2e` already runs on its own.
/// A `published` node whose dependency **cannot be described** on the pass it
/// becomes ready is held on that pass — not launched as if it had no
/// out-of-repository dependency — and its hold names the dependency it could not
/// resolve until a later pass can.
///
/// The failure this closes is the release-adoption mechanism failing open. What a
/// dependency's repository releases is read from the host on the pass the consumer
/// first becomes ready, and a read that does not go through then — here, a
/// release-targets document an operator has half-rewritten — used to leave the
/// node with no dependency set at all, which the hold read as *no dependency*:
/// dispatched at once, against work no release carried, with no probe run and no
/// hold on the record. So the unreadable read is put exactly where it bites,
/// between the dependency's landing and the consumer's first ready pass. The
/// dependency lands and is baselined under a document the host can read, the
/// consumer is kept from readiness by a human action, and the document is broken
/// before that action is taken and a fresh driver meets the ready consumer.
///
/// Held, and then released the only way a release hold is: the document is
/// repaired, a later pass resolves the dependency, the probe runs and answers, and
/// nothing but an answer of released starts the node.
///
/// Two releasing repositories rather than one, because the hold names **every**
/// dependency it could not describe rather than the first it met: a reader of
/// the wait sees all of what the node is held on, and one that stopped at the
/// first would have a second appear only once the first was fixed.
#[test]
fn a_published_node_whose_dependency_cannot_be_resolved_is_held_until_it_can_be() {
    let world = watching("adoption-unresolved");
    world.write_graphs();
    let (engine_repo, _consumer) = two_repositories(&world);
    let tool_repo = world.extra_repository("tool");
    let (script, answer) = world.probe_in(&engine_repo, ENGINE);
    let (tool_script, tool_answer) = world.probe_in(&tool_repo, "tool");
    let readable = two_that_release(&script, "tool", &tool_script);
    world.releases(&readable);
    releases_at(&answer, "0.1.0");
    releases_at(&tool_answer, "1.0.0");

    // The consumer is ready only once a person has acted, so both dependencies
    // land and settle under a document this host can read — each release
    // baseline is captured at its landing — and the moment the consumer becomes
    // ready is one this journey chooses.
    let mut packager = lifecycle("packager", &[]);
    packager["repo"] = json!("tool");
    let mut consumer = consumer(Some("published"));
    consumer["deps"] = json!([ENGINE, "packager", "approve"]);
    let run = start_attached(
        &world,
        "adoption-unresolved",
        vec![engine(), packager, human("approve", &[]), consumer],
    );
    // The driver the paused launch handed its run to is ended, as a host going down
    // would end it: the run waits on its decision with nothing driving it, for an adoption.
    world.paused_and_ended(&run);
    for landed in [ENGINE, "packager"] {
        assert_eq!(
            settled_status(&world, &run, landed).as_deref(),
            Some("done")
        );
    }
    assert!(!dispatched(&world, &run, "consumer"));
    assert!(
        world.events_of(&run, "release-wait").is_empty(),
        "a node that was not ready was reported waiting on a release"
    );
    let baselined = (world.probe_runs(ENGINE), world.probe_runs("tool"));

    // The document stops being readable — a rewrite caught halfway — and the
    // consumer becomes ready to a driver that has never read it.
    world.releases("version: 1\nrepositories: [\n");
    world.run(&["attest", &run, "approve"]).exited(0);
    world.run(&["adopt", &run, "--detach"]).exited(0);

    world.until(
        "the unresolved dependencies to hold the consumer",
        |world| answered(world, &run, "consumer") == Some("unresolved".to_owned()),
    );
    assert!(
        !dispatched(&world, &run, "consumer"),
        "a published node was dispatched with its dependencies unresolved:\n{}",
        world.dump()
    );
    assert_eq!(
        (world.probe_runs(ENGINE), world.probe_runs("tool")),
        baselined,
        "a probe was run for a dependency the run could not yet describe"
    );
    // The wait names **both** dependencies it could not resolve and says why, in
    // the sibling's own words about the document; what it could not read — the
    // identity, the target, the style — it does not invent.
    let entries = awaiting(&world, &run, "consumer");
    assert_eq!(
        entries
            .iter()
            .map(|entry| entry["dep"].clone())
            .collect::<Vec<Value>>(),
        vec![json!(ENGINE), json!("packager")],
        "the wait does not name every dependency it could not resolve: {entries:?}"
    );
    for entry in &entries {
        assert_eq!(entry["last_answer"], json!("unresolved"), "{entry}");
        assert!(
            entry["reason"]
                .as_str()
                .is_some_and(|reason| reason.contains("malformed")),
            "the wait does not say why the dependency could not be resolved: {entry}"
        );
        for absent in ["identity", "target", "style"] {
            assert!(
                entry[absent].is_null(),
                "the wait invented a `{absent}` for a dependency it could not read: {entry}"
            );
        }
        assert!(
            entry["waited_seconds"].is_number() && entry["since"].is_string(),
            "the wait does not say how long it has been: {entry}"
        );
    }
    // The hold on the run's own record names them, exactly as a hold on an
    // unreleased dependency does. The wait is recorded ahead of the hold within
    // a pass, so the hold is waited for rather than read off the pass that
    // recorded the wait.
    let release_hold = json!([{ "kind": "release", "awaiting": [ENGINE, "packager"] }]);
    world.until("the hold to reach the record", |world| {
        world
            .events_of(&run, "node-held")
            .into_iter()
            .rfind(|event| event["labels"]["node"] == "consumer")
            .is_some_and(|hold| hold["payload"]["reasons"] == release_hold)
    });
    assert!(!dispatched(&world, &run, "consumer"));
    let surface = wait_surface(&world, &run, "consumer");
    for dep in [ENGINE, "packager"] {
        assert!(
            surface.contains(&format!("- {dep} — not yet resolved (")),
            "the surface does not name the unresolved dependency '{dep}':\n{surface}"
        );
    }
    assert!(
        surface.contains("malformed") && surface.contains("waiting on 2 release(s)"),
        "the surface does not say why or how many:\n{surface}"
    );

    // The wait is surfaced again while the dependencies stay unresolved, still
    // naming them: an unreadable document does not go quiet, once what it said
    // has been read.
    let surfaced = wait_surfaces_of(&world, &run, "consumer").len();
    world.until("the wait to be surfaced again", |world| {
        read_waits(world, &run);
        wait_surfaces_of(world, &run, "consumer").len() > surfaced
    });
    assert_eq!(
        answered(&world, &run, "consumer").as_deref(),
        Some("unresolved")
    );
    assert!(wait_surface(&world, &run, "consumer").contains("not yet resolved"));
    assert!(!dispatched(&world, &run, "consumer"));

    // The operator finishes the rewrite. A later pass describes both
    // dependencies, each probe runs, and each answers — and the answer is that
    // nothing has been released since the baseline, which is still not a release.
    world.releases(&readable);
    world.until("both resolved dependencies to be probed", |world| {
        awaiting(world, &run, "consumer")
            .iter()
            .filter(|entry| entry["last_answer"] == json!("not-released"))
            .count()
            == 2
    });
    assert!(
        world.probe_runs(ENGINE) > baselined.0 && world.probe_runs("tool") > baselined.1,
        "a probe did not run once its dependency resolved"
    );
    assert!(
        !dispatched(&world, &run, "consumer"),
        "resolving the dependencies is what started a held node"
    );
    let entries = awaiting(&world, &run, "consumer");
    assert_eq!(entries.len(), 2, "{entries:?}");
    for (entry, (dep, identity)) in entries.iter().zip([
        (ENGINE, "github.com/owner/engine"),
        ("packager", "github.com/owner/tool"),
    ]) {
        assert_eq!(entry["dep"], json!(dep), "{entry}");
        assert_eq!(entry["identity"], json!(identity), "{entry}");
        assert_eq!(entry["target"], json!("crate"), "{entry}");
        assert_eq!(entry["style"], json!("automated"), "{entry}");
    }

    releases_at(&answer, "0.2.0");
    world.until("the engine's release to arrive", |world| {
        world
            .events_of(&run, "release-arrived")
            .iter()
            .any(|event| event["payload"]["dep"] == json!(ENGINE))
    });
    assert!(
        !dispatched(&world, &run, "consumer"),
        "one of two releases started a node held on both"
    );

    releases_at(&tool_answer, "3.4.0");
    world.until("the held node to settle", |world| {
        settled_status(world, &run, "consumer").is_some()
    });
    assert_eq!(
        settled_status(&world, &run, "consumer").as_deref(),
        Some("done")
    );
    held_before_dispatched(&world, &run, "consumer");
    let unheld: Vec<Value> = world
        .events_of(&run, "node-unheld")
        .into_iter()
        .filter(|event| event["labels"]["node"] == "consumer")
        .collect();
    assert_eq!(
        unheld
            .last()
            .map(|event| event["payload"]["released"].clone()),
        Some(json!([{ "kind": "release", "awaiting": ["packager"] }])),
        "the hold cleared carrying something other than the last thing holding it: {unheld:?}"
    );
    let task = task_of(&world, "consumer");
    for (dependency, version) in [(ENGINE, "0.2.0"), ("packager", "3.4.0")] {
        let row = task
            .lines()
            .find(|line| line.starts_with(&format!("| {dependency} |")))
            .unwrap_or_else(|| panic!("no row for {dependency}:\n{task}"));
        assert!(
            row.contains(&format!("| {version} |")),
            "a node that waited for the release was not told the version it got: {row}"
        );
    }
}

/// A `published` node depending on a node a `retry` replaced is held and probed
/// on the **replacement**, exactly as one depending on the original would be.
///
/// The shape the defect was found in: a retry clones the node it supersedes under
/// a new id and rewires its dependents onto it, so the id the consumer's hold has
/// to resolve is one the plan never wrote. Held on the replacement's landing,
/// named by the replacement's id, at the target the plan stated against the
/// original — and started by nothing but the release.
#[test]
fn a_published_node_depending_on_a_retried_node_is_held_and_probed_on_the_replacement() {
    let world = watching("adoption-retried-dependency");
    world.write_graphs();
    let (engine_repo, _consumer) = two_repositories_opening_a_change(&world);
    let (script, answer) = world.probe_in(&engine_repo, ENGINE);
    world.releases(&automated(&script));
    releases_at(&answer, "0.1.0");
    world.script("gh.merged", "");

    // The first attempt fails its gate; the consumer states the target it takes
    // the engine at, keyed — as `consumes` is — by the id it depends on. A node
    // of its own holds the run open past that failure, so the retry below is
    // taken up by the driver that watched the failure rather than by a fresh one.
    world.script(&format!("{ENGINE}.fail"), "1");
    world.script("keeper.wait", "hold");
    let mut consumer = consumer(Some("published"));
    consumes_publishing_a_change(&mut consumer, json!({ ENGINE: "crate" }));
    let run = start(
        &world,
        "adoption-retried-dependency",
        vec![engine(), consumer, crate::harness::agent("keeper", &[])],
    );
    world.until("the first attempt to fail", |world| {
        settled_status(world, &run, ENGINE).as_deref() == Some("failed")
    });
    assert!(!dispatched(&world, &run, "consumer"));

    // The retry, as a planner writes one: a replacement under a new id, which
    // takes the failed node's edges — and the target keyed on its id — with it.
    let replacement = "engine-2";
    world.script(
        &format!("{replacement}.work"),
        &format!("{replacement} did its work for {run}\n"),
    );
    let mut node = engine();
    node["id"] = json!(replacement);
    node["title"] = json!(format!("feat: ship {replacement}"));
    world
        .run_with_stdin(
            &["reply", &run],
            &json!({"version": 2, "commands": [{"op": "retry", "id": ENGINE, "node": node}]})
                .to_string(),
        )
        .exited(0);
    world.until("the replacement to land", |world| {
        settled_status(world, &run, replacement).as_deref() == Some("done")
    });

    world.until("the probe's answer to reach the wait", |world| {
        answered(world, &run, "consumer") == Some("not-released".to_owned())
    });
    assert!(
        !dispatched(&world, &run, "consumer"),
        "a published node was dispatched with its retried dependency unreleased:\n{}",
        world.dump()
    );
    let entries = awaiting(&world, &run, "consumer");
    assert_eq!(entries.len(), 1, "{entries:?}");
    assert_eq!(entries[0]["dep"], json!(replacement));
    assert_eq!(entries[0]["identity"], json!("github.com/owner/engine"));
    assert_eq!(entries[0]["target"], json!("crate"));
    assert_eq!(entries[0]["style"], json!("automated"));
    // Every release hold on the record names the replacement and never the id it
    // superseded, which left the graph with the retry.
    let release_holds: Vec<Value> = world
        .events_of(&run, "node-held")
        .into_iter()
        .filter(|event| event["labels"]["node"] == "consumer")
        .flat_map(|event| {
            event["payload"]["reasons"]
                .as_array()
                .cloned()
                .unwrap_or_default()
        })
        .filter(|reason| reason["kind"] == "release")
        .collect();
    assert!(!release_holds.is_empty(), "no release hold was recorded");
    for reason in &release_holds {
        assert_eq!(
            reason["awaiting"],
            json!([replacement]),
            "a release hold named something other than the replacement: {reason}"
        );
    }

    releases_at(&answer, "0.2.0");
    world.until("the held node to settle", |world| {
        settled_status(world, &run, "consumer").is_some()
    });
    assert_eq!(
        settled_status(&world, &run, "consumer").as_deref(),
        Some("done")
    );
    held_before_dispatched(&world, &run, "consumer");
    let unheld: Vec<Value> = world
        .events_of(&run, "node-unheld")
        .into_iter()
        .filter(|event| event["labels"]["node"] == "consumer")
        .collect();
    assert_eq!(
        unheld
            .last()
            .map(|event| event["payload"]["released"].clone()),
        Some(json!([{ "kind": "release", "awaiting": [replacement] }])),
        "{unheld:?}"
    );
    let task = task_of(&world, "consumer");
    let row = task
        .lines()
        .find(|line| line.starts_with(&format!("| {replacement} |")))
        .unwrap_or_else(|| panic!("no row for the replacement:\n{task}"));
    let cells: Vec<&str> = row.trim_matches('|').split('|').map(str::trim).collect();
    assert_eq!(cells[1], "github.com/owner/engine", "row: {row}");
    assert_eq!(cells[4], "crate", "row: {row}");
    assert_eq!(cells[5], "0.2.0", "row: {row}");
    world.release("keeper.go");
    world.until("the run to settle", |world| {
        world.run_file(&run, "result.json").is_file()
    });
}

/// A `published` node made ready **later in the same pass** than the release
/// watch looked is held and probed before it is dispatched, not launched on the
/// strength of a watch that never saw it ready.
///
/// The other shape the defect was found in. A dependency whose work reached the
/// origin with its merge path unread holds its dependents, and what lifts that is
/// the loop reading the host again — after the release watch has already decided
/// what it holds this pass. The dependent it readies then reached the start of
/// that same pass with no hold, no probe and no wait on the record. Here the
/// engine's publication meets a host that goes dark, the landing is made with
/// git, and the loop finds it for itself.
#[test]
fn a_published_node_readied_in_the_pass_its_dependency_is_found_landed_is_held_first() {
    let world = watching("adoption-samepass")
        // One read inside the publication, so the engine settles unverified on
        // the host's outage rather than reading past it, and the loop's own
        // re-read is a second apart.
        .with_env("ONEPIPELINE_MERGE_PATH_READS", "1")
        .with_env("ONEPIPELINE_MERGE_PATH_BACKOFF_SECONDS", "1");
    world.write_graphs();
    let (engine_repo, _consumer) = two_repositories(&world);
    // Both repositories declared private, as the operator states it, so no host read
    // asks a repository's visibility: the outage below counts the reads this journey is
    // about.
    std::fs::write(
        world.onevcs_home().join("rules.yml"),
        "version: 4\n\
         rules:\n\
         \x20 - match: {host: github.com, owner: owner, name: engine}\n\
         \x20   publication: change-auto\n\
         \x20   approvals: none\n\
         \x20   visibility: private\n\
         \x20 - match: {owner: owner}\n\
         \x20   visibility: private\n\
         default:\n\
         \x20 publication: local-direct\n\
         \x20 approvals: none\n",
    )
    .expect("the rules file is written");
    // The closeout's read, the visibility probe the publication's public boundary
    // asks before it pushes, and the publication's own read are refused; every
    // read after them meets a host that answers.
    world.script("gh.outage", "3");
    let (script, answer) = world.probe_in(&engine_repo, ENGINE);
    world.releases(&automated(&script));
    releases_at(&answer, "0.1.0");

    let run = start(
        &world,
        "adoption-samepass",
        vec![engine(), consumer(Some("published"))],
    );
    world.until("the engine to settle unverified", |world| {
        world
            .events_of(&run, "node-settled")
            .iter()
            .any(|event| event["payload"]["outcome"] == "pushed-unverified")
    });
    assert!(!dispatched(&world, &run, "consumer"));
    let asked = world.probe_runs(ENGINE);

    // The landing, made with git under the trailer one leaves, and onto the
    // origin the loop reads it from.
    let branch = branch_of(&world, &run, ENGINE);
    let tip = crate::harness::git(&world, &engine_repo.checkout, &["rev-parse", &branch])
        .trim()
        .to_owned();
    crate::harness::git(
        &world,
        &engine_repo.checkout,
        &[
            "merge",
            "--no-ff",
            "-m",
            &format!("chore: land {branch}\n\nOnevcs-Landed-Commit: {tip}\n"),
            &branch,
        ],
    );
    crate::harness::git(&world, &engine_repo.checkout, &["push", "origin", "main"]);

    // Held or started, whichever the run does first: a hold recorded only after
    // the dispatch it should have prevented is the failure this is about.
    let held = |world: &World| {
        world.events_of(&run, "node-held").iter().any(|event| {
            event["labels"]["node"] == "consumer"
                && event["payload"]["reasons"]
                    .as_array()
                    .is_some_and(|reasons| {
                        reasons.contains(&json!({ "kind": "release", "awaiting": [ENGINE] }))
                    })
        })
    };
    world.until("the readied consumer to be held or started", |world| {
        held(world) || dispatched(world, &run, "consumer")
    });
    assert!(
        held(&world) && !dispatched(&world, &run, "consumer"),
        "a published node readied mid-pass was started without a release hold:\n{}",
        world.dump()
    );
    world.until("the consumer's release to be asked about", |world| {
        world.probe_runs(ENGINE) > asked
            && answered(world, &run, "consumer").is_some_and(|said| said != "no-answer-yet")
    });
    assert!(
        !dispatched(&world, &run, "consumer"),
        "a published node readied mid-pass was dispatched before its release answered:\n{}",
        world.dump()
    );
    let entries = awaiting(&world, &run, "consumer");
    assert_eq!(entries.len(), 1, "{entries:?}");
    assert_eq!(entries[0]["dep"], json!(ENGINE));
    assert_eq!(entries[0]["identity"], json!("github.com/owner/engine"));

    // What the probe can say of a landing nobody watched land is not a release,
    // so the person who can see one records it — and that is what starts it.
    releases_at(&answer, "0.2.0");
    onevcs_release(
        &world,
        &[
            "acknowledge",
            &branch,
            "--target",
            "crate",
            "--version",
            "0.2.0",
        ],
    );
    world.until("the held node to settle", |world| {
        settled_status(world, &run, "consumer").is_some()
    });
    assert_eq!(
        settled_status(&world, &run, "consumer").as_deref(),
        Some("done")
    );
    held_before_dispatched(&world, &run, "consumer");
} // llmlint: ignore-end[expensive_tests_stay_behind_their_own_edge]

/// The release hold on one node was recorded **before** its dispatch was.
///
/// The order they were written in, read off the store: a hold reported after the
/// dispatch it should have prevented is the failure this module's three journeys
/// above were written for.
fn held_before_dispatched(world: &World, run: &str, node: &str) {
    let journal = world.journal(run);
    let mine = |kind: &str| {
        journal
            .iter()
            .position(|event| event["kind"] == kind && event["labels"]["node"] == node)
    };
    let held = journal.iter().position(|event| {
        event["kind"] == "node-held"
            && event["labels"]["node"] == node
            && event["payload"]["reasons"]
                .as_array()
                .is_some_and(|reasons| reasons.iter().any(|reason| reason["kind"] == "release"))
    });
    let (Some(held), Some(dispatched)) = (held, mine("node-dispatched")) else {
        panic!(
            "'{node}' was not both held for a release and dispatched:\n{}",
            world.dump()
        );
    };
    assert!(
        held < dispatched,
        "'{node}' was dispatched (event {dispatched}) before its release hold was recorded \
         (event {held})"
    );
}

/// Start a run attached, so it settles before the journey moves the world under
/// the driver that adopts it.
///
/// Every lifecycle node writes a file, for the reason [`start`] gives.
fn start_attached(world: &World, name: &str, nodes: Vec<Value>) -> String {
    for node in &nodes {
        if node.get("repo").is_none() {
            continue;
        }
        let id = node["id"].as_str().expect("every node has an id");
        world.script(
            &format!("{id}.work"),
            &format!("{id} did its work for {name}\n"),
        );
    }
    let path = world.plan(name, &plan_of(name, nodes));
    world.run(&["start", &path, "--attach"]).settled();
    name.to_string()
}

/// Two producers, each stating its **own** instruction, and one block that
/// attributes each to the dependency it is about.
///
/// The one thing a single-dependency journey cannot show: with two, an
/// unattributed pair of instructions is one a worker cannot act on, so each is
/// named against the repository and target it belongs to. The second producer
/// writes its template in the two-layer `{% extends "producer" %}` form this build
/// does not register, which is a render this host cannot finish — and the block
/// carries the engine's own default for it rather than the dispatch failing over
/// the sentence under its table.
#[test]
fn two_producers_state_their_own_instructions_and_each_is_attributed_to_it() {
    let world = watching("adoption-two-producers");
    world.write_graphs();
    let (engine_repo, _consumer) = two_repositories(&world);
    let tool_repo = world.extra_repository("tool");
    let (script, answer) = world.probe_in(&engine_repo, ENGINE);
    let (tool_script, tool_answer) = world.probe_in(&tool_repo, "tool");
    world.releases(&two_that_instruct(&script, "tool", &tool_script));
    releases_at(&answer, "0.1.0");
    releases_at(&tool_answer, "1.0.0");

    let mut packager = lifecycle("packager", &[]);
    packager["repo"] = json!("tool");
    let mut waiting = consumer(Some("published"));
    waiting["deps"] = json!([ENGINE, "packager"]);
    let run = start(
        &world,
        "adoption-two-producers",
        vec![engine(), packager, waiting],
    );
    world.until("both producing nodes to settle", |world| {
        world.events_of(&run, "node-settled").len() == 2
    });
    assert!(
        !dispatched(&world, &run, "consumer"),
        "a published node was dispatched with its dependencies unreleased"
    );

    // Both releases arrive, so the held node starts against both versions.
    releases_at(&answer, "0.2.0");
    releases_at(&tool_answer, "3.4.0");
    world.until("the held node to settle", |world| {
        world.events_of(&run, "node-settled").len() == 3
    });

    let task = task_of(&world, "consumer");
    let block = task
        .split_once(CROSS_REPO_REFERENCES_HEADING)
        .map(|(_, rest)| rest.to_owned())
        .unwrap_or_else(|| panic!("the dispatched task carries no reference block:\n{task}"));
    for (dependency, version) in [("engine", "0.2.0"), ("packager", "3.4.0")] {
        let row = block
            .lines()
            .find(|line| line.starts_with(&format!("| {dependency} |")))
            .unwrap_or_else(|| panic!("no row for {dependency}:\n{block}"));
        let cells: Vec<&str> = row.trim_matches('|').split('|').map(str::trim).collect();
        assert_eq!(cells[5], version, "row: {row}");
    }
    assert!(
        block.contains(
            "github.com/owner/engine crate — Raise the engine pin in [workspace.dependencies] \
             to 0.2.0, not the twelve pins below it."
        ),
        "the first producer's instruction is not attributed to it:\n{block}"
    );
    assert!(
        block.contains(
            "github.com/owner/tool crate — Move from the git pin to that released version."
        ),
        "a template this host cannot render did not fall back to the default, attributed to \
         the producer that declared it:\n{block}"
    );
    // Neither producer's instruction escaped the frame that says it adds no bar.
    let opened = block
        .find("This reports observed state and adds no acceptance criteria.")
        .unwrap_or_else(|| panic!("the block states no observed-state frame:\n{block}"));
    let closed = block
        .find("none of it is a criterion of this node")
        .unwrap_or_else(|| panic!("the block does not close the frame:\n{block}"));
    for stated in ["Raise the engine pin", "Move from the git pin"] {
        let at = block.find(stated).expect("the instruction is in the block");
        assert!(
            opened < at && at < closed,
            "{stated:?} is rendered outside the frame:\n{block}"
        );
    }
    for event in world.events_of(&run, "node-settled") {
        assert_ne!(
            event["payload"]["status"],
            json!("failed"),
            "a node was failed over the sentence under its reference table: {event}"
        );
    }
}

/// Equal rendered instructions are stated once rather than repeated for every
/// dependency that declares them.
#[test]
fn two_producers_that_state_the_same_instruction_are_coalesced() {
    let world = watching("adoption-shared-instruction");
    world.write_graphs();
    let (engine_repo, _consumer) = two_repositories(&world);
    let tool_repo = world.extra_repository("tool");
    let (script, answer) = world.probe_in(&engine_repo, ENGINE);
    let (tool_script, tool_answer) = world.probe_in(&tool_repo, "tool");
    world.releases(&two_that_share_instruction(&script, "tool", &tool_script));
    releases_at(&answer, "0.1.0");
    releases_at(&tool_answer, "1.0.0");

    let mut packager = lifecycle("packager", &[]);
    packager["repo"] = json!("tool");
    let mut waiting = consumer(Some("published"));
    waiting["deps"] = json!([ENGINE, "packager"]);
    let run = start(
        &world,
        "adoption-shared-instruction",
        vec![engine(), packager, waiting],
    );
    world.until("both producing nodes to settle", |world| {
        world.events_of(&run, "node-settled").len() == 2
    });

    releases_at(&answer, "0.2.0");
    releases_at(&tool_answer, "3.4.0");
    world.until("the held node to settle", |world| {
        world.events_of(&run, "node-settled").len() == 3
    });

    let task = task_of(&world, "consumer");
    let block = task
        .split_once(CROSS_REPO_REFERENCES_HEADING)
        .map(|(_, rest)| rest)
        .unwrap_or_else(|| panic!("the dispatched task carries no reference block:\n{task}"));
    assert_eq!(
        block.matches(SHARED_INSTRUCTION).count(),
        1,
        "the shared instruction was not coalesced:\n{block}"
    );
    assert!(
        block.contains("github.com/owner/engine crate, github.com/owner/tool crate — Refresh the workspace lockfile."),
        "coalescing the shared instruction discarded one producer's attribution:\n{block}"
    );
}

/// Nodes awaiting **one** release put one question between them, are answered
/// together, and say so while they wait.
///
/// Three promises, against the real probe: a wait still expecting its first
/// answer reads `no-answer-yet` and never `not-answered`, no node is left
/// reporting no answer once a node beside it has one, and the three of them cost
/// one probe run a poll between them — the count that says the first two are
/// structural rather than luck.
#[test]
fn nodes_awaiting_one_release_put_one_question_and_are_answered_together() {
    let world = watching("adoption-one-question");
    world.write_graphs();
    let (engine_repo, _consumer) = two_repositories(&world);
    let (script, answer) = world.probe_in(&engine_repo, ENGINE);
    world.releases(&automated(&script));
    releases_at(&answer, "0.1.0");

    // Three of them, because two can straddle a round by luck and three cannot:
    // asked one at a time, the third waits out both of the others.
    let waiters = ["first", "second", "third"];
    let mut nodes = vec![engine()];
    for id in waiters {
        let mut node = crate::harness::agent(id, &[ENGINE]);
        node["adoption"] = json!("published");
        nodes.push(node);
    }
    let run = start(&world, "adoption-one-question", nodes);
    world.until("every wait to carry the probe's answer", |world| {
        waiters
            .iter()
            .all(|node| answered(world, &run, node) == Some("not-released".to_owned()))
    });

    for node in waiters {
        assert!(!dispatched(&world, &run, node), "{node} was dispatched");
    }
    // What every wait said, in the order the store holds it, because both of the
    // next two promises are about a *sequence*: a node reading `no-answer-yet` is
    // right until the first answer lands and wrong from that moment on.
    let mut waited: Vec<(String, String)> = Vec::new();
    for event in world.journal(&run) {
        if event["kind"] != "release-wait" {
            continue;
        }
        let node = event["labels"]["node"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        for entry in event["payload"]["awaiting"]
            .as_array()
            .unwrap_or(&Vec::new())
        {
            waited.push((
                node.clone(),
                entry["last_answer"].as_str().unwrap_or_default().to_owned(),
            ));
        }
    }
    // Each node's first wait is raised before anything can have answered it, and
    // says so — `no-answer-yet`, and never `not-answered`, which is the word for
    // a probe that ran and could not answer. This probe answers.
    for node in waiters {
        let first = waited.iter().find(|(who, _)| who == node);
        assert_eq!(
            first.map(|(_, said)| said.as_str()),
            Some("no-answer-yet"),
            "'{node}' reported its first wait as something other than a question still out",
        );
    }
    assert!(
        !wait_surface(&world, &run, "first").is_empty()
            && world
                .events_of(&run, "planner-surface-queued")
                .iter()
                .any(|event| event["payload"]["message"]
                    .as_str()
                    .unwrap_or_default()
                    .contains("last answer: no-answer-yet")),
        "no surface told a reader the probe was still out rather than broken"
    );
    // And no node was left reporting no answer after a node beside it had one.
    let mut answered_yet = false;
    for (node, said) in &waited {
        assert_ne!(
            said, "not-answered",
            "'{node}' reported a probe that answers as one that could not"
        );
        let carries = said == "not-released" || said == "released";
        assert!(
            carries || !answered_yet,
            "'{node}' still reports '{said}' for a release a node beside it has already been \
             answered about"
        );
        answered_yet |= carries;
    }
    assert!(
        answered_yet,
        "no wait carried the probe's answer at all, so this proved nothing"
    );

    // Counted over a window the probe's own tally marks out rather than over the
    // journey's elapsed time, because what is held is a **rate**: one probe run
    // for this release every `ONEPIPELINE_RELEASE_POLL_SECONDS`, however fast the
    // host is. One question per waiting node spends that budget three times over.
    world.until("the release to be asked about", |world| {
        world.probe_runs(ENGINE) >= 1
    });
    let before = world.probe_runs(ENGINE);
    let from = std::time::Instant::now();
    world.until(
        "the release to be asked about several times over",
        |world| world.probe_runs(ENGINE) >= before + ASKS,
    );
    let asked = world.probe_runs(ENGINE) - before;
    let over = from.elapsed().as_secs_f64();
    assert!(
        asked as f64 <= over / POLL_SECONDS as f64 + 2.0,
        "{asked} probes were run for one release in {over:.1}s, which is oftener than one \
         every {POLL_SECONDS}s — the nodes awaiting it are each buying their own copy of \
         one answer"
    );

    releases_at(&answer, "0.2.0");
    world.until("every node to settle", |world| {
        world.events_of(&run, "node-settled").len() == 4
    });
    let mut arrived = false;
    for event in world.journal(&run) {
        match event["kind"].as_str().unwrap_or_default() {
            "release-arrived" => arrived = true,
            "release-wait" => assert!(
                !arrived,
                "'{}' was still waiting on a release another node had already been handed: \
                 {event}",
                event["labels"]["node"],
            ),
            _ => {}
        }
    }
    assert!(arrived, "no release ever arrived, so this proved nothing");
    for event in world.events_of(&run, "node-settled") {
        assert_ne!(
            event["payload"]["status"],
            json!("failed"),
            "a node the wait held was failed: {event}"
        );
    }
}

/// The window one release's asks are counted over, on the journey's clock.
///
/// Three of the shipped minutes, because a rate is held over the interval it is a
/// rate on — a shorter window counts one ask or none whatever the run is doing,
/// which is the same count a watch that had stopped asking would leave — and the
/// floor is read off two consecutive asks of each run inside it.
const PACING_WINDOW: std::time::Duration = std::time::Duration::from_secs(3 * 60);

/// The shipped bound on how often one automated target's probe is run, in
/// seconds.
///
/// The suite's own copy of a constant the crate declares privately — this crate
/// publishes the contract's surface and nothing else — and the journey below
/// reads it in **both** directions against a real build: a ceiling, so a build
/// that shortened the interval fails it, and a floor taken as the gap between
/// two consecutive asks, so a build that lengthened it — or stopped asking
/// altogether — fails it too. The second is what the minute a held node is
/// promised rests on, and it is what a rate ceiling alone cannot see;
/// `release::tests::the_shipped_probe_interval_is_no_longer_than_the_loop_promises`
/// holds the same direction at the declaration.
const SHIPPED_POLL_SECONDS: u64 = 60;

/// One held release is asked about on the **release watch's own interval**,
/// however fast the run's reconcile loop is running.
///
/// A probe is a subprocess, so what a held run costs its host is the number of
/// them — and a run held for days is held while its loop is woken by everything
/// else it is doing. Two runs held on the same real release, one woken five
/// times a second by a narrating dispatch and one every two seconds: their pass
/// counts are an order of magnitude apart, and what they spend on the release is
/// the same one ask a minute the shipped interval allows.
///
/// The shipped bounds throughout — nothing here shortens the poll interval, and the world
/// runs at the shipped time scale — so what is measured is what an operator's run does, in
/// both directions: no oftener than the interval, and no longer than it either, which is
/// what the minute between a release arriving and a held node noticing rests on. This is the
/// journey that holds the shipped sixty seconds against the real build. Its minutes pass on
/// the journey's clock, a second at a time, while the loops run as fast as their dispatches
/// wake them on the host's; each ask's interval is read off what the release watch scheduled.
// llmlint: ignore-block[tests_mirror_real_usage] what a held run costs its host is the number of
// probe subprocesses it starts, and a probe that answered "not released" leaves nothing behind
// for a CLI to report — the hold reads identically at one ask a minute and at forty a second.
// The journey is otherwise entirely real: the shipped binary, two real runs, a real release
// probe against a real repository, and the shipped poll interval. The counter is the only
// place the number of asks exists.
#[test]
fn a_held_release_is_asked_about_on_its_own_interval_however_fast_the_loop_runs() {
    let world = World::new("adoption-pacing")
        .at_shipped_time()
        .on_journey_clock()
        .with_env(LOOP_STATS_ENV, "1");
    world.write_graphs();
    let (engine_repo, _consumer) = two_repositories(&world);
    let (script, answer) = world.probe_in(&engine_repo, ENGINE);
    world.releases(&automated(&script));
    // A release that has happened and does not carry this run's work: the probe
    // answers, every ask costs a subprocess, and no answer ever releases the hold.
    releases_at(&answer, "0.1.0");

    let runs = ["pacing-chatty", "pacing-quiet"];
    // Ten times apart, and neither faster than a slow host can keep up with. A
    // pass costs what the host charges for it, so on a slow runner a quiet loop at
    // two a second reached half the chatty one's and the pass-rate premise below
    // failed with the claim under it intact. And every beat is a record the loop
    // relays, so a host that relays fewer a second than it is sent never finishes
    // a pass — each drains a backlog that grew while it ran — which is what twenty
    // a second did to the chatty loop on a loaded Windows runner.
    for (run, every) in runs.iter().zip(["200", "2000"]) {
        // The dispatch that wakes the loop: held open throughout, beating on the
        // clock this run's rate is set by.
        let hold = format!("{run}-hold");
        world.script(&format!("{hold}.wait"), "hold");
        world.script(&format!("{hold}.heartbeat"), every);
        // Started one after another rather than together: both runs' engine nodes
        // publish into the one engine repository, and two publications racing for
        // its main branch is this fixture failing rather than the crate under test.
        start(
            &world,
            run,
            vec![agent(&hold, &[]), engine(), consumer(Some("published"))],
        );
        world.until("the engine to settle", |world| {
            world
                .events_of(run, "node-settled")
                .iter()
                .any(|event| event["labels"]["node"] == ENGINE)
        });
        world.until("the consumer to be held on the release", |world| {
            !awaiting(world, run, "consumer").is_empty()
        });
        reporting(&world, run);
        // And the watch really is asking: the first ask goes out as soon as the
        // wait begins, so a window that counts none afterwards is a paced host
        // rather than a dead one.
        world.until("the release to be asked about at all", |world| {
            counts(world, run).release_asks >= 1
        });
    }

    // The window passes on the journey's clock, a second at a time, while each loop runs
    // as many passes as its dispatch wakes it for on the host's. The ceiling is counted over
    // the window as it was measured, from before the first reading to after the last.
    let clock = world.clock();
    let opened = clock.now_ms();
    let before: Vec<Counts> = runs.iter().map(|run| counts(&world, run)).collect();
    clock.pass_through(PACING_WINDOW);
    let did: Vec<Counts> = runs
        .iter()
        .enumerate()
        .map(|(nth, run)| counts(&world, run).since(before[nth]))
        .collect();
    let span = std::time::Duration::from_millis(clock.now_ms() - opened);
    // One question for one release, once per interval — plus the one an interval boundary
    // inside the window can add.
    let ceiling = span.as_secs() / SHIPPED_POLL_SECONDS + 1;
    // The pass rates really are far apart, and the faster loop woke many times for every
    // ask the ceiling allows — which is what makes the claim under them mean anything.
    let premised = did[0].passes > did[1].passes * 4 && did[0].passes > 4 * ceiling;
    if !premised {
        // A host that cannot run the loop fast enough leaves nothing to compare
        // the asks against; that is said rather than failed, and every ceiling
        // below is still held to.
        eprintln!(
            "the pacing premise was not met on this host — the faster loop needs over {} \
             passes and four times the slower one's to show its asks are not taken on the \
             pass — so only the ceiling and the floor were proved: {did:?}",
            4 * ceiling
        );
    }
    for (nth, run) in runs.iter().enumerate() {
        assert!(
            did[nth].release_asks <= ceiling,
            "{run} asked about one release {} times in {span:.1?}, which is oftener than \
             the {SHIPPED_POLL_SECONDS}s interval allows: {did:?}",
            did[nth].release_asks
        );
    }
    // Stated against the loop it is *not* paced by: the faster run woke many times for
    // every ask it made, so an ask taken on the pass would have blown the ceiling.
    assert!(
        did[0].release_asks <= did[1].release_asks + 1,
        "asking about the release tracked the loop's pass rate: {did:?}"
    );

    // A rate has two directions and every assertion above is the ceiling. A build that
    // asked once and then stopped, and one whose interval was two minutes, pass all of them
    // exactly as the shipped build does — and both would break the minute a held node is
    // promised between a release arriving and being noticed. So the floor is read off what
    // each driver's release watch scheduled after every ask it made inside the window: the
    // shipped interval, and each ask after the one before by no less than it and by not much
    // more — the second the clock moves at a time, and a probe's own run on the host.
    let mut asked: BTreeMap<u64, Vec<ScheduledWait>> = BTreeMap::new();
    for ask in clock.waits_for("wait:release-probe") {
        if ask.at_ms >= opened {
            asked.entry(ask.pid).or_default().push(ask);
        }
    }
    assert_eq!(
        asked.len(),
        runs.len(),
        "not every run's driver asked inside the window: {asked:?}"
    );
    for asks in asked.values() {
        assert!(
            asks.len() >= 2,
            "a driver asked once in {span:.1?} and not again: {asks:?}"
        );
        for ask in asks {
            assert_eq!(
                ask.ms,
                SHIPPED_POLL_SECONDS * 1_000,
                "an ask scheduled its next one other than the shipped interval out: {asks:?}"
            );
        }
        for pair in asks.windows(2) {
            let gap = pair[1].at_ms - pair[0].at_ms;
            assert!(
                (SHIPPED_POLL_SECONDS * 1_000..(SHIPPED_POLL_SECONDS + 30) * 1_000).contains(&gap),
                "one held release was asked about again {gap} ms after the last ask, where \
                 the {SHIPPED_POLL_SECONDS}s interval allows neither sooner nor much later: \
                 {asks:?}"
            );
        }
    }

    // Nothing about the minutes started the held nodes, and nothing failed them.
    for run in runs {
        assert!(
            !dispatched(&world, run, "consumer"),
            "waiting longer is what started a held node in {run}"
        );
        assert!(
            world.events_of(run, "release-arrived").is_empty(),
            "a release nothing published arrived in {run}"
        );
    }

    for run in runs {
        world.release(&format!("{run}-hold.go"));
    }
}
// llmlint: ignore-end[tests_mirror_real_usage]

/// One held release, on a host naming no poll interval of its own, is asked about once per
/// shipped interval at the world's time scale: the interval the release watch schedules after
/// each ask, and the gap to the next ask it makes, are a quarter of the shipped minute — the
/// interval is still the bound on how often a probe runs — and well short of the minute an
/// unscaled build would wait. Both are read off what the watch scheduled on the journey's
/// clock, which is moved to each ask rather than waiting it out.
/// [`a_held_release_is_asked_about_on_its_own_interval_however_fast_the_loop_runs`] holds the
/// shipped minute itself, at the shipped time scale.
// llmlint: ignore-block[tests_mirror_real_usage] how often a held release is asked about is the
// number of probe subprocesses a held run starts, and a probe that answered "not released"
// leaves nothing behind for a CLI to report; the driver's own counter is the only place that
// number exists, as it is for the pacing journey above. Everything else is the real binary,
// a real probe and a real repository.
#[test]
fn a_held_release_is_asked_about_on_the_shipped_interval_times_the_scale() {
    let world = World::new("adoption-scaled-poll")
        .on_journey_clock()
        .with_env(LOOP_STATS_ENV, "1");
    world.write_graphs();
    let (engine_repo, _consumer) = two_repositories(&world);
    let (script, answer) = world.probe_in(&engine_repo, ENGINE);
    world.releases(&automated(&script));
    releases_at(&answer, "0.1.0");
    let run = "scaled-poll";
    start(&world, run, vec![engine(), consumer(Some("published"))]);
    world.until("the consumer to be held on the release", |world| {
        !awaiting(world, run, "consumer").is_empty()
    });
    reporting(&world, run);
    world.until("the release to be asked about at all", |world| {
        counts(world, run).release_asks >= 1
    });
    // Two more asks, each when the interval the watch scheduled after the last one falls due
    // on the journey's clock.
    let clock = world.clock();
    for _ in 0..2 {
        let asked = clock.waits_for("wait:release-probe").len();
        clock.pass(&["wait:release-probe"]);
        world.until("the release to be asked about again", |_| {
            clock.waits_for("wait:release-probe").len() > asked
        });
    }
    let interval = world.scaled_secs(SHIPPED_POLL_SECONDS) * 1_000;
    let asks = clock.waits_for("wait:release-probe");
    for ask in &asks {
        assert_eq!(
            ask.ms, interval,
            "an ask scheduled its next one other than the {interval} ms the binary applies at \
             this world's scale: {asks:?}"
        );
    }
    for pair in asks.windows(2) {
        let gap = pair[1].at_ms - pair[0].at_ms;
        assert!(
            gap >= interval,
            "one held release was asked about again {gap} ms after the last ask, sooner than \
             the {interval} ms the binary applies: {asks:?}"
        );
        assert!(
            gap < SHIPPED_POLL_SECONDS * 1_000,
            "one held release went {gap} ms unasked about, which is the shipped interval rather \
             than the {interval} ms the binary applies at this world's scale: {asks:?}"
        );
    }
    assert!(!dispatched(&world, run, "consumer"));
    world.run(&["stop", run]).exited(0);
}
// llmlint: ignore-end[tests_mirror_real_usage]

/// The adoption mode resolves through **exactly four rungs**, and each of them
/// decides a node the rung beneath it would have decided differently.
///
/// Driven as behaviour rather than as a lookup, because the mode is not a value
/// anything reports: what a rung decides is whether the node is scheduled. So
/// each rung is proved by a pair — one node it holds beside one the next rung
/// down would have let go, and the other way round.
#[test]
fn the_adoption_mode_resolves_through_exactly_four_rungs() {
    let world = watching("adoption-rungs");
    world.write_graphs();
    let consumer_repo = world.repository("local-direct", &[]);
    let engine_repo = world.extra_repository(ENGINE);
    let unruled = world.extra_repository("tool");
    let (script, answer) = world.probe_in(&engine_repo, ENGINE);
    // Rung 3, the global one, says `published`. Rung 2 says `fast` for the
    // `service` repository and says nothing at all for `tool`, which is what
    // leaves `tool` on rung 3.
    world.releases(&format!(
        "{}  - match: {{host: github.com, owner: owner, name: service}}\n\
         \x20   adoption: fast\n\
         default:\n\
         \x20 adoption: published\n",
        repositories(&script),
    ));
    releases_at(&answer, "0.1.0");

    // Rung 1 — the node's own field — against rung 4, the floor: two nodes with
    // no repository at all, one stating `published` and one stating nothing.
    let mut stated = crate::harness::agent("stated", &[ENGINE]);
    stated["adoption"] = json!("published");
    let floor = crate::harness::agent("floor", &[ENGINE]);
    // Rung 2 against rung 3: one node in the repository a rule names `fast`, and
    // one in a repository no rule names, which takes the global `published`.
    let mut by_repository = lifecycle("by-repository", &[ENGINE]);
    by_repository["title"] = json!("feat: ship by-repository");
    let mut by_global = lifecycle("by-global", &[ENGINE]);
    by_global["repo"] = json!("tool");
    by_global["title"] = json!("feat: ship by-global");

    let run = start(
        &world,
        "adoption-rungs",
        vec![engine(), stated, floor, by_repository, by_global],
    );
    world.until("the two waits to carry their own answer", |world| {
        answered(world, &run, "stated") == Some("not-released".to_owned())
            && answered(world, &run, "by-global") == Some("not-released".to_owned())
    });

    // The floor let a node go that the global rung above it would have held, and
    // the node's own field held one the floor would have let go.
    assert!(
        dispatched(&world, &run, "floor"),
        "rung 4 did not decide a node with no repository and no field of its own"
    );
    assert!(
        !dispatched(&world, &run, "stated"),
        "rung 1 did not win over the floor beneath it"
    );
    // The repository rung let a node go that the global rung would have held.
    assert!(
        dispatched(&world, &run, "by-repository"),
        "rung 2 did not win over rung 3"
    );
    assert!(
        !dispatched(&world, &run, "by-global"),
        "rung 3 did not decide a node no rule names"
    );

    releases_at(&answer, "0.2.0");
    world.until("every node to settle", |world| {
        world.events_of(&run, "node-settled").len() == 5
    });
    let _ = (consumer_repo, unruled);
}

/// Both release styles, side by side, through the sibling's own interface: one
/// node awaiting an automated target whose real probe answers, and one awaiting a
/// human-step target that only a person's acknowledgement can answer.
///
/// The point is what is *the same* — one hold, indefinite, neither failing nor
/// timing out — and what differs: where the readiness answer is obtained, and
/// what is reported.
#[test]
fn the_two_release_styles_take_one_scheduling_path_and_are_reported_apart() {
    let world = watching("adoption-styles");
    world.write_graphs();
    let (engine_repo, _consumer) = two_repositories(&world);
    let (script, answer) = world.probe_in(&engine_repo, ENGINE);
    world.releases(&both_styles(&script));
    releases_at(&answer, "0.1.0");

    // In a repository of its own, because the two waits end at different moments
    // and two lifecycle nodes publishing from one checkout at once race each
    // other's fetch. Nothing here is about that.
    let packaging = world.extra_repository("tool");
    let mut on_the_wheel = consumer(Some("published"));
    on_the_wheel["id"] = json!("packager");
    on_the_wheel["repo"] = json!("tool");
    on_the_wheel["title"] = json!("feat: ship packager");
    consumes_publishing_a_change(&mut on_the_wheel, json!({"engine": "wheel"}));
    let run = start(
        &world,
        "adoption-styles",
        vec![engine(), consumer(Some("published")), on_the_wheel],
    );
    world.until("both waits to carry their own answer", |world| {
        answered(world, &run, "consumer") == Some("not-released".to_owned())
            && answered(world, &run, "packager") == Some("awaiting-human-step".to_owned())
    });

    // The same hold: neither is dispatched, and neither is failed.
    for node in ["consumer", "packager"] {
        assert!(!dispatched(&world, &run, node), "{node} was dispatched");
    }

    // Told apart by the answer each obtained, and by what each reports.
    let automated = awaiting(&world, &run, "consumer");
    assert_eq!(automated[0]["style"], json!("automated"));
    assert!(automated[0].get("action").is_none());

    let human = awaiting(&world, &run, "packager");
    assert_eq!(human[0]["style"], json!("human-step"));
    assert_eq!(human[0]["target"], json!("wheel"));
    assert_eq!(
        human[0]["action"],
        json!(ACTION),
        "the wait does not carry the text the person needs"
    );

    let surface = wait_surface(&world, &run, "packager");
    assert!(
        surface.contains("human-step release") && surface.contains(ACTION),
        "the surface does not say a person has to act, or what they have to do:\n{surface}"
    );
    assert!(
        !wait_surface(&world, &run, "consumer").contains("human-step"),
        "an automated wait reads as one somebody has to act on"
    );

    // **No probe ran for the human-step target**, and the sibling's own
    // `release-probed` — relayed unchanged, like every other `onevcs` kind — is
    // the evidence: the publication's baseline capture probed the automated
    // target and nothing else.
    let probed = world.events_of(&run, "release-probed");
    assert!(!probed.is_empty(), "no probe was relayed at all");
    for event in &probed {
        assert_eq!(
            event["source"],
            json!("vcs"),
            "a relayed kind was rewritten"
        );
        assert_eq!(
            event["payload"]["target"],
            json!("crate"),
            "a probe was run for a target that has none: {event}"
        );
    }

    // The automated one is answered by its probe.
    releases_at(&answer, "0.2.0");
    world.until("the automated wait to end", |world| {
        dispatched(world, &run, "consumer")
    });
    assert!(
        !dispatched(&world, &run, "packager"),
        "the human-step wait ended when the automated one did"
    );

    // The human-step one is answered by the real acknowledge operation, run the
    // way the person who performed the release runs it.
    let landed = branch_of(&world, &run, "engine");
    world.on_onevcs(|| {
        onevcs::acknowledge_release(
            &landed,
            &"wheel".parse().expect("a target name"),
            "1.0.0",
            false,
        )
        .expect("the release is acknowledged")
    });
    world.until("the human-step wait to end", |world| {
        dispatched(world, &run, "packager")
    });

    world.until("the run to settle", |world| {
        world.events_of(&run, "node-settled").len() == 3
    });
    for event in world.events_of(&run, "node-settled") {
        assert_ne!(
            event["payload"]["status"],
            json!("failed"),
            "a node one of the two waits held was failed: {event}"
        );
    }
    let _ = packaging;
    let arrived: Vec<Value> = world.events_of(&run, "release-arrived");
    assert!(
        arrived
            .iter()
            .any(|event| event["payload"]["style"] == json!("human-step")
                && event["payload"]["version"] == json!("1.0.0")),
        "the human-step release was not reported as one: {arrived:?}"
    );
}

/// The branch one node's work was published from, as its settlement recorded it.
///
/// One `onevcs release` verb, through the sibling's own executable against this
/// world's state root — what an operator types — and what it printed.
///
/// Refused unless it succeeded, naming what it said: a verb that failed would
/// otherwise reach a journey as a release nobody recorded.
fn onevcs_release(world: &World, args: &[&str]) -> String {
    let output =
        onepipeline_testfakes::profile::process::Command::new(crate::harness::onevcs_binary())
            .arg("release")
            .args(args)
            .env("ONEVCS_HOME", world.onevcs_home())
            .env("GIT_CONFIG_GLOBAL", world.gitconfig())
            .stdin(std::process::Stdio::null())
            .output()
            .expect("the onevcs binary runs");
    assert!(
        output.status.success(),
        "`onevcs release {}` failed: {}{}",
        args.join(" "),
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).into_owned()
}

/// The spelling `onevcs` resolves landed work by, which is what a person's own
/// `onevcs release acknowledge` is given.
fn branch_of(world: &World, run: &str, node: &str) -> String {
    world
        .events_of(run, "node-settled")
        .into_iter()
        .find(|event| event["labels"]["node"] == node)
        .and_then(|event| event["payload"]["branch"].as_str().map(str::to_string))
        .unwrap_or_else(|| panic!("nothing recorded which branch {node} published from"))
}

/// The commit one node's change reached its base at, as the run observed it.
fn landing_commit(world: &World, run: &str, node: &str) -> String {
    world
        .journal(run)
        .into_iter()
        .find(|event| {
            event["source"] == "vcs"
                && event["kind"] == "merge-completed"
                && event["labels"]["node"] == node
        })
        .and_then(|event| event["payload"]["sha"].as_str().map(str::to_string))
        .unwrap_or_else(|| panic!("nothing recorded where {node}'s work landed"))
}

/// The rules this host publishes under when a journey needs a **change request**
/// to exist at all.
///
/// A draft is a state of a change request, so `local-direct` — which reaches the
/// base with git alone and opens none — has nothing to draft: a `fast` node there
/// is held unlanded on its origin as `complete-but-held` instead, which the
/// held-landing journeys below drive. The consumer therefore publishes `change-auto`,
/// which is also the policy that would arm the host's own merge on the change if
/// anything let it: "nothing merges a draft" is only worth asserting where
/// something would have.
///
/// Everything else stays `local-direct`, because the *dependency's* work has to
/// really reach its base branch for `onevcs` to resolve it as landed and answer
/// anything about a release of it at all — and a `change-*` publication here
/// lands through the `gh` stand-in, which moves no git ref.
fn consumer_opens_a_change(world: &World) {
    std::fs::write(
        world.onevcs_home().join("rules.yml"),
        "version: 3\n\
         rules:\n\
         \x20 - match: {host: github.com, owner: owner, name: service}\n\
         \x20   publication: change-auto\n\
         \x20   approvals: none\n\
         default:\n\
         \x20 publication: local-direct\n\
         \x20 approvals: none\n",
    )
    .expect("the rules file is written");
}

/// The two repositories every draft journey needs, publishing the way
/// [`consumer_opens_a_change`] describes.
fn two_repositories_opening_a_change(world: &World) -> (Repository, Repository) {
    let (engine, consumer) = two_repositories(world);
    consumer_opens_a_change(world);
    (engine, consumer)
}

/// Every `gh` invocation this world's stand-in recorded, as its argument list.
fn gh_calls(world: &World) -> Vec<Vec<String>> {
    world
        .invocations()
        .into_iter()
        .filter(|call| call["tool"] == "gh")
        .filter_map(|call| {
            Some(
                call["args"]
                    .as_array()?
                    .iter()
                    .filter_map(|arg| arg.as_str().map(str::to_string))
                    .collect(),
            )
        })
        .collect()
}

/// One node's newest settlement.
fn settlement_of(world: &World, run: &str, node: &str) -> Value {
    world
        .events_of(run, "node-settled")
        .into_iter()
        .rfind(|event| event["labels"]["node"] == node)
        .unwrap_or_else(|| panic!("{node} has not settled"))
}

/// A fast-adoption node whose awaited release **has not happened** goes as far as
/// it can and stops: the change request opens as a draft carrying the reason, the
/// node settles `complete-but-draft`, and nothing merges it.
///
/// The failure this closes is the worst one available, because it is a success:
/// the node used to settle `done` and the host used to land its change, with the
/// temporary git pin it was launched against now permanent in a base branch and
/// no reader able to tell it had ever been temporary.
///
/// The run is the other half. It is **not finished** — its own views say so and
/// say what each node is waiting on — because a run that reported settled here
/// would be a run whose operator has no reason to look again.
#[test]
fn a_fast_node_whose_release_is_not_out_settles_complete_but_draft_and_nothing_merges_it() {
    let world = watching("adoption-draft-held");
    world.write_graphs();
    let (engine_repo, _consumer) = two_repositories_opening_a_change(&world);
    // **Two** out-of-repository dependencies, in two repositories that release,
    // because one reason has to name one of them and say how many there are.
    let tool_repo = world.extra_repository("tool");
    let (script, answer) = world.probe_in(&engine_repo, ENGINE);
    let (tool_script, tool_answer) = world.probe_in(&tool_repo, "tool");
    world.releases(&two_that_release(&script, "tool", &tool_script));
    // The version that was out when each dependency's work landed, and the version
    // that is out when the consumer publishes: the same one. Nothing has been
    // released since, which is the whole condition.
    releases_at(&answer, "0.1.0");
    releases_at(&tool_answer, "0.1.0");
    // The host lands whatever it is handed. Scripted so that the counterfactual
    // this journey is about is reachable: without the draft the change merges and
    // the node goes green, which is the failure — a success — this closes.
    world.script("gh.merged", "");
    // And every required check is green, so the only thing standing between the
    // draft and a lift is the reason it carries: a publication carrying one is
    // never lifted by green checks.
    world.script("gh.checks", "lint completed success required");

    let mut packager = lifecycle("packager", &[]);
    packager["repo"] = json!("tool");
    let mut waiting = consumer(Some("fast"));
    waiting["deps"] = json!([ENGINE, "packager"]);
    // And declared `draft: true` besides. Where a node asks for a draft *and*
    // awaits a release, the release reason wins: the draft a release will lift
    // holds the run, and the one the plan asked for holds nothing, so the node
    // settles `complete-but-draft` exactly as it would without the field.
    waiting["draft"] = json!(true);
    // A node downstream of the draft. Its dependency is complete and its work
    // cannot land, so starting it would build on a change nobody can merge.
    let follower = crate::harness::agent("follower", &["consumer"]);
    let run = start(
        &world,
        "adoption-draft-held",
        vec![engine(), packager, waiting, follower],
    );
    world.until("the three publishing nodes to settle", |world| {
        world.events_of(&run, "node-settled").len() == 3
    });

    // The node is complete and is not done: every step ran and the branch is
    // published, and the one thing left is outside this run.
    let settled = settlement_of(&world, &run, "consumer");
    assert_eq!(
        settled["payload"]["status"],
        json!("complete-but-draft"),
        "the node did not settle as a draft: {settled}"
    );
    assert_eq!(settled["payload"]["outcome"], json!("change-draft"));
    assert_eq!(settled["payload"]["landing"], json!("unlanded"));
    // It waits on a release, not on a reviewer: its board still reads it as work in hand.
    crate::harness::reads_on_its_board(&world, &run, "consumer", "in-progress");
    // What it awaits, as data: both releases still out, in the order its reference
    // rows list them — on the record and on its `status --json` entry alike.
    let awaited = json!([
        {"producer": "github.com/owner/engine", "target": "crate"},
        {"producer": "github.com/owner/tool", "target": "crate"},
    ]);
    assert_eq!(settled["payload"]["awaiting"], awaited, "{settled}");
    let reading = world.run(&["status", &run, "--json"]).json();
    let entry = reading["nodes"]
        .as_array()
        .and_then(|nodes| nodes.iter().find(|entry| entry["id"] == "consumer"))
        .unwrap_or_else(|| panic!("the reading does not list the consumer: {reading}"));
    assert_eq!(entry["status"], "complete-but-draft", "{entry}");
    assert_eq!(entry["awaiting"], awaited, "{entry}");
    let detail = settled["payload"]["detail"]
        .as_str()
        .expect("a draft settlement says why");
    // The whole sentence, character for character, against the branch the engine
    // really published from: a `contains` over the two names it has to carry
    // would pass on a line no person could read, and this is the one line a
    // person reads to learn why the node stopped short of done.
    assert_eq!(
        detail,
        format!(
            "complete, and held as a draft: awaiting the crate release of \
             github.com/owner/engine, pinned to {reference} until it arrives",
            reference = branch_of(&world, &run, ENGINE),
        ),
        "the settlement does not name the dependency and the target it awaits"
    );

    // A node downstream of it does not start. `complete-but-draft` is not `done`,
    // so the frontier never reaches the follower — which is the whole reason the
    // status is not `done`.
    assert!(
        !dispatched(&world, &run, "follower"),
        "a node was started on work that cannot land"
    );

    // The draft was **requested of the host**, and the reason travelled with the
    // publication rather than being written into the change request's body.
    let calls = gh_calls(&world);
    let created: Vec<&Vec<String>> = calls
        .iter()
        .filter(|call| call.first().map(String::as_str) == Some("pr"))
        .filter(|call| call.get(1).map(String::as_str) == Some("create"))
        .collect();
    assert_eq!(created.len(), 1, "{created:?}");
    assert!(
        created[0].iter().any(|arg| arg == "--draft"),
        "the change request was not opened as a draft: {:?}",
        created[0]
    );

    // And nothing merged it. `change-auto` is the policy that asks the host to
    // land the change once its checks pass, so a publication that did not stop
    // here would have.
    assert!(
        !calls
            .iter()
            .any(|call| call.first().map(String::as_str) == Some("pr")
                && call.get(1).map(String::as_str) == Some("merge")),
        "a change held as a draft was handed to the host to merge: {calls:?}"
    );
    assert!(
        !calls
            .iter()
            .any(|call| call.get(1).map(String::as_str) == Some("ready")),
        "the draft was lifted while the release it waits on is still out: {calls:?}"
    );

    // The sibling's own record of the hold is in the merged store, stamped with
    // the node it belongs to and rewritten in nothing else.
    let drafted = world.events_of(&run, "change-drafted");
    assert_eq!(drafted.len(), 1, "{drafted:?}");
    assert_eq!(drafted[0]["labels"]["node"], json!("consumer"));
    // The release's reason and not the plan's: the field above lost to it.
    assert_eq!(drafted[0]["payload"]["kind"], json!("awaiting-release"));
    // And the host still holds it as a draft, green checks and all.
    let id = drafted[0]["payload"]["id"]
        .as_str()
        .expect("the record names the change request");
    assert_eq!(
        std::fs::read_to_string(world.fakes.join("gh").join(id))
            .expect("the host recorded the change request's state")
            .trim(),
        "draft"
    );
    assert_eq!(
        drafted[0]["payload"]["awaiting"],
        json!("github.com/owner/engine")
    );
    assert_eq!(drafted[0]["payload"]["target"], json!("crate"));
    // One reason names one dependency, and says how many this node adopted early:
    // the second is real and unreleased, and a reason that mentioned only the one
    // it names would leave a reader thinking there is one release to wait for.
    let because = drafted[0]["payload"]["because"]
        .as_str()
        .expect("the reason carries the sentence a person reads");
    assert!(
        because.contains("one of 2 release(s)"),
        "the reason does not say how many releases this node is waiting on: {because}"
    );

    // The **run** is not finished, and reads as waiting rather than as stalled.
    let results = world.run(&["results", &run]);
    results.exited(0);
    assert!(
        results.stdout.contains("waiting"),
        "a run holding a draft reported as something other than waiting:\n{}",
        results.stdout
    );
    assert!(
        results.stdout.contains("complete-but-draft")
            && results.stdout.contains("github.com/owner/engine"),
        "`results` does not say which dependency the node waits on:\n{}",
        results.stdout
    );
    let status = world.run(&["status", &run]);
    status.exited(0);
    assert!(
        status.stdout.contains("complete and held as a draft")
            && status.stdout.contains("neither stalled nor finished")
            && status.stdout.contains("github.com/owner/engine"),
        "`status` does not report the run as waiting on a named release:\n{}",
        status.stdout
    );
    assert!(
        !status.stdout.contains("SETTLED"),
        "a run whose node is held as a draft reported as settled:\n{}",
        status.stdout
    );

    // **One of the two arriving is not enough.** The engine releases and the tool
    // does not, and the node stays exactly where it is: a draft lifted on a
    // partial arrival would land a change still pinned to the release that has
    // not happened, which is the whole failure this closes with one dependency
    // and is no different with two.
    releases_at(&answer, "0.2.0");
    world.until("the engine's release to be observed", |world| {
        world
            .events_of(&run, "release-arrived")
            .iter()
            .any(|event| event["payload"]["identity"] == "github.com/owner/engine")
    });
    assert!(
        world.events_of(&run, "release-adopted").is_empty(),
        "the node was told to move off its pins while one of them is still a pin"
    );
    assert_eq!(
        settled_status(&world, &run, "consumer"),
        Some("complete-but-draft".to_owned()),
        "one release of two lifted the draft"
    );
    assert_eq!(
        tasks_of(&world, "consumer").len(),
        1,
        "the node was put back to work on a release that has only half arrived"
    );

    // The plan of record says the node is still in progress. `done` there is what
    // a person planning around this run reads as "nothing left to do about it",
    // and there is: the change cannot land until the release arrives.
    world.until_store("the store to carry the node as unfinished", |world| {
        world
            .store_tasks(&format!("plans:{}", project_id(&run)))
            .iter()
            .any(|task| {
                task["item"]["metadata"]["onepipeline.id"] == "consumer"
                    && task["item"]["status"]["category"] == "in-progress"
            })
    });

    // And the same state is readable through this crate's own API rather than
    // only off a rendered line: a host that pins this engine reads the run store
    // it writes through these, and a state only the command line could see would
    // be one such a host has no way to act on.
    let paths = onepipeline::views::RunPaths::under(&world.runs, &run);
    let view = onepipeline::views::RunView::open(&paths).expect("the run reads back");
    assert_eq!(
        view.state
            .statuses()
            .get("consumer")
            .map(|status| status.as_str()),
        Some("complete-but-draft"),
        "the API does not report the node as held"
    );
    assert!(
        onepipeline::views::results(&view).contains("github.com/owner/engine"),
        "the API's own rendering does not say what the node waits on"
    );

    world.run(&["stop", &run]).exited(0);
}

/// The release arrives, and the draft is lifted by a **new worker on the branch
/// the node already published** — not by a fresh branch beside it, and not by
/// anything a person does.
///
/// This is the other half of settling late, and the half that makes it
/// recoverable rather than merely safe. The node was left complete, so what the
/// arrival buys is one dispatch: the note names the version, the worker moves the
/// pin, and the publication that carries no reason any more is what `onevcs`
/// lifts the draft on. The node then settles `done` and the run finishes.
#[test]
fn a_release_that_arrives_puts_a_worker_back_on_the_same_branch_and_lifts_the_draft() {
    let world = watching("adoption-draft-lifted");
    world.write_graphs();
    let (engine_repo, consumer_repo) = two_repositories_opening_a_change(&world);
    let (script, answer) = world.probe_in(&engine_repo, ENGINE);
    world.releases(&automated(&script));
    releases_at(&answer, "0.1.0");
    // What the host does once the change is no longer a draft: land it. Scripted
    // from the start, so nothing about the merge changes when the draft lifts —
    // what changes is whether a merge is asked for at all.
    world.script("gh.merged", "");

    let run = start(
        &world,
        "adoption-draft-lifted",
        vec![engine(), consumer(Some("fast"))],
    );
    world.until("the consumer to be held as a draft", |world| {
        settled_status(world, &run, "consumer") == Some("complete-but-draft".to_owned())
    });
    let held_on = branch_of(&world, &run, "consumer");
    assert_eq!(
        tasks_of(&world, "consumer").len(),
        1,
        "the node was dispatched more than once before any release arrived"
    );
    // The draft's settlement and its reading name what it awaits, as data.
    let awaited = json!([{"producer": "github.com/owner/engine", "target": "crate"}]);
    assert_eq!(
        settlement_of(&world, &run, "consumer")["payload"]["awaiting"],
        awaited
    );
    assert_eq!(reading_node(&world, &run, "consumer")["awaiting"], awaited);

    // The worker's second turn writes something the first did not, so the branch
    // it is put back on visibly moves: this is the pin being moved, which is the
    // whole of what the second dispatch is for.
    world.script("consumer.work", "consumer pins the released engine 0.2.0\n");

    // The release happens. Nobody replies, nobody requeues, nothing is edited.
    releases_at(&answer, "0.2.0");
    world.until("the run to finish", |world| {
        settled_status(world, &run, "consumer") == Some("done".to_owned())
    });

    // A second dispatch really ran, and it ran **on the branch the draft is on**.
    let dispatched = tasks_of(&world, "consumer");
    assert_eq!(dispatched.len(), 2, "{dispatched:?}");
    assert!(
        dispatched[1].contains("## Planner context")
            && dispatched[1].contains("github.com/owner/engine — crate 0.2.0")
            && dispatched[1].contains("Move from the git pin to that released version"),
        "the worker that lifts the draft was not told which version arrived:\n{}",
        dispatched[1]
    );
    assert_eq!(
        branch_of(&world, &run, "consumer"),
        held_on,
        "the release cut a second branch beside the change request it was meant to lift"
    );

    // The draft was lifted at the host, once, on the change the first publication
    // opened — and only after the release, never before.
    let calls = gh_calls(&world);
    let readied: Vec<&Vec<String>> = calls
        .iter()
        .filter(|call| call.get(1).map(String::as_str) == Some("ready"))
        .collect();
    assert_eq!(readied.len(), 1, "{readied:?}");
    let opened: Vec<&Vec<String>> = calls
        .iter()
        .filter(|call| call.get(1).map(String::as_str) == Some("create"))
        .collect();
    assert_eq!(
        opened.len(),
        1,
        "the second dispatch opened a second change request: {opened:?}"
    );
    assert!(
        world.events_of(&run, "draft-lifted").len() == 1,
        "the sibling did not record the lift: {:?}",
        world.kinds(&run)
    );

    // And the node is complete and undrafted: its change landed, and what reached
    // the base is the work the *second* worker left on that branch.
    let settled = settlement_of(&world, &run, "consumer");
    assert_eq!(settled["payload"]["outcome"], json!("merged"), "{settled}");
    assert_eq!(settled["payload"]["landing"], json!("landed"), "{settled}");
    assert!(settled["payload"].get("awaiting").is_none(), "{settled}");
    // And its detail says whose draft the publication lifted: the first
    // publication's, not the second worker's — that worker drafted nothing, and
    // a settlement that said it had would send a reader to a transcript for a
    // decision nobody in it made. No drafting graph was named, so the
    // description stands as it was.
    assert_eq!(
        settled["payload"]["detail"],
        json!(
            "an earlier publication of this branch left the change request as a draft; the \
             closeout left the description as the worker left it, and the publication lifted it \
             out of its draft and merged it"
        ),
        "{settled}"
    );
    assert_eq!(
        world.events_of(&run, "node-settled").len(),
        3,
        "the draft settlement and the completion are not two records of one node"
    );
    let _ = consumer_repo;
}

/// The word one node's newest settlement carried, or nothing if it has not
/// settled at all.
///
/// Polled, so it answers rather than panicking on a node this run has not settled
/// yet — which is every node for as long as a journey is waiting for one.
fn settled_status(world: &World, run: &str, node: &str) -> Option<String> {
    world
        .events_of(run, "node-settled")
        .into_iter()
        .rfind(|event| event["labels"]["node"] == node)?
        .get("payload")?
        .get("status")?
        .as_str()
        .map(str::to_string)
}

/// A fast-adoption node whose dependency **had already released** when it
/// launched settles `done` directly: no draft, nothing held, and a change the
/// host lands.
///
/// The other end of the same decision, and the one that says the draft is a
/// judgement rather than a mode: fast adoption did not become "always hold". Two
/// runs, because "already released when it launched" is a fact about the moment
/// the node starts — the upstream lands its work and settles in a run of its own,
/// the release goes out, and only then is the consumer launched, pinned to that
/// work by a cross-DAG reference.
#[test]
fn a_fast_node_whose_release_was_already_out_settles_done_with_no_draft() {
    let world = watching("adoption-draft-not-needed");
    world.write_graphs();
    let (engine_repo, _consumer) = two_repositories_opening_a_change(&world);
    let (script, answer) = world.probe_in(&engine_repo, ENGINE);
    world.releases(&automated(&script));
    releases_at(&answer, "0.1.0");
    world.script("gh.merged", "");

    // The upstream lands the engine's work, and the release carrying it goes out.
    let upstream = start(&world, "adoption-already-released", vec![engine()]);
    world.until("the upstream to settle", |world| {
        world.run_file(&upstream, "result.json").is_file()
    });
    releases_at(&answer, "0.2.0");
    let landed = branch_of(&world, &upstream, "engine");
    world.until("the release to be out before anything launches", |world| {
        matches!(
            world.on_onevcs(|| onevcs::release_status(&landed, None)),
            Ok(onevcs::ReleaseStatus::Released { .. })
        )
    });

    // Only now is the consumer launched, against a version that already exists.
    let mut across = consumer(Some("fast"));
    across["deps"] = json!([format!("run:{upstream}#engine")]);
    across["consumes"] = json!({format!("run:{upstream}#engine"): "crate"});
    let run = start(&world, "adoption-draft-not-needed", vec![across]);
    world.until("the consumer to settle", |world| {
        settled_status(world, &run, "consumer").is_some()
    });

    let settled = settlement_of(&world, &run, "consumer");
    assert_eq!(
        settled["payload"]["status"],
        json!("done"),
        "a node whose release was already out was held anyway: {settled}"
    );
    assert_eq!(settled["payload"]["outcome"], json!("merged"), "{settled}");
    // The only draft is the one every reasonless publication opens while its
    // checks run, and it was lifted: nothing held it for a release.
    assert_no_draft_was_held(&world, &run);
    // And it was dispatched exactly once: there was nothing to come back for.
    assert_eq!(tasks_of(&world, "consumer").len(), 1);
}

/// A **published**-adoption node never enters the draft state: it is held until
/// its dependency's release answers, and then settles `done` like any other node.
///
/// The draft belongs to fast adoption alone, and the reason is what the two modes
/// each buy. A `published` node is not scheduled until the release is out, so it
/// launches against a version rather than a git pin and has no temporary pin for
/// a draft to hold back — drafting it would hold a change nothing was wrong with.
#[test]
fn a_published_node_is_never_held_as_a_draft_and_settles_done_on_its_release() {
    let world = watching("adoption-published-undrafted");
    world.write_graphs();
    let (engine_repo, _consumer) = two_repositories_opening_a_change(&world);
    let (script, answer) = world.probe_in(&engine_repo, ENGINE);
    world.releases(&automated(&script));
    releases_at(&answer, "0.1.0");
    world.script("gh.merged", "");

    let run = start(
        &world,
        "adoption-published-undrafted",
        vec![engine(), consumer(Some("published"))],
    );
    // Held: the release has not moved, and the node is not dispatched.
    world.until("the wait to carry its own answer", |world| {
        answered(world, &run, "consumer") == Some("not-released".to_owned())
    });
    assert!(!dispatched(&world, &run, "consumer"));

    // The release answers, and that is the only thing that starts it.
    releases_at(&answer, "0.2.0");
    world.until("the consumer to settle", |world| {
        settled_status(world, &run, "consumer").is_some()
    });

    let settled = settlement_of(&world, &run, "consumer");
    assert_eq!(
        settled["payload"]["status"],
        json!("done"),
        "a published-adoption node reported a state that belongs to fast adoption: {settled}"
    );
    assert_eq!(settled["payload"]["outcome"], json!("merged"), "{settled}");
    // Never, at any point in the run: not in a settlement, not at the host, and
    // not in the sibling's own record of what it published.
    assert!(
        world
            .events_of(&run, "node-settled")
            .iter()
            .all(|event| event["payload"]["status"] != json!("complete-but-draft")),
        "a published-adoption node settled as a draft at some point: {:?}",
        world.events_of(&run, "node-settled")
    );
    assert_no_draft_was_held(&world, &run);
}

/// That no change in `run` was **held** as a draft: every `change-drafted` it
/// recorded is the draft lifecycle's own, opened while the checks ran and carrying
/// no reason, and each such draft was lifted rather than kept.
///
/// What a draft reason would have recorded instead is a `change-drafted` of kind
/// `awaiting-release` or `held`, and the host would never have been asked to lift
/// it: a publication carrying a reason is never lifted by green checks.
fn assert_no_draft_was_held(world: &World, run: &str) {
    let drafted = world.events_of(run, "change-drafted");
    assert!(
        drafted
            .iter()
            .all(|event| event["payload"]["kind"] == json!("awaiting-checks")),
        "a change was held as a draft with a reason: {drafted:?}"
    );
    assert_eq!(
        world.events_of(run, "draft-lifted").len(),
        drafted.len(),
        "a draft the lifecycle opened was never lifted: {:?}",
        gh_calls(world)
    );
}

/// A fast node whose awaited target is a **human step** is held as a draft too.
///
/// `released` is the one answer that lets a pin go, and there are three others
/// that reach the publication. This is one: the dependency's work has landed and
/// nobody has recorded the release yet, so the pin is exactly as temporary as it
/// is against an automated target nothing has released — and landing the change
/// would make it permanent in the same way.
#[test]
fn a_fast_node_awaiting_a_human_step_is_held_as_a_draft() {
    let world = watching("adoption-draft-human-step");
    world.write_graphs();
    let (engine_repo, _consumer) = two_repositories_opening_a_change(&world);
    let (script, answer) = world.probe_in(&engine_repo, ENGINE);
    world.releases(&both_styles(&script));
    // The automated target *is* released, so the only thing that can hold this
    // node is the human-step target it consumes.
    releases_at(&answer, "0.1.0");
    world.script("gh.merged", "");

    let mut waiting = consumer(Some("fast"));
    waiting["consumes"] = json!({ENGINE: "wheel"});
    let run = start(&world, "adoption-draft-human-step", vec![engine(), waiting]);
    world.until("the consumer to settle", |world| {
        settled_status(world, &run, "consumer").is_some()
    });

    let settled = settlement_of(&world, &run, "consumer");
    assert_eq!(
        settled["payload"]["status"],
        json!("complete-but-draft"),
        "a node awaiting a human step landed its git pin: {settled}"
    );
    let detail = settled["payload"]["detail"]
        .as_str()
        .expect("a draft settlement says why");
    assert!(
        detail.starts_with(
            "complete, and held as a draft: awaiting the wheel release of \
             github.com/owner/engine, pinned to "
        ),
        "the settlement does not name the human-step target it awaits: {detail}"
    );

    let calls = gh_calls(&world);
    assert!(
        calls
            .iter()
            .any(|call| call.iter().any(|arg| arg == "--draft")),
        "the change request was not opened as a draft: {calls:?}"
    );
    assert!(
        !calls
            .iter()
            .any(|call| call.first().map(String::as_str) == Some("pr")
                && call.get(1).map(String::as_str) == Some("merge")),
        "a change awaiting a human step was handed to the host to merge: {calls:?}"
    );
    world.run(&["stop", &run]).exited(0);
}

/// A fast node whose probe **could not answer** is held as a draft, and never
/// landed on the strength of a question nothing came back from.
///
/// The third answer that reaches the publication, and the one where the safe
/// direction has to be chosen deliberately: an unusable answer says nothing about
/// whether the release happened, so reading it as *released* would land the pin
/// and reading it as anything else holds the change. The draft is the second, and
/// a person is left a change request to finish rather than a permanent pin.
#[test]
fn a_fast_node_whose_probe_could_not_answer_is_held_as_a_draft() {
    let world = watching("adoption-draft-unanswered");
    world.write_graphs();
    let (engine_repo, _consumer) = two_repositories_opening_a_change(&world);
    let (script, answer) = world.probe_in(&engine_repo, ENGINE);
    world.releases(&automated(&script));
    // A version at the landing, so the baseline the engine's publication captures
    // is one a later answer can be compared against — and so the probe breaking is
    // the only thing that has changed by the time the consumer publishes.
    releases_at(&answer, "0.1.0");
    world.script("gh.merged", "");
    // The consumer's turn is held open, because the question this journey is about
    // is asked at the consumer's *publication*: the probe has to break after the
    // engine has landed and before the consumer settles.
    world.script("consumer.turn-open", "");
    world.script("consumer.wait", "hold");

    let run = start(
        &world,
        "adoption-draft-unanswered",
        vec![engine(), consumer(Some("fast"))],
    );
    world.until("the engine to land its work", |world| {
        settled_status(world, &run, ENGINE) == Some("done".to_owned())
    });

    // A probe that prints something that is not a version at all: answered
    // unusably, which is neither released nor not released.
    releases_at(&answer, "whatever-the-nightly-was");
    world.release("consumer.go");
    world.until("the consumer to settle", |world| {
        settled_status(world, &run, "consumer").is_some()
    });

    let settled = settlement_of(&world, &run, "consumer");
    assert_eq!(
        settled["payload"]["status"],
        json!("complete-but-draft"),
        "a probe that could not answer was read as a release, and landed the pin: {settled}"
    );
    let calls = gh_calls(&world);
    assert!(
        calls
            .iter()
            .any(|call| call.iter().any(|arg| arg == "--draft")),
        "the change request was not opened as a draft: {calls:?}"
    );
    assert!(
        !calls
            .iter()
            .any(|call| call.first().map(String::as_str) == Some("pr")
                && call.get(1).map(String::as_str) == Some("merge")),
        "a change whose release nothing answered for was handed to the host to merge: {calls:?}"
    );

    // And the hold was the hold: an answer the host can read lifts it, which is
    // what says the draft was the unusable answer rather than the probe being
    // broken for good.
    world.script("consumer.work", "consumer pins the released engine 0.2.0\n");
    releases_at(&answer, "0.2.0");
    world.until("the readable answer to finish the node", |world| {
        settled_status(world, &run, "consumer") == Some("done".to_owned())
    });
    world.run(&["stop", &run]).exited(0);
}

/// Rule the engine repository's publications to **open a change request** a
/// person is left to merge, and everything else to land with git.
///
/// The dependency's work has to really reach a base branch for `onevcs` to
/// resolve it as landed, and a `change-*` publication lands through the `gh`
/// stand-in, which moves no git ref — so the merge is this journey's own, made
/// the way a person's is: with git, carrying the trailer `onevcs` reads.
fn the_engine_publishes_by_opening_a_change(world: &World) {
    std::fs::write(
        world.onevcs_home().join("rules.yml"),
        format!(
            "version: 3\n\
             rules:\n\
             \x20 - match: {{host: github.com, owner: owner, name: {ENGINE}}}\n\
             \x20   publication: change-open\n\
             \x20   approvals: none\n\
             default:\n\
             \x20 publication: local-direct\n\
             \x20 approvals: none\n"
        ),
    )
    .expect("the rules file is written");
}

/// Give this checkout the commits one branch carries.
///
/// A publication pushes the branch here, so most of the time it is already a ref
/// of this checkout; a push still on its way has not arrived yet, which is what
/// the wait is for.
fn bring_the_branch_here(world: &World, checkout: &Path, branch: &str) {
    world.until(
        &format!("a copy of {branch} to reach this world"),
        |world| {
            !crate::harness::git(world, checkout, &["branch", "--list", branch])
                .trim()
                .is_empty()
                || onepipeline_testfakes::profile::process::Command::new("git")
                    .args([
                        "fetch",
                        "--force",
                        "origin",
                        &format!("refs/heads/{branch}:refs/heads/{branch}"),
                    ])
                    .current_dir(checkout)
                    .env("GIT_CONFIG_GLOBAL", world.gitconfig())
                    .output()
                    .is_ok_and(|fetched| fetched.status.success())
        },
    );
}

/// Take one branch onto its base, the way the person a `change-open` publication
/// leaves it to does: `--no-ff`, carrying the `Onevcs-Landed-Commit:` trailer
/// that names the commit the landing landed.
fn land(world: &World, checkout: &Path, branch: &str) {
    bring_the_branch_here(world, checkout, branch);
    let tip = tip_of(world, checkout, branch);
    crate::harness::git(
        world,
        checkout,
        &[
            "merge",
            "--no-ff",
            "-m",
            &format!("chore: land {branch}\n\nOnevcs-Landed-Commit: {tip}\n"),
            branch,
        ],
    );
    crate::harness::git(world, checkout, &["push", "origin", "main"]);
}

/// The commit one branch is at, which is the commit spelling of a landing: the
/// work itself, rather than the merge that took it onto the base.
fn tip_of(world: &World, checkout: &Path, branch: &str) -> String {
    crate::harness::git(world, checkout, &["rev-parse", branch])
        .trim()
        .to_owned()
}

/// The change request's URL one node's publication opened, as the run recorded
/// it: the spelling of a landing a person reads a change in.
fn change_url_of(world: &World, run: &str, node: &str) -> String {
    world
        .journal(run)
        .into_iter()
        .find(|event| event["kind"] == "change-opened" && event["labels"]["node"] == node)
        .and_then(|event| event["payload"]["url"].as_str().map(str::to_string))
        .unwrap_or_else(|| panic!("nothing recorded the change request {node} opened"))
}

/// Which of the two spellings of a landing a settle names.
#[derive(Clone, Copy)]
enum Spelling {
    /// The commit the work is at.
    Commit,
    /// The change request a person reads it in.
    ChangeRequest,
}

/// How the reconciled baseline's `onevcs release status` read meets its streams.
#[derive(Clone, Copy)]
enum BaselineRead {
    /// Whenever the driver's own asks leave them.
    AsItComes,
    /// Unreadable for the first read, the way a Windows append's lock leaves them.
    #[cfg(unix)]
    RefusedFirst,
}

// llmlint: ignore-block[expensive_tests_stay_behind_their_own_edge] the edge this journey needs is the crate under test itself — its own release watch, a real `onevcs` publication and a real probe subprocess — so a narrower project would declare the same dependency and skip nothing.
/// A node settled from evidence says **where the work landed**, and that is what
/// the release question is put about — re-read as the run goes on, rather than
/// frozen at the moment the node settled.
///
/// The ordering is the point: an operator states a landing after the fact by
/// definition, so the settle comes first here, the merge second, and what the run
/// answers is read after each. `docs/contract-divergences.md` entry 40 records
/// what a frozen answer cost.
fn a_settled_landing_is_what_the_release_is_correlated_through(name: &str, spelling: Spelling) {
    let world = watching(name);
    world.write_graphs();
    let (engine_repo, _consumer) = two_repositories(&world);
    the_engine_publishes_by_opening_a_change(&world);
    let (script, answer) = world.probe_in(&engine_repo, ENGINE);
    world.releases(&automated(&script));
    // No answer file at all: the target has no release yet, which is an answer
    // and is what the baseline at the landing is captured against.

    // `landed` opens the change request that carries the work. `broken` is the
    // node whose *record* goes wrong — its dispatch fails, so the run holds a
    // branch that never reached a base and no landing at all — and `consumer` is
    // what that costs: it may not start until the release carrying its
    // dependency's work is out.
    let mut landed = engine();
    landed["id"] = json!("landed");
    // No edge from `broken` to `landed`: a dependent of `landed`'s unlanded change
    // is placed on its branch (`docs/contract-divergences.md` entry 115), and then
    // the commit this journey states as the landing would be on `broken`'s branch
    // too — a commit two pieces of work answer to, which `onevcs` refuses to
    // resolve. `broken` keeps a branch of its own, and the journey waits for both.
    let mut broken = engine();
    broken["id"] = json!("broken");
    let mut consumer = consumer(Some("published"));
    consumer["deps"] = json!(["broken"]);
    world.script("broken.fail", "1");
    world.script("hold.wait", "hold");
    let run = start(
        &world,
        name,
        vec![landed, broken, consumer, agent("hold", &[])],
    );

    world.until(
        "the broken node to fail and the landed one to settle",
        |world| {
            settled_status(world, &run, "broken") == Some("failed".to_owned())
                && settled_status(world, &run, "landed") == Some("done".to_owned())
        },
    );
    assert!(
        !dispatched(&world, &run, "consumer"),
        "a node whose dependency failed was dispatched"
    );
    let branch = branch_of(&world, &run, "landed");
    bring_the_branch_here(&world, &engine_repo.checkout, &branch);
    let landing = match spelling {
        Spelling::Commit => tip_of(&world, &engine_repo.checkout, &branch),
        Spelling::ChangeRequest => change_url_of(&world, &run, "landed"),
    };

    // Both envelope versions this build reads are driven through the real binary
    // here, one on each spelling: the version this build writes, and the version
    // before it — which is what every caller written before the landing existed
    // still sends, this repository's own journeys and the orchestration
    // repository's pass-through wrapper included. Neither the settle nor the
    // correlation may notice which of the two arrived.
    let version = match spelling {
        Spelling::Commit => onepipeline::channel::REPLY_ENVELOPE_VERSION,
        Spelling::ChangeRequest => 2,
    };

    // Settled at what an operator can see it reached, naming where the work is.
    // Everything the run itself recorded about `broken` still points at a branch
    // of its own that never landed and never will.
    world
        .run_with_stdin(
            &["reply", &run],
            &json!({"version": version, "commands": [{
                "op": "settle", "id": "broken", "outcome": "done",
                "evidence": "the change carrying this work is open; the dispatch died before \
                             it merged, and the run recorded the death and never the change",
                "landing": landing,
            }]})
            .to_string(),
        )
        .exited(0)
        .out_has("\"applied\"");

    // The landing resolves to the work it names, and the answer is about *that*:
    // not landed, because nobody has merged it yet. A reference nothing could
    // resolve answers `not-answered`, which is a different word and a different
    // thing to do next.
    world.until("the wait to answer about the landing", |world| {
        answered(world, &run, "consumer") == Some("not-landed".to_owned())
    });
    assert!(
        !dispatched(&world, &run, "consumer"),
        "a published node started with its dependency's work unlanded"
    );

    // Then a person merges it, which is the only thing that changes: the run's
    // own record of `broken` still names a branch that never landed. A
    // correlation that froze what it read when the node settled would go on
    // answering `not-landed` for ever.
    let asked = world.probe_runs(ENGINE);
    land(&world, &engine_repo.checkout, &branch);
    world.until("the merged landing to be probed", |world| {
        answered(world, &run, "consumer") == Some("not-released".to_owned())
    });
    assert!(
        world.probe_runs(ENGINE) > asked,
        "the landing this settle named was never probed, so nothing asked about it"
    );

    // And the release itself is what starts the node, which is the whole of what
    // naming the landing bought: a hold that ends because a release carrying
    // *that work* is out.
    releases_at(&answer, "0.2.0");
    world.until("the held node to run", |world| {
        dispatched(world, &run, "consumer")
    });
    let arrived = world
        .events_of(&run, "release-arrived")
        .into_iter()
        .find(|event| event["labels"]["node"] == "consumer")
        .expect("the arrival of the release the node waited on was reported");
    assert_eq!(arrived["payload"]["dep"], json!("broken"));
    assert_eq!(arrived["payload"]["version"], json!("0.2.0"));

    world.release("hold.go");
    world.until("the run to settle", |world| {
        world.run_file(&run, "result.json").is_file()
    });
}

/// The commit spelling of a landing, driven end to end.
#[test]
fn a_node_settled_from_evidence_is_correlated_through_the_commit_it_names() {
    a_settled_landing_is_what_the_release_is_correlated_through(
        "adoption-settled-commit",
        Spelling::Commit,
    );
}

/// The change-request spelling of the same landing, driven the same way: one
/// field, both spellings `onevcs` resolves work by.
#[test]
fn a_node_settled_from_evidence_is_correlated_through_the_change_request_it_names() {
    a_settled_landing_is_what_the_release_is_correlated_through(
        "adoption-settled-change",
        Spelling::ChangeRequest,
    );
}

/// Say that the probe can no longer answer, whole or not at all.
///
/// An answer file that is there and holds nothing is what a probe caught
/// mid-write looks like, and the shipped probe reports it as a probe that could
/// not answer — non-zero, which `onevcs` reads as `not-answered` and never as a
/// release that has not happened. Which is the case this exists for: it is the
/// answer that must never follow a version.
fn stops_answering(answer: &Path) {
    let whole = answer.with_extension("unanswerable");
    std::fs::write(&whole, "").expect("the unanswerable probe answer is written");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    loop {
        match std::fs::rename(&whole, answer) {
            Ok(()) => return,
            Err(failure) if std::time::Instant::now() >= deadline => panic!(
                "the probe's answer {} could not be replaced: {failure}",
                answer.display()
            ),
            Err(_) => {
                onepipeline_testfakes::profile::thread::sleep(std::time::Duration::from_millis(20))
            }
        }
    }
}

/// The wait surfaces one node's hold has raised, in the order they were raised.
fn wait_surfaces_of(world: &World, run: &str, node: &str) -> Vec<Value> {
    world
        .events_of(run, "planner-surface-queued")
        .into_iter()
        .filter(|event| {
            event["payload"]["kind"] == "release-wait" && event["labels"]["node"] == node
        })
        .collect()
}

/// The waits one node has been told about, in the order they were raised.
fn waits_of(world: &World, run: &str, node: &str) -> Vec<Value> {
    world
        .events_of(run, "release-wait")
        .into_iter()
        .filter(|event| event["labels"]["node"] == node)
        .collect()
}

// llmlint: ignore-end[expensive_tests_stay_behind_their_own_edge]

/// Take one branch onto its base the way a host's squash merge does: every commit
/// of it collapsed into one new commit on the base, which no branch of the work
/// carries — the commit an operator reads off the merge and states.
fn squash_land(world: &World, checkout: &Path, branch: &str) -> String {
    bring_the_branch_here(world, checkout, branch);
    crate::harness::git(world, checkout, &["merge", "--squash", branch]);
    crate::harness::git(
        world,
        checkout,
        &["commit", "-m", &format!("feat: land {branch} (#1)")],
    );
    crate::harness::git(world, checkout, &["push", "origin", "main"]);
    crate::harness::git(world, checkout, &["rev-parse", "HEAD"])
        .trim()
        .to_owned()
}

fn line_about<'a>(printed: &'a str, node: &str) -> &'a str {
    printed
        .lines()
        .find(|line| line.split_whitespace().next() == Some(node))
        .unwrap_or_else(|| panic!("the view printed no line about {node}:\n{printed}"))
}

fn tier_of(spelling: Spelling) -> &'static str {
    match spelling {
        Spelling::Commit => "stated-commit",
        Spelling::ChangeRequest => "stated-change-request",
    }
}

// llmlint: ignore-block[expensive_tests_stay_behind_their_own_edge] the edge this journey needs is the crate under test itself — its own views, its own write-back into a real store, and a real `onevcs` publication — so a narrower project would declare the same dependency and skip nothing.
/// A node settled from evidence at the landing that carried its work reads as
/// **landed** in every surface a manager reads — `results`, `status` and the
/// board the write-back keeps — on the tier that answer rests on, and never off a
/// read of the branch its failed dispatch left behind.
///
/// The incident this is for: a change squash-merged, the manager settled its node
/// at the merge, and `results` went on printing `NOT landed` by re-reading the
/// superseded dispatch branch while the run record said the work had landed. The
/// before is read here too, so the journey shows the read it replaces.
fn a_stated_landing_reads_landed_in_every_surface(name: &str, spelling: Spelling) {
    let world = watching(name);
    world.write_graphs();
    let (engine_repo, _consumer) = two_repositories(&world);
    the_engine_publishes_by_opening_a_change(&world);

    // `landed` opens the change request that carries the work, and `broken` is the
    // node whose record goes stale: its dispatch opens a change request of its own
    // that nobody merges, so the run records it done and unlanded on a branch the
    // work never reached a base from. `hold` keeps the run driven throughout.
    let mut landed = engine();
    landed["id"] = json!("landed");
    let mut broken = engine();
    broken["id"] = json!("broken");
    broken["deps"] = json!(["landed"]);
    world.script("hold.wait", "hold");
    let run = start(&world, name, vec![landed, broken, agent("hold", &[])]);
    world.until("the broken node to settle", |world| {
        settled_status(world, &run, "broken") == Some("done".to_owned())
    });
    let superseded = change_url_of(&world, &run, "broken");
    let project = format!("plans:{}", project_id(name));
    let board = |world: &World| {
        world
            .store_tasks(&project)
            .into_iter()
            .find(|task| task["item"]["metadata"]["onepipeline.id"] == "broken")
            .map(|task| task["item"]["metadata"].clone())
    };
    world.until_store("the superseded change to reach the board", |world| {
        board(world).is_some_and(|metadata| {
            metadata["onepipeline.landing"] == "unlanded"
                && metadata["onepipeline.change_url"] == json!(superseded)
        })
    });

    // A person merges the work — `landed`'s change — and every surface is read
    // before the manager states it, so what moves afterwards is the statement alone.
    let branch = branch_of(&world, &run, "landed");
    let landing = match spelling {
        Spelling::Commit => squash_land(&world, &engine_repo.checkout, &branch),
        Spelling::ChangeRequest => {
            land(&world, &engine_repo.checkout, &branch);
            change_url_of(&world, &run, "landed")
        }
    };
    let before = world.run(&["results", &run]);
    before.exited(0);
    assert!(
        line_about(&before.stdout, "broken").contains("NOT landed"),
        "the superseded branch was not read as unlanded before the statement:\n{}",
        before.stdout
    );
    let counted = not_landed_in_listing(&world, &run);
    assert!(
        counted >= 1,
        "the listing counted no unlanded work before the statement"
    );

    // Settled again at the outcome it already holds: stating where the work landed
    // is a correction, not a duplicate.
    let settled = world.run_with_stdin(
        &["reply", &run],
        &json!({"version": onepipeline::channel::REPLY_ENVELOPE_VERSION, "commands": [{
            "op": "settle", "id": "broken", "outcome": "done",
            "evidence": "the work merged in the other change; this node's own was superseded",
            "landing": landing,
        }]})
        .to_string(),
    );
    settled.exited(0).out_has("\"applied\"");
    // No release is declared for this repository, so there is no release to warn of.
    settled.err_lacks("release baseline");

    // `results`: landed, on the stated tier, at the stated reference — and no
    // verdict read off the superseded branch beside it.
    let stated = format!(
        "landed on its base — {}: stated from evidence at {landing}",
        tier_of(spelling)
    );
    world.until("results to read the stated landing", |world| {
        let results = world.run(&["results", &run]);
        line_about(&results.stdout, "broken").contains(&stated)
    });
    let results = world.run(&["results", &run]);
    let line = line_about(&results.stdout, "broken");
    for contradiction in ["NOT landed", "UNDECIDED", "the run observed"] {
        assert!(
            !line.contains(contradiction),
            "the stated landing was contradicted by `{contradiction}`: {line}"
        );
    }

    // `status`: not counted as work that has not landed, nor as undecided.
    let status = world.run(&["status", &run]);
    status.exited(0);
    assert!(
        !status.stdout.lines().any(|line| {
            (line.contains("have not landed") || line.contains("could not decide"))
                && line.contains("broken")
        }),
        "status counts a node settled at its landing as outstanding:\n{}",
        status.stdout
    );

    // `runs`, served off the summary document: one fewer node not landed.
    world.until("the listing to count the stated landing", |world| {
        not_landed_in_listing(world, &run) == counted - 1
    });

    // The board: the same interpretation, with the tier and the stated reference in
    // place of the superseded change the run had recorded.
    world.until_store("the stated landing to reach the board", |world| {
        board(world).is_some_and(|metadata| {
            let referenced = match spelling {
                Spelling::Commit => {
                    metadata["onepipeline.landing_commit"] == json!(landing)
                        && metadata.get("onepipeline.change_url").is_none()
                }
                Spelling::ChangeRequest => metadata["onepipeline.change_url"] == json!(landing),
            };
            metadata["onepipeline.landing"] == "landed"
                && metadata["onepipeline.landing_evidence"] == tier_of(spelling)
                && referenced
        })
    });
    assert_ne!(landing, superseded);

    world.release("hold.go");
    world.until("the run to settle", |world| {
        world.run_file(&run, "result.json").is_file()
    });
    // And the run's own result, written as it closed, says the same.
    let result = world.run_json(&run, "result.json");
    let settled = result["nodes"]
        .as_array()
        .and_then(|nodes| nodes.iter().find(|node| node["id"] == "broken"))
        .unwrap_or_else(|| panic!("the result names no broken node: {result}"));
    assert_eq!(settled["landing"], json!("landed"), "{settled}");
}

/// A node settled at a **squash-merge commit** reads as landed everywhere.
#[test]
fn a_node_settled_at_a_squash_merge_commit_reads_landed_in_every_surface() {
    a_stated_landing_reads_landed_in_every_surface("adoption-stated-squash", Spelling::Commit);
}

/// A node settled at a **change request's URL** reads as landed everywhere.
#[test]
fn a_node_settled_at_a_change_request_reads_landed_in_every_surface() {
    a_stated_landing_reads_landed_in_every_surface(
        "adoption-stated-change",
        Spelling::ChangeRequest,
    );
}
// llmlint: ignore-end[expensive_tests_stay_behind_their_own_edge]

fn not_landed_in_listing(world: &World, run: &str) -> usize {
    let listing = world.run(&["runs"]);
    rows(&listing.stdout)
        .into_iter()
        .find(|line| line.split_whitespace().any(|word| word == run))
        .and_then(|row| {
            let before = &row[..row.find(" not landed")?];
            before.rsplit([' ', ',']).next()?.parse().ok()
        })
        .unwrap_or(0)
}

// llmlint: ignore-block[expensive_tests_stay_behind_their_own_edge] the edge this journey needs is the crate under test itself — its own reply applying an edit with nothing driving the run, and a real `onevcs` release document — so a narrower project would declare the same dependency and skip nothing.
/// A settle the reply applies itself, with nothing driving the run, says what it
/// could not ask about the landing's release as a driven one does — here, that
/// the repository's release document could not be read.
#[test]
fn an_undriven_settle_says_when_its_release_question_could_not_be_asked() {
    let name = "adoption-undriven-settle";
    let world = World::new(name);
    world.write_graphs();
    let _repositories = two_repositories(&world);
    let path = world.plan(
        name,
        &plan_of(
            name,
            vec![human("approve", &[]), {
                let mut blocked = engine();
                blocked["deps"] = json!(["approve"]);
                blocked
            }],
        ),
    );
    // Returns when the run cannot advance without a person, so nothing drives it.
    world.run(&["start", &path, "--attach"]).exited(0);
    world.releases("version: 1\nrepositories: [this is not a document\n");

    let landing = "3f9a1c2e5b7d9081f2a3b4c5d6e7f8091a2b3c4d";
    world
        .run_with_stdin(
            &["reply", name],
            &json!({"version": onepipeline::channel::REPLY_ENVELOPE_VERSION, "commands": [{
                "op": "settle", "id": ENGINE, "outcome": "done",
                "evidence": "the work merged by hand while the approval waited",
                "landing": landing,
            }]})
            .to_string(),
        )
        .exited(0)
        .out_has("\"reply\":0")
        .out_has("\"applied\"")
        .err_has(&format!(
            "node '{ENGINE}' was settled at {landing}, and what its repository"
        ))
        .err_has("could not be read, so whether that landing has a release baseline was not asked");
}
// llmlint: ignore-end[expensive_tests_stay_behind_their_own_edge]

/// The world both release-evidence journeys run in: a node whose dispatch failed
/// after the change carrying its work was opened, a `published` node waiting on
/// that node's release, and a release **already out** before anything asks.
///
/// Already out is the point. The first answer any question about that landing
/// gets is a version, so no baseline is ever captured for it — neither by a
/// publication, because the merge is a person's, nor by a first answer of *no
/// release* — which is exactly the landing `onevcs` can never release by probing.
fn a_released_landing_nobody_published(name: &str) -> (World, String, Repository, String, PathBuf) {
    let world = watching(name);
    world.write_graphs();
    let (engine_repo, _consumer) = two_repositories(&world);
    the_engine_publishes_by_opening_a_change(&world);
    let (script, answer) = world.probe_in(&engine_repo, ENGINE);
    world.releases(&automated(&script));
    releases_at(&answer, "0.2.0");

    let mut landed = engine();
    landed["id"] = json!("landed");
    let mut broken = engine();
    broken["id"] = json!("broken");
    broken["deps"] = json!(["landed"]);
    let mut consumer = consumer(Some("published"));
    consumer["deps"] = json!(["broken"]);
    world.script("broken.fail", "1");
    world.script("hold.wait", "hold");
    let run = start(
        &world,
        name,
        vec![landed, broken, consumer, agent("hold", &[])],
    );
    world.until("the broken node to settle", |world| {
        settled_status(world, &run, "broken") == Some("failed".to_owned())
    });
    let branch = branch_of(&world, &run, "landed");
    (world, run, engine_repo, branch, answer)
}

fn settle_broken(world: &World, run: &str, landing: &str, extra: Value) -> crate::harness::Run {
    let mut command = json!({
        "op": "settle", "id": "broken", "outcome": "done",
        "evidence": "the change carrying this work merged; the dispatch died first",
        "landing": landing,
    });
    if let Value::Object(fields) = extra {
        command
            .as_object_mut()
            .expect("the command is an object")
            .extend(fields);
    }
    world.run_with_stdin(
        &["reply", run],
        &json!({"version": onepipeline::channel::REPLY_ENVELOPE_VERSION, "commands": [command]})
            .to_string(),
    )
}

/// What `onevcs release status` answers about one reference, whatever it exits.
///
/// Not [`onevcs_release`], which holds the command to succeeding: a landing
/// nobody has released yet is an answer too, and it is the one read here before a
/// release is recorded.
fn release_status_of(world: &World, reference: &str) -> Option<onevcs::ReleaseStatus> {
    release_status(world, reference).ok()
}

/// The same read, saying what `onevcs` printed where it printed no answer.
fn release_status(world: &World, reference: &str) -> Result<onevcs::ReleaseStatus, String> {
    let output =
        onepipeline_testfakes::profile::process::Command::new(crate::harness::onevcs_binary())
            .args(["release", "status", reference, "--json"])
            .env("ONEVCS_HOME", world.onevcs_home())
            .env("GIT_CONFIG_GLOBAL", world.gitconfig())
            .stdin(std::process::Stdio::null())
            .output()
            .expect("the onevcs binary runs");
    serde_json::from_slice(&output.stdout).map_err(|_| {
        format!(
            "exit {:?}, stderr: {}",
            output.status.code(),
            String::from_utf8_lossy(&output.stderr).trim()
        )
    })
}

/// What `onevcs release status` answers about `reference` while a driver is asking it
/// about the same landing, waiting past a read that printed no answer.
///
/// The run's release watch asks on its own schedule, and every ask appends to the event
/// streams this read resolves the landing from. Each append holds its stream under an
/// exclusive lock, which Windows enforces against readers too: a read that meets one
/// finds that stream unreadable and can be refused, with nothing on stdout. That is not
/// an answer to assert on, so it is waited past and said, and `on_refused` is handed
/// what the command printed; whatever the command answers is returned, to be asserted
/// on whole.
fn answered_release_status(
    world: &World,
    reference: &str,
    mut on_refused: impl FnMut(&str),
) -> onevcs::ReleaseStatus {
    let mut answered = None;
    world.until_store(
        &format!("`onevcs release status {reference}` to answer"),
        |world| match release_status(world, reference) {
            Ok(status) => {
                answered = Some(status);
                true
            }
            Err(refused) => {
                eprintln!("`onevcs release status {reference}` printed no answer: {refused}");
                on_refused(&refused);
                false
            }
        },
    );
    answered.expect("the wait ends on an answer")
}

// llmlint: ignore-block[tests_mirror_real_usage] the condition is a Windows append's
// exclusive lock on a stream a read resolves from (job 118885600571), which no command
// can hold open on a Unix host and no CLI input produces; this stands in for it for the
// one squash-merge journey that reads past a refused read, which otherwise drives only
// the compiled binary and a real `onevcs`.
/// The event streams of `world`'s `onevcs` home, made unreadable until
/// [`restore`](UnreadableStreams::restore) gives each back the mode it had.
///
/// Unix stands in for the Windows lock this way: a read of a stream an append holds
/// there fails to read it, and a read of a stream with no read permission fails here,
/// each before `onevcs` prints an answer.
#[cfg(unix)]
struct UnreadableStreams(Vec<(std::path::PathBuf, std::fs::Permissions)>);

#[cfg(unix)]
impl UnreadableStreams {
    fn of(world: &World) -> Self {
        use std::os::unix::fs::PermissionsExt;
        let streams = world.onevcs_home().join("streams");
        let held: Vec<_> = std::fs::read_dir(&streams)
            .expect("the onevcs home has streams")
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| {
                path.file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name.ends_with(".ndjson"))
            })
            .map(|path| {
                let mode = std::fs::metadata(&path).expect("a stream").permissions();
                std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o000))
                    .expect("a stream made unreadable");
                (path, mode)
            })
            .collect();
        assert!(!held.is_empty(), "no stream under {}", streams.display());
        Self(held)
    }

    fn restore(&mut self) {
        for (path, mode) in self.0.drain(..) {
            std::fs::set_permissions(&path, mode).expect("a stream's mode restored");
        }
    }
}
// llmlint: ignore-end[tests_mirror_real_usage]

/// Run one pasted `onevcs …` line through `sh`, the way a person pasting it does,
/// with this world's `onevcs` standing in for the one on their `PATH`.
fn paste_into_a_shell(world: &World, line: &str) {
    let rest = line
        .strip_prefix("onevcs ")
        .unwrap_or_else(|| panic!("not an onevcs command: {line}"));
    let binary = crate::harness::onevcs_binary();
    let output = onepipeline_testfakes::profile::process::Command::new("sh")
        .arg("-c")
        .arg(format!("'{}' {rest}", binary.display()))
        .env("ONEVCS_HOME", world.onevcs_home())
        .env("GIT_CONFIG_GLOBAL", world.gitconfig())
        .stdin(std::process::Stdio::null())
        .output()
        .expect("sh runs");
    assert!(
        output.status.success(),
        "the pasted `{line}` failed: {}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

fn arrived_version(world: &World, run: &str, node: &str) -> Value {
    world
        .events_of(run, "release-arrived")
        .into_iter()
        .find(|event| event["labels"]["node"] == node)
        .map(|event| event["payload"]["version"].clone())
        .unwrap_or_else(|| panic!("no release was reported arriving for {node}"))
}

// llmlint: ignore-block[expensive_tests_stay_behind_their_own_edge] the edge this journey needs is the crate under test itself — its own reply, its own release watch, a real `onevcs` store and a real probe subprocess — so a narrower project would declare the same dependency and skip nothing.
/// Settling a node at a landing no release will ever be attributed to by probing
/// **says so in the same reply**, with the acknowledgement command ready to paste
/// — and pasting it is what releases the node waiting on that work.
///
/// The incident: a manager settled a node at a merge after the fact, nothing
/// captured a release baseline for it, and the dependent held `not-answered` with
/// nothing saying why until somebody verified the release by hand and found the
/// command. Driven in both spellings, because they are answered differently: a
/// change request's URL resolves to the landed work and has no baseline, and a
/// squash-merge commit no branch carries does not resolve at all — so its line
/// says to state the change request instead, and settling again there is
/// accepted as the correction it is. What that second settle is answered with is
/// the linked `onevcs`'s to decide: a landing it finds from the change request's
/// number in the base, after the publication that made it has ended, is
/// reconciled where it is found — the baseline captured at that commit while no
/// tag contains it — so the reply owes no command, the wait it raised answers
/// `not-released` rather than `not-answered`, and the next release lifts it with
/// nothing recorded by hand.
///
/// `broken`'s dispatch failed before it published, so the run knows no change
/// request for it until a settle states one: the first squash-commit settle has
/// nothing to fall back to, and its command keeps the placeholder. Once a settle
/// has stated a change request, a later commit `onevcs` cannot resolve is asked
/// again at that change request — `docs/contract-divergences.md` entry 40 — and
/// what the line says and names is that change request's answer.
fn a_landing_with_no_release_baseline_is_answered_at_the_settle(
    name: &str,
    spelling: Spelling,
    read: BaselineRead,
) {
    let (world, run, engine_repo, branch, answer) = a_released_landing_nobody_published(name);
    let url = change_url_of(&world, &run, "landed");
    let landing = match spelling {
        Spelling::Commit => squash_land(&world, &engine_repo.checkout, &branch),
        Spelling::ChangeRequest => {
            land(&world, &engine_repo.checkout, &branch);
            url.clone()
        }
    };
    // The merge commit a `--no-ff` landing made, which no branch of the work
    // carries either: a commit `onevcs` cannot resolve, for either spelling.
    let merge = crate::harness::git(&world, &engine_repo.checkout, &["rev-parse", "HEAD"])
        .trim()
        .to_owned();
    // A node nothing outside its own repository waits on is still told about the
    // repository's default target: `landed`'s only dependent is `broken`, in the
    // same repository, so no wait in this run names a target — and a consumer added
    // later, or in another run, waits on that default unless it says otherwise.
    if let Spelling::ChangeRequest = spelling {
        let command = json!({
            "op": "settle", "id": "landed", "outcome": "done",
            "evidence": "its change request merged", "landing": url,
        });
        world
            .run_with_stdin(
                &["reply", &run],
                &json!({"version": onepipeline::channel::REPLY_ENVELOPE_VERSION,
                        "commands": [command]})
                .to_string(),
            )
            .exited(0)
            .err_has(&format!(
                "node 'landed' was settled at the landing {url}, and that landing has no \
                 release baseline for the release target 'crate'"
            ));
    }

    let settled = settle_broken(&world, &run, &landing, json!({}));
    settled.exited(0).out_has("\"applied\"");
    // The receipt is the receipt, and nothing more: the advice is on stderr.
    assert_eq!(
        settled.stdout.trim().lines().count(),
        1,
        "the receipt grew: {}",
        settled.stdout
    );
    let (said, placeholder) = match spelling {
        Spelling::ChangeRequest => (
            format!(
                "was settled at the landing {landing}, and that landing has no release baseline \
                 for the release target 'crate'"
            ),
            None,
        ),
        Spelling::Commit => (
            format!("was settled at {landing}, which `onevcs` cannot resolve to landed work"),
            Some("<CHANGE-REQUEST-URL>"),
        ),
    };
    settled.err_has(&said);
    let pasted = pasted_command(&settled.stderr);
    let expected = match placeholder {
        None => {
            format!("onevcs release acknowledge '{landing}' --target crate --version <VERSION>")
        }
        Some(placeholder) => {
            format!("onevcs release acknowledge '{placeholder}' --target crate --version <VERSION>")
        }
    };
    assert_eq!(
        pasted, expected,
        "the command does not name what the engine knows"
    );

    // And the hold it warned about is real: the waiting node is not started, and
    // its wait answers `not-answered` rather than anything a probe could lift.
    world.until("the wait to answer about the stated landing", |world| {
        answered(world, &run, "consumer") == Some("not-answered".to_owned())
    });
    assert!(!dispatched(&world, &run, "consumer"));

    // A squash-merge commit is corrected first, the way its line says: the node is
    // settled again at the change request, which is a correction of where the
    // work landed rather than a duplicate. That read is the first to decide the
    // landing from the change request's number in the base, so the linked `onevcs`
    // reconciles it there — captures the baseline at the landing commit, which no
    // tag contains — and the reply has no hold to warn about: nothing on stderr
    // names a baseline, a command, or a reference it could not resolve.
    if placeholder.is_some() {
        // A change request `onevcs` never opened — a mistyped number — is stated
        // first, and then the squash commit again: the run now knows a change
        // request for `broken`, so the commit is asked again there, and where that
        // does not resolve either the command names it rather than the placeholder.
        let mistyped = format!(
            "{}/pull/99",
            url.rsplit_once("/pull/").expect("a pull URL").0
        );
        settle_broken(&world, &run, &mistyped, json!({}))
            .exited(0)
            .err_has(&format!(
                "was settled at {mistyped}, which `onevcs` cannot resolve"
            ));
        let again = settle_broken(&world, &run, &landing, json!({}));
        again
            .exited(0)
            .err_has(&format!(
                "was settled at {landing}, which `onevcs` cannot resolve"
            ))
            .err_lacks("<CHANGE-REQUEST-URL>");
        assert_eq!(
            pasted_command(&again.stderr),
            format!("onevcs release acknowledge '{mistyped}' --target crate --version <VERSION>"),
            "the command does not name the change request the run knows"
        );

        let restated = settle_broken(&world, &run, &url, json!({}));
        restated.exited(0).out_has("\"applied\"");
        for unsaid in [
            "no release baseline",
            "cannot resolve to landed work",
            "onevcs release acknowledge",
        ] {
            assert!(
                !restated.stderr.contains(unsaid),
                "the corrected settle was answered with a hold the landing no longer has \
                 ({unsaid:?}):\n{}",
                restated.stderr
            );
        }
        // And the wait it raised is one a probe answer can lift: the node holds
        // `not-released`, and the release after the baseline starts it, with
        // nobody having recorded anything.
        world.until(
            "the wait to answer against the captured baseline",
            |world| answered(world, &run, "consumer") == Some("not-released".to_owned()),
        );
        assert!(!dispatched(&world, &run, "consumer"));
        // The baseline is the sibling's record and not this crate's inference: it
        // is what `onevcs` itself answers about the change request, asked once the
        // run has been seen holding against it, beside the driver still asking.
        let status = match read {
            BaselineRead::AsItComes => answered_release_status(&world, &url, |_| {}),
            #[cfg(unix)]
            BaselineRead::RefusedFirst => {
                let mut unreadable = UnreadableStreams::of(&world);
                let mut refused = Vec::new();
                let status = answered_release_status(&world, &url, |said| {
                    refused.push(said.to_owned());
                    unreadable.restore();
                });
                unreadable.restore();
                assert_eq!(
                    refused.len(),
                    1,
                    "the read was refused once, while its streams were unreadable: {refused:?}"
                );
                status
            }
        };
        match status {
            onevcs::ReleaseStatus::NotReleased { at_landing, .. } => assert_eq!(
                at_landing,
                onevcs::Baseline::At {
                    version: "0.2.0".to_owned()
                },
                "the baseline captured at the reconciled landing is not what the probe answered"
            ),
            other => panic!("the reconciled landing does not answer against a baseline: {other:?}"),
        }
        releases_at(&answer, "0.3.0");
        world.until(
            "the release past the baseline to start the held node",
            |world| dispatched(world, &run, "consumer"),
        );
        assert_eq!(arrived_version(&world, &run, "consumer"), json!("0.3.0"));
    } else {
        assert_eq!(
            pasted,
            format!("onevcs release acknowledge '{url}' --target crate --version <VERSION>")
        );
        // Settled again at the merge commit, which `onevcs` cannot resolve: the
        // change request the earlier settle stated is kept past it, so the question
        // is asked again there — and it is that landing's missing baseline the line
        // reports, with the command naming the change request that answered.
        assert!(
            release_status_of(&world, &merge).is_none(),
            "`onevcs` resolved the merge commit, so nothing here would fall back"
        );
        let at_merge = settle_broken(&world, &run, &merge, json!({}));
        at_merge
            .exited(0)
            .err_has(&format!(
                "was settled at the landing {merge}, and that landing has no release baseline \
                 for the release target 'crate'"
            ))
            .err_lacks("cannot resolve to landed work");
        let pasted = pasted_command(&at_merge.stderr);
        assert_eq!(
            pasted, expected,
            "the command does not name the change request"
        );

        // A person verifies the version and pastes the command into a shell, filling
        // in only what the line left for them — so the quoting is the shell's to read.
        paste_into_a_shell(&world, &pasted.replace("<VERSION>", "0.2.0"));
        world.until("the acknowledgement to start the held node", |world| {
            dispatched(world, &run, "consumer")
        });
        assert_eq!(arrived_version(&world, &run, "consumer"), json!("0.2.0"));
    }

    world.release("hold.go");
    world.until("the run to settle", |world| {
        world.run_file(&run, "result.json").is_file()
    });
}

fn pasted_command(stderr: &str) -> String {
    stderr
        .lines()
        .map(str::trim)
        .find(|line| line.starts_with("onevcs release acknowledge "))
        .unwrap_or_else(|| panic!("the reply printed no command to paste:\n{stderr}"))
        .to_owned()
}

/// A change request's URL with no release baseline: said, with the command.
#[test]
fn a_change_request_settled_with_no_release_baseline_is_answered_with_the_command_to_record_it() {
    a_landing_with_no_release_baseline_is_answered_at_the_settle(
        "adoption-nobaseline-change",
        Spelling::ChangeRequest,
        BaselineRead::AsItComes,
    );
}

/// A squash-merge commit `onevcs` cannot resolve: said, naming what to record.
#[test]
fn a_squash_merge_commit_no_release_can_be_attributed_through_is_answered_at_the_settle() {
    a_landing_with_no_release_baseline_is_answered_at_the_settle(
        "adoption-nobaseline-squash",
        Spelling::Commit,
        BaselineRead::AsItComes,
    );
}

/// The same squash-merge journey with the baseline's first `onevcs release status` read
/// refused, as one meeting a release watch's append on Windows is: the read is waited
/// past rather than taken for the answer, and the journey ends as it does unrefused.
#[cfg(unix)]
#[test]
fn a_squash_merge_commit_answered_at_the_settle_waits_past_a_refused_baseline_read() {
    a_landing_with_no_release_baseline_is_answered_at_the_settle(
        "adoption-nobaseline-refused",
        Spelling::Commit,
        BaselineRead::RefusedFirst,
    );
}

/// A node settled at the **squash-merge commit** its own change request landed as
/// is answered through that change request, with nothing restated — and the
/// release that follows starts the node waiting on it.
///
/// The ordinary case, and the one the journeys above leave out: no release exists
/// when the work is published, so the landing `onevcs` finds from the change
/// request's number is baselined at *no release*, and the first release of any
/// version carries it. The squash commit sits on the base alone, so `onevcs`
/// answers that it cannot resolve it — and the run already knows the change
/// request that carried it, from the node's own settlement. Before the release
/// asker fell back to it, this was a hold nothing lifted, and the settle printed
/// acknowledgement advice for a landing that needed none.
///
/// The consumer is held behind a person until after the settle, so the first
/// question anything asks about its dependency is asked at the stated commit: no
/// answer the branch gave before the statement can stand in for it.
#[test]
fn a_squash_commit_baselined_before_any_release_is_answered_through_its_change_request() {
    let name = "adoption-squash-fallback";
    let world = watching(name);
    world.write_graphs();
    let (engine_repo, _consumer) = two_repositories(&world);
    the_engine_publishes_by_opening_a_change(&world);
    let (script, answer) = world.probe_in(&engine_repo, ENGINE);
    world.releases(&automated(&script));
    // No answer file at all: nothing has been released, and that is what the
    // landing's baseline is captured against.

    let mut landed = engine();
    landed["id"] = json!("landed");
    let mut consumer = consumer(Some("published"));
    consumer["deps"] = json!(["landed", "approve"]);
    world.script("hold.wait", "hold");
    let run = start(
        &world,
        name,
        vec![landed, human("approve", &[]), consumer, agent("hold", &[])],
    );
    world.until("the published node to settle", |world| {
        settled_status(world, &run, "landed") == Some("done".to_owned())
    });
    let url = change_url_of(&world, &run, "landed");
    let branch = branch_of(&world, &run, "landed");

    // A person squash-merges the change request, and the manager states the
    // commit the merge made — which no branch of the work carries.
    let squash = squash_land(&world, &engine_repo.checkout, &branch);
    assert!(
        release_status_of(&world, &squash).is_none(),
        "`onevcs` resolved the squash commit, so nothing here would fall back"
    );
    let settled = world.run_with_stdin(
        &["reply", &run],
        &json!({"version": onepipeline::channel::REPLY_ENVELOPE_VERSION, "commands": [{
            "op": "settle", "id": "landed", "outcome": "done",
            "evidence": "its change request was squash-merged",
            "landing": squash,
        }]})
        .to_string(),
    );
    settled.exited(0).out_has("\"applied\"");
    for unsaid in [
        "no release baseline",
        "cannot resolve to landed work",
        "onevcs release acknowledge",
        "<CHANGE-REQUEST-URL>",
    ] {
        assert!(
            !settled.stderr.contains(unsaid),
            "a squash commit the run knows the change request of was answered with a hold \
             ({unsaid:?}):\n{}",
            settled.stderr
        );
    }
    // What the fallback answers is the sibling's own record at the change request:
    // a baseline of no release at all.
    match release_status_of(&world, &url) {
        Some(onevcs::ReleaseStatus::NotReleased { at_landing, .. }) => assert_eq!(
            at_landing,
            onevcs::Baseline::NoRelease,
            "the landing was not baselined before any release"
        ),
        other => panic!("the change request does not answer against a baseline: {other:?}"),
    }

    // The consumer becomes ready, and its wait is answered through the change
    // request — `not-released`, which a release lifts — rather than `not-answered`.
    world.run(&["attest", &run, "approve"]).exited(0);
    world.until("the wait to answer through the change request", |world| {
        answered(world, &run, "consumer") == Some("not-released".to_owned())
    });
    assert!(!dispatched(&world, &run, "consumer"));

    // The first release of any version carries the work, and starts the node
    // with nobody having restated or recorded anything.
    releases_at(&answer, "0.1.0");
    world.until("the first release to start the held node", |world| {
        dispatched(world, &run, "consumer")
    });
    assert_eq!(arrived_version(&world, &run, "consumer"), json!("0.1.0"));

    world.release("hold.go");
    world.until("the run to settle", |world| {
        world.run_file(&run, "result.json").is_file()
    });
}
// llmlint: ignore-end[expensive_tests_stay_behind_their_own_edge]

// llmlint: ignore-block[expensive_tests_stay_behind_their_own_edge] the edge this journey needs is the crate under test itself — its own reply, its own release watch, a real `onevcs` store and a real probe subprocess — so a narrower project would declare the same dependency and skip nothing.
/// A settle can state the release that carries its landing, and that is recorded
/// with `onevcs release acknowledge`'s own semantics — so the node waiting on the
/// release starts on it, with nothing else done by hand.
///
/// Its refusals are driven first, each leaving the record exactly as it was: a
/// release with no landing to carry, and one `onevcs` will not record.
#[test]
fn a_release_stated_on_the_settle_is_recorded_and_releases_the_node_waiting_on_it() {
    let (world, run, engine_repo, branch, _answer) =
        a_released_landing_nobody_published("adoption-settle-release");
    land(&world, &engine_repo.checkout, &branch);
    let url = change_url_of(&world, &run, "landed");

    let unlanded = world.run_with_stdin(
        &["reply", &run],
        &json!({"version": onepipeline::channel::REPLY_ENVELOPE_VERSION, "commands": [{
            "op": "settle", "id": "broken", "outcome": "done",
            "evidence": "0.2.0 carries it",
            "release": {"target": "crate", "version": "0.2.0"},
        }]})
        .to_string(),
    );
    unlanded
        .exited(REFUSED)
        .err_has("no landing for it to carry");
    settle_broken(
        &world,
        &run,
        &url,
        json!({"release": {"target": "crate", "version": "the-nightly"}}),
    )
    .exited(REFUSED)
    .err_has("`onevcs` would not record it")
    .err_has("is not a semantic version")
    .err_has("nothing was queued");
    assert_eq!(
        settled_status(&world, &run, "broken"),
        Some("failed".to_owned()),
        "a refused settle moved the record"
    );
    assert!(
        !matches!(
            release_status_of(&world, &url),
            Some(onevcs::ReleaseStatus::Released { .. })
        ),
        "a release refused before anything was recorded was recorded"
    );

    // Refused **after** an acknowledgement was made, twice over. First within one
    // envelope: the first settle's release is recorded, and the second's is one
    // `onevcs` will not record, so the envelope is turned away whole.
    let stating = |id: &str, version: &str| {
        json!({
            "op": "settle", "id": id, "outcome": "done",
            "evidence": "the change carrying this work merged",
            "landing": url, "release": {"target": "crate", "version": version},
        })
    };
    world
        .run_with_stdin(
            &["reply", &run],
            &json!({"version": onepipeline::channel::REPLY_ENVELOPE_VERSION, "commands": [
                stating("broken", "0.2.0"), stating("landed", "the-nightly"),
            ]})
            .to_string(),
        )
        .exited(REFUSED)
        .err_has("node 'landed'")
        .err_has("`onevcs` would not record it");
    // Then by the run's own reconciler, which alone knows `hold` has a dispatch in
    // flight: the reply records the release before the envelope reaches it — here
    // the one the envelope above already recorded, which records nothing twice.
    world
        .run_with_stdin(
            &["reply", &run],
            &json!({"version": onepipeline::channel::REPLY_ENVELOPE_VERSION, "commands": [
                stating("hold", "0.2.0"),
            ]})
            .to_string(),
        )
        .exited(REFUSED)
        .err_has("still has a dispatch in flight");
    // Neither moved the run's record, and what stands in `onevcs` is the release
    // the operator stated — true of that landing whether or not a settle applied —
    // which on its own starts nothing, because the node waiting on it is waiting
    // on a dependency the run still records failed.
    assert_eq!(
        settled_status(&world, &run, "broken"),
        Some("failed".to_owned())
    );
    assert!(!dispatched(&world, &run, "consumer"));
    match release_status_of(&world, &url) {
        Some(onevcs::ReleaseStatus::Released {
            version, source, ..
        }) => assert_eq!(
            (version.as_str(), source),
            ("0.2.0", onevcs::ReleaseSource::Acknowledged)
        ),
        other => panic!("the release recorded before the refusal is not what stands: {other:?}"),
    }

    // The recovery is sending the settle again: the same release records nothing
    // twice, and the settle applies.
    let settled = settle_broken(
        &world,
        &run,
        &url,
        json!({"release": {"target": "crate", "version": "0.2.0"}}),
    );
    settled.exited(0).out_has("\"applied\"");
    settled.err_lacks("release baseline");
    world.until("the stated release to start the held node", |world| {
        dispatched(world, &run, "consumer")
    });
    assert_eq!(arrived_version(&world, &run, "consumer"), json!("0.2.0"));

    world.release("hold.go");
    world.until("the run to settle", |world| {
        world.run_file(&run, "result.json").is_file()
    });
}
// llmlint: ignore-end[expensive_tests_stay_behind_their_own_edge]

// llmlint: ignore-block[expensive_tests_stay_behind_their_own_edge] the edge this journey needs is the crate under test itself — its own release watch, a real `onevcs` publication and a real probe subprocess — so a narrower project would declare the same dependency and skip nothing.
/// A release that has arrived is **never awaited again**, however the probe
/// answers afterwards — and the wait a supervisor is shown is the hold that is
/// running. What a resurrected one cost is recorded in
/// `docs/contract-divergences.md` entry 40.
///
/// Two repositories release here because the node has to go on being **held**
/// after one of its releases arrives: a node nothing is waiting for raises no
/// wait at all, and what this journey is about is what the next wait says.
#[test]
fn a_release_that_arrived_is_not_awaited_again_when_its_probe_stops_answering() {
    let world = watching("adoption-latched").on_journey_clock();
    world.write_graphs();
    let (engine_repo, _consumer) = two_repositories(&world);
    let tool_repo = world.extra_repository("tool");
    let (engine_script, engine_answer) = world.probe_in(&engine_repo, ENGINE);
    let (tool_script, tool_answer) = world.probe_in(&tool_repo, "tool");
    world.releases(&two_that_release(&engine_script, "tool", &tool_script));

    let mut tool = lifecycle("tool", &[]);
    tool["repo"] = json!("tool");
    let mut consumer = consumer(Some("published"));
    consumer["deps"] = json!([ENGINE, "tool"]);
    let run = start(&world, "adoption-latched", vec![engine(), tool, consumer]);

    // Held on both, each answered by a probe that ran against its own landing and
    // said the target has not released past the baseline captured there.
    world.until("both releases to be awaited and answered", |world| {
        let awaited = awaiting(world, &run, "consumer");
        awaited.len() == 2
            && awaited
                .iter()
                .all(|entry| entry["last_answer"] == json!("not-released"))
    });

    // One of them releases, which ends that hold and nothing else: the node is
    // still held by the other, so waits go on being raised about it.
    releases_at(&engine_answer, "0.2.0");
    world.until("the engine's release to end its own wait", |world| {
        let awaited = awaiting(world, &run, "consumer");
        awaited.len() == 1 && awaited[0]["dep"] == json!("tool")
    });
    let raised = waits_of(&world, &run, "consumer").len();
    let surfaced = wait_surfaces_of(&world, &run, "consumer").len();
    let asked_before = world.probe_runs(ENGINE);

    // Then that probe answers **no release**, and then stops answering at all.
    // Both are statements about the probe's own moment and neither is about the
    // release, which has happened: what the run does with either is the same,
    // because the question is not put again.
    std::fs::remove_file(&engine_answer).expect("the probe's answer is taken away");
    until_raised(
        &world,
        &run,
        raised + 1,
        "a wait raised after the answer went",
    );
    stops_answering(&engine_answer);
    // Past whatever question was already in flight when the release arrived, so
    // what the tally below counts is asks made *after* it. Each unchanged wait is raised
    // again on the watch's doubling interval, which the journey's clock is moved through.
    until_raised(
        &world,
        &run,
        raised + 3,
        "the run to go on waiting for the other release",
    );
    assert_eq!(
        world.probe_runs(ENGINE),
        asked_before,
        "the release that arrived was asked about again, so neither answer above \
         reached the run through a question it put"
    );
    let asked = world.probe_runs(ENGINE);
    until_raised(&world, &run, raised + 5, "several more waits to be raised");

    // Every wait raised since names the hold that is running and only it. The
    // satisfied one is not on the list, is not asked about again, and does not
    // come back carrying the seconds the first hold accumulated.
    for wait in waits_of(&world, &run, "consumer").into_iter().skip(raised) {
        let awaited = wait["payload"]["awaiting"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        assert_eq!(
            awaited.len(),
            1,
            "a satisfied hold was resurrected by a probe that stopped answering: {wait}"
        );
        assert_eq!(
            awaited[0]["dep"],
            json!("tool"),
            "the wait names the release that arrived rather than the one still on: {wait}"
        );
    }
    assert_eq!(
        world.probe_runs(ENGINE),
        asked,
        "a release that had arrived was asked about again"
    );
    for surface in wait_surfaces_of(&world, &run, "consumer")
        .into_iter()
        .skip(surfaced)
    {
        let message = surface["payload"]["message"].as_str().unwrap_or_default();
        assert!(
            !message.contains("not-answered"),
            "a supervisor was shown a wait whose last answer was a probe that could not \
             answer, about a release that had arrived:\n{message}"
        );
    }

    // And the node starts on the hold that was really running.
    releases_at(&tool_answer, "0.3.0");
    world.until("the held node to run", |world| {
        dispatched(world, &run, "consumer")
    });
    world.until("the run to settle", |world| {
        world.run_file(&run, "result.json").is_file()
    });
}

/// How long a hold is let run before this journey does anything to it.
///
/// The clock a satisfied hold leaves behind is the whole subject, so it has to be
/// **visibly** bigger than nothing by the time that hold has ended: four seconds
/// is four of this world's probe intervals, and a wait reporting them for a hold
/// that had been satisfied is the defect this journey is about.
const OLD_ENOUGH_TO_SEE: u64 = 4;

/// How long this world's asker goes on asking a question the loop withdrew.
///
/// Long enough that the withdrawn question is asked several times over after this
/// journey takes its probe's answer away, so the answer that carries no version
/// reaches the loop *after* the one that carried one — the ordering the latch
/// exists for, and the one thing about it a journey cannot schedule from outside.
///
/// The window opens at the **withdrawal**, which is an event this journey learns
/// about only at the next wait raised — so it has to cover that latency and two
/// more probe cycles on top, and a value that merely covers them on this host is
/// a bet against the slowest one. Measured on the Windows runner: taking a
/// release up adds a probe subprocess to every poll, which stretched the wait
/// cadence from ~1.5s to ~3.5s, so the journey read the withdrawal 4.3s late and
/// then needed ~7s more for its two cycles — ~11s of work inside an 8s window,
/// which reached `asked + 1` and stalled there until the harness deadline. A
/// minute is several times the whole of that stretch and still well inside the
/// bound the build itself puts on this seam.
const WITHDRAWN_ASK_SECONDS: &str = "60";

/// One awaited entry off the last wait raised about a node.
fn awaited_entry(world: &World, run: &str, node: &str, dep: &str) -> Option<Value> {
    awaiting(world, run, node)
        .into_iter()
        .find(|entry| entry["dep"] == json!(dep))
}

/// How long one awaited entry says its hold has been running.
fn waited_seconds(entry: &Value) -> u64 {
    entry["waited_seconds"]
        .as_u64()
        .unwrap_or_else(|| panic!("a wait says how long it has been: {entry}"))
}

/// The seconds a supervisor is shown for a hold are **that hold's own**, and a
/// hold that has been satisfied is never counted beside it or after it.
///
/// The node is held on two releases. The first arrives, and its probe then stops
/// answering — so the question the loop withdrew when it took up the release
/// answers, on the run after, with no version at all. That ordering is what the
/// latch is for: the wait a supervisor reads next must be the hold that is
/// **running**, timed from the start the run recorded for it. Then the second
/// release arrives too and the node starts; its probe is taken away as well; and
/// a node whose every release has arrived is shown no wait at all, however the
/// probes answer afterwards.
///
/// Measured, before the latch: a hold was satisfied and its node dispatched, and
/// fifty-two minutes later the same run raised a wait about that node reporting
/// 4394 seconds waited with a last answer of `not-answered` — a decision put to a
/// supervisor, one of whose three options is stopping the run, whose premise had
/// expired an hour earlier.
///
/// **Both of a node's holds open in one pass** — the set of releases it awaits is
/// frozen the first time every one of them resolves — so a hold that opens later
/// than its node's others is not a state this engine can reach: the second hold
/// here is the one still running when the first is satisfied, and the second
/// putting of the whole question is the node's own dispatch.
///
/// The ordering is scheduled by [`WITHDRAWN_ASK_SECONDS`], the one seam this needs:
/// the asker takes up the loop's newest question set at the top of every
/// iteration, so a key the loop has answered is out of the set before the probe's
/// interval comes round again, and no sequence of writes to a probe's answer
/// reaches the ordering without it. `probe_runs` is read on both sides of each
/// answer being taken away, so a journey whose seam did not fire fails saying so
/// rather than passing on a question nobody put.
#[test]
fn the_elapsed_wait_a_supervisor_is_shown_counts_from_the_hold_that_is_running() {
    // llmlint: ignore[tests_mirror_real_usage] the seam stands in for no layer of this
    // journey: the binary, the release watch, the probe subprocess and both answers are the
    // real ones, and what it sets is *when* the second real answer is asked for. The thing
    // being reproduced is a race — an answer carrying no version taken up after one that
    // carried it — and the ordinary interface cannot express an ordering, because the asker
    // takes up the loop's newest question set at the top of every iteration. Measured: with
    // no seam, this journey and the one below it both pass with the latch and the dropped
    // clock reverted, so a journey that "reached the condition through realistic probe
    // behaviour" is one that reaches it never.
    let world = watching("adoption-wait-clock").with_env(
        "ONEPIPELINE_RELEASE_WITHDRAWN_ASK_SECONDS",
        WITHDRAWN_ASK_SECONDS,
    );
    world.write_graphs();
    let (engine_repo, _consumer) = two_repositories(&world);
    let tool_repo = world.extra_repository("tool");
    let (engine_script, engine_answer) = world.probe_in(&engine_repo, ENGINE);
    let (tool_script, tool_answer) = world.probe_in(&tool_repo, "tool");
    world.releases(&two_that_release(&engine_script, "tool", &tool_script));

    let mut tool = lifecycle("tool", &[]);
    tool["repo"] = json!("tool");
    let mut consumer = consumer(Some("published"));
    consumer["deps"] = json!([ENGINE, "tool"]);
    // The held node's own dispatch is held open, so it is still **running** —
    // and so still watched — when its probes are taken away below, which is the
    // state the node in the incident was in.
    world.script("consumer.turn-open", "");
    world.script("consumer.wait", "hold");
    let run = start(
        &world,
        "adoption-wait-clock",
        vec![engine(), tool, consumer],
    );

    // Both holds are put, and are let run until the clock they share is big
    // enough that showing it for a hold that had ended would be unmistakable.
    world.until("both holds to have run long enough to see", |world| {
        read_waits(world, &run);
        let awaited = awaiting(world, &run, "consumer");
        awaited.len() == 2
            && awaited
                .iter()
                .all(|entry| waited_seconds(entry) >= OLD_ENOUGH_TO_SEE)
    });
    let running_since = awaited_entry(&world, &run, "consumer", "tool")
        .expect("the tool hold is awaited")["since"]
        .clone();
    let ended_clock = waited_seconds(
        &awaited_entry(&world, &run, "consumer", ENGINE).expect("the engine hold is awaited"),
    );

    // The first hold is satisfied, which ends that hold and nothing else.
    releases_at(&engine_answer, "0.2.0");
    world.until("the satisfied hold to leave the awaited set", |world| {
        let awaited = awaiting(world, &run, "consumer");
        awaited.len() == 1 && awaited[0]["dep"] == json!("tool")
    });

    // Its probe then stops answering, and the question the loop withdrew when it
    // took the release up is still being asked — so an answer carrying no version
    // reaches the loop *after* the one that carried one, for that same key.
    let asked = world.probe_runs(ENGINE);
    stops_answering(&engine_answer);
    world.until("the withdrawn question to be asked again", |world| {
        world.probe_runs(ENGINE) > asked
    });
    world.until("its answer to have been taken up", |world| {
        world.probe_runs(ENGINE) > asked + 1
    });

    // Every wait raised since names the hold that is **running** and only it, and
    // the seconds beside it are counted from the start the run recorded for that
    // hold rather than from a hold that has ended.
    let raised = waits_of(&world, &run, "consumer").len();
    world.until("several waits after the release arrived", |world| {
        read_waits(world, &run);
        waits_of(world, &run, "consumer").len() >= raised + 3
    });
    for wait in waits_of(&world, &run, "consumer").into_iter().skip(raised) {
        let awaited = wait["payload"]["awaiting"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        assert_eq!(
            awaited.len(),
            1,
            "a hold that had been satisfied was counted beside the one that is running: {wait}"
        );
        assert_eq!(
            awaited[0]["dep"],
            json!("tool"),
            "the wait names a release that had arrived rather than the hold that is on: {wait}"
        );
        assert_eq!(
            awaited[0]["since"], running_since,
            "the hold that is running was timed from another hold's start: {wait}"
        );
        assert_eq!(
            awaited[0]["last_answer"],
            json!("not-released"),
            "the hold that is running took a probe's silence about another release: {wait}"
        );
        assert!(
            waited_seconds(&awaited[0]) >= ended_clock,
            "the running hold's clock was restarted rather than gone on with: {wait}"
        );
    }

    // And the surface a supervisor actually reads says the same: one wait, with
    // the seconds of the hold that is running beside it and no second figure from
    // the hold that ended.
    let message = wait_surface(&world, &run, "consumer");
    assert_eq!(
        message.matches("waited ").count(),
        1,
        "a supervisor was shown more elapsed waits than the node has holds:\n{message}"
    );
    assert!(
        message.contains("tool") && !message.contains("not-answered"),
        "the wait a supervisor reads is not the hold that is running:\n{message}"
    );

    // The second hold arrives too, so the node starts — and then its probe is
    // taken away as well, with that question freshly withdrawn.
    releases_at(&tool_answer, "0.3.0");
    world.until("the held node to run", |world| {
        dispatched(world, &run, "consumer")
    });
    let dispatched_at = waits_of(&world, &run, "consumer").len();
    let surfaced_at = wait_surfaces_of(&world, &run, "consumer").len();
    let asked_tool = world.probe_runs("tool");
    stops_answering(&tool_answer);
    world.until("the second withdrawn question to be asked again", |world| {
        world.probe_runs("tool") > asked_tool + 1
    });

    // A node whose every release has arrived is shown **no** wait at all,
    // however its probes answer afterwards. This is the incident itself: a wait
    // raised here would be about a node that is fifty minutes into its dispatch,
    // and would carry every second since the first hold opened.
    if let Some(wait) = waits_of(&world, &run, "consumer")
        .into_iter()
        .nth(dispatched_at)
    {
        panic!(
            "a running node whose releases had all arrived was waited on again, carrying \
             the clock of a hold that had ended: {wait}"
        );
    }
    assert_eq!(
        wait_surfaces_of(&world, &run, "consumer").len(),
        surfaced_at,
        "a supervisor was asked about a hold that had ended, for a node that was running"
    );

    world.release("consumer.go");
    world.until("the run to settle", |world| {
        world.run_file(&run, "result.json").is_file()
    });
}

// llmlint: ignore-end[expensive_tests_stay_behind_their_own_edge]

// llmlint: ignore-block[expensive_tests_stay_behind_their_own_edge] the edge this journey needs is the crate under test itself — its own release watch, a real `onevcs` publication and a real probe subprocess — so a narrower project would declare the same dependency and skip nothing.
/// The same, across runs: a **cross-DAG** dependency whose upstream node was
/// settled from evidence is correlated through the landing that settle named.
///
/// The reference is another run's ledger, so the landing is on another run's
/// journal — and a consumer of it is held by exactly the same rule, with exactly
/// the same absence of a timeout. The upstream settles first and its change is
/// merged after the downstream run is already waiting, which is the ordering an
/// operator's correction always has.
#[test]
fn a_cross_dag_dependency_settled_from_evidence_is_correlated_through_its_landing() {
    let world = watching("adoption-settled-crossdag");
    world.write_graphs();
    let (engine_repo, _consumer) = two_repositories(&world);
    the_engine_publishes_by_opening_a_change(&world);
    let (script, answer) = world.probe_in(&engine_repo, ENGINE);
    world.releases(&automated(&script));

    // The upstream run: work that opens a change request, and a node whose own
    // record goes wrong.
    let mut landed = engine();
    landed["id"] = json!("landed");
    // No edge from `broken` to `landed`, for the reason the single-run journey
    // gives: `broken` keeps a branch of its own.
    let mut broken = engine();
    broken["id"] = json!("broken");
    world.script("broken.fail", "1");
    // A node held open, so the upstream run is still being driven when the
    // settle reaches it — the ordinary path, where the loop applies a queued
    // command rather than the `reply` applying it itself.
    world.script("hold.wait", "hold");
    let upstream = start(
        &world,
        "adoption-settled-upstream",
        vec![landed, broken, agent("hold", &[])],
    );
    world.until("the upstream nodes to settle", |world| {
        settled_status(world, &upstream, "broken") == Some("failed".to_owned())
            && settled_status(world, &upstream, "landed") == Some("done".to_owned())
    });
    let branch = branch_of(&world, &upstream, "landed");
    bring_the_branch_here(&world, &engine_repo.checkout, &branch);
    let landing = tip_of(&world, &engine_repo.checkout, &branch);
    world
        .run_with_stdin(
            &["reply", &upstream],
            &json!({"version": 2, "commands": [{
                "op": "settle", "id": "broken", "outcome": "done",
                "evidence": "the change carrying this work is open; the dispatch died \
                             before it merged",
                "landing": landing,
            }]})
            .to_string(),
        )
        // Applied by the loop, or queued for it: which of the two a `reply`
        // reports is the driver's timing rather than this journey's subject, and
        // the settlement below is what says it landed either way.
        .out_has("\"reply\":0");
    world.until("the upstream settlement to be recorded", |world| {
        settled_status(world, &upstream, "broken") == Some("done".to_owned())
    });
    world.release("hold.go");
    world.until("the upstream run to settle", |world| {
        world.run_file(&upstream, "result.json").is_file()
    });

    // The downstream run, which may not start until a release carrying that
    // work is out.
    let mut consumer = consumer(Some("published"));
    consumer["deps"] = json!([format!("run:{upstream}#broken")]);
    let run = start(&world, "adoption-settled-crossdag", vec![consumer]);
    world.until("the wait to answer about the landing", |world| {
        answered(world, &run, "consumer") == Some("not-landed".to_owned())
    });
    assert!(!dispatched(&world, &run, "consumer"));

    land(&world, &engine_repo.checkout, &branch);
    world.until("the merged landing to be probed", |world| {
        answered(world, &run, "consumer") == Some("not-released".to_owned())
    });
    releases_at(&answer, "0.2.0");
    world.until("the held node to run", |world| {
        dispatched(world, &run, "consumer")
    });
    world.until("the run to settle", |world| {
        world.run_file(&run, "result.json").is_file()
    });
}

/// The same fallback across runs: an upstream node settled at the squash commit
/// its own change request landed as is answered, for a consumer in another run,
/// through the change request the **upstream** run knows it by.
///
/// The downstream run starts after the settle, so the first question it puts is at
/// the stated commit — which `onevcs` cannot resolve — and no earlier answer about
/// the branch can stand in for the one the fallback gives.
#[test]
fn a_cross_dag_squash_commit_is_answered_through_the_upstream_change_request() {
    let world = watching("adoption-squash-crossdag");
    world.write_graphs();
    let (engine_repo, _consumer) = two_repositories(&world);
    the_engine_publishes_by_opening_a_change(&world);
    let (script, answer) = world.probe_in(&engine_repo, ENGINE);
    world.releases(&automated(&script));

    let mut landed = engine();
    landed["id"] = json!("landed");
    world.script("hold.wait", "hold");
    let upstream = start(
        &world,
        "adoption-squash-upstream",
        vec![landed, agent("hold", &[])],
    );
    world.until("the upstream node to settle", |world| {
        settled_status(world, &upstream, "landed") == Some("done".to_owned())
    });
    let branch = branch_of(&world, &upstream, "landed");
    let squash = squash_land(&world, &engine_repo.checkout, &branch);
    assert!(
        release_status_of(&world, &squash).is_none(),
        "`onevcs` resolved the squash commit, so nothing here would fall back"
    );
    let settled = world.run_with_stdin(
        &["reply", &upstream],
        &json!({"version": onepipeline::channel::REPLY_ENVELOPE_VERSION, "commands": [{
            "op": "settle", "id": "landed", "outcome": "done",
            "evidence": "its change request was squash-merged",
            "landing": squash,
        }]})
        .to_string(),
    );
    settled.exited(0).out_has("\"reply\":0");
    settled.err_lacks("onevcs release acknowledge");
    world.release("hold.go");
    world.until("the upstream run to settle", |world| {
        world.run_file(&upstream, "result.json").is_file()
    });

    let mut consumer = consumer(Some("published"));
    consumer["deps"] = json!([format!("run:{upstream}#landed")]);
    let run = start(&world, "adoption-squash-crossdag", vec![consumer]);
    world.until("the wait to answer through the change request", |world| {
        answered(world, &run, "consumer") == Some("not-released".to_owned())
    });
    assert!(!dispatched(&world, &run, "consumer"));
    releases_at(&answer, "0.1.0");
    world.until("the first release to start the held node", |world| {
        dispatched(world, &run, "consumer")
    });
    assert_eq!(arrived_version(&world, &run, "consumer"), json!("0.1.0"));
    world.until("the run to settle", |world| {
        world.run_file(&run, "result.json").is_file()
    });
}
// llmlint: ignore-end[expensive_tests_stay_behind_their_own_edge]

/// The interval an unchanged wait stops doubling at, as the ruling in
/// divergence entry 99 fixes it. Stated here because the crate keeps it in a
/// private module; `release::tests::the_ceiling_is_stated_where_it_is_ruled_and_proven`
/// holds this value to the crate's own constant.
const CEILING_SECONDS: u64 = 14_400;

/// How many release waits the channel has queued about the consumer, once its
/// projection has caught up with its log.
fn consumer_wait_count(world: &World, run: &str) -> usize {
    let mut counted = 0;
    world.until("the channel's queue to be read back", |world| {
        consumer_waits(world, run).is_some_and(|waits| {
            counted = waits.len();
            true
        })
    });
    counted
}

/// The queue times, in epoch milliseconds, and the texts of every release wait
/// the channel has queued about the consumer, in the order it queued them.
///
/// `None` while the channel's projection is behind its log, which is a read to
/// take again rather than a queue holding nothing.
fn consumer_waits(world: &World, run: &str) -> Option<Vec<(u64, String)>> {
    let queued = world.queued_surfaces(run);
    if queued.is_empty() {
        return None;
    }
    Some(
        queued
            .into_iter()
            .filter(|surface| {
                surface["kind"] == "release-wait" && surface["workstream"] == "consumer"
            })
            .map(|surface| {
                (
                    surface["queued_at"].as_u64().expect("a surface is stamped"),
                    surface["message"].as_str().unwrap_or_default().to_owned(),
                )
            })
            .collect(),
    )
}

/// The consumer's release waits, read once the queue's projection has caught up
/// with its log.
///
/// [`consumer_waits`] answers `None` in the moment between the driver appending
/// to the log and accounting for it, so a read taken after a wait that saw the
/// queue readable can still land in that moment; this one waits it out.
fn settled_consumer_waits(world: &World, run: &str) -> Vec<(u64, String)> {
    let mut waits = None;
    world.until("the queue to be read back", |world| {
        waits = consumer_waits(world, run);
        waits.is_some()
    });
    waits.unwrap_or_default()
}

// llmlint: ignore-block[expensive_tests_stay_behind_their_own_edge] the edge this journey needs is the crate under test itself — its own release watch, a real `onevcs` publication and real probe subprocesses — so a narrower project would declare the same dependency and skip nothing.
/// An unchanged release wait is queued again only once the one before it has
/// been read, at an interval that doubles from the configured base and stops
/// doubling at the fixed four-hour ceiling — however its waited duration moves,
/// and measured on the run's own record of when each was queued — and a wait
/// whose content changes is queued at once, read or not: a dependency's style
/// appearing as it resolves, a dependency's last answer changing, and the set
/// of dependencies the node is held on shrinking. Divergence entry 99.
#[test]
fn an_unchanged_release_wait_is_queued_again_only_once_read_and_a_changed_one_at_once() {
    let world = watching("adoption-cadence").on_journey_clock();
    let clock = world.clock();
    world.write_graphs();
    let (engine_repo, _consumer) = two_repositories(&world);
    let tool_repo = world.extra_repository("tool");
    let (script, answer) = world.probe_in(&engine_repo, ENGINE);
    let (tool_script, tool_answer) = world.probe_in(&tool_repo, "tool");
    let readable = two_that_release(&script, "tool", &tool_script);
    world.releases(&readable);
    releases_at(&answer, "0.1.0");
    releases_at(&tool_answer, "1.0.0");

    // Both dependencies land under a readable document; the consumer is kept
    // from readiness by a person until the document is broken, so it is held
    // first on dependencies this host cannot describe — a hold whose content
    // stays put while its clock runs.
    let mut packager = lifecycle("packager", &[]);
    packager["repo"] = json!("tool");
    let mut consumer = consumer(Some("published"));
    consumer["deps"] = json!([ENGINE, "packager", "approve"]);
    let run = start_attached(
        &world,
        "adoption-cadence",
        vec![engine(), packager, human("approve", &[]), consumer],
    );
    // The driver the paused launch handed its run to is ended, as a host going down
    // would end it: the run waits on its decision with nothing driving it, for an adoption.
    world.paused_and_ended(&run);
    world.releases("version: 1\nrepositories: [\n");
    world.run(&["attest", &run, "approve"]).exited(0);
    world.run(&["adopt", &run, "--detach"]).exited(0);
    world.until("the unresolved hold's first wait", |world| {
        consumer_waits(world, &run).is_some_and(|waits| waits.len() == 1)
    });

    // Unread, an unchanged wait is not queued again, however long it waits: four seconds,
    // passed on the journey's clock.
    clock.pass_through(std::time::Duration::from_secs(4));
    assert_eq!(
        settled_consumer_waits(&world, &run).len(),
        1,
        "an unchanged wait was queued again while the one before it was unread"
    );

    // Read, it is queued again: at once, since four seconds is past the base,
    // then after two, and after four — each interval passed on the journey's clock, moved to
    // the moment the watch scheduled the wait to be raised again.
    let mut waits = Vec::new();
    world.until(
        "three unchanged waits queued again as each is read",
        |world| {
            read_waits(world, &run);
            waits = consumer_waits(world, &run).unwrap_or_default();
            if waits.len() >= 4 {
                return true;
            }
            if let Some(again) = clock.standing(&["wait:resurface"]) {
                clock.advance_to(again.due_ms());
            }
            false
        },
    );
    let gap = |at: usize| waits[at].0.saturating_sub(waits[at - 1].0);
    assert!(gap(1) >= 4_000, "{waits:?}");
    assert!(
        gap(2) >= 2_000,
        "the interval did not double from the base: {waits:?}"
    );
    assert!(
        gap(3) >= 4_000,
        "the interval did not double again: {waits:?}"
    );
    // What moved between them is the clock the text states, and that did not
    // reset the cadence.
    assert_ne!(waits[2].1, waits[3].1, "{waits:?}");
    assert!(waits[3].1.contains("not yet resolved"), "{}", waits[3].1);

    // The rest of the climb is hours long, so it is taken on the journey's clock: each read
    // wait is queued again when the interval the watch scheduled after it falls due, and the
    // clock is moved to that moment rather than waiting it out. The interval is read off what
    // the watch scheduled, and the stamps the run records each wait at are no closer together
    // than it — so at 8192 seconds and at the ceiling, where doubling would have asked 16384,
    // what was measured is the interval itself.
    let mut every: u64 = 8;
    let mut measured = Vec::new();
    for _ in 0..13 {
        let before = consumer_wait_count(&world, &run);
        let previous = settled_consumer_waits(&world, &run)[before - 1].0;
        // The interval the watch scheduled once it had raised that wait: scheduled no sooner
        // than the wait was stamped, which is what tells it from the one before.
        let mut scheduled = None;
        world.until("the watch to schedule the next raise", |_| {
            scheduled = clock
                .waits_for("wait:resurface")
                .into_iter()
                .rfind(|wait| wait.at_ms >= previous);
            scheduled.is_some()
        });
        let scheduled = scheduled.expect("a scheduled raise");
        assert_eq!(
            scheduled.ms,
            every * 1_000,
            "an unchanged wait was scheduled to be raised again other than {every} seconds on"
        );
        read_waits(&world, &run);
        let mut next = 0;
        world.until(
            &format!("the wait after a {every}-second interval"),
            |world| {
                let found =
                    consumer_waits(world, &run).is_some_and(|waits| match waits.get(before) {
                        Some(&(stamp, _)) => {
                            next = stamp;
                            true
                        }
                        None => false,
                    });
                if !found {
                    clock.advance_to(scheduled.due_ms());
                }
                found
            },
        );
        assert!(
            next.saturating_sub(previous) >= every * 1_000,
            "a wait was queued again {}ms after the one before it, inside its {every}-second interval",
            next.saturating_sub(previous)
        );
        measured.push(every);
        every = (every * 2).min(CEILING_SECONDS);
    }
    assert_eq!(
        measured[measured.len() - 3..],
        [8_192, CEILING_SECONDS, CEILING_SECONDS],
        "the climb did not reach the ceiling where the ruling puts it: {measured:?}"
    );

    // Left unread from here — the last read may or may not have reached the
    // newest wait, so the queue itself is asked — and every wait queued below is
    // one a change queued, since an unchanged one is not queued while one sits.
    world.until("an unchanged wait to sit unread", |world| {
        let queue = world.run(&["channel", "queue", &run]);
        queue.exited(0);
        queue.json()["waiting"].as_array().is_some_and(|waiting| {
            waiting
                .iter()
                .any(|surface| surface["kind"] == "release-wait")
        })
    });
    let unchanged = settled_consumer_waits(&world, &run).len();
    let queued = |world: &World, said: &str| {
        consumer_waits(world, &run).is_some_and(|waits| {
            waits
                .iter()
                .skip(unchanged)
                .any(|(_, text)| text.contains(said))
        })
    };

    // The document is repaired: both dependencies resolve, each now with the
    // release style it has.
    world.releases(&readable);
    world.until("a wait naming the resolved dependencies' style", |world| {
        queued(world, "automated release")
    });
    world.until("the probes' answers to reach a wait", |world| {
        queued(world, "last answer: not-released")
    });

    // A dependency's last answer changes.
    releases_at(&answer, "whatever-the-nightly-was");
    world.until("a wait carrying the changed answer", |world| {
        queued(world, "last answer: not-answered")
    });

    // And the set of dependencies the node is held on shrinks, as one of them
    // releases.
    releases_at(&answer, "0.2.0");
    world.until("a wait naming only the dependency still awaited", |world| {
        queued(world, "waiting on 1 release(s)")
    });
    assert!(!dispatched(&world, &run, "consumer"));
    world.run(&["stop", &run]).exited(0);
}
// llmlint: ignore-end[expensive_tests_stay_behind_their_own_edge]

/// The engine repository releasing **two** automated targets, `crate` and
/// `bindings`, each answered by a probe of its own, with `bindings` its default:
/// so a journey can tell a release of the target a node awaits from a release of
/// another target of the same producer.
///
/// The global rung — which every release-targets document states — says `fast`,
/// and no repository rung says anything, so a node stating no `adoption` resolves
/// `fast`.
fn two_targets(crate_script: &str, bindings_script: &str) -> String {
    format!(
        "version: 1\n\
         repositories:\n\
         \x20 - match: {{host: github.com, owner: owner, name: engine}}\n\
         \x20   default_target: bindings\n\
         \x20   targets:\n\
         \x20   - name: crate\n\
         \x20     style: automated\n\
         \x20     probe: {{script: {crate_script}, timeout_seconds: 30}}\n\
         \x20   - name: bindings\n\
         \x20     style: automated\n\
         \x20     probe: {{script: {bindings_script}, timeout_seconds: 30}}\n\
         default:\n\x20 adoption: fast\n"
    )
}

/// A host whose consumer repository commits straight to its base (`local-direct`)
/// and carries a `pre-push` hook recording every run of it, beside an engine
/// repository declaring [`two_targets`].
struct HeldHost {
    world: World,
    consumer: Repository,
    /// Where the `crate` probe's answer is written.
    crate_answer: PathBuf,
    /// Where the `bindings` probe's answer is written.
    bindings_answer: PathBuf,
    /// One line per run of the consumer's `pre-push` hook.
    pushes: PathBuf,
}

impl HeldHost {
    fn new(name: &str) -> Self {
        Self::on(watching(name))
    }

    /// The same host on a world that records every run-end hook firing, for a
    /// launch naming [`hook`] as both of its hooks.
    fn recording_hooks(name: &str) -> Self {
        let world = watching(name);
        std::fs::create_dir_all(records(&world)).expect("a record directory");
        let record = records(&world).to_string_lossy().into_owned();
        Self::on(world.with_env(RECORD_ENV, &record))
    }

    fn on(world: World) -> Self {
        world.write_graphs();
        let pushes = world.root.join("consumer-pre-push.runs");
        let consumer = world.repository(
            "local-direct",
            &[
                "sh",
                "-c",
                &format!("echo run >> '{}'", pushes.to_string_lossy()),
            ],
        );
        let engine = world.extra_repository(ENGINE);
        let (crate_script, crate_answer) = world.probe_for_target(&engine, "crate");
        let (bindings_script, bindings_answer) = world.probe_for_target(&engine, "bindings");
        world.releases(&two_targets(&crate_script, &bindings_script));
        Self {
            world,
            consumer,
            crate_answer,
            bindings_answer,
            pushes,
        }
    }

    /// The same host, except that `local-direct` is the consumer repository's **own
    /// declaration** rather than the host's: the rules file holds the engine at
    /// `local-direct` by name and leaves every other repository at a `change-open`
    /// default, and the consumer commits an `onevcs.toml` declaring `local-direct` on
    /// its base, which is where `onevcs` reads it from.
    fn declaring(name: &str) -> Self {
        Self::declaring_as(
            name,
            "schema_version = 2\n\n[policy]\npublication = \"local-direct\"\n\
             approvals = \"none\"\n",
        )
    }

    /// The same, with `declaration` committed as the consumer's `onevcs.toml`.
    fn declaring_as(name: &str, declaration: &str) -> Self {
        let host = Self::new(name);
        std::fs::write(
            host.world.onevcs_home().join("rules.yml"),
            "version: 4\n\
             rules:\n\
             \x20 - match: {host: github.com, owner: owner, name: engine}\n\
             \x20   publication: local-direct\n\
             \x20   visibility: private\n\
             \x20 - match: {owner: owner}\n\
             \x20   visibility: private\n\
             default:\n\
             \x20 publication: change-open\n\
             \x20 approvals: none\n",
        )
        .expect("the rules file is written");
        let checkout = &host.consumer.checkout;
        std::fs::write(checkout.join("onevcs.toml"), declaration)
            .expect("the declaration is written");
        crate::harness::git(&host.world, checkout, &["add", "onevcs.toml"]);
        crate::harness::git(
            &host.world,
            checkout,
            &[
                "commit",
                "-q",
                "-m",
                "chore: declare the publication policy",
            ],
        );
        crate::harness::git(&host.world, checkout, &["push", "-q", "origin", "main"]);
        host
    }

    /// How many times the consumer's `pre-push` hook has run.
    fn pushes(&self) -> usize {
        std::fs::read_to_string(&self.pushes)
            .map(|runs| runs.lines().filter(|line| line.trim() == "run").count())
            .unwrap_or(0)
    }

    /// Where a ref of the consumer's origin stands, or `None` where it has none.
    fn on_origin(&self, reference: &str) -> Option<String> {
        crate::harness::git(
            &self.world,
            &self.consumer.origin,
            &["ls-remote", ".", reference],
        )
        .split_whitespace()
        .next()
        .map(str::to_owned)
    }

    /// The consumer's base, as its origin and its publication checkout hold it.
    fn bases(&self) -> (Option<String>, String) {
        (
            self.on_origin("refs/heads/main"),
            crate::harness::git(&self.world, &self.consumer.checkout, &["rev-parse", "main"])
                .trim()
                .to_owned(),
        )
    }

    /// Run git in the consumer's origin.
    fn origin_git(&self, args: &[&str]) -> String {
        crate::harness::git(&self.world, &self.consumer.origin, args)
    }

    /// The branches `unpublished` counts as owed by the session that launched
    /// this world's runs.
    fn unpublished(&self) -> Vec<String> {
        let listed = self.world.run(&[
            "unpublished",
            "--format",
            "json",
            "--session",
            &self.world.session,
        ]);
        let document: Value = serde_json::from_str(listed.stdout.trim()).unwrap_or_else(|error| {
            panic!(
                "`unpublished` wrote no document ({error}):\n{}\n{}",
                listed.stdout, listed.stderr
            )
        });
        document["rows"]
            .as_array()
            .unwrap_or_else(|| panic!("`unpublished` listed no rows: {document}"))
            .iter()
            .filter_map(|row| row["branch"].as_str().map(str::to_owned))
            .collect()
    }
}

/// The pin file a consumer's worker writes: one line naming what it builds
/// against, which is the whole of what moves when the release arrives.
fn pin(on: &str) -> String {
    format!("engine = {on}")
}

/// The consumer under [`HeldHost`]: a lifecycle node in the `local-direct`
/// repository, stating no `merge_policy` and no `adoption`, so it resolves `fast`
/// and publishes without a change request.
fn held_consumer(consumes: Option<&str>) -> Value {
    let mut node = consumer(None);
    if let Some(target) = consumes {
        node["consumes"] = json!({ENGINE: target});
    }
    node
}

/// One node's entry in `status <RUN> --json`'s `nodes`.
fn reading_node(world: &World, run: &str, node: &str) -> Value {
    let reading = world.run(&["status", run, "--json"]).json();
    reading["nodes"]
        .as_array()
        .unwrap_or_else(|| panic!("the reading lists no nodes: {reading}"))
        .iter()
        .find(|entry| entry["id"] == node)
        .cloned()
        .unwrap_or_else(|| panic!("the reading does not list {node}: {reading}"))
}

/// Start a [`HeldHost`] run whose consumer's first dispatch holds until the
/// producer has landed, then commits a pin file naming the producer's branch,
/// and answer the run and the producer's branch once the consumer is held.
fn start_held(host: &HeldHost, name: &str, consumes: Option<&str>) -> (String, String) {
    let follower = crate::harness::agent("follower", &["consumer"]);
    start_held_beside(host, name, consumes, vec![follower], &[])
}

/// The same, with `after` in place of the consumer's one dependent and `extra`
/// appended to the launch.
fn start_held_beside(
    host: &HeldHost,
    name: &str,
    consumes: Option<&str>,
    after: Vec<Value>,
    extra: &[&str],
) -> (String, String) {
    start_held_then(host, name, consumes, after, extra, |_| {})
}

/// The same, running `meanwhile` while the consumer's first dispatch is held, after
/// it was dispatched and before its work is let through.
fn start_held_then(
    host: &HeldHost,
    name: &str,
    consumes: Option<&str>,
    after: Vec<Value>,
    extra: &[&str],
    meanwhile: impl FnOnce(&HeldHost),
) -> (String, String) {
    let world = &host.world;
    // The consumer's first dispatch waits to be told what to pin against, because
    // the reference it pins to is the producer's branch, which exists only once
    // that node has run. `consumer.go` released lets every later dispatch through.
    world.script("consumer.wait", "");
    world.script("consumer.work-file", "pin");
    let mut nodes = vec![engine(), held_consumer(consumes)];
    nodes.extend(after);
    let run = start_with(world, name, nodes, extra);
    world.until("the consumer to be dispatched", |world| {
        dispatched(world, &run, "consumer")
    });
    // (1) Dispatched once the producer landed, with no release answered by
    // either probe.
    let engine_settled = settlement_of(world, &run, ENGINE);
    assert_eq!(
        engine_settled["payload"]["status"], "done",
        "{engine_settled}"
    );
    assert_eq!(
        engine_settled["payload"]["landing"], "landed",
        "{engine_settled}"
    );
    assert!(
        !host.crate_answer.exists() && !host.bindings_answer.exists(),
        "a probe answered a release before the consumer started"
    );
    assert!(world.events_of(&run, "release-arrived").is_empty());
    let reference = branch_of(world, &run, ENGINE);
    world.script(
        "consumer.work",
        &pin(&format!("{{ branch = \"{reference}\" }}")),
    );
    meanwhile(host);
    world.release("consumer.go");
    world.until("the consumer to settle", |world| {
        settled_status(world, &run, "consumer").is_some()
    });
    (run, reference)
}

/// A `fast` node whose publication opens **no change request**, finishing while the
/// release it adopted early is still out, is held unlanded on its origin as
/// `complete-but-held` — and lands once that release exists, in one local-direct
/// landing whose pin names the released version.
///
/// The repository commits straight to its base, so there is no change request for
/// a draft to be a state of. What holds the temporary pin back instead is that the
/// branch is never squashed onto the base while it carries one: it waits on the
/// origin, its dependents wait with it, and the release arriving puts a worker back
/// on it to move the pin before the one landing it ever gets.
#[test]
fn a_fast_local_direct_node_is_held_unlanded_until_its_release_and_then_lands_once() {
    let host = HeldHost::new("adoption-held-landing");
    let world = &host.world;
    let (base_before, checkout_before) = host.bases();
    let commits_before = host.consumer.base_commits(world).len();

    let (run, reference) = start_held(&host, "adoption-held-landing", Some("crate"));

    // (2) Held, under its own status and word, and only after its judge accepted
    // the work: the dispatch that ran is the one that succeeded.
    let settled = settlement_of(world, &run, "consumer");
    assert_eq!(
        settled["payload"]["status"], "complete-but-held",
        "{settled}"
    );
    assert_eq!(
        settled["payload"]["outcome"], "held-for-release",
        "{settled}"
    );
    let branch = branch_of(world, &run, "consumer");
    let head = settled["payload"]["head"]
        .as_str()
        .unwrap_or_else(|| panic!("the held settlement names no commit: {settled}"))
        .to_owned();
    let detail = format!(
        "complete, and held unlanded: awaiting the crate release of github.com/owner/engine, \
         kept on {branch} at {head} (pushed); it lands when that release arrives"
    );
    assert_eq!(settled["payload"]["detail"], json!(detail), "{settled}");
    let awaited = json!([{"producer": "github.com/owner/engine", "target": "crate"}]);
    assert_eq!(settled["payload"]["awaiting"], awaited, "{settled}");
    assert_eq!(settled["payload"]["remote"], "pushed", "{settled}");
    assert_eq!(tasks_of(world, "consumer").len(), 1);
    // The commit is on the consumer's origin under that branch, and it carries the
    // pin to the producer's branch.
    assert_eq!(
        host.on_origin(&format!("refs/heads/{branch}")).as_deref(),
        Some(head.as_str()),
        "the held branch is not on the consumer's origin at its commit"
    );
    assert_eq!(
        host.origin_git(&["show", &format!("{head}:pin.md")]).trim(),
        pin(&format!("{{ branch = \"{reference}\" }}"))
    );
    // Nothing landed, nothing ran the merge path, and no change request opened.
    assert_eq!(host.bases(), (base_before.clone(), checkout_before.clone()));
    assert_eq!(host.pushes(), 0, "the merge path ran at the hold");
    assert!(
        world.changes_opened().is_empty(),
        "{:?}",
        world.changes_opened()
    );
    assert!(
        !gh_calls(world)
            .iter()
            .any(|call| call.first().map(String::as_str) == Some("pr")
                && call.get(1).map(String::as_str) == Some("create")),
        "a change request was opened: {:?}",
        gh_calls(world)
    );
    assert!(
        !dispatched(world, &run, "follower"),
        "a dependent started on held work"
    );
    // Every reader says the same: `status --json` reports it held with that detail
    // and what it awaits as data, the run is neither settled nor dead, and
    // `unpublished` counts the branch as owed.
    let entry = reading_node(world, &run, "consumer");
    assert_eq!(entry["status"], "complete-but-held", "{entry}");
    assert_eq!(entry["outcome"], "held-for-release", "{entry}");
    assert_eq!(entry["detail"], json!(detail), "{entry}");
    assert_eq!(entry["awaiting"], awaited, "{entry}");
    let reading = world.run(&["status", &run, "--json"]).json();
    assert_eq!(reading["ending"], Value::Null, "{reading}");
    assert_ne!(reading["word"], "SETTLED", "{reading}");
    assert_ne!(reading["word"], "DRIVER DEAD", "{reading}");
    // Every node is listed, in plan order: the producer done on its landing, and the
    // dependent pending with nothing recorded for it.
    let listed: Vec<&str> = reading["nodes"]
        .as_array()
        .expect("the reading lists its nodes")
        .iter()
        .filter_map(|entry| entry["id"].as_str())
        .collect();
    assert_eq!(listed, [ENGINE, "consumer", "follower"], "{reading}");
    let producer = reading_node(world, &run, ENGINE);
    assert_eq!(producer["status"], "done", "{producer}");
    assert_eq!(producer["outcome"], "merged", "{producer}");
    assert!(producer.get("awaiting").is_none(), "{producer}");
    assert_eq!(
        reading_node(world, &run, "follower"),
        json!({"id": "follower", "status": "pending", "outcome": null, "detail": null,
               "changed_dependencies": ["consumer"]})
    );
    world
        .run(&["status", &run])
        .exited(0)
        .out_has(&format!("consumer: complete-but-held — {detail}"))
        .out_has("neither stalled nor finished")
        .out_lacks("SETTLED");
    assert!(
        host.unpublished().contains(&branch),
        "`unpublished` does not count the held branch: {:?}",
        host.unpublished()
    );
    // The plan of record carries it as work still in hand.
    world.until_store("the store to carry the held node as in progress", |world| {
        world
            .store_tasks(&format!("plans:{}", project_id(&run)))
            .iter()
            .any(|task| {
                task["item"]["metadata"]["onepipeline.id"] == "consumer"
                    && task["item"]["status"]["category"] == "in-progress"
            })
    });

    // (3) A release of the producer's **other** target lifts nothing: the probe that
    // answers it is not the one this node awaits, however many polls go by.
    releases_at(&host.bindings_answer, "0.1.0");
    let asked = world.probe_runs("crate");
    world.until("the awaited target to be asked again", |world| {
        world.probe_runs("crate") >= asked + 2
    });
    assert!(world.events_of(&run, "release-adopted").is_empty());
    assert_eq!(
        settled_status(world, &run, "consumer").as_deref(),
        Some("complete-but-held")
    );
    assert_eq!(tasks_of(world, "consumer").len(), 1);
    assert_eq!(host.bases(), (base_before.clone(), checkout_before.clone()));
    assert_eq!(host.pushes(), 0);
    assert!(!dispatched(world, &run, "follower"));
    assert!(host.unpublished().contains(&branch));

    // (4) The awaited target releases. The worker put back on the branch is told
    // which version, and rewrites the pin to it on top of the held commit.
    world.script("consumer.work", &pin("\"0.2.0\""));
    // The re-dispatch is held open once it starts, so the reading of a node that has
    // left its held settlement can be read: no `consumer.go` until it is.
    std::fs::remove_file(world.fakes.join("consumer.go")).expect("the first hold's release");
    releases_at(&host.crate_answer, "0.2.0");
    world.until("the consumer to be re-dispatched", |world| {
        tasks_of(world, "consumer").len() == 2
    });
    // Back at work, it is no longer reported with the words or the wait of the
    // settlement it has left.
    let running = reading_node(world, &run, "consumer");
    assert_eq!(running["status"], "running", "{running}");
    assert_eq!(running["detail"], Value::Null, "{running}");
    assert!(running.get("awaiting").is_none(), "{running}");
    world.release("consumer.go");
    world.until("the consumer to land", |world| {
        settled_status(world, &run, "consumer").as_deref() == Some("done")
    });
    assert_eq!(world.events_of(&run, "release-adopted").len(), 1);
    let tasks = tasks_of(world, "consumer");
    assert_eq!(tasks.len(), 2, "{tasks:?}");
    assert!(
        tasks[1].contains("github.com/owner/engine — crate 0.2.0"),
        "the re-dispatch was not told which version arrived:\n{}",
        tasks[1]
    );
    assert_eq!(
        branch_of(world, &run, "consumer"),
        branch,
        "the release cut a second branch beside the held one"
    );

    // (5) One local-direct landing commit: the previous base plus exactly the
    // branch's net changes, its pin naming the released version.
    let landed = settlement_of(world, &run, "consumer");
    assert_eq!(landed["payload"]["landing"], "landed", "{landed}");
    assert!(landed["payload"].get("awaiting").is_none(), "{landed}");
    let commits = host.consumer.base_commits(world);
    assert_eq!(commits.len(), commits_before + 1, "{commits:?}");
    let base_before = base_before.expect("the consumer's origin had a base");
    assert_eq!(
        host.origin_git(&["rev-parse", "main~1"]).trim(),
        base_before,
        "the landing is not one commit on the previous base"
    );
    assert_eq!(
        host.origin_git(&["diff", "--name-status", &base_before, "main"])
            .trim(),
        "A\tpin.md",
        "the landing carries more or less than the branch's net change"
    );
    assert_eq!(
        host.consumer.base_file("pin.md").as_deref().map(str::trim),
        Some(pin("\"0.2.0\"").as_str()),
        "the landed pin does not name the released version"
    );
    // The re-dispatch committed on top of the held commit, rather than beside it.
    let tip = landed["payload"]["head"]
        .as_str()
        .unwrap_or_else(|| panic!("the landing names no branch tip: {landed}"))
        .to_owned();
    assert_ne!(
        tip, head,
        "the re-dispatch committed nothing on the held branch"
    );
    // Read in the publication checkout, where a session hands its branch back: a
    // local-direct landing squashes the branch onto the base and pushes the base.
    let checkout = |args: &[&str]| crate::harness::git(world, &host.consumer.checkout, args);
    checkout(&["merge-base", "--is-ancestor", &head, &tip]);
    assert_eq!(
        checkout(&["show", &format!("{tip}:pin.md")]).trim(),
        pin("\"0.2.0\"")
    );
    assert_eq!(
        checkout(&["rev-parse", &format!("{tip}^{{tree}}")]).trim(),
        host.origin_git(&["rev-parse", "main^{tree}"]).trim(),
        "the landing's tree is not the branch's"
    );
    assert_eq!(
        host.pushes(),
        1,
        "the merge path did not run exactly once, at landing"
    );
    // The time it spent held, from its settlement to the release re-dispatching it,
    // is booked to the release wait of its one change.
    let telemetry = world
        .run(&["telemetry", &run, "--changes", "--json"])
        .exited(0)
        .json();
    let change = telemetry["changes"]
        .as_array()
        .and_then(|changes| changes.iter().find(|change| change["node"] == "consumer"))
        .unwrap_or_else(|| panic!("the change telemetry has no consumer: {telemetry}"))
        .clone();
    assert!(
        change["segments"]["release_wait"].as_f64().unwrap_or(0.0) >= 1.0,
        "the held change's wait is not booked to the release: {change}"
    );
    assert!(
        !host.unpublished().contains(&branch),
        "`unpublished` still counts a landed branch"
    );
    world.until("the dependent to run and the run to settle", |world| {
        world.run(&["status", &run, "--json"]).json()["word"] == "SETTLED"
    });
    assert!(dispatched(world, &run, "follower"));
}

/// The policy that holds a `fast` node is whatever `onevcs` resolves for its
/// repository, and a repository's own `onevcs.toml` is part of that: one the host's
/// rules leave at a `change-open` default but that declares `local-direct` itself is
/// held unlanded on its origin exactly as a rules-file `local-direct` one is, with no
/// change request opened for it.
#[test]
fn a_fast_node_whose_repository_declares_local_direct_is_held_unlanded() {
    let host = HeldHost::declaring("adoption-held-declared");
    let world = &host.world;
    let (base_before, checkout_before) = host.bases();
    let (run, _) = start_held(&host, "adoption-held-declared", Some("crate"));

    let settled = settlement_of(world, &run, "consumer");
    assert_eq!(
        settled["payload"]["status"], "complete-but-held",
        "{settled}"
    );
    assert_eq!(
        settled["payload"]["outcome"], "held-for-release",
        "{settled}"
    );
    let awaited = json!([{"producer": "github.com/owner/engine", "target": "crate"}]);
    assert_eq!(settled["payload"]["awaiting"], awaited, "{settled}");
    let branch = branch_of(world, &run, "consumer");
    assert_eq!(
        host.on_origin(&format!("refs/heads/{branch}")).as_deref(),
        settled["payload"]["head"].as_str(),
        "the held branch is not on the consumer's origin at its commit"
    );
    assert_eq!(host.bases(), (base_before, checkout_before));
    assert!(
        world.changes_opened().is_empty(),
        "{:?}",
        world.changes_opened()
    );
    assert!(!dispatched(world, &run, "follower"));
}

/// A repository whose own declaration `onevcs` cannot read resolves **no** policy,
/// and a `fast` node there is neither held on a guessed one nor landed: `onevcs`
/// refuses the declaration before the node is ever dispatched, so the node fails
/// carrying that refusal, nothing reaches the base and nothing is kept as held. That
/// refusal is why a closeout reading no policy is a declaration broken mid-dispatch.
#[test]
fn a_fast_node_whose_repository_declaration_is_unreadable_is_refused_before_dispatch() {
    let host = HeldHost::declaring_as(
        "adoption-held-unreadable",
        "schema_version = 2\n\n[policy]\npublication = \"sideways\"\n",
    );
    let world = &host.world;
    let (base_before, checkout_before) = host.bases();
    let (run, _) = start_held(&host, "adoption-held-unreadable", Some("crate"));

    // It is `onevcs`'s own refusal of the declaration that the node carries, and no
    // worker was paid for: the refusal came before the dispatch.
    let settled = settlement_of(world, &run, "consumer");
    assert_eq!(settled["payload"]["status"], "failed", "{settled}");
    assert!(settled["payload"].get("awaiting").is_none(), "{settled}");
    let detail = settled["payload"]["detail"].as_str().unwrap_or_default();
    assert!(
        detail.contains("publication policy declaration could not be read")
            && detail.contains("onevcs.toml"),
        "the node does not carry onevcs's refusal of the declaration: {settled}"
    );
    assert!(tasks_of(world, "consumer").is_empty());
    assert_eq!(host.bases(), (base_before, checkout_before));
    assert!(
        world.changes_opened().is_empty(),
        "{:?}",
        world.changes_opened()
    );
    assert!(!dispatched(world, &run, "follower"));
}

/// A repository whose declaration `onevcs` read when the node was dispatched, and
/// that breaks on the base before the node closes out, resolves **no** policy at the
/// closeout. The node is not held on a policy guessed in its place: its publication
/// goes ahead with its release reason for `onevcs` to decide, and `onevcs` refuses
/// it on that same unreadable declaration, so the node fails carrying the refusal,
/// nothing reaches the base and nothing is kept as held.
#[test]
fn a_fast_node_whose_declaration_breaks_mid_dispatch_is_not_held_on_a_guessed_policy() {
    let host = HeldHost::declaring("adoption-held-broken");
    let world = &host.world;
    let mut broken_base = None;
    let (run, _) = start_held_then(
        &host,
        "adoption-held-broken",
        Some("crate"),
        vec![crate::harness::agent("follower", &["consumer"])],
        &[],
        |host| {
            // Broken only once the worker's session is open: a declaration broken
            // before that is refused as the session opens, the journey above.
            host.world.until("the consumer's session to open", |world| {
                world
                    .events_of("adoption-held-broken", "session-opened")
                    .iter()
                    .any(|opened| opened["labels"]["node"] == "consumer")
            });
            let checkout = &host.consumer.checkout;
            std::fs::write(
                checkout.join("onevcs.toml"),
                "schema_version = 2\n\n[policy]\npublication = \"sideways\"\n",
            )
            .expect("the declaration is broken");
            crate::harness::git(&host.world, checkout, &["add", "onevcs.toml"]);
            crate::harness::git(
                &host.world,
                checkout,
                &["commit", "-q", "-m", "chore: break the declaration"],
            );
            crate::harness::git(&host.world, checkout, &["push", "-q", "origin", "main"]);
            broken_base = Some(host.bases());
        },
    );

    let settled = settlement_of(world, &run, "consumer");
    assert_eq!(settled["payload"]["status"], "failed", "{settled}");
    assert!(settled["payload"].get("awaiting").is_none(), "{settled}");
    let detail = settled["payload"]["detail"].as_str().unwrap_or_default();
    assert!(
        detail.contains("publication policy declaration could not be read")
            && detail.contains("onevcs.toml"),
        "the node does not carry onevcs's refusal of the declaration: {settled}"
    );
    // The closeout read no policy and said so, rather than holding the branch under
    // one it guessed: what `onevcs` refused is the publication it handed on.
    let log = std::fs::read_to_string(world.run_file(&run, "driver.log")).unwrap_or_default();
    assert!(
        log.contains(
            "onepipeline: node 'consumer': its publication policy could not be read (Unreadable"
        ) && log.contains("so it publishes with its release reason and onevcs decides"),
        "the closeout did not hand the unresolved policy to onevcs: {log}"
    );
    assert_eq!(Some(host.bases()), broken_base, "the base moved");
    assert!(
        world.changes_opened().is_empty(),
        "{:?}",
        world.changes_opened()
    );
    assert!(!dispatched(world, &run, "follower"));
}

/// A dispatch whose judge does **not** accept the work is never held: it settles as
/// an unaccepted dispatch does, carries no `awaiting`, and nothing is kept on the
/// origin as held for it.
#[test]
fn a_fast_local_direct_dispatch_its_judge_refuses_is_never_held() {
    let host = HeldHost::new("adoption-held-refused");
    let world = &host.world;
    let (base_before, checkout_before) = host.bases();
    world.script("consumer.fail", "1");
    let (run, _) = start_held(&host, "adoption-held-refused", Some("crate"));

    let settled = settlement_of(world, &run, "consumer");
    assert_eq!(settled["payload"]["status"], "failed", "{settled}");
    assert_ne!(
        settled["payload"]["outcome"], "held-for-release",
        "{settled}"
    );
    assert!(settled["payload"].get("awaiting").is_none(), "{settled}");
    assert!(
        !world
            .events_of(&run, "node-settled")
            .iter()
            .any(|event| event["payload"]["status"] == "complete-but-held"),
        "an unaccepted dispatch was held"
    );
    let entry = reading_node(world, &run, "consumer");
    assert_eq!(entry["status"], "failed", "{entry}");
    assert!(entry.get("awaiting").is_none(), "{entry}");
    assert_eq!(host.bases(), (base_before, checkout_before));
    assert_eq!(host.pushes(), 0);
    assert!(!dispatched(world, &run, "follower"));
}

/// With **no `consumes`**, the release a held node awaits is its producer's
/// default target — and only that target's release lands it.
///
/// The same world as the held-landing journey, whose engine releases `crate` and
/// `bindings` and names `bindings` its default: a node that names neither awaits
/// `bindings`, so `crate` releasing is a release of something it does not wait for.
#[test]
fn a_fast_local_direct_node_naming_no_target_is_held_for_its_producers_default_target() {
    let host = HeldHost::new("adoption-held-default");
    let world = &host.world;
    let (base_before, checkout_before) = host.bases();
    let commits_before = host.consumer.base_commits(world).len();

    let (run, _) = start_held(&host, "adoption-held-default", None);

    let settled = settlement_of(world, &run, "consumer");
    assert_eq!(
        settled["payload"]["status"], "complete-but-held",
        "{settled}"
    );
    let awaited = json!([{"producer": "github.com/owner/engine", "target": "bindings"}]);
    assert_eq!(settled["payload"]["awaiting"], awaited, "{settled}");
    let branch = branch_of(world, &run, "consumer");
    let head = settled["payload"]["head"]
        .as_str()
        .expect("the held settlement names its commit")
        .to_owned();
    assert_eq!(
        host.on_origin(&format!("refs/heads/{branch}")).as_deref(),
        Some(head.as_str())
    );
    assert_eq!(host.bases(), (base_before.clone(), checkout_before.clone()));
    assert_eq!(reading_node(world, &run, "consumer")["awaiting"], awaited);

    // `crate` releasing is not the release this node awaits.
    releases_at(&host.crate_answer, "0.2.0");
    let asked = world.probe_runs("bindings");
    world.until("the default target to be asked again", |world| {
        world.probe_runs("bindings") >= asked + 2
    });
    assert!(world.events_of(&run, "release-adopted").is_empty());
    assert_eq!(
        settled_status(world, &run, "consumer").as_deref(),
        Some("complete-but-held")
    );
    assert_eq!(tasks_of(world, "consumer").len(), 1);
    assert_eq!(host.bases(), (base_before.clone(), checkout_before));
    // What it waits on is still the default target, read as data off its
    // settlement and its reading — and no arrival was recorded for it, because the
    // release that came out is of a target it never asked about.
    assert_eq!(reading_node(world, &run, "consumer")["awaiting"], awaited);
    assert!(
        world.events_of(&run, "release-arrived").is_empty(),
        "a release of a target the node does not await was recorded as its arrival: {:?}",
        world.events_of(&run, "release-arrived")
    );

    // The default target releases, and the node lands on it.
    world.script("consumer.work", &pin("\"bindings 0.3.0\""));
    releases_at(&host.bindings_answer, "0.3.0");
    world.until("the consumer to land", |world| {
        settled_status(world, &run, "consumer").as_deref() == Some("done")
    });
    assert_eq!(world.events_of(&run, "release-adopted").len(), 1);
    let tasks = tasks_of(world, "consumer");
    assert_eq!(tasks.len(), 2, "{tasks:?}");
    assert!(
        tasks[1].contains("github.com/owner/engine — bindings 0.3.0"),
        "the re-dispatch was not told which release arrived:\n{}",
        tasks[1]
    );
    assert_eq!(branch_of(world, &run, "consumer"), branch);
    let commits = host.consumer.base_commits(world);
    assert_eq!(commits.len(), commits_before + 1, "{commits:?}");
    let base_before = base_before.expect("the consumer's origin had a base");
    assert_eq!(
        host.origin_git(&["diff", "--name-status", &base_before, "main"])
            .trim(),
        "A\tpin.md"
    );
    assert_eq!(
        host.consumer.base_file("pin.md").as_deref().map(str::trim),
        Some(pin("\"bindings 0.3.0\"").as_str())
    );
    assert_eq!(host.pushes(), 1);
}

/// A run whose only unfinished work is a held node and what waits on it has **not
/// ended** for anything that acts on an ending: no run-end hook fires and the
/// scratch its dispatches were given is kept, however long the release takes —
/// including when its driver is gone and an undriven `reply`, writing the run and
/// letting go of it as a driver does, judges the ending itself. The consumer starts
/// with no dependent, because a pending one would keep the run from ending on its
/// own and hide whether the held node does. A `stop` is an ending of its own and
/// records its retention once; an edit applied after it, to a graph whose held node
/// already left it live, changes no ending and records none again. The landing is
/// what ends the run, and only then does the success hook fire and the ending
/// reclaim the scratch.
#[test]
fn a_held_run_has_not_ended_for_its_hooks_or_its_scratch_until_its_landing() {
    let host = HeldHost::recording_hooks("adoption-held-unended");
    let world = &host.world;
    let hook = hook(world);
    let (run, _) = start_held_beside(
        &host,
        "adoption-held-unended",
        Some("crate"),
        Vec::new(),
        &[
            "--success-hook",
            &hook,
            "--failure-hook",
            &hook,
            "--hook-timeout",
            HOOK_TIMEOUT,
        ],
    );
    assert_eq!(
        settled_status(world, &run, "consumer").as_deref(),
        Some("complete-but-held")
    );
    let scratch = world.run_file(&run, "scratch");
    let unended = |world: &World| {
        assert!(
            invocations(world, &run).is_empty(),
            "a run-end hook fired on a held run: {:?}\n{}",
            invocations(world, &run),
            world.dump()
        );
        assert!(
            std::fs::read_dir(&scratch).is_ok_and(|mut dirs| dirs.next().is_some()),
            "the held run's scratch at {} was not kept\n{}",
            scratch.display(),
            world.dump()
        );
        assert!(world.events_of(&run, "scratch-removed").is_empty());
        assert!(world.events_of(&run, "scratch-retained").is_empty());
        let reading = world.run(&["status", &run, "--json"]).json();
        assert_eq!(reading["ending"], Value::Null, "{reading}");
        assert_ne!(reading["word"], "SETTLED", "{reading}");
    };
    unended(world);
    // Passes of the driver go by with the node still held, each one a pass that
    // could have judged the run ended.
    let asked = world.probe_runs("crate");
    world.until("the awaited target to be asked again", |world| {
        world.probe_runs("crate") >= asked + 2
    });
    unended(world);

    // The driver goes, and a planner's edit is applied by an undriven `reply`,
    // which judges the run's ending as it lets go. The node it adds waits on the
    // held one, so nothing it adds is ready to move the run on by itself.
    crate::harness::end_driver(world, &run);
    world
        .run_with_stdin(
            &["reply", &run],
            &json!({
                "version": 3,
                "commands": [{"op": "add", "node": agent("late", &["consumer"])}]
            })
            .to_string(),
        )
        .exited(0);
    world.until("the reply to let go of the run", |world| {
        world.run(&["status", &run, "--json"]).json()["driven"] == false
    });
    assert_eq!(
        reading_node(world, &run, "late")["status"],
        "pending",
        "the edit was not applied"
    );
    unended(world);
    world.run(&["adopt", &run, "--detach"]).exited(0);
    let asked = world.probe_runs("crate");
    world.until("the adopted driver to ask the release again", |world| {
        world.probe_runs("crate") >= asked + 2
    });
    unended(world);

    // `stop` ends the run, firing the failure hook and recording the scratch it
    // kept, once.
    world.run(&["stop", &run]).exited(0);
    world.until("the stop's retention record", |world| {
        !world.events_of(&run, "scratch-retained").is_empty()
    });
    let retained = world.events_of(&run, "scratch-retained");
    assert_eq!(retained.len(), 1, "{}", world.dump());
    assert_eq!(retained[0]["payload"]["ending"], "stopped", "{retained:?}");
    world.until("the stop's failure hook", |world| {
        !invocations(world, &run).is_empty()
    });
    assert_eq!(invocations(world, &run), ["failure"], "{}", world.dump());
    // An edit the stopped run takes, adding work that is ready at once, leaves the
    // graph live as the held node already had it, so the ending the stop recorded
    // still stands and nothing is recorded again.
    world
        .run_with_stdin(
            &["reply", &run],
            &json!({"version": 3, "commands": [{"op": "add", "node": agent("early", &[])}]})
                .to_string(),
        )
        .exited(0);
    world.until("the reply to let go of the stopped run", |world| {
        world.run(&["status", &run, "--json"]).json()["driven"] == false
    });
    assert!(
        world
            .events_of(&run, "edit-committed")
            .iter()
            .any(|edit| edit.to_string().contains("early")),
        "the edit was not applied\n{}",
        world.dump()
    );
    assert_eq!(
        world.events_of(&run, "scratch-retained").len(),
        1,
        "an edit that changed no ending recorded the stop's retention again\n{}",
        world.dump()
    );
    world.run(&["adopt", &run, "--detach"]).exited(0);

    world.script("consumer.work", &pin("\"0.2.0\""));
    releases_at(&host.crate_answer, "0.2.0");
    world.until("the run to settle on the landing", |world| {
        world.run(&["status", &run, "--json"]).json()["word"] == "SETTLED"
    });
    assert_eq!(
        settled_status(world, &run, "consumer").as_deref(),
        Some("done")
    );
    assert!(dispatched(world, &run, "late"));
    assert!(dispatched(world, &run, "early"));
    world.until("the success hook to fire", |world| {
        invocations(world, &run).len() == 2
    });
    assert_eq!(
        invocations(world, &run),
        ["failure", "success"],
        "{}",
        world.dump()
    );
    world.until("the ending to reclaim the scratch", |world| {
        !world.events_of(&run, "scratch-removed").is_empty()
    });
    assert!(!scratch.exists(), "the ending kept the scratch");
}

/// A held node survives its driver going, `stop`, and `shutdown`, each followed by
/// `adopt` — and the adopted run lands it on its release exactly as an unbroken
/// one does.
///
/// The hold is a status the journal records, not a dispatch: nothing is in flight
/// for it, so a driver dying loses nothing, `shutdown` has nothing to kill and finds
/// its branch already on its origin, and `stop` ends the run with the work owed
/// rather than landed. A driver adopting the run folds the status back and rebuilds
/// the release watch, and nothing is re-dispatched or landed until the release
/// answers.
#[test]
fn a_held_node_survives_its_driver_stop_and_shutdown_and_lands_once_adopted() {
    let host = HeldHost::new("adoption-held-adopted");
    let world = &host.world;
    let (base_before, checkout_before) = host.bases();
    let commits_before = host.consumer.base_commits(world).len();
    let (run, _) = start_held(&host, "adoption-held-adopted", Some("crate"));
    assert_eq!(
        settled_status(world, &run, "consumer").as_deref(),
        Some("complete-but-held")
    );
    let branch = branch_of(world, &run, "consumer");
    let head = settlement_of(world, &run, "consumer")["payload"]["head"]
        .as_str()
        .expect("the held settlement names its commit")
        .to_owned();

    // Whatever the interruption, the node is still held, was not dispatched again,
    // and nothing reached its base.
    let still_held = |when: &str| {
        let entry = reading_node(world, &run, "consumer");
        assert_eq!(entry["status"], "complete-but-held", "{when}: {entry}");
        assert_eq!(
            entry["awaiting"],
            json!([{"producer": "github.com/owner/engine", "target": "crate"}]),
            "{when}: {entry}"
        );
        assert_eq!(tasks_of(world, "consumer").len(), 1, "{when}");
        assert_eq!(
            host.bases(),
            (base_before.clone(), checkout_before.clone()),
            "{when}"
        );
        assert_eq!(host.pushes(), 0, "{when}");
        assert!(!dispatched(world, &run, "follower"), "{when}");
    };
    // An adopted driver is watching the release again: the probe it rebuilt the
    // watch for is asked on its own interval.
    let adopt = |when: &str| {
        world.run(&["adopt", &run, "--detach"]).exited(0);
        let asked = world.probe_runs("crate");
        world.until(&format!("the release to be asked after {when}"), |world| {
            world.probe_runs("crate") >= asked + 2
        });
        still_held(&format!("adopted after {when}"));
    };

    // (a) The driver goes.
    crate::harness::end_driver(world, &run);
    still_held("the driver went");
    adopt("the driver went");

    // (b) `stop`: the run ends with the node not done and its branch owed.
    world.run(&["stop", &run]).exited(0);
    still_held("the stop");
    let reading = world.run(&["status", &run, "--json"]).json();
    assert_eq!(reading["word"], "ENDED stopped", "{reading}");
    assert!(
        reading["ending"]["nodes"]
            .as_array()
            .expect("an ended run lists what is not done")
            .iter()
            .any(|node| node["id"] == "consumer" && node["status"] == "complete-but-held"),
        "{reading}"
    );
    assert!(
        host.unpublished().contains(&branch),
        "{:?}",
        host.unpublished()
    );
    adopt("the stop");

    // (c) `shutdown`: nothing in flight to kill, and the held branch reported as
    // already on its origin at its commit.
    let shutdown = world.run(&["shutdown", &run, "--grace", "1"]);
    let line = shutdown
        .stdout
        .lines()
        .find(|line| line.contains(&format!("@{branch}:")))
        .unwrap_or_else(|| {
            panic!(
                "the shutdown report names no {branch}:\n{}\n{}",
                shutdown.stdout, shutdown.stderr
            )
        });
    assert!(
        line.contains("already on its origin at this commit; nothing was pushed"),
        "{line}"
    );
    assert!(
        !shutdown.stdout.contains("Still running"),
        "the shutdown found something of the held node to kill:\n{}",
        shutdown.stdout
    );
    assert_eq!(host.on_origin(&format!("refs/heads/{branch}")), Some(head));
    still_held("the shutdown");
    adopt("the shutdown");

    // The release answers, and the adopted run lands the node exactly once.
    world.script("consumer.work", &pin("\"0.2.0\""));
    releases_at(&host.crate_answer, "0.2.0");
    world.until("the consumer to land", |world| {
        settled_status(world, &run, "consumer").as_deref() == Some("done")
    });
    assert_eq!(world.events_of(&run, "release-adopted").len(), 1);
    assert_eq!(tasks_of(world, "consumer").len(), 2);
    assert_eq!(branch_of(world, &run, "consumer"), branch);
    assert_eq!(host.consumer.base_commits(world).len(), commits_before + 1);
    let base_before = base_before.expect("the consumer's origin had a base");
    assert_eq!(
        host.origin_git(&["diff", "--name-status", &base_before, "main"])
            .trim(),
        "A\tpin.md"
    );
    assert_eq!(host.pushes(), 1);
    world.until("the run to settle", |world| {
        world.run(&["status", &run, "--json"]).json()["word"] == "SETTLED"
    });
}

/// A held node whose branch its origin will not take is **not** held: the
/// preservation `onevcs` refuses settles it `failed` under
/// `infrastructure-failure`, exactly as a kept branch's refused preservation does,
/// and the work stays on the local branch with nothing landed.
#[test]
fn a_hold_whose_preservation_the_origin_refuses_fails_the_node_by_name() {
    let host = HeldHost::new("adoption-held-unpreserved");
    let world = &host.world;
    let (base_before, checkout_before) = host.bases();
    // The consumer's origin itself turns every push down, which no `--no-verify`
    // reaches.
    let hook = host.consumer.origin.join("hooks").join("pre-receive");
    onepipeline_testfakes::executable(
        &hook,
        "#!/bin/sh\necho 'this origin takes no pushes' >&2\nexit 1\n",
    );
    let (run, _) = start_held(&host, "adoption-held-unpreserved", Some("crate"));

    let settled = settlement_of(world, &run, "consumer");
    assert_eq!(settled["payload"]["status"], "failed", "{settled}");
    assert_eq!(
        settled["payload"]["outcome"], "infrastructure-failure",
        "{settled}"
    );
    assert!(settled["payload"].get("awaiting").is_none(), "{settled}");
    let branch = settled["payload"]["branch"]
        .as_str()
        .expect("the settlement names its branch")
        .to_owned();
    let detail = settled["payload"]["detail"].as_str().unwrap_or_default();
    assert!(
        detail.contains(&format!(
            "onevcs could not preserve {branch} to hold it for its release"
        )) && detail.contains("pre-receive hook declined"),
        "{detail}"
    );
    assert!(host.on_origin(&format!("refs/heads/{branch}")).is_none());
    assert!(
        host.consumer.has_branch(world, &branch),
        "the work is gone from the checkout"
    );
    assert_eq!(host.bases(), (base_before, checkout_before));
    assert!(!dispatched(world, &run, "follower"));
}

/// A node whose branch is **level with its base** is never held: it has nothing to
/// land, so it settles as any level branch does — `failed` under `empty-branch`,
/// for a worker that committed nothing it was asked for — awaiting nothing,
/// whatever release is still out.
#[test]
fn a_local_direct_node_awaiting_a_release_with_a_level_branch_settles_and_is_not_held() {
    let host = HeldHost::new("adoption-held-level");
    let world = &host.world;
    let (base_before, checkout_before) = host.bases();
    world.script("consumer.wait", "");
    let run = start(
        world,
        "adoption-held-level",
        vec![engine(), held_consumer(Some("crate"))],
    );
    // Its worker writes nothing at all.
    world.unscript("consumer.work");
    world.release("consumer.go");
    world.until("the consumer to settle", |world| {
        settled_status(world, &run, "consumer").is_some()
    });
    let settled = settlement_of(world, &run, "consumer");
    assert_eq!(settled["payload"]["status"], "failed", "{settled}");
    assert_eq!(settled["payload"]["outcome"], "empty-branch", "{settled}");
    crate::harness::no_awaiting(world, &run, "consumer");
    assert!(!host.crate_answer.exists(), "a release came out");
    assert_eq!(host.bases(), (base_before, checkout_before));
}

/// A node that states `merge_policy: local-direct` **itself** is held unlanded
/// on an identity whose own rules open change requests: the policy it publishes
/// under is its own where it states one, read through the same predicate the
/// loader uses.
#[test]
fn a_node_naming_local_direct_itself_is_held_on_a_change_request_identity() {
    let host = HeldHost::new("adoption-held-own-policy");
    let world = &host.world;
    consumer_opens_a_change(world);
    let (base_before, checkout_before) = host.bases();
    world.script("consumer.wait", "");
    world.script("consumer.work-file", "pin");
    let mut node = held_consumer(Some("crate"));
    node["merge_policy"] = json!("local-direct");
    let run = start(world, "adoption-held-own-policy", vec![engine(), node]);
    world.until("the consumer to be dispatched", |world| {
        dispatched(world, &run, "consumer")
    });
    world.script("consumer.work", &pin("{ branch = \"the engine's\" }"));
    world.release("consumer.go");
    world.until("the consumer to settle", |world| {
        settled_status(world, &run, "consumer").is_some()
    });
    let settled = settlement_of(world, &run, "consumer");
    assert_eq!(
        settled["payload"]["status"], "complete-but-held",
        "{settled}"
    );
    assert_eq!(
        settled["payload"]["outcome"], "held-for-release",
        "{settled}"
    );
    assert!(
        world.changes_opened().is_empty(),
        "{:?}",
        world.changes_opened()
    );
    assert_eq!(host.bases(), (base_before, checkout_before));
}

/// The plan-edit hook is shown a fast consumer's task as its dispatch is given it: the
/// out-of-repository reference block naming the landed dependency included — and byte for byte
/// the task that consumer is dispatched with.
#[test]
fn the_plan_edit_hook_is_shown_the_reference_block_the_consumers_dispatch_is_given() {
    let world = watching("adoption-edit-hook");
    world.write_graphs();
    let (engine_repo, _consumer) = two_repositories(&world);
    let (script, answer) = world.probe_in(&engine_repo, ENGINE);
    world.releases(&instructed(&script));
    releases_at(&answer, "0.1.0");
    // The consumer waits on a gate as well as the engine, so a ruling reaches it after the
    // engine has landed and before it is dispatched.
    world.script("gate.wait", "hold");
    let hook = crate::harness::recording_edit_hook(&world);
    let mut gated = consumer(Some("fast"));
    gated["deps"] = json!([ENGINE, "gate"]);
    let run = start_with(
        &world,
        "adoption-edit-hook",
        vec![engine(), crate::harness::agent("gate", &[]), gated],
        &["--plan-edit-hook", &hook.display().to_string()],
    );
    world.until("the engine to land", |world| {
        world
            .events_of(&run, "node-settled")
            .iter()
            .any(|event| event["labels"]["node"] == ENGINE && event["payload"]["status"] == "done")
    });
    let ruling = "Build against the engine's public API only.";
    world
        .run_with_stdin(
            &["reply", &run],
            &json!({"version": 2, "commands": [
                {"op": "amend", "id": "consumer", "text": ruling}]})
            .to_string(),
        )
        .exited(0);
    let body = crate::harness::edit_hook_body(&world, "consumer");
    assert!(body.contains(CROSS_REPO_REFERENCES_HEADING), "{body}");
    assert!(body.contains("| engine |"), "{body}");

    world.release("gate.go");
    world.until("the consumer to be dispatched", |world| {
        !tasks_of(world, "consumer").is_empty()
    });
    assert_eq!(
        tasks_of(&world, "consumer")[0],
        body,
        "the hook was shown a task other than the one the consumer was dispatched with"
    );
}
