//! `provide_catalog` and `transform_catalog`, as the reference's
//! `test_catalog_conformance.py` runs them.

use meolli_a2ui::{A2uiError, Catalog, ErrorKind};
use meolli_agent::{Transformer, provide, provide_document, transform};
use meolli_conformance::{Outcome, Repo, known_case_keys, known_keys, read_json};
use serde_json::Value;

use crate::support::expect_error;

/// What a catalog without a `catalogId` is named after: its path, as the reference's catalog
/// harness does, or its file name without `.json`, as its format harness does.
#[derive(Debug, Clone, Copy)]
pub enum IdDefault {
    Path,
    FileName,
}

/// The catalog a case entry names: a path, or `{catalog, transformers}`, with the
/// transformers applied. A document without a `catalogId` is named as `default` says, and one
/// without a `protocolVersion` runs under v1.0, as the reference's harness prepares them.
pub fn configured(entry: &Value, repo: &Repo, default: IdDefault) -> Result<Catalog, String> {
    let path = entry
        .as_str()
        .or_else(|| entry.get("catalog").and_then(Value::as_str))
        .ok_or_else(|| format!("catalog entry {entry} names no catalog"))?;
    let document = read_json(&repo.fixture(path)?)?;
    let file_name = path.rsplit('/').next().unwrap_or(path);
    let fallback = match default {
        IdDefault::Path => path,
        IdDefault::FileName => file_name.strip_suffix(".json").unwrap_or(file_name),
    };
    let id = document.get("catalogId").is_none().then_some(fallback);
    let version = document.get("protocolVersion").is_none().then_some("1.0");
    let catalog = provide_document(&document, id, version, &format!("'{path}'"))
        .map_err(|e| format!("{path}: {e}"))?;
    let transformers = transformers(entry.get("transformers"))?;
    transform(&catalog, &transformers).map_err(|e| format!("{path}: {e}"))
}

/// The transformers of a case: `{component_pruning: [...]}` or `{function_pruning: [...]}`,
/// where `null` keeps nothing.
pub fn transformers(specs: Option<&Value>) -> Result<Vec<Transformer>, String> {
    specs
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|spec| {
            let names = |list: &Value| -> Vec<String> {
                list.as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|n| n.as_str().map(str::to_owned))
                    .collect()
            };
            if let Some(list) = spec.get("component_pruning") {
                Ok(Transformer::Components(names(list)))
            } else if let Some(list) = spec.get("function_pruning") {
                Ok(Transformer::Functions(names(list)))
            } else {
                Err(format!("unknown transformer {spec}"))
            }
        })
        .collect()
}

/// Checks a catalog against a case's `expect`; name lists are compared as sets.
fn expect_catalog(catalog: &Catalog, expected: &Value, name: &str) -> Outcome {
    known_keys(
        expected,
        &["catalog_id", "protocol_version", "components", "functions"],
        "expect key",
        name,
    )?;
    if let Some(id) = expected.get("catalog_id")
        && id != catalog.id()
    {
        return Err(format!("catalog id: expected {id}, got {}", catalog.id()));
    }
    if let Some(version) = expected.get("protocol_version")
        && Some(version.as_str().unwrap_or_default()) != catalog.protocol_version()
    {
        return Err(format!(
            "protocol version: expected {version}, got {:?}",
            catalog.protocol_version()
        ));
    }
    let names = |list: &Value| -> Vec<String> {
        let mut names: Vec<String> = list
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|n| n.as_str().map(str::to_owned))
            .collect();
        names.sort();
        names.dedup();
        names
    };
    if let Some(list) = expected.get("components") {
        let actual: Vec<String> = catalog.components().keys().cloned().collect();
        if actual != names(list) {
            return Err(format!("components: expected {list}, got {actual:?}"));
        }
    }
    if let Some(list) = expected.get("functions") {
        let actual: Vec<String> = catalog.functions().keys().cloned().collect();
        if actual != names(list) {
            return Err(format!("functions: expected {list}, got {actual:?}"));
        }
    }
    Ok(())
}

pub fn provide_catalog(case: &Value, repo: &Repo, name: &str) -> Outcome {
    known_case_keys(case, &["action", "args", "expect", "expect_error"], name)?;
    let args = &case["args"];
    known_keys(
        args,
        &["provider", "path", "catalog_id", "protocol_version"],
        "arg",
        name,
    )?;
    if args
        .get("provider")
        .and_then(Value::as_str)
        .unwrap_or("file_system")
        != "file_system"
    {
        return Err(format!("{name}: only the file_system provider is selected"));
    }
    let path = args["path"].as_str().ok_or("path must be a string")?;
    // Reading the file is the caller's part of a provider: the agent crate does no I/O.
    let provided = std::fs::read_to_string(repo.path(&format!("conformance/{path}")))
        .map_err(|e| {
            A2uiError::new(
                ErrorKind::Catalog,
                format!("Cannot read the catalog document '{path}': {e}"),
            )
        })
        .and_then(|text| {
            provide(
                &text,
                args.get("catalog_id").and_then(Value::as_str),
                args.get("protocol_version").and_then(Value::as_str),
                &format!("'{path}'"),
            )
        });
    match (case.get("expect_error"), provided) {
        (Some(spec), result) => expect_error(result.map(|_| ()), spec, name),
        (None, Ok(catalog)) => expect_catalog(&catalog, &case["expect"], name),
        (None, Err(e)) => Err(format!("refused: {e}")),
    }
}

pub fn transform_catalog(case: &Value, repo: &Repo, name: &str) -> Outcome {
    known_case_keys(case, &["action", "args", "expect"], name)?;
    known_keys(&case["args"], &["catalog", "transformers"], "arg", name)?;
    let catalog = configured(&case["args"], repo, IdDefault::Path)?;
    expect_catalog(&catalog, &case["expect"], name)
}
