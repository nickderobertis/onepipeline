//! Acceptance criteria that each name their verifier: the two groups a task's one
//! `## Acceptance criteria` section may hold, and the one reading of them.
//!
//! A **judge-verified** criterion is proven by evidence the dispatch itself produces —
//! a measurement, a comparison against an external system, a manual journey, a claim in
//! the report — which nothing committed re-runs, so the judge holds it to the worker's
//! own evidence. A **merge-path-verified** criterion is a property a committed check
//! asserts, where the repository's merge path runs that check on the change after the
//! dispatch settles; a failure there already comes back to the node as a retry onto the
//! same branch, so the judge holds it only to the check being committed, asserting the
//! property, and wired into the merge-path check it names.
//!
//! The built-in `plan-task` renders the groups (`src/templates/onepipeline/plan-task.md.j2`),
//! and everything else reads them through [`read_criteria`] and [`task_criteria`]: the
//! structural rules plan load and every live edit hold a task and an amendment to, the
//! merge-path rule (`crate::merge_path`), the instructions a dispatched task is composed
//! with ([`instructed`]), and any host. None of them re-parses a body.

use crate::plan::{AMENDMENT_HEADING, CRITERIA_HEADING};

/// The sub-heading of `## Acceptance criteria` the judge-verified group is rendered under,
/// where the section also holds a merge-path-verified group.
pub const JUDGE_VERIFIED_HEADING: &str = "### Judge-verified";

/// The sub-heading of `## Acceptance criteria` the merge-path-verified group is rendered
/// under.
pub const MERGE_PATH_VERIFIED_HEADING: &str = "### Merge-path-verified";

/// The label [`JUDGE_VERIFIED_HEADING`] becomes inside a rendered `### Amendment`, by the
/// rule that renders every heading an amendment states as a bold label.
pub const JUDGE_VERIFIED_LABEL: &str = "**Judge-verified**";

/// The label [`MERGE_PATH_VERIFIED_HEADING`] becomes inside a rendered `### Amendment`.
pub const MERGE_PATH_VERIFIED_LABEL: &str = "**Merge-path-verified**";

/// The `merge_path` that names the repository's pre-push hook rather than a required check.
pub const PRE_PUSH: &str = "pre-push";

/// What the engine composes directly under the judge-verified group of a dispatched task
/// whose criteria name their verifiers.
pub const JUDGE_VERIFIED_INSTRUCTION: &str = "The engine added this instruction because \
     this node's criteria name their verifiers. Each criterion below is judge-verified: it \
     is proven by evidence this dispatch itself produces, which nothing committed re-runs, \
     and is held to the worker's own evidence.";

/// What the engine composes directly under the merge-path-verified group of a dispatched
/// task.
pub const MERGE_PATH_VERIFIED_INSTRUCTION: &str = "The engine added this instruction \
     because this node's criteria name their verifiers. Each criterion below is \
     merge-path-verified: it is proven by the committed check it names, which the \
     repository's merge path runs on this change after this dispatch settles, and a failure \
     there comes back to this node as a retry onto the same branch. Hold a criterion below \
     met when the check it names is committed on the branch, asserts the property stated, \
     and is wired into the merge-path check named. Never require that the worker ran that \
     check or show its output.";

/// The refusal of a `note` whose `criterion` states a group heading.
///
/// A note's criterion binds the one conversation it reaches and is always judge-verified;
/// a criterion the merge path proves is part of a node's stored bar, which a task or an
/// amendment states.
pub const RULE_GROUPS_IN_NOTE: &str =
    "criteria groups are stated in a task or an amendment, not in a note";

/// What opens the line a merge-path-verified criterion names its check on.
const CHECK_OPEN: &str = "Check: `";

/// What joins the check to the merge-path check that runs it, on that line.
const CHECK_RUN_BY: &str = "`, run on the merge path by `";

/// What closes that line.
const CHECK_CLOSE: &str = "`.";

/// A name a merge-path-verified criterion states, as its `check` or its `merge_path`: never
/// blank, and never holding a backtick, which would close the `Check:` line's code span early.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CheckName(String);

impl CheckName {
    /// `name`, where it is one a `Check:` line can state.
    pub fn new(name: &str) -> Option<Self> {
        (!name.trim().is_empty() && !name.contains('`')).then(|| Self(name.to_owned()))
    }

    /// The name as stated.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for CheckName {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// Who verifies one criterion.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verifier {
    /// The dispatch's judge, from the worker's own evidence.
    Judge,
    /// A committed check the repository's merge path runs.
    MergePath {
        /// The committed test, lint or other check that asserts the criterion, as the
        /// repository names it.
        check: CheckName,
        /// The merge-path check that runs `check` on the change: a required check name as
        /// onevcs reports it for the repository's base, or [`PRE_PUSH`].
        merge_path: CheckName,
    },
}

/// Where one criterion of a node's bar was stated.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CriterionOrigin {
    /// The task's own criteria, or a sub-section of them the engine composed.
    Task,
    /// The node's amendment, rendered under `### Amendment`.
    Amendment,
}

/// One criterion as a body states it, with its group.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GroupedCriterion {
    /// The criterion's text: its item's first line and each continuation line, unindented,
    /// without the `Check:` line a merge-path-verified one carries.
    pub criterion: String,
    /// Who verifies it.
    pub verifier: Verifier,
    /// Where it was stated.
    pub origin: CriterionOrigin,
}

/// A structural rule a body's criteria groups break, spelled as a refusal names it.
///
/// Beside C6b's [`CriteriaRule`](crate::plan::CriteriaRule) rather than among its variants,
/// because C6b's three rules are fixed: a body is held to C6b first, and to these after.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CriteriaGroupRule {
    /// A merge-path-verified item carries no well-formed `Check:` line.
    NoCheck,
    /// The section, or its amendment, holds a group heading more than once.
    Repeated,
}

impl CriteriaGroupRule {
    /// The rule as a refusal spells it: `merge-path-verified criterion names no check`, or
    /// `criteria group repeated`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::NoCheck => "merge-path-verified criterion names no check",
            Self::Repeated => "criteria group repeated",
        }
    }
}

impl std::fmt::Display for CriteriaGroupRule {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// The `Check:` line a merge-path-verified criterion carries beneath its item, unindented.
pub fn check_line(check: &str, merge_path: &str) -> String {
    format!("{CHECK_OPEN}{check}{CHECK_RUN_BY}{merge_path}{CHECK_CLOSE}")
}

/// The check and merge-path check a `Check:` line names, for a line that is one.
fn parse_check_line(line: &str) -> Option<(CheckName, CheckName)> {
    let rest = line.trim().strip_prefix(CHECK_OPEN)?;
    let (check, rest) = rest.split_once('`')?;
    let rest = rest.strip_prefix(&CHECK_RUN_BY[1..])?;
    let (merge_path, rest) = rest.split_once('`')?;
    if rest != &CHECK_CLOSE[1..] {
        return None;
    }
    Some((CheckName::new(check)?, CheckName::new(merge_path)?))
}

/// Which group an item is read into.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Group {
    Judge,
    MergePath,
}

/// What a line of a criteria section is, to the reading.
enum Line<'a> {
    /// `### Judge-verified`, or the `**Judge-verified**` label inside an amendment.
    JudgeGroup,
    /// `### Merge-path-verified`, or its label inside an amendment.
    MergePathGroup,
    /// `### Amendment`.
    Amendment,
    /// Any other `###` sub-heading: its items are judge-verified.
    OtherHeading,
    /// Any other bold label line inside an amendment.
    OtherLabel,
    Blank,
    /// A list item, its indent and its text.
    Item(usize, &'a str),
    /// Anything else, with its indent.
    Text(usize),
}

fn classify(line: &str, block: CriterionOrigin) -> Line<'_> {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return Line::Blank;
    }
    let whole = line.trim_end();
    if whole.starts_with("###") {
        return match whole {
            JUDGE_VERIFIED_HEADING => Line::JudgeGroup,
            MERGE_PATH_VERIFIED_HEADING => Line::MergePathGroup,
            AMENDMENT_HEADING => Line::Amendment,
            _ => Line::OtherHeading,
        };
    }
    if block == CriterionOrigin::Amendment
        && trimmed.len() > 4
        && trimmed.starts_with("**")
        && trimmed.ends_with("**")
    {
        return match trimmed {
            JUDGE_VERIFIED_LABEL => Line::JudgeGroup,
            MERGE_PATH_VERIFIED_LABEL => Line::MergePathGroup,
            _ => Line::OtherLabel,
        };
    }
    let indent = line.len() - line.trim_start().len();
    match crate::plan::list_item(line.trim_start()) {
        Some(text) => Line::Item(indent, text),
        None => Line::Text(indent),
    }
}

/// One item being read: its indent, its group and origin, and its lines so far.
struct Open {
    indent: usize,
    group: Group,
    origin: CriterionOrigin,
    lines: Vec<String>,
}

impl Open {
    /// A line indented past the item's marker continues it, unindented by the item's indent
    /// and the two spaces a rendered continuation line carries.
    fn continued(&mut self, line: &str, indent: usize) {
        let strip = indent.min(self.indent + 2);
        let line = line.trim_end();
        self.lines.push(
            line.get(strip..)
                .unwrap_or_else(|| line.trim_start())
                .to_owned(),
        );
    }

    fn close(mut self) -> Result<Option<GroupedCriterion>, CriteriaGroupRule> {
        while self.lines.last().is_some_and(String::is_empty) {
            self.lines.pop();
        }
        let verifier = match self.group {
            Group::Judge => Verifier::Judge,
            Group::MergePath => {
                let (check, merge_path) = self
                    .lines
                    .last()
                    .and_then(|line| parse_check_line(line))
                    .filter(|_| self.lines.len() > 1)
                    .ok_or(CriteriaGroupRule::NoCheck)?;
                self.lines.pop();
                Verifier::MergePath { check, merge_path }
            }
        };
        let criterion = self.lines.join("\n");
        if criterion.trim().is_empty() {
            // A blank item states nothing: C6b counts no such item, and neither does this.
            return match verifier {
                Verifier::Judge => Ok(None),
                Verifier::MergePath { .. } => Err(CriteriaGroupRule::NoCheck),
            };
        }
        Ok(Some(GroupedCriterion {
            criterion,
            verifier,
            origin: self.origin,
        }))
    }
}

/// Every criterion a body's `## Acceptance criteria` section states, with its group, in the
/// order the section states them — the task's own, then its amendment's where the body is a
/// composed task carrying one.
///
/// Inside the section an item under `### Merge-path-verified` is merge-path-verified, and so
/// is one under `### Amendment` that follows that amendment's `**Merge-path-verified**`
/// label. Every other item is judge-verified: one before any sub-heading, one under
/// `### Judge-verified`, and one under any other sub-heading, `### Merge resolution` among
/// them. A body stating no section states no criteria. The reading takes the first section
/// line; a body repeating it is C6b's to refuse.
///
/// # Errors
///
/// The [`CriteriaGroupRule`] the first breach in the section's order breaks: a
/// merge-path-verified item with no well-formed `Check:` line as its last line, or a group
/// heading the section — or its amendment — holds a second time.
pub fn read_criteria(body: &str) -> Result<Vec<GroupedCriterion>, CriteriaGroupRule> {
    let mut lines = body.lines();
    if !lines.any(|line| line.trim_end() == CRITERIA_HEADING) {
        return Ok(Vec::new());
    }
    let mut read = Vec::new();
    let mut open: Option<Open> = None;
    // Which block a line is in decides both whose criterion it is and how a bold label reads.
    let (mut group, mut origin) = (Group::Judge, CriterionOrigin::Task);
    // Which group headings each block has stated: the task's section, and its amendment.
    let mut task_seen = (false, false);
    let mut amendment_seen = (false, false);
    let close = |open: &mut Option<Open>, read: &mut Vec<GroupedCriterion>| {
        open.take()
            .map(Open::close)
            .transpose()
            .map(|closed| read.extend(closed.flatten()))
    };
    for line in lines {
        if crate::plan::is_section_heading(line.trim_end()) {
            break;
        }
        match classify(line, origin) {
            kind @ (Line::JudgeGroup | Line::MergePathGroup) => {
                close(&mut open, &mut read)?;
                let seen = match origin {
                    CriterionOrigin::Amendment => &mut amendment_seen,
                    CriterionOrigin::Task => &mut task_seen,
                };
                let (judge, merge_path) = seen;
                let (flag, next) = match kind {
                    Line::JudgeGroup => (judge, Group::Judge),
                    _ => (merge_path, Group::MergePath),
                };
                if *flag {
                    return Err(CriteriaGroupRule::Repeated);
                }
                *flag = true;
                group = next;
            }
            Line::Amendment => {
                close(&mut open, &mut read)?;
                (group, origin) = (Group::Judge, CriterionOrigin::Amendment);
            }
            Line::OtherHeading => {
                close(&mut open, &mut read)?;
                (group, origin) = (Group::Judge, CriterionOrigin::Task);
            }
            Line::OtherLabel => {
                close(&mut open, &mut read)?;
                group = Group::Judge;
            }
            Line::Blank => {
                if let Some(item) = &mut open {
                    item.lines.push(String::new());
                }
            }
            Line::Item(indent, text) => {
                if let Some(item) = open.as_mut().filter(|item| indent > item.indent) {
                    item.continued(line, indent);
                } else {
                    close(&mut open, &mut read)?;
                    open = Some(Open {
                        indent,
                        group,
                        origin,
                        lines: vec![text.to_owned()],
                    });
                }
            }
            Line::Text(indent) => {
                if let Some(item) = open.as_mut().filter(|item| indent > item.indent) {
                    item.continued(line, indent);
                } else {
                    close(&mut open, &mut read)?;
                }
            }
        }
    }
    close(&mut open, &mut read)?;
    Ok(read)
}

/// Every criterion of a stored task and the node's stored amendment, read from the body the
/// dispatch composes them into: the task's own, then the amendment's, each with its group.
///
/// # Errors
///
/// As [`read_criteria`]: the task's breach first, then the amendment's.
pub fn task_criteria(
    task: &str,
    amendment: Option<&str>,
) -> Result<Vec<GroupedCriterion>, CriteriaGroupRule> {
    check_task_groups(task)?;
    if let Some(amendment) = amendment {
        check_amendment_groups(amendment)?;
    }
    read_criteria(&crate::plan::with_amendment(task, amendment))
}

/// The structural rules over a task body as it is stored.
///
/// # Errors
///
/// As [`read_criteria`].
pub fn check_task_groups(task: &str) -> Result<(), CriteriaGroupRule> {
    read_criteria(task).map(drop)
}

/// The structural rules over an amendment's stored text — the amend op's `text` — read as
/// the dispatch renders it under `### Amendment`.
///
/// Its shape is a task body's: optional `### Judge-verified` clauses, then an optional
/// `### Merge-path-verified` heading whose items each carry their `Check:` line. Text with
/// neither heading is all judge-verified.
///
/// # Errors
///
/// As [`read_criteria`].
pub fn check_amendment_groups(amendment: &str) -> Result<(), CriteriaGroupRule> {
    read_criteria(&format!(
        "{CRITERIA_HEADING}\n\n{AMENDMENT_HEADING}\n\n{}",
        crate::plan::amendment_clauses(amendment)
    ))
    .map(drop)
}

/// Whether a text holds a group heading line, which a note's criterion may not.
pub(crate) fn states_a_group(text: &str) -> bool {
    text.lines()
        .map(str::trim)
        .any(|line| line == JUDGE_VERIFIED_HEADING || line == MERGE_PATH_VERIFIED_HEADING)
}

/// A composed task with the engine's instruction to the judge beside every group of its
/// `## Acceptance criteria` section, where the task or its amendment holds a
/// merge-path-verified group.
///
/// The trigger is the whole composed section: one merge-path-verified group — in the task's
/// own criteria or under `### Amendment` — and every group of the section is instructed. The
/// merge-path-verified instruction goes under each `### Merge-path-verified` heading and
/// `**Merge-path-verified**` label. The judge-verified instruction goes under each
/// `### Judge-verified` heading and `**Judge-verified**` label, and ahead of the first item of
/// every judge-verified group that has no such heading: the items opening the section, those
/// under `### Amendment` before any label, and those under any other sub-heading or label,
/// `### Merge resolution` among them. A section holding no merge-path-verified group is left
/// exactly as it is, so a task and amendment stating none compose byte-identical to before.
/// The stored body is never changed: this is applied to what a dispatch is handed.
pub(crate) fn instructed(task: &str) -> String {
    let lines: Vec<&str> = task.split_inclusive('\n').collect();
    let Some(start) = lines
        .iter()
        .position(|line| line.trim_end() == CRITERIA_HEADING)
    else {
        return task.to_owned();
    };
    let end = lines[start + 1..]
        .iter()
        .position(|line| crate::plan::is_section_heading(line.trim_end()))
        .map_or(lines.len(), |at| start + 1 + at);
    // Every line of the section, read in the block — the task's, or its amendment's — it
    // stands in, since a bold label is a group label only inside an amendment.
    let mut block = CriterionOrigin::Task;
    let kinds: Vec<(usize, Line<'_>)> = (start + 1..end)
        .map(|at| {
            let kind = classify(lines[at], block);
            match kind {
                Line::Amendment => block = CriterionOrigin::Amendment,
                Line::OtherHeading => block = CriterionOrigin::Task,
                _ => {}
            }
            (at, kind)
        })
        .collect();
    if !kinds
        .iter()
        .any(|(_, kind)| matches!(kind, Line::MergePathGroup))
    {
        return task.to_owned();
    }
    let mut insert_after: Vec<(usize, &str)> = Vec::new();
    let mut insert_before: Vec<(usize, &str)> = Vec::new();
    // Whether the group being walked is a judge-verified one with no heading of its own whose
    // first item has not been reached yet: the section opens with one.
    let mut unheaded_judge = true;
    for (at, kind) in &kinds {
        match kind {
            Line::JudgeGroup => {
                insert_after.push((*at, JUDGE_VERIFIED_INSTRUCTION));
                unheaded_judge = false;
            }
            Line::MergePathGroup => {
                insert_after.push((*at, MERGE_PATH_VERIFIED_INSTRUCTION));
                unheaded_judge = false;
            }
            Line::Amendment | Line::OtherHeading | Line::OtherLabel => unheaded_judge = true,
            Line::Item(..) if unheaded_judge => {
                insert_before.push((*at, JUDGE_VERIFIED_INSTRUCTION));
                unheaded_judge = false;
            }
            Line::Item(..) | Line::Text(..) | Line::Blank => {}
        }
    }
    if insert_after.is_empty() && insert_before.is_empty() {
        return task.to_owned();
    }
    let mut composed = String::with_capacity(task.len() + 1024);
    for (at, line) in lines.iter().enumerate() {
        if let Some((_, instruction)) = insert_before.iter().find(|(before, _)| *before == at) {
            // A paragraph of its own, so a heading or sentence directly above it stays apart.
            if !composed.ends_with("\n\n") {
                composed.push('\n');
            }
            composed.push_str(instruction);
            composed.push_str("\n\n");
        }
        composed.push_str(line);
        if let Some((_, instruction)) = insert_after.iter().find(|(after, _)| *after == at) {
            if !line.ends_with('\n') {
                composed.push('\n');
            }
            composed.push('\n');
            composed.push_str(instruction);
            composed.push('\n');
            let next_blank = lines.get(at + 1).is_some_and(|next| next.trim().is_empty());
            if !next_blank {
                composed.push('\n');
            }
        }
    }
    composed
}

#[cfg(test)]
mod tests {
    use super::*;

    fn merge(criterion: &str, check: &str, merge_path: &str) -> GroupedCriterion {
        GroupedCriterion {
            criterion: criterion.to_owned(),
            verifier: Verifier::MergePath {
                check: CheckName::new(check).expect("a check name"),
                merge_path: CheckName::new(merge_path).expect("a merge-path name"),
            },
            origin: CriterionOrigin::Task,
        }
    }

    fn judged(criterion: &str, origin: CriterionOrigin) -> GroupedCriterion {
        GroupedCriterion {
            criterion: criterion.to_owned(),
            verifier: Verifier::Judge,
            origin,
        }
    }

    #[test]
    fn a_grouped_section_reads_back_each_criterion_with_its_verifier() {
        let task = "## What\nx\n\n## Acceptance criteria\n\n### Judge-verified\n\n- a\n- b\n  \
                    c\n\n### Merge-path-verified\n\n- m\n  n\n  Check: `tests/x.rs`, run on the \
                    merge path by `test-linux`.\n\n## Additional info\n- not a criterion\n";
        assert_eq!(
            read_criteria(task),
            Ok(vec![
                judged("a", CriterionOrigin::Task),
                judged("b\nc", CriterionOrigin::Task),
                merge("m\nn", "tests/x.rs", "test-linux"),
            ])
        );
        assert_eq!(
            read_criteria("## Acceptance criteria\n\n### Merge-path-verified\n\n- m\n\n## Next\n"),
            Err(CriteriaGroupRule::NoCheck)
        );
        assert_eq!(
            read_criteria(
                "## Acceptance criteria\n\n### Merge-path-verified\n\n- m\n  Check: `a`b`, run \
                 on the merge path by `c`.\n"
            ),
            Err(CriteriaGroupRule::NoCheck)
        );
        assert_eq!(
            read_criteria(
                "## Acceptance criteria\n\n### Judge-verified\n\n- a\n\n### Judge-verified\n- b\n"
            ),
            Err(CriteriaGroupRule::Repeated)
        );
    }

    #[test]
    fn an_amendment_reads_as_rendered_and_its_check_line_stays_its_own() {
        let amendment = "- relaxed\n\n### Merge-path-verified\n\n- held\n  Check: `lint`, run \
                         on the merge path by `pre-push`.\n";
        let clauses = crate::plan::amendment_clauses(amendment);
        assert!(
            clauses.contains("**Merge-path-verified**\n\n- held\n  Check: `lint`, run on the merge path by `pre-push`.\n"),
            "{clauses}"
        );
        let read = task_criteria("## Acceptance criteria\n- it ships\n", Some(amendment))
            .expect("well formed");
        let mut held = merge("held", "lint", PRE_PUSH);
        held.origin = CriterionOrigin::Amendment;
        assert_eq!(
            read,
            vec![
                judged("it ships", CriterionOrigin::Task),
                judged("relaxed", CriterionOrigin::Amendment),
                held,
            ]
        );
        // With neither heading the amendment is all judge-verified, read as before.
        assert_eq!(
            check_amendment_groups("Relax the bar.\nIt is one clause."),
            Ok(())
        );
        assert_eq!(
            check_amendment_groups("### Merge-path-verified\n- held\n"),
            Err(CriteriaGroupRule::NoCheck)
        );
    }

    #[test]
    fn instructions_land_under_each_group_and_nowhere_without_one() {
        let plain = "## Acceptance criteria\n\n- a\n\n### Merge resolution\n- b\n";
        assert_eq!(instructed(plain), plain);
        let grouped = "## Acceptance criteria\n\n### Judge-verified\n\n- a\n\n### \
                       Merge-path-verified\n\n- m\n  Check: `t`, run on the merge path by \
                       `pre-push`.\n\n## Additional info\n";
        let composed = instructed(grouped);
        assert_eq!(
            composed,
            format!(
                "## Acceptance criteria\n\n### Judge-verified\n\n{JUDGE_VERIFIED_INSTRUCTION}\n\n- \
                 a\n\n### Merge-path-verified\n\n{MERGE_PATH_VERIFIED_INSTRUCTION}\n\n- m\n  Check: \
                 `t`, run on the merge path by `pre-push`.\n\n## Additional info\n"
            )
        );
        assert_eq!(read_criteria(&composed), read_criteria(grouped));
        // No judge heading: the instruction goes ahead of the judge-verified items.
        let headless = "## Acceptance criteria\n\n- derived\n\n### Merge-path-verified\n\n- m\n  \
                        Check: `t`, run on the merge path by `pre-push`.\n";
        assert!(instructed(headless).starts_with(&format!(
            "## Acceptance criteria\n\n{JUDGE_VERIFIED_INSTRUCTION}\n\n- derived\n"
        )));
        // A plain task whose amendment holds the merge-path group: the task's criteria, the
        // amendment's own judge clauses and a `### Merge resolution` item are all instructed.
        let across = "## Acceptance criteria\n\n- it ships\n\n### Amendment\nPrecedence.\n\n- \
                      relaxed\n\n**Merge-path-verified**\n\n- held\n  Check: `t`, run on the \
                      merge path by `pre-push`.\n\n### Merge resolution\nPreamble.\n\n- \
                      merged\n";
        assert_eq!(
            instructed(across),
            format!(
                "## Acceptance criteria\n\n{JUDGE_VERIFIED_INSTRUCTION}\n\n- it ships\n\n### \
                 Amendment\nPrecedence.\n\n{JUDGE_VERIFIED_INSTRUCTION}\n\n- relaxed\n\n\
                 **Merge-path-verified**\n\n{MERGE_PATH_VERIFIED_INSTRUCTION}\n\n- held\n  \
                 Check: `t`, run on the merge path by `pre-push`.\n\n### Merge \
                 resolution\nPreamble.\n\n{JUDGE_VERIFIED_INSTRUCTION}\n\n- merged\n"
            )
        );
        assert_eq!(read_criteria(&instructed(across)), read_criteria(across));
    }
}
