//! Runs the official A2UI agent conformance cases that `docs/a2ui/conformance.md` selects,
//! one test per case, against the pinned checkout named by `MEOLLI_A2UI`.
//!
//! `docs/checks/conformance.py --write-agent-selection` generates `selection.json`.
//! A selected case without a handler fails coverage.
#![expect(
    clippy::disallowed_methods,
    reason = "the harness reads the pinned A2UI checkout from disk; the agent crate's no-I/O rule covers the library, not its tests"
)]

mod catalog_cases;
mod format_cases;
mod prompt_cases;
mod response_cases;
mod skill_cases;
mod support;

use std::sync::Arc;

use libtest_mimic::{Arguments, Trial};
use meolli_conformance::{Handler, Repo, case_trials, coverage, failing};

const SELECTION: &str = include_str!("selection.json");

fn handler(action: &str) -> Option<Handler> {
    Some(match action {
        "provide_catalog" => catalog_cases::provide_catalog,
        "transform_catalog" => catalog_cases::transform_catalog,
        "generate_prompt_snippet" => prompt_cases::generate_prompt_snippet,
        "export_to_directory" => skill_cases::export_to_directory,
        "skill_set" => skill_cases::skill_set_case,
        "monolithic_skill_equals_prompt_snippet" => skill_cases::monolithic,
        "unwrap" => response_cases::unwrap_case,
        "wrap" => response_cases::wrap_case,
        "has_format_content" => response_cases::has_format_content_case,
        "compile" => response_cases::compile_case,
        "parse_response" => response_cases::parse_response_case,
        "decompile" => response_cases::decompile_case,
        "create_format" => format_cases::create_format,
        _ => return None,
    })
}

fn trials() -> Vec<Trial> {
    let repo = match Repo::from_env() {
        Ok(repo) => Arc::new(repo),
        Err(message) => return vec![failing("agent::setup", message)],
    };
    let (mut trials, problems) = case_trials(&repo, SELECTION, handler);
    trials.push(coverage("agent::coverage", problems));
    trials
}

fn main() {
    libtest_mimic::run(&Arguments::from_args(), trials()).exit();
}
