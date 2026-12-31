//! What a person sees of a surface now: every `Show` and `Pages` replaced by the children it
//! shows (`docs/discord/catalog.md`, "Controls that need no answer").
//!
//! The result is an ordinary tree of Discord components, so the check, the renderer and the
//! interactions read it like any other. Nodes keep the paths they have in the whole tree.

use std::collections::BTreeMap;

use meolli_a2ui::{Binding, Node, NodeState, Prop, Tree, resolve_path, resolve_value};
use serde_json::{Value, json};

use crate::component::value;
use crate::render::is_resolved;

/// The function whose call writes a value without telling the agent.
pub(crate) const SET_VALUE: &str = "setValue";
const PAGE_SIZE: usize = 5;

/// Whether `node` stands for the children it shows.
pub(crate) fn is_wrapper(node: &Node) -> bool {
    is_resolved(node, "Show") || is_resolved(node, "Pages")
}

/// `tree` as a person sees it. A tree without a `Show` or `Pages` stays as it is.
pub(crate) fn shown(tree: &Tree) -> Tree {
    Shown { turned: None }.tree(tree)
}

/// `tree` with the `Pages` at `path` turned to `page`.
pub(crate) fn turned(tree: &Tree, path: &str, page: usize) -> Tree {
    Shown {
        turned: Some((path, page)),
    }
    .tree(tree)
}

/// The nodes that take the place of `node`: itself, or what a `Show` or `Pages` shows.
pub(crate) fn in_place_of(node: &Node) -> Vec<Node> {
    Shown { turned: None }.nodes(node)
}

/// `node` with only the children it shows, also when that leaves none.
pub(crate) fn emptied(node: &Node) -> Node {
    Shown { turned: None }.within(node)
}

/// Whether a `Show` shows its children.
pub(crate) fn matches(show: &Node) -> bool {
    if !show.props.contains_key("matches") {
        return true;
    }
    let wanted = match value(show, "matches") {
        Some(Value::String(text)) if text.is_empty() => Vec::new(),
        wanted => entries(wanted),
    };
    if wanted.is_empty() {
        return value(show, "whenEmpty").is_none_or(|when| when != "hide");
    }
    entries(value(show, "value"))
        .iter()
        .any(|entry| wanted.contains(entry))
}

fn entries(value: Option<Value>) -> Vec<Value> {
    match value {
        None => Vec::new(),
        Some(Value::Array(entries)) => entries,
        Some(one) => vec![one],
    }
}

/// The pages of a `Pages`.
pub(crate) struct Paged<'a> {
    /// The children that show something, each with what it shows.
    items: Vec<(&'a Node, Vec<Node>)>,
    size: usize,
    /// The page shown, from 1.
    page: usize,
}

impl<'a> Paged<'a> {
    pub(crate) fn of(pages: &'a Node) -> Self {
        Shown { turned: None }.paged(pages)
    }

    /// How many pages there are; at least 1.
    pub(crate) fn count(&self) -> usize {
        self.items.len().div_ceil(self.size).max(1)
    }

    pub(crate) fn page(&self) -> usize {
        self.page
    }

    /// The children on the other pages.
    pub(crate) fn elsewhere(&self) -> impl Iterator<Item = &'a Node> {
        let here = self.here();
        let items = self.items.iter().enumerate();
        items
            .filter(move |(i, _)| !here.contains(i))
            .map(|(_, (child, _))| *child)
    }

    fn here(&self) -> std::ops::Range<usize> {
        let start = (self.page - 1) * self.size;
        start..(start + self.size).min(self.items.len())
    }
}

struct Shown<'a> {
    turned: Option<(&'a str, usize)>,
}

impl Shown<'_> {
    fn tree(&self, tree: &Tree) -> Tree {
        Tree {
            root: tree.root.as_ref().map(|root| self.within(root)),
            problems: tree.problems.clone(),
        }
    }

    fn nodes(&self, node: &Node) -> Vec<Node> {
        if is_resolved(node, "Show") {
            return if matches(node) {
                children(node).iter().flat_map(|c| self.nodes(c)).collect()
            } else {
                Vec::new()
            };
        }
        if is_resolved(node, "Pages") {
            return self.page(node);
        }
        let kept = self.within(node);
        // A row or container with nothing left to show goes with it.
        let emptied = node.props.iter().any(|(name, prop)| {
            matches!(prop, Prop::Children(all) if !all.is_empty())
                && matches!(kept.props.get(name), Some(Prop::Children(left)) if left.is_empty())
        });
        if emptied { Vec::new() } else { vec![kept] }
    }

    /// `node` with the children it shows.
    fn within(&self, node: &Node) -> Node {
        let props = node.props.iter().map(|(name, prop)| {
            let prop = match prop {
                Prop::Children(all) => {
                    Prop::Children(all.iter().flat_map(|c| self.nodes(c)).collect())
                }
                Prop::Child(child) => Prop::Child(Box::new(self.within(child))),
                other => other.clone(),
            };
            (name.clone(), prop)
        });
        Node {
            props: props.collect(),
            ..bare(node)
        }
    }

    fn paged<'n>(&self, node: &'n Node) -> Paged<'n> {
        let items: Vec<_> = children(node)
            .iter()
            .map(|child| (child, self.nodes(child)))
            .filter(|(_, shown)| !shown.is_empty())
            .collect();
        let whole = |name| value(node, name).and_then(|v| usize::try_from(v.as_u64()?).ok());
        let mut paged = Paged {
            items,
            size: whole("pageSize").unwrap_or(PAGE_SIZE).max(1),
            page: 1,
        };
        let wanted = match self.turned {
            Some((path, page)) if path == node.path => page,
            _ => whole("page").unwrap_or(1),
        };
        paged.page = wanted.clamp(1, paged.count());
        paged
    }

    fn page(&self, node: &Node) -> Vec<Node> {
        let paged = self.paged(node);
        let (page, count, here) = (paged.page(), paged.count(), paged.here());
        let mut nodes: Vec<Node> = paged
            .items
            .into_iter()
            .skip(here.start)
            .take(here.len())
            .flat_map(|(_, shown)| shown)
            .collect();
        if count > 1 {
            nodes.push(pager(node, page, count));
        }
        nodes
    }
}

/// The row that turns the pages: buttons whose action writes the page number.
fn pager(pages: &Node, page: usize, count: usize) -> Node {
    let write = match pages.props.get("page") {
        Some(Prop::Binding(Binding {
            write: Some(write), ..
        })) => write.as_str(),
        _ => "/",
    };
    let button = |name: &str, label: String, target: Option<usize>| {
        let call =
            json!({"@call": SET_VALUE, "args": {"path": write, "value": target.unwrap_or(page)}});
        let mut node = made(pages, "Button", format!("{}/{name}", pages.path));
        node.props = BTreeMap::from([
            ("label".into(), Prop::Value(label.into())),
            ("disabled".into(), Prop::Value(target.is_none().into())),
            ("action".into(), Prop::Value(json!({"functionCall": call}))),
        ]);
        node
    };
    let mut row = made(pages, "ActionRow", pages.path.clone());
    let buttons = vec![
        button("previous", "◀".into(), (page > 1).then(|| page - 1)),
        button("page", format!("{page} / {count}"), None),
        button("next", "▶".into(), (page < count).then_some(page + 1)),
    ];
    row.props.insert("children".into(), Prop::Children(buttons));
    row
}

/// A node the surface does not hold, in the place of `pages`.
fn made(pages: &Node, type_name: &str, path: String) -> Node {
    Node {
        type_name: Some(type_name.to_owned()),
        path,
        metadata: None,
        ..bare(pages)
    }
}

/// `node` without its properties.
fn bare(node: &Node) -> Node {
    Node {
        instance_id: node.instance_id.clone(),
        path: node.path.clone(),
        component_id: node.component_id.clone(),
        type_name: node.type_name.clone(),
        data_path: node.data_path.clone(),
        state: node.state,
        props: BTreeMap::new(),
        metadata: node.metadata.clone(),
    }
}

/// The resolved children of `node`.
pub(crate) fn children(node: &Node) -> &[Node] {
    match node.props.get("children") {
        Some(Prop::Children(children)) if node.state == NodeState::Resolved => children,
        _ => &[],
    }
}

/// The path and value a press on `node` writes, if it writes instead of telling the agent.
pub(crate) fn local_write(node: &Node, data: &meolli_a2ui::DataModel) -> Option<(String, Value)> {
    let (call, scope) = set_value_call(node)?;
    let path = call.pointer("/args/path")?.as_str()?;
    let value = resolve_value(call.pointer("/args/value")?, data, scope);
    Some((resolve_path(path, scope), value))
}

/// Whether a press on `node` tells the agent.
pub(crate) fn sends_event(node: &Node) -> bool {
    matches!(node.props.get("action"), Some(Prop::Action(action)) if action.action().get("event").is_some())
}

/// The `setValue` call of a control and the data scope it runs in.
pub(crate) fn set_value_call(node: &Node) -> Option<(&Value, &str)> {
    let (action, scope) = match node.props.get("action")? {
        Prop::Action(action) => (action.action(), action.data_path()),
        Prop::Value(action) => (action, "/"),
        _ => return None,
    };
    let call = action.get("functionCall")?;
    (call.get("@call")? == SET_VALUE).then_some((call, scope))
}
