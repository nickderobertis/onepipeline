//! A `gh` executable, scripted from a directory.
//!
//! **Not a double for a sibling.** `onepipeline` calls `onevcs` as a library, so
//! nothing in this repository stands in for it any more; what stands in here is
//! *GitHub*, at `onevcs`'s own documented `ONEVCS_GH` override — the seam that
//! library declares precisely so a journey can decide what the host does without
//! a network or a credential. Everything on the repository side stays real: a
//! journey that reaches this has already cloned, committed, gated, and pushed
//! with real git against a real origin on disk.
//!
//! It answers exactly the `gh` invocations `onevcs::GitHub` makes and **refuses
//! everything else**, argument by argument: every flag that library passes is
//! required here, and an invocation carrying one it does not pass is refused. A
//! double is worth what it refuses — one that shrugged off an unknown flag would
//! let this stack reach the real `gh` with an argument it has never taken and
//! keep the suite green. `tests/smoke/` runs the same publication against the
//! real `gh`, which is what holds the shapes below honest.
//!
//! Two endings, because they are the two a host decides: a change request the
//! host **merged**, when `gh.merged` is scripted, and one it is holding
//! otherwise. Which of those a publication settles on is the repository's
//! policy, not this program's.
//!
//! And one non-ending: `gh.outage` makes this host **unreachable**, which is not
//! a decision about a change request but the absence of one. It is how a journey
//! reaches a publication whose push landed and whose merge path then could not be
//! read at all. Empty, it lasts: every invocation is refused, which is the host
//! that never comes back. Holding a **count**, it is the outage that ends — that
//! many invocations are refused and every one after them is answered, which is
//! what a caller that reads the merge path again has to meet to be worth
//! anything.
//!
//! And one ending on the host's own clock: `gh.auto-merge` says whether the
//! repository lets a change be **armed** to merge itself, and `gh.lands-armed`,
//! holding a count, is the host landing an armed change at that many reads of it
//! after it was armed — its required checks passing while nobody was publishing.
//!
//! And one on the draft's: `gh.draft.finishes-once-reported` is the work on a
//! draft's head finishing once this host has told its caller that work is still
//! running — a rollup naming a check that has not completed, or a workflow-run or
//! check-suite read naming one in progress — and not on any clock, so how long a
//! machine takes between two reads cannot decide what a journey meets. Until then
//! the draft reports `gh.checks.draft`, and its workflow runs and check suites
//! `gh.runs.draft` and `gh.suites.draft`; from the next `pr view` on it reports
//! `gh.checks` as a ready change would, and those runs and suites completed. Each
//! check rollup starts a poll: its check-name and activity reads reuse that phase
//! until the next rollup, so the work finishing between reads cannot mix phases. What
//! the runs and suites are for is `onevcs`'s question whether anything on a head is
//! still running before it lifts a draft early, which it asks of exactly those two
//! reads. `gh.no-ready-trigger` is the workflow that does not run on
//! `ready_for_review`, so a lift starts no run: a ready change reports the draft's
//! own runs rather than a later one.

use onepipeline_testfakes as fake;
use std::num::{NonZeroU32, NonZeroU64};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

/// The login this host reports as the caller.
///
/// `onevcs` records it on the change request it opens, so a journey asserting
/// who opened one has a name to assert against.
const WHO: &str = "onepipeline-e2e";

/// The commit a change request's checks are reported against, where this host
/// has no branch to read one off. See [`head_of`].
const HEAD_SHA: &str = "0123456789abcdef0123456789abcdef01234567";

/// The commit a merge lands at, when this host merges one.
const MERGE_SHA: &str = "fedcba9876543210fedcba9876543210fedcba98";

/// What `gh` says when it never reached GitHub at all — its own two lines, in its
/// own order, on stderr with nothing on stdout and exit 1.
///
/// Scripted by the presence of `gh.outage`, and it answers **every** invocation:
/// an outage is not a per-command state, and a double that kept answering `pr
/// list` while refusing `pr checks` would be a host no operator has ever met.
/// What it is *for* is the one publication ending that has no other cause — the
/// publishing push reaches the origin, which is git and not this program, and
/// then the merge path behind it cannot be read.
const UNREACHABLE: &str = "error connecting to api.github.com\ncheck your internet \
                           connection or https://githubstatus.com";

/// What this host knows about one change request.
///
/// Two states and no third: a file holding anything else is a scenario nobody
/// wrote, and reading it leniently would be this program inventing a host
/// behaviour a journey did not ask for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Change {
    /// Opened, and the host has not landed it.
    Open,
    /// Opened as a **draft**: the host is holding it, and it cannot land while it
    /// is one. `pr ready` is the only thing that moves it, to
    /// [`Open`](Change::Open).
    Draft,
    /// The host landed it, at [`MERGE_SHA`] — or, merged by a person, at the commit
    /// its merge record names.
    Merged,
    /// A person or the host closed it without merging, ready for review when it closed.
    Closed,
    /// Closed without merging while it was a draft, which a reopen restores.
    ClosedDraft,
}

impl Change {
    /// How the state is written down, and the only three spellings read back.
    fn as_str(self) -> &'static str {
        match self {
            Change::Open => "open",
            Change::Draft => "draft",
            Change::Merged => "merged",
            Change::Closed => "closed",
            Change::ClosedDraft => "closed-draft",
        }
    }

    fn parse(recorded: &str) -> Option<Self> {
        match recorded.trim() {
            "open" => Some(Change::Open),
            "draft" => Some(Change::Draft),
            "merged" => Some(Change::Merged),
            "closed" => Some(Change::Closed),
            "closed-draft" => Some(Change::ClosedDraft),
            _ => None,
        }
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let dir = fake::script_dir();
    // A person's move on the host, which a journey makes and no `gh` invocation is: it
    // is never recorded on the ledger of what the host was asked.
    if args.first().map(String::as_str) == Some(PERSON) {
        return holding_the_records(&dir, || person(&args[1..], &dir));
    }
    fake::record(&dir, "gh", &args);
    debug_lines(&args, &dir);

    // Recorded first, so a journey scripting the outage can still assert this
    // host was asked — an unreachable host is one that was called, not one that
    // never was.
    if unreachable(&dir) {
        eprintln!("{UNREACHABLE}");
        return ExitCode::from(1);
    }

    match (
        args.first().map(String::as_str),
        args.get(1).map(String::as_str),
    ) {
        (Some("api"), Some("user")) => user(&args),
        (Some("api"), Some(path)) if path.starts_with(USAGE_PROBE) => usage_probe(&args, path),
        (Some("api"), Some(path)) if reply_route(path) => {
            holding_the_records(&dir, || post_reply(&args, &dir, path))
        }
        (Some("api"), Some(path)) if pull_read(&args, path) => pull(&args, &dir, path),
        (Some("api"), Some(path)) if path.starts_with("repos/") && path.contains("/pulls?") => {
            list_pulls(&args, &dir, path)
        }
        (Some("api"), Some(path))
            if path.starts_with("repos/") && path.contains("/check-runs?") =>
        {
            check_runs(&args, &dir, path)
        }
        (Some("api"), Some(path)) if path.starts_with("repos/") && path.contains("/status?") => {
            commit_status(&args, path)
        }
        (Some("api"), Some(path))
            if path.starts_with("repos/")
                && path.contains("/pulls/")
                && path.split('/').count() == 5 =>
        {
            holding_the_records(&dir, || patch_pull(&args, &dir, path))
        }
        (Some("api"), Some("graphql")) => review_read(&args, &dir),
        (Some("api"), Some(path)) if path.starts_with("repos/") && path.split('/').count() == 3 => {
            repository(&args, &dir, path)
        }
        (Some("api"), Some(path))
            if path.starts_with("repos/") && path.contains("/actions/runs?") =>
        {
            workflow_runs(&args, &dir, path)
        }
        (Some("api"), Some(path))
            if path.starts_with("repos/") && path.contains("/actions/jobs/") =>
        {
            job_log(&args, path)
        }
        (Some("api"), Some(path))
            if path.starts_with("repos/") && path.contains("/check-suites?") =>
        {
            check_suites(&args, &dir, path)
        }
        (Some("api"), Some(path))
            if path.starts_with("repos/") && path.contains("/actions/runs/") =>
        {
            workflow_run(&args, path)
        }
        (Some("api"), Some(path)) if path.starts_with("repos/") && path.contains("/contents/") => {
            workflow_file(&args, &dir, path)
        }
        (Some("api"), Some(path)) if path.starts_with("repos/") => protection(&args, &dir, path),
        (Some("pr"), Some("create")) => holding_the_records(&dir, || create(&args, &dir)),
        (Some("pr"), Some("list")) => list(&args, &dir),
        (Some("pr"), Some("view")) => view(&args, &dir),
        (Some("pr"), Some("checks")) => checks(&args, &dir),
        (Some("pr"), Some("merge")) => merge(&args, &dir),
        (Some("pr"), Some("ready")) => ready(&args, &dir),
        (Some("pr"), Some("edit")) => {
            held_once_before_editing(&dir);
            holding_the_records(&dir, || edit(&args, &dir))
        }
        (Some("run"), Some("view")) => log(&args),
        (Some(one), Some(two)) => fake::refuse(&format!("unknown gh command '{one} {two}'")),
        (Some(one), None) => fake::refuse(&format!("unknown gh command '{one}'")),
        (None, _) => fake::refuse("gh takes a command"),
    }
}

/// Whether this invocation meets the outage a journey scripted, counting it in.
///
/// An empty script is the outage that does not end: every invocation is refused.
/// A script holding a count is the outage that does — the first `n` invocations
/// are refused and every one after them is answered — and the count of what has
/// been refused so far lives on disk, because nothing carries state between two
/// invocations of a program that exits.
///
/// A script holding anything else is a scenario nobody wrote, and reading it
/// leniently would be this program inventing a host behaviour a journey did not
/// ask for: an unparsable count read as "always" would make an outage that was
/// meant to end never end, and the journey written to prove a recovery would
/// prove the opposite.
fn unreachable(dir: &Path) -> bool {
    let Some(script) = fake::node_script(dir, "gh", "outage") else {
        return false;
    };
    if script.trim().is_empty() {
        return true;
    }
    let Ok(refuse) = script.trim().parse::<usize>() else {
        fake::fail(&format!(
            "gh.outage holds {script:?}, which is neither empty nor a count of invocations              to refuse"
        ));
    };
    let refused = dir.join("gh").join("refused");
    let so_far = read_if_present(&refused)
        .unwrap_or_default()
        .lines()
        .count();
    if so_far >= refuse {
        return false;
    }
    fake::append(&refused, "refused");
    true
}

/// What a flag's value has to be for this host to trust it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Shape {
    /// Exactly this. A selector — `--jq`, `--json`, `--state` — decides what the
    /// real `gh` puts in its answer, and the answers below are written to one
    /// query each. Accepting a different selector while replying with the same
    /// object is this host answering a question nobody asked: `onevcs` narrowing
    /// its `--json` list would keep passing here and meet a smaller object from
    /// the real `gh`.
    Exact(&'static str),
    /// It names something — a repository, a branch, a title. Empty names
    /// nothing, so it is refused.
    Named,
    /// Free text a person wrote. `onevcs` passes `--body ""` for a change request
    /// that carries no body, and refusing that would refuse a shape the real `gh`
    /// takes every day.
    Prose,
}

/// Check one invocation against the exact shape `onevcs` passes.
///
/// `positional` is what must appear before the flags, `flags` every option that
/// must be present with a value of the shape named beside it, and `bare` every
/// option that must be present without one. Anything left over is an argument
/// this host has never taken, and is refused rather than ignored.
fn shaped(
    args: &[String],
    what: &str,
    positional: usize,
    flags: &[(&str, Shape)],
    bare: &[&str],
) -> Result<(), ExitCode> {
    let mut seen = positional;
    for (flag, shape) in flags {
        let Some(at) = args.iter().position(|arg| arg == flag) else {
            return Err(fake::refuse(&format!("gh {what} requires {flag}")));
        };
        // The *value*, not merely its presence: everything read here is
        // interpolated into the JSON this host prints and into the URL `onevcs`
        // takes a change request's number out of. A missing value leaves the
        // next option in its place, and `gh` would read that as an option rather
        // than as the value — so a host that accepted it would answer a question
        // nobody asked.
        let Some(value) = args.get(at + 1) else {
            return Err(fake::refuse(&format!("gh {what} needs a value for {flag}")));
        };
        if value.starts_with('-') {
            return Err(fake::refuse(&format!(
                "gh {what} was given {value:?} where {flag} needs a value, which gh reads as \
                 another option"
            )));
        }
        match shape {
            Shape::Exact(asked) if value != asked => {
                return Err(fake::refuse(&format!(
                    "gh {what} was given {flag} {value:?}; this host answers {asked:?} and \
                     nothing else"
                )));
            }
            Shape::Named if value.is_empty() => {
                return Err(fake::refuse(&format!(
                    "gh {what} was given an empty {flag}, which names nothing"
                )));
            }
            _ => {}
        }
        seen += 2;
    }
    for flag in bare {
        if !args.iter().any(|arg| arg == flag) {
            return Err(fake::refuse(&format!("gh {what} requires {flag}")));
        }
        seen += 1;
    }
    if args.len() != seen {
        return Err(fake::refuse(&format!(
            "gh {what} was given arguments it does not take: {args:?}"
        )));
    }
    Ok(())
}

/// The paths a journey's stand-in process asks to be seen asking GitHub, one per process:
/// `gh api usage/<who>`, answered `{}`.
const USAGE_PROBE: &str = "usage/";

/// `gh api usage/<who>`: a call a journey's stand-in for a launched process makes, so the
/// usage record of that one call says which process made it.
fn usage_probe(args: &[String], path: &str) -> ExitCode {
    if args.len() != 2 || path.len() == USAGE_PROBE.len() {
        return fake::refuse(&format!("gh api usage/<who> takes no flags: {args:?}"));
    }
    println!("{{}}");
    ExitCode::SUCCESS
}

/// What `gh` writes on standard error under `GH_DEBUG=api` for the one request this
/// invocation stands for — `* Request at`, `* Request to`, the request head, the response
/// head with its rate-limit headers, and `* Request took` — which is what `onevcs` reads a
/// `gh`'s requests out of to record them.
///
/// Only where a journey scripts `gh.debug`: every other journey's `gh` writes on standard
/// error exactly what it always did. The request is the invocation's own `gh api` path, and
/// one GraphQL request for any other command, which is what `gh` sends for those.
// llmlint: ignore[contracts_have_one_source_or_a_drift_gate] `gh` publishes no statement of its
// debug format; the reader is the linked `onevcs` itself, and `tests/e2e/usage_labels.rs`
// asserts a record for each request written here, so a shape that reader does not take fails
// that journey rather than a double nobody checks.
fn debug_lines(args: &[String], dir: &Path) {
    let asked = std::env::var("GH_DEBUG").is_ok_and(|setting| setting.contains("api"));
    if !asked || !dir.join("gh.debug").exists() {
        return;
    }
    let (method, path) = match (args.first().map(String::as_str), args.get(1)) {
        (Some("api"), Some(path)) if path != "graphql" => {
            let method = args
                .windows(2)
                .find(|pair| pair[0] == "--method" || pair[0] == "-X")
                .map_or("GET", |pair| pair[1].as_str());
            let path = path
                .split('?')
                .next()
                .unwrap_or(path)
                .trim_start_matches('/');
            (method.to_owned(), format!("/{path}"))
        }
        _ => ("POST".to_owned(), "/graphql".to_owned()),
    };
    let resource = if path == "/graphql" {
        "graphql"
    } else {
        "core"
    };
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    let (days, seconds) = (now.as_secs() / 86_400, now.as_secs() % 86_400);
    let (year, month, day) = civil_from_days(days);
    eprint!(
        "* Request at {year:04}-{month:02}-{day:02} {:02}:{:02}:{:02}.{:09} +0000 UTC\n\
         * Request to https://api.github.com{path}\n\
         > {method} {path} HTTP/1.1\n\
         > Host: api.github.com\n\
         > Authorization: token ████████████████████\n\
         \n\
         < HTTP/2.0 200 OK\n\
         < Content-Type: application/json; charset=utf-8\n\
         < X-Ratelimit-Limit: 5000\n\
         < X-Ratelimit-Remaining: 4999\n\
         < X-Ratelimit-Reset: {}\n\
         < X-Ratelimit-Resource: {resource}\n\
         < X-Ratelimit-Used: 1\n\
         \n\
         * Request took 1.5ms\n",
        seconds / 3600,
        seconds / 60 % 60,
        seconds % 60,
        now.subsec_nanos(),
        now.as_secs() + 3600,
    );
}

/// The proleptic Gregorian date `days` after 1970-01-01 (Howard Hinnant's `civil_from_days`).
fn civil_from_days(days: u64) -> (u64, u64, u64) {
    let z = days + 719_468;
    let era = z / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + u64::from(month <= 2);
    (year, month, day)
}

/// `gh api user --include`: the credential's user, as GitHub's REST API answers it,
/// which `onevcs` 0.69.0 asks with `--include` where it asked `--jq .login` before.
fn user(args: &[String]) -> ExitCode {
    if let Err(refusal) = included(args, "user") {
        return refusal;
    }
    answered(&serde_json::json!({"login": WHO, "id": 1, "type": "User"}))
}

/// `gh api repos/R/rules/branches/B` and
/// `gh api repos/R/branches/B/protection/required_status_checks`
///
/// Which checks the base's merge path **declares** required, which `onevcs` 0.36.0
/// reads before it watches a draft: a draft's green is every declared check passed
/// on it, and a host that declares nothing is green at once. The rulesets name every
/// check any scripted rollup marks `required`, so the declaration and the rollup
/// cannot disagree; classic protection answers the way an unprotected branch does,
/// which is an answer — the source was consulted and names nothing — and so the
/// declaration is complete.
fn protection(args: &[String], dir: &Path, path: &str) -> ExitCode {
    if args.len() != 2 {
        return fake::refuse(&format!("gh api {path} takes no flags here: {args:?}"));
    }
    // `gh.protection.unreadable` is a host that refuses every protection read — the answer a
    // credential lacking the scope gets — so a merge path's required checks cannot be read.
    if dir.join("gh.protection.unreadable").exists() {
        eprintln!("gh: Resource not accessible by integration (HTTP 403)");
        return ExitCode::from(1);
    }
    let segments: Vec<&str> = path.split('/').collect();
    // An empty owner, repository or branch is a path GitHub would not answer, so
    // it is refused here rather than read as a declaration for nobody's branch.
    if segments.iter().any(|segment| segment.is_empty()) {
        return fake::refuse(&format!("gh api path '{path}' has an empty segment"));
    }
    match segments.as_slice() {
        // GitHub's own ruleset shape. What reads it is `onevcs`'s `GitHub::required_on`,
        // which refuses a shape it cannot read rather than reading it as "nothing
        // required", so a drift here fails every draft journey loudly instead of
        // passing one silently.
        ["repos", _, _, "rules", "branches", _] => {
            let mut required: Vec<String> = declared_required(dir);
            required.sort();
            required.dedup();
            let mut rules = if required.is_empty() {
                serde_json::json!([])
            } else {
                serde_json::json!([{
                    "type": "required_status_checks",
                    "parameters": {
                        "required_status_checks": required
                            .iter()
                            .map(|name| serde_json::json!({"context": name}))
                            .collect::<Vec<_>>(),
                    },
                }])
            };
            // `gh.up-to-date-not-required` is a host whose rules say outright that a
            // branch need not be up to date with its base before it merges.
            if dir.join("gh.up-to-date-not-required").exists() {
                if let Some(rule) = rules.get_mut(0) {
                    rule["parameters"]["strict_required_status_checks_policy"] =
                        serde_json::json!(false);
                }
            }
            println!("{rules}");
            ExitCode::SUCCESS
        }
        // `gh.protection.classic-unreadable` refuses the classic protection read alone, so the
        // rulesets answer and the host's list is incomplete rather than unread.
        ["repos", _, _, "branches", _, "protection", "required_status_checks"]
            if dir.join("gh.protection.classic-unreadable").exists() =>
        {
            eprintln!("gh: Resource not accessible by integration (HTTP 403)");
            ExitCode::from(1)
        }
        ["repos", _, _, "branches", _, "protection", "required_status_checks"] => {
            eprintln!("gh: Branch not protected (HTTP 404)");
            ExitCode::from(1)
        }
        _ => fake::refuse(&format!("unknown gh api path '{path}'")),
    }
}

/// `gh api repos/R --include`: the repository itself, which `onevcs` 0.44.0 on asks for
/// its visibility at every write that could reach a public destination, and 0.56.0 on
/// asks with `--include`, so the response's status line and headers come first and a
/// request the host did not answer is told from one it refused.
///
/// `private` unless a journey scripts `gh.visibility`: a private destination is one
/// the public boundary screens nothing for, which is what every journey here wrote
/// before there was a boundary to ask. Scripted `not-found`, it is the host refusing to say,
/// as GitHub answers a credential that may not read the repository.
///
/// `gh.visibility.rate-limited` is the host **not answering** that read: GitHub's own
/// `403` for a primary rate limit — no requests remaining, and the epoch it resets at,
/// which the file holds — written as `gh api --include` writes any response, status line
/// and headers on stdout ahead of the body, with `gh`'s one line on stderr and exit 1.
// llmlint: ignore[contracts_have_one_source_or_a_drift_gate] the response is GitHub's, which
// declares it nowhere this repository can read, and `onevcs::GitHub::visibility`'s parser of
// it is private. Its gate is the real linked `onevcs` reading this answer: every journey that
// publishes reads the `200` as the visibility it names, and
// `tests/e2e/publication_boundary.rs`'s
// `a_publication_whose_host_rate_limits_the_visibility_read_settles_on_an_unavailable_check`
// asserts the `403`'s status, limit, resource, remaining and reset as onevcs read them, so a
// shape that drifts from what onevcs parses fails a journey rather than a double nobody checks.
fn repository(args: &[String], dir: &Path, path: &str) -> ExitCode {
    if args.len() != 3 || args[2] != "--include" {
        return fake::refuse(&format!(
            "gh api {path} takes exactly `--include` here: {args:?}"
        ));
    }
    if path.split('/').any(str::is_empty) {
        return fake::refuse(&format!("gh api path '{path}' has an empty segment"));
    }
    if let Some(reset) = read_if_present(&dir.join("gh.visibility.rate-limited")) {
        let reset: u64 = reset.trim().parse().unwrap_or_else(|_| {
            fake::fail(&format!(
                "gh.visibility.rate-limited holds {reset:?}, which is not the epoch second the limit resets at"
            ))
        });
        let message = "API rate limit exceeded for user ID 1.";
        print!(
            "HTTP/2.0 403 Forbidden\r\nContent-Type: application/json; charset=utf-8\r\n\
             X-Ratelimit-Limit: 5000\r\nX-Ratelimit-Remaining: 0\r\n\
             X-Ratelimit-Reset: {reset}\r\nX-Ratelimit-Resource: core\r\n\
             X-Ratelimit-Used: 5000\r\n\r\n{}",
            serde_json::json!({
                "message": message,
                "documentation_url": "https://docs.github.com/rest/overview/rate-limits-for-the-rest-api",
            })
        );
        eprintln!("gh: {message} (HTTP 403)");
        return ExitCode::from(1);
    }
    let Some(visibility) = scripted_visibility(dir) else {
        print!(
            "HTTP/2.0 404 Not Found\r\nContent-Type: application/json; charset=utf-8\r\n\r\n{}",
            serde_json::json!({"message": "Not Found", "status": "404"})
        );
        eprintln!("gh: Not Found (HTTP 404)");
        return ExitCode::from(1);
    };
    print!(
        "HTTP/2.0 200 OK\r\nContent-Type: application/json; charset=utf-8\r\n\r\n{}",
        serde_json::json!({
            "visibility": visibility.word(),
            "private": visibility != Visibility::Public,
        })
    );
    ExitCode::SUCCESS
}

/// What `gh.visibility` scripts, `private` where it scripts nothing; `None` is `not-found`.
fn scripted_visibility(dir: &Path) -> Option<Visibility> {
    let Some(word) = read_if_present(&dir.join("gh.visibility")) else {
        return Some(Visibility::Private);
    };
    if word.trim() == "not-found" {
        return None;
    }
    Some(Visibility::of(word.trim()).unwrap_or_else(|| {
        fake::fail(&format!(
            "gh.visibility holds {word:?}, which is not public, private, internal or not-found"
        ))
    }))
}

/// What `onevcs::inspect_repositories` asks of several repositories in one query.
struct TogetherQuestion {
    /// Those whose visibility it asks, one alias `v<index>` for each.
    visibility_of: Vec<String>,
    /// Those whose merge requirements it asks, one alias `r<index>` for each.
    required_of: Vec<String>,
}

/// The repositories `query` asks about, where it is that question and nothing else.
fn question_together(query: &str) -> Option<TogetherQuestion> {
    let mut rest = query.strip_prefix("query {")?;
    let mut aliased = |alias: &str, selection: &str| {
        let mut slugs = Vec::new();
        while let Some(after) =
            rest.strip_prefix(&format!(" {alias}{}: repository(owner: \"", slugs.len()))
        {
            let (owner, after) = after.split_once("\", name: \"")?;
            let (name, after) = after.split_once(&format!("\") {{ {selection} }}"))?;
            slugs.push(format!("{owner}/{name}"));
            rest = after;
        }
        Some(slugs)
    };
    let asked = TogetherQuestion {
        visibility_of: aliased("v", "visibility")?,
        required_of: aliased("r", "...Required")?,
    };
    let fragment = rest.strip_prefix(" }")?;
    // Every field the answer below carries is one the fragment selects, and it selects what
    // onevcs reads: one dropped from either is a query this host does not answer.
    let whole = match asked.required_of.is_empty() {
        true => fragment.is_empty(),
        false => [
            " fragment Required on Repository { viewerCanAdminister defaultBranchRef { name ",
            "rules(first: 100) { pageInfo { hasNextPage }",
            "requiredStatusChecks { context }",
            "branchProtectionRule { requiredStatusCheckContexts }",
        ]
        .iter()
        .all(|selected| fragment.contains(selected)),
    };
    (whole && !(asked.visibility_of.is_empty() && asked.required_of.is_empty())).then_some(asked)
}

/// What a merge into the default branch of the repository at `alias` requires, as
/// [`protection`] answers it over REST, or GraphQL's refusal of it.
fn required_together(
    alias: &str,
    dir: &Path,
    errors: &mut Vec<serde_json::Value>,
) -> serde_json::Value {
    let mut forbidden = |path: serde_json::Value| {
        errors.push(serde_json::json!({
            "type": "FORBIDDEN", "path": path,
            "message": "Resource not accessible by integration",
        }));
    };
    if dir.join("gh.protection.unreadable").exists() {
        forbidden(serde_json::json!([alias]));
        return serde_json::Value::Null;
    }
    if dir.join("gh.protection.classic-unreadable").exists() {
        forbidden(serde_json::json!([
            alias,
            "defaultBranchRef",
            "branchProtectionRule"
        ]));
    }
    let mut required = declared_required(dir);
    required.sort();
    required.dedup();
    let rules: Vec<serde_json::Value> = match required.is_empty() {
        true => Vec::new(),
        false => {
            let checks: Vec<serde_json::Value> = required
                .iter()
                .map(|name| serde_json::json!({"context": name}))
                .collect();
            vec![serde_json::json!({
                "type": "REQUIRED_STATUS_CHECKS", "parameters": {"requiredStatusChecks": checks},
            })]
        }
    };
    serde_json::json!({
        "viewerCanAdminister": true,
        "defaultBranchRef": {
            "name": "main",
            "rules": {"pageInfo": {"hasNextPage": false}, "nodes": rules},
            "branchProtectionRule": null,
        },
    })
}

/// Answer that question as [`repository`] and [`protection`] answer of one: `gh.visibility`
/// says it of every repository, and `gh.visibility.rate-limited` is GraphQL's own refusal of the whole query.
// llmlint: ignore[contracts_have_one_source_or_a_drift_gate] the query and its answer are
// `onevcs`'s and GitHub's, declared as no data this repository can read. The gate is the real
// linked `onevcs` asking it: a query that drifts is refused, and an answer that drifts reads as
// none, so `review_reply`'s journeys of a kept visibility fail.
fn answer_together(asked: &TogetherQuestion, dir: &Path) -> ExitCode {
    if dir.join("gh.visibility.rate-limited").exists() {
        eprintln!("gh: GraphQL: API rate limit exceeded for user ID 1.");
        return ExitCode::from(1);
    }
    let visibility = scripted_visibility(dir);
    let mut data = serde_json::Map::new();
    let mut errors = Vec::new();
    for (at, slug) in asked.visibility_of.iter().enumerate() {
        let alias = format!("v{at}");
        let answer = match visibility {
            Some(visibility) => {
                serde_json::json!({"visibility": visibility.word().to_uppercase()})
            }
            None => {
                errors.push(serde_json::json!({
                    "type": "NOT_FOUND", "path": [alias],
                    "message": format!("Could not resolve to a Repository with the name '{slug}'."),
                }));
                serde_json::Value::Null
            }
        };
        data.insert(alias, answer);
    }
    for at in 0..asked.required_of.len() {
        let alias = format!("r{at}");
        let answer = required_together(&alias, dir, &mut errors);
        data.insert(alias, answer);
    }
    if errors.is_empty() {
        println!("{}", serde_json::json!({ "data": data }));
        return ExitCode::SUCCESS;
    }
    println!("{}", serde_json::json!({ "data": data, "errors": errors }));
    eprintln!("gh: {}", errors[0]["message"].as_str().unwrap_or_default());
    ExitCode::from(1)
}

/// A repository's visibility, in GitHub's three words.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Visibility {
    Public,
    Private,
    Internal,
}

impl Visibility {
    fn of(word: &str) -> Option<Self> {
        match word {
            "public" => Some(Self::Public),
            "private" => Some(Self::Private),
            "internal" => Some(Self::Internal),
            _ => None,
        }
    }

    fn word(self) -> &'static str {
        match self {
            Self::Public => "public",
            Self::Private => "private",
            Self::Internal => "internal",
        }
    }
}

/// Every check name any scripted rollup marks `required`: `gh.checks`,
/// `gh.checks.draft`, and each `gh.checks.<NUMBER>` — never `gh.checks.later-ms`,
/// which is the delay before `gh.checks.later` answers rather than a list of checks.
///
/// A script directory or a check script that cannot be read is a broken fixture
/// and fatal, for [`read_if_present`]'s reason: answering it as "nothing required"
/// would be this host declaring a merge path nobody wrote.
fn declared_required(dir: &Path) -> Vec<String> {
    let entries = std::fs::read_dir(dir).unwrap_or_else(|error| {
        fake::fail(&format!("{} could not be listed: {error}", dir.display()))
    });
    entries
        .map(|entry| {
            entry.unwrap_or_else(|error| {
                fake::fail(&format!("{} could not be listed: {error}", dir.display()))
            })
        })
        .filter(|entry| {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            name == "gh.checks" || (name.starts_with("gh.checks.") && name != "gh.checks.later-ms")
        })
        .map(|entry| {
            std::fs::read_to_string(entry.path()).unwrap_or_else(|error| {
                fake::fail(&format!(
                    "{} could not be read: {error}",
                    entry.path().display()
                ))
            })
        })
        .flat_map(|text| {
            text.lines()
                .map(str::trim)
                .filter(|line| !line.is_empty())
                .map(|line| Check::parse(line).unwrap_or_else(|why| fake::fail(&why)))
                .filter(|check| check.blocks == Blocks::Required)
                .map(|check| check.name)
                .collect::<Vec<_>>()
        })
        .collect()
}

/// `gh run view --repo R --log --job N [--allow-escape-sequences]`
///
/// A `gh` new enough to guard its output takes `--allow-escape-sequences` to
/// print content carrying terminal escape sequences, and `onevcs` asks for it
/// first because a CI job's log almost always carries colour. Accepted here and
/// not merely tolerated: a host that refused it left the whole log fetch
/// unanswered offline, which is how a check whose name the boundary refused went
/// unnoticed — the call never got as far as the name.
fn log(args: &[String]) -> ExitCode {
    let escapes = args.iter().any(|arg| arg == "--allow-escape-sequences");
    let bare: &[&str] = if escapes {
        &["--log", "--allow-escape-sequences"]
    } else {
        &["--log"]
    };
    if let Err(refusal) = shaped(
        args,
        "run view",
        2,
        &[("--repo", Shape::Named), ("--job", Shape::Named)],
        bare,
    ) {
        return refusal;
    }
    // Named for the job it is the log of, so a journey reading back the artifact
    // a check's log was stored as can tell one check's from another's.
    println!(
        "the host's job log for job {}",
        fake::flag(args, "--job").unwrap_or_default()
    );
    ExitCode::SUCCESS
}

/// `gh api repos/O/N/actions/jobs/<id>/logs [--allow-escape-sequences]`
///
/// One Actions job's log, which `onevcs` 0.73.5 on reads by the job id the check
/// run's `details_url` names (onevcs #632), where earlier releases asked
/// `gh run view --log --job`. `--allow-escape-sequences` is accepted for the reason
/// [`log`] gives. The id must be digits, as GitHub's are, so a link this host never
/// reported is refused rather than answered.
// llmlint: ignore[contracts_have_one_source_or_a_drift_gate] the path is
// `onevcs::GitHub::log_of`'s and the answer is GitHub's plain-text log, which declares no
// shape. Its gate is `tests/e2e/lifecycle.rs`'s
// `a_red_matrix_check_hands_over_the_log_its_name_used_to_cost_it`: the real linked `onevcs`
// asks for this log by the job id the check run's `details_url` names and stores it, and the
// journey reads the stored log back, so a path that drifts is refused and fails it.
fn job_log(args: &[String], path: &str) -> ExitCode {
    let flagged = match args.len() {
        2 => true,
        3 => args[2] == "--allow-escape-sequences",
        _ => false,
    };
    if !flagged {
        return fake::refuse(&format!(
            "gh api {path} takes only `--allow-escape-sequences` here: {args:?}"
        ));
    }
    let segments: Vec<&str> = path.split('/').collect();
    let ["repos", owner, name, "actions", "jobs", job, "logs"] = segments.as_slice() else {
        return fake::refuse(&format!("unknown gh api path '{path}'"));
    };
    if owner.is_empty()
        || name.is_empty()
        || job.is_empty()
        || !job.bytes().all(|byte| byte.is_ascii_digit())
    {
        return fake::refuse(&format!("gh api path '{path}' names no job"));
    }
    // The same text `gh run view --log` printed, so a journey reading back the
    // artifact a check's log was stored as reads it whichever way it was asked for.
    println!("the host's job log for job {job}");
    ExitCode::SUCCESS
}

/// The workflow file every check this host reports ran from.
const WORKFLOW: &str = ".github/workflows/ci.yml";

/// `gh api repos/O/R/actions/runs/<id>`
///
/// One workflow run's record, which `onevcs` 0.78.1 on reads for the file a skipped
/// required check ran from (onevcs #844). Every check here links a job of run 1.
fn workflow_run(args: &[String], path: &str) -> ExitCode {
    if args.len() != 2 {
        return fake::refuse(&format!("gh api {path} takes no flags here: {args:?}"));
    }
    let segments: Vec<&str> = path.split('/').collect();
    let ["repos", owner, name, "actions", "runs", "1"] = segments.as_slice() else {
        return fake::refuse(&format!("gh api path '{path}' names no run of this host's"));
    };
    if owner.is_empty() || name.is_empty() {
        return fake::refuse(&format!("gh api path '{path}' has an empty segment"));
    }
    println!("{}", serde_json::json!({"id": 1, "path": WORKFLOW}));
    ExitCode::SUCCESS
}

/// `gh api repos/O/R/contents/.github/workflows/ci.yml?ref=SHA -H 'Accept: …raw+json'`
///
/// The text of [`WORKFLOW`], which `onevcs` 0.78.1 on reads for whether a lift starts a new
/// run of a check that was skipped on the draft. It runs on `ready_for_review` exactly where
/// [`runs_on_ready`] has a ready change report a later run.
fn workflow_file(args: &[String], dir: &Path, path: &str) -> ExitCode {
    if args[2..] != ["-H", "Accept: application/vnd.github.raw+json"] {
        return fake::refuse(&format!(
            "gh api {path} asks for the file raw and nothing else: {args:?}"
        ));
    }
    let named = path.split_once(&format!("/contents/{WORKFLOW}?ref="));
    let Some((_, sha)) = named.filter(|(repo, _)| {
        matches!(repo.split('/').collect::<Vec<_>>()[..], ["repos", owner, name]
            if !owner.is_empty() && !name.is_empty())
    }) else {
        return fake::refuse(&format!("gh api path '{path}' names no workflow file here"));
    };
    if Sha::parse(sha).is_none() {
        return fake::refuse(&format!("gh api path '{path}' names no commit"));
    }
    let ready = if runs_on_ready(dir) {
        ", ready_for_review"
    } else {
        ""
    };
    println!("on:\n  pull_request:\n    types: [opened, synchronize, reopened{ready}]\njobs: {{}}");
    ExitCode::SUCCESS
}

/// One change request this host opened, as `pr create` recorded it.
///
/// The same type both writes the record and reads it back, so the file's two
/// halves cannot drift; anything it does not accept — a missing field, an
/// unexpected one, a `number` of `0` — is a record this host did not write, and
/// answering it as a change request is how `pr list` comes to leave one out and
/// this host to open a second beside it.
///
/// `title` and `body` are the two nothing here consults: they are recorded for a
/// journey to read back, which is the only place a drafted body is a fact rather
/// than an argument that was passed.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Opened {
    repo: String,
    head: String,
    base: String,
    title: String,
    body: String,
    number: NonZeroU64,
}

fn state_of(dir: &Path, id: &str) -> PathBuf {
    dir.join("gh").join(fake::segment(id))
}

/// A file this host wrote, or nothing if it has not written it yet.
///
/// **Not present** and **not readable** are two different facts and only the
/// first is an answer. A file that is not there is a change request this host
/// has not opened, which every caller below has something true to say about; an
/// `EACCES` or a short read is a broken fixture, and answering it as absence
/// makes this host invent state — a change request reported missing, or a
/// numbering that restarts at 1 and addresses somebody else's. So only
/// `NotFound` becomes `None`, and every other error is fatal where it happened.
fn read_if_present(path: &Path) -> Option<String> {
    match std::fs::read_to_string(path) {
        Ok(text) => Some(text),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => fake::fail(&format!("{} could not be read: {error}", path.display())),
    }
}

/// When a clock kept at `path` started, starting it at `now` when it has not. A file
/// that exists and does not hold a time is fatal rather than a clock never started,
/// which would silently restart the delay it times; a new start is written whole
/// before it is visible, so a concurrent read never sees it half written.
fn first_seen(path: &Path, now: u64) -> u64 {
    if let Some(text) = read_if_present(path) {
        return text.trim().parse().unwrap_or_else(|_| {
            fake::fail(&format!("{} holds {text:?}, not a time", path.display()))
        });
    }
    let staged = path.with_extension(format!("staged-{}", std::process::id()));
    if let Err(error) =
        std::fs::write(&staged, now.to_string()).and_then(|()| std::fs::rename(&staged, path))
    {
        fake::fail(&format!(
            "cannot start the clock at {}: {error}",
            path.display()
        ));
    }
    now
}

/// What this host knows about a change request, or nothing if it opened none.
///
/// A state file that exists and does not read as one of the two states is
/// **fatal**, not absent: this is the record `pr create` and `pr merge` wrote,
/// and reporting it as "no pull request found" would send the journey around it
/// looking for a change request that was opened. Nothing but this program writes
/// the file, so reaching the refusal means the program is wrong.
fn recorded(dir: &Path, id: &str) -> Option<Change> {
    let path = state_of(dir, id);
    let recorded = read_if_present(&path)?;
    Some(Change::parse(&recorded).unwrap_or_else(|| {
        fake::fail(&format!(
            "{} holds {recorded:?}, which is not a state this host records",
            path.display()
        ))
    }))
}

/// Write down what this host now knows about a change request.
fn record(dir: &Path, id: &str, state: Change) {
    let path = state_of(dir, id);
    if let Some(parent) = path.parent() {
        if let Err(error) = std::fs::create_dir_all(parent) {
            fake::fail(&format!("cannot create {}: {error}", parent.display()));
        }
    }
    write_file(&path, state.as_str());
}

/// Run one write of `opened.jsonl` while no other process of this host is writing
/// it.
///
/// Two writes race without it, as concurrent publications make them: a `pr create`
/// numbers its change request by counting the records already written and then
/// appends its own, so two at once take one number, and a `pr edit` rewrites the
/// whole file from what it read, so an append between its read and its write is
/// lost. The real host numbers and stores each change request once; held to one
/// writer at a time, so does this one. The lock is a file only one process can
/// create, waited for — bounded, so a writer that died holding it fails the call
/// that met it rather than hanging the journey.
fn holding_the_records(dir: &Path, write: impl FnOnce() -> ExitCode) -> ExitCode {
    let lock = dir.join("gh").join("opened.lock");
    if let Some(parent) = lock.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    loop {
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&lock)
        {
            Ok(_) => break,
            // Windows answers a create of a file another process is still deleting
            // with `PermissionDenied`, not `AlreadyExists`: the lock is being let go,
            // so it is waited for like one still held.
            Err(error)
                if error.kind() == std::io::ErrorKind::AlreadyExists
                    || (cfg!(windows) && error.kind() == std::io::ErrorKind::PermissionDenied) =>
            {
                if std::time::Instant::now() >= deadline {
                    fake::fail(&format!(
                        "{} was held for a minute by a writer that never let it go",
                        lock.display()
                    ));
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            Err(error) => fake::fail(&format!("cannot take {}: {error}", lock.display())),
        }
    }
    let wrote = write();
    let _ = std::fs::remove_file(&lock);
    wrote
}

/// The next number, derived from the record rather than kept anywhere: nothing
/// carries a counter between two invocations of a program that exits.
fn next_number(dir: &Path, repo: &str) -> NonZeroU64 {
    let count = opened_changes(dir)
        .into_iter()
        .filter(|opened| !dir.join("gh.repo-numbering").exists() || opened.repo == repo)
        .count();
    NonZeroU64::MIN.saturating_add(count as u64)
}

/// Repository-local numbers let a journey reproduce collisions across identities.
/// Existing fixtures retain their globally numbered state files.
fn change_key(dir: &Path, opened: &Opened) -> String {
    if dir.join("gh.repo-numbering").exists() {
        format!("{}#{}", opened.repo, opened.number)
    } else {
        opened.number.to_string()
    }
}

/// `gh pr create --repo R --head H --base B --title T --body B`
///
/// Prints the change request's URL, which is the only thing `onevcs` reads back:
/// it takes the host's number out of that URL's last segment, so a URL that does
/// not end in one would be refused there rather than here.
fn create(args: &[String], dir: &Path) -> ExitCode {
    // `--draft` is the whole of what a draft reason does at the host — `onevcs`
    // writes none of the reason itself here — so the shape is checked with and
    // without it rather than by ignoring an argument this host does not take.
    let drafted = args.iter().any(|arg| arg == "--draft");
    let bare: &[&str] = if drafted { &["--draft"] } else { &[] };
    if let Err(refusal) = shaped(
        args,
        "pr create",
        2,
        &[
            ("--repo", Shape::Named),
            ("--head", Shape::Named),
            ("--base", Shape::Named),
            ("--title", Shape::Named),
            ("--body", Shape::Prose),
        ],
        bare,
    ) {
        return refusal;
    }
    let flag = |name: &str| fake::flag(args, name).unwrap_or_default();
    let opened = Opened {
        repo: flag("--repo"),
        head: flag("--head"),
        base: flag("--base"),
        title: flag("--title"),
        body: flag("--body"),
        number: next_number(dir, &flag("--repo")),
    };
    fake::append(
        &dir.join("gh").join("opened.jsonl"),
        &serde_json::to_string(&opened)
            .unwrap_or_else(|error| fake::fail(&format!("the record does not serialise: {error}"))),
    );
    record(
        dir,
        &change_key(dir, &opened),
        if drafted { Change::Draft } else { Change::Open },
    );
    println!("{}", url_of(&opened));
    ExitCode::SUCCESS
}

/// Where the origin behind one host slug actually is, as the world running this
/// journey wrote it down.
///
/// The identity says `github.com/owner/service` while the git remote under it is
/// a bare repository on this disk, and only that world knows both — so it writes
/// the pairing down and this reads it back, rather than either side deriving the
/// other from a directory layout neither owns.
fn origin_of(dir: &Path, repo: &str) -> Option<PathBuf> {
    let recorded = read_if_present(&dir.join("gh").join("origin").join(fake::segment(repo)))?;
    let origin = PathBuf::from(recorded.trim());
    // Checked rather than trusted for where it came from: what came back is a
    // path off a file, and it is handed to `git --git-dir`. An absolute
    // directory that is there is what the world writes; anything else names no
    // repository this can read, and the placeholder is the answer for that.
    (origin.is_absolute() && origin.is_dir()).then_some(origin)
}

/// A commit id this host reports: forty hexadecimal characters and nothing else.
///
/// A type rather than a `String` because one of these is read off `git`, and a
/// value that reached `headRefOid` has to have been checked on the way in rather
/// than trusted for where it came from — `onevcs` decides which checks are about
/// which commit by comparing it. Read off a journey's script through the same
/// check, so a seeded thread naming anything else is refused as it is read.
#[derive(Debug, Clone, serde::Deserialize, serde::Serialize)]
#[serde(try_from = "String", into = "String")]
struct Sha(String);

impl From<Sha> for String {
    fn from(sha: Sha) -> Self {
        sha.0
    }
}

impl TryFrom<String> for Sha {
    type Error = String;

    fn try_from(named: String) -> Result<Self, String> {
        Self::parse(&named).ok_or_else(|| format!("{named:?} is not an object id"))
    }
}

impl Sha {
    fn parse(reported: &str) -> Option<Self> {
        let reported = reported.trim();
        (reported.len() == 40 && reported.chars().all(|c| c.is_ascii_hexdigit()))
            .then(|| Self(reported.to_ascii_lowercase()))
    }

    fn placeholder() -> Self {
        Self::parse(HEAD_SHA).unwrap_or_else(|| fake::fail("HEAD_SHA is not an object id"))
    }

    fn as_str(&self) -> &str {
        &self.0
    }
}

/// A branch name this host will build a ref out of.
///
/// `opened.head` is read back off a file rather than off this process's own
/// command line, and it is interpolated into `refs/heads/…` — so a value
/// carrying `..` or a separator of its own names a ref somewhere else in the
/// namespace. Checked on the way in, by git's own branch rules as far as one
/// component needs them.
struct Branch(String);

impl Branch {
    fn parse(named: &str) -> Option<Self> {
        let usable = !named.is_empty()
            && !named.starts_with('/')
            && !named.ends_with('/')
            && !named.starts_with('.')
            && !named.ends_with(".lock")
            && !named.contains("..")
            && !named.contains("//")
            && !named.contains("@{")
            && !named.contains("/.")
            && named
                .chars()
                .all(|c| !c.is_ascii_control() && !" ~^:?*[\\".contains(c));
        usable.then(|| Self(named.to_owned()))
    }

    fn as_ref_name(&self) -> String {
        format!("refs/heads/{}", self.0)
    }
}

/// The commit this host reports as a change request's head.
///
/// Read off the branch, because `onevcs` sets aside every check attached to some
/// *other* commit. Answered from a constant, every check this host reports names
/// a commit no publication pushed, so a red one reads as a check that has not
/// arrived rather than as a check that failed.
///
/// [`HEAD_SHA`] where no usable origin was written down for the slug, where the
/// recorded head is not a branch name a ref can be built from, where the origin
/// carries no such branch, or where git answers something that is not an object
/// id: a change request over a branch this host cannot see has no better answer.
fn head_of(dir: &Path, opened: &Opened) -> Sha {
    // Scripted `gh.head` is a host reporting some commit other than the branch's
    // tip — the state a real host is in for the seconds after a push it has not
    // processed, and the one a journey cannot reach by pushing, because every
    // commit it makes is the tip by the time it asks.
    if let Some(scripted) = fake::node_script(dir, "gh", "head") {
        return Sha::parse(&scripted).unwrap_or_else(|| {
            fake::fail(&format!(
                "scripted `gh.head` {scripted:?} is not an object id"
            ))
        });
    }
    let (Some(origin), Some(branch)) = (origin_of(dir, &opened.repo), Branch::parse(&opened.head))
    else {
        return Sha::placeholder();
    };
    branch_tip(&origin, &branch)
        .as_deref()
        .and_then(Sha::parse)
        .unwrap_or_else(Sha::placeholder)
}

/// What `git --git-dir <origin> rev-parse --verify --quiet refs/heads/<branch>` prints,
/// or `None` where it would fail.
///
/// Read off the origin's ref files in process, because `onevcs` asks this host about a
/// head several times in each pass and a git process per question was most of the git
/// this double started. Never kept between questions: each one reads the files as they
/// are, so a push between two of them is seen by the second, exactly as git would see it.
///
/// Only the layout a plain bare origin has is read here — `HEAD`, `objects/` and
/// `refs/` in the directory itself, no `commondir`, and no reftable or other ref
/// backend named in its config — and anything else is handed to git as before, so a
/// layout this does not know is answered by git and never guessed at.
fn branch_tip(origin: &Path, branch: &Branch) -> Option<String> {
    match loose_or_packed(origin, &branch.as_ref_name()) {
        Some(answer) => answer,
        None => std::process::Command::new("git")
            .arg("--git-dir")
            .arg(origin)
            .args(["rev-parse", "--verify", "--quiet"])
            .arg(branch.as_ref_name())
            .output()
            .ok()
            .filter(|answer| answer.status.success())
            .and_then(|answer| String::from_utf8(answer.stdout).ok()),
    }
}

/// A ref of a plain bare origin, read as git's files backend reads it: the loose file
/// first, then `packed-refs`, following a symbolic ref as git does up to its own depth
/// limit. The outer `None` is a layout this does not read, which [`branch_tip`] hands to
/// git, as is a ref file it cannot judge or a symbolic chain deeper than git follows;
/// `Some(None)` is a ref the origin does not hold.
fn loose_or_packed(origin: &Path, name: &str) -> Option<Option<String>> {
    // git's own `SYMREF_MAXDEPTH`.
    const DEPTH: usize = 5;
    let plain = origin.join("HEAD").is_file()
        && origin.join("objects").is_dir()
        && origin.join("refs").is_dir()
        && !origin.join("commondir").exists();
    if !plain {
        return None;
    }
    let config = std::fs::read_to_string(origin.join("config")).ok()?;
    if config.to_ascii_lowercase().contains("refstorage") {
        return None;
    }
    let packed = match std::fs::read_to_string(origin.join("packed-refs")) {
        Ok(packed) => packed,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(_) => return None,
    };
    let mut name = name.to_owned();
    for _ in 0..=DEPTH {
        let value = match std::fs::read_to_string(origin.join(&name)) {
            Ok(loose) => loose.trim_end().to_owned(),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                match packed_value(&packed, &name) {
                    Some(value) => value.to_owned(),
                    None => return Some(None),
                }
            }
            Err(_) => return None,
        };
        match value.strip_prefix("ref: ") {
            Some(target) if Branch::parse(target.strip_prefix("refs/heads/")?).is_some() => {
                target.clone_into(&mut name);
            }
            Some(_) => return None,
            None if is_object_id(&value) => return Some(Some(value)),
            None => return None,
        }
    }
    None
}

/// Whether a ref file holds an object id, in either of git's hash lengths. Anything
/// else is a file git would judge for itself, so it is handed to git.
fn is_object_id(value: &str) -> bool {
    matches!(value.len(), 40 | 64) && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// The object `packed-refs` records for `name`: its `<id> <name>` line, past the
/// header and the `^<id>` peeled lines.
fn packed_value<'a>(packed: &'a str, name: &str) -> Option<&'a str> {
    packed
        .lines()
        .filter(|line| !line.starts_with('#') && !line.starts_with('^'))
        .find_map(|line| {
            line.split_once(' ')
                .filter(|(_, named)| *named == name)
                .map(|(id, _)| id)
        })
}

/// The URL a change request this host opened is reached at.
///
/// Written once because `pr create` prints it and `pr list` reports it, and
/// `onevcs` takes the change request's number out of its last segment either
/// way: two spellings of it could disagree about the very number this host is
/// asked about next.
fn url_of(opened: &Opened) -> String {
    format!("https://github.com/{}/pull/{}", opened.repo, opened.number)
}

/// `gh pr list --repo R --head H --base B --state open --json …`
///
/// Every change request this host still has open from `head` into `base`, which
/// is the question `onevcs` asks before it opens one. It used to answer empty
/// always, on the reading that a journey publishes a branch once — and a node
/// whose publication fails and is dispatched again publishes it twice. Against
/// the real host the second one finds the first's change request and adopts it,
/// and `gh pr create` on a branch that already has one **fails**; a host that
/// answered empty here would have this suite proving a second change request
/// nobody can open.
fn list(args: &[String], dir: &Path) -> ExitCode {
    if let Err(refusal) = shaped(
        args,
        "pr list",
        2,
        &[
            ("--repo", Shape::Named),
            ("--head", Shape::Named),
            ("--base", Shape::Named),
            ("--state", Shape::Exact("open")),
            // `onevcs` 0.52.0 reads the draft state and the description in the
            // same listing, rather than viewing each change request again.
            (
                "--json",
                Shape::Exact("number,url,state,headRefOid,isDraft,title,body"),
            ),
        ],
        &[],
    ) {
        return refusal;
    }
    let flag = |name: &str| fake::flag(args, name).unwrap_or_default();
    let open: Vec<serde_json::Value> = opened_changes(dir)
        .into_iter()
        // One state file holds every repository a journey registered, so without
        // this a branch name is answered out of another repository's changes.
        .filter(|change| change.repo == flag("--repo"))
        .filter(|change| change.head == flag("--head"))
        .filter(|change| change.base == flag("--base"))
        // A **draft** is open, which is what the host reports and what makes a
        // second publication of the same branch adopt it rather than try to open
        // a second change request beside it — which is how a draft comes never to
        // be lifted. `--state open` selects it on the real host too: drafts are
        // excluded by `--draft`, never by the state.
        .filter(|change| {
            matches!(
                recorded(dir, &change_key(dir, change)),
                Some(Change::Open | Change::Draft)
            )
        })
        .map(|change| {
            let head = head_of(dir, &change);
            let draft = recorded(dir, &change_key(dir, &change)) == Some(Change::Draft);
            serde_json::json!({
                "number": change.number,
                "url": url_of(&change),
                "state": "OPEN",
                "headRefOid": head.as_str(),
                "isDraft": draft,
                "title": change.title,
                "body": change.body,
            })
        })
        .collect();
    println!("{}", serde_json::json!(open));
    ExitCode::SUCCESS
}

/// Every change request this host has opened, in the order it opened them.
///
/// A line that is not one of [`Opened`] is **fatal**, for the reason [`recorded`]
/// gives: this file is what `pr create` wrote, and a record dropped here is a
/// change request this host would go on to open a second one beside. Syntax and
/// shape are one refusal, because a well-formed object missing `head` is no more
/// answerable than a line that is not JSON at all.
fn opened_changes(dir: &Path) -> Vec<Opened> {
    let path = dir.join("gh").join("opened.jsonl");
    read_if_present(&path)
        .unwrap_or_default()
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| {
            serde_json::from_str(line).unwrap_or_else(|error| {
                fake::fail(&format!(
                    "{} holds a line this host did not write: {error}: {line}",
                    path.display()
                ))
            })
        })
        .collect()
}

/// The change request an invocation addresses, or the refusal that it addresses
/// none.
///
/// `gh` addresses one by `--repo` **and** a number together, and so does this:
/// the number alone is a key into a state directory holding every repository a
/// journey registered, and a host that answered it would answer one
/// repository's question out of another's change requests. The number is one
/// and never zero besides — that is what `onevcs` takes out of the URL this host
/// printed and hands back here, and anything else names nothing it opened.
///
/// Every verb that takes an `ID` reads it through here, so none of them can be
/// the lenient one.
fn addressed(args: &[String], dir: &Path) -> Result<Opened, ExitCode> {
    let id = fake::required(args, 2, "ID")?;
    let Ok(number) = id.parse::<NonZeroU64>() else {
        eprintln!("{id} is not a pull request number");
        return Err(ExitCode::from(1));
    };
    let repo = fake::flag(args, "--repo").unwrap_or_default();
    opened_changes(dir)
        .into_iter()
        .find(|opened| opened.number == number && opened.repo == repo)
        .ok_or_else(|| {
            eprintln!("no pull request found for {id} in {repo}");
            ExitCode::from(1)
        })
}

/// What this host recorded about a change request it opened.
///
/// **Fatal** where there is nothing, rather than an answer: `pr create` writes
/// the record and the state together, so a change request [`addressed`] resolved
/// and this cannot is a fixture that lost one of the two.
fn state_of_opened(dir: &Path, opened: &Opened) -> Change {
    let id = change_key(dir, opened);
    recorded(dir, &id).unwrap_or_else(|| {
        fake::fail(&format!(
            "this host opened change request {id} and has no state for it"
        ))
    })
}

/// `gh api graphql -f query=… -f owner=O -f name=N`, selecting
/// `repository.autoMergeAllowed` — the one route `onevcs` reads auto-merge permission
/// through, since `gh repo view --json` has no such field.
///
/// Answered only where a journey scripts `gh.auto-merge` — `true` or `false` —
/// and refused as a query this host does not answer otherwise, which `onevcs` reads
/// as a repository that will not say and arms nothing on: every journey written
/// before this host could arm a merge meets the host it always met.
fn auto_merge(owner: &str, name: &str, dir: &Path) -> ExitCode {
    if owner.is_empty() || name.is_empty() {
        return fake::refuse("gh api graphql's autoMergeAllowed read names no repository");
    }
    let allowed = match fake::node_script(dir, "gh", "auto-merge").as_deref() {
        None => {
            return fake::refuse(
                "gh api graphql answers repository.autoMergeAllowed only where a journey \
                 scripted gh.auto-merge",
            );
        }
        Some("true") => true,
        Some("false") => false,
        other => fake::fail(&format!("gh.auto-merge holds {other:?}, not true or false")),
    };
    println!(
        "{}",
        serde_json::json!({ "data": { "repository": { "autoMergeAllowed": allowed } } })
    );
    ExitCode::SUCCESS
}

/// `gh api graphql -f query=… -f owner=O -f name=N`, selecting `repository.visibility`
/// — where `onevcs` 0.73.2 on asks a repository's visibility once its REST read went
/// unanswered, since GraphQL draws on an allowance of its own.
///
/// Answered only for the host `gh.visibility.rate-limited` scripts, which answers no
/// visibility read at all: GraphQL's own rate-limit refusal, `gh`'s line on stderr and
/// exit 1, after which `onevcs` reports the REST read's refusal unchanged. Refused as a
/// query this host does not answer otherwise, since no other journey's REST read goes
/// unanswered.
// llmlint: ignore[contracts_have_one_source_or_a_drift_gate] the query is
// `onevcs::GitHub::visibility_by_graphql`'s, which declares it as no data this repository can
// read. Its gate is `tests/e2e/publication_boundary.rs`'s
// `a_publication_whose_host_rate_limits_the_visibility_read_settles_on_an_unavailable_check`:
// the real linked `onevcs` asks this read, and a query that drifts from the one matched here is
// refused, which `onevcs` reports as a failed read rather than the REST refusal that journey
// asserts, so the drift fails it.
fn graphql_visibility(owner: &str, name: &str, dir: &Path) -> ExitCode {
    if owner.is_empty() || name.is_empty() {
        return fake::refuse("gh api graphql's repository.visibility read names no repository");
    }
    if !dir.join("gh.visibility.rate-limited").exists() {
        return fake::refuse(
            "gh api graphql answers repository.visibility only where a journey scripted \
             gh.visibility.rate-limited",
        );
    }
    eprintln!("gh: GraphQL: API rate limit exceeded for user ID 1.");
    ExitCode::from(1)
}

/// Where this host counts the reads of a change since its merge was armed.
fn armed_reads(dir: &Path, id: &str) -> PathBuf {
    dir.join("gh-armed").join(fake::segment(id))
}

/// Arm a change's merge, where the host has not landed it: what `pr merge --auto`
/// leaves for [`land_armed`] to read. Arming it again keeps the count it had, as
/// GitHub keeps an auto-merge already enabled.
fn arm(dir: &Path, id: &str) {
    let path = armed_reads(dir, id);
    if path.exists() {
        return;
    }
    if let Some(parent) = path.parent() {
        if let Err(error) = std::fs::create_dir_all(parent) {
            fake::fail(&format!("cannot create {}: {error}", parent.display()));
        }
    }
    if let Err(error) = std::fs::write(&path, "0") {
        fake::fail(&format!("cannot write {}: {error}", path.display()));
    }
}

/// Count one read of an armed change, and land it at the read `gh.lands-armed`
/// names: the host's own merge, performed once its checks passed, which nothing
/// asked for after the arm.
fn land_armed(dir: &Path, id: &str) {
    let Some(after) = fake::node_script(dir, "gh", "lands-armed") else {
        return;
    };
    let after: u64 = after
        .parse()
        .unwrap_or_else(|_| fake::fail(&format!("gh.lands-armed holds {after:?}, not a count")));
    let path = armed_reads(dir, id);
    let Some(count) = read_if_present(&path) else {
        return;
    };
    let count = count.trim().parse::<u64>().unwrap_or_else(|_| {
        fake::fail(&format!("{} holds {count:?}, not a count", path.display()))
    }) + 1;
    if let Err(error) = std::fs::write(&path, count.to_string()) {
        fake::fail(&format!("cannot write {}: {error}", path.display()));
    }
    if count >= after && recorded(dir, id) != Some(Change::Merged) {
        merge_now(dir, id);
    }
}

/// `gh pr view ID --repo R --json …`
fn view(args: &[String], dir: &Path) -> ExitCode {
    let fields = match args
        .windows(2)
        .find(|pair| pair[0] == "--json")
        .map(|pair| pair[1].as_str())
    {
        Some("headRefOid") => "headRefOid",
        Some("state,mergeCommit") => "state,mergeCommit",
        // Retirement reads the merged head in the same host response as the merge.
        Some("state,mergeCommit,headRefOid") => "state,mergeCommit,headRefOid",
        // `onevcs` 0.56 reads the issues a merged change request closes in the same view
        // as the merge, for the `closes` its landing reports.
        Some("state,mergeCommit,closingIssuesReferences") => {
            "state,mergeCommit,closingIssuesReferences"
        }
        Some("state,mergeCommit,headRefOid,closingIssuesReferences") => {
            "state,mergeCommit,headRefOid,closingIssuesReferences"
        }
        Some("statusCheckRollup") => "statusCheckRollup",
        // The rollup *and* the commit it was reported against, in one read.
        // `onevcs` 0.15.0 asks for the pair because a rollup read on its own
        // cannot say whether the checks in it ran on the head the publication
        // just pushed — which is how a stale verdict from an earlier head
        // decided a merge path and consumed a node's last retry.
        Some("headRefOid,statusCheckRollup") => "headRefOid,statusCheckRollup",
        // Whether the host is holding this change back. `onevcs` 0.17.1 reads it
        // on its own before it asks a change request to merge, and refuses a
        // response that does not carry it rather than reading silence as "not a
        // draft" — so a host that answered every other field would land work
        // somebody had held.
        Some("isDraft") => "isDraft",
        // The description as the host holds it, which `onevcs` 0.21.0 reads for
        // `change show` and after every `change describe`: what a drafter is
        // shown of the worker's own description, and what a journey reads back
        // to hold the description the closeout wrote to the one the host has.
        // `onevcs` 0.52.0 reads the draft state in that same view.
        Some("title,body,isDraft") => "title,body,isDraft",
        // Whether the change can merge into its base. `onevcs` 0.38.0 reads it
        // while it watches a merge it armed, so a conflict the host confirms
        // ends the watch as `sync-conflict` rather than waiting out its bound.
        // This host never computes a conflict: what it answers is `MERGEABLE`.
        Some("mergeable,mergeStateStatus") => "mergeable,mergeStateStatus",
        // When the host merged it. `onevcs` 0.42.0 reads it for the `landed_at`
        // every record of a hosted landing carries; GitHub answers `null` for a
        // change that has not merged.
        Some("mergedAt") => "mergedAt",
        _ => "number,state,mergeStateStatus,headRefOid,mergeCommit,statusCheckRollup",
    };
    if let Err(refusal) = shaped(
        args,
        "pr view",
        3,
        &[("--repo", Shape::Named), ("--json", Shape::Exact(fields))],
        &[],
    ) {
        return refusal;
    }
    let opened = match addressed(args, dir) {
        Ok(opened) => opened,
        Err(refusal) => return refusal,
    };
    if matches!(
        fields,
        "state,mergeCommit,headRefOid,closingIssuesReferences"
            | "state,mergeCommit,closingIssuesReferences"
    ) {
        if let Some(script) = fake::node_script(dir, "gh", "merge-evidence") {
            return match serde_json::from_str::<serde_json::Value>(&script) {
                Ok(value) => answered(&value),
                Err(why) => fake::refuse(&format!("invalid merge-evidence script: {why}")),
            };
        }
    }

    let id = change_key(dir, &opened);
    land_armed(dir, &id);
    let state = state_of_opened(dir, &opened);
    let merged = state == Change::Merged;
    write_phase(dir, &id, state);
    let reported = scripted_checks(dir, &id, &opened.repo, state);
    // Only a read that asked for the rollup has been told what is still running.
    if fields.contains("statusCheckRollup") {
        told_running(dir, &id, state, &reported);
    }
    let saved_merge = merged.then(|| merged_record(dir, &id)).flatten();
    let head = saved_merge
        .as_ref()
        .map_or_else(|| head_of(dir, &opened), |saved| Sha(saved.head.0.clone()));
    // A fixture that pushed the host's merge can report its actual base commit.
    let merge_commit = if let Some(saved) = &saved_merge {
        Sha(saved.commit.0.clone())
    } else if dir.join("gh.real-merge-commit").exists() {
        let mut landed = opened.clone();
        landed.head = opened.base.clone();
        head_of(dir, &landed)
    } else {
        Sha::parse(MERGE_SHA).expect("the constant merge commit is an object id")
    };
    println!(
        "{}",
        serde_json::json!({
            "number": opened.number,
            // As `pr create` recorded them and `pr edit` rewrote them: the two
            // fields `onevcs` reads a description out of, answered from the
            // record rather than from anything this invocation was given.
            "title": opened.title,
            "body": opened.body,
            "state": match state {
                Change::Merged => "MERGED",
                Change::Closed | Change::ClosedDraft => "CLOSED",
                Change::Open | Change::Draft => "OPEN",
            },
            "mergeable": "MERGEABLE",
            "mergeStateStatus": "CLEAN",
            "headRefOid": head.as_str(),
            // Whether the host is holding this change back. Read off the state
            // `pr create` and `pr ready` write, so what this answers is what this
            // host actually did rather than what it was asked to do.
            "isDraft": state == Change::Draft,
            "mergeCommit": merged.then(|| serde_json::json!({"oid": merge_commit.as_str()})),
            "mergedAt": saved_merge.as_ref().map(|saved| saved.merged_at.clone()).or_else(|| merged.then(|| read_if_present(&merged_at(dir, &id))).flatten()),
            "closingIssuesReferences": closing_issues(dir),
            // What this host reports about the change request's checks, which is
            // the scripted part: unscripted it reports none, which is the
            // repository whose only bar is the `command:` gate its rules name.
            // Under `gh.rollup-addresses`, each check carries the address `gh pr checks`
            // gives it, as the real rollup's `detailsUrl` does.
            "statusCheckRollup": reported
                .iter()
                .enumerate()
                .map(|(index, check)| {
                    let mut entry = check.rollup_entry(reran_on_lift(dir, state));
                    if dir.join("gh.rollup-addresses").exists() {
                        entry["detailsUrl"] = serde_json::json!(format!(
                            "https://github.com/{}/actions/runs/1/job/{}",
                            opened.repo,
                            index + 1
                        ));
                    }
                    entry
                })
                .collect::<Vec<_>>(),
        })
    );
    ExitCode::SUCCESS
}

/// Write down where the work on change request `id`'s head stands as of this read, which
/// every read of the change request does before it reports anything about its checks.
fn write_phase(dir: &Path, id: &str, state: Change) {
    let phase = if draft_running(dir, id, state) {
        DraftPhase::Running
    } else {
        DraftPhase::Finished
    };
    let path = draft_phase_path(dir, id);
    let phase = serde_json::to_string(&phase).unwrap_or_else(|error| {
        fake::fail(&format!("the draft phase does not serialize: {error}"))
    });
    if let Err(error) = std::fs::write(&path, phase) {
        fake::fail(&format!("cannot write {}: {error}", path.display()));
    }
}

/// Write down that a read which reported `reported` told its caller the work on draft
/// `id`'s head is still running, where it did.
fn told_running(dir: &Path, id: &str, state: Change, reported: &[Check]) {
    if reported_draft_running(dir, id, state)
        && reported
            .iter()
            .any(|check| !matches!(check.state, State::Settled(_)))
    {
        report_running(dir, id);
    }
}

/// A REST answer as `gh api --include` prints one that succeeded: the status line and
/// headers on stdout ahead of the body, which is what `onevcs` 0.69.0 asks every REST
/// read of a change request and its checks for, so a request the host did not answer
/// is told from one it refused.
fn answered(body: &serde_json::Value) -> ExitCode {
    print!("HTTP/2.0 200 OK\r\nContent-Type: application/json; charset=utf-8\r\n\r\n{body}");
    ExitCode::SUCCESS
}

/// The one flag every REST read here is asked with, refused otherwise.
fn included(args: &[String], path: &str) -> Result<(), ExitCode> {
    if args.len() != 3 || args[2] != "--include" {
        return Err(fake::refuse(&format!(
            "gh api {path} takes exactly `--include` here: {args:?}"
        )));
    }
    Ok(())
}

/// Whether `path` reads one change request by number — `repos/O/N/pulls/<n>` — rather
/// than writing to it, which [`patch_pull`] answers.
fn pull_read(args: &[String], path: &str) -> bool {
    let segments: Vec<&str> = path.split('/').collect();
    matches!(segments.as_slice(), ["repos", _, _, "pulls", number] if !number.is_empty() && number.chars().all(|c| c.is_ascii_digit()))
        && !args.iter().any(|arg| arg == "--method")
}

/// Where this host writes down which change request it last reported at commit `sha`
/// in `repo`, so the reads of the checks on that commit that follow are answered about
/// that change request even where several stand at one commit.
fn head_reported(dir: &Path, repo: &str, sha: &Sha) -> PathBuf {
    dir.join("gh").join(format!(
        "{}.head-reported",
        fake::segment(&format!("{repo}@{}", sha.as_str()))
    ))
}

/// One change request as GitHub's REST API describes it, from what this host recorded,
/// writing down that this host reported it at its head ([`head_reported`]).
fn report_pull(dir: &Path, opened: &Opened, state: Change) -> serde_json::Value {
    let id = change_key(dir, opened);
    let merged = state == Change::Merged;
    let saved_merge = merged.then(|| merged_record(dir, &id)).flatten();
    let merge_commit = if let Some(saved) = &saved_merge {
        Sha(saved.commit.0.clone())
    } else if dir.join("gh.real-merge-commit").exists() {
        let mut landed = opened.clone();
        landed.head = opened.base.clone();
        head_of(dir, &landed)
    } else {
        Sha::parse(MERGE_SHA).expect("the constant merge commit is an object id")
    };
    let head = saved_merge
        .as_ref()
        .map_or_else(|| head_of(dir, opened), |saved| Sha(saved.head.0.clone()));
    if let Err(error) = std::fs::write(
        head_reported(dir, &opened.repo, &head),
        opened.number.to_string(),
    ) {
        fake::fail(&format!(
            "cannot record the head this host reported: {error}"
        ));
    }
    serde_json::json!({
        "number": opened.number,
        "html_url": url_of(opened),
        "url": format!("https://api.github.com/repos/{}/pulls/{}", opened.repo, opened.number),
        "state": match state {
            Change::Merged | Change::Closed | Change::ClosedDraft => "closed",
            Change::Open | Change::Draft => "open",
        },
        "merged": merged,
        "merged_at": saved_merge.as_ref().map(|saved| saved.merged_at.clone()).or_else(|| merged.then(|| read_if_present(&merged_at(dir, &id))).flatten()),
        "merge_commit_sha": merged.then(|| merge_commit.as_str().to_owned()),
        "head": {"ref": opened.head, "sha": head.as_str()},
        "base": {"ref": opened.base},
        "draft": state == Change::Draft,
        "title": opened.title,
        // GitHub answers a change request with no body as `null`, never as "".
        "body": (!opened.body.is_empty()).then(|| opened.body.clone()),
        "mergeable": true,
        "mergeable_state": "clean",
    })
}

/// `gh api repos/O/N/pulls/<n> --include`
///
/// One change request by number, which `onevcs` 0.69.0 reads over REST where it read
/// `gh pr view` before (onevcs #229): its head for every reading of its checks, its
/// draft state, its description and whether it can merge. A read of the change, as a
/// `pr view` is, so it counts toward an armed merge and records the draft's phase.
fn pull(args: &[String], dir: &Path, path: &str) -> ExitCode {
    if let Err(refusal) = included(args, path) {
        return refusal;
    }
    let segments: Vec<&str> = path.split('/').collect();
    let repo = format!("{}/{}", segments[1], segments[2]);
    let Some(opened) = segments[4].parse::<NonZeroU64>().ok().and_then(|number| {
        opened_changes(dir)
            .into_iter()
            .find(|opened| opened.number == number && opened.repo == repo)
    }) else {
        print!(
            "HTTP/2.0 404 Not Found\r\nContent-Type: application/json; charset=utf-8\r\n\r\n{}",
            serde_json::json!({"message": "Not Found", "status": "404"})
        );
        eprintln!("gh: Not Found (HTTP 404)");
        return ExitCode::from(1);
    };
    let id = change_key(dir, &opened);
    land_armed(dir, &id);
    let state = state_of_opened(dir, &opened);
    write_phase(dir, &id, state);
    answered(&report_pull(dir, &opened, state))
}

/// `gh api repos/O/N/pulls?head=O:H[&base=B]&state=open&per_page=100 --include`
///
/// Every change request this host still has open from `head` into `base`, the REST
/// listing `onevcs` 0.69.0 asks where it asked `gh pr list` before, and answered for
/// the reason [`list`] gives. Naming no `base`, it is every one open from `head` whatever
/// its base, which is what a publication asks from `onevcs` 0.78.1 on (onevcs #844).
fn list_pulls(args: &[String], dir: &Path, path: &str) -> ExitCode {
    if let Some(why) = fake::node_script(dir, "gh", "change-read.fail") {
        eprintln!("HTTP 403: {why}");
        return ExitCode::from(1);
    }
    if let Err(refusal) = included(args, path) {
        return refusal;
    }
    let (base_path, query) = path.split_once('?').unwrap_or((path, ""));
    let segments: Vec<&str> = base_path.split('/').collect();
    let ["repos", owner, name, "pulls"] = segments.as_slice() else {
        return fake::refuse(&format!("unknown gh api path '{path}'"));
    };
    let repo = format!("{owner}/{name}");
    let pairs = match query_pairs(query) {
        Ok(pairs) => pairs,
        Err(why) => return fake::refuse(&format!("gh api {path}: {why}")),
    };
    let keys: Vec<&str> = pairs.iter().map(|(key, _)| key.as_str()).collect();
    if keys != ["head", "state", "per_page"]
        && keys != ["head", "base", "state", "per_page"]
        && keys != ["head", "base", "state", "per_page", "page"]
    {
        return fake::refuse(&format!(
            "gh api {path} asks a listing this host has not been written an answer to"
        ));
    }
    let named = |key: &str| {
        pairs
            .iter()
            .find(|(named, _)| named == key)
            .map(|(_, value)| value.as_str())
    };
    let value = |key: &str| named(key).unwrap_or_default();
    let base = named("base");
    let closed = value("state") == "closed";
    if !matches!(value("state"), "open" | "closed")
        || value("per_page") != "100"
        || (closed && (value("page") != "1" || base.is_none()))
        || (!closed && !value("page").is_empty())
    {
        return fake::refuse(&format!("gh api {path} asks for an unsupported pulls page"));
    }
    let Some(head) = value("head").strip_prefix(&format!("{owner}:")) else {
        return fake::refuse(&format!("gh api {path} names a head outside {owner}"));
    };
    if head.is_empty() || base == Some("") {
        return fake::refuse(&format!("gh api {path} names an empty head or base"));
    }
    {
        if let Some(script) = fake::node_script(
            dir,
            "gh",
            if closed { "closed-pulls" } else { "open-pulls" },
        ) {
            return match serde_json::from_str::<serde_json::Value>(&script) {
                Ok(value) => answered(&value),
                Err(why) => fake::refuse(&format!("invalid closed-pulls script: {why}")),
            };
        }
    }
    let pulls: Vec<serde_json::Value> = opened_changes(dir)
        .into_iter()
        .filter(|change| {
            change.repo == repo
                && change.head == head
                && base.is_none_or(|base| change.base == base)
        })
        .filter_map(|change| {
            let state = recorded(dir, &change_key(dir, &change))?;
            (if closed {
                matches!(state, Change::Merged | Change::Closed | Change::ClosedDraft)
            } else {
                matches!(state, Change::Open | Change::Draft)
            })
            .then(|| report_pull(dir, &change, state))
        })
        .collect();
    answered(&serde_json::json!(pulls))
}

/// A query string's `key=value` pairs in order, each decoded as `application/x-www-form-urlencoded`
/// — the encoding `onevcs` writes a branch or a check name into a REST path with — or
/// why it is not one: an empty component, a pair with no `=`, a `%` not followed by two
/// hex digits, or bytes that decode to no UTF-8 are a query `onevcs` never writes, and
/// answering a lenient reading of one would be this host answering a question nobody
/// asked.
fn query_pairs(query: &str) -> Result<Vec<(String, String)>, String> {
    let decode = |text: &str| {
        let bytes = text.as_bytes();
        let mut out = Vec::with_capacity(bytes.len());
        let mut at = 0;
        while at < bytes.len() {
            match bytes[at] {
                b'+' => out.push(b' '),
                b'%' => {
                    let byte = bytes
                        .get(at + 1..at + 3)
                        .and_then(|hex| std::str::from_utf8(hex).ok())
                        .filter(|hex| hex.chars().all(|c| c.is_ascii_hexdigit()))
                        .and_then(|hex| u8::from_str_radix(hex, 16).ok())
                        .ok_or_else(|| format!("{text:?} carries a malformed percent escape"))?;
                    out.push(byte);
                    at += 2;
                }
                byte => out.push(byte),
            }
            at += 1;
        }
        String::from_utf8(out).map_err(|_| format!("{text:?} decodes to no UTF-8"))
    };
    query
        .split('&')
        .map(|pair| {
            let (key, value) = pair
                .split_once('=')
                .ok_or_else(|| format!("query component {pair:?} is no `key=value` pair"))?;
            Ok((decode(key)?, decode(value)?))
        })
        .collect()
}

/// The change request a read of commit `sha`'s checks in `repo` is about: the one this
/// host last reported at that commit, and otherwise the newest it opened there.
fn change_at(dir: &Path, repo: &str, sha: &Sha) -> Option<Opened> {
    // Fatal where the record is not a change request's number, for [`recorded`]'s
    // reason: this host wrote it, so a record it cannot read is a broken fixture.
    let path = head_reported(dir, repo, sha);
    let reported = read_if_present(&path).map(|number| {
        number.trim().parse::<NonZeroU64>().unwrap_or_else(|_| {
            fake::fail(&format!(
                "{} holds {number:?}, which is no change request's number",
                path.display()
            ))
        })
    });
    let opened = opened_changes(dir);
    reported
        .and_then(|number| {
            opened
                .iter()
                .find(|change| change.repo == repo && change.number == number)
                .cloned()
        })
        .or_else(|| {
            opened
                .into_iter()
                .filter(|change| change.repo == repo)
                .rfind(|change| head_of(dir, change).as_str() == sha.as_str())
        })
}

/// The repository and commit of a `repos/O/N/commits/<sha>/<leaf>` read, or the
/// refusal that the path is not one.
fn commit_read(path: &str, leaf: &str) -> Result<(String, Sha, String), ExitCode> {
    let (base, query) = path.split_once('?').unwrap_or((path, ""));
    let segments: Vec<&str> = base.split('/').collect();
    let ["repos", owner, name, "commits", sha, last] = segments.as_slice() else {
        return Err(fake::refuse(&format!("unknown gh api path '{path}'")));
    };
    if owner.is_empty() || name.is_empty() || *last != leaf {
        return Err(fake::refuse(&format!("unknown gh api path '{path}'")));
    }
    let Some(sha) = Sha::parse(sha).filter(|parsed| parsed.as_str() == *sha) else {
        return Err(fake::refuse(&format!(
            "gh api path '{path}' names no commit"
        )));
    };
    Ok((format!("{owner}/{name}"), sha, query.to_owned()))
}

/// `gh api repos/O/N/commits/<sha>/check-runs?[check_name=C&]per_page=100 --include`
///
/// The check runs on one commit, which `onevcs` 0.69.0 reads where it read the rollup
/// `gh pr view` reported and the links `gh pr checks` did (onevcs #229): the scripted
/// checks of the change request standing at that commit, each naming the commit as its
/// `head_sha`. Filtered by `check_name`, it is the lookup of where one check ran that
/// releases below 0.73.5 made, whose `details_url` ends in the job id a log is asked
/// for by; unfiltered, it is a reading of the checks, which records what it told its
/// caller was still running, and carries that address under `gh.rollup-addresses`.
fn check_runs(args: &[String], dir: &Path, path: &str) -> ExitCode {
    if let Err(refusal) = included(args, path) {
        return refusal;
    }
    let (repo, sha, query) = match commit_read(path, "check-runs") {
        Ok(read) => read,
        Err(refusal) => return refusal,
    };
    let pairs = match query_pairs(&query) {
        Ok(pairs) => pairs,
        Err(why) => return fake::refuse(&format!("gh api {path}: {why}")),
    };
    let only = match pairs.as_slice() {
        [(per_page, page)] if per_page == "per_page" && page == "100" => None,
        [(check_name, name), (per_page, page)]
            if check_name == "check_name" && per_page == "per_page" && page == "100" =>
        {
            Some(name.clone())
        }
        _ => {
            return fake::refuse(&format!(
                "gh api {path} asks for check runs this host has not been written an answer to"
            ))
        }
    };
    let Some(opened) = change_at(dir, &repo, &sha) else {
        return answered(&serde_json::json!({"total_count": 0, "check_runs": []}));
    };
    let id = change_key(dir, &opened);
    let state = state_of_opened(dir, &opened);
    let reported = scripted_checks(dir, &id, &repo, state);
    if only.is_none() {
        told_running(dir, &id, state, &reported);
    }
    let addressed = only.is_some() || dir.join("gh.rollup-addresses").exists();
    let runs: Vec<serde_json::Value> = reported
        .iter()
        .enumerate()
        .filter(|(_, check)| only.as_ref().is_none_or(|name| *name == check.name))
        .map(|(index, check)| {
            let rollup = check.rollup_entry(reran_on_lift(dir, state));
            let mut run = serde_json::json!({
                "id": index + 1,
                "name": check.name,
                "head_sha": sha.as_str(),
                "status": check.state.status(),
                "conclusion": rollup.get("conclusion"),
                "started_at": rollup.get("startedAt"),
                "completed_at": rollup.get("completedAt"),
            });
            // The details URL, whose last segment is the job id `onevcs` takes out of
            // it to ask for a log — answered where `pr checks` answered its `link` and
            // where the rollup carried a `detailsUrl`, and nowhere else. `onevcs`
            // 0.73.5 on reads it off this unfiltered listing and asks for no other, so
            // a journey wanting a red check's log scripts `gh.rollup-addresses`.
            if addressed {
                run["details_url"] = serde_json::json!(format!(
                    "https://github.com/{repo}/actions/runs/1/job/{}",
                    index + 1
                ));
            }
            run
        })
        .collect();
    answered(&serde_json::json!({"total_count": runs.len(), "check_runs": runs}))
}

/// `gh api repos/O/N/commits/<sha>/status?per_page=100 --include`
///
/// The combined status of one commit, which `onevcs` 0.69.0 reads beside its check
/// runs. Every check this host reports is a check run, so it posts no status: GitHub's
/// answer for a commit no integration posted to.
fn commit_status(args: &[String], path: &str) -> ExitCode {
    if let Err(refusal) = included(args, path) {
        return refusal;
    }
    let (_, sha, query) = match commit_read(path, "status") {
        Ok(read) => read,
        Err(refusal) => return refusal,
    };
    if query != PER_PAGE {
        return fake::refuse(&format!(
            "gh api {path} asks for a status this host has not been written an answer to"
        ));
    }
    answered(&serde_json::json!({
        "state": "pending",
        "sha": sha.as_str(),
        "total_count": 0,
        "statuses": [],
    }))
}

/// The issues every change request on this host closes, as GitHub answers
/// `closingIssuesReferences`: one node per `owner/name#N` a journey scripted in
/// `gh.closes`, whitespace-separated, and none where it scripted nothing.
fn closing_issues(dir: &Path) -> Vec<serde_json::Value> {
    let scripted = read_if_present(&dir.join("gh.closes")).unwrap_or_default();
    let named = |part: &str| {
        !part.is_empty()
            && part
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    };
    scripted
        .split_whitespace()
        .map(|issue| {
            let read = issue.split_once('#').and_then(|(repository, number)| {
                let (owner, name) = repository.split_once('/')?;
                let number = number.parse::<u64>().ok().filter(|number| *number > 0)?;
                (named(owner) && named(name)).then_some((owner, name, number))
            });
            let Some((owner, name, number)) = read else {
                fake::fail(&format!(
                    "gh.closes holds {issue:?}, which is not owner/name#N"
                ))
            };
            serde_json::json!({
                "number": number,
                "repository": {"name": name, "owner": {"login": owner}},
            })
        })
        .collect()
}

/// Where a check is, and — once it has finished — how it ended.
///
/// One value rather than a status beside an optional conclusion, because those
/// two have exactly one legal pairing each way: a `completed` check has a
/// conclusion and an unfinished one cannot have. Split, a scripted line could say
/// `in_progress failure`, which is a host state GitHub never reports and a
/// journey would then be asserting against.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    Queued,
    Running,
    Settled(Conclusion),
}

/// How a settled check ended, as GitHub spells it.
///
/// Green and red both: a journey proving a red check has to be able to write a
/// green one beside it or it has proved only that this host says no.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Conclusion {
    Success,
    Skipped,
    Neutral,
    Failure,
    Cancelled,
    TimedOut,
    /// A check the host set aside as out of date, which says nothing about the
    /// tree — the conclusion `onevcs` 0.23.0 reads as no verdict beside
    /// `cancelled`.
    Stale,
}

/// Whether branch protection lists the check, so that a merge waits on it.
///
/// Named rather than a `bool`, because it is the field that decides whether a red
/// check ends a publication, and `Check { .., true }` at a call site says nothing
/// about which of the two it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Blocks {
    Required,
    Advisory,
}

impl Conclusion {
    const EVERY: &'static [Self] = &[
        Self::Success,
        Self::Skipped,
        Self::Neutral,
        Self::Failure,
        Self::Cancelled,
        Self::TimedOut,
        Self::Stale,
    ];

    fn wire(self) -> &'static str {
        match self {
            Self::Success => "success",
            Self::Skipped => "skipped",
            Self::Neutral => "neutral",
            Self::Failure => "failure",
            Self::Cancelled => "cancelled",
            Self::TimedOut => "timed_out",
            Self::Stale => "stale",
        }
    }

    fn parse(word: &str) -> Option<Self> {
        Self::EVERY.iter().copied().find(|it| it.wire() == word)
    }
}

impl State {
    fn status(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Running => "in_progress",
            Self::Settled(_) => "completed",
        }
    }

    /// One scripted `STATUS CONCLUSION` pair, or why it is not one.
    ///
    /// `-` is the conclusion of a check that has not finished, and it is
    /// **required** there rather than optional: a line short of a field is a line
    /// whose author meant something this program would have to guess.
    fn parse(status: &str, conclusion: &str) -> Result<Self, String> {
        let concluded = |conclusion: &str| {
            Conclusion::parse(conclusion).ok_or_else(|| {
                let every: Vec<&str> = Conclusion::EVERY.iter().map(|it| it.wire()).collect();
                format!("{conclusion:?} is not a conclusion this host reports; they are {every:?}")
            })
        };
        match (status, conclusion) {
            ("queued", "-") => Ok(Self::Queued),
            ("in_progress", "-") => Ok(Self::Running),
            ("completed", "-") => Err(
                "a `completed` check concludes something; write its conclusion where the `-` is"
                    .to_owned(),
            ),
            ("completed", concluded_as) => concluded(concluded_as).map(Self::Settled),
            ("queued" | "in_progress", concluded_as) => Err(format!(
                "a {status} check has not finished and cannot conclude {concluded_as:?}; write `-`"
            )),
            (other, _) => Err(format!(
                "{other:?} is not a status this host reports; they are \"queued\", \
                 \"in_progress\", and \"completed\""
            )),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Check {
    /// Branch protection lists checks by name, and a red one's refusal names it,
    /// so this is the whole of how a journey addresses one.
    name: String,
    state: State,
    blocks: Blocks,
}

impl Check {
    /// One scripted line, or the refusal that it is not one.
    ///
    /// `NAME STATUS CONCLUSION REQUIRED`, four fields always. Nothing is
    /// defaulted: a line this program filled in for its author would answer a
    /// journey that was never written.
    ///
    /// The last three fields are taken from the *end* of the line, so everything
    /// before them is the name however many words it is. Every GitHub matrix job
    /// is named with whitespace — `check (macos-latest)`, `test-os
    /// (windows-latest)` — so a host that could only report a one-word check name
    /// would be a host no journey could meet the real ones on.
    fn parse(line: &str) -> Result<Self, String> {
        let fields: Vec<&str> = line.split_whitespace().collect();
        if fields.len() < 4 {
            return Err(format!(
                "a scripted check is `NAME STATUS CONCLUSION REQUIRED`, and {line:?} is not"
            ));
        }
        let (words, tail) = fields.split_at(fields.len() - 3);
        let (name, status, conclusion, blocks) = (words.join(" "), tail[0], tail[1], tail[2]);
        let state =
            State::parse(status, conclusion).map_err(|why| format!("check {name:?}: {why}"))?;
        let blocks = match blocks {
            "required" => Blocks::Required,
            "advisory" => Blocks::Advisory,
            other => {
                return Err(format!(
                    "check {name:?} is {other:?}, which says nothing about whether it blocks the \
                     merge; write `required` or `advisory`"
                ))
            }
        };
        Ok(Check {
            name,
            state,
            blocks,
        })
    }

    /// The check as `gh pr view --json statusCheckRollup` reports it.
    ///
    /// `conclusion` is **absent** rather than null while a check is running,
    /// which is what the real rollup does and what `onevcs` reads as "the host
    /// cannot know yet".
    ///
    /// A check that has started carries `startedAt`. Where `rerun` is set, the run a
    /// ready change reports is a different run from the draft's: a workflow that runs
    /// on `ready_for_review` re-runs on a lift, and `onevcs` 0.36.0 tells a run
    /// attached after a lift from the draft's by that start alone. A check that
    /// concluded carries `completedAt` too, which `onevcs` 0.56.6 records on its
    /// `change-check` beside the start.
    fn rollup_entry(&self, rerun: bool) -> serde_json::Value {
        let mut entry = serde_json::json!({"name": self.name, "status": self.state.status()});
        if self.state != State::Queued {
            entry["startedAt"] = serde_json::json!(if rerun {
                READY_RUN_STARTED
            } else {
                DRAFT_RUN_STARTED
            });
        }
        if let State::Settled(conclusion) = self.state {
            entry["conclusion"] = serde_json::json!(conclusion.wire());
            entry["completedAt"] = serde_json::json!(if rerun {
                READY_RUN_COMPLETED
            } else {
                DRAFT_RUN_COMPLETED
            });
        }
        entry
    }
}

/// When the run a draft reported started.
const DRAFT_RUN_STARTED: &str = "2026-01-01T00:00:00Z";

/// When the run a ready change reported started — a later run than the draft's.
const READY_RUN_STARTED: &str = "2026-01-01T00:05:00Z";

/// When the run a draft reported concluded.
const DRAFT_RUN_COMPLETED: &str = "2026-01-01T00:03:00Z";

/// When the run a ready change reported concluded.
const READY_RUN_COMPLETED: &str = "2026-01-01T00:08:00Z";

/// What this host reports about one change request's checks.
///
/// Scripted `gh.checks`, one check per line, with `gh.checks.<NUMBER>` beside it
/// for a journey that has more than one change request open at once and needs
/// this host to answer differently about each. `gh.checks.draft`, where scripted,
/// is what the host reports **while the change is a draft**, over both: the
/// repository whose workflows skip a draft, whose checks run only once it is
/// lifted — or, where `gh.draft.finishes-once-reported` is scripted, only until the
/// work on the draft's head finishes ([`draft_running`]).
///
/// A line this program cannot read is **fatal**, not skipped: a journey scripting
/// a check this host quietly dropped would assert against a rollup nobody wrote.
fn scripted_checks(dir: &Path, id: &str, repo: &str, change: Change) -> Vec<Check> {
    // `gh.checks.later`: what the host reports once `gh.checks.later-ms` milliseconds
    // have passed since it first reported this change request's checks — a check that
    // concludes while the publication's watch is still reading.
    let later = fake::node_script(dir, "gh", "checks.later").filter(|_| {
        let wait: u64 = fake::node_script(dir, "gh", "checks.later-ms").map_or(0, |ms| {
            ms.parse()
                .unwrap_or_else(|_| fake::fail(&format!("gh.checks.later-ms {ms:?} is no delay")))
        });
        let first = dir
            .join("gh")
            .join(format!("{}.checks-first", fake::segment(id)));
        let now = u64::try_from(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |at| at.as_millis()),
        )
        .unwrap_or(u64::MAX);
        let since = first_seen(&first, now);
        now.saturating_sub(since) >= wait
    });
    let text = later.or_else(|| {
        reported_draft_running(dir, id, change)
            .then(|| fake::node_script(dir, "gh", "checks.draft"))
            .flatten()
            .or_else(|| fake::node_script(dir, "gh", &format!("checks.{}", fake::segment(id))))
            // `gh.checks.repo.<OWNER>.<NAME>`: what every change request of one repository
            // reports, for a journey whose change requests are numbered in no fixed order.
            .or_else(|| fake::node_script(dir, "gh", &repo_script("checks", repo)))
            .or_else(|| fake::node_script(dir, "gh", "checks"))
    });
    let Some(text) = text else {
        return Vec::new();
    };
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(|line| Check::parse(line).unwrap_or_else(|why| fake::fail(&why)))
        .collect()
}

/// Whether the workflow here runs on `ready_for_review`: unless `gh.no-ready-trigger` says
/// it has no such trigger.
fn runs_on_ready(dir: &Path) -> bool {
    !dir.join("gh.no-ready-trigger").exists()
}

/// Whether a ready change reports a later run than its draft did: a lift starts one
/// where the workflow [`runs_on_ready`].
fn reran_on_lift(dir: &Path, change: Change) -> bool {
    change != Change::Draft && runs_on_ready(dir)
}

/// Whether change request `id` is a draft whose head is still being worked on, which
/// is when it reports the `.draft` scripts.
///
/// Without `gh.draft.finishes-once-reported` that is the whole of its time as a draft.
/// With it, the work finishes once this host has reported it still running
/// ([`report_running`]): a journey about a draft held while something runs meets that
/// hold however long the machine takes to reach the read that decides it, where a
/// clock started at the host's first answer would have the work finish unseen on a
/// slow one.
fn draft_running(dir: &Path, id: &str, change: Change) -> bool {
    if change != Change::Draft {
        return false;
    }
    !dir.join("gh.draft.finishes-once-reported").exists() || !running_reported(dir, id).exists()
}

/// Where it is written down that this host told its caller the work on draft `id`'s
/// head was still running, because nothing carries that between two invocations of a
/// program that exits.
fn running_reported(dir: &Path, id: &str) -> PathBuf {
    dir.join("gh")
        .join(format!("{}.running-reported", fake::segment(id)))
}

/// Write down that a read just reported the work on draft `id`'s head as running, so
/// it finishes from the next `pr view` on — the reads of the poll this one belongs to
/// keep its phase ([`reported_draft_running`]).
fn report_running(dir: &Path, id: &str) {
    let path = running_reported(dir, id);
    if let Err(error) = std::fs::write(&path, "") {
        fake::fail(&format!("cannot write {}: {error}", path.display()));
    }
}

/// The last rollup's phase, persisted between the host's separate reads.
#[derive(serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
enum DraftPhase {
    Running,
    Finished,
}

/// Where the last rollup's phase is held across this host's subprocess reads.
fn draft_phase_path(dir: &Path, id: &str) -> PathBuf {
    dir.join("gh")
        .join(format!("{}.checks-phase", fake::segment(id)))
}

/// Reuse the last rollup's phase until another rollup reports the required check.
/// Reads before any rollup fall back to whether the work was reported running, and a
/// ready change finishes immediately regardless of what the last draft rollup reported.
fn reported_draft_running(dir: &Path, id: &str, change: Change) -> bool {
    if change != Change::Draft {
        return false;
    }
    let path = draft_phase_path(dir, id);
    let Some(phase) = read_if_present(&path) else {
        return draft_running(dir, id, change);
    };
    match serde_json::from_str::<DraftPhase>(&phase).unwrap_or_else(|error| {
        fake::fail(&format!(
            "{} holds an invalid phase: {error}",
            path.display()
        ))
    }) {
        DraftPhase::Running => true,
        DraftPhase::Finished => false,
    }
}

/// Which of the two activity reads a scripted record answers, which decides the
/// script it is read from and the fields its lines carry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// A workflow run: `gh.runs.draft`, `NAME STATUS CONCLUSION`.
    Run,
    /// A check suite: `gh.suites.draft`, `APP STATUS CONCLUSION RUNS`.
    Suite,
}

impl Kind {
    fn script(self) -> &'static str {
        match self {
            Self::Run => "runs.draft",
            Self::Suite => "suites.draft",
        }
    }
}

/// What a scripted record is beyond its name and state — and a suite alone has a
/// count of check runs, so a run cannot carry one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Record {
    Run,
    /// GitHub's `latest_check_runs_count`.
    Suite {
        runs: u64,
    },
}

/// One scripted workflow run or check suite on a draft's head.
///
/// Taken from the end of the line, as a [`Check`] is, so a name may carry spaces.
struct Activity {
    name: String,
    state: State,
    record: Record,
}

impl Activity {
    /// Every line of the script `kind` reads. Fatal on a line it cannot read, for
    /// [`scripted_checks`]'s reason.
    fn scripted(dir: &Path, kind: Kind) -> Vec<Self> {
        let Some(text) = fake::node_script(dir, "gh", kind.script()) else {
            return Vec::new();
        };
        text.lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .map(|line| Self::parse(kind, line).unwrap_or_else(|why| fake::fail(&why)))
            .collect()
    }

    fn parse(kind: Kind, line: &str) -> Result<Self, String> {
        let (shape, tail) = match kind {
            Kind::Run => ("NAME STATUS CONCLUSION", 2),
            Kind::Suite => ("APP STATUS CONCLUSION RUNS", 3),
        };
        let fields: Vec<&str> = line.split_whitespace().collect();
        if fields.len() <= tail {
            return Err(format!(
                "a scripted gh.{} line is `{shape}`, and {line:?} is not",
                kind.script()
            ));
        }
        let (words, tail) = fields.split_at(fields.len() - tail);
        let name = words.join(" ");
        let state = State::parse(tail[0], tail[1]).map_err(|why| format!("{name:?}: {why}"))?;
        let record = match kind {
            Kind::Run => Record::Run,
            Kind::Suite => Record::Suite {
                runs: tail[2]
                    .parse()
                    .map_err(|_| format!("suite {name:?} counts {:?} check runs", tail[2]))?,
            },
        };
        Ok(Self {
            name,
            state,
            record,
        })
    }

    /// Where this record stands once the work on the head has finished: completed,
    /// green — except a suite with no check runs, which GitHub leaves as it was for
    /// ever, because nothing in it ever runs.
    fn finished(self) -> Self {
        if self.record == (Record::Suite { runs: 0 }) {
            return self;
        }
        Self {
            state: State::Settled(Conclusion::Success),
            ..self
        }
    }

    /// GitHub's `status` and `conclusion` pair, the second `null` until it completes.
    fn status(&self) -> (&'static str, serde_json::Value) {
        let conclusion = match self.state {
            State::Settled(conclusion) => serde_json::json!(conclusion.wire()),
            State::Queued | State::Running => serde_json::Value::Null,
        };
        (self.state.status(), conclusion)
    }
}

type ActivityShape = fn(&[&str], &str) -> Option<(String, String)>;

/// The change request whose head an activity read asks about, and the commit, or
/// the refusal that the path is not one GitHub answers.
///
/// `base` is the path before its query, and `query` must be exactly what `onevcs`
/// asks — `per_page` always, and `head_sha` where the commit travels in the query.
/// The change is the newest this host opened in that repository whose head is that
/// commit; none is GitHub answering about a commit nothing runs on.
fn activity_of(
    dir: &Path,
    path: &str,
    shape: ActivityShape,
) -> Result<(Sha, Option<Opened>), ExitCode> {
    let (base, query) = path.split_once('?').unwrap_or((path, ""));
    let segments: Vec<&str> = base.split('/').collect();
    if segments.iter().any(|segment| segment.is_empty()) {
        return Err(fake::refuse(&format!(
            "gh api path '{path}' has an empty segment"
        )));
    }
    let Some((repo, sha)) = shape(&segments, query) else {
        return Err(fake::refuse(&format!("unknown gh api path '{path}'")));
    };
    let Some(sha) = Sha::parse(&sha).filter(|parsed| parsed.as_str() == sha) else {
        return Err(fake::refuse(&format!(
            "gh api path '{path}' names no commit"
        )));
    };
    let opened = opened_changes(dir)
        .into_iter()
        .filter(|change| change.repo == repo)
        .rfind(|change| head_of(dir, change).as_str() == sha.as_str());
    Ok((sha, opened))
}

/// The scripted `kind` records on the change's head: as scripted while its draft is
/// still being worked on, [`Activity::finished`] after, and none on a commit no change
/// request this host opened stands at.
fn activity(dir: &Path, opened: Option<&Opened>, kind: Kind) -> Vec<Activity> {
    let Some(opened) = opened else {
        return Vec::new();
    };
    let id = change_key(dir, opened);
    let running = reported_draft_running(dir, &id, state_of_opened(dir, opened));
    let records: Vec<Activity> = Activity::scripted(dir, kind)
        .into_iter()
        .map(|record| if running { record } else { record.finished() })
        .collect();
    // The empty suite never completes and holds nothing, so it reports nothing running.
    if running
        && records.iter().any(|record| {
            !matches!(record.state, State::Settled(_))
                && record.record != (Record::Suite { runs: 0 })
        })
    {
        report_running(dir, &id);
    }
    records
}

/// `gh api repos/O/R/actions/runs?head_sha=SHA&per_page=N`
///
/// The workflow runs on one commit, in GitHub's shape: `total_count` beside every
/// `workflow_runs` entry, each carrying its own `head_sha`, `status`, and a
/// `conclusion` that is `null` until it completes. `onevcs` asks it, from 0.48.1 on, before it
/// lifts a draft whose checks show nothing still running, and holds the draft while
/// a run on its head is not `completed`. Unscripted, it is the commit no workflow ran
/// on.
// llmlint: ignore[contracts_have_one_source_or_a_drift_gate] the query and the answer
// are `onevcs::GitHub::head_activity`'s, which declares neither as data. Its gate is
// `tests/e2e/draft_lifecycle.rs`: the real linked `onevcs` reads this answer, refuses
// one short of `total_count` or the list, and treats a refused read as no answer and
// lifts the draft early, so a query or shape that drifts fails the journeys that hold
// a draft on it rather than a double nobody checks.
fn workflow_runs(args: &[String], dir: &Path, path: &str) -> ExitCode {
    if args.len() != 2 {
        return fake::refuse(&format!("gh api {path} takes no flags here: {args:?}"));
    }
    let shape = |segments: &[&str], query: &str| match segments {
        ["repos", owner, name, "actions", "runs"] => {
            let sha = query
                .strip_prefix("head_sha=")?
                .strip_suffix(PER_PAGE)?
                .strip_suffix('&')?;
            Some((format!("{owner}/{name}"), sha.to_owned()))
        }
        _ => None,
    };
    let (sha, opened) = match activity_of(dir, path, shape) {
        Ok(found) => found,
        Err(refusal) => return refusal,
    };
    let runs: Vec<serde_json::Value> = activity(dir, opened.as_ref(), Kind::Run)
        .iter()
        .enumerate()
        .map(|(index, run)| {
            let (status, conclusion) = run.status();
            serde_json::json!({
                "id": 100 + index,
                "name": run.name,
                "head_sha": sha.as_str(),
                "event": "pull_request",
                "status": status,
                "conclusion": conclusion,
            })
        })
        .collect();
    println!(
        "{}",
        serde_json::json!({"total_count": runs.len(), "workflow_runs": runs})
    );
    ExitCode::SUCCESS
}

/// `gh api repos/O/R/commits/SHA/check-suites?per_page=N`
///
/// The check suites on one commit, in GitHub's shape: `total_count` beside every
/// `check_suites` entry, each with its `head_sha`, `status`, `conclusion`, the `app`
/// it belongs to, and `latest_check_runs_count` — which `onevcs` reads to set aside
/// the empty `queued` suite an installed app leaves on every commit. Unscripted, it is
/// the commit no app has a suite on.
// llmlint: ignore[contracts_have_one_source_or_a_drift_gate] the same gate as
// `workflow_runs` above, over the second read `head_activity` makes.
fn check_suites(args: &[String], dir: &Path, path: &str) -> ExitCode {
    if args.len() != 2 {
        return fake::refuse(&format!("gh api {path} takes no flags here: {args:?}"));
    }
    let shape = |segments: &[&str], query: &str| match segments {
        ["repos", owner, name, "commits", sha, "check-suites"] if query == PER_PAGE => {
            Some((format!("{owner}/{name}"), (*sha).to_owned()))
        }
        _ => None,
    };
    let (sha, opened) = match activity_of(dir, path, shape) {
        Ok(found) => found,
        Err(refusal) => return refusal,
    };
    let suites: Vec<serde_json::Value> = activity(dir, opened.as_ref(), Kind::Suite)
        .iter()
        .enumerate()
        .map(|(index, suite)| {
            let (status, conclusion) = suite.status();
            let runs = match suite.record {
                Record::Suite { runs } => runs,
                Record::Run => fake::fail("a workflow run was read from the suites script"),
            };
            serde_json::json!({
                "id": 200 + index,
                "head_sha": sha.as_str(),
                "status": status,
                "conclusion": conclusion,
                "latest_check_runs_count": runs,
                "app": {"name": suite.name},
            })
        })
        .collect();
    println!(
        "{}",
        serde_json::json!({"total_count": suites.len(), "check_suites": suites})
    );
    ExitCode::SUCCESS
}

/// The page size `onevcs` asks both activity reads for, which ends either query.
// llmlint: ignore[contracts_have_one_source_or_a_drift_gate] the same gate as
// `workflow_runs` above: `onevcs` keeps its page size private, and a query that no
// longer ends this way is refused here and fails the journeys holding a draft.
const PER_PAGE: &str = "per_page=100";

/// `gh pr checks ID --repo R [--required] --json …`
///
/// Two queries and no others, because `onevcs` makes two: which checks block the
/// merge, and where each check ran. A `--json` selector this host has not been
/// written an answer to is refused rather than answered with the wrong object.
fn checks(args: &[String], dir: &Path) -> ExitCode {
    let required_only = args.iter().any(|arg| arg == "--required");
    let (fields, bare): (&str, &[&str]) = if required_only {
        ("name", &["--required"])
    } else {
        ("name,link", &[])
    };
    if let Err(refusal) = shaped(
        args,
        "pr checks",
        3,
        &[("--repo", Shape::Named), ("--json", Shape::Exact(fields))],
        bare,
    ) {
        return refusal;
    }
    let opened = match addressed(args, dir) {
        Ok(opened) => opened,
        Err(refusal) => return refusal,
    };
    let reported = scripted_checks(
        dir,
        &change_key(dir, &opened),
        &opened.repo,
        state_of_opened(dir, &opened),
    );
    if required_only {
        let required: Vec<&Check> = reported
            .iter()
            .filter(|check| check.blocks == Blocks::Required)
            .collect();
        // A repository with no branch protection declares no required check, and
        // `gh` says so by *failing* — exit 1, nothing on stdout, and a line that
        // opens exactly this way. `onevcs` reads that whole shape as an answer,
        // so a host that reported an empty list instead would leave the one path
        // every unprotected repository takes untested here.
        if required.is_empty() {
            eprintln!("no required checks reported on the {} branch", opened.head);
            return ExitCode::from(1);
        }
        println!(
            "{}",
            serde_json::json!(required
                .iter()
                .map(|check| serde_json::json!({"name": check.name}))
                .collect::<Vec<_>>())
        );
        return ExitCode::SUCCESS;
    }
    let repo = &opened.repo;
    println!(
        "{}",
        serde_json::json!(reported
            .iter()
            .enumerate()
            .map(|(index, check)| serde_json::json!({
                "name": check.name,
                // The details URL, whose last segment is the job id `onevcs`
                // takes out of it to ask for a log. A link with no `/job/<id>`
                // is what the real `gh` reports for a check no workflow ran, and
                // answering one here for every check would make the id this host
                // is asked for unpredictable.
                "link": format!("https://github.com/{repo}/actions/runs/1/job/{}", index + 1),
            }))
            .collect::<Vec<_>>())
    );
    ExitCode::SUCCESS
}

/// `gh pr ready ID --repo R`
///
/// Takes a change request out of its draft state. **Idempotent**, because the
/// real one is: a change that is not a draft is left exactly as it is, and a
/// merged one is not reopened — which is what a second lift must not do.
fn ready(args: &[String], dir: &Path) -> ExitCode {
    if let Err(refusal) = shaped(args, "pr ready", 3, &[("--repo", Shape::Named)], &[]) {
        return refusal;
    }
    let opened = match addressed(args, dir) {
        Ok(opened) => opened,
        Err(refusal) => return refusal,
    };
    if state_of_opened(dir, &opened) == Change::Draft {
        record(dir, &change_key(dir, &opened), Change::Open);
    }
    ExitCode::SUCCESS
}

/// `gh.edit.hold-once`: the next `pr edit` — and only that one — marks
/// `gh.edit.holding` and waits for `gh.edit.go` before it writes, so a journey can
/// place another writer's edit while that one is under way. Taken before the
/// records lock, which the edits after it need.
fn held_once_before_editing(dir: &Path) {
    let once = dir.join("gh.edit.hold-once");
    if std::fs::remove_file(&once).is_err() {
        return;
    }
    if let Err(error) = std::fs::write(dir.join("gh.edit.holding"), "") {
        fake::fail(&format!("cannot mark the held edit: {error}"));
    }
    fake::wait_for(&dir.join("gh.edit.go"));
}

/// `gh pr edit ID --repo R --body-file PATH [--title T]`
///
/// Replaces the change request's description: the body from the file `onevcs`
/// wrote it to — a body is prose of unbounded size, so that library never puts
/// one on an argument vector — and the title where one is given. The record
/// `pr create` wrote is rewritten in place, so `pr view --json title,body` and a
/// journey reading `opened.jsonl` both see what the edit left rather than what
/// the change request opened with. A body file that cannot be read is a broken
/// fixture rather than a scenario, for [`read_if_present`]'s reason.
fn edit(args: &[String], dir: &Path) -> ExitCode {
    let titled = args.iter().any(|arg| arg == "--title");
    let flags: &[(&str, Shape)] = if titled {
        &[
            ("--repo", Shape::Named),
            ("--body-file", Shape::Named),
            ("--title", Shape::Named),
        ]
    } else {
        &[("--repo", Shape::Named), ("--body-file", Shape::Named)]
    };
    if let Err(refusal) = shaped(args, "pr edit", 3, flags, &[]) {
        return refusal;
    }
    let opened = match addressed(args, dir) {
        Ok(opened) => opened,
        Err(refusal) => return refusal,
    };
    // `gh.edit-refused` is a host that takes every other call and will not take
    // this one — a description a permission or a lock keeps from being written —
    // which is the one refusal a closeout meets after the body is drafted and
    // before the publication. Scripted apart from `gh.outage`, because an outage
    // refuses the publication too and this is about a host that lands the change
    // and keeps the description the worker left.
    if let Some(reason) = fake::node_script(dir, "gh", "edit-refused") {
        eprintln!("{}", reason.trim());
        return ExitCode::from(1);
    }
    let file = PathBuf::from(fake::flag(args, "--body-file").unwrap_or_default());
    let body = std::fs::read_to_string(&file).unwrap_or_else(|error| {
        fake::fail(&format!("{} could not be read: {error}", file.display()))
    });
    let edited = Opened {
        title: fake::flag(args, "--title").unwrap_or(opened.title),
        body,
        ..opened
    };
    let path = dir.join("gh").join("opened.jsonl");
    let rewritten: Vec<String> = opened_changes(dir)
        .into_iter()
        .map(|change| {
            if change.number == edited.number && change.repo == edited.repo {
                edited.clone()
            } else {
                change
            }
        })
        .map(|change| {
            serde_json::to_string(&change).unwrap_or_else(|error| {
                fake::fail(&format!("the record does not serialise: {error}"))
            })
        })
        .collect();
    write_file(&path, &format!("{}\n", rewritten.join("\n")));
    println!("{}", url_of(&edited));
    ExitCode::SUCCESS
}

/// `gh pr merge ID --repo R --squash [--auto] [--match-head-commit SHA]`
///
/// Whether the merge *lands* is the scripted part. Without `gh.merged` the host
/// has accepted the request and not landed it, which is what a queued merge is —
/// and `onevcs` reads that back from the next `pr view`, not from this command,
/// so scripting it here rather than in the exit code is what makes the two agree.
fn merge(args: &[String], dir: &Path) -> ExitCode {
    // `--auto` is the difference between `change-auto` and `change-direct`, so
    // the shape is checked with and without it rather than by ignoring it.
    let auto = args.iter().any(|arg| arg == "--auto");
    let bare: &[&str] = if auto {
        &["--squash", "--auto"]
    } else {
        &["--squash"]
    };
    let matching = args.iter().position(|arg| arg == "--match-head-commit");
    let mut flags = vec![("--repo", Shape::Named)];
    if matching.is_some() {
        flags.push(("--match-head-commit", Shape::Named));
    }
    if let Err(refusal) = shaped(args, "pr merge", 3, &flags, bare) {
        return refusal;
    }
    let opened = match addressed(args, dir) {
        Ok(opened) => opened,
        Err(refusal) => return refusal,
    };
    if let Some(at) = matching {
        let head = head_of(dir, &opened);
        if !args[at + 1].eq_ignore_ascii_case(head.as_str()) {
            eprintln!(
                "change request head moved: expected {}, found {}",
                args[at + 1],
                head.as_str()
            );
            return ExitCode::from(1);
        }
    }
    let id = change_key(dir, &opened);
    if dir.join("gh.merged").exists() {
        merge_now(dir, &id);
    } else if auto {
        arm(dir, &id);
    }
    ExitCode::SUCCESS
}

/// Shared by the merge `gh.merged` lands at once and the armed one
/// [`land_armed`] lands later, so both answer `mergedAt` the same way.
fn merge_now(dir: &Path, id: &str) {
    record(dir, id, Change::Merged);
    // When it merged, which is now: what `pr view --json mergedAt` answers.
    let at = merged_at(dir, id);
    if let Some(parent) = at.parent() {
        if let Err(error) = std::fs::create_dir_all(parent) {
            fake::fail(&format!("cannot create {}: {error}", parent.display()));
        }
    }
    if let Err(error) = std::fs::write(&at, fake::now()) {
        fake::fail(&format!("cannot write {}: {error}", at.display()));
    }
}

/// Where this host keeps the moment it merged a change request — beside the
/// states rather than among them, which are one file per change request opened.
fn merged_at(dir: &Path, id: &str) -> PathBuf {
    dir.join("gh-merged-at").join(fake::segment(id))
}

/// One review thread a journey left on a change request, as `gh.review-threads.<N>`
/// holds it, one JSON object a line: the line of `path` it was left on, and the two
/// commits the change request's diff was between when it was — its base's tip and
/// its head's.
#[derive(Debug, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Seeded {
    path: String,
    line: NonZeroU32,
    base: Sha,
    head: Sha,
    body: String,
}

/// When every comment this host reports was written. One moment, because nothing a
/// journey asks of a read here turns on when.
const WRITTEN_AT: &str = "2026-01-01T00:00:00Z";

/// `gh api graphql -f query=… -f owner=O -f name=N -F number=… …`
///
/// The one query `onevcs`'s review read makes: every review thread, conversation
/// comment and review of a change request, a page at a time. This host answers it
/// in one page, so a cursor it is handed is one it never issued and is refused, as
/// is any query that is not that read. The threads are the ones a journey seeded,
/// and where each one sits is computed the way GitHub decides it: a thread is
/// **outdated** once the diff hunk it was left in is no longer the hunk the change
/// request shows at that line, and an outdated thread is on no line.
fn review_read(args: &[String], dir: &Path) -> ExitCode {
    let mut fields = std::collections::BTreeMap::new();
    for pair in args[2..].chunks(2) {
        let [kind, field] = pair else {
            return fake::refuse(&format!("gh api graphql was given {pair:?} with no field"));
        };
        let Some((key, value)) = field.split_once('=') else {
            return fake::refuse(&format!(
                "gh api graphql was given {field:?}, not key=value"
            ));
        };
        let typed = matches!(
            key,
            "number" | "threads" | "conversation" | "reviews" | "inThread"
        );
        let expected = if typed { "-F" } else { "-f" };
        if kind != expected {
            return fake::refuse(&format!(
                "gh api graphql was given {key} with {kind}; onevcs passes it with {expected}"
            ));
        }
        if fields.insert(key.to_owned(), value.to_owned()).is_some() {
            return fake::refuse(&format!("gh api graphql was given {key} twice"));
        }
    }
    let field = |key: &str| fields.get(key).map(String::as_str);
    if let (1, Some(Some(asked))) = (fields.len(), field("query").map(question_together)) {
        return answer_together(&asked, dir);
    }
    // `onevcs::release_holdup`'s listing of the open change requests by head branch,
    // replayed from `gh.holdup-listing` — a GitHub response as it was recorded.
    if fields.len() == 3
        && field("query").is_some_and(|query| query.contains("pullRequests(states: OPEN"))
    {
        return replayed(dir, "holdup-listing", "listing");
    }
    // And its read of the matches' rollups, replayed from `gh.holdup-standings` where
    // every number it asks about is one `gh.holdup-numbers` lists.
    if fields.len() == 3
        && field("query").is_some_and(|query| {
            query.contains("c0: pullRequest(number:") && holdup_numbers_only(dir, query)
        })
    {
        return replayed(dir, "holdup-standings", "standings");
    }
    if fields.len() == 3
        && field("owner").is_some()
        && field("name").is_some()
        && field("query").is_some_and(|query| query.contains("c0: pullRequest(number:"))
    {
        return standings_read(
            field("query").unwrap(),
            field("owner").unwrap(),
            field("name").unwrap(),
            dir,
        );
    }
    if fields.len() == 3
        && field("query").is_some_and(|query| {
            query.starts_with("query($owner: String!, $name: String!)")
                && query.contains("repository(owner: $owner, name: $name) { autoMergeAllowed }")
        })
    {
        return auto_merge(
            field("owner").unwrap_or_default(),
            field("name").unwrap_or_default(),
            dir,
        );
    }
    if fields.len() == 3
        && field("query").is_some_and(|query| {
            query.starts_with("query($owner: String!, $name: String!)")
                && query.contains("repository(owner: $owner, name: $name) { visibility }")
        })
    {
        return graphql_visibility(
            field("owner").unwrap_or_default(),
            field("name").unwrap_or_default(),
            dir,
        );
    }
    let required = [
        "query",
        "owner",
        "name",
        "number",
        "threads",
        "conversation",
        "reviews",
        "inThread",
        "thread",
    ];
    if let Some(missing) = required.iter().find(|key| field(key).is_none()) {
        return fake::refuse(&format!("gh api graphql requires {missing}"));
    }
    if let Some(unknown) = fields.keys().find(|key| !required.contains(&key.as_str())) {
        return fake::refuse(&format!(
            "gh api graphql was given {unknown}, a cursor or field this host never issued"
        ));
    }
    // The document is `onevcs`'s own and private to it, so it is not restated here:
    // what is held is that it is one operation, balanced, declaring every variable
    // this host reads with the type it reads it as, and selecting the pull request
    // by that number and the thread fields answered below.
    let query = field("query").unwrap_or_default();
    let declared = [
        "$owner: String!",
        "$name: String!",
        "$number: Int!",
        "$threads: Boolean!",
        "$conversation: Boolean!",
        "$reviews: Boolean!",
        "$inThread: Boolean!",
        "$thread: ID!",
    ];
    let balanced = |open: char, close: char| {
        query.chars().try_fold(0_usize, |depth, c| match c {
            c if c == open => Some(depth + 1),
            c if c == close => depth.checked_sub(1),
            _ => Some(depth),
        }) == Some(0)
    };
    if !(query.starts_with("query(")
        && balanced('{', '}')
        && balanced('(', ')')
        && declared.iter().all(|variable| query.contains(variable))
        && query.contains("pullRequest(number: $number)")
        && query.contains("reviewThreads(")
        && query.contains("isOutdated path line"))
    {
        return fake::refuse("gh api graphql answers onevcs's review read and nothing else");
    }
    if field("inThread") != Some("false") {
        return fake::refuse(
            "gh api graphql was asked for a thread's next page this host never issued",
        );
    }
    let wanted = |key: &str| match field(key) {
        Some("true") => Ok(true),
        Some("false") => Ok(false),
        other => Err(fake::refuse(&format!(
            "gh api graphql was given {key}={other:?}, not a boolean"
        ))),
    };
    let (threads, conversation, reviews) =
        match (wanted("threads"), wanted("conversation"), wanted("reviews")) {
            (Ok(threads), Ok(conversation), Ok(reviews)) => (threads, conversation, reviews),
            (Err(refusal), _, _) | (_, Err(refusal), _) | (_, _, Err(refusal)) => return refusal,
        };
    let repo = format!(
        "{}/{}",
        field("owner").unwrap_or_default(),
        field("name").unwrap_or_default()
    );
    // A number that is not a pull request's is refused, as GitHub refuses a
    // variable that is not its `Int!` — a signed 32-bit integer — rather than read
    // as one it does not hold.
    let given = field("number").unwrap_or_default();
    let Some(number) = given
        .parse::<i32>()
        .ok()
        .and_then(|number| u64::try_from(number).ok())
        .and_then(NonZeroU64::new)
    else {
        return fake::refuse(&format!(
            "gh api graphql was given number={given:?}, not a pull request's number"
        ));
    };
    let review_host = dir.join("review-host.json");
    if review_host.is_file() {
        use onevcs::RemoteHost;
        let read = onevcs_testing::FileHost::create(&review_host)
            .and_then(|host| host.review_comments(&onevcs::ChangeId(number.to_string()), None));
        match read {
            Ok(read) => {
                println!("{}", review_wire(&read));
                return ExitCode::SUCCESS;
            }
            Err(error) => return fake::refuse(&error.to_string()),
        }
    }
    let Some(opened) = opened_changes(dir)
        .into_iter()
        .find(|opened| opened.number == number && opened.repo == repo)
    else {
        // What GitHub answers for a pull request it does not hold: data, and none.
        println!(
            "{}",
            serde_json::json!({"data": {"rateLimit": {"cost": 1}, "repository": {"pullRequest": null}}})
        );
        return ExitCode::SUCCESS;
    };
    let url = url_of(&opened);
    let page = |nodes: Vec<serde_json::Value>| serde_json::json!({"pageInfo": {"hasNextPage": false, "endCursor": null}, "nodes": nodes});
    let mut pull = serde_json::json!({ "url": url });
    if threads {
        pull["reviewThreads"] = page(seeded_threads(dir, &opened, &url));
    }
    if conversation {
        pull["comments"] = page(Vec::new());
    }
    if reviews {
        pull["reviews"] = page(Vec::new());
    }
    println!(
        "{}",
        serde_json::json!({"data": {"rateLimit": {"cost": 1}, "repository": {"pullRequest": pull}}})
    );
    ExitCode::SUCCESS
}

/// Every thread a journey seeded on `opened`, as GitHub reports one now.
fn seeded_threads(dir: &Path, opened: &Opened, url: &str) -> Vec<serde_json::Value> {
    let Some(script) = fake::node_script(dir, "gh", &format!("review-threads.{}", opened.number))
    else {
        return Vec::new();
    };
    let (Some(origin), Some(base), Some(head)) = (
        origin_of(dir, &opened.repo),
        Branch::parse(&opened.base),
        Branch::parse(&opened.head),
    ) else {
        fake::fail(&format!(
            "change request {} has threads seeded on it and no origin this host can read",
            opened.number
        ));
    };
    script
        .lines()
        .filter(|line| !line.trim().is_empty())
        .enumerate()
        .map(|(index, line)| {
            let seeded: Seeded = serde_json::from_str(line).unwrap_or_else(|error| {
                fake::fail(&format!(
                    "gh.review-threads.{} holds {line:?}: {error}",
                    opened.number
                ))
            });
            let left_in = hunk_at(
                &origin,
                seeded.base.as_str(),
                seeded.head.as_str(),
                &seeded.path,
                seeded.line,
            )
            .unwrap_or_else(|| {
                fake::fail(&format!(
                    "a thread was seeded on {}:{}, which the change request's diff did not show",
                    seeded.path, seeded.line
                ))
            });
            let shown = hunk_at(
                &origin,
                &base.as_ref_name(),
                &head.as_ref_name(),
                &seeded.path,
                seeded.line,
            );
            let outdated = shown.as_deref() != Some(left_in.as_str());
            serde_json::json!({
                "id": format!("PRRT_{}_{index}", opened.number),
                "isResolved": false,
                "isOutdated": outdated,
                "path": seeded.path,
                "line": if outdated { None } else { Some(seeded.line) },
                "comments": {
                    "pageInfo": {"hasNextPage": false, "endCursor": null},
                    "nodes": [{
                        "id": format!("PRRC_{}_{index}", opened.number),
                        "databaseId": index + 1,
                        "author": {"login": WHO},
                        "body": seeded.body,
                        "url": format!("{url}#discussion_r{}", index + 1),
                        "createdAt": WRITTEN_AT,
                        "updatedAt": WRITTEN_AT,
                        "lastEditedAt": null,
                        "replyTo": null,
                    }],
                },
            })
        })
        .collect()
}

/// The hunk of the diff from `base` to `head` — from their merge base, as a change
/// request's diff is — that shows `line` of `path` on its new side, or nothing when
/// no hunk does.
fn hunk_at(origin: &Path, base: &str, head: &str, path: &str, line: NonZeroU32) -> Option<String> {
    let answer = std::process::Command::new("git")
        .arg("--git-dir")
        .arg(origin)
        .args(["diff", "--no-color", "--no-ext-diff"])
        .arg(format!("{base}...{head}"))
        .args(["--", path])
        .output()
        .unwrap_or_else(|error| fake::fail(&format!("git diff could not run: {error}")));
    if !answer.status.success() {
        fake::fail(&format!(
            "git diff {base}...{head} failed: {}",
            String::from_utf8_lossy(&answer.stderr)
        ));
    }
    let diff = String::from_utf8_lossy(&answer.stdout).into_owned();
    let mut hunks: Vec<String> = Vec::new();
    for text in diff.lines() {
        if text.starts_with("@@ ") {
            hunks.push(String::new());
        }
        if let Some(hunk) = hunks.last_mut() {
            hunk.push_str(text);
            hunk.push('\n');
        }
    }
    let line = line.get();
    hunks.into_iter().find(|hunk| {
        // `@@ -a,b +c,d @@`: the new side starts at `c` and spans `d` lines, one
        // where `d` is left out.
        let new_side = hunk
            .split_whitespace()
            .nth(2)
            .and_then(|range| range.strip_prefix('+'));
        let (start, span) = match new_side.map(|range| range.split_once(',')) {
            Some(Some((start, span))) => (start.parse::<u32>().ok(), span.parse::<u32>().ok()),
            Some(None) => (new_side.and_then(|start| start.parse().ok()), Some(1)),
            None => (None, None),
        };
        matches!((start, span), (Some(start), Some(span)) if start <= line && line < start + span)
    })
}

// llmlint: ignore-block[contracts_have_one_source_or_a_drift_gate] spike-review-loop’s recorded real GitHub payloads are this adapter’s source. This dispatch is explicitly remote-double-only; node op-review owns the real GitHub/board onepipeline-smoke journey that reconciles the composed review wire. The adapter retains sibling-owned state and costs and the linked real onevcs reader parses it.
/// GraphQL adapter over the sibling's remote double. Payload fields follow the
/// spike-review-loop measurement; state and charges remain the double's own.
fn review_wire(read: &onevcs::ReviewRead) -> serde_json::Value {
    use onevcs::CommentKind;
    use serde_json::{json, Value};
    use std::collections::BTreeMap;
    let page = |nodes: Vec<Value>| json!({"pageInfo": {"hasNextPage": false, "endCursor": null}, "nodes": nodes});
    let mut threads: BTreeMap<String, Value> = BTreeMap::new();
    let mut conversation = Vec::new();
    let mut reviews = Vec::new();
    for comment in &read.comments {
        let mut raw = json!({"id": comment.id, "author": {"login": comment.author}, "body": comment.body, "url": comment.url, "createdAt": comment.created_at, "updatedAt": comment.updated_at, "lastEditedAt": null, "replyTo": comment.in_reply_to.as_ref().map(|parent| json!({"id": parent}))});
        match &comment.kind {
            CommentKind::ReviewThread {
                thread,
                path,
                line,
                outdated,
                resolved,
            } => {
                let held = threads.entry(thread.clone()).or_insert_with(|| json!({"id": thread, "path": path, "line": line, "isOutdated": outdated, "isResolved": resolved, "comments": page(Vec::new())}));
                held["comments"]["nodes"]
                    .as_array_mut()
                    .expect("adapter builds an array")
                    .push(raw);
            }
            CommentKind::Review { state } => {
                raw["state"] = json!(state.to_uppercase());
                reviews.push(raw);
            }
            CommentKind::Conversation => conversation.push(raw),
            _ => panic!("the linked double emitted an unknown comment kind"),
        }
    }
    json!({"data": {"rateLimit": {"cost": read.cost.graphql_points}, "repository": {"pullRequest": {"url": read.change_url, "reviewThreads": page(threads.into_values().collect()), "comments": page(conversation), "reviews": page(reviews)}}}})
}
// llmlint: ignore-end[contracts_have_one_source_or_a_drift_gate]

/// Serve aliased standings through the sibling's remote double, retaining its ledger.
fn standings_read(query: &str, owner: &str, name: &str, dir: &Path) -> ExitCode {
    use onevcs::{ChangeId, RemoteHost};
    let mut delimiters = Vec::new();
    for character in query.chars() {
        match character {
            '{' | '(' => delimiters.push(character),
            '}' | ')' => {
                let expected = if character == '}' { '{' } else { '(' };
                if delimiters.pop() != Some(expected) {
                    return fake::refuse("standings query has unbalanced delimiters");
                }
            }
            _ => {}
        }
    }
    if !delimiters.is_empty() {
        return fake::refuse("standings query has unbalanced delimiters");
    }
    if !query.starts_with("query($owner: String!, $name: String!)")
        || !query.contains("rateLimit { cost } repository(owner: $owner, name: $name) {")
        || !query.contains("url number state isDraft body baseRefName headRefName headRefOid")
        || !query.contains("statusCheckRollup")
    {
        return fake::refuse("standings query is not the repository standings operation");
    }
    let mut changes = Vec::new();
    for (at, fragment) in query.split("pullRequest(number: ").skip(1).enumerate() {
        let Some(number) = fragment
            .split(')')
            .next()
            .and_then(|number| number.parse::<NonZeroU64>().ok())
        else {
            return fake::refuse("standings query names an invalid change request");
        };
        if !query.contains(&format!(" c{at}: pullRequest(number: {number})")) {
            return fake::refuse("standings query has an unknown alias");
        }
        changes.push(ChangeId(number.to_string()));
    }
    if changes.is_empty() {
        return fake::refuse("standings query names no complete change requests");
    }
    // `gh.follow.<NUMBER>`: the checks a read *after* the publication's watch reports
    // on that change request — a follow read, which is this same query — answered by
    // `onevcs-testing`'s host, so it is charged and counted as GitHub charges it.
    if !query.contains("reviewThreads(")
        && changes
            .iter()
            .all(|change| follow_script(dir, &format!("{owner}/{name}"), &change.0).is_some())
    {
        return holding_the_records(dir, || follow_read(owner, name, &changes, dir));
    }
    let repository_host = dir.join(format!(
        "review-host.{}.{}.json",
        fake::segment(owner),
        fake::segment(name)
    ));
    let path = if repository_host.is_file() {
        repository_host
    } else if dir.join("review-host.json").is_file() {
        dir.join("review-host.json")
    } else {
        return own_standings(query, owner, name, &changes, dir);
    };
    let host = match onevcs_testing::FileHost::create(path) {
        Ok(host) => host,
        Err(error) => return fake::refuse(&error.to_string()),
    };
    // `gh.standings-own`: where each change stands is this host's own record of it — the
    // change requests `pr create` opened, the commits a person's merge wrote onto the origin
    // — while the remote double answers the feedback read with it and charges the read on
    // its ledger, as one aliased query of the real host is one call with one charge.
    if dir.join("gh.standings-own").exists() {
        let charged = if query.contains("reviewThreads(") {
            host.review_standings(
                "main",
                &changes
                    .iter()
                    .cloned()
                    .map(|change| (change, None))
                    .collect::<Vec<_>>(),
            )
            .map(|answer| (answer.reads, answer.cost))
        } else {
            host.change_standings("main", &changes)
                .map(|answer| (Vec::new(), answer.cost))
        };
        let (reads, cost) = match charged {
            Ok(charged) => charged,
            Err(error) => return fake::refuse(&error.to_string()),
        };
        return match own_standing_list(owner, name, &changes, dir) {
            Ok(standings) => {
                println!("{}", standings_wire(&standings, &reads, cost, dir));
                ExitCode::SUCCESS
            }
            Err(refused) => refused,
        };
    }
    // The root is used only to classify landings in the double. GitHub's wire
    // carries the merged base and the real reader classifies against its request.
    let answer = if query.contains("reviewThreads(") {
        host.review_standings(
            "main",
            &changes
                .iter()
                .cloned()
                .map(|change| (change, None))
                .collect::<Vec<_>>(),
        )
        .map(|answer| (answer.standings, answer.reads, answer.cost))
    } else {
        host.change_standings("main", &changes)
            .map(|answer| (answer.standings, Vec::new(), answer.cost))
    };
    match answer {
        Ok((standings, reads, cost)) => {
            println!("{}", standings_wire(&standings, &reads, cost, dir));
            ExitCode::SUCCESS
        }
        Err(error) => fake::refuse(&error.to_string()),
    }
}

/// Whether every change request a standings query names is one `gh.holdup-numbers`
/// lists: the release change requests a holdup read asks about.
fn holdup_numbers_only(dir: &Path, query: &str) -> bool {
    let Some(listed) = fake::node_script(dir, "gh", "holdup-numbers") else {
        return false;
    };
    let listed: Vec<&str> = listed.split_whitespace().collect();
    let asked: Vec<&str> = query
        .split("pullRequest(number: ")
        .skip(1)
        .filter_map(|fragment| fragment.split(')').next())
        .collect();
    !asked.is_empty() && asked.iter().all(|number| listed.contains(number))
}

/// Print the recorded response `gh.<script>`, and write the call with when it was made
/// (on [`fake::monotonic_ms`]'s clock, so successive calls are as far apart as made)
/// and the `rateLimit.cost` it reports to `gh/holdup-reads.jsonl`.
fn replayed(dir: &Path, script: &str, query: &str) -> ExitCode {
    // `gh.holdup-outage`: every holdup query refused while it exists, each refusal
    // written to `gh/holdup-refused.jsonl` with when it was made.
    if dir.join("gh.holdup-outage").exists() {
        let at = fake::monotonic_ms();
        let line = serde_json::json!({"at_ms": at, "query": query}).to_string();
        if let Err(error) = append_line(&dir.join("gh").join("holdup-refused.jsonl"), &line) {
            fake::fail(&format!("cannot record a refused holdup read: {error}"));
        }
        return fake::refuse("the host could not answer the holdup read");
    }
    let Some(text) = fake::node_script(dir, "gh", script) else {
        return fake::refuse(&format!("no recorded response gh.{script} to replay"));
    };
    let response: serde_json::Value = match serde_json::from_str(&text) {
        Ok(response) => response,
        Err(error) => return fake::refuse(&format!("gh.{script} is not JSON: {error}")),
    };
    // A replayed answer is charged at the cost it states; one stating none, or not a
    // count, is refused rather than recorded as a read that cost nothing.
    let Some(cost) = response
        .pointer("/data/rateLimit/cost")
        .and_then(serde_json::Value::as_u64)
    else {
        return fake::refuse(&format!(
            "gh.{script} states no rateLimit.cost as a non-negative integer"
        ));
    };
    let at = fake::monotonic_ms();
    let line = serde_json::json!({
        "at_ms": at, "query": query,
        "graphql_points": cost,
        "rest_requests": 0,
    });
    if let Err(error) = append_line(
        &dir.join("gh").join("holdup-reads.jsonl"),
        &line.to_string(),
    ) {
        fake::fail(&format!("cannot record a holdup read: {error}"));
    }
    println!("{response}");
    ExitCode::SUCCESS
}

/// How a follow script moves from one reading to the next.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FollowMode {
    /// One block per read, the last answering every read after it.
    Readings,
    /// The block whose `after_ms` the time since the first read has passed.
    Clock,
}

/// Which run of its checks a reading reports.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Run {
    /// The run the publication's watch saw.
    Original,
    /// A later run on the same head, as a job re-run on the host is.
    Rerun,
}

/// The follow script of change request `number`: `gh.follow.<NUMBER>` for one read
/// after another, or `gh.follow-clock.<NUMBER>` for checks that move on the host's
/// monotonic clock ([`fake::monotonic_ms`]), the one the engine times its intervals on.
fn follow_script(dir: &Path, repo: &str, number: &str) -> Option<(String, FollowMode)> {
    if let Some(text) = fake::node_script(dir, "gh", &format!("follow.{number}")) {
        return Some((text, FollowMode::Readings));
    }
    fake::node_script(dir, "gh", &format!("follow-clock.{number}"))
        .or_else(|| fake::node_script(dir, "gh", &repo_script("follow-clock", repo)))
        .map(|text| (text, FollowMode::Clock))
}

/// The name of a script about every change request of `repo`: `<what>.repo.<OWNER>.<NAME>`.
fn repo_script(what: &str, repo: &str) -> String {
    let (owner, name) = repo.split_once('/').unwrap_or((repo, ""));
    format!(
        "{what}.repo.{}.{}",
        fake::segment(owner),
        fake::segment(name)
    )
}

/// One follow script's readings: blocks of `NAME STATUS CONCLUSION REQUIRED` lines
/// split by `---`, each block of a clock script opening with `after_ms <N>` — the
/// milliseconds after the change request's first follow read it starts answering. A
/// block holding a `rerun` line reports its checks as a later run on the same head, as
/// a job re-run on the host is.
fn follow_readings(text: &str, mode: FollowMode) -> Vec<(u64, Run, Vec<Check>)> {
    text.split("\n---")
        .map(|block| {
            let mut after = 0;
            let mut run = Run::Original;
            let mut checks = Vec::new();
            for line in block.lines().map(str::trim).filter(|line| !line.is_empty()) {
                if line == "---" {
                    continue;
                }
                if line == "rerun" {
                    run = Run::Rerun;
                    continue;
                }
                if mode == FollowMode::Clock {
                    if let Some(ms) = line.strip_prefix("after_ms ") {
                        after = ms
                            .trim()
                            .parse()
                            .unwrap_or_else(|_| fake::fail(&format!("{line:?} is no delay")));
                        continue;
                    }
                }
                checks.push(Check::parse(line).unwrap_or_else(|why| fake::fail(&why)));
            }
            (after, run, checks)
        })
        .collect()
}

/// A scripted check as `onevcs` names one, on `head`, with the address
/// `gh pr checks` gives it.
fn sibling_check(check: &Check, repo: &str, index: usize, head: &str, run: Run) -> onevcs::Check {
    let entry = check.rollup_entry(run == Run::Rerun);
    onevcs::Check {
        name: check.name.clone(),
        status: check.state.status().to_owned(),
        conclusion: entry["conclusion"].as_str().map(str::to_owned),
        required: check.blocks == Blocks::Required,
        head: Some(onevcs::Sha(head.to_owned())),
        url: format!("https://github.com/{repo}/actions/runs/1/job/{}", index + 1)
            .parse()
            .ok(),
        started_at: entry["startedAt"].as_str().map(str::to_owned),
        completed_at: entry["completedAt"].as_str().map(str::to_owned),
    }
}

/// A follow read: every check on each change request's head as its follow script
/// says at this read, answered — and charged on its ledger — by `onevcs-testing`'s
/// host, which holds a copy of each followed change request in `follow-host.json`.
/// Every call is written to `gh/follow-reads.jsonl` with when it was made — on
/// [`fake::monotonic_ms`]'s clock, the engine's own — and what it was charged, which
/// is what a journey reads a cadence off.
fn follow_read(owner: &str, name: &str, changes: &[onevcs::ChangeId], dir: &Path) -> ExitCode {
    use onevcs::RemoteHost;
    let repo = format!("{owner}/{name}");
    // `gh.follow-outage` holding `N`: the first N follow reads are refused, as a host
    // answering an error is, and each refusal is written to `gh/follow-refused.jsonl`.
    if let Some(outage) = fake::node_script(dir, "gh", "follow-outage").map(|count| {
        count
            .trim()
            .parse::<u64>()
            .unwrap_or_else(|_| fake::fail(&format!("gh.follow-outage {count:?} is no count")))
    }) {
        let refused = dir.join("gh").join("follow-refused.jsonl");
        let so_far = read_if_present(&refused).map_or(0, |text| text.lines().count() as u64);
        if so_far < outage {
            if let Err(error) =
                append_line(&refused, &serde_json::json!({"repo": repo}).to_string())
            {
                fake::fail(&format!("cannot record a refused follow read: {error}"));
            }
            return fake::refuse("the host could not answer the follow read");
        }
    }
    let standings = match own_standing_list(owner, name, changes, dir) {
        Ok(standings) => standings,
        Err(refused) => return refused,
    };
    let path = dir.join("follow-host.json");
    let mut state = if path.is_file() {
        match onevcs_testing::FileHost::create(&path).and_then(|host| host.state()) {
            Ok(state) => state,
            Err(error) => return fake::refuse(&error.to_string()),
        }
    } else {
        onevcs_testing::HostState::default()
    };
    let now = fake::monotonic_ms();
    for (change, standing) in changes.iter().zip(&standings) {
        // Re-read rather than carried from the routing check, so a script removed in
        // between is a refusal rather than a panic.
        let Some((text, mode)) = follow_script(dir, &repo, &change.0) else {
            return fake::refuse(&format!("change request {} has no follow script", change.0));
        };
        let readings = follow_readings(&text, mode);
        let head = standing.head.0.clone();
        let checks = |run: Run, reading: &[Check]| -> Vec<onevcs::Check> {
            reading
                .iter()
                .enumerate()
                .map(|(index, check)| sibling_check(check, &repo, index, &head, run))
                .collect()
        };
        // The double's copy follows the change request to the head it carries now —
        // or, under `gh.follow-superseded.<NUMBER>`, to a later push than the one asked
        // about, so the read answers it superseded.
        let carried =
            if fake::node_script(dir, "gh", &format!("follow-superseded.{}", change.0)).is_some() {
                "0".repeat(40)
            } else {
                head.clone()
            };
        state.changes.retain(|held| held.id != *change);
        state.changes.push(
            serde_json::from_value(serde_json::json!({
                "id": change.0, "url": standing.url.as_str(),
                "head_sha": carried, "base": standing.base,
            }))
            .unwrap_or_else(|error| fake::fail(&format!("a followed change: {error}"))),
        );
        let first = dir.join("gh").join(format!(
            "{}.{}.follow-first",
            repo_script("clock", &repo),
            fake::segment(&change.0)
        ));
        let since = first_seen(&first, now);
        let scripted: Vec<Vec<onevcs::Check>> = if mode == FollowMode::Clock {
            let elapsed = now.saturating_sub(since);
            let current = readings
                .iter()
                .rev()
                .find(|(after, _, _)| *after <= elapsed)
                .or_else(|| readings.first())
                .map(|(_, run, reading)| checks(*run, reading))
                .unwrap_or_default();
            vec![current]
        } else {
            readings
                .iter()
                .map(|(_, run, reading)| checks(*run, reading))
                .collect()
        };
        state.check_readings.insert(change.clone(), scripted);
    }
    let host = match onevcs_testing::FileHost::seeded(&path, state) {
        Ok(host) => host,
        Err(error) => return fake::refuse(&error.to_string()),
    };
    let asked: Vec<(onevcs::ChangeId, onevcs::Sha)> = changes
        .iter()
        .cloned()
        .zip(standings.iter().map(|standing| standing.head.clone()))
        .collect();
    let followed = match host.follow_checks(&asked) {
        Ok(followed) => followed,
        Err(error) => return fake::refuse(&error.to_string()),
    };
    let log = dir.join("gh").join("follow-reads.jsonl");
    let line = serde_json::json!({
        "at_ms": now, "repo": repo,
        "changes": changes.iter().map(|change| change.0.clone()).collect::<Vec<_>>(),
        "graphql_points": followed.cost.graphql_points, "rest_requests": followed.cost.rest_requests,
    });
    if let Err(error) = append_line(&log, &line.to_string()) {
        fake::fail(&format!("cannot record a follow read: {error}"));
    }
    use serde_json::{json, Value};
    let page = |nodes: Vec<Value>| json!({"pageInfo": {"hasNextPage": false}, "nodes": nodes});
    let mut repository =
        json!({"defaultBranchRef": {"name": "main"}, "rulesets": page(Vec::new())});
    let mut protections = Vec::new();
    for (at, (standing, one)) in standings.iter().zip(&followed.changes).enumerate() {
        let required: Vec<&str> = one
            .checks
            .iter()
            .filter(|check| check.required)
            .map(|check| check.name.as_str())
            .collect();
        protections.push(json!({"databaseId": at + 1, "pattern": standing.base,
            "requiredStatusCheckContexts": required}));
        let contexts: Vec<Value> = one
            .checks
            .iter()
            .map(|check| {
                json!({"__typename": "CheckRun", "name": check.name,
                    "status": check.status.to_ascii_uppercase(),
                    "conclusion": check.conclusion.as_ref().map(|c| c.to_ascii_uppercase()),
                    "startedAt": check.started_at, "completedAt": check.completed_at,
                    "detailsUrl": check.url.as_ref().map(onevcs::Url::as_str),
                    "isRequired": check.required})
            })
            .collect();
        repository[format!("c{at}")] = json!({
            "url": standing.url, "state": "OPEN", "isDraft": standing.draft,
            "body": standing.body, "baseRefName": standing.base,
            "headRefName": standing.head_branch,
            // A superseded head is one the change request no longer carries.
            "headRefOid": if one.superseded { "0".repeat(40) } else { standing.head.0.clone() },
            "mergedAt": Value::Null, "mergeCommit": Value::Null,
            "baseRef": {"name": standing.base},
            // The rollup of the change request's own last commit, as onevcs reads it.
            "commits": {"nodes": [{"commit": {"statusCheckRollup": {"contexts": page(contexts)}}}]},
            "closingIssuesReferences": {"nodes": closing_issues(dir)},
        });
    }
    repository["branchProtectionRules"] = page(protections);
    println!(
        "{}",
        json!({"data": {"rateLimit": {"cost": followed.cost.graphql_points}, "repository": repository}})
    );
    ExitCode::SUCCESS
}

fn append_line(path: &Path, line: &str) -> std::io::Result<()> {
    use std::io::Write;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?;
    // One write of the whole line, so two calls at once never land inside each other's.
    file.write_all(format!("{line}\n").as_bytes())
}

/// Translate sibling-owned standings and verdicts into GitHub's response fields.
fn standings_wire(
    standings: &[onevcs::ChangeStanding],
    reads: &[onevcs::ReviewRead],
    cost: onevcs::ReadCost,
    dir: &Path,
) -> serde_json::Value {
    use onevcs::{ChangeState, ChecksVerdict};
    use serde_json::{json, Value};
    let page = |nodes: Vec<Value>| json!({"pageInfo": {"hasNextPage": false}, "nodes": nodes});
    let mut repository =
        json!({"defaultBranchRef": {"name": "main"}, "rulesets": page(Vec::new())});
    let mut protections = Vec::new();
    let mut required =
        std::collections::BTreeMap::<String, std::collections::BTreeSet<String>>::new();
    for standing in standings {
        let names = match &standing.checks {
            ChecksVerdict::Pending { waiting } => waiting.clone(),
            ChecksVerdict::Failed { failed } => failed.clone(),
            ChecksVerdict::PassedWithSkipped { skipped } => skipped.clone(),
            ChecksVerdict::Passed => vec!["verified".to_owned()],
            ChecksVerdict::NoneRequired => Vec::new(),
            _ => panic!("the linked double emitted an unknown check verdict"),
        };
        required
            .entry(standing.base.clone())
            .or_default()
            .extend(names);
    }
    for (at, standing) in standings.iter().enumerate() {
        let (state, commit, merged_at, deleted) = match &standing.state {
            ChangeState::Open => ("OPEN", None, None, false),
            ChangeState::Closed { base_deleted } => ("CLOSED", None, None, *base_deleted),
            ChangeState::Merged {
                commit, merged_at, ..
            } => ("MERGED", Some(commit), merged_at.as_ref(), false),
            _ => panic!("the linked double emitted an unknown change state"),
        };
        let (names, conclusion, status) = match &standing.checks {
            ChecksVerdict::Pending { waiting } => (waiting.clone(), Value::Null, "IN_PROGRESS"),
            ChecksVerdict::Failed { failed } => (failed.clone(), json!("FAILURE"), "COMPLETED"),
            ChecksVerdict::PassedWithSkipped { skipped } => {
                (skipped.clone(), json!("SKIPPED"), "COMPLETED")
            }
            ChecksVerdict::Passed => (vec!["verified".to_owned()], json!("SUCCESS"), "COMPLETED"),
            ChecksVerdict::NoneRequired => (Vec::new(), Value::Null, "COMPLETED"),
            _ => panic!("the linked double emitted an unknown check verdict"),
        };
        let declared = &required[&standing.base];
        protections.push(json!({"databaseId": at + 1, "pattern": standing.base, "requiredStatusCheckContexts": declared}));
        let contexts = declared.iter().map(|name| {
            let (status, conclusion) = if names.contains(name) {
                (status, conclusion.clone())
            } else {
                ("COMPLETED", json!("SUCCESS"))
            };
            json!({"__typename": "CheckRun", "name": name, "status": status, "conclusion": conclusion, "isRequired": true})
        }).collect::<Vec<_>>();
        let mut pull = json!({
            "url": standing.url, "state": state, "isDraft": standing.draft,
            "body": standing.body, "baseRefName": standing.base,
            "headRefName": standing.head_branch, "headRefOid": standing.head,
            "mergedAt": merged_at, "mergeCommit": commit.map(|commit| json!({"oid": commit})),
            "baseRef": if deleted { Value::Null } else { json!({"name": standing.base}) },
            "commits": {"nodes": [{"commit": {"statusCheckRollup": {"contexts": {"nodes": contexts}}}}]},
            "closingIssuesReferences": {"nodes": closing_issues(dir)},
        });
        if let Some(read) = reads.get(at) {
            let wire = review_wire(read);
            for field in ["reviewThreads", "comments", "reviews"] {
                pull[field] = wire["data"]["repository"]["pullRequest"][field].clone();
            }
        }
        repository[format!("c{at}")] = pull;
    }
    repository["branchProtectionRules"] = page(protections);
    json!({"data": {"rateLimit": {"cost": cost.graphql_points}, "repository": repository}})
}

/// Whether `path` is one of the two routes `onevcs` posts a review reply to: a review
/// thread's `pulls/<n>/comments/<id>/replies`, or the conversation's
/// `issues/<n>/comments`.
fn reply_route(path: &str) -> bool {
    let parts: Vec<&str> = path.split('/').collect();
    matches!(
        parts.as_slice(),
        ["repos", _, _, "pulls", _, "comments", _, "replies"]
            | ["repos", _, _, "issues", _, "comments"]
    )
}

/// Which of GitHub's three comment objects a node id names, by its prefix.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NodeKind {
    /// `PRRC_`: a comment in a review thread.
    Thread,
    /// `IC_`: a comment on the pull request's conversation.
    Issue,
    /// `PRR_`: a review, whose summary is the comment.
    Review,
}

/// The kind and database id a GitHub comment node id names, as GitHub hands one out:
/// `PRRC_`, `IC_` or `PRR_` and the URL-safe base64 of the MessagePack array
/// `[0, repository, object]`.
fn comment_node(id: &str) -> Option<(NodeKind, u64)> {
    let (prefix, payload) = id.split_once('_')?;
    let kind = match prefix {
        "PRRC" => NodeKind::Thread,
        "IC" => NodeKind::Issue,
        "PRR" => NodeKind::Review,
        _ => return None,
    };
    let (mut word, mut held, mut bytes) = (0u32, 0, Vec::new());
    for symbol in payload.trim_end_matches('=').bytes() {
        let value = match symbol {
            b'A'..=b'Z' => symbol - b'A',
            b'a'..=b'z' => symbol - b'a' + 26,
            b'0'..=b'9' => symbol - b'0' + 52,
            b'-' | b'+' => 62,
            b'_' | b'/' => 63,
            _ => return None,
        };
        word = (word << 6) | u32::from(value);
        held += 6;
        if held >= 8 {
            held -= 8;
            bytes.push(u8::try_from((word >> held) & 0xff).ok()?);
        }
    }
    let (&marker, mut rest) = bytes.split_first()?;
    if marker != 0x93 {
        return None;
    }
    let mut numbers = Vec::new();
    while let Some((&first, tail)) = rest.split_first() {
        let width = match first {
            small @ 0x00..=0x7f => {
                numbers.push(u64::from(small));
                rest = tail;
                continue;
            }
            0xcc => 1,
            0xcd => 2,
            0xce => 4,
            0xcf => 8,
            _ => return None,
        };
        let number = tail.get(..width)?;
        numbers.push(
            number
                .iter()
                .fold(0u64, |acc, byte| (acc << 8) | u64::from(*byte)),
        );
        rest = tail.get(width..)?;
    }
    match numbers.as_slice() {
        [0, _repository, object] => Some((kind, *object)),
        _ => None,
    }
}

/// `gh api <route> --method POST -f body=<text>`: one reply, posted through the
/// sibling's remote double so its ledger records the call and its state holds the
/// reply — in the comment's thread where it has one, and as a conversation comment
/// linking it otherwise, exactly as `onevcs` addresses the two.
///
/// `gh.reply.fail` refuses every post with what it holds, and `gh.reply.fail-after`
/// holding a count refuses every post after that many were accepted.
fn post_reply(args: &[String], dir: &Path, path: &str) -> ExitCode {
    use onevcs::RemoteHost;
    let [_, _, method, post, field, body] = args else {
        return fake::refuse(&format!(
            "gh api {path} was not given exactly --method POST -f body=…"
        ));
    };
    if method != "--method" || post != "POST" || field != "-f" {
        return fake::refuse(&format!("gh api {path} was not a POST of one field"));
    }
    let Some(text) = body.strip_prefix("body=") else {
        return fake::refuse(&format!("gh api {path} posted no body field"));
    };
    // A conversation comment that answers no comment is the reason `onevcs change close`
    // posts before it closes the pull request: kept where a journey reads it back, and
    // refused with what `gh.close.fail` holds, as a host refusing the close would.
    if path.split('/').nth(3) == Some("issues") && !text.starts_with("Re:") {
        return close_comment(dir, path, text);
    }
    if let Some(said) = fake::node_script(dir, "gh", "reply.fail") {
        eprintln!("{said}");
        return ExitCode::from(1);
    }
    if let Some(after) = fake::node_script(dir, "gh", "reply.fail-after") {
        let Ok(after) = after.parse::<usize>() else {
            return fake::refuse("gh.reply.fail-after is not a count");
        };
        let accepted = std::fs::read_to_string(dir.join("gh.reply.accepted.calls"))
            .ok()
            .and_then(|count| count.trim().parse::<usize>().ok())
            .unwrap_or(0);
        if accepted >= after {
            eprintln!("HTTP 502: the host would not take the reply");
            return ExitCode::from(1);
        }
    }
    let parts: Vec<&str> = path.split('/').collect();
    let (owner, name, number) = (parts[1], parts[2], parts[4]);
    let (wanted, database, text) = if parts[3] == "pulls" {
        let Ok(database) = parts[6].parse::<u64>() else {
            return fake::refuse("a thread reply's route names no comment");
        };
        (NodeKind::Thread, database, text.to_owned())
    } else {
        let Some((first, rest)) = text.split_once("\n\n") else {
            return fake::refuse("a conversation reply carries no `Re:` line");
        };
        let Some((kind, database)) = first
            .rsplit_once("#issuecomment-")
            .map(|(_, id)| (NodeKind::Issue, id))
            .or_else(|| {
                first
                    .rsplit_once("#pullrequestreview-")
                    .map(|(_, id)| (NodeKind::Review, id))
            })
        else {
            return fake::refuse("a conversation reply's `Re:` line links no comment");
        };
        let Ok(database) = database.parse::<u64>() else {
            return fake::refuse("a conversation reply's `Re:` line links no comment id");
        };
        (kind, database, rest.to_owned())
    };
    let Some(key) = text
        .rsplit_once("<!-- onevcs:reply ")
        .and_then(|(_, marker)| {
            marker
                .split_whitespace()
                .find_map(|word| word.strip_prefix("key="))
        })
        .map(str::to_owned)
    else {
        return fake::refuse("a reply carries no onevcs reply marker");
    };
    let repository_host = dir.join(format!(
        "review-host.{}.{}.json",
        fake::segment(owner),
        fake::segment(name)
    ));
    let at = if repository_host.is_file() {
        repository_host
    } else {
        dir.join("review-host.json")
    };
    let host = match onevcs_testing::FileHost::create(&at) {
        Ok(host) => host,
        Err(error) => return fake::refuse(&error.to_string()),
    };
    let change = onevcs::ChangeId(number.to_owned());
    let held = match host.state() {
        Ok(state) => state
            .review_comments
            .get(&change)
            .cloned()
            .unwrap_or_default(),
        Err(error) => return fake::refuse(&error.to_string()),
    };
    let Some(comment) = held
        .iter()
        .find(|comment| comment_node(&comment.id.0) == Some((wanted, database)))
        .map(|comment| comment.id.clone())
    else {
        eprintln!("HTTP 404: no comment {database} on pull request {number}");
        return ExitCode::from(1);
    };
    match host.reply_to_comment(&change, &comment, &text, &key) {
        Ok(posted) => {
            fake::count(dir, "gh.reply.accepted");
            println!(
                "{}",
                serde_json::json!({"node_id": posted.id.0, "html_url": posted.url})
            );
            ExitCode::SUCCESS
        }
        Err(error) => fake::refuse(&error.to_string()),
    }
}

/// The hidden first argument that makes an invocation a person's move on the host.
const PERSON: &str = "__person";

/// What a person's merge left: the branch it merged into, the commit that reached it,
/// when, and the head it merged — which outlives a deleted head branch.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct MergedRecord {
    // llmlint: ignore-block[invalid_states_unrepresentable] the branch and the moment are the
    // host's own words as the standings wire carries them back — `baseRefName` and an RFC 3339
    // `mergedAt` — written only by `person_merge` from a branch `pr create` recorded and this
    // program's own clock; the two commits are `Sha`s, held to an object id both ways.
    into: String,
    commit: Sha,
    merged_at: String,
    head: Sha,
    // llmlint: ignore-end[invalid_states_unrepresentable]
}

fn merged_record_path(dir: &Path, id: &str) -> PathBuf {
    dir.join("gh-merged")
        .join(format!("{}.json", fake::segment(id)))
}

fn merged_record(dir: &Path, id: &str) -> Option<MergedRecord> {
    let text = read_if_present(&merged_record_path(dir, id))?;
    Some(serde_json::from_str(&text).unwrap_or_else(|error| {
        fake::fail(&format!(
            "the merge record of {id} is not one this host wrote: {error}"
        ))
    }))
}

/// Replace `path` with `text` whole: written beside it and renamed over it.
///
/// The readers of these files take no lock, and a write in place truncates before
/// it writes, so a read between the two sees an empty or half-written record — a
/// change request reported missing, which under load is a retarget refused for a
/// change request this host opened. A rename is seen whole or not at all.
fn write_file(path: &Path, text: &str) {
    if let Some(parent) = path.parent() {
        if let Err(error) = std::fs::create_dir_all(parent) {
            fake::fail(&format!("cannot create {}: {error}", parent.display()));
        }
    }
    let mut beside = path.as_os_str().to_owned();
    beside.push(format!(".{}.tmp", std::process::id()));
    let beside = PathBuf::from(beside);
    if let Err(error) = std::fs::write(&beside, text) {
        fake::fail(&format!("cannot write {}: {error}", beside.display()));
    }
    // Windows refuses the rename while a reader holds the target open without
    // sharing its deletion, which a reader lets go of within moments.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        match std::fs::rename(&beside, path) {
            Ok(()) => return,
            Err(error)
                if error.kind() == std::io::ErrorKind::PermissionDenied
                    && std::time::Instant::now() < deadline =>
            {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            Err(error) => fake::fail(&format!("cannot write {}: {error}", path.display())),
        }
    }
}

/// Rewrite every record `pr create` wrote, with `change` applied to the one numbered
/// `number` of `repo`.
fn rewrite_opened(dir: &Path, repo: &str, number: NonZeroU64, change: impl Fn(&mut Opened)) {
    let mut found = false;
    let lines: Vec<String> = opened_changes(dir)
        .into_iter()
        .map(|mut opened| {
            if opened.repo == repo && opened.number == number {
                change(&mut opened);
                found = true;
            }
            serde_json::to_string(&opened).unwrap_or_else(|error| {
                fake::fail(&format!("a record does not serialise: {error}"))
            })
        })
        .collect();
    if !found {
        fake::fail(&format!("no change request {number} of {repo} was opened"));
    }
    let mut text = lines.join("\n");
    text.push('\n');
    write_file(&dir.join("gh").join("opened.jsonl"), &text);
}

/// Whether the origin behind `repo` holds `branch`.
fn origin_holds(dir: &Path, repo: &str, branch: &str) -> bool {
    let (Some(origin), Some(branch)) = (origin_of(dir, repo), Branch::parse(branch)) else {
        return false;
    };
    branch_tip(&origin, &branch).is_some()
}

/// The verdict a journey scripted for the required checks on `head`, as
/// `gh-head-verdict/<head>` holds it — `passed`, `none`, `pending:<names>`,
/// `failed:<names>` or `skipped:<names>` — and every required check passed otherwise.
fn head_verdict(dir: &Path, head: &str) -> onevcs::ChecksVerdict {
    let Some(scripted) = read_if_present(&dir.join("gh-head-verdict").join(fake::segment(head)))
    else {
        return onevcs::ChecksVerdict::Passed;
    };
    verdict_of(&scripted).unwrap_or_else(|why| fake::fail(&why))
}

/// A scripted verdict: `passed`, `none`, `pending:<names>`, `failed:<names>` or
/// `skipped:<names>`, and nothing else.
fn verdict_of(scripted: &str) -> Result<onevcs::ChecksVerdict, String> {
    let scripted = scripted.trim();
    let named = |names: &str| -> Result<Vec<String>, String> {
        let names: Vec<String> = names.split(',').map(str::to_owned).collect();
        if names
            .iter()
            .any(|name| name.trim().is_empty() || name.trim() != name)
        {
            return Err(format!(
                "{scripted:?} names an empty or padded check: list one name or more, \
                 comma-separated"
            ));
        }
        Ok(names)
    };
    match scripted.split_once(':') {
        None if scripted == "passed" => Ok(onevcs::ChecksVerdict::Passed),
        None if scripted == "none" => Ok(onevcs::ChecksVerdict::NoneRequired),
        Some(("pending", names)) => Ok(onevcs::ChecksVerdict::Pending {
            waiting: named(names)?,
        }),
        Some(("failed", names)) => Ok(onevcs::ChecksVerdict::Failed {
            failed: named(names)?,
        }),
        Some(("skipped", names)) => Ok(onevcs::ChecksVerdict::PassedWithSkipped {
            skipped: named(names)?,
        }),
        _ => Err(format!(
            "{scripted:?} is no verdict a head can be scripted with: `passed`, `none`, or \
             `pending:`, `failed:` or `skipped:` with the checks named"
        )),
    }
}

/// Answer an aliased standings read out of this host's own records: every change
/// request `pr create` opened, as `pr ready`, a person's merge, close or retarget, and
/// a retarget or reopen through the API left it.
fn own_standings(
    query: &str,
    owner: &str,
    name: &str,
    changes: &[onevcs::ChangeId],
    dir: &Path,
) -> ExitCode {
    // `gh.standings-outage.<owner>.<name>` is this one repository's read refused, as a
    // host answering an error for it would, while every other repository's is answered.
    if dir
        .join(format!(
            "gh.standings-outage.{}.{}",
            fake::segment(owner),
            fake::segment(name)
        ))
        .exists()
    {
        return fake::refuse(&format!(
            "the standings of {owner}/{name} could not be read"
        ));
    }
    let standings = match own_standing_list(owner, name, changes, dir) {
        Ok(standings) => standings,
        Err(refused) => return refused,
    };
    let reads: Vec<onevcs::ReviewRead> = if query.contains("reviewThreads(") {
        standings
            .iter()
            .map(|standing| onevcs::ReviewRead {
                change_url: standing.url.to_string(),
                comments: Vec::new(),
                marker: onevcs::ReadMarker(WRITTEN_AT.to_owned()),
                unchanged: false,
                cost: onevcs::ReadCost::default(),
            })
            .collect()
    } else {
        Vec::new()
    };
    let cost = onevcs::ReadCost {
        graphql_points: 1,
        rest_requests: 0,
    };
    // Every read that carries review feedback, with when it was made and what it was charged:
    // `gh/comment-reads.jsonl`, as a follow read and a holdup read are written down.
    if !reads.is_empty() {
        let line = serde_json::json!({
            "at_ms": fake::monotonic_ms(), "repo": format!("{owner}/{name}"),
            "changes": changes.iter().map(|change| &change.0).collect::<Vec<_>>(),
            "graphql_points": cost.graphql_points, "rest_requests": cost.rest_requests,
        });
        if let Err(error) = append_line(
            &dir.join("gh").join("comment-reads.jsonl"),
            &line.to_string(),
        ) {
            fake::fail(&format!("cannot record a comment read: {error}"));
        }
    }
    println!("{}", standings_wire(&standings, &reads, cost, dir));
    ExitCode::SUCCESS
}

/// Where each of `changes` stands, by this host's own records of them.
fn own_standing_list(
    owner: &str,
    name: &str,
    changes: &[onevcs::ChangeId],
    dir: &Path,
) -> Result<Vec<onevcs::ChangeStanding>, ExitCode> {
    let repo = format!("{owner}/{name}");
    let opened = opened_changes(dir);
    let mut standings = Vec::new();
    for change in changes {
        let Some(held) = opened
            .iter()
            .find(|held| held.repo == repo && held.number.to_string() == change.0)
        else {
            return Err(fake::refuse(&format!(
                "no pull request {} in {repo}",
                change.0
            )));
        };
        let id = change_key(dir, held);
        let state = state_of_opened(dir, held);
        let merged = merged_record(dir, &id);
        let head = merged
            .as_ref()
            .map_or_else(|| head_of(dir, held), |merged| Sha(merged.head.0.clone()))
            .as_str()
            .to_owned();
        let url = url_of(held)
            .parse::<onevcs::Url>()
            .unwrap_or_else(|error| fake::fail(&format!("this host's own URL: {error}")));
        standings.push(onevcs::ChangeStanding {
            url,
            body: held.body.clone(),
            base: held.base.clone(),
            head_branch: held.head.clone(),
            head: onevcs::Sha(head.clone()),
            draft: matches!(state, Change::Draft | Change::ClosedDraft),
            state: match state {
                Change::Open | Change::Draft => onevcs::ChangeState::Open,
                Change::Closed | Change::ClosedDraft => onevcs::ChangeState::Closed {
                    base_deleted: !origin_holds(dir, &repo, &held.base),
                },
                Change::Merged => onevcs::ChangeState::Merged {
                    into: merged
                        .as_ref()
                        .map_or_else(|| held.base.clone(), |merged| merged.into.clone()),
                    commit: onevcs::Sha(
                        merged
                            .as_ref()
                            .map_or_else(|| MERGE_SHA.to_owned(), |merged| merged.commit.0.clone()),
                    ),
                    landing: false,
                    merged_at: merged
                        .as_ref()
                        .map(|merged| merged.merged_at.clone())
                        .or_else(|| read_if_present(&merged_at(dir, &id))),
                },
            },
            checks: head_verdict(dir, &head),
        });
    }
    Ok(standings)
}

/// The file each reason `onevcs` posted before closing a pull request is appended to, one
/// JSON line `{"route", "body"}` each.
const CLOSE_COMMENTS: &str = "gh.close-comments.jsonl";

/// `gh api repos/O/N/issues/<n>/comments --method POST -f body=<reason>`: the comment a
/// close posts, recorded and answered with its body; `gh.close.fail` refuses it with what it
/// holds, before anything is written.
fn close_comment(dir: &Path, path: &str, text: &str) -> ExitCode {
    if let Some(said) = fake::node_script(dir, "gh", "close.fail") {
        let selected = fake::node_script(dir, "gh", "close.fail-number");
        if selected
            .as_deref()
            .is_none_or(|number| path.split('/').nth(4) == Some(number.trim()))
        {
            eprintln!("{said}");
            return ExitCode::from(1);
        }
    }
    let line = serde_json::json!({"route": path, "body": text}).to_string();
    let mut held = std::fs::read_to_string(dir.join(CLOSE_COMMENTS)).unwrap_or_default();
    held.push_str(&line);
    held.push('\n');
    write_file(&dir.join(CLOSE_COMMENTS), &held);
    println!("{}", serde_json::json!({"id": 1, "body": text}));
    ExitCode::SUCCESS
}

/// `gh api repos/O/N/pulls/<n> --method PATCH -f base=B [-f body=…]` and
/// `… --method PATCH -f state=open`: a retarget writing the description with it, and a
/// reopen — each answered with the pull request as this host now holds it.
fn patch_pull(args: &[String], dir: &Path, path: &str) -> ExitCode {
    let segments: Vec<&str> = path.split('/').collect();
    let repo = format!("{}/{}", segments[1], segments[2]);
    let Ok(number) = segments[4].parse::<NonZeroU64>() else {
        return fake::refuse(&format!("{path} names no pull request number"));
    };
    if args.get(2).map(String::as_str) != Some("--method")
        || args.get(3).map(String::as_str) != Some("PATCH")
    {
        return fake::refuse("a pull request is written with --method PATCH and nothing else");
    }
    let mut fields = std::collections::BTreeMap::new();
    for pair in args[4..].chunks(2) {
        let [flag, value] = pair else {
            return fake::refuse("a PATCH field has no value");
        };
        if flag != "-f" {
            return fake::refuse(&format!("a PATCH takes -f fields, not {flag}"));
        }
        let Some((key, value)) = value.split_once('=') else {
            return fake::refuse(&format!("{value:?} is no key=value field"));
        };
        if !["base", "body", "state"].contains(&key) || fields.insert(key, value).is_some() {
            return fake::refuse(&format!("a PATCH of {key:?} is not one this host takes"));
        }
    }
    let Some(held) = opened_changes(dir)
        .into_iter()
        .find(|held| held.repo == repo && held.number == number)
    else {
        return fake::refuse(&format!("no pull request {number} in {repo}"));
    };
    let id = change_key(dir, &held);
    let state = state_of_opened(dir, &held);
    if fields.get("state") == Some(&"closed") {
        if fields.len() != 1 {
            return fake::refuse("a close writes state=closed alone");
        }
        let closed = match state {
            Change::Open => Change::Closed,
            Change::Draft => Change::ClosedDraft,
            _ => return fake::refuse(&format!("pull request {number} is not open")),
        };
        record(dir, &id, closed);
        if fake::node_script(dir, "gh", "close.timeout-number")
            .is_some_and(|selected| selected.trim() == number.to_string())
        {
            eprintln!("request timed out after the host closed the change");
            return ExitCode::from(1);
        }
    } else if let Some(open) = fields.get("state") {
        if *open != "open" || fields.len() != 1 {
            return fake::refuse("a reopen writes state=open alone");
        }
        let reopened = match state {
            Change::Closed => Change::Open,
            Change::ClosedDraft => Change::Draft,
            _ => return fake::refuse(&format!("pull request {number} is not closed")),
        };
        record(dir, &id, reopened);
    } else {
        if state == Change::Merged || matches!(state, Change::Closed | Change::ClosedDraft) {
            return fake::refuse(&format!("pull request {number} is not open"));
        }
        let base = fields.get("base").map(|base| (*base).to_owned());
        let body = fields.get("body").map(|body| (*body).to_owned());
        if base.is_some() && dir.join("gh.retarget-refused").exists() {
            return fake::refuse(&format!("pull request {number} could not be retargeted"));
        }
        if let Some(base) = &base {
            if !origin_holds(dir, &repo, base) {
                return fake::refuse(&format!("{repo} has no branch {base}"));
            }
        }
        rewrite_opened(dir, &repo, number, |opened| {
            if let Some(base) = &base {
                opened.base.clone_from(base);
            }
            if let Some(body) = &body {
                opened.body.clone_from(body);
            }
        });
    }
    let now = opened_changes(dir)
        .into_iter()
        .find(|held| held.repo == repo && held.number == number)
        .unwrap_or_else(|| fake::fail("the record just written is gone"));
    // In `gh.standings-own` the remote double keeps the ledger of every call it would
    // answer, so the write is put to it too: its state follows, and its ledger charges it.
    if dir.join("gh.standings-own").exists() && dir.join("review-host.json").is_file() {
        use onevcs::RemoteHost;
        let change = onevcs::ChangeId(number.to_string());
        let mirrored =
            onevcs_testing::FileHost::create(dir.join("review-host.json")).and_then(|host| {
                match fields.get("state") {
                    Some(&"closed") => host.close_change(&change, "closed").map(|_| ()),
                    Some(_) => host.reopen_change(&change).map(|_| ()),
                    None => host
                        .retarget_change(&change, &now.base, fields.get("body").copied())
                        .map(|_| ()),
                }
            });
        if let Err(error) = mirrored {
            return fake::refuse(&format!("the remote double refused the write: {error}"));
        }
    }
    let state = state_of_opened(dir, &now);
    println!(
        "{}",
        serde_json::json!({
            "number": now.number,
            "state": if matches!(state, Change::Closed | Change::ClosedDraft) { "closed" } else { "open" },
            "draft": matches!(state, Change::Draft | Change::ClosedDraft),
            "base": {"ref": now.base},
            "body": now.body,
        })
    );
    ExitCode::SUCCESS
}

/// A person's move: `merge <repo> <number> squash|merge-commit kept|deleted-retarget|deleted-close`,
/// `close <repo> <number>`, `retarget <repo> <number> <base>`, and
/// `verdict <head> <verdict>`.
///
/// A merge is made on the origin itself — a squash commit or a merge commit of the
/// head onto the base the change request targets now — and recorded as merged at that
/// commit; a deleted head is deleted from the origin, and every open change request
/// based on it is retargeted onto the merged one's base or closed, as `how` says.
fn person(args: &[String], dir: &Path) -> ExitCode {
    let arg = |at: usize| args.get(at).map(String::as_str).unwrap_or_default();
    let takes = match arg(0) {
        "merge" => 5,
        "retarget" => 4,
        "close" | "verdict" => 3,
        other => return fake::refuse(&format!("{other:?} is no person's move")),
    };
    if args.len() != takes {
        return fake::refuse(&format!(
            "a person's `{}` takes {} arguments after it and was given {}: {args:?}",
            arg(0),
            takes - 1,
            args.len().saturating_sub(1)
        ));
    }
    let addressed = || -> Result<Opened, String> {
        let repo = arg(1);
        let number = arg(2)
            .parse::<NonZeroU64>()
            .map_err(|_| format!("{:?} is no pull request number", arg(2)))?;
        opened_changes(dir)
            .into_iter()
            .find(|held| held.repo == repo && held.number == number)
            .ok_or_else(|| format!("no pull request {number} in {repo}"))
    };
    let moved = match arg(0) {
        "merge" => addressed().and_then(|held| {
            let how = Merging::of(arg(3))?;
            let after = HeadAfter::of(arg(4))?;
            person_merge(dir, &held, how, after)
        }),
        "close" => addressed().and_then(|held| {
            let closed = match state_of_opened(dir, &held) {
                Change::Open => Change::Closed,
                Change::Draft => Change::ClosedDraft,
                _ => return Err(format!("pull request {} is not open", held.number)),
            };
            record(dir, &change_key(dir, &held), closed);
            Ok(())
        }),
        "retarget" => addressed().and_then(|held| {
            let base = Branch::parse(arg(3))
                .filter(|base| origin_holds(dir, &held.repo, &base.0))
                .ok_or_else(|| format!("{:?} is no branch the origin holds", arg(3)))?;
            rewrite_opened(dir, &held.repo, held.number, |opened| {
                opened.base.clone_from(&base.0);
            });
            Ok(())
        }),
        "verdict" => Sha::parse(arg(1))
            .ok_or_else(|| format!("{:?} is not a commit", arg(1)))
            .and_then(|head| {
                verdict_of(arg(2))?;
                write_file(
                    &dir.join("gh-head-verdict")
                        .join(fake::segment(head.as_str())),
                    arg(2),
                );
                Ok(())
            }),
        other => Err(format!("{other:?} is no person's move")),
    };
    match moved {
        Ok(()) => ExitCode::SUCCESS,
        Err(why) => fake::refuse(&why),
    }
}

/// How a person merges: one squash commit, or a merge commit of the head.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Merging {
    Squash,
    MergeCommit,
}

impl Merging {
    fn of(word: &str) -> Result<Self, String> {
        match word {
            "squash" => Ok(Self::Squash),
            "merge-commit" => Ok(Self::MergeCommit),
            other => Err(format!("{other:?} is no way to merge")),
        }
    }
}

/// What becomes of a merged head, and of what was based on it once it is deleted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HeadAfter {
    Kept,
    Deleted,
    DeletedRetargeting,
    DeletedClosing,
}

impl HeadAfter {
    fn of(word: &str) -> Result<Self, String> {
        match word {
            "kept" => Ok(Self::Kept),
            "deleted" => Ok(Self::Deleted),
            "deleted-retarget" => Ok(Self::DeletedRetargeting),
            "deleted-close" => Ok(Self::DeletedClosing),
            other => Err(format!("{other:?} is not what becomes of a head")),
        }
    }
}

fn git_in(at: &Path, args: &[&str]) -> Result<String, String> {
    let output = std::process::Command::new("git")
        .args(args)
        .current_dir(at)
        .env("GIT_AUTHOR_NAME", "A Person")
        .env("GIT_AUTHOR_EMAIL", "person@example.com")
        .env("GIT_COMMITTER_NAME", "A Person")
        .env("GIT_COMMITTER_EMAIL", "person@example.com")
        .output()
        .map_err(|error| format!("git {args:?}: {error}"))?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
    } else {
        Err(format!(
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ))
    }
}

fn person_merge(dir: &Path, held: &Opened, how: Merging, after: HeadAfter) -> Result<(), String> {
    let number = held.number;
    let origin = origin_of(dir, &held.repo)
        .ok_or_else(|| format!("no origin is written down for {}", held.repo))?;
    let id = change_key(dir, held);
    if !matches!(state_of_opened(dir, held), Change::Open | Change::Draft) {
        return Err(format!("pull request {number} is not open"));
    }
    let work = dir
        .join("gh-person")
        .join(format!("{}-{number}", fake::segment(&held.repo)));
    let _ = std::fs::remove_dir_all(&work);
    let merged = (|| -> Result<(String, String), String> {
        std::fs::create_dir_all(&work).map_err(|error| error.to_string())?;
        let origin = origin.to_string_lossy().into_owned();
        git_in(&work, &["clone", "--quiet", &origin, "."])?;
        let head = git_in(&work, &["rev-parse", &format!("origin/{}", held.head)])?;
        git_in(
            &work,
            &[
                "checkout",
                "--quiet",
                "-B",
                &held.base,
                &format!("origin/{}", held.base),
            ],
        )?;
        let message = format!("{} (#{number})", held.title);
        let theirs = format!("origin/{}", held.head);
        match how {
            Merging::Squash => {
                git_in(&work, &["merge", "--squash", "--quiet", &theirs])?;
                git_in(&work, &["commit", "--quiet", "-m", &message])?;
            }
            Merging::MergeCommit => {
                git_in(
                    &work,
                    &["merge", "--no-ff", "--quiet", "-m", &message, &theirs],
                )?;
            }
        }
        let commit = git_in(&work, &["rev-parse", "HEAD"])?;
        git_in(
            &work,
            &[
                "push",
                "--quiet",
                "origin",
                &format!("HEAD:refs/heads/{}", held.base),
            ],
        )?;
        if after != HeadAfter::Kept {
            git_in(
                &work,
                &["push", "--quiet", "origin", "--delete", &held.head],
            )?;
        }
        Ok((commit, head))
    })();
    let _ = std::fs::remove_dir_all(&work);
    let (commit, head) = merged?;
    let commit = Sha::parse(&commit).ok_or_else(|| format!("git answered {commit:?}"))?;
    let head = Sha::parse(&head).ok_or_else(|| format!("git answered {head:?}"))?;
    record(dir, &id, Change::Merged);
    let record_text = serde_json::to_string(&MergedRecord {
        into: held.base.clone(),
        commit,
        merged_at: fake::now(),
        head,
    })
    .map_err(|error| format!("a merge record does not serialise: {error}"))?;
    write_file(&merged_record_path(dir, &id), &record_text);
    if matches!(
        after,
        HeadAfter::DeletedRetargeting | HeadAfter::DeletedClosing
    ) {
        for dependant in opened_changes(dir)
            .into_iter()
            .filter(|other| other.repo == held.repo && other.base == held.head)
        {
            let key = change_key(dir, &dependant);
            match (after, state_of_opened(dir, &dependant)) {
                (HeadAfter::DeletedClosing, Change::Open) => record(dir, &key, Change::Closed),
                (HeadAfter::DeletedClosing, Change::Draft) => {
                    record(dir, &key, Change::ClosedDraft);
                }
                (HeadAfter::DeletedRetargeting, Change::Open | Change::Draft) => {
                    rewrite_opened(dir, &held.repo, dependant.number, |opened| {
                        opened.base.clone_from(&held.base);
                    });
                }
                _ => {}
            }
        }
    }
    Ok(())
}
