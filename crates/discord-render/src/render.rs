//! A resolved surface as Discord JSON: one Components V2 message body, a modal body for a
//! `Modal` when its trigger is clicked, and the controls a click can name
//! (`docs/discord/renderer.md`, "Conversion rules").
//!
//! Rendering reads the resolved tree only and keeps no state; the caller stores the body,
//! the controls and the revision with the surface.

use std::num::NonZeroU32;

use meolli_a2ui::{InstanceId, Node, NodeState, Prop, Tree};
use serde_json::{Map, Value, json};

use crate::component::{BUTTON, LINK_STYLE, MENU_ITEM, MENU_LINK_STYLE, SELECTS};
use crate::shown::shown;

/// `IS_COMPONENTS_V2`, the flag of a message made only of components
/// (`resources/message.mdx:161` in the Discord source).
const IS_COMPONENTS_V2: u64 = 1 << 15;

/// The fields whose entries hold components without being one: a collapsible's items and an
/// overflow menu's groups.
pub(crate) const WRAPPERS: [&str; 2] = ["items", "groups"];

/// The largest send marker: markers are nonzero 31-bit integers.
const MAX_MARKER: u32 = (1 << 31) - 1;

/// The `id` of a message's first component, taken from a persisted counter that is never
/// reused, so a message can be found again after an interrupted send
/// (`docs/discord/connection.md`, "Idempotent sends").
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SendMarker(NonZeroU32);

impl SendMarker {
    /// A marker of `value`, or `None` unless `value` is in `1..=2^31-1`.
    #[must_use]
    pub fn new(value: u32) -> Option<Self> {
        if value > MAX_MARKER {
            return None;
        }
        NonZeroU32::new(value).map(Self)
    }

    /// The marker's value.
    #[must_use]
    pub fn get(self) -> u32 {
        self.0.get()
    }
}

/// What rendering a message needs besides the tree.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RenderContext {
    /// The message's send marker, kept for the life of the message.
    pub marker: SendMarker,
    /// The surface's render revision, which grows with every accepted change to the
    /// surface, its components or its data.
    pub revision: u64,
}

/// A rendered component a person can operate, and the node a click on it acts on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Control {
    /// The component's `custom_id`.
    pub custom_id: String,
    /// The node's path in the tree it was rendered from. For a modal's trigger it is
    /// the `Modal`'s path, because a click opens that modal.
    pub path: String,
    /// The node's instance ID.
    pub instance_id: InstanceId,
}

/// A surface rendered as one message.
#[derive(Debug, Clone, PartialEq)]
pub struct Rendered {
    /// The body of a message create or edit, and the data of callback types 4 and 7.
    pub body: Value,
    /// One entry per `custom_id` in the body.
    pub controls: Vec<Control>,
}

/// A `Modal` rendered as the data of callback type 9.
#[derive(Debug, Clone, PartialEq)]
pub struct RenderedModal {
    /// `custom_id`, `title` and `components`.
    pub body: Value,
    /// One entry per input in the modal.
    pub inputs: Vec<Control>,
}

/// `tree` as one Components V2 message, with mentions disabled.
///
/// `None` when the tree has no root or its root is not a resolved `Message`: nothing is
/// posted. A `Message` that emits no component gives an empty `components` array, which
/// the Discord check refuses before commit, so a committed surface always renders a first
/// component carrying the marker.
///
/// Components are numbered in preorder: the first gets the marker, the others 1, 2, …
/// skipping the marker's value. A button or menu item that is no link, or a select, gets the `custom_id`
/// `<marker>.<revision>.<id>`, unique across messages and revisions.
#[must_use]
pub fn render_message(tree: &Tree, context: &RenderContext) -> Option<Rendered> {
    emit_message(&shown(tree), context).map(|(rendered, _)| rendered)
}

/// [`render_message`] of a tree from [`shown`], together with the tree path of the node behind each emitted
/// component, in emission order (preorder over items, groups and `components`, then
/// `accessory` or `component`), so the Discord check can attribute message-wide limits.
pub(crate) fn emit_message(
    tree: &Tree,
    context: &RenderContext,
) -> Option<(Rendered, Vec<String>)> {
    let root = tree
        .root
        .as_ref()
        .filter(|root| is_resolved(root, "Message"))?;
    let mut emitter = Emitter::new(Place::Message(*context));
    let components = emitter.children(root, "children");
    let rendered = Rendered {
        body: json!({
            "flags": IS_COMPONENTS_V2,
            "allowed_mentions": {"parse": []},
            "components": components,
        }),
        controls: emitter.controls,
    };
    Some((rendered, emitter.origins))
}

/// The `Modal` at `modal_path` in `tree` as a modal with the given `custom_id`.
///
/// `None` when `modal_path` names no resolved `Modal`. Components are numbered from 1, and
/// each input's `custom_id` is its `id`: a submission is found by the modal's `custom_id`,
/// so input IDs only need to be unique within the modal.
#[must_use]
pub fn render_modal(tree: &Tree, modal_path: &str, custom_id: &str) -> Option<RenderedModal> {
    emit_modal(&shown(tree), modal_path, custom_id).map(|(rendered, _)| rendered)
}

/// [`render_modal`] of a tree from [`shown`], together with the tree path of the node behind each emitted
/// component, in emission order.
pub(crate) fn emit_modal(
    tree: &Tree,
    modal_path: &str,
    custom_id: &str,
) -> Option<(RenderedModal, Vec<String>)> {
    let modal = tree
        .root
        .as_ref()
        .and_then(|root| find(root, modal_path))
        .filter(|modal| is_resolved(modal, "Modal"))?;
    let mut emitter = Emitter::new(Place::Modal);
    let components = emitter.children(modal, "content");
    let mut body = Map::new();
    body.insert("custom_id".into(), custom_id.into());
    if let Some(title) = crate::component::string(modal, "title") {
        body.insert("title".into(), title.into());
    }
    body.insert("components".into(), components.into());
    let rendered = RenderedModal {
        body: Value::Object(body),
        inputs: emitter.controls,
    };
    Some((rendered, emitter.origins))
}

/// A message body with every button, menu item and select disabled except links, which stay
/// usable; everything else is kept, so the conversation keeps its record.
///
/// It works on the last sent body because `deleteSurface` removes the surface it was
/// rendered from (`docs/discord/renderer.md`, "Message lifecycle").
#[must_use]
pub fn retire(body: &Value) -> Value {
    let mut body = body.clone();
    if let Some(components) = body.get_mut("components").and_then(Value::as_array_mut) {
        components.iter_mut().for_each(disable);
    }
    body
}

fn disable(component: &mut Value) {
    let Some(fields) = component.as_object_mut() else {
        return;
    };
    let kind = fields.get("type").and_then(Value::as_u64);
    let style = fields.get("style").and_then(Value::as_u64);
    let acts = match kind {
        Some(BUTTON) => style != Some(LINK_STYLE),
        Some(MENU_ITEM) => style != Some(MENU_LINK_STYLE),
        Some(kind) => SELECTS.contains(&kind),
        None => false,
    };
    if acts {
        fields.insert("disabled".into(), Value::Bool(true));
    }
    for key in WRAPPERS {
        let entries = fields.get_mut(key).and_then(Value::as_array_mut);
        for entry in entries.into_iter().flatten() {
            let inner = entry.get_mut("components").and_then(Value::as_array_mut);
            inner.into_iter().flatten().for_each(disable);
        }
    }
    if let Some(children) = fields.get_mut("components").and_then(Value::as_array_mut) {
        children.iter_mut().for_each(disable);
    }
    if let Some(accessory) = fields.get_mut("accessory") {
        disable(accessory);
    }
}

pub(crate) fn is_resolved(node: &Node, type_name: &str) -> bool {
    node.state == NodeState::Resolved && node.type_name.as_deref() == Some(type_name)
}

/// The node at `path` below `node`, searching child properties depth-first.
pub(crate) fn find<'a>(node: &'a Node, path: &str) -> Option<&'a Node> {
    if node.path == path {
        return Some(node);
    }
    node.props.values().find_map(|prop| find_in(prop, path))
}

fn find_in<'a>(prop: &'a Prop, path: &str) -> Option<&'a Node> {
    match prop {
        Prop::Child(child) => find(child, path),
        Prop::Children(children) => children.iter().find_map(|child| find(child, path)),
        Prop::List(items) => items.iter().find_map(|item| find_in(item, path)),
        Prop::Object(fields) => fields.values().find_map(|field| find_in(field, path)),
        Prop::Value(_) | Prop::Binding(_) | Prop::Action(_) => None,
    }
}

/// The first resolved component of a type made from a component ID, wherever it sits.
pub(crate) fn find_component<'a>(node: &'a Node, kind: &str, id: &str) -> Option<&'a Node> {
    fn within<'a>(prop: &'a Prop, kind: &str, id: &str) -> Option<&'a Node> {
        match prop {
            Prop::Child(child) => find_component(child, kind, id),
            Prop::Children(children) => children
                .iter()
                .find_map(|child| find_component(child, kind, id)),
            Prop::List(items) => items.iter().find_map(|item| within(item, kind, id)),
            Prop::Object(fields) => fields.values().find_map(|field| within(field, kind, id)),
            Prop::Value(_) | Prop::Binding(_) | Prop::Action(_) => None,
        }
    }
    if node.component_id == id && is_resolved(node, kind) {
        return Some(node);
    }
    node.props.values().find_map(|prop| within(prop, kind, id))
}

/// Where components are emitted, which decides numbering, `custom_id`s and the fields
/// Discord accepts there.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Place {
    Message(RenderContext),
    Modal,
}

/// Emits components in preorder, numbering them and collecting their controls.
#[derive(Debug)]
pub(crate) struct Emitter {
    pub(crate) place: Place,
    next: u32,
    marked: bool,
    controls: Vec<Control>,
    origins: Vec<String>,
}

impl Emitter {
    fn new(place: Place) -> Self {
        Self {
            place,
            next: 1,
            marked: false,
            controls: Vec::new(),
            origins: Vec::new(),
        }
    }

    /// The `id` of the component `node` emits next, noting the node behind it.
    pub(crate) fn start(&mut self, node: &Node) -> u32 {
        self.origins.push(node.path.clone());
        self.take_id()
    }

    /// The next component's `id`.
    fn take_id(&mut self) -> u32 {
        let marker = match self.place {
            Place::Message(context) => Some(context.marker.get()),
            Place::Modal => None,
        };
        if let Some(marker) = marker {
            if !self.marked {
                self.marked = true;
                return marker;
            }
            if self.next == marker {
                self.next += 1;
            }
        }
        let id = self.next;
        self.next += 1;
        id
    }

    /// Gives the component `id` in `out` a `custom_id` and records that a click on it acts
    /// on `target`.
    pub(crate) fn control(&mut self, out: &mut Map<String, Value>, id: u32, target: &Node) {
        let custom_id = match self.place {
            Place::Message(context) => {
                format!("{}.{}.{id}", context.marker.get(), context.revision)
            }
            Place::Modal => id.to_string(),
        };
        out.insert("custom_id".into(), custom_id.clone().into());
        self.controls.push(Control {
            custom_id,
            path: target.path.clone(),
            instance_id: target.instance_id.clone(),
        });
    }

    /// The components the child list `name` of `node` emits, in order.
    pub(crate) fn children(&mut self, node: &Node, name: &str) -> Vec<Value> {
        match node.props.get(name) {
            Some(Prop::Children(children)) => children
                .iter()
                .filter_map(|child| self.emit(child))
                .collect(),
            _ => Vec::new(),
        }
    }

    /// The component the single child `name` of `node` emits.
    pub(crate) fn child(&mut self, node: &Node, name: &str) -> Option<Value> {
        match node.props.get(name) {
            Some(Prop::Child(child)) => self.emit(child),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn context(marker: u32) -> RenderContext {
        RenderContext {
            marker: SendMarker::new(marker).unwrap(),
            revision: 7,
        }
    }

    #[test]
    fn markers_are_nonzero_31_bit_integers() {
        assert_eq!(SendMarker::new(0), None);
        assert_eq!(SendMarker::new(1).map(SendMarker::get), Some(1));
        assert_eq!(
            SendMarker::new(2_147_483_647).map(SendMarker::get),
            Some(2_147_483_647)
        );
        assert_eq!(SendMarker::new(2_147_483_648), None);
    }

    #[test]
    fn the_first_id_is_the_marker_and_the_rest_skip_it() {
        let mut emitter = Emitter::new(Place::Message(context(3)));
        let ids: Vec<u32> = (0..5).map(|_| emitter.take_id()).collect();
        assert_eq!(ids, [3, 1, 2, 4, 5]);

        let mut emitter = Emitter::new(Place::Message(context(1)));
        let ids: Vec<u32> = (0..3).map(|_| emitter.take_id()).collect();
        assert_eq!(ids, [1, 2, 3]);

        let mut emitter = Emitter::new(Place::Modal);
        let ids: Vec<u32> = (0..3).map(|_| emitter.take_id()).collect();
        assert_eq!(ids, [1, 2, 3]);
    }
}
