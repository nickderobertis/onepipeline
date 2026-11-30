//! The library call onepipeline-ui's Action items page makes for every write: a
//! person's own action, under `user` provenance and with no one acting for them.
//!
//! Its own test binary with one test, because the history directory the library
//! resolves is the process's own (`ONEHARNESS_HISTORY_DIR`), and only a process
//! holding a single test can set it without racing another test's read.

use std::path::PathBuf;

use oneharness_core::io::history::{read_user_turns, record_payload};
use onepipeline::human_items::{HumanItemAction, HumanItems};
use onepipeline::provenance::Provenance;
use serde_json::json;

const SESSION: &str = "session-uw-ui";

fn scratch() -> PathBuf {
    let root = std::env::var_os("ONEPIPELINE_NODE_SCRATCH_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join(format!("user-words-ui-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("repo/.git")).expect("a checkout");
    std::fs::create_dir_all(root.join("repo/.onepipeline")).expect("its configuration");
    std::fs::write(
        root.join("repo/.onepipeline/config.yaml"),
        "human_items:\n  enabled: true\n",
    )
    .expect("human items enabled");
    std::fs::create_dir_all(root.join("runs")).expect("a runs root");
    root
}

/// **A person's own answers on the Action items page need no proof, and become the
/// session's words.** A verified text with a choice, a choice alone, and a text the
/// session never recorded are each accepted and recorded as before — `user`, with no
/// `on_behalf_of` — and each text and label is then among the user turns of the
/// session that raised the item, labelled as `docs/contract.md`'s block says. A label
/// picked on an item another session raised reaches S through the run S launched that
/// it holds. A store that will not take the answer — one that cannot be listed, or a
/// history directory that does not resolve — leaves the answer recorded.
#[test]
fn a_persons_own_answers_through_the_library_are_recorded_as_before_and_reach_the_session() {
    let root = scratch();
    let history = root.join("history");
    std::env::set_var("ONEHARNESS_HISTORY_DIR", &history);
    record_payload(
        &history,
        "claude-code",
        json!({"session_id": SESSION, "cwd": root.join("repo"),
            "hook_event_name": "UserPromptSubmit", "prompt": "Ship the release today."})
        .to_string()
        .as_bytes(),
    )
    .expect("the session's prompt records");
    let store = HumanItems::open(root.join("runs"), &root.join("repo")).expect("the store opens");
    // A run S launched, as its launch record names it.
    std::fs::create_dir_all(root.join("runs/uirun")).expect("a run directory");
    std::fs::write(
        root.join("runs/uirun/launch.json"),
        json!({"run_id": "uirun", "project": "plans:ui", "plan": "plan.json",
            "launcher": "claude-code", "session": SESSION, "pid": 1, "host": "ui",
            "started_at": "2026-11-30T00:00:00Z", "heartbeat_interval": 1800})
        .to_string(),
    )
    .expect("a launch record");
    let raise_by = |key: &str, owner: &str, block: serde_json::Value| {
        let input = json!({
            "schema_version": 1, "dedup_key": key, "kind": "question",
            "title": format!("Decide {key}"), "body": "Which one?", "priority": "high",
            "owner": {"session": owner, "run": null, "plan": null},
            "block": block, "approval": null,
            "choices": [{"id": "c1", "title": format!("Picked for {key}"), "description": "The one way."}]
        });
        store
            .apply(HumanItemAction::Raise(
                serde_json::from_value(input).expect("an item input"),
            ))
            .expect("the item raises")
            .item
            .item
            .id
    };
    let raise = |key: &str| raise_by(key, SESSION, json!({"scope": "nothing"}));
    let answers = [
        (raise("ui-both"), Some("c1"), Some("Ship the release")),
        (raise("ui-choice"), Some("c1"), None),
        (
            raise("ui-unrecorded"),
            None,
            Some("Words the session never held."),
        ),
        (
            raise_by(
                "ui-holds-run",
                "session-uw-ui-t",
                json!({"scope": "work", "run": "uirun", "node": "after"}),
            ),
            Some("c1"),
            None,
        ),
    ];
    for (id, choice, text) in &answers {
        let receipt = store
            .apply(HumanItemAction::Answer {
                id: id.clone(),
                choice: choice.map(str::to_owned),
                text: text.map(str::to_owned),
                actor: "ui:operator".into(),
                on_behalf_of: None,
                provenance: Provenance::User,
            })
            .expect("a person's own answer is accepted");
        let resolution = receipt.item.item.resolution.expect("answered");
        assert_eq!(resolution.provenance, Provenance::User);
        assert_eq!(resolution.on_behalf_of, None);
        assert_eq!(resolution.choice.as_deref(), *choice);
        assert_eq!(resolution.text.as_deref(), *text);
    }
    let recorded = read_user_turns(&history, SESSION).expect("the store reads");
    let turns: Vec<&str> = recorded.iter().map(|turn| turn.text.as_str()).collect();
    assert_eq!(
        turns,
        [
            "Ship the release today.",
            "Ship the release",
            "Picked for ui-both",
            "Picked for ui-choice",
            "Words the session never held.",
            "Picked for ui-holds-run",
        ]
    );

    // The labels each half is written with are the contract block's, item id and all.
    let contract = include_str!("../docs/contract.md");
    let start = contract
        .find("```json\n{\n  \"onepipeline.user_words\"")
        .expect("the contract's user's-words block");
    let body = &contract[start + "```json\n".len()..];
    let block: serde_json::Value =
        serde_json::from_str(&body[..body.find("```").expect("the block closes")])
            .expect("the block is JSON");
    let labels = block["answer_labels"]
        .as_object()
        .expect("the block's labels");
    let halves = labels["onepipeline.answer"].as_array().expect("its halves");
    for (turn, half) in recorded[1..3].iter().zip(halves) {
        let written = serde_json::to_value(&turn.labels).expect("labels serialize");
        let keys: std::collections::BTreeSet<&String> =
            written.as_object().expect("a map").keys().collect();
        assert_eq!(
            keys,
            labels.keys().collect::<std::collections::BTreeSet<_>>(),
            "{written}"
        );
        assert_eq!(
            written["onepipeline.item"],
            json!(answers[0].0),
            "{written}"
        );
        assert_eq!(&written["onepipeline.answer"], half, "{written}");
    }

    // A store that will not take the answer leaves it recorded and the history as it was.
    let held = recorded.len();
    let answer = |id: &str| {
        store
            .apply(HumanItemAction::Answer {
                id: id.to_owned(),
                choice: Some("c1".into()),
                text: None,
                actor: "ui:operator".into(),
                on_behalf_of: None,
                provenance: Provenance::User,
            })
            .expect("the answer is recorded")
            .item
            .item
            .state
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let unlisted = raise("ui-unlisted");
        std::fs::set_permissions(&history, std::fs::Permissions::from_mode(0o000))
            .expect("the store locks");
        let state = answer(&unlisted);
        std::fs::set_permissions(&history, std::fs::Permissions::from_mode(0o755))
            .expect("the store unlocks");
        assert_eq!(state, onepipeline::human_items::HumanItemState::Answered);
    }
    let unresolved = raise("ui-unresolved");
    let elsewhere = root.join("bad-oneharness-config");
    std::fs::create_dir_all(&elsewhere).expect("a directory");
    std::fs::write(elsewhere.join("oneharness.toml"), "this is = = not toml")
        .expect("a config that does not parse");
    let here = std::env::current_dir().expect("the working directory");
    std::env::set_current_dir(&elsewhere).expect("the working directory moves");
    let state = answer(&unresolved);
    std::env::set_current_dir(here).expect("the working directory moves back");
    assert_eq!(state, onepipeline::human_items::HumanItemState::Answered);
    assert_eq!(
        read_user_turns(&history, SESSION)
            .expect("the store reads")
            .len(),
        held
    );
    let _ = std::fs::remove_dir_all(&root);
}
