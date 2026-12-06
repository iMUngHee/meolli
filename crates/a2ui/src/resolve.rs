//! Snapshot resolution (F-CORE-45): a surface's components and data model turned into a
//! tree of resolved nodes, rebuilt after every accepted change instead of kept live.

use std::collections::BTreeMap;
use std::sync::Arc;

use serde_json::{Map, Value};

use crate::catalog::function_calls;
use crate::pointer::resolve as resolve_path;
use crate::processor::{StoredComponent, Surface};
use crate::schema::pointer_token;
use crate::slots::{Found, Slot, accessibility_slots, is_ancestor as is_below};
use crate::validation::{DEFAULT_MAX_DEPTH, ROOT_ID};
use crate::{A2uiError, Catalog, ErrorKind, resolve_value};

/// Names one component at one data scope among its siblings.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct InstanceId {
    /// The component ID.
    pub component_id: String,
    /// The data scope the node resolves relative paths against.
    pub data_path: String,
    /// How many earlier siblings have the same component and scope, so a component listed
    /// twice under one parent gets two IDs. It follows the component when a list is
    /// reordered.
    pub occurrence: usize,
}

/// Whether a node is resolved or stands in for a component that cannot be resolved there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NodeState {
    /// A component of a type its catalog defines.
    Resolved,
    /// A reference to a component the surface does not hold.
    Pending,
    /// A component whose type its catalog does not define.
    UnknownType,
    /// A component that repeats an ancestor at the same data scope.
    Cyclic,
}

/// One resolved component at one position in the tree.
#[derive(Debug, Clone, PartialEq)]
pub struct Node {
    /// The node's name among its siblings.
    pub instance_id: InstanceId,
    /// Where the node is: a JSON Pointer from the root node through the properties that
    /// reference it (`""`, `/children/0`, `/children/0/child`). Unique within a tree, unlike
    /// the instance ID: a component shared by two parents has the same instance ID under each.
    pub path: String,
    /// The component ID.
    pub component_id: String,
    /// The component type; `None` for a pending node.
    pub type_name: Option<String>,
    /// The data scope the node resolves relative paths against.
    pub data_path: String,
    /// Whether the node is resolved.
    pub state: NodeState,
    /// The resolved properties, by schema property name; `@accessibility` holds the
    /// accessibility envelope. Empty for placeholders.
    pub props: BTreeMap<String, Prop>,
    /// The component's `@metadata` envelope; `None` for pending and cyclic nodes.
    pub metadata: Option<Value>,
}

/// One resolved property value.
#[derive(Debug, Clone, PartialEq)]
pub enum Prop {
    /// A literal the schema gives no protocol meaning.
    Value(Value),
    /// A dynamic value.
    Binding(Binding),
    /// An action, resolved when it is invoked.
    Action(NodeAction),
    /// A single child.
    Child(Box<Node>),
    /// A list of children, explicit or expanded from a template.
    Children(Vec<Node>),
    /// A list holding resolved values.
    List(Vec<Prop>),
    /// An object holding resolved values.
    Object(BTreeMap<String, Prop>),
}

/// A dynamic value: its current value and, when it was written as a data binding, where a
/// person's input to it is written.
#[derive(Debug, Clone, PartialEq)]
pub struct Binding {
    /// The value now.
    pub value: Value,
    /// The absolute data-model pointer the binding reads and input writes, if it is one.
    pub write: Option<String>,
}

/// An action property, to be dispatched with
/// [`MessageProcessor::dispatch`](crate::MessageProcessor::dispatch) when a person
/// invokes it. Only the resolver makes one, so the surface it belongs to cannot be changed.
#[derive(Debug, Clone, PartialEq)]
pub struct NodeAction {
    action: Value,
    surface_id: String,
    component_id: String,
    data_path: String,
}

impl NodeAction {
    /// The action as the agent wrote it.
    #[must_use]
    pub fn action(&self) -> &Value {
        &self.action
    }

    /// The surface the action belongs to.
    #[must_use]
    pub fn surface_id(&self) -> &str {
        &self.surface_id
    }

    /// The component that carries the action.
    #[must_use]
    pub fn component_id(&self) -> &str {
        &self.component_id
    }

    /// The data scope the action's context resolves in.
    #[must_use]
    pub fn data_path(&self) -> &str {
        &self.data_path
    }
}

/// A resolved surface.
#[derive(Debug, Clone, PartialEq)]
pub struct Tree {
    /// The root node; `None` while the surface has no `root` component.
    pub root: Option<Node>,
    /// What resolution reported without failing: unknown component types, cyclic
    /// references and function calls it did not evaluate, each naming the surface.
    pub problems: Vec<A2uiError>,
}

/// Coerces a resolved `DynamicBoolean` value by the table in `a2ui_protocol.md`, section
/// "`DynamicBoolean` and `CheckRule` Coercion".
fn coerce_boolean(value: &Value) -> bool {
    match value {
        Value::Bool(b) => *b,
        Value::String(s) => s.eq_ignore_ascii_case("true"),
        Value::Number(n) => n.as_f64().is_some_and(|f| f != 0.0),
        Value::Object(fields) => fields
            .get("valid")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        Value::Null | Value::Array(_) => false,
    }
}

/// An agent-written literal with each `@@` key unescaped to its literal `@` key.
fn unescape_keys(value: &Value) -> Value {
    match value {
        Value::Object(fields) => Value::Object(
            fields
                .iter()
                .map(|(k, v)| (unescape_key(k), unescape_keys(v)))
                .collect(),
        ),
        Value::Array(items) => Value::Array(items.iter().map(unescape_keys).collect()),
        other => other.clone(),
    }
}

fn unescape_key(key: &str) -> String {
    key.strip_prefix("@@")
        .map_or_else(|| key.to_owned(), |rest| format!("@{rest}"))
}

#[cfg(test)]
thread_local! {
    /// Template items read from the data model, and the largest child-list capacity
    /// reserved, so tests can see that expansion stops within the budget.
    pub(crate) static TEMPLATE_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    pub(crate) static CHILD_CAPACITY: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
fn note_read() {
    TEMPLATE_READS.with(|c| c.set(c.get() + 1));
}

#[cfg(not(test))]
fn note_read() {}

#[cfg(test)]
fn note_capacity(capacity: usize) {
    CHILD_CAPACITY.with(|c| c.set(c.get().max(capacity)));
}

#[cfg(not(test))]
fn note_capacity(_: usize) {}

/// Resolves `surface` against its catalogs, building at most `max_nodes` nodes.
///
/// # Errors
///
/// A [`ErrorKind::Validation`] error when the tree would need more than `max_nodes` nodes,
/// naming the first position over the budget; a [`ErrorKind::Recursion`] error when it
/// nests deeper than 50 levels; a [`ErrorKind::Catalog`] error when a schema walk cannot
/// finish.
pub(crate) fn resolve(
    surface: &Surface,
    catalogs: &BTreeMap<String, Arc<Catalog>>,
    max_nodes: usize,
) -> Result<Tree, A2uiError> {
    let mut resolver = Resolver {
        surface,
        catalogs,
        max_nodes,
        built: 0,
        problems: Vec::new(),
        ancestors: Vec::new(),
    };
    let root = if surface.components().contains_key(ROOT_ID) {
        Some(resolver.node(ROOT_ID, "/".to_owned(), String::new(), 0)?)
    } else {
        None
    };
    Ok(Tree {
        root,
        problems: resolver.problems,
    })
}

struct Resolver<'a> {
    surface: &'a Surface,
    catalogs: &'a BTreeMap<String, Arc<Catalog>>,
    max_nodes: usize,
    built: usize,
    problems: Vec<A2uiError>,
    /// The component and scope of every node from the root to the one being built.
    ancestors: Vec<(String, String)>,
}

/// What building one node's properties needs to know about the node.
struct Parent {
    path: String,
    component_id: String,
    data_path: String,
    /// Children so far, by component and scope, for their occurrence numbers.
    seen: BTreeMap<(String, String), usize>,
}

impl Resolver<'_> {
    fn problem(&mut self, kind: ErrorKind, code: &'static str, message: String, path: &str) {
        self.problems.push(
            A2uiError::new(kind, message)
                .with_code(code)
                .with_path(if path.is_empty() { "/" } else { path })
                .with_surface(self.surface.id()),
        );
    }

    fn node(
        &mut self,
        component_id: &str,
        data_path: String,
        path: String,
        occurrence: usize,
    ) -> Result<Node, A2uiError> {
        if self.built >= self.max_nodes {
            let at = if path.is_empty() { "/" } else { &path };
            return Err(A2uiError::new(
                ErrorKind::Validation,
                format!(
                    "The surface resolves to more than {} nodes; resolution stopped at '{at}' after {} nodes",
                    self.max_nodes, self.built
                ),
            )
            .with_path(at)
            .with_surface(self.surface.id()));
        }
        if self.ancestors.len() >= DEFAULT_MAX_DEPTH {
            return Err(A2uiError::new(
                ErrorKind::Recursion,
                format!(
                    "Global recursion limit exceeded: the tree nests deeper than {DEFAULT_MAX_DEPTH} levels at '{path}'"
                ),
            )
            .with_path(path)
            .with_surface(self.surface.id()));
        }
        self.built += 1;
        let mut node = Node {
            instance_id: InstanceId {
                component_id: component_id.to_owned(),
                data_path: data_path.clone(),
                occurrence,
            },
            path,
            component_id: component_id.to_owned(),
            type_name: None,
            data_path,
            state: NodeState::Pending,
            props: BTreeMap::new(),
            metadata: None,
        };
        let Some(stored) = self.surface.components().get(component_id) else {
            return Ok(node);
        };
        node.type_name = Some(stored.type_name().to_owned());
        if self
            .ancestors
            .iter()
            .any(|(id, scope)| id == component_id && *scope == node.data_path)
        {
            node.state = NodeState::Cyclic;
            self.problem(
                ErrorKind::Recursion,
                "CYCLIC_REFERENCE",
                format!(
                    "Component '{component_id}' repeats an ancestor at data path '{}'",
                    node.data_path
                ),
                &node.path,
            );
            return Ok(node);
        }
        node.metadata = stored.metadata().cloned();
        let catalog = self
            .catalogs
            .get(stored.catalog_id())
            .filter(|c| c.has_component(stored.type_name()));
        let Some(catalog) = catalog else {
            node.state = NodeState::UnknownType;
            self.problem(
                ErrorKind::Validation,
                "UNKNOWN_COMPONENT_TYPE",
                format!(
                    "Component '{component_id}' has type '{}', which catalog '{}' does not define",
                    stored.type_name(),
                    stored.catalog_id()
                ),
                &node.path,
            );
            return Ok(node);
        };
        node.state = NodeState::Resolved;
        self.ancestors
            .push((component_id.to_owned(), node.data_path.clone()));
        let props = self.props(catalog, stored, &node);
        self.ancestors.pop();
        node.props = props?;
        Ok(node)
    }

    fn props(
        &mut self,
        catalog: &Catalog,
        stored: &StoredComponent,
        node: &Node,
    ) -> Result<BTreeMap<String, Prop>, A2uiError> {
        let instance = stored.schema_instance();
        let slots = catalog.slots(stored.type_name(), instance)?;
        let mut parent = Parent {
            path: node.path.clone(),
            component_id: node.component_id.clone(),
            data_path: node.data_path.clone(),
            seen: BTreeMap::new(),
        };
        let mut props = BTreeMap::new();
        if let Value::Object(fields) = instance {
            for (key, value) in fields {
                if key == "id" || key == "component" {
                    continue;
                }
                let at = format!("/{}", pointer_token(key));
                let prop = self.prop(&mut parent, value, &at, &slots, false)?;
                props.insert(key.clone(), prop);
            }
        }
        if let Some(accessibility) = stored.accessibility() {
            let slots = accessibility_slots(accessibility)?
                .into_iter()
                .map(|f| Found {
                    path: format!("/@accessibility{}", f.path),
                    slot: f.slot,
                })
                .collect::<Vec<_>>();
            let prop = self.prop(&mut parent, accessibility, "/@accessibility", &slots, false)?;
            props.insert("@accessibility".to_owned(), prop);
        }
        Ok(props)
    }

    fn prop(
        &mut self,
        parent: &mut Parent,
        value: &Value,
        at: &str,
        slots: &[Found],
        in_dynamic: bool,
    ) -> Result<Prop, A2uiError> {
        let slot = slots.iter().find(|f| f.path == at).map(|f| f.slot);
        let has_below = slots.iter().any(|f| is_below(at, &f.path));
        Ok(match slot {
            Some(Slot::Child) => match value {
                Value::String(id) => {
                    let scope = parent.data_path.clone();
                    Prop::Child(Box::new(self.child(parent, id, scope, at)?))
                }
                other => Prop::Value(unescape_keys(other)),
            },
            Some(Slot::ChildList) => Prop::Children(self.children(parent, value, at)?),
            Some(Slot::Action) => Prop::Action(NodeAction {
                action: value.clone(),
                surface_id: self.surface.id().to_owned(),
                component_id: parent.component_id.clone(),
                data_path: parent.data_path.clone(),
            }),
            Some(Slot::Dynamic { boolean }) if !has_below => {
                Prop::Binding(self.binding(value, &parent.data_path, boolean, &parent.path, at))
            }
            Some(Slot::Dynamic { .. }) => self.structure(parent, value, at, slots, true)?,
            None if has_below => self.structure(parent, value, at, slots, in_dynamic)?,
            None if in_dynamic => {
                Prop::Binding(self.binding(value, &parent.data_path, false, &parent.path, at))
            }
            None => Prop::Value(unescape_keys(value)),
        })
    }

    /// An object or list with slots inside: each member resolved on its own. Inside a
    /// dynamic value, members without a slot of their own are dynamic too.
    fn structure(
        &mut self,
        parent: &mut Parent,
        value: &Value,
        at: &str,
        slots: &[Found],
        in_dynamic: bool,
    ) -> Result<Prop, A2uiError> {
        Ok(match value {
            Value::Object(fields) => {
                let mut members = BTreeMap::new();
                for (key, member) in fields {
                    let inner = format!("{at}/{}", pointer_token(key));
                    members.insert(
                        unescape_key(key),
                        self.prop(parent, member, &inner, slots, in_dynamic)?,
                    );
                }
                Prop::Object(members)
            }
            Value::Array(items) => {
                let mut members = Vec::with_capacity(items.len());
                for (i, item) in items.iter().enumerate() {
                    members.push(self.prop(
                        parent,
                        item,
                        &format!("{at}/{i}"),
                        slots,
                        in_dynamic,
                    )?);
                }
                Prop::List(members)
            }
            // Only containers have slots below them; a scalar never reaches here.
            other => Prop::Value(unescape_keys(other)),
        })
    }

    fn binding(
        &mut self,
        value: &Value,
        scope: &str,
        boolean: bool,
        node_path: &str,
        at: &str,
    ) -> Binding {
        let calls = function_calls(value);
        let (resolved, write) = if let Some((call_path, call)) = calls.first() {
            let name = call
                .get("@call")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            self.problem(
                ErrorKind::Expression,
                "EXPRESSION_ERROR",
                format!("Function '{name}' is not evaluated: meolli validates function calls but does not run them"),
                &format!("{node_path}{at}{call_path}"),
            );
            (Value::Null, None)
        } else {
            let write = match value {
                // Validation admits `@path` only as the binding's single key.
                Value::Object(fields) => fields
                    .get("@path")
                    .and_then(Value::as_str)
                    .map(|p| resolve_path(p, scope)),
                _ => None,
            };
            (
                resolve_value(value, self.surface.data_model(), scope),
                write,
            )
        };
        let value = if boolean {
            Value::Bool(coerce_boolean(&resolved))
        } else {
            resolved
        };
        Binding { value, write }
    }

    fn child(
        &mut self,
        parent: &mut Parent,
        component_id: &str,
        data_path: String,
        at: &str,
    ) -> Result<Node, A2uiError> {
        let count = parent
            .seen
            .entry((component_id.to_owned(), data_path.clone()))
            .or_insert(0);
        let occurrence = *count;
        *count += 1;
        let path = format!("{}{at}", parent.path);
        self.node(component_id, data_path, path, occurrence)
    }

    fn children(
        &mut self,
        parent: &mut Parent,
        value: &Value,
        at: &str,
    ) -> Result<Vec<Node>, A2uiError> {
        match value {
            Value::Array(ids) => {
                let mut nodes = Vec::new();
                for (i, id) in ids.iter().enumerate() {
                    if let Value::String(id) = id {
                        let scope = parent.data_path.clone();
                        nodes.push(self.child(parent, id, scope, &format!("{at}/{i}"))?);
                    }
                }
                Ok(nodes)
            }
            Value::Object(template) => self.expand(parent, template, at),
            _ => Ok(Vec::new()),
        }
    }

    /// One child per item of the template's data array, read one at a time so expansion
    /// stops at the first item over the node budget.
    fn expand(
        &mut self,
        parent: &mut Parent,
        template: &Map<String, Value>,
        at: &str,
    ) -> Result<Vec<Node>, A2uiError> {
        let (Some(Value::String(component_id)), Some(Value::String(path))) =
            (template.get("componentId"), template.get("path"))
        else {
            return Ok(Vec::new());
        };
        let base = resolve_path(path, &parent.data_path);
        let Ok(Some(Value::Array(items))) = self.surface.data_model().get(&base) else {
            return Ok(Vec::new());
        };
        let remaining = self.max_nodes.saturating_sub(self.built);
        let mut nodes = Vec::with_capacity(items.len().min(remaining));
        note_capacity(nodes.capacity());
        for (i, _) in items.iter().enumerate() {
            note_read();
            let scope = if base == "/" {
                format!("/{i}")
            } else {
                format!("{base}/{i}")
            };
            nodes.push(self.child(parent, component_id, scope, &format!("{at}/{i}"))?);
        }
        Ok(nodes)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::{CatalogOptions, MessageProcessor};

    fn catalog() -> Catalog {
        let common = |name: &str| json!({"$ref": format!("common_types.json#/$defs/{name}")});
        let component = |name: &str, props: Value| {
            let mut properties = json!({"component": {"const": name}});
            properties
                .as_object_mut()
                .unwrap()
                .extend(props.as_object().unwrap().clone());
            json!({"type": "object", "properties": properties})
        };
        Catalog::from_json(
            &json!({
                "catalogId": "c",
                "protocolVersion": "1.0",
                "components": {
                    "Column": component("Column", json!({"children": common("ChildList")})),
                    "Card": component("Card", json!({"child": common("Child")})),
                    "Text": component("Text", json!({"text": common("DynamicString"), "style": {"type": "object"}})),
                    "Button": component("Button", json!({"child": common("Child"), "action": common("Action")})),
                    "Check": component("Check", json!({"value": common("DynamicBoolean")})),
                    "Mixed": component("Mixed", json!({"p": {"allOf": [
                        common("DynamicValue"),
                        {"type": "object", "properties": {"child": common("ComponentId")}}
                    ]}}))
                }
            }),
            &CatalogOptions::default(),
        )
        .unwrap()
    }

    fn processor(components: &Value, data: &Value) -> MessageProcessor {
        let mut p = MessageProcessor::new(vec![catalog()], None).unwrap();
        p.process(&json!({"version": "1.0", "createSurface": {
            "surfaceId": "s", "catalogId": "c", "dataModel": data, "components": components
        }}))
        .unwrap();
        p
    }

    fn tree(p: &MessageProcessor) -> Tree {
        p.view("s").unwrap().resolve(400).unwrap()
    }

    fn children(node: &Node, key: &str) -> Vec<Node> {
        match node.props.get(key) {
            Some(Prop::Children(nodes)) => nodes.clone(),
            other => panic!("{key} is not a child list: {other:?}"),
        }
    }

    fn child(node: &Node, key: &str) -> Node {
        match node.props.get(key) {
            Some(Prop::Child(node)) => (**node).clone(),
            other => panic!("{key} is not a child: {other:?}"),
        }
    }

    fn binding(node: &Node, key: &str) -> Binding {
        match node.props.get(key) {
            Some(Prop::Binding(b)) => b.clone(),
            other => panic!("{key} is not a binding: {other:?}"),
        }
    }

    #[test]
    fn templates_scope_their_items_and_bindings_write_there() {
        let p = processor(
            &json!([
                {"id": "root", "component": "Column", "children": {"componentId": "item", "path": "/people"}},
                {"id": "item", "component": "Text", "text": {"@path": "name"}}
            ]),
            &json!({"people": [{"name": "Ada"}, {"name": "Lin"}]}),
        );
        let root = tree(&p).root.unwrap();
        assert_eq!((root.path.as_str(), root.data_path.as_str()), ("", "/"));
        let items = children(&root, "children");
        let seen: Vec<_> = items
            .iter()
            .map(|n| (n.path.as_str(), n.data_path.as_str(), binding(n, "text")))
            .collect();
        assert_eq!(
            seen,
            [
                (
                    "/children/0",
                    "/people/0",
                    Binding {
                        value: json!("Ada"),
                        write: Some("/people/0/name".to_owned())
                    }
                ),
                (
                    "/children/1",
                    "/people/1",
                    Binding {
                        value: json!("Lin"),
                        write: Some("/people/1/name".to_owned())
                    }
                ),
            ]
        );
        assert_ne!(items[0].instance_id, items[1].instance_id);
    }

    #[test]
    fn index_tokens_join_root_and_empty_key_arrays() {
        let text = json!({"id": "item", "component": "Text", "text": {"@path": "name"}});
        let mut p = processor(
            &json!([{"id": "root", "component": "Column", "children": {"componentId": "item", "path": "/"}}, text]),
            &json!({}),
        );
        p.process(&json!({"version": "1.0", "updateDataModel": {"surfaceId": "s", "path": "/", "value": [{"name": "A"}]}}))
            .unwrap();
        let item = children(&tree(&p).root.unwrap(), "children").remove(0);
        assert_eq!(item.data_path, "/0");
        assert_eq!(binding(&item, "text").write.as_deref(), Some("/0/name"));
        let p = processor(
            &json!([{"id": "root", "component": "Column", "children": {"componentId": "item", "path": "/lists/"}}, text]),
            &json!({"lists": {"": [{"name": "B"}]}}),
        );
        let item = children(&tree(&p).root.unwrap(), "children").remove(0);
        assert_eq!(item.data_path, "/lists//0");
        let text = binding(&item, "text");
        assert_eq!(
            (text.value, text.write.as_deref()),
            (json!("B"), Some("/lists//0/name"))
        );
    }

    #[test]
    fn sibling_ids_count_repeats_and_follow_components() {
        let leaves = json!([{"id": "a", "component": "Text", "text": "A"}, {"id": "b", "component": "Text", "text": "B"}]);
        let mut components =
            vec![json!({"id": "root", "component": "Column", "children": ["a", "b", "a"]})];
        components.extend(leaves.as_array().unwrap().clone());
        let mut p = processor(&Value::Array(components), &json!({}));
        let ids = |p: &MessageProcessor| {
            children(&tree(p).root.unwrap(), "children")
                .into_iter()
                .map(|n| (n.component_id, n.instance_id.occurrence, n.path))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            ids(&p),
            [
                ("a".to_owned(), 0, "/children/0".to_owned()),
                ("b".to_owned(), 0, "/children/1".to_owned()),
                ("a".to_owned(), 1, "/children/2".to_owned()),
            ]
        );
        p.process(
            &json!({"version": "1.0", "updateComponents": {"surfaceId": "s", "components": [
                {"id": "root", "component": "Column", "children": ["b", "a"]}
            ]}}),
        )
        .unwrap();
        assert_eq!(
            ids(&p),
            [
                ("b".to_owned(), 0, "/children/0".to_owned()),
                ("a".to_owned(), 0, "/children/1".to_owned())
            ]
        );
    }

    #[test]
    fn shared_children_share_ids_but_not_paths() {
        let p = processor(
            &json!([
                {"id": "root", "component": "Column", "children": ["left", "right"]},
                {"id": "left", "component": "Card", "child": "shared"},
                {"id": "right", "component": "Card", "child": "shared"},
                {"id": "shared", "component": "Text", "text": "hi"}
            ]),
            &json!({}),
        );
        let [left, right] =
            <[Node; 2]>::try_from(children(&tree(&p).root.unwrap(), "children")).unwrap();
        let (a, b) = (child(&left, "child"), child(&right, "child"));
        assert_eq!(a.instance_id, b.instance_id);
        assert_eq!(
            (a.path.as_str(), b.path.as_str()),
            ("/children/0/child", "/children/1/child")
        );
    }

    #[test]
    fn placeholders_stand_in_and_report() {
        let p = processor(
            &json!([
                {"id": "root", "component": "Column", "children": ["missing", "odd", "loop"]},
                {"id": "odd", "component": "Widget", "label": "x", "@metadata": {"extensions": {"k": 1}}},
                {"id": "loop", "component": "Card", "child": "root"}
            ]),
            &json!({}),
        );
        let resolved = tree(&p);
        let nodes = children(resolved.root.as_ref().unwrap(), "children");
        let states: Vec<_> = nodes
            .iter()
            .map(|n| (n.state, n.type_name.clone(), n.props.len()))
            .collect();
        assert_eq!(
            states,
            [
                (NodeState::Pending, None, 0),
                (NodeState::UnknownType, Some("Widget".to_owned()), 0),
                (NodeState::Resolved, Some("Card".to_owned()), 1),
            ]
        );
        assert_eq!(nodes[1].metadata, Some(json!({"extensions": {"k": 1}})));
        let cyclic = child(&nodes[2], "child");
        assert_eq!(
            (cyclic.state, cyclic.metadata.as_ref()),
            (NodeState::Cyclic, None)
        );
        let codes: Vec<_> = resolved
            .problems
            .iter()
            .map(|e| (e.code(), e.surface_id()))
            .collect();
        assert_eq!(
            codes,
            [
                ("UNKNOWN_COMPONENT_TYPE", Some("s")),
                ("CYCLIC_REFERENCE", Some("s"))
            ]
        );
    }

    #[test]
    fn accessibility_and_literal_keys_resolve() {
        let p = processor(
            &json!([{"id": "root", "component": "Text", "text": {"@path": "/raw"},
                "style": {"@@type": "custom"},
                "@accessibility": {"label": "Hi", "hidden": {"@path": "/h"}}}]),
            &json!({"h": "TRUE", "raw": {"@@x": 1}}),
        );
        let root = tree(&p).root.unwrap();
        assert_eq!(
            root.props.get("style"),
            Some(&Prop::Value(json!({"@type": "custom"})))
        );
        assert_eq!(binding(&root, "text").value, json!({"@@x": 1}));
        let Some(Prop::Object(accessibility)) = root.props.get("@accessibility") else {
            panic!("no accessibility");
        };
        assert_eq!(
            accessibility.get("hidden"),
            Some(&Prop::Binding(Binding {
                value: json!(true),
                write: Some("/h".to_owned())
            }))
        );
        assert_eq!(
            accessibility.get("label"),
            Some(&Prop::Binding(Binding {
                value: json!("Hi"),
                write: None
            }))
        );
    }

    #[test]
    fn dynamic_booleans_coerce_by_the_spec_table() {
        let cases = [
            (json!("True"), true),
            (json!("FALSE"), false),
            (json!("hello"), false),
            (json!(""), false),
            (json!(-3), true),
            (json!(0), false),
            (json!(null), false),
            (json!({"valid": false, "message": "No"}), false),
            (json!({"valid": true}), true),
            (json!({"other": 1}), false),
            (json!([1]), false),
        ];
        for (flag, expected) in cases {
            let p = processor(
                &json!([{"id": "root", "component": "Check", "value": {"@path": "/flag"}}]),
                &json!({"flag": flag.clone()}),
            );
            assert_eq!(
                binding(&tree(&p).root.unwrap(), "value").value,
                json!(expected),
                "{flag}"
            );
        }
    }

    #[test]
    fn function_calls_are_reported_not_run() {
        let p = processor(
            &json!([{"id": "root", "component": "Column", "children": ["t", "c"]},
                {"id": "t", "component": "Text", "text": {"@call": "upper", "args": {"v": "x"}}},
                {"id": "c", "component": "Check", "value": {"@call": "isOn"}}]),
            &json!({}),
        );
        let resolved = tree(&p);
        let nodes = children(resolved.root.as_ref().unwrap(), "children");
        assert_eq!(
            binding(&nodes[0], "text"),
            Binding {
                value: Value::Null,
                write: None
            }
        );
        assert_eq!(binding(&nodes[1], "value").value, json!(false));
        let codes: Vec<_> = resolved
            .problems
            .iter()
            .map(|e| (e.code(), e.surface_id()))
            .collect();
        assert_eq!(
            codes,
            [
                ("EXPRESSION_ERROR", Some("s")),
                ("EXPRESSION_ERROR", Some("s"))
            ]
        );
    }

    #[test]
    fn a_dynamic_value_keeps_the_children_inside_it() {
        let p = processor(
            &json!([{"id": "root", "component": "Mixed", "p": {"child": "leaf", "label": {"@path": "/t"}}},
                {"id": "leaf", "component": "Text", "text": "x"}]),
            &json!({"t": "label"}),
        );
        let root = tree(&p).root.unwrap();
        let Some(Prop::Object(p)) = root.props.get("p") else {
            panic!("p is not structural")
        };
        assert!(matches!(p.get("child"), Some(Prop::Child(n)) if n.component_id == "leaf"));
        assert_eq!(
            p.get("label"),
            Some(&Prop::Binding(Binding {
                value: json!("label"),
                write: Some("/t".to_owned())
            }))
        );
    }

    fn wide(items: usize) -> MessageProcessor {
        let mut p = processor(
            &json!([{"id": "root", "component": "Column", "children": {"componentId": "item", "path": "/rows"}},
                {"id": "item", "component": "Text", "text": "x"}]),
            &json!({}),
        );
        p.process(&json!({"version": "1.0", "updateDataModel": {"surfaceId": "s", "path": "/rows", "value": vec![0; items]}}))
            .unwrap();
        p
    }

    #[test]
    fn expansion_stops_at_the_first_node_over_the_budget() {
        TEMPLATE_READS.with(|c| c.set(0));
        CHILD_CAPACITY.with(|c| c.set(0));
        let e = wide(10_000).view("s").unwrap().resolve(400).unwrap_err();
        assert_eq!(e.code(), "VALIDATION_FAILED");
        assert_eq!(e.path(), Some("/children/399"));
        assert!(e.message().contains("after 400 nodes"), "{}", e.message());
        assert!(TEMPLATE_READS.with(std::cell::Cell::get) <= 400);
        assert!(CHILD_CAPACITY.with(std::cell::Cell::get) <= 400);
        let fits = wide(399).view("s").unwrap().resolve(400).unwrap();
        assert_eq!(children(&fits.root.unwrap(), "children").len(), 399);
    }

    #[test]
    fn nesting_past_the_depth_limit_fails() {
        let mut components = vec![json!({"id": "root", "component": "Card", "child": "c1"})];
        for i in 1..=DEFAULT_MAX_DEPTH {
            components.push(
                json!({"id": format!("c{i}"), "component": "Card", "child": format!("c{}", i + 1)}),
            );
        }
        let p = processor(&Value::Array(components), &json!({}));
        let e = p.view("s").unwrap().resolve(400).unwrap_err();
        assert_eq!(e.kind(), ErrorKind::Recursion);
    }
}
