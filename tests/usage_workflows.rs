//! Every workflow job that hands a personal token keeps its GitHub requests, read off the
//! workflows themselves.
//!
//! A job whose steps receive a personal-token secret — a token of the account rather than the
//! job's own `GITHUB_TOKEN` — and call GitHub through `gh`, `onevcs` or `onetaskgraph` runs
//! `nickderobertis/onevcs/actions/github-usage` as its **first** step, so every request those
//! callers record lands in that job's store. A job that hands a personal token to a caller that
//! records nothing (release-plz, curl, `actions/github-script`) is named in [`NO_RECORDING_CALLER`]
//! with that caller instead. No other job runs the action.

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;

use serde_json::Value;

/// The usage action, without its ref.
const ACTION: &str = "nickderobertis/onevcs/actions/github-usage@";

/// Secrets that are no GitHub token of the account: other services' credentials, and a
/// repository's name.
const NOT_A_PERSONAL_TOKEN: &[&str] = &[
    "GITHUB_TOKEN",
    "OPENAI_API_KEY",
    "CLAUDE_CODE_OAUTH_TOKEN",
    "CARGO_REGISTRY_TOKEN",
    "PYPI_TOKEN",
    "NPM_TOKEN",
    "ONEPIPELINE_SMOKE_REPO",
];

/// `(workflow file, job, the GitHub caller it runs instead)`: jobs handed a personal token whose
/// every GitHub caller bypasses `gh`, so the action would record nothing of them. Empty today:
/// both jobs handed one also run `gh` through `scripts/nx-remote-cache.mjs`.
const NO_RECORDING_CALLER: &[(&str, &str, &str)] = &[];

fn workflows() -> BTreeMap<String, Value> {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(".github/workflows");
    fs::read_dir(&dir)
        .expect("the workflows directory reads")
        .map(|entry| entry.expect("a workflow entry").path())
        .filter(|path| {
            path.extension()
                .is_some_and(|ext| ext == "yml" || ext == "yaml")
        })
        .map(|path| {
            let name = path
                .file_name()
                .expect("a file")
                .to_string_lossy()
                .into_owned();
            let text = fs::read_to_string(&path).expect("the workflow reads");
            let parsed = onepipeline_testfakes::yaml::from_str(&text)
                .unwrap_or_else(|e| panic!("{name} does not parse: {e}"));
            (name, parsed)
        })
        .collect()
}

/// Every `secrets.NAME` a job's text references, anywhere in it.
fn secrets(job: &Value) -> Vec<String> {
    let text = job.to_string();
    let mut found: Vec<String> = text
        .split("secrets.")
        .skip(1)
        .map(|rest| {
            rest.chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                .collect()
        })
        .filter(|name: &String| !name.is_empty())
        .collect();
    found.sort();
    found.dedup();
    found
}

fn personal_tokens(job: &Value) -> Vec<String> {
    secrets(job)
        .into_iter()
        .filter(|name| !NOT_A_PERSONAL_TOKEN.contains(&name.as_str()))
        .collect()
}

fn uses(step: &Value) -> &str {
    step.get("uses").and_then(Value::as_str).unwrap_or_default()
}

fn steps(job: &Value) -> &[Value] {
    job.get("steps")
        .and_then(Value::as_array)
        .map_or(&[], Vec::as_slice)
}

fn exempt(file: &str, job: &str) -> bool {
    NO_RECORDING_CALLER
        .iter()
        .any(|(f, j, _)| *f == file && *j == job)
}

/// What is wrong with the workflows `all`, one line per job.
fn defects(all: &BTreeMap<String, Value>) -> Vec<String> {
    let mut wrong = Vec::new();
    for (file, workflow) in all {
        let Some(jobs) = workflow.get("jobs").and_then(Value::as_object) else {
            continue;
        };
        for (name, job) in jobs {
            let tokens = personal_tokens(job);
            let first = steps(job).first().map(uses).unwrap_or_default();
            let anywhere = steps(job).iter().any(|step| uses(step).starts_with(ACTION));
            if tokens.is_empty() {
                if anywhere {
                    wrong.push(format!(
                        "{file} job `{name}` hands no personal token and runs {ACTION}: only a \
                         job handed one records with it"
                    ));
                }
            } else if exempt(file, name) {
                if anywhere {
                    wrong.push(format!(
                        "{file} job `{name}` is listed as calling GitHub through no recording \
                         caller, and runs {ACTION}: drop one or the other"
                    ));
                }
            } else if !first.starts_with(ACTION) {
                wrong.push(format!(
                    "{file} job `{name}` hands the personal token(s) {tokens:?} and its first \
                     step is not {ACTION}<release>: add it first, or list the job in \
                     NO_RECORDING_CALLER with the GitHub caller it runs instead"
                ));
            }
        }
    }
    for (file, job, _) in NO_RECORDING_CALLER {
        let named = all
            .get(*file)
            .and_then(|workflow| workflow["jobs"].get(*job))
            .is_some_and(|job| !personal_tokens(job).is_empty());
        if !named {
            wrong.push(format!(
                "NO_RECORDING_CALLER lists {file} job `{job}`, which hands no personal token"
            ));
        }
    }
    wrong
}

#[test]
fn every_job_handed_a_personal_token_records_its_github_requests_first() {
    let all = workflows();
    assert!(!all.is_empty(), "no workflow was read");
    let wrong = defects(&all);
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    // The jobs this holds today, so a check that read no job cannot pass.
    for (file, job) in [("ci.yml", "test-linux"), ("release-plz.yml", "release-plz")] {
        assert!(
            uses(&steps(&all[file]["jobs"][job])[0]).starts_with(ACTION),
            "{file} job `{job}`"
        );
    }
}

/// The check fails naming the job, both ways: a job handed a personal token without the
/// action first, and a job handed none that runs it.
#[test]
fn a_job_out_of_line_is_named() {
    let mut all = workflows();
    let ci = all.get_mut("ci.yml").expect("ci.yml");
    let job = ci["jobs"]["test-linux"]["steps"]
        .as_array_mut()
        .expect("test-linux's steps");
    let recorder = job.remove(0);
    ci["jobs"]["lint"]["steps"]
        .as_array_mut()
        .expect("lint's steps")
        .insert(0, recorder);
    ci["jobs"]["added"] = serde_json::json!({
        "steps": [{"run": "gh pr list", "env": {"GH_TOKEN": "${{ secrets.GH_PROJECTS_TOKEN }}"}}],
    });
    let wrong = defects(&all).join("\n");
    for job in ["`test-linux`", "`lint`", "`added`"] {
        assert!(wrong.contains(job), "{job} is not named: {wrong}");
    }
}
