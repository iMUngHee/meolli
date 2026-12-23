//! Protocol slots: the positions in a component that its catalog schema marks as child
//! references, dynamic values or actions, found by walking the schema and a value together.
//!
//! Graph validation and snapshot resolution both read the slots from here, so the edges a
//! surface is checked with are the children it resolves to. The slot kind always comes from
//! the schema (F-CORE-41); the value only picks among the alternatives the schema declares.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, LazyLock, Mutex, PoisonError};

use jsonschema::Validator;
use serde_json::{Value, json};

use crate::coerce::Coercion;
use crate::schema::{self, Bundled, pointer_token};
use crate::{A2uiError, ErrorKind};

/// The longest chain of `$ref` hops followed at one value position. Longer chains are
/// refused rather than cut short, so no slot is dropped silently.
const MAX_REF_CHAIN: usize = 256;

/// Keywords that do not change what a `$ref` beside them means.
const ANNOTATIONS: [&str; 8] = [
    "title",
    "description",
    "$comment",
    "examples",
    "default",
    "deprecated",
    "readOnly",
    "writeOnly",
];

/// Keywords whose subschemas the walk does not enter. A slot reference under one of them
/// would be checked by the validator but never found, so catalogs may not put one there.
const UNTRAVERSED: [&str; 7] = [
    "patternProperties",
    "not",
    "if",
    "contains",
    "propertyNames",
    "unevaluatedProperties",
    "unevaluatedItems",
];

/// What a slot holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Slot {
    /// One child component ID.
    Child,
    /// A list of child IDs or a template over a data array.
    ChildList,
    /// An action, resolved when it is invoked.
    Action,
    /// A dynamic value: a literal, a data binding or a function call, and what its value
    /// becomes when resolved.
    Dynamic(Coercion),
}

impl Slot {
    fn is_graph(self) -> bool {
        matches!(self, Self::Child | Self::ChildList)
    }

    /// The order in which slots at the same position win.
    fn rank(self) -> u8 {
        match self {
            Self::ChildList => 0,
            Self::Child => 1,
            Self::Action => 2,
            Self::Dynamic(Coercion::Boolean) => 3,
            Self::Dynamic(Coercion::String) => 4,
            Self::Dynamic(Coercion::None) => 5,
        }
    }
}

/// A slot at a JSON Pointer within the walked value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Found {
    /// Where the slot is, relative to the walked value (`""` for the value itself).
    pub(crate) path: String,
    /// What it holds.
    pub(crate) slot: Slot,
}

/// A bundled schema document, the common types it holds, and the validators the walk has
/// built for union branches, one per branch position.
#[derive(Debug)]
pub(crate) struct SchemaRoot {
    doc: Value,
    common: BTreeMap<String, String>,
    branches: Mutex<BTreeMap<String, Option<Arc<Validator>>>>,
}

/// The common types document bundled on its own, for walking `@accessibility` envelopes.
static COMMON_ROOT: LazyLock<SchemaRoot> = LazyLock::new(|| {
    let doc = json!({"$defs": {"a2uiAccessibility": {
        "$ref": "common_types.json#/$defs/AccessibilityAttributes"
    }}});
    SchemaRoot::new(schema::bundle(&doc).expect("the embedded common types bundle"))
});

/// The slots inside an `@accessibility` envelope.
///
/// # Errors
///
/// A [`ErrorKind::Catalog`] error when the walk cannot finish (see [`SchemaRoot::find`]).
pub(crate) fn accessibility_slots(envelope: &Value) -> Result<Vec<Found>, A2uiError> {
    COMMON_ROOT.find("/$defs/AccessibilityAttributes", envelope)
}

/// Whether the JSON Pointer `inner` lies strictly below `outer`.
pub(crate) fn is_ancestor(outer: &str, inner: &str) -> bool {
    inner
        .strip_prefix(outer)
        .is_some_and(|rest| rest.starts_with('/'))
}

/// Whether `value` is written as a binding or a call: an object with an `@path` or `@call`
/// key.
pub(crate) fn is_binding_shape(value: &Value) -> bool {
    value
        .as_object()
        .is_some_and(|fields| fields.contains_key("@path") || fields.contains_key("@call"))
}

impl SchemaRoot {
    pub(crate) fn new(bundled: Bundled) -> Self {
        Self {
            doc: bundled.doc,
            common: bundled.common,
            branches: Mutex::new(BTreeMap::new()),
        }
    }

    /// The bundled document.
    pub(crate) fn doc(&self) -> &Value {
        &self.doc
    }

    /// The common type a reference names, if it names one.
    fn common_name(&self, reference: &str) -> Option<&str> {
        let name = reference.strip_prefix("#/$defs/")?;
        if name.contains('/') {
            return None;
        }
        self.common.get(name).map(String::as_str)
    }

    fn slot_of_ref(&self, reference: &str) -> Option<Slot> {
        match self.common_name(reference)? {
            "ComponentId" | "Child" => Some(Slot::Child),
            "ChildList" => Some(Slot::ChildList),
            "Action" => Some(Slot::Action),
            "DataBinding" | "FunctionCall" => Some(Slot::Dynamic(Coercion::None)),
            _ => None,
        }
    }

    fn target<'a>(&'a self, reference: &'a str) -> Option<(&'a str, &'a Value)> {
        let pointer = reference.strip_prefix('#')?;
        self.doc.pointer(pointer).map(|t| (pointer, t))
    }

    /// Whether `value` validates against the subschema at `pointer`, judged in the context
    /// of the whole bundled document, as the component validators judge it.
    fn is_valid(&self, pointer: &str, value: &Value) -> bool {
        let validator = {
            let mut cache = self.branches.lock().unwrap_or_else(PoisonError::into_inner);
            cache
                .entry(pointer.to_owned())
                .or_insert_with(|| schema::compile(&self.doc, pointer).ok().map(Arc::new))
                .clone()
        };
        validator.is_some_and(|v| v.is_valid(value))
    }

    /// Follows a branch that is an alias (a `$ref` with nothing but annotations beside it)
    /// to what it names, stopping at a slot reference.
    fn through_aliases<'a>(&'a self, mut schema: &'a Value) -> &'a Value {
        for _ in 0..MAX_REF_CHAIN {
            let Some(obj) = schema.as_object() else {
                break;
            };
            let Some(Value::String(reference)) = obj.get("$ref") else {
                break;
            };
            if obj
                .keys()
                .any(|k| k != "$ref" && !ANNOTATIONS.contains(&k.as_str()))
                || self.slot_of_ref(reference).is_some()
            {
                break;
            }
            match self.target(reference) {
                Some((_, target)) => schema = target,
                None => break,
            }
        }
        schema
    }

    fn is_binding_branch(&self, branch: &Value) -> bool {
        self.through_aliases(branch)
            .get("$ref")
            .and_then(Value::as_str)
            .and_then(|r| self.common_name(r))
            .is_some_and(|name| matches!(name, "DataBinding" | "FunctionCall"))
    }

    /// What a union of bindings and `literals` turns a bound value into: the one type all
    /// its literals have, when that is a boolean or a string.
    fn coercion<'a>(&self, literals: impl IntoIterator<Item = &'a Value>) -> Coercion {
        let mut coercions = literals.into_iter().map(|branch| {
            match self
                .through_aliases(branch)
                .get("type")
                .and_then(Value::as_str)
            {
                Some("boolean") => Coercion::Boolean,
                Some("string") => Coercion::String,
                _ => Coercion::None,
            }
        });
        let first = coercions.next().unwrap_or(Coercion::None);
        if coercions.all(|other| other == first) {
            first
        } else {
            Coercion::None
        }
    }

    /// The slots in `value`, read against the subschema at `pointer`, after settling
    /// conflicts between slots that several `allOf` parts mark.
    ///
    /// # Errors
    ///
    /// A [`ErrorKind::Catalog`] error when a chain of `$ref` hops at one position is longer
    /// than 256.
    pub(crate) fn find(&self, pointer: &str, value: &Value) -> Result<Vec<Found>, A2uiError> {
        let Some(schema) = self.doc.pointer(pointer) else {
            return Ok(Vec::new());
        };
        let mut walk = Walk {
            root: self,
            found: Vec::new(),
            refs: Vec::new(),
        };
        walk.schema(schema, pointer, value, "")?;
        Ok(settle(walk.found))
    }

    /// Refuses a slot reference the walk could not reach: one under a keyword it does not
    /// enter, or under `additionalProperties` beside `patternProperties`.
    ///
    /// # Errors
    ///
    /// A [`ErrorKind::Catalog`] error naming the component and the keyword.
    pub(crate) fn check_placement(&self, pointer: &str, component: &str) -> Result<(), A2uiError> {
        let Some(schema) = self.doc.pointer(pointer) else {
            return Ok(());
        };
        let mut visited = BTreeSet::new();
        self.check_schema(schema, &mut visited).map_err(|keyword| {
            A2uiError::new(
                ErrorKind::Catalog,
                format!(
                    "Component '{component}' declares a child, binding or action under '{keyword}', which the core does not follow"
                ),
            )
        })
    }

    fn check_schema<'a>(
        &'a self,
        schema: &'a Value,
        visited: &mut BTreeSet<&'a str>,
    ) -> Result<(), String> {
        let Some(obj) = schema.as_object() else {
            return Ok(());
        };
        if let Some(Value::String(reference)) = obj.get("$ref")
            && self.slot_of_ref(reference).is_none()
            && let Some((pointer, target)) = self.target(reference)
            && visited.insert(pointer)
        {
            self.check_schema(target, visited)?;
        }
        let beside_patterns = obj.contains_key("patternProperties");
        for (key, child) in obj {
            let untraversed = UNTRAVERSED.contains(&key.as_str())
                || (key == "additionalProperties" && beside_patterns);
            if untraversed {
                if self.reaches_slot(child, &mut BTreeSet::new()) {
                    return Err(key.clone());
                }
                continue;
            }
            match key.as_str() {
                "properties" | "dependentSchemas" => {
                    for sub in child.as_object().into_iter().flat_map(|m| m.values()) {
                        self.check_schema(sub, visited)?;
                    }
                }
                "prefixItems" | "allOf" | "anyOf" | "oneOf" => {
                    for sub in child.as_array().into_iter().flatten() {
                        self.check_schema(sub, visited)?;
                    }
                }
                "additionalProperties" | "items" | "then" | "else" => {
                    self.check_schema(child, visited)?;
                }
                _ => {}
            }
        }
        Ok(())
    }

    /// Whether any slot reference is reachable from `node`, through every keyword and every
    /// local reference.
    fn reaches_slot<'a>(&'a self, node: &'a Value, visited: &mut BTreeSet<&'a str>) -> bool {
        match node {
            Value::Object(obj) => obj.iter().any(|(key, child)| match child {
                Value::String(reference) if key == "$ref" => {
                    self.slot_of_ref(reference).is_some()
                        || self.target(reference).is_some_and(|(pointer, target)| {
                            visited.insert(pointer) && self.reaches_slot(target, visited)
                        })
                }
                _ => self.reaches_slot(child, visited),
            }),
            Value::Array(items) => items.iter().any(|item| self.reaches_slot(item, visited)),
            _ => false,
        }
    }
}

/// Keeps one slot per position and settles slots whose positions nest, independently of
/// the order the schema lists them in:
///
/// - at one position, `ChildList`, `Child`, `Action`, `Dynamic` of a boolean, of a
///   string and of anything else win in that order;
/// - a graph slot ends the walk: nothing below it is kept;
/// - an `Action` with a graph slot below it gives way to it; otherwise it drops the value
///   slots below it, as an action is resolved whole when it is invoked;
/// - a `Dynamic` keeps the slots below it and stands for the remaining values there.
fn settle(found: Vec<Found>) -> Vec<Found> {
    let mut best: BTreeMap<String, Slot> = BTreeMap::new();
    for Found { path, slot } in found {
        best.entry(path)
            .and_modify(|kept| *kept = std::cmp::min_by_key(*kept, slot, |s| s.rank()))
            .or_insert(slot);
    }
    let graph: Vec<String> = best
        .iter()
        .filter(|(_, s)| s.is_graph())
        .map(|(p, _)| p.clone())
        .collect();
    best.retain(|path, _| !graph.iter().any(|g| is_ancestor(g, path)));
    let actions: Vec<String> = best
        .iter()
        .filter(|(_, s)| **s == Slot::Action)
        .map(|(p, _)| p.clone())
        .collect();
    for action in actions {
        if graph.iter().any(|g| is_ancestor(&action, g)) {
            best.remove(&action);
        } else {
            best.retain(|path, slot| slot.is_graph() || !is_ancestor(&action, path));
        }
    }
    best.into_iter()
        .map(|(path, slot)| Found { path, slot })
        .collect()
}

/// One walk of a schema and a value.
struct Walk<'a> {
    root: &'a SchemaRoot,
    found: Vec<Found>,
    /// The `$ref` targets being followed, with the value position each was entered at.
    refs: Vec<(&'a str, String)>,
}

impl<'a> Walk<'a> {
    fn push(&mut self, path: &str, slot: Slot) {
        self.found.push(Found {
            path: path.to_owned(),
            slot,
        });
    }

    fn schema(
        &mut self,
        schema: &'a Value,
        at: &str,
        value: &Value,
        path: &str,
    ) -> Result<(), A2uiError> {
        let Some(obj) = schema.as_object() else {
            return Ok(());
        };
        if let Some(Value::String(reference)) = obj.get("$ref") {
            self.reference(reference, value, path)?;
        }
        if let Some(Value::Object(properties)) = obj.get("properties")
            && let Value::Object(fields) = value
        {
            for (key, sub) in properties {
                if let Some(child) = fields.get(key) {
                    let token = pointer_token(key);
                    self.schema(
                        sub,
                        &format!("{at}/properties/{token}"),
                        child,
                        &format!("{path}/{token}"),
                    )?;
                }
            }
        }
        if let Some(sub @ Value::Object(_)) = obj.get("additionalProperties")
            && let Value::Object(fields) = value
        {
            let declared = obj.get("properties").and_then(Value::as_object);
            for (key, child) in fields {
                if declared.is_none_or(|d| !d.contains_key(key)) {
                    self.schema(
                        sub,
                        &format!("{at}/additionalProperties"),
                        child,
                        &format!("{path}/{}", pointer_token(key)),
                    )?;
                }
            }
        }
        if let Value::Array(items) = value {
            let prefix = obj.get("prefixItems").and_then(Value::as_array);
            for (i, (sub, item)) in prefix.into_iter().flatten().zip(items).enumerate() {
                self.schema(
                    sub,
                    &format!("{at}/prefixItems/{i}"),
                    item,
                    &format!("{path}/{i}"),
                )?;
            }
            if let Some(sub @ Value::Object(_)) = obj.get("items") {
                let start = prefix.map_or(0, Vec::len);
                for (i, item) in items.iter().enumerate().skip(start) {
                    self.schema(sub, &format!("{at}/items"), item, &format!("{path}/{i}"))?;
                }
            }
        }
        if let Some(Value::Object(dependent)) = obj.get("dependentSchemas")
            && let Value::Object(fields) = value
        {
            for (key, sub) in dependent {
                if fields.contains_key(key) {
                    self.schema(
                        sub,
                        &format!("{at}/dependentSchemas/{}", pointer_token(key)),
                        value,
                        path,
                    )?;
                }
            }
        }
        if obj.contains_key("if") {
            let branch = if self.root.is_valid(&format!("{at}/if"), value) {
                "then"
            } else {
                "else"
            };
            if let Some(sub) = obj.get(branch) {
                self.schema(sub, &format!("{at}/{branch}"), value, path)?;
            }
        }
        if let Some(Value::Array(parts)) = obj.get("allOf") {
            for (i, part) in parts.iter().enumerate() {
                self.schema(part, &format!("{at}/allOf/{i}"), value, path)?;
            }
        }
        for keyword in ["anyOf", "oneOf"] {
            if let Some(Value::Array(branches)) = obj.get(keyword) {
                self.union(branches, &format!("{at}/{keyword}"), value, path)?;
            }
        }
        Ok(())
    }

    fn reference(
        &mut self,
        reference: &'a str,
        value: &Value,
        path: &str,
    ) -> Result<(), A2uiError> {
        if let Some(slot) = self.root.slot_of_ref(reference) {
            self.push(path, slot);
            return Ok(());
        }
        let Some((pointer, target)) = self.root.target(reference) else {
            return Ok(());
        };
        if self.refs.iter().any(|(p, at)| *p == pointer && at == path) {
            return Ok(());
        }
        if self.refs.iter().filter(|(_, at)| at == path).count() >= MAX_REF_CHAIN {
            return Err(A2uiError::new(
                ErrorKind::Catalog,
                format!(
                    "The schema follows more than {MAX_REF_CHAIN} references at '{path}'; the core does not follow longer chains"
                ),
            ));
        }
        self.refs.push((pointer, path.to_owned()));
        let result = self.schema(target, pointer, value, path);
        self.refs.pop();
        result
    }

    /// A `oneOf` or `anyOf`. One with a binding branch is a dynamic value unless the value
    /// is not written as a binding and the first branch it matches holds slots; any other
    /// union follows the first branch the value matches.
    fn union(
        &mut self,
        branches: &'a [Value],
        at: &str,
        value: &Value,
        path: &str,
    ) -> Result<(), A2uiError> {
        let binding: Vec<bool> = branches
            .iter()
            .map(|b| self.root.is_binding_branch(b))
            .collect();
        if !binding.contains(&true) {
            if let Some((i, branch)) = branches
                .iter()
                .enumerate()
                .find(|(i, _)| self.root.is_valid(&format!("{at}/{i}"), value))
            {
                self.schema(branch, &format!("{at}/{i}"), value, path)?;
            }
            return Ok(());
        }
        let literals: Vec<(usize, &'a Value)> = branches
            .iter()
            .enumerate()
            .filter(|(i, _)| !binding[*i])
            .collect();
        let coercion = self.root.coercion(literals.iter().map(|(_, b)| *b));
        if !is_binding_shape(value)
            && let Some((i, branch)) = literals
                .iter()
                .find(|(i, _)| self.root.is_valid(&format!("{at}/{i}"), value))
        {
            let before = self.found.len();
            self.schema(branch, &format!("{at}/{i}"), value, path)?;
            if self.found.len() > before {
                return Ok(());
            }
        }
        self.push(path, Slot::Dynamic(coercion));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::{Catalog, CatalogOptions};

    fn catalog_with(property: &Value, defs: &Value) -> Result<Catalog, A2uiError> {
        Catalog::from_json(
            &json!({
                "catalogId": "c",
                "protocolVersion": "1.0",
                "components": {"T": {"type": "object", "properties": {
                    "component": {"const": "T"},
                    "p": property
                }}},
                "$defs": defs
            }),
            &CatalogOptions::default(),
        )
    }

    fn catalog(property: &Value) -> Catalog {
        catalog_with(property, &json!({})).unwrap()
    }

    fn slots_of(c: &Catalog, value: &Value) -> Vec<(String, Slot)> {
        c.slots("T", &json!({"p": value}))
            .unwrap()
            .into_iter()
            .map(|f| (f.path, f.slot))
            .collect()
    }

    const NONE: [(String, Slot); 0] = [];
    const CHILD: Slot = Slot::Child;
    const DYNAMIC: Slot = Slot::Dynamic(Coercion::None);
    const BOOLEAN: Slot = Slot::Dynamic(Coercion::Boolean);
    const STRING: Slot = Slot::Dynamic(Coercion::String);

    fn at(path: &str, slot: Slot) -> (String, Slot) {
        (path.to_owned(), slot)
    }

    #[test]
    fn common_types_are_told_apart_from_catalog_definitions() {
        let defs = json!({"ComponentId": {"type": "string"}});
        let local = catalog_with(&json!({"$ref": "#/$defs/ComponentId"}), &defs).unwrap();
        assert_eq!(slots_of(&local, &json!("x")), NONE);
        let qualified = catalog_with(
            &json!({"$ref": "common_types.json#/$defs/ComponentId"}),
            &defs,
        )
        .unwrap();
        assert_eq!(slots_of(&qualified, &json!("x")), [at("/p", CHILD)]);
        let absolute =
            catalog(&json!({"$ref": format!("{}#/$defs/Child", schema::COMMON_TYPES_ID)}));
        assert_eq!(slots_of(&absolute, &json!("x")), [at("/p", CHILD)]);
        let unqualified = catalog(&json!({"$ref": "#/$defs/ChildList"}));
        assert_eq!(
            slots_of(&unqualified, &json!(["a"])),
            [at("/p", Slot::ChildList)]
        );
    }

    #[test]
    fn binding_unions_are_dynamic_unless_a_matching_branch_holds_slots() {
        let mixed = catalog(&json!({"oneOf": [
            {"$ref": "common_types.json#/$defs/ComponentId"},
            {"$ref": "common_types.json#/$defs/DataBinding"}
        ]}));
        assert_eq!(slots_of(&mixed, &json!("x")), [at("/p", CHILD)]);
        assert_eq!(
            slots_of(&mixed, &json!({"@path": "/v"})),
            [at("/p", DYNAMIC)]
        );
        let nested = catalog(&json!({"oneOf": [
            {"$ref": "common_types.json#/$defs/DataBinding"},
            {"type": "object", "properties": {"child": {"$ref": "common_types.json#/$defs/ComponentId"}}, "required": ["child"]}
        ]}));
        assert_eq!(
            slots_of(&nested, &json!({"child": "x"})),
            [at("/p/child", CHILD)]
        );
        assert_eq!(
            slots_of(&nested, &json!({"@path": "/v"})),
            [at("/p", DYNAMIC)]
        );
        let call = catalog(&json!({"anyOf": [
            {"$ref": "common_types.json#/$defs/FunctionCall"},
            {"type": "object", "properties": {"args": {"properties": {"child": {"$ref": "common_types.json#/$defs/ComponentId"}}}}}
        ]}));
        let written = json!({"@call": "f", "args": {"child": "x"}});
        assert_eq!(slots_of(&call, &written), [at("/p", DYNAMIC)]);
        let string = catalog(&json!({"$ref": "common_types.json#/$defs/DynamicString"}));
        assert_eq!(slots_of(&string, &json!("hello")), [at("/p", STRING)]);
    }

    #[test]
    fn a_union_takes_the_one_type_of_its_literals_seen_through_aliases() {
        let boolean = catalog(&json!({"$ref": "common_types.json#/$defs/DynamicBoolean"}));
        assert_eq!(slots_of(&boolean, &json!(true)), [at("/p", BOOLEAN)]);
        let value = catalog(&json!({"$ref": "common_types.json#/$defs/DynamicValue"}));
        assert_eq!(slots_of(&value, &json!(true)), [at("/p", DYNAMIC)]);
        let bindings_only = catalog(&json!({"oneOf": [
            {"$ref": "common_types.json#/$defs/DataBinding"},
            {"$ref": "common_types.json#/$defs/FunctionCall"}
        ]}));
        assert_eq!(
            slots_of(&bindings_only, &json!({"@path": "/v"})),
            [at("/p", DYNAMIC)]
        );
        let aliased = catalog_with(
            &json!({"oneOf": [
                {"$ref": "#/$defs/Flag", "description": "a flag"},
                {"$ref": "#/$defs/Bound"}
            ]}),
            &json!({
                "Flag": {"$ref": "#/$defs/Literal"},
                "Literal": {"type": "boolean"},
                "Bound": {"$ref": "common_types.json#/$defs/DataBinding", "title": "bound"}
            }),
        )
        .unwrap();
        assert_eq!(
            slots_of(&aliased, &json!({"@path": "/flag"})),
            [at("/p", BOOLEAN)]
        );
    }

    #[test]
    fn unions_follow_the_branch_the_value_validates_against() {
        let discriminated = catalog(&json!({"oneOf": [
            {"type": "object", "properties": {"kind": {"const": "link"}, "target": {"type": "string"}}, "required": ["kind"]},
            {"type": "object", "properties": {"kind": {"const": "child"}, "target": {"$ref": "common_types.json#/$defs/ComponentId"}}, "required": ["kind"]}
        ]}));
        assert_eq!(
            slots_of(&discriminated, &json!({"kind": "link", "target": "x"})),
            NONE
        );
        assert_eq!(
            slots_of(&discriminated, &json!({"kind": "child", "target": "x"})),
            [at("/p/target", CHILD)]
        );
        let overlapping = catalog(&json!({"anyOf": [
            {"$ref": "common_types.json#/$defs/DynamicValue"},
            {"type": "object", "properties": {"child": {"$ref": "common_types.json#/$defs/ComponentId"}}}
        ]}));
        assert_eq!(
            slots_of(&overlapping, &json!({"child": "x"})),
            [at("/p", DYNAMIC)]
        );
        let closed = catalog(&json!({"oneOf": [
            {"type": "object", "properties": {"child": {"$ref": "common_types.json#/$defs/ComponentId"}}, "required": ["child"], "additionalProperties": false},
            {"type": "string"}
        ]}));
        assert_eq!(
            slots_of(&closed, &json!({"child": "x"})),
            [at("/p/child", CHILD)]
        );
    }

    #[test]
    fn all_of_conflicts_do_not_depend_on_order() {
        let value = json!({"$ref": "common_types.json#/$defs/DynamicValue"});
        let child = json!({"type": "object", "properties": {"child": {"$ref": "common_types.json#/$defs/ComponentId"}}});
        for parts in [[&value, &child], [&child, &value]] {
            let c = catalog(&json!({"allOf": parts}));
            assert_eq!(
                slots_of(&c, &json!({"child": "x", "label": {"@path": "/t"}})),
                [at("/p", DYNAMIC), at("/p/child", CHILD)]
            );
        }
        let list = json!({"$ref": "common_types.json#/$defs/ChildList"});
        let path =
            json!({"properties": {"path": {"$ref": "common_types.json#/$defs/ComponentId"}}});
        for parts in [[&list, &path], [&path, &list]] {
            let c = catalog(&json!({"allOf": parts}));
            assert_eq!(
                slots_of(&c, &json!({"componentId": "item", "path": "rows"})),
                [at("/p", Slot::ChildList)]
            );
        }
        let boolean = json!({"$ref": "common_types.json#/$defs/DynamicBoolean"});
        let string = json!({"$ref": "common_types.json#/$defs/DynamicString"});
        for (parts, slot) in [
            ([&value, &boolean], BOOLEAN),
            ([&boolean, &value], BOOLEAN),
            ([&value, &string], STRING),
            ([&string, &value], STRING),
            ([&boolean, &string], BOOLEAN),
            ([&string, &boolean], BOOLEAN),
        ] {
            let c = catalog(&json!({"allOf": parts}));
            assert_eq!(slots_of(&c, &json!({"@path": "/v"})), [at("/p", slot)]);
        }
        let flag = json!({"type": "object", "properties": {"flag": {"$ref": "common_types.json#/$defs/DynamicBoolean"}}});
        for parts in [[&value, &flag], [&flag, &value]] {
            let c = catalog(&json!({"allOf": parts}));
            assert_eq!(
                slots_of(
                    &c,
                    &json!({"flag": {"@path": "/f"}, "note": {"@path": "/n"}})
                ),
                [at("/p", DYNAMIC), at("/p/flag", BOOLEAN)]
            );
        }
    }

    #[test]
    fn keywords_cover_only_their_own_positions() {
        let tuple = catalog(&json!({
            "prefixItems": [{"$ref": "common_types.json#/$defs/ComponentId"}],
            "items": {"type": "string"}
        }));
        assert_eq!(
            slots_of(&tuple, &json!(["a", "literal"])),
            [at("/p/0", CHILD)]
        );
        let open = catalog(&json!({
            "properties": {"label": {"type": "string"}},
            "additionalProperties": {"$ref": "common_types.json#/$defs/ComponentId"}
        }));
        assert_eq!(
            slots_of(&open, &json!({"label": "x", "extra": "y"})),
            [at("/p/extra", CHILD)]
        );
    }

    fn chain(hops: usize) -> Value {
        let mut defs = serde_json::Map::new();
        for i in 0..hops {
            let next = if i + 1 == hops {
                json!({"$ref": "common_types.json#/$defs/ComponentId"})
            } else {
                json!({"$ref": format!("#/$defs/A{}", i + 1)})
            };
            defs.insert(format!("A{i}"), next);
        }
        Value::Object(defs)
    }

    #[test]
    fn reference_chains_are_followed_or_refused_never_cut() {
        for hops in [66, MAX_REF_CHAIN] {
            let c = catalog_with(&json!({"$ref": "#/$defs/A0"}), &chain(hops)).unwrap();
            assert_eq!(slots_of(&c, &json!("x")), [at("/p", CHILD)], "{hops}");
        }
        let long = catalog_with(&json!({"$ref": "#/$defs/A0"}), &chain(MAX_REF_CHAIN + 1)).unwrap();
        let e = long.slots("T", &json!({"p": "x"})).unwrap_err();
        assert_eq!(e.kind(), ErrorKind::Catalog);
        let cycle = catalog_with(
            &json!({"$ref": "#/$defs/A"}),
            &json!({"A": {"$ref": "#/$defs/B"}, "B": {"$ref": "#/$defs/A"}}),
        )
        .unwrap();
        assert_eq!(slots_of(&cycle, &json!("x")), NONE);
    }

    #[test]
    fn schema_forms_the_walk_cannot_follow_are_refused() {
        let id = json!({"$ref": "common_types.json#/$defs/ComponentId"});
        let refused = [
            (json!({"not": id}), json!({})),
            (json!({"patternProperties": {"^x": id}}), json!({})),
            (json!({"if": id, "then": {}}), json!({})),
            (json!({"$ref": "#"}), json!({})),
            (
                json!({"$ref": "#target"}),
                json!({"T": {"$anchor": "target"}}),
            ),
            (json!({"$ref": "#/$defs/%43omponentId"}), json!({})),
            (
                json!({"$id": "https://example.com/x", "type": "string"}),
                json!({}),
            ),
            (
                json!({"type": "string"}),
                json!({"a2uiCommonType_ComponentId": {"type": "string"}}),
            ),
            (
                json!({"$ref": "#/$defs/a2uiCommonType_ComponentId"}),
                json!({}),
            ),
        ];
        let refused = refused.into_iter().chain([
            (json!({"allOf": [{"$ref": "#target"}]}), json!({})),
            (json!({"allOf": [{"not": id}]}), json!({})),
            (json!({"items": {"not": id}}), json!({})),
            (json!({"not": {"anyOf": [id]}}), json!({})),
            (json!({"patternProperties": {"^x": {"type": "string"}}, "additionalProperties": id}), json!({})),
        ]);
        for (property, defs) in refused {
            let e = catalog_with(&property, &defs).unwrap_err();
            assert_eq!(e.kind(), ErrorKind::Catalog, "{property}");
        }
        catalog_with(&json!({"if": {"type": "string"}, "then": id}), &json!({})).unwrap();
        for accepted in [
            json!({"patternProperties": {"^x": {"type": "string"}}, "properties": {"c": id}}),
            json!({"allOf": [id, {"not": {"title": "#/$defs/ComponentId"}}]}),
            json!({"not": {"$ref": "#/$defs/Plain"}}),
        ] {
            catalog_with(&accepted, &json!({"Plain": {"type": "string"}})).unwrap();
        }
    }

    #[test]
    fn the_component_identity_is_never_a_slot() {
        let id = json!({"$ref": "common_types.json#/$defs/ComponentId"});
        let c = Catalog::from_json(
            &json!({"catalogId": "c", "protocolVersion": "1.0", "components": {"T": {
                "type": "object",
                "properties": {"id": id, "component": {"const": "T"}, "p": id}
            }}}),
            &CatalogOptions::default(),
        )
        .unwrap();
        let found: Vec<_> = c
            .slots("T", &json!({"id": "t", "component": "T", "p": "x"}))
            .unwrap()
            .into_iter()
            .map(|f| (f.path, f.slot))
            .collect();
        assert_eq!(found, [at("/p", CHILD)]);
    }

    #[test]
    fn accessibility_bindings_are_slots() {
        let found = accessibility_slots(&json!({"label": "Save", "hidden": {"@path": "/h"}}))
            .unwrap()
            .into_iter()
            .map(|f| (f.path, f.slot))
            .collect::<Vec<_>>();
        assert_eq!(found, [at("/hidden", BOOLEAN), at("/label", STRING)]);
    }
}
