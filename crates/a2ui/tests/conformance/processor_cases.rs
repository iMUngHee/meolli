//! `validate`, `process_messages`, `select_catalog` and `get_renderer_data_model`.
//!
//! Catalogs are prepared the way the reference Python harness prepares them
//! (`python/a2ui_core/tests/test_conformance.py`, `get_catalogs_for_test_case`): the
//! published v1.0 basic catalog is always available, a published basic catalog named by
//! `catalogPaths` stands for the v1.0 one, inline catalogs take the case's protocol version,
//! and a catalog ID a `createSurface` names that nothing defines gets a stand-in with the
//! basic components, unless the case expects a catalog error.

use std::collections::{BTreeMap, BTreeSet};

use meolli_a2ui::{
    Catalog, CatalogOptions, MessageProcessor, Rejection, ValidationConfig, check_catalog_version,
    resolve_value, select_catalog,
};
use serde_json::{Map, Value, json};

use crate::support::{
    Outcome, Repo, check_error, error_spec, known_case_keys, known_keys, same, str_field,
};

const BASIC_PATH: &str = "catalogs/basic/v1/catalog.json";

fn load(doc: &Value, id: &str, version: &str) -> Result<Catalog, String> {
    let options = CatalogOptions {
        catalog_id: Some(id.to_owned()),
        protocol_version: Some(version.to_owned()),
    };
    Catalog::from_json(doc, &options).map_err(|e| format!("catalog {id}: {e}"))
}

/// The basic catalog's document with another ID and protocol version and, unless
/// `keep_functions`, no functions.
fn basic_as(basic: &Value, id: &str, version: &str, keep_functions: bool) -> Value {
    let mut doc = basic.clone();
    doc["catalogId"] = json!(id);
    doc["protocolVersion"] = json!(version);
    if !keep_functions && let Value::Object(map) = &mut doc {
        map.remove("functions");
        if let Some(Value::Object(defs)) = map.get_mut("$defs") {
            defs.remove("anyFunction");
        }
    }
    doc
}

fn case_version(case: &Value) -> String {
    case.get("protocolVersion")
        .or_else(|| case.pointer("/catalog/protocolVersion"))
        .and_then(Value::as_str)
        .unwrap_or("v0.9")
        .to_owned()
}

/// An inline catalog as the reference harness builds it: the given entries under `id`,
/// and, when `forbid_unlisted_functions` and the document declares no functions or `$defs`,
/// a function union that admits no call.
fn inline_catalog(
    spec: &Value,
    id: &str,
    version: &str,
    basic: &Value,
    forbid_unlisted_functions: bool,
) -> Result<Catalog, String> {
    let entries = ["components", "functions", "theme"]
        .iter()
        .any(|k| spec.get(*k).is_some_and(|v| v != &json!({})));
    if !entries {
        return load(&basic_as(basic, id, version, false), id, version);
    }
    let mut doc = Map::new();
    for key in [
        "$schema",
        "protocolVersion",
        "components",
        "functions",
        "$defs",
    ] {
        if let Some(value) = spec.get(key) {
            doc.insert(key.to_owned(), value.clone());
        }
    }
    doc.insert("catalogId".to_owned(), json!(id));
    if forbid_unlisted_functions && spec.get("functions").is_none() && spec.get("$defs").is_none() {
        doc.insert("$defs".to_owned(), json!({"anyFunction": {"not": {}}}));
    }
    load(&Value::Object(doc), id, version)
}

/// The catalog IDs `createSurface` messages name, with the protocol version of the message
/// that names each.
fn message_catalog_ids(
    value: &Value,
    version: Option<&str>,
    out: &mut BTreeMap<String, Option<String>>,
) {
    match value {
        Value::Array(items) => items
            .iter()
            .for_each(|i| message_catalog_ids(i, version, out)),
        Value::Object(map) => {
            let version = map.get("version").and_then(Value::as_str).or(version);
            if let Some(Value::String(id)) =
                map.get("createSurface").and_then(|c| c.get("catalogId"))
            {
                out.entry(id.clone())
                    .or_insert_with(|| version.map(str::to_owned));
            }
            if let Some(inner) = map.get("messages") {
                message_catalog_ids(inner, version, out);
            }
        }
        _ => {}
    }
}

fn step_messages(step: &Value) -> Option<Value> {
    step.get("messages")
        .or_else(|| step.get("payload"))
        .cloned()
        .or_else(|| step.get("message").map(|m| json!([m])))
}

/// Adds `catalog` unless a catalog with its ID is already there.
fn push(catalogs: &mut Vec<Catalog>, catalog: Catalog) {
    if !catalogs.iter().any(|c| c.id() == catalog.id()) {
        catalogs.push(catalog);
    }
}

/// The catalogs a case declares through `catalog`, `catalogs` and `catalogPaths`.
fn declared_catalogs(
    case: &Value,
    repo: &Repo,
    name: &str,
    version: &str,
    basic: &Value,
) -> Result<Vec<Catalog>, String> {
    let mut catalogs = Vec::new();
    let basic_id = basic["catalogId"].as_str().unwrap_or_default();
    if let Some(spec) = case.get("catalog").filter(|c| c.is_object()) {
        let named = case
            .get("catalogId")
            .and_then(Value::as_str)
            .or_else(|| spec.get("catalogId").and_then(Value::as_str));
        if let Some(schema) = spec.get("catalogSchema") {
            let id = named
                .or_else(|| schema.get("catalogId").and_then(Value::as_str))
                .map_or_else(|| format!("catalog-{name}"), str::to_owned);
            push(&mut catalogs, load(schema, &id, version)?);
        } else if spec.get("components").is_some() || spec.get("catalogId").is_some() {
            let id = named.map_or_else(|| format!("catalog-{name}"), str::to_owned);
            push(
                &mut catalogs,
                inline_catalog(spec, &id, version, basic, true)?,
            );
        }
    }
    for item in case
        .get("catalogs")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        if let Some(schema) = item.get("catalogSchema") {
            let id = schema
                .get("catalogId")
                .or_else(|| item.get("catalogId"))
                .and_then(Value::as_str)
                .unwrap_or_default();
            let item_version = item
                .get("protocolVersion")
                .or_else(|| schema.get("protocolVersion"))
                .and_then(Value::as_str)
                .unwrap_or("v0.9");
            push(&mut catalogs, load(schema, id, item_version)?);
        } else if let Some(id) = item.get("catalogId").and_then(Value::as_str) {
            let item_version = item
                .get("protocolVersion")
                .and_then(Value::as_str)
                .unwrap_or(version);
            push(
                &mut catalogs,
                inline_catalog(item, id, item_version, basic, false)?,
            );
        }
    }
    for path in case
        .get("catalogPaths")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let path = path
            .as_str()
            .ok_or_else(|| format!("{name}: catalogPaths holds a non-string"))?;
        if path.contains("basic/catalog.json") || path.contains("basic/v") {
            push(&mut catalogs, load(basic, basic_id, "1.0")?);
            continue;
        }
        let doc = repo.json(path)?;
        let id = doc
            .get("catalogId")
            .and_then(Value::as_str)
            .unwrap_or("test-catalog")
            .to_owned();
        push(&mut catalogs, load(&doc, &id, version)?);
        if id != "test-catalog" {
            push(&mut catalogs, load(&doc, "test-catalog", version)?);
        }
    }
    Ok(catalogs)
}

/// The catalog IDs a case's steps add with `addCatalogPaths`.
fn added_catalog_ids(case: &Value, repo: &Repo) -> Result<BTreeSet<String>, String> {
    let mut added = BTreeSet::new();
    for step in case
        .get("steps")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        for path in step
            .get("addCatalogPaths")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let doc = repo.json(path.as_str().unwrap_or_default())?;
            added.insert(
                doc.get("catalogId")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
            );
        }
    }
    Ok(added)
}

/// The catalogs a case runs with.
fn case_catalogs(case: &Value, repo: &Repo, name: &str) -> Result<Vec<Catalog>, String> {
    let version = case_version(case);
    let basic = repo.json(BASIC_PATH)?;
    let basic_id = basic["catalogId"].as_str().unwrap_or_default().to_owned();
    let mut catalogs = declared_catalogs(case, repo, name, &version, &basic)?;
    push(&mut catalogs, load(&basic, &basic_id, "1.0")?);
    if version.trim_start_matches('v') == "1.0" {
        push(
            &mut catalogs,
            load(&basic_as(&basic, "basic", "1.0", true), "basic", "1.0")?,
        );
    }
    let catalog_error_case = case
        .pointer("/expectError/category")
        .and_then(Value::as_str)
        == Some("CatalogError");
    if !catalog_error_case {
        let added = added_catalog_ids(case, repo)?;
        let mut named = BTreeMap::new();
        for holder in std::iter::once(case).chain(
            case.get("steps")
                .and_then(Value::as_array)
                .into_iter()
                .flatten(),
        ) {
            if let Some(messages) = step_messages(holder) {
                message_catalog_ids(&messages, None, &mut named);
            }
        }
        for (id, message_version) in named {
            if !added.contains(&id) && !catalogs.iter().any(|c| c.id() == id) {
                let stand_in_version = message_version.unwrap_or_else(|| version.clone());
                push(
                    &mut catalogs,
                    load(
                        &basic_as(&basic, &id, &stand_in_version, false),
                        &id,
                        &stand_in_version,
                    )?,
                );
            }
        }
    }
    Ok(catalogs)
}

fn config_from_flags(flags: &Value, case: &str) -> Result<ValidationConfig, String> {
    known_keys(
        flags,
        &[
            "allowOrphanComponents",
            "allowDanglingReferences",
            "allowMissingRoot",
            "allowUnknownElements",
        ],
        "validationConfig key",
        case,
    )?;
    let flag = |key: &str| flags.get(key).and_then(Value::as_bool).unwrap_or(false);
    Ok(ValidationConfig {
        allow_orphan_components: flag("allowOrphanComponents"),
        allow_dangling_references: flag("allowDanglingReferences"),
        allow_missing_root: flag("allowMissingRoot"),
        allow_unknown_elements: flag("allowUnknownElements"),
        max_depth: None,
    })
}

const SURFACE_EXPECT_KEYS: [&str; 5] = [
    "components",
    "dataModel",
    "exists",
    "metadata",
    "sendDataModel",
];

/// Compares the processor's surfaces with `expect.surfaces`, as the harness guide says: a
/// component list is exhaustive, a component map names a subset, and properties are compared
/// after their bindings are resolved against the surface's data model.
fn check_surfaces(processor: &MessageProcessor, expect: &Value, case: &str) -> Outcome {
    known_keys(expect, &["surfaces"], "expect key", case)?;
    let Some(surfaces) = expect.get("surfaces").and_then(Value::as_object) else {
        return Ok(());
    };
    for (id, wanted) in surfaces {
        known_keys(
            wanted,
            &SURFACE_EXPECT_KEYS,
            &format!("expect.surfaces.{id} key"),
            case,
        )?;
        let surface = processor.surfaces().get(id);
        if wanted.get("exists") == Some(&Value::Bool(false)) {
            if surface.is_some() {
                return Err(format!("{case}: surface {id} should not exist"));
            }
            continue;
        }
        let surface = surface.ok_or_else(|| format!("{case}: surface {id} does not exist"))?;
        if let Some(metadata) = wanted.get("metadata") {
            same(
                surface.metadata().unwrap_or(&Value::Null),
                metadata,
                &format!("{case} {id} metadata"),
            )?;
        }
        if let Some(flag) = wanted.get("sendDataModel") {
            same(
                &json!(surface.send_data_model()),
                flag,
                &format!("{case} {id} sendDataModel"),
            )?;
        }
        if let Some(data) = wanted.get("dataModel") {
            same(
                surface.data_model().root(),
                data,
                &format!("{case} {id} dataModel"),
            )?;
        }
        let Some(components) = wanted.get("components") else {
            continue;
        };
        let entries: Vec<(String, &Value)> = match components {
            Value::Array(list) => list
                .iter()
                .map(|c| {
                    (
                        c.get("id")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_owned(),
                        c,
                    )
                })
                .collect(),
            Value::Object(map) => map.iter().map(|(k, v)| (k.clone(), v)).collect(),
            other => return Err(format!("{case}: malformed components expectation {other}")),
        };
        for (component_id, expected) in &entries {
            let stored = surface.components().get(component_id).ok_or_else(|| {
                format!("{case}: component {component_id} missing from surface {id}")
            })?;
            let Some(fields) = expected.as_object() else {
                continue;
            };
            for (key, value) in fields {
                let at = format!("{case} {id}/{component_id}.{key}");
                match key.as_str() {
                    "id" => {}
                    "component" => same(&json!(stored.type_name()), value, &at)?,
                    "@metadata" => same(stored.metadata().unwrap_or(&Value::Null), value, &at)?,
                    property => {
                        let raw = stored
                            .properties()
                            .get(property)
                            .cloned()
                            .unwrap_or(Value::Null);
                        same(&resolve_value(&raw, surface.data_model(), "/"), value, &at)?;
                    }
                }
            }
        }
        if components.is_array() && surface.components().len() != entries.len() {
            return Err(format!(
                "{case}: surface {id} has {} components, expected {}",
                surface.components().len(),
                entries.len()
            ));
        }
    }
    Ok(())
}

/// Runs one step: an error expectation needs a refusal matching it, otherwise the step must
/// succeed and the surfaces match `expect`.
fn run_step(
    result: Result<(), Rejection>,
    processor: &MessageProcessor,
    expect_error: Option<&Value>,
    expect: Option<&Value>,
    at: &str,
) -> Outcome {
    match (result, expect_error) {
        (Err(rejection), Some(spec)) => {
            check_error(&rejection.error, &rejection.outbound, spec, at)
        }
        (Ok(()), Some(spec)) => Err(format!("{at}: expected an error {spec}, got success")),
        (Err(rejection), None) => Err(format!("{at}: refused: {}", rejection.error)),
        (Ok(()), None) => expect.map_or(Ok(()), |e| check_surfaces(processor, e, at)),
    }
}

pub fn validate(case: &Value, repo: &Repo, name: &str) -> Outcome {
    known_case_keys(
        case,
        &[
            "action",
            "catalog",
            "catalogPaths",
            "catalogs",
            "expect",
            "expectError",
            "expect_error",
            "messages",
            "payload",
            "protocolVersion",
            "steps",
            "strictMode",
        ],
        name,
    )?;
    let config = if case.get("strictMode") == Some(&Value::Bool(false)) {
        ValidationConfig::RELAXED
    } else {
        ValidationConfig::STRICT
    };
    let mut processor = MessageProcessor::new(case_catalogs(case, repo, name)?, Some(config))
        .map_err(|e| format!("{name}: {e}"))?;
    let steps: Vec<&Value> = match case.get("steps").and_then(Value::as_array) {
        Some(steps) => steps.iter().collect(),
        None => vec![case],
    };
    for (i, step) in steps.iter().enumerate() {
        let at = format!("{name} step {i}");
        if case.get("steps").is_some() {
            known_keys(
                step,
                &[
                    "expect",
                    "expectError",
                    "expect_error",
                    "message",
                    "messages",
                    "payload",
                ],
                "step key",
                &at,
            )?;
        }
        let last = i + 1 == steps.len();
        let messages = step_messages(step).ok_or_else(|| format!("{at}: no messages"))?;
        let expect_error = error_spec(step).or_else(|| if last { error_spec(case) } else { None });
        let expect = step
            .get("expect")
            .or_else(|| if last { case.get("expect") } else { None });
        let result = processor.process(&messages).map(|_| ());
        run_step(result, &processor, expect_error, expect, &at)?;
    }
    Ok(())
}

/// Runs one `process_messages` step: catalogs it adds first (a refused addition is the
/// step's error and stops it), then its messages with its own `validationConfig` if any.
fn process_step(
    processor: &mut MessageProcessor,
    step: &Value,
    case: &Value,
    repo: &Repo,
    config: Option<ValidationConfig>,
    at: &str,
) -> Result<Result<(), Rejection>, String> {
    for path in step
        .get("addCatalogPaths")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let doc = repo.json(path.as_str().unwrap_or_default())?;
        let options = CatalogOptions {
            catalog_id: None,
            protocol_version: Some(case_version(case)),
        };
        let catalog = Catalog::from_json(&doc, &options).map_err(|e| format!("{at}: {e}"))?;
        if let Err(error) = processor.add_catalog(catalog) {
            let outbound = vec![meolli_a2ui::error_message(&error)];
            return Ok(Err(Rejection {
                error,
                outbound,
                changed: BTreeSet::new(),
            }));
        }
    }
    let Some(messages) = step_messages(step) else {
        return Ok(Ok(()));
    };
    let step_config = match step.get("validationConfig") {
        Some(flags) => Some(config_from_flags(flags, at)?),
        None => config,
    };
    Ok(processor.process_with(&messages, step_config).map(|_| ()))
}

pub fn process_messages(case: &Value, repo: &Repo, name: &str) -> Outcome {
    known_case_keys(
        case,
        &[
            "action",
            "catalog",
            "catalogPaths",
            "catalogs",
            "expect",
            "expectError",
            "messages",
            "payload",
            "protocolVersion",
            "steps",
            "strictMode",
            "validationConfig",
        ],
        name,
    )?;
    let config = match case.get("validationConfig") {
        Some(flags) => Some(config_from_flags(flags, name)?),
        None if case.get("strictMode").and_then(Value::as_bool) == Some(true) => {
            Some(ValidationConfig::STRICT)
        }
        None => None,
    };
    let mut processor = MessageProcessor::new(case_catalogs(case, repo, name)?, config)
        .map_err(|e| format!("{name}: {e}"))?;
    let Some(steps) = case.get("steps").and_then(Value::as_array) else {
        let messages = case
            .get("messages")
            .cloned()
            .or_else(|| case.get("payload").map(|p| json!([p])))
            .ok_or_else(|| format!("{name}: no messages, payload or steps"))?;
        let result = processor.process(&messages).map(|_| ());
        return run_step(
            result,
            &processor,
            error_spec(case),
            Some(case.get("expect").unwrap_or(&json!({}))),
            name,
        );
    };
    for (i, step) in steps.iter().enumerate() {
        let at = format!("{name} step {i}");
        known_keys(
            step,
            &[
                "addCatalogPaths",
                "expect",
                "expectError",
                "message",
                "messages",
                "payload",
                "validationConfig",
            ],
            "step key",
            &at,
        )?;
        let last = i + 1 == steps.len();
        let expect_error = error_spec(step).or_else(|| if last { error_spec(case) } else { None });
        let expect = step
            .get("expect")
            .or_else(|| if last { case.get("expect") } else { None });
        let result = process_step(&mut processor, step, case, repo, config, &at)?;
        run_step(result, &processor, expect_error, expect, &at)?;
    }
    Ok(())
}

pub fn select(case: &Value, _repo: &Repo, name: &str) -> Outcome {
    known_case_keys(
        case,
        &["action", "args", "catalog", "expectError", "expectSelected"],
        name,
    )?;
    let args = case.get("args").ok_or_else(|| format!("{name}: no args"))?;
    known_keys(
        args,
        &["surface", "components", "functionCall", "catalogs"],
        "args key",
        name,
    )?;
    let surface = args
        .get("surface")
        .ok_or_else(|| format!("{name}: no surface"))?;
    known_keys(
        surface,
        &["id", "defaultCatalogId", "supportedCatalogIds"],
        "args.surface key",
        name,
    )?;
    let surface_id = str_field(surface, "id", name)?;
    let default = surface.get("defaultCatalogId").and_then(Value::as_str);
    let supported: Vec<String> = surface
        .get("supportedCatalogIds")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect();
    let is_held = |id: &str| supported.iter().any(|s| s == id);
    let result = (|| {
        if let Some(Value::Object(catalogs)) = args.get("catalogs") {
            for id in &supported {
                let version = catalogs
                    .get(id)
                    .and_then(|c| c.get("protocolVersion"))
                    .and_then(Value::as_str);
                check_catalog_version(id, version)?;
            }
        }
        let mut selected = None;
        for component in args
            .get("components")
            .and_then(Value::as_object)
            .into_iter()
            .flat_map(|m| m.values())
        {
            let named = component
                .get("@catalogId")
                .or_else(|| component.get("catalogId"))
                .and_then(Value::as_str);
            selected = Some(select_catalog(named, default, is_held, surface_id)?.to_owned());
        }
        if let Some(call) = args.get("functionCall") {
            let named = call.get("catalogId").and_then(Value::as_str);
            selected = Some(select_catalog(named, default, is_held, surface_id)?.to_owned());
        }
        Ok(selected)
    })();
    match (result, case.get("expectError")) {
        (Err(error), Some(spec)) => check_error(&error, &[], spec, name),
        (Ok(_), Some(spec)) => Err(format!("{name}: expected an error {spec}, got success")),
        (Err(error), None) => Err(format!("{name}: {error}")),
        (Ok(selected), None) => same(
            &json!(selected),
            case.get("expectSelected").unwrap_or(&Value::Null),
            name,
        ),
    }
}

pub fn renderer_data_model(case: &Value, repo: &Repo, name: &str) -> Outcome {
    known_case_keys(
        case,
        &[
            "action",
            "args",
            "catalogPaths",
            "expect",
            "messages",
            "protocolVersion",
        ],
        name,
    )?;
    if let Some(args) = case.get("args") {
        known_keys(args, &["version"], "args key", name)?;
    }
    let mut processor = MessageProcessor::new(case_catalogs(case, repo, name)?, None)
        .map_err(|e| format!("{name}: {e}"))?;
    if let Some(messages) = case.get("messages") {
        processor
            .process(messages)
            .map_err(|r| format!("{name}: refused: {}", r.error))?;
    }
    same(
        &processor.renderer_data_model(),
        case.get("expect").unwrap_or(&Value::Null),
        name,
    )
}
