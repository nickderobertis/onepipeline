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

/// The run a process acts for, if any: one it resolved and read nothing more of, or one it
/// drives, whose launch record it read.
#[derive(Debug)]
enum ForRun {
    None,
    Resolved(String),
    Driving {
        run: String,
        project: Option<String>,
    },
}

/// What this process acts for, kept whole so each change sets every label again: the
/// library's [`onevcs_usage::set_process_labels`] replaces what was set before.
#[derive(Debug)]
struct Acting {
    verb: Option<String>,
    run: ForRun,
    flow: Option<String>,
}

static ACTING: Mutex<Acting> = Mutex::new(Acting {
    verb: None,
    run: ForRun::None,
    flow: None,
});

/// Change what this process acts for, and label its requests with the result.
fn act(change: impl FnOnce(&mut Acting)) {
    let mut acting = ACTING.lock().unwrap_or_else(PoisonError::into_inner);
    change(&mut acting);
    let mut labels: Vec<(&str, &str)> = Vec::new();
    labels.extend(acting.verb.as_deref().map(|verb| (VERB_LABEL, verb)));
    match &acting.run {
        ForRun::None => {}
        ForRun::Resolved(run) => labels.push((onevcs_usage::RUN_ID_LABEL, run)),
        ForRun::Driving { run, project } => {
            labels.push((onevcs_usage::RUN_ID_LABEL, run));
            labels.extend(project.as_deref().map(|project| (PROJECT_LABEL, project)));
            labels.push((SCOPE_LABEL, DRIVER_SCOPE));
        }
    }
    labels.extend(acting.flow.as_deref().map(|flow| (FLOW_LABEL, flow)));
    onevcs_usage::set_process_labels(&labels);
}

/// Name the verb this process was started for.
pub(crate) fn set_verb(command: &crate::cli::Command) {
    let verb = verb_of(command);
    act(|acting| acting.verb = Some(verb));
}

/// This process acts for `run`, of which it has read nothing more.
pub(crate) fn acting_for_run(run: &str) {
    act(|acting| {
        if !matches!(acting.run, ForRun::Driving { .. }) {
            acting.run = ForRun::Resolved(run.to_owned());
        }
    });
}

/// This process drives the run `record` launched: its requests carry the run, its project
/// and its flow, and are made for the session the launch recorded.
///
/// A launch that recorded no session sets none, which leaves `onevcs-usage`'s own resolution.
pub(crate) fn driving(record: &crate::ledger::LaunchRecord) {
    forget_inherited_engine_labels();
    act(|acting| {
        acting.run = ForRun::Driving {
            run: record.run_id.clone(),
            project: (!record.project.is_empty()).then(|| record.project.clone()),
        };
        acting.flow = (!record.flow.is_empty()).then(|| record.flow.clone());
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
/// session among them — with the labels composed key-wise from this process's own effective
/// labels and `engine`.
///
/// Every label this process carries is kept except those under [`LABEL_PREFIX`], which are the
/// engine's to say, so a stale `onepipeline.node` is replaced and a repository's own key stands
/// beside the engine's.
///
/// `owner` is the session the stored record says owns what the process is launched for, which
/// is the manager session it is given wherever the record names one: whichever process
/// launches it, and whatever that process's own environment says.
fn composed(engine: &[(&str, String)], owner: Option<&str>) -> Vec<(String, String)> {
    let inherited = onevcs_usage::labels();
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
pub(crate) fn dispatch_env(
    stamp: &Stamp<'_>,
    record: &crate::ledger::LaunchRecord,
) -> Vec<(String, String)> {
    let mut engine = stamp.pairs();
    if !record.flow.is_empty() {
        engine.push((FLOW_LABEL, record.flow.clone()));
    }
    composed(&engine, Some(&record.session))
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
    composed(&engine, Some(&record.session))
}

/// The variables for a flow's own program: its flow, and the session that owns it.
pub(crate) fn flow_env(flow: &str, owner: Option<&str>) -> Vec<(String, String)> {
    composed(&[(FLOW_LABEL, flow.to_owned())], owner)
}

/// The verb `command` names, as the command line spells it: the variant's own name in kebab
/// case, which is how `#[command(rename_all = "kebab-case")]` names every verb, so there is
/// no second list of verbs to keep beside the parser's.
fn verb_of(command: &crate::cli::Command) -> String {
    let shown = format!("{command:?}");
    let variant = shown
        .split(|c: char| !c.is_ascii_alphanumeric())
        .next()
        .unwrap_or_default();
    let mut verb = String::with_capacity(variant.len() + 4);
    for (at, c) in variant.chars().enumerate() {
        if c.is_ascii_uppercase() && at > 0 {
            verb.push('-');
        }
        verb.push(c.to_ascii_lowercase());
    }
    verb
}

#[cfg(test)]
mod tests {
    use clap::{CommandFactory, Parser};

    /// The fewest arguments `command` parses with, read off its own metadata: each required
    /// argument and one member of each required group, with a value it accepts, then the
    /// first of its subcommands where it requires one.
    fn fewest(command: &clap::Command, argv: &mut Vec<String>) {
        let value = |arg: &clap::Arg| {
            arg.get_possible_values()
                .first()
                .map_or_else(|| "1".to_owned(), |value| value.get_name().to_owned())
        };
        let give = |arg: &clap::Arg, argv: &mut Vec<String>| {
            if arg.is_positional() {
                if arg.is_last_set() {
                    argv.push("--".to_owned());
                }
                argv.push(value(arg));
            } else if let Some(long) = arg.get_long() {
                argv.push(format!("--{long}"));
                if arg.get_action().takes_values() {
                    argv.push(value(arg));
                }
            }
        };
        let mut given = Vec::new();
        for arg in command.get_arguments().filter(|arg| arg.is_required_set()) {
            given.push(arg.get_id().clone());
            give(arg, argv);
        }
        for group in command.get_groups().filter(|group| group.is_required_set()) {
            let members: Vec<_> = group.get_args().collect();
            if members.iter().any(|id| given.contains(id)) {
                continue;
            }
            if let Some(arg) = members
                .first()
                .and_then(|id| command.get_arguments().find(|arg| arg.get_id() == *id))
            {
                give(arg, argv);
            }
        }
        if command.is_subcommand_required_set() {
            if let Some(sub) = command.get_subcommands().next() {
                argv.push(sub.get_name().to_owned());
                fewest(sub, argv);
            }
        }
    }

    /// Every verb the parser has is labelled with the name it is typed as: each is parsed from
    /// the fewest arguments its own metadata requires, and its label compared with its name.
    #[test]
    fn every_verb_is_labelled_as_the_command_line_names_it() {
        let mut cli = crate::cli::Cli::command();
        cli.build();
        let mut verbs = 0;
        // `help` is clap's own, and no verb of this crate's.
        for verb in cli
            .get_subcommands()
            .filter(|verb| verb.get_name() != "help")
        {
            let mut argv = vec!["onepipeline".to_owned(), verb.get_name().to_owned()];
            fewest(verb, &mut argv);
            // An argument required only conditionally (`required_unless_present`) is not in the
            // metadata as required: the parser names each one missing, and it is given.
            let parsed = loop {
                let error = match crate::cli::Cli::try_parse_from(&argv) {
                    Ok(parsed) => break parsed,
                    Err(error) => error,
                };
                // The metadata does not say what a value parser accepts: `1` suits every
                // number and path, and the one kind of name that refuses it takes a word.
                if matches!(
                    error.kind(),
                    clap::error::ErrorKind::ValueValidation | clap::error::ErrorKind::InvalidValue
                ) && !argv.iter().any(|word| word == "a")
                {
                    for word in argv.iter_mut().skip(2).filter(|word| *word == "1") {
                        "a".clone_into(word);
                    }
                    continue;
                }
                let missing = match error.get(clap::error::ContextKind::InvalidArg) {
                    Some(clap::error::ContextValue::Strings(missing))
                        if error.kind() == clap::error::ErrorKind::MissingRequiredArgument =>
                    {
                        missing.clone()
                    }
                    _ => panic!("{argv:?} does not parse: {error}"),
                };
                assert!(argv.len() < 40, "{argv:?} does not parse: {error}");
                for named in missing {
                    let mut words = named.split_whitespace();
                    argv.push(words.next().unwrap_or_default().to_owned());
                    if words.next().is_some() {
                        argv.push("1".to_owned());
                    }
                }
            };
            assert_eq!(super::verb_of(&parsed.command), verb.get_name(), "{argv:?}");
            verbs += 1;
        }
        assert!(verbs > 40, "the parser named {verbs} verbs");
    }
}
