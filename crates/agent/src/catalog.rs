//! Catalog providers and transformers (F-AGT-01 to F-AGT-03, F-AGT-13): a catalog document
//! loaded with its ID and protocol version settled, and copies pruned to an allowlist of
//! components or functions, as the reference agent SDK makes them
//! (`processor/catalog_providers.py`, `catalog_transformers/pruning.py`, and `copy_with` in
//! the reference core's `catalog/catalog.py`).

use std::collections::{BTreeSet, VecDeque};

use meolli_a2ui::{A2uiError, Catalog, CatalogOptions, ErrorKind};
use serde_json::{Map, Value, json};

/// The protocol versions the reference SDK defines, as `(major, minor, patch, name)`.
const VERSIONS: [(u64, u64, u64, &str); 4] = [
    (0, 8, 0, "0.8"),
    (0, 9, 0, "0.9"),
    (0, 9, 1, "0.9.1"),
    (1, 0, 0, "1.0"),
];

/// The `$defs` entries that list a catalog's components and functions.
const UNIONS: [&str; 2] = ["anyComponent", "anyFunction"];

fn catalog_error(message: String) -> A2uiError {
    A2uiError::new(ErrorKind::Catalog, message)
}

/// The protocol version `text` designates (`v0.9`, `0.9.1`, `1.0.0-beta` and so on), by its
/// major, minor and patch numbers; `None` for anything else.
fn protocol_version(text: &str) -> Option<&'static str> {
    let core = text
        .strip_prefix('v')
        .unwrap_or(text)
        .split(['-', '+'])
        .next()?;
    let mut parts = core.split('.');
    let mut number = || -> Option<u64> { parts.next().map_or(Some(0), |p| p.parse().ok()) };
    let (major, minor, patch) = (number()?, number()?, number()?);
    if parts.next().is_some() {
        return None;
    }
    VERSIONS
        .iter()
        .find(|(a, b, c, _)| (*a, *b, *c) == (major, minor, patch))
        .map(|(.., name)| *name)
}

/// Loads the catalog document `text`, settling its ID and protocol version.
///
/// An expected value fills a missing one and must equal a declared one, and one of the two
/// must name each. `source` names the document in error messages.
///
/// # Errors
///
/// A [`ErrorKind::Catalog`] error when `text` is not a JSON object, when an ID or version
/// conflicts, is missing everywhere or is not a version the protocol defines, or when the
/// core's loader refuses the document.
pub fn provide(
    text: &str,
    catalog_id: Option<&str>,
    version: Option<&str>,
    source: &str,
) -> Result<Catalog, A2uiError> {
    let document: Value = serde_json::from_str(text).map_err(|e| {
        catalog_error(format!(
            "The catalog document {source} is not valid JSON: {e}"
        ))
    })?;
    provide_document(&document, catalog_id, version, source)
}

/// As [`provide`], for a document already parsed.
///
/// # Errors
///
/// As [`provide`].
pub fn provide_document(
    document: &Value,
    catalog_id: Option<&str>,
    version: Option<&str>,
    source: &str,
) -> Result<Catalog, A2uiError> {
    let Some(fields) = document.as_object() else {
        return Err(catalog_error(format!(
            "The catalog document {source} is not a JSON object."
        )));
    };
    let settled_id = settle_id(fields, catalog_id, source)?;
    let settled_version = settle_version(fields, version, source)?;
    let mut document = fields.clone();
    document.insert("catalogId".into(), settled_id.clone().into());
    Catalog::from_json(
        &Value::Object(document),
        &CatalogOptions {
            catalog_id: Some(settled_id),
            protocol_version: Some(settled_version.to_owned()),
        },
    )
}

fn settle_id(
    document: &Map<String, Value>,
    expected: Option<&str>,
    source: &str,
) -> Result<String, A2uiError> {
    if expected.is_some_and(str::is_empty) {
        return Err(catalog_error(
            "Provider 'catalog_id' must be a non-empty string.".into(),
        ));
    }
    match document.get("catalogId") {
        None | Some(Value::Null) => expected.map(str::to_owned).ok_or_else(|| {
            catalog_error(format!(
                "{source} declares no 'catalogId' and the provider was given none, so nothing names the catalog."
            ))
        }),
        Some(Value::String(declared)) if !declared.is_empty() => match expected {
            Some(expected) if expected != declared => Err(catalog_error(format!(
                "{source} declares catalog id '{declared}', but the provider was given '{expected}'."
            ))),
            _ => Ok(declared.clone()),
        },
        Some(_) => Err(catalog_error(format!(
            "{source} declares a 'catalogId' that is not a non-empty string."
        ))),
    }
}

fn settle_version(
    document: &Map<String, Value>,
    expected: Option<&str>,
    source: &str,
) -> Result<&'static str, A2uiError> {
    let expected = expected
        .map(|v| {
            protocol_version(v).ok_or_else(|| {
                catalog_error(format!("Provider was given invalid protocol version '{v}'"))
            })
        })
        .transpose()?;
    match document.get("protocolVersion") {
        None | Some(Value::Null) => expected.ok_or_else(|| {
            catalog_error(format!(
                "{source} declares no 'protocolVersion' and the provider was given none."
            ))
        }),
        Some(Value::String(declared)) if !declared.is_empty() => {
            let found = protocol_version(declared).ok_or_else(|| {
                catalog_error(format!(
                    "{source} declares unsupported protocol version '{declared}'"
                ))
            })?;
            match expected {
                Some(expected) if expected != found => Err(catalog_error(format!(
                    "{source} declares protocol version '{declared}', but the provider was given '{expected}'."
                ))),
                _ => Ok(found),
            }
        }
        Some(_) => Err(catalog_error(format!(
            "{source} declares a 'protocolVersion' that is not a non-empty string."
        ))),
    }
}

/// A catalog transformer: keeps only the named components or functions. The list is read
/// literally: an empty list keeps none of that kind, unknown and repeated names are
/// ignored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Transformer {
    /// Keeps only these components; functions and other definitions stay.
    Components(Vec<String>),
    /// Keeps only these functions; components and other definitions stay.
    Functions(Vec<String>),
}

/// `catalog` with each transformer applied in order, loaded again with the core's loader.
///
/// # Errors
///
/// When the core's loader refuses a pruned document.
pub fn transform(catalog: &Catalog, transformers: &[Transformer]) -> Result<Catalog, A2uiError> {
    let mut document = catalog.to_json();
    for transformer in transformers {
        document = match transformer {
            Transformer::Components(names) => prune(&document, Some(&allowlist(names)), None),
            Transformer::Functions(names) => prune(&document, None, Some(&allowlist(names))),
        };
    }
    Catalog::from_json(
        &document,
        &CatalogOptions {
            catalog_id: Some(catalog.id().to_owned()),
            protocol_version: catalog.protocol_version().map(str::to_owned),
        },
    )
}

/// A catalog's document as the reference writes it for a prompt: the loaded document in its
/// own key order, with `anyComponent` and `anyFunction` last in `$defs`, and both generated
/// for a v1.0 catalog that declares neither.
pub(crate) fn document(catalog: &Catalog) -> Value {
    prune(&catalog.to_json(), None, None)
}

fn allowlist(names: &[String]) -> BTreeSet<&str> {
    names.iter().map(String::as_str).collect()
}

/// The names of a document's components or functions, in document order; `functions` may
/// be a map or a list of entries carrying a `name`.
fn entry_names(entries: Option<&Value>) -> Vec<String> {
    match entries {
        Some(Value::Object(map)) => map.keys().cloned().collect(),
        Some(Value::Array(list)) => list
            .iter()
            .filter_map(|e| e.get("name").and_then(Value::as_str).map(str::to_owned))
            .collect(),
        _ => Vec::new(),
    }
}

fn keep_entries(entries: &Value, kept: &BTreeSet<&str>) -> Value {
    match entries {
        Value::Object(map) => Value::Object(
            map.iter()
                .filter(|(name, _)| kept.contains(name.as_str()))
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect(),
        ),
        Value::Array(list) => Value::Array(
            list.iter()
                .filter(|e| {
                    e.get("name")
                        .and_then(Value::as_str)
                        .is_some_and(|n| kept.contains(n))
                })
                .cloned()
                .collect(),
        ),
        other => other.clone(),
    }
}

/// The union listing `names` (`_component_union` and `_function_union`): components carry
/// a discriminator, functions do not, and an empty list is `{"not": {}}`.
fn union(kind: &str, names: &[String]) -> Value {
    if names.is_empty() {
        return json!({"not": {}});
    }
    let section = if kind == "anyComponent" {
        "components"
    } else {
        "functions"
    };
    let refs: Vec<Value> = names
        .iter()
        .map(|n| json!({"$ref": format!("#/{section}/{n}")}))
        .collect();
    if kind == "anyComponent" {
        json!({"oneOf": refs, "discriminator": {"propertyName": "component"}})
    } else {
        json!({"oneOf": refs})
    }
}

/// The `$defs` names a reference targets: `#/$defs/X`, or `.../catalog.json#/$defs/X`, which
/// a catalog uses for its own definitions, and the catalog-def marker.
fn local_refs(node: &Value, out: &mut Vec<String>) {
    match node {
        Value::Object(map) => {
            if let Some(Value::String(r)) = map.get("$ref") {
                let pointer = match r.split_once('#') {
                    Some(("", pointer)) => Some(pointer),
                    Some((document, pointer)) if document.ends_with("catalog.json") => {
                        Some(pointer)
                    }
                    _ => None,
                };
                if let Some(name) = pointer.and_then(|p| p.strip_prefix("/$defs/")) {
                    out.push(name.split('/').next().unwrap_or(name).to_owned());
                }
            }
            if let Some(Value::String(marker)) = map.get("x-a2ui-catalog-def")
                && !marker.is_empty()
            {
                out.push(marker.clone());
            }
            map.values().for_each(|v| local_refs(v, out));
        }
        Value::Array(items) => items.iter().for_each(|v| local_refs(v, out)),
        _ => {}
    }
}

/// The names in `defs` that `roots` reference, directly or through other definitions.
fn reachable(roots: &[&Value], defs: &Map<String, Value>) -> BTreeSet<String> {
    let mut queue = VecDeque::new();
    for root in roots {
        let mut refs = Vec::new();
        local_refs(root, &mut refs);
        queue.extend(refs);
    }
    let mut found = BTreeSet::new();
    while let Some(name) = queue.pop_front() {
        if let Some(schema) = defs.get(&name)
            && found.insert(name)
        {
            let mut refs = Vec::new();
            local_refs(schema, &mut refs);
            queue.extend(refs);
        }
    }
    found
}

/// `document` keeping only the allowed components and functions (`None` keeps every entry
/// of that kind), following the reference's `copy_with`: a union is regenerated only when
/// its list changed, a helper definition goes only when the dropped entries were the last
/// to reach it, and the unions are written last in `$defs`.
fn prune(
    document: &Value,
    components: Option<&BTreeSet<&str>>,
    functions: Option<&BTreeSet<&str>>,
) -> Value {
    let Some(fields) = document.as_object() else {
        return document.clone();
    };
    let mut out = fields.clone();
    let mut changed = [false, false];
    for (slot, (key, allowed)) in [("components", components), ("functions", functions)]
        .into_iter()
        .enumerate()
    {
        if let (Some(allowed), Some(entries)) = (allowed, fields.get(key)) {
            let before = entry_names(Some(entries));
            let kept = keep_entries(entries, allowed);
            changed[slot] = entry_names(Some(&kept)) != before;
            out.insert(key.to_owned(), kept);
        }
    }
    let empty = Map::new();
    let all_defs = fields
        .get("$defs")
        .and_then(Value::as_object)
        .unwrap_or(&empty);
    let defs: Map<String, Value> = all_defs
        .iter()
        .filter(|(name, _)| !UNIONS.contains(&name.as_str()))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    let unions: Vec<(&str, Option<&Value>)> = UNIONS
        .iter()
        .map(|name| (*name, all_defs.get(*name)))
        .collect();
    let declared_unions = unions.iter().any(|(_, u)| u.is_some());

    let others = |doc: &Map<String, Value>| -> Vec<Value> {
        doc.iter()
            .filter(|(k, _)| k.as_str() != "$defs")
            .map(|(_, v)| v.clone())
            .collect()
    };
    let old_unions: Vec<Value> = unions.iter().filter_map(|(_, u)| u.cloned()).collect();
    let old_roots: Vec<Value> = others(fields).into_iter().chain(old_unions).collect();
    let old_reachable = reachable(&old_roots.iter().collect::<Vec<_>>(), &defs);
    let kept_unions: Vec<Value> = unions
        .iter()
        .enumerate()
        .filter(|(i, _)| !changed[*i])
        .filter_map(|(_, (_, u))| u.cloned())
        .collect();
    let orphans: Vec<Value> = defs
        .iter()
        .filter(|(name, _)| !old_reachable.contains(*name))
        .map(|(_, v)| v.clone())
        .collect();
    let new_roots: Vec<Value> = others(&out)
        .into_iter()
        .chain(kept_unions)
        .chain(orphans)
        .collect();
    let new_reachable = reachable(&new_roots.iter().collect::<Vec<_>>(), &defs);

    let mut new_defs: Map<String, Value> = defs
        .into_iter()
        .filter(|(name, _)| !old_reachable.contains(name) || new_reachable.contains(name))
        .collect();
    let v1 = fields
        .get("protocolVersion")
        .and_then(Value::as_str)
        .and_then(protocol_version)
        .is_none_or(|v| v == "1.0");
    for (i, (name, written)) in unions.into_iter().enumerate() {
        let names = entry_names(out.get(if i == 0 { "components" } else { "functions" }));
        match written {
            Some(schema) if !changed[i] => {
                new_defs.insert(name.to_owned(), schema.clone());
            }
            Some(_) => {
                new_defs.insert(name.to_owned(), union(name, &names));
            }
            None if !declared_unions && (v1 || !names.is_empty()) => {
                new_defs.insert(name.to_owned(), union(name, &names));
            }
            None => {}
        }
    }
    if fields.contains_key("$defs") || !new_defs.is_empty() {
        out.insert("$defs".into(), Value::Object(new_defs));
    }
    Value::Object(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn protocol_versions_follow_their_numbers() {
        assert_eq!(protocol_version("1.0"), Some("1.0"));
        assert_eq!(protocol_version("v0.9"), Some("0.9"));
        assert_eq!(protocol_version("1.0.0-beta"), Some("1.0"));
        assert_eq!(protocol_version("0.9.1"), Some("0.9.1"));
        assert_eq!(protocol_version("2.0"), None);
        assert_eq!(protocol_version("one"), None);
        assert_eq!(protocol_version("1.0.0.0"), None);
    }

    #[test]
    fn ids_and_versions_must_be_non_empty_and_agree() {
        let settle = |doc: Value, id: Option<&str>, version: Option<&str>| {
            provide_document(&doc, id, version, "doc").map(|c| c.id().to_owned())
        };
        let components = json!({});
        settle(
            json!({"catalogId": "", "protocolVersion": "1.0", "components": components}),
            None,
            None,
        )
        .unwrap_err();
        settle(
            json!({"catalogId": "c", "protocolVersion": "", "components": components}),
            None,
            None,
        )
        .unwrap_err();
        settle(
            json!({"catalogId": "c", "protocolVersion": "1.0", "components": components}),
            None,
            Some("v0.9"),
        )
        .unwrap_err();
        settle(
            json!({"catalogId": "c", "protocolVersion": "1.0", "components": components}),
            None,
            Some("v1.0"),
        )
        .unwrap();
    }

    #[test]
    fn pruning_reads_function_lists_catalog_refs_markers_and_arrays() {
        let document = json!({
            "protocolVersion": "1.0",
            "components": {
                "A": {"allOf": [{"$ref": "catalog.json#/$defs/ViaCatalog"}, {"$ref": "other.json#/$defs/Foreign"}, {"$ref": "#/$defs/Helper"}]},
                "B": {"x-a2ui-catalog-def": "Marked"}
            },
            "functions": [{"name": "f"}, {"name": "g", "args": {"$ref": "#/$defs/OnlyG"}}],
            "$defs": {
                "ViaCatalog": {}, "Foreign": {}, "Marked": {}, "OnlyG": {},
                "Orphan": {"$ref": "#/$defs/Helper"}, "Helper": {},
                "anyFunction": {"oneOf": [{"$ref": "#/$defs/FnShape"}]}, "FnShape": {}
            }
        });
        let pruned = prune(&document, Some(&["B"].into()), None);
        let defs: Vec<&String> = pruned["$defs"].as_object().unwrap().keys().collect();
        assert_eq!(
            defs,
            [
                "Foreign",
                "Marked",
                "OnlyG",
                "Orphan",
                "Helper",
                "FnShape",
                "anyFunction"
            ]
        );
        let functions = prune(&document, None, Some(&["f"].into()));
        assert_eq!(functions["functions"], json!([{"name": "f"}]));
        assert_eq!(
            functions["$defs"]["anyFunction"],
            json!({"oneOf": [{"$ref": "#/functions/f"}]})
        );
        assert!(functions["$defs"].get("OnlyG").is_none());
    }

    #[test]
    fn unions_are_written_for_documents_that_declare_none() {
        let v1 = prune(
            &json!({"protocolVersion": "1.0", "components": {"A": {}}}),
            None,
            None,
        );
        assert_eq!(
            v1["$defs"]["anyComponent"]["oneOf"],
            json!([{"$ref": "#/components/A"}])
        );
        assert_eq!(v1["$defs"]["anyFunction"], json!({"not": {}}));
        let old = prune(
            &json!({"protocolVersion": "0.9", "components": {"A": {}}}),
            None,
            None,
        );
        assert!(
            old["$defs"].get("anyComponent").is_some() && old["$defs"].get("anyFunction").is_none()
        );
        let empty = prune(
            &json!({"protocolVersion": "0.9", "components": {}}),
            None,
            None,
        );
        assert!(empty.get("$defs").is_none());
    }

    #[test]
    fn pruning_keeps_orphans_and_drops_definitions_only_dropped_entries_used() {
        let document = json!({
            "components": {
                "A": {"properties": {"x": {"$ref": "#/$defs/OnlyA"}}},
                "B": {"properties": {"y": {"$ref": "#/$defs/Shared"}}},
                "C": {"properties": {"z": {"$ref": "#/$defs/Shared"}}}
            },
            "$defs": {
                "anyComponent": {"oneOf": [{"$ref": "#/components/A"}, {"$ref": "#/components/B"}, {"$ref": "#/components/C"}]},
                "OnlyA": {"type": "string"},
                "Shared": {"type": "number"},
                "Orphan": {"type": "boolean"}
            }
        });
        let pruned = prune(&document, Some(&["B", "C"].into()), None);
        let defs: Vec<&String> = pruned["$defs"].as_object().unwrap().keys().collect();
        assert_eq!(defs, ["Shared", "Orphan", "anyComponent"]);
        assert_eq!(
            pruned["$defs"]["anyComponent"],
            json!({"oneOf": [{"$ref": "#/components/B"}, {"$ref": "#/components/C"}], "discriminator": {"propertyName": "component"}})
        );
        let same = prune(&document, Some(&["A", "B", "C", "Z"].into()), None);
        assert_eq!(
            same["$defs"]["anyComponent"],
            document["$defs"]["anyComponent"]
        );
        assert_eq!(
            prune(&document, Some(&BTreeSet::new()), None)["$defs"]["anyComponent"],
            json!({"not": {}})
        );
    }
}
