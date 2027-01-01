//! The busy review round `review-round-github-quota` measures, run whole through the
//! compiled binary and the real linked `onevcs` over real git and a real origin on disk,
//! and recorded as the telemetry that budget's script reads.
//!
//! GitHub stands in at `onevcs`'s `ONEVCS_GH` seam: `fake-gh` keeps each change
//! request's own record — opened, retargeted, merged by a person onto the origin — and,
//! under `gh.standings-own`, hands every read of feedback, every reply and every write to
//! `onevcs-testing`'s remote double, whose call ledger charges each call. The plan store
//! is a local Markdown store served by the real `local-md` plugin through the scripted
//! source, which records every call the engine makes of it. The agents are the scripted
//! `oneagentgraph` double.

// llmlint: ignore-file[e2e_not_mocked] the crate under test is the real compiled binary,
// `onevcs` — which reads, restacks, publishes, retargets and replies — is the real library
// over real git, and the store is the real `local-md` plugin. GitHub is substituted at
// `onevcs`'s own `ONEVCS_GH` override, the remote double charging each call as the spikes
// measured GitHub charge it, and `oneagentgraph` at its subprocess boundary, because the
// task states this budget's workload over onevcs-testing's remote double, fake agents and
// a local Markdown store: no check may spend the shared account's quota.

use crate::draft_lifecycle::{team_repository, GREEN};
use crate::harness::{lifecycle, plan_of, World};
use crate::review_reply::{conversation, drafter_tasks, key, named, the_reply_to};
use crate::stacked_drafts::{
    change_from, changed_against, held_as_draft, service, settled, PREFIX,
};
use onevcs::{ChangeId, CommentId, CommentKind};
use onevcs_testing::{FileHost, HostComment, HostState};
use serde_json::{json, Value};
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

/// Where the round's telemetry is written for the budget's script to read.
pub(crate) const RECORD: &str = "target/budget-records/review-round-quota.json";

/// The drafts of the round and what each is stacked on: ten, as deep as six, `n9` and
/// `n10` each on a stack base over two parents.
const STACK: [(&str, &[&str]); 10] = [
    ("n1", &[]),
    ("n2", &["n1"]),
    ("n3", &["n2"]),
    ("n4", &["n3"]),
    ("n5", &["n4"]),
    ("n6", &["n5"]),
    ("n7", &["n1"]),
    ("n8", &["n7"]),
    ("n9", &["n3", "n7"]),
    ("n10", &["n4", "n8"]),
];

/// How many earlier comments and replies each draft carries into the round.
const EARLIER: u64 = 30;

/// The commands a phase of the round ran, and what each source was asked during it.
#[derive(Default)]
struct Marks {
    ledger: usize,
    invocations: usize,
    projections: usize,
}

fn marks(world: &World, host: &FileHost, run: &str) -> Marks {
    Marks {
        ledger: host.ledger().expect("the double's ledger").len(),
        invocations: world.invocations().len(),
        projections: projection_lines(world, run).len(),
    }
}

fn projection_lines(world: &World, run: &str) -> Vec<Value> {
    std::fs::read_to_string(world.run_file(run, "writeback-projections.jsonl"))
        .unwrap_or_default()
        .lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect()
}

/// One `gh` invocation `fake-gh` answered from its own records — the calls the remote
/// double does not answer — charged as the host charges it: a `gh pr` command is one
/// GraphQL query, and a `gh api` route one REST request.
fn unledgered(args: &[String]) -> Option<Value> {
    let first = args.first().map(String::as_str)?;
    let second = args.get(1).map(String::as_str).unwrap_or_default();
    // The one GraphQL read this program answers itself: what the engine asks about visibility.
    if crate::harness::is_visibility_probe(&json!({ "args": args })) && second == "graphql" {
        return Some(
            json!({"endpoint": "GraphQL visibility", "graphql_points": 1, "rest_requests": 0}),
        );
    }
    // Answered by the remote double, whose ledger already charges them: every other GraphQL read,
    // every reply POST and every PATCH it is handed.
    if first == "api"
        && (second == "graphql" || args.iter().any(|arg| arg == "POST" || arg == "PATCH"))
    {
        return None;
    }
    let endpoint = if first == "api" {
        let route: Vec<&str> = second.split('/').collect();
        format!("REST {}", route.get(3).copied().unwrap_or("repository"))
    } else {
        format!("gh {first} {second}")
    };
    let (graphql, rest) = if first == "api" { (0, 1) } else { (1, 0) };
    Some(json!({"endpoint": endpoint, "graphql_points": graphql, "rest_requests": rest}))
}

/// What one phase of the round spent, out of what each source recorded during it.
fn phase(
    world: &World,
    host: &FileHost,
    run: &str,
    name: &str,
    from: &Marks,
    wall_ms: u128,
) -> Value {
    let ledger: Vec<Value> = host.ledger().expect("the double's ledger")[from.ledger..]
        .iter()
        .map(|call| {
            json!({"method": call.method, "changes": call.changes.len(),
                   "graphql_points": call.charge.graphql_points,
                   "rest_requests": call.charge.rest_requests})
        })
        .collect();
    let invocations = world.invocations();
    let since = &invocations[from.invocations..];
    let gh: Vec<Value> = since
        .iter()
        .filter(|call| call["tool"] == "gh")
        .filter_map(|call| {
            let args: Vec<String> = serde_json::from_value(call["args"].clone()).ok()?;
            unledgered(&args)
        })
        .collect();
    let store_calls: Vec<&str> = since
        .iter()
        .filter(|call| call["tool"] == crate::harness::SCRIPTED_KEY)
        .filter_map(|call| call["args"][0].as_str())
        .collect();
    // Every call the store received is charged below or is its session's handshake or close,
    // which reach no board: a call of a kind this list does not know fails the round rather
    // than going uncharged.
    let unknown: Vec<&&str> = store_calls
        .iter()
        .filter(|method| {
            ![
                "initialize",
                "end_command",
                "get_project",
                "query_tasks",
                "get_task",
                "task_dependencies",
                "update_task",
                "set_project_metadata",
            ]
            .contains(method)
        })
        .collect();
    assert!(
        unknown.is_empty(),
        "{name}: uncharged store calls {unknown:?}"
    );
    let reads: Vec<Value> = store_calls
        .iter()
        .copied()
        .filter(|method| {
            [
                "get_project",
                "query_tasks",
                "get_task",
                "task_dependencies",
            ]
            .contains(method)
        })
        .map(|method| json!(method))
        .collect();
    let mut writes: Vec<Value> = projection_lines(world, run)[from.projections..]
        .iter()
        .flat_map(|record| {
            let calls = record["calls"].clone();
            let mut written = Vec::new();
            for (kind, count) in calls.as_object().into_iter().flatten() {
                let count = count.as_u64().unwrap_or_default();
                let tasks = match kind.as_str() {
                    // A copy writes each item it carries; every other write names one.
                    "project-copy" => record["items"].as_array().map_or(0, Vec::len) as u64,
                    "task-update" | "project-metadata-set" => count,
                    _ => 0,
                };
                for _ in 0..tasks {
                    written.push(json!(kind));
                }
            }
            written
        })
        .collect();
    // The driver writes its claim's and its publications' keys on the project itself, outside
    // the write-back, so no projection record names those: each such write the store received
    // is charged as the task written it is, under the driver's own kind.
    for (method, projected, unprojected) in [
        ("update_task", "task-update", "driver-task-update"),
        (
            "set_project_metadata",
            "project-metadata-set",
            "driver-metadata-set",
        ),
    ] {
        let received = store_calls.iter().filter(|call| **call == method).count();
        let named = writes.iter().filter(|kind| **kind == projected).count();
        assert!(
            named <= received,
            "{name}: {named} {projected} projected over {received} {method} calls"
        );
        writes.extend(std::iter::repeat_n(json!(unprojected), received - named));
    }
    let dispatches = since
        .iter()
        .filter(|call| call["tool"] == "oneagentgraph")
        .filter_map(|call| {
            let args: Vec<&str> = call["args"]
                .as_array()?
                .iter()
                .filter_map(Value::as_str)
                .collect();
            crate::harness::task_handed(call).is_some().then(|| {
                args.iter()
                    .find_map(|arg| arg.strip_prefix("onepipeline.persona="))
                    .map_or("worker", |persona| match persona {
                        "pr-author" | "review-reply" => persona,
                        _ => "worker",
                    })
                    .to_owned()
            })
        })
        .collect::<Vec<_>>();
    json!({"phase": name, "wall_ms": wall_ms as u64, "ledger": ledger, "gh": gh,
           "store_reads": reads, "store_writes": writes, "dispatches": dispatches})
}

/// Milliseconds since the epoch, on the clock the journal stamps with.
fn now_millis() -> u64 {
    u64::try_from(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("after the epoch")
            .as_millis(),
    )
    .expect("a millisecond count fits")
}

/// A journal stamp — `YYYY-MM-DDThh:mm:ss.sssZ` — as milliseconds since the epoch.
fn stamp_millis(stamp: &str) -> Option<u64> {
    let (date, time) = stamp.strip_suffix('Z')?.split_once('T')?;
    let mut date = date.split('-').map(|part| part.parse::<i64>().ok());
    let (year, month, day) = (date.next()??, date.next()??, date.next()??);
    let (clock, fraction) = time.split_once('.').unwrap_or((time, "0"));
    let mut clock = clock.split(':').map(|part| part.parse::<i64>().ok());
    let (hour, minute, second) = (clock.next()??, clock.next()??, clock.next()??);
    let millis: i64 = format!("{fraction:0<3}")[..3].parse().ok()?;
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let of_era = year - era * 400;
    let of_year = (153 * (if month > 2 { month - 3 } else { month + 9 }) + 2) / 5 + day - 1;
    let days = era * 146_097 + of_era * 365 + of_era / 4 - of_era / 100 + of_year - 719_468;
    u64::try_from(((days * 86_400 + hour * 3_600 + minute * 60 + second) * 1000) + millis).ok()
}

/// A pass's wall time split by its steps, off the journal's own stamps: the
/// readjustment until discovery's first read is journalled, discovery until the first
/// reply is drafted, and the replies after it.
fn pass_split(world: &World, run: &str, from: u64, to: u64) -> Value {
    let stamped: Vec<(u64, Value)> = world
        .journal(run)
        .into_iter()
        .filter_map(|event| Some((stamp_millis(event["ts"].as_str()?)?, event)))
        .filter(|(at, _)| (from..=to).contains(at))
        .collect();
    let first = |wanted: &dyn Fn(&Value) -> bool| {
        stamped
            .iter()
            .find(|(_, event)| wanted(event))
            .map_or(to, |(at, _)| *at)
    };
    let read = first(&|event| event["kind"] == "review-comments-read");
    let drafting = first(&|event| {
        event["labels"]["persona"] == "review-reply"
            || event["kind"] == "review-reply-posted"
            || event["kind"] == "review-reply-not-drafted"
    })
    .max(read);
    json!({"readjust_ms": read.saturating_sub(from), "discovery_ms": drafting - read,
           "replies_ms": to.saturating_sub(drafting)})
}

/// Run `step`, and record what the round spent while it ran — and, for a pass, its
/// wall time by step. Answers the span of [`World::invocations`] the step made, so a
/// call the round should not have made can be named with the phase it came from.
fn timed(
    world: &World,
    host: &FileHost,
    run: &str,
    name: &str,
    phases: &mut Vec<Value>,
    step: impl FnOnce(),
) -> (String, std::ops::Range<usize>) {
    let from = marks(world, host, run);
    let began = std::time::Instant::now();
    let since = now_millis();
    step();
    let mut spent = phase(world, host, run, name, &from, began.elapsed().as_millis());
    if name.starts_with("pass-") {
        spent["pass"] = pass_split(world, run, since, now_millis());
    }
    phases.push(spent);
    (name.to_owned(), from.invocations..world.invocations().len())
}

/// What made each `rules/branches/<base>` read the round's phases recorded, as far as the
/// run's own records say: the read and the `gh` call recorded after it, every base-merge
/// decision `onevcs` did not settle without the host, and what the round's commands said.
///
/// Two `onevcs` questions read that route. Whether the base requires an up-to-date branch
/// is asked by a base-merge decision — a session open, or a publication's sync, which
/// always asks it of a base that moved since the branch merged it — and over this host's
/// rules, which name required checks without saying `strict`, it stops at the rules read.
/// Which checks a merge requires is asked by a publication watching its draft's checks,
/// and reads classic protection (`branches/<base>/protection`) next; a republication
/// falls back to that watch where it says it has no head-branch record.
fn rule_read_report(
    world: &World,
    spans: &[(String, std::ops::Range<usize>)],
    said: &[String],
) -> String {
    let invocations = world.invocations();
    let route = |call: &Value| -> Option<String> {
        (call["tool"] == "gh" && call["args"][0] == "api")
            .then(|| call["args"][1].as_str().map(str::to_owned))
            .flatten()
    };
    let mut report = Vec::new();
    for (phase, span) in spans {
        for at in span.clone() {
            let Some(read) =
                route(&invocations[at]).filter(|read| read.contains("/rules/branches/"))
            else {
                continue;
            };
            let next = invocations[at + 1..]
                .iter()
                .find(|call| call["tool"] == "gh")
                .map_or_else(|| "nothing".to_owned(), Value::to_string);
            report.push(format!(
                "{phase}: gh api {read}, and the next gh call recorded was {next}"
            ));
        }
    }
    let mut streams = vec![world.onevcs_home()];
    let mut decisions = Vec::new();
    while let Some(dir) = streams.pop() {
        for entry in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.is_dir() {
                streams.push(path);
                continue;
            }
            if path
                .extension()
                .is_none_or(|extension| extension != "ndjson")
            {
                continue;
            }
            for line in std::fs::read_to_string(&path).unwrap_or_default().lines() {
                let Ok(event) = serde_json::from_str::<Value>(line) else {
                    continue;
                };
                let (asked_at, decided) = match event["kind"].as_str() {
                    Some("base-merge") => ("a publication's sync", &event["payload"]),
                    Some("session-opened") => ("a session open", &event["payload"]["base_merge"]),
                    _ => continue,
                };
                let because = decided["because"].as_str().unwrap_or_default();
                if because.is_empty()
                    || [
                        "already carries",
                        "the caller merges the base itself",
                        "conflicts with the branch",
                    ]
                    .iter()
                    .any(|settled| because.contains(settled))
                {
                    continue;
                }
                decisions.push(format!(
                    "{} {asked_at} of {} onto {}: {} — {because} (labels {})",
                    event["ts"].as_str().unwrap_or_default(),
                    event["payload"]["branch"],
                    decided["base"]
                        .as_str()
                        .or(event["payload"]["base"].as_str())
                        .unwrap_or("its base"),
                    decided["decision"],
                    event["labels"],
                ));
            }
        }
    }
    decisions.sort();
    let lines: Vec<&str> = said
        .iter()
        .flat_map(|output| output.lines())
        .map(str::trim)
        .filter(|line| line.starts_with("onepipeline:") || line.starts_with("onevcs:"))
        .collect();
    format!(
        "base branch-rule reads in the round:\n  {}\nbase-merge decisions onevcs did not settle without the host:\n  {}\nwhat the round's commands said:\n  {}",
        report.join("\n  "),
        if decisions.is_empty() { "none".to_owned() } else { decisions.join("\n  ") },
        if lines.is_empty() { "nothing".to_owned() } else { lines.join("\n  ") },
    )
}

/// The change request number of a node's draft, off its settlement.
fn number_of(world: &World, run: &str, node: &str) -> u32 {
    settled(world, run, node)["change_url"]
        .as_str()
        .and_then(|url| url.rsplit('/').next())
        .and_then(|number| number.parse().ok())
        .unwrap_or_else(|| panic!("{node} has no change request number"))
}

/// The remote double, seeded with every draft by its own number and, on each, its
/// earlier comments — each answered by a marked reply carrying its revision's key, so the
/// round starts with nothing pending.
fn seeded(world: &World, run: &str) -> FileHost {
    let mut state = HostState::default();
    for (node, _) in STACK {
        let settlement = settled(world, run, node);
        let number = number_of(world, run, node);
        state.changes.push(
            serde_json::from_value(json!({
                "id": number.to_string(), "url": settlement["change_url"],
                "head_sha": settlement["head"], "base": settlement["base"],
            }))
            .expect("the real publication supplied this change request"),
        );
        state.heads.insert(
            ChangeId(number.to_string()),
            settlement["branch"].as_str().unwrap().to_owned(),
        );
    }
    let host = FileHost::seeded(world.fakes.join("review-host.json"), state).expect("host seeded");
    for (at, (node, _)) in STACK.iter().enumerate() {
        let number = number_of(world, run, node);
        for nth in 0..EARLIER / 2 {
            let earlier = conversation(10_000 + at as u64 * 100 + nth, number);
            host.add_comment(&ChangeId(number.to_string()), earlier.clone())
                .expect("an earlier comment");
            let reply = HostComment {
                id: CommentId(crate::review_reply::node_id(
                    "IC",
                    20_000 + at as u64 * 100 + nth,
                )),
                kind: CommentKind::Conversation,
                author: "onepipeline-e2e".to_owned(),
                body: format!(
                    "Re: {}\n\nDone.\n<!-- onevcs:reply in-reply-to={} key={} -->",
                    earlier.url,
                    earlier.id.0,
                    key(node, &earlier.id.0, &earlier.updated_at)
                ),
                url: format!(
                    "https://github.com/owner/service/pull/{number}#issuecomment-{}",
                    20_000 + at as u64 * 100 + nth
                ),
                created_at: crate::review::AT.to_owned(),
                updated_at: crate::review::AT.to_owned(),
                in_reply_to: None,
                revision: 0,
            };
            host.add_comment(&ChangeId(number.to_string()), reply)
                .expect("an earlier reply");
        }
    }
    host
}

fn passed(output: &crate::harness::Run, what: &str) {
    assert_eq!(
        output.code, 0,
        "{what}:\n{}\n{}",
        output.stdout, output.stderr
    );
}

/// Keep the node identity, failure detail and lifecycle order a concise command omits.
fn passed_in_round(world: &World, run: &str, output: &crate::harness::Run, what: &str) {
    let events = world.journal(run);
    let short: Vec<&Value> = events
        .iter()
        .filter(|event| event["kind"] == "node-settled" && event["payload"]["status"] != "done")
        .collect();
    let order: Vec<&Value> = events
        .iter()
        .filter(|event| {
            matches!(
                event["kind"].as_str(),
                Some(
                    "node-ready"
                        | "node-dispatched"
                        | "node-restack-started"
                        | "node-restacked"
                        | "node-settled"
                        | "session-opened"
                )
            )
        })
        .collect();
    assert_eq!(
        output.code, 0,
        "{what}:\n{}\n{}\nsettled short of done: {short:#?}\nlifecycle event order: {order:#?}",
        output.stdout, output.stderr
    );
}

/// A command's own exit is the completion signal. File captures keep a blocked child
/// from filling a pipe and let a deadline report bytes the child has already written.
/// The same single-step backstop as the other journeys fires before nextest can erase
/// the round's evidence with its bare 540-second timeout. It counts one step from the
/// last thing the command wrote, not from its start: an attached `start` settles the
/// whole stack, several steps in a row, and streams each event as it lands, so a slower
/// host lengthens it without failing it, while one that goes silent for a step fails.
fn round_command(
    world: &World,
    command: onepipeline_testfakes::profile::process::Command,
    input: Option<&str>,
    clock: &dyn crate::harness::Clock,
) -> crate::harness::Run {
    round_command_capturing(world, command, input, clock, None)
}

fn round_command_capturing(
    world: &World,
    mut command: onepipeline_testfakes::profile::process::Command,
    input: Option<&str>,
    clock: &dyn crate::harness::Clock,
    mut stderr_release: Option<std::sync::mpsc::Receiver<()>>,
) -> crate::harness::Run {
    use std::fs::File;
    use std::process::Stdio;

    struct Child(onepipeline_testfakes::profile::process::Child);
    impl Drop for Child {
        fn drop(&mut self) {
            // This is the child this invocation started, including on an assertion panic.
            if self.0.try_wait().is_ok_and(|status| status.is_none()) {
                let _ = self.0.kill();
            }
            let _ = self.0.wait();
        }
    }

    let args = command
        .get_args()
        .map(|arg| arg.to_string_lossy())
        .collect::<Vec<_>>()
        .join(" ");
    let stdout = world.root.join("round-command.stdout");
    let stderr = world.root.join("round-command.stderr");
    let errors = File::create(&stderr).expect("the stderr capture opens");
    command.stdout(File::create(&stdout).expect("the stdout capture opens"));
    // A withheld pipe reader can fill the Windows pipe before the second store
    // hold releases it; joining its copier can also wait on inherited write handles.
    // A regular-file spool has neither dependency: only publication is delayed.
    // Copying its current EOF never waits for inherited writers to close.
    let spool = world.root.join("round-command.stderr-spool");
    command.stderr(if stderr_release.is_some() {
        File::create(&spool).expect("the stderr spool opens")
    } else {
        errors.try_clone().expect("the stderr capture is cloned")
    });
    if let Some(input) = input {
        let path = world.root.join("round-command.stdin");
        std::fs::write(&path, input).expect("the command's input is written");
        command.stdin(Stdio::from(File::open(path).expect("the input opens")));
    }
    eprintln!("busy round: starting {args}");
    let mut child = Child(command.spawn().expect("the round's command starts"));
    let mut spooled = stderr_release
        .as_ref()
        .map(|_| File::open(&spool).expect("the stderr spool is readable"));
    let mut errors = errors;
    let mut publish = || {
        if stderr_release.as_ref().is_some_and(|release| {
            !matches!(
                release.try_recv(),
                Err(std::sync::mpsc::TryRecvError::Empty)
            )
        }) {
            stderr_release = None;
        }
        if stderr_release.is_none() {
            if let Some(spooled) = &mut spooled {
                std::io::copy(spooled, &mut errors).expect("the command's stderr is captured");
            }
        }
    };
    let written = || {
        [&stdout, &stderr]
            .map(|capture| std::fs::metadata(capture).map_or(0, |capture| capture.len()))
    };
    let mut seen = written();
    let mut deadline = clock.elapsed().saturating_add(crate::harness::ONE_STEP);
    let status = loop {
        publish();
        if let Some(status) = child.0.try_wait().expect("the command can be observed") {
            break status;
        }
        let now = written();
        let elapsed = clock.elapsed();
        if now != seen {
            seen = now;
            deadline = elapsed.saturating_add(crate::harness::ONE_STEP);
        }
        assert!(
            elapsed < deadline,
            "busy round: waiting for `{args}` (pid {}) to exit, with nothing written for one step; stdout:\n{}\nstderr:\n{}\nlast invocations:\n{:#?}\nthe runs root held:\n{}",
            child.0.id(),
            std::fs::read_to_string(&stdout).expect("the stdout capture is readable"),
            std::fs::read_to_string(&stderr).expect("the stderr capture is readable"),
            world.invocations().into_iter().rev().take(20).collect::<Vec<_>>(),
            world.dump(),
        );
        clock.pause(std::time::Duration::from_millis(20));
    };
    publish();
    eprintln!("busy round: finished {args}: {status}");
    crate::harness::Run {
        code: status.code().unwrap_or(-1),
        stdout: std::fs::read_to_string(stdout).expect("the stdout capture is readable"),
        stderr: std::fs::read_to_string(stderr).expect("the stderr capture is readable"),
        args,
        world: world.dump(),
    }
}

/// A store that has accepted a call and has not answered keeps the real CLI live.
/// Move only the diagnostic clock after that handshake, so this exercises the blocked
/// ordering without needing a slow host or spending the wall-clock backstop.
#[test]
fn a_blocked_round_command_names_its_wait_and_last_observation() {
    let world = World::new("round-command-wait").through_scripted_source();
    let project = world.plan(
        "blocked-round",
        &plan_of("blocked-round", vec![crate::harness::agent("n1", &[])]),
    );
    let gate = world.store_holds("get_project");
    let clock = crate::harness::ManualClock::default();
    let message = std::thread::scope(|scope| {
        let _expires = clock.expiring();
        let waiting = scope.spawn(|| {
            round_command(
                &world,
                world.cmd(&["start", &project, "--attach"]),
                None,
                &clock,
            )
        });
        world.until("the store to receive the command's project read", |world| {
            world.store_asked("get_project") > 0
        });
        let held = gate.arrived();
        world.until("the command's deadline to be established", |_| {
            clock.read_again()
        });
        clock.advance(crate::harness::ONE_STEP);
        let panic = match waiting.join() {
            Ok(_) => panic!("the held command returned without a diagnostic"),
            Err(panic) => panic,
        };
        held.release();
        *panic.downcast::<String>().expect("the diagnostic is text")
    });
    assert!(
        message.contains(&format!("waiting for `start {project} --attach`")),
        "{message}"
    );
    for evidence in [
        "to exit, with nothing written for one step; stdout:",
        "stderr:",
        "last invocations:",
        "get_project",
        "the runs root held:",
    ] {
        assert!(
            message.contains(evidence),
            "missing {evidence:?}: {message}"
        );
    }
    world.store_stops_holding("get_project");
    round_command(
        &world,
        world.cmd(&["start", &project, "--attach"]),
        None,
        &crate::harness::RealClock::started(),
    )
    .exited(0);
}

/// An attached `start` settles a whole stack, one step after another, so it can run past
/// a step of wall time while every step lands. Hold the real command at two store calls,
/// with a step's worth of clock spent before each: what it writes between them is the
/// progress that keeps it alive, and it then exits on its own.
#[test]
fn a_round_command_that_keeps_writing_outlives_a_step_of_wall_time() {
    progressing_round(false);
}

/// Store progress does not promise that a caller has observed the command's stderr.
/// A file spool stages a delayed pipe reader without pipe capacity or EOF dependencies.
/// At the second store hold, publication is still withheld; the journey must wait
/// for captured progress after release before advancing its diagnostic clock.
/// The zero-byte capture at the second hold reproduces the original immediate
/// assertion failure even when the real child has already written to the spool.
#[test]
fn a_round_command_waits_for_output_when_the_pipe_reader_is_delayed() {
    progressing_round(true);
}

fn progressing_round(delay_reader: bool) {
    // The write-back's deadline for the held update is measured on the journey's clock, which
    // this journey moves to it rather than sitting it out.
    let world = World::new("round-command-progress")
        .on_journey_clock_with_backstops()
        .through_scripted_source();
    let project = world.plan(
        "progressing-round",
        &plan_of("progressing-round", vec![crate::harness::agent("n1", &[])]),
    );
    let first = world.store_holds("get_project");
    let later = world.store_holds("update_task");
    let clock = crate::harness::ManualClock::default();
    let almost = crate::harness::ONE_STEP - std::time::Duration::from_secs(1);
    let finished = std::thread::scope(|scope| {
        let _expires = clock.expiring();
        let (release, released) = std::sync::mpsc::channel();
        let world = &world;
        let clock = &clock;
        let waiting = scope.spawn(move || {
            round_command_capturing(
                world,
                world.cmd(&["start", &project, "--attach"]),
                None,
                clock,
                delay_reader.then_some(released),
            )
        });
        let held = first.arrived();
        world.until("the command's deadline to be established", |_| {
            clock.read_again()
        });
        let written = |capture: &str| {
            std::fs::metadata(world.root.join(capture)).map_or(0, |capture| capture.len())
        };
        let before = written("round-command.stderr");
        clock.advance(almost);
        held.release();
        let held = later.arrived();
        // The held update outlasts its deadline — the floor and one item's budget, as the
        // driver scheduled it — and the write-back says so on the command's stderr: the
        // progress between the two held calls. The journey's clock is moved to that deadline.
        let journey = world.clock();
        let deadline = journey.last_for("deadline:store-call");
        assert_eq!(
            deadline.ms / 1_000,
            world.scaled_secs(onepipeline::cli::WRITEBACK_COMMAND_FLOOR_SECONDS)
                + world.scaled_secs(onepipeline::cli::DEFAULT_WRITEBACK_ITEM_BUDGET_SECONDS.get()),
            "the held update was not given the floor and one item's budget"
        );
        journey.advance_to(deadline.due_ms());
        if delay_reader {
            assert_eq!(
                written("round-command.stderr"),
                before,
                "stderr was captured before its pipe reader was released"
            );
            world.until("the child to write while its output is unobserved", |_| {
                written("round-command.stderr-spool") > before
            });
            assert_eq!(written("round-command.stderr"), before);
            release.send(()).expect("the output observer is released");
        }
        // The attached driver's engine thread can reach update_task while its rendering
        // loop is still asleep (driver::attach, ATTACH_POLL) or has not been scheduled.
        // Neither a store arrival nor a child's write promises its output was observed.
        // Wait for the capture before spending the next interval of diagnostic time.
        world.until("the command to write between the two held calls", |_| {
            written("round-command.stderr") > before
        });
        // Restart the count so two reads mean a whole look that came after what it wrote.
        clock.advance(std::time::Duration::ZERO);
        world.until("the command's progress to be seen", |_| clock.read_again());
        clock.advance(almost);
        world.until("the command to be looked at past its first step", |_| {
            clock.read_again() || waiting.is_finished()
        });
        // The run's close-out then waits out its window for the projection the deadline
        // ended, on the journey's clock, which is moved through it.
        let _window = journey.passing(&["deadline:close-out"]);
        held.release();
        waiting.join()
    });
    match finished {
        Ok(run) => run.exited(0),
        Err(panic) => panic!(
            "a command still writing was failed after one step from its start: {}",
            panic
                .downcast_ref::<String>()
                .map_or("(not text)", String::as_str)
        ),
    };
}

/// Where `bash` resolves on `path`, given the Windows directory `system_root` names.
///
/// Not `Command::new("bash")`, which on Windows finds the WSL launcher first — the reason
/// `tests/linked_engines.rs` gives. Windows spells that directory in either case,
/// `C:\Windows` beside `C:\WINDOWS\system32`, so it is compared without case. Taken as
/// parameters so that the case only Windows produces is driven on every platform.
fn bash_on(path: &OsStr, system_root: Option<&OsStr>) -> PathBuf {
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
        .expect("a bash on PATH outside the Windows system directory runs the reporter")
}

/// The reporter, run from `cwd` by the `bash` [`bash_on`] finds on `path`, with `path` as
/// its own `PATH`.
///
/// The script is named with `/`: it finds its module through `$(dirname "$0")`, and `/` is
/// the separator that both `dirname` and `node` read on every platform.
fn reporter(
    cwd: &Path,
    path: &OsStr,
    system_root: Option<&OsStr>,
) -> onepipeline_testfakes::profile::process::Command {
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts/review-round-quota-budget.sh");
    let mut command =
        onepipeline_testfakes::profile::process::Command::new(bash_on(path, system_root));
    command
        .arg(script.to_string_lossy().replace('\\', "/"))
        .current_dir(cwd)
        .env("PATH", path);
    command
}

/// What `scripts/review-round-quota-budget.sh` reports over `record`, run from `cwd`.
pub(crate) fn budget_report(cwd: &Path, result: &Path) -> std::process::Output {
    reporter(
        cwd,
        &std::env::var_os("PATH").unwrap_or_default(),
        std::env::var_os("SystemRoot").as_deref(),
    )
    .env("ONEBUDGETSPEC_RESULT", result)
    .output()
    .expect("the committed reporter runs")
}

// llmlint: ignore-block[expensive_tests_stay_behind_their_own_edge] this is the journey this
// node makes reliable, and `.config/nextest.toml` already gives it the whole e2e group while it
// runs. Moving it out of `onepipeline-e2e` is left to the re-plan of this repository's test tiers.
#[test]
fn the_busy_review_round_ends_answered_and_true_and_records_what_it_spent() {
    // At the shipped time scale: `review-round-github-quota` reads what this records, at the
    // workload its description states, which is an operator's waits and not a quarter of them.
    let world = World::new("review-round")
        .at_shipped_time()
        .with_env("ONEVCS_BRANCH_PREFIX", PREFIX)
        .through_scripted_source();
    team_repository(&world);
    world.script("gh.checks", GREEN);
    #[cfg(unix)]
    let world = world.counting_git();
    let graph = world.review_reply_graph();
    let run = "round";
    let nodes: Vec<Value> = STACK
        .iter()
        .map(|(node, deps)| {
            world.script(&format!("{node}.work"), &format!("{node}'s own change\n"));
            lifecycle(node, deps)
        })
        .collect();
    // At the plan's own concurrency: the round reads each draft's number off its
    // settlement, so nothing needs the host to number them in plan order.
    let plan = plan_of(run, nodes);
    let project = world.plan(run, &plan);
    let command = |command, input: Option<String>| {
        round_command(
            &world,
            command,
            input.as_deref(),
            &crate::harness::RealClock::started(),
        )
    };
    eprintln!("busy round: preparing start command and its subprocess doubles");
    let mut launch = world.cmd(&[
        "start",
        &project,
        "--attach",
        "--review-reply-graph",
        &graph,
    ]);
    launch.current_dir(&world.project);
    let launched = command(launch, None);
    passed(&launched, "the stack settles");
    let host = seeded(&world, run);
    world.script("gh.standings-own", "");

    // Six new comments across three drafts.
    let (n1, n3, n7) = (
        number_of(&world, run, "n1"),
        number_of(&world, run, "n3"),
        number_of(&world, run, "n7"),
    );
    let on_b: Vec<HostComment> = (0..3).map(|nth| conversation(600 + nth, n3)).collect();
    let on_h: Vec<HostComment> = (0..2).map(|nth| conversation(610 + nth, n7)).collect();
    let left = conversation(620, n1);
    for comment in &on_b {
        host.add_comment(&ChangeId(n3.to_string()), comment.clone())
            .unwrap();
    }
    for comment in &on_h {
        host.add_comment(&ChangeId(n7.to_string()), comment.clone())
            .unwrap();
    }
    host.add_comment(&ChangeId(n1.to_string()), left.clone())
        .unwrap();

    let mut phases = Vec::new();
    let mut spans = Vec::new();
    // What the round's commands printed, for naming what made a read it should not make.
    let said = std::cell::RefCell::new(Vec::new());
    // A command the run ended unsuccessfully names each node it settled short of done, with
    // the detail that settlement carries: the concise stream says only the outcome's word.
    let ran = |output: crate::harness::Run, what: &str| {
        passed_in_round(&world, run, &output, what);
        said.borrow_mut().push(output.stderr);
    };
    let round_from = projection_lines(&world, run).len();
    let mut reworked = Vec::new();
    spans.push(timed(&world, &host, run, "pass-1", &mut phases, || {
        ran(command(world.cmd(&["review", run]), None), "the first pass");
    }));
    spans.push(timed(&world, &host, run, "decline", &mut phases, || {
        ran(
            command(
                world.cmd(&["reply", run]),
                Some(
                    json!({"version": 3, "commands": [{"op": "decline", "id": "n1",
                    "comments": [named(&left)], "reason": "Out of scope for this stack."}]})
                    .to_string(),
                ),
            ),
            "the decline",
        );
    }));
    for (name, node, comments, file) in [
        ("rework-b", "n3", &on_b, "n3"),
        ("rework-h", "n7", &on_h, "n7"),
    ] {
        world.script(
            &format!("{node}-rework-1.work"),
            &format!("{node}, as the review asked\n"),
        );
        world.script(&format!("{node}-rework-1.work-file"), file);
        let from = projection_lines(&world, run).len();
        spans.push(timed(&world, &host, run, name, &mut phases, || {
            ran(
                command(
                    world.cmd(&["reply", run]),
                    Some(json!({"version": 3, "commands": [{"op": "rework", "id": node,
                        "reason": "the review asked for it", "instruction": "Change what the comments name",
                        "comments": comments.iter().map(named).collect::<Vec<_>>()}]})
                    .to_string()),
                ),
                name,
            );
            ran(command(world.cmd(&["adopt", run]), None), name);
        }));
        reworked.push((node, from, projection_lines(&world, run).len()));
    }
    // The bottom draft merged by a person mid-round, its branch kept — no call of the run's.
    let person =
        onepipeline_testfakes::profile::process::Command::new(crate::harness::double("fake-gh"))
            .args([
                "__person",
                "merge",
                "owner/service",
                &n1.to_string(),
                "squash",
                "kept",
            ])
            .env(onepipeline_testfakes::SCRIPT_DIR_ENV, &world.fakes)
            .output()
            .expect("the host double runs");
    assert!(
        person.status.success(),
        "{}",
        String::from_utf8_lossy(&person.stderr)
    );
    spans.push(timed(&world, &host, run, "readjust", &mut phases, || {
        ran(
            command(world.cmd(&["readjust", run]), None),
            "the readjustment",
        );
    }));
    spans.push(timed(&world, &host, run, "pass-2", &mut phases, || {
        ran(
            command(world.cmd(&["review", run]), None),
            "the second pass",
        );
    }));
    #[cfg(unix)]
    the_round_started_few_enough_gits(&world);

    // Every comment answered or declined exactly once.
    for comment in on_b.iter().chain(&on_h) {
        let number = comment
            .url
            .split("/pull/")
            .nth(1)
            .and_then(|rest| rest.split('#').next())
            .unwrap();
        let reply = the_reply_to(&host, number.parse().unwrap(), comment);
        assert!(reply.body.contains("/commit/"), "{}", reply.body);
        assert!(!reply.body.contains("label=declined"));
    }
    let declined = the_reply_to(&host, n1, &left);
    assert!(declined.body.contains("label=declined"));
    assert_eq!(
        drafter_tasks(&world).len(),
        3,
        "a decline and a drafting per rework"
    );

    // Every remaining draft a draft, on the root or its nearest unlanded ancestors, showing
    // only its own change.
    let repo = service(&world);
    let heads = [
        ("n2", "n2"),
        ("n3-rework-1", "n3"),
        ("n4", "n4"),
        ("n5", "n5"),
        ("n6", "n6"),
        ("n7-rework-1", "n7"),
        ("n8", "n8"),
        ("n9", "n9"),
        ("n10", "n10"),
    ];
    for (node, own) in heads {
        let settlement = settled(&world, run, node);
        let branch = settlement["branch"].as_str().unwrap().to_owned();
        let change = change_from(&world, &branch);
        assert!(
            held_as_draft(&world, &change["number"]),
            "{node} is no longer a draft"
        );
        let base = change["base"].as_str().unwrap().to_owned();
        let landed_parent = settled(&world, run, "n1")["branch"]
            .as_str()
            .unwrap()
            .to_owned();
        assert_ne!(base, landed_parent, "{node} is still on the landed draft");
        if ["n2", "n7-rework-1"].contains(&node) {
            assert_eq!(base, "main", "{node} is not on the root");
        }
        assert_eq!(
            changed_against(&world, &repo, &base, &branch),
            [format!("{own}.md")],
            "{node} shows more than its own change"
        );
    }

    // A board task is written only where the write changes what its item shows: no update
    // the round made is one the store answered as changing nothing.
    let projections = projection_lines(&world, run);
    let unchanged: Vec<&Value> = projections[round_from..]
        .iter()
        .filter(|record| record["actions"]["unchanged"].as_u64().unwrap_or_default() > 0)
        .collect();
    assert!(
        unchanged.is_empty(),
        "writes that changed nothing: {unchanged:?}"
    );
    // Each reworked node's item moves as it did before writes that changed nothing were
    // dropped: the Queued claim taking it off review with the rework's record — its approved
    // task stays the item's body, since the rework's instructions are composed at dispatch
    // and never written back — no reopen, since `in review` closes nothing — its start, its
    // dispatch once, and its settlement — and ends there, a draft waiting on its author again.
    let tasks = world.store_tasks(&project);
    for (node, from, to) in reworked {
        let wrote: Vec<(&Value, &Value)> = projections[from..to]
            .iter()
            .filter(|record| {
                record["items"].as_array().unwrap().contains(&json!(node))
                    && record["calls"]["task-update"].as_u64().is_some()
            })
            .map(|record| (&record["updated_fields"], &record["actions"]["reopened"]))
            .collect();
        assert_eq!(
            wrote,
            [
                (&json!({"status": 1, "metadata": 1}), &json!(0)),
                (&json!({"status": 1}), &json!(0)),
                (&json!({"metadata": 1}), &json!(0)),
                (&json!({"status": 1, "metadata": 1}), &json!(0)),
            ],
            "{node}'s writes"
        );
        let item = &tasks
            .iter()
            .find(|task| task["item"]["metadata"]["onepipeline.id"] == node)
            .unwrap_or_else(|| panic!("{node} has an item: {tasks:?}"))["item"];
        assert_eq!(item["status"]["name"], "in review", "{item}");
        let metadata = item["metadata"].as_object().unwrap();
        for key in [
            "onepipeline.rework",
            "onepipeline.settlement",
            "onepipeline.change_url",
        ] {
            assert!(
                metadata.contains_key(key),
                "{node} carries no {key}: {item}"
            );
        }
        assert!(
            !metadata.contains_key("onepipeline.dispatch"),
            "{node} still carries its dispatch: {item}"
        );
    }

    // The telemetry the budget's script reads, and what it reports over it.
    let record = json!({
        "schema_version": 1,
        "workload": {"drafts": STACK.len(), "earlier_comments_per_draft": EARLIER,
                     "new_comments": 6, "passes": 2, "reworks": 2, "declines": 1,
                     "landed": 1, "replies": 6},
        "phases": phases,
    });
    let directory: PathBuf = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/budget-records");
    std::fs::create_dir_all(&directory).unwrap();
    std::fs::write(
        Path::new(env!("CARGO_MANIFEST_DIR")).join(RECORD),
        serde_json::to_string_pretty(&record).unwrap(),
    )
    .unwrap();
    let mut expected = 0u64;
    for phase in record["phases"].as_array().unwrap() {
        for call in phase["ledger"]
            .as_array()
            .unwrap()
            .iter()
            .chain(phase["gh"].as_array().unwrap())
        {
            expected +=
                call["graphql_points"].as_u64().unwrap() + call["rest_requests"].as_u64().unwrap();
        }
        expected += 2 * phase["store_writes"].as_array().unwrap().len() as u64;
        expected += phase["store_reads"].as_array().unwrap().len() as u64;
    }
    // One command asks the host a repository's visibility once, however many envelopes,
    // edits and store writes its boundary judges. This one is private, and a kept `private`
    // decides no write until the host says it again, so the decline asks; `onevcs`'s own guard
    // on the reply it posts reads the answer that ask recorded.
    let decline = &record["phases"][1];
    assert_eq!(decline["phase"], "decline");
    let probes = decline["gh"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|call| call["endpoint"] == "GraphQL visibility")
        .count();
    assert_eq!(
        probes, 1,
        "the decline asked the repository's visibility {probes} times"
    );
    // Every restack and readjustment merges its moved base itself, and says so at its
    // open, so no open asks whether the base requires an up-to-date branch.
    let rule_reads: Vec<&Value> = record["phases"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|phase| phase["gh"].as_array().unwrap().iter())
        .filter(|call| call["endpoint"] == "REST rules")
        .collect();
    assert!(
        rule_reads.is_empty(),
        "{}",
        rule_read_report(&world, &spans, &said.borrow())
    );
    let sessions: Vec<_> = std::fs::read_dir(world.onevcs_home().join("sessions"))
        .expect("the round opened sessions")
        .map(|entry| entry.expect("a session entry").path())
        .filter(|path| {
            path.extension()
                .is_some_and(|extension| extension == "json")
        })
        .map(|path| {
            let record: Value = serde_json::from_slice(
                &std::fs::read(&path).expect("the session record is readable"),
            )
            .expect("the session record is JSON");
            (path, record)
        })
        .collect();
    assert!(!sessions.is_empty(), "the round opened no sessions");
    assert!(
        sessions
            .iter()
            .all(|(_, record)| record["state"] == "closed"),
        "the round left sessions open: {sessions:?}\n{}",
        rule_read_report(&world, &spans, &said.borrow())
    );
    let replies: usize = record["phases"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|phase| phase["ledger"].as_array().unwrap().iter())
        .filter(|call| call["method"] == "reply_to_comment")
        .count();
    assert_eq!(replies, 6, "each reply one POST on the double's ledger");
    let result_file = world.root.join("budget-result.json");
    let reported = budget_report(Path::new(env!("CARGO_MANIFEST_DIR")), &result_file);
    assert!(
        reported.status.success(),
        "{}",
        String::from_utf8_lossy(&reported.stderr)
    );
    let result: Value = serde_json::from_slice(&std::fs::read(&result_file).unwrap()).unwrap();
    assert_eq!(result["value"], json!(expected), "{result}");
    let detail = result["detail"].as_str().unwrap();
    for part in [
        "gh token",
        "board token",
        "pass-1",
        "pass-2",
        "replies",
        "store writes",
        "store reads",
        "reply_to_comment",
        "dispatches by role",
        "typical round",
    ] {
        assert!(detail.contains(part), "the detail lacks {part:?}: {detail}");
    }
}
// llmlint: ignore-end[expensive_tests_stay_behind_their_own_edge]

/// The most `git` processes the round's commands may start, from the launch through
/// the second pass.
///
/// The figure that sets how long this journey takes where starting a process is slow:
/// on the Windows runner a `git` start costs some twenty times what it does on Linux.
/// Counted on Linux the round starts 11,400–11,800, against 15,100–16,400 before the
/// landing reads it repeats were taken out — a read is some sixty `git`, chiefly
/// `onevcs` asking every session copy on record whether it holds the branch. The bound
/// sits within a fifth of the count and below every count before, so a return to those
/// repeats fails it.
// llmlint: ignore-block[expensive_tests_stay_behind_their_own_edge] the count this bounds is
// what `views`, `engine`, `driver`, `vcs` and the linked `onevcs` start between them, so any
// change under `src/` can move it, and a project edged narrower than the crate would drop
// the journey out of `nx affected` for the very changes the bound exists to catch — the
// ground `change_telemetry.rs` carries for its own.
#[cfg(all(unix, not(target_os = "macos")))]
const GIT_STARTS: usize = 14_000;

/// [`GIT_STARTS`] on the macOS runner, where the same reads swing with the host's load.
/// Derived rather than measured on this tree: main's recorded macOS counts on `onevcs`
/// 0.56.9, 15,771–16,999 alone and up to 21,874 beside the whole suite, scaled by the
/// quarter taking out those repeats measurably saved on Linux, are near 11,800–16,400,
/// and this figure sits about a fifth above their top. Over a spread that wide it
/// catches only a gross regression; the bound off macOS is the discriminating one.
#[cfg(target_os = "macos")]
const GIT_STARTS: usize = 20_000;
// llmlint: ignore-end[expensive_tests_stay_behind_their_own_edge]

/// Hold the round to [`GIT_STARTS`].
///
/// Floored as well as bounded: a count that saw nothing is a counting `git` the round's
/// commands never reached, and an empty count is under any bound.
#[cfg(unix)]
fn the_round_started_few_enough_gits(world: &World) {
    let started = world.git_starts();
    assert!(started > 0, "the round's git starts were never counted");
    assert!(
        started <= GIT_STARTS,
        "the round started {started} git processes, over its {GIT_STARTS}"
    );
}

/// The busy round takes the whole of the `e2e` group, so on the four-core Windows leg it
/// runs alone, which keeps it inside its limit: `.config/nextest.toml` says why.
///
/// nextest accepts a `test(=…)` that matches nothing, so a renamed round would quietly
/// lose its override; this holds the override to the journey's name, and to scheduling
/// first as every whole-group override must.
// llmlint: ignore-block[tests_mirror_real_usage] the subject is the runner's
// configuration, which only nextest executes; running nextest from inside a test
// it is running is the nesting `.config/nextest.toml` already declines.
#[test]
fn the_busy_review_round_takes_the_whole_group() {
    let name = "the_busy_review_round_ends_answered_and_true_and_records_what_it_spent";
    let text = std::fs::read_to_string(crate::harness::repo_file(".config/nextest.toml"))
        .expect("the runner's configuration ships");
    let config: toml::Value = toml::from_str(&text).expect("the configuration parses");
    let cap = config["test-groups"]["e2e"]["max-threads"]
        .as_integer()
        .expect("the e2e group has a cap");
    let overrides = config["profile"]["default"]["overrides"]
        .as_array()
        .expect("the default profile has overrides");
    let required = overrides
        .iter()
        .find(|entry| {
            entry["filter"]
                .as_str()
                .is_some_and(|filter| filter.contains(name))
        })
        .expect("an override names the busy round");
    assert_eq!(
        required["filter"].as_str(),
        Some(format!("binary(e2e) and test(=review_round::{name})").as_str())
    );
    assert_eq!(
        required
            .get("threads-required")
            .and_then(toml::Value::as_integer),
        Some(cap)
    );
    assert_eq!(
        required.get("priority").and_then(toml::Value::as_integer),
        Some(100)
    );
    let source = std::fs::read_to_string(crate::harness::repo_file("tests/e2e/review_round.rs"))
        .expect("this module ships");
    assert!(
        source.contains(&format!("\nfn {name}() {{")),
        "review_round::{name} is no longer a journey, so the override naming it holds nothing"
    );
} // llmlint: ignore-end[tests_mirror_real_usage]

/// The counting `git` a world's commands find on its `PATH` counts each start and is the
/// real `git` for it, failures included; and a start it cannot count is not run, since a
/// gap in the count would be a cost the bound never saw.
#[cfg(unix)]
#[test]
fn the_counted_git_counts_each_start_and_is_the_real_git_for_it() {
    let world = World::new("counted-git").counting_git();
    let counted = || {
        let mut command = onepipeline_testfakes::profile::process::Command::new(
            world.root.join("counted-git/git"),
        );
        command.current_dir(&world.root);
        command
    };
    let init = counted()
        .args(["init", "--quiet", "here"])
        .output()
        .expect("the counted git runs");
    assert!(init.status.success(), "{init:?}");
    assert!(
        world.root.join("here/.git").is_dir(),
        "the real git made no repository"
    );
    let refused = counted()
        .args(["-C", "nowhere", "status"])
        .output()
        .expect("the counted git runs");
    assert_eq!(refused.status.code(), Some(128), "{refused:?}");
    assert_eq!(world.git_starts(), 2, "each start, and only those, counted");

    // The count made unwritable: the start is refused, and the real git never runs.
    std::fs::remove_file(world.git_starts_log()).expect("the count is cleared");
    std::fs::create_dir(world.git_starts_log()).expect("the count is made a directory");
    let uncounted = counted()
        .args(["init", "--quiet", "uncounted"])
        .output()
        .expect("the counted git runs");
    assert!(!uncounted.status.success(), "{uncounted:?}");
    assert!(
        !world.root.join("uncounted").exists(),
        "a start nothing counted ran the real git"
    );
}

/// An unavailable executor fails the real command; its assertion keeps the settlement's
/// identity and detail, then the dispatch-to-settlement order. Reading that failed run
/// successfully is still a successful command.
#[test]
fn a_failed_round_command_names_its_node_detail_and_event_order() {
    let world = World::new("round-diagnostic");
    let missing = world.root.join("no-such-executor");
    let world = world.with_env(
        "ONEPIPELINE_ONEAGENTGRAPH_BIN",
        missing.to_str().expect("a path the environment can carry"),
    );
    let run = "round-diagnostic";
    let project = world.plan(run, &plan_of(run, vec![crate::harness::agent("n9", &[])]));
    let output = world.run(&["start", &project, "--attach"]);
    output.exited(3);
    let settlements = world.events_of(run, "node-settled");
    let settlement = settlements
        .last()
        .expect("the unavailable executor settled n9");
    assert_eq!(settlement["labels"]["node"], "n9");
    let detail = settlement["payload"]["detail"]
        .as_str()
        .expect("the refusal explains itself");
    let outcome = settlement["payload"]["outcome"]
        .as_str()
        .expect("the refusal names its outcome");
    // Unwind-safe in fact: the closure only reads `world`'s journal and `output`, and
    // writes nothing either holds, so both are whole after the assertion unwinds.
    let panic = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        passed_in_round(&world, run, &output, "rework-h");
    }))
    .expect_err("a failed command must fail the round assertion");
    let message = panic
        .downcast_ref::<String>()
        .expect("the assertion's message");
    let (_, report) = message
        .split_once("settled short of done:")
        .expect("the failed settlements");
    let (failed, order) = report
        .split_once("lifecycle event order:")
        .expect("the event order");
    assert!(
        failed.contains("\"labels\""),
        "the failed settlement lost its node labels: {failed}"
    );
    let detail = format!("{detail:?}");
    for expected in ["n9", "failed", outcome, &detail] {
        assert!(failed.contains(expected), "missing {expected:?}: {failed}");
    }
    let dispatched = order.find("node-dispatched").expect("the dispatch");
    let settled = order.find("node-settled").expect("the settlement");
    assert!(dispatched < settled, "the event order changed: {order}");
    let status = world.run(&["status", run]);
    passed_in_round(&world, run, &status, "reading the failed run");
}

/// One session's clone, and real `onevcs` commands against it with `held-git` first on
/// their `PATH`: what the two journeys below hold `onevcs` reads inside.
struct CloneReads {
    world: World,
    checkout: PathBuf,
    path: std::ffi::OsString,
    real: PathBuf,
    token: String,
    worktree: PathBuf,
    clone: PathBuf,
}

/// A child this journey started, ended on an assertion panic too.
struct Started(onepipeline_testfakes::profile::process::Child);

impl Drop for Started {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

impl CloneReads {
    fn opened(name: &str) -> Self {
        let world = World::new(name);
        let checkout = world.repository("local-direct", &[]).checkout;
        let real = World::resolved_on(
            &onepipeline_testfakes::profile::process::Command::new("git"),
            "git",
        )
        .expect("the host has a git");
        let bin = world.root.join("held-git-bin");
        std::fs::create_dir_all(&bin).expect("a directory for the held git");
        std::fs::copy(
            crate::harness::double("held-git"),
            bin.join(format!("git{}", std::env::consts::EXE_SUFFIX)),
        )
        .expect("the held git is placed");
        let path = std::env::join_paths(std::iter::once(bin).chain(std::env::split_paths(
            &std::env::var_os("PATH").unwrap_or_default(),
        )))
        .expect("a PATH this host can spell");
        let mut reads = Self {
            world,
            checkout,
            path,
            real,
            token: String::new(),
            worktree: PathBuf::new(),
            clone: PathBuf::new(),
        };
        let opened = reads
            .onevcs(
                &["session", "open", "service", "--branch", "feature/reader"],
                "open",
            )
            .status()
            .expect("onevcs runs");
        assert!(
            opened.success(),
            "the session did not open: {:?}",
            reads.said("open")
        );
        let session: Value = serde_json::from_str(reads.said("open")[0].trim())
            .expect("`session open` prints a session");
        reads.token = session["token"].as_str().expect("a token").to_owned();
        reads.worktree = PathBuf::from(session["worktree"].as_str().expect("a worktree"));
        reads.clone = reads
            .worktree
            .parent()
            .expect("a session's worktree is in its run root")
            .join("clone");
        reads
    }

    /// A real `onevcs` command whose output is kept under `log`.
    fn onevcs(&self, args: &[&str], log: &str) -> onepipeline_testfakes::profile::process::Command {
        let mut command =
            onepipeline_testfakes::profile::process::Command::new(crate::harness::onevcs_binary());
        command
            .args(args)
            .current_dir(&self.checkout)
            .env("ONEVCS_HOME", self.world.onevcs_home())
            .env("GIT_CONFIG_GLOBAL", self.world.gitconfig())
            .env("GIT_AUTHOR_NAME", crate::harness::GIT_WHO)
            .env("GIT_AUTHOR_EMAIL", crate::harness::GIT_EMAIL)
            .env("GIT_COMMITTER_NAME", crate::harness::GIT_WHO)
            .env("GIT_COMMITTER_EMAIL", crate::harness::GIT_EMAIL)
            .env("PATH", &self.path)
            .env("HELD_GIT_REAL", &self.real)
            .stdin(std::process::Stdio::null())
            .stdout(std::fs::File::create(self.world.root.join(format!("{log}.stdout"))).unwrap())
            .stderr(std::fs::File::create(self.world.root.join(format!("{log}.stderr"))).unwrap());
        command
    }

    /// What the command logged under `log` printed, as `[stdout, stderr]`.
    fn said(&self, log: &str) -> [String; 2] {
        ["stdout", "stderr"].map(|stream| {
            std::fs::read_to_string(self.world.root.join(format!("{log}.{stream}")))
                .unwrap_or_default()
        })
    }

    /// The pause `held-git` keeps for the read logged as `log`.
    fn control(&self, log: &str) -> PathBuf {
        let control = self.world.root.join(format!("held-{log}"));
        std::fs::create_dir_all(&control).expect("a directory for the read's pause");
        control
    }

    /// `onevcs status` of the session's branch, held at its first `git` in the clone.
    fn held_read(&self, log: &str, extra: &[(&str, &str)]) -> Started {
        let mut read = self.onevcs(&["status", "feature/reader", "--json"], log);
        read.env("HELD_GIT_HOLD", "1")
            .env("HELD_GIT_CLONE", &self.clone)
            .env("HELD_GIT_DIR", self.control(log));
        for (key, value) in extra {
            read.env(key, value);
        }
        Started(read.spawn().expect("the read starts"))
    }

    /// Whether the read logged as `log` has its `git` held on the clone.
    fn inside(&self, log: &str) -> bool {
        std::fs::read_to_string(self.control(log).join("inside")).is_ok_and(|pid| !pid.is_empty())
    }

    fn release(&self, log: &str) {
        std::fs::write(self.control(log).join("release"), "go").expect("the read is released");
    }

    /// Wait for `child` to exit, under the suite's one-step backstop.
    fn ended(&self, child: &mut Started, what: &str) -> std::process::ExitStatus {
        let mut status = None;
        self.world.until(&format!("the {what} to finish"), |_| {
            status = child.0.try_wait().expect("the command can be observed");
            status.is_some()
        });
        status.expect("the wait ends on an exit")
    }

    fn running(child: &mut Started) -> bool {
        child
            .0
            .try_wait()
            .expect("the command can be observed")
            .is_none()
    }

    fn record(&self) -> Value {
        serde_json::from_slice(
            &std::fs::read(
                self.world
                    .onevcs_home()
                    .join("sessions")
                    .join(format!("{}.json", self.token)),
            )
            .expect("the session record is readable"),
        )
        .expect("the session record is JSON")
    }

    /// Hold the read logged as `log` at its `git` on the clone: started inside it by the
    /// `onevcs` releases before 0.56.8, and naming its `.git` from outside every run root
    /// since, which `held-git` holds alike.
    fn held_inside(&self, log: &str) -> Started {
        let mut read = self.held_read(log, &[]);
        self.world
            .until("the read's git to start on the session's clone", |_| {
                self.inside(log) || !Self::running(&mut read)
            });
        assert!(
            Self::running(&mut read),
            "the read finished without a git on the session's clone: {:?}",
            self.said(log)
        );
        read
    }
}

// llmlint: ignore-block[expensive_tests_stay_behind_their_own_edge] this journey is one of
// the busy round's two regression proofs of the onevcs this crate links, and costs 4-9 s. A
// tier of its own would still depend on all of src/** through the harness, which builds the
// onepipeline binary, and placing it is left to the re-plan of this repository's test tiers.
/// On macOS the busy round's stack-base close was refused for a process working inside
/// that session's clone: a `git` an `onevcs` landing-status read had started there. This
/// is that ordering on any platform, against the `onevcs` this crate links: a real
/// `onevcs status` is held at its `git` on the clone while a real `onevcs session
/// close` runs, and the read is let go only after that close has exited.
///
/// The close's exit is the rendezvous. It is given [`CLOSE_LOCK_WAIT`] for any lock it
/// waits on, so a close that waits for the read reaches the read's lock and says it timed
/// out there, leaving the session open; one that does not wait reaches the occupancy
/// decision and refuses over the held `git` instead. Whichever decision it reached, it
/// reached it with the read still held, so how long it took to get there decides nothing.
/// A second close after the release must then close the session.
#[test]
fn a_session_close_waits_for_an_onevcs_read_working_inside_its_clone() {
    let reads = CloneReads::opened("close-beside-a-read");
    let mut read = reads.held_inside("read");
    let mut beside = reads.onevcs(&["session", "close", &reads.token], "close-beside");
    beside.env(
        "ONEVCS_LOCK_TIMEOUT_SECONDS",
        CLOSE_LOCK_WAIT.as_secs().to_string(),
    );
    let mut beside = Started(beside.spawn().expect("the close starts"));
    let met = reads.ended(&mut beside, "close beside the held read");
    let [_, met_said] = reads.said("close-beside");
    eprintln!("close beside the held read: {}", met_said.trim());
    assert!(
        CloneReads::running(&mut read),
        "the read was let go before the close beside it decided: {:?}",
        reads.said("read")
    );
    assert!(
        !met.success()
            && met_said.contains("timed out after")
            && (met_said.contains(&format!("onevcs-closing-runs-{}.lock", reads.token))
                || met_said.contains("onevcs-reads.lock")),
        "the close did not stop at the held read's lock (exit {:?}); a close that \
         refuses over the read's git, or removes the clone under it, has not waited \
         for the read: {met_said}",
        met.code()
    );
    assert_eq!(
        reads.record()["state"],
        "open",
        "a close that waited closed nothing"
    );
    assert!(
        reads.worktree.exists(),
        "a close that waited removed the worktree"
    );

    reads.release("read");
    let read_status = reads.ended(&mut read, "read");
    assert!(
        read_status.success(),
        "the read failed: {:?}",
        reads.said("read")
    );
    let mut close = Started(
        reads
            .onevcs(&["session", "close", &reads.token], "close")
            .spawn()
            .expect("the close starts"),
    );
    let closed = reads.ended(&mut close, "close");
    assert!(
        closed.success(),
        "the close failed: {:?}",
        reads.said("close")
    );
    assert_eq!(reads.record()["state"], "closed", "{}", reads.record());
    assert!(
        !reads.worktree.exists(),
        "the close left the session's worktree"
    );
}

// llmlint: ignore-end[expensive_tests_stay_behind_their_own_edge]

/// How long the close beside the held read waits for any lock before saying where it
/// waited: what ends that close, so the journey reads which decision it reached.
const CLOSE_LOCK_WAIT: std::time::Duration = std::time::Duration::from_secs(3);

// llmlint: ignore-block[expensive_tests_stay_behind_their_own_edge] this journey is the other
// regression proof, of the same onevcs, and costs 4-9 s; it stays in this tier for the same
// reason as the close journey above, until the re-plan of this repository's test tiers.
/// The busy round's four drivers and its commands read one identity at once: each
/// view render and reconcile asks `onevcs` for landings (`vcs::landing_now`,
/// `vcs::landings_now`), each driver asks it for session holders, and every one of those
/// reads runs `git` on the identity's checkouts. Reads that each took the identity
/// alone would queue every one of them behind whichever is running its `git`, which is
/// where the round's time goes on a host whose `git` starts are dear.
///
/// So a second real `onevcs status` of the identity must reach its own `git` on the
/// clone while a first is held at its `git` there. It is given [`READ_LOCK_WAIT`] for
/// any lock, so a read that queues behind the first says which lock it waited on and
/// exits; either its held `git` or that refusal ends the wait, never time alone.
#[test]
fn a_second_onevcs_read_of_an_identity_runs_beside_one_held_inside_its_clone() {
    let reads = CloneReads::opened("reads-beside-a-read");
    let mut first = reads.held_inside("first");
    let wait = READ_LOCK_WAIT.as_secs().to_string();
    let mut second = reads.held_read("second", &[("ONEVCS_LOCK_TIMEOUT_SECONDS", &wait)]);
    reads.world.until(
        "the second read to reach its git or to stop at a lock",
        |_| reads.inside("second") || !CloneReads::running(&mut second),
    );
    let [_, second_said] = reads.said("second");
    let beside = reads.inside("second");
    eprintln!(
        "second read: {}",
        if beside {
            "its git is on the clone".to_owned()
        } else {
            second_said.trim().to_owned()
        }
    );
    assert!(
        CloneReads::running(&mut first),
        "the first read was let go before the second decided: {:?}",
        reads.said("first")
    );
    assert!(
        beside,
        "a second read of the identity queued behind one held inside its clone instead \
         of reading beside it: {second_said}"
    );
    reads.release("first");
    reads.release("second");
    for (child, log) in [(&mut first, "first"), (&mut second, "second")] {
        let status = reads.ended(child, &format!("{log} read"));
        assert!(
            status.success(),
            "the {log} read failed: {:?}",
            reads.said(log)
        );
    }
}

// llmlint: ignore-end[expensive_tests_stay_behind_their_own_edge]

/// How long the second read waits for any lock before saying which one it waited on.
const READ_LOCK_WAIT: std::time::Duration = std::time::Duration::from_secs(3);

/// A hold whose clone does not resolve is set up wrongly, and `held-git` says so and exits
/// 70 without running `git`, rather than taking every directory for "not the clone" and
/// running `git` with no pause, which would let a journey's held read pass unheld.
#[test]
fn held_git_refuses_a_hold_whose_clone_does_not_resolve() {
    let world = World::new("held-git-unresolved-clone");
    let real = World::resolved_on(
        &onepipeline_testfakes::profile::process::Command::new("git"),
        "git",
    )
    .expect("the host has a git");
    let control = world.root.join("held");
    std::fs::create_dir_all(&control).expect("a directory for the pause");
    let missing = world.root.join("no-such-clone");
    let refused =
        onepipeline_testfakes::profile::process::Command::new(crate::harness::double("held-git"))
            .args(["init", "--quiet", "initialised"])
            .current_dir(&world.root)
            .env("HELD_GIT_REAL", &real)
            .env("HELD_GIT_HOLD", "1")
            .env("HELD_GIT_CLONE", &missing)
            .env("HELD_GIT_DIR", &control)
            .stdin(std::process::Stdio::null())
            .output()
            .expect("held-git runs");
    let stderr = String::from_utf8_lossy(&refused.stderr);
    assert_eq!(refused.status.code(), Some(70), "{stderr}");
    assert!(
        stderr.contains(&missing.display().to_string()) && stderr.contains("does not resolve"),
        "the refusal does not name the clone that does not resolve: {stderr}"
    );
    assert!(
        !world.root.join("initialised").exists(),
        "a refused hold ran the real git"
    );
    assert!(
        !control.join("inside").exists(),
        "a refused hold claimed the pause"
    );
}

/// `held-git` answers with the real `git`'s own exit code, so a held read whose `git`
/// fails fails as it would unheld rather than reading as a success.
#[test]
fn held_git_answers_with_the_real_gits_failing_exit_code() {
    let world = World::new("held-git-failing-git");
    let real = World::resolved_on(
        &onepipeline_testfakes::profile::process::Command::new("git"),
        "git",
    )
    .expect("the host has a git");
    let outside = world.root.join("not-a-repository");
    std::fs::create_dir_all(&outside).expect("a directory outside any repository");
    let direct = onepipeline_testfakes::profile::process::Command::new(&real)
        .args(["rev-parse", "--verify", "HEAD"])
        .current_dir(&outside)
        .env("GIT_CEILING_DIRECTORIES", &world.root)
        .stdin(std::process::Stdio::null())
        .output()
        .expect("the real git runs");
    let held =
        onepipeline_testfakes::profile::process::Command::new(crate::harness::double("held-git"))
            .args(["rev-parse", "--verify", "HEAD"])
            .current_dir(&outside)
            .env("GIT_CEILING_DIRECTORIES", &world.root)
            .env("HELD_GIT_REAL", &real)
            .stdin(std::process::Stdio::null())
            .output()
            .expect("held-git runs");
    let stderr = String::from_utf8_lossy(&held.stderr);
    assert!(
        !direct.status.success() && direct.status.code() != Some(70),
        "the real git did not fail outside a repository as this test needs: {:?}",
        direct.status
    );
    assert_eq!(held.status.code(), direct.status.code(), "{stderr}");
    assert_eq!(
        stderr,
        String::from_utf8_lossy(&direct.stderr),
        "held-git did not pass the real git's own refusal through"
    );
}

/// A real `git` killed by a signal has no exit code, and `held-git` exits 1 for it rather
/// than 0, so a read whose `git` died is never taken for one that answered.
#[cfg(unix)]
#[test]
fn held_git_fails_when_the_real_git_is_killed_by_a_signal() {
    let world = World::new("held-git-signalled-git");
    let killed = world.root.join("killed-git");
    onepipeline_testfakes::executable(&killed, "#!/bin/sh\nkill -KILL $$\n");
    let held =
        onepipeline_testfakes::profile::process::Command::new(crate::harness::double("held-git"))
            .arg("status")
            .current_dir(&world.root)
            .env("HELD_GIT_REAL", &killed)
            .stdin(std::process::Stdio::null())
            .output()
            .expect("held-git runs");
    assert_eq!(
        held.status.code(),
        Some(1),
        "{}",
        String::from_utf8_lossy(&held.stderr)
    );
}

/// Only the first start inside the held clone waits for the release: a second one while
/// the first is still held runs its `git` straight away, so a journey holds one read and
/// every other `git` of the round goes on.
#[test]
fn held_git_holds_only_the_first_start_inside_its_clone() {
    let world = World::new("held-git-first-start");
    let real = World::resolved_on(
        &onepipeline_testfakes::profile::process::Command::new("git"),
        "git",
    )
    .expect("the host has a git");
    let clone = world.root.join("clone");
    let control = world.root.join("held");
    for directory in [&clone, &control] {
        std::fs::create_dir_all(directory).expect("a directory for the hold");
    }
    let start = || {
        let mut command = onepipeline_testfakes::profile::process::Command::new(
            crate::harness::double("held-git"),
        );
        command
            .arg("--version")
            .current_dir(&clone)
            .env("HELD_GIT_REAL", &real)
            .env("HELD_GIT_HOLD", "1")
            .env("HELD_GIT_CLONE", &clone)
            .env("HELD_GIT_DIR", &control)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
        command
    };
    let mut first = start().spawn().expect("the first held-git starts");
    world.until("the first start to claim the pause", |_| {
        control.join("inside").exists()
    });
    let mut second = start().spawn().expect("the second held-git starts");
    world.until("the second start to run its git without waiting", |_| {
        matches!(second.try_wait(), Ok(Some(_)))
    });
    let second = second
        .wait_with_output()
        .expect("the second start's output");
    assert!(
        second.status.success() && String::from_utf8_lossy(&second.stdout).contains("git version"),
        "the second start did not run the real git: {second:?}"
    );
    assert!(
        matches!(first.try_wait(), Ok(None)),
        "the first start stopped holding before its release"
    );
    assert_eq!(
        std::fs::read_to_string(control.join("inside")).expect("the pause names its holder"),
        first.id().to_string(),
        "the pause names a start other than the first"
    );
    std::fs::write(control.join("release"), "").expect("the release");
    let first = first.wait_with_output().expect("the first start's output");
    assert!(
        first.status.success() && String::from_utf8_lossy(&first.stdout).contains("git version"),
        "the released start did not run the real git: {first:?}"
    );
}

/// A hold whose control directory is removed before its release — a journey that failed
/// with the read still held, its world cleaned up — gives up with 70 rather than waiting
/// for a release nothing can write any more, and runs no `git`.
#[test]
fn held_git_gives_up_a_hold_whose_control_directory_is_removed() {
    let world = World::new("held-git-control-removed");
    let real = World::resolved_on(
        &onepipeline_testfakes::profile::process::Command::new("git"),
        "git",
    )
    .expect("the host has a git");
    let clone = world.root.join("clone");
    let control = world.root.join("held");
    for directory in [&clone, &control] {
        std::fs::create_dir_all(directory).expect("a directory for the hold");
    }
    let held =
        onepipeline_testfakes::profile::process::Command::new(crate::harness::double("held-git"))
            .arg("--version")
            .current_dir(&clone)
            .env("HELD_GIT_REAL", &real)
            .env("HELD_GIT_HOLD", "1")
            .env("HELD_GIT_CLONE", &clone)
            .env("HELD_GIT_DIR", &control)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .expect("held-git starts");
    world.until("the start to claim the pause", |_| {
        control.join("inside").exists()
    });
    std::fs::remove_dir_all(&control).expect("the control directory is removed");
    let mut held = Some(held);
    world.until("the orphaned hold to give up", |_| {
        held.as_mut()
            .is_some_and(|held| matches!(held.try_wait(), Ok(Some(_))))
    });
    let held = held
        .take()
        .expect("the hold")
        .wait_with_output()
        .expect("the hold's output");
    let stderr = String::from_utf8_lossy(&held.stderr);
    assert_eq!(held.status.code(), Some(70), "{stderr}");
    assert!(
        stderr.contains("was removed before the release"),
        "the hold did not say why it gave up: {stderr}"
    );
    assert!(
        !String::from_utf8_lossy(&held.stdout).contains("git version"),
        "an orphaned hold ran the real git"
    );
}

/// A `git` started outside the held clone that names the clone's `.git` with `--git-dir`
/// works on it, and is held, as `onevcs` 0.56.8 and later run a read of a session's
/// repository — in either spelling, and behind a global option that takes a value; one
/// naming another repository's, or asking `rev-parse --git-dir` as its subcommand, is not,
/// and runs straight away.
#[test]
fn held_git_holds_a_git_that_names_the_clones_git_directory_from_outside() {
    let world = World::new("held-git-named-git-dir");
    let real = World::resolved_on(
        &onepipeline_testfakes::profile::process::Command::new("git"),
        "git",
    )
    .expect("the host has a git");
    let control = |spelling: &str| {
        let control = world.root.join("held").join(spelling);
        std::fs::create_dir_all(&control).expect("a directory for the hold");
        control
    };
    let outside = world.root.join("outside");
    std::fs::create_dir_all(&outside).expect("a directory to start from");
    let [clone, other] = ["clone", "other"].map(|name| {
        let repository = world.root.join(name);
        let made = onepipeline_testfakes::profile::process::Command::new(&real)
            .args(["init", "--quiet"])
            .arg(&repository)
            .status()
            .expect("git init runs");
        assert!(made.success(), "git init {name} failed");
        repository
    });
    let start = |args: &[&std::ffi::OsStr], control: &std::path::Path| {
        let mut command = onepipeline_testfakes::profile::process::Command::new(
            crate::harness::double("held-git"),
        );
        command
            .args(args)
            .current_dir(&outside)
            .env("GIT_CEILING_DIRECTORIES", &world.root)
            .env("HELD_GIT_REAL", &real)
            .env("HELD_GIT_HOLD", "1")
            .env("HELD_GIT_CLONE", &clone)
            .env("HELD_GIT_DIR", control)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
        command
    };
    let git_dir = std::ffi::OsStr::new("--git-dir");
    let other_git = other.join(".git");
    let unheld = [
        vec![
            git_dir,
            other_git.as_os_str(),
            "symbolic-ref".as_ref(),
            "HEAD".as_ref(),
        ],
        vec!["rev-parse".as_ref(), git_dir],
    ];
    let unheld_control = control("unheld");
    for args in unheld {
        let ran = start(&args, &unheld_control)
            .output()
            .expect("held-git runs");
        assert!(
            !unheld_control.join("inside").exists(),
            "{args:?} was held though it does not work on the clone"
        );
        assert_ne!(ran.status.code(), Some(70), "{ran:?}");
    }
    let clone_git = clone.join(".git");
    let mut equals = std::ffi::OsString::from("--git-dir=");
    equals.push(&clone_git);
    // `-c` takes the next argument as its value, which a reading that did not skip it
    // would take for the subcommand, and so hold nothing.
    let spellings: [(&str, Vec<&std::ffi::OsStr>); 3] = [
        ("split", vec![git_dir, clone_git.as_os_str()]),
        ("equals", vec![equals.as_os_str()]),
        (
            "behind-a-valued-option",
            vec![
                "-c".as_ref(),
                "core.quotepath=false".as_ref(),
                git_dir,
                clone_git.as_os_str(),
            ],
        ),
    ];
    for (spelling, mut args) in spellings {
        args.extend(["symbolic-ref", "HEAD"].map(std::ffi::OsStr::new));
        let control = control(spelling);
        let mut held = start(&args, &control)
            .spawn()
            .expect("the held start starts");
        world.until(
            &format!("the {spelling} start naming the clone's git directory to claim the pause"),
            |_| control.join("inside").exists() || !matches!(held.try_wait(), Ok(None)),
        );
        assert!(
            matches!(held.try_wait(), Ok(None)),
            "the {spelling} start naming the clone's git directory ran without being held"
        );
        std::fs::write(control.join("release"), "").expect("the release");
        let held = held.wait_with_output().expect("the held start's output");
        assert!(
            held.status.success()
                && String::from_utf8_lossy(&held.stdout).starts_with("refs/heads/"),
            "the released {spelling} start did not run the real git on the clone: {held:?}"
        );
    }
}

/// A whole round's record, as the journey writes one, with `replies` reply posts on its
/// last pass's ledger and every other figure the smallest a phase can carry.
fn whole_round(replies: usize) -> Value {
    let phase = |name: &str| {
        json!({"phase": name, "wall_ms": 1, "ledger": [], "gh": [], "store_reads": [],
               "store_writes": [], "dispatches": []})
    };
    let mut phases: Vec<Value> = [
        "pass-1", "decline", "rework-b", "rework-h", "readjust", "pass-2",
    ]
    .into_iter()
    .map(phase)
    .collect();
    phases[0]["ledger"] = json!([{"method": "review_standings", "changes": 10,
                                  "graphql_points": 6, "rest_requests": 0}]);
    phases[0]["gh"] = json!([{"endpoint": "gh pr view", "graphql_points": 1, "rest_requests": 0}]);
    phases[0]["store_reads"] = json!(["get_project"]);
    phases[0]["store_writes"] = json!(["task-update"]);
    phases[0]["pass"] = json!({"readjust_ms": 1, "discovery_ms": 0, "replies_ms": 0});
    phases[5]["ledger"] = json!((0..replies)
        .map(|_| json!({"method": "reply_to_comment", "changes": 1,
                        "graphql_points": 0, "rest_requests": 1}))
        .collect::<Vec<_>>());
    phases[5]["dispatches"] = json!(["review-reply"]);
    json!({
        "schema_version": 1,
        "workload": {"drafts": 10, "earlier_comments_per_draft": 30, "new_comments": 6,
                     "passes": 2, "reworks": 2, "declines": 1, "landed": 1, "replies": 6},
        "phases": phases,
    })
}

/// The reporter where the first `bash` the child's search meets is not a shell but a
/// stand-in for the WSL launcher in the Windows directory — writing its refusal to stdout and
/// exiting 1, as it does on a Windows runner — spelled in the two cases Windows spells that
/// directory. It still refuses a missing record by naming it, and reports a whole round.
///
/// Unix only: on Windows the real launcher is the condition, and
/// `the_round_quota_reporter_refuses_missing_and_malformed_records` meets it there.
#[cfg(unix)]
#[test]
fn the_round_quota_reporter_runs_its_shell_and_not_the_windows_wsl_launcher() {
    let world = World::new("review-round-reporter-wsl");
    let system32 = world.root.join("WINDOWS").join("system32");
    std::fs::create_dir_all(&system32).unwrap();
    onepipeline_testfakes::executable(
        &system32.join("bash"),
        "#!/bin/sh\necho 'Windows Subsystem for Linux has no installed distributions.'\nexit 1\n",
    );
    let path = std::env::join_paths(std::iter::once(system32).chain(std::env::split_paths(
        &std::env::var_os("PATH").unwrap_or_default(),
    )))
    .unwrap();
    let system_root = world.root.join("Windows").into_os_string();
    let result = world.root.join("result.json");
    let record = world.root.join(RECORD);
    std::fs::create_dir_all(record.parent().unwrap()).unwrap();

    let missing = reporter(&world.root, &path, Some(&system_root))
        .env("ONEBUDGETSPEC_RESULT", &result)
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&missing.stdout);
    let stderr = String::from_utf8_lossy(&missing.stderr);
    assert!(!missing.status.success(), "a missing record was accepted");
    assert!(
        !stdout.contains("Windows Subsystem for Linux"),
        "the launcher answered for the reporter: {stdout}"
    );
    assert!(
        stderr.contains(&format!("{RECORD}: missing")) && stderr.contains("review_round::"),
        "stderr: {stderr}\nstdout: {stdout}"
    );
    assert!(!result.exists(), "a failed measurement reported a value");

    std::fs::write(&record, whole_round(6).to_string()).unwrap();
    let whole = reporter(&world.root, &path, Some(&system_root))
        .env("ONEBUDGETSPEC_RESULT", &result)
        .output()
        .unwrap();
    assert!(
        whole.status.success(),
        "stderr: {}\nstdout: {}",
        String::from_utf8_lossy(&whole.stderr),
        String::from_utf8_lossy(&whole.stdout)
    );
    let reported: Value = serde_json::from_slice(&std::fs::read(&result).unwrap()).unwrap();
    assert_eq!(reported["value"], json!(6 + 1 + 6 + 2 + 1));
}

#[test]
fn the_round_quota_reporter_refuses_missing_and_malformed_records() {
    let world = World::new("review-round-reporter");
    let result = world.root.join("result.json");
    let record = world.root.join(RECORD);
    std::fs::create_dir_all(record.parent().unwrap()).unwrap();
    let mut short_of_a_draft = whole_round(6);
    short_of_a_draft["workload"]["drafts"] = json!(9);
    let mut more_than_the_round = whole_round(6);
    more_than_the_round["workload"]["extra"] = json!(1);
    let mut a_phase_missing = whole_round(6);
    a_phase_missing["phases"].as_array_mut().unwrap().remove(1);
    let mut out_of_order = whole_round(6);
    out_of_order["phases"].as_array_mut().unwrap().swap(0, 5);
    let mut negative = whole_round(6);
    negative["phases"][0]["ledger"][0]["graphql_points"] = json!(-1);
    let refused = [
        None,
        Some("{".to_owned()),
        Some("{}".to_owned()),
        Some(r#"{"schema_version":2,"workload":{},"phases":[]}"#.to_owned()),
        Some(r#"{"schema_version":1,"workload":{},"phases":[]}"#.to_owned()),
        Some(
            r#"{"schema_version":1,"workload":{"drafts":10},"phases":[{"phase":"pass-1"}]}"#
                .to_owned(),
        ),
        Some(short_of_a_draft.to_string()),
        Some(more_than_the_round.to_string()),
        Some(a_phase_missing.to_string()),
        Some(out_of_order.to_string()),
        Some(whole_round(5).to_string()),
        Some(negative.to_string()),
    ];
    for body in refused {
        if let Some(body) = &body {
            std::fs::write(&record, body).unwrap();
        }
        let output = budget_report(&world.root, &result);
        assert!(!output.status.success(), "{body:?} was accepted");
        assert!(!result.exists(), "a failed measurement reported a value");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains(RECORD) && stderr.contains("review_round::"),
            "stderr: {stderr}\nstdout: {}",
            String::from_utf8_lossy(&output.stdout)
        );
    }
    std::fs::write(&record, whole_round(6).to_string()).unwrap();
    // A result that cannot be written is a failure, and names what to fix.
    let unwritable = budget_report(&world.root, &world.root);
    assert!(!unwritable.status.success());
    assert!(
        String::from_utf8_lossy(&unwritable.stderr)
            .contains("ensure ONEBUDGETSPEC_RESULT names a writable file"),
        "{}",
        String::from_utf8_lossy(&unwritable.stderr)
    );
    let output = budget_report(&world.root, &result);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let reported: Value = serde_json::from_slice(&std::fs::read(&result).unwrap()).unwrap();
    assert_eq!(reported["value"], json!(6 + 1 + 6 + 2 + 1));
    let missing_env = reporter(
        &world.root,
        &std::env::var_os("PATH").unwrap_or_default(),
        std::env::var_os("SystemRoot").as_deref(),
    )
    .env_remove("ONEBUDGETSPEC_RESULT")
    .output()
    .unwrap();
    assert!(!missing_env.status.success());
    assert!(String::from_utf8_lossy(&missing_env.stderr).contains("ONEBUDGETSPEC_RESULT"));
}
