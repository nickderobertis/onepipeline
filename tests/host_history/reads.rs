//! What the commands that read runs answer over a synthetic host, held to what the generator
//! says it put in each run, and how they answer while GitHub or a lock holds them up.
//!
//! Each journey runs the debug tree's own binary in the host's own environment, over real
//! onevcs state and Git repositories. GitHub is the loopback, which a journey tells what
//! review says and when to hold its answers; where a journey is about something else it is
//! an address nothing answers at, and never the real one.

use std::collections::BTreeMap;
use std::io::Write as _;
use std::os::fd::AsRawFd as _;
use std::os::unix::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use serde_json::{json, Value};

use crate::{generate, said, until, Ended, Loopback, Scene};

/// The `gh` of every command here, and the address it has where no journey gives it one.
const GH: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/host_history/gh");
const NOWHERE: &str = "http://127.0.0.1:9";

/// A generated host, and what `host.json` says of it.
struct Host {
    root: PathBuf,
    told: Value,
}

/// One run of a command.
struct Ran {
    code: i32,
    stdout: String,
    stderr: String,
}

impl Ran {
    fn of(output: &Output) -> Self {
        let (stdout, stderr) = said(output);
        Self {
            code: output.status.code().expect("it was not killed"),
            stdout,
            stderr,
        }
    }

    fn exited(self, code: i32) -> Self {
        assert_eq!(self.code, code, "{}\n{}", self.stdout, self.stderr);
        self
    }

    fn line(&self, holding: &str) -> &str {
        let found = self.stdout.lines().find(|line| line.contains(holding));
        found.unwrap_or_else(|| panic!("no line holds {holding:?}:\n{}", self.stdout))
    }
}

fn built(program: &str) -> PathBuf {
    Path::new(env!("CARGO_BIN_EXE_onepipeline")).with_file_name(program)
}

impl Host {
    fn generate(scene: &Scene, more: &[&str]) -> Self {
        let root = scene.text("host");
        generate(&root, &[&["--human-items", "0"], more].concat());
        let text = std::fs::read(Path::new(&root).join("host.json")).expect("host.json");
        Self {
            root: std::fs::canonicalize(root).expect("the host's root"),
            told: serde_json::from_slice(&text).expect("JSON"),
        }
    }

    fn command(&self, program: &str) -> Command {
        let mut command = Command::new(built(program));
        command
            .env_clear()
            .envs(self.env())
            .env("ONEVCS_GH", GH)
            .env("HOST_HISTORY_GITHUB", NOWHERE)
            .current_dir(&self.root)
            .stdin(Stdio::null());
        command
    }

    fn env(&self) -> BTreeMap<String, String> {
        serde_json::from_value(self.told["env"].clone()).expect("an environment")
    }

    fn run(&self, arguments: &[&str]) -> Ran {
        let output = self.command("onepipeline").args(arguments).output();
        Ran::of(&output.expect("the binary starts"))
    }

    fn file(&self, run: &str, name: &str) -> PathBuf {
        self.root.join("runs").join(run).join(name)
    }

    fn document(&self, run: &str, name: &str) -> Option<Value> {
        serde_json::from_slice(&std::fs::read(self.file(run, name)).ok()?).ok()
    }

    /// Each readable run, with the generator's own account of it.
    fn facts(&self) -> Vec<(&str, Facts<'_>)> {
        let facts = self.told["facts"].as_object().expect("facts");
        facts
            .iter()
            .map(|(run, facts)| (run.as_str(), Facts(facts)))
            .filter(|(_, facts)| facts.0["word"].is_string())
            .collect()
    }
}

/// The generator's account of one run.
struct Facts<'a>(&'a Value);

impl Facts<'_> {
    fn text(&self, field: &str) -> &str {
        self.0[field].as_str().expect("text")
    }

    fn held(&self, field: &str) -> BTreeMap<String, String> {
        serde_json::from_value(self.0[field].clone()).expect("nodes")
    }

    fn names(&self, field: &str) -> Vec<String> {
        serde_json::from_value(self.0[field].clone()).expect("names")
    }

    /// The run's tally as every view prints it.
    fn tally(&self) -> String {
        let statuses: BTreeMap<String, usize> =
            serde_json::from_value(self.0["statuses"].clone()).expect("counts");
        let unlanded = match self.held("unlanded").len() {
            0 => String::new(),
            count => format!(", {count} not landed"),
        };
        let all: usize = statuses.values().sum();
        format!("{}/{all} done{unlanded}", statuses["done"])
    }
}

/// A run's block of `goals`, or its line of `runs`: what starts at its name.
fn block<'a>(text: &'a str, run: &str, lines: usize) -> Vec<&'a str> {
    let found: Vec<&str> = text
        .lines()
        .skip_while(|line| line.trim_start_matches(['*', ' ']).split(' ').next() != Some(run))
        .take(lines)
        .collect();
    assert_eq!(found.len(), lines, "{run} is not in:\n{text}");
    found
}

/// Over settled, live, paused, dead and unreadable runs each command states what the generator
/// put there, and names the one nothing can read; what changes between two commands shows in
/// the second.
#[test]
fn answers_state_what_the_host_holds() {
    let scene = Scene::new("answers");
    let host = Host::generate(&scene, &["--every-state", "--undecided", "45"]);
    // The live runs' drivers are stand-ins the recipe holds open for one command.
    let root = host.root.display().to_string();
    let live = |arguments: &[&str]| {
        let asked = [&["exec", "--host", &root, "--"], arguments].concat();
        Ran::of(&crate::host_history(&asked))
    };

    let runs = live(&["runs"]).exited(0);
    let goals = live(&["goals"]).exited(0);
    for (run, facts) in host.facts() {
        let row = block(&runs.stdout, run, 1)[0];
        let (word, tally) = (facts.text("word"), facts.tally());
        assert!(row.contains(&format!(" {tally}  {word}")), "{row}: {tally}");
        let goal = block(&goals.stdout, run, 3);
        assert_eq!(goal[0], format!("{run}  {word}"));
        assert_eq!(goal[1].trim(), facts.text("goal"));
        assert_eq!(goal[2].trim(), tally);
        let repositories = facts.names("repositories");
        if !repositories.is_empty() {
            let named = block(&goals.stdout, run, 4)[3];
            let expected = format!("  identities: {}", repositories.join(", "));
            assert_eq!(named, expected, "{run}");
        }
    }
    for listing in [&runs, &goals] {
        let skipped = listing.line("run root(s) skipped");
        assert!(skipped.starts_with("1 run root(s) skipped"), "{skipped}");
        assert!(skipped.contains("synthetic-unreadable: "), "{skipped}");
        assert!(skipped.contains("launch.json"), "{skipped}");
    }

    for run in [
        "synthetic-run-0-0000",
        "synthetic-live-1",
        "synthetic-paused",
        "synthetic-dead",
    ] {
        let facts = host.facts().into_iter().find(|(name, _)| *name == run);
        let facts = facts.expect("the run's facts").1;
        let status = live(&["status", run]).exited(0);
        assert!(status.stdout.contains(&facts.tally()), "{}", status.stdout);
        assert!(
            status.stdout.contains(facts.text("word")),
            "{}",
            status.stdout
        );
        let results = live(&["results", run]).exited(0);
        let unlanded = facts.held("unlanded");
        if !unlanded.is_empty() {
            let nodes: Vec<&str> = unlanded.keys().map(String::as_str).collect();
            let said = format!(
                "{} node(s) have not landed: {}",
                nodes.len(),
                nodes.join(", ")
            );
            assert!(status.stdout.contains(&said), "{}", status.stdout);
        }
        for (node, change) in &unlanded {
            let row = results.line(&format!("  {node} done"));
            for holding in ["done (change-open)", "NOT landed", change] {
                assert!(row.contains(holding), "{row}: {holding}");
            }
        }
        let nodes = results
            .stdout
            .lines()
            .filter(|line| line.starts_with("  t") && !line.contains(" review: "))
            .count();
        assert_eq!(nodes, 23, "{}", results.stdout);
    }
    let waiting = live(&["results", "synthetic-paused"]).exited(0);
    assert!(
        waiting.stdout.contains("\n      action: "),
        "{}",
        waiting.stdout
    );
    for verb in ["status", "results"] {
        let refused = live(&[verb, "synthetic-unreadable"]);
        assert_ne!(refused.code, 0);
        assert!(refused.stderr.contains("launch.json"), "{}", refused.stderr);
    }

    // Every run but the unreadable one is this session's and nobody has watched it.
    let owed = live(&["unwatched", "--session", "synthetic"]).exited(6);
    for (run, facts) in host.facts() {
        let row = block(&owed.stdout, run, 1)[0];
        assert!(row.contains(facts.text("word")), "{row}");
        assert!(row.contains("nothing has recorded a watch on it"), "{row}");
    }

    a_branch_kept_shows(&host);
    a_change_shows_in_the_next_command(&host);
}

/// A branch a session of the launcher's kept is owed by `unpublished`, and was not before.
fn a_branch_kept_shows(host: &Host) {
    let asked = ["unpublished", "--session", "synthetic"];
    let none = host.run(&asked).exited(0);
    assert!(
        none.stdout.starts_with("none: 0 counted"),
        "{}",
        none.stdout
    );
    let onevcs = |arguments: &[&str]| {
        let routed = host.told["routed"].as_str().expect("the routed settings");
        let output = host
            .command("onevcs")
            .env("GIT_CONFIG_GLOBAL", routed)
            .args(arguments)
            .output();
        Ran::of(&output.expect("onevcs starts")).exited(0)
    };
    let opened = onevcs(&[
        "session",
        "open",
        "github.com/synthetic/r0",
        "--branch",
        "kept-by-a-journey",
        "--label",
        "launcher=synthetic",
        "--label",
        "run=synthetic-dead",
        "--label",
        "node=t18-synthesized-workload-node",
    ]);
    let session: Value = serde_json::from_str(&opened.stdout).expect("a session");
    let worktree = session["worktree"].as_str().expect("a worktree");
    std::fs::write(Path::new(worktree).join("kept"), "kept\n").expect("a change");
    for arguments in [&["add", "-A"][..], &["commit", "-qm", "feat: keep it"]] {
        let git = Command::new("git")
            .args(arguments)
            .current_dir(worktree)
            .env_clear()
            .envs(host.env())
            .status();
        assert!(git.expect("git starts").success());
    }
    onevcs(&[
        "session",
        "close",
        session["token"].as_str().expect("a token"),
    ]);
    let owed = host.run(&asked).exited(7);
    assert!(owed.stdout.contains("owed: 1 counted"), "{}", owed.stdout);
    assert!(owed.stdout.contains("kept-by-a-journey"), "{}", owed.stdout);
}

/// A node that settles and a branch that lands between two commands show in the second.
fn a_change_shows_in_the_next_command(host: &Host) {
    let run = "synthetic-dead";
    let count = || {
        let listed = host.run(&["runs"]).exited(0);
        block(&listed.stdout, run, 1)[0].to_owned()
    };
    assert!(
        count().contains(" 18/23 done, 1 not landed "),
        "{}",
        count()
    );

    let journal = host.file(run, "events.jsonl");
    let text = std::fs::read_to_string(&journal).expect("a journal");
    let last: Value = serde_json::from_str(text.lines().last().expect("a record")).expect("JSON");
    let mut settled = last.clone();
    settled["seq"] = json!(last["seq"].as_u64().expect("a seq") + 1);
    settled["kind"] = json!("node-settled");
    settled["source"] = json!("pipeline");
    settled["labels"] = json!({"run_id": run, "node": "t19-synthesized-workload-node"});
    settled["payload"] = json!({"status": "done"});
    let appended = std::fs::OpenOptions::new().append(true).open(&journal);
    writeln!(appended.expect("the journal"), "{settled}").expect("a record");
    assert!(
        count().contains(" 19/23 done, 1 not landed "),
        "{}",
        count()
    );

    let facts = host.told["facts"][run].clone();
    let unlanded = Facts(&facts).held("unlanded");
    let node = unlanded.keys().next().expect("a node");
    let results = host.run(&["results", run]).exited(0);
    assert!(results
        .line(&format!("  {node} done"))
        .contains("NOT landed"));
    let (repository, branch) = held_by(&text, node);
    let change = unlanded[node].rsplit('/').next().expect("a number");
    land(host, &repository, &branch, change);
    assert!(count().contains(" 19/23 done  "), "{}", count());
    let results = host.run(&["results", run]).exited(0);
    let row = results.line(&format!("  {node} done"));
    assert!(
        row.contains("landed") && !row.contains("NOT landed"),
        "{row}"
    );
}

/// The repository and branch the session of `node` worked in, by the run's own journal.
fn held_by(journal: &str, node: &str) -> (String, String) {
    let opened = journal
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .find(|event| event["kind"] == "session-opened" && event["labels"]["node"] == node)
        .expect("the node's session");
    let of = |field: &str| opened["payload"][field].as_str().expect("text").to_owned();
    (of("identity"), of("branch"))
}

/// Squash `branch` onto its repository's base on the origin, naming its change request as
/// GitHub's own merge does, and have the host's checkout of it fetch that.
fn land(host: &Host, repository: &str, branch: &str, change: &str) {
    let name = repository.rsplit('/').next().expect("a name");
    let origin = std::fs::read_dir(host.root.join("vcs/origins"))
        .expect("the origins")
        .filter_map(|entry| Some(entry.ok()?.path()))
        .find(|path| path.file_stem().is_some_and(|stem| stem == name))
        .expect("the repository's origin");
    let clone = host.root.join("tmp/landing");
    let git = |at: &Path, arguments: &[&str]| {
        let ran = Command::new("git")
            .arg("-C")
            .arg(at)
            .args(arguments)
            .env_clear()
            .envs(host.env())
            .output();
        Ran::of(&ran.expect("git starts")).exited(0);
    };
    let origin_text = origin.display().to_string();
    let clone_text = clone.display().to_string();
    git(&host.root, &["clone", "-q", &origin_text, &clone_text]);
    git(&clone, &["checkout", "-q", "main"]);
    let merged = format!("origin/{branch}");
    git(&clone, &["merge", "-q", "--squash", &merged]);
    let subject = format!("feat: land it (#{change})");
    git(&clone, &["commit", "-q", "-m", &subject]);
    git(&clone, &["push", "-q", "origin", "main"]);
    let checkout = host.root.join("vcs/checkouts").join(name);
    let tracking = "+main:refs/remotes/origin/main";
    git(&checkout, &["fetch", "-q", &origin_text, tracking]);
}

/// A node a rework replaced is in no command's count of what has not landed, and neither is a
/// draft or a landed node; what has not landed is counted alike by all three.
#[test]
fn landed_count_is_one_in_every_command() {
    let scene = Scene::new("landed-count");
    let host = Host::generate(&scene, &["--every-state"]);
    let run = "synthetic-reworked";
    let facts = host.told["facts"][run].clone();
    let facts = Facts(&facts);
    let (unlanded, drafted) = (facts.held("unlanded"), facts.held("drafted"));
    assert_eq!((unlanded.len(), drafted.len()), (2, 1));
    let tally = facts.tally();
    assert!(tally.ends_with(", 2 not landed"), "{tally}");

    let runs = host.run(&["runs"]).exited(0);
    let row = block(&runs.stdout, run, 1)[0];
    assert!(row.contains(&format!(" {tally}  ")), "{row}");
    let goals = host.run(&["goals"]).exited(0);
    assert_eq!(block(&goals.stdout, run, 3)[2].trim(), tally);
    // One run named reads the whole run, and a listing of every run its documents.
    let named = host.run(&["goals", run]).exited(0);
    assert_eq!(block(&goals.stdout, run, 3), block(&named.stdout, run, 3));
    let status = host.run(&["status", run]).exited(0);
    assert!(status.stdout.contains(&tally), "{}", status.stdout);
    let named = status.line("node(s) have not landed: ");
    let nodes: Vec<&str> = unlanded.keys().map(String::as_str).collect();
    assert!(
        named.contains(&format!("have not landed: {} — ", nodes.join(", "))),
        "{named}"
    );
    for out in facts.names("replaced").iter().chain(&facts.names("landed")) {
        assert!(!named.contains(out.as_str()), "{named}");
    }
    for draft in drafted.keys() {
        assert!(!named.contains(draft.as_str()), "{named}");
    }
}

/// A clock this journey moves, for every process that reads its directory.
struct Clock(PathBuf);

impl Clock {
    fn new(scene: &Scene) -> Self {
        let dir = scene.dir.join("clock");
        std::fs::create_dir_all(&dir).expect("a directory");
        let clock = Self(dir);
        clock.set(0);
        clock
    }

    fn set(&self, ms: u64) {
        let partial = self.0.join("offset.partial");
        std::fs::write(&partial, ms.to_string()).expect("an offset");
        std::fs::rename(partial, self.0.join("offset")).expect("an offset");
    }

    fn advance(&self, ms: u64) {
        let now = std::fs::read_to_string(self.0.join("offset")).expect("an offset");
        self.set(now.parse::<u64>().expect("milliseconds") + ms);
    }

    fn scheduled(&self, wait: &str) -> bool {
        let waits = std::fs::read_to_string(self.0.join("waits.jsonl")).unwrap_or_default();
        waits.contains(&format!("\"{wait}\""))
    }
}

const TEN_MINUTES: u64 = 600_000;

/// The batched questions about review comments the loopback answered, each with the change
/// requests it named.
fn questions(github: &Loopback) -> Vec<Vec<u64>> {
    let (state, _) = github.ask("GET /state HTTP/1.0\r\n\r\n");
    let state: Value = serde_json::from_str(&state).expect("the loopback's state");
    let log = state["log"].as_array().expect("its log").iter();
    log.filter_map(|entry| entry["query"].as_str())
        .filter(|query| query.contains("reviewThreads(") && query.contains(" c0: pullRequest("))
        .map(|query| {
            let named = query.split(": pullRequest(number: ").skip(1);
            named
                .map(|rest| rest.split(')').next().expect("a number"))
                .map(|number| number.parse().expect("a number"))
                .collect()
        })
        .collect()
}

fn tell(github: &Loopback, path: &str, body: &Value) {
    let body = body.to_string();
    let length = body.len();
    let (answer, _) = github.ask(&format!(
        "POST {path} HTTP/1.0\r\nContent-Length: {length}\r\n\r\n{body}"
    ));
    assert!(!answer.contains("errors"), "{answer}");
}

/// How many reads of one change request's comments, which is what a view asks, came in.
fn single_reads(github: &Loopback) -> usize {
    let (state, _) = github.ask("GET /state HTTP/1.0\r\n\r\n");
    let state: Value = serde_json::from_str(&state).expect("the loopback's state");
    let log = state["log"].as_array().expect("its log").iter();
    log.filter_map(|entry| entry["query"].as_str())
        .filter(|query| query.contains("reviewThreads(") && query.contains("$number: Int!"))
        .count()
}

/// A host whose GitHub is the loopback, on a clock the journey moves.
struct Reviewed {
    host: Host,
    github: Loopback,
    clock: Clock,
    /// What review has said of the change request every comment here is on.
    said: std::cell::RefCell<Vec<Value>>,
}

impl Reviewed {
    fn new(scene: &Scene) -> Self {
        Self {
            // Few enough repositories that one run's five drafts share two of them.
            host: Host::generate(scene, &["--repositories", "4"]),
            github: Loopback::start(&scene.dir.join("github"), &[]),
            clock: Clock::new(scene),
            said: std::cell::RefCell::default(),
        }
    }

    fn command(&self) -> Command {
        let mut command = self.host.command("onepipeline");
        command
            .env("HOST_HISTORY_GITHUB", format!("http://{}", self.github.at))
            .env("ONEPIPELINE_TEST_CLOCK", &self.clock.0);
        command
    }

    fn view(&self, arguments: &[&str]) -> Ran {
        let output = self.command().args(arguments).output();
        Ran::of(&output.expect("the binary starts")).exited(0)
    }

    /// The change requests of `run`'s drafts.
    fn drafts(&self, run: &str) -> Vec<String> {
        let facts = Facts(&self.host.told["facts"][run]);
        let held = [facts.held("unlanded"), facts.held("drafted")];
        held.into_iter().flat_map(BTreeMap::into_values).collect()
    }

    /// Review says something more, as comment `id` on `change`.
    fn comment(&self, change: &str, id: u64) {
        let mut said = self.said.borrow_mut();
        said.push(json!({"id": id, "body": "Please change this", "at": "2026-10-02T00:00:00Z"}));
        tell(&self.github, "/review", &json!({ change: *said }));
    }

    fn hold(&self, held: bool) {
        tell(&self.github, "/hold", &json!({ "held": held }));
    }

    /// When the record of `run` last heard of `change`, where it holds comment `id` on it.
    fn known(&self, run: &str, change: &str, id: u64) -> Option<String> {
        let document = self.host.document(run, "review-comments.json")?;
        assert_eq!(document["schema"], 1);
        let read = &document["changes"][change];
        let mut comments = read["comments"].as_array()?.iter();
        comments
            .any(|one| one["id"] == format!("IC_{id}"))
            .then(|| read["read_at"].as_str().expect("a moment").to_owned())
    }

    /// The processes still asking GitHub for a view of this host.
    fn asking(&self) -> Vec<u32> {
        let root = self.host.root.display().to_string();
        let processes = std::fs::read_dir("/proc").expect("/proc");
        let ours = processes.filter_map(|entry| {
            let path = entry.ok()?.path();
            let words = std::fs::read(path.join("cmdline")).ok()?;
            let environment = std::fs::read(path.join("environ")).ok()?;
            let named = String::from_utf8_lossy(&words).contains("fetch-review-comments");
            let here = String::from_utf8_lossy(&environment).contains(&root);
            let pid = path.file_name()?.to_str()?.parse().ok()?;
            (named && here).then_some(pid)
        });
        ours.collect()
    }
}

/// While no view runs, the driver puts each new comment on the run's record ten minutes on,
/// with one question a repository, and asks nothing once no draft is open. A view of its run
/// prints that record with its age, and asks and waits for nothing.
#[test]
fn slow_host_a_live_driver_keeps_the_comments_its_views_print() {
    let scene = Scene::new("slow-host");
    let world = Reviewed::new(&scene);
    let (host, github, clock) = (&world.host, &world.github, &world.clock);
    let run = "synthetic-idle";
    let drafts = world.drafts(run);
    let commented = &drafts[0];
    let known = |id| world.known(run, commented, id);
    // Each round is over, and the next one counted from it, once every draft's answer is on
    // the record.
    let heard = |after: Option<&str>| {
        let document = host.document(run, "review-comments.json");
        let changes = document.map(|document| document["changes"].clone());
        drafts.iter().all(|change| {
            let read_at = changes
                .as_ref()
                .and_then(|all| all[change]["read_at"].as_str());
            read_at > after
        })
    };
    let repository = |change: &String| change.rsplit_once("/pull/").expect("a change").0.to_owned();
    let mut repositories: Vec<String> = drafts.iter().map(repository).collect();
    repositories.sort();
    repositories.dedup();
    let asks = repositories.len();
    assert!(asks >= 2 && drafts.len() > asks, "{drafts:?}");

    // A view nobody drives the run beside leaves a record, which is nine minutes old when a
    // driver takes the run up.
    world.view(&["status", run]);
    until("the view's own answer is on the record", || heard(None));
    until("what it left asking ends", || world.asking().is_empty());
    let latest = || {
        let document = host
            .document(run, "review-comments.json")
            .expect("the record");
        let moments = document["changes"].as_object().expect("changes").values();
        let moments = moments.filter_map(|read| read["read_at"].as_str());
        moments.max().expect("a moment").to_owned()
    };
    let viewed = latest();
    clock.advance(9 * 60_000);

    let routed = host.told["routed"].as_str().expect("the routed settings");
    let log = std::fs::File::create(scene.dir.join("driver.log")).expect("a log");
    let driver = world
        .command()
        .env("GIT_CONFIG_GLOBAL", routed)
        .args(["adopt", run])
        .stdout(Stdio::null())
        .stderr(log)
        .process_group(0)
        .spawn();
    let mut driver = Ended(driver.expect("the driver starts"));
    // Its first pass is over once it waits for something, and it has seen the drafts in it.
    until("the driver has made a pass", || {
        clock.scheduled("wait:release-poll")
    });
    assert!(questions(github).is_empty(), "asked before ten minutes");
    // It asks when a driver that had been there all along would have.
    clock.advance(90_000);
    until("the record is ten minutes old", || heard(Some(&viewed)));
    assert_eq!(questions(github).len(), asks);

    let first = latest();
    world.comment(commented, 11);
    clock.advance(TEN_MINUTES);
    until("the first comment is on the record", || known(11).is_some());
    until("the whole round is on the record", || heard(Some(&first)));
    assert_eq!(questions(github).len(), 2 * asks);
    let last = latest();
    world.comment(commented, 12);
    clock.advance(TEN_MINUTES);
    until("the second comment is on it", || known(12).is_some());
    assert!(
        known(12).expect("it is") > last,
        "its moment is the new read's"
    );
    until("the whole second round is", || heard(Some(&last)));
    assert_eq!(questions(github).len(), 3 * asks);
    for round in questions(github).chunks(asks) {
        let asked: usize = round.iter().map(Vec::len).sum();
        assert_eq!(asked, drafts.len(), "{round:?}");
    }

    // GitHub holds every answer from here, and six minutes pass.
    world.hold(true);
    clock.advance(6 * 60_000);
    for verb in ["status", "results"] {
        let seen = world.view(&[verb, run]);
        for id in [11, 12] {
            let line = seen.line(&format!(" review IC_{id}: pending ("));
            assert!(line.ends_with("), as of 6 minutes ago"), "{line}");
        }
    }
    let aged = world.view(&["results", run, "--json"]);
    let aged: Value = serde_json::from_str(&aged.stdout).expect("JSON");
    let nodes = aged["nodes"].as_array().expect("nodes");
    let node = nodes.iter().find(|node| node["comments"].is_array());
    let node = node.expect("the commented node");
    assert_eq!(node["comments_read_at"].as_str(), known(12).as_deref());
    as_the_golden_has_it(&aged, node, 0);
    assert!(world.asking().is_empty(), "asked beside a driver that had");

    world.comment(commented, 13);
    world.hold(false);
    assert_eq!(
        single_reads(github),
        drafts.len(),
        "a view asked what the driver keeps"
    );
    clock.advance(TEN_MINUTES);
    until("the driver's record holds the newest", || {
        known(13).is_some()
    });
    let seen = world.view(&["status", run]);
    assert!(seen.line(" review IC_13: ").contains("), as of "));

    // A person says where each change landed, which leaves the run's last node to run, and no
    // draft open.
    until("the last round is answered", || {
        questions(github).len().is_multiple_of(asks)
    });
    let asked = questions(github).len();
    let facts = Facts(&host.told["facts"][run]);
    let open = facts.held("unlanded").into_iter();
    let landed: Vec<Value> = open
        .chain(facts.held("drafted"))
        .map(|(node, change)| {
            json!({"op": "settle", "id": node, "outcome": "done", "landing": change,
                "evidence": "the change was merged on the host"})
        })
        .collect();
    std::fs::write(host.root.join("fakes/turn.hold"), "hold").expect("the double's script");
    reply(world.command(), &scene, run, &json!(landed));
    clock.advance(2 * TEN_MINUTES);
    // Each answer is a pass of the driver's, which is where it would ask.
    for round in 0..2 {
        let text = format!("## What\nRound {round}.\n\n## Acceptance criteria\n- It is done.");
        let amend = json!([{"op": "amend", "id": "t23-synthesized-workload-node", "text": text}]);
        reply(world.command(), &scene, run, &amend);
    }
    assert_eq!(questions(github).len(), asked, "asked with no draft open");

    // `stop` ends the turns and the observers with the driver, and looks until each is gone:
    // the driver is this journey's own child, which is gone once it is reaped.
    std::fs::write(host.root.join("fakes/observer.go"), "").expect("the double's script");
    let reaped = std::thread::spawn(move || driver.0.wait().expect("the driver"));
    world.view(&["stop", run, "--force"]);
    reaped.join().expect("the driver ends");
}

/// Hold `document`, and its `node`, to the shape of the checked-in one's node at `at`.
fn as_the_golden_has_it(document: &Value, node: &Value, at: usize) {
    let golden = include_str!("../golden/review-results-v5.json");
    let golden: Value = serde_json::from_str(golden).expect("the golden");
    let fields = |node: &Value| -> Vec<String> {
        let fields = node.as_object().expect("an object").keys();
        fields.cloned().collect()
    };
    assert_eq!(document["schema_version"], golden["schema_version"]);
    let expected = &golden["nodes"][at];
    assert_eq!(fields(node), fields(expected));
    if let Some(comments) = expected["comments"].as_array() {
        assert_eq!(fields(&node["comments"][0]), fields(&comments[0]));
    }
}

const FETCHING: &str = "GitHub has not answered yet, and no comments are known: they are being \
                        fetched, and the next view will show them";

/// A run nothing drives any more, its drafts in review and GitHub slow: a view says that the
/// comments are being fetched and ends, whoever reads its output; one process a run hears
/// GitHub out, however many views ask; the next view prints what it heard; and it ends by
/// itself, at its bound, or with the run's directory.
#[test]
fn slow_host_one_process_hears_github_out_for_a_run_nobody_drives() {
    let scene = Scene::new("ended-run");
    let world = Reviewed::new(&scene);
    let run = "synthetic-idle";
    let drafts = world.drafts(run);
    world.comment(&drafts[0], 21);
    world.hold(true);

    // Each returns while GitHub still holds its answer, its output captured to its end.
    std::thread::scope(|scope| {
        let views: Vec<_> = ["status", "results"]
            .iter()
            .cycle()
            .take(8)
            .map(|verb| {
                let mut view = world.command();
                view.args([verb, run]);
                scope.spawn(move || Ran::of(&view.output().expect("the binary starts")).exited(0))
            })
            .collect();
        for view in views {
            let seen = view.join().expect("a view");
            assert_eq!(
                seen.stdout.matches(FETCHING).count(),
                drafts.len(),
                "{}",
                seen.stdout
            );
        }
    });
    let asking = world.asking();
    assert_eq!(asking.len(), 1, "{asking:?}");
    let stat = std::fs::read_to_string(format!("/proc/{}/stat", asking[0])).expect("its state");
    let fields = stat.rsplit_once(") ").expect("a name").1;
    let fields: Vec<&str> = fields.split(' ').collect();
    assert_eq!(
        fields[3],
        asking[0].to_string(),
        "it leads no session of its own"
    );
    assert_eq!(fields[4], "0", "it has a terminal");
    // And so does a view whose output goes on to another program.
    let piped = world
        .command()
        .args(["status", run])
        .stdout(Stdio::piped())
        .spawn();
    let mut piped = piped.expect("the binary starts");
    let head = Command::new("head")
        .args(["-n", "1"])
        .stdin(piped.stdout.take().expect("its output"))
        .output();
    assert!(said(&head.expect("head starts")).0.starts_with(run));
    piped.wait().expect("the view");
    let document = world.view(&["results", run, "--json"]);
    let document: Value = serde_json::from_str(&document.stdout).expect("JSON");
    let nodes = document["nodes"].as_array().expect("nodes");
    let node = nodes
        .iter()
        .find(|node| node["comments_unanswered"] == true);
    as_the_golden_has_it(&document, node.expect("one"), 1);
    assert_eq!(world.asking(), asking);

    world.hold(false);
    until("what GitHub said is on the record", || {
        world.known(run, &drafts[0], 21).is_some()
    });
    until("the process ends", || world.asking().is_empty());
    // Ten views, and each draft was asked about once.
    assert_eq!(single_reads(&world.github), drafts.len());
    world.hold(true);
    world.clock.advance(6 * 60_000);
    let seen = world.view(&["status", run]);
    let line = seen.line(" review IC_21: pending (");
    assert!(line.ends_with("), as of 6 minutes ago"), "{line}");

    // That view left a process asking too, which its bound ends, and the record stands.
    assert_eq!(world.asking().len(), 1);
    let record = world.host.file(run, "review-comments.json");
    let held = std::fs::read(&record).expect("the record");
    world.clock.advance(60_000);
    until("its bound ends it", || world.asking().is_empty());
    assert!(std::fs::read(&record).expect("the record") == held);
    // So does one GitHub refuses: here, by not being there.
    let mut refused = world.command();
    refused.env("HOST_HISTORY_GITHUB", NOWHERE);
    refused.args(["status", run]);
    Ran::of(&refused.output().expect("the binary starts")).exited(0);
    until("a refused one ends", || world.asking().is_empty());
    assert!(std::fs::read(&record).expect("the record") == held);

    // And one whose run is gone ends with it, leaving nothing there.
    world.view(&["status", run]);
    assert_eq!(world.asking().len(), 1);
    std::fs::remove_dir_all(world.host.root.join("runs").join(run)).expect("the run is removed");
    until("it ends with the run", || world.asking().is_empty());
    assert!(!world.host.root.join("runs").join(run).exists());
    world.hold(false);
}

/// A program that links this crate, and answers no command line of its own by which a process
/// could be started, renders the same text: it waits no longer, and what GitHub says later is
/// on the run's record for its next render.
#[test]
fn slow_host_a_program_that_links_the_crate_hears_github_out_itself() {
    let scene = Scene::new("linked");
    let world = Reviewed::new(&scene);
    let run = "synthetic-idle";
    let drafts = world.drafts(run);
    world.comment(&drafts[0], 31);
    world.hold(true);
    // This process is that program, alone in it: nextest runs each journey in its own.
    for (name, value) in world.command().get_envs() {
        std::env::set_var(name, value.expect("a variable that is set"));
    }
    let root = world.host.root.join("runs");
    let rendered = || {
        let status = onepipeline::verbs::status(&root, Some(run)).expect("the run reads");
        onepipeline::verbs::render_status(&status)
    };
    let first = rendered();
    assert_eq!(first.matches(FETCHING).count(), drafts.len(), "{first}");
    assert!(world.asking().is_empty(), "a process was started");
    world.hold(false);
    until("what GitHub said is on the record", || {
        world.known(run, &drafts[0], 31).is_some()
    });
    let next = rendered();
    assert!(next.contains(" review IC_31: pending ("), "{next}");
}

/// Send `run`'s live driver one envelope of `commands`, and wait for its answer.
fn reply(mut over: Command, scene: &Scene, run: &str, commands: &Value) {
    let envelope = scene.dir.join("envelope.json");
    let text = json!({"version": 4, "author": "planner", "commands": commands}).to_string();
    std::fs::write(&envelope, text).expect("an envelope");
    let output = over
        .args(["reply", run])
        .stdin(std::fs::File::open(&envelope).expect("an envelope"))
        .output();
    Ran::of(&output.expect("the binary starts")).exited(0);
}

/// The whole of a file's lock, as another process holds it, until this is dropped.
struct HeldLock {
    _file: std::fs::File,
}

impl HeldLock {
    fn on(path: &Path) -> Self {
        std::fs::create_dir_all(path.parent().expect("a parent")).expect("a directory");
        let mut options = std::fs::OpenOptions::new();
        let file = options.create(true).truncate(false).write(true).open(path);
        let file = file.expect("a lock file");
        // SAFETY: the descriptor is this file's own, which outlives the call.
        let taken = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX) };
        assert_eq!(taken, 0, "{}", path.display());
        Self { _file: file }
    }
}

/// Run `arguments` against locks this process holds until the command says what it waits for,
/// and answer what it said and the wait its span record holds.
fn waiting(scene: &Scene, host: &Host, arguments: &[&str], locks: &[PathBuf], says: &str) -> f64 {
    let spans = scene.dir.join(format!("spans-{}", arguments[0]));
    std::fs::create_dir_all(&spans).expect("a directory");
    let held: Vec<HeldLock> = locks.iter().map(|lock| HeldLock::on(lock)).collect();
    let errors = scene.dir.join(format!("{}.stderr", arguments[0]));
    let child = host
        .command("onepipeline")
        .args(arguments)
        .env("ONEPIPELINE_PROFILE_SPANS", &spans)
        .stdout(Stdio::null())
        .stderr(std::fs::File::create(&errors).expect("a file"))
        .spawn();
    let mut child = Ended(child.expect("the binary starts"));
    until("the command names what it waits for", || {
        let said = std::fs::read_to_string(&errors).expect("what it said");
        let ended = child.0.try_wait().expect("the command");
        assert!(ended.is_none(), "it ended without waiting: {said}");
        said.contains(says)
    });
    drop(held);
    assert!(child.0.wait().expect("the command").success());
    let stem = locks[0]
        .file_stem()
        .expect("a name")
        .to_string_lossy()
        .into_owned();
    let record = std::fs::read_dir(&spans).expect("a record").next();
    let record = std::fs::read(record.expect("one").expect("one").path()).expect("a record");
    let record: Value = serde_json::from_slice(&record).expect("JSON");
    let wait = record["spans"].as_array().expect("spans").iter();
    let wait = wait.filter(|span| span["name"] == format!("wait:lock:{stem}"));
    wait.map(|span| span["wall_ms"].as_f64().expect("a length"))
        .sum()
}

/// A `next` and a `status` that meet a lock another process holds say which while they wait,
/// and leave the wait in their span records.
#[test]
fn held_lock_is_named_and_the_wait_recorded() {
    let scene = Scene::new("held-lock");
    let host = Host::generate(&scene, &[]);
    let run = "synthetic-live-0";
    let queue = host.file(run, "channel/.lock/surfaces.lock");
    let names = format!("waiting for the lock {}", queue.display());
    let waited = waiting(&scene, &host, &["next", run], &[queue], &names);
    assert!(waited >= 500.0, "next waited {waited} ms");

    // A first read leaves each repository's lock file where onevcs keeps it.
    host.run(&["status", run]).exited(0);
    let found = Command::new("find")
        .arg(host.root.join("vcs"))
        .args(["-name", "onevcs-reads.lock"])
        .output();
    let (found, _) = said(&found.expect("find starts"));
    let locks: Vec<PathBuf> = found.lines().map(PathBuf::from).collect();
    assert!(!locks.is_empty(), "onevcs took no read lock");
    let names = "waiting to read github.com/synthetic/";
    let waited = waiting(&scene, &host, &["status", run], &locks, names);
    assert!(waited > 0.0, "status recorded no wait");
}
