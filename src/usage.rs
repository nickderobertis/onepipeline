//! What every GitHub request is recorded under: the requests this process makes through the
//! `onevcs` and `onetaskgraph` it links, and those of every process it launches.
//!
//! The record, the label environment and the manager session are `onevcs-usage`'s, and its
//! documentation states each; this module decides only the engine's own keys, all under
//! [`crate::agents::LABEL_PREFIX`]. Branch and repository are `onevcs`'s own labels, set where
//! it makes a request, and are never restated here.
//!
//! - **This process.** [`set_verb`] names the command line's verb once; [`driving`] adds the run,
//!   its project and its flow, and the manager session the launch recorded, once a process acts
//!   for one run; [`acting_for_run`] adds the run alone where a verb resolved one and read
//!   nothing more; [`in_flow`] the flow and the session its record holds; [`for_node`] scopes the
//!   node around work done for one.
//! - **What it launches.** [`dispatch_env`], [`command_env`] and [`flow_env`] are the variables a
//!   launched process is given, composed key-wise as `ONEHARNESS_HISTORY_LABELS` is: the pairs
//!   it would inherit, less every key under the engine's prefix, then the engine's own.
//!
//! The manager session is read from the stored record and never from this process's own
//! environment, because a run can be driven on by a process another session started.

use std::collections::BTreeMap;
use std::sync::{Mutex, PoisonError};

use crate::agents::{Stamp, LABEL_PREFIX, NODE_LABEL, PROJECT_LABEL, SCOPE_LABEL};

/// The command line's verb: `start`, `drive-run`, `flow`, `watch` and so on.
pub(crate) const VERB_LABEL: &str = "onepipeline.verb";

/// The flow a process acts for, or the flow a launched process belongs to.
pub(crate) const FLOW_LABEL: &str = "onepipeline.flow";

/// [`SCOPE_LABEL`]'s value on the requests a process driving a run makes itself.
///
/// The observer runs inside the driver and is handed its labels through this process's own
/// environment, so the driver's own requests would otherwise inherit the observer's scope.
pub(crate) const DRIVER_SCOPE: &str = "driver";

/// What this process acts for, kept whole so each change sets every label again: the
/// library's [`onevcs_usage::set_process_labels`] replaces what was set before.
#[derive(Debug, Default)]
struct Acting {
    verb: Option<&'static str>,
    run: Option<String>,
    project: Option<String>,
    flow: Option<String>,
    driving: bool,
}

static ACTING: Mutex<Acting> = Mutex::new(Acting {
    verb: None,
    run: None,
    project: None,
    flow: None,
    driving: false,
});

/// Change what this process acts for, and label its requests with the result.
fn act(change: impl FnOnce(&mut Acting)) {
    let mut acting = ACTING.lock().unwrap_or_else(PoisonError::into_inner);
    change(&mut acting);
    let mut labels: Vec<(&str, &str)> = Vec::new();
    labels.extend(acting.verb.map(|verb| (VERB_LABEL, verb)));
    labels.extend(
        acting
            .run
            .as_deref()
            .map(|run| (onevcs_usage::RUN_ID_LABEL, run)),
    );
    labels.extend(
        acting
            .project
            .as_deref()
            .map(|project| (PROJECT_LABEL, project)),
    );
    labels.extend(acting.flow.as_deref().map(|flow| (FLOW_LABEL, flow)));
    if acting.driving {
        labels.push((SCOPE_LABEL, DRIVER_SCOPE));
    }
    onevcs_usage::set_process_labels(&labels);
}

/// Name the verb this process was started for.
pub(crate) fn set_verb(command: &crate::cli::Command) {
    let verb = verb_of(command);
    act(|acting| acting.verb = Some(verb));
}

/// This process acts for `run`, of which it has read nothing more.
pub(crate) fn acting_for_run(run: &str) {
    act(|acting| acting.run = Some(run.to_owned()));
}

/// This process drives the run `record` launched: its requests carry the run, its project
/// and its flow, and are made for the session the launch recorded.
///
/// A launch that recorded no session sets none, which leaves `onevcs-usage`'s own resolution.
pub(crate) fn driving(record: &crate::ledger::LaunchRecord) {
    forget_inherited_engine_labels();
    act(|acting| {
        acting.run = Some(record.run_id.clone());
        acting.project = (!record.project.is_empty()).then(|| record.project.clone());
        acting.flow = (!record.flow.is_empty()).then(|| record.flow.clone());
        acting.driving = true;
    });
    if crate::ledger::attributed(&record.session) {
        onevcs_usage::set_process_manager_session(&record.session);
    }
}

/// Drop every inherited label under [`LABEL_PREFIX`] from this process's own environment.
///
/// What the process that started a driver was doing is not what the driver does: a stale
/// `onepipeline.node` inherited from it would otherwise label every request the driver makes,
/// beside the run's own labels, which overlay only the keys they set.
fn forget_inherited_engine_labels() {
    let Ok(text) = std::env::var(onevcs_usage::LABELS_ENV) else {
        return;
    };
    let Ok(inherited) = serde_json::from_str::<serde_json::Map<String, serde_json::Value>>(&text)
    else {
        return;
    };
    if inherited.keys().any(|key| key.starts_with(LABEL_PREFIX)) {
        let kept: serde_json::Map<String, serde_json::Value> = inherited
            .into_iter()
            .filter(|(key, _)| !key.starts_with(LABEL_PREFIX))
            .collect();
        std::env::set_var(
            onevcs_usage::LABELS_ENV,
            serde_json::Value::Object(kept).to_string(),
        );
    }
}

/// This process acts for the flow `flow`, owned by the session its record holds.
pub(crate) fn in_flow(flow: &str, session: &str) {
    act(|acting| acting.flow = Some(flow.to_owned()));
    onevcs_usage::set_process_manager_session(session);
}

/// Run `work` with every request it makes on this thread labelled with `node`.
pub(crate) fn for_node<T>(node: &str, work: impl FnOnce() -> T) -> T {
    onevcs_usage::with_labels(&[(NODE_LABEL, node)], work)
}

/// The variables a launched process is given: [`onevcs_usage::child_env`]'s — the manager
/// session among them — with the labels composed from `inherited` and `engine`.
///
/// `inherited` is the label set the process would otherwise carry, as a JSON object: the
/// dispatch-env hook's where it wrote one, else this process's own effective labels. Every
/// pair of it is kept except those under [`LABEL_PREFIX`], which are the engine's to say, so
/// a stale `onepipeline.node` is replaced and a repository's own key stands beside the
/// engine's.
///
/// `owner` is the session the stored record says owns what the process is launched for, which
/// is the manager session it is given wherever the record names one: whichever process
/// launches it, and whatever that process's own environment says.
fn composed(
    inherited: Option<&str>,
    engine: &[(&str, String)],
    owner: Option<&str>,
) -> Vec<(String, String)> {
    let inherited: BTreeMap<String, String> = match inherited {
        Some(text) => serde_json::from_str::<BTreeMap<String, serde_json::Value>>(text)
            .unwrap_or_default()
            .into_iter()
            .filter_map(|(key, value)| match value {
                serde_json::Value::String(value) => Some((key, value)),
                _ => None,
            })
            .collect(),
        None => onevcs_usage::labels(),
    };
    let mut labels: serde_json::Map<String, serde_json::Value> = inherited
        .into_iter()
        .filter(|(key, _)| !key.starts_with(LABEL_PREFIX))
        .map(|(key, value)| (key, serde_json::Value::String(value)))
        .collect();
    for (key, value) in engine {
        labels.insert((*key).to_owned(), serde_json::Value::String(value.clone()));
    }
    let mut env: Vec<(String, String)> = onevcs_usage::child_env()
        .into_iter()
        .map(|(name, value)| {
            let value = if name == onevcs_usage::LABELS_ENV {
                serde_json::Value::Object(labels.clone()).to_string()
            } else {
                value
            };
            (name.to_owned(), value)
        })
        .collect();
    if let Some(owner) = owner.filter(|owner| crate::ledger::attributed(owner)) {
        env.retain(|(name, _)| name != onevcs_usage::MANAGER_SESSION_ENV);
        env.push((
            onevcs_usage::MANAGER_SESSION_ENV.to_owned(),
            owner.to_owned(),
        ));
    }
    env
}

/// The variables for one agent dispatch — a node's, a lifecycle step's, the observer, the
/// drafting graph or the reply drafter: every pair its history stamp carries, and its flow.
///
/// `inherited` is the [`onevcs_usage::LABELS_ENV`] value the dispatch-env hook wrote, if any.
pub(crate) fn dispatch_env(
    stamp: &Stamp<'_>,
    record: &crate::ledger::LaunchRecord,
    inherited: Option<&str>,
) -> Vec<(String, String)> {
    let mut engine = stamp.pairs();
    if !record.flow.is_empty() {
        engine.push((FLOW_LABEL, record.flow.clone()));
    }
    composed(inherited, &engine, Some(&record.session))
}

/// The variables for a command node's program, which carries no history stamp: its run,
/// project, node and flow.
pub(crate) fn command_env(
    record: &crate::ledger::LaunchRecord,
    run: &str,
    node: &str,
) -> Vec<(String, String)> {
    let mut engine = vec![
        (onevcs_usage::RUN_ID_LABEL, run.to_owned()),
        (NODE_LABEL, node.to_owned()),
    ];
    if !record.project.is_empty() {
        engine.push((PROJECT_LABEL, record.project.clone()));
    }
    if !record.flow.is_empty() {
        engine.push((FLOW_LABEL, record.flow.clone()));
    }
    composed(None, &engine, Some(&record.session))
}

/// The variables for a flow's own program: its flow, and the session that owns it.
pub(crate) fn flow_env(flow: &str, owner: Option<&str>) -> Vec<(String, String)> {
    composed(None, &[(FLOW_LABEL, flow.to_owned())], owner)
}

/// The verb `command` names, as the command line spells it.
fn verb_of(command: &crate::cli::Command) -> &'static str {
    use crate::cli::Command;
    match command {
        Command::HumanItems(_) => "human-items",
        Command::Scratch(_) => "scratch",
        Command::Start(_) => "start",
        Command::Plan(_) => "plan",
        Command::Template(_) => "template",
        Command::Boundary(_) => "boundary",
        Command::Adopt(_) => "adopt",
        Command::Channel(_) => "channel",
        Command::Next(_) => "next",
        Command::Review(_) => "review",
        Command::Readjust(_) => "readjust",
        Command::Reply(_) => "reply",
        Command::Surface(_) => "surface",
        Command::DeclineRuling(_) => "decline-ruling",
        Command::Attest(_) => "attest",
        Command::Relay(_) => "relay",
        Command::Stop(_) => "stop",
        Command::Label(_) => "label",
        Command::Hook(_) => "hook",
        Command::Shutdown(_) => "shutdown",
        Command::Runs(_) => "runs",
        Command::Status(_) => "status",
        Command::Host(_) => "host",
        Command::Monitor(_) => "monitor",
        Command::Watch(_) => "watch",
        Command::Unwatched(_) => "unwatched",
        Command::StopGuard(_) => "stop-guard",
        Command::Unpublished(_) => "unpublished",
        Command::Ask(_) => "ask",
        Command::Flow(_) => "flow",
        Command::PublishBranch(_) => "publish-branch",
        Command::RepoRecover(_) => "repo-recover",
        Command::Integrate(_) => "integrate",
        Command::Results(_) => "results",
        Command::Supersessions(_) => "supersessions",
        Command::Goals(_) => "goals",
        Command::Transcript(_) => "transcript",
        Command::Agents(_) => "agents",
        Command::Telemetry(_) => "telemetry",
        Command::DriveRun(_) => crate::engine::DRIVE_VERB,
        Command::Drive(_) => crate::agentgraph::DRIVE_VERB,
    }
}

#[cfg(test)]
mod tests {
    use clap::CommandFactory;

    /// Each verb's label is the name the command line takes it under. The match in `verb_of`
    /// is exhaustive, so a verb added to the command line fails to build until it is labelled;
    /// this holds each label's spelling to the parser's and the count to the parser's verbs.
    #[test]
    fn every_verb_is_labelled_as_the_command_line_names_it() {
        let named: Vec<String> = crate::cli::Cli::command()
            .get_subcommands()
            .map(|verb| verb.get_name().to_owned())
            .collect();
        // Every label the match answers is a verb the command line has.
        for verb in [
            "human-items",
            "scratch",
            "start",
            "plan",
            "template",
            "boundary",
            "adopt",
            "channel",
            "next",
            "review",
            "readjust",
            "reply",
            "surface",
            "decline-ruling",
            "attest",
            "relay",
            "stop",
            "label",
            "hook",
            "shutdown",
            "runs",
            "status",
            "host",
            "monitor",
            "watch",
            "unwatched",
            "stop-guard",
            "unpublished",
            "ask",
            "flow",
            "publish-branch",
            "repo-recover",
            "integrate",
            "results",
            "supersessions",
            "goals",
            "transcript",
            "agents",
            "telemetry",
            crate::engine::DRIVE_VERB,
            crate::agentgraph::DRIVE_VERB,
        ] {
            assert!(named.iter().any(|name| name == verb), "no verb `{verb}`");
        }
        assert_eq!(named.len(), 41, "a verb was added: label it in `verb_of`");
    }
}
