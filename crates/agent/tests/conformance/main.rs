//! Runs the official A2UI agent conformance cases that `docs/a2ui/conformance.md` selects,
//! one test per case, against the pinned checkout named by `MEOLLI_A2UI`.
//!
//! The selection is `selection.json`, written by `docs/checks/conformance.py
//! --write-agent-selection`. A case whose action has no handler yet is registered as
//! ignored; `scripts/check-conformance.py` allows that only for the actions it lists as
//! pending.
#![expect(
    clippy::disallowed_methods,
    reason = "the harness reads the pinned A2UI checkout from disk; the agent crate's no-I/O rule covers the library, not its tests"
)]

mod catalog_cases;
mod prompt_cases;
mod skill_cases;
mod support;

use std::sync::Arc;

use libtest_mimic::{Arguments, Trial};
use meolli_conformance::{Handler, Repo, Unhandled, case_trials, coverage, failing};

const SELECTION: &str = include_str!("selection.json");

fn handler(action: &str) -> Option<Handler> {
    Some(match action {
        "provide_catalog" => catalog_cases::provide_catalog,
        "transform_catalog" => catalog_cases::transform_catalog,
        "generate_prompt_snippet" => prompt_cases::generate_prompt_snippet,
        "export_to_directory" => skill_cases::export_to_directory,
        "skill_set" => skill_cases::skill_set_case,
        "monolithic_skill_equals_prompt_snippet" => skill_cases::monolithic,
        _ => return None,
    })
}

fn trials() -> Vec<Trial> {
    let repo = match Repo::from_env() {
        Ok(repo) => Arc::new(repo),
        Err(message) => return vec![failing("agent::setup", message)],
    };
    let (mut trials, problems) = case_trials(&repo, SELECTION, handler, Unhandled::Ignore);
    trials.push(coverage("agent::coverage", problems));
    trials
}

fn main() {
    libtest_mimic::run(&Arguments::from_args(), trials()).exit();
}
