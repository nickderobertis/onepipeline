//! What this build links, held to what its own manifest already permits.
//!
//! Three times now a release has shipped a `Cargo.lock` resolving a sibling
//! engine older than `Cargo.toml`'s requirement allowed, and each time a reader
//! met the requirement, concluded the fix was adopted, and acted on a binary
//! that had never contained it. `scripts/linked-engines.sh` is the mechanism
//! that ends that: `just engines-current` fails when the lock is behind, and
//! `just linked-engines` composes the line a release's own notes carry.
//!
//! # Why these drive the script rather than read it
//!
//! The script *is* the deliverable — a per-change workflow and a release job
//! both reach it through a recipe — so what has to be proven is its exit code and
//! its output, and it is run here exactly as they run it. What is substituted
//! is one collaborator: the crates.io sparse index, which decides what a
//! requirement permits *today* and cannot be asked that offline. `--index`
//! takes a directory in the registry's own layout, so these serve a real index
//! tree rather than intercepting anything inside the script.
//!
//! The manifest and lock come from **this repository**; held-back scenarios
//! explicitly relax the testing crate's exact pin to admit newer candidates. That
//! is what makes a green run here evidence about this tree: the requirements
//! parsed are the real pin block, the resolutions compared are the real ones,
//! and the count each engine resolves at is this build's own.
//!
//! # The second question this asks
//!
//! Not only which release each engine resolves to, but **how many**. A currency
//! check reads each copy of a split engine separately and finds every one of
//! them current, so nothing else here can see a graph carrying two.
//!
//! # The third answer
//!
//! *Held back* is neither current nor behind. A newer release can require a
//! sibling engine outside the window this manifest states for it — the real
//! `onevcs-testing` 0.5.7 requires `onevcs ^0.20.0` under `onevcs = "0.19.2"` —
//! and the `cargo update` that takes it puts that sibling in the graph twice,
//! which is what the second question refuses. A check that printed that update
//! as the fix would print one its own next run rejects, and a check red on
//! every branch is one nobody reads. So the index records here carry each
//! release's `deps`, as the real ones do, and the held-back case is driven
//! beside the behind and the twice ones.
//!
//! # What this cannot say
//!
//! Only that the lock is behind, never what is in the gap. A floor that matters
//! is still written down by hand, beside
//! `the_linked_oneagentgraph_produces_the_whole_turn_this_crate_relays` in
//! `src/agentgraph.rs` — which is what the check's own refusal tells its reader
//! to do.

use std::ffi::OsStr;
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::thread;

/// The repository root. `CARGO_MANIFEST_DIR` is the crate root, which here is
/// the repo root — the directory both the recipe and the workflows run from.
fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

/// The engines the check reports on, in the order it reports them.
///
/// A second copy of the script's own `SIBLINGS`, and gated against it by
/// [`the_engines_this_suite_expects_are_the_engines_the_check_reports_on`]:
/// every other test here asserts that what it expects is present, which on its
/// own would say nothing about an engine added to the script and to nothing
/// else.
const SIBLINGS: [&str; 10] = [
    "oneagentgraph",
    "onevcs",
    "onevcs-testing",
    "onejudge",
    "oneharness-core",
    "onetaskgraph-core",
    "onetaskgraph-plugin-api",
    "onetaskgraph-local-md",
    "onemessagebus",
    "onebudgetspec-core",
];

/// The path of the script both recipes run.
const SCRIPT: &str = "scripts/linked-engines.sh";

/// The list the script itself reports on, read out of the script.
fn siblings_the_script_reports() -> Vec<String> {
    let script = fs::read_to_string(repo_root().join(SCRIPT)).expect("the check's own source");
    let line = script
        .lines()
        .find(|line| line.starts_with("SIBLINGS=("))
        .expect("the check names the engines it reports on in one array");
    line.trim_start_matches("SIBLINGS=(")
        .trim_end_matches(')')
        .split_whitespace()
        .map(str::to_string)
        .collect()
}

/// Every version of one package this build's own `Cargo.lock` resolves.
///
/// Read from the lock rather than written down, because a fixture index has to
/// serve at least what the lock holds for "current" to mean anything — and a
/// version copied here would make these tests pass over a lock that had moved.
fn linked(name: &str) -> Vec<String> {
    let found = resolved(&repo_root().join("Cargo.lock"), name);
    assert!(!found.is_empty(), "this build links `{name}`");
    found
}

/// Every version of one package a lockfile resolves — this build's, or one a
/// fixture workspace's `cargo` wrote.
fn resolved(lock: &Path, name: &str) -> Vec<String> {
    let lock = fs::read_to_string(lock).expect("a lockfile");
    let mut lines = lock.lines().peekable();
    let mut found = Vec::new();
    while let Some(line) = lines.next() {
        if line != format!("name = \"{name}\"") {
            continue;
        }
        let version = lines
            .peek()
            .and_then(|next| next.strip_prefix("version = \""))
            .and_then(|rest| rest.strip_suffix('"'))
            .unwrap_or_else(|| panic!("the lock's `{name}` entry is followed by its version"));
        found.push(version.to_string());
    }
    found
}

/// A release inside the window the lock's own requirement admits and past the
/// version it resolves: the lock's `major.minor`, at patch `100`.
///
/// Derived rather than written, because a version copied here is a copy of the
/// caret it has to fall inside: `0.12.100` went on reading as "newer" after the
/// `oneharness-core` floor moved to `0.13`, and a check reporting on a release
/// the requirement excludes is right to say nothing about it. Pre-1.0 the minor
/// is the breaking position, so a patch past the linked one is always admitted.
fn a_release_past(name: &str) -> String {
    a_release_past_at(name, 100)
}

/// A release past the version the lock resolves, at `patch`, inside the same
/// minor and so inside the caret its requirement states.
///
/// The general form of [`a_release_past`], for the held-back fixtures below:
/// each of those needs three releases in one minor — one under the admissible
/// one, the admissible one, and one above it that a requirement holds back — and
/// the order between them is the whole of what the check is being asked about.
/// Derived rather than written for the reason [`a_release_past`] states.
fn a_release_past_at(name: &str, patch: u64) -> String {
    let linked = &linked(name)[0];
    let (major_minor, _) = linked
        .rsplit_once('.')
        .unwrap_or_else(|| panic!("the lock's `{name}` version has three components: {linked}"));
    format!("{major_minor}.{patch}")
}

/// A release past the version the lock resolves that its own requirement does
/// **not** admit: the next minor at patch `0`, minor being the breaking
/// position pre-1.0.
///
/// Derived for the reason [`a_release_past`] is. `0.4.0` was written down as the
/// release outside `^0.3.0`; when the `oneagentgraph` floor moved to `0.4` it
/// became the linked version itself, and a fixture serving the linked version
/// serves nothing the check could wrongly take.
fn a_release_outside(name: &str) -> String {
    let linked = &linked(name)[0];
    let mut parts = linked.splitn(3, '.');
    let (Some(major), Some(minor), Some(_)) = (parts.next(), parts.next(), parts.next()) else {
        panic!("the lock's `{name}` version has three components: {linked}");
    };
    let minor: u64 = minor
        .parse()
        .unwrap_or_else(|_| panic!("the lock's `{name}` minor is a number: {linked}"));
    format!("{major}.{}.0", minor + 1)
}

/// The requirement `[workspace.dependencies]` states for one engine.
///
/// Read from the manifest for the reason [`linked`] reads the lock: written
/// down here it would be a second copy of a pin, and the assertions that quote
/// it would go on passing over a manifest that had moved.
fn required(name: &str) -> String {
    let manifest = fs::read_to_string(repo_root().join("Cargo.toml")).expect("this build's pins");
    manifest
        .lines()
        .skip_while(|line| *line != "[workspace.dependencies]")
        .skip(1)
        .take_while(|line| !line.starts_with('['))
        .find_map(|line| line.strip_prefix(&format!("{name} = \"")))
        .and_then(|rest| rest.strip_suffix('"'))
        .unwrap_or_else(|| panic!("`{name}` is pinned in [workspace.dependencies]"))
        .to_string()
}

/// Where the crates.io sparse index files one crate. The registry's own prefix
/// rule has shorter forms for one-, two- and three-character names; the script
/// implements only this one, because no engine it reports on is that short.
fn index_path(name: &str) -> String {
    format!("{}/{}/{name}", &name[0..2], &name[2..4])
}

// llmlint: ignore-block[contracts_have_one_source_or_a_drift_gate] the records
// written below restate cargo's sparse-index format because that is what a
// fixture standing in for the registry is; the one source is the registry-index
// reference cargo publishes, and the drift gate is the registry itself —
// `.github/workflows/engine-currency.yml` runs the same script over the live index
// on every pull request and a member renamed there is refused by name. The
// sibling edges in `requires_admitted` are the real graph's, at requirements
// synthesized from this manifest so the fixture admits what the lock links
// whatever the pins say; the registry's actual entries are read by that live run,
// not reconciled against this copy.
/// What one release requires of one crate, as its index record states it:
/// `(name, req, kind)`, the three members of a `deps` entry the check reads.
type Requirement<'a> = (&'a str, &'a str, &'a str);

/// One sparse-index record, shaped the way crates.io actually shapes one.
///
/// The populated `deps` array is the fixture, not decoration around it: a real
/// record embeds one `"name"` per dependency, so a reader that counts that
/// string across the whole line sees the field many times over, and one that
/// takes the first match sees a dependency's name where the crate's belongs.
/// Written `"deps":[]`, as every fixture here once was, this suite proves a
/// shape the registry never serves.
///
/// The nesting is the real one too — an array of objects, an object of arrays,
/// a `null`, and a string carrying a crate name — because each is a place the
/// record's own members could be read out of. The first entry is a crate
/// outside `SIBLINGS`, at a requirement no manifest here states, because a
/// reader that took every entry for a sibling's would hold every release back
/// on it. `requires` are the sibling entries: what the release states it needs
/// of the other engines, which is what decides whether this manifest admits it.
///
/// And it is a record **cargo itself resolves against**: the feature named here
/// enables the optional entry, as a real one would, because
/// [`workspace_resolving_against`] hands this same index to the real `cargo`
/// as a local registry and a record cargo calls invalid would stop that.
fn index_record(name: &str, version: &str, yanked: bool, requires: &[Requirement]) -> String {
    let siblings: String = requires
        .iter()
        .map(|(dep, req, kind)| {
            format!(
                ",{{\"name\":\"{dep}\",\"req\":\"{req}\",\"features\":[],\"optional\":false,\
                 \"default_features\":true,\"target\":null,\"kind\":\"{kind}\"}}"
            )
        })
        .collect();
    format!(
        "{{\"name\":\"{name}\",\"vers\":\"{version}\",\"deps\":[\
         {{\"name\":\"serde\",\"req\":\"^1.0.219\",\"features\":[\"derive\"],\"optional\":true,\
         \"default_features\":true,\"target\":\"cfg(windows)\",\"kind\":\"normal\"}}{siblings}],\
         \"cksum\":\"0\",\
         \"features\":{{\"test-doubles\":[\"dep:serde\"]}},\"yanked\":{yanked},\
         \"rust_version\":\"1.88\",\"pubtime\":\"2026-08-23T05:22:32Z\"}}\n"
    )
}

/// Sibling requirements a fixture record of `name` carries, admitted by this
/// manifest by construction: each is the caret of the requirement the manifest
/// itself states for that engine, so the record stays admissible whatever the
/// pins say when this runs. The *edges* are the real graph's — the turn engine
/// requires the harness core and the verdict vocabulary, the verdict vocabulary
/// requires the harness core, the test-support crate requires the engine it
/// doubles — but the requirements are synthesized, not the registry's.
///
/// The store's family requires itself exactly, as its own lock-step releases do,
/// so those edges carry the manifest's `=` pin as written rather than a caret of it.
///
/// The one `dev` entry is the real graph's too — `oneagentgraph` requires
/// `onevcs` as a dev-dependency, at a window this manifest does not admit — and
/// it is here because it is the entry a reader gets wrong first: cargo never
/// resolves a dependency's dev-dependencies, so counting it would hold every
/// `oneagentgraph` release back on a requirement no build ever meets.
fn requires_admitted(name: &str) -> Vec<(String, String, &'static str)> {
    let caret = |dep: &str| (dep.to_string(), format!("^{}", required(dep)), "normal");
    let exact = |dep: &str| (dep.to_string(), required(dep), "normal");
    match name {
        "oneagentgraph" => vec![
            caret("oneharness-core"),
            caret("onejudge"),
            ("onevcs".to_string(), "^0.1.0".to_string(), "dev"),
        ],
        "onejudge" => vec![caret("oneharness-core"), caret("onemessagebus")],
        "onevcs" => vec![caret("onemessagebus")],
        "onevcs-testing" => vec![caret("onevcs")],
        "onetaskgraph-core" => vec![
            exact("onetaskgraph-plugin-api"),
            exact("onetaskgraph-local-md"),
        ],
        "onetaskgraph-local-md" => vec![exact("onetaskgraph-plugin-api")],
        _ => Vec::new(),
    }
}

// llmlint: ignore-end[contracts_have_one_source_or_a_drift_gate]

/// A release a fixture index serves beyond what the lock links.
struct Served {
    name: &'static str,
    version: String,
    yanked: bool,
    /// What it requires of the other engines; `None` for what the real graph
    /// requires today, which this manifest admits.
    requires: Option<&'static [Requirement<'static>]>,
}

/// A release of `name` at `version`, requiring what the real graph requires.
fn served(name: &'static str, version: &str) -> Served {
    Served {
        name,
        version: version.to_string(),
        yanked: false,
        requires: None,
    }
}

impl Served {
    fn yanked(self) -> Self {
        Self {
            yanked: true,
            ..self
        }
    }

    /// The same release, stating its own requirements on the siblings.
    fn requiring(self, requires: &'static [Requirement<'static>]) -> Self {
        Self {
            requires: Some(requires),
            ..self
        }
    }
}

/// A sparse-index tree that serves every version this build links, plus
/// `extra`.
///
/// Returned as a path **relative** to the repository root: the script is run
/// from there, and a relative path is one no shell has to translate on the
/// Windows leg of the gate.
fn index_serving(case: &str, extra: &[Served]) -> String {
    let relative = format!("target/linked-engines/{case}");
    let root = repo_root().join(&relative);
    let _ = fs::remove_dir_all(&root);

    for name in SIBLINGS {
        let today = requires_admitted(name);
        let today: Vec<Requirement> = today
            .iter()
            .map(|(dep, req, kind)| (dep.as_str(), req.as_str(), *kind))
            .collect();
        let file = root.join(index_path(name));
        fs::create_dir_all(file.parent().expect("an index entry has a directory"))
            .expect("a fixture index directory");
        let mut body: String = linked(name)
            .iter()
            .map(|version| index_record(name, version, false, &today))
            .collect();
        for release in extra.iter().filter(|release| release.name == name) {
            body.push_str(&index_record(
                name,
                &release.version,
                release.yanked,
                release.requires.unwrap_or(&today),
            ));
        }
        fs::write(&file, body).expect("a fixture index entry");
    }
    relative
}

/// Admit newer testing releases so held-back scenarios reach their sibling
/// requirements even when production pins the test-support crate exactly.
fn manifest_admitting_newer_testing_releases(index: &str) -> String {
    let manifest = format!("{index}/Cargo.toml");
    let production =
        fs::read_to_string(repo_root().join("Cargo.toml")).expect("workspace manifest");
    fs::write(
        repo_root().join(&manifest),
        production.replace(
            &format!("onevcs-testing = \"{}\"", required("onevcs-testing")),
            &format!("onevcs-testing = \"{}\"", linked("onevcs-testing")[0]),
        ),
    )
    .expect("fixture manifest admitting newer testing releases");
    manifest
}

/// Whether a candidate is a file this host would actually start — which on Unix
/// is the executable bit and not mere presence, because a `bash` on the `PATH`
/// without it is a file `execvp` skips.
fn runnable(candidate: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::metadata(candidate)
            .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
    }
    #[cfg(not(unix))]
    {
        candidate.is_file()
    }
}

/// Where `bash` resolves on one `PATH`, given the directory Windows keeps its
/// own copy in.
///
/// `Command::new("bash")` is not this. Rust spawns through `CreateProcess`,
/// whose search reaches the system directory *before* `PATH`, and the
/// `bash.exe` Windows keeps there is not a shell at all — it is the WSL
/// launcher, which on a host with no distribution installed writes "Windows
/// Subsystem for Linux has no installed distributions." to stdout and exits 1.
/// Every assertion here reads an exit code and a stream, so that program
/// answering instead of the script turns each one into a report about a shell
/// that never opened the file. That is what `cross (windows-latest)` reported.
///
/// Skipping the Windows directory is not a preference between two shells:
/// Windows ships no POSIX shell there, so nothing skipped is a candidate. It
/// costs nothing anywhere else, where `SystemRoot` is unset and no directory is
/// dropped. Both spellings are tried in every directory because a bare name
/// never names a program on Windows.
///
/// The `PATH` and the Windows directory are parameters rather than read here so
/// that the case only Windows produces is driven on every platform.
fn bash_on(path: &OsStr, system_root: Option<&OsStr>) -> Option<PathBuf> {
    let windows_dir = system_root.map(|root| root.to_string_lossy().to_lowercase());
    std::env::split_paths(path)
        .filter(|dir| {
            windows_dir.as_ref().is_none_or(|root| {
                !dir.to_string_lossy()
                    .to_lowercase()
                    .starts_with(root.as_str())
            })
        })
        .flat_map(|dir| {
            ["", ".exe"]
                .into_iter()
                .map(move |ext| dir.join(format!("bash{ext}")))
        })
        .find(|candidate| runnable(candidate))
}

/// The `bash` this host runs the check's shell scripts with.
///
/// Refuses by name rather than falling back to the bare `"bash"`: that
/// fallback is exactly the lookup this exists to avoid, and a suite that
/// silently took it would report the WSL launcher's exit code as the script's.
fn bash() -> PathBuf {
    bash_on(
        &std::env::var_os("PATH").unwrap_or_default(),
        std::env::var_os("SystemRoot").as_deref(),
    )
    .expect(
        "a bash on PATH outside the Windows system directory, which is what runs this \
         repository's shell scripts",
    )
}

/// The script, run the way `just engines-current` and `just linked-engines` run
/// it: from the repository root, over this repository's real manifest and lock.
fn linked_engines(args: &[&str]) -> Output {
    Command::new(bash())
        .arg("scripts/linked-engines.sh")
        .args(args)
        .current_dir(repo_root())
        .output()
        .expect("bash runs scripts/linked-engines.sh")
}

/// A recipe, run the way the release job and the engine-currency workflow run
/// it —
/// through `just`, with the registry named by `ONEPIPELINE_CRATES_INDEX`, which
/// is the override a caller with no option to pass has.
fn recipe(name: &str, index: &str) -> Output {
    Command::new("just")
        .arg(name)
        .env("ONEPIPELINE_CRATES_INDEX", index)
        .current_dir(repo_root())
        .output()
        .expect("just runs this repository's recipes")
}

/// Everything the run said, so an assertion's failure names the whole report
/// rather than the half it looked in.
fn said(output: &Output) -> String {
    format!(
        "exit {:?}\n--- stdout ---\n{}\n--- stderr ---\n{}",
        output.status.code(),
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    )
}

/// A lock holding nothing back passes, and says what it holds.
///
/// The index here serves three newer `oneagentgraph` releases that are *not*
/// candidates — one yanked, one outside the window the requirement admits, one
/// a prerelease — so a check that took the highest number it saw would fail this
/// rather than pass it.
#[test]
fn the_currency_check_passes_when_every_engine_is_the_newest_its_requirement_permits() {
    let past = a_release_past("oneagentgraph");
    let index = index_serving(
        "current",
        &[
            served("oneagentgraph", &past).yanked(),
            served("oneagentgraph", &a_release_outside("oneagentgraph")),
            served("oneagentgraph", &format!("{past}-rc.1")),
        ],
    );
    let run = linked_engines(&["--index", &index]);
    assert!(
        run.status.success(),
        "a lock resolving the newest release each requirement permits is current, but the \
         check refused it:\n{}",
        said(&run)
    );
    let report = String::from_utf8_lossy(&run.stdout);
    for name in SIBLINGS {
        let version = &linked(name)[0];
        assert!(
            report.contains(&format!("{name} {version}")),
            "the check passed without saying what it found for `{name}`, so a green run is \
             not evidence about this engine:\n{}",
            said(&run)
        );
    }
}

/// A lock behind what the manifest permits is refused, engine by engine, with
/// the command that fixes each — and with the place a floor gets written down.
#[test]
fn the_currency_check_names_every_engine_the_lock_holds_behind_its_own_requirement() {
    let stale_graph = &linked("oneagentgraph")[0];
    let stale_harness = &linked("oneharness-core")[0];
    let newer_graph = a_release_past("oneagentgraph");
    let newer_harness = a_release_past("oneharness-core");
    let index = index_serving(
        "stale",
        &[
            served("oneagentgraph", &newer_graph),
            served("oneharness-core", &newer_harness),
        ],
    );

    let run = linked_engines(&["--index", &index]);
    assert_eq!(
        run.status.code(),
        Some(1),
        "a lock two engines behind what the manifest permits has to fail the check:\n{}",
        said(&run)
    );
    let report = String::from_utf8_lossy(&run.stderr);
    assert!(
        report.contains(&format!(
            "oneagentgraph: links {stale_graph}, but its requirement already permits \
             {newer_graph}"
        )),
        "the refusal does not name what oneagentgraph resolves and what it could:\n{}",
        said(&run)
    );
    assert!(
        report.contains(&format!("cargo update -p oneagentgraph@{stale_graph}")),
        "the refusal does not carry the update that fixes oneagentgraph:\n{}",
        said(&run)
    );
    // The engine this repository names only as a dev-dependency, and the one the
    // split above was found in: a check that reported on the crates this build
    // publishes alone would drop exactly it.
    assert!(
        report.contains(&format!(
            "oneharness-core: links {stale_harness}, but its requirement already permits \
             {newer_harness}"
        )),
        "the refusal skipped the engine this workspace links only for its doubles, which is \
         the one a generic check is most likely to drop:\n{}",
        said(&run)
    );
    assert!(
        report.contains(&format!("cargo update -p oneharness-core@{stale_harness}")),
        "the refusal names an `oneharness-core` spec that is not qualified by the copy it \
         means, so running it names a version rather than the one the lock holds:\n{}",
        said(&run)
    );
    assert!(
        report.contains("the_linked_oneagentgraph_produces_the_whole_turn_this_crate_relays"),
        "the refusal does not send its reader to where this repository records *why* a floor \
         matters, which is the half a generic check cannot express:\n{}",
        said(&run)
    );
}

/// The qualified spec the refusal prints is one `cargo` accepts — in both
/// spellings it prints — and the pinned spelling, performed, leaves the engine
/// resolving at exactly the release it names.
///
/// Driven against the real workspace and the real `cargo`, because the claim is
/// about that program's package-id grammar and its `--precise` semantics rather
/// than about this repository's output. Advice nobody can run is advice this
/// check does not give. The `--precise` spelling is pinned to the copy already
/// linked, which is the one release an offline run can resolve to; what is held
/// is that cargo, given that spelling, moves the engine to the named release and
/// nothing else — which is what makes the remedy in the mixed case do what its
/// line says, where the bare spec would take the held-back release above it.
#[test]
fn the_update_spec_this_check_prints_is_one_cargo_accepts() {
    let copies = linked("oneharness-core");
    let qualified = Command::new(env!("CARGO"))
        .args([
            "update",
            "--dry-run",
            "--offline",
            "-p",
            &format!("oneharness-core@{}", copies[0]),
        ])
        .current_dir(repo_root())
        .output()
        .expect("cargo runs an update dry run");
    assert!(
        qualified.status.success(),
        "cargo refused the qualified spec this check prints, so its advice does not run:\n{}",
        said(&qualified)
    );
    let precise = Command::new(env!("CARGO"))
        .args([
            "update",
            "--dry-run",
            "--offline",
            "-p",
            &format!("oneharness-core@{}", copies[0]),
            "--precise",
            &copies[0],
        ])
        .current_dir(repo_root())
        .output()
        .expect("cargo runs an update dry run");
    assert!(
        precise.status.success(),
        "cargo refused the `--precise` spelling this check prints for an engine behind an \
         admissible release under a held-back one, so that advice does not run:\n{}",
        said(&precise)
    );
    // Performed as printed, the remedy leaves the engine at the release named:
    // cargo reports every package it would move, and the one this pinned is
    // not among them, nor is any sibling added beside it.
    let performed = String::from_utf8_lossy(&precise.stderr);
    assert!(
        !performed.contains("Updating oneharness-core")
            && !performed.contains("Downgrading oneharness-core")
            && !performed.contains("Adding "),
        "pinned to a release by `--precise`, cargo would still have moved the engine or \
         added a package, so the remedy does not leave the lock where its line says:\n{}",
        said(&precise)
    );
}

/// A newer release this manifest's own requirement holds back is reported, and
/// is not a finding.
///
/// The tree here is the real one's shape: the newest `onevcs-testing` requires
/// an `onevcs` the pin beside it admits no version of. Taking it would resolve
/// `onevcs` twice — the state
/// [`the_check_refuses_a_lock_that_resolves_one_engine_at_two_versions`] refuses
/// — so there is no `cargo update` to print, and the check says so on its own
/// line rather than failing on a fix its next run rejects.
#[test]
fn a_release_held_back_by_this_manifests_own_requirement_is_reported_and_is_not_a_finding() {
    let linked_testing = &linked("onevcs-testing")[0];
    let pinned_vcs = required("onevcs");
    let older_held = a_release_past_at("onevcs-testing", 99);
    let newest_held = a_release_past_at("onevcs-testing", 100);
    // Two releases held back, so the line names the newest of them; and the
    // one holding the older back is a `build` requirement, which cargo does
    // resolve for a dependency and which holds back exactly as `normal` does.
    let index = index_serving(
        "held-back",
        &[
            served("onevcs-testing", &older_held).requiring(&[("onevcs", "^0.98.0", "build")]),
            served("onevcs-testing", &newest_held).requiring(&[("onevcs", "^0.99.0", "normal")]),
        ],
    );

    let manifest = manifest_admitting_newer_testing_releases(&index);
    let run = linked_engines(&["--manifest", &manifest, "--index", &index]);
    assert!(
        run.status.success(),
        "a release only a requirement move can take is not one the lock is behind, but the \
         check failed on it — and the fix it would print splits the graph:\n{}",
        said(&run)
    );
    let report = String::from_utf8_lossy(&run.stdout);
    assert!(
        report.contains(&format!(
            "onevcs-testing: links {linked_testing}, the newest its requirement permits that \
             this manifest admits; {newest_held} is held back by onevcs = \"{pinned_vcs}\" \
             ({newest_held} requires onevcs ^0.99.0)"
        )),
        "the check passed without naming the release held back, the requirement of this \
         manifest holding it, and what the release itself requires — which is the whole of \
         what a reader needs to decide whether to move the pin:\n{}",
        said(&run)
    );
    assert!(
        !report.contains(&older_held),
        "the check named a held-back release below the newest one, which is not the release \
         a reader moving the pin would take:\n{}",
        said(&run)
    );
    assert!(
        !report.contains("fix:") && !String::from_utf8_lossy(&run.stderr).contains("fix:"),
        "the check printed a fix for a release nothing but a requirement move can take, so a \
         reader who runs it resolves a sibling twice:\n{}",
        said(&run)
    );
    assert!(
        report.contains("linked engines are current"),
        "the check passed without saying the lock is current, so a green run is not evidence \
         about it:\n{}",
        said(&run)
    );
}

/// A `dev` requirement holds nothing back.
///
/// Cargo never resolves a dependency's own dev-dependencies, and the real
/// `oneagentgraph` requires `onevcs` as one at a window this manifest does not
/// admit. Read as a requirement, it would hold every `oneagentgraph` release
/// back on a version no build ever needs — and the lock could never be behind
/// that engine again. So a release whose only inadmissible requirement is `dev`
/// is one the lock is plainly behind.
#[test]
fn a_dev_requirement_of_a_newer_release_holds_nothing_back() {
    let stale_graph = &linked("oneagentgraph")[0];
    let newer_graph = a_release_past("oneagentgraph");
    let index = index_serving(
        "dev-requirement",
        &[served("oneagentgraph", &newer_graph).requiring(&[("onevcs", "^0.1.0", "dev")])],
    );
    let run = linked_engines(&["--index", &index]);
    assert_eq!(
        run.status.code(),
        Some(1),
        "a release whose only requirement outside this manifest's windows is a \
         dev-dependency is one the lock can take, so a lock behind it has to fail:\n{}",
        said(&run)
    );
    assert!(
        String::from_utf8_lossy(&run.stderr)
            .contains(&format!("cargo update -p oneagentgraph@{stale_graph}")),
        "the refusal does not carry the update, so the dev requirement was read as holding \
         the release back:\n{}",
        said(&run)
    );
}

/// Where a lock is behind an admissible release **and** a held-back one sits
/// above it, the remedy the refusal prints resolves to the release it named.
///
/// A bare `cargo update -p` resolves the newest release the requirement
/// permits — the held-back one — and adds the second sibling copy it needs;
/// the real `onevcs-testing` dry run answers exactly that with `Adding onevcs
/// v0.20.0`. The contract's own spelling therefore does not do what the line
/// says in this case, and the planner ruled the property over the spelling: the
/// remedy, run, moves the lock to the release the check named and leaves one
/// copy of every sibling. `--precise <admitted>` is that remedy, and the refusal
/// says why it is spelled so. This case cannot arise against today's registry,
/// so this index is the only place it is held.
#[test]
fn the_fix_for_a_lock_behind_an_admissible_release_stops_short_of_the_held_back_one() {
    let stale_testing = &linked("onevcs-testing")[0];
    let pinned_vcs = required("onevcs");
    let admissible = a_release_past_at("onevcs-testing", 100);
    let held_back = a_release_past_at("onevcs-testing", 101);
    let index = index_serving(
        "behind-under-held-back",
        &[
            served("onevcs-testing", &admissible),
            served("onevcs-testing", &held_back).requiring(&[("onevcs", "^0.99.0", "normal")]),
        ],
    );
    let manifest = manifest_admitting_newer_testing_releases(&index);
    let run = linked_engines(&["--manifest", &manifest, "--index", &index]);
    assert_eq!(
        run.status.code(),
        Some(1),
        "the lock is behind a release this manifest admits, whatever sits above it:\n{}",
        said(&run)
    );
    let report = String::from_utf8_lossy(&run.stderr);
    assert!(
        report.contains(&format!(
            "onevcs-testing: links {stale_testing}, but its requirement already permits \
             {admissible}"
        )),
        "the refusal names a release other than the newest one this manifest admits:\n{}",
        said(&run)
    );
    // What the remedy resolves to is read off the line itself: the spec names
    // the copy the lock holds, and `--precise` names the release the refusal
    // just called admissible — nothing above it.
    let fix = report
        .lines()
        .find_map(|line| line.trim().strip_prefix("fix: "))
        .unwrap_or_else(|| panic!("the refusal carries no fix line:\n{}", said(&run)));
    assert_eq!(
        fix,
        format!("cargo update -p onevcs-testing@{stale_testing} --precise {admissible}"),
        "the remedy does not resolve to the admissible release the refusal named: run as \
         printed it would take the held-back one and resolve `onevcs` twice:\n{}",
        said(&run)
    );
    assert!(
        report.contains(&format!(
            "({held_back} is held back by onevcs = \"{pinned_vcs}\": {held_back} requires \
             onevcs ^0.99.0)"
        )),
        "the refusal does not say why the fix stops short of the newest release:\n{}",
        said(&run)
    );
    // The stdout line is for an engine that is otherwise current, which this
    // one is not: it would say the lock links the newest release admitted.
    assert!(
        !String::from_utf8_lossy(&run.stdout).contains("the newest its requirement permits"),
        "the check called a behind engine the newest this manifest admits:\n{}",
        said(&run)
    );
}

/// A held-back release below the newest one this manifest admits is not news.
///
/// It is a release the manifest already moved past — taking the admissible one
/// above it is the fix, and it carries no `--precise`, because a bare update
/// resolves to that release and nothing splits. Reporting it would send a reader
/// to move a pin nothing is waiting on.
#[test]
fn a_held_back_release_below_the_newest_admitted_one_is_not_reported() {
    let stale_testing = &linked("onevcs-testing")[0];
    let held_back = a_release_past_at("onevcs-testing", 99);
    let admissible = a_release_past_at("onevcs-testing", 100);
    let index = index_serving(
        "held-back-below-admitted",
        &[
            served("onevcs-testing", &held_back).requiring(&[("onevcs", "^0.99.0", "normal")]),
            served("onevcs-testing", &admissible),
        ],
    );
    let manifest = manifest_admitting_newer_testing_releases(&index);
    let run = linked_engines(&["--manifest", &manifest, "--index", &index]);
    assert_eq!(
        run.status.code(),
        Some(1),
        "the lock is behind a release this manifest admits:\n{}",
        said(&run)
    );
    let report = String::from_utf8_lossy(&run.stderr);
    assert!(
        report.contains(&format!(
            "fix: cargo update -p onevcs-testing@{stale_testing}\n"
        )),
        "the fix carries a `--precise` the bare update does not need, or names a release \
         other than the admissible one:\n{}",
        said(&run)
    );
    assert!(
        !report.contains("held back")
            && !String::from_utf8_lossy(&run.stdout).contains("held back"),
        "the check reported a held-back release the manifest has already moved past:\n{}",
        said(&run)
    );
}

/// A `deps` entry naming a crate outside `SIBLINGS` is skipped whole, whatever
/// shape its other members are in.
///
/// The registry's records carry every dependency, most of them crates this
/// check has no requirement about, and a reader that refused a record over a
/// member it was never going to consult would refuse the live index over a
/// crate nobody here links. Only the name is read of such an entry, and only to
/// learn it is not a sibling's.
#[test]
fn an_entry_naming_a_crate_outside_the_siblings_is_skipped_whatever_its_shape() {
    let fixture = tree("foreign-dep-shape", &REQUIREMENT_SHAPES);
    let entry = repo_root()
        .join(&fixture.index)
        .join(index_path("oneagentgraph"));
    let served = fs::read_to_string(&entry).expect("the fixture index entry");
    fs::write(
        &entry,
        format!(
            "{served}{{\"name\":\"oneagentgraph\",\"vers\":\"2.9.9\",\"deps\":[{{\"name\":\"serde\",\
             \"req\":5,\"kind\":7,\"req\":null}}],\"yanked\":false}}\n"
        ),
    )
    .expect("one more record in it");
    let run = linked_engines(&fixture.args());
    assert_eq!(
        run.status.code(),
        Some(1),
        "a release whose only odd entry names a crate this check has no requirement about is \
         a release the lock is plainly behind:\n{}",
        said(&run)
    );
    assert!(
        String::from_utf8_lossy(&run.stderr).contains("cargo update -p oneagentgraph@2.4.0"),
        "the refusal does not carry the update, so the foreign entry was read rather than \
         skipped:\n{}",
        said(&run)
    );
}

/// A renamed sibling requirement is read by the crate it names, not the alias.
///
/// Cargo's index spells a renamed dependency with `name` as the alias the
/// requiring crate uses and `package` as the crate it actually requires. Read
/// by `name` alone, a sibling required under another name is skipped as
/// foreign, and a release it holds back is reported as one the lock is behind —
/// with a fix that splits the graph.
#[test]
fn a_renamed_sibling_requirement_is_read_by_the_crate_it_names() {
    let fixture = tree("renamed-dep", &REQUIREMENT_SHAPES);
    let entry = repo_root()
        .join(&fixture.index)
        .join(index_path("oneagentgraph"));
    let served = fs::read_to_string(&entry).expect("the fixture index entry");
    fs::write(
        &entry,
        format!(
            "{served}{{\"name\":\"oneagentgraph\",\"vers\":\"2.9.9\",\"deps\":[{{\"name\":\"judge\",\
             \"package\":\"onejudge\",\"req\":\"^9.0.0\",\"kind\":\"normal\",\"optional\":false,\
             \"target\":null}}],\"yanked\":false}}\n"
        ),
    )
    .expect("one more record in it");
    let run = linked_engines(&fixture.args());
    assert!(
        run.status.success(),
        "a release requiring a sibling under another name, at a window the manifest admits \
         nothing of, is held back — but it was read as foreign and the lock called behind \
         it:\n{}",
        said(&run)
    );
    assert!(
        String::from_utf8_lossy(&run.stdout)
            .contains("2.9.9 is held back by onejudge = \"0.0\" (2.9.9 requires onejudge ^9.0.0)"),
        "the held-back line does not name the sibling by the crate it is:\n{}",
        said(&run)
    );
}

/// A `package` spelled `null` is a dependency that was not renamed, read by
/// its `name`.
///
/// The registry omits the member for such an entry, but its format allows the
/// `null` spelling, and a reader that took it for a crate called `null` would
/// skip a sibling's requirement as foreign.
#[test]
fn a_sibling_requirement_whose_package_is_null_is_read_by_its_name() {
    let fixture = tree("null-package", &REQUIREMENT_SHAPES);
    let entry = repo_root()
        .join(&fixture.index)
        .join(index_path("oneagentgraph"));
    let served = fs::read_to_string(&entry).expect("the fixture index entry");
    fs::write(
        &entry,
        format!(
            "{served}{{\"name\":\"oneagentgraph\",\"vers\":\"2.9.9\",\"deps\":[{{\"name\":\"onejudge\",\
             \"package\":null,\"req\":\"^9.0.0\",\"kind\":\"normal\",\"optional\":false,\
             \"target\":null}}],\"yanked\":false}}\n"
        ),
    )
    .expect("one more record in it");
    let run = linked_engines(&fixture.args());
    assert!(
        run.status.success()
            && String::from_utf8_lossy(&run.stdout).contains(
                "2.9.9 is held back by onejudge = \"0.0\" (2.9.9 requires onejudge ^9.0.0)"
            ),
        "a sibling requirement with `package` spelled null was not read as the sibling's:\n{}",
        said(&run)
    );
}

/// A cargo workspace of the fixture's own, pinned as this repository is and
/// resolving against `index` — the same tree the check reads — so a remedy the
/// check prints can be performed by the real `cargo`, offline, and the lock it
/// leaves read back.
///
/// The index is handed to cargo as a local registry replacing crates.io: the
/// registry's own record format is what both readers consume, and a local
/// registry needs no crate archives for cargo to *resolve* — only to build,
/// which nothing here does. The workspace lives beside the index rather than in
/// a temporary directory so a failed run leaves the tree that failed where the
/// other fixtures are.
///
/// Returned with its lock already generated over whatever `index` served at the
/// time, which is the starting state the caller then moves the registry past.
fn workspace_resolving_against(case: &str, index: &str) -> PathBuf {
    let root = repo_root().join(format!("target/linked-engines/{case}"));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(root.join("src")).expect("a fixture workspace");
    fs::create_dir_all(root.join(".cargo")).expect("a fixture workspace config");

    let mut manifest = String::from("[workspace]\n\n[workspace.dependencies]\n");
    for name in SIBLINGS {
        manifest.push_str(&format!("{name} = \"{}\"\n", required(name)));
    }
    manifest.push_str(
        "\n[package]\nname = \"fixture\"\nversion = \"0.0.0\"\nedition = \"2021\"\n\n[dependencies]\n",
    );
    for name in SIBLINGS {
        manifest.push_str(&format!("{name} = {{ workspace = true }}\n"));
    }
    fs::write(root.join("Cargo.toml"), manifest).expect("a fixture manifest");
    fs::write(root.join("src/lib.rs"), "").expect("a fixture crate");

    // A local registry is a directory holding `index/`, so the registry root
    // is the index's parent. A TOML literal string, so a Windows path's
    // backslashes are read as written.
    let registry = repo_root()
        .join(index)
        .parent()
        .expect("the index has a parent")
        .to_path_buf();
    fs::write(
        root.join(".cargo/config.toml"),
        format!(
            "[source.crates-io]\nreplace-with = \"fixture\"\n\n[source.fixture]\nlocal-registry = '{}'\n",
            registry.display()
        ),
    )
    .expect("a fixture registry source");

    let generated = Command::new(env!("CARGO"))
        .args(["generate-lockfile", "--offline"])
        .current_dir(&root)
        .output()
        .expect("cargo generates a lockfile");
    assert!(
        generated.status.success(),
        "cargo could not resolve the fixture workspace against the fixture index:\n{}",
        said(&generated)
    );
    root
}

/// Performed with the real `cargo`, the remedy the check prints in the mixed
/// case leaves the lock resolving the engine at the release its line named,
/// with one copy of every sibling — and the bare spelling does not.
///
/// The case the live registry cannot produce today, driven end to end: a
/// fixture workspace pinned as this repository is, resolved by cargo against
/// the fixture index at the linked releases; the index then moved past it — an
/// admissible release, a newer one held back by the `onevcs` pin, and the
/// `onevcs` that newer one needs, so that cargo *can* take it; the check run
/// over that workspace; and the `fix:` line it prints run as printed. What is
/// asserted is the lock cargo wrote, not the line. The bare spelling is run
/// from the same starting lock for the contrast: it is what the contract
/// prescribed, and what it leaves is the split the check's own rule refuses —
/// which is the whole reason the remedy is spelled with `--precise`.
#[test]
fn the_remedy_printed_in_the_mixed_case_performed_with_cargo_moves_the_lock_to_the_release_it_names(
) {
    let linked_testing = &linked("onevcs-testing")[0];
    let linked_vcs = &linked("onevcs")[0];
    let index = index_serving("mixed-remedy/index", &[]);
    let workspace = workspace_resolving_against("mixed-remedy/ws", &index);
    let manifest = workspace.join("Cargo.toml");
    let production = fs::read_to_string(&manifest).expect("fixture manifest");
    fs::write(
        &manifest,
        production.replace(
            &format!("onevcs-testing = \"{}\"", required("onevcs-testing")),
            &format!("onevcs-testing = \"{linked_testing}\""),
        ),
    )
    .expect("fixture manifest admitting newer testing releases");
    let lock = workspace.join("Cargo.lock");
    for name in SIBLINGS {
        assert_eq!(
            resolved(&lock, name),
            linked(name),
            "the fixture workspace did not start where this build's lock is for `{name}`"
        );
    }
    let starting = fs::read_to_string(&lock).expect("the starting lock");

    let admissible = a_release_past_at("onevcs-testing", 100);
    let held_back = a_release_past_at("onevcs-testing", 101);
    let index = index_serving(
        "mixed-remedy/index",
        &[
            served("onevcs-testing", &admissible),
            served("onevcs-testing", &held_back).requiring(&[("onevcs", "^0.99.0", "normal")]),
            served("onevcs", "0.99.0"),
        ],
    );
    // Relative to the repository root, as every path the script is handed is.
    let run = linked_engines(&[
        "--manifest",
        "target/linked-engines/mixed-remedy/ws/Cargo.toml",
        "--lock",
        "target/linked-engines/mixed-remedy/ws/Cargo.lock",
        "--index",
        &index,
    ]);
    assert_eq!(
        run.status.code(),
        Some(1),
        "the fixture lock is behind the admissible release:\n{}",
        said(&run)
    );
    let report = String::from_utf8_lossy(&run.stderr);
    let remedy: Vec<&str> = report
        .lines()
        .find_map(|line| line.trim().strip_prefix("fix: "))
        .unwrap_or_else(|| panic!("the refusal carries no fix line:\n{}", said(&run)))
        .split_whitespace()
        .collect();
    assert_eq!(
        remedy.first().copied(),
        Some("cargo"),
        "the remedy is not a cargo command:\n{}",
        said(&run)
    );
    assert!(
        remedy.contains(&format!("onevcs-testing@{linked_testing}").as_str()),
        "the remedy does not carry the version-qualified spec consumers match on:\n{}",
        said(&run)
    );

    let performed = Command::new(env!("CARGO"))
        .args(&remedy[1..])
        .arg("--offline")
        .current_dir(&workspace)
        .output()
        .expect("cargo performs the remedy");
    assert!(
        performed.status.success(),
        "cargo refused the remedy the check printed, run as printed:\n{}",
        said(&performed)
    );
    assert_eq!(
        resolved(&lock, "onevcs-testing"),
        vec![admissible.clone()],
        "performed, the remedy did not leave `onevcs-testing` at the release the refusal \
         named:\n{}",
        said(&performed)
    );
    assert_eq!(
        resolved(&lock, "onevcs"),
        vec![linked_vcs.clone()],
        "performed, the remedy left `onevcs` other than as one copy at the release the pin \
         admits — which is the split the check's own rule refuses:\n{}",
        said(&performed)
    );
    for name in SIBLINGS {
        assert_eq!(
            resolved(&lock, name).len(),
            1,
            "performed, the remedy left `{name}` resolved more than once:\n{}",
            said(&performed)
        );
    }

    // The contrast: the bare spelling, from the same starting lock.
    fs::write(&lock, &starting).expect("the starting lock restored");
    let bare: Vec<&str> = remedy[1..]
        .iter()
        .copied()
        .take_while(|arg| *arg != "--precise")
        .collect();
    let performed = Command::new(env!("CARGO"))
        .args(&bare)
        .arg("--offline")
        .current_dir(&workspace)
        .output()
        .expect("cargo performs the bare spelling");
    assert!(
        performed.status.success(),
        "cargo refused the bare spelling, so the contrast says nothing:\n{}",
        said(&performed)
    );
    assert_eq!(
        resolved(&lock, "onevcs").len(),
        2,
        "the bare spelling no longer resolves `onevcs` twice, so the `--precise` the remedy \
         carries is doing nothing cargo would not do on its own — re-read the mixed case \
         before keeping it:\n{}",
        said(&performed)
    );
}

/// This build resolves exactly one copy of every engine it links.
///
/// The claim the refusal below exists to keep true, made about *this* tree and
/// nothing else — the lock read is the committed one. The CycloneDX SBOM the
/// published wheel carries is generated from this resolution, so a consumer
/// reading it to decide which releases are in force gets one answer per engine.
#[test]
fn this_build_resolves_one_copy_of_every_engine_it_links() {
    for name in SIBLINGS {
        let copies = linked(name);
        assert_eq!(
            copies.len(),
            1,
            "`Cargo.lock` resolves `{name}` at {copies:?}. Two copies of an engine are two \
             behaviours, and which one a crate in the graph reaches is decided by its own \
             requirement — so a fix in one of them is a fix the other half of the graph does \
             not have, and every currency check reports both as current."
        );
    }
}

/// A lock resolving one engine at two versions is refused, before the registry
/// is asked anything.
///
/// The tree here is the shape the real split had: the older copy is the one
/// `[workspace.dependencies]` requires and it is the newest release that
/// requirement permits, while a *second* copy sits outside that window because
/// another crate in the graph required it. Every currency question that tree
/// answers, it answers "current" — which is exactly how `oneharness-core` was
/// carried at 0.8 and 0.10 at once here for a release cycle without anything
/// saying so.
///
/// The second run is the offline half of the claim: pointed at a registry that
/// does not exist, the refusal still arrives as a refusal about the lock — exit
/// 1 — rather than as an unreadable index, which is exit 3. That is what lets
/// the deterministic tier reach this rule at all.
#[test]
fn the_check_refuses_a_lock_that_resolves_one_engine_at_two_versions() {
    let split = but(Engine {
        name: "oneharness-core",
        requirement: "1",
        locked: &["1.2.3", "2.4.0"],
        served: &["1.2.3", "2.0.0", "2.4.0"],
        requires: &[],
    });
    let tree = tree("split-graph", &split);

    let run = linked_engines(&tree.args());
    assert_eq!(
        run.status.code(),
        Some(1),
        "a lock carrying one engine at two versions has to fail the check — every copy in it \
         is separately the newest its own requirement permits, which is what makes this \
         invisible to the currency question:\n{}",
        said(&run)
    );
    let report = String::from_utf8_lossy(&run.stderr);
    assert!(
        report.contains("oneharness-core: 1.2.3 2.4.0"),
        "the refusal does not name the engine that is split and both versions it is split \
         at, so a reader cannot tell which copy to move:\n{}",
        said(&run)
    );
    assert!(
        report.contains("cargo tree"),
        "the refusal does not say how to find the crate whose requirement pins the other \
         copy, which is the whole of the work it is asking for:\n{}",
        said(&run)
    );

    let offline = linked_engines(&[
        "--manifest",
        &tree.manifest,
        "--lock",
        &tree.lock,
        "--index",
        "target/linked-engines/split-graph/no-such-index",
    ]);
    assert_eq!(
        offline.status.code(),
        Some(1),
        "the check read the registry before counting what the lock holds, so this rule is \
         only reachable with a network:\n{}",
        said(&offline)
    );
}

/// A release's notes record the version of every engine that release links.
#[test]
fn the_release_note_records_the_version_of_every_engine_the_build_links() {
    let index = index_serving("notes-current", &[]);
    let run = linked_engines(&["--index", &index, "--format", "notes"]);
    assert!(
        run.status.success(),
        "composing the release note failed:\n{}",
        said(&run)
    );
    let notes = String::from_utf8_lossy(&run.stdout);
    for name in SIBLINGS {
        for version in linked(name) {
            assert!(
                notes.contains(&format!("| `{name}` | {version} |")),
                "the note does not record that this build links `{name}` {version}, which \
                 leaves the published SBOM the only answer to what a release links:\n{}",
                said(&run)
            );
        }
    }
    assert!(
        notes.contains("Every linked engine is the newest its own requirement permits."),
        "the note does not say the resolutions are current, so a reader cannot tell a \
         checked claim from an unchecked one:\n{}",
        said(&run)
    );
}

/// Where a linked engine is behind, the notes say so on the spot — which is the
/// whole point: the reader who met the requirement and drew the wrong
/// conclusion was reading the release, not the lock.
#[test]
fn the_release_note_says_so_where_a_linked_engine_is_behind_the_requirement() {
    let stale_graph = &linked("oneagentgraph")[0];
    let pinned = required("oneagentgraph");
    let newer_graph = a_release_past("oneagentgraph");
    let index = index_serving("notes-stale", &[served("oneagentgraph", &newer_graph)]);
    let run = linked_engines(&["--index", &index, "--format", "notes"]);
    assert!(
        run.status.success(),
        "the note is composed for a behind release too — it is the release that most needs \
         one:\n{}",
        said(&run)
    );
    let notes = String::from_utf8_lossy(&run.stdout);
    assert!(
        notes.contains(&format!(
            "| `oneagentgraph` | **{stale_graph}** | `{pinned}` | **{newer_graph}** — this \
             release is behind it |"
        )),
        "the note records the version without saying it is behind what the requirement \
         permits:\n{}",
        said(&run)
    );
    assert!(
        notes.contains(&format!(
            "- `oneagentgraph` links {stale_graph}; the requirement already permitted \
             {newer_graph}."
        )),
        "the note carries no warning naming the engine that is behind, so a reader still has \
         to diff the lock to learn it:\n{}",
        said(&run)
    );
    assert!(
        !notes.contains("Every linked engine is the newest its own requirement permits."),
        "the note claims every engine is current while recording one that is not:\n{}",
        said(&run)
    );
}

/// Where a newer release is held back, the notes say so in the check's own
/// words — the reader who met the requirement and concluded the newer release
/// was adopted is the one these notes are for.
#[test]
fn the_release_note_says_so_where_a_newer_release_is_held_back() {
    let linked_testing = &linked("onevcs-testing")[0];
    let pinned_vcs = required("onevcs");
    let held_back = a_release_past_at("onevcs-testing", 100);
    let index = index_serving(
        "notes-held-back",
        &[served("onevcs-testing", &held_back).requiring(&[("onevcs", "^0.99.0", "normal")])],
    );
    let manifest = manifest_admitting_newer_testing_releases(&index);
    let run = linked_engines(&[
        "--manifest",
        &manifest,
        "--index",
        &index,
        "--format",
        "notes",
    ]);
    assert!(
        run.status.success(),
        "composing the release note failed over a held-back release:\n{}",
        said(&run)
    );
    let notes = String::from_utf8_lossy(&run.stdout);
    assert!(
        notes.contains(&format!(
            "- `onevcs-testing` links {linked_testing}, the newest its requirement permits that \
             this manifest admits; {held_back} is held back by `onevcs = \"{pinned_vcs}\"` \
             ({held_back} requires onevcs ^0.99.0)."
        )),
        "the note does not say the newer release exists and why it was not taken, so a \
         reader still has to diff the registry against the lock to learn it:\n{}",
        said(&run)
    );
    assert!(
        notes.contains(&format!("| `onevcs-testing` | {linked_testing} |")),
        "the note dropped the ordinary row for an engine with a held-back release:\n{}",
        said(&run)
    );
    assert!(
        !notes.contains("Every linked engine is the newest its own requirement permits."),
        "the note claims every engine is the newest its requirement permits while recording \
         a newer release it could not take:\n{}",
        said(&run)
    );
}

/// Where an engine is behind an admissible release **and** a newer one is held
/// back, the notes carry the held-back fact on that engine's own warning line,
/// where "links the newest this manifest admits" would be untrue of it.
#[test]
fn the_release_note_carries_a_held_back_release_on_the_warning_of_an_engine_that_is_also_behind() {
    let stale_testing = &linked("onevcs-testing")[0];
    let pinned_vcs = required("onevcs");
    let admissible = a_release_past_at("onevcs-testing", 100);
    let held_back = a_release_past_at("onevcs-testing", 101);
    let index = index_serving(
        "notes-behind-under-held-back",
        &[
            served("onevcs-testing", &admissible),
            served("onevcs-testing", &held_back).requiring(&[("onevcs", "^0.99.0", "normal")]),
        ],
    );
    let manifest = manifest_admitting_newer_testing_releases(&index);
    let run = linked_engines(&[
        "--manifest",
        &manifest,
        "--index",
        &index,
        "--format",
        "notes",
    ]);
    assert!(
        run.status.success(),
        "the note is composed for a behind release too:\n{}",
        said(&run)
    );
    let notes = String::from_utf8_lossy(&run.stdout);
    assert!(
        notes.contains(&format!(
            "- `onevcs-testing` links {stale_testing}; the requirement already permitted \
             {admissible} ({held_back} is held back by `onevcs = \"{pinned_vcs}\"`: \
             {held_back} requires onevcs ^0.99.0)."
        )),
        "the warning names the release the lock is behind without saying a newer one is held \
         back, so a reader who takes the update still meets the newer release unexplained:\n{}",
        said(&run)
    );
    assert!(
        !notes.contains("the newest its requirement permits that this manifest admits"),
        "the note called a behind engine the newest this manifest admits:\n{}",
        said(&run)
    );
}

/// Where the graph carries an engine twice **and** a release above both copies
/// is held back, the notes carry every fact once and none of them on the wrong
/// line.
///
/// The check mode refuses a split before the registry is asked, so only the
/// notes ever compose over this tree. Both copies are inside the window; the
/// older is behind the newer, and the held-back release is above both — so the
/// held-back fact belongs on the behind copy's warning line, the split is its
/// own warning, and no line calls either copy the newest this manifest admits.
#[test]
fn the_release_note_composes_over_a_split_lock_with_a_release_held_back_above_both_copies() {
    let fixture = tree(
        "notes-split-held-back",
        &but(Engine {
            name: "oneharness-core",
            requirement: "1",
            locked: &["1.2.3", "1.4.0"],
            served: &["1.2.3", "1.4.0"],
            requires: &[],
        }),
    );
    let entry = repo_root()
        .join(&fixture.index)
        .join(index_path("oneharness-core"));
    let served = fs::read_to_string(&entry).expect("the fixture index entry");
    fs::write(
        &entry,
        format!(
            "{served}{{\"name\":\"oneharness-core\",\"vers\":\"1.9.0\",\"deps\":[{{\"name\":\"onejudge\",\
             \"req\":\"^5.0.0\",\"kind\":\"normal\",\"optional\":false,\"target\":null}}],\
             \"yanked\":false}}\n"
        ),
    )
    .expect("one more record in it");
    let mut args = fixture.args();
    args.extend(["--format", "notes"]);
    let run = linked_engines(&args);
    assert!(
        run.status.success(),
        "the note is composed for a split lock under a held-back release too:\n{}",
        said(&run)
    );
    let notes = String::from_utf8_lossy(&run.stdout);
    assert!(
        notes.contains(
            "- `oneharness-core` links 1.2.3; the requirement already permitted 1.4.0 (1.9.0 is \
             held back by `onejudge = \"0.0\"`: 1.9.0 requires onejudge ^5.0.0)."
        ),
        "the behind copy's warning does not carry the held-back release above it:\n{}",
        said(&run)
    );
    assert!(
        notes.contains("- `oneharness-core` links 1.2.3 1.4.0."),
        "the split is not reported beside the held-back release:\n{}",
        said(&run)
    );
    assert!(
        !notes.contains("the newest its requirement permits that this manifest admits"),
        "a copy of a split, behind engine was called the newest this manifest admits:\n{}",
        said(&run)
    );
}

/// Where the graph carries an engine twice, the notes say so rather than
/// refusing to compose at all.
///
/// The two modes answer differently on purpose, and this is the half that is
/// easy to get backwards: `--format check` is a gate and refuses, but the notes
/// are what a release records about itself, and a release whose graph split is
/// the one whose notes should least be silent about it. The `linked-engines` job
/// is deliberately ungated for the same reason.
#[test]
fn the_release_note_says_so_where_the_graph_carries_an_engine_twice() {
    let tree = tree(
        "notes-split",
        &but(Engine {
            name: "oneharness-core",
            requirement: "1",
            locked: &["1.2.3", "2.4.0"],
            served: &["1.2.3", "2.0.0", "2.4.0"],
            requires: &[],
        }),
    );
    let mut args = tree.args();
    args.extend(["--format", "notes"]);
    let run = linked_engines(&args);
    assert!(
        run.status.success(),
        "the note is composed for a split graph too — it is the release that most needs \
         one:\n{}",
        said(&run)
    );
    let notes = String::from_utf8_lossy(&run.stdout);
    assert!(
        notes.contains("- `oneharness-core` links 1.2.3 2.4.0."),
        "the note records the copies as two ordinary rows without saying they are the same \
         engine, which is the one thing a reader cannot recover from a table:\n{}",
        said(&run)
    );
    assert!(
        notes.contains(
            "| `oneharness-core` | 2.4.0 | — | — (another crate in the graph requires this \
             copy) |"
        ),
        "the note drops the copy no requirement here governs, so it understates what the \
         release links:\n{}",
        said(&run)
    );
}

/// The engines this suite expects are the engines the check reports on.
///
/// Both lists are maintained by hand — the script's, because it is what decides
/// what is read, and this one, because a suite that derived its expectation
/// from the subject would assert nothing. This is what makes the pair a mirror
/// rather than two lists: an engine added to either alone fails here.
#[test]
fn the_engines_this_suite_expects_are_the_engines_the_check_reports_on() {
    assert_eq!(
        siblings_the_script_reports(),
        SIBLINGS.map(str::to_string).to_vec(),
        "{SCRIPT} and this suite disagree about which engines are checked, so one of them is \
         reporting on an engine nothing proves"
    );
}

/// One engine's whole story in a tree of a test's own making: what the manifest
/// requires, what the lock resolved, what the registry serves, and what every
/// served release states it requires of the other engines.
struct Engine {
    name: &'static str,
    requirement: &'static str,
    locked: &'static [&'static str],
    served: &'static [&'static str],
    requires: &'static [Requirement<'static>],
}

/// The paths a made-up tree is driven through, relative to the repository root
/// — relative because the script is run from there, and a relative path is one
/// no shell has to translate on the Windows leg of the gate.
struct Tree {
    manifest: String,
    lock: String,
    index: String,
}

impl Tree {
    /// The arguments that point the check at this tree instead of the
    /// repository's own.
    fn args(&self) -> Vec<&str> {
        vec![
            "--manifest",
            &self.manifest,
            "--lock",
            &self.lock,
            "--index",
            &self.index,
        ]
    }
}

/// A manifest, lock and sparse index written from `engines`.
///
/// The real files answer for this repository and cannot be made to answer for
/// anything else: they carry one requirement shape per engine and whatever the
/// registry happens to serve. The readings below — the other caret shapes cargo
/// defines, a manifest missing a pin, a lock cargo did not write — exist only
/// in a tree a test builds.
fn tree(case: &str, engines: &[Engine]) -> Tree {
    let relative = format!("target/linked-engines/{case}");
    let root = repo_root().join(&relative);
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).expect("a fixture tree");

    let mut manifest = String::from("[workspace.dependencies]\n");
    let mut lock = String::from("version = 4\n");
    for engine in engines {
        // A requirement written as a table goes in verbatim: the check accepts
        // only `name = "..."`, and a table is how a version-looking string
        // reaches this file without being the requirement.
        if engine.requirement.starts_with('{') {
            manifest.push_str(&format!("{} = {}\n", engine.name, engine.requirement));
        } else if !engine.requirement.is_empty() {
            manifest.push_str(&format!("{} = \"{}\"\n", engine.name, engine.requirement));
        }
        for version in engine.locked {
            lock.push_str(&format!(
                "\n[[package]]\nname = \"{}\"\nversion = \"{version}\"\n",
                engine.name
            ));
        }
        if engine.served.is_empty() {
            continue;
        }
        let file = root.join("index").join(index_path(engine.name));
        fs::create_dir_all(file.parent().expect("an index entry has a directory"))
            .expect("a fixture index directory");
        let body: String = engine
            .served
            .iter()
            .map(|version| index_record(engine.name, version, false, engine.requires))
            .collect();
        fs::write(&file, body).expect("a fixture index entry");
    }
    fs::write(root.join("Cargo.toml"), manifest).expect("a fixture manifest");
    fs::write(root.join("Cargo.lock"), lock).expect("a fixture lockfile");

    Tree {
        manifest: format!("{relative}/Cargo.toml"),
        lock: format!("{relative}/Cargo.lock"),
        index: format!("{relative}/index"),
    }
}

/// A sound tree, whose ten engines between them take every requirement shape this
/// check models that this repository's own caret pins do not: the other caret shapes
/// cargo defines, and the exact `=` pin the store's lock-step family takes.
///
/// Each one is served a release *just* outside its window — 3.0.0 against
/// `^2.1`, 1.0.0 against `^0`, 0.0.4 against `^0.0.3`, 0.1.0 against `^0.0`,
/// 2.0.0 against `^1`, 0.2.45 against `=0.2.44`, 0.10.0 against `^0.9.1` — so a window computed by any
/// other rule reports the engine as behind, or stops finding the locked copy at
/// all.
const REQUIREMENT_SHAPES: [Engine; 10] = [
    Engine {
        name: "oneagentgraph",
        requirement: "2.1",
        locked: &["2.4.0"],
        served: &["2.4.0", "3.0.0"],
        requires: &[],
    },
    Engine {
        name: "onevcs",
        requirement: "0",
        locked: &["0.9.9"],
        served: &["0.9.9", "1.0.0"],
        requires: &[],
    },
    Engine {
        name: "onevcs-testing",
        requirement: "0.0.3",
        locked: &["0.0.3"],
        served: &["0.0.3", "0.0.4"],
        requires: &[],
    },
    Engine {
        name: "onejudge",
        requirement: "0.0",
        locked: &["0.0.7"],
        served: &["0.0.7", "0.1.0"],
        requires: &[],
    },
    Engine {
        name: "oneharness-core",
        requirement: "1",
        locked: &["1.2.3"],
        served: &["1.2.3", "2.0.0"],
        requires: &[],
    },
    Engine {
        name: "onetaskgraph-core",
        requirement: "=0.2.44",
        locked: &["0.2.44"],
        served: &["0.2.44", "0.2.45"],
        requires: &[],
    },
    Engine {
        name: "onetaskgraph-plugin-api",
        requirement: "=0.2.44",
        locked: &["0.2.44"],
        served: &["0.2.44", "0.2.45"],
        requires: &[],
    },
    Engine {
        name: "onetaskgraph-local-md",
        requirement: "=0.2.44",
        locked: &["0.2.44"],
        served: &["0.2.44", "0.2.45"],
        requires: &[],
    },
    Engine {
        name: "onemessagebus",
        requirement: "0.9.1",
        locked: &["0.9.4"],
        served: &["0.9.1", "0.9.4", "0.10.0"],
        requires: &[],
    },
    Engine {
        name: "onebudgetspec-core",
        requirement: "=0.1.5",
        locked: &["0.1.5"],
        served: &["0.1.5", "0.1.6"],
        requires: &[],
    },
];

/// `REQUIREMENT_SHAPES` with one engine replaced, so a refusal test states only the
/// one thing it is about.
fn but(replacement: Engine) -> [Engine; 10] {
    REQUIREMENT_SHAPES.map(|engine| {
        if engine.name == replacement.name {
            Engine { ..replacement }
        } else {
            engine
        }
    })
}

/// The windows this check computes are cargo's own caret rules.
///
/// This repository pins every engine as `^0.Y` or `^0.Y.Z`, so the other four
/// shapes — a non-zero major, a bare major, `^0.0`, `^0.0.Z` — are reachable
/// only through a tree like this one. Getting any of them wrong is how a check
/// reports a currency it never established.
#[test]
fn the_windows_this_check_computes_are_cargos_own_caret_rules() {
    let tree = tree("caret-shapes", &REQUIREMENT_SHAPES);
    let run = linked_engines(&tree.args());
    assert!(
        run.status.success(),
        "every engine here resolves the newest release its own caret permits, and the one \
         above each window is outside it:\n{}",
        said(&run)
    );
    let report = String::from_utf8_lossy(&run.stdout);
    for engine in &REQUIREMENT_SHAPES {
        assert!(
            report.contains(&format!("{} {}", engine.name, engine.locked[0])),
            "the check passed without reporting `{}`, whose requirement is `{}`:\n{}",
            engine.name,
            engine.requirement,
            said(&run)
        );
    }
}

/// Each engine the store's lock-step family, the bus and the budget checker's
/// library add is held to the count and the window on its own, not through a
/// neighbour standing in for it.
///
/// The family's core resolving once says nothing about how many copies of the
/// plugin API or the local-md source the graph carries, so each of these is
/// driven three ways in a tree that is otherwise sound: split across two
/// versions, which is refused before the registry is asked (exit 1); resolved
/// below its own requirement, which is a lock the manifest disagrees with (exit
/// 3); and as `REQUIREMENT_SHAPES` holds it, which passes and names the version.
#[test]
fn each_added_engine_is_refused_split_or_below_its_requirement_and_reported_when_sound() {
    // (name, the lock split across two copies, the lock below the requirement)
    type Case = (
        &'static str,
        &'static [&'static str],
        &'static [&'static str],
    );
    let cases: [Case; 4] = [
        ("onetaskgraph-plugin-api", &["0.2.44", "0.3.0"], &["0.2.43"]),
        ("onetaskgraph-local-md", &["0.2.44", "0.3.0"], &["0.2.43"]),
        ("onemessagebus", &["0.9.4", "0.8.2"], &["0.9.0"]),
        ("onebudgetspec-core", &["0.1.5", "0.1.4"], &["0.1.4"]),
    ];
    let sound = tree("added-sound", &REQUIREMENT_SHAPES);
    let run = linked_engines(&sound.args());
    assert!(
        run.status.success(),
        "a tree resolving one copy of every engine inside its window was refused:\n{}",
        said(&run)
    );
    let report = String::from_utf8_lossy(&run.stdout);
    for (name, split_lock, below_lock) in cases {
        let shape = REQUIREMENT_SHAPES
            .iter()
            .find(|engine| engine.name == name)
            .unwrap_or_else(|| panic!("`{name}` has a sound shape"));
        let locked = shape.locked[0];
        assert!(
            report.contains(&format!("{name} {locked}")),
            "the check passed without reporting `{name}`, so a green run is not evidence \
             about it:\n{}",
            said(&run)
        );

        let split = tree(
            &format!("added-split-{name}"),
            &but(Engine {
                locked: split_lock,
                ..*shape
            }),
        );
        let refused = linked_engines(&split.args());
        assert_eq!(
            refused.status.code(),
            Some(1),
            "a lock carrying `{name}` at two versions has to fail the check:\n{}",
            said(&refused)
        );
        assert!(
            String::from_utf8_lossy(&refused.stderr)
                .contains(&format!("{name}: {}", split_lock.join(" "))),
            "the refusal does not name `{name}` and both versions it is split at:\n{}",
            said(&refused)
        );

        let stale = tree(
            &format!("added-below-{name}"),
            &but(Engine {
                locked: below_lock,
                ..*shape
            }),
        );
        let refused = linked_engines(&stale.args());
        assert_eq!(
            refused.status.code(),
            Some(3),
            "a lock resolving `{name}` below its own requirement has to fail the check:\n{}",
            said(&refused)
        );
        assert!(
            String::from_utf8_lossy(&refused.stderr).contains(&format!(
                "resolves no '{name}' that '{}' permits",
                shape.requirement
            )),
            "the refusal does not name `{name}` and the requirement its copy is below:\n{}",
            said(&refused)
        );
    }
}

/// Everything the check refuses to answer over, rather than answering wrongly.
///
/// Each of these is a tree it cannot read — a pin it does not model, a lock
/// cargo did not write, a registry that has nothing to say — and each exits 3,
/// which is this script's "no reading", distinct from the 1 that means an
/// engine really is behind. A check that guessed at any of them would report a
/// currency nothing established, which is the failure it exists to prevent.
#[test]
fn a_tree_the_check_cannot_read_is_refused_rather_than_answered() {
    let cases: [(&str, Engine, &str); 9] = [
        // A linked copy this manifest's own requirements hold back: cargo would
        // not have resolved it, so the lock and the manifest disagree, which is
        // the answer every other disagreement between the two gets.
        (
            "linked-copy-held-back",
            Engine {
                name: "onevcs-testing",
                requirement: "0.0.3",
                locked: &["0.0.3"],
                served: &["0.0.3", "0.0.4"],
                requires: &[("onevcs", "^5.0.0", "normal")],
            },
            "the lock and the manifest disagree about 'onevcs'",
        ),
        (
            "no-pin",
            Engine {
                name: "onejudge",
                requirement: "",
                locked: &["0.0.7"],
                served: &["0.0.7"],
                requires: &[],
            },
            "has no requirement in [workspace.dependencies]",
        ),
        (
            "table-pin",
            Engine {
                name: "onejudge",
                requirement: "{ version = \"0.0.7\", path = \"vendor/onejudge\" }",
                locked: &["0.0.7"],
                served: &["0.0.7"],
                requires: &[],
            },
            "has no requirement in [workspace.dependencies]",
        ),
        (
            "unmodelled-operator",
            Engine {
                name: "onevcs",
                requirement: ">=0.9",
                locked: &["0.9.9"],
                served: &["0.9.9"],
                requires: &[],
            },
            "is a requirement shape this check does not model",
        ),
        (
            "nothing-in-window",
            Engine {
                name: "onevcs",
                requirement: "0",
                locked: &["1.5.0"],
                served: &["0.9.9"],
                requires: &[],
            },
            "resolves no 'onevcs' that '0' permits",
        ),
        (
            "index-has-nothing",
            Engine {
                name: "oneagentgraph",
                requirement: "2.1",
                locked: &["2.4.0"],
                served: &["3.0.0"],
                requires: &[],
            },
            "serves no 'oneagentgraph' version that '2.1' permits",
        ),
        (
            "no-index-entry",
            Engine {
                name: "oneagentgraph",
                requirement: "2.1",
                locked: &["2.4.0"],
                served: &[],
                requires: &[],
            },
            "no index entry for 'oneagentgraph'",
        ),
        (
            "unorderable-lock",
            Engine {
                name: "onejudge",
                requirement: "0.0",
                locked: &["0.0"],
                served: &["0.0.7"],
                requires: &[],
            },
            "resolves 'onejudge' at '0.0', which is not a version this check can order",
        ),
        (
            "unorderable-index",
            Engine {
                name: "onejudge",
                requirement: "0.0",
                locked: &["0.0.7"],
                served: &["0.0.7", "0.0"],
                requires: &[],
            },
            "serves 'onejudge' at '0.0', which is not a version this check can order",
        ),
    ];
    // Records no `Engine` can express, because its versions always go into
    // well-formed entries filed under its own name. Each is appended to a sound
    // index, so what is refused is the record rather than the file. Dropped
    // silently, either would leave the lines around it answering "the newest
    // release" for a file that had more.
    for (case, record, expected) in [
        (
            "malformed-index-record",
            "{\"name\":\"oneagentgraph\"}",
            "served a 'oneagentgraph' record with no readable name, vers or yanked on it",
        ),
        (
            "foreign-index-record",
            "{\"name\":\"serde\",\"vers\":\"9.9.9\",\"yanked\":false}",
            "served a record for 'serde' under 'oneagentgraph'",
        ),
        // A second `vers` is a release the line also names and this cannot see:
        // taking the first would answer 0.0.1 for a record that went on to say
        // 9.9.9. A `deps` entry's own fields are not this — the record is walked
        // rather than searched, so only the outermost object's members count.
        (
            "twice-versioned-index-record",
            "{\"name\":\"oneagentgraph\",\"vers\":\"0.0.1\",\"vers\":\"9.9.9\",\"yanked\":false}",
            "served a 'oneagentgraph' record carrying name, vers, deps or yanked more than once",
        ),
        // Not JSON at all, which is what a proxy, an error page or a mirror
        // serving its own format looks like from here.
        (
            "unparseable-index-record",
            "oneagentgraph 9.9.9",
            "served a 'oneagentgraph' line that is not one JSON object",
        ),
        // A `yanked` spelled as a string is a flag this cannot read, not a flag
        // that happens to say `false`. Read as one, a yanked release becomes a
        // candidate and the check reports a lock behind a version nobody can
        // resolve.
        (
            "restyped-flag-index-record",
            "{\"name\":\"oneagentgraph\",\"vers\":\"9.9.9\",\"yanked\":\"false\"}",
            "served a 'oneagentgraph' record with no readable name, vers or yanked on it",
        ),
        // A `vers` spelled like one of the reader's own verdicts is a version,
        // not a verdict. The verdict is a field of its own on each answered
        // line, so an index that serves a release called `unreadable` is
        // refused for the version it is rather than reported as a record the
        // reader could not read.
        (
            "verdict-shaped-index-version",
            "{\"name\":\"oneagentgraph\",\"vers\":\"unreadable\",\"yanked\":false}",
            "serves 'oneagentgraph' at 'unreadable', which is not a version this check can order",
        ),
        // A number `[` cannot compare is one `ver_cmp` answers "equal" to
        // everything for, which would order a lock current against a release it
        // never read.
        (
            "unorderable-index-version",
            "{\"name\":\"oneagentgraph\",\"vers\":\"99999999999999999999.0.0\",\"yanked\":false}",
            "at '99999999999999999999.0.0', which is not a version this check can order",
        ),
        // A sibling's `deps` entry this cannot read is refused rather than read
        // as "not held back" — that answer prints an update that splits the
        // graph. Each of these is a release inside `^2.1`, so it would otherwise
        // be the newest release the lock is behind. A `kind` missing, a `req`
        // that is not a string, an entry with no `name` to tell a sibling by, a
        // `deps` that is not a list at all, and a `deps` the record carries
        // twice.
        (
            "dep-without-kind",
            "{\"name\":\"oneagentgraph\",\"vers\":\"2.9.9\",\"deps\":[{\"name\":\"onejudge\",\
             \"req\":\"^0.0.7\"}],\"yanked\":false}",
            "served a 'oneagentgraph' 2.9.9 record whose deps entry for a sibling engine this \
             check cannot read",
        ),
        (
            "dep-with-restyped-req",
            "{\"name\":\"oneagentgraph\",\"vers\":\"2.9.9\",\"deps\":[{\"name\":\"onejudge\",\
             \"req\":7,\"kind\":\"normal\"}],\"yanked\":false}",
            "served a 'oneagentgraph' 2.9.9 record whose deps entry for a sibling engine this \
             check cannot read",
        ),
        (
            "dep-without-name",
            "{\"name\":\"oneagentgraph\",\"vers\":\"2.9.9\",\"deps\":[{\"req\":\"^0.0.7\",\
             \"kind\":\"normal\"}],\"yanked\":false}",
            "served a 'oneagentgraph' 2.9.9 record whose deps entry for a sibling engine this \
             check cannot read",
        ),
        (
            "dep-with-name-twice",
            "{\"name\":\"oneagentgraph\",\"vers\":\"2.9.9\",\"deps\":[{\"name\":\"serde\",\
             \"name\":\"onejudge\",\"req\":\"^0.0.7\",\"kind\":\"normal\"}],\"yanked\":false}",
            "served a 'oneagentgraph' 2.9.9 record whose deps entry for a sibling engine this \
             check cannot read",
        ),
        (
            "dep-with-restyped-package",
            "{\"name\":\"oneagentgraph\",\"vers\":\"2.9.9\",\"deps\":[{\"name\":\"judge\",\
             \"package\":5,\"req\":\"^0.0.7\",\"kind\":\"normal\"}],\"yanked\":false}",
            "served a 'oneagentgraph' 2.9.9 record whose deps entry for a sibling engine this \
             check cannot read",
        ),
        (
            "dep-with-package-twice",
            "{\"name\":\"oneagentgraph\",\"vers\":\"2.9.9\",\"deps\":[{\"name\":\"judge\",\
             \"package\":\"onejudge\",\"package\":\"serde\",\"req\":\"^0.0.7\",\"kind\":\"normal\"}],\
             \"yanked\":false}",
            "served a 'oneagentgraph' 2.9.9 record whose deps entry for a sibling engine this \
             check cannot read",
        ),
        (
            "dep-with-restyped-name",
            "{\"name\":\"oneagentgraph\",\"vers\":\"2.9.9\",\"deps\":[{\"name\":[\"onejudge\"],\
             \"req\":\"^0.0.7\",\"kind\":\"normal\"}],\"yanked\":false}",
            "served a 'oneagentgraph' 2.9.9 record whose deps entry for a sibling engine this \
             check cannot read",
        ),
        (
            "dep-with-restyped-kind",
            "{\"name\":\"oneagentgraph\",\"vers\":\"2.9.9\",\"deps\":[{\"name\":\"onejudge\",\
             \"req\":\"^0.0.7\",\"kind\":null}],\"yanked\":false}",
            "served a 'oneagentgraph' 2.9.9 record whose deps entry for a sibling engine this \
             check cannot read",
        ),
        (
            "dep-with-unknown-kind",
            "{\"name\":\"oneagentgraph\",\"vers\":\"2.9.9\",\"deps\":[{\"name\":\"onejudge\",\
             \"req\":\"^0.0.7\",\"kind\":\"optional\"}],\"yanked\":false}",
            "served a 'oneagentgraph' 2.9.9 record whose deps entry for a sibling engine this \
             check cannot read",
        ),
        (
            "dep-without-req",
            "{\"name\":\"oneagentgraph\",\"vers\":\"2.9.9\",\"deps\":[{\"name\":\"onejudge\",\
             \"kind\":\"normal\"}],\"yanked\":false}",
            "served a 'oneagentgraph' 2.9.9 record whose deps entry for a sibling engine this \
             check cannot read",
        ),
        (
            "dep-with-req-twice",
            "{\"name\":\"oneagentgraph\",\"vers\":\"2.9.9\",\"deps\":[{\"name\":\"onejudge\",\
             \"req\":\"^0.0.7\",\"req\":\"^0.0.8\",\"kind\":\"normal\"}],\"yanked\":false}",
            "served a 'oneagentgraph' 2.9.9 record whose deps entry for a sibling engine this \
             check cannot read",
        ),
        (
            "dep-with-kind-twice",
            "{\"name\":\"oneagentgraph\",\"vers\":\"2.9.9\",\"deps\":[{\"name\":\"onejudge\",\
             \"req\":\"^0.0.7\",\"kind\":\"normal\",\"kind\":\"dev\"}],\"yanked\":false}",
            "served a 'oneagentgraph' 2.9.9 record whose deps entry for a sibling engine this \
             check cannot read",
        ),
        (
            "deps-entry-not-an-object",
            "{\"name\":\"oneagentgraph\",\"vers\":\"2.9.9\",\"deps\":[5],\"yanked\":false}",
            "served a 'oneagentgraph' 2.9.9 record whose deps entry for a sibling engine this \
             check cannot read",
        ),
        (
            "deps-not-a-list",
            "{\"name\":\"oneagentgraph\",\"vers\":\"2.9.9\",\"deps\":\"none\",\"yanked\":false}",
            "served a 'oneagentgraph' 2.9.9 record whose deps entry for a sibling engine this \
             check cannot read",
        ),
        (
            "deps-twice",
            "{\"name\":\"oneagentgraph\",\"vers\":\"2.9.9\",\"deps\":[],\"deps\":[],\
             \"yanked\":false}",
            "served a 'oneagentgraph' record carrying name, vers, deps or yanked more than once",
        ),
        // A requirement the check does not model is refused as the manifest's
        // own would be, rather than read as admitting — or as holding back —
        // anything. So is one whose presence in the graph is decided by
        // something this check does not read: a feature, or a platform.
        (
            "dep-that-is-optional",
            "{\"name\":\"oneagentgraph\",\"vers\":\"2.9.9\",\"deps\":[{\"name\":\"onejudge\",\
             \"req\":\"^0.0.7\",\"kind\":\"normal\",\"optional\":true,\"target\":null}],\
             \"yanked\":false}",
            "serves 'oneagentgraph' 2.9.9 requiring 'onejudge' as '^0.0.7' only where optional \
             allows, which is a dependency shape this check does not model",
        ),
        (
            "dep-for-one-target",
            "{\"name\":\"oneagentgraph\",\"vers\":\"2.9.9\",\"deps\":[{\"name\":\"onejudge\",\
             \"req\":\"^0.0.7\",\"kind\":\"normal\",\"optional\":false,\
             \"target\":\"cfg(windows)\"}],\"yanked\":false}",
            "serves 'oneagentgraph' 2.9.9 requiring 'onejudge' as '^0.0.7' only where target \
             allows, which is a dependency shape this check does not model",
        ),
        (
            "dep-with-unmodelled-req",
            "{\"name\":\"oneagentgraph\",\"vers\":\"2.9.9\",\"deps\":[{\"name\":\"onejudge\",\
             \"req\":\">=0.0.7, <0.1\",\"kind\":\"normal\"}],\"yanked\":false}",
            "serves 'oneagentgraph' 2.9.9 requiring 'onejudge' as '>=0.0.7, <0.1', which is a \
             requirement shape this check does not model",
        ),
    ] {
        let fixture = tree(case, &REQUIREMENT_SHAPES);
        let entry = repo_root()
            .join(&fixture.index)
            .join(index_path("oneagentgraph"));
        let served = fs::read_to_string(&entry).expect("the fixture index entry");
        fs::write(&entry, format!("{served}{record}\n")).expect("one more record in it");
        let run = linked_engines(&fixture.args());
        assert_eq!(
            run.status.code(),
            Some(3),
            "'{case}' leaves the registry's answer one this cannot read, which is neither \
             current nor behind:\n{}",
            said(&run)
        );
        assert!(
            String::from_utf8_lossy(&run.stderr).contains(expected),
            "'{case}' was refused without naming '{expected}':\n{}",
            said(&run)
        );
    }

    for (case, engine, expected) in cases {
        let tree = tree(case, &but(engine));
        let run = linked_engines(&tree.args());
        assert_eq!(
            run.status.code(),
            Some(3),
            "'{case}' is a tree the check cannot read, which is neither current nor behind:\n{}",
            said(&run)
        );
        assert!(
            String::from_utf8_lossy(&run.stderr).contains(expected),
            "'{case}' was refused without naming '{expected}', so its reader is told a \
             reading failed but not which one:\n{}",
            said(&run)
        );
    }
}

/// The shell this suite runs the check in is never the `bash` Windows keeps in
/// its own system directory.
///
/// That file is the WSL launcher rather than a shell, and `CreateProcess`
/// reaches it before `PATH`. On `cross (windows-latest)` it answered a run of
/// the check with "Windows Subsystem for Linux has no installed distributions."
/// on stdout and exit 1, so the assertion below read an exit code from a
/// program that had never opened the script — a reading about WSL reported as a
/// reading about the lock.
///
/// Every other test here proves the lookup by using it. This one proves the
/// rule that makes it right, over a tree laid out the way that runner's is,
/// because the hosts able to run this suite are the ones where the bug cannot
/// reproduce. Both readings are asserted — with the Windows directory known and
/// with it unknown — so this fails if the skip stops being what chooses.
#[test]
fn the_shell_the_check_runs_in_is_never_the_bash_windows_keeps_in_its_system_directory() {
    let root = repo_root().join("target/linked-engines/shell-lookup");
    let _ = fs::remove_dir_all(&root);
    let windows = root.join("Windows");
    let system32 = windows.join("System32");
    let elsewhere = root.join("Git/usr/bin");

    let mut candidates = Vec::new();
    for dir in [&system32, &elsewhere] {
        fs::create_dir_all(dir).expect("a fixture directory");
        let candidate = dir.join(if cfg!(windows) { "bash.exe" } else { "bash" });
        onepipeline_testfakes::executable(&candidate, "#!/bin/sh\nexit 1\n");
        candidates.push(candidate);
    }
    let path = std::env::join_paths([&system32, &elsewhere]).expect("a fixture PATH");

    assert_eq!(
        bash_on(&path, Some(windows.as_os_str())).as_deref(),
        Some(candidates[1].as_path()),
        "the lookup took the `bash` out of the Windows directory, which is the WSL launcher \
         and not a shell this script can be read by"
    );
    assert_eq!(
        bash_on(&path, None).as_deref(),
        Some(candidates[0].as_path()),
        "the Windows directory is not what the lookup skipped, so the assertion above says \
         nothing about the runner it was written for"
    );
}

/// A command line the check cannot use is an argument error, told apart from
/// both a finding and an unreadable tree.
#[test]
fn a_command_line_the_check_cannot_use_is_refused_with_what_to_run_instead() {
    let cases: [(&[&str], &str, i32); 8] = [
        (&["--nonsense"], "unknown option --nonsense", 2),
        (&["--format"], "--format needs a value", 2),
        (&["--index"], "--index needs a value", 2),
        (&["--manifest"], "--manifest needs a value", 2),
        (&["--lock"], "--lock needs a value", 2),
        (&["--format", "sideways"], "unknown format 'sideways'", 2),
        (
            &["--manifest", "target/linked-engines/absent.toml"],
            "no manifest at",
            3,
        ),
        (
            &["--lock", "target/linked-engines/absent.lock"],
            "no lockfile at",
            3,
        ),
    ];

    for (args, expected, code) in cases {
        let run = linked_engines(args);
        assert_eq!(
            run.status.code(),
            Some(code),
            "`{args:?}` should exit {code}:\n{}",
            said(&run)
        );
        let report = String::from_utf8_lossy(&run.stderr);
        assert!(
            report.contains(expected),
            "`{args:?}` was refused without naming '{expected}':\n{}",
            said(&run)
        );
        // An argument error names the whole usage; an unreadable path names the
        // one option that would have pointed somewhere else.
        assert!(
            report.contains("ACTION: "),
            "`{args:?}` was refused without saying what to do instead:\n{}",
            said(&run)
        );
    }
}

/// A sparse index served over HTTP, which is the transport the real recipes
/// use — a directory is the affordance a test has, not the thing being proven.
///
/// `refusals` requests are answered `503` before it serves anything, so the
/// retry the script does can be driven both ways: a registry that hiccups once
/// and one that never answers. The listener outlives the test; nextest gives
/// each test its own process, which is what ends it.
fn registry(index: &str, refusals: usize) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").expect("an ephemeral port");
    let base = format!(
        "http://{}",
        listener.local_addr().expect("the bound address")
    );
    let root = repo_root().join(index);
    thread::spawn(move || {
        let mut refused = 0;
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let mut request = String::new();
            let peer = stream
                .try_clone()
                .expect("the request side of the connection");
            if BufReader::new(peer).read_line(&mut request).is_err() {
                continue;
            }
            let path = request.split_whitespace().nth(1).unwrap_or("/").to_string();
            let response = if refused < refusals {
                refused += 1;
                "HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                    .to_string()
            } else {
                match fs::read_to_string(root.join(path.trim_start_matches('/'))) {
                    Ok(body) => format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    ),
                    Err(_) => {
                        "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                            .to_string()
                    }
                }
            };
            let _ = stream.write_all(response.as_bytes());
            let _ = stream.flush();
        }
    });
    base
}

/// A registry that hiccups is retried, and one that never answers is reported
/// as unread rather than as a finding.
///
/// The retry exists because a registry read fails for reasons that have nothing
/// to do with the lock, and this job runs on every pull request, every push to
/// the default branch, and every release — a single refused request turning any
/// of those red would train its reader to ignore it.
#[test]
fn a_registry_that_hiccups_is_retried_and_one_that_never_answers_is_not_a_finding() {
    let tree = tree("over-http", &REQUIREMENT_SHAPES);

    let recovered = linked_engines(&[
        "--manifest",
        &tree.manifest,
        "--lock",
        &tree.lock,
        "--index",
        &registry(&tree.index, 1),
    ]);
    assert!(
        recovered.status.success() && recovered.stderr.is_empty(),
        "one refused request is a registry hiccup, not a stale lock, and not something a \
         per-change job should say anything about:\n{}",
        said(&recovered)
    );

    let unread = linked_engines(&[
        "--manifest",
        &tree.manifest,
        "--lock",
        &tree.lock,
        "--index",
        &registry(&tree.index, usize::MAX),
    ]);
    assert_eq!(
        unread.status.code(),
        Some(3),
        "a registry that never answers leaves the question unasked, which is neither current \
         nor behind:\n{}",
        said(&unread)
    );
    assert!(
        String::from_utf8_lossy(&unread.stderr).contains("did not serve 'oneagentgraph'"),
        "the refusal does not name the registry read that failed:\n{}",
        said(&unread)
    );
    // And says it once. A reading that failed inside a process substitution
    // exits that subshell alone, which left the check to refuse a second time
    // for having found no permitted version — sending a reader whose registry
    // was unreachable to correct a pin that is correct.
    assert!(
        !String::from_utf8_lossy(&unread.stderr).contains("serves no 'oneagentgraph' version"),
        "a registry that never answered was also reported as a registry with nothing in the \
         window, so the reader is told to edit a requirement that is not the problem:\n{}",
        said(&unread)
    );
}

/// Both recipes are entry points to this check rather than restatements of it.
///
/// The engine-currency workflow and the release job reach it only through
/// `just`, so
/// what they actually run is the recipe: one naming a different script, or the
/// wrong mode, would leave every test above proving a file nothing calls. The
/// fixture index reaches them through `ONEPIPELINE_CRATES_INDEX`, which is the
/// override a caller with no option to pass has.
#[test]
fn both_recipes_are_entry_points_to_this_check() {
    let index = index_serving("through-just", &[]);

    let current = recipe("engines-current", &index);
    assert!(
        current.status.success()
            && String::from_utf8_lossy(&current.stdout).contains("linked engines are current"),
        "`just engines-current` is not the check this suite proves:\n{}",
        said(&current)
    );

    let notes = recipe("linked-engines", &index);
    assert!(
        notes.status.success()
            && String::from_utf8_lossy(&notes.stdout).contains("### Linked engines"),
        "`just linked-engines` is not the note composer this suite proves:\n{}",
        said(&notes)
    );
}

/// The whole chain the release job runs: the recipe, the script, HTTP, and a
/// registry answering the way crates.io does — composing the record from an
/// answer it can read, and refusing one it cannot rather than composing part of
/// one.
///
/// Nothing is substituted except the registry's address, which is what
/// `ONEPIPELINE_CRATES_INDEX` exists for. Every other test here reaches the
/// script through a directory, which is the affordance a test has rather than
/// the transport a release uses; this is the transport.
///
/// Both halves are the bar, and neither on its own was: a suite proving only the
/// refusal stayed green while every real answer was being refused.
#[test]
fn the_release_recipe_composes_over_http_and_refuses_an_answer_it_cannot_read() {
    let sound = registry(&index_serving("recipe-sound", &[]), 0);
    let composed = recipe("linked-engines", &sound);
    assert!(
        composed.status.success(),
        "the recipe the release job runs refused a registry answering as crates.io does, so \
         that release's notes would carry no record of what it links:\n{}",
        said(&composed)
    );
    let note = String::from_utf8_lossy(&composed.stdout);
    assert!(
        note.contains("### Linked engines"),
        "the recipe succeeded without composing the section the release job appends:\n{}",
        said(&composed)
    );
    for name in SIBLINGS {
        let version = &linked(name)[0];
        assert!(
            note.contains(&format!("| `{name}` | {version} |")),
            "the note the release job would append does not record what `{name}` links, \
             which is the whole of what it is for:\n{}",
            said(&composed)
        );
    }

    // The same tree, with one entry no sparse index could have written. Served
    // over the same transport, so what differs is the answer and not the road.
    let unreadable = index_serving("recipe-unreadable", &[]);
    fs::write(
        repo_root()
            .join(&unreadable)
            .join(index_path("oneagentgraph")),
        "oneagentgraph 0.3.9\n",
    )
    .expect("an index entry in a format the registry does not serve");
    let refused = recipe("linked-engines", &registry(&unreadable, 0));
    assert_eq!(
        refused.status.code(),
        Some(3),
        "an index answering in a shape this cannot read is neither current nor behind, and \
         the recipe has to say so rather than answer over it:\n{}",
        said(&refused)
    );
    assert!(
        String::from_utf8_lossy(&refused.stderr)
            .contains("served a 'oneagentgraph' line that is not one JSON object"),
        "the refusal does not name what the registry served:\n{}",
        said(&refused)
    );
    // The release job appends this stdout to a Release body whatever is on it,
    // so a partial table here is a record in the notes that nothing established.
    assert!(
        !String::from_utf8_lossy(&refused.stdout).contains("Linked engines"),
        "the refusal still put part of a record on stdout, which the release job appends to \
         the notes verbatim:\n{}",
        said(&refused)
    );
}

/// The marker the note opens with is the one the release job cuts the old
/// section at.
///
/// Two files hold that string: the script writes it, and `release/release.py`
/// trims the existing body from it before appending. Spelled differently in
/// either, nothing fails — a re-run of a release quietly grows a second copy of
/// the table, which is the failure mode this whole change exists to avoid a
/// version of.
#[test]
fn the_marker_the_note_opens_with_is_the_one_the_release_job_replaces() {
    let index = index_serving("marker", &[]);
    let run = linked_engines(&["--index", &index, "--format", "notes"]);
    let notes = String::from_utf8_lossy(&run.stdout);
    let marker = notes
        .lines()
        .next()
        .expect("the note opens with a line of its own");
    assert!(
        marker.starts_with("<!--") && marker.ends_with("-->"),
        "the note does not open with a marker a release job could cut at:\n{}",
        said(&run)
    );

    let release = fs::read_to_string(repo_root().join("release/release.py"))
        .expect("the script that appends the note");
    assert!(
        release.contains(&format!("LINKED_ENGINES_MARKER = '{marker}'")),
        "release/release.py trims the old section at a marker that is not the one the note \
         opens with ({marker}), so re-running a release stacks a second table"
    );
}

/// A lock carrying build metadata is ordered by the release under it, and
/// reported by what it actually says.
///
/// The other half of the same rule. Cargo writes `2.4.0+20260823` into
/// `Cargo.lock` when a crate publishes that way, and read literally it is not a
/// version this check can order at all — `ver_cmp` splits on dots and reads
/// `0+20260823` as a number, so the run refused a lockfile cargo had in fact
/// written. Ordered by the release and reported verbatim, because the spec the
/// refusal prints has to name a copy `cargo update` can find.
#[test]
fn a_lock_carrying_build_metadata_is_ordered_by_the_release_under_it() {
    let engines = but(Engine {
        name: "oneagentgraph",
        requirement: "2.1",
        locked: &["2.4.0+20260823"],
        served: &["2.4.0", "2.5.0"],
        requires: &[],
    });
    let run = linked_engines(&tree("locked-build-metadata", &engines).args());
    assert_eq!(
        run.status.code(),
        Some(1),
        "2.4.0+20260823 orders as 2.4.0, so a lock holding it is behind 2.5.0:\n{}",
        said(&run)
    );
    let report = String::from_utf8_lossy(&run.stderr);
    assert!(
        report.contains(
            "oneagentgraph: links 2.4.0+20260823, but its requirement already permits 2.5.0"
        ),
        "the refusal does not report the version the lock actually spells:\n{}",
        said(&run)
    );
    assert!(
        report.contains("cargo update -p oneagentgraph@2.4.0+20260823"),
        "the refusal prints a spec that names no copy in the lock, so its advice does not \
         run:\n{}",
        said(&run)
    );
}

/// A release carrying build metadata is a release the lock can be behind.
///
/// `2.5.0+20260823` orders as 2.5.0 — cargo ignores build metadata — and
/// crates.io really does serve versions spelled that way. Read as a prerelease
/// and skipped, this check would call a lock at 2.4.0 current against it.
///
/// The requirement here is written with its `^` spelled out, which is the other
/// half of what cargo accepts and what this repository's own pins never use.
#[test]
fn a_release_carrying_build_metadata_is_one_the_lock_can_be_behind() {
    let engines = but(Engine {
        name: "oneagentgraph",
        requirement: "^2.1",
        locked: &["2.4.0"],
        served: &["2.4.0", "2.5.0+20260823"],
        requires: &[],
    });
    let run = linked_engines(&tree("build-metadata", &engines).args());
    assert_eq!(
        run.status.code(),
        Some(1),
        "2.5.0+20260823 is a stable release `^2.1` permits, so a lock at 2.4.0 is behind \
         it:\n{}",
        said(&run)
    );
    assert!(
        String::from_utf8_lossy(&run.stderr)
            .contains("oneagentgraph: links 2.4.0, but its requirement already permits 2.5.0"),
        "the refusal does not name the release with metadata on it as the one permitted:\n{}",
        said(&run)
    );
}

/// Every `onetaskgraph` package a lock carries, as the name and version each one
/// resolved at.
///
/// A list of pairs rather than a map from name to version, because a lock may
/// carry one crate twice and that is the state worth catching: keyed by name
/// alone, the second copy would overwrite the first and the split would read as
/// a single clean resolution.
fn onetaskgraph_packages(lock: &str) -> Vec<(String, String)> {
    let lock: toml::Value = toml::from_str(lock).expect("a lock is TOML");
    lock["package"]
        .as_array()
        .expect("a lock is a list of packages")
        .iter()
        .filter_map(|package| {
            let name = package.get("name")?.as_str()?;
            let version = package.get("version")?.as_str()?;
            (name == "onetaskgraph" || name.starts_with("onetaskgraph-"))
                .then(|| (name.to_owned(), version.to_owned()))
        })
        .collect()
}

fn releases(packages: &[(String, String)]) -> std::collections::BTreeSet<&str> {
    packages
        .iter()
        .map(|(_, version)| version.as_str())
        .collect()
}

/// Every line of `text` that installs an `onetaskgraph` binary, as the release it names —
/// `None` for one that names none.
///
/// Read by the words on the line rather than by one spelling of a command: a line is an
/// install where one word is `install` and another names the package — `onetaskgraph`
/// itself, as `cargo` spells it, or the `onetaskgraph-cli` wheel and package, as `uv`, `pip`
/// and `npm` spell it — whatever order the words come in. The release is the word after a
/// `--version`, or what follows `==` or `@` on the package's own word.
fn onetaskgraph_installs(text: &str) -> Vec<Option<String>> {
    text.lines()
        .filter(|line| !line.trim_start().starts_with('#'))
        .filter_map(|line| {
            let words: Vec<&str> = line
                .split_whitespace()
                .map(|word| word.trim_matches(|c| c == '"' || c == '\'' || c == ';'))
                .collect();
            let package = words.iter().find_map(|word| {
                ["onetaskgraph-cli", "onetaskgraph"]
                    .iter()
                    .find_map(|name| word.strip_prefix(name))
                    .filter(|rest| {
                        rest.is_empty() || rest.starts_with("==") || rest.starts_with('@')
                    })
            })?;
            words.contains(&"install").then(|| {
                words
                    .windows(2)
                    .find(|pair| pair[0] == "--version")
                    .map(|pair| pair[1].to_owned())
                    .or_else(|| {
                        package
                            .strip_prefix("==")
                            .or_else(|| package.strip_prefix('@'))
                            .map(str::to_owned)
                    })
            })
        })
        .collect()
}

/// A lock that resolved the family at two releases is reported as two, and an
/// install naming a release — or naming none — is read as the release it names.
#[test]
fn a_split_family_and_an_install_are_each_read_as_the_releases_they_name() {
    let split = "[[package]]\nname = \"onetaskgraph-core\"\nversion = \"0.2.43\"\n\n\
                 [[package]]\nname = \"onetaskgraph-plugin-api\"\nversion = \"0.2.44\"\n\n\
                 [[package]]\nname = \"serde\"\nversion = \"1.0.0\"\n";
    let packages = onetaskgraph_packages(split);
    assert_eq!(
        packages.len(),
        2,
        "a crate of another family was taken: {packages:?}"
    );
    assert_eq!(
        releases(&packages).len(),
        2,
        "a family split across two releases read as one"
    );
    assert_eq!(
        onetaskgraph_installs(
            "    cargo install onetaskgraph --locked --version 0.2.32\n\
             # cargo install onetaskgraph --version 9.9.9\n\
             cargo install --version 0.2.31 onetaskgraph\n\
             uv tool install onetaskgraph-cli==0.2.30\n\
             npm install -g onetaskgraph-cli@0.2.29\n\
             cargo install onetaskgraph --locked\n\
             cargo install onetaskgraph-core-helper --version 1.0.0\n\
             cargo build --package onetaskgraph\n"
        ),
        vec![
            Some("0.2.32".to_owned()),
            Some("0.2.31".to_owned()),
            Some("0.2.30".to_owned()),
            Some("0.2.29".to_owned()),
            None
        ]
    );
}

/// Every `onetaskgraph` crate this build links is **one** release, the one
/// `[workspace.dependencies]` names, and anything this repository installs as an
/// `onetaskgraph` binary names that release too.
///
/// The lock rather than the manifest, because most of the family is transitive:
/// the manifest binds three crates, and the family is lock-step — each sibling
/// requires the others at exactly its own version — so a lock that split it would
/// not build and one that moved it whole would link a release the manifest does
/// not name. The three direct crates are asserted present as well as pinned: a
/// link quietly dropped would leave this passing over an empty set, which is the
/// one answer it must not give.
///
/// The store is linked, and the binary is installed for one thing only: the
/// template journeys drive the released `onetaskgraph` at the seam `template
/// resolve --json` feeds. So the install half holds that the justfile's
/// `onetaskgraph-version` — which its install recipe names as
/// `{{onetaskgraph-version}}` — is this release, that the justfile does install
/// it, and that every recipe, workflow and script this repository runs names no
/// other release.
#[test]
fn every_onetaskgraph_crate_in_the_lock_is_the_one_release_the_manifest_names() {
    let direct = [
        "onetaskgraph-core",
        "onetaskgraph-plugin-api",
        "onetaskgraph-local-md",
        "onetaskgraph-linear",
    ];
    let pinned: std::collections::BTreeSet<String> =
        direct.iter().map(|name| required(name)).collect();
    assert_eq!(
        pinned.len(),
        1,
        "the manifest pins the onetaskgraph family at more than one release: {pinned:?}"
    );
    let named = pinned.iter().next().expect("one pin");
    let release = named
        .strip_prefix('=')
        .unwrap_or_else(|| panic!("the family is pinned exactly, and `{named}` is not"));

    let lock = fs::read_to_string(repo_root().join("Cargo.lock")).expect("this build's lock");
    let packages = onetaskgraph_packages(&lock);
    for name in direct {
        assert!(
            packages.iter().any(|(linked, _)| linked == name),
            "the lock no longer carries {name}"
        );
    }
    assert_eq!(
        releases(&packages),
        std::collections::BTreeSet::from([release]),
        "the lock resolves the onetaskgraph family at other than the one release \
         [workspace.dependencies] names: {packages:?}"
    );

    let mut automation: Vec<PathBuf> = vec![repo_root().join("justfile")];
    for dir in [".github/workflows", "scripts", "screenshots"] {
        for entry in fs::read_dir(repo_root().join(dir)).expect("an automation directory") {
            let path = entry.expect("a directory entry").path();
            if path.is_file() {
                automation.push(path);
            }
        }
    }
    let justfile = fs::read_to_string(repo_root().join("justfile")).expect("the justfile");
    let pinned_for_journeys = justfile
        .lines()
        .find_map(|line| line.strip_prefix("onetaskgraph-version := "))
        .map(|value| value.trim().trim_matches('"').to_owned())
        .expect("the justfile names the onetaskgraph release its journeys install");
    assert_eq!(
        pinned_for_journeys, release,
        "the justfile installs onetaskgraph {pinned_for_journeys} for the journeys, and the \
         engine links {release}"
    );
    assert!(
        onetaskgraph_installs(&justfile.replace("{{onetaskgraph-version}}", release))
            .contains(&Some(release.to_owned())),
        "the justfile names `onetaskgraph-version` and installs nothing at it"
    );
    for path in automation {
        let Ok(text) = fs::read_to_string(&path) else {
            continue;
        };
        // A recipe names the release through the justfile's own variable, which is
        // held to the linked release above.
        let text = text.replace("{{onetaskgraph-version}}", &pinned_for_journeys);
        for install in onetaskgraph_installs(&text) {
            assert_eq!(
                install.as_deref(),
                Some(release),
                "{} installs an onetaskgraph binary at other than the release the engine \
                 links",
                path.display()
            );
        }
    }
}
