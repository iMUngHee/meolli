//! Shared plumbing: loading suites and fixtures, strict key checks, comparisons and error
//! matching, following `conformance/conformance_harness_implementation_guide.md`.

use meolli_a2ui::{A2uiError, ErrorDetail, ErrorKind};
use serde_json::Value;

pub use meolli_conformance::{
    Outcome, Repo, known_case_keys, known_keys, load_document, load_suite, message_matches, same,
    str_field,
};

fn category_matches(error: &A2uiError, category: &str) -> Result<bool, String> {
    Ok(match category {
        "ValidationError" => error.is_validation(),
        // The reference harness accepts a recursion error for an integrity expectation
        // (`IntegrityError: (A2uiIntegrityError, A2uiRecursionError)` in its category table).
        "IntegrityError" => matches!(error.kind(), ErrorKind::Integrity | ErrorKind::Recursion),
        "RecursionError" => error.kind() == ErrorKind::Recursion,
        "ParseError" => error.kind() == ErrorKind::Parse,
        "CatalogError" => error.kind() == ErrorKind::Catalog,
        "DataError" => error.kind() == ErrorKind::Data,
        "StateError" => error.kind() == ErrorKind::State,
        other => return Err(format!("unknown error category '{other}'")),
    })
}

/// Whether an emitted path matches the expected one. A missing required field is reported
/// at the field by some SDKs and at its parent by others, so the field's pointer is also
/// accepted for an expected parent when a `missing_field` detail names that field.
fn path_matches(expected: &str, actual: Option<&str>, details: &[ErrorDetail]) -> bool {
    let Some(actual) = actual else { return false };
    actual == expected
        || details.iter().any(|d| {
            d.code == "missing_field"
                && actual.strip_prefix(expected).is_some_and(|rest| {
                    rest.starts_with('/')
                        && !rest[1..].contains('/')
                        && (d.path == actual || d.path == rest)
                })
        })
}

/// A pointer for a path written in either JSON Pointer or dotted form (`messages.0.version`).
fn as_pointer(path: &str) -> String {
    if path.starts_with('/') || path.is_empty() {
        path.to_owned()
    } else {
        format!("/{}", path.replace('.', "/"))
    }
}

fn detail_matches(actual: &ErrorDetail, expected: &Value, case: &str) -> Result<bool, String> {
    known_keys(
        expected,
        &["path", "code", "message", "surfaceId"],
        "expectError.details[] key",
        case,
    )?;
    let path_ok = expected
        .get("path")
        .and_then(Value::as_str)
        .is_none_or(|p| as_pointer(p) == actual.path);
    let code_ok = expected
        .get("code")
        .and_then(Value::as_str)
        .is_none_or(|c| {
            c == actual.code
                || (c == "invalid_value"
                    && matches!(
                        actual.code.as_str(),
                        "type_mismatch" | "unrecognized_component"
                    ))
        });
    let message_ok = expected
        .get("message")
        .and_then(Value::as_str)
        .is_none_or(|m| message_matches(&actual.message, m));
    let surface_ok = expected
        .get("surfaceId")
        .and_then(Value::as_str)
        .is_none_or(|sid| actual.surface_id.as_deref() == Some(sid));
    Ok(path_ok && code_ok && message_ok && surface_ok)
}

const EXPECT_ERROR_KEYS: [&str; 8] = [
    "category",
    "code",
    "details",
    "functionCallId",
    "message",
    "path",
    "rendererError",
    "surfaceId",
];
const RENDERER_ERROR_BODY_KEYS: [&str; 5] =
    ["code", "functionCallId", "message", "path", "surfaceId"];

/// Checks the renderer-to-agent `error` message emitted for a refusal against a
/// `rendererError` expectation, after validating it against the v1.0 schema.
fn check_renderer_error(
    outbound: &[Value],
    expected: &Value,
    details: &[ErrorDetail],
    case: &str,
) -> Outcome {
    let body_expected = if expected.get("error").is_some() {
        known_keys(expected, &["version", "error"], "rendererError key", case)?;
        &expected["error"]
    } else {
        expected
    };
    known_keys(
        body_expected,
        &RENDERER_ERROR_BODY_KEYS,
        "rendererError.error key",
        case,
    )?;
    let message = outbound
        .iter()
        .rev()
        .find(|m| m.get("error").is_some())
        .ok_or_else(|| format!("{case}: expected an error message to be emitted, none was"))?;
    meolli_a2ui::validate_outbound(message)
        .map_err(|e| format!("{case}: emitted error message is invalid: {e}"))?;
    if let Some(version) = expected.get("version") {
        same(
            &message["version"],
            version,
            &format!("{case} rendererError.version"),
        )?;
    }
    let body = &message["error"];
    if let Some(want) = body_expected.get("path").and_then(Value::as_str)
        && !path_matches(want, body.get("path").and_then(Value::as_str), details)
    {
        return Err(format!(
            "{case}: rendererError.path expected {want}, got {}",
            body.get("path").unwrap_or(&Value::Null)
        ));
    }
    for key in ["code", "surfaceId", "functionCallId"] {
        if let Some(want) = body_expected.get(key) {
            same(
                body.get(key).unwrap_or(&Value::Null),
                want,
                &format!("{case} rendererError.{key}"),
            )?;
        }
    }
    if body_expected.get("functionCallId").is_some()
        && body_expected.get("surfaceId").is_none()
        && body.get("surfaceId").is_some()
    {
        return Err(format!(
            "{case}: a function-call error carries a surfaceId: {body}"
        ));
    }
    if let Some(want) = body_expected.get("message").and_then(Value::as_str)
        && !message_matches(body["message"].as_str().unwrap_or_default(), want)
    {
        return Err(format!(
            "{case}: rendererError.message expected '{want}' in {body}"
        ));
    }
    Ok(())
}

/// Checks an error, and the messages emitted with it, against an `expectError` /
/// `expect_error` specification.
pub fn check_error(error: &A2uiError, outbound: &[Value], spec: &Value, case: &str) -> Outcome {
    let details_text: Vec<&str> = error.details().iter().map(|d| d.message.as_str()).collect();
    let full_text = format!("{} {}", error, details_text.join(" "));
    match spec {
        Value::String(message) => {
            if message_matches(&full_text, message) {
                Ok(())
            } else {
                Err(format!(
                    "{case}: expected message matching '{message}', got {error}"
                ))
            }
        }
        Value::Object(_) => {
            known_keys(spec, &EXPECT_ERROR_KEYS, "expectError key", case)?;
            if let Some(category) = spec.get("category").and_then(Value::as_str)
                && !category_matches(error, category)?
            {
                return Err(format!("{case}: expected {category}, got {error}"));
            }
            if let Some(message) = spec.get("message").and_then(Value::as_str)
                && !message_matches(&full_text, message)
            {
                return Err(format!(
                    "{case}: expected message matching '{message}', got {error}"
                ));
            }
            if let Some(code) = spec.get("code").and_then(Value::as_str)
                && error.code() != code
                && !error.details().iter().any(|d| d.code == code)
            {
                return Err(format!(
                    "{case}: expected code {code}, got {} ({error})",
                    error.code()
                ));
            }
            if let Some(path) = spec.get("path").and_then(Value::as_str)
                && !path_matches(path, error.path(), error.details())
                && !error.details().iter().any(|d| d.path == path)
            {
                return Err(format!(
                    "{case}: expected path {path}, got {:?} ({error})",
                    error.path()
                ));
            }
            if let Some(sid) = spec.get("surfaceId").and_then(Value::as_str)
                && error.surface_id() != Some(sid)
            {
                return Err(format!(
                    "{case}: expected surfaceId {sid}, got {:?}",
                    error.surface_id()
                ));
            }
            if let Some(id) = spec.get("functionCallId").and_then(Value::as_str)
                && error.function_call_id() != Some(id)
            {
                return Err(format!(
                    "{case}: expected functionCallId {id}, got {:?}",
                    error.function_call_id()
                ));
            }
            for expected in spec
                .get("details")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                let mut found = false;
                for actual in error.details() {
                    found |= detail_matches(actual, expected, case)?;
                }
                if !found {
                    return Err(format!(
                        "{case}: no detail matches {expected}; details: {:?}",
                        error.details()
                    ));
                }
            }
            if let Some(renderer) = spec.get("rendererError") {
                check_renderer_error(outbound, renderer, error.details(), case)?;
            }
            Ok(())
        }
        other => Err(format!("{case}: malformed error expectation {other}")),
    }
}

/// Checks a raised error against an `expectError` / `expect_error` specification.
pub fn expect_error(result: Result<(), A2uiError>, spec: &Value, case: &str) -> Outcome {
    match result {
        Ok(()) => Err(format!("{case}: expected an error {spec}, got success")),
        Err(error) => check_error(&error, &[], spec, case),
    }
}

/// The `expectError` / `expect_error` of a case or step, under either spelling.
pub fn error_spec(obj: &Value) -> Option<&Value> {
    obj.get("expectError").or_else(|| obj.get("expect_error"))
}
