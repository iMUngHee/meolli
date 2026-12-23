//! `dispatch_action` (`core/actions.yaml`): the action payload goes straight to the core's
//! dispatcher, without catalog validation, so malformed events reach its checks.

use meolli_a2ui::{ActionSource, DataModel, Timestamp, dispatch_action, validate_outbound};
use serde_json::{Value, json};

use crate::support::{Outcome, check_error, error_spec, known_case_keys, known_keys};

const CASE_KEYS: [&str; 10] = [
    "action",
    "protocolVersion",
    "actionPayload",
    "dataModel",
    "scope",
    "surfaceId",
    "sourceComponentId",
    "metadata",
    "expectDispatched",
    "expectError",
];

const DISPATCHED_KEYS: [&str; 7] = [
    "name",
    "surfaceId",
    "sourceComponentId",
    "context",
    "userMessage",
    "metadata",
    "timestampIso8601",
];

/// The reference harness's defaults (`validate_dispatch_action_case`).
const DEFAULT_SURFACE: &str = "main";
const DEFAULT_SOURCE: &str = "test_comp";
const TIMESTAMP: &str = "2026-12-06T10:15:30Z";

pub fn dispatch(case: &Value, _: &crate::support::Repo, name: &str) -> Outcome {
    known_case_keys(case, &CASE_KEYS, name)?;
    let payload = case
        .get("actionPayload")
        .ok_or_else(|| format!("{name}: no actionPayload"))?;
    let text = |key: &str, default: &'static str| {
        case.get(key).map_or(Ok(default.to_owned()), |v| {
            v.as_str()
                .map(str::to_owned)
                .ok_or_else(|| format!("{name}: '{key}' must be a string"))
        })
    };
    let surface_id = text("surfaceId", DEFAULT_SURFACE)?;
    let component_id = text("sourceComponentId", DEFAULT_SOURCE)?;
    let scope = text("scope", "/")?;
    let data = DataModel::new(case.get("dataModel").cloned().unwrap_or_else(|| json!({})));
    let source = ActionSource {
        surface_id: &surface_id,
        component_id: &component_id,
        catalog_id: None,
        data_path: &scope,
    };
    let at = Timestamp::parse(TIMESTAMP).map_err(|e| format!("{name}: {e}"))?;
    let result = dispatch_action(payload, &source, &data, case.get("metadata"), &at);
    let expected = case.get("expectDispatched");
    match (result, error_spec(case)) {
        (Err(error), Some(spec)) => {
            if expected.is_some_and(|e| !e.is_null()) {
                return Err(format!(
                    "{name}: expects both an error and a dispatched action"
                ));
            }
            check_error(&error, &[], spec, name)
        }
        (Ok(message), Some(spec)) => Err(format!(
            "{name}: expected an error {spec}, dispatched {message}"
        )),
        (Err(error), None) => Err(format!("{name}: dispatch failed: {error}")),
        (Ok(message), None) => {
            validate_outbound(&message).map_err(|e| format!("{name}: {e}"))?;
            match expected {
                Some(want @ Value::Object(_)) => check_dispatched(&message["action"], want, name),
                Some(Value::Null) => {
                    Err(format!("{name}: expected no action, dispatched {message}"))
                }
                other => Err(format!("{name}: malformed expectDispatched {other:?}")),
            }
        }
    }
}

fn check_dispatched(action: &Value, expected: &Value, name: &str) -> Outcome {
    known_keys(expected, &DISPATCHED_KEYS, "expectDispatched key", name)?;
    for key in [
        "name",
        "surfaceId",
        "sourceComponentId",
        "context",
        "userMessage",
    ] {
        if let Some(want) = expected.get(key)
            && action.get(key) != Some(want)
        {
            return Err(format!(
                "{name}: expected {key} {want}, got {:?}",
                action.get(key)
            ));
        }
    }
    match (expected.get("metadata"), action.get("metadata")) {
        (Some(Value::Null), Some(got)) => {
            return Err(format!("{name}: expected no metadata, got {got}"));
        }
        (Some(want), got) if !want.is_null() && got != Some(want) => {
            return Err(format!("{name}: expected metadata {want}, got {got:?}"));
        }
        _ => {}
    }
    match expected.get("timestampIso8601") {
        None | Some(Value::Bool(false)) => Ok(()),
        Some(Value::Bool(true)) => action
            .get("timestamp")
            .and_then(Value::as_str)
            .map(Timestamp::parse)
            .transpose()
            .map_err(|e| format!("{name}: {e}"))?
            .map(|_| ())
            .ok_or_else(|| format!("{name}: the action has no timestamp")),
        Some(other) => Err(format!("{name}: malformed timestampIso8601 {other}")),
    }
}
