//! What a held `branch` export's records say outside the domain: the check that held it
//! and the kinds of value it found, and nothing the held material carries.
//!
//! The domain declares the two checks a real one does, `deidentify` and `export-judge`,
//! each a stand-in that prints what the real one would — `oneanonymizer`'s JSON findings,
//! and a judge's reasoning beside its decision line — quoting the invented values planted
//! in the sealed work.

use std::collections::BTreeSet;
use std::path::Path;

use serde_json::{json, Value};

use super::{
    complete_newest_item, git, outcome, sealed, sealed_items, sealed_world, settled_times,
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

/// Both stand-ins, by name. `deidentify` reports each value `<root>/detector.json` labels,
/// everywhere the export's added lines carry it; `export-judge` fails when
/// `<root>/judge.txt` stands, printing it.
const CHECKS: &str = r#"import json, os, sys
name, root = sys.argv[1], sys.argv[2]
request = json.load(sys.stdin)
if name == "export-judge":
    answer = os.path.join(root, "judge.txt")
    if os.path.exists(answer):
        print(open(answer).read())
        sys.exit(1)
    sys.exit(0)
with open(os.path.join(root, "detector.json")) as labels:
    labels = json.load(labels)
added = [line[1:] for line in request["content"]["diff"].splitlines() if line.startswith("+") and not line.startswith("+++")]
found = 0
for number, line in enumerate(added, 1):
    for value, label in labels:
        at = line.find(value)
        while at >= 0:
            found += 1
            print(json.dumps({"source": request["content"]["paths"][0], "start": at, "end": at + len(value), "label": label, "plugin": "stanford", "score": 0.99, "value": value, "line": number}))
            at = line.find(value, at + 1)
print(json.dumps({"summary": {"findings": found, "sources": 1}}))
sys.exit(1 if found else 0)
"#;

/// A sealed world whose domain screens a branch with `deidentify` and `export-judge`, the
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
    config["domains"][super::DOMAIN]["export"]["branch"] = toml::Value::Array(checks);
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
/// fields, `held_by` on the settlement alone and closed there.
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
        "decision-pending" => &["reference", "kind", "unblocks"],
        "scratch-retained" => &["ending", "dirs", "total_bytes"],
        "driver-exited" => &["pid", "settlement", "reason", "last_answered_command"],
        "driver-adopted" => &["adoption", "pid", "owed_until_closed"],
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
