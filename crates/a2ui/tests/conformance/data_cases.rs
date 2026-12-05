//! `data_model` (`core/data_model.yaml`) and `resolve_path` (`core/data_context.yaml`).

use meolli_a2ui::{DataModel, resolve_path};
use serde_json::Value;

use crate::support::{
    Outcome, error_spec, expect_error, known_case_keys, known_keys, same, str_field,
};

const DATA_MODEL_KEYS: [&str; 4] = ["catalog", "action", "initial", "steps"];
const GET_STEP_KEYS: [&str; 6] = [
    "op",
    "path",
    "expect",
    "expect_absent",
    "expect_type",
    "expect_error",
];
const WRITE_STEP_KEYS: [&str; 4] = ["op", "path", "value", "expect_error"];

pub fn data_model(case: &Value, name: &str) -> Outcome {
    known_case_keys(case, &DATA_MODEL_KEYS, name)?;
    let mut model = DataModel::new(
        case.get("initial")
            .cloned()
            .unwrap_or_else(|| serde_json::json!({})),
    );
    let steps = case
        .get("steps")
        .and_then(Value::as_array)
        .ok_or_else(|| format!("{name}: no steps"))?;
    for (i, step) in steps.iter().enumerate() {
        let at = format!("{name} step {i}");
        let path = str_field(step, "path", &at)?;
        match str_field(step, "op", &at)? {
            "get" => {
                known_keys(step, &GET_STEP_KEYS, "step key", &at)?;
                let result = model.get(path);
                if let Some(spec) = error_spec(step) {
                    expect_error(result.map(|_| ()), spec, &at)?;
                    continue;
                }
                let value = result.map_err(|e| format!("{at}: get {path} failed: {e}"))?;
                if let Some(expected) = step.get("expect") {
                    same(
                        value.unwrap_or(&Value::Null),
                        expected,
                        &format!("{at} get {path}"),
                    )?;
                }
                if step.get("expect_absent") == Some(&Value::Bool(true)) && value.is_some() {
                    return Err(format!(
                        "{at}: expected {path} to be absent, got {}",
                        value.unwrap_or(&Value::Null)
                    ));
                }
                if let Some(kind) = step.get("expect_type").and_then(Value::as_str) {
                    let actual = match value {
                        Some(Value::Object(_)) => "object",
                        Some(Value::Array(_)) => "list",
                        Some(Value::String(_)) => "string",
                        Some(Value::Number(_)) => "number",
                        Some(Value::Bool(_)) => "boolean",
                        Some(Value::Null) | None => "absent",
                    };
                    if actual != kind {
                        return Err(format!("{at}: expected {path} to be {kind}, got {actual}"));
                    }
                }
            }
            op @ ("set" | "delete") => {
                known_keys(step, &WRITE_STEP_KEYS, "step key", &at)?;
                let result = if op == "set" {
                    let value = step
                        .get("value")
                        .ok_or_else(|| format!("{at}: set needs a value"))?;
                    model.set(path, value.clone())
                } else {
                    model.delete(path)
                };
                match error_spec(step) {
                    Some(spec) => expect_error(result, spec, &at)?,
                    None => result.map_err(|e| format!("{at}: {op} {path} failed: {e}"))?,
                }
            }
            other => return Err(format!("Unknown step op '{other}' in {at}")),
        }
    }
    Ok(())
}

pub fn resolve(case: &Value, name: &str) -> Outcome {
    known_case_keys(case, &["catalog", "action", "args", "expect"], name)?;
    let args = case.get("args").ok_or_else(|| format!("{name}: no args"))?;
    known_keys(args, &["path", "contextPath"], "args key", name)?;
    let path = str_field(args, "path", name)?;
    let context = args
        .get("contextPath")
        .and_then(Value::as_str)
        .unwrap_or("/");
    let expected = case
        .get("expect")
        .ok_or_else(|| format!("{name}: no expect"))?;
    same(&Value::String(resolve_path(path, context)), expected, name)
}
