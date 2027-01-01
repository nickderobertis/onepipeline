//! A real `claude` executable, for the journeys that drive the **real**
//! `oneagentgraph`.
//!
//! This double stands one layer further out than the other two, and it stands
//! at the innermost boundary of the whole stack: the paid model turn. Real
//! `oneagentgraph` resolves the graph, prepares the member and runs its turn
//! through `oneharness`'s **library**, and oneharness spawns the harness the
//! member's identity chain selected. That harness is this process, named at
//! oneharness's own `ONEHARNESS_BIN_CLAUDE_CODE` seam.
//!
//! It speaks Claude Code's headless surface — `claude -p [PROMPT]
//! [--input-format text|stream-json] --permission-mode M --output-format json|stream-json
//! [--json-schema S] [--verbose] [--include-partial-messages]` — and answers
//! in the shape oneharness normalizes: for a streaming run, Anthropic
//! content-block lines and a terminal `{"type":"result",…}`; for a buffered
//! one, that result document alone. A run that named a schema gets its
//! validated answer in that document's `structured_output`, which is where the
//! change request body a `pr-author` dispatch drafts comes from.
//!
//! What it *does* with the turn is what a real agent would do with the same
//! prompt: an orchestrator member is told to drive a run with the engine verbs,
//! so this one runs them.

use onepipeline_testfakes as fake;
use std::process::ExitCode;

pub const WORK_FILE: &str = "work.md";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    #[cfg(unix)]
    if args.first().map(String::as_str) == Some("outlive-the-graph") {
        let [_, pid_file] = args.as_slice() else {
            return fake::refuse("outlive-the-graph takes exactly one pid file");
        };
        // SAFETY: this fixture process owns its signal disposition; SIGKILL
        // remains available to the graph's real final reaper and test cleanup.
        if unsafe { libc::signal(libc::SIGTERM, libc::SIG_IGN) } == libc::SIG_ERR {
            fake::fail(&format!(
                "cannot ignore SIGTERM: {}",
                std::io::Error::last_os_error()
            ));
        }
        // The group this survivor runs in is one its starter was given by
        // oneharness, which leads a group of its own for every harness process it
        // runs; that starter exits and the survivor is `init`'s. Registered here,
        // by the one process sure to be in it, before the pid is recorded, so
        // the test owns it however the run ends.
        // SAFETY: `getpgrp` takes nothing and cannot fail.
        let group = unsafe { libc::getpgrp() };
        let group = u32::try_from(group)
            .unwrap_or_else(|_| fake::fail(&format!("{group} is no process group")));
        fake::containment::own_group(group).unwrap_or_else(|error| fake::fail(&error));
        std::fs::write(pid_file, format!("{}\n", std::process::id()))
            .unwrap_or_else(|error| fake::fail(&format!("cannot record outliving pid: {error}")));
        loop {
            std::thread::park();
        }
    }
    // The process a held turn starts once it is released, where `turn.late-child`
    // asks: it records its own pid and runs until something ends it, with every
    // signal's default action, as a provider turn has.
    if args.first().map(String::as_str) == Some("late-child") {
        let [_, pid_file] = args.as_slice() else {
            return fake::refuse("late-child takes exactly one pid file");
        };
        record_own_pid(std::path::Path::new(pid_file));
        loop {
            std::thread::park();
        }
    }
    // The pair `turn.late-orphan` asks for: a parent that exits once
    // `turn.late-parent.exit` is written, and under it a spawner that outlives
    // it and starts a late child once `turn.late-spawn` is.
    if args.first().map(String::as_str) == Some("late-parent") {
        let [_, dir] = args.as_slice() else {
            return fake::refuse("late-parent takes exactly one script directory");
        };
        let dir = std::path::Path::new(dir);
        record_own_pid(&dir.join("turn.late-parent.pid"));
        // Not waited on: this process exits and leaves it to whatever adopts it.
        #[allow(clippy::zombie_processes)]
        start_self(&["late-spawner", &dir.to_string_lossy()]);
        fake::wait_for(&dir.join("turn.late-spawner.pid"));
        fake::wait_for(&dir.join("turn.late-parent.exit"));
        return ExitCode::SUCCESS;
    }
    if args.first().map(String::as_str) == Some("late-spawner") {
        let [_, dir] = args.as_slice() else {
            return fake::refuse("late-spawner takes exactly one script directory");
        };
        let dir = std::path::Path::new(dir);
        record_own_pid(&dir.join("turn.late-spawner.pid"));
        fake::wait_for(&dir.join("turn.late-spawn"));
        let pid_file = dir.join("turn.late-child.pid");
        // Not waited on: it runs until whatever ends the dispatch ends it.
        #[allow(clippy::zombie_processes)]
        start_self(&["late-child", &pid_file.to_string_lossy()]);
        fake::wait_for(&pid_file);
        loop {
            std::thread::park();
        }
    }
    // Before the script directory is required: oneharness probes a resolved
    // binary with `--version` to decide whether the identity is installed, and
    // that probe is not a turn — a double that refused it would report every
    // member's only candidate as `not-installed`.
    if args.iter().any(|arg| arg == "--version") {
        // Inside a confidentiality domain, a release oneharness knows holds a sealed
        // turn's file tools to its live area; everywhere else the double's own.
        if std::env::var_os("ONEHARNESS_DOMAIN").is_some() {
            println!("2.1.337 (Claude Code)");
            return ExitCode::SUCCESS;
        }
        println!("1.0.0 (fake-claude)");
        return ExitCode::SUCCESS;
    }
    let dir = fake::script_dir();
    fake::record(&dir, "claude", &args);

    // Recorded first, so an argv this double refuses is still readable by the
    // journey that has to explain why the member died.
    if let Err(refusal) = declared(&args) {
        return fake::refuse(&refusal);
    }
    if !args.iter().any(|arg| arg == "-p") {
        return fake::refuse("claude is only driven headless here, which is `-p`");
    }
    // Claude Code's `/compact` is a launch of its own — `-p /compact --resume
    // <token> --fork-session` — and no turn. A fork of any other prompt is a
    // forked turn, which nothing here asks for, so it is refused rather than
    // answered as either.
    if args.iter().any(|arg| arg == "--fork-session") {
        if fake::flag(args.as_slice(), "-p").as_deref() != Some("/compact") {
            return fake::refuse("this double forks a conversation only to `/compact` it");
        }
        return compact(&args, &dir);
    }
    let conversation = match Conversation::open(&args, &dir) {
        Ok(conversation) => conversation,
        Err(refusal) => return fake::refuse(&refusal),
    };
    if CONVERSATION.set(conversation).is_err() {
        fake::fail("this launch's conversation was opened twice");
    }
    turn(&args, &dir)
}

/// The conversation this launch files its turn in, when the journey files them.
static CONVERSATION: std::sync::OnceLock<Option<Conversation>> = std::sync::OnceLock::new();

/// The session id the terminal document names when no conversation is filed.
const FIXED_SESSION: &str = "fake-claude-session";

/// One conversation, filed the way Claude Code files its own, so the real
/// `oneharness session context` reads its size and `oneharness compact` forks
/// it: `<CLAUDE_CONFIG_DIR>/projects/<cwd as a directory name>/<token>.jsonl`,
/// one JSON line per message, every assistant line carrying the `usage` the
/// size is read from.
///
/// Opt-in, on the `claude.context-tokens` script, which holds the size each
/// filed turn records: filing is a write into a config directory, and
/// `CLAUDE_CONFIG_DIR` alone is no opt-in, since a suite run from inside Claude
/// Code inherits the operator's own. A launch given `--resume <token>`
/// continues that conversation under the same token, as Claude Code does; any
/// other starts one under a token of its own.
struct Conversation {
    /// The native session id this launch runs under.
    token: ConversationToken,
    transcript: std::path::PathBuf,
    /// The context size each filed turn records.
    tokens: u64,
}

impl Conversation {
    /// This launch's conversation, `None` when the journey files none, or why
    /// it cannot be filed.
    fn open(args: &[String], dir: &std::path::Path) -> Result<Option<Self>, String> {
        let Some(tokens) = filed_size(dir)? else {
            return Ok(None);
        };
        let project = project_dir()?;
        let token = match fake::flag(args, "--resume") {
            Some(token) => ConversationToken::parse(token)?,
            None => ConversationToken::mint(),
        };
        Ok(Some(Self {
            transcript: token.transcript_in(&project),
            token,
            tokens,
        }))
    }

    fn file_turn(&self, prompt: &str, answer: &str) {
        file_lines(
            &self.transcript,
            &[
                serde_json::json!({"type": "user", "sessionId": self.token.as_str(),
                       "message": {"role": "user", "content": prompt}}),
                assistant_line(&self.token, answer, self.tokens),
            ],
        );
    }
}

/// `claude.context-tokens`, read: the size a filed turn records, or `None` when
/// the journey files no conversations.
fn filed_size(dir: &std::path::Path) -> Result<Option<u64>, String> {
    fake::node_script(dir, "claude", "context-tokens")
        .map(|tokens| {
            tokens
                .parse()
                .map_err(|_| format!("claude.context-tokens is not a count: {tokens:?}"))
        })
        .transpose()
}

/// The directory Claude Code files this launch's conversations under: its
/// working directory spelled by oneharness's own [`claude_project_dir_name`],
/// under `CLAUDE_CONFIG_DIR`'s `projects/`. A spelling past Claude Code's length
/// limit is cut and suffixed, as Claude Code cuts and hashes it, so the reader's
/// prefix match is what finds it.
///
/// [`claude_project_dir_name`]: oneharness_core::domain::context::claude_project_dir_name
fn project_dir() -> Result<std::path::PathBuf, String> {
    use oneharness_core::domain::context::{claude_project_dir_name, CLAUDE_PROJECT_DIR_MAX};
    let store = std::env::var_os("CLAUDE_CONFIG_DIR")
        .filter(|dir| !dir.is_empty())
        .ok_or("claude.context-tokens files conversations, and CLAUDE_CONFIG_DIR names no store")?;
    let cwd = std::env::current_dir()
        .and_then(std::fs::canonicalize)
        .map_err(|error| format!("claude has no working directory: {error}"))?;
    let mut name = claude_project_dir_name(&cwd.display().to_string());
    if name.len() > CLAUDE_PROJECT_DIR_MAX {
        name = format!("{}-cut", &name[..CLAUDE_PROJECT_DIR_MAX]);
    }
    let project = std::path::PathBuf::from(store).join("projects").join(name);
    std::fs::create_dir_all(&project)
        .map_err(|error| format!("cannot make {}: {error}", project.display()))?;
    Ok(project)
}

/// A native session id that names one conversation file under the store: one
/// plain file-name component, as oneharness's own reader requires, so joining it
/// can never reach outside the store.
struct ConversationToken(String);

impl ConversationToken {
    /// `token`, when it can name a conversation file.
    fn parse(token: String) -> Result<Self, String> {
        if oneharness_core::domain::context::is_conversation_file_token(&token) {
            Ok(Self(token))
        } else {
            Err(format!("--resume {token:?} names no conversation file"))
        }
    }

    /// A token no other conversation of this host has: the process and the clock.
    fn mint() -> Self {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_nanos());
        Self(format!("fake-claude-{}-{nanos}", std::process::id()))
    }

    fn as_str(&self) -> &str {
        &self.0
    }

    fn transcript_in(&self, project: &std::path::Path) -> std::path::PathBuf {
        project.join(format!("{}.jsonl", self.0))
    }
}

/// One assistant message of a filed conversation, recording `tokens` as the
/// context its model call read.
fn assistant_line(token: &ConversationToken, text: &str, tokens: u64) -> serde_json::Value {
    serde_json::json!({"type": "assistant", "sessionId": token.as_str(),
        "message": {"model": "fake-model", "role": "assistant",
                    "content": [{"type": "text", "text": text}],
                    "usage": {"input_tokens": tokens, "output_tokens": 5,
                              "cache_read_input_tokens": 0,
                              "cache_creation_input_tokens": 0}}})
}

fn file_lines(path: &std::path::Path, lines: &[serde_json::Value]) {
    for line in lines {
        fake::append(path, &line.to_string());
    }
}

/// Claude Code's `/compact` of the conversation `--resume` names, on a fork:
/// the fork's transcript is the original's, a `compact_boundary`, and one
/// assistant line at a tenth of the size, and the stream reports the sizes the
/// way Claude Code's does (`compact_metadata`, `compact_result`) under the
/// fork's token. Recorded under `claude-compact` with the token it compacted
/// and the fork's.
// llmlint: ignore[contracts_have_one_source_or_a_drift_gate] the provider's own
// stream shape, gated as `result` below is: the real `oneharness compact` reads it
// through `oneharness_core::domain::compact::read_claude`, so a field it stops
// reading fails `tests/e2e/observer_follow.rs`'s idle-compaction journey.
fn compact(args: &[String], dir: &std::path::Path) -> ExitCode {
    let compacted = (|| {
        filed_size(dir)?.ok_or("a /compact needs claude.context-tokens to file its fork")?;
        let project = project_dir()?;
        let token = ConversationToken::parse(
            fake::flag(args, "--resume").ok_or("a /compact needs --resume")?,
        )?;
        let original = token.transcript_in(&project);
        let transcript = std::fs::read_to_string(&original)
            .map_err(|error| format!("no conversation at {}: {error}", original.display()))?;
        let before = context_size(&transcript)
            .map_err(|why| format!("{} cannot be compacted: {why}", original.display()))?;
        Ok::<_, String>((project, token, transcript, before))
    })();
    let (project, token, transcript, before) = match compacted {
        Ok(compacted) => compacted,
        Err(refusal) => return fake::refuse(&refusal),
    };
    let after = (before / 10).max(1);
    let fork = ConversationToken::mint();
    fake::record(
        dir,
        "claude-compact",
        &[token.as_str().to_owned(), fork.as_str().to_owned()],
    );
    let filed = fork.transcript_in(&project);
    if let Err(error) = std::fs::write(&filed, &transcript) {
        return fake::refuse(&format!(
            "cannot file the fork {}: {error}",
            filed.display()
        ));
    }
    file_lines(
        &filed,
        &[
            serde_json::json!({"type": "system", "subtype": "compact_boundary", "sessionId": fork.as_str()}),
            assistant_line(&fork, "summary", after),
        ],
    );
    for line in [
        serde_json::json!({"type": "system", "subtype": "init", "session_id": fork.as_str()}),
        serde_json::json!({"type": "system", "subtype": "compact_boundary", "session_id": fork.as_str(),
               "compact_metadata": {"pre_tokens": before, "post_tokens": after}}),
        serde_json::json!({"type": "result", "subtype": "success", "result": "", "session_id": fork.as_str(),
               "compact_result": "success",
               "usage": {"input_tokens": 3, "output_tokens": 2}}),
    ] {
        println!("{line}");
    }
    ExitCode::SUCCESS
}

/// What follows a flag on the argv, as Claude Code's own grammar has it.
///
/// Three cases rather than "takes a value or does not", because `-p` is neither:
/// the prompt after it is optional, and oneharness sends it on stdin whenever a
/// node's task prose is too large for an argv. Named, the reader of [`declared`]
/// no longer has to recognise that one flag by its spelling to parse the line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Takes {
    /// Nothing: the flag is the whole of it.
    Nothing,
    /// A value, which the real CLI refuses to be without.
    AValue,
    /// The prompt, when it came on the argv rather than on stdin.
    ThePromptIfItIsHere,
    /// One value or more, each its own argument, up to the next flag.
    ItsValues,
}

/// The flags the headless surface above is made of, and what follows each.
// llmlint: ignore[contracts_have_one_source_or_a_drift_gate] the same gate as
// `MODES` below, and for the same reason.
const FLAGS: [(&str, Takes); 15] = [
    ("-p", Takes::ThePromptIfItIsHere),
    ("--input-format", Takes::AValue),
    ("--permission-mode", Takes::AValue),
    ("--output-format", Takes::AValue),
    // A two-party member's agent side: oneharness delivers onejudge's `--system`
    // through Claude Code's native system flag — inline, or since
    // `oneharness-core` 0.34 as a file when it is large enough to threaten the
    // argv ceiling.
    ("--append-system-prompt", Takes::AValue),
    ("--append-system-prompt-file", Takes::AValue),
    // What a structured-output run is: oneharness names the schema file the
    // member's own config declared, and prefers the answer validated against it
    // over anything it could extract from the turn's text.
    ("--json-schema", Takes::AValue),
    ("--verbose", Takes::Nothing),
    // Since `oneharness-core` 0.36 a streaming run also asks for each model
    // call's `message_delta`, the only event carrying that call's final
    // `output_tokens`. The real CLI takes it as a switch beside `--verbose`;
    // this double streams no partial events.
    ("--include-partial-messages", Takes::Nothing),
    // A continued conversation: oneharness resumes the native session its store
    // recorded, and `oneharness compact` resumes it onto a fork. Only a journey
    // that files conversations (`claude.context-tokens`) gives either a meaning;
    // without one every turn answers under the one fixed session id.
    ("--resume", Takes::AValue),
    ("--fork-session", Takes::Nothing),
    // A read-only run, which is what a harness-backed judge side is: oneharness
    // narrows Claude Code's built-in set to the read-only tools, as one list of
    // names. This double calls no tool, so the names are taken and not read.
    ("--tools", Takes::ItsValues),
    // A sealed run: oneharness withholds the network tools, reads no MCP
    // configuration but the run's own, and hands Claude Code the settings file
    // that holds its file tools and its sandbox to the live area. This double
    // calls no tool, so each is taken and not read.
    ("--disallowedTools", Takes::AValue),
    ("--strict-mcp-config", Takes::Nothing),
    ("--settings", Takes::AValue),
];

/// Refuses an argv the real `claude` would not take.
///
/// The value checks in `turn` are about a flag oneharness chose the *wrong*
/// value for; this is about one it should not be sending at all. Both are the
/// same property, which is the only thing a double is worth: where the real CLI
/// says no, this one has to. An argument waved through here is one no journey
/// can catch — oneharness grows a flag Claude Code does not take, every member
/// settles green, and the first thing that ever says otherwise is a provider.
fn declared(args: &[String]) -> Result<(), String> {
    let mut at = 0;
    while at < args.len() {
        let arg = &args[at];
        let Some((_, takes)) = FLAGS.iter().find(|(name, _)| name == arg) else {
            return Err(format!("claude takes no argument {arg:?}"));
        };
        at += 1;
        match takes {
            Takes::Nothing => {}
            // Refused here rather than left to the read in `turn`: an option
            // with nothing after it is indistinguishable, to every `fake::flag`
            // below, from one that was never sent — so an optional one would be
            // waved through, and the required ones would end the process on a
            // misconfiguration exit that says the *test* was set up wrongly
            // rather than that oneharness sent this.
            Takes::AValue if at == args.len() => {
                return Err(format!(
                    "claude's {arg} takes a value, and nothing followed it"
                ))
            }
            Takes::AValue => at += 1,
            Takes::ItsValues => {
                let named = args[at..]
                    .iter()
                    .take_while(|next| !next.starts_with('-'))
                    .count();
                if named == 0 {
                    return Err(format!(
                        "claude's {arg} takes a value, and nothing followed it"
                    ));
                }
                at += named;
            }
            Takes::ThePromptIfItIsHere => {
                if args.get(at).is_some_and(|next| !next.starts_with('-')) {
                    at += 1;
                }
            }
        }
    }
    Ok(())
}

/// The `--permission-mode` values oneharness maps its own modes onto.
// llmlint: ignore[contracts_have_one_source_or_a_drift_gate] this is a copy of a
// *provider's* CLI, which no crate in this dependency graph declares as data —
// oneharness's mapping onto it is a private function in `domain::harness`, and the
// values themselves are Claude Code's. The reconciling gate is not a shared
// constant but `tests/e2e/dispatch.rs`: it drives the real `oneagentgraph` and the
// real `oneharness_core` against this binary, so a mode oneharness starts sending
// that is not below is a refusal there rather than a double that reads differently.
const MODES: [&str; 5] = [
    "plan",
    "dontAsk",
    "acceptEdits",
    "bypassPermissions",
    "auto",
];

/// The `--output-format` values oneharness names for this harness: the buffered
/// document its `output_format` selects, and the stream its `events_format` does.
///
/// `text` is not one of them and is refused: oneharness never asks Claude Code
/// for it, and a double that accepted it would have to answer in a format nothing
/// here produces.
// llmlint: ignore[contracts_have_one_source_or_a_drift_gate] the same gate as
// `MODES` above, and for the same reason.
const FORMATS: [&str; 2] = ["json", "stream-json"];

/// The `--input-format` values oneharness names: `text`, which is how it says the
/// prompt it is about to send — on the argv or on stdin — is prose, and
/// `stream-json`, which is how a **control-enabled** run sends it: the prompt is
/// the first `user` frame of a stream that stays open for out-of-band control
/// frames. This double reads that frame and nothing after it — see
/// [`streamed_prompt`].
// llmlint: ignore[contracts_have_one_source_or_a_drift_gate] the same gate as
// `MODES` above, and for the same reason.
const INPUT_FORMATS: [&str; 2] = ["text", "stream-json"];

fn turn(args: &[String], dir: &std::path::Path) -> ExitCode {
    let Some(Asked { prompt, images }) = asked(args) else {
        return fake::refuse("claude -p was given no prompt, on the argv or on stdin");
    };
    // Both are decisions `oneharness` made rather than values it passed through:
    // the mode comes off the member's resolved config and the format off whether
    // its run streams. Checked against what the real CLI accepts, not merely for
    // presence — a value the real `claude` refuses has to be refused here too, or
    // a member prepared with one settles green against a double and dies against
    // a provider.
    let Some(mode) = fake::flag(args, "--permission-mode") else {
        return fake::refuse("claude -p requires --permission-mode");
    };
    if !MODES.contains(&mode.as_str()) {
        return fake::refuse(&format!("claude takes no --permission-mode {mode:?}"));
    }
    let Some(format) = fake::flag(args, "--output-format") else {
        return fake::refuse("claude -p requires --output-format");
    };
    if !FORMATS.contains(&format.as_str()) {
        return fake::refuse(&format!("claude takes no --output-format {format:?}"));
    }
    // Optional, unlike the two above: oneharness sends it only when it has
    // decided how the prompt travels, so its absence is a live case and only a
    // value it did send is checked.
    if let Some(input) = fake::flag(args, "--input-format") {
        if !INPUT_FORMATS.contains(&input.as_str()) {
            return fake::refuse(&format!("claude takes no --input-format {input:?}"));
        }
    }
    let streaming = format == "stream-json";
    // The working directory is `oneharness run --cwd` as it now reaches the
    // harness: the member's own worktree, entered by the process that spawned
    // this one. A turn that wrote its work anywhere else would leave a
    // publication with nothing to publish.
    let cwd = match std::env::current_dir() {
        Ok(cwd) => cwd,
        Err(error) => return fake::refuse(&format!("claude has no working directory: {error}")),
    };
    let member = std::env::var(fake::MEMBER_ENV).unwrap_or_default();
    // Empty for the observer graph's turns, which are not node dispatches and are
    // promised nothing. This program cannot tell those two apart — the variable's
    // absence is the only signal it has — so what refuses a *dispatch* given
    // nothing is `fake-oneagentgraph`, which knows it is one; what happens here is
    // that a value present is held to the whole promise, at the turn.
    let scratch = scratch_reading(&prompt, "entered");
    fake::record(
        dir,
        "claude-turn",
        &[
            prompt.clone(),
            cwd.display().to_string(),
            member,
            scratch.clone(),
        ],
    );
    // The images beside the prompt they arrived with, each as its label and then its
    // base64 bytes, in the order the frame carries them.
    if !images.is_empty() {
        let attached = images
            .into_iter()
            .flat_map(|image| [image.label, image.data]);
        let recorded: Vec<String> = std::iter::once(prompt.clone()).chain(attached).collect();
        fake::record(dir, "claude-images", &recorded);
    }
    // The system text beside the prompt it arrived with, where the turn was given
    // one: a two-party member's agent side carries onejudge's instructions there,
    // and oneharness delivers a run's required skills through the same channel.
    // Its own record rather than a fifth field of the turn above, which every
    // journey reading a turn is written against.
    match system_text(args) {
        Ok(Some(system)) => fake::record(dir, "claude-system", &[prompt.clone(), system]),
        Ok(None) => {}
        Err(why) => return fake::refuse(&why),
    }
    // What this turn's own environment holds, where a journey asks
    // (`turn.report-env`): the harness process is where an `env_from` target
    // lands, so what the dispatch-env hook supplied is read off the turn that
    // was handed it. Keyed by the prompt, which is what tells one node's turn
    // from another's.
    fake::report_env(dir, "turn", &prompt);
    // `turn.gh` is the GitHub call a journey has each kind of turn make through the `gh` on
    // its `PATH`, as an agent's own shell tool call would: one line per kind,
    // `<what its prompt carries>\t<who>`, each run once as `gh api usage/<who>` under a
    // harness session id of the turn's own, as a nested agent-harness session exports one.
    if let Some(kinds) = fake::node_script(dir, "turn", "gh") {
        for (carries, who) in kinds.lines().filter_map(|line| line.split_once('\t')) {
            // Once per kind, however many turns its prompt is carried by: the marker is the claim.
            let first = || {
                std::fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(dir.join(format!("turn.gh.{who}.ran")))
                    .is_ok()
            };
            if !prompt.contains(carries) || !first() {
                continue;
            }
            let ran = std::process::Command::new("gh")
                .args(["api", &format!("usage/{who}")])
                .env("CLAUDE_CODE_SESSION_ID", format!("nested-{who}"))
                .stdout(std::process::Stdio::null())
                .status();
            if !ran.as_ref().is_ok_and(|status| status.success()) {
                return fake::refuse(&format!("turn.gh's `gh api usage/{who}` failed: {ran:?}"));
            }
            fake::record(dir, "turn-gh", &[who.to_owned()]);
        }
    }

    // `turn.concurrent` holds every worker turn until the number of them it names
    // are all inside their own dispatch, and then makes each one look again. A
    // hold cannot say this: released from outside it proves only that a turn was
    // somewhere, while a barrier releases when every party is running, so the
    // second reading below is taken at an instant when all of them were. That is
    // the whole of "throughout its dispatch" — a per-dispatch value that another
    // dispatch could overwrite would be overwritten by then.
    if !scratch.is_empty() {
        if let Some(parties) = fake::node_script(dir, "turn", "concurrent") {
            let parties = parties
                .trim()
                .parse::<std::num::NonZeroUsize>()
                .unwrap_or_else(|error| {
                    fake::fail(&format!("turn.concurrent is not a party count: {error}"))
                });
            // The party is the scratch directory itself, so what the barrier
            // file holds afterwards is the set of directories that were live at
            // one instant — the fact under test, recorded by the turns rather
            // than inferred from them.
            fake::barrier(&dir.join("turn.concurrent.arrived"), &scratch, parties);
            scratch_reading(&prompt, "beside the others");
        }
    }

    // Stamp a process to the graph-run root, above this member's scratch. The
    // member's own teardown therefore leaves it alone and the graph's final
    // teardown is the first real reaper that owns it.
    #[cfg(unix)]
    if dir.join("harness.outlives-graph").exists() && !prompt.contains("Observe this run") {
        let scratch = std::env::var("ONEAGENTGRAPH_SCRATCH_DIR")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|error| fake::fail(&format!("the turn has no scratch: {error}")));
        let run_root = scratch
            .parent()
            .and_then(std::path::Path::parent)
            .unwrap_or_else(|| fake::fail("the member scratch has no graph-run root"));
        let pid_file = dir.join("harness.outlives-graph.pid");
        // Who started it, so a journey can tell when the survivor has outlived
        // the double that made it.
        std::fs::write(
            dir.join("harness.outlives-graph.by"),
            format!("{}\n", std::process::id()),
        )
        .unwrap_or_else(|error| fake::fail(&format!("cannot record this turn's pid: {error}")));
        let exe = std::env::current_exe()
            .unwrap_or_else(|error| fake::fail(&format!("fake claude has no image: {error}")));
        // Not waited on, and that is the whole point: this child is stamped to
        // the graph-run root so it is still alive when the member's teardown
        // runs, and the graph's own final teardown is the first reaper that owns
        // it. Waiting here would reap it in this process and the fixture would
        // assert about a process that had already gone.
        #[allow(clippy::zombie_processes)]
        std::process::Command::new(exe)
            .args(["outlive-the-graph", &pid_file.to_string_lossy()])
            .env("ONEAGENTGRAPH_SCRATCH_DIR", run_root)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap_or_else(|error| fake::fail(&format!("cannot outlive the graph: {error}")));
        fake::wait_for(&pid_file);
    }

    // A worker turn that leaves something behind in the worktree it was given.
    // Only when scripted, and only for the worker: a publication needs a diff —
    // `onevcs publish` on a clean tree publishes nothing and says so — and a
    // journey that means to reach a real change request has to have a turn that
    // made one. Every other journey here is about the dispatch, and a file
    // appearing in a worktree unasked would be a change nobody made.
    let observing = prompt.contains("Observe this run");
    // `harness.login-refused` is the identity that was never authenticated: the
    // worker's turn ends before any model is reached, on the terminal document
    // Claude Code answers with. Never the observer's, whose turn is not the
    // dispatch a journey is asking about.
    if !observing && fake::node_script(dir, "harness", "login-refused").is_some() {
        println!("{}", login_refusal());
        return ExitCode::from(1);
    }
    // `harness.says` is what a sealed worker's turn — one run inside a domain —
    // reasons, runs and says beyond its fixed words: a journey's synthetic canary,
    // carried by every kind of record a turn streams. Never a drafter's, nor an
    // observer's.
    // Said first, before any tool call the turn makes, so what it runs afterwards
    // happens in a session whose history already holds it.
    if streaming
        && std::env::var_os("ONEHARNESS_DOMAIN").is_some()
        && !prompt.contains("Observe this run")
        && !prompt.contains("Read this branch's diff")
    {
        if let Some(says) = fake::node_script(dir, "harness", "says") {
            fake::record(dir, "claude-says", std::slice::from_ref(&says));
            activity(&says);
            tool_call(7, &format!("echo {says}"));
            println!(
                "{}",
                serde_json::json!({
                    "type": "assistant",
                    "message": {"content": [{"type": "text", "text": says}]},
                })
            );
        }
    }
    if !observing {
        if let Some(body) = fake::node_script(dir, "harness", "work") {
            // `harness.work-file` names another file, for a turn that must change something
            // its node's earlier turns did not touch — a rework a draft stacked on it then
            // restacks over without a conflict.
            let file = fake::node_script(dir, "harness", "work-file")
                .map(|file| file.trim().to_owned())
                .filter(|file| !file.is_empty())
                .unwrap_or_else(|| WORK_FILE.to_owned());
            let path = cwd.join(file);
            // `harness.work-per-task` adds the line the task opens its `## What` with, so
            // each node of a plan writes something its parent's branch does not already
            // carry: one body for every turn leaves a node stacked on another with nothing
            // to publish.
            let body = match fake::node_script(dir, "harness", "work-per-task") {
                Some(_) => format!("{body}\n{}", what_the_task_says(&prompt)),
                None => body,
            };
            // `harness.work-anew` numbers every turn it writes, so a node dispatched again
            // changes the tree its last attempt left rather than writing it over unaltered.
            let body = match fake::node_script(dir, "harness", "work-anew") {
                Some(_) => format!("{body}\nturn {}", fake::count(dir, "harness.work-anew")),
                None => body,
            };
            if let Err(error) = std::fs::write(&path, format!("{body}\n")) {
                return fake::refuse(&format!("cannot write {}: {error}", path.display()));
            }
            // Recorded where every other thing a double did is recorded: a
            // publication that turns out to have had nothing to publish is
            // asked, first, whether the turn before it wrote anything.
            fake::record(dir, "claude-work", &[path.display().to_string()]);
        }
        // `harness.shell` is a command the worker's turn runs in its worktree, as a
        // real agent's shell tool call would: committing, deleting, writing bytes.
        // A command that fails fails the turn's double outright.
        // Never a drafter's, a supervisor's or an evaluator's turn, which read the
        // work and change nothing; and once, as one worker turn's tool call.
        let worker = !prompt.contains("Read this branch's diff")
            && !prompt.contains(fake::SUPERVISOR_OPENING)
            && !prompt.contains(fake::EVALUATOR_OPENING);
        if let Some(command) = fake::node_script(dir, "harness", "shell")
            .filter(|_| worker && !dir.join("harness.shell.ran").exists())
        {
            let _ = std::fs::write(dir.join("harness.shell.ran"), "");
            let ran = std::process::Command::new("sh")
                .args(["-c", &command])
                .current_dir(&cwd)
                .status();
            if !ran.as_ref().is_ok_and(|status| status.success()) {
                return fake::refuse(&format!("harness.shell did not succeed: {ran:?}"));
            }
            fake::record(dir, "claude-shell", &[cwd.display().to_string()]);
        }
        // The turn that stops and asks its manager, through the operator's
        // `ask-manager` wrapper — which runs *inside this process*, and reads the
        // run it addresses out of this process's own environment. Scripted, and
        // never for the observer: a monitor member watches and asks nothing.
        if let Some(question) = fake::node_script(dir, "harness", "asks") {
            fake::ask_manager(&question);
        }
    }

    // The turn itself. The monitor member's prompt says it is watching the run,
    // so this turn watches it — the same work the `oneagentgraph` double does
    // when it is standing in for the whole sibling. It changes nothing: no
    // engine verb exists for it to run.
    //
    // `harness.fail` is the other way a turn ends: it did the work and did not
    // get there. Scripted rather than inferred, because a turn that fails
    // *after* it has started and streamed is its own case — a member settles on
    // the pair of a non-zero exit and an errored result document, and that pair
    // is what a caller reading the graph's settlement sees. Without it the only
    // failing member this suite could produce was one that refused on the way
    // in, which never reaches a settlement at all.
    let outcome = if fake::node_script(dir, "harness", "fail").is_some()
        || (observing && fake::observe(dir) != ExitCode::SUCCESS)
    {
        Outcome::TurnFailed
    } else {
        Outcome::Answered
    };
    // What an observing turn goes on with once its watch is let go: recorded
    // after the hold rather than with the turn's opening, so a journey that ended
    // the run's driver while the watch was held reads the observer acting on its
    // task after that driver was gone.
    if observing {
        fake::record(dir, "claude-observed", std::slice::from_ref(&prompt));
        // `observed.hold` keeps the observing turn open past that record until
        // `observed.go`. A test's observer graph is one member and one turn, so
        // its process ends soon after the turn does. Without this hold, a journey
        // that asks whether the observer is still alive after it has acted would
        // be racing the observer's normal exit, not checking how long it lives.
        if dir.join("observed.hold").exists() {
            fake::wait_for(&dir.join("observed.go"));
        }
    }
    // `thought.hold` and `said.hold` hold a worker turn open just after it has
    // reasoned and just after it has spoken, each until its `.go` gate: the two
    // moments a live readout of a running dispatch has the agent's own words,
    // rather than a tool, as the last thing it did.
    let hold_at = |gate: &str| {
        if !observing && dir.join(format!("{gate}.hold")).exists() {
            fake::wait_for(&dir.join(format!("{gate}.go")));
        }
    };
    // `turn.shell` is the command one worker turn's own tool call runs, where
    // `harness.shell` runs before any: what the files it changes are recorded against.
    let shell = fake::node_script(dir, "turn", "shell")
        .filter(|_| streaming && !observing && !dir.join("turn.shell.ran").exists())
        .filter(|_| {
            !prompt.contains("Read this branch's diff")
                && !prompt.contains(fake::SUPERVISOR_OPENING)
                && !prompt.contains(fake::EVALUATOR_OPENING)
        });
    if streaming {
        thinking();
        hold_at("thought");
        match &shell {
            Some(command) => shell_call(dir, &cwd, command),
            None => tool_call(1, "echo the turn ran"),
        }
    }
    // A worker turn that reports again after a hold: what a live readout of a
    // running dispatch is read against. The first event proves the stream
    // arrives; a second, released while the node is still in flight, proves the
    // readout *advances*. The driver's own turn is left alone — it is the
    // member running the engine verbs, not the one being watched. Where
    // `turn.hold-what` names a task, only that task's turn is held: a journey
    // holding one node in flight must not also hold another node's turn the
    // engine dispatches again after a failed publication.
    if !observing && dir.join("turn.hold").exists() && held_here(dir, &prompt) {
        // `turn.late-orphan` names a task, and that task's held turn starts a
        // `late-parent` and the `late-spawner` under it before it holds: a
        // process whose parent a journey can end and which it can then have
        // start another, as a member handed to `init` mid-stop would.
        if fake::node_script(dir, "turn", "late-orphan")
            .is_some_and(|what| what_the_task_says(&prompt) == what)
        {
            // Not waited on: it exits when the journey says, and nothing reaps it.
            #[allow(clippy::zombie_processes)]
            start_self(&["late-parent", &dir.to_string_lossy()]);
            fake::wait_for(&dir.join("turn.late-spawner.pid"));
        }
        // `turn.ptracer` holds the pid of a process this turn lets trace it, and
        // the late-child turn waits until that tracer says it is attached: a turn
        // that takes a stop signal and runs on, since its tracer may keep it
        // running, as a stop can meet one that has not yet stopped.
        #[cfg(target_os = "linux")]
        if fake::node_script(dir, "turn", "late-child")
            .is_some_and(|what| what_the_task_says(&prompt) == what)
        {
            if let Some(tracer) = fake::node_script(dir, "turn", "ptracer") {
                let tracer: libc::c_ulong = tracer.trim().parse().unwrap_or_else(|_| {
                    fake::fail(&format!("turn.ptracer is not a pid: {tracer}"))
                });
                // SAFETY: `PR_SET_PTRACER` takes a pid by value and touches no
                // memory this call owns.
                if unsafe { libc::prctl(libc::PR_SET_PTRACER, tracer, 0, 0, 0) } != 0 {
                    fake::fail("cannot name this turn's tracer");
                }
                record_own_pid(&dir.join("turn.traceable.pid"));
                fake::wait_for(&dir.join("turn.traced"));
            }
        }
        // `turn.activity` holds a number of milliseconds: a held turn that keeps
        // working, one reasoning block on that clock until it is released, each
        // naming its own emission instant so a measurement can time how long the
        // line took to reach the run's journal (`tests/journal_workload`), and each
        // recorded as emitted, so one that never reached it is counted too.
        match fake::node_script(dir, "turn", "activity") {
            Some(every) if streaming => {
                let every = match every.trim().parse::<u64>() {
                    Ok(millis) if millis > 0 => std::time::Duration::from_millis(millis),
                    _ => fake::fail(&format!(
                        "turn.activity holds {every:?}, which is not a positive number of milliseconds"
                    )),
                };
                let mut nth = 0u64;
                fake::wait_for_any_ticking(&[dir.join("turn.go")], every, &mut || {
                    nth += 1;
                    let emitted = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map_or(0, |since| since.as_millis());
                    let mark = format!("{nth} {emitted} {}", std::process::id());
                    activity(&format!("{} {mark}", fake::ACTIVITY_MARK));
                    // Every block emitted, whether or not it ever reaches the journal.
                    fake::append(&dir.join("activity-emitted.txt"), &mark);
                });
            }
            // What a call changed is relayed as the harness next writes a line, and a
            // real one goes on writing lines that are no activity.
            _ if shell.is_some() => fake::wait_for_any_ticking(
                &[dir.join("turn.go")],
                std::time::Duration::from_millis(100),
                &mut || {
                    println!(
                        "{}",
                        serde_json::json!({"type": "system", "subtype": "status"})
                    )
                },
            ),
            _ => fake::wait_for(&dir.join("turn.go")),
        }
        // `turn.late-child` names a task, and that task's released turn starts a
        // process of its own and records its pid in `turn.late-child.pid`: a
        // process the dispatch started at a moment the journey chose, such as
        // after a stop has listed the tree.
        if fake::node_script(dir, "turn", "late-child")
            .is_some_and(|what| what_the_task_says(&prompt) == what)
        {
            let pid_file = dir.join("turn.late-child.pid");
            // Not waited on: it runs until whatever ends the dispatch ends it.
            #[allow(clippy::zombie_processes)]
            start_self(&["late-child", &pid_file.to_string_lossy()]);
            fake::wait_for(&pid_file);
        }
        if streaming {
            tool_call(2, "cargo llvm-cov --workspace");
        }
        // Held again, so the node is *still in flight* when the second reading
        // is taken: a readout that only advances as the dispatch ends proves
        // nothing about supervising a live one.
        fake::wait_for(&dir.join("turn.settle"));
    }
    if streaming {
        assistant_text();
        hold_at("said");
    }
    if let Some(Some(conversation)) = CONVERSATION.get() {
        conversation.file_turn(&prompt, outcome.text(&prompt));
    }
    result(outcome, &prompt, args, dir);
    outcome.exit_code()
}
/// The system text a turn was handed as the file its flag names, which is how
/// `oneharness run` delivers one: onejudge's instructions for a two-party
/// member's agent side, and after them the run's required skills.
///
/// A file that cannot be read is refused: the real `claude` does not start a turn
/// on a system file it cannot open.
// llmlint: ignore[contracts_have_one_source_or_a_drift_gate] the same provider CLI as
// `FLAGS` above, gated by `tests/e2e/node_skills.rs`: its delivery journeys run the
// released `oneharness` against this binary and refuse a worker that recorded no system
// text, so a transport oneharness stops using turns those journeys red.
fn system_text(args: &[String]) -> Result<Option<String>, String> {
    let Some(file) = fake::flag(args, "--append-system-prompt-file") else {
        return Ok(None);
    };
    std::fs::read_to_string(&file)
        .map(Some)
        .map_err(|error| format!("claude cannot read --append-system-prompt-file {file}: {error}"))
}

/// Read the scratch directory this turn was given, prove a value present is
/// usable, and answer what was read.
///
/// A *use* rather than a look, for a value that is there: the promise is a
/// directory that is there and writable while the dispatch runs, and writing is
/// the only way to find out. Each reading is recorded under the phase it was
/// taken in, so a journey can compare two readings of one turn as well as two
/// turns' readings of their own.
///
/// The empty string where the variable is unset, recorded as the reading it is
/// and judged no further. That is the observer graph's turns, which are not node
/// dispatches and are promised nothing — and this program has no way to tell one
/// of those from a node dispatch that was wrongly given nothing, because the
/// variable is the only thing it is told. `fake-oneagentgraph` is where that
/// second case refuses, since a dispatch is what that program *is*.
fn scratch_reading(prompt: &str, phase: &str) -> String {
    let dir = fake::script_dir();
    let scratch = std::env::var("ONEPIPELINE_NODE_SCRATCH_DIR").unwrap_or_default();
    if !scratch.is_empty() {
        let at = std::path::Path::new(&scratch);
        if !at.is_absolute() || !at.is_dir() {
            fake::fail(&format!(
                "this turn was given the scratch directory {scratch:?}, which is not an \
                 absolute path to a directory that exists"
            ));
        }
        if let Err(error) =
            std::fs::write(at.join(format!("turn-{}", fake::segment(phase))), prompt)
        {
            fake::fail(&format!(
                "this turn cannot write to the scratch directory {scratch:?} it was given: \
                 {error}"
            ));
        }
    }
    fake::record(
        &dir,
        "claude-scratch",
        &[prompt.to_owned(), phase.to_owned(), scratch.clone()],
    );
    scratch
}

/// What a turn was asked: its prompt, and the images attached to it in order.
struct Asked {
    prompt: String,
    images: Vec<LabelledImage>,
}

impl Asked {
    /// A prompt with no image beside it, or `None` when it is blank.
    fn text(prompt: String) -> Option<Self> {
        Self::with_images(prompt, Vec::new())
    }

    fn with_images(prompt: String, images: Vec<LabelledImage>) -> Option<Self> {
        (!prompt.trim().is_empty()).then_some(Self { prompt, images })
    }
}

/// One attached image: the text block directly before it, and its base64 bytes.
struct LabelledImage {
    label: String,
    data: String,
}

/// What this turn was asked.
///
/// Claude Code takes it as the positional after `-p`, and off **stdin** when
/// oneharness decides the prompt is too large for an argv — which a node's task
/// prose reaches easily, so both forms are live here rather than only the one
/// that is easier to read.
fn asked(args: &[String]) -> Option<Asked> {
    let at = args.iter().position(|arg| arg == "-p")?;
    match args.get(at + 1) {
        Some(next) if !next.starts_with('-') => Asked::text(next.clone()),
        _ if fake::flag(args, "--input-format").as_deref() == Some("stream-json") => {
            streamed_prompt()
        }
        _ => {
            use std::io::Read;
            let mut text = String::new();
            std::io::stdin().read_to_string(&mut text).ok()?;
            Asked::text(text)
        }
    }
}

/// The prompt of a control-enabled run, or of a run with images: the first `user`
/// frame on stdin, in the shape oneharness's own `prompt_frame` and
/// `claude_image_frame` write.
///
/// Once it is read this double closes its stdin, which makes it a harness that
/// offers **no out-of-band control**: oneharness keeps the stream open to write
/// a `control_request` into the turn, and a frame written to a harness that no
/// longer reads is refused, so an interrupt reports that it reached no turn. That
/// is the harness every single-sided journey here has always run against — deaf
/// to the ask, so a held turn is still there when a cancellation's deadline
/// arrives — and closing is what keeps it so now that oneharness asks for
/// control of every turn it can.
fn streamed_prompt() -> Option<Asked> {
    use std::io::BufRead;
    let mut stdin = std::io::stdin().lock();
    let mut line = String::new();
    let asked = loop {
        line.clear();
        if stdin.read_line(&mut line).ok()? == 0 {
            return None;
        }
        if line.trim().is_empty() {
            continue;
        }
        // Validated rather than skipped: Claude Code refuses a stream-json line
        // that is not a frame, so a harness writing one has to fail here too.
        let frame = serde_json::from_str::<serde_json::Value>(&line).unwrap_or_else(|error| {
            fake::fail(&format!(
                "claude --input-format stream-json read a line that is not JSON ({error}): {line}"
            ))
        });
        let Some(kind) = frame.get("type").and_then(serde_json::Value::as_str) else {
            fake::fail(&format!(
                "a stream-json line is not a frame object naming its type: {frame}"
            ));
        };
        // The account handshake oneharness opens a sealed API-key run with: answered
        // as Claude Code answers it under an `ANTHROPIC_API_KEY`, and only when the
        // process holds one — a key-less process is a subscription login.
        if kind == "control_request" && frame["request"]["subtype"] == "initialize" {
            let keyed = std::env::var("ANTHROPIC_API_KEY").is_ok_and(|key| !key.is_empty());
            let account = if keyed {
                serde_json::json!({"apiKeySource": "ANTHROPIC_API_KEY", "apiProvider": "firstParty", "tokenSource": "none"})
            } else {
                serde_json::json!({"apiProvider": "firstParty", "tokenSource": "claude.ai"})
            };
            println!(
                "{}",
                serde_json::json!({
                    "type": "control_response",
                    "response": {
                        "request_id": frame["request_id"],
                        "subtype": "success",
                        "response": {"account": account},
                    },
                })
            );
            continue;
        }
        if kind != "user" {
            continue;
        }
        let Some(blocks) = frame["message"]["content"].as_array() else {
            fake::fail(&format!(
                "a stream-json user frame carries no content block array: {frame}"
            ));
        };
        break asked_in(blocks);
    };
    drop(stdin);
    deaf_to_control();
    asked
}

/// Whether `data` is base64 of a PNG the linked core can read the size of.
fn is_base64_png(data: &str) -> bool {
    use base64::Engine as _;
    use oneharness_core::domain::lean::{ImageFormat, ImageInput};
    base64::engine::general_purpose::STANDARD
        .decode(data)
        .is_ok_and(|bytes| {
            ImageInput::from_bytes("", "", &bytes)
                .is_some_and(|image| image.format() == ImageFormat::Png)
        })
}

/// The content blocks of one `user` frame, read: a text block directly before an
/// image is that image's label, and every other text block is the prompt's.
// llmlint: ignore[contracts_have_one_source_or_a_drift_gate] the provider's wire shape,
// gated by `tests/e2e/dispatch.rs`'s artifacts journey: the released `oneharness` writes
// these frames, so a shape it stops writing is a refusal here or an image missing there.
fn asked_in(blocks: &[serde_json::Value]) -> Option<Asked> {
    let mut prompt = String::new();
    let mut images = Vec::new();
    // The text block just read, until what follows it says whose it is.
    let mut last: Option<&str> = None;
    for block in blocks {
        match (block["type"].as_str(), block["text"].as_str()) {
            (Some("text"), Some(text)) => prompt.push_str(last.replace(text).unwrap_or_default()),
            (Some("image"), None) => {
                let source = &block["source"];
                let (Some("base64"), Some("image/png"), Some(data)) = (
                    source["type"].as_str(),
                    source["media_type"].as_str(),
                    source["data"].as_str().filter(|data| is_base64_png(data)),
                ) else {
                    fake::fail("a stream-json image block carries no base64 PNG");
                };
                let Some(label) = last.take() else {
                    fake::fail("a stream-json image block follows no text block labelling it");
                };
                images.push(LabelledImage {
                    label: label.to_owned(),
                    data: data.to_owned(),
                });
            }
            _ => fake::fail(&format!(
                "a stream-json user frame carries a block that is neither text nor an image: {block}"
            )),
        }
    }
    prompt.push_str(last.unwrap_or_default());
    Asked::with_images(prompt, images)
}

/// Stop reading stdin, so nothing written to it later reaches this process.
#[cfg(unix)]
fn deaf_to_control() {
    // SAFETY: descriptor 0 is this process's stdin, which nothing in it reads
    // again — the only handle on it was the lock dropped above.
    unsafe {
        libc::close(0);
    }
}

/// Elsewhere there is no unix descriptor to close; oneharness opens no control
/// socket off unix either, so nothing writes a control frame.
#[cfg(not(unix))]
fn deaf_to_control() {}

/// One streamed tool call, as an Anthropic content block.
///
/// The shape oneharness's own normalizer reads a `tool_call` out of — a
/// `tool_use` block on an assistant message — rather than any envelope of this
/// suite's own devising.
// llmlint: ignore[contracts_have_one_source_or_a_drift_gate] a provider's wire
// shape, which no crate here declares as data. Its gate is
// `tests/e2e/dispatch.rs`'s `transcript_renders_a_real_dispatched_turns_tools_and_words`:
// the real `oneharness_core` normalizes these lines, so a shape it stops reading
// is a transcript missing its tools rather than a double nobody checks.
fn tool_call(index: u64, command: &str) {
    ask(index, command);
    observation(index);
}

/// The ask alone, for a call whose command really runs before it is answered.
fn ask(index: u64, command: &str) {
    println!(
        "{}",
        serde_json::json!({
            "type": "assistant",
            "message": {"content": [{
                "type": "tool_use",
                "id": format!("toolu_{index}"),
                "name": "bash",
                "input": {"command": command},
            }]},
        })
    );
}

/// Run `command` in `cwd` as one tool call, its lines on either side of it.
///
/// Started once `oneharness` has noted a snapshot of the worktree for the turn's start
/// and one for a call already made, so what the command changes is one change.
fn shell_call(dir: &std::path::Path, cwd: &std::path::Path, command: &str) {
    let _ = std::fs::write(dir.join("turn.shell.ran"), "");
    let said = std::env::var_os("ONEHARNESS_DOMAIN").is_some()
        && fake::node_script(dir, "harness", "says").is_some();
    let owed = 1 + usize::from(said);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while snapshots_taken() < owed {
        if std::time::Instant::now() > deadline {
            fake::fail("oneharness took no snapshot for turn.shell to change files after");
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    ask(1, command);
    let ran = std::process::Command::new("sh")
        .args(["-c", command])
        .current_dir(cwd)
        .status();
    if !ran.as_ref().is_ok_and(|status| status.success()) {
        fake::fail(&format!("turn.shell did not succeed: {ran:?}"));
    }
    observation(1);
}

/// How many snapshots the captures under this turn's temporary directory have noted.
/// A journey scripting `turn.shell` gives its run a temporary directory of its own.
fn snapshots_taken() -> usize {
    std::fs::read_dir(std::env::temp_dir())
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| {
            entry
                .file_name()
                .to_string_lossy()
                .starts_with("oneharness-file-changes-")
        })
        .filter_map(|entry| std::fs::read_to_string(entry.path().join("taken")).ok())
        .map(|taken| taken.lines().count())
        .sum()
}

/// The observation that answered the call above, as the same wire shape carries
/// it: a `user` message holding a `tool_result` block, joined back to the call
/// by `tool_use_id`.
///
/// Emitted with every call rather than scripted, because a real turn has no
/// other way to go: a model that asked for a tool and was told nothing could not
/// take another step. Streaming only the ask was a double that stopped halfway
/// through the exchange it stands in for, and a consumer reading its stream saw
/// every dispatch reach for a tool and none of them ever learn anything.
///
/// It carries **no tool name**, which is the shape rather than an omission: a
/// result answers a call already named, so `oneharness_core` normalizes it to an
/// event named after that call, whose `output` is what came back.
// llmlint: ignore[contracts_have_one_source_or_a_drift_gate] the same provider wire shape
// as `tool_call` above, gated the same way: the real `oneharness_core` normalizes these
// lines, so a shape it stops reading is `tests/e2e/turns.rs` finding a dispatch that
// relayed an ask and never an answer.
fn observation(index: u64) {
    println!(
        "{}",
        serde_json::json!({
            "type": "user",
            "message": {"content": [{
                "type": "tool_result",
                "tool_use_id": format!("toolu_{index}"),
                "content": OBSERVED,
            }]},
        })
    );
}

/// What the tool above returned. Recognisable, and the same every time, so a
/// journey can assert on the observation a turn was given rather than on the
/// fact that it was given one.
const OBSERVED: &str = "the turn ran";

/// What the agent reasoned before it reached for the tool: a `thinking` block on
/// an assistant message, which `oneharness_core` normalizes to a `reasoning`
/// event — the kind a person watching the turn reads as its thinking rather than
/// as a tool it ran.
// llmlint: ignore[contracts_have_one_source_or_a_drift_gate] the same provider wire shape
// as `tool_call` above, gated the same way: the real `oneharness_core` normalizes this
// line, so a shape it stops reading is `tests/e2e/turns.rs` finding a turn that relayed
// no reasoning.
fn thinking() {
    println!(
        "{}",
        serde_json::json!({
            "type": "assistant",
            "message": {"content": [{"type": "thinking", "thinking": REASONED}]},
        })
    );
}

/// One reasoning block saying `text`, which `oneharness_core` normalizes to one
/// `turn-activity` record.
fn activity(text: &str) {
    println!(
        "{}",
        serde_json::json!({
            "type": "assistant",
            "message": {"content": [{"type": "thinking", "thinking": text}]},
        })
    );
}

/// What the turn reasoned. Recognisable, and the same every time, so a journey can
/// find it in a rendered view rather than assert that some reasoning arrived.
const REASONED: &str = "The quickest proof is to run it.";

fn assistant_text() {
    println!(
        "{}",
        serde_json::json!({
            "type": "assistant",
            "message": {"content": [{"type": "text", "text": ANSWER}]},
        })
    );
}

/// How the turn ended.
///
/// One value rather than a boolean beside four uses of it: the terminal
/// document's `subtype`, its `is_error`, the text it carries and this process's
/// exit status are four spellings of one fact, and held apart any of them could
/// say something the others do not — a turn reporting success on a non-zero exit
/// is exactly the pair a caller settles a member on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Outcome {
    /// The turn reached what it was asked for.
    Answered,
    /// It did not, and says so with a non-zero exit as well as in the document.
    TurnFailed,
}

impl Outcome {
    /// The `subtype` the terminal document carries.
    fn subtype(self) -> &'static str {
        match self {
            Self::Answered => "success",
            Self::TurnFailed => "error_during_execution",
        }
    }

    /// The visible answer to `prompt`, which is the terminal document's text.
    ///
    /// A worker's turn says what it did. A judge side's turn — where a journey
    /// leaves the real `oneharness` between onejudge and this harness — is asked
    /// for a decision, and answers the one `fake-oneharness` answers: the work is
    /// complete, and the criterion holds.
    fn text(self, prompt: &str) -> &'static str {
        match self {
            Self::Answered if prompt.contains(fake::SUPERVISOR_OPENING) => {
                fake::SUPERVISED_COMPLETE
            }
            Self::Answered if prompt.contains(fake::EVALUATOR_OPENING) => fake::CRITERION_MET,
            Self::Answered => ANSWER,
            Self::TurnFailed => "The turn did the work and did not get there.",
        }
    }

    fn exit_code(self) -> ExitCode {
        match self {
            Self::Answered => ExitCode::SUCCESS,
            Self::TurnFailed => ExitCode::from(1),
        }
    }
}

/// What a turn that reached its task answers with, on the stream and in the
/// terminal document alike — a real one says the same thing twice, and a reader
/// of the retained report meets whichever of them oneharness kept.
const ANSWER: &str = "Ran what the task asked for.";

/// The terminal document a headless run ends on.
///
/// `session_id` is what a continuation resumes, and `usage` is what an accounting
/// reader adds up. `structured_output` is the field a native structured-output
/// run answers in — `--json-schema` is on the argv, and oneharness prefers that
/// field over anything it could extract from the text. Only a turn that
/// *answered* carries one: a turn that did not get there has nothing the schema
/// could have accepted, and a failure carrying an answer is a shape no harness
/// produces.
// llmlint: ignore[contracts_have_one_source_or_a_drift_gate] the same provider
// wire shape as `tool_call` above, gated the same way: `oneharness_core` reads
// `is_error`, `result`, `session_id` and `usage` out of this document, so a field
// it stops reading settles a member differently in `tests/e2e/dispatch.rs`.
fn result(outcome: Outcome, prompt: &str, args: &[String], dir: &std::path::Path) {
    let mut document = serde_json::json!({
        "type": "result",
        "subtype": outcome.subtype(),
        "is_error": outcome == Outcome::TurnFailed,
        "result": outcome.text(prompt),
        "session_id": session_id(),
        "num_turns": 1,
        "total_cost_usd": 0,
        "usage": {"input_tokens": 1, "output_tokens": 1},
    });
    if outcome == Outcome::Answered && fake::flag(args, "--json-schema").is_some() {
        document["structured_output"] = structured(prompt, dir);
    }
    println!("{document}");
}

/// The context size a transcript's last model call read: the `input_tokens` of
/// its last line carrying a `usage`. Every line must be JSON, and one must carry
/// a usage, because a compaction of a size nothing recorded would report a
/// figure no conversation had.
fn context_size(transcript: &str) -> Result<u64, String> {
    let mut size = None;
    for (at, line) in transcript.lines().enumerate() {
        let line: serde_json::Value = serde_json::from_str(line)
            .map_err(|error| format!("line {} is not JSON: {error}", at + 1))?;
        if let Some(usage) = line.pointer("/message/usage") {
            size = Some(
                usage["input_tokens"]
                    .as_u64()
                    .ok_or_else(|| format!("line {} has a usage with no input_tokens", at + 1))?,
            );
        }
    }
    size.ok_or_else(|| "no line records a usage".to_owned())
}

/// The native session id this launch answers under: its filed conversation's
/// token, or the fixed one when the journey files none.
fn session_id() -> &'static str {
    match CONVERSATION.get() {
        Some(Some(conversation)) => conversation.token.as_str(),
        _ => FIXED_SESSION,
    }
}

/// The terminal document an unauthenticated Claude Code headless run ends on.
///
/// Nothing billed and an empty `modelUsage`, because no model was reached — which
/// is what lets the refusal be read as the identity's rather than as a sentence an
/// agent wrote mid-task. `duration_ms` is the incidental `429` of
/// nickderobertis/oneharness#1290: a classifier that fell through to its generic
/// vocabulary read that number as a rate limit.
// llmlint: ignore-block[contracts_have_one_source_or_a_drift_gate] the same provider
// wire shape as `result` above, gated the same way: `tests/e2e/dispatch.rs` drives
// the real `oneharness_core` classifier over it, so a refusal it stops reading as
// `auth` fails there rather than reading differently.
// llmlint: ignore-block[invalid_states_unrepresentable] this is the bytes a provider
// writes, not a state this program holds: the boundary type that refuses a malformed
// document is `oneharness_core`'s reader, which consumes it. A struct here would be a
// second declaration of Claude Code's schema, the drift the rule above guards against.
fn login_refusal() -> serde_json::Value {
    serde_json::json!({
        "type": "result",
        "subtype": "success",
        "is_error": true,
        "duration_ms": 429,
        "num_turns": 1,
        "result": "Not logged in · Please run /login",
        "session_id": FIXED_SESSION,
        "total_cost_usd": 0,
        "usage": {"input_tokens": 0, "output_tokens": 0},
        "modelUsage": {},
    })
}
// llmlint: ignore-end[invalid_states_unrepresentable]
// llmlint: ignore-end[contracts_have_one_source_or_a_drift_gate]

/// The validated answer a structured-output run is asked for.
///
/// Two shapes, because two dispatches in this stack ask for one: a review
/// comment's reply drafting, answered with its replies, and otherwise the change
/// request body, which the schema its graph names requires. Scripted with
/// `harness.body` where a journey wants to read its own words back out of the
/// change request.
fn structured(prompt: &str, dir: &std::path::Path) -> serde_json::Value {
    // A review comment's reply drafting asks for the replies instead, composed from its
    // task as the graph double composes them; the harness may set text before the task.
    let drafting = prompt
        .find("Draft one terse reply to each review comment")
        .map(|at| &prompt[at..]);
    if let Some(answer) = drafting.and_then(|task| fake::replied_answer(task, dir)) {
        return answer;
    }
    let body = fake::node_script(dir, "harness", "body").unwrap_or_else(|| {
        format!(
            "## What\nWhat the diff did.\n\n## Why\n{}",
            prompt.lines().next().unwrap_or_default()
        )
    });
    let mut answer = serde_json::json!({"body": body});
    if let Some(check) = fake::node_script(dir, "harness", "title-check") {
        answer["title_check"] = serde_json::from_str(&check).unwrap_or_else(|error| {
            fake::fail(&format!("harness.title-check is not JSON: {error}"))
        });
    }
    answer
}

/// Start this double again with `args`, its standard streams on nothing: what
/// it starts outlives the turn, and one holding the turn's output pipe would
/// keep whoever reads that output from ever seeing it end.
fn start_self(args: &[&str]) -> std::process::Child {
    let exe = std::env::current_exe()
        .unwrap_or_else(|error| fake::fail(&format!("fake claude has no image: {error}")));
    std::process::Command::new(exe)
        .args(args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap_or_else(|error| fake::fail(&format!("cannot start {args:?}: {error}")))
}

/// Write this process's pid to `path` whole, under a temporary name renamed
/// into place, so a reader polling for it never reads half of one.
fn record_own_pid(path: &std::path::Path) {
    let staged = path.with_extension("partial");
    std::fs::write(&staged, format!("{}\n", std::process::id()))
        .and_then(|()| std::fs::rename(&staged, path))
        .unwrap_or_else(|error| fake::fail(&format!("cannot record a pid: {error}")));
}

/// Whether `turn.hold` holds this turn: every worker turn, or — where `turn.hold-what`
/// names one — only the turn whose task's `## What` opens with that line.
fn held_here(dir: &std::path::Path, prompt: &str) -> bool {
    fake::node_script(dir, "turn", "hold-what")
        .is_none_or(|what| what_the_task_says(prompt) == what)
}

/// The line after a task's `## What` heading in `prompt`, or nothing where it has none.
fn what_the_task_says(prompt: &str) -> String {
    prompt
        .lines()
        .skip_while(|line| line.trim() != "## What")
        .nth(1)
        .unwrap_or_default()
        .trim()
        .to_owned()
}
