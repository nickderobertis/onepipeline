//! What the human-readable `list` and `report` print against the live store:
//! which items a reader sees, and how much of each.
//!
//! By default a reader sees what its own session owns and what from elsewhere
//! holds its work, each item as one compact entry; `--all` widens that to the
//! host and `--full` prints every body. An explicit filter keeps its meaning
//! across the whole host, and `--json` is never narrowed: both are answered
//! before anything here is consulted.

use std::collections::BTreeSet;

use super::{
    priority_label, HumanItem, HumanItemBlock, HumanItemCheckOutcome, HumanItemCheckStatus,
    HumanItemExpiryCondition, HumanItemKind, HumanItemRunEnding, HumanItemState, HumanItemView,
};

/// The longest description a compact entry prints, in characters, before it is
/// cut with an ellipsis.
pub(crate) const DESCRIPTION_CHARS: usize = 80;

/// The session a reader acts for, and the runs and plans it owns.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Asker {
    // llmlint: ignore-block[invalid_states_unrepresentable] session, run and plan here are compared only against `HumanItemOwner`, `HumanItemBlock` and `LaunchRecord`, which spell all three as `String`; an `Asker` is built only by `HumanItems::asker` from a resolved session and the launch records it reads, and a newtype here would be unwrapped at every comparison.
    /// The asking session.
    pub session: String,
    /// The runs that session launched, judged as the run views judge `[mine]`.
    pub runs: BTreeSet<String>,
    /// The plans of those runs.
    pub plans: BTreeSet<String>,
    // llmlint: ignore-end[invalid_states_unrepresentable]
}

impl Asker {
    /// Whether the session raised the item, or a run it owns did.
    fn owns(&self, item: &HumanItem) -> bool {
        item.owner.session == self.session
            || item
                .owner
                .run
                .as_ref()
                .is_some_and(|run| self.runs.contains(run))
    }

    /// Whether the item holds this session's work: all work on the host, or a
    /// plan or run the session owns.
    fn held_by(&self, item: &HumanItem) -> bool {
        item.is_blocking()
            && match &item.block {
                HumanItemBlock::Host => true,
                HumanItemBlock::Plan { plan } => self.plans.contains(plan),
                HumanItemBlock::Work { run, .. } => self.runs.contains(run),
                HumanItemBlock::Nothing => false,
            }
    }

    /// Whether `report` shows this session the item: it owns it, or it holds its work.
    pub(crate) fn sees(&self, item: &HumanItem) -> bool {
        self.owns(item) || self.held_by(item)
    }
}

/// Which items a human-readable read prints.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Reach {
    /// An explicit filter, which selects across the whole host as it always has.
    Filtered,
    /// `--all`: every item on the host.
    Host,
    /// No session could be resolved, so the reader sees the whole host.
    Unresolved,
    /// One session's own items and those holding its work.
    Session(Asker),
}

/// The items `reach` shows, and the line that says what was left out.
pub(crate) fn narrowed(
    views: Vec<HumanItemView>,
    reach: &Reach,
) -> (Vec<HumanItemView>, Option<String>) {
    match reach {
        Reach::Filtered => (views, None),
        Reach::Host => (views, Some("Showing every item on this host.\n".into())),
        Reach::Unresolved => (
            views,
            Some(format!(
                "No manager session resolved ({} is unset), so this is showing the whole host.\n",
                crate::sys::LAUNCHER_SESSION_ENV
            )),
        ),
        Reach::Session(asker) => {
            let (shown, others): (Vec<_>, Vec<_>) =
                views.into_iter().partition(|view| asker.sees(&view.item));
            let line = format!(
                "Showing this session's items and those holding its work; {} other open item{} \
                 on this host (--all lists every item).\n",
                others.len(),
                if others.len() == 1 { "" } else { "s" }
            );
            (shown, Some(line))
        }
    }
}

/// Where an item came from: plan and run, plan, run, manager session or host.
pub(crate) fn source(item: &HumanItem) -> String {
    if item.block == HumanItemBlock::Host {
        return "host".into();
    }
    match (&item.owner.plan, &item.owner.run) {
        (Some(plan), Some(run)) => format!("plan {plan} / run {run}"),
        (Some(plan), None) => format!("plan {plan}"),
        (None, Some(run)) => format!("run {run}"),
        (None, None) => format!("session {}", item.owner.session),
    }
}

/// What an open item holds, in the contract's wording; empty when it holds nothing.
pub(crate) fn blocking(item: &HumanItem, blocked: &super::HumanItemBlocked) -> String {
    if !item.is_blocking() {
        return String::new();
    }
    match &item.block {
        HumanItemBlock::Host => "blocks all work on this host".into(),
        HumanItemBlock::Plan { plan } => format!("blocks all of {plan}"),
        HumanItemBlock::Work { .. } => blocked
            .plans
            .iter()
            .map(|p| format!("blocks {} steps in {}", p.count, p.plan))
            .collect::<Vec<_>>()
            .join("; "),
        HumanItemBlock::Nothing => String::new(),
    }
}

/// The start of a body as one line of at most [`DESCRIPTION_CHARS`]
/// characters, ending in an ellipsis whenever anything of the body was cut.
pub(crate) fn description(body: &str) -> String {
    let body = body.trim();
    let first = body.lines().next().unwrap_or_default().trim_end();
    let cut = first.len() < body.len() || first.chars().count() > DESCRIPTION_CHARS;
    if !cut {
        return first.to_owned();
    }
    // Leave room for the ellipsis, whether the cut is inside the line or after it.
    let kept: String = first.chars().take(DESCRIPTION_CHARS - 1).collect();
    format!("{}…", kept.trim_end())
}

/// An answered question's answer: its choice by title and id, and its text.
pub(crate) fn answer(item: &HumanItem) -> Option<String> {
    let resolution = item
        .resolution
        .as_ref()
        .filter(|_| item.state == HumanItemState::Answered)?;
    let choice = resolution.choice.as_deref().map(|id| {
        item.choices.iter().find(|c| c.id == id).map_or_else(
            || id.to_owned(),
            |choice| format!("{} ({id})", choice.title),
        )
    });
    match (choice, resolution.text.as_deref()) {
        (Some(choice), Some(text)) => Some(format!("{choice}: {text}")),
        (Some(choice), None) => Some(choice),
        (None, Some(text)) => Some(text.to_owned()),
        (None, None) => None,
    }
}

/// One condition in words: what it waits for.
pub(crate) fn condition(condition: &HumanItemExpiryCondition) -> String {
    match condition {
        HumanItemExpiryCondition::Time {
            at, after_seconds, ..
        } => match (at, after_seconds) {
            (Some(at), _) => format!("at {at}"),
            (None, Some(seconds)) => format!("{seconds} s after it is raised"),
            (None, None) => "at a time it does not state".to_owned(),
        },
        HumanItemExpiryCondition::Run { run, on, .. } => match on {
            HumanItemRunEnding::Settled => format!("when run {run} settles"),
            HumanItemRunEnding::Ended => format!("when run {run} ends"),
        },
        HumanItemExpiryCondition::Node { run, node, .. } => {
            format!("when node {node} of run {run} settles")
        }
        HumanItemExpiryCondition::Check {
            command,
            cwd,
            timeout_seconds,
            interval_seconds,
            ..
        } => format!(
            "when the check `{}` says so (every {} s, timeout {} s, in {})",
            command.join(" "),
            interval_seconds.unwrap_or(super::DEFAULT_CHECK_INTERVAL_SECONDS),
            timeout_seconds.unwrap_or(super::DEFAULT_CHECK_TIMEOUT_SECONDS),
            cwd.as_deref().unwrap_or("the raising directory")
        ),
    }
}

/// A check's last run in the result protocol's words, so an exit 1 or malformed
/// output never reads as not yet.
pub(crate) fn check_outcome(check: &HumanItemCheckStatus) -> String {
    match check.outcome {
        HumanItemCheckOutcome::Holds => {
            format!(
                "last ran {}: expired (it printed \"expired\": true)",
                check.last_run_at
            )
        }
        HumanItemCheckOutcome::NotYet => format!(
            "last ran {}: not yet (it printed \"expired\": false)",
            check.last_run_at
        ),
        HumanItemCheckOutcome::Failed => format!(
            "last ran {}: failed: {}",
            check.last_run_at,
            check.detail.as_deref().unwrap_or("no detail")
        ),
    }
}

/// An item's conditions, each check's last run, and an expired item's condition and
/// reason: what `show` and a full entry print. Empty for an item with none.
pub(crate) fn expiry(item: &HumanItem, checks: &[HumanItemCheckStatus]) -> String {
    let mut out = String::new();
    if !item.expiry.is_empty() {
        out.push_str(
            "expires:
",
        );
        for (at, condition) in item.expiry.iter().enumerate() {
            out.push_str(&format!("  [{at}] {}", self::condition(condition)));
            if let Some(reason) = condition.reason() {
                out.push_str(&format!(" — {reason}"));
            }
            out.push('\n');
            let ran = checks
                .iter()
                .find(|check| usize::try_from(check.condition).is_ok_and(|c| c == at));
            if let Some(check) = ran {
                out.push_str(&format!("      check {}\n", check_outcome(check)));
            }
        }
    }
    if let Some(resolution) = item
        .resolution
        .as_ref()
        .filter(|_| item.state == HumanItemState::Expired)
    {
        out.push_str(&format!(
            "expired {}: {}\n",
            resolution
                .condition
                .as_ref()
                .map_or_else(String::new, self::condition),
            resolution.reason.as_deref().unwrap_or_default()
        ));
    }
    out
}

/// The failed checks an open item holds, one line each, so a reader sees why it has
/// not expired.
fn failed_checks(view: &HumanItemView) -> String {
    if view.item.state != HumanItemState::Open {
        return String::new();
    }
    view.checks
        .iter()
        .filter(|check| check.outcome == HumanItemCheckOutcome::Failed)
        .map(|check| {
            let command = usize::try_from(check.condition)
                .ok()
                .and_then(|at| view.item.expiry.get(at))
                .map_or_else(String::new, |c| match c {
                    HumanItemExpiryCondition::Check { command, .. } => {
                        format!(" `{}`", command.join(" "))
                    }
                    _ => String::new(),
                });
            format!(
                "  check [{}]{command} {}\n",
                check.condition,
                check_outcome(check)
            )
        })
        .collect()
}

/// By item id, its checks that are due and have not answered, by their condition's place.
pub(crate) type Waiting = std::collections::BTreeMap<String, Vec<usize>>;

/// Each of an item's due checks that has not answered, one line each: the item above is
/// shown by its last result, and this says which that was and when.
pub(crate) fn unanswered(view: &HumanItemView, waiting: &Waiting) -> String {
    let Some(places) = waiting.get(&view.item.id) else {
        return String::new();
    };
    places
        .iter()
        .filter_map(|place| {
            let HumanItemExpiryCondition::Check { command, .. } = view.item.expiry.get(*place)?
            else {
                return None;
            };
            let last = view
                .checks
                .iter()
                .find(|check| usize::try_from(check.condition).is_ok_and(|at| at == *place))
                .map_or_else(|| "it has never answered".to_owned(), check_outcome);
            Some(format!(
                "  check [{place}] `{}` has not answered yet; {last}\n",
                command.join(" ")
            ))
        })
        .collect()
}

/// An open task the board does not hold.
// llmlint: ignore[invalid_states_unrepresentable] the title, id and moment of a `HumanItem` its decoder already checked, copied to be printed once.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Unheld {
    /// The item's id.
    pub(crate) id: String,
    /// Its title.
    pub(crate) title: String,
    /// When it last became what the board does not show: raised, or opened again.
    pub(crate) since: String,
    /// Whether no recovery pass tries it again.
    pub(crate) given_up: bool,
}

/// How many open tasks the board does not hold, which, and since when; empty for none.
pub(crate) fn unheld(tasks: &[Unheld]) -> String {
    let Some(oldest) = tasks.iter().map(|task| task.since.as_str()).min() else {
        return String::new();
    };
    let mut out = format!(
        "\nNot on the board: {} open task{}, the oldest since {oldest}. Each is saved on this \
         host, and is completed or dismissed here as any other.\n",
        tasks.len(),
        if tasks.len() == 1 { "" } else { "s" }
    );
    for task in tasks {
        out.push_str(&format!(
            "- {} ({}) since {}: {}\n",
            task.title.trim(),
            task.id,
            task.since,
            if task.given_up {
                format!("it will not be tried again; {}", super::projection::TO_DO)
            } else {
                "it is tried again on its own".to_owned()
            }
        ));
    }
    out
}

/// One item as a compact entry: title and id, then priority, kind, what it
/// blocks and its source, then a one-line description and any answer.
pub(crate) fn compact(view: &HumanItemView) -> String {
    let item = &view.item;
    let kind = match item.kind {
        HumanItemKind::Task => "task",
        HumanItemKind::Question => "question",
    };
    let blocks = match blocking(item, &view.blocked) {
        held if held.is_empty() => "blocks nothing".to_owned(),
        held => held,
    };
    let state = match item.state {
        HumanItemState::Open => String::new(),
        state => format!(" · {}", super::live::state_word(state)),
    };
    let answered = answer(item)
        .map(|words| format!("  answered: {words}\n"))
        .unwrap_or_default();
    let expired = item
        .resolution
        .as_ref()
        .filter(|_| item.state == HumanItemState::Expired)
        .and_then(|r| r.reason.as_deref())
        .map(|reason| format!("  expired: {reason}\n"))
        .unwrap_or_default();
    format!(
        "- {} ({})\n  {} {kind} · {blocks} · {}{state}\n  {}\n{answered}{expired}{}",
        item.title.trim(),
        item.id,
        priority_label(item.priority),
        source(item),
        description(&item.body),
        failed_checks(view)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_description_is_one_line_cut_with_an_ellipsis() {
        assert_eq!(description("  Short body.  "), "Short body.");
        assert_eq!(description("First line.\nSecond line."), "First line.…");
        let long = "word ".repeat(40);
        let cut = description(&long);
        assert!(cut.ends_with('…'), "{cut}");
        assert!(cut.chars().count() <= DESCRIPTION_CHARS, "{cut}");
        let exact = "x".repeat(DESCRIPTION_CHARS);
        assert_eq!(description(&exact), exact);
        // A full-length first line with more after it is still cut to fit.
        let then = description(&format!("{exact}\nmore"));
        assert_eq!(then.chars().count(), DESCRIPTION_CHARS, "{then}");
        assert!(then.ends_with('…'), "{then}");
        // Multibyte text is cut on a character, never inside one.
        let wide = "é".repeat(DESCRIPTION_CHARS + 5);
        assert_eq!(description(&wide).chars().count(), DESCRIPTION_CHARS);
    }
}
