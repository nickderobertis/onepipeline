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
/// session that raised the item.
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
    let raise = |key: &str| {
        let input = json!({
            "schema_version": 1, "dedup_key": key, "kind": "question",
            "title": format!("Decide {key}"), "body": "Which one?", "priority": "high",
            "owner": {"session": SESSION, "run": null, "plan": null},
            "block": {"scope": "nothing"}, "approval": null,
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
    let answers = [
        (raise("ui-both"), Some("c1"), Some("Ship the release")),
        (raise("ui-choice"), Some("c1"), None),
        (
            raise("ui-unrecorded"),
            None,
            Some("Words the session never held."),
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
    let turns: Vec<String> = read_user_turns(&history, SESSION)
        .expect("the store reads")
        .into_iter()
        .map(|turn| turn.text)
        .collect();
    assert_eq!(
        turns,
        [
            "Ship the release today.",
            "Ship the release",
            "Picked for ui-both",
            "Picked for ui-choice",
            "Words the session never held.",
        ]
    );
    let _ = std::fs::remove_dir_all(&root);
}
