//! A sealed process's sends: every surface, question, declined ruling and reply a
//! process carrying `ONEHARNESS_DOMAIN` raises goes through its domain's export
//! checks first, and only a `pass` is raised; a `fail` raises the text-free item,
//! or, for a reply or human-item write, refuses it with nothing appended.

use std::path::PathBuf;

use oneharness_core::io::confidentiality::Domain;
use serde_json::Value;

use crate::error::{Error, Result};
use crate::ledger::RunPaths;
use crate::sealed::export::Kind;
use crate::sealed::hold_reason::{self, HeldSend};

/// The variable a sealed dispatch is told its sealed member's own oneharness
/// configuration by — the declaration its domain is opened from.
pub const CONFIG_ENV: &str = "ONEPIPELINE_SEALED_CONFIG";

/// The variable oneharness names a process's domain by.
pub(super) const DOMAIN_ENV: &str = "ONEHARNESS_DOMAIN";

/// The refusal word of a sealed surface whose kind is no engine constant.
pub const SURFACE_KIND_UNKNOWN: &str = "surface-kind-unknown";

/// The domain this process runs in, where it runs in one.
pub(crate) fn ambient() -> Option<String> {
    std::env::var(DOMAIN_ENV)
        .ok()
        .filter(|domain| !domain.trim().is_empty())
}

static STAMPED: std::sync::OnceLock<String> = std::sync::OnceLock::new();

/// The domain a surface this process raises carries: set once its export passed.
pub(crate) fn stamped() -> Option<String> {
    STAMPED.get().cloned()
}

/// Domain `name`, opened from the sealed member's configuration [`CONFIG_ENV`] names.
fn domain(name: &str) -> Result<Domain> {
    let path = std::env::var_os(CONFIG_ENV)
        .map(PathBuf::from)
        .ok_or_else(|| {
            Error::Invalid(format!(
                "domain '{name}' cannot be used: this process was given no sealed configuration"
            ))
        })?;
    domain_at(name, &path)
}

/// Domain `name`, opened from the sealed member's configuration at `path`.
///
/// # Errors
///
/// The configuration that cannot be read or does not declare the domain.
pub(crate) fn domain_at(name: &str, path: &std::path::Path) -> Result<Domain> {
    let refused = |kind: &str| Error::Invalid(format!("domain '{name}' cannot be used: {kind}"));
    let start = path
        .parent()
        .map_or_else(|| PathBuf::from("."), std::path::Path::to_path_buf);
    let mut config = oneharness_core::io::config::load(&[path.to_path_buf()], false, &start)
        .map_err(|why| refused(&why.to_string()))?
        .config;
    config.domain = Some(name.to_owned());
    Domain::from_config(&config)
        .map_err(|why| refused(&why.to_string()))?
        .ok_or_else(|| refused("undeclared"))
}

/// How one sealed send came out.
pub(crate) enum Screened {
    /// It may leave, carrying its domain.
    Pass,
    /// It may not: the text-free item `item` was raised in its place.
    Held {
        /// The item raised.
        item: String,
        /// What the sender is told: the item, and each check that held the send.
        said: String,
    },
}

/// Screen `content` of `kind` from the sealed process this is, in domain `name`:
/// a pass stamps every surface this process raises with the domain; a fail raises
/// the text-free item for `node` of `run` and answers it.
///
/// # Errors
///
/// The domain that cannot be opened, and the item that could not be raised.
pub(crate) fn screen(
    name: &str,
    kind: Kind,
    content: &impl serde::Serialize,
    paths: &crate::ledger::RunPaths,
    node: &str,
) -> Result<Screened> {
    own_run(paths)?;
    let domain = domain(name)?;
    // The sessions this send's content came from: its live area's, which a sealed
    // dispatch always names. An area named but unreadable refuses the send rather
    // than screening it with no provenance; a process given no area has none.
    let history_ids = match domain.inherited_live() {
        Ok(None) => Vec::new(),
        Ok(Some(live)) => live.history_ids().map_err(|why| {
            Error::Refused(format!(
                "the sealed send's history ids could not be read, so nothing was sent: {why}"
            ))
        })?,
        Err(why) => {
            return Err(Error::Refused(format!(
                "the sealed send's live area could not be opened, so nothing was sent: {why}"
            )))
        }
    };
    let content: Value =
        serde_json::to_value(content).map_err(|why| Error::Invalid(why.to_string()))?;
    let (verdict, held_by) =
        crate::sealed::export::check(&domain, kind, content, history_ids.clone());
    if verdict == crate::sealed::export::Verdict::Pass {
        let _ = STAMPED.set(name.to_owned());
        return Ok(Screened::Pass);
    }
    let sent = match kind {
        Kind::Question => Some(HeldSend::Question),
        Kind::Proposal => Some(HeldSend::Proposal),
        Kind::Reply => Some(HeldSend::Reply),
        Kind::Branch => None,
    };
    if let Some(sent) = sent {
        hold_reason::journal(paths, Some(node), sent, held_by.clone());
    }
    let checks = hold_reason::lines(&held_by);
    let item =
        crate::sealed::item::raise(paths, node, name, kind, &verdict, &held_by, &history_ids)
            .map_err(|why| {
                Error::Refused(format!(
                    "the sealed send was held and its item could not be raised: {why}{checks}"
                ))
            })?;
    let said = format!("held for a cleared person: human item {item}{checks}");
    Ok(Screened::Held { item, said })
}

/// The node a sealed send is for: the dispatch's own, never a caller's word.
pub(crate) fn node() -> Result<String> {
    std::env::var(crate::dispatchenv::NODE_ID_ENV)
        .ok()
        .filter(|node| !node.trim().is_empty())
        .ok_or_else(|| Error::Invalid("a sealed send names no dispatched node to hold".to_owned()))
}

/// Refuse a sealed send naming any run but its dispatch's own: the run, like its
/// node and asker, comes from the engine's dispatch record, never from the caller.
///
/// # Errors
///
/// A run other than the one [`crate::agentgraph::RUN_ID_ENV`] names, or none named.
pub(crate) fn own_run(paths: &crate::ledger::RunPaths) -> Result<()> {
    match std::env::var(crate::agentgraph::RUN_ID_ENV) {
        Ok(own) if own == paths.run => Ok(()),
        _ => Err(Error::Refused(format!(
            "a sealed process sends only to its own dispatch's run, which {} names",
            crate::agentgraph::RUN_ID_ENV
        ))),
    }
}

/// The run at `run` under this process's runs root, where `run` names one that exists.
pub(super) fn run_named(run: &str) -> Option<RunPaths> {
    crate::ledger::is_valid_run_id(run)
        .then(|| RunPaths::new(run))
        .filter(RunPaths::exists)
}

/// The run this process's own dispatch belongs to, or `None` for a process dispatched by
/// nothing.
pub(crate) fn dispatched_run() -> Option<RunPaths> {
    run_named(&std::env::var(crate::agentgraph::RUN_ID_ENV).ok()?)
}

/// Refuse a reply from a dispatched process naming any run but its dispatch's own,
/// which [`crate::agentgraph::RUN_ID_ENV`] names; a process that names none is no
/// dispatch, and its reply may name any run.
///
/// # Errors
///
/// A run other than the dispatch's own.
pub(crate) fn dispatch_run_only(run: &str) -> Result<()> {
    let refused = || {
        Error::Refused(format!(
            "a sealed process sends only to its own dispatch's run, which {} names",
            crate::agentgraph::RUN_ID_ENV
        ))
    };
    match std::env::var(crate::agentgraph::RUN_ID_ENV) {
        Ok(own) if own.trim().is_empty() || own == run => Ok(()),
        Ok(_) | Err(std::env::VarError::NotUnicode(_)) => Err(refused()),
        Err(std::env::VarError::NotPresent) => Ok(()),
    }
}

/// The asker a sealed question is recorded with: the dispatch's own scratch
/// directory, the word its engine names it by, never `ONEPIPELINE_CHANNEL_ASKER`.
pub(crate) fn asker() -> Result<Option<crate::channel::Asker>> {
    match std::env::var_os(crate::executor::NODE_SCRATCH_DIR_ENV) {
        None => Ok(None),
        Some(word) => crate::channel::Asker::named(&word, crate::executor::NODE_SCRATCH_DIR_ENV)
            .map(Some)
            .map_err(|refusal| Error::Invalid(refusal.to_string())),
    }
}

/// Whether `kind` is one of the engine's own surface kinds.
pub(crate) fn engine_kind(kind: &str) -> bool {
    crate::channel::SurfaceKind::ENGINE.contains(&kind)
}

/// What a refused `reply` export says: its kind and verdict, and nothing of what it
/// carried, which is a caller's and is never echoed.
#[must_use]
pub fn reply_refusal(verdict: &crate::sealed::export::Verdict) -> String {
    format!(
        "{} export {}: nothing was appended",
        crate::sealed::export::REPLY,
        verdict.word()
    )
}

/// Screen `content`, a reply or human-item write from a process in domain `name`,
/// under kind `reply`, reading the sender's own live area's history: `Ok` on a
/// pass, and on a fail or any error the refusal [`reply_refusal`] states, followed by a
/// line for each check that held it, before anything of it is appended. A hold is journalled
/// to `run`, the run it was sent to, naming the sending node where a dispatch of that run
/// sent it. The domain is opened from [`CONFIG_ENV`].
///
/// # Errors
///
/// [`Error::Refused`] for every outcome but a pass.
pub(crate) fn screen_reply(
    name: &str,
    content: &crate::sealed::ReplyExport,
    run: Option<&RunPaths>,
) -> Result<()> {
    use crate::sealed::export::{check, Refusal, Verdict};
    let errored = || Error::Refused(reply_refusal(&Verdict::Fail(Some(Refusal::DomainError))));
    let domain = domain(name).map_err(|_| errored())?;
    let history_ids = match domain.inherited_live() {
        Ok(None) => Vec::new(),
        Ok(Some(live)) => live.history_ids().map_err(|_| errored())?,
        Err(_) => return Err(errored()),
    };
    let content = serde_json::to_value(content).map_err(|_| errored())?;
    match check(&domain, Kind::Reply, content, history_ids) {
        (Verdict::Pass, _) => Ok(()),
        (verdict, held_by) => {
            let refusal = format!(
                "{}{}",
                reply_refusal(&verdict),
                hold_reason::lines(&held_by)
            );
            if let Some(run) = run {
                let node = own_run(run).and_then(|()| node()).ok();
                hold_reason::journal(run, node.as_deref(), HeldSend::Reply, held_by);
            }
            Err(Error::Refused(refusal))
        }
    }
}

/// The refusal of a sealed surface whose kind is no engine constant. The kind is
/// a caller's word and is never echoed.
pub(crate) fn refuse_kind() -> Error {
    Error::Refused(format!(
        "{SURFACE_KIND_UNKNOWN}: a sealed process raises only the engine's own surface kinds, \
         so nothing was written"
    ))
}
