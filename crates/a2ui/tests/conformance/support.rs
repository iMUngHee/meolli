//! Shared plumbing: loading suites and fixtures, strict key checks, comparisons and error
//! matching, following `conformance/conformance_harness_implementation_guide.md`.

use std::path::{Path, PathBuf};

use meolli_a2ui::{A2uiError, ErrorKind};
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

/// Loads a suite file: a YAML 1.2 list of cases, or a `{tests: [...]}` map.
pub fn load_suite(path: &Path) -> Result<Vec<Value>, String> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    let docs =
        Yaml::load_from_str(&text).map_err(|e| format!("{} is not YAML: {e}", path.display()))?;
    let [doc] = docs.as_slice() else {
        return Err(format!("{} must hold one YAML document", path.display()));
    };
    match yaml_to_json(doc)? {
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
        "IntegrityError" => error.kind() == ErrorKind::Integrity,
        "RecursionError" => error.kind() == ErrorKind::Recursion,
        "ParseError" => error.kind() == ErrorKind::Parse,
        "CatalogError" => error.kind() == ErrorKind::Catalog,
        "DataError" => error.kind() == ErrorKind::Data,
        "StateError" => error.kind() == ErrorKind::State,
        other => return Err(format!("unknown error category '{other}'")),
    })
}

/// Whether `message` matches the expected message: as a regular expression, or literally,
/// since some expected messages hold regex metacharacters meant literally (`$ref`).
fn message_matches(message: &str, expected: &str) -> bool {
    message.contains(expected) || regex::Regex::new(expected).is_ok_and(|re| re.is_match(message))
}

/// Checks a raised error against an `expectError` / `expect_error` specification.
pub fn expect_error(result: Result<(), A2uiError>, spec: &Value, case: &str) -> Outcome {
    let error = match result {
        Ok(()) => return Err(format!("{case}: expected an error {spec}, got success")),
        Err(e) => e,
    };
    match spec {
        Value::String(message) => {
            if message_matches(error.message(), message) {
                Ok(())
            } else {
                Err(format!(
                    "{case}: expected message matching '{message}', got {error}"
                ))
            }
        }
        Value::Object(_) => {
            known_keys(spec, &["category", "message"], "expectError key", case)?;
            if let Some(category) = spec.get("category").and_then(Value::as_str)
                && !category_matches(&error, category)?
            {
                return Err(format!("{case}: expected {category}, got {error}"));
            }
            if let Some(message) = spec.get("message").and_then(Value::as_str)
                && !message_matches(error.message(), message)
            {
                return Err(format!(
                    "{case}: expected message matching '{message}', got {error}"
                ));
            }
            Ok(())
        }
        other => Err(format!("{case}: malformed error expectation {other}")),
    }
}

/// The `expectError` / `expect_error` of a case or step, under either spelling.
pub fn error_spec(obj: &Value) -> Option<&Value> {
    obj.get("expectError").or_else(|| obj.get("expect_error"))
}
