//! Which local checkout each repository a plan names resolves to on this host.
//!
//! A plan is written on one host and may be launched on another, so what it states
//! about repositories is portable — a repository identity, and optionally the alias
//! of a checkout its sessions should be cloned from — while which checkouts exist is
//! each host's own. Everything here is asked of the linked `onevcs` through its
//! public registry interfaces ([`onevcs::resolve_repository`] and
//! [`onevcs::repositories`]); its storage is never read.
//!
//! - A repository this host has not registered refuses the plan, naming the identity
//!   and the registration step. Whether it is registered is the registry listing's
//!   answer: a registered repository `onevcs` cannot resolve for another reason (an
//!   unreadable declaration, say) is not refused here, and the run refuses its nodes
//!   before dispatch with `onevcs`'s own reason, as it always has.
//! - A node's `execution_checkout` is a **preference**: an alias registered here for
//!   the node's own identity is kept; an alias registered here for **another**
//!   identity refuses the plan; an alias not registered here at all is left out of
//!   the session request ([`registered_alias`]), so `onevcs` clones the session from
//!   the identity's publication checkout instead, and the launch says so
//!   ([`Fallback`]). Only the request is changed — the authored task, and so its
//!   review, is untouched — and the publication checkout is only ever cloned from:
//!   each session still works in its own per-run clone and isolated worktree.

use std::collections::BTreeMap;
use std::path::PathBuf;

use crate::plan::Plan;
use crate::refusal::Refusal;

/// A node whose preferred execution checkout is not registered on this host, and the
/// checkout its sessions are cloned from instead.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Fallback {
    pub(crate) node: String,
    /// The alias the plan prefers, which this host has not registered.
    pub(crate) alias: String,
    /// The alias of the publication checkout `onevcs` resolves the repository to.
    pub(crate) publication_alias: String,
    pub(crate) publication: PathBuf,
}

impl Fallback {
    pub(crate) fn notice(&self) -> String {
        format!(
            "onepipeline: node '{}': execution checkout '{}' is not registered on this host, so \
             its sessions are cloned from the publication checkout '{}' at {} instead",
            self.node,
            self.alias,
            self.publication_alias,
            self.publication.display()
        )
    }
}

/// What resolving a plan's repositories on this host found.
#[derive(Debug, Default)]
pub(crate) struct Resolved {
    /// One refusal per repository this host has not registered and per execution
    /// checkout registered here for another identity.
    pub(crate) refusals: Vec<Refusal>,
    /// Every preferred execution checkout this host does not have.
    pub(crate) fallbacks: Vec<Fallback>,
}

/// Resolve every repository the plan's nodes name, and each node's preferred
/// execution checkout, on this host.
///
/// The registry is listed before any repository is resolved, so a registry that
/// cannot be read is never mistaken for one that lacks a repository.
///
/// # Errors
///
/// The registry could not be listed at all, which leaves every repository and
/// execution checkout unanswered rather than refused or accepted.
pub(crate) fn resolve(plan: &Plan) -> Result<Resolved, String> {
    let mut resolved = Resolved::default();
    if !plan.tasks.iter().any(|node| node.repo.is_some()) {
        return Ok(resolved);
    }
    let providers = onevcs::Providers::real();
    let listed = listing(&providers)?;
    let aliases = aliases(&listed);
    let mut repositories: BTreeMap<&str, Option<onevcs::ResolvedRepository>> = BTreeMap::new();
    for node in &plan.tasks {
        let Some(repo) = node.repo.as_deref() else {
            continue;
        };
        if repositories.contains_key(repo) {
            continue;
        }
        let answer = crate::spans::within("onevcs:resolve_repository", || {
            onevcs::resolve_repository(&providers, repo)
        });
        match answer {
            Ok(found) => {
                repositories.insert(repo, Some(found));
            }
            Err(_) if registered(&listed, repo) => {
                // Registered, and unresolvable for a reason of its own: not this
                // preflight's to answer, and never advice to register it again.
                repositories.insert(repo, None);
            }
            Err(error) => {
                repositories.insert(repo, None);
                resolved.refusals.push(
                    Refusal::plain(format!(
                        "repository '{}' is not registered on this host, so no session can be \
                         cloned for it: register a local checkout of it with `onevcs register \
                         <PATH>` ({error})",
                        normalized(repo)
                    ))
                    .field("repo"),
                );
            }
        }
    }
    for node in &plan.tasks {
        let (Some(repo), Some(alias)) = (node.repo.as_deref(), node.execution_checkout.as_deref())
        else {
            continue;
        };
        // An unregistered repository is refused above, and an alias of it has nothing
        // to be compared with.
        let Some(Some(repository)) = repositories.get(repo) else {
            continue;
        };
        match aliases.get(alias) {
            Some(identity) if *identity == repository.identity => {}
            Some(identity) => resolved.refusals.push(
                Refusal::node(
                    &node.id,
                    format!(
                        "execution checkout '{alias}' is registered on this host for repository \
                         '{identity}', not for '{}': name a checkout of '{}' or none",
                        repository.identity, repository.identity
                    ),
                )
                .field("execution_checkout"),
            ),
            None => resolved.fallbacks.push(Fallback {
                node: node.id.clone(),
                alias: alias.to_owned(),
                publication_alias: repository.alias.clone(),
                // onevcs answers the canonical path, which Windows spells verbatim (`\\?\`).
                publication: crate::templates::plain(repository.publication_checkout.clone()),
            }),
        }
    }
    Ok(resolved)
}

/// This host's registry, as `onevcs` lists it without auditing anything.
fn listing(providers: &onevcs::Providers<'_>) -> Result<Vec<onevcs::RegisteredRepository>, String> {
    crate::spans::within("onevcs:repositories", || {
        onevcs::repositories(providers, onevcs::GateAudit::Skipped)
    })
    .map_err(|error| format!("this host's onevcs registry could not be listed: {error}"))
}

/// Every checkout alias this host has registered, with the identity it belongs to.
fn aliases(listed: &[onevcs::RegisteredRepository]) -> BTreeMap<String, String> {
    listed
        .iter()
        .flat_map(|repository| {
            repository
                .checkouts
                .iter()
                .map(|checkout| (checkout.alias.clone(), repository.identity.clone()))
        })
        .collect()
}

/// Whether the registry lists `repo` under any spelling `onevcs` resolves one by: its
/// identity, a checkout's alias, or a checkout's path.
fn registered(listed: &[onevcs::RegisteredRepository], repo: &str) -> bool {
    let identity = normalized(repo);
    let path = std::path::Path::new(repo.trim());
    let canonical = path.canonicalize().ok();
    listed.iter().any(|repository| {
        repository.identity == identity
            || repository.checkouts.iter().any(|checkout| {
                checkout.alias == repo.trim()
                    || checkout.path == path
                    || canonical.as_deref() == Some(checkout.path.as_path())
            })
    })
}

/// Whether `alias` names a checkout this host has registered — the one question a
/// session request asks of a node's preferred execution checkout.
///
/// A registry that cannot be listed registers nothing. That answer decides nothing:
/// the session open this request goes to reads the same registry, and refuses on it.
pub(crate) fn registered_alias(alias: &str) -> bool {
    listing(&onevcs::Providers::real()).is_ok_and(|listed| aliases(&listed).contains_key(alias))
}

/// The identity a repository spelling names, as `onevcs` keys a hosted origin —
/// `host/owner/name`, with no scheme, user or `.git` — and any other
/// spelling as it was written.
// llmlint: ignore[code_lands_in_the_domain_that_owns_it] onevcs 0.73.7 publishes no normalizer (`store::normalize` is in a private module) and its one resolver refuses an unregistered spelling, which is the only one named here; `an_unregistered_repository_is_named_by_the_identity_onevcs_registers_it_under` holds this reading to the identity onevcs itself registers, and publishing the normalizer is drafted as a follow-up to onevcs.
fn normalized(repo: &str) -> String {
    let trimmed = repo.trim();
    let rest = match trimmed.split_once("://") {
        Some((_, rest)) => rest.to_owned(),
        None => match trimmed.split_once('@') {
            Some((_, host_path)) if !trimmed.starts_with('/') => host_path.replacen(':', "/", 1),
            _ => trimmed.to_owned(),
        },
    };
    let rest = rest
        .rsplit_once('@')
        .map_or(rest.as_str(), |(_, after)| after);
    rest.trim_end_matches(".git").to_owned()
}

#[cfg(test)]
mod tests {
    use super::normalized;

    #[test]
    fn a_hosted_origin_is_named_by_the_identity_onevcs_keys_it_under() {
        for spelling in [
            "https://github.com/owner/service.git",
            "git@github.com:owner/service.git",
            "ssh://git@github.com/owner/service",
            "github.com/owner/service",
        ] {
            assert_eq!(
                normalized(spelling),
                "github.com/owner/service",
                "{spelling}"
            );
        }
        assert_eq!(normalized("/srv/service"), "/srv/service");
        assert_eq!(normalized("service"), "service");
    }
}
