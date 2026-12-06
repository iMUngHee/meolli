//! Shared plumbing: loading suites and fixtures, strict key checks, comparisons and error
//! matching, following `conformance/conformance_harness_implementation_guide.md`.

use std::path::{Path, PathBuf};

use meolli_a2ui::{A2uiError, ErrorDetail, ErrorKind};
use saphyr::{LoadableYamlNode, Scalar, Yaml};
use serde_json::{Map, Number, Value};

/// The result of one case: `Err` carries the reason it failed.
pub type Outcome = Result<(), String>;

/// The pinned A2UI checkout.
#[derive(Debug, Clone)]
pub struct Repo {
    root: PathBuf,
}

impl Repo {
    pub fn new(root: PathBuf) -> Result<Self, String> {
        if root.join("conformance/conformance_schema.json").is_file() {
            Ok(Self { root })
        } else {
            Err(format!(
                "{} is not an A2UI checkout (no conformance/conformance_schema.json)",
                root.display()
            ))
        }
    }

    /// A path relative to the repository root, as the core suites write them.
    pub fn path(&self, relative: &str) -> PathBuf {
        self.root.join(relative)
    }

    /// A JSON fixture relative to the repository root.
    pub fn json(&self, relative: &str) -> Result<Value, String> {
        let path = self.path(relative);
        let text = std::fs::read_to_string(&path)
            .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
        serde_json::from_str(&text).map_err(|e| format!("{} is not JSON: {e}", path.display()))
    }
}

/// Loads a file holding one YAML 1.2 document, as JSON.
pub fn load_document(path: &Path) -> Result<Value, String> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    let docs =
        Yaml::load_from_str(&text).map_err(|e| format!("{} is not YAML: {e}", path.display()))?;
    let [doc] = docs.as_slice() else {
        return Err(format!("{} must hold one YAML document", path.display()));
    };
    yaml_to_json(doc)
}

/// Loads a suite file: a YAML 1.2 list of cases, or a `{tests: [...]}` map.
pub fn load_suite(path: &Path) -> Result<Vec<Value>, String> {
    match load_document(path)? {
        Value::Array(cases) => Ok(cases),
        Value::Object(mut map) => match map.remove("tests") {
            Some(Value::Array(cases)) => Ok(cases),
            _ => Err(format!("{} has no tests list", path.display())),
        },
        _ => Err(format!(
            "{} is neither a list nor a map of tests",
            path.display()
        )),
    }
}

/// Converts a loaded YAML node to plain JSON. Aliases are already resolved by the loader.
pub fn yaml_to_json(node: &Yaml<'_>) -> Result<Value, String> {
    match node {
        Yaml::Value(scalar) => Ok(match scalar {
            Scalar::Null => Value::Null,
            Scalar::Boolean(b) => Value::Bool(*b),
            Scalar::Integer(i) => Value::Number((*i).into()),
            Scalar::FloatingPoint(f) => Number::from_f64(f.into_inner())
                .map(Value::Number)
                .ok_or_else(|| format!("{} is not a JSON number", f.into_inner()))?,
            Scalar::String(s) => Value::String(s.to_string()),
        }),
        Yaml::Sequence(items) => items
            .iter()
            .map(yaml_to_json)
            .collect::<Result<_, _>>()
            .map(Value::Array),
        Yaml::Mapping(entries) => {
            let mut map = Map::new();
            for (key, value) in entries {
                let Yaml::Value(Scalar::String(key)) = key else {
                    return Err(format!("mapping key {key:?} is not a string"));
                };
                map.insert(key.to_string(), yaml_to_json(value)?);
            }
            Ok(Value::Object(map))
        }
        Yaml::Tagged(_, inner) => yaml_to_json(inner),
        other => Err(format!("unsupported YAML node {other:?}")),
    }
}

/// The case-level keys every case may carry and the harness ignores.
pub const METADATA_KEYS: [&str; 3] = ["name", "description", "features"];

/// Fails when `obj` has a key outside `allowed`, as the guide's strict dispatch rule says.
pub fn known_keys(obj: &Value, allowed: &[&str], kind: &str, case: &str) -> Outcome {
    let Some(map) = obj.as_object() else {
        return Err(format!("{kind} in {case} is not a mapping"));
    };
    match map.keys().find(|k| !allowed.contains(&k.as_str())) {
        Some(key) => Err(format!("Unknown {kind} '{key}' in {case}")),
        None => Ok(()),
    }
}

/// Fails when a case carries a key outside the metadata keys and `allowed`.
pub fn known_case_keys(case: &Value, allowed: &[&str], name: &str) -> Outcome {
    let all: Vec<&str> = METADATA_KEYS.iter().chain(allowed).copied().collect();
    known_keys(case, &all, "case key", name)
}

pub fn str_field<'a>(obj: &'a Value, key: &str, case: &str) -> Result<&'a str, String> {
    obj.get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("{case}: '{key}' must be a string"))
}

/// Sorts the arrays under `enum` and `required`, whose order the comparisons ignore.
pub fn normalized(value: &Value) -> Value {
    match value {
        Value::Object(map) => Value::Object(
            map.iter()
                .map(|(k, v)| {
                    let mut v = normalized(v);
                    if (k == "enum" || k == "required")
                        && let Value::Array(items) = &mut v
                    {
                        items.sort_by_key(ToString::to_string);
                    }
                    (k.clone(), v)
                })
                .collect(),
        ),
        Value::Array(items) => Value::Array(items.iter().map(normalized).collect()),
        other => other.clone(),
    }
}

/// Compares two JSON values ignoring object key order and the order of `enum` and
/// `required` values.
pub fn same(actual: &Value, expected: &Value, what: &str) -> Outcome {
    if normalized(actual) == normalized(expected) {
        Ok(())
    } else {
        Err(format!("{what}: expected {expected}, got {actual}"))
    }
}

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

fn normalize_message(text: &str) -> String {
    text.to_lowercase().replace('"', "'").replace("','", "', '")
}

/// Whether `actual` matches the expected message the way the reference harness accepts it:
/// a case-insensitive substring, one of the phrasings other SDKs use for the same
/// condition, or a regular expression (some expected messages hold metacharacters meant
/// literally, such as `$ref`, so the substring test comes first).
fn message_matches(actual: &str, expected: &str) -> bool {
    let (exp, act) = (normalize_message(expected), normalize_message(actual));
    act.contains(&exp)
        || (exp.contains("orphan") && (act.contains("orphan") || act.contains("not reachable")))
        || (exp.contains("circular")
            && (act.contains("circular") || act.contains("self-reference")))
        || (exp.contains("is a required property")
            && (act.contains("missing") || act.contains("required")))
        || regex::Regex::new(expected).is_ok_and(|re| re.is_match(actual))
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
