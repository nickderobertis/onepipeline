//! The user's own words, as the session they said them in recorded them.
//!
//! A person's harness session is recorded by oneharness's hooks into a regular
//! session file of its history store (`oh-user-hook-events`); its user turns are
//! what the person typed and picked there. Three things here read or write that
//! record and nothing else — onepipeline keeps no copy of it:
//!
//! - [`Turns`]: the user turns of one session, which every text a manager
//!   records as the user's words is held to ([`Turns::verifies`]).
//! - [`plan_claims`]: a plan's own `onepipeline.user_words` claims, held to their
//!   shape at every load and, only when a planning check asks for it
//!   ([`Claims::Verified`]), against the session each names.
//! - [`record_answer`]: a user's answer to an action item, appended as turns to
//!   the history of every session the item concerns.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde_json::Value;

/// The history label naming the action item an answer turn answers.
pub const ITEM_LABEL: &str = "onepipeline.item";

/// The history label saying which half of an answer a turn is: `text` or `choice`.
pub const ANSWER_LABEL: &str = "onepipeline.answer";

/// The project and task metadata key a plan claims the user's words under.
pub const PLAN_KEY: &str = "onepipeline.user_words";

/// Why a quote could not be checked at all: never the same answer as a quote
/// that did not verify, and refused as could-not-check (exit 2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CouldNotCheck {
    /// The verb needs an acting session and none was given.
    NoSession,
    /// The history directory could not be resolved or read.
    Unreadable {
        /// The directory, where one was resolved.
        dir: Option<PathBuf>,
        /// What oneharness answered.
        why: String,
    },
}

impl std::fmt::Display for CouldNotCheck {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoSession => write!(
                out,
                "the user's words could not be checked: no acting session ({} is unset), so \
                 there is no session whose user turns the text could be held to",
                crate::sys::LAUNCHER_SESSION_ENV
            ),
            Self::Unreadable {
                dir: Some(dir),
                why,
            } => write!(
                out,
                "the user's words could not be checked: the history directory {} cannot be \
                 read: {why}",
                dir.display()
            ),
            Self::Unreadable { dir: None, why } => write!(
                out,
                "the user's words could not be checked: no history directory resolves: {why}"
            ),
        }
    }
}

impl From<CouldNotCheck> for crate::error::Error {
    fn from(why: CouldNotCheck) -> Self {
        Self::Refused(why.to_string())
    }
}

/// The history directory `oneharness history list` reads with no flags.
///
/// # Errors
///
/// [`CouldNotCheck::Unreadable`] where none resolves.
pub fn history_dir() -> Result<PathBuf, CouldNotCheck> {
    oneharness_core::io::history::resolve_history_dir().map_err(|why| CouldNotCheck::Unreadable {
        dir: None,
        why: why.to_string(),
    })
}

/// The user turns of one session, each normalised for matching.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Turns {
    normalised: Vec<String>,
}

impl Turns {
    /// The user turns `session` recorded in the history directory `dir`. A store
    /// or a session that does not exist holds none.
    ///
    /// # Errors
    ///
    /// [`CouldNotCheck::Unreadable`] naming `dir` where it exists and cannot be read.
    pub fn of(dir: &Path, session: &str) -> Result<Self, CouldNotCheck> {
        let turns = oneharness_core::io::history::read_user_turns(dir, session).map_err(|why| {
            CouldNotCheck::Unreadable {
                dir: Some(dir.to_path_buf()),
                why: why.to_string(),
            }
        })?;
        Ok(Self {
            normalised: turns.iter().map(|turn| normalised(&turn.text)).collect(),
        })
    }

    /// [`Turns::of`] the resolved history directory.
    ///
    /// # Errors
    ///
    /// As [`history_dir`] and [`Turns::of`].
    pub fn resolved(session: &str) -> Result<Self, CouldNotCheck> {
        Self::of(&history_dir()?, session)
    }

    /// The acting session's turns: the `ONEPIPELINE_LAUNCHER_SESSION` this
    /// process runs under.
    ///
    /// # Errors
    ///
    /// [`CouldNotCheck::NoSession`] where none is set, and as [`Turns::resolved`].
    pub fn acting() -> Result<(String, Self), CouldNotCheck> {
        let session = crate::sys::launching_session();
        if !crate::ledger::attributed(&session) {
            return Err(CouldNotCheck::NoSession);
        }
        let turns = Self::resolved(&session)?;
        Ok((session, turns))
    }

    /// Whether `quote` is a case-sensitive substring of one of these turns, once
    /// every run of Unicode whitespace in both is one space and both are trimmed.
    /// A blank quote never verifies.
    #[must_use]
    pub fn verifies(&self, quote: &str) -> bool {
        let quote = normalised(quote);
        !quote.is_empty() && self.normalised.iter().any(|turn| turn.contains(&quote))
    }

    /// Each of `quotes` that does not verify, in order.
    #[must_use]
    pub fn unverified<'a>(&self, quotes: impl IntoIterator<Item = &'a str>) -> Vec<&'a str> {
        quotes
            .into_iter()
            .filter(|quote| !self.verifies(quote))
            .collect()
    }
}

/// Every run of Unicode whitespace as one space, trimmed: the one normalisation
/// a quote and a turn are matched under.
fn normalised(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The refusal of texts recorded as the user's words that the acting session's
/// user turns do not hold, naming each.
#[must_use]
pub fn not_verbatim(what: &str, session: &str, unverified: &[&str]) -> String {
    let named = unverified
        .iter()
        .map(|text| format!("{text:?}"))
        .collect::<Vec<_>>()
        .join(", ");
    format!(
        "{what} is recorded as the user's words, and session {session}'s recorded user turns \
         hold no verbatim excerpt matching {named}; quote the user exactly, or record it as \
         the manager's (`--as manager`). Nothing was recorded"
    )
}

/// How far a load holds a plan's claims to the user's words.
///
/// A claim is verified once, where it is written: the planning session that
/// quoted the user asks `plan check --verify-user-words` on the host whose history
/// holds those words, and the plan's review then seals the quotes with the rest of
/// its content. Every other load — `start` and an ordinary `plan check`, on any
/// host — reads only the claim's shape, so a reviewed plan launches on a host that
/// never saw the session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Claims {
    /// The claim's shape alone: no history is read.
    Shaped,
    /// The shape, and every quote against the user turns of the session it names.
    Verified,
}

/// Which record of a plan states a claim.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Record {
    /// The project, by the qualified id it was read as.
    Project(String),
    /// A task, by its node id.
    Task(String),
}

impl Record {
    /// The refusal that names this record: a task's is about its node.
    fn refusal(&self, message: String) -> crate::refusal::Refusal {
        let refusal = match self {
            Self::Project(_) => crate::refusal::Refusal::plain(message),
            Self::Task(node) => crate::refusal::Refusal::about(node, message),
        };
        refusal.field(FIELD)
    }
}

/// The plan field a claim is stated under, which a refusal of one names.
const FIELD: &str = "user_words";

impl std::fmt::Display for Record {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Project(id) => write!(out, "project {id}"),
            Self::Task(node) => write!(out, "task {node}"),
        }
    }
}

/// Text that is not blank: a claim's session, or one of its quotes.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Nonblank(String);

impl Nonblank {
    fn of(value: &Value) -> Option<Self> {
        value
            .as_str()
            .filter(|text| !text.trim().is_empty())
            .map(|text| Self(text.to_owned()))
    }
}

/// One record's claim to the user's words, as the plan states it: never without
/// a session, and never without a quote.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Claim {
    record: Record,
    session: Nonblank,
    first: Nonblank,
    rest: Vec<Nonblank>,
}

impl Claim {
    fn quotes(&self) -> impl Iterator<Item = &str> {
        std::iter::once(&self.first)
            .chain(&self.rest)
            .map(|quote| quote.0.as_str())
    }
}

/// The claim a record's `onepipeline.user_words` states, or why it is not the
/// stated shape.
fn claim(record: Record, value: &Value) -> Result<Claim, String> {
    let shape = || {
        format!(
            "{record}: `{PLAN_KEY}` is not {{\"session\": \"<harness session id>\", \"quotes\": \
             [\"<quote>\", ...]}} with a non-blank session and a non-empty list of non-blank \
             quotes"
        )
    };
    let Value::Object(map) = value else {
        return Err(shape());
    };
    if map.keys().any(|key| key != "session" && key != "quotes") {
        return Err(shape());
    }
    let session = map
        .get("session")
        .and_then(Nonblank::of)
        .ok_or_else(shape)?;
    let mut quotes = map
        .get("quotes")
        .and_then(Value::as_array)
        .ok_or_else(shape)?
        .iter()
        .map(Nonblank::of)
        .collect::<Option<Vec<_>>>()
        .ok_or_else(shape)?
        .into_iter();
    let first = quotes.next().ok_or_else(shape)?;
    Ok(Claim {
        record,
        session,
        first,
        rest: quotes.collect(),
    })
}

/// Every defect of the `onepipeline.user_words` claims of a loaded plan — its
/// project's and every task's — as one refusal each: a claim that is not the stated
/// shape, and, under [`Claims::Verified`], each quote the session it names does not
/// hold.
///
/// # Errors
///
/// Could-not-check where verification needs a history directory that cannot be
/// read. A plan that claims nothing, and any load under [`Claims::Shaped`], is
/// never read against any store.
pub(crate) fn plan_claims(
    read: &crate::taskgraph::Read,
    project: &str,
    held_to: Claims,
) -> crate::error::Result<Vec<crate::refusal::Refusal>> {
    let mut claims = Vec::new();
    let mut refusals = Vec::new();
    let mut stated = |record: Record, value: &Value| match claim(record.clone(), value) {
        Ok(claim) => claims.push(claim),
        Err(why) => refusals.push(record.refusal(why)),
    };
    if let Some(value) = read.project_metadata.get(PLAN_KEY) {
        stated(Record::Project(project.to_owned()), value);
    }
    for (node, metadata) in &read.metadata {
        if let Some(value) = metadata.get(PLAN_KEY) {
            stated(Record::Task(node.clone()), value);
        }
    }
    if held_to == Claims::Verified && !claims.is_empty() {
        let dir = history_dir()?;
        let mut sessions: BTreeMap<&str, Turns> = BTreeMap::new();
        for claim in &claims {
            let session = claim.session.0.as_str();
            if !sessions.contains_key(session) {
                sessions.insert(session, Turns::of(&dir, session)?);
            }
            let turns = &sessions[session];
            for quote in turns.unverified(claim.quotes()) {
                refusals.push(claim.record.refusal(format!(
                    "{}: session {}'s recorded user turns hold no verbatim excerpt matching \
                     {quote:?}",
                    claim.record, session
                )));
            }
        }
    }
    Ok(refusals)
}

/// The texts a reply envelope carries as the user's words: its verdict's
/// `message` and `reason`, each `note`'s text and criterion, and each `amend`'s
/// text — everything a dispatch is shown under the user's attribution.
#[must_use]
fn reply_texts(reply: &crate::channel::Reply) -> Vec<String> {
    let mut texts: Vec<String> = reply
        .message
        .iter()
        .chain(reply.reason.iter())
        .cloned()
        .collect();
    for command in &reply.commands {
        match command {
            crate::channel::Command::Note {
                text, criterion, ..
            } => {
                texts.push(text.as_str().to_owned());
                if let Some(criterion) = criterion {
                    texts.push(criterion.as_str().to_owned());
                }
            }
            crate::channel::Command::Amend { text, .. } => texts.push(text.clone()),
            _ => {}
        }
    }
    texts
}

/// Refuse a reply envelope under `user` provenance that carries no text the
/// engine attributes to the user, or any such text the acting session's user
/// turns do not hold. An envelope of the manager's is not read.
///
/// # Errors
///
/// [`crate::error::Error::Refused`] naming each text that did not verify, and
/// could-not-check where there is no acting session or no readable store.
pub(crate) fn check_reply(reply: &crate::channel::Reply) -> crate::error::Result<()> {
    if reply.provenance != crate::provenance::Provenance::User {
        return Ok(());
    }
    let texts = reply_texts(reply);
    if texts.is_empty() {
        return Err(crate::error::Error::Refused(
            "the envelope is recorded as the user's words and carries none: no `message`, \
             `reason`, `note` or `amend` text to quote the user in. Nothing was queued"
                .to_owned(),
        ));
    }
    let (session, turns) = Turns::acting()?;
    let unverified = turns.unverified(texts.iter().map(String::as_str));
    if unverified.is_empty() {
        return Ok(());
    }
    Err(crate::error::Error::Refused(not_verbatim(
        "the envelope",
        &session,
        &unverified,
    )))
}

/// One user turn [`record_answer`] appends: its text and which half of the
/// answer it is.
#[derive(Debug, Clone, PartialEq, Eq)]
struct AnswerTurn {
    text: String,
    half: AnswerHalf,
}

/// Which half of an answer a turn is, as its `onepipeline.answer` label says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AnswerHalf {
    /// The answer's free text.
    Text,
    /// A label it chose.
    Choice,
}

impl AnswerHalf {
    fn as_str(self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::Choice => "choice",
        }
    }
}

/// The turns a user's answer to `item` adds to a session's history: its free
/// text, then each label it chose — unless someone chose that label on the
/// user's behalf, which is the relayer's choice rather than the user's words.
/// An answer under any other provenance adds none.
fn answer_turns(item: &crate::human_items::HumanItem) -> Vec<AnswerTurn> {
    let Some(resolution) = item
        .resolution
        .as_ref()
        .filter(|resolution| resolution.provenance == crate::provenance::Provenance::User)
    else {
        return Vec::new();
    };
    let mut turns = Vec::new();
    if let Some(text) = resolution
        .text
        .as_ref()
        .filter(|text| !text.trim().is_empty())
    {
        turns.push(AnswerTurn {
            text: text.clone(),
            half: AnswerHalf::Text,
        });
    }
    if resolution.on_behalf_of.is_none() {
        if let Some(id) = &resolution.choice {
            let label = item
                .choices
                .iter()
                .find(|choice| &choice.id == id)
                .map_or_else(|| id.clone(), |choice| choice.title.clone());
            turns.push(AnswerTurn {
                text: label,
                half: AnswerHalf::Choice,
            });
        }
    }
    turns
}

/// The harness a recorded session file belongs to: its opening line's
/// `harness_id`, which `record_user_turn` must be given to append to it.
fn harness_of(path: &Path) -> Result<String, String> {
    use std::io::BufRead as _;
    let file = std::fs::File::open(path).map_err(|why| why.to_string())?;
    let mut first = String::new();
    std::io::BufReader::new(file)
        .read_line(&mut first)
        .map_err(|why| why.to_string())?;
    match serde_json::from_str::<oneharness_core::domain::history::HistoryLine>(&first) {
        Ok(oneharness_core::domain::history::HistoryLine::RunStarted(started)) => {
            Ok(started.harness_id.as_str().to_owned())
        }
        _ => Err("its opening line is not a turn's opening".to_owned()),
    }
}

/// Append a user's answer to `item` — the item as answered — as turns of the
/// history of each of `sessions` that has a recorded history, once each.
///
/// Never fails the answer: the answer is already recorded, and a write that
/// fails is said on stderr naming the session and the store.
pub(crate) fn record_answer(item: &crate::human_items::HumanItem, sessions: &BTreeSet<String>) {
    let turns = answer_turns(item);
    if turns.is_empty() || sessions.is_empty() {
        return;
    }
    let dir = match history_dir() {
        Ok(dir) => dir,
        Err(why) => {
            eprintln!(
                "onepipeline: the answer to {} was recorded, and was not written to any \
                 session's history: {why}",
                item.id
            );
            return;
        }
    };
    for session in sessions {
        let failed = |why: &str| {
            eprintln!(
                "onepipeline: the answer to {} was recorded, and was not written to session \
                 {session}'s history in {}: {why}",
                item.id,
                dir.display()
            );
        };
        let path = match oneharness_core::io::history::find_session_path(&dir, None, session) {
            Ok(Some(path)) => path,
            // Nothing creates a history for a session that never recorded one.
            Ok(None) => continue,
            Err(why) => {
                failed(&why.to_string());
                continue;
            }
        };
        let harness = match harness_of(&path) {
            Ok(harness) => harness,
            // llmlint: ignore-block[changed_behavior_has_e2e] `find_session_path` answers only a file
            // whose opening line is a recorded `run-started`, which names its harness, so this
            // fails only when the file is replaced between the two reads — a race no journey
            // can arrange without a failpoint the engine does not carry. It is the same report
            // the store-write failure takes, which `an_answer_the_history_cannot_take_*` drives.
            Err(why) => {
                failed(&why);
                continue;
            } // llmlint: ignore-end[changed_behavior_has_e2e]
        };
        for turn in &turns {
            let labels = oneharness_core::domain::history::HistoryLabels::new(
                [
                    (ITEM_LABEL.to_owned(), item.id.clone()),
                    (ANSWER_LABEL.to_owned(), turn.half.as_str().to_owned()),
                ]
                .into(),
            );
            let written = labels.and_then(|labels| {
                oneharness_core::io::history::record_user_turn(
                    &dir, &harness, session, &turn.text, labels,
                )
                .map_err(|why| why.to_string())
            });
            if let Err(why) = written {
                failed(&why);
                break;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn turns(texts: &[&str]) -> Turns {
        Turns {
            normalised: texts.iter().map(|text| normalised(text)).collect(),
        }
    }

    #[test]
    fn a_quote_verifies_as_a_whitespace_normalised_case_sensitive_substring() {
        let held = turns(&["Ship the\n  release\ttoday, please."]);
        assert!(held.verifies("the release today"));
        assert!(held.verifies("  ship".replace("ship", "Ship").as_str()));
        assert!(held.verifies("release\u{2003}today"));
        assert!(!held.verifies("The release"));
        assert!(!held.verifies("release tomorrow"));
        assert!(!held.verifies(" \n\t"));
        assert!(!Turns::default().verifies("anything"));
    }

    #[test]
    fn a_claim_is_a_nonblank_session_and_a_nonempty_list_of_nonblank_quotes() {
        let ok = serde_json::json!({"session": "s", "quotes": ["a"]});
        assert!(claim(Record::Task("t".into()), &ok).is_ok());
        for bad in [
            serde_json::json!({"session": "s", "quotes": []}),
            serde_json::json!({"quotes": ["a"]}),
            serde_json::json!({"session": " ", "quotes": ["a"]}),
            serde_json::json!({"session": "s", "quotes": [" "]}),
            serde_json::json!({"session": "s", "quotes": [1]}),
            serde_json::json!({"session": "s", "quotes": ["a"], "extra": 1}),
            serde_json::json!("s"),
        ] {
            let why = claim(Record::Task("t".into()), &bad).unwrap_err();
            assert!(why.starts_with("task t: `onepipeline.user_words`"), "{why}");
        }
    }
}
