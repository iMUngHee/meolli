//! Runs the official A2UI conformance cases that `docs/a2ui/conformance.md` selects for the
//! core, one test per case, against the pinned checkout named by `MEOLLI_A2UI`, and
//! meolli's replays of the `node_resolution` scenarios the rules skip (`replay::` tests).
//!
//! The selection is `selection.json`, written by `docs/checks/conformance.py
//! --write-selection`. Every selected case has a handler; the `conformance::coverage` test
//! fails when the selection and the suites disagree.

mod action_cases;
mod catalog_cases;
mod data_cases;
mod processor_cases;
mod replays;
mod support;

use std::sync::Arc;

use libtest_mimic::{Arguments, Trial};
use meolli_conformance::{Handler, Repo, Unhandled, case_trials, coverage, failing};

const SELECTION: &str = include_str!("selection.json");

fn handler(action: &str) -> Option<Handler> {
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

fn trials() -> Vec<Trial> {
    let repo = match Repo::from_env() {
        Ok(repo) => Arc::new(repo),
        Err(message) => return vec![failing("conformance::setup", message)],
    };
    let mut trials = replays::trials(&repo);
    let (cases, problems) = case_trials(&repo, SELECTION, handler, Unhandled::Problem);
    trials.extend(cases);
    trials.push(coverage("conformance::coverage", problems));
    trials
}

fn main() {
    libtest_mimic::run(&Arguments::from_args(), trials()).exit();
}
