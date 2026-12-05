//! `from_json` and `round_trip` (`core/catalog.yaml`) and `validate_common_type`
//! (`core/common_types.yaml`).

use std::collections::BTreeSet;

use meolli_a2ui::{Catalog, CatalogOptions, validate_common_type};
use serde_json::Value;

use crate::support::{
    Outcome, Repo, error_spec, expect_error, known_case_keys, known_keys, same, str_field,
};

/// How the reference implementations report a catalog that declares no protocol version:
/// the blueprint treats it as pre-v1.0 (`a2ui_core.blueprint.md`, "Optional protocolVersion").
const UNVERSIONED: &str = "v0.9";

const FROM_JSON_EXPECT_KEYS: [&str; 8] = [
    "catalogId",
    "protocolVersion",
    "components",
    "functions",
    "selfContained",
    "validComponents",
    "invalidComponents",
    "componentMetadata",
];

fn document(case: &Value, repo: &Repo, name: &str) -> Result<Value, String> {
    match (case.get("catalog"), case.get("catalogPath")) {
        (Some(inline), None) => Ok(inline.clone()),
        (None, Some(Value::String(path))) => repo.json(path),
        _ => Err(format!(
            "{name}: give exactly one of catalog and catalogPath"
        )),
    }
}

fn options(case: &Value) -> CatalogOptions {
    CatalogOptions {
        catalog_id: case
            .get("catalogId")
            .and_then(Value::as_str)
            .map(str::to_owned),
        protocol_version: case
            .get("protocolVersion")
            .and_then(Value::as_str)
            .map(str::to_owned),
    }
}

/// Compares a loaded section with an expectation given as a list of names or a map of
/// definitions; both must name exactly the loaded entries.
fn same_entries<'a>(
    loaded: impl Iterator<Item = (&'a String, &'a Value)> + Clone,
    expected: &Value,
    what: &str,
) -> Outcome {
    let names: BTreeSet<&str> = loaded.clone().map(|(n, _)| n.as_str()).collect();
    match expected {
        Value::Array(list) => {
            let wanted: BTreeSet<&str> = list.iter().filter_map(Value::as_str).collect();
            if wanted.len() != list.len() || wanted != names {
                return Err(format!("{what}: expected {wanted:?}, loaded {names:?}"));
            }
            Ok(())
        }
        Value::Object(map) => {
            let wanted: BTreeSet<&str> = map.keys().map(String::as_str).collect();
            if wanted != names {
                return Err(format!("{what}: expected {wanted:?}, loaded {names:?}"));
            }
            for (name, definition) in loaded {
                same(definition, &map[name], &format!("{what} {name}"))?;
            }
            Ok(())
        }
        other => Err(format!("{what}: malformed expectation {other}")),
    }
}

fn check_from_json_expect(catalog: &Catalog, expect: &Value, name: &str) -> Outcome {
    known_keys(expect, &FROM_JSON_EXPECT_KEYS, "expect key", name)?;
    if let Some(id) = expect.get("catalogId") {
        same(
            &Value::String(catalog.id().to_owned()),
            id,
            &format!("{name} catalogId"),
        )?;
    }
    if let Some(version) = expect.get("protocolVersion") {
        let actual = catalog.protocol_version().unwrap_or(UNVERSIONED);
        same(
            &Value::String(actual.to_owned()),
            version,
            &format!("{name} protocolVersion"),
        )?;
    }
    if let Some(components) = expect.get("components") {
        let loaded = catalog
            .components()
            .iter()
            .map(|(n, c)| (n, c.definition()));
        same_entries(loaded, components, &format!("{name} components"))?;
    }
    if let Some(functions) = expect.get("functions") {
        let loaded = catalog.functions().iter().map(|(n, f)| (n, f.definition()));
        same_entries(loaded, functions, &format!("{name} functions"))?;
    }
    if let Some(expected) = expect.get("selfContained").and_then(Value::as_bool)
        && catalog.is_self_contained() != expected
    {
        return Err(format!("{name}: expected selfContained {expected}"));
    }
    for instance in expect
        .get("validComponents")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        catalog
            .validate_component(instance)
            .map_err(|e| format!("{name}: {instance} should be valid: {e}"))?;
    }
    for instance in expect
        .get("invalidComponents")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        match catalog.validate_component(instance) {
            Ok(()) => return Err(format!("{name}: {instance} should be invalid")),
            Err(e) if e.is_validation() => {}
            Err(e) => {
                return Err(format!(
                    "{name}: {instance} should fail validation, got {e}"
                ));
            }
        }
    }
    if let Some(Value::Object(expected)) = expect.get("componentMetadata") {
        for (component, metadata) in expected {
            let loaded = catalog
                .components()
                .get(component)
                .ok_or_else(|| format!("{name}: no component {component}"))?;
            same(
                loaded.metadata().unwrap_or(&Value::Null),
                metadata,
                &format!("{name} metadata of {component}"),
            )?;
        }
    }
    Ok(())
}

pub fn from_json(case: &Value, repo: &Repo, name: &str) -> Outcome {
    known_case_keys(
        case,
        &[
            "action",
            "catalog",
            "catalogPath",
            "catalogId",
            "protocolVersion",
            "expect",
            "expectError",
        ],
        name,
    )?;
    let doc = document(case, repo, name)?;
    let result = Catalog::from_json(&doc, &options(case));
    if let Some(spec) = error_spec(case) {
        return expect_error(result.map(|_| ()), spec, name);
    }
    let catalog = result.map_err(|e| format!("{name}: loading failed: {e}"))?;
    match case.get("expect") {
        Some(expect) => check_from_json_expect(&catalog, expect, name),
        None => Ok(()),
    }
}

pub fn round_trip(case: &Value, repo: &Repo, name: &str) -> Outcome {
    known_case_keys(
        case,
        &["action", "catalog", "catalogPath", "protocolVersion"],
        name,
    )?;
    let doc = document(case, repo, name)?;
    let catalog = Catalog::from_json(&doc, &options(case))
        .map_err(|e| format!("{name}: loading failed: {e}"))?;
    let out = catalog.to_json();
    same(&out, &doc, &format!("{name} toJson() against the input"))?;
    let again = Catalog::from_json(&out, &options(case))
        .map_err(|e| format!("{name}: reloading failed: {e}"))?;
    same(&again.to_json(), &out, &format!("{name} second toJson()"))
}

pub fn common_type(case: &Value, name: &str) -> Outcome {
    known_case_keys(
        case,
        &["action", "protocolVersion", "definition", "steps"],
        name,
    )?;
    let definition = str_field(case, "definition", name)?;
    let steps = case
        .get("steps")
        .and_then(Value::as_array)
        .ok_or_else(|| format!("{name}: no steps"))?;
    for (i, step) in steps.iter().enumerate() {
        let at = format!("{name} step {i}");
        known_keys(step, &["value", "expectError"], "step key", &at)?;
        let value = step.get("value").ok_or_else(|| format!("{at}: no value"))?;
        let result = validate_common_type(definition, value);
        match error_spec(step) {
            Some(spec) => expect_error(result, spec, &at)?,
            None => {
                result.map_err(|e| format!("{at}: {value} should be a valid {definition}: {e}"))?;
            }
        }
    }
    Ok(())
}
