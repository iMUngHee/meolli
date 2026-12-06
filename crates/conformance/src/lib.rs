//! Loading and matching of the official A2UI conformance cases, shared by meolli's
//! conformance harnesses (the core's and the agent tooling's): the pinned checkout, YAML 1.2
//! suites read as JSON, strict key checks, comparisons, the reference harness's message
//! matching, and one `libtest-mimic` trial per selected case
//! (`conformance/conformance_harness_implementation_guide.md`).
//!
//! It depends on no meolli crate; each harness maps errors to the guide's categories
//! itself.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use libtest_mimic::Trial;
use saphyr::{LoadableYamlNode, Scalar, Yaml};
use serde::Deserialize;
use serde_json::{Map, Number, Value};

/// The result of one case: `Err` carries the reason it failed.
pub type Outcome = Result<(), String>;

/// A handler for one action: the case, the checkout and the case's test name.
pub type Handler = fn(&Value, &Repo, &str) -> Outcome;

/// The pinned A2UI checkout.
#[derive(Debug, Clone)]
pub struct Repo {
    root: PathBuf,
}

impl Repo {
    /// The checkout at `root`.
    ///
    /// # Errors
    ///
    /// When `root` has no `conformance/conformance_schema.json`.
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

    /// The checkout named by `MEOLLI_A2UI`.
    ///
    /// # Errors
    ///
    /// When the variable is unset or names no checkout.
    pub fn from_env() -> Result<Self, String> {
        let root = std::env::var_os("MEOLLI_A2UI").ok_or_else(|| {
            "MEOLLI_A2UI is not set; run scripts/check.sh, or set it to the output of `python3 scripts/sources.py path a2ui`".to_owned()
        })?;
        Self::new(PathBuf::from(root))
    }

    /// A path relative to the checkout root, as the core suites write them.
    #[must_use]
    pub fn path(&self, relative: &str) -> PathBuf {
        self.root.join(relative)
    }

    /// A fixture path as the agent suites write them: relative to `conformance/` (where
    /// `test_data/` lives) or, failing that, to the checkout root (`catalogs/...`).
    ///
    /// # Errors
    ///
    /// When neither place has the file.
    pub fn fixture(&self, relative: &str) -> Result<PathBuf, String> {
        [
            self.root.join("conformance").join(relative),
            self.root.join(relative),
        ]
        .into_iter()
        .find(|p| p.is_file())
        .ok_or_else(|| {
            format!("fixture {relative} is neither under conformance/ nor the checkout root")
        })
    }

    /// A JSON fixture relative to the checkout root.
    ///
    /// # Errors
    ///
    /// When the file cannot be read or is not JSON.
    pub fn json(&self, relative: &str) -> Result<Value, String> {
        read_json(&self.path(relative))
    }
}

/// The JSON document in the file at `path`.
///
/// # Errors
///
/// When the file cannot be read or is not JSON.
pub fn read_json(path: &Path) -> Result<Value, String> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    serde_json::from_str(&text).map_err(|e| format!("{} is not JSON: {e}", path.display()))
}

/// Loads a file holding one YAML 1.2 document, as JSON.
///
/// # Errors
///
/// When the file cannot be read, is not YAML, holds more or fewer than one document, or
/// holds something JSON cannot represent.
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
///
/// # Errors
///
/// As [`load_document`], or when the document is neither form.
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
///
/// # Errors
///
/// For a non-finite float, a non-string mapping key or a node JSON cannot represent.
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
///
/// # Errors
///
/// Naming the first unknown key, or when `obj` is not a mapping.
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
///
/// # Errors
///
/// As [`known_keys`].
pub fn known_case_keys(case: &Value, allowed: &[&str], name: &str) -> Outcome {
    let all: Vec<&str> = METADATA_KEYS.iter().chain(allowed).copied().collect();
    known_keys(case, &all, "case key", name)
}

/// The string field `key` of `obj`.
///
/// # Errors
///
/// When it is missing or not a string.
pub fn str_field<'a>(obj: &'a Value, key: &str, case: &str) -> Result<&'a str, String> {
    obj.get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("{case}: '{key}' must be a string"))
}

/// Sorts the arrays under `enum` and `required`, whose order the comparisons ignore.
#[must_use]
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
///
/// # Errors
///
/// Showing both values when they differ.
pub fn same(actual: &Value, expected: &Value, what: &str) -> Outcome {
    if normalized(actual) == normalized(expected) {
        Ok(())
    } else {
        Err(format!("{what}: expected {expected}, got {actual}"))
    }
}

fn normalize_message(text: &str) -> String {
    text.to_lowercase().replace('"', "'").replace("','", "', '")
}

/// Whether `actual` matches the expected message the way the reference harness accepts it.
///
/// That is a case-insensitive substring, one of the phrasings other SDKs use for the same
/// condition, or a regular expression (some expected messages hold metacharacters meant
/// literally, such as `$ref`, so the substring test comes first).
#[must_use]
pub fn message_matches(actual: &str, expected: &str) -> bool {
    let (exp, act) = (normalize_message(expected), normalize_message(actual));
    act.contains(&exp)
        || (exp.contains("orphan") && (act.contains("orphan") || act.contains("not reachable")))
        || (exp.contains("circular")
            && (act.contains("circular") || act.contains("self-reference")))
        || (exp.contains("is a required property")
            && (act.contains("missing") || act.contains("required")))
        || regex::Regex::new(expected).is_ok_and(|re| re.is_match(actual))
}

/// One entry of a harness's `selection.json`.
#[derive(Debug, Deserialize)]
struct Selected {
    suite: String,
    case: String,
    action: String,
}

/// What a harness does with a selected case whose action it has no handler for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unhandled {
    /// Report it as a problem of the coverage test.
    Problem,
    /// Register the case as an ignored test; the inventory check decides whether that is
    /// allowed.
    Ignore,
}

/// A failing trial carrying `message`.
#[must_use]
pub fn failing(name: &str, message: String) -> Trial {
    Trial::test(name, move || Err(message.into()))
}

fn case_id(case: &Value) -> Option<&str> {
    case.get("id")
        .or_else(|| case.get("name"))
        .and_then(Value::as_str)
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

/// One trial per case of `selection` (a `selection.json` text), named `<suite>::<case>`.
///
/// Each runs the handler of its action. Also returns the problems the coverage test
/// reports: a case selected twice, missing from its suite, with another action than the
/// suite says, or, with [`Unhandled::Problem`], without a handler.
#[must_use]
pub fn case_trials(
    repo: &Arc<Repo>,
    selection: &str,
    handler: fn(&str) -> Option<Handler>,
    unhandled: Unhandled,
) -> (Vec<Trial>, Vec<String>) {
    let selected: Vec<Selected> = match serde_json::from_str(selection) {
        Ok(s) => s,
        Err(e) => return (Vec::new(), vec![format!("selection.json: {e}")]),
    };
    let mut problems = Vec::new();
    let suites = load_suites(repo, &selected, &mut problems);
    let mut seen = BTreeSet::new();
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
        match (handler(&entry.action), unhandled) {
            (Some(run), _) => {
                let case = (*case).clone();
                let repo = Arc::clone(repo);
                trials.push(Trial::test(name.clone(), move || {
                    run(&case, &repo, &name).map_err(Into::into)
                }));
            }
            (None, Unhandled::Ignore) => {
                trials.push(Trial::test(name, || Ok(())).with_ignored_flag(true));
            }
            (None, Unhandled::Problem) => {
                problems.push(format!("{name}: action {} has no handler", entry.action));
            }
        }
    }
    (trials, problems)
}

/// The coverage trial: passes when `problems` is empty.
#[must_use]
pub fn coverage(name: &str, problems: Vec<String>) -> Trial {
    Trial::test(name, move || {
        if problems.is_empty() {
            Ok(())
        } else {
            Err(problems.join("\n").into())
        }
    })
}
