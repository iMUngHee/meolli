//! `generate_prompt_snippet`, as the reference's `run_format_case` runs it.

use meolli_a2ui::Catalog;
use meolli_agent::prompt_snippet;
use meolli_conformance::{Outcome, Repo, known_case_keys, known_keys, read_json};
use serde_json::Value;

use crate::catalog_cases::{IdDefault, configured};
use crate::support::expect_error;

/// The catalogs of a format case's `catalogs` or `catalog` argument.
pub fn format_catalogs(args: &Value, repo: &Repo) -> Result<Vec<Catalog>, String> {
    let entries: Vec<&Value> = match (args.get("catalogs"), args.get("catalog")) {
        (Some(Value::Array(list)), _) => list.iter().collect(),
        (None, Some(one)) => vec![one],
        _ => Vec::new(),
    };
    entries
        .into_iter()
        .map(|entry| configured(entry, repo, IdDefault::FileName))
        .collect()
}

/// The turns of a format case's `examples` argument, one file each.
pub fn examples(args: &Value, repo: &Repo) -> Result<Vec<Value>, String> {
    args.get("examples")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|path| {
            let path = path.as_str().ok_or("an example path must be a string")?;
            read_json(&repo.fixture(path)?)
        })
        .collect()
}

/// The allowed envelope keys of a format case, if it restricts them.
pub fn allowed_messages(args: &Value) -> Option<Vec<String>> {
    args.get("allowed_messages")
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .filter_map(|m| m.as_str().map(str::to_owned))
                .collect()
        })
}

/// Fails when `snippet` lacks a fragment of `contains` or holds one of `absent`.
pub fn expect_snippet(snippet: &str, case: &Value) -> Outcome {
    let fragments = |key: &str| -> Vec<String> {
        case.get(key)
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|f| f.as_str().map(str::to_owned))
            .collect()
    };
    if let Some(missing) = fragments("expect_contains")
        .iter()
        .find(|f| !snippet.contains(f.as_str()))
    {
        return Err(format!("{missing:?} is not in the snippet"));
    }
    if let Some(present) = fragments("expect_absent")
        .iter()
        .find(|f| snippet.contains(f.as_str()))
    {
        return Err(format!("{present:?} is unexpectedly in the snippet"));
    }
    Ok(())
}

/// Where two texts first differ, with a little context, for a readable failure.
fn first_difference(actual: &str, expected: &str) -> String {
    let at = actual
        .char_indices()
        .zip(expected.chars())
        .find(|((_, a), e)| a != e)
        .map_or(actual.len().min(expected.len()), |((i, _), _)| i);
    let context = |text: &str| -> String {
        text.get(at.saturating_sub(60)..(at + 60).min(text.len()))
            .unwrap_or_default()
            .to_owned()
    };
    format!(
        "differs at byte {at} (lengths {} and {}):\n  got:      {:?}\n  expected: {:?}",
        actual.len(),
        expected.len(),
        context(actual),
        context(expected)
    )
}

pub fn generate_prompt_snippet(case: &Value, repo: &Repo, name: &str) -> Outcome {
    known_case_keys(
        case,
        &[
            "action",
            "args",
            "expect_file",
            "expect_contains",
            "expect_absent",
            "expect_deterministic",
            "expect_error",
        ],
        name,
    )?;
    let args = &case["args"];
    known_keys(
        args,
        &[
            "format",
            "catalogs",
            "catalog",
            "examples",
            "allowed_messages",
        ],
        "arg",
        name,
    )?;
    if args.get("format").and_then(Value::as_str) != Some("direct_json") {
        return Err(format!("{name}: only the direct_json format is selected"));
    }
    let catalogs = format_catalogs(args, repo)?;
    let examples = examples(args, repo)?;
    let allowed = allowed_messages(args);
    let generate = || prompt_snippet(&catalogs, &examples, allowed.as_deref());
    if let Some(spec) = case.get("expect_error") {
        return expect_error(generate().map(|_| ()), spec, name);
    }
    let snippet = generate().map_err(|e| format!("refused: {e}"))?;
    if let Some(path) = case.get("expect_file").and_then(Value::as_str) {
        let expected = std::fs::read_to_string(repo.path(&format!("conformance/{path}")))
            .map_err(|e| format!("cannot read {path}: {e}"))?;
        if snippet != expected {
            return Err(first_difference(&snippet, &expected));
        }
    }
    expect_snippet(&snippet, case)?;
    if case.get("expect_deterministic").and_then(Value::as_bool) == Some(true) {
        let again = generate().map_err(|e| format!("refused: {e}"))?;
        if again != snippet {
            return Err("two generations differ".to_owned());
        }
    }
    Ok(())
}
