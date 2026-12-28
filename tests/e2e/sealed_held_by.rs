//! What a held export's records say outside the domain, whatever its kind: the check that
//! held it and the kinds of value it found, and nothing the held material carries.
//!
//! The domain declares the two checks a real one does, `deidentify` and `export-judge`,
//! each a stand-in that prints what the real one would — `oneanonymizer`'s JSON findings,
//! and a judge's reasoning beside its decision line — quoting the invented values planted
//! in the sealed work and in what the sealed worker sends.

use std::collections::BTreeSet;
use std::path::Path;

use serde_json::{json, Value};

use super::{
    complete_newest_item, git, objects_holding, outcome, sealed, sealed_items, sealed_world,
    settled_times,
};
use crate::harness::{plan_of, World};

/// Invented values the sealed work carries.
const NAME: &str = "Orlaith Quenby";
const SSN: &str = "912-55-0147";
const CONVERSATION: &str = "conv-5f2c71d09ae4";
/// The file it carries them in.
const FILE: &str = "orlaith-intake-notes.md";
const PLANTED: [&str; 4] = [NAME, SSN, CONVERSATION, FILE];

/// Every word a record may give a detector's kind.
const KINDS: [&str; 36] = [
    "KNOWN_VALUE",
    "PRIVATE_TERM",
    "SPOKEN_DATE",
    "SPOKEN_PHONE",
    "SPOKEN_IDENTIFIER",
    "SPOKEN_EMAIL",
    "SPELLED_OUT",
    "EMAIL",
    "SSN",
    "MRN",
    "PHONE",
    "DATE",
    "ADDRESS",
    "PATIENT",
    "HCW",
    "HOSPITAL",
    "VENDOR",
    "ID",
    "PERSON",
    "DATE_TIME",
    "PHONE_NUMBER",
    "EMAIL_ADDRESS",
    "US_SSN",
    "LOCATION",
    "MEDICAL_RECORD_NUMBER",
    "US_STREET_ADDRESS",
    "US_DRIVER_LICENSE",
    "US_BANK_NUMBER",
    "US_PASSPORT",
    "US_ITIN",
    "NRP",
    "IP_ADDRESS",
    "URL",
    "CREDIT_CARD",
    "IBAN_CODE",
    "other",
];
const DECISIONS: [&str; 4] = ["protected", "uncertain", "unreported", "other"];
const CATEGORIES: [&str; 9] = [
    "person-name",
    "date",
    "contact",
    "location",
    "identifier",
    "health-detail",
    "private-term",
    "unreported",
    "other",
];

/// Every field of an event beside its payload's, and every label a hold's events carry.
const ENVELOPE: &[&str] = &[
    "v",
    "ts",
    "stream",
    "seq",
    "source",
    "kind",
    "phase",
    "labels",
    "payload",
    "artifacts",
];
const LABELS: &[&str] = &[
    "run_id",
    "node",
    "persona",
    "session",
    "identity",
    "significance",
];

/// Every kind of send a `send-held` may name.
const SENDS: [&str; 4] = ["question", "proposal", "reply", "follow-up"];

/// Every field of the item a hold raises.
const ITEM: [&str; 16] = [
    "schema_version",
    "id",
    "dedup_key",
    "kind",
    "title",
    "body",
    "priority",
    "owner",
    "block",
    "approval",
    "state",
    "resolution",
    "tracker",
    "created_at",
    "updated_at",
    "choices",
];

/// Both stand-ins, by name. `deidentify` reports each value `<root>/detector.json` labels,
/// everywhere the export carries it: in a branch's added lines, and in every string of any
/// other content. `export-judge` fails when `<root>/judge.txt` stands, printing it, or when
/// the content carries a word `<root>/judge.json` names, printing that word's answer.
// llmlint: ignore[e2e_not_mocked] a domain's check is whatever command its declaration names, and these are two: the engine and the released oneharness run them as real processes, and what the engine makes of their output is what is tested. The judge a real one asks is a hosted model, and the detector is a separate Python tool this workspace neither links nor installs, which could not be made to print the label outside its own vocabulary that these journeys need.
const CHECKS: &str = r#"import json, os, sys
name, root = sys.argv[1], sys.argv[2]
request = json.load(sys.stdin)
if name == "export-judge":
    answer = os.path.join(root, "judge.txt")
    if os.path.exists(answer):
        print(open(answer).read())
        sys.exit(1)
    answers = os.path.join(root, "judge.json")
    if os.path.exists(answers):
        for word, answer in json.load(open(answers)).items():
            if word in json.dumps(request["content"]):
                print(answer)
                sys.exit(1)
    sys.exit(0)
with open(os.path.join(root, "detector.json")) as labels:
    labels = json.load(labels)
def strings(value):
    if isinstance(value, str):
        return value.splitlines()
    inner = value.values() if isinstance(value, dict) else value if isinstance(value, list) else []
    return [line for item in inner for line in strings(item)]
if request["kind"] == "branch":
    source = request["content"]["paths"][0]
    added = [line[1:] for line in request["content"]["diff"].splitlines() if line.startswith("+") and not line.startswith("+++")]
else:
    source, added = request["kind"], strings(request["content"])
found = 0
for number, line in enumerate(added, 1):
    for value, label in labels:
        at = line.find(value)
        while at >= 0:
            found += 1
            print(json.dumps({"source": source, "start": at, "end": at + len(value), "label": label, "plugin": "stanford", "score": 0.99, "value": value, "line": number}))
            at = line.find(value, at + 1)
print(json.dumps({"summary": {"findings": found, "sources": 1}}))
sys.exit(1 if found else 0)
"#;

/// A sealed world whose domain screens every kind with `deidentify` and `export-judge`, the
/// detector labelling the values `labels` pairs, and whose worker writes `work` to [`FILE`].
fn screened_world(name: &str, work: &str, labels: &Value) -> World {
    let world = sealed_world(name);
    let script = world.root.join("named-check.py");
    std::fs::write(&script, CHECKS).expect("the checks are written");
    std::fs::write(world.root.join("detector.json"), labels.to_string())
        .expect("the detector's labels are written");
    let path = world.graphs().join("oneharness-worker.toml");
    let config = std::fs::read_to_string(&path).expect("the domain's declaration");
    let mut config: toml::Table = config.parse().expect("the declaration parses");
    let checks: Vec<toml::Value> = ["deidentify", "export-judge"]
        .iter()
        .map(|check| {
            let command = [
                "python3".to_owned(),
                script.display().to_string(),
                (*check).to_owned(),
                world.root.display().to_string(),
            ];
            toml::Value::Table(toml::Table::from_iter([
                ("name".to_owned(), toml::Value::from(*check)),
                ("command".to_owned(), toml::Value::from(command.to_vec())),
            ]))
        })
        .collect();
    for kind in ["branch", "question", "proposal", "reply", "follow-up"] {
        config["domains"][super::DOMAIN]["export"]
            .as_table_mut()
            .expect("the domain's exports")
            .insert(kind.to_owned(), toml::Value::Array(checks.clone()));
    }
    std::fs::write(&path, config.to_string()).expect("the checks are declared");
    world.script("harness.work", work);
    world.script("harness.work-file", FILE);
    world
}

/// Run node `vaulted` until it settles; answers the origin's base commit.
fn launch(world: &World, run: &str) -> String {
    let drafting = world.pr_author_graph();
    let path = world.plan(run, &plan_of(run, vec![sealed("vaulted")]));
    let base = git(
        world,
        &world.root.join("origin.git"),
        &["rev-parse", "main"],
    );
    world
        .run_on_agentgraph(&["start", &path, "--attach", "--pr-author-graph", &drafting])
        .settled();
    base.trim().to_owned()
}

/// The keys of `value`, an object.
fn keys(value: &Value) -> BTreeSet<&str> {
    value
        .as_object()
        .unwrap_or_else(|| panic!("not an object: {value}"))
        .keys()
        .map(String::as_str)
        .collect()
}

/// `held_by` holds only the fields and the words the closed schema names.
fn assert_closed(held_by: &Value) {
    let one_of = |words: &[&str], value: &Value| {
        assert!(
            value.as_str().is_some_and(|word| words.contains(&word)),
            "{value} is outside {words:?}"
        );
    };
    for held in held_by.as_array().expect("a list of checks") {
        match held["check"].as_str() {
            Some("deidentify") => {
                assert_eq!(keys(held), BTreeSet::from(["check", "kinds"]), "{held}");
                for found in held["kinds"].as_array().expect("a list of kinds") {
                    assert_eq!(keys(found), BTreeSet::from(["count", "kind"]), "{found}");
                    one_of(&KINDS, &found["kind"]);
                    assert!(found["count"].is_u64(), "{found}");
                }
            }
            Some("export-judge") => {
                assert_eq!(
                    keys(held),
                    BTreeSet::from(["category", "check", "decision"]),
                    "{held}"
                );
                one_of(&DECISIONS, &held["decision"]);
                one_of(&CATEGORIES, &held["category"]);
            }
            _ => assert_eq!(held, &json!({"check": "other"})),
        }
    }
}

/// `event`, one a hold journalled, is of a kind a hold writes and carries only that kind's
/// fields, `held_by` on the settlement or the held send alone and closed there.
fn assert_event_closed(event: &Value) {
    let known: &[&str] = match event["kind"].as_str().expect("an event has a kind") {
        "session-opened" => &["token", "branch", "sealed"],
        "session-closed" => &["token", "sealed_bundle"],
        "node-settled" => {
            assert_closed(&event["payload"]["held_by"]);
            &[
                "base",
                "branch",
                "held_by",
                "outcome",
                "run",
                "status",
                "task_digest",
            ]
        }
        "send-held" => {
            assert_closed(&event["payload"]["held_by"]);
            let export = event["payload"]["export"].as_str().unwrap_or_default();
            assert!(SENDS.contains(&export), "{event}");
            &["export", "held_by"]
        }
        "decision-pending" => &["reference", "kind", "unblocks"],
        "scratch-retained" => &["ending", "dirs", "total_bytes"],
        "driver-exited" => &["pid", "settlement", "reason", "last_answered_command"],
        "driver-adopted" => &["adoption", "pid", "owed_until_closed"],
        // The last is the ended run's own, for each item nobody answered.
        "human-item-raised" | "human-item-answered" | "human-item-auto-resolved" => {
            let item = BTreeSet::from(ITEM);
            assert!(keys(&event["payload"]["item"]).is_subset(&item), "{event}");
            &[
                "schema_version",
                "item_id",
                "owner",
                "action",
                "item",
                "resolution",
            ]
        }
        // A person's answer to a held question's item, told to the run.
        "planner-surface-queued" => &[
            "surface",
            "kind",
            "message",
            "source",
            "blocking",
            "correlation",
        ],
        _ => panic!("no event of a hold: {event}"),
    };
    for (fields, known) in [
        (event, ENVELOPE),
        (&event["labels"], LABELS),
        (&event["payload"], known),
    ] {
        let known = BTreeSet::from_iter(known.iter().copied());
        assert!(keys(fields).is_subset(&known), "{event}");
    }
}

/// The newest hold's three records each give `held_by`, in the item's words `lines`; every
/// event the hold journalled carries only the fields its kind has; and nothing planted is
/// anywhere outside the domain.
fn assert_held(world: &World, run: &str, held_by: &Value, lines: &[&str]) {
    assert_closed(held_by);
    let journal = world.journal(run);
    let at = journal
        .iter()
        .rposition(|event| event["kind"] == "node-settled")
        .unwrap_or_else(|| panic!("nothing settled: {}", world.dump()));
    let settled = &journal[at]["payload"];
    assert_eq!(settled["held_by"], *held_by, "{settled}\n{}", world.dump());
    assert_eq!(settled["status"], "waiting", "{settled}");
    assert_eq!(settled["outcome"], "export-held", "{settled}");
    // The hold begins where its branch's session is opened for the export.
    let opened = journal[..at]
        .iter()
        .rposition(|event| event["kind"] == "session-opened" && event["payload"]["sealed"] == true)
        .unwrap_or_else(|| panic!("no export was opened: {}", world.dump()));
    for event in &journal[opened..] {
        assert_event_closed(event);
    }

    let held = std::fs::read_to_string(world.run_file(run, "sealed/vaulted.held.json"))
        .expect("the held branch is recorded");
    let held: Value = serde_json::from_str(&held).expect("the record is JSON");
    assert_eq!(held["held_by"], *held_by);
    assert_eq!(
        keys(&held),
        BTreeSet::from(["bundle", "domain", "held_by", "history_ids"])
    );

    let items = sealed_items(world);
    let body = items.last().expect("the item was raised")["item"]["body"]
        .as_str()
        .expect("the item has a body")
        .to_owned();
    let body: Vec<&str> = body.lines().collect();
    assert_eq!(
        body[..4],
        [
            "node: vaulted",
            "domain: vault",
            "kind: branch",
            "verdict: fail"
        ]
    );
    assert!(body[4].starts_with("sealed history ids: "), "{body:?}");
    assert_eq!(body[5..body.len() - 2], *lines, "{body:?}");

    for outside in [run, "human-items"] {
        let dir = world.run_file(outside, ".");
        for planted in PLANTED {
            assert_eq!(holding_in_any_case(&dir, planted), Vec::<String>::new());
        }
    }
}

/// Every file under `dir` holding `needle` in any case, by its content or its name.
fn holding_in_any_case(dir: &Path, needle: &str) -> Vec<String> {
    let needle = needle.to_lowercase();
    let mut found = Vec::new();
    for entry in std::fs::read_dir(dir).expect("a directory to search") {
        let entry = entry.expect("an entry");
        let path = entry.path();
        if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            found.extend(holding_in_any_case(&path, &needle));
            continue;
        }
        let text = std::fs::read(&path).unwrap_or_default();
        if String::from_utf8_lossy(&text)
            .to_lowercase()
            .contains(&needle)
            || entry
                .file_name()
                .to_string_lossy()
                .to_lowercase()
                .contains(&needle)
        {
            found.push(path.display().to_string());
        }
    }
    found
}

/// A branch the detector holds: each record names `deidentify` and counts each kind it
/// found, a label the detector has no such kind for counted as `other`.
#[cfg(unix)]
#[test]
fn a_branch_deidentify_holds_names_the_check_and_each_kind_it_found() {
    let run = "sealed-by-detector";
    let world = screened_world(
        run,
        &format!("{NAME} called\n{NAME}, {SSN}\nsee {CONVERSATION}"),
        // The last label is one no detector ships, and quotes the value it labels.
        &json!([
            [NAME, "PATIENT"],
            [SSN, "SSN"],
            [CONVERSATION, format!("ID {CONVERSATION}")]
        ]),
    );
    let base = launch(&world, run);
    assert_held(
        &world,
        run,
        &json!([{"check": "deidentify", "kinds": [
            {"kind": "SSN", "count": 1},
            {"kind": "PATIENT", "count": 2},
            {"kind": "other", "count": 1},
        ]}]),
        &["held by: deidentify; kinds: SSN 1, PATIENT 2, other 1"],
    );
    let origin = world.root.join("origin.git");
    assert_eq!(git(&world, &origin, &["rev-parse", "main"]).trim(), base);
}

/// A branch the export judge holds: each record gives its decision and category and none
/// of its reasoning. Exported again with both checks failing and the judge answering in its
/// own words, each record names both and gives the judge's answer as `other`; and again
/// with neither check able to report, each names both and says nothing was reported.
#[cfg(unix)]
#[test]
fn a_branch_the_export_judge_holds_gives_its_decision_and_category_alone() {
    let run = "sealed-by-judge";
    let world = screened_world(
        run,
        &format!("{NAME} {SSN} asked about a rash in {CONVERSATION}"),
        &json!([]),
    );
    let judge = world.root.join("judge.txt");
    let reasoning = format!("{FILE} names {NAME}, {SSN}, from {CONVERSATION}.");
    let first = json!({"decision": "uncertain", "category": "date"});
    let answer = json!({"decision": "protected", "category": "health-detail", "reason": reasoning});
    std::fs::write(&judge, format!("{first}\n{reasoning}\n{answer}\n"))
        .expect("the judge's answers");
    launch(&world, run);
    assert_held(
        &world,
        run,
        &json!([{"check": "export-judge", "decision": "protected", "category": "health-detail"}]),
        &["held by: export-judge; decision: protected; category: health-detail"],
    );

    std::fs::write(
        world.root.join("detector.json"),
        json!([[SSN, "US_SSN"]]).to_string(),
    )
    .expect("the detector now finds one");
    let answer = json!({"decision": reasoning, "category": NAME});
    std::fs::write(&judge, format!("{answer}\n")).expect("the judge's answer");
    complete_newest_item(&world);
    settled_times(&world, run, 2);
    world.until("the second item", |world| sealed_items(world).len() == 2);
    assert_held(
        &world,
        run,
        &json!([
            {"check": "deidentify", "kinds": [{"kind": "US_SSN", "count": 1}]},
            {"check": "export-judge", "decision": "other", "category": "other"},
        ]),
        &[
            "held by: deidentify; kinds: US_SSN 1",
            "held by: export-judge; decision: other; category: other",
        ],
    );

    std::fs::remove_file(world.root.join("detector.json")).expect("the detector cannot run");
    std::fs::write(&judge, &reasoning).expect("the judge gives no answer line");
    complete_newest_item(&world);
    settled_times(&world, run, 3);
    world.until("the third item", |world| sealed_items(world).len() == 3);
    assert_held(
        &world,
        run,
        &json!([
            {"check": "deidentify", "kinds": []},
            {"check": "export-judge", "decision": "unreported", "category": "unreported"},
        ]),
        &[
            "held by: deidentify; kinds: (none reported)",
            "held by: export-judge; decision: unreported; category: unreported",
        ],
    );
}

/// A branch both checks pass is published, its settlement the one it always was: no check
/// named, nothing recorded as held, no item raised.
#[cfg(unix)]
#[test]
fn a_branch_both_checks_pass_keeps_the_records_it_had() {
    let run = "sealed-by-neither";
    let world = screened_world(run, "public work", &json!([[NAME, "PATIENT"]]));
    launch(&world, run);
    assert_eq!(outcome(&world, run), json!("merged"), "{}", world.dump());
    let settled = world.events_of(run, "node-settled");
    assert_eq!(settled.len(), 1, "{settled:?}");
    assert_eq!(
        keys(&settled[0]["payload"]),
        BTreeSet::from([
            "base",
            "branch",
            "head",
            "inputs",
            "landing",
            "outcome",
            "run",
            "status",
            "task_digest",
        ]),
        "{settled:?}"
    );
    assert!(!world.run_file(run, "sealed/vaulted.held.json").exists());
    assert_eq!(sealed_items(&world), Vec::<Value>::new());
}

/// Hold node `vaulted`, whose work is kept on its branch rather than landed, once; answers
/// the world and the branch the hold names.
fn held_once(run: &str) -> (World, String) {
    let world = screened_world(run, &format!("{NAME} called"), &json!([[NAME, "PATIENT"]]));
    let path = world.plan(run, &plan_of(run, vec![kept("vaulted")]));
    world
        .run_on_agentgraph(&["start", &path, "--attach"])
        .settled();
    assert_held(
        &world,
        run,
        &json!([{"check": "deidentify", "kinds": [{"kind": "PATIENT", "count": 1}]}]),
        &["held by: deidentify; kinds: PATIENT 1"],
    );
    let branch = world.events_of(run, "node-settled")[0]["payload"]["branch"]
        .as_str()
        .expect("the held node's branch")
        .to_owned();
    (world, branch)
}

/// A sealed node whose branch is kept, never landed.
fn kept(id: &str) -> Value {
    let mut node = sealed(id);
    node["publish"] = json!("preserve");
    node
}

/// The settlement after `run`'s one hold is `node`'s, preserved: the origin carries `branch`
/// at the settled head, as the one released commit on the base, holding `work`.
fn assert_preserved(world: &World, run: &str, node: &str, branch: &str, work: &str) {
    settled_in_all(world, run, 2);
    let settled = &world.events_of(run, "node-settled")[1];
    assert_eq!(settled["labels"]["node"], node, "{settled}");
    let settled = &settled["payload"];
    assert_eq!(settled["outcome"], "preserved", "{settled}");
    assert_eq!(settled["status"], "done", "{settled}");
    assert_eq!(settled["remote"], "pushed", "{settled}");
    assert_eq!(settled["branch"], branch, "{settled}");
    let origin = world.root.join("origin.git");
    assert_eq!(
        git(world, &origin, &["rev-parse", branch]).trim(),
        settled["head"].as_str().expect("the preserved head"),
        "{settled}"
    );
    let ahead = format!("main..{branch}");
    assert_eq!(
        git(world, &origin, &["log", "--format=%s", &ahead]).trim(),
        format!("feat: ship {node}")
    );
    let file = format!("{branch}:{FILE}");
    assert_eq!(git(world, &origin, &["show", &file]).trim(), work);
}

/// Wait until `run` has journalled `times` settlements in all.
fn settled_in_all(world: &World, run: &str, times: usize) {
    world.until("the retry to settle", |world| {
        world.events_of(run, "node-settled").len() >= times
    });
}

/// A branch held once and exported again when its item is completed, both checks now passing
/// it, is preserved: the held attempt's session, still recorded unreleased on that branch
/// name, does not refuse the retry's.
#[cfg(unix)]
#[test]
fn a_held_branch_its_item_releases_is_preserved_past_the_held_attempt() {
    let run = "sealed-kept-again";
    let (world, branch) = held_once(run);
    std::fs::write(world.root.join("detector.json"), "[]").expect("the check now passes");
    complete_newest_item(&world);
    assert_preserved(&world, run, "vaulted", &branch, &format!("{NAME} called"));
}

/// A held node replaced by one pinned to its branch, whose own work both checks pass, is
/// preserved the same, and nothing of the held attempt's work crosses with it.
#[cfg(unix)]
#[test]
fn a_clean_replacement_on_a_held_branch_is_preserved_without_the_held_work() {
    let run = "sealed-kept-replaced";
    let (world, branch) = held_once(run);
    world.script("harness.work", "public work");
    let mut replacement = kept("vaulted-2");
    replacement["branch"] = json!(branch);
    let edit = json!({"version": 2, "commands": [
        {"op": "drop", "id": "vaulted", "dependents": "detach"},
        {"op": "add", "node": replacement},
    ]});
    world
        .run_with_stdin(&["reply", run], &edit.to_string())
        .exited(0);
    world.run_on_agentgraph(&["adopt", run]);
    assert_preserved(&world, run, "vaulted-2", &branch, "public work");
    for repo in ["origin.git", "service"] {
        let repo = world.root.join(repo);
        assert_eq!(objects_holding(&world, &repo, NAME), Vec::<String>::new());
    }
}

/// Another invented value the sealed worker's sends carry.
const BIRTH: &str = "1961-02-17";

/// `onefollowup`'s half of a relayed draft, as its README states it: export the draft under
/// kind `follow-up` through the released CLI, and file it on a pass alone, a fail leaving
/// only its fixed words on standard error. A draft saying `no store` fails unexported, and one
/// saying `no room` once its export has passed.
// llmlint: ignore[e2e_not_mocked] the filing command is a program the host names at launch, which this workspace neither links nor installs; the engine's relay runs it as a real process, and it exports through the released oneharness CLI into the real domain, so nothing under test is stood in for.
const FILING: &str = r#"#!/usr/bin/env python3
import json, os, subprocess, sys
root = sys.argv[0].rsplit("/", 1)[0]
title, body = sys.argv[sys.argv.index("--title") + 1], sys.stdin.read().strip() + "\n"
if "no store" in body:
    sys.exit("onefollowup: no store")
content = {"title": title, "text": body, "fields": {"node": os.environ["ONEPIPELINE_NODE_ID"]}}
exported = subprocess.run([open(os.path.join(root, "oneharness.path")).read(), "domain", "export", "--domain", os.environ["ONEHARNESS_DOMAIN"], "--kind", "follow-up", "--live-history", "--input", "-", "--json", "--config", os.environ["ONEPIPELINE_SEALED_CONFIG"]], input=json.dumps({"content": content}), capture_output=True, text=True)
if json.loads(exported.stdout)["verdict"] != "pass":
    sys.exit("onefollowup: domain export verdict: fail")
if "no room" in body:
    sys.exit("onefollowup: no room")
with open(os.path.join(root, "filed.json"), "w") as filed:
    json.dump(content, filed)
"#;

/// One send the sealed worker makes: its name, the export kind it goes through, and the
/// words it carries.
struct Send {
    name: &'static str,
    kind: &'static str,
    text: String,
}

fn send(name: &'static str, kind: &'static str, text: String) -> Send {
    Send { name, kind, text }
}

/// Run `run`'s one sealed node until its driver has exited, its worker making each of `sends`
/// through its dispatch's relay — but `direct`, sent past it — while a person answers each
/// question it asks.
fn sending(world: &World, run: &str, sends: &[Send]) {
    use std::os::unix::fs::PermissionsExt;
    let one = crate::harness::binary().display().to_string();
    let file = |name: &str, text: &str| {
        let path = world.root.join(name);
        std::fs::write(&path, text).expect("a send's file");
        path
    };
    let filing = file("filing.py", FILING);
    std::fs::set_permissions(&filing, std::fs::Permissions::from_mode(0o755))
        .expect("the filing command is executable");
    // The released CLI itself, for all the helper is named: see `oneharness-cli.rs`.
    let cli = crate::harness::double("oneharness-cli");
    file("oneharness.path", &cli.display().to_string());
    let drafting = file("drafting.py", super::reply::DRAFTING);
    let mut script = String::new();
    for Send { name, kind, text } in sends {
        let carried = match *kind {
            "reply" => {
                json!({"version": 2, "commands": [{"op": "amend", "id": "vaulted", "text": text}]})
                    .to_string()
            }
            _ => text.clone(),
        };
        let input = file(&format!("{name}.input"), &carried)
            .display()
            .to_string();
        let command = match *kind {
            _ if *name == "decline" => {
                format!("{one} decline-ruling \"$ONEPIPELINE_RUN_ID\" --ruling r-1 < '{input}'")
            }
            "question" => format!("{one} ask --timeout 100 --file '{input}'"),
            "proposal" => {
                format!("{one} surface \"$ONEPIPELINE_RUN_ID\" --kind finding '{input}'")
            }
            "reply" => format!("{one} reply \"$ONEPIPELINE_RUN_ID\" < '{input}'"),
            "follow-up" => format!(
                "python3 '{}' --title 'Split the parser' < '{input}'",
                drafting.display()
            ),
            _ => panic!("no send of kind {kind}"),
        };
        let past = if *name == "direct" {
            "env -u ONEPIPELINE_RELAY_SPOOL "
        } else {
            ""
        };
        let sent = world
            .root
            .join(format!("sent-{name}"))
            .display()
            .to_string();
        script.push_str(&format!(
            "{past}{command} > '{sent}.out' 2> '{sent}'; code=$?; cat '{sent}.out' >> '{sent}'; \
             echo \"exit $code\" >> '{sent}'; "
        ));
    }
    world.script("harness.shell", &format!("{script}true"));
    let graph = world.pr_author_graph();
    let path = world.plan(run, &plan_of(run, vec![sealed("vaulted")]));
    let mut start =
        world.agentgraph_cmd(&["start", &path, "--detach", "--pr-author-graph", &graph]);
    start.env("ONEPIPELINE_RELAY_FOLLOW_UP_DRAFT", &filing);
    world.run_on(start, "start the sealed sender").exited(0);
    let mut answered = BTreeSet::new();
    world.until("the sealed sender's run to end", |world| {
        for surface in world.queued_surfaces(run) {
            let asked = surface["correlation"]
                .as_str()
                .unwrap_or_default()
                .to_owned();
            if surface["kind"] == "planner-question" && answered.insert(asked.clone()) {
                world
                    .run_with_stdin(
                        &["reply", run, "--correlation", &asked],
                        &json!({"version": 2, "completion": false, "message": "cleared answer"})
                            .to_string(),
                    )
                    .exited(0);
            }
        }
        for item in sealed_items(world) {
            let id = item["item"]["id"].as_str().unwrap_or_default().to_owned();
            if item["item"]["kind"] == "question" && answered.insert(id.clone()) {
                world
                    .run(&["human-items", "answer", &id, "--text", "cleared answer"])
                    .exited(0);
            }
        }
        world.run_file(run, "result.json").is_file()
    });
    // The driver writes that before its last records and before it removes the run's scratch,
    // so a search of the run's directory is of a finished one only once it has exited.
    world.until_driver_exited(run);
}

/// What the send `name` printed, line by line: its standard error, its output, its exit.
fn sent(world: &World, name: &str) -> Vec<String> {
    super::sent(world, name)
        .lines()
        .map(str::to_owned)
        .collect()
}

/// A question, a proposal, a reply and a follow-up draft, each held once by `deidentify`,
/// once by `export-judge`, and a question by a judge that gives no answer line: each send's
/// result or refusal, and the item a held question or proposal raises, name the check and
/// what it found in the words a held branch's item gives them; each hold's own `send-held` on
/// the run's journal carries the same as a held branch's `held_by`; every event each hold
/// journalled carries only the fields its kind has; and nothing planted leaves the domain.
#[cfg(unix)]
#[test]
fn every_other_kind_held_names_the_check_and_what_it_found() {
    let run = "sealed-sends-held";
    let world = screened_world(run, "public work", &json!([[SSN, "SSN"], [BIRTH, "DATE"]]));
    let reasoning = format!("{FILE} names {NAME}, {SSN}, from {CONVERSATION}.");
    let answer = |decision: &str, category: &str| {
        let line = json!({"decision": decision, "category": category, "reason": reasoning});
        format!("{reasoning}\n{line}")
    };
    std::fs::write(
        world.root.join("judge.json"),
        json!({
            "first rash": answer("protected", "health-detail"),
            "second rash": answer("uncertain", "person-name"),
            "third rash": answer("protected", "contact"),
            "fourth rash": answer(&reasoning, NAME),
            "fifth rash": reasoning,
        })
        .to_string(),
    )
    .expect("the judge's answers");
    // The detector counts what each send alone carries, and the judge answers each alone.
    let found = |times: usize| {
        let values = vec![SSN; times].join(" and ");
        format!("{NAME} gave {values}, born {BIRTH}, in {CONVERSATION}, {FILE}")
    };
    let judged = |which: &str| format!("{NAME} asked of a {which} rash in {CONVERSATION}, {FILE}");
    let found_by = |kinds: &[(&str, u64)]| {
        let kinds: Vec<Value> = kinds
            .iter()
            .map(|(kind, count)| json!({"kind": kind, "count": count}))
            .collect();
        json!([{"check": "deidentify", "kinds": kinds}])
    };
    let judged_by = |decision: &str, category: &str| json!([{"check": "export-judge", "decision": decision, "category": category}]);
    let cases = [
        (
            send("ask-found", "question", found(1)),
            "held by: deidentify; kinds: SSN 1, DATE 1",
            found_by(&[("SSN", 1), ("DATE", 1)]),
        ),
        (
            send("ask-judged", "question", judged("first")),
            "held by: export-judge; decision: protected; category: health-detail",
            judged_by("protected", "health-detail"),
        ),
        (
            send("ask-unreported", "question", judged("fifth")),
            "held by: export-judge; decision: unreported; category: unreported",
            judged_by("unreported", "unreported"),
        ),
        (
            send("surface-found", "proposal", found(2)),
            "held by: deidentify; kinds: SSN 2, DATE 1",
            found_by(&[("SSN", 2), ("DATE", 1)]),
        ),
        (
            send("surface-judged", "proposal", judged("second")),
            "held by: export-judge; decision: uncertain; category: person-name",
            judged_by("uncertain", "person-name"),
        ),
        (
            send("reply-found", "reply", found(3)),
            "held by: deidentify; kinds: SSN 3, DATE 1",
            found_by(&[("SSN", 3), ("DATE", 1)]),
        ),
        (
            send("reply-judged", "reply", judged("third")),
            "held by: export-judge; decision: protected; category: contact",
            judged_by("protected", "contact"),
        ),
        (
            send("draft-found", "follow-up", found(4)),
            "held by: deidentify; kinds: SSN 4, DATE 1",
            found_by(&[("SSN", 4), ("DATE", 1)]),
        ),
        (
            send("draft-judged", "follow-up", judged("fourth")),
            "held by: export-judge; decision: other; category: other",
            judged_by("other", "other"),
        ),
        (
            send("decline", "proposal", found(6)),
            "held by: deidentify; kinds: SSN 6, DATE 1",
            found_by(&[("SSN", 6), ("DATE", 1)]),
        ),
        // Past the relay no human-item store is reached, so the hold is a refusal.
        (
            send("direct", "question", found(5)),
            "held by: deidentify; kinds: SSN 5, DATE 1",
            found_by(&[("SSN", 5), ("DATE", 1)]),
        ),
    ];
    let (mut sends, holds): (Vec<Send>, Vec<(&str, Value)>) = cases
        .into_iter()
        .map(|(send, line, held_by)| (send, (line, held_by)))
        .unzip();
    // Neither is held: the filing command fails before any export, or after one that passed.
    sends.push(send("draft-unfiled", "follow-up", "no store".to_owned()));
    sends.push(send("draft-unstored", "follow-up", "no room".to_owned()));
    sending(&world, run, &sends);
    assert_eq!(
        sent(&world, "draft-unfiled"),
        ["onefollowup: no store", "exit 1"]
    );
    assert_eq!(
        sent(&world, "draft-unstored"),
        ["onefollowup: no room", "exit 1"]
    );

    let items = sealed_items(&world);
    let mut raised = items.iter();
    for (Send { name, kind, .. }, (line, _)) in sends.iter().zip(&holds) {
        let said = sent(&world, name);
        let (opening, rest): (&str, &[&str]) = match (*name, *kind) {
            ("direct", _) => (
                "onepipeline: refused: the sealed send was held",
                &["exit 2"],
            ),
            (_, "question") => (
                "onepipeline: the question is held for a cleared person: human item ",
                &["cleared answer", "exit 0"],
            ),
            (_, "proposal") => ("held for a cleared person: human item ", &["exit 0"]),
            (_, "reply") => (
                "onepipeline: refused: reply export fail: nothing was appended",
                &["exit 2"],
            ),
            _ => ("onefollowup: domain export verdict: fail", &["exit 1"]),
        };
        assert!(said[0].starts_with(opening), "{name}: {said:?}");
        assert_eq!(said[1], *line, "{name}: {said:?}");
        assert_eq!(said[2..], *rest, "{name}: {said:?}");
        for planted in PLANTED.iter().chain([&BIRTH]) {
            let said = said.join("\n").to_lowercase();
            assert!(!said.contains(&planted.to_lowercase()), "{name}: {said}");
        }
        if *name == "direct" || !["question", "proposal"].contains(kind) {
            continue;
        }
        let item = &raised.next().expect("the hold raised its item")["item"];
        let id = item["id"].as_str().expect("the item's id");
        assert!(said[0].ends_with(id), "{name}: {said:?}");
        let body: Vec<&str> = item["body"].as_str().expect("a body").lines().collect();
        assert_eq!(
            body[..4],
            [
                "node: vaulted",
                "domain: vault",
                &format!("kind: {kind}"),
                "verdict: fail"
            ]
        );
        assert!(body[4].starts_with("sealed history ids: "), "{body:?}");
        assert_eq!(body[5..body.len() - 2], [*line], "{name}: {body:?}");
    }
    assert_eq!(raised.next(), None, "a refused send raised an item");
    assert!(!world.root.join("filed.json").exists());

    let raised = std::fs::read_to_string(world.run_file("human-items", "events.ndjson"))
        .expect("the human-item journal");
    let raised: Vec<Value> = raised
        .lines()
        .map(|line| serde_json::from_str(line).expect("an event"))
        .collect();
    let raises = raised
        .iter()
        .filter(|event| event["kind"] == "human-item-raised");
    assert_eq!(raises.count(), items.len(), "{raised:#?}");
    let journal = world.journal(run);
    // The worker makes one send after another, so the journal holds their holds in order.
    let mut journalled = journal.iter().filter(|event| event["kind"] == "send-held");
    for (Send { name, kind, .. }, (_, held_by)) in sends.iter().zip(&holds) {
        let event = journalled
            .next()
            .unwrap_or_else(|| panic!("{name}'s hold is not on the journal: {}", world.dump()));
        assert_eq!(
            event["payload"],
            json!({"export": kind, "held_by": held_by}),
            "{name}"
        );
        assert_eq!(
            event["labels"],
            json!({"run_id": run, "node": "vaulted"}),
            "{name}"
        );
    }
    assert_eq!(
        journalled.next(),
        None,
        "a send no check held is journalled"
    );
    let during = journal
        .iter()
        .filter(|event| event["source"] == "pipeline")
        .skip_while(|event| event["kind"] != "node-dispatched")
        .skip(1)
        .take_while(|event| event["kind"] != "node-settled");
    for event in raised.iter().chain(during) {
        assert_event_closed(event);
    }
    for planted in PLANTED.iter().chain([&BIRTH]) {
        assert_eq!(
            holding_in_any_case(&world.run_file("", "."), planted),
            Vec::<String>::new()
        );
    }
}

/// A domain declaring no `follow-up` check holds every draft: the hold is journalled as any
/// other, naming no check, and the relay answers with the filing command's own words alone.
#[cfg(unix)]
#[test]
fn a_draft_no_check_is_declared_for_is_held_and_journalled_naming_none() {
    let run = "sealed-draft-unchecked";
    let world = screened_world(run, "public work", &json!([]));
    let path = world.graphs().join("oneharness-worker.toml");
    let config = std::fs::read_to_string(&path).expect("the domain's declaration");
    let mut config: toml::Table = config.parse().expect("the declaration parses");
    config["domains"][super::DOMAIN]["export"]
        .as_table_mut()
        .expect("the domain's exports")
        .remove("follow-up")
        .expect("the draft's checks");
    std::fs::write(&path, config.to_string()).expect("the declaration is written");
    let draft = format!("{NAME} wrote {FILE} in {CONVERSATION}");
    sending(&world, run, &[send("draft", "follow-up", draft)]);

    assert_eq!(
        sent(&world, "draft"),
        ["onefollowup: domain export verdict: fail", "exit 1"]
    );
    assert!(!world.root.join("filed.json").exists());
    let held = world.events_of(run, "send-held");
    assert_eq!(held.len(), 1, "{held:?}");
    assert_eq!(held[0]["payload"], json!({"export": "follow-up"}));
    assert_eq!(held[0]["labels"], json!({"run_id": run, "node": "vaulted"}));
    for planted in PLANTED {
        assert_eq!(
            holding_in_any_case(&world.run_file("", "."), planted),
            Vec::<String>::new()
        );
    }
}

/// A question, a proposal, a reply and a follow-up draft both checks pass each leave as they
/// always did: the question and the finding are queued with their domain and no other field,
/// the reply is appended, the draft is filed, and no item is raised nor any check named.
#[cfg(unix)]
#[test]
fn every_other_kind_both_checks_pass_keeps_the_records_it_had() {
    let run = "sealed-sends-passed";
    let world = screened_world(run, "public work", &json!([[SSN, "SSN"]]));
    let text = |name: &str| format!("the public words of {name}");
    let sends = [
        ("ask-clean", "question"),
        ("surface-clean", "proposal"),
        ("reply-clean", "reply"),
        ("draft-clean", "follow-up"),
    ]
    .map(|(name, kind)| send(name, kind, text(name)));
    sending(&world, run, &sends);

    for Send { name, .. } in &sends {
        let said = sent(&world, name);
        assert_eq!(said.last().map(String::as_str), Some("exit 0"), "{said:?}");
        assert!(!said.join("\n").contains("held"), "{name}: {said:?}");
    }
    assert_eq!(sent(&world, "draft-clean"), ["exit 0"]);
    let queued = world.queued_surfaces(run);
    let surface = |kind: &str| {
        queued
            .iter()
            .find(|surface| surface["kind"] == kind)
            .unwrap_or_else(|| panic!("no {kind}: {queued:?}"))
    };
    let known = [
        "event",
        "id",
        "kind",
        "message",
        "source",
        "blocking",
        "queued_at",
        "domain",
    ];
    let asked = ["asker", "correlation", "workstream"];
    for (kind, name, more) in [
        ("planner-question", "ask-clean", &asked[..]),
        ("finding", "surface-clean", &[]),
    ] {
        let surface = surface(kind);
        assert_eq!(surface["message"], text(name), "{surface}");
        assert_eq!(surface["domain"], super::DOMAIN, "{surface}");
        let fields = known.iter().chain(more).copied();
        assert_eq!(keys(surface), BTreeSet::from_iter(fields), "{surface}");
    }
    let edits = world.events_of(run, "edit-committed");
    assert_eq!(edits.len(), 1, "{edits:?}");
    assert_eq!(
        edits[0]["payload"]["command"],
        json!({"op": "amend", "id": "vaulted", "text": text("reply-clean")})
    );
    let filed = std::fs::read_to_string(world.root.join("filed.json")).expect("the draft is filed");
    assert!(filed.contains(&text("draft-clean")), "{filed}");
    let runs = world.run_file("", ".");
    assert_eq!(sealed_items(&world), Vec::<Value>::new());
    assert_eq!(world.events_of(run, "send-held"), Vec::<Value>::new());
    assert_eq!(holding_in_any_case(&runs, "held_by"), Vec::<String>::new());
    assert_eq!(holding_in_any_case(&runs, "held by:"), Vec::<String>::new());
}
