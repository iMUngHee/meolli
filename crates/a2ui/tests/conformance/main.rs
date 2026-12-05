//! Runs the official A2UI conformance cases that `docs/a2ui/conformance.md` selects for the
//! core, one test per case, against the pinned checkout named by `MEOLLI_A2UI`.
//!
//! The selection is `selection.json`, written by `docs/checks/conformance.py
//! --write-selection`. Cases whose action the core does not implement yet are ignored with
//! the reason in [`UNSUPPORTED`]; the `conformance::coverage` test fails when the selection,
//! the suites and that table disagree.
#![expect(
    clippy::disallowed_methods,
    reason = "the harness reads the pinned A2UI checkout from disk and its location from the environment; the core's no-I/O rule covers the library, not its tests"
)]

mod catalog_cases;
mod data_cases;
mod support;

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::Arc;

use libtest_mimic::{Arguments, Trial};
use serde::Deserialize;
use serde_json::Value;

use support::{Outcome, Repo, load_suite};

const SELECTION: &str = include_str!("selection.json");

/// Actions the core does not implement yet, with the reason. An entry no selected case
/// uses fails `conformance::coverage`, so the table shrinks as the actions arrive.
const UNSUPPORTED: &[(&str, &str)] = &[
    (
        "validate",
        "the core does not validate candidate graphs or process messages yet",
    ),
    ("process_messages", "the core has no message processor yet"),
    (
        "select_catalog",
        "the core does not resolve a component's catalog on a surface yet",
    ),
    (
        "get_renderer_data_model",
        "the core does not build the renderer data model envelope yet",
    ),
    ("dispatch_action", "the core does not dispatch actions yet"),
];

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

/// Every UNSUPPORTED entry needs a reason, no handler, and at least one selected case.
fn check_unsupported(used: &BTreeSet<&str>, problems: &mut Vec<String>) {
    for (action, reason) in UNSUPPORTED {
        if reason.trim().is_empty() {
            problems.push(format!("UNSUPPORTED entry {action} has no reason"));
        }
        if handler(action).is_some() {
            problems.push(format!(
                "UNSUPPORTED entry {action} has a handler; remove the entry"
            ));
        } else if !used.contains(action) {
            problems.push(format!(
                "UNSUPPORTED entry {action} matches no selected case; remove it"
            ));
        }
    }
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
    let mut used_unsupported = BTreeSet::new();
    let mut trials = Vec::new();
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
        } else if let Some((action, _)) = UNSUPPORTED.iter().find(|(a, _)| *a == entry.action) {
            used_unsupported.insert(*action);
            trials.push(Trial::test(name, || Ok(())).with_ignored_flag(true));
        } else {
            problems.push(format!(
                "{name}: action {} has neither a handler nor an UNSUPPORTED entry",
                entry.action
            ));
        }
    }
    check_unsupported(&used_unsupported, &mut problems);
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
