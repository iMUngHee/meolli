//! Validation settings and the checks a component graph must pass before it is committed.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use crate::catalog::ChildRef;
use crate::{A2uiError, ErrorDetail, ErrorKind};

/// The deepest a component graph may nest when a configuration names no limit.
pub const DEFAULT_MAX_DEPTH: usize = 50;

/// The ID of the component a surface's implicit `Surface` container holds.
pub const ROOT_ID: &str = "root";

/// Which checks a validating call relaxes.
///
/// A flag left `false` keeps its check, so the default value is strict. Topology checks
/// (root, dangling references, cycles and depth, reachability) and rejection of unknown
/// components and functions run only when a configuration is supplied at all; see
/// [`crate::MessageProcessor`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "the four allow flags of the protocol's ValidationConfig, each relaxing one independent check"
)]
pub struct ValidationConfig {
    /// Accept components the root cannot reach.
    pub allow_orphan_components: bool,
    /// Accept child references to components not (yet) on the surface.
    pub allow_dangling_references: bool,
    /// Accept a surface whose components include no `root`.
    pub allow_missing_root: bool,
    /// Accept component types and functions their catalog does not declare, and properties
    /// a component's schema does not declare.
    pub allow_unknown_elements: bool,
    /// The deepest the graph may nest; `None` means [`DEFAULT_MAX_DEPTH`].
    pub max_depth: Option<usize>,
}

impl ValidationConfig {
    /// Every check on.
    pub const STRICT: Self = Self {
        allow_orphan_components: false,
        allow_dangling_references: false,
        allow_missing_root: false,
        allow_unknown_elements: false,
        max_depth: None,
    };

    /// Every relaxable check off.
    pub const RELAXED: Self = Self {
        allow_orphan_components: true,
        allow_dangling_references: true,
        allow_missing_root: true,
        allow_unknown_elements: true,
        max_depth: None,
    };

    /// The per-message check of a surface that arrives across several messages: unknown
    /// elements, schemas, composition and cycles are checked, while the root, forward
    /// references and reachability wait for the completeness boundary.
    pub const PHASE_ONE: Self = Self {
        allow_orphan_components: true,
        allow_dangling_references: true,
        allow_missing_root: true,
        allow_unknown_elements: false,
        max_depth: None,
    };

    fn depth_limit(self) -> usize {
        self.max_depth.unwrap_or(DEFAULT_MAX_DEPTH)
    }
}

/// The most nodes a component graph may expand to, counting a component once for every path
/// that reaches it. A few components that list each other several times over stay within the
/// depth limit and still expand without end.
const MAX_EXPANDED_NODES: usize = 10_000;

/// One component of a candidate graph, as the graph checks see it.
#[derive(Debug, Clone)]
pub(crate) struct GraphNode {
    /// The component type.
    pub type_name: String,
    /// Its position in the batch being validated, if it is part of the batch.
    pub batch_index: Option<usize>,
    /// The child references its schema reveals.
    pub children: Vec<ChildRef>,
    /// The parent types it may appear under, when restricted.
    pub allowed_parents: Option<Vec<String>>,
    /// The child types it may hold, when restricted.
    pub allowed_children: Option<Vec<String>>,
}

fn quoted(names: &[String]) -> String {
    let inner: Vec<String> = names.iter().map(|n| format!("'{n}'")).collect();
    format!("[{}]", inner.join(", "))
}

fn composition_error(
    code: &'static str,
    path: String,
    message: String,
    surface_id: &str,
) -> A2uiError {
    let detail = ErrorDetail {
        path: path.clone(),
        code: code.to_owned(),
        message: message.clone(),
        surface_id: Some(surface_id.to_owned()),
    };
    A2uiError::new(ErrorKind::Validation, message)
        .with_code(code)
        .with_path(path)
        .with_details([detail])
}

/// Checks `allowedParents` and `allowedChildren` for every edge that touches the batch,
/// including the root's implicit `Surface` parent.
pub(crate) fn check_composition(
    graph: &BTreeMap<String, GraphNode>,
    surface_id: &str,
) -> Result<(), A2uiError> {
    if let Some(root) = graph.get(ROOT_ID)
        && let (Some(index), Some(allowed)) = (root.batch_index, &root.allowed_parents)
        && !allowed.iter().any(|p| p == "Surface")
    {
        return Err(composition_error(
            "UNALLOWED_PARENT",
            format!("/components/{index}"),
            format!(
                "Component '{ROOT_ID}' ({}) cannot be placed under parent 'Surface' (Surface). Allowed parents: {}.",
                root.type_name,
                quoted(allowed)
            ),
            surface_id,
        ));
    }
    for (parent_id, parent) in graph {
        for child in &parent.children {
            let Some(node) = graph.get(&child.id) else {
                continue;
            };
            if parent.batch_index.is_none() && node.batch_index.is_none() {
                continue;
            }
            if let Some(allowed) = &node.allowed_parents
                && !allowed.contains(&parent.type_name)
            {
                let index = node.batch_index.or(parent.batch_index).unwrap_or_default();
                return Err(composition_error(
                    "UNALLOWED_PARENT",
                    format!("/components/{index}"),
                    format!(
                        "Component '{}' ({}) cannot be placed under parent '{parent_id}' ({}). Allowed parents: {}.",
                        child.id,
                        node.type_name,
                        parent.type_name,
                        quoted(allowed)
                    ),
                    surface_id,
                ));
            }
            if let Some(allowed) = &parent.allowed_children
                && !allowed.contains(&node.type_name)
            {
                let index = parent.batch_index.or(node.batch_index).unwrap_or_default();
                return Err(composition_error(
                    "UNALLOWED_CHILD",
                    format!("/components/{index}{}", child.path),
                    format!(
                        "Container '{parent_id}' ({}) cannot contain child '{}' ({}). Allowed children: {}.",
                        parent.type_name,
                        child.id,
                        node.type_name,
                        quoted(allowed)
                    ),
                    surface_id,
                ));
            }
        }
    }
    Ok(())
}

/// The topology checks: root presence, dangling references, cycles and depth, reachability
/// from the root, and the expanded size, in that order. `config` relaxes all but cycles and
/// size.
pub(crate) fn check_topology(
    graph: &BTreeMap<String, GraphNode>,
    config: ValidationConfig,
) -> Result<(), A2uiError> {
    let has_root = graph.contains_key(ROOT_ID);
    if !has_root && !config.allow_missing_root {
        return Err(A2uiError::new(
            ErrorKind::Integrity,
            format!("Missing root component: the surface has no '{ROOT_ID}' component"),
        ));
    }
    if !config.allow_dangling_references {
        for (id, node) in graph {
            if let Some(missing) = node.children.iter().find(|c| !graph.contains_key(&c.id)) {
                return Err(A2uiError::new(
                    ErrorKind::Integrity,
                    format!(
                        "Dangling reference: component '{id}' references non-existent component '{}' in field '{}'",
                        missing.id,
                        field_name(&missing.path)
                    ),
                ));
            }
        }
    }
    let expanded = check_cycles(
        graph,
        config.depth_limit(),
        has_root && !config.allow_missing_root,
    )?;
    if has_root && !config.allow_orphan_components {
        let reachable = reachable_from_root(graph);
        if let Some(orphan) = graph.keys().find(|id| !reachable.contains(id.as_str())) {
            return Err(A2uiError::new(
                ErrorKind::Integrity,
                format!(
                    "Component '{orphan}' is not reachable from '{ROOT_ID}' (orphan component)"
                ),
            ));
        }
    }
    if expanded > MAX_EXPANDED_NODES {
        return Err(A2uiError::new(
            ErrorKind::Recursion,
            format!("Expanded component tree limit exceeded: node count > {MAX_EXPANDED_NODES}"),
        ));
    }
    Ok(())
}

/// A child reference's location as a field name: `/slots/1` reads `slots[1]`.
fn field_name(path: &str) -> String {
    let mut out = String::new();
    for segment in path.split('/').filter(|s| !s.is_empty()) {
        if segment.bytes().all(|b| b.is_ascii_digit()) {
            write!(out, "[{segment}]").expect("writing to a String cannot fail");
        } else {
            if !out.is_empty() {
                out.push('.');
            }
            out.push_str(segment);
        }
    }
    out
}

fn reachable_from_root(graph: &BTreeMap<String, GraphNode>) -> BTreeSet<&str> {
    let mut seen = BTreeSet::new();
    let mut stack = vec![ROOT_ID];
    while let Some(id) = stack.pop() {
        if !seen.insert(id) {
            continue;
        }
        if let Some(node) = graph.get(id) {
            stack.extend(node.children.iter().map(|c| c.id.as_str()));
        }
    }
    seen
}

/// Fails on a cycle and on a path deeper than `max_depth` child links. With `from_root`
/// the walk starts at the root, so a cycle the root cannot reach is left to the
/// reachability check; otherwise it starts at every component. Returns the largest number of
/// nodes a walked component expands to.
fn check_cycles(
    graph: &BTreeMap<String, GraphNode>,
    max_depth: usize,
    from_root: bool,
) -> Result<usize, A2uiError> {
    let mut walk = Walk {
        graph,
        max_depth,
        done: BTreeMap::new(),
        stack: Vec::new(),
    };
    if from_root {
        return Ok(walk.visit(ROOT_ID)?.expanded);
    }
    let mut largest = 0;
    for id in graph.keys() {
        largest = largest.max(walk.visit(id)?.expanded);
    }
    Ok(largest)
}

/// What the walk found below one component.
#[derive(Clone, Copy)]
struct Below {
    /// The longest chain of child links.
    depth: usize,
    /// The nodes the component expands to, itself included.
    expanded: usize,
}

/// A depth-first walk that remembers what is below each finished component and the path it
/// is on.
struct Walk<'a> {
    graph: &'a BTreeMap<String, GraphNode>,
    max_depth: usize,
    done: BTreeMap<&'a str, Below>,
    stack: Vec<&'a str>,
}

impl<'a> Walk<'a> {
    fn visit(&mut self, id: &'a str) -> Result<Below, A2uiError> {
        if let Some(below) = self.done.get(id) {
            return Ok(*below);
        }
        if let Some(start) = self.stack.iter().position(|s| *s == id) {
            let mut cycle: Vec<&str> = self.stack[start..].to_vec();
            cycle.push(id);
            return Err(A2uiError::new(
                ErrorKind::Recursion,
                format!("Circular reference detected: {}", cycle.join(" -> ")),
            ));
        }
        let Some(node) = self.graph.get(id) else {
            return Ok(Below {
                depth: 0,
                expanded: 1,
            });
        };
        self.stack.push(id);
        let mut depth = 0;
        let mut expanded: usize = 1;
        for child in &node.children {
            if child.id == id {
                return Err(A2uiError::new(
                    ErrorKind::Recursion,
                    format!("Self-reference detected: component '{id}' lists itself as a child"),
                ));
            }
            let below = self.visit(&child.id)?;
            depth = depth.max(below.depth + 1);
            expanded = expanded.saturating_add(below.expanded);
        }
        self.stack.pop();
        if depth > self.max_depth {
            return Err(A2uiError::new(
                ErrorKind::Recursion,
                format!(
                    "Global recursion limit exceeded: components nest deeper than {} levels below '{id}'",
                    self.max_depth
                ),
            ));
        }
        let below = Below { depth, expanded };
        self.done.insert(id, below);
        Ok(below)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(type_name: &str, children: &[&str], batch_index: Option<usize>) -> GraphNode {
        GraphNode {
            type_name: type_name.to_owned(),
            batch_index,
            children: children
                .iter()
                .enumerate()
                .map(|(i, c)| ChildRef {
                    path: format!("/children/{i}"),
                    id: (*c).to_owned(),
                    template: false,
                })
                .collect(),
            allowed_parents: None,
            allowed_children: None,
        }
    }

    fn graph(nodes: &[(&str, GraphNode)]) -> BTreeMap<String, GraphNode> {
        nodes
            .iter()
            .map(|(id, n)| ((*id).to_owned(), n.clone()))
            .collect()
    }

    #[test]
    fn topology_finds_each_fault_in_order() {
        let strict = ValidationConfig::STRICT;
        let missing_root = graph(&[("a", node("Text", &[], Some(0)))]);
        assert!(
            check_topology(&missing_root, strict)
                .unwrap_err()
                .message()
                .contains("Missing root component")
        );
        let dangling = graph(&[("root", node("Column", &["gone"], Some(0)))]);
        assert!(
            check_topology(&dangling, strict)
                .unwrap_err()
                .message()
                .contains("gone")
        );
        let cycle = graph(&[
            ("root", node("Column", &["b"], Some(0))),
            ("b", node("Column", &["root"], Some(1))),
        ]);
        assert_eq!(
            check_topology(&cycle, strict).unwrap_err().kind(),
            ErrorKind::Recursion
        );
        let orphan = graph(&[
            ("root", node("Text", &[], Some(0))),
            ("lost", node("Text", &[], Some(1))),
        ]);
        let e = check_topology(&orphan, strict).unwrap_err();
        assert_eq!(
            (e.kind(), e.message().contains("lost")),
            (ErrorKind::Integrity, true)
        );
        for g in [&missing_root, &dangling, &orphan] {
            check_topology(g, ValidationConfig::RELAXED).unwrap();
        }
        assert_eq!(
            check_topology(&cycle, ValidationConfig::RELAXED)
                .unwrap_err()
                .kind(),
            ErrorKind::Recursion
        );
    }

    #[test]
    fn depth_counts_child_links_on_the_longest_path() {
        let chain = |n: usize| {
            let mut nodes = BTreeMap::new();
            for i in 0..n {
                let id = if i == 0 {
                    ROOT_ID.to_owned()
                } else {
                    format!("c{i}")
                };
                let child = format!("c{}", i + 1);
                let children: Vec<&str> = if i + 1 < n {
                    vec![child.as_str()]
                } else {
                    vec![]
                };
                nodes.insert(id, node("Column", &children, Some(i)));
            }
            nodes
        };
        let config = ValidationConfig {
            max_depth: Some(3),
            ..ValidationConfig::STRICT
        };
        check_topology(&chain(4), config).unwrap();
        assert_eq!(
            check_topology(&chain(5), config).unwrap_err().kind(),
            ErrorKind::Recursion
        );
    }

    #[test]
    fn a_graph_expands_only_so_far() {
        // Each level lists the next one ten times: n levels expand to 1 + 10 + ... + 10^(n-1).
        let fan = |levels: usize| {
            let mut nodes = BTreeMap::new();
            for i in 0..levels {
                let id = if i == 0 {
                    ROOT_ID.to_owned()
                } else {
                    format!("l{i}")
                };
                let child = format!("l{}", i + 1);
                let children = if i + 1 < levels {
                    vec![child.as_str(); 10]
                } else {
                    vec![]
                };
                nodes.insert(id, node("Column", &children, Some(i)));
            }
            nodes
        };
        for config in [ValidationConfig::STRICT, ValidationConfig::RELAXED] {
            check_topology(&fan(4), config).unwrap();
            for levels in [5, 40] {
                let e = check_topology(&fan(levels), config).unwrap_err();
                assert_eq!(e.code(), "RECURSION_LIMIT_EXCEEDED");
            }
        }
    }

    #[test]
    fn composition_checks_only_edges_touching_the_batch() {
        let parent = node("Row", &["h"], None);
        let mut child = node("Header", &[], Some(0));
        child.allowed_parents = Some(vec!["Column".to_owned()]);
        let g = graph(&[("root", parent.clone()), ("h", child.clone())]);
        assert_eq!(
            check_composition(&g, "s").unwrap_err().code(),
            "UNALLOWED_PARENT"
        );
        child.batch_index = None;
        let g = graph(&[("root", parent), ("h", child)]);
        check_composition(&g, "s").unwrap();
    }

    #[test]
    fn unreachable_cycles_are_orphans_unless_the_root_may_be_missing() {
        let g = graph(&[
            ("root", node("Text", &[], Some(0))),
            ("a", node("Column", &["b"], Some(1))),
            ("b", node("Column", &["a"], Some(2))),
        ]);
        assert_eq!(
            check_topology(&g, ValidationConfig::STRICT)
                .unwrap_err()
                .kind(),
            ErrorKind::Integrity
        );
        assert_eq!(
            check_topology(&g, ValidationConfig::PHASE_ONE)
                .unwrap_err()
                .kind(),
            ErrorKind::Recursion
        );
    }

    #[test]
    fn composition_reports_parent_and_child_violations() {
        let mut parent = node("Row", &["h"], Some(0));
        let mut child = node("ColumnHeader", &[], Some(1));
        child.allowed_parents = Some(vec!["Column".to_owned()]);
        let g = graph(&[("root", parent.clone()), ("h", child.clone())]);
        let e = check_composition(&g, "s").unwrap_err();
        assert_eq!(
            (e.code(), e.path()),
            ("UNALLOWED_PARENT", Some("/components/1"))
        );
        assert!(e.message().contains("Allowed parents: ['Column']."), "{e}");
        child.allowed_parents = None;
        parent.allowed_children = Some(vec!["Text".to_owned()]);
        let g = graph(&[("root", parent), ("h", child)]);
        let e = check_composition(&g, "s").unwrap_err();
        assert_eq!(
            (e.code(), e.path()),
            ("UNALLOWED_CHILD", Some("/components/0/children/0"))
        );
        let mut root = node("Header", &[], Some(0));
        root.allowed_parents = Some(vec!["Column".to_owned()]);
        let e = check_composition(&graph(&[("root", root)]), "s").unwrap_err();
        assert!(
            e.message().contains("under parent 'Surface' (Surface)"),
            "{e}"
        );
    }
}
