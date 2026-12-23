//! The Discord check the core runs before it commits a surface change: meolli's budgets,
//! the slot rules and limits of `docs/discord/catalog.md` and the content policy of
//! `docs/discord/renderer.md`, reported as `VALIDATION_FAILED` with a path into the
//! refused message.

use std::collections::BTreeMap;

use meolli_a2ui::{
    A2uiError, Cause, ErrorKind, InstanceId, MessageProcessor, Node, NodeState, PreCommit, Prop,
    Refusal, SurfaceView, Tree,
};
use serde_json::Value;

use crate::files::{MAX_FILES, shown_files};
use crate::render::{
    RenderContext, SendMarker, WRAPPERS, emit_message, emit_modal, find, is_resolved,
};
use crate::rules::{Finding, check_literal_node, check_tree, text_length};
use crate::shown::{Paged, is_wrapper, shown, turned};
use crate::{MAX_NODES, VALIDATION, catalog};

/// The most component definitions a surface may hold, orphans included.
pub const MAX_COMPONENTS: usize = 200;
/// The largest encoded data model a surface may hold.
pub const MAX_DATA_MODEL_BYTES: usize = 32 * 1024;
/// The largest serialized action body: the action message plus its data-model block.
pub const MAX_ACTION_BYTES: usize = 60 * 1024;
/// The most components Discord shows in one message.
const MAX_EMITTED: usize = 40;
/// The most Text Display characters in one message or one modal.
pub(crate) const MAX_TEXT: usize = 4000;

/// The renderer's pre-commit check. A refusal carries every finding in tree order.
#[derive(Debug, Clone, Copy, Default)]
pub struct DiscordCheck;

/// A processor with the Discord catalog, the renderer's validation settings and the
/// Discord check.
///
/// # Panics
///
/// Never: the processor starts empty, so its one catalog cannot clash with another.
#[must_use]
pub fn processor() -> MessageProcessor<DiscordCheck> {
    MessageProcessor::new(vec![catalog()], Some(VALIDATION))
        .expect("one catalog in an empty processor")
        .with_pre_commit(DiscordCheck)
}

/// Refuses an action whose serialized message plus data-model block is over
/// [`MAX_ACTION_BYTES`].
///
/// An oversized action could then never pass pager's body limit after the person was
/// told it worked (`docs/discord/renderer.md`, "Size budgets").
///
/// # Errors
///
/// A [`ErrorKind::Validation`] error naming the limit.
pub fn check_action(action: &Value, data_model: Option<&Value>) -> Result<(), A2uiError> {
    let size = encoded_len(action) + data_model.map_or(0, encoded_len);
    if size > MAX_ACTION_BYTES {
        return Err(refused(format!(
            "The action and its data model take {size} bytes, over the {MAX_ACTION_BYTES}-byte limit"
        )));
    }
    Ok(())
}

/// Refuses limits already exceeded by component definitions on an unseen surface.
///
/// # Errors
///
/// A validation error for a violation that needs no data model or earlier components.
pub fn check_partial_components(components: &[&Value]) -> Result<(), A2uiError> {
    if components.len() > MAX_COMPONENTS {
        return Err(refused(format!(
            "A surface holds at most {MAX_COMPONENTS} components, orphans included"
        ))
        .with_path("/components"));
    }
    let local: BTreeMap<_, _> = components
        .iter()
        .filter_map(|c| c["id"].as_str().map(|id| (id, *c)))
        .collect();
    for (index, component) in components.iter().enumerate() {
        let kind = component["component"].as_str().unwrap_or_default();
        let path = format!("/components/{index}");
        if kind == "TextDisplay"
            && component["content"]
                .as_str()
                .is_some_and(|s| text_length(s) > MAX_TEXT)
        {
            return Err(
                refused(format!("Text displays hold at most {MAX_TEXT} characters"))
                    .with_path(format!("{path}/content")),
            );
        }
        let mut node = literal_node(component, &path);
        let complete = match kind {
            "Message" => literal_children(component, "children", 1, usize::MAX, &local, &mut node)?,
            "ActionRow" => literal_children(component, "children", 1, 5, &local, &mut node)?,
            "Collapsible" => literal_children(component, "children", 1, 10, &local, &mut node)?,
            "CollapsibleItem" => {
                literal_children(component, "children", 1, usize::MAX, &local, &mut node)?
            }
            "OverflowMenu" => literal_children(component, "children", 1, 8, &local, &mut node)?,
            "Section" => {
                let children = literal_children(component, "children", 1, 3, &local, &mut node)?;
                literal_child(component, "accessory", &local, &mut node) && children
            }
            "Modal" => {
                let children = literal_children(component, "content", 1, 5, &local, &mut node)?;
                literal_child(component, "trigger", &local, &mut node) && children
            }
            "WebView" => literal_child(component, "trigger", &local, &mut node),
            _ => true,
        };
        if complete
            && !uses_model(component)
            && let Some(first) = check_literal_node(&node).into_iter().next()
        {
            return Err(refused(first.message).with_path(format!("{path}{}", first.pointer)));
        }
    }
    Ok(())
}

/// Refuses a partial update that alone exceeds the whole data-model budget.
///
/// # Errors
///
/// A validation error when the encoded value exceeds the surface budget.
pub fn check_partial_data(value: &Value) -> Result<(), A2uiError> {
    let length = encoded_len(value);
    if length > MAX_DATA_MODEL_BYTES {
        return Err(refused(format!("The data model takes at least {length} bytes, over the {MAX_DATA_MODEL_BYTES}-byte limit"))
            .with_path("/value"));
    }
    Ok(())
}

fn literal_node(component: &Value, path: &str) -> Node {
    let id = component["id"].as_str().unwrap_or_default().to_owned();
    let props = component
        .as_object()
        .into_iter()
        .flatten()
        .map(|(name, value)| (name.clone(), Prop::Value(value.clone())))
        .collect();
    Node {
        instance_id: InstanceId {
            component_id: id.clone(),
            data_path: String::new(),
            occurrence: 0,
        },
        path: path.to_owned(),
        component_id: id,
        type_name: component["component"].as_str().map(str::to_owned),
        data_path: String::new(),
        state: NodeState::Resolved,
        props,
        metadata: None,
    }
}

/// Puts the children in `node` when the part alone settles them. One that is not in the part,
/// or a `Show` or `Pages`, may stand for any number of others.
fn literal_children(
    component: &Value,
    key: &str,
    minimum: usize,
    maximum: usize,
    local: &BTreeMap<&str, &Value>,
    node: &mut Node,
) -> Result<bool, A2uiError> {
    let Some(ids) = component[key].as_array() else {
        return Ok(false);
    };
    let known: Vec<_> = ids.iter().filter_map(|id| settled(id, local)).collect();
    if ids.len() < minimum || known.len() > maximum {
        return Err(refused(format!(
            "Invalid count of {key} for {}",
            component["component"]
        ))
        .with_path(format!("{}/{key}", node.path)));
    }
    let complete = known.len() == ids.len();
    if complete {
        node.props.insert(key.to_owned(), Prop::Children(known));
    }
    Ok(complete)
}

/// The child as the part defines it, or None when more than the part decides what it shows.
fn settled(id: &Value, local: &BTreeMap<&str, &Value>) -> Option<Node> {
    let child = literal_node(local.get(id.as_str()?)?, "");
    (!is_wrapper(&child)).then_some(child)
}

fn literal_child(
    component: &Value,
    key: &str,
    local: &BTreeMap<&str, &Value>,
    node: &mut Node,
) -> bool {
    let Some(child) = settled(&component[key], local) else {
        return false;
    };
    node.props
        .insert(key.to_owned(), Prop::Child(Box::new(child)));
    true
}

fn uses_model(value: &Value) -> bool {
    match value {
        Value::Object(fields) => {
            fields.contains_key("@path")
                || fields.contains_key("@call")
                || fields.values().any(uses_model)
        }
        Value::Array(items) => items.iter().any(uses_model),
        _ => false,
    }
}

impl PreCommit for DiscordCheck {
    fn check(&self, candidate: &SurfaceView<'_>) -> Result<(), Refusal> {
        let cause = candidate.cause();
        let surface = candidate.surface();
        if surface.components().len() > MAX_COMPONENTS {
            return Err(refused(format!(
                "A surface holds at most {MAX_COMPONENTS} components, orphans included"
            ))
            .with_path("/components")
            .into());
        }
        let data = encoded_len(surface.data_model().root());
        if data > MAX_DATA_MODEL_BYTES {
            let path = if matches!(cause, Some(Cause::CreateSurface { .. })) {
                "/dataModel"
            } else {
                "/value"
            };
            return Err(refused(format!(
                "The data model takes {data} bytes, over the {MAX_DATA_MODEL_BYTES}-byte limit"
            ))
            .with_path(path)
            .into());
        }
        let tree = candidate
            .resolve(MAX_NODES)
            .map_err(|e| e.with_path(cause_path(cause)))?;
        let Some(root) = tree.root.as_ref().filter(|r| is_resolved(r, "Message")) else {
            return Ok(());
        };
        let locator = Locator::new(cause, root);
        let mut findings = check_tree(root, surface.send_data_model());
        let current = emitted_limits(&shown(&tree), &locator);
        if current.is_empty() {
            other_pages(&tree, root, &mut |tree| {
                findings.extend(emitted_limits(tree, &locator));
            });
        }
        findings.extend(current);
        let mut errors = findings
            .into_iter()
            .map(|f| refused(f.message).with_path(locator.path(&f.node_path, &f.pointer)));
        match errors.next() {
            None => Ok(()),
            Some(first) => Err(errors.fold(Refusal::from(first), Refusal::with)),
        }
    }
}

fn refused(message: String) -> A2uiError {
    A2uiError::new(ErrorKind::Validation, message)
}

fn encoded_len(value: &Value) -> usize {
    value.to_string().len()
}

/// The path of a refusal that no component names: the message's components, or the data
/// change that caused it.
fn cause_path(cause: Option<Cause<'_>>) -> &'static str {
    match cause {
        Some(Cause::UpdateDataModel | Cause::Write) => "/value",
        _ => "/components",
    }
}

/// The 40-component limit of the message and the Text Display totals of the message and
/// of each modal, counted on what the renderer emits for a tree from [`shown`].
fn emitted_limits(tree: &Tree, locator: &Locator<'_>) -> Vec<Finding> {
    let mut findings = Vec::new();
    let context = RenderContext {
        marker: SendMarker::new(1).expect("1 is a valid marker"),
        revision: 0,
    };
    let Some((message, origins)) = emit_message(tree, &context) else {
        return findings;
    };
    let emitted = preorder(&message.body);
    if emitted.len() > MAX_EMITTED {
        let crossing = &origins[MAX_EMITTED];
        let node_path = if locator.names(crossing) {
            crossing.clone()
        } else {
            origins[..MAX_EMITTED]
                .iter()
                .rev()
                .find(|o| locator.names(o))
                .cloned()
                .unwrap_or_default()
        };
        findings.push(Finding::new(
            node_path,
            "",
            format!("A message shows at most {MAX_EMITTED} components"),
        ));
    }
    if shown_files(&message.body).len() > MAX_FILES {
        let last = emitted.iter().zip(&origins).rfind(|(component, origin)| {
            !shown_files(component).is_empty() && locator.names(origin)
        });
        findings.push(Finding::new(
            last.map_or_default(|(_, origin)| origin.clone()),
            "",
            format!("A message shows at most {MAX_FILES} attached files"),
        ));
    }
    findings.extend(text_total(&emitted, &origins, locator, "message"));
    let mut modals = Vec::new();
    if let Some(root) = &tree.root {
        modal_paths(root, &mut modals);
    }
    for path in modals {
        if let Some((modal, origins)) = emit_modal(tree, &path, "check") {
            findings.extend(text_total(
                &preorder(&modal.body),
                &origins,
                locator,
                "modal",
            ));
        }
    }
    findings
}

/// A finding when the Text Display content of `emitted` passes [`MAX_TEXT`] characters,
/// at the text display that crossed it, or failing that at the last one before it the
/// message names.
fn text_total(
    emitted: &[&Value],
    origins: &[String],
    locator: &Locator<'_>,
    container: &str,
) -> Option<Finding> {
    let mut total = 0;
    let mut texts = Vec::new();
    for (component, origin) in emitted.iter().zip(origins) {
        let Some(content) = component.get("content").and_then(Value::as_str) else {
            continue;
        };
        texts.push(origin);
        total += text_length(content);
        if total <= MAX_TEXT {
            continue;
        }
        let node_path = if locator.names(origin) {
            origin.clone()
        } else {
            texts
                .iter()
                .rev()
                .find(|o| locator.in_message(o))
                .map_or_else(String::new, |o| (*o).clone())
        };
        return Some(Finding::new(
            node_path,
            "/content",
            format!("Text displays in a {container} hold at most {MAX_TEXT} characters in total"),
        ));
    }
    None
}

/// The components of a body in emission order.
fn preorder(body: &Value) -> Vec<&Value> {
    fn walk<'a>(component: &'a Value, out: &mut Vec<&'a Value>) {
        out.push(component);
        for key in WRAPPERS {
            let entries = component.get(key).and_then(Value::as_array);
            for entry in entries.into_iter().flatten() {
                let inner = entry.get("components").and_then(Value::as_array);
                inner.into_iter().flatten().for_each(|c| walk(c, out));
            }
        }
        if let Some(children) = component.get("components").and_then(Value::as_array) {
            for c in children {
                walk(c, out);
            }
        }
        for key in ["accessory", "component"] {
            if let Some(child) = component.get(key) {
                walk(child, out);
            }
        }
    }
    let mut out = Vec::new();
    if let Some(components) = body.get("components").and_then(Value::as_array) {
        for c in components {
            walk(c, &mut out);
        }
    }
    out
}

/// The surface as each press of a page button would show it, for every `Pages` a person sees
/// or could see.
fn other_pages(tree: &Tree, node: &Node, check: &mut impl FnMut(&Tree)) {
    if is_resolved(node, "Pages") {
        let paged = Paged::of(node);
        for page in (1..=paged.count()).filter(|page| *page != paged.page()) {
            check(&turned(tree, &node.path, page));
        }
    }
    for prop in node.props.values() {
        match prop {
            Prop::Child(child) => other_pages(tree, child, check),
            Prop::Children(children) => {
                for child in children {
                    other_pages(tree, child, check);
                }
            }
            _ => {}
        }
    }
}

fn modal_paths(node: &Node, out: &mut Vec<String>) {
    if is_resolved(node, "Modal") {
        out.push(node.path.clone());
    }
    for prop in node.props.values() {
        match prop {
            Prop::Child(child) => modal_paths(child, out),
            Prop::Children(children) => children.iter().for_each(|c| modal_paths(c, out)),
            _ => {}
        }
    }
}

/// Points findings into the refused message (`docs/discord/catalog.md`, "Error
/// reporting").
struct Locator<'a> {
    cause: Option<Cause<'a>>,
    root: &'a Node,
    batch: BTreeMap<&'a str, usize>,
}

impl<'a> Locator<'a> {
    fn new(cause: Option<Cause<'a>>, root: &'a Node) -> Self {
        let components = match cause {
            Some(Cause::CreateSurface { components } | Cause::UpdateComponents { components }) => {
                components
            }
            _ => &[],
        };
        let batch = components
            .iter()
            .enumerate()
            .filter_map(|(i, c)| c.get("id").and_then(Value::as_str).map(|id| (id, i)))
            .collect();
        Self { cause, root, batch }
    }

    /// The path of a finding at `pointer` inside the component of the node at
    /// `node_path`.
    fn path(&self, node_path: &str, pointer: &str) -> String {
        if matches!(self.cause, Some(Cause::UpdateDataModel | Cause::Write)) {
            return "/value".to_owned();
        }
        self.named(node_path, pointer)
            .unwrap_or_else(|| "/components".to_owned())
    }

    /// Whether the message names the node at `node_path`, itself or through an ancestor.
    fn names(&self, node_path: &str) -> bool {
        self.named(node_path, "").is_some()
    }

    /// Whether the node at `node_path` is a component of the message.
    fn in_message(&self, node_path: &str) -> bool {
        self.node(node_path)
            .is_some_and(|n| self.batch.contains_key(n.component_id.as_str()))
    }

    fn node(&self, node_path: &str) -> Option<&'a Node> {
        find(self.root, node_path)
    }

    /// `/components/<i><pointer>` for a component of the message; for one outside it, its
    /// nearest ancestor in the message at the property the node is reached through.
    fn named(&self, node_path: &str, pointer: &str) -> Option<String> {
        let node = self.node(node_path)?;
        if let Some(i) = self.batch.get(node.component_id.as_str()) {
            return Some(format!("/components/{i}{pointer}"));
        }
        let mut best = None;
        let mut current = self.root;
        while current.path != node_path {
            if let Some(i) = self.batch.get(current.component_id.as_str()) {
                best = Some((*i, current.path.len()));
            }
            current = child_towards(current, node_path)?;
        }
        best.map(|(i, at)| {
            let slot = node_path[at..].split('/').nth(1).unwrap_or_default();
            format!("/components/{i}/{slot}")
        })
    }
}

/// The child of `node` on the way to the node at `path`.
fn child_towards<'n>(node: &'n Node, path: &str) -> Option<&'n Node> {
    let below = |child: &&Node| {
        path == child.path
            || path
                .strip_prefix(child.path.as_str())
                .is_some_and(|rest| rest.starts_with('/'))
    };
    node.props.values().find_map(|prop| match prop {
        Prop::Child(child) => Some(child.as_ref()).filter(below),
        Prop::Children(children) => children.iter().find(below),
        _ => None,
    })
}
