//! A plan's human step that approves through a configured adapter: the compiled binary's
//! reconcile loop over a real run store and the host's human-item journal, with a command
//! step publishing the reference the human step's item approves.
//!
//! Each journey launches a command-to-human plan from a checkout whose configuration names
//! the adapters, acts on the item as a person or a manager does — `onepipeline human-items`,
//! or the library call an embedding page makes — and reads what became of the step off the
//! run's own journal. The one double is the authority: a shell script standing in for the
//! external system an adapter records an approval in, which keeps what it was asked and what
//! it recorded in files under the world's root.

// llmlint: ignore-file[e2e_not_mocked] `World` substitutes the `oneagentgraph` sibling at its
// subprocess boundary and nothing inside the crate under test, which is driven as the real
// compiled binary over real run, plan and human-item stores; `harness.rs` carries the full
// rationale. The authority script is the external system an approval adapter is configured
// to call, which is outside this crate by definition.

use std::path::{Path, PathBuf};

use crate::harness::{agent, human, plan_of, posix_script, shell_path, World};
use onepipeline::human_items::{HumanItemAction, HumanItems};
use onepipeline::provenance::Provenance;
use serde_json::{json, Value};

/// What a changed reference refuses with, as the contract words it.
const REREAD: &str = onepipeline::human_items::REREAD;

/// A file of the authority's, under the world's root.
fn authority(world: &World, name: &str) -> PathBuf {
    world.root.join("authority").join(name)
}

fn lines(path: &Path) -> Vec<String> {
    std::fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .map(str::to_owned)
        .collect()
}

/// A checkout configuring two adapters over one authority — `authority`, whose approval can
/// be undone, and `one-way`, whose cannot — for the run named `run`, and `closed`, an
/// adapter that approves nothing.
///
/// The authority holds the version it would approve in `authority/current`. Asked to approve
/// that version it records `<board_copy> <key>` once in `authority/approved`, however often
/// it is asked, and answers it; asked to approve another it records nothing and answers the
/// one it holds. Every request is kept, one line each, in `authority/requests`, beside what
/// the run and the item store had recorded when it arrived (`authority/seen`). A marker file
/// makes it refuse (`refuse`), answer nonsense (`garbage`), or end the process that asked
/// once it has recorded (`crash`); `undo-refuse` makes its undo refuse.
fn checkout(world: &World, run: &str) -> PathBuf {
    let dir = world.root.join("authority");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("current"), "v1").unwrap();
    let at = shell_path(&dir);
    let read = format!(
        "A='{at}'\nrequest=$(cat)\n\
         key=$(printf '%s' \"$request\" | sed -n 's/.*\"key\":\"\\([^\"]*\\)\".*/\\1/p')\n\
         board=$(printf '%s' \"$request\" | sed -n 's/.*\"board_copy\":\"\\([^\"]*\\)\".*/\\1/p')\n"
    );
    let approve = posix_script(
        &world.root,
        "approve",
        &format!(
            "{read}printf '%s\\n' \"$request\" >> \"$A/requests\"\n\
             printf 'attested=%s answered=%s\\n' \
             \"$(grep -c '\"human-attested\"' '{journal}' 2>/dev/null)\" \
             \"$(grep -c 'human-item-answered\\|human-item-completed' '{items}' 2>/dev/null)\" \
             >> \"$A/seen\"\n\
             if [ -f \"$A/refuse\" ]; then echo 'the authority is closed' >&2; exit 3; fi\n\
             if [ -f \"$A/garbage\" ]; then echo 'not an answer'; exit 0; fi\n\
             current=$(cat \"$A/current\")\n\
             if [ \"$key\" = \"$current\" ]; then\n\
             grep -qx \"$board $key\" \"$A/approved\" 2>/dev/null || \
             echo \"$board $key\" >> \"$A/approved\"\n\
             if [ -f \"$A/crash\" ]; then rm \"$A/crash\"; kill -9 $PPID; sleep 5; fi\n\
             fi\n\
             printf '{{\"board_copy\":\"%s\",\"key\":\"%s\"}}' \"$board\" \"$current\"",
            journal = shell_path(&world.run_file(run, "events.jsonl")),
            items = shell_path(&world.runs.join("human-items/events.ndjson")),
        ),
    );
    let undo = posix_script(
        &world.root,
        "undo",
        &format!(
            "{read}printf '%s\\n' \"$request\" >> \"$A/undone\"\n\
             if [ -f \"$A/undo-refuse\" ]; then echo 'the authority keeps it' >&2; exit 3; fi\n\
             grep -vx \"$board $key\" \"$A/approved\" > \"$A/approved.next\"\n\
             mv \"$A/approved.next\" \"$A/approved\"\n\
             printf '{{\"board_copy\":\"%s\",\"key\":\"%s\"}}' \"$board\" \"$key\""
        ),
    );
    let closed = posix_script(
        &world.root,
        "closed",
        "cat > /dev/null\necho 'this authority approves nothing' >&2\nexit 3",
    );
    let quoted = |path: &Path| serde_json::to_string(&path.to_string_lossy()).unwrap();
    let repo = world.root.join("checkout");
    std::fs::create_dir_all(repo.join(".git")).unwrap();
    std::fs::create_dir_all(repo.join(".onepipeline")).unwrap();
    std::fs::write(
        repo.join(".onepipeline/config.yaml"),
        format!(
            "human_items:\n  enabled: true\n  approval_adapters:\n    authority:\n      \
             command: [{approve}]\n      undo: [{undo}]\n    one-way:\n      command: [{approve}]\n    \
             closed:\n      command: [{closed}]\n",
            approve = quoted(&approve),
            undo = quoted(&undo),
            closed = quoted(&closed),
        ),
    )
    .unwrap();
    repo
}

/// A command step publishing `outputs`, a JSON object written verbatim.
fn publishing(world: &World, id: &str, outputs: &str) -> Value {
    let script = posix_script(
        &world.root,
        id,
        &format!("printf '%s' '{outputs}' > \"$ONEPIPELINE_STEP_OUTPUTS\""),
    );
    json!({"id": id, "kind": "command", "command": [script.display().to_string()], "deps": []})
}

/// The reference a step named `copy` publishes, as an approval quotes it.
fn reference(adapter: &str) -> Value {
    json!({"adapter": adapter, "board_copy": "${steps.copy.board}", "key": "${steps.copy.version}"})
}

/// A question after `copy` approving through `adapter` when `approve` is picked.
fn question(id: &str, adapter: &str) -> Value {
    let mut node = human(id, &["copy"]);
    let mut approval = reference(adapter);
    approval["choice"] = json!("approve");
    node["human_item"] = json!({
        "kind": "question",
        "priority": "high",
        "title": format!("Approve {id}?"),
        "body": "Read ${steps.copy.board} and decide.",
        "choices": [
            {"id": "approve", "title": "Approve", "description": "It is right as written."},
            {"id": "revise", "title": "Revise", "description": "It needs another pass."}
        ],
        "approval": approval,
    });
    node
}

/// A task after `copy` approving through `adapter` when completed.
fn task(id: &str, adapter: &str) -> Value {
    let mut node = human(id, &["copy"]);
    node["human_item"] = json!({
        "kind": "task",
        "priority": "high",
        "title": format!("Sign {id}"),
        "body": "Read ${steps.copy.board} and sign it.",
        "approval": reference(adapter),
    });
    node
}

/// The step every journey's plan starts from: it publishes board `board:doc` at `v1`.
fn copy(world: &World) -> Value {
    publishing(
        world,
        "copy",
        "{\"board\": \"board:doc\", \"version\": \"v1\"}",
    )
}

/// Launch `nodes` as the run `name` from `repo`, to where it pauses on its human step.
fn launch(world: &World, repo: &Path, name: &str, nodes: Vec<Value>) {
    let project = world.plan(name, &plan_of(name, nodes));
    world
        .run_from(repo, &["start", &project, "--attach"])
        .exited(0);
}

/// The stored record of every item standing for `node` of `run`, oldest first.
fn items_of(world: &World, repo: &Path, run: &str, node: &str) -> Vec<Value> {
    let listed = world.run_from(repo, &["human-items", "list", "--all", "--json"]);
    listed.exited(0);
    let mut closed = Vec::new();
    for state in ["answered", "completed", "dismissed"] {
        let more = world.run_from(
            repo,
            &["human-items", "list", "--all", "--state", state, "--json"],
        );
        more.exited(0);
        closed.extend(more.json().as_array().cloned().unwrap_or_default());
    }
    let mut found: Vec<Value> = listed
        .json()
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .chain(closed)
        .filter(|view| view["item"]["block"] == json!({"scope": "work", "run": run, "node": node}))
        .collect();
    found.sort_by_key(|view| view["item"]["dedup_key"].as_str().map(str::len));
    found
}

/// The one open item standing for `node`.
fn open_item(world: &World, repo: &Path, run: &str, node: &str) -> Value {
    let open: Vec<Value> = items_of(world, repo, run, node)
        .into_iter()
        .filter(|view| view["item"]["state"] == "open")
        .collect();
    assert_eq!(open.len(), 1, "{node}: {open:?}");
    open[0].clone()
}

fn id_of(view: &Value) -> String {
    view["item"]["id"].as_str().unwrap().to_owned()
}

fn show(world: &World, repo: &Path, id: &str) -> Value {
    let shown = world.run_from(repo, &["human-items", "show", id, "--json"]);
    shown.exited(0);
    shown.json()
}

fn settled(world: &World, run: &str, node: &str) -> Option<String> {
    world
        .events_of(run, "node-settled")
        .iter()
        .rev()
        .find(|event| event["labels"]["node"] == node)
        .and_then(|event| event["payload"]["status"].as_str().map(str::to_owned))
}

fn dispatched(world: &World, run: &str, node: &str) -> bool {
    world
        .events_of(run, "node-dispatched")
        .iter()
        .any(|event| event["labels"]["node"] == node)
}

fn attested(world: &World, run: &str, node: &str) -> Vec<Value> {
    world
        .events_of(run, "human-attested")
        .into_iter()
        .filter(|event| event["labels"]["node"] == node)
        .map(|event| event["payload"].clone())
        .collect()
}

/// An item verb run in the checkout as the manager session `desk`, for the user `ada`.
fn as_manager(world: &World, repo: &Path, args: &[&str]) -> crate::harness::Run {
    let mut command = world.cmd(args);
    command
        .current_dir(repo)
        .env("ONEPIPELINE_LAUNCHER_SESSION", "desk")
        .env("USER", "ada");
    world.run_on(command, &args.join(" "))
}

/// A direct `attest` of `node` is refused, naming the adapter, and settles nothing.
fn attest_is_refused(world: &World, repo: &Path, run: &str, node: &str) {
    world
        .run_from(repo, &["attest", run, node])
        .exited(2)
        .err_has(&format!("'{node}' is approved through its human item"))
        .err_has("has recorded no approval of it");
    assert!(attested(world, run, node).is_empty(), "{}", world.dump());
}

/// The item of an approval-bearing question carries the reference its command step
/// published and the adapter its plan names. Picking the named choice through `human-items
/// answer`, as a manager acting for a user, asks the adapter — with the stored reference and
/// both names — before anything records the answer or attests the step; an adapter the
/// answering host does not configure, and one that refuses, leave the item open and the step
/// waiting.
#[test]
fn the_named_choice_asks_the_adapter_before_the_answer_and_the_attestation_are_recorded() {
    let world = World::new("item-approval-answer");
    let run = "approvalanswer";
    let repo = checkout(&world, run);
    launch(
        &world,
        &repo,
        run,
        vec![
            copy(&world),
            question("approve", "authority"),
            agent("ship", &["approve"]),
        ],
    );

    let raised = open_item(&world, &repo, run, "approve");
    assert_eq!(
        raised["item"]["approval"],
        json!({"board_copy": "board:doc", "key": "v1"})
    );
    assert_eq!(
        raised["item"]["approval_action"],
        json!({"adapter": "authority", "choice": "approve"})
    );
    assert_eq!(raised["item"]["body"], "Read board:doc and decide.");
    let id = id_of(&raised);

    // Answered where the host's configuration no longer names the adapter — here, outside
    // the checkout that configures it — nothing is approved and the item stays open.
    let host = world.root.join("xdg/onepipeline");
    std::fs::create_dir_all(&host).unwrap();
    std::fs::write(host.join("config.yaml"), "human_items:\n  enabled: true\n").unwrap();
    world
        .run(&["human-items", "answer", &id, "--choice", "approve"])
        .exited(2)
        .err_has("approves through adapter authority, which is not configured")
        .err_has("nothing was approved");
    assert_eq!(show(&world, &repo, &id)["item"]["state"], "open");
    assert!(lines(&authority(&world, "requests")).is_empty());

    std::fs::write(authority(&world, "refuse"), "").unwrap();
    as_manager(
        &world,
        &repo,
        &["human-items", "answer", &id, "--choice", "approve"],
    )
    .exited(2)
    .err_has("the authority is closed")
    .err_has("the task stays open");
    assert_eq!(show(&world, &repo, &id)["item"]["state"], "open");
    std::fs::remove_file(authority(&world, "refuse")).unwrap();
    std::fs::write(authority(&world, "garbage"), "").unwrap();
    as_manager(
        &world,
        &repo,
        &["human-items", "answer", &id, "--choice", "approve"],
    )
    .exited(2)
    .err_has("something other than {board_copy,key}");
    std::fs::remove_file(authority(&world, "garbage")).unwrap();
    assert_eq!(show(&world, &repo, &id)["item"]["state"], "open");
    assert!(lines(&authority(&world, "approved")).is_empty());
    attest_is_refused(&world, &repo, run, "approve");
    assert!(!dispatched(&world, run, "ship"));

    as_manager(
        &world,
        &repo,
        &["human-items", "answer", &id, "--choice", "approve"],
    )
    .exited(0);
    let requests = lines(&authority(&world, "requests"));
    assert_eq!(requests.len(), 3, "{requests:?}");
    assert_eq!(
        serde_json::from_str::<Value>(&requests[2]).unwrap(),
        json!({"board_copy": "board:doc", "key": "v1", "actor": "session:desk",
               "on_behalf_of": "user:ada"})
    );
    assert_eq!(
        lines(&authority(&world, "seen")),
        ["attested=0 answered=0"; 3],
        "the adapter ran after an answer or an attestation was recorded"
    );
    assert_eq!(lines(&authority(&world, "approved")), ["board:doc v1"]);

    world.until_continued(run);
    assert_eq!(settled(&world, run, "ship").as_deref(), Some("done"));
    let record = attested(&world, run, "approve");
    assert_eq!(record.len(), 1, "{record:?}");
    assert_eq!(record[0]["item"]["id"], id.as_str());
    assert_eq!(record[0]["item"]["action"], "answered");
    assert_eq!(record[0]["item"]["resolution"]["choice"], "approve");
    assert_eq!(record[0]["item"]["resolution"]["on_behalf_of"], "user:ada");
}

/// The library call an embedding page makes for a person's own answer takes the same road:
/// the adapter is asked with that person as the actor and nobody behind them, and only then
/// is the answer recorded and the step attested. The same call for a task's completion asks
/// its adapter too.
#[test]
fn a_persons_own_answer_through_the_library_approves_through_the_adapter() {
    let world = World::new("item-approval-library");
    let run = "approvallibrary";
    let repo = checkout(&world, run);
    launch(
        &world,
        &repo,
        run,
        vec![
            copy(&world),
            question("approve", "authority"),
            task("sign", "one-way"),
            agent("ship", &["approve", "sign"]),
        ],
    );
    let question = id_of(&open_item(&world, &repo, run, "approve"));
    let signed = open_item(&world, &repo, run, "sign");
    assert_eq!(
        signed["item"]["approval_action"],
        json!({"adapter": "one-way"})
    );

    let store = HumanItems::open(&world.runs, &repo).expect("the store opens");
    // A binding is the engine's to raise from a plan: a caller's raise naming one is refused,
    // so no caller points an item of its own at a host's adapter.
    let mut foreign = signed["item"].clone();
    for stored in [
        "id",
        "state",
        "resolution",
        "tracker",
        "created_at",
        "updated_at",
    ] {
        foreign.as_object_mut().unwrap().remove(stored);
    }
    foreign["dedup_key"] = json!("a-callers-own");
    let refused = store
        .apply(HumanItemAction::Raise(
            serde_json::from_value(foreign).expect("an input carrying a binding"),
        ))
        .expect_err("a caller's raise naming an approval is refused");
    assert!(
        format!("{refused:?}").contains("accepted only from a configured phase"),
        "{refused:?}"
    );
    let receipt = store
        .apply(HumanItemAction::Answer {
            id: question.clone(),
            choice: Some("approve".into()),
            text: None,
            actor: "ui:operator".into(),
            on_behalf_of: None,
            provenance: Provenance::User,
        })
        .expect("the named choice is recorded once the adapter approved");
    assert_eq!(
        receipt.item.item.state,
        onepipeline::human_items::HumanItemState::Answered
    );
    store
        .apply(HumanItemAction::Complete {
            id: id_of(&signed),
            actor: "ui:operator".into(),
            on_behalf_of: None,
            provenance: Provenance::User,
        })
        .expect("the completion is recorded once the adapter approved");

    let requests = lines(&authority(&world, "requests"));
    assert_eq!(requests.len(), 2, "{requests:?}");
    for request in &requests {
        assert_eq!(
            serde_json::from_str::<Value>(request).unwrap(),
            json!({"board_copy": "board:doc", "key": "v1", "actor": "ui:operator",
                   "on_behalf_of": null})
        );
    }
    let seen = lines(&authority(&world, "seen"));
    assert_eq!(seen[0], "attested=0 answered=0");
    // The second request arrived after the first answer was recorded, and says so.
    assert!(seen[1].ends_with("answered=1"), "{seen:?}");
    world.until_continued(run);
    assert_eq!(settled(&world, run, "ship").as_deref(), Some("done"));
    assert_eq!(attested(&world, run, "approve").len(), 1);
    assert_eq!(
        attested(&world, run, "sign")[0]["item"]["action"],
        "completed"
    );
}

/// Another choice, or a person's own words, is a request for revision: it is recorded, the
/// adapter is never asked, and the step neither attests nor can be attested directly. Such
/// an answer reopens with no undo, and the named choice then approves — through a batch as
/// through a single answer, where the one entry its adapter refuses is refused alone.
#[test]
fn only_the_named_choice_approves_and_a_revision_request_reopens_to_be_approved() {
    let world = World::new("item-approval-revision");
    let run = "approvalrevision";
    let repo = checkout(&world, run);
    launch(
        &world,
        &repo,
        run,
        vec![
            copy(&world),
            question("chosen", "authority"),
            question("worded", "authority"),
            question("shut", "closed"),
            agent("after-chosen", &["chosen"]),
            agent("after-worded", &["worded"]),
            agent("after-shut", &["shut"]),
        ],
    );
    let chosen = id_of(&open_item(&world, &repo, run, "chosen"));
    let worded = id_of(&open_item(&world, &repo, run, "worded"));
    let shut = id_of(&open_item(&world, &repo, run, "shut"));

    let revised = as_manager(
        &world,
        &repo,
        &["human-items", "answer", &chosen, "--choice", "revise"],
    );
    revised.exited(0);
    // Nothing is asked of the run on its behalf: no attestation is offered and refused.
    assert!(
        !revised.stderr.contains("was not released"),
        "{}",
        revised.stderr
    );
    as_manager(
        &world,
        &repo,
        &[
            "human-items",
            "answer",
            &worded,
            "--text",
            "Approve, I suppose.",
        ],
    )
    .exited(0);
    assert!(lines(&authority(&world, "requests")).is_empty());
    for (id, node) in [(&chosen, "chosen"), (&worded, "worded")] {
        let shown = show(&world, &repo, id);
        assert_eq!(shown["item"]["state"], "answered", "{shown}");
        assert_eq!(
            shown["reopen"],
            json!({"available": true, "reason": null}),
            "{shown}"
        );
        attest_is_refused(&world, &repo, run, node);
    }

    for id in [&chosen, &worded] {
        let reopened = as_manager(&world, &repo, &["human-items", "reopen", id]);
        reopened.exited(0);
        assert_eq!(reopened.json()["item"]["item"]["state"], "open");
        assert_eq!(
            reopened.json()["item"]["item"]["approval_action"],
            json!({"adapter": "authority", "choice": "approve"})
        );
    }
    assert!(lines(&authority(&world, "undone")).is_empty());

    // One batch of three approvals: the adapter of the first refuses it, so that entry is
    // refused alone and stays open, and the two the authority approves are recorded.
    let batch = world.root.join("batch.json");
    std::fs::write(
        &batch,
        json!({"answers": [{"id": shut, "choice": "approve"},
                           {"id": chosen, "choice": "approve"},
                           {"id": worded, "choice": "approve", "text": "Now it is right."}]})
        .to_string(),
    )
    .unwrap();
    let answered = as_manager(
        &world,
        &repo,
        &[
            "human-items",
            "answer-batch",
            "--input",
            batch.to_str().unwrap(),
        ],
    );
    let receipt = answered.json();
    let recorded: Vec<&str> = receipt["answered"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| entry["item"]["item"]["id"].as_str().unwrap())
        .collect();
    assert_eq!(recorded, [chosen.as_str(), worded.as_str()], "{receipt}");
    assert_eq!(receipt["refused"].as_array().map(Vec::len), Some(1));
    assert_eq!(receipt["refused"][0]["id"], shut.as_str());
    assert!(
        receipt["refused"][0]["refusal"]["reason"]
            .as_str()
            .unwrap()
            .contains("this authority approves nothing"),
        "{receipt}"
    );
    assert_eq!(show(&world, &repo, &shut)["item"]["state"], "open");
    assert_eq!(lines(&authority(&world, "requests")).len(), 2);
    world.until(
        "both approved steps to release what follows them",
        |world| {
            ["after-chosen", "after-worded"]
                .iter()
                .all(|node| settled(world, run, node).as_deref() == Some("done"))
        },
    );
    assert_eq!(
        attested(&world, run, "worded")[0]["item"]["resolution"]["text"],
        "Now it is right."
    );
    assert!(attested(&world, run, "shut").is_empty());
    assert!(!dispatched(&world, run, "after-shut"));
}

/// A reference the authority has moved past replaces the item instead of approving it —
/// here as one entry of a batch, whose other entry is recorded all the same: the
/// obsolete item is dismissed, its replacement carries the version the authority holds with
/// the same owner, hold, choices and adapter, and the step is neither attested nor dropped.
/// A driver that adopts the run afterwards still holds the step on the replacement, and
/// approving the replacement asks the same adapter about the new version.
#[test]
fn a_changed_reference_replaces_the_item_and_the_replacement_approves_after_a_restart() {
    let world = World::new("item-approval-replaced");
    let run = "approvalreplaced";
    let repo = checkout(&world, run);
    launch(
        &world,
        &repo,
        run,
        vec![
            copy(&world),
            question("approve", "authority"),
            agent("ship", &["approve"]),
            {
                let mut plain = human("plain", &[]);
                plain["human_item"] = json!({"kind": "question", "priority": "low",
                    "title": "Which way?", "body": "Say which."});
                plain
            },
            agent("after-plain", &["plain"]),
        ],
    );
    let obsolete = open_item(&world, &repo, run, "approve");
    let plain = id_of(&open_item(&world, &repo, run, "plain"));
    std::fs::write(authority(&world, "current"), "v2").unwrap();

    // Through a batch: the stale approval is replaced and refused alone, and the entry
    // beside it is recorded.
    let batch = world.root.join("batch.json");
    std::fs::write(
        &batch,
        json!({"answers": [{"id": id_of(&obsolete), "choice": "approve"},
                           {"id": plain, "text": "That way."}]})
        .to_string(),
    )
    .unwrap();
    let answered = as_manager(
        &world,
        &repo,
        &[
            "human-items",
            "answer-batch",
            "--input",
            batch.to_str().unwrap(),
        ],
    );
    let receipt = answered.json();
    assert_eq!(receipt["answered"][0]["item"]["item"]["id"], plain.as_str());
    assert_eq!(
        receipt["refused"],
        json!([{"id": id_of(&obsolete),
                "refusal": {"kind": "conflict", "reason": REREAD}}]),
        "{receipt}"
    );
    assert!(lines(&authority(&world, "approved")).is_empty());
    let dismissed = show(&world, &repo, &id_of(&obsolete));
    assert_eq!(dismissed["item"]["state"], "dismissed");
    assert_eq!(dismissed["item"]["resolution"]["reason"], REREAD);

    let replacement = open_item(&world, &repo, run, "approve");
    assert_ne!(id_of(&replacement), id_of(&obsolete));
    assert_eq!(
        replacement["item"]["approval"],
        json!({"board_copy": "board:doc", "key": "v2"})
    );
    for kept in ["owner", "block", "choices", "approval_action", "kind"] {
        assert_eq!(
            replacement["item"][kept], obsolete["item"][kept],
            "the replacement's {kept}"
        );
    }
    assert_eq!(replacement["blocked"]["total"], 1, "{replacement}");
    attest_is_refused(&world, &repo, run, "approve");

    // The driver waiting on the decision is ended and another adopts the run: it reads the
    // obsolete item's dismissal and the replacement, and keeps the step waiting.
    world.paused_on_its_item_and_ended(run);
    world.run_from(&repo, &["adopt", run, "--detach"]).exited(0);
    world.paused_on_its_item_and_ended(run);
    assert!(settled(&world, run, "approve").as_deref() != Some("dropped"));
    assert!(attested(&world, run, "approve").is_empty());
    assert!(!dispatched(&world, run, "ship"));
    let held = open_item(&world, &repo, run, "approve");
    assert_eq!(id_of(&held), id_of(&replacement));
    assert_eq!(held["blocked"]["total"], 1, "{held}");

    world.run_from(&repo, &["adopt", run, "--detach"]).exited(0);
    as_manager(
        &world,
        &repo,
        &[
            "human-items",
            "answer",
            &id_of(&replacement),
            "--choice",
            "approve",
        ],
    )
    .exited(0);
    let requests = lines(&authority(&world, "requests"));
    assert_eq!(
        serde_json::from_str::<Value>(requests.last().unwrap()).unwrap()["key"],
        "v2"
    );
    assert_eq!(lines(&authority(&world, "approved")), ["board:doc v2"]);
    world.until("the approved replacement to release the step", |world| {
        settled(world, run, "ship").as_deref() == Some("done")
    });
    let record = attested(&world, run, "approve");
    assert_eq!(record.len(), 1, "{record:?}");
    assert_eq!(record[0]["item"]["id"], id_of(&replacement).as_str());
}

/// A replacement the store cannot raise — its key is already another step's item's — refuses
/// the approval and changes nothing: the item stays open, nothing is dismissed, and the step
/// keeps waiting on it.
#[test]
fn a_replacement_the_store_refuses_leaves_the_item_open_and_the_step_waiting() {
    let world = World::new("item-approval-collision");
    let run = "approvalcollision";
    let repo = checkout(&world, run);
    launch(
        &world,
        &repo,
        run,
        vec![
            copy(&world),
            question("approve", "authority"),
            // The step whose item already holds the key a replacement at `v2` would take.
            question("approve:v2", "authority"),
            agent("ship", &["approve"]),
        ],
    );
    let item = open_item(&world, &repo, run, "approve");
    std::fs::write(authority(&world, "current"), "v2").unwrap();
    as_manager(
        &world,
        &repo,
        &[
            "human-items",
            "answer",
            &id_of(&item),
            "--choice",
            "approve",
        ],
    )
    .exited(2)
    .err_has("already names item")
    .err_has("with another kind, owner or block");
    let after = open_item(&world, &repo, run, "approve");
    assert_eq!(id_of(&after), id_of(&item));
    assert_eq!(
        after["item"]["approval"],
        json!({"board_copy": "board:doc", "key": "v1"})
    );
    assert!(lines(&authority(&world, "approved")).is_empty());
    attest_is_refused(&world, &repo, run, "approve");
    assert!(!dispatched(&world, run, "ship"));
}

/// End the run's driver and record each item's approval while the run's store refuses the
/// release: the approval stands recorded with its step still unattested.
#[cfg(unix)]
fn approved_and_unattested(world: &World, repo: &Path, run: &str, resolve: &[&[&str]]) {
    use std::os::unix::fs::PermissionsExt;
    world.paused_on_its_item_and_ended(run);
    let dir = world.runs.join(run);
    let mode = std::fs::metadata(&dir).unwrap().permissions().mode();
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o500)).unwrap();
    let resolved: Vec<_> = resolve
        .iter()
        .map(|args| as_manager(world, repo, args))
        .collect();
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(mode)).unwrap();
    for run in resolved {
        run.exited(0).err_has("was not released");
    }
}

/// A direct `attest`, and a `reply` carrying one, cannot settle an approval-bearing step
/// its adapter has recorded nothing for — neither while nothing has been asked nor after the
/// adapter refused — and what depends on it never starts. Once the adapter has recorded the
/// approval and the item says so, the same `attest` settles the step, unless the item store
/// cannot be read to say so.
#[cfg(unix)]
#[test]
fn a_direct_attest_settles_an_approval_bearing_step_only_once_its_adapter_recorded_it() {
    let world = World::new("item-approval-attest");
    let run = "approvalattest";
    let repo = checkout(&world, run);
    launch(
        &world,
        &repo,
        run,
        vec![
            copy(&world),
            question("approve", "authority"),
            agent("ship", &["approve"]),
        ],
    );
    let id = id_of(&open_item(&world, &repo, run, "approve"));

    attest_is_refused(&world, &repo, run, "approve");
    let envelope = json!({"version": 4, "commands": [{"op": "attest", "ref": "approve"}]});
    let mut reply = world.cmd(&["reply", run]);
    reply.current_dir(&repo);
    world
        .run_with_stdin_on(reply, &envelope.to_string())
        .exited(2)
        .err_has("has recorded no approval of it");

    std::fs::write(authority(&world, "refuse"), "").unwrap();
    as_manager(
        &world,
        &repo,
        &["human-items", "answer", &id, "--choice", "approve"],
    )
    .exited(2);
    std::fs::remove_file(authority(&world, "refuse")).unwrap();
    attest_is_refused(&world, &repo, run, "approve");
    assert!(settled(&world, run, "approve").as_deref() != Some("done"));
    assert!(!dispatched(&world, run, "ship"));

    approved_and_unattested(
        &world,
        &repo,
        run,
        &[&["human-items", "answer", &id, "--choice", "approve"]],
    );
    assert_eq!(lines(&authority(&world, "approved")), ["board:doc v1"]);
    assert!(attested(&world, run, "approve").is_empty());
    // An item store that cannot be read says nothing about the approval, so nothing is
    // assumed of it.
    {
        use std::os::unix::fs::PermissionsExt;
        let store = world.runs.join("human-items");
        std::fs::set_permissions(&store, std::fs::Permissions::from_mode(0o000)).unwrap();
        let unread = world.run_from(&repo, &["attest", run, "approve"]);
        std::fs::set_permissions(&store, std::fs::Permissions::from_mode(0o755)).unwrap();
        unread.exited(2).err_has("has recorded no approval of it");
        assert!(attested(&world, run, "approve").is_empty());
    }
    world.run_from(&repo, &["attest", run, "approve"]).exited(0);
    assert_eq!(attested(&world, run, "approve").len(), 1);
    world.run_from(&repo, &["adopt", run, "--detach"]).exited(0);
    world.until("the attested step to release what follows it", |world| {
        settled(world, run, "ship").as_deref() == Some("done")
    });
}

/// While its step is still unattested, a recorded approval reopens only through its
/// adapter's undo. An undo that succeeds takes the authority's record back and reopens the
/// item, so the step is no longer attestable and the next driver leaves it waiting; an undo
/// that refuses keeps the item resolved, and the next driver attests its step. An adapter
/// declaring no undo says so before anyone tries.
#[cfg(unix)]
#[test]
fn reopening_an_unattested_approval_runs_its_undo_and_a_refused_undo_keeps_it() {
    let world = World::new("item-approval-reopen");
    let run = "approvalreopen";
    let repo = checkout(&world, run);
    launch(
        &world,
        &repo,
        run,
        vec![
            copy(&world),
            question("taken-back", "authority"),
            task("kept", "authority"),
            task("final", "one-way"),
            agent("after-taken-back", &["taken-back"]),
            agent("after-kept", &["kept"]),
        ],
    );
    let taken_back = id_of(&open_item(&world, &repo, run, "taken-back"));
    let kept = id_of(&open_item(&world, &repo, run, "kept"));
    let last = id_of(&open_item(&world, &repo, run, "final"));
    approved_and_unattested(
        &world,
        &repo,
        run,
        &[
            &["human-items", "answer", &taken_back, "--choice", "approve"],
            &["human-items", "complete", &kept],
            &["human-items", "complete", &last],
        ],
    );
    assert_eq!(lines(&authority(&world, "approved")), ["board:doc v1"]);

    let unavailable = show(&world, &repo, &last);
    assert_eq!(unavailable["reopen"]["available"], false, "{unavailable}");
    as_manager(&world, &repo, &["human-items", "reopen", &last])
        .exited(2)
        .err_has("declares no undo");

    std::fs::write(authority(&world, "undo-refuse"), "").unwrap();
    assert_eq!(
        show(&world, &repo, &kept)["reopen"],
        json!({"available": true, "reason": null})
    );
    as_manager(&world, &repo, &["human-items", "reopen", &kept])
        .exited(2)
        .err_has("the authority keeps it");
    assert_eq!(show(&world, &repo, &kept)["item"]["state"], "completed");
    assert_eq!(lines(&authority(&world, "approved")), ["board:doc v1"]);
    std::fs::remove_file(authority(&world, "undo-refuse")).unwrap();

    let reopened = as_manager(&world, &repo, &["human-items", "reopen", &taken_back]);
    reopened.exited(0);
    assert_eq!(reopened.json()["item"]["item"]["state"], "open");
    assert_eq!(
        reopened.json()["item"]["item"]["approval_action"],
        json!({"adapter": "authority", "choice": "approve"})
    );
    let undone = lines(&authority(&world, "undone"));
    assert_eq!(
        serde_json::from_str::<Value>(undone.last().unwrap()).unwrap(),
        json!({"board_copy": "board:doc", "key": "v1", "actor": "session:desk",
               "on_behalf_of": "user:ada"})
    );
    assert!(lines(&authority(&world, "approved")).is_empty());
    attest_is_refused(&world, &repo, run, "taken-back");

    world.run_from(&repo, &["adopt", run, "--detach"]).exited(0);
    world.until(
        "the driver to attest the approval its undo refused to take back",
        |world| settled(world, run, "after-kept").as_deref() == Some("done"),
    );
    assert_eq!(attested(&world, run, "kept").len(), 1);
    assert!(attested(&world, run, "taken-back").is_empty());
    assert!(!dispatched(&world, run, "after-taken-back"));
    assert_eq!(show(&world, &repo, &taken_back)["item"]["state"], "open");
}

/// The seam an attestation of an approval-bearing step pauses at, after the command was
/// judged against its item and before it is judged again where it is committed.
#[cfg(unix)]
const RECHECK: &str = "attest-approval-rechecked";

/// A world whose every process pauses at [`RECHECK`] while the returned directory holds a
/// file of that name, until one named `<seam>.release` stands beside it.
#[cfg(unix)]
fn pausing(name: &str) -> (World, PathBuf) {
    let world = World::new(name);
    let seam = world.root.join("failpoints");
    std::fs::create_dir_all(&seam).unwrap();
    let world = world.with_env("ONEPIPELINE_REVIEW_FAILPOINT", &seam.to_string_lossy());
    (world, seam)
}

/// Start `command` with `stdin`, and return it once it stands paused at [`RECHECK`].
#[cfg(unix)]
fn paused_at_the_recheck(
    world: &World,
    seam: &Path,
    mut command: onepipeline_testfakes::profile::process::Command,
    stdin: &str,
) -> onepipeline_testfakes::profile::process::Child {
    use onepipeline_testfakes::profile::process::Stdio;
    use std::io::Write;
    std::fs::write(seam.join(RECHECK), "").unwrap();
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("the binary starts");
    child
        .stdin
        .take()
        .unwrap()
        .write_all(stdin.as_bytes())
        .unwrap();
    world.until("the attestation to be judged a second time", |_| {
        seam.join(format!("{RECHECK}.reached")).is_file()
    });
    child
}

/// Let what stands paused at [`RECHECK`] go on, and pause nothing after it.
#[cfg(unix)]
fn resume(seam: &Path) {
    std::fs::remove_file(seam.join(RECHECK)).unwrap();
    std::fs::write(seam.join(format!("{RECHECK}.release")), "").unwrap();
}

/// An `attest` judged while the approval stood, then overtaken by a reopen whose undo took
/// that approval back, is refused where it would have been committed: the reopen and the
/// attestation are decided in one order, so the step is still waiting and nothing after it
/// starts. With nothing driving the run, the `reply` carrying the attest applies it itself.
#[cfg(unix)]
#[test]
fn a_reopen_that_overtakes_an_attest_already_judged_leaves_the_step_waiting() {
    let (world, seam) = pausing("item-approval-overtaken");
    let run = "approvalovertaken";
    let repo = checkout(&world, run);
    launch(
        &world,
        &repo,
        run,
        vec![
            copy(&world),
            question("taken-back", "authority"),
            task("kept", "authority"),
            agent("after-taken-back", &["taken-back"]),
            agent("after-kept", &["kept"]),
        ],
    );
    let taken_back = id_of(&open_item(&world, &repo, run, "taken-back"));
    let kept = id_of(&open_item(&world, &repo, run, "kept"));
    approved_and_unattested(
        &world,
        &repo,
        run,
        &[
            &["human-items", "answer", &taken_back, "--choice", "approve"],
            &["human-items", "complete", &kept],
        ],
    );

    // The attest passes its first judgement — the approval stands recorded — and pauses.
    let envelope = json!({"version": 4, "commands": [{"op": "attest", "ref": "taken-back"}]});
    let mut reply = world.cmd(&["reply", run]);
    reply.current_dir(&repo);
    let pending = paused_at_the_recheck(&world, &seam, reply, &envelope.to_string());
    assert!(attested(&world, run, "taken-back").is_empty());

    // The step is unattested, so the reopen is allowed: its undo takes the approval back.
    let reopened = as_manager(&world, &repo, &["human-items", "reopen", &taken_back]);
    reopened.exited(0);
    assert_eq!(reopened.json()["item"]["item"]["state"], "open");
    assert!(lines(&authority(&world, "approved")).is_empty());

    resume(&seam);
    let answered = pending.wait_with_output().unwrap();
    assert_eq!(
        answered.status.code(),
        Some(2),
        "{}\n{}",
        String::from_utf8_lossy(&answered.stderr),
        world.dump()
    );
    assert!(
        String::from_utf8_lossy(&answered.stderr).contains("has recorded no approval of it"),
        "{}",
        String::from_utf8_lossy(&answered.stderr)
    );
    assert!(attested(&world, run, "taken-back").is_empty());
    assert!(world
        .events_of(run, "edit-rejected")
        .iter()
        .any(|event| event["payload"]["command"]["ref"] == "taken-back"
            && event["payload"]["reason"]
                .as_str()
                .is_some_and(|reason| reason.contains("has recorded no approval of it"))));

    // The next driver attests the approval that stands, and leaves the reopened one waiting.
    world.run_from(&repo, &["adopt", run, "--detach"]).exited(0);
    world.until("the driver to attest the approval that stands", |world| {
        settled(world, run, "after-kept").as_deref() == Some("done")
    });
    assert!(attested(&world, run, "taken-back").is_empty());
    assert!(settled(&world, run, "taken-back").as_deref() != Some("done"));
    assert!(!dispatched(&world, run, "after-taken-back"));
    assert_eq!(show(&world, &repo, &taken_back)["item"]["state"], "open");
}

/// The same race against a live driver, which is what applies the attest an approval queues:
/// the driver judges the queued attest, a reopen takes the approval back before the driver
/// commits it, and the driver refuses it. The step waits, what follows it has not started,
/// and approving the reopened item again is what attests it.
#[cfg(unix)]
#[test]
fn a_driver_refuses_a_queued_attest_whose_approval_a_reopen_took_back() {
    let (world, seam) = pausing("item-approval-queued");
    let run = "approvalqueued";
    let repo = checkout(&world, run);
    launch(
        &world,
        &repo,
        run,
        vec![
            copy(&world),
            question("approve", "authority"),
            agent("ship", &["approve"]),
        ],
    );
    let id = id_of(&open_item(&world, &repo, run, "approve"));

    let args = ["human-items", "answer", &id, "--choice", "approve"];
    let mut answer = world.cmd(&args);
    answer
        .current_dir(&repo)
        .env("ONEPIPELINE_LAUNCHER_SESSION", "desk")
        .env("USER", "ada");
    let pending = paused_at_the_recheck(&world, &seam, answer, "");
    assert_eq!(lines(&authority(&world, "approved")), ["board:doc v1"]);
    assert_eq!(show(&world, &repo, &id)["item"]["state"], "answered");

    let reopened = as_manager(&world, &repo, &["human-items", "reopen", &id]);
    reopened.exited(0);
    assert_eq!(reopened.json()["item"]["item"]["state"], "open");
    assert!(lines(&authority(&world, "approved")).is_empty());

    resume(&seam);
    let answered = pending.wait_with_output().unwrap();
    assert!(
        String::from_utf8_lossy(&answered.stderr).contains("has recorded no approval of it"),
        "{:?}\n{}",
        answered,
        world.dump()
    );
    assert!(attested(&world, run, "approve").is_empty());
    assert!(settled(&world, run, "approve").as_deref() != Some("done"));
    assert!(!dispatched(&world, run, "ship"));
    assert_eq!(show(&world, &repo, &id)["item"]["state"], "open");

    as_manager(&world, &repo, &args).exited(0);
    world.until(
        "the approval given again to release what follows",
        |world| settled(world, run, "ship").as_deref() == Some("done"),
    );
    assert_eq!(attested(&world, run, "approve").len(), 1);
}

/// The process recording an approval dies after the authority recorded it and before the
/// item did: the item is still open and its step still cannot be attested directly. Asking
/// again reaches an authority that already holds the approval, which answers as it did, and
/// the answer and the attestation are then recorded — the authority holding it once.
#[cfg(unix)]
#[test]
fn an_approval_interrupted_after_the_authority_recorded_it_is_completed_by_asking_again() {
    let world = World::new("item-approval-retry");
    let run = "approvalretry";
    let repo = checkout(&world, run);
    launch(
        &world,
        &repo,
        run,
        vec![
            copy(&world),
            question("approve", "authority"),
            agent("ship", &["approve"]),
        ],
    );
    let id = id_of(&open_item(&world, &repo, run, "approve"));

    std::fs::write(authority(&world, "crash"), "").unwrap();
    let interrupted = as_manager(
        &world,
        &repo,
        &["human-items", "answer", &id, "--choice", "approve"],
    );
    assert_ne!(interrupted.code, 0, "{}", interrupted.stdout);
    assert_eq!(lines(&authority(&world, "approved")), ["board:doc v1"]);
    assert_eq!(show(&world, &repo, &id)["item"]["state"], "open");
    attest_is_refused(&world, &repo, run, "approve");
    assert!(!dispatched(&world, run, "ship"));

    as_manager(
        &world,
        &repo,
        &["human-items", "answer", &id, "--choice", "approve"],
    )
    .exited(0);
    assert_eq!(lines(&authority(&world, "requests")).len(), 2);
    assert_eq!(lines(&authority(&world, "approved")), ["board:doc v1"]);
    world.until_continued(run);
    assert_eq!(settled(&world, run, "ship").as_deref(), Some("done"));
    assert_eq!(attested(&world, run, "approve").len(), 1);
}

/// A run whose configuration enables no human items raises no item for an approval-bearing
/// step, so nothing can record its approval: a direct `attest` is refused there too, and
/// what depends on the step never starts.
#[test]
fn a_run_that_reads_no_human_items_never_attests_an_approval_bearing_step() {
    let world = World::new("item-approval-disabled");
    let run = "approvaldisabled";
    let project = world.plan(
        run,
        &plan_of(
            run,
            vec![
                copy(&world),
                question("approve", "authority"),
                agent("ship", &["approve"]),
            ],
        ),
    );
    world.run(&["start", &project, "--attach"]).exited(0);
    world
        .run(&["attest", run, "approve"])
        .exited(2)
        .err_has("'approve' is approved through its human item")
        .err_has("has recorded no approval of it");
    assert!(attested(&world, run, "approve").is_empty());
    assert!(!dispatched(&world, run, "ship"));
}

/// A plan's approval is held to its rules at load, naming the node: a blank adapter or
/// reference, a question naming no choice or one it does not offer, a task naming a choice,
/// and a reference quoting a step the node does not depend on are each refused by `plan
/// check` and by `start`, which launches nothing.
#[test]
fn a_plan_whose_approval_is_malformed_is_refused_naming_the_node() {
    let world = World::new("item-approval-refused");
    let repo = checkout(&world, "unused");
    let with = |mut node: Value, field: &str, value: Value| {
        if value.is_null() {
            node["human_item"]["approval"]
                .as_object_mut()
                .unwrap()
                .remove(field);
        } else {
            node["human_item"]["approval"][field] = value;
        }
        node
    };
    let cases = [
        (
            "blankadapter",
            with(question("ask", "authority"), "adapter", json!(" ")),
            "`approval`: `adapter` must not be blank",
        ),
        (
            "blankkey",
            with(question("ask", "authority"), "key", json!("")),
            "`approval`: `key` must not be blank",
        ),
        (
            "blankboard",
            with(question("ask", "authority"), "board_copy", json!("  ")),
            "`approval`: `board_copy` must not be blank",
        ),
        (
            "nochoice",
            with(question("ask", "authority"), "choice", Value::Null),
            "a question names the `choice` that approves",
        ),
        (
            "strangechoice",
            with(question("ask", "authority"), "choice", json!("accept")),
            "`choice` accept is not one of this node's choices",
        ),
        (
            "taskchoice",
            with(task("ask", "authority"), "choice", json!("approve")),
            "a task approves by its completion, so it names no `choice`",
        ),
        (
            "strayquote",
            with(
                question("ask", "authority"),
                "key",
                json!("${steps.elsewhere.version}"),
            ),
            "quotes step 'elsewhere', which is not one of this node's deps",
        ),
        (
            "commanded",
            with(
                question("ask", "authority"),
                "command",
                json!(["sh", "-c", "true"]),
            ),
            "unknown field `command`",
        ),
    ];
    for (name, node, refusal) in cases {
        let project = world.plan(name, &plan_of(name, vec![copy(&world), node]));
        world
            .run_from(&repo, &["plan", "check", &project])
            .exited(1)
            .out_has("ask")
            .out_has(refusal);
        world
            .run_from(&repo, &["start", &project, "--attach"])
            .exited(2)
            .err_has(refusal);
        assert!(
            !world.run_file(name, "events.jsonl").exists(),
            "{name} launched"
        );
    }
}

/// An approval whose reference cannot be filled, or whose adapter the host does not
/// configure, raises no item: an output its step never published, one it published blank,
/// and an adapter name the configuration lacks each leave the step waiting, tell the planner
/// once why, and leave the step unattestable. A literal reference needs no step at all.
#[test]
fn an_approval_with_no_reference_or_no_configured_adapter_raises_nothing_and_says_why() {
    let world = World::new("item-approval-unraised");
    let repo = checkout(&world, "unused");
    let told = |run: &str| -> Vec<String> {
        world
            .events_of(run, "planner-surface-queued")
            .into_iter()
            .filter(|event| event["payload"]["kind"] == "human-item-unraised")
            .filter_map(|event| event["payload"]["message"].as_str().map(str::to_owned))
            .collect()
    };
    for (run, outputs, adapter, why) in [
        (
            "absentoutput",
            "{\"board\": \"board:doc\"}",
            "authority",
            "`${steps.copy.version}` quotes output 'version' of step 'copy'",
        ),
        (
            "blankoutput",
            "{\"board\": \"board:doc\", \"version\": \" \"}",
            "authority",
            "its approval's `key` is blank once `${steps.copy.version}` is substituted",
        ),
        (
            "noadapter",
            "{\"board\": \"board:doc\", \"version\": \"v1\"}",
            "elsewhere",
            "its approval names adapter 'elsewhere', which this host does not configure",
        ),
    ] {
        launch(
            &world,
            &repo,
            run,
            vec![
                publishing(&world, "copy", outputs),
                question("approve", adapter),
                agent("ship", &["approve"]),
            ],
        );
        assert!(items_of(&world, &repo, run, "approve").is_empty());
        let messages = told(run);
        assert_eq!(messages.len(), 1, "{messages:?}");
        assert!(messages[0].contains(why), "{}", messages[0]);
        assert!(
            messages[0].contains("or it is dropped") && !messages[0].contains("attested"),
            "{}",
            messages[0]
        );
        attest_is_refused(&world, &repo, run, "approve");
        assert!(!dispatched(&world, run, "ship"));
    }

    let run = "literal";
    let mut node = task("sign", "authority");
    node["deps"] = json!([]);
    node["human_item"]["body"] = json!("Sign the document.");
    node["human_item"]["approval"] =
        json!({"adapter": "authority", "board_copy": "board:fixed", "key": "v1"});
    launch(&world, &repo, run, vec![node, agent("ship", &["sign"])]);
    let raised = open_item(&world, &repo, run, "sign");
    assert_eq!(
        raised["item"]["approval"],
        json!({"board_copy": "board:fixed", "key": "v1"})
    );
    as_manager(&world, &repo, &["human-items", "complete", &id_of(&raised)]).exited(0);
    assert_eq!(lines(&authority(&world, "approved")), ["board:fixed v1"]);
    world.until_continued(run);
    assert_eq!(settled(&world, run, "ship").as_deref(), Some("done"));
}

/// A question after `copy` whose plan names no approval: any answer attests its step.
fn plain_question(id: &str) -> Value {
    let mut node = question(id, "authority");
    node["human_item"]
        .as_object_mut()
        .unwrap()
        .remove("approval");
    node
}

/// A task after `copy` whose plan names no approval: completing it attests its step.
fn plain_task(id: &str) -> Value {
    let mut node = task(id, "authority");
    node["human_item"]
        .as_object_mut()
        .unwrap()
        .remove("approval");
    node
}

/// What the store journalled of item `id` as `kind`.
fn item_events(world: &World, id: &str, kind: &str) -> Vec<Value> {
    lines(&world.runs.join("human-items/events.ndjson"))
        .iter()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .filter(|event| event["kind"] == kind && event["payload"]["item_id"] == id)
        .collect()
}

/// The reopen availability every view and receipt carries when reopen would succeed.
fn reopenable() -> Value {
    json!({"available": true, "reason": null})
}

/// The authority's record of the approval each journey's `copy` step publishes.
const RECORDED: &str = "board:doc v1";

/// The undo's standard input for the stored version, as the manager session `desk` acting
/// for `ada` sends it.
fn undo_input() -> Value {
    json!({"board_copy": "board:doc", "key": "v1", "actor": "session:desk",
           "on_behalf_of": "user:ada"})
}

/// Reopen `id` as the manager, and show that it ran the adapter's undo exactly once with the
/// stored input, returned the item to open with its resolution cleared and journalled one
/// `human-item-reopened`, and left `node`'s attestation as it stood.
fn reopens_keeping_the_attestation(world: &World, repo: &Path, run: &str, id: &str, node: &str) {
    let undone = lines(&authority(world, "undone")).len();
    let reopened_before = item_events(world, id, "human-item-reopened").len();
    let settlements = |world: &World| {
        world
            .events_of(run, "node-settled")
            .into_iter()
            .filter(|event| event["labels"]["node"] == node)
            .count()
    };
    let settled_before = settlements(world);
    let reopened = as_manager(world, repo, &["human-items", "reopen", id]);
    reopened.exited(0);
    let receipt = reopened.json();
    assert_eq!(receipt["item"]["item"]["state"], "open", "{receipt}");
    assert_eq!(receipt["item"]["item"]["resolution"], Value::Null);
    assert_eq!(
        receipt["item"]["reopen"]["reason"],
        "the item is open, so there is nothing to reopen"
    );
    let calls = lines(&authority(world, "undone"));
    assert_eq!(calls.len(), undone + 1, "{calls:?}");
    assert_eq!(
        serde_json::from_str::<Value>(calls.last().unwrap()).unwrap(),
        undo_input()
    );
    assert_eq!(
        item_events(world, id, "human-item-reopened").len(),
        reopened_before + 1
    );
    assert_eq!(attested(world, run, node).len(), 1, "{}", world.dump());
    assert_eq!(settlements(world), settled_before);
}

/// An approval answered through `human-items answer --choice approve` and a task completed
/// through `human-items complete`, both attested in a run that is still running: each
/// receipt and each later view offers reopen, and reopen withdraws the approval through the
/// adapter's undo — once, with the stored input — and returns the item to open, while the
/// step stays attested and no attestation is taken back or added. A refused undo keeps the
/// task completed and says why. A live driver passing over the reopened items leaves them
/// open; approving each again asks the adapter again and records it, and the run's journal
/// still holds exactly one `human-attested` per step. Dismissing a reopened approval instead
/// sends the run nothing either: its attested step stays as it was. An answered question
/// whose plan names no approval is still refused.
#[test]
fn an_attested_approval_reopens_through_its_undo_and_approving_it_again_attests_nothing_more() {
    let world = World::new("item-approval-attested-reopen");
    let run = "approvalattestedreopen";
    let repo = checkout(&world, run);
    launch(
        &world,
        &repo,
        run,
        vec![
            copy(&world),
            question("approve", "authority"),
            task("sign", "authority"),
            task("withdrawn", "authority"),
            plain_question("plain"),
            plain_task("hold"),
            agent("ship", &["approve", "sign", "withdrawn", "plain", "hold"]),
        ],
    );
    let question = id_of(&open_item(&world, &repo, run, "approve"));
    let signed = id_of(&open_item(&world, &repo, run, "sign"));
    let withdrawn = id_of(&open_item(&world, &repo, run, "withdrawn"));
    let plain = id_of(&open_item(&world, &repo, run, "plain"));
    let hold = id_of(&open_item(&world, &repo, run, "hold"));

    let answered = as_manager(
        &world,
        &repo,
        &["human-items", "answer", &question, "--choice", "approve"],
    );
    answered.exited(0);
    assert_eq!(answered.json()["item"]["reopen"], reopenable());
    let completed = as_manager(&world, &repo, &["human-items", "complete", &signed]);
    completed.exited(0);
    assert_eq!(completed.json()["item"]["reopen"], reopenable());
    as_manager(&world, &repo, &["human-items", "complete", &withdrawn]).exited(0);
    world.until("the approvals to attest their steps", |world| {
        ["approve", "sign", "withdrawn"]
            .iter()
            .all(|node| attested(world, run, node).len() == 1)
    });
    for id in [&question, &signed] {
        assert_eq!(show(&world, &repo, id)["reopen"], reopenable());
    }
    assert_eq!(lines(&authority(&world, "approved")), [RECORDED]);

    // The undo refuses: the task stays completed, its approval stands, and the reason is the
    // authority's own.
    std::fs::write(authority(&world, "undo-refuse"), "").unwrap();
    as_manager(&world, &repo, &["human-items", "reopen", &signed])
        .exited(2)
        .err_has("the authority keeps it");
    std::fs::remove_file(authority(&world, "undo-refuse")).unwrap();
    assert_eq!(show(&world, &repo, &signed)["item"]["state"], "completed");
    assert!(item_events(&world, &signed, "human-item-reopened").is_empty());
    assert_eq!(lines(&authority(&world, "approved")), [RECORDED]);

    reopens_keeping_the_attestation(&world, &repo, run, &question, "approve");
    reopens_keeping_the_attestation(&world, &repo, run, &signed, "sign");
    reopens_keeping_the_attestation(&world, &repo, run, &withdrawn, "withdrawn");
    assert!(lines(&authority(&world, "approved")).is_empty());

    // Dismissed rather than approved again: the step its first approval attested is not
    // dropped, and nothing is sent to the run to refuse.
    let edits = |world: &World| {
        [
            "node-settled",
            "command-accepted",
            "edit-committed",
            "edit-rejected",
        ]
        .map(|kind| world.events_of(run, kind).len())
    };
    let before = edits(&world);
    let dismissed = as_manager(&world, &repo, &["human-items", "dismiss", &withdrawn]);
    dismissed.exited(0);
    assert_eq!(dismissed.json()["item"]["item"]["state"], "dismissed");
    assert_eq!(dismissed.stderr, "", "{}", world.dump());
    assert_eq!(edits(&world), before, "{}", world.dump());
    assert_eq!(attested(&world, run, "withdrawn").len(), 1);

    // Answering the plain question queues its attestation, which the live driver applies on
    // a pass that also reconciles the reopened items: they stay open.
    let plain_answer = as_manager(
        &world,
        &repo,
        &["human-items", "answer", &plain, "--choice", "approve"],
    );
    plain_answer.exited(0);
    assert_eq!(
        plain_answer.json()["item"]["reopen"],
        json!({"available": false, "reason": "an answered question cannot be reopened"})
    );
    world.until("the plain question's step to attest", |world| {
        attested(world, run, "plain").len() == 1
    });
    assert_eq!(show(&world, &repo, &plain)["reopen"]["available"], false);
    as_manager(&world, &repo, &["human-items", "reopen", &plain])
        .exited(2)
        .err_has("an answered question cannot be reopened");
    for id in [&question, &signed] {
        assert_eq!(show(&world, &repo, id)["item"]["state"], "open");
    }

    // Approved again: the adapter records again, each item is resolved, and nothing more is
    // attested.
    let requests = lines(&authority(&world, "requests")).len();
    let again = as_manager(
        &world,
        &repo,
        &["human-items", "answer", &question, "--choice", "approve"],
    );
    again.exited(0);
    assert_eq!(again.json()["item"]["item"]["state"], "answered");
    assert_eq!(again.json()["item"]["reopen"], reopenable());
    // Nothing is sent to the run to attest again, so nothing is refused there.
    assert_eq!(again.stderr, "", "{}", world.dump());
    let again = as_manager(&world, &repo, &["human-items", "complete", &signed]);
    again.exited(0);
    assert_eq!(again.json()["item"]["item"]["state"], "completed");
    assert_eq!(again.stderr, "", "{}", world.dump());
    assert_eq!(lines(&authority(&world, "requests")).len(), requests + 2);
    assert_eq!(lines(&authority(&world, "approved")), [RECORDED]);

    as_manager(&world, &repo, &["human-items", "complete", &hold]).exited(0);
    world.until_continued(run);
    // What follows every attested step ran, the withdrawn one's included.
    assert_eq!(settled(&world, run, "ship").as_deref(), Some("done"));
    for node in ["approve", "sign", "withdrawn"] {
        assert_eq!(attested(&world, run, node).len(), 1, "{node}");
    }
    assert_eq!(
        show(&world, &repo, &withdrawn)["item"]["state"],
        "dismissed"
    );
}

/// The library call an embedding page makes, with a person's own provenance: an approval
/// answered and a task completed through `HumanItems::apply` each say reopen is available,
/// reopen through the same call runs the undo once and keeps the step attested, and
/// approving again records through the adapter. A changed reference on that second approval
/// refuses it, records nothing, dismisses the item and raises its replacement, still with
/// one attestation for the step.
#[test]
fn the_library_call_reopens_an_attested_approval_and_a_changed_reference_replaces_it() {
    use onepipeline::human_items::HumanItemState;
    let world = World::new("item-approval-library-reopen");
    let run = "approvallibraryreopen";
    let repo = checkout(&world, run);
    launch(
        &world,
        &repo,
        run,
        vec![
            copy(&world),
            question("approve", "authority"),
            task("sign", "authority"),
            plain_task("hold"),
            agent("ship", &["approve", "sign", "hold"]),
        ],
    );
    let question = id_of(&open_item(&world, &repo, run, "approve"));
    let signed = id_of(&open_item(&world, &repo, run, "sign"));
    let store = HumanItems::open(&world.runs, &repo).expect("the store opens");
    let person = || ("ui:operator".to_owned(), None, Provenance::User);
    let answer = |id: &str| {
        let (actor, on_behalf_of, provenance) = person();
        store.apply(HumanItemAction::Answer {
            id: id.to_owned(),
            choice: Some("approve".into()),
            text: None,
            actor,
            on_behalf_of,
            provenance,
        })
    };
    let complete = |id: &str| {
        let (actor, on_behalf_of, provenance) = person();
        store.apply(HumanItemAction::Complete {
            id: id.to_owned(),
            actor,
            on_behalf_of,
            provenance,
        })
    };
    let reopen = |id: &str| {
        let (actor, on_behalf_of, provenance) = person();
        store.apply(HumanItemAction::Reopen {
            id: id.to_owned(),
            actor,
            on_behalf_of,
            provenance,
        })
    };

    let answered = answer(&question).expect("the approval is recorded");
    assert!(answered.item.reopen.available, "{:?}", answered.item.reopen);
    let completed = complete(&signed).expect("the completion is recorded");
    assert!(
        completed.item.reopen.available,
        "{:?}",
        completed.item.reopen
    );
    world.until("both approvals to attest their steps", |world| {
        attested(world, run, "approve").len() == 1 && attested(world, run, "sign").len() == 1
    });

    let person_undo = json!({"board_copy": "board:doc", "key": "v1", "actor": "ui:operator",
                             "on_behalf_of": null});
    for (id, node, undos) in [(&question, "approve", 1), (&signed, "sign", 2)] {
        assert_eq!(show(&world, &repo, id)["reopen"], reopenable());
        let reopened = reopen(id).expect("an attested approval reopens");
        assert_eq!(reopened.item.item.state, HumanItemState::Open);
        assert!(reopened.item.item.resolution.is_none());
        let calls = lines(&authority(&world, "undone"));
        assert_eq!(calls.len(), undos, "{calls:?}");
        assert_eq!(
            serde_json::from_str::<Value>(calls.last().unwrap()).unwrap(),
            person_undo
        );
        assert_eq!(item_events(&world, id, "human-item-reopened").len(), 1);
        assert_eq!(attested(&world, run, node).len(), 1);
    }

    let again = answer(&question).expect("the approval is recorded again");
    assert_eq!(again.item.item.state, HumanItemState::Answered);
    assert_eq!(lines(&authority(&world, "approved")), [RECORDED]);

    // The reference moved on before the task is approved again.
    std::fs::write(authority(&world, "current"), "v2").unwrap();
    let refused = complete(&signed).expect_err("a changed reference refuses the approval");
    assert!(format!("{refused:?}").contains(REREAD), "{refused:?}");
    assert_eq!(lines(&authority(&world, "approved")), [RECORDED]);
    let views = items_of(&world, &repo, run, "sign");
    assert_eq!(views.len(), 2, "{views:?}");
    assert_eq!(views[0]["item"]["state"], "dismissed");
    assert_eq!(views[1]["item"]["state"], "open");
    assert_eq!(
        views[1]["item"]["approval"],
        json!({"board_copy": "board:doc", "key": "v2"})
    );
    let replacement = id_of(&views[1]);
    complete(&replacement).expect("the replacement approves the version it names");
    assert_eq!(
        lines(&authority(&world, "approved")),
        [RECORDED, "board:doc v2"]
    );
    assert_eq!(attested(&world, run, "sign").len(), 1);

    complete(&id_of(&open_item(&world, &repo, run, "hold"))).expect("the hold completes");
    world.until_continued(run);
    assert_eq!(settled(&world, run, "ship").as_deref(), Some("done"));
    assert_eq!(attested(&world, run, "approve").len(), 1);
    assert_eq!(attested(&world, run, "sign").len(), 1);
}

/// A run that settles leaves its approvals as they were: an answered approval is not
/// dismissed by the run's end, and an approval reopened while the run was live stays open
/// through it. After the end, reopen runs the undo and approving again records through the
/// adapter, through the CLI as through the library, with no attestation added.
#[test]
fn approvals_reopen_and_approve_again_after_their_run_has_ended() {
    let world = World::new("item-approval-ended");
    let run = "approvalended";
    let repo = checkout(&world, run);
    launch(
        &world,
        &repo,
        run,
        vec![
            copy(&world),
            question("approve", "authority"),
            task("sign", "authority"),
            agent("ship", &["approve", "sign"]),
        ],
    );
    let question = id_of(&open_item(&world, &repo, run, "approve"));
    let signed = id_of(&open_item(&world, &repo, run, "sign"));
    as_manager(&world, &repo, &["human-items", "complete", &signed]).exited(0);
    world.until("the task's approval to attest its step", |world| {
        attested(world, run, "sign").len() == 1
    });
    reopens_keeping_the_attestation(&world, &repo, run, &signed, "sign");

    as_manager(
        &world,
        &repo,
        &["human-items", "answer", &question, "--choice", "approve"],
    )
    .exited(0);
    world.until_continued(run);
    assert_eq!(settled(&world, run, "ship").as_deref(), Some("done"));

    // Neither item was dismissed by the end of the run.
    assert_eq!(show(&world, &repo, &question)["item"]["state"], "answered");
    assert_eq!(show(&world, &repo, &question)["reopen"], reopenable());
    assert_eq!(show(&world, &repo, &signed)["item"]["state"], "open");
    assert!(item_events(&world, &signed, "human-item-auto-resolved").is_empty());

    reopens_keeping_the_attestation(&world, &repo, run, &question, "approve");
    let requests = lines(&authority(&world, "requests")).len();
    as_manager(
        &world,
        &repo,
        &["human-items", "answer", &question, "--choice", "approve"],
    )
    .exited(0)
    .err_lacks("attest");
    let store = HumanItems::open(&world.runs, &repo).expect("the store opens");
    store
        .apply(HumanItemAction::Complete {
            id: signed.clone(),
            actor: "ui:operator".into(),
            on_behalf_of: None,
            provenance: Provenance::User,
        })
        .expect("the reopened task is approved again after the run ended");
    assert_eq!(lines(&authority(&world, "requests")).len(), requests + 2);
    assert_eq!(lines(&authority(&world, "approved")), [RECORDED]);
    assert_eq!(show(&world, &repo, &question)["item"]["state"], "answered");
    assert_eq!(show(&world, &repo, &signed)["item"]["state"], "completed");
    assert_eq!(attested(&world, run, "approve").len(), 1);
    assert_eq!(attested(&world, run, "sign").len(), 1);
}

/// Whether reopen is offered agrees with whether it succeeds: `id`'s view, and `receipt`
/// where an action answered one, say `expected`, and reopen then succeeds exactly when they
/// say it may, refusing with the reason they gave. Answers the reopen's receipt when it
/// succeeded.
fn reopen_agrees(
    world: &World,
    repo: &Path,
    id: &str,
    receipt: Option<&Value>,
    expected: bool,
) -> Option<Value> {
    let view = show(world, repo, id)["reopen"].clone();
    assert_eq!(view["available"], expected, "{id}: {view}");
    if let Some(receipt) = receipt {
        assert_eq!(receipt["item"]["reopen"], view, "{id}: {receipt}");
    }
    let reopened = as_manager(world, repo, &["human-items", "reopen", id]);
    if expected {
        reopened.exited(0);
        Some(reopened.json())
    } else {
        reopened
            .exited(2)
            .err_has(view["reason"].as_str().expect("a refusal's reason"));
        None
    }
}

/// Every state the engine raises a run's item into, with and without an approval, its step
/// attested or not, while the run is live and after it ended: the view's and the receipt's
/// `reopen.available` is whether `reopen` succeeds.
#[test]
fn reopen_is_offered_exactly_where_it_succeeds() {
    let world = World::new("item-approval-reopen-matrix");
    let run = "approvalmatrix";
    let repo = checkout(&world, run);
    let mut nodes = vec![copy(&world), question("waiting", "authority")];
    for phase in ["live", "ended"] {
        nodes.push(question(&format!("q-{phase}"), "authority"));
        nodes.push(task(&format!("t-{phase}"), "authority"));
        nodes.push(question(&format!("rev-{phase}"), "authority"));
        nodes.push(plain_question(&format!("pq-{phase}")));
        nodes.push(plain_task(&format!("pt-{phase}")));
        nodes.push(task(&format!("ow-{phase}"), "one-way"));
    }
    launch(&world, &repo, run, nodes);
    let id = |node: &str| id_of(&open_item(&world, &repo, run, node));
    let waiting = id("waiting");
    let mut receipts = std::collections::BTreeMap::new();
    for phase in ["live", "ended"] {
        let resolve: [(String, Vec<&str>); 6] = [
            (format!("q-{phase}"), vec!["answer", "--choice", "approve"]),
            (format!("t-{phase}"), vec!["complete"]),
            (format!("rev-{phase}"), vec!["answer", "--choice", "revise"]),
            (format!("pq-{phase}"), vec!["answer", "--text", "yes"]),
            (format!("pt-{phase}"), vec!["complete"]),
            (format!("ow-{phase}"), vec!["complete"]),
        ];
        for (node, verb) in resolve {
            let item = id(&node);
            let mut args = vec!["human-items", verb[0], item.as_str()];
            args.extend(&verb[1..]);
            let resolved = as_manager(&world, &repo, &args);
            resolved.exited(0);
            receipts.insert(node, (item, resolved.json()));
        }
    }
    let attesting = ["q", "t", "pq", "pt", "ow"];
    world.until("every approval and plain answer to attest", |world| {
        ["live", "ended"].iter().all(|phase| {
            attesting
                .iter()
                .all(|kind| attested(world, run, &format!("{kind}-{phase}")).len() == 1)
        })
    });
    assert!(attested(&world, run, "rev-live").is_empty());

    // Run live: the open item, then each resolved one.
    assert!(reopen_agrees(&world, &repo, &waiting, None, false).is_none());
    let expected = [
        ("q", true),
        ("t", true),
        ("rev", true),
        ("pq", false),
        ("pt", false),
        ("ow", false),
    ];
    for (kind, available) in expected {
        let (item, receipt) = &receipts[&format!("{kind}-live")];
        let reopened = reopen_agrees(&world, &repo, item, Some(receipt), available);
        // A reopened item is open, and its own receipt says so too.
        if let Some(reopened) = reopened {
            assert!(reopen_agrees(&world, &repo, item, Some(&reopened), false).is_none());
        }
    }

    world.run_from(&repo, &["stop", run]).exited(0);
    // Run ended: what the end dismissed — the item still open on an unattested step —
    // and each resolved one.
    assert_eq!(show(&world, &repo, &waiting)["item"]["state"], "dismissed");
    assert!(reopen_agrees(&world, &repo, &waiting, None, false).is_none());
    for (kind, available) in expected {
        let (item, receipt) = &receipts[&format!("{kind}-ended")];
        let reopened = reopen_agrees(&world, &repo, item, Some(receipt), available);
        if let Some(reopened) = reopened {
            assert!(reopen_agrees(&world, &repo, item, Some(&reopened), false).is_none());
        }
    }
}
