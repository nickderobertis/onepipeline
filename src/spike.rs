//! Prototypes of the `spike-host-actions` spike, off unless `ONEPIPELINE_SPIKE` names them.
//! Nothing here lands: it is the quickest code giving a trustworthy figure.
//!
//! - `together`: every question a plan's repositories raise is asked of GitHub at once.
//! - `once`: they are asked as one GraphQL question.
//! - `shared`: with either, an answer is kept in the runs root for the sixty seconds one
//!   process already keeps its own, so the driver an envelope is queued for does not ask again.
//! - `later`: a board write and a recovery pass are finished by a process left running.
//! - `streams`: a launch reads only the session streams about its repositories, side by side.
//! - `wake`: a driver and the reply waiting on it look for each other ten and five times as often.
//! - `apart`: an approval's authority is asked before the item journal's lock is taken.
//! - `checks`: a due expiry check is run by a process left running, and the read answers from
//!   the check's last recorded outcome.

use std::collections::{BTreeMap, BTreeSet};
use std::process::{Command, Stdio};
use std::sync::Mutex;

use serde_json::{json, Value};

pub(crate) fn on(name: &str) -> bool {
    std::env::var("ONEPIPELINE_SPIKE").is_ok_and(|named| named.split(',').any(|one| one == name))
}

/// What GitHub said of one repository: whether it is public, and what its default branch
/// requires where that was asked.
#[derive(Debug, Clone)]
pub(crate) struct Answer {
    at: u64,
    pub(crate) public: bool,
    pub(crate) required: Option<BTreeSet<String>>,
}

/// Every repository this process was asked about; its lock is held while GitHub is asked.
static SEEN: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());
static ANSWERS: Mutex<BTreeMap<String, Answer>> = Mutex::new(BTreeMap::new());

/// How long an answer is trusted: today's sixty seconds, and never one from before the file a
/// measurement names was last written, so a reply is met by a driver whose own answers have
/// lapsed without a minute's wait for each.
pub(crate) fn window(today: std::time::Duration) -> std::time::Duration {
    std::env::var_os("ONEPIPELINE_SPIKE_LAPSED")
        .and_then(|path| std::fs::metadata(path).ok()?.modified().ok()?.elapsed().ok())
        .map_or(today, |since| since.min(today))
}

fn slug(repo: &str) -> Option<&str> {
    repo.strip_prefix("github.com/").filter(|slug| slug.split('/').count() == 2)
}

fn kept_at() -> std::path::PathBuf {
    crate::ledger::runs_root().join(".spike-asked.json")
}

fn fresh(at: u64) -> bool {
    u128::from(crate::sys::now_millis().saturating_sub(at)) < window(std::time::Duration::from_secs(60)).as_millis()
}

pub(crate) fn answered(repo: &str) -> Option<Answer> {
    let slug = slug(repo)?;
    let own = ANSWERS.lock().ok()?.get(slug).filter(|a| fresh(a.at)).cloned();
    if !on("shared") || own.as_ref().is_some_and(|a| a.required.is_some()) {
        return own;
    }
    // One this process holds without what a merge requires gives way to a fuller one kept here.
    kept(slug).or(own)
}

fn kept(slug: &str) -> Option<Answer> {
    let kept: Value = serde_json::from_slice(&std::fs::read(kept_at()).ok()?).ok()?;
    let one = kept.get(slug)?;
    let answer = Answer {
        at: one["at"].as_u64().filter(|at| fresh(*at))?,
        public: one["public"].as_bool()?,
        required: one["required"]
            .as_array()
            .map(|names| names.iter().filter_map(|n| n.as_str().map(str::to_owned)).collect()),
    };
    ANSWERS.lock().ok()?.insert(slug.to_owned(), answer.clone());
    Some(answer)
}

fn gh(args: &[String]) -> (bool, String, String) {
    let program = std::env::var_os("ONEVCS_GH").unwrap_or_else(|| "gh".into());
    let done = Command::new(program).args(args).stdin(Stdio::null()).output();
    done.map_or((false, String::new(), String::new()), |done| {
        (
            done.status.success(),
            String::from_utf8_lossy(&done.stdout).into_owned(),
            String::from_utf8_lossy(&done.stderr).into_owned(),
        )
    })
}

/// Ask GitHub what is not already answered of `repos`; `gates` asks what a merge requires too.
pub(crate) fn ask<'a>(repos: impl IntoIterator<Item = &'a str>, gates: bool) {
    if !on("together") && !on("once") {
        return;
    }
    let lacking = |repo: &str| answered(repo).is_none_or(|a| gates && a.required.is_none());
    let repos: Vec<&str> = repos.into_iter().filter(|repo| slug(repo).is_some()).collect();
    let Ok(mut seen) = SEEN.lock() else { return };
    seen.extend(repos.iter().map(|repo| (*repo).to_owned()));
    // Looked at again under the lock: another thread's question may have answered it meanwhile.
    if !repos.iter().any(|repo| lacking(repo)) {
        return;
    }
    // A store asks about one repository at a time, so one that has to be asked about brings
    // along every other this process has met and no longer holds an answer for.
    let wanted: BTreeSet<&str> = seen.iter().filter(|repo| lacking(repo)).filter_map(|repo| slug(repo)).collect();
    let found = crate::spans::within("spike:ask", || {
        if on("once") {
            one_question(&wanted, gates)
        } else {
            at_once(&wanted, gates)
        }
    });
    let Ok(mut held) = ANSWERS.lock() else { return };
    held.extend(found);
    if on("shared") {
        let all: BTreeMap<&String, Value> = held
            .iter()
            .map(|(slug, a)| (slug, json!({"at": a.at, "public": a.public, "required": a.required})))
            .collect();
        let _ = crate::ledger::write_atomic(
            &kept_at(),
            &serde_json::to_vec(&all).unwrap_or_default(),
            crate::ledger::Durability::Projection,
        );
    }
}

/// The three REST reads of every repository, each on a thread of its own.
fn at_once(wanted: &BTreeSet<&str>, gates: bool) -> Vec<(String, Answer)> {
    let at = crate::sys::now_millis();
    let read = |path: String| gh(&["api".into(), path]);
    std::thread::scope(|scope| {
        let asked: Vec<_> = wanted
            .iter()
            .map(|slug| {
                let repository = scope.spawn(move || read(format!("repos/{slug}")));
                let rules = gates.then(|| {
                    (
                        scope.spawn(move || read(format!("repos/{slug}/rules/branches/main"))),
                        scope.spawn(move || {
                            read(format!("repos/{slug}/branches/main/protection/required_status_checks"))
                        }),
                    )
                });
                (*slug, repository, rules)
            })
            .collect();
        asked
            .into_iter()
            .filter_map(|(slug, repository, rules)| {
                let (ok, said, _) = repository.join().ok()?;
                let said: Value = serde_json::from_str(&said).ok().filter(|_| ok)?;
                let required = match rules {
                    None => None,
                    Some((rules, classic)) => {
                        let (ok, rules, _) = rules.join().ok()?;
                        let rules: Value = serde_json::from_str(&rules).ok().filter(|_| ok)?;
                        let mut names = contexts(rules.as_array()?.iter().filter_map(|rule| {
                            rule["parameters"]["required_status_checks"].as_array()
                        }));
                        let (ok, said, refused) = classic.join().ok()?;
                        if ok {
                            let said: Value = serde_json::from_str(&said).ok()?;
                            names.extend(strings(&said["contexts"]));
                        } else if !refused.contains("Branch not protected") {
                            return None;
                        }
                        Some(names)
                    }
                };
                Some((slug.to_owned(), Answer { at, public: said["visibility"] == "public", required }))
            })
            .collect()
    })
}

fn contexts<'a>(lists: impl Iterator<Item = &'a Vec<Value>>) -> BTreeSet<String> {
    lists.flatten().filter_map(|check| check["context"].as_str().map(str::to_owned)).collect()
}

fn strings(list: &Value) -> impl Iterator<Item = String> + '_ {
    list.as_array().into_iter().flatten().filter_map(|n| n.as_str().map(str::to_owned))
}

/// The same facts of every repository, as one GraphQL question.
fn one_question(wanted: &BTreeSet<&str>, gates: bool) -> Vec<(String, Answer)> {
    let at = crate::sys::now_millis();
    let mut query = String::from("query{");
    for (n, slug) in wanted.iter().enumerate() {
        let (owner, name) = slug.split_once('/').expect("two words");
        // What a merge requires makes the question slower to answer, so it is asked where it is read.
        let requires = if gates {
            " defaultBranchRef{rules(first:100){nodes{type parameters{...on RequiredStatusChecksParameters{\
             requiredStatusChecks{context}}}}} branchProtectionRule{requiredStatusCheckContexts}}"
        } else {
            ""
        };
        query.push_str(&format!("r{n}: repository(owner: \"{owner}\", name: \"{name}\"){{visibility{requires}}} "));
    }
    query.push('}');
    let (_, said, _) = gh(&["api".into(), "graphql".into(), "-f".into(), format!("query={query}")]);
    let Ok(said) = serde_json::from_str::<Value>(&said) else { return Vec::new() };
    wanted
        .iter()
        .enumerate()
        .filter_map(|(n, slug)| {
            let one = &said["data"][format!("r{n}")];
            if !gates {
                return Some(((*slug).to_owned(), Answer { at, public: one["visibility"].as_str()? == "PUBLIC", required: None }));
            }
            let branch = &one["defaultBranchRef"];
            let mut names = contexts(
                branch["rules"]["nodes"].as_array()?.iter().filter_map(|rule| rule["parameters"]["requiredStatusChecks"].as_array()),
            );
            names.extend(strings(&branch["branchProtectionRule"]["requiredStatusCheckContexts"]));
            Some(((*slug).to_owned(), Answer { at, public: one["visibility"].as_str()? == "PUBLIC", required: Some(names) }))
        })
        .collect()
}

/// A host answering only what was asked ahead of it.
pub(crate) struct Held(pub(crate) BTreeSet<String>);

fn unasked<T>() -> onevcs::Result<T> {
    Err(onevcs::Error::NotImplemented { operation: "spike" })
}

impl onevcs::RemoteHost for Held {
    fn authenticated_user(&self) -> onevcs::Result<String> {
        unasked()
    }
    fn open_change(&self, _: onevcs::ChangeSpec) -> onevcs::Result<onevcs::ChangeRequest> {
        unasked()
    }
    fn find_changes(&self, _: &str, _: &str) -> onevcs::Result<Vec<onevcs::ChangeRequest>> {
        unasked()
    }
    fn change_checks(&self, _: &onevcs::ChangeRequest) -> onevcs::Result<onevcs::ChangeChecks> {
        unasked()
    }
    fn check_log(&self, _: &onevcs::ChangeRequest, _: &onevcs::Check) -> onevcs::Result<onevcs::ArtifactId> {
        unasked()
    }
    fn merge(&self, _: &onevcs::ChangeRequest, _: onevcs::MergePolicy) -> onevcs::Result<onevcs::MergeOutcome> {
        unasked()
    }
    fn required_checks_on(&self, _: &str) -> onevcs::Result<onevcs::RequiredChecks> {
        Ok(onevcs::RequiredChecks { checks: self.0.clone(), unconsulted: BTreeMap::new() })
    }
}

pub(crate) const FINISH: &str = "ONEPIPELINE_SPIKE_FINISH";

/// Leave a process running that finishes `what` — `sweep`, `recover`, or the ids of the tasks a
/// write wrote — saying what it says into the item store's own log.
pub(crate) fn finish_later(what: &str) {
    use std::os::unix::process::CommandExt as _;
    let Ok(program) = std::env::current_exe() else { return };
    let log = crate::ledger::runs_root().join("human-items/finish.log");
    let said = std::fs::OpenOptions::new().create(true).append(true).open(log);
    let _ = Command::new(program)
        .args(["human-items", "list", "--json"])
        .env(FINISH, what)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(said.map_or_else(|_| Stdio::null(), Stdio::from))
        .process_group(0)
        .spawn();
}
