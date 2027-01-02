//! `onepipeline plan check`: the engine's own loader, and whatever checks the
//! consumer registered, behind one entry point.
//!
//! A consumer that wanted to know whether a plan would launch used to
//! re-implement this crate's loader in its own language, and a
//! re-implementation drifts: it passes plans the launch then refuses, and
//! refuses plans the launch would have taken. So the loader that runs here is
//! the launch's own — [`Store::read_plan`] and [`crate::graph::check`], which is
//! every refusal `start` makes before it dispatches anything and no other rule —
//! and a consumer's own rules become **checks this verb runs** rather than a
//! second implementation of that loader.
//!
//! The two kinds of refusal stay apart in the answer: the engine's carry
//! `source: "engine"` and come first — beside them, carrying `source: "onevcs"`, each
//! release adoption the linked `onevcs` says can never complete
//! ([`crate::adoptable`]) — and each registered check's follow in the
//! order its `--check` flags were given, carrying the path as it was given. A
//! check that could not be **run** is reported separately again, because reading
//! it as an accept is the one answer that stops anybody looking.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::checkouts::Fallback;
use crate::cli::PlanCheckArgs;
use crate::error::{Result, EXIT_QUEUED, EXIT_REFUSED, EXIT_SUCCESS};
use crate::human_items::HumanItemInput;
use crate::refusal::Refusal;
use crate::taskgraph::{Load, QualifiedId, Store};

/// The variable every registered check is spawned with.
///
/// It says which document shape is on the check's stdin, so a check written for
/// a later one can tell what it was handed rather than guessing from the keys.
pub const SCHEMA_ENV: &str = "ONEPIPELINE_PLAN_CHECK_SCHEMA";

/// The schema the document on a check's stdin is written at.
///
/// A string because [`SCHEMA_ENV`] is what carries it, and the environment is the
/// only place it appears: the document's own `schema_version` is the **plan's**,
/// which moves for its own reasons. So a check reads this one to know what shape
/// it was handed before it parses a byte of it.
pub const SCHEMA_VERSION: &str = "1";

/// The loader and every check accepted.
///
/// The three codes are the ones this crate already spends — a fourth would be a
/// code the contract does not name — and they are chosen to match the consuming
/// wrapper's own convention, so it forwards this status rather than translating
/// it.
const ACCEPTED: i32 = EXIT_SUCCESS;

const REFUSED: i32 = EXIT_QUEUED;

const NOT_ANSWERED: i32 = EXIT_REFUSED;

/// What `source` an engine refusal carries. A registered check's own is the
/// path the `--check` flag named, verbatim.
pub const ENGINE: &str = "engine";

/// Which side made one refusal.
///
/// Two cases rather than a string that is one of them by convention: the wire
/// value `engine` is reserved, and a `String` there would let a check registered
/// at a path spelled `engine` be indistinguishable inside this process from the
/// loader itself. What the two serialise to is the contract's, and it is written
/// at the boundary rather than carried around.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Source {
    Engine,
    /// A loader refusal whose rule and reason are the linked onevcs's.
    Onevcs,
    Check(String),
}

impl Serialize for Source {
    fn serialize<S: serde::Serializer>(
        &self,
        serializer: S,
    ) -> std::result::Result<S::Ok, S::Error> {
        match self {
            Self::Engine => serializer.serialize_str(ENGINE),
            Self::Onevcs => serializer.serialize_str(crate::adoptable::SOURCE),
            Self::Check(path) => serializer.serialize_str(path),
        }
    }
}

impl std::fmt::Display for Source {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Engine => formatter.write_str(ENGINE),
            Self::Onevcs => formatter.write_str(crate::adoptable::SOURCE),
            Self::Check(path) => formatter.write_str(path),
        }
    }
}

/// One refusal, from either side, as the answer carries it.
#[derive(Debug, Clone, PartialEq, Serialize)]
struct Reported {
    /// Which side made it.
    source: Source,
    /// Always present, and null where the refusal is about no one node.
    node: Option<String>,
    /// Always present, and null where it is about no one field.
    field: Option<String>,
    /// Why. Never empty: an engine refusal's is the sentence `start` prints,
    /// composed here, and a check's is [`Reason`], which refuses a blank one
    /// where it arrives.
    reason: Reason,
    /// The action item a registered check supplied beside this refusal: the one type a
    /// raise takes, so a host states it exactly as it would raise it. A check result is
    /// an observation, so nothing here raises it — only a refused `start` does. Omitted
    /// where the check supplied none, and on every engine refusal.
    #[serde(skip_serializing_if = "Option::is_none")]
    human_item: Option<HumanItemInput>,
}

/// One registered check this verb **started** and could not read an answer from.
///
/// Only a check something ran can carry an exit status, so this is the only
/// place one lives. A check the loader's own refusal stopped is not a value of
/// this type at all — [`Answered::LoaderRefused`] names those, and nothing there
/// can be given a status nothing produced.
#[derive(Debug, Clone, PartialEq)]
struct Unrunnable {
    /// The path as it was given.
    check: String,
    /// The status it exited with, where it got far enough to have one.
    exit_code: Option<i32>,
    /// What it said for itself, or why it never said anything.
    stderr: String,
}

/// What every registered check that did not answer is reported as.
///
/// One wire shape over two different facts, built at the boundary from whichever
/// case the answer is: a check this verb started has its own status and its own
/// words, and a check the loader stopped has neither — it has the one sentence
/// below, which is the same for every one of them.
#[derive(Debug, Serialize)]
struct NotRun<'a> {
    /// The path as it was given.
    check: &'a str,
    /// Always present, and null for anything nothing ran.
    exit_code: Option<i32>,
    /// What it said for itself, or why it never said anything.
    stderr: &'a str,
}

/// What a check the loader's refusal stopped is reported as having said.
const STOPPED_BY_THE_LOADER: &str = "the plan loader refused the project, so there was no loaded \
                                     plan to hand this check; it did not run";

/// What one registered check answered with.
///
/// External input, so an answer this build cannot read is a check that could not
/// be run rather than one that accepted: `deny_unknown_fields` is what makes a
/// misspelled key say so instead of being dropped into an empty accept, and
/// **no key here carries a default** — the contract states each one as always
/// present, and a missing `refusals` read as an empty list is exactly the false
/// accept this verb exists to stop.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Answer {
    refusals: Vec<AnswerRefusal>,
}

/// One refusal a registered check made.
///
/// `node` and `field` are `Option` because their **value** may be null, not
/// because the key may be absent: [`absent_key`] holds every one of the three to
/// being *there*, which is what the contract says of each.
///
/// `human_item` is the one key that may be absent, and absent is none: a check that
/// supplies no item answers exactly as it did before the key existed. One that is there
/// is decoded as the raise input it is and held to the raise's own checks, so an item no
/// raise would take makes the whole answer one this build cannot read.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct AnswerRefusal {
    node: Option<String>,
    field: Option<String>,
    reason: Reason,
    #[serde(default, deserialize_with = "raisable")]
    human_item: Option<HumanItemInput>,
}

fn raisable<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> std::result::Result<Option<HumanItemInput>, D::Error> {
    let Some(item) = Option::<HumanItemInput>::deserialize(deserializer)? else {
        return Ok(None);
    };
    crate::human_items::validate_input(&item).map_err(serde::de::Error::custom)?;
    Ok(Some(item))
}

/// A refusal's own words, which are never empty.
///
/// The invariant is in the type rather than in a pass afterwards: a blank reason
/// is a refusal that says nothing, and reading one is how a consumer ends up
/// with a plan refused for no stated cause. Deserialising is where it is
/// enforced, because that is where the value arrives.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(transparent)]
struct Reason(String);

impl<'de> Deserialize<'de> for Reason {
    fn deserialize<D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> std::result::Result<Self, D::Error> {
        let said = String::deserialize(deserializer)?;
        if said.trim().is_empty() {
            return Err(serde::de::Error::custom(
                "a refusal's reason is the whole of what it says, and this one is blank",
            ));
        }
        Ok(Self(said))
    }
}

/// Read one project, run every registered check over it, and report.
pub(crate) fn check(args: &PlanCheckArgs) -> Result<i32> {
    match load_and_check(args) {
        Ok(answered) => Ok(report(args, &answered)),
        // The project could not be read at all — no binary, a store that
        // answered badly, an id naming nothing. `--json` still prints exactly
        // one object, because a consumer parses this verb's stdout without first
        // asking which failure it met; the diagnosis goes to stderr, where every
        // other refusal this binary makes goes.
        Err(error) => {
            eprintln!("onepipeline: {error}");
            // A project nothing could read is the one answer that must never
            // look like a plan that passed, and it is a case of the type rather
            // than a flag beside it.
            Ok(report(args, &Answered::Unreadable))
        }
    }
}

/// `onepipeline plan task`: the task a fresh dispatch of one node, or one of its steps, would
/// be composed with from the plan at rest, through the dispatch's own composition.
pub(crate) fn task(args: &crate::cli::PlanTaskArgs) -> Result<i32> {
    let store = Store::discovered()?;
    let project: QualifiedId = args.project.parse()?;
    let plan = match store.read_plan(&project) {
        Ok(read) => read.plan,
        Err(Load::Unreadable(error)) => return Err(error),
        Err(Load::Refused(refusal)) => return Err(refusal.into()),
    };
    let node = plan
        .tasks
        .iter()
        .find(|node| node.id == args.node)
        .ok_or_else(|| {
            crate::error::Error::Invalid(format!("{} holds no node '{}'", args.project, args.node))
        })?;
    let boundary = crate::boundary::section(&crate::boundary::of_run(&plan), &plan, node);
    let task = crate::composition::at_rest(node, args.step.as_deref(), boundary.as_deref())
        .map_err(crate::error::Error::Invalid)?;
    if args.json {
        println!(
            "{}",
            json!({"node": args.node, "step": args.step, "task": task})
        );
    } else {
        print!("{task}");
        if !task.ends_with('\n') {
            println!();
        }
    }
    Ok(ACCEPTED)
}

/// Validate node overrides against the same effective graphs a launch uses.
fn check_node_sets(plan: &crate::plan::Plan) -> std::result::Result<(), Refusal> {
    let overridden = |node: &crate::plan::Node| !node.sets.is_empty() || !node.skills.is_empty();
    if !plan.tasks.iter().any(overridden) {
        return Ok(());
    }
    let base = std::env::current_dir()
        .map_err(|why| Refusal::plain(format!("cannot read the launch directory: {why}")))?;
    let default = crate::driver::resolve_graph(&crate::engine::configured_node_graph(), &base)
        .map_err(|why| Refusal::plain(why.to_string()))?;
    let mut resolved = plan.clone();
    crate::driver::resolve_plan_graphs(&mut resolved, &base)
        .map_err(|why| Refusal::plain(why.to_string()))?;
    for node in &resolved.tasks {
        if overridden(node) {
            let field = if node.sets.is_empty() {
                "skills"
            } else {
                "sets"
            };
            crate::graph::validate_dispatch_sets(node, &default, &[])
                .map_err(|why| Refusal::node(&node.id, why.to_string()).field(field))?;
            crate::sealed::node_domain(node, &default, &[])
                .map_err(|why| Refusal::node(&node.id, why.to_string()).field(field))?;
        }
    }
    Ok(())
}

/// Read the project, and evaluate everything a launch of it would refuse.
///
/// It **spawns** each registered check, which is the half of this verb that is not a
/// read at all. `Err` is the project not being readable, which is a different answer
/// from a plan the schema refuses: see [`Load`].
fn load_and_check(args: &PlanCheckArgs) -> Result<Answered> {
    let store = Store::discovered()?;
    let project: QualifiedId = args.project.parse()?;
    // The host root and the rendered-only check, by the two rungs this verb has — the
    // flag, then the environment — exactly as `start` reads them above its launch config.
    let working_dir = std::env::current_dir().map_err(|error| {
        crate::error::Error::Invalid(format!("the working directory cannot be read: {error}"))
    })?;
    let templates = crate::templates::Launch {
        root: crate::templates::resolve_root(
            args.template_root.as_deref(),
            None,
            &working_dir,
            &working_dir,
        )?,
        require_rendered: crate::templates::resolve_require_rendered(args.require_rendered, None)?,
    };

    // A check is handed the *loaded* plan, so a store that refuses to load it leaves
    // nothing to hand one. Reporting each as not run is the whole point: a check that
    // never ran has said nothing, and reading its silence as an accept is what a
    // drifting re-implementation already did once.
    // One question for the whole plan: what each repository's merge requires is asked with
    // whether it is public, which the loader reads first.
    let mut repositories = crate::boundary::Onevcs::of_a_whole_plan();
    let read = match store.read_plan_by(&project, &mut repositories) {
        Err(Load::Unreadable(error)) => return Err(error),
        Err(Load::Refused(refusal)) => {
            return Ok(Answered::LoaderRefused {
                refusals: vec![engine_refusal(refusal)],
                stopped: stopped(args),
            })
        }
        Ok(read) => read,
    };
    // A node the read could not ask a private source about loads, and `start` holds
    // it: said here as `start` says it, on stderr, so this verb's stdout stays the one
    // document a consumer parses.
    if let Some(notice) =
        crate::unanswered::notice(&crate::unanswered::launched(&read.plan, &read.unanswered))
    {
        eprintln!("{notice}");
    }
    let mut checks = Vec::with_capacity(args.checks.len());
    let mut unregistrable = Vec::new();
    for path in &args.checks {
        match Registered::path(path) {
            Ok(check) => checks.push(check),
            Err(why) => unregistrable.push(Unrunnable {
                check: path.display().to_string(),
                exit_code: None,
                stderr: why.to_string(),
            }),
        }
    }
    let evaluated = preflight(&Inputs {
        read: &read,
        project: &project,
        templates: &templates,
        launch_dir: &working_dir,
        inherited: &std::collections::BTreeSet::new(),
        checks: &checks,
        user_words: if args.verify_user_words {
            crate::user_words::Claims::Verified
        } else {
            crate::user_words::Claims::Shaped
        },
        verb: Verb::Check,
        required_checks: repositories.required(),
        listed: repositories.listed(),
    })?;
    evaluated.notify();
    let Preflight {
        refusals,
        mut unrunnable,
        ..
    } = evaluated;
    unrunnable.splice(0..0, unregistrable);
    Ok(Answered::Evaluated {
        refusals,
        unrunnable,
    })
}

/// Which verb a preflight is evaluated for: the two differ only in what `start` checks
/// elsewhere, against what its own launch states.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Verb {
    /// `plan check`, which also holds each node's graph overrides to the default
    /// graphs and asks whether each merge-path-verified criterion names a check its
    /// merge path runs.
    Check,
    /// `start`, which resolves graph overrides against its own launch's sets.
    Start,
}

/// What one preflight evaluates.
pub(crate) struct Inputs<'a> {
    pub(crate) read: &'a crate::taskgraph::Read,
    pub(crate) project: &'a QualifiedId,
    /// The host's template root and rendered-only check.
    pub(crate) templates: &'a crate::templates::Launch,
    /// Where the launch runs from.
    pub(crate) launch_dir: &'a Path,
    /// The nodes the launch carries on as settled, which it never dispatches again.
    pub(crate) inherited: &'a std::collections::BTreeSet<&'a str>,
    /// Every registered check, in order.
    pub(crate) checks: &'a [Registered],
    /// How far the plan's claims to the user's words are held.
    pub(crate) user_words: crate::user_words::Claims,
    pub(crate) verb: Verb,
    /// What the host said a merge requires as the plan was loaded, where it was asked.
    pub(crate) required_checks: Option<&'a crate::channel::layout::RequiredChecksRead>,
    /// What this host registers, where it was read beside that question.
    pub(crate) listed: Option<crate::merge_path::Listing>,
}

/// Every defect a launch of one plan would be refused for, gathered in one pass.
#[derive(Debug, Default)]
pub(crate) struct Preflight {
    /// Each refusal: the engine's, then `onevcs`'s, then each check's in order.
    refusals: Vec<Reported>,
    /// Every check that was started and could not answer.
    unrunnable: Vec<Unrunnable>,
    /// Every preferred execution checkout this host does not have.
    fallbacks: Vec<Fallback>,
}

impl Preflight {
    /// Nothing refused the plan and every check answered.
    pub(crate) fn accepted(&self) -> bool {
        self.refusals.is_empty() && self.unrunnable.is_empty()
    }

    /// Say, on stderr, each execution checkout a launch falls back from.
    pub(crate) fn notify(&self) {
        for fallback in &self.fallbacks {
            eprintln!("{}", fallback.notice());
        }
    }

    /// Each item the checks supplied, once per dedup key, in the order they were
    /// supplied: the first refusal to name a key is the one whose item is raised.
    fn items(&self) -> Vec<&HumanItemInput> {
        let mut seen = std::collections::BTreeSet::new();
        self.refusals
            .iter()
            .filter_map(|refusal| refusal.human_item.as_ref())
            .filter(|item| seen.insert(item.dedup_key.as_str()))
            .collect()
    }
}

/// Evaluate everything `start` refuses before any run exists, gathering every defect
/// rather than stopping at the first: the plan's own rules, its claims to the user's
/// words, its templates, its repositories on this host, its release adoptions and every
/// registered check — each of which needs only the loaded plan, so none waits on
/// another. `plan check` and `start` both ask this, so the plan one accepts under a set
/// of checks is the plan the other launches.
///
/// # Errors
///
/// Only a claim to the user's words that could not be checked at all, which is
/// could-not-check rather than any answer about the plan.
pub(crate) fn preflight(inputs: &Inputs<'_>) -> Result<Preflight> {
    let read = inputs.read;
    let plan = &read.plan;
    let mut found = Preflight::default();
    let mut engine: Vec<Refusal> = Vec::new();
    engine.extend(crate::graph::check(plan).err());
    if inputs.verb == Verb::Check {
        engine.extend(check_node_sets(plan).err());
    }
    engine.extend(crate::user_words::plan_claims(
        read,
        inputs.project.as_str(),
        inputs.user_words,
    )?);
    engine.extend(
        crate::templates::check_plan(inputs.templates, read, inputs.launch_dir, inputs.inherited)
            .err(),
    );
    match crate::checkouts::resolve(plan) {
        Ok(resolved) => {
            engine.extend(resolved.refusals);
            found.fallbacks = resolved.fallbacks;
        }
        Err(why) => found.unrunnable.push(Unrunnable {
            check: crate::adoptable::SOURCE.to_owned(),
            exit_code: None,
            stderr: why,
        }),
    }
    found
        .refusals
        .extend(engine.into_iter().map(engine_refusal));
    // Whether each release adoption can ever complete, which is onevcs's to say. Every
    // `never-completes` rule is its own refusal; an unanswered one is a notice on stderr
    // and refuses nothing.
    let adoptions = crate::adoptable::ask(plan, |_| true);
    adoptions.report_unanswered();
    found
        .refusals
        .extend(adoptions.refused.iter().map(|refused| Reported {
            source: Source::Onevcs,
            node: Some(refused.node.clone()),
            field: Some(refused.field().to_owned()),
            reason: Reason(refused.detail()),
            human_item: None,
        }));
    if inputs.verb == Verb::Check {
        // Whether every merge-path-verified criterion names a check its repository's
        // merge path runs, as the linked onevcs answers it: each refusal is the
        // engine's, and a host that could not answer leaves the node not answered —
        // neither an accept nor a refusal.
        let stated: Vec<crate::merge_path::Stated> = plan
            .tasks
            .iter()
            .flat_map(|node| crate::merge_path::stated(node, crate::merge_path::Scope::Whole))
            .collect();
        for finding in
            crate::merge_path::check(&stated, inputs.required_checks, inputs.listed.clone())
        {
            if finding.verdict == crate::merge_path::Verdict::Refused {
                found.refusals.push(Reported {
                    source: Source::Engine,
                    node: Some(finding.node),
                    field: Some(finding.field.as_str().to_owned()),
                    reason: Reason(finding.reason),
                    human_item: None,
                });
            } else {
                found.unrunnable.push(Unrunnable {
                    check: crate::adoptable::SOURCE.to_owned(),
                    exit_code: None,
                    stderr: format!("node '{}': not answered: {}", finding.node, finding.reason),
                });
            }
        }
    }
    if inputs.checks.is_empty() {
        return Ok(found);
    }
    // A document this build cannot write is one no check can be handed, so every
    // registered check is one that could not be run rather than one handed a plan with
    // a node missing from it.
    match document(read, inputs.project) {
        Ok(document) => {
            for check in inputs.checks {
                match offer(check, &document) {
                    Ok(answered) => found.refusals.extend(answered),
                    Err(why) => found.unrunnable.push(why),
                }
            }
        }
        Err(why) => found
            .unrunnable
            .extend(inputs.checks.iter().map(|check| Unrunnable {
                check: check.named.clone(),
                exit_code: None,
                stderr: why.clone(),
            })),
    }
    Ok(found)
}

/// Every registered check, in flag order, by the path it was given as.
fn stopped(args: &PlanCheckArgs) -> Vec<String> {
    args.checks
        .iter()
        .map(|path| path.display().to_string())
        .collect()
}

/// What this verb has to say about one project.
///
/// One case per way this verb can end, so that the combinations it has no way to
/// reach cannot be built: a plan the loader refused holds the loader's one
/// refusal and no check's, because none was handed anything, and a plan it
/// accepted holds no engine refusal at all. Acceptance and the exit status are
/// **derived** from the case rather than carried beside it — a boolean argument
/// could say a plan was accepted while the lists beside it held refusals, and
/// that is the one answer this verb must never be able to give.
enum Answered {
    /// The project could not be read at all, so nothing was loaded, nothing was
    /// checked, and nothing accepted it.
    Unreadable,
    /// The store refused to load the plan, which is where it stops: that refusal, and
    /// no loaded plan to hand a check.
    LoaderRefused {
        /// The loader's own refusal, which is the only one this case can hold.
        refusals: Vec<Reported>,
        /// Every registered check, in flag order, by the path it was given as.
        /// None of them ran, and none of them can carry an exit status.
        stopped: Vec<String>,
    },
    /// The plan loaded, so everything a launch refuses was evaluated: the engine's
    /// refusals, `onevcs`'s, and every registered check's, together.
    Evaluated {
        /// Every refusal: the engine's, then `onevcs`'s, then each check's in the order
        /// its flag was given.
        refusals: Vec<Reported>,
        /// Every check this verb started and could not read an answer from.
        unrunnable: Vec<Unrunnable>,
    },
}

impl Answered {
    /// Nothing refused it and every check ran.
    fn accepted(&self) -> bool {
        matches!(
            self,
            Self::Evaluated {
                refusals,
                unrunnable,
            } if refusals.is_empty() && unrunnable.is_empty()
        )
    }

    fn refusals(&self) -> &[Reported] {
        match self {
            Self::Unreadable => &[],
            Self::LoaderRefused { refusals, .. } => refusals,
            Self::Evaluated { refusals, .. } => refusals,
        }
    }

    /// Every registered check that did not answer, in the one wire shape.
    fn not_run(&self) -> Vec<NotRun<'_>> {
        match self {
            Self::Unreadable => Vec::new(),
            Self::LoaderRefused { stopped, .. } => stopped
                .iter()
                .map(|check| NotRun {
                    check,
                    exit_code: None,
                    stderr: STOPPED_BY_THE_LOADER,
                })
                .collect(),
            Self::Evaluated { unrunnable, .. } => unrunnable
                .iter()
                .map(|report| NotRun {
                    check: &report.check,
                    exit_code: report.exit_code,
                    stderr: &report.stderr,
                })
                .collect(),
        }
    }

    /// The status this answer exits with.
    fn exit_code(&self) -> i32 {
        match self {
            Self::Unreadable => NOT_ANSWERED,
            // A check the loader's own refusal stopped was never asked, and the
            // refusal it was stopped by is what the status reports.
            Self::LoaderRefused { .. } => REFUSED,
            // A check this verb *started* and could not read is the exit-2 case
            // instead: what it would have said is unknown, and nothing else in
            // the answer stands in for it.
            Self::Evaluated {
                refusals,
                unrunnable,
            } => {
                if !unrunnable.is_empty() {
                    NOT_ANSWERED
                } else if refusals.is_empty() {
                    ACCEPTED
                } else {
                    REFUSED
                }
            }
        }
    }
}

fn report(args: &PlanCheckArgs, answered: &Answered) -> i32 {
    print(args, answered);
    answered.exit_code()
}

fn print(args: &PlanCheckArgs, answered: &Answered) {
    let accepted = answered.accepted();
    let refusals = answered.refusals();
    let unrunnable = answered.not_run();
    if args.json {
        // The project as it was named: an id this build could not even parse is
        // still the one the caller asked about.
        let answer = json!({
            "project": args.project,
            "accepted": accepted,
            "refusals": refusals,
            "unrunnable": unrunnable,
        });
        // Built from `json!` over types that serialise, so there is nothing here
        // that can fail to render — and a check that answered would rather be
        // reported than lost to a fallible print.
        println!("{answer}");
        return;
    }

    let (said, diagnosed) = rendered(&args.project, answered);
    for line in said {
        println!("{line}");
    }
    // A check that could not be run is the exit-2 diagnosis rather than an
    // answer about the plan, so it goes where this binary's diagnoses go.
    for line in diagnosed {
        eprintln!("{line}");
    }
}

/// The human report: what goes to stdout — each refusal, then the acceptance — and the
/// diagnosis of each check that could not be run, which goes to stderr.
fn rendered(project: &str, answered: &Answered) -> (Vec<String>, Vec<String>) {
    let accepted = answered.accepted();
    let refusals = answered.refusals();
    let unrunnable = answered.not_run();
    let mut said = Vec::new();
    let mut diagnosed = Vec::new();
    for refusal in refusals {
        said.push(format!(
            "{}: {}{}{}",
            refusal.source,
            refusal
                .node
                .as_ref()
                .map(|node| format!("node '{node}': "))
                .unwrap_or_default(),
            refusal
                .field
                .as_ref()
                .map(|field| format!("`{field}`: "))
                .unwrap_or_default(),
            refusal.reason.0
        ));
    }
    for report in &unrunnable {
        diagnosed.push(format!(
            "{}: could not be run ({}): {}",
            report.check,
            report.exit_code.map_or_else(
                || "no exit status".to_owned(),
                |code| format!("exit {code}")
            ),
            report.stderr
        ));
    }
    if accepted {
        said.push(format!("{project}: accepted"));
    }
    (said, diagnosed)
}

fn engine_refusal(refusal: Refusal) -> Reported {
    Reported {
        source: Source::Engine,
        node: refusal.node,
        field: refusal.field,
        reason: Reason(refusal.message),
        human_item: None,
    }
}

/// The document a registered check is handed on its stdin.
///
/// `name` and `goal` are written even where the plan states neither, because a
/// check reads a key that is there and null rather than discovering that this
/// plan happens to omit it. Each task is the engine's own loaded node — every
/// default resolved, the repository identity taken off whichever spelling the
/// store held it in, and each dependency resolved to a node id — with the
/// store's own metadata map for that task beside it, verbatim: a consumer's
/// checks read keys outside this crate's reserved namespace, and dropping them
/// would leave those checks unable to run here at all.
///
/// `project` is the qualified id — `<source>:<native id>` — of the project the
/// document was loaded from, so a check that keeps its own record per project
/// reads which one it is checking rather than recovering it from a task.
///
/// Written to bytes once rather than per check, so "one document, handed to every
/// check" holds by construction. `Err` is a document this build could not write:
/// the caller turns it into every check being one that could not be run, since a
/// node replaced by an empty object would have a check answering about a plan the
/// engine never loaded.
fn document(
    read: &crate::taskgraph::Read,
    project: &QualifiedId,
) -> std::result::Result<Vec<u8>, String> {
    let mut tasks = Vec::with_capacity(read.plan.tasks.len());
    for node in &read.plan.tasks {
        let mut written = serde_json::to_value(node).map_err(|error| {
            format!(
                "the loaded node {} could not be written as JSON, so there is no document to \
                 hand a check: {error}",
                node.id
            )
        })?;
        if let Some(map) = written.as_object_mut() {
            map.insert(
                "metadata".to_owned(),
                json!(read.metadata.get(&node.id).cloned().unwrap_or_default()),
            );
        }
        tasks.push(written);
    }
    serde_json::to_vec(&json!({
        "schema_version": read.plan.schema_version,
        "project": project.as_str(),
        "name": read.plan.name,
        "goal": read.plan.goal,
        "concurrency": read.plan.concurrency,
        "tasks": tasks,
    }))
    .map_err(|error| {
        format!("the loaded plan could not be written as JSON, so there is no document to hand a check: {error}")
    })
}

/// Offer the plan to one registered check.
///
/// A refusals list is an answer rather than a failure to answer, so `Ok` covers
/// a check that refused as well as one that accepted. Only [`Unrunnable`] is the
/// could-not-be-run the contract reports apart from a refusal.
fn offer(check: &Registered, document: &[u8]) -> std::result::Result<Vec<Reported>, Unrunnable> {
    let named = check.named.clone();
    let cannot = |exit_code: Option<i32>, stderr: String| Unrunnable {
        check: named.clone(),
        exit_code,
        stderr,
    };
    let resolved = Path::new(check.argv.program());
    let _span = crate::spans::child(resolved.as_os_str());
    let mut child = Command::new(resolved)
        .args(check.argv.arguments())
        .env(SCHEMA_ENV, SCHEMA_VERSION)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| {
            cannot(
                None,
                format!("{} cannot be run: {error}", resolved.display()),
            )
        })?;
    if let Some(stdin) = child.stdin.as_mut() {
        // A check that read what it wanted and closed its stdin is answering,
        // not failing, so a broken pipe here is left to the answer to settle.
        let _ = stdin.write_all(document);
    }
    drop(child.stdin.take());
    // Both streams, bounded and read at once. A check is somebody else's
    // program: reading either without a bound lets it exhaust this process's
    // memory before a byte of it has been validated, and reading them one after
    // the other deadlocks against a check that fills the pipe this one is not
    // draining. Each handle is dropped at its bound, which is what stops a check
    // that keeps writing rather than leaving it blocked on a pipe nobody reads.
    let mut out = child.stdout.take();
    let mut err = child.stderr.take();
    let reading = std::thread::Builder::new()
        // Dropped inside the thread, at its bound, for the reason above.
        .spawn(move || err.as_mut().map(bounded).unwrap_or_default())
        .map_err(|error| {
            // A host that cannot start this thread is a host this check cannot
            // be read on: what is left is to read the two streams one after the
            // other, which is the deadlock the thread is here to avoid. So the
            // check is one that could not be run — and the process started for
            // it is ended rather than left holding a pipe nobody drains.
            let _ = child.kill();
            let _ = child.wait();
            cannot(
                None,
                format!(
                    "{named} ran, and this process could not start the thread that reads its \
                     stderr, so nothing here can read what it answered: {error}"
                ),
            )
        })?;
    let stdout = out.as_mut().map(bounded).unwrap_or_default();
    drop(out);
    // A reader that panicked has read nothing, and nothing is exactly what a
    // check that wrote no stderr leaves behind — so the two are kept apart here
    // rather than collapsed into one empty string: this check could not be read,
    // which is a check that could not be run.
    let stderr_bytes = match reading.join() {
        Ok(read) => read,
        Err(_) => {
            let _ = child.kill();
            let _ = child.wait();
            return Err(cannot(
                None,
                format!(
                    "{named} ran, and the thread reading its stderr panicked, so nothing here \
                     can read what it answered"
                ),
            ));
        }
    };
    let status = child
        .wait()
        .map_err(|error| cannot(None, format!("{named} could not be waited for: {error}")))?;
    // The overrun is said rather than dropped: a diagnosis cut off at the bound
    // reads as the whole of what a check said, and a reader acting on it would
    // be acting on a sentence that stops mid-word.
    let stderr = match String::from_utf8_lossy(&stderr_bytes.said).trim() {
        said if stderr_bytes.past_the_bound => {
            format!("{said} […truncated at the {MAX_ANSWER_BYTES} bytes this build reads]")
        }
        said => said.to_owned(),
    };
    if !status.success() {
        return Err(cannot(status.code(), stderr));
    }
    if stdout.past_the_bound {
        return Err(cannot(
            status.code(),
            format!("answered with more than the {MAX_ANSWER_BYTES} bytes this build reads"),
        ));
    }
    // The keys the contract states as **always present**, checked before the
    // answer is typed: serde reads an absent `Option` field as null, so a check
    // omitting `node`, `field`, or `refusals` itself would otherwise be read as
    // having said something it did not.
    let answered: Value = serde_json::from_slice(&stdout.said).map_err(|error| {
        cannot(
            status.code(),
            format!(
                "answered with something this build cannot read: {error}; it said {:?}{}",
                String::from_utf8_lossy(&stdout.said).trim(),
                if stderr.is_empty() {
                    String::new()
                } else {
                    format!(" (stderr: {stderr})")
                }
            ),
        )
    })?;
    if let Some(key) = absent_key(&answered) {
        return Err(cannot(
            status.code(),
            format!("answered with no `{key}`, which a check's answer always carries"),
        ));
    }
    let answer: Answer = serde_json::from_value(answered).map_err(|error| {
        cannot(
            status.code(),
            format!(
                "answered with something this build cannot read: {error}; it said {:?}{}",
                String::from_utf8_lossy(&stdout.said).trim(),
                if stderr.is_empty() {
                    String::new()
                } else {
                    format!(" (stderr: {stderr})")
                }
            ),
        )
    })?;
    Ok(answer
        .refusals
        .into_iter()
        .map(|refusal| Reported {
            source: Source::Check(named.clone()),
            node: refusal.node,
            field: refusal.field,
            reason: refusal.reason,
            human_item: refusal.human_item,
        })
        .collect())
}

/// The first key the contract requires that this answer does not carry.
///
/// Presence only: what each one *is* is the schema's, which reads it next. An
/// answer that is not an object at all, or whose `refusals` is not a list, has
/// no key to name and is left to that reading to refuse by type.
fn absent_key(answered: &Value) -> Option<String> {
    let object = answered.as_object()?;
    if !object.contains_key("refusals") {
        return Some("refusals".to_owned());
    }
    let refusals = object.get("refusals")?.as_array()?;
    for refusal in refusals {
        let stated = refusal.as_object()?;
        for key in ["node", "field", "reason"] {
            if !stated.contains_key(key) {
                return Some(format!("refusals[].{key}"));
            }
        }
    }
    None
}

/// The most of one check's stdout or stderr this build reads.
///
/// A refusals list is a handful of sentences and a diagnosis is a few lines, so
/// this is past anything a check has to say by any margin — and it is the bound
/// that keeps somebody else's program from exhausting this process before a byte
/// of what it wrote has been validated.
const MAX_ANSWER_BYTES: u64 = 1 << 20;

#[derive(Default)]
struct Bounded {
    said: Vec<u8>,
    /// Whether there was more, which makes the answer one this build cannot
    /// read rather than a truncated one it acts on.
    past_the_bound: bool,
}

/// How much past the bound a stream is drained before the handle is dropped.
///
/// What is **kept** is bounded by [`MAX_ANSWER_BYTES`]; what is *read* runs on a
/// little further, discarded, so a check that answered too much still gets to
/// finish writing and exit for itself. Without it the dropped pipe kills the
/// check mid-sentence and its overrun is reported as a bare signal exit instead
/// of as the answer nobody could read. A check still writing past this is one
/// nothing is waiting for any longer, and dropping the handle is what ends it.
const DRAIN_BYTES: u64 = 8 * MAX_ANSWER_BYTES;

/// Read one stream to the bound, and say whether it reached it.
fn bounded(stream: &mut impl std::io::Read) -> Bounded {
    let mut said = Vec::new();
    // So a stream sitting exactly on the bound is not reported as having
    // overrun it.
    let read = stream.take(MAX_ANSWER_BYTES + 1).read_to_end(&mut said);
    let past_the_bound = read.is_ok() && said.len() as u64 > MAX_ANSWER_BYTES;
    said.truncate(usize::try_from(MAX_ANSWER_BYTES).unwrap_or(usize::MAX));
    if past_the_bound {
        // Nothing is kept: this only lets the writer finish.
        let _ = std::io::copy(&mut stream.take(DRAIN_BYTES), &mut std::io::sink());
    }
    Bounded {
        said,
        past_the_bound,
    }
}

/// One registered check: the program it is spawned as and its arguments, with no shell
/// between them, and how its refusals name it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Registered {
    /// What is spawned.
    argv: crate::filter::Argv,
    /// The `source` its refusals carry and the `check` its failures name.
    named: String,
}

impl Registered {
    /// A check registered by `--check <PATH>`: that one executable, resolved against the
    /// working directory, which is also the one the check itself runs in — a consumer
    /// registers a check beside the plan it is checking, and a path that resolved against
    /// anything else would name a different file to the two sides. Named by the path as
    /// it was given.
    ///
    /// # Errors
    ///
    /// A path that is blank, which names no program.
    pub(crate) fn path(path: &Path) -> Result<Self> {
        Ok(Self {
            argv: crate::filter::Argv::new(vec![resolve(path).display().to_string()])?,
            named: path.display().to_string(),
        })
    }

    /// A check a launch config's `checks` registers: its argv run as the document wrote
    /// it, from the launch directory, and named by its words joined with one space.
    pub(crate) fn argv(argv: &crate::filter::Argv) -> Self {
        Self {
            argv: argv.clone(),
            named: argv.spelled(),
        }
    }
}

/// The refusal of a `start` its preflight did not accept, after raising every item its
/// registered checks supplied.
///
/// Each item is raised once per dedup key through the host's human-item store under
/// `runs_root`, configured from `launch_dir`; raising one again finds the item already
/// there, so repeated starts ask nothing twice. An item that could not be raised is said
/// beside the defects it was supplied for, and never lets the launch go ahead: what is
/// returned is always a refusal (exit 2), carrying the report `plan check` prints — each
/// refusal naming its source, node, field and reason, then each check that could not be
/// run — then each item raised and each that could not be.
pub(crate) fn refuse_start(
    preflight: &Preflight,
    project: &str,
    runs_root: &Path,
    launch_dir: &Path,
) -> crate::error::Error {
    let answered = Answered::Evaluated {
        refusals: preflight.refusals.clone(),
        unrunnable: preflight.unrunnable.clone(),
    };
    let (said, diagnosed) = rendered(project, &answered);
    let mut report = said;
    report.extend(diagnosed);
    let items = preflight.items();
    if !items.is_empty() {
        match crate::human_items::HumanItems::open(runs_root, launch_dir) {
            Err(why) => {
                report.extend(items.iter().map(|item| {
                    format!("human item '{}' could not be raised: {why}", item.dedup_key)
                }))
            }
            Ok(store) => {
                for item in items {
                    match store.raise_supplied(item.clone()) {
                        Ok(receipt) => report.push(format!(
                            "raised human item {} ('{}'): {}",
                            receipt.item.item.id, item.dedup_key, item.title
                        )),
                        Err(why) => report.push(format!(
                            "human item '{}' could not be raised: {why}",
                            item.dedup_key
                        )),
                    }
                }
            }
        }
    }
    crate::error::Error::Refused(format!(
        "{project} was refused before any run was started:\n{}",
        report.join("\n")
    ))
}

/// A relative path against the working directory; anything else as it was given.
///
/// `./<path>` rather than `current_dir`: the same directory, since nothing here
/// changes the child's, and the leading `.` is what keeps a bare `check.sh` a
/// file beside the plan rather than a PATH lookup.
fn resolve(path: &Path) -> PathBuf {
    if path.is_absolute() {
        return path.to_path_buf();
    }
    Path::new(".").join(path)
}
