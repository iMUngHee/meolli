//! Catalogs: JSON documents that define the components and functions a surface may use.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::OnceLock;

use jsonschema::Validator;
use serde_json::{Map, Value};

use crate::identifier::is_identifier;
use crate::schema::{self, pointer_token};
use crate::{A2uiError, ErrorKind};

/// The root keys a v1.0 catalog document may carry (`catalog_definition.json`).
const ROOT_KEYS: [&str; 11] = [
    "$schema",
    "$id",
    "protocolVersion",
    "$defs",
    "title",
    "description",
    "catalogId",
    "metadata",
    "instructions",
    "components",
    "functions",
];

/// Component property names that are envelope mixins rather than identifiers.
const ENVELOPE_PROPERTIES: [&str; 4] = ["@catalogId", "@metadata", "@accessibility", "@checks"];

/// The only system function v1.0 defines.
const INDEX_FUNCTION: &str = "@index";

/// Which side may call a function.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AllowedCallers {
    /// Only the renderer, from bindings, checks and actions. The default.
    RendererOnly,
    /// Only the agent, through `callRendererFunction`.
    AgentOnly,
    /// Either side.
    RendererOrAgent,
}

impl AllowedCallers {
    fn parse(value: Option<&Value>, function: &str) -> Result<Self, A2uiError> {
        match value.map(|v| v.as_str().ok_or(v)) {
            None | Some(Ok("rendererOnly")) => Ok(Self::RendererOnly),
            Some(Ok("agentOnly")) => Ok(Self::AgentOnly),
            Some(Ok("rendererOrAgent")) => Ok(Self::RendererOrAgent),
            Some(other) => Err(A2uiError::new(
                ErrorKind::Catalog,
                format!("Function '{function}' has an invalid allowedCallers value {other:?}"),
            )),
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::RendererOnly => "rendererOnly",
            Self::AgentOnly => "agentOnly",
            Self::RendererOrAgent => "rendererOrAgent",
        }
    }
}

/// Options for [`Catalog::from_json`].
#[derive(Debug, Clone, Default)]
pub struct CatalogOptions {
    /// Replaces the document's `catalogId`.
    pub catalog_id: Option<String>,
    /// The protocol version to assume when the document declares none.
    pub protocol_version: Option<String>,
}

/// A component definition as the catalog declares it.
#[derive(Debug)]
pub struct Component {
    definition: Value,
    validator: OnceLock<Result<Validator, A2uiError>>,
}

impl Component {
    /// The definition object from the catalog document.
    #[must_use]
    pub fn definition(&self) -> &Value {
        &self.definition
    }

    /// The parent types this component may appear under, when the catalog restricts them.
    #[must_use]
    pub fn allowed_parents(&self) -> Option<Vec<String>> {
        string_list(self.definition.get("allowedParents"))
    }

    /// The child types this component may hold, when the catalog restricts them.
    #[must_use]
    pub fn allowed_children(&self) -> Option<Vec<String>> {
        string_list(self.definition.get("allowedChildren"))
    }

    /// The component's static metadata envelope (`{extensions}`), if it declares one.
    #[must_use]
    pub fn metadata(&self) -> Option<&Value> {
        self.definition.get("metadata")
    }
}

/// A function definition as the catalog declares it.
#[derive(Debug)]
pub struct Function {
    definition: Value,
    allowed_callers: AllowedCallers,
    validator: OnceLock<Result<Validator, A2uiError>>,
}

impl Function {
    /// The definition object from the catalog document.
    #[must_use]
    pub fn definition(&self) -> &Value {
        &self.definition
    }

    /// Which side may call the function.
    #[must_use]
    pub fn allowed_callers(&self) -> AllowedCallers {
        self.allowed_callers
    }
}

/// A loaded, immutable catalog.
///
/// Loading checks the document as untrusted input: the catalog ID, the root keys, UAX #31
/// identifiers for component, property, function and argument names, the component type
/// constants, external references (only the common types), user-activation metadata and
/// component metadata. When `$defs.anyComponent` or `$defs.anyFunction` lists its entries,
/// only those entries are loaded.
#[derive(Debug)]
pub struct Catalog {
    id: String,
    protocol_version: Option<String>,
    document: Value,
    resolved: Value,
    components: BTreeMap<String, Component>,
    functions: BTreeMap<String, Function>,
}

fn catalog_error(message: String) -> A2uiError {
    A2uiError::new(ErrorKind::Catalog, message)
}

fn validation_error(message: String) -> A2uiError {
    A2uiError::new(ErrorKind::Validation, message)
}

/// The error for a component type its catalog does not define, with the reference SDKs'
/// detail at `/component`.
pub(crate) fn unknown_component(type_name: &str, catalog_id: &str) -> A2uiError {
    let message = format!("Unknown component '{type_name}' in catalog '{catalog_id}'");
    let detail = crate::ErrorDetail {
        path: "/component".to_owned(),
        code: "unrecognized_component".to_owned(),
        message: message.clone(),
        surface_id: None,
    };
    validation_error(message)
        .with_path("/component")
        .with_details([detail])
}

fn find_property<'a>(schema: &'a Value, property: &str) -> Option<&'a Value> {
    if let Some(found) = schema.get("properties").and_then(|p| p.get(property)) {
        return Some(found);
    }
    ["allOf", "anyOf", "oneOf"]
        .iter()
        .filter_map(|k| schema.get(*k).and_then(Value::as_array))
        .flatten()
        .find_map(|branch| find_property(branch, property))
}

fn string_list(value: Option<&Value>) -> Option<Vec<String>> {
    value?.as_array().map(|items| {
        items
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect()
    })
}

/// The definition objects a component or function schema is made of: itself and the
/// members of its top-level `allOf`.
fn schema_parts(definition: &Value) -> impl Iterator<Item = &Value> {
    std::iter::once(definition).chain(
        definition
            .get("allOf")
            .and_then(Value::as_array)
            .into_iter()
            .flatten(),
    )
}

/// The entries a `$defs` union lists, as names under `/components/` or `/functions/`.
fn union_members(document: &Value, union: &str, section: &str) -> Option<BTreeSet<String>> {
    let entries = document
        .get("$defs")?
        .get(union)?
        .get("oneOf")?
        .as_array()?;
    let prefix = format!("#/{section}/");
    Some(
        entries
            .iter()
            .filter_map(|e| e.get("$ref")?.as_str()?.strip_prefix(prefix.as_str()))
            .map(|token| token.replace("~1", "/").replace("~0", "~"))
            .collect(),
    )
}

fn check_component(name: &str, definition: &Value) -> Result<(), A2uiError> {
    if !is_identifier(name) {
        return Err(catalog_error(format!(
            "Invalid UAX #31 component identifier '{name}'"
        )));
    }
    if name == "Surface" {
        return Err(catalog_error(
            "'Surface' is reserved and cannot name a component".to_owned(),
        ));
    }
    if !definition.is_object() {
        return Err(catalog_error(format!(
            "Component '{name}' must be defined by an object"
        )));
    }
    for part in schema_parts(definition) {
        let Some(properties) = part.get("properties").and_then(Value::as_object) else {
            continue;
        };
        for property in properties.keys() {
            if !is_identifier(property) && !ENVELOPE_PROPERTIES.contains(&property.as_str()) {
                return Err(catalog_error(format!(
                    "Invalid UAX #31 property identifier '{property}' in component '{name}'"
                )));
            }
        }
        if let Some(constant) = properties.get("component").and_then(|p| p.get("const"))
            && constant.as_str() != Some(name)
        {
            return Err(catalog_error(format!(
                "Component '{name}' declares the component type {constant}; the type must equal its name"
            )));
        }
    }
    for key in ["allowedParents", "allowedChildren"] {
        if let Some(list) = definition.get(key)
            && !list
                .as_array()
                .is_some_and(|items| items.iter().all(Value::is_string))
        {
            return Err(catalog_error(format!(
                "Component '{name}': {key} must be a list of type names"
            )));
        }
    }
    if let Some(metadata) = definition.get("metadata") {
        let Some(fields) = metadata.as_object() else {
            return Err(validation_error(format!(
                "Component '{name}': metadata must be an object"
            )));
        };
        if let Some(unknown) = fields.keys().find(|k| *k != "extensions") {
            return Err(validation_error(format!(
                "Component '{name}': metadata may hold only extensions, not '{unknown}'"
            )));
        }
        if let Some(extensions) = fields.get("extensions") {
            schema::validate_common_type("Extensions", extensions).map_err(|e| {
                validation_error(format!("Component '{name}' metadata: {}", e.message()))
            })?;
        }
    }
    Ok(())
}

fn check_function(name: &str, definition: &Value) -> Result<Function, A2uiError> {
    if name.starts_with('@') {
        return Err(catalog_error(format!(
            "Function name '{name}' is reserved: '@' names belong to system functions"
        )));
    }
    if !is_identifier(name) {
        return Err(catalog_error(format!(
            "Function name '{name}' is not a valid UAX #31 identifier"
        )));
    }
    if !definition.is_object() {
        return Err(catalog_error(format!(
            "Function '{name}' must be defined by an object"
        )));
    }
    let argument_maps = [
        definition.pointer("/properties/args/properties"),
        definition.get("parameters"),
    ];
    for arguments in argument_maps
        .into_iter()
        .flatten()
        .filter_map(Value::as_object)
    {
        if let Some(bad) = arguments.keys().find(|a| !is_identifier(a)) {
            return Err(catalog_error(format!(
                "Invalid UAX #31 argument identifier '{bad}' in function '{name}'"
            )));
        }
    }
    let allowed_callers = AllowedCallers::parse(definition.get("allowedCallers"), name)?;
    let requires_user_activation = match definition.get("requiresUserActivation") {
        None => false,
        Some(Value::Bool(b)) => *b,
        Some(other) => {
            return Err(catalog_error(format!(
                "Function '{name}': requiresUserActivation must be a boolean, not {other}"
            )));
        }
    };
    if requires_user_activation && allowed_callers != AllowedCallers::RendererOnly {
        return Err(catalog_error(format!(
            "Function '{name}' sets requiresUserActivation with allowedCallers '{}'; only rendererOnly functions may require user activation",
            allowed_callers.name()
        )));
    }
    Ok(Function {
        definition: definition.clone(),
        allowed_callers,
        validator: OnceLock::new(),
    })
}

impl Catalog {
    /// Loads a catalog document.
    ///
    /// # Errors
    ///
    /// A [`ErrorKind::Catalog`] error for a document that breaks a loading rule, and a
    /// [`ErrorKind::Validation`] error for invalid component metadata.
    pub fn from_json(document: &Value, options: &CatalogOptions) -> Result<Self, A2uiError> {
        let Some(root) = document.as_object() else {
            return Err(catalog_error(
                "A catalog document must be a JSON object".to_owned(),
            ));
        };
        if let Some(unknown) = root.keys().find(|k| !ROOT_KEYS.contains(&k.as_str())) {
            return Err(catalog_error(format!("Unknown catalog key '{unknown}'")));
        }
        let declared_id = match root.get("catalogId") {
            None => None,
            Some(Value::String(id)) => Some(id.clone()),
            Some(other) => {
                return Err(catalog_error(format!(
                    "catalogId must be a string, not {other}"
                )));
            }
        };
        let id = options.catalog_id.clone().or(declared_id).ok_or_else(|| {
            catalog_error("catalog_id must be provided or exist in catalog schema".to_owned())
        })?;
        let protocol_version = match root.get("protocolVersion") {
            None => options.protocol_version.clone(),
            Some(Value::String(v)) => Some(v.clone()),
            Some(other) => {
                return Err(catalog_error(format!(
                    "protocolVersion must be a string, not {other}"
                )));
            }
        };

        let declared_components = section(root, "components")?;
        for (name, definition) in declared_components {
            check_component(name, definition)?;
        }
        let mut functions = BTreeMap::new();
        for (name, definition) in section(root, "functions")? {
            functions.insert(name.clone(), check_function(name, definition)?);
        }
        let resolved = schema::bundle(document)?;

        let listed_components = union_members(document, "anyComponent", "components");
        let components = declared_components
            .iter()
            .filter(|(name, _)| {
                listed_components
                    .as_ref()
                    .is_none_or(|set| set.contains(*name))
            })
            .map(|(name, definition)| {
                let component = Component {
                    definition: definition.clone(),
                    validator: OnceLock::new(),
                };
                (name.clone(), component)
            })
            .collect();
        if let Some(listed) = union_members(document, "anyFunction", "functions") {
            functions.retain(|name, _| listed.contains(name));
        }

        let mut document = document.clone();
        document["catalogId"] = Value::String(id.clone());
        Ok(Self {
            id,
            protocol_version,
            document,
            resolved,
            components,
            functions,
        })
    }

    /// The catalog ID.
    #[must_use]
    pub fn id(&self) -> &str {
        &self.id
    }

    /// The protocol version the catalog declares, or `None` for a catalog written before
    /// v1.0, which may not serve a v1.0 surface.
    #[must_use]
    pub fn protocol_version(&self) -> Option<&str> {
        self.protocol_version.as_deref()
    }

    /// The loaded components, by name.
    #[must_use]
    pub fn components(&self) -> &BTreeMap<String, Component> {
        &self.components
    }

    /// The loaded functions, by name.
    #[must_use]
    pub fn functions(&self) -> &BTreeMap<String, Function> {
        &self.functions
    }

    /// Whether the catalog, with the common types it uses copied in, uses references and
    /// all of them resolve within it.
    #[must_use]
    pub fn is_self_contained(&self) -> bool {
        schema::is_self_contained(&self.resolved)
    }

    /// The catalog document: the source document with its loaded entries and catalog ID.
    #[must_use]
    pub fn to_json(&self) -> Value {
        let mut out = self.document.clone();
        for (key, loaded) in [
            (
                "components",
                self.components.keys().collect::<BTreeSet<_>>(),
            ),
            ("functions", self.functions.keys().collect::<BTreeSet<_>>()),
        ] {
            if let Some(Value::Object(entries)) = out.get_mut(key) {
                entries.retain(|name, _| loaded.contains(name));
            }
        }
        out
    }

    /// Whether the catalog defines the component type `name`.
    #[must_use]
    pub fn has_component(&self, name: &str) -> bool {
        self.components.contains_key(name)
    }

    /// The schema the component type `name` declares for `property`, at its top level or
    /// in any `allOf`, `anyOf` or `oneOf` branch.
    #[must_use]
    pub fn property_schema(&self, name: &str, property: &str) -> Option<&Value> {
        self.components
            .get(name)
            .and_then(|c| find_property(&c.definition, property))
    }

    /// Whether the component type `name` declares `property` itself.
    #[must_use]
    pub fn declares_property(&self, name: &str, property: &str) -> bool {
        self.property_schema(name, property).is_some()
    }

    /// Whether the component type `name` composes the common `Checkable` mixin.
    #[must_use]
    pub fn is_checkable(&self, name: &str) -> bool {
        self.components.get(name).is_some_and(|c| {
            schema_parts(&c.definition).any(|part| {
                part.get("$ref")
                    .and_then(Value::as_str)
                    .is_some_and(|r| r.ends_with("common_types.json#/$defs/Checkable"))
            })
        })
    }

    /// Validates one component instance against the schema of the type `type_name`.
    ///
    /// # Errors
    ///
    /// A [`ErrorKind::Validation`] error for an unknown type or a schema violation, with the
    /// findings as details at pointers relative to the component, or a
    /// [`ErrorKind::Catalog`] error when the type's schema does not compile.
    pub fn check_component_schema(
        &self,
        type_name: &str,
        instance: &Value,
    ) -> Result<(), A2uiError> {
        let Some(component) = self.components.get(type_name) else {
            return Err(unknown_component(type_name, &self.id));
        };
        let pointer = format!("/components/{}", pointer_token(type_name));
        let validator = component
            .validator
            .get_or_init(|| schema::compile(&self.resolved, &pointer))
            .as_ref()
            .map_err(Clone::clone)?;
        schema::check(
            validator,
            instance,
            &format!("Invalid component '{type_name}'"),
        )
    }

    /// Checks a call that runs in this catalog: it names a declared function (unless
    /// `allow_unknown`) that a renderer may call, and matches that function's schema.
    ///
    /// # Errors
    ///
    /// A [`ErrorKind::Validation`] error naming the problem.
    pub fn check_call(
        &self,
        call: &Map<String, Value>,
        allow_unknown: bool,
    ) -> Result<(), A2uiError> {
        let name = call
            .get("@call")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let Some(function) = self.functions.get(name) else {
            if allow_unknown {
                return Ok(());
            }
            return Err(validation_error(format!(
                "Unrecognized function '{name}' in catalog '{}'",
                self.id
            )));
        };
        if function.allowed_callers == AllowedCallers::AgentOnly {
            return Err(validation_error(format!(
                "Function '{name}' is agentOnly; a renderer cannot call it"
            )));
        }
        let pointer = format!("/functions/{}", pointer_token(name));
        let validator = function
            .validator
            .get_or_init(|| schema::compile(&self.resolved, &pointer))
            .as_ref()
            .map_err(Clone::clone)?;
        let mut envelope = call.clone();
        envelope.remove("catalogId");
        schema::check(
            validator,
            &Value::Object(envelope),
            &format!("Invalid call to '{name}'"),
        )
    }

    /// The child references in a component instance, found through the `ComponentId`,
    /// `Child` and `ChildList` references in its type's schema, never from property names.
    #[must_use]
    pub fn child_refs(&self, instance: &Value) -> Vec<ChildRef> {
        let mut out = Vec::new();
        let Some(component) = instance
            .get("component")
            .and_then(Value::as_str)
            .and_then(|t| self.components.get(t))
        else {
            return out;
        };
        let schema = self
            .resolved
            .pointer(&format!(
                "/components/{}",
                pointer_token(component_name(instance))
            ))
            .unwrap_or(&component.definition);
        collect_children(&self.resolved, schema, instance, "", &mut out, 0);
        let mut seen = BTreeSet::new();
        out.retain(|c| seen.insert((c.path.clone(), c.id.clone())));
        out
    }

    /// Validates one component instance against this catalog, taking it to be in this
    /// catalog and on a surface whose default catalog this is.
    ///
    /// The instance must name a loaded component and match its schema. Every function
    /// call inside it that runs in this catalog (it names this catalog or none) must name a
    /// declared function a renderer may call and match that function's schema; a call into
    /// another catalog must use identifiers for its function and argument names. `@index`
    /// takes no catalog and must match its common type.
    ///
    /// # Errors
    ///
    /// A [`ErrorKind::Validation`] error naming the first violation, or a
    /// [`ErrorKind::Catalog`] error when a schema in the catalog does not compile.
    pub fn validate_component(&self, instance: &Value) -> Result<(), A2uiError> {
        let Some(type_name) = instance.get("component").and_then(Value::as_str) else {
            return Err(validation_error(
                "A component must name its type in 'component'".to_owned(),
            ));
        };
        self.check_component_schema(type_name, instance)?;
        for (path, call) in function_calls(instance) {
            let in_this_catalog = check_call_shape(call)
                .map_err(|e| e.within(&path))?
                .is_none_or(|id| id == self.id);
            if in_this_catalog && !is_system_call(call) {
                self.check_call(call, false).map_err(|e| e.within(&path))?;
            }
        }
        Ok(())
    }
}

fn component_name(instance: &Value) -> &str {
    instance
        .get("component")
        .and_then(Value::as_str)
        .unwrap_or_default()
}

/// A child reference inside a component instance.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChildRef {
    /// The JSON Pointer of the reference within the component, such as `/children/0`.
    pub path: String,
    /// The referenced component ID.
    pub id: String,
    /// Whether the reference is a `ChildList` template, instantiated once per data item.
    pub template: bool,
}

const COMPONENT_ID_REFS: [&str; 2] = ["#/$defs/ComponentId", "#/$defs/Child"];
const CHILD_LIST_REF: &str = "#/$defs/ChildList";

/// Walks a schema and an instance together, collecting child references.
fn collect_children(
    root: &Value,
    schema: &Value,
    instance: &Value,
    path: &str,
    out: &mut Vec<ChildRef>,
    depth: usize,
) {
    // Only following a `$ref` can loop, so only those hops count toward the bound.
    if depth > 64 {
        return;
    }
    if let Some(reference) = schema.get("$ref").and_then(Value::as_str) {
        if COMPONENT_ID_REFS.contains(&reference) {
            if let Value::String(id) = instance {
                out.push(ChildRef {
                    path: path.to_owned(),
                    id: id.clone(),
                    template: false,
                });
            }
        } else if reference == CHILD_LIST_REF {
            match instance {
                Value::Array(items) => {
                    for (i, item) in items.iter().enumerate() {
                        if let Value::String(id) = item {
                            out.push(ChildRef {
                                path: format!("{path}/{i}"),
                                id: id.clone(),
                                template: false,
                            });
                        }
                    }
                }
                Value::Object(template) => {
                    if let Some(Value::String(id)) = template.get("componentId") {
                        out.push(ChildRef {
                            path: format!("{path}/componentId"),
                            id: id.clone(),
                            template: true,
                        });
                    }
                }
                _ => {}
            }
        } else if let Some(target) = reference.strip_prefix('#').and_then(|p| root.pointer(p)) {
            collect_children(root, target, instance, path, out, depth + 1);
        }
    }
    if let (Some(properties), Value::Object(fields)) = (
        schema.get("properties").and_then(Value::as_object),
        instance,
    ) {
        for (key, property) in properties {
            if let Some(value) = fields.get(key) {
                collect_children(
                    root,
                    property,
                    value,
                    &format!("{path}/{}", pointer_token(key)),
                    out,
                    depth,
                );
            }
        }
    }
    if let (Some(items), Value::Array(values)) =
        (schema.get("items").filter(|i| i.is_object()), instance)
    {
        for (i, value) in values.iter().enumerate() {
            collect_children(root, items, value, &format!("{path}/{i}"), out, depth);
        }
    }
    for combinator in ["allOf", "anyOf", "oneOf"] {
        for branch in schema
            .get(combinator)
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            collect_children(root, branch, instance, path, out, depth);
        }
    }
}

/// Every function call object inside `value`, with its JSON Pointer.
#[must_use]
pub fn function_calls(value: &Value) -> Vec<(String, &Map<String, Value>)> {
    fn walk<'a>(value: &'a Value, path: &str, out: &mut Vec<(String, &'a Map<String, Value>)>) {
        match value {
            Value::Object(fields) => {
                if fields.contains_key("@call") {
                    out.push((path.to_owned(), fields));
                }
                for (key, child) in fields {
                    walk(child, &format!("{path}/{}", pointer_token(key)), out);
                }
            }
            Value::Array(items) => {
                for (i, item) in items.iter().enumerate() {
                    walk(item, &format!("{path}/{i}"), out);
                }
            }
            _ => {}
        }
    }
    let mut out = Vec::new();
    walk(value, "", &mut out);
    out
}

/// Whether a call names a reserved `@` system function.
#[must_use]
pub fn is_system_call(call: &Map<String, Value>) -> bool {
    call.get("@call")
        .and_then(Value::as_str)
        .is_some_and(|n| n.starts_with('@'))
}

/// Checks what a call must satisfy in any catalog, and returns the catalog it names.
///
/// A system function is `@index`, names no catalog and matches its common type; any other
/// call names its function and arguments with identifiers and gives `catalogId` as a string.
///
/// # Errors
///
/// A [`ErrorKind::Validation`] error naming the problem.
pub fn check_call_shape(call: &Map<String, Value>) -> Result<Option<&str>, A2uiError> {
    let Some(name) = call.get("@call").and_then(Value::as_str) else {
        return Err(validation_error(
            "A function call must name its function in '@call'".to_owned(),
        ));
    };
    if name.starts_with('@') {
        if name != INDEX_FUNCTION {
            return Err(validation_error(format!(
                "Unknown system function '{name}'"
            )));
        }
        if call.contains_key("catalogId") {
            return Err(validation_error(format!(
                "The system function '{name}' takes no catalogId"
            )));
        }
        schema::validate_common_type("IndexSystemFunction", &Value::Object(call.clone()))?;
        return Ok(None);
    }
    if !is_identifier(name) {
        return Err(validation_error(format!(
            "Function name '{name}' is not a valid UAX #31 identifier"
        )));
    }
    if let Some(bad) = call
        .get("args")
        .and_then(Value::as_object)
        .and_then(|args| args.keys().find(|a| !is_identifier(a)))
    {
        return Err(validation_error(format!(
            "Invalid UAX #31 argument identifier '{bad}' in a call to '{name}'"
        )));
    }
    match call.get("catalogId") {
        None => Ok(None),
        Some(Value::String(id)) => Ok(Some(id.as_str())),
        Some(other) => Err(validation_error(format!(
            "catalogId must be a string, not {other}"
        ))),
    }
}

fn section<'a>(
    root: &'a Map<String, Value>,
    key: &str,
) -> Result<&'a Map<String, Value>, A2uiError> {
    static EMPTY: OnceLock<Map<String, Value>> = OnceLock::new();
    match root.get(key) {
        None => Ok(EMPTY.get_or_init(Map::new)),
        Some(Value::Object(entries)) => Ok(entries),
        Some(other) => Err(catalog_error(format!(
            "{key} must be an object, not {other}"
        ))),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn load(doc: &Value) -> Result<Catalog, A2uiError> {
        Catalog::from_json(doc, &CatalogOptions::default())
    }

    fn catalog() -> Catalog {
        load(&json!({
            "protocolVersion": "1.0",
            "catalogId": "c",
            "components": {
                "Text": {
                    "type": "object",
                    "properties": {
                        "component": {"const": "Text"},
                        "text": {"$ref": "common_types.json#/$defs/DynamicString"},
                        "items": {"type": "array"},
                        "position": {"$ref": "common_types.json#/$defs/DynamicNumber"}
                    },
                    "required": ["component", "text"]
                }
            },
            "functions": {
                "shout": {
                    "type": "object",
                    "returnType": "string",
                    "properties": {
                        "@call": {"const": "shout"},
                        "args": {
                            "type": "object",
                            "properties": {"value": {"type": "string"}},
                            "unevaluatedProperties": false
                        }
                    },
                    "required": ["@call"]
                },
                "secret": {"returnType": "string", "allowedCallers": "agentOnly"}
            }
        }))
        .unwrap()
    }

    #[test]
    fn needs_a_catalog_id_unless_given_one() {
        let doc = json!({"components": {}});
        assert!(
            load(&doc)
                .unwrap_err()
                .message()
                .contains("catalog_id must be provided")
        );
        let options = CatalogOptions {
            catalog_id: Some("x".into()),
            protocol_version: None,
        };
        let loaded = Catalog::from_json(&doc, &options).unwrap();
        assert_eq!(loaded.id(), "x");
        assert_eq!(loaded.to_json()["catalogId"], "x");
        assert_eq!(loaded.protocol_version(), None);
    }

    #[test]
    fn rejects_bad_names_and_metadata() {
        let bad = [
            json!({"catalogId": "c", "components": {"My-Component": {}}}),
            json!({"catalogId": "c", "components": {"Surface": {}}}),
            json!({"catalogId": "c", "components": {"A": {"properties": {"bad-prop": {}}}}}),
            json!({"catalogId": "c", "components": {"A": {"properties": {"@custom": {}}}}}),
            json!({"catalogId": "c", "components": {"A": {"properties": {"component": {"const": "B"}}}}}),
            json!({"catalogId": "c", "functions": {"@index": {}}}),
            json!({"catalogId": "c", "functions": {"f": {"parameters": {"1x": {}}}}}),
            json!({"catalogId": "c", "functions": {"f": {"allowedCallers": "agentOnly", "requiresUserActivation": true}}}),
            json!({"catalogId": "c", "extra": 1}),
        ];
        for doc in &bad {
            assert_eq!(load(doc).unwrap_err().kind(), ErrorKind::Catalog, "{doc}");
        }
        let metadata = json!({"catalogId": "c", "components": {"A": {"metadata": {"extensions": {"bad-key": 1}}}}});
        assert_eq!(load(&metadata).unwrap_err().kind(), ErrorKind::Validation);
    }

    #[test]
    fn unions_limit_the_loaded_entries() {
        let doc = json!({
            "catalogId": "c",
            "components": {"Listed": {}, "Unlisted": {}},
            "functions": {"listed": {}, "unlisted": {}},
            "$defs": {
                "anyComponent": {"oneOf": [{"$ref": "#/components/Listed"}]},
                "anyFunction": {"oneOf": [{"$ref": "#/functions/listed"}]}
            }
        });
        let loaded = load(&doc).unwrap();
        assert_eq!(loaded.components().keys().collect::<Vec<_>>(), ["Listed"]);
        assert_eq!(loaded.functions().keys().collect::<Vec<_>>(), ["listed"]);
        assert_eq!(loaded.to_json()["components"], json!({"Listed": {}}));
    }

    #[test]
    fn names_the_callers_that_block_user_activation() {
        let doc = json!({"catalogId": "c", "functions": {"f": {"allowedCallers": "rendererOrAgent", "requiresUserActivation": true}}});
        let e = load(&doc).unwrap_err();
        assert!(e.message().contains("'rendererOrAgent'"), "{e}");
        assert!(e.message().contains("requiresUserActivation"), "{e}");
    }

    #[test]
    fn agent_only_calls_name_the_reason() {
        let instance = json!({"id": "t", "component": "Text", "text": {"@call": "secret"}});
        assert!(
            catalog()
                .validate_component(&instance)
                .unwrap_err()
                .message()
                .contains("agentOnly")
        );
    }

    #[test]
    fn a_catalog_without_references_is_not_self_contained() {
        let plain =
            load(&json!({"catalogId": "c", "components": {"A": {"type": "object"}}})).unwrap();
        assert!(!plain.is_self_contained());
    }

    #[test]
    fn child_refs_follow_the_schema_and_mark_templates() {
        let c = load(&json!({
            "catalogId": "c",
            "components": {
                "Box": {"properties": {
                    "children": {"$ref": "common_types.json#/$defs/ChildList"},
                    "loop": {"$ref": "#/$defs/Loop"},
                    "label": {"type": "string"}
                }}
            },
            "$defs": {"Loop": {"$ref": "#/$defs/Loop"}}
        }))
        .unwrap();
        let listed = c.child_refs(
            &json!({"component": "Box", "children": ["a", "b"], "label": "x", "loop": "y"}),
        );
        let ids: Vec<(&str, &str, bool)> = listed
            .iter()
            .map(|r| (r.path.as_str(), r.id.as_str(), r.template))
            .collect();
        assert_eq!(
            ids,
            [("/children/0", "a", false), ("/children/1", "b", false)]
        );
        let templated = c.child_refs(
            &json!({"component": "Box", "children": {"componentId": "row", "path": "/items"}}),
        );
        assert_eq!(templated.len(), 1);
        assert!(templated[0].template);
        assert_eq!(templated[0].path, "/children/componentId");
    }

    #[test]
    fn round_trips_its_document() {
        let c = catalog();
        let again = load(&c.to_json()).unwrap();
        assert_eq!(again.to_json(), c.to_json());
        assert!(c.is_self_contained());
    }

    #[test]
    fn validates_components_and_their_calls() {
        let c = catalog();
        let ok = [
            json!({"id": "t", "component": "Text", "text": "hi"}),
            json!({"id": "t", "component": "Text", "text": {"@call": "shout", "args": {"value": "x"}}}),
            json!({"id": "t", "component": "Text", "text": {"@call": "shout", "catalogId": "c", "args": {}}}),
            json!({"id": "t", "component": "Text", "text": {"@call": "anything", "catalogId": "other", "args": {"a": 1}}}),
            json!({"id": "t", "component": "Text", "text": "hi", "position": {"@call": "@index", "args": {"offset": 1}}}),
            json!({"id": "t", "component": "Text", "text": "hi", "items": [{"@call": "shout", "args": {}}]}),
        ];
        for instance in &ok {
            if let Err(e) = c.validate_component(instance) {
                panic!("{instance}: {e}");
            }
        }
        let bad = [
            json!({"id": "t", "component": "Nope"}),
            json!({"id": "t", "component": "Text"}),
            json!({"id": "t", "component": "Text", "text": {"@call": "missing"}}),
            json!({"id": "t", "component": "Text", "text": {"@call": "shout", "args": {"extra": 1}}}),
            json!({"id": "t", "component": "Text", "text": {"@call": "secret"}}),
            json!({"id": "t", "component": "Text", "text": {"@call": "bad-name", "catalogId": "other"}}),
            json!({"id": "t", "component": "Text", "text": {"@call": "x", "catalogId": "other", "args": {"bad-arg": 1}}}),
            json!({"id": "t", "component": "Text", "text": {"@call": "@foo"}}),
            json!({"id": "t", "component": "Text", "text": {"@call": "x", "catalogId": "other", "args": {"v": {"@call": "missing"}}}}),
            json!({"id": "t", "component": "Text", "text": "hi", "items": [{"@call": "missing"}]}),
            json!({"id": "t", "component": "Text", "text": "hi", "position": {"@call": "@index", "catalogId": "c"}}),
        ];
        for instance in &bad {
            let e = c.validate_component(instance).unwrap_err();
            assert_eq!(e.kind(), ErrorKind::Validation, "{instance}: {e}");
        }
    }
}
