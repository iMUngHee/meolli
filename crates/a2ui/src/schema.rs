//! The A2UI v1.0 JSON Schemas embedded in the crate, and validation against them.
//!
//! Schemas resolve entirely in memory: the embedded common types are the only external
//! documents a catalog may reference, and nothing is read from disk or the network.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::LazyLock;

use jsonschema::{Draft, Registry, Validator};
use serde_json::{Map, Value, json};

use crate::{A2uiError, ErrorKind};

/// The `$id` of the embedded common types schema.
pub(crate) const COMMON_TYPES_ID: &str = "https://a2ui.org/specification/v1_0/common_types.json";

/// The document common types resolve `catalog.json#/$defs/anyFunction` against.
const CATALOG_PLACEHOLDER_ID: &str = "https://a2ui.org/specification/v1_0/catalog.json";

/// The prefix of the common-type definitions a bundled catalog carries in its `$defs`.
const BUNDLED_PREFIX: &str = "common_types.";

static COMMON_TYPES: LazyLock<Value> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../schemas/common_types.json"))
        .expect("the embedded common_types.json is valid JSON")
});

/// What a function call looks like to a component schema.
///
/// The blueprint has a component's schema check a v1.0 call only as an envelope, so a call
/// into another catalog is not rejected by the component's own catalog; the calls a catalog
/// runs itself are checked separately against their function definitions. `@index` is left
/// to the `IndexSystemFunction` branch of `FunctionCall`, so the two branches stay exclusive.
fn function_envelope() -> Value {
    json!({
        "type": "object",
        "properties": {
            "@call": {"type": "string", "not": {"const": "@index"}},
            "args": {"type": "object"}
        },
        "required": ["@call"]
    })
}

static COMMON_REGISTRY: LazyLock<Registry<'static>> = LazyLock::new(|| {
    Registry::new()
        .add(COMMON_TYPES_ID, COMMON_TYPES.clone())
        .and_then(|r| {
            r.add(
                CATALOG_PLACEHOLDER_ID,
                json!({"$defs": {"anyFunction": function_envelope()}}),
            )
        })
        .and_then(jsonschema::RegistryBuilder::prepare)
        .expect("the embedded schemas form a valid registry")
});

fn schema_error(kind: ErrorKind, context: &str, error: &impl std::fmt::Display) -> A2uiError {
    A2uiError::new(kind, format!("{context}: {error}"))
}

/// Validates `value` against the common type `definition` (a key of the common types
/// `$defs`, such as `DynamicString` or `ChildList`).
///
/// # Errors
///
/// A [`ErrorKind::Validation`] error naming the first violation, or a
/// [`ErrorKind::Catalog`] error when `definition` is not a common type.
pub fn validate_common_type(definition: &str, value: &Value) -> Result<(), A2uiError> {
    if COMMON_TYPES["$defs"].get(definition).is_none() {
        return Err(A2uiError::new(
            ErrorKind::Catalog,
            format!("Unknown common type '{definition}'"),
        ));
    }
    let wrapper = json!({"$ref": format!("{COMMON_TYPES_ID}#/$defs/{definition}")});
    let validator = jsonschema::options()
        .with_draft(Draft::Draft202012)
        .with_registry(&COMMON_REGISTRY)
        .build(&wrapper)
        .map_err(|e| schema_error(ErrorKind::Catalog, definition, &e))?;
    validator
        .validate(value)
        .map_err(|e| schema_error(ErrorKind::Validation, &format!("Invalid {definition}"), &e))
}

/// Maps a `$ref` found in a catalog to the bundled document, or `None` when it points
/// outside the documents a catalog may reference.
fn bundled_ref(reference: &str, needed: &mut BTreeSet<String>) -> Option<String> {
    if reference.starts_with('#') {
        return Some(reference.to_owned());
    }
    let fragment = reference.strip_prefix("common_types.json#").or_else(|| {
        reference
            .strip_prefix(COMMON_TYPES_ID)
            .and_then(|r| r.strip_prefix('#'))
    })?;
    let rest = fragment.strip_prefix("/$defs/")?;
    let (name, tail) = rest.split_once('/').map_or((rest, ""), |(n, t)| (n, t));
    COMMON_TYPES["$defs"].get(name)?;
    needed.insert(name.to_owned());
    let tail = if tail.is_empty() {
        String::new()
    } else {
        format!("/{tail}")
    };
    Some(format!("#/$defs/{BUNDLED_PREFIX}{name}{tail}"))
}

/// Rewrites every `$ref` string under `node` with `map`, stopping at the first one `map`
/// refuses and returning it.
fn rewrite_refs(
    node: &mut Value,
    map: &mut impl FnMut(&str) -> Option<String>,
) -> Result<(), String> {
    match node {
        Value::Object(obj) => {
            for (key, child) in obj.iter_mut() {
                if key == "$ref" {
                    if let Value::String(reference) = child {
                        *reference = map(reference).ok_or_else(|| reference.clone())?;
                    }
                } else {
                    rewrite_refs(child, map)?;
                }
            }
            Ok(())
        }
        Value::Array(items) => items
            .iter_mut()
            .try_for_each(|item| rewrite_refs(item, map)),
        _ => Ok(()),
    }
}

/// Every `$ref` string under `node`.
pub(crate) fn refs(node: &Value, out: &mut Vec<String>) {
    match node {
        Value::Object(obj) => {
            for (key, child) in obj {
                match child {
                    Value::String(reference) if key == "$ref" => out.push(reference.clone()),
                    _ => refs(child, out),
                }
            }
        }
        Value::Array(items) => items.iter().for_each(|item| refs(item, out)),
        _ => {}
    }
}

/// Resolves a catalog document into one self-contained schema document.
///
/// Every reference to the common types, written relative (`common_types.json#/$defs/X`)
/// or absolute, becomes a local reference to a copy under `$defs`, together with the common
/// types those copies use; the common types' reference to the catalog's function union
/// becomes the call envelope. `$id` and `$schema` are dropped so local references resolve
/// within the document.
///
/// # Errors
///
/// A [`ErrorKind::Catalog`] error naming the first reference outside the catalog and the
/// common types.
pub(crate) fn bundle(document: &Value) -> Result<Value, A2uiError> {
    let mut out = document.clone();
    if let Value::Object(obj) = &mut out {
        obj.remove("$id");
        obj.remove("$schema");
    }
    let mut needed = BTreeSet::new();
    rewrite_refs(&mut out, &mut |r| bundled_ref(r, &mut needed)).map_err(|bad| {
        A2uiError::new(
            ErrorKind::Catalog,
            format!("Unsupported external $ref '{bad}': a catalog may reference only itself and common_types.json"),
        )
    })?;
    let mut copied: BTreeMap<String, Value> = BTreeMap::new();
    let mut queue: Vec<String> = needed.into_iter().collect();
    let mut uses_envelope = false;
    while let Some(name) = queue.pop() {
        if copied.contains_key(&name) {
            continue;
        }
        let mut definition = COMMON_TYPES["$defs"][&name].clone();
        rewrite_refs(&mut definition, &mut |r| {
            if r == "catalog.json#/$defs/anyFunction" {
                uses_envelope = true;
                return Some(format!("#/$defs/{BUNDLED_PREFIX}anyFunction"));
            }
            let local = r.strip_prefix("#/$defs/")?;
            let target = local.split('/').next().unwrap_or(local);
            queue.push(target.to_owned());
            Some(format!("#/$defs/{BUNDLED_PREFIX}{local}"))
        })
        .map_err(|bad| {
            A2uiError::new(
                ErrorKind::Catalog,
                format!("Unexpected $ref '{bad}' in the common types"),
            )
        })?;
        copied.insert(name, definition);
    }
    if uses_envelope {
        copied.insert("anyFunction".to_owned(), function_envelope());
    }
    if copied.is_empty() {
        return Ok(out);
    }
    let Value::Object(root) = &mut out else {
        return Ok(out);
    };
    let defs = root
        .entry("$defs")
        .or_insert_with(|| Value::Object(Map::new()));
    let Value::Object(defs) = defs else {
        return Err(A2uiError::new(
            ErrorKind::Catalog,
            "The catalog's $defs is not an object",
        ));
    };
    for (name, definition) in copied {
        defs.insert(format!("{BUNDLED_PREFIX}{name}"), definition);
    }
    Ok(out)
}

/// Whether a resolved schema is self-contained: it has at least one `$ref`, and every
/// `$ref` is a local reference that resolves within it.
pub(crate) fn is_self_contained(resolved: &Value) -> bool {
    let mut all = Vec::new();
    refs(resolved, &mut all);
    !all.is_empty()
        && all.iter().all(|r| {
            r.strip_prefix('#')
                .is_some_and(|pointer| pointer.is_empty() || resolved.pointer(pointer).is_some())
        })
}

/// Escapes a key for use as one JSON Pointer reference token.
pub(crate) fn pointer_token(key: &str) -> String {
    key.replace('~', "~0").replace('/', "~1")
}

/// A validator for the subschema of `resolved` at the JSON Pointer `pointer`.
///
/// # Errors
///
/// A [`ErrorKind::Catalog`] error when the subschema does not compile.
pub(crate) fn compile(resolved: &Value, pointer: &str) -> Result<Validator, A2uiError> {
    let mut schema = resolved.clone();
    if let Value::Object(obj) = &mut schema {
        obj.insert("$ref".to_owned(), Value::String(format!("#{pointer}")));
    }
    jsonschema::options()
        .with_draft(Draft::Draft202012)
        .build(&schema)
        .map_err(|e| {
            schema_error(
                ErrorKind::Catalog,
                &format!("Schema at {pointer} does not compile"),
                &e,
            )
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn common_types_validate_their_definitions() {
        validate_common_type("ChildList", &json!(["a", "b"])).unwrap();
        let e = validate_common_type("ChildList", &json!("a")).unwrap_err();
        assert_eq!(e.kind(), ErrorKind::Validation);
        validate_common_type(
            "FunctionCall",
            &json!({"@call": "x", "catalogId": "c", "args": {}}),
        )
        .unwrap();
        assert!(validate_common_type("FunctionCall", &json!({"@call": "x", "bogus": 1})).is_err());
        validate_common_type(
            "FunctionCall",
            &json!({"@call": "@index", "args": {"offset": 1}}),
        )
        .unwrap();
        assert_eq!(
            validate_common_type("Nope", &json!(1)).unwrap_err().kind(),
            ErrorKind::Catalog
        );
    }

    #[test]
    fn extension_keys_must_be_identifiers() {
        validate_common_type("Extensions", &json!({"ünïcode": 1, "_x": 2})).unwrap();
        for bad in ["1st", "has-dash", "has space", ""] {
            assert!(
                validate_common_type("Extensions", &json!({bad: 1})).is_err(),
                "{bad}"
            );
        }
    }

    #[test]
    fn bundling_inlines_common_types_and_rejects_other_documents() {
        let catalog = json!({
            "$id": "https://example.com/c.json",
            "components": {"T": {"properties": {
                "text": {"$ref": "common_types.json#/$defs/DynamicString"},
                "child": {"$ref": format!("{COMMON_TYPES_ID}#/$defs/ComponentId")}
            }}}
        });
        let resolved = bundle(&catalog).unwrap();
        assert!(is_self_contained(&resolved));
        assert!(resolved.get("$id").is_none());
        assert!(resolved["$defs"].get("common_types.FunctionCall").is_some());
        assert!(resolved["$defs"].get("common_types.anyFunction").is_some());
        for bad in [
            "basic_catalog.json#/components/Text",
            "https://example.com/x.json#/a",
            "other.json",
        ] {
            let doc = json!({"components": {"T": {"$ref": bad}}});
            let e = bundle(&doc).unwrap_err();
            assert_eq!(e.kind(), ErrorKind::Catalog);
            assert!(e.message().contains("Unsupported external $ref"), "{bad}");
        }
    }

    #[test]
    fn self_contained_needs_a_ref_and_resolvable_targets() {
        assert!(!is_self_contained(&json!({"a": 1})));
        assert!(is_self_contained(
            &json!({"$defs": {"x": {}}, "y": {"$ref": "#/$defs/x"}})
        ));
        assert!(!is_self_contained(
            &json!({"y": {"$ref": "#/$defs/missing"}})
        ));
        let in_array = json!({"$defs": {"x": {}}, "allOf": [{"$ref": "#/$defs/x"}]});
        assert!(is_self_contained(&in_array));
        let dangling_in_array = json!({"$defs": {"x": {}}, "allOf": [{"$ref": "#/$defs/x"}, {"$ref": "#/$defs/missing"}]});
        assert!(!is_self_contained(&dangling_in_array));
    }

    #[test]
    fn bundling_copies_only_what_is_referenced() {
        let resolved = bundle(&json!({"components": {"W": {"properties": {
            "child": {"$ref": "common_types.json#/$defs/ComponentId"}
        }}}}))
        .unwrap();
        assert!(resolved["$defs"].get("common_types.ComponentId").is_some());
        assert!(resolved["$defs"].get("common_types.anyFunction").is_none());
        assert!(is_self_contained(&resolved));
        let plain = bundle(&json!({"components": {"A": {"type": "object"}}})).unwrap();
        assert_eq!(plain, json!({"components": {"A": {"type": "object"}}}));
    }
}
