//! What one command asks the host about the repositories it touches, as one question.
//!
//! Two facts decide what a plan check, a launch or a reply may do: whether each repository
//! is public, which the publication boundary reads, and what a merge into it requires, which
//! a merge-path-verified criterion is held to. [`ask`] asks the linked `onevcs` for both at
//! once. `onevcs` alone decides how old an answer may be: a visibility is GitHub's for up to
//! a day, in both directions, and what a merge requires is never kept.
//!
//! So for up to a day after a private repository is made public, what this crate writes to it
//! or to its board is not screened for private names, unless somebody refreshes with
//! `onevcs boundary inspect --refresh`. Publishing code still asks.
//!
//! What a merge requires, as a reply's command just read it, travels to the run's driver on
//! that one reply's queue record: see [`RequiredChecksRead`].

use std::collections::{BTreeMap, BTreeSet};

use onevcs::host_query::RepositorySlug;

use crate::channel::layout::{MergeRequirement, ReadAt, RequiredChecksRead};

/// How long after the host answered a command its run's driver may decide by that answer.
const USED_FOR_MS: u64 = 60_000;

/// What the host said about several repositories.
#[derive(Debug, Default)]
pub(crate) struct Asked {
    /// Each repository's visibility, under the spelling it was asked by.
    pub(crate) visibility: BTreeMap<String, onevcs::Visibility>,
    /// What a merge into each repository asked about requires.
    pub(crate) required: Option<RequiredChecksRead>,
}

/// Whether each of `repos` is public, and what a merge into each of `merging` — a part of
/// `repos` — requires, for at most one question to the host.
///
/// # Errors
///
/// A registry or a rules file this host cannot read: nothing was asked about any of them.
pub(crate) fn ask(repos: &[&str], merging: &BTreeSet<String>) -> Result<Asked, String> {
    if repos.is_empty() {
        return Ok(Asked::default());
    }
    let real = onevcs::Providers::real();
    // By spelling, the identity each repository a merge is asked about resolves to. One that
    // resolves to none is left out: the check that reads it says why in onevcs's own words.
    let identities: BTreeMap<&str, String> = repos
        .iter()
        .filter(|repo| merging.contains(**repo))
        .filter_map(|repo| {
            let found = onevcs::resolve_repository(&real, repo).ok()?;
            Some((*repo, found.identity))
        })
        .collect();
    let hosting = Together {
        real: real.hosting,
        merging: identities
            .values()
            .filter_map(|identity| slug_of(identity))
            .collect(),
    };
    let answers = crate::spans::within("onevcs:inspect_repositories", || {
        onevcs::inspect_repositories(
            &onevcs::Providers {
                vcs: real.vcs,
                hosting: &hosting,
            },
            &onevcs::InspectManyRequest {
                repositories: repos.iter().map(|repo| (*repo).to_owned()).collect(),
                required_checks: !identities.is_empty(),
                refresh: false,
            },
        )
    })
    .map_err(|error| error.to_string())?;
    let required = (!identities.is_empty()).then(|| RequiredChecksRead {
        read_at: ReadAt::now(),
        repositories: answers
            .iter()
            .filter_map(|answer| {
                let identity = identities.get(answer.repository.as_str())?;
                Some((identity.clone(), answer.required_checks.as_ref()?.into()))
            })
            .collect(),
    });
    Ok(Asked {
        visibility: answers
            .into_iter()
            .map(|answer| (answer.repository, answer.visibility))
            .collect(),
        required,
    })
}

/// The repository a hosted identity key names as `owner/name`: the key without its host.
pub(crate) fn slug_of(identity: &str) -> Option<String> {
    identity
        .split_once('/')
        .map(|(_, slug)| slug.to_owned())
        .filter(|slug| slug.split('/').count() == 2)
}

/// The real host, asked what a merge requires only of the repositories `merging` names:
/// one `onevcs` request asks that of every repository in it or of none, and a repository
/// whose criteria nobody states is asked its visibility alone.
struct Together<'a> {
    real: &'a dyn onevcs::Hosting,
    merging: BTreeSet<String>,
}

impl onevcs::Hosting for Together<'_> {
    fn for_repo(&self, slug: &str) -> onevcs::Result<Box<dyn onevcs::RemoteHost>> {
        self.real.for_repo(slug)
    }

    fn ask_together(
        &self,
        visibility_of: &[RepositorySlug],
        required_checks_of: &[RepositorySlug],
    ) -> onevcs::Result<(
        Vec<onevcs::Result<onevcs::Visibility>>,
        Vec<onevcs::RequiredChecksAnswer>,
    )> {
        let wanted = |slug: &RepositorySlug| self.merging.contains(slug.as_str());
        let merging: Vec<RepositorySlug> = required_checks_of
            .iter()
            .filter(|slug| wanted(slug))
            .cloned()
            .collect();
        let (visibilities, answers) = self.real.ask_together(visibility_of, &merging)?;
        // An answer of another length says nothing about which repository is which, which is
        // for onevcs to say: it is handed on as it came.
        if answers.len() != merging.len() {
            return Ok((visibilities, answers));
        }
        let mut answers = answers.into_iter();
        let required = required_checks_of
            .iter()
            .map(|slug| {
                wanted(slug)
                    .then(|| answers.next())
                    .flatten()
                    .unwrap_or_else(|| onevcs::RequiredChecksAnswer::Unreadable {
                        reason: "no criterion names a check of it, so it was not asked".to_owned(),
                    })
            })
            .collect();
        Ok((visibilities, required))
    }
}

impl From<&onevcs::RequiredChecksAnswer> for MergeRequirement {
    fn from(answer: &onevcs::RequiredChecksAnswer) -> Self {
        match answer {
            onevcs::RequiredChecksAnswer::NotHosted => Self::NotHosted,
            onevcs::RequiredChecksAnswer::Unreadable { reason } => Self::Unreadable {
                reason: reason.clone(),
            },
            onevcs::RequiredChecksAnswer::Answered { base, checks } => Self::Answered {
                base: base.clone(),
                checks: checks.clone(),
            },
        }
    }
}

impl RequiredChecksRead {
    /// Whether a driver may decide by this at `now`, in epoch milliseconds: the host gave it
    /// no more than a minute before. One dated later than `now` is none.
    fn usable(&self, now: u64) -> bool {
        self.read_at
            .millis()
            .and_then(|at| now.checked_sub(at))
            .is_some_and(|age| age <= USED_FOR_MS)
    }

    /// What `read` says, where a driver may decide by it now.
    pub(crate) fn carried(read: Option<&Self>) -> Option<Self> {
        read.filter(|read| read.usable(crate::sys::now_millis()))
            .cloned()
    }

    /// Take what `later` says of each repository it was asked about.
    pub(crate) fn join(&mut self, later: Self) {
        // The older moment stands for the whole: nothing here is claimed to be fresher.
        self.repositories.extend(later.repositories);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_read_is_used_for_a_minute_and_never_ahead_of_its_time() {
        let at = crate::projection::millis_of("2027-01-01T00:00:00.000Z").expect("a moment");
        let read = |read_at: &str| RequiredChecksRead {
            read_at: ReadAt::try_from(read_at.to_owned()).expect("a moment"),
            repositories: BTreeMap::new(),
        };
        let dated = read("2027-01-01T00:00:00.000Z");
        assert!(dated.usable(at));
        assert!(dated.usable(at + USED_FOR_MS));
        assert!(!dated.usable(at + USED_FOR_MS + 1));
        assert!(!dated.usable(at - 1));
        assert!(ReadAt::try_from("a minute ago".to_owned()).is_err());
    }
}
