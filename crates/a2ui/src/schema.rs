//! The A2UI v1.0 JSON Schemas embedded in the crate, and validation against them.
//!
//! Schemas resolve entirely in memory: the embedded common types are the only external
//! documents a catalog may reference, and nothing is read from disk or the network.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::sync::LazyLock;

use jsonschema::{Draft, Registry, Validator};
use serde_json::{Map, Value, json};

use crate::{A2uiError, ErrorDetail, ErrorKind};

/// The `$id` of the embedded common types schema.
pub(crate) const COMMON_TYPES_ID: &str = "https://a2ui.org/specification/v1_0/common_types.json";

/// The document common types resolve `catalog.json#/$defs/anyFunction` against.
const CATALOG_PLACEHOLDER_ID: &str = "https://a2ui.org/specification/v1_0/catalog.json";

/// The `$defs` entry a bundled catalog holds the call envelope under, apart from its own
/// `anyFunction` union.
const FUNCTION_ENVELOPE_DEF: &str = "a2uiFunctionCallEnvelope";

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

/// What any component looks like to the envelope schema: an object naming its type, with
/// every property evaluated so the envelope's `unevaluatedProperties` leaves them to the
/// catalog that owns the component.
fn component_envelope() -> Value {
    json!({
        "type": "object",
        "properties": {"component": {"type": "string"}},
        "required": ["component"],
        "additionalProperties": true
    })
}

/// The `$id` of the embedded agent-to-renderer message schema.
pub(crate) const AGENT_TO_RENDERER_ID: &str =
    "https://a2ui.org/specification/v1_0/agent_to_renderer.json";

static AGENT_TO_RENDERER: LazyLock<Value> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../schemas/agent_to_renderer.json"))
        .expect("the embedded agent_to_renderer.json is valid JSON")
});

/// The v1.0 agent-to-renderer message schema as the specification writes it, keys in file
/// order, for prompts that show the protocol to a model.
#[must_use]
pub fn agent_to_renderer_schema() -> &'static Value {
    &AGENT_TO_RENDERER
}

/// The v1.0 common types schema as the specification writes it, keys in file order.
#[must_use]
pub fn common_types_schema() -> &'static Value {
    &COMMON_TYPES
}

/// The `$id` of the embedded renderer-to-agent message schema.
const RENDERER_TO_AGENT_ID: &str = "https://a2ui.org/specification/v1_0/renderer_to_agent.json";

static RENDERER_TO_AGENT: LazyLock<Value> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../schemas/renderer_to_agent.json"))
        .expect("the embedded renderer_to_agent.json is valid JSON")
});

static COMMON_REGISTRY: LazyLock<Registry<'static>> = LazyLock::new(|| {
    Registry::new()
        .add(COMMON_TYPES_ID, COMMON_TYPES.clone())
        .and_then(|r| {
            r.add(
                CATALOG_PLACEHOLDER_ID,
                json!({"$defs": {"anyFunction": function_envelope(), "anyComponent": component_envelope()}}),
            )
        })
        .and_then(|r| r.add(AGENT_TO_RENDERER_ID, AGENT_TO_RENDERER.clone()))
        .and_then(|r| r.add(RENDERER_TO_AGENT_ID, RENDERER_TO_AGENT.clone()))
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

/// The reference SDKs' code for one schema finding, and the pointer it is reported at: a
/// missing property at that property, an unexpected one at the first such property.
pub(crate) fn detail(error: &jsonschema::ValidationError<'_>) -> ErrorDetail {
    use jsonschema::error::ValidationErrorKind as K;
    let at = error.instance_path().as_str();
    let (code, path) = match error.kind() {
        K::Required { property } => (
            "missing_field",
            format!("{at}/{}", property.as_str().unwrap_or_default()),
        ),
        K::Type { .. } => ("type_mismatch", at.to_owned()),
        K::AdditionalProperties { unexpected } | K::UnevaluatedProperties { unexpected } => (
            "unknown_field",
            unexpected
                .first()
                .map_or_else(|| at.to_owned(), |name| format!("{at}/{name}")),
        ),
        _ => ("invalid_value", at.to_owned()),
    };
    let raw = error.to_string();
    let message = match (code, raw.split_once("is not of type \"")) {
        ("type_mismatch", Some((_, rest))) => {
            let field = path.rsplit('/').next().unwrap_or_default();
            format!("{field} must be a {} ({raw})", rest.trim_end_matches('"'))
        }
        _ => raw,
    };
    ErrorDetail {
        path,
        code: code.to_owned(),
        message,
        surface_id: None,
    }
}

/// Validates `instance` with `validator`; on failure, a validation error whose message
/// names the first finding, whose path is that finding's pointer, and whose details list
/// every finding.
pub(crate) fn check(
    validator: &Validator,
    instance: &Value,
    context: &str,
) -> Result<(), A2uiError> {
    let details: Vec<ErrorDetail> = validator
        .iter_errors(instance)
        .map(|e| detail(&e))
        .collect();
    let Some(first) = details.first() else {
        return Ok(());
    };
    let message = format!("{context}: {} at '{}'", first.message, first.path);
    let path = first.path.clone();
    Err(A2uiError::new(ErrorKind::Validation, message)
        .with_path(path)
        .with_details(details))
}

static MESSAGE_VALIDATORS: LazyLock<BTreeMap<&'static str, Validator>> = LazyLock::new(|| {
    [
        ("createSurface", "CreateSurfaceMessage"),
        ("updateComponents", "UpdateComponentsMessage"),
        ("updateDataModel", "UpdateDataModelMessage"),
        ("deleteSurface", "DeleteSurfaceMessage"),
        ("callRendererFunction", "CallRendererFunctionMessage"),
        ("agentFunctionResponse", "AgentFunctionResponseMessage"),
    ]
    .into_iter()
    .map(|(action, definition)| {
        let wrapper = json!({"$ref": format!("{AGENT_TO_RENDERER_ID}#/$defs/{definition}")});
        let validator = jsonschema::options()
            .with_draft(Draft::Draft202012)
            .with_registry(&COMMON_REGISTRY)
            .build(&wrapper)
            .expect("the embedded message schemas compile");
        (action, validator)
    })
    .collect()
});

/// Validates one v1.0 message whose action key is `action` against its envelope schema.
pub(crate) fn validate_message(action: &str, message: &Value) -> Result<(), A2uiError> {
    let validator = MESSAGE_VALIDATORS.get(action).ok_or_else(|| {
        A2uiError::new(
            ErrorKind::Validation,
            format!("Unknown message type '{action}'"),
        )
    })?;
    check(validator, message, &format!("Invalid {action} message"))
}

static OUTBOUND_VALIDATOR: LazyLock<Validator> = LazyLock::new(|| {
    jsonschema::options()
        .with_draft(Draft::Draft202012)
        .with_registry(&COMMON_REGISTRY)
        .build(&json!({"$ref": RENDERER_TO_AGENT_ID}))
        .expect("the embedded renderer_to_agent.json compiles")
});

/// Validates a renderer-to-agent message against the embedded v1.0 schema.
///
/// # Errors
///
/// A [`ErrorKind::Validation`] error naming the first violation.
pub fn validate_outbound(message: &Value) -> Result<(), A2uiError> {
    check(
        &OUTBOUND_VALIDATOR,
        message,
        "Invalid renderer-to-agent message",
    )
}

/// The prefix of the `$defs` names bundling gives common types a catalog's own definitions
/// shadow. Catalogs may not use it, nor [`FUNCTION_ENVELOPE_DEF`].
const GENERATED_DEF_PREFIX: &str = "a2uiCommonType_";

/// Keywords that let a reference resolve somewhere other than a `#/` JSON Pointer, which
/// the slot walk could not follow the way the validator does.
const UNSUPPORTED_REFERENCE_KEYWORDS: [&str; 5] = [
    "$anchor",
    "$dynamicAnchor",
    "$dynamicRef",
    "$recursiveRef",
    "$recursiveAnchor",
];

/// The `$defs` name bundling uses for the common type `name` in a catalog whose own
/// definitions are `own_defs`.
fn bundled_name(name: &str, own_defs: &BTreeSet<String>) -> String {
    if own_defs.contains(name) {
        format!("{GENERATED_DEF_PREFIX}{name}")
    } else {
        name.to_owned()
    }
}

/// Maps a `$ref` found in a catalog to the bundled document, or `None` when it points
/// outside the documents a catalog may reference. A qualified common-types reference names
/// the common type even when the catalog defines the same name; a local reference to a
/// `$defs` entry the catalog does not define, but the common types do, names that common
/// type, as the reference SDKs resolve it. `needed` collects the common types to copy, by
/// their bundled name.
fn bundled_ref(
    reference: &str,
    own_defs: &BTreeSet<String>,
    needed: &mut BTreeMap<String, String>,
) -> Option<String> {
    let fragment = if reference.starts_with('#') {
        reference.strip_prefix('#')?
    } else {
        reference.strip_prefix("common_types.json#").or_else(|| {
            reference
                .strip_prefix(COMMON_TYPES_ID)
                .and_then(|r| r.strip_prefix('#'))
        })?
    };
    let Some(rest) = fragment.strip_prefix("/$defs/") else {
        return reference.starts_with('#').then(|| reference.to_owned());
    };
    let (name, tail) = rest.split_once('/').map_or((rest, ""), |(n, t)| (n, t));
    let is_common = COMMON_TYPES["$defs"].get(name).is_some();
    if reference.starts_with('#') {
        if is_common && !own_defs.contains(name) {
            needed.insert(name.to_owned(), name.to_owned());
        }
        return Some(reference.to_owned());
    }
    if !is_common {
        return None;
    }
    let bundled = bundled_name(name, own_defs);
    needed.insert(bundled.clone(), name.to_owned());
    Some(if tail.is_empty() {
        format!("#/$defs/{bundled}")
    } else {
        format!("#/$defs/{bundled}/{tail}")
    })
}

/// Refuses the reference forms the slot walk could not resolve the way the validator does:
/// anything but a `#/` JSON Pointer without percent-encoding or a common-types reference,
/// the anchor and dynamic-reference keywords, a `$id` below the root, and the `$defs` names
/// bundling generates.
fn check_reference_forms(document: &Value) -> Result<(), A2uiError> {
    fn walk(node: &Value, at_root: bool) -> Result<(), String> {
        match node {
            Value::Object(obj) => {
                for (key, child) in obj {
                    if UNSUPPORTED_REFERENCE_KEYWORDS.contains(&key.as_str()) {
                        return Err(format!("the keyword '{key}' is not supported"));
                    }
                    if key == "$id" && !at_root {
                        return Err("a $id below the document root is not supported".to_owned());
                    }
                    if key == "$ref" {
                        let Value::String(reference) = child else {
                            return Err(format!("$ref {child} is not a string"));
                        };
                        check_reference(reference)?;
                    } else {
                        walk(child, false)?;
                    }
                }
                Ok(())
            }
            Value::Array(items) => items.iter().try_for_each(|item| walk(item, false)),
            _ => Ok(()),
        }
    }
    fn check_reference(reference: &str) -> Result<(), String> {
        // Other documents and malformed common-types references are refused when bundling.
        let Some(local) = reference.strip_prefix('#') else {
            return Ok(());
        };
        if !local.starts_with('/') || local.contains('%') {
            return Err(format!(
                "unsupported $ref '{reference}': a local reference must be a '#/' JSON Pointer without percent-encoding"
            ));
        }
        if let Some(name) = local
            .strip_prefix("/$defs/")
            .map(|r| r.split('/').next().unwrap_or(r))
            && is_generated_name(name)
        {
            return Err(format!("$ref '{reference}' uses a reserved $defs name"));
        }
        Ok(())
    }
    walk(document, true).map_err(|reason| {
        A2uiError::new(
            ErrorKind::Catalog,
            format!("Unsupported catalog schema: {reason}"),
        )
    })?;
    if let Some(defs) = document.get("$defs").and_then(Value::as_object)
        && let Some(name) = defs.keys().find(|n| is_generated_name(n))
    {
        return Err(A2uiError::new(
            ErrorKind::Catalog,
            format!("Unsupported catalog schema: the $defs name '{name}' is reserved"),
        ));
    }
    Ok(())
}

fn is_generated_name(name: &str) -> bool {
    name == FUNCTION_ENVELOPE_DEF || name.starts_with(GENERATED_DEF_PREFIX)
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

/// A catalog document resolved into one self-contained schema document.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Bundled {
    /// The resolved document.
    pub(crate) doc: Value,
    /// For each `$defs` entry copied from the common types, the common type it holds.
    pub(crate) common: BTreeMap<String, String>,
}

/// Resolves a catalog document into one self-contained schema document.
///
/// Every reference to the common types, written relative (`common_types.json#/$defs/X`),
/// absolute, or local to a `$defs` entry the catalog leaves to the common types, becomes a
/// local reference to a copy under `$defs`, together with the common types those copies
/// use. A copy takes the common type's own name, or a generated name when the catalog
/// defines that name itself, so a qualified reference keeps naming the standard type
/// (`a2ui_protocol.md`, "Catalog-local definitions"). The common types' reference to the
/// catalog's function union becomes the call envelope. `$id` and `$schema` are dropped so
/// local references resolve within the document.
///
/// # Errors
///
/// A [`ErrorKind::Catalog`] error naming the first reference outside the catalog and the
/// common types, or a schema form the core does not support.
pub(crate) fn bundle(document: &Value) -> Result<Bundled, A2uiError> {
    check_reference_forms(document)?;
    let mut out = document.clone();
    if let Value::Object(obj) = &mut out {
        obj.remove("$id");
        obj.remove("$schema");
    }
    let own_defs: BTreeSet<String> = document
        .get("$defs")
        .and_then(Value::as_object)
        .map_or_else(BTreeSet::new, |defs| defs.keys().cloned().collect());
    let mut needed = BTreeMap::new();
    rewrite_refs(&mut out, &mut |r| bundled_ref(r, &own_defs, &mut needed)).map_err(|bad| {
        A2uiError::new(
            ErrorKind::Catalog,
            format!("Unsupported external $ref '{bad}': a catalog may reference only itself and common_types.json"),
        )
    })?;
    let mut copied: BTreeMap<String, Value> = BTreeMap::new();
    let mut common: BTreeMap<String, String> = BTreeMap::new();
    let mut queue: Vec<(String, String)> = needed.into_iter().collect();
    let mut uses_envelope = false;
    while let Some((bundled, name)) = queue.pop() {
        if copied.contains_key(&bundled) {
            continue;
        }
        let mut definition = COMMON_TYPES["$defs"][&name].clone();
        rewrite_refs(&mut definition, &mut |r| {
            if r == "catalog.json#/$defs/anyFunction" {
                uses_envelope = true;
                return Some(format!("#/$defs/{FUNCTION_ENVELOPE_DEF}"));
            }
            let local = r.strip_prefix("#/$defs/")?;
            let (target, tail) = local.split_once('/').map_or((local, ""), |(n, t)| (n, t));
            let target_bundled = bundled_name(target, &own_defs);
            queue.push((target_bundled.clone(), target.to_owned()));
            Some(if tail.is_empty() {
                format!("#/$defs/{target_bundled}")
            } else {
                format!("#/$defs/{target_bundled}/{tail}")
            })
        })
        .map_err(|bad| {
            A2uiError::new(
                ErrorKind::Catalog,
                format!("Unexpected $ref '{bad}' in the common types"),
            )
        })?;
        common.insert(bundled.clone(), name);
        copied.insert(bundled, definition);
    }
    if uses_envelope {
        copied.insert(FUNCTION_ENVELOPE_DEF.to_owned(), function_envelope());
    }
    if copied.is_empty() {
        return Ok(Bundled { doc: out, common });
    }
    let Value::Object(root) = &mut out else {
        return Ok(Bundled { doc: out, common });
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
    defs.extend(copied);
    Ok(Bundled { doc: out, common })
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

/// Percent-encodes the bytes of a JSON Pointer that may not appear in a URI fragment, so a
/// name with characters outside ASCII still forms a valid `$ref`.
fn uri_fragment(pointer: &str) -> String {
    let mut out = String::with_capacity(pointer.len());
    for byte in pointer.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~/!$&'()*+,;=:@".contains(&byte) {
            out.push(char::from(byte));
        } else {
            write!(out, "%{byte:02X}").expect("writing to a String cannot fail");
        }
    }
    out
}

/// A validator for the subschema of `resolved` at the JSON Pointer `pointer`.
///
/// # Errors
///
/// A [`ErrorKind::Catalog`] error when the subschema does not compile.
pub(crate) fn compile(resolved: &Value, pointer: &str) -> Result<Validator, A2uiError> {
    let mut schema = resolved.clone();
    if let Value::Object(obj) = &mut schema {
        obj.insert(
            "$ref".to_owned(),
            Value::String(format!("#{}", uri_fragment(pointer))),
        );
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
        let resolved = bundle(&catalog).unwrap().doc;
        assert!(is_self_contained(&resolved));
        assert!(resolved.get("$id").is_none());
        assert!(resolved["$defs"].get("FunctionCall").is_some());
        assert!(resolved["$defs"].get(FUNCTION_ENVELOPE_DEF).is_some());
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
    fn details_carry_reference_codes() {
        let validator = jsonschema::options()
            .build(&json!({"type": "object", "properties": {"n": {"type": "integer"}}, "required": ["r"], "additionalProperties": false}))
            .unwrap();
        let e = check(&validator, &json!({"n": "x", "extra": 1}), "test").unwrap_err();
        let codes: Vec<(&str, &str)> = e
            .details()
            .iter()
            .map(|d| (d.code.as_str(), d.path.as_str()))
            .collect();
        assert!(codes.contains(&("missing_field", "/r")), "{codes:?}");
        assert!(codes.contains(&("type_mismatch", "/n")), "{codes:?}");
        assert!(codes.contains(&("unknown_field", "/extra")), "{codes:?}");
    }

    #[test]
    fn outbound_messages_are_checked() {
        validate_outbound(&json!({"version": "1.0", "error": {"code": "DATA_ERROR", "surfaceId": "s", "message": "m"}})).unwrap();
        validate_outbound(&json!({"version": "1.0", "error": {"code": "VALIDATION_FAILED", "surfaceId": "s", "message": "m"}})).unwrap_err();
    }

    #[test]
    fn a_dangling_local_reference_stays_dangling() {
        let resolved = bundle(
            &json!({"components": {"A": {"properties": {"x": {"$ref": "#/$defs/missing"}}}}}),
        )
        .unwrap()
        .doc;
        assert!(!is_self_contained(&resolved));
    }

    #[test]
    fn bundling_copies_only_what_is_referenced() {
        let resolved = bundle(&json!({"components": {"W": {"properties": {
            "child": {"$ref": "common_types.json#/$defs/ComponentId"}
        }}}}))
        .unwrap()
        .doc;
        assert!(resolved["$defs"].get("ComponentId").is_some());
        assert!(resolved["$defs"].get(FUNCTION_ENVELOPE_DEF).is_none());
        assert!(is_self_contained(&resolved));
        let plain = bundle(&json!({"components": {"A": {"type": "object"}}}))
            .unwrap()
            .doc;
        assert_eq!(plain, json!({"components": {"A": {"type": "object"}}}));
    }
}
