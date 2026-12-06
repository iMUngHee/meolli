//! Runs the official A2UI conformance cases that `docs/a2ui/conformance.md` selects for the
//! core, one test per case, against the pinned checkout named by `MEOLLI_A2UI`, and
//! meolli's replays of the `node_resolution` scenarios the rules skip (`replay::` tests).
//!
//! The selection is `selection.json`, written by `docs/checks/conformance.py
//! --write-selection`. Every selected case has a handler; the `conformance::coverage` test
//! fails when the selection and the suites disagree.
#![expect(
    clippy::disallowed_methods,
    reason = "the harness reads the pinned A2UI checkout from disk and its location from the environment; the core's no-I/O rule covers the library, not its tests"
)]

mod action_cases;
mod catalog_cases;
mod data_cases;
mod processor_cases;
mod replays;
mod support;

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::Arc;

use libtest_mimic::{Arguments, Trial};
use serde::Deserialize;
use serde_json::Value;

use support::{Outcome, Repo, load_suite};

const SELECTION: &str = include_str!("selection.json");

#[derive(Debug, Deserialize)]
struct Selected {
    suite: String,
    case: String,
    action: String,
}

fn handler(action: &str) -> Option<fn(&Value, &Repo, &str) -> Outcome> {
    Some(match action {
        "data_model" => |case, _, name| data_cases::data_model(case, name),
        "resolve_path" => |case, _, name| data_cases::resolve(case, name),
        "from_json" => catalog_cases::from_json,
        "round_trip" => catalog_cases::round_trip,
        "validate_common_type" => |case, _, name| catalog_cases::common_type(case, name),
        "validate" => processor_cases::validate,
        "process_messages" => processor_cases::process_messages,
        "select_catalog" => processor_cases::select,
        "get_renderer_data_model" => processor_cases::renderer_data_model,
        "dispatch_action" => action_cases::dispatch,
        _ => return None,
    })
}

fn case_id(case: &Value) -> Option<&str> {
    case.get("id")
        .or_else(|| case.get("name"))
        .and_then(Value::as_str)
}

fn failing(name: &str, message: String) -> Trial {
    Trial::test(name, move || Err(message.into()))
}

/// Loads each suite the selection names; an unreadable or empty suite is a problem.
fn load_suites<'a>(
    repo: &Repo,
    selected: &'a [Selected],
    problems: &mut Vec<String>,
) -> BTreeMap<&'a str, Vec<Value>> {
    let mut suites = BTreeMap::new();
    for suite in selected
        .iter()
        .map(|s| s.suite.as_str())
        .collect::<BTreeSet<_>>()
    {
        match load_suite(&repo.path(&format!("conformance/{suite}"))) {
            Ok(cases) if cases.is_empty() => problems.push(format!("{suite} has no cases")),
            Ok(cases) => {
                suites.insert(suite, cases);
            }
            Err(e) => problems.push(e),
        }
    }
    suites
}

fn trials() -> Vec<Trial> {
    let repo = match std::env::var_os("MEOLLI_A2UI")
        .ok_or_else(|| {
            "MEOLLI_A2UI is not set; run scripts/check.sh, or set it to the output of `python3 scripts/sources.py path a2ui`".to_owned()
        })
        .and_then(|root| Repo::new(PathBuf::from(root)))
    {
        Ok(repo) => Arc::new(repo),
        Err(message) => return vec![failing("conformance::setup", message)],
    };
    let selected: Vec<Selected> = match serde_json::from_str(SELECTION) {
        Ok(s) => s,
        Err(e) => {
            return vec![failing(
                "conformance::setup",
                format!("selection.json: {e}"),
            )];
        }
    };

    let mut problems = Vec::new();
    let suites = load_suites(&repo, &selected, &mut problems);

    let mut seen = BTreeSet::new();
    let mut trials = replays::trials(&repo);
    for entry in &selected {
        let name = format!("{}::{}", entry.suite, entry.case);
        if !seen.insert(name.clone()) {
            problems.push(format!("{name} is selected twice"));
            continue;
        }
        let matches: Vec<&Value> = suites
            .get(entry.suite.as_str())
            .into_iter()
            .flatten()
            .filter(|c| case_id(c) == Some(entry.case.as_str()))
            .collect();
        let [case] = matches.as_slice() else {
            problems.push(format!(
                "{name} occurs {} times in its suite, not once",
                matches.len()
            ));
            continue;
        };
        if case.get("action").and_then(Value::as_str) != Some(entry.action.as_str()) {
            problems.push(format!(
                "{name}: selection says action {}, the suite says {:?}",
                entry.action,
                case.get("action")
            ));
            continue;
        }
        if let Some(run) = handler(&entry.action) {
            let case = (*case).clone();
            let repo = Arc::clone(&repo);
            trials.push(Trial::test(name.clone(), move || {
                run(&case, &repo, &name).map_err(Into::into)
            }));
        } else {
            problems.push(format!("{name}: action {} has no handler", entry.action));
        }
    }
    trials.push(Trial::test("conformance::coverage", move || {
        if problems.is_empty() {
            Ok(())
        } else {
            Err(problems.join("\n").into())
        }
    }));
    trials
}

fn main() {
    libtest_mimic::run(&Arguments::from_args(), trials()).exit();
}
