//! Snapshot resolver replays of `core/node_resolution.yaml`, which the conformance rules
//! skip (R32) because most of its assertions are reactive: callback counts and node identity.
//! Each scenario runs through the processor and the resolver and, after every step, its
//! node tree, data, events and errors are compared; the reactive assertions are read and
//! not compared (F-CORE-40).
//!
//! The suite's v0.9.1 fixtures and v0.9 step messages are replayed in their v1.0 form: the
//! v1 basic catalog, which has the same components and properties, `{"@path": p}` for a
//! one-key `{path: p}` at a component property value or an action context value, and
//! version `1.0`. `remove_component` has no protocol message, so it is replayed as
//! `deleteSurface` and a `createSurface` with the remaining components and the current data,
//! which a snapshot resolver cannot tell apart.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use libtest_mimic::Trial;
use meolli_a2ui::{
    Catalog, CatalogOptions, MessageProcessor, Node, NodeAction, NodeState, Prop, Timestamp, Tree,
};
use serde_json::{Map, Value, json};

use crate::support::{Outcome, Repo, known_case_keys, known_keys, load_document, load_suite};

const SUITE: &str = "conformance/core/node_resolution.yaml";
const SURFACE: &str = "s";
const MAX_NODES: usize = 400;

/// Scenarios left out, with the reason.
const EXCLUDED: &[(&str, &str)] = &[
    (
        "function_action_without_event",
        "invokes a function action; function actions are deferred (F-RND-07)",
    ),
    (
        "reactive_check_props_on_node",
        "asserts check results; CheckRule evaluation is deferred (F-CORE-27)",
    ),
];

/// A scenario replayed with one property's expectation changed, the change, and the
/// resolver problems it may report although its steps name none.
const ADAPTED: &[(&str, &str, &str, &str)] = &[(
    "direct_data_binding_and_function_call_schemas",
    "computed",
    "@index is not evaluated (F-CORE-21): the property is a read-only binding with value null",
    "EXPRESSION_ERROR",
)];

const SCENARIO_KEYS: [&str; 4] = ["action", "fixture", "expect", "steps"];
const FIXTURE_KEYS: [&str; 4] = ["catalog", "data", "components", "surface"];
const EXPECT_KEYS: [&str; 10] = [
    "nodes",
    "data",
    "events",
    "errors",
    "emissions",
    "created_emissions",
    "metadata_emissions",
    "same_nodes",
    "replaced_nodes",
    "destroyed",
];
const NODE_KEYS: [&str; 6] = [
    "component_id",
    "type",
    "state",
    "data_path",
    "props",
    "metadata",
];

fn timestamp() -> Timestamp {
    Timestamp::parse("2026-12-06T10:15:30Z").expect("a valid timestamp")
}

pub fn trials(repo: &Arc<Repo>) -> Vec<Trial> {
    let scenarios = match load_suite(&repo.path(SUITE)) {
        Ok(s) => s,
        Err(e) => return vec![Trial::test("replay::coverage", move || Err(e.into()))],
    };
    let names: Vec<String> = scenarios
        .iter()
        .filter_map(|s| s.get("name").and_then(Value::as_str).map(str::to_owned))
        .collect();
    let mut trials = Vec::new();
    for scenario in scenarios {
        let Some(name) = scenario
            .get("name")
            .and_then(Value::as_str)
            .map(str::to_owned)
        else {
            continue;
        };
        let test = format!("replay::{name}");
        if EXCLUDED.iter().any(|(n, _)| *n == name) {
            trials.push(Trial::test(test, || Ok(())).with_ignored_flag(true));
            continue;
        }
        let repo = Arc::clone(repo);
        trials.push(Trial::test(test, move || {
            replay(&scenario, &repo, &name).map_err(Into::into)
        }));
    }
    trials.push(Trial::test("replay::coverage", move || {
        coverage(&names).map_err(Into::into)
    }));
    trials
}

/// Every scenario has one trial, and every exclusion and adaptation names a scenario and
/// says why.
fn coverage(names: &[String]) -> Outcome {
    let mut problems = Vec::new();
    let unique: BTreeSet<&String> = names.iter().collect();
    if unique.len() != names.len() || names.is_empty() {
        problems.push(format!("{SUITE} has duplicate or no scenario names"));
    }
    let listed = EXCLUDED
        .iter()
        .map(|(n, r)| (*n, *r))
        .chain(ADAPTED.iter().map(|(n, _, r, _)| (*n, *r)));
    for (name, reason) in listed {
        if !names.iter().any(|n| n == name) {
            problems.push(format!("{name} is listed but is not a scenario of {SUITE}"));
        }
        if reason.trim().is_empty() {
            problems.push(format!("{name} is listed without a reason"));
        }
    }
    if problems.is_empty() {
        Ok(())
    } else {
        Err(problems.join("\n"))
    }
}

struct Replay {
    processor: MessageProcessor,
    catalog_id: String,
    legacy: bool,
    disposed: bool,
    initial: Option<Tree>,
    last: Option<Tree>,
    events: Vec<Value>,
}

fn replay(scenario: &Value, repo: &Repo, name: &str) -> Outcome {
    known_case_keys(scenario, &SCENARIO_KEYS, name)?;
    let mut scenario = scenario.clone();
    let mut allowed = BTreeSet::new();
    if let Some((_, property, _, code)) = ADAPTED.iter().find(|(n, ..)| *n == name) {
        adapt(&mut scenario, property);
        allowed.insert(*code);
    }
    let fixture_path = scenario
        .get("fixture")
        .and_then(Value::as_str)
        .ok_or_else(|| format!("{name}: no fixture"))?;
    let fixture = load_document(&repo.path(&format!("conformance/{fixture_path}")))?;
    known_keys(&fixture, &FIXTURE_KEYS, "fixture key", name)?;
    let catalog_path = fixture
        .get("catalog")
        .and_then(Value::as_str)
        .ok_or_else(|| format!("{name}: the fixture names no catalog"))?;
    let legacy = catalog_path.contains("/v0_9_1/");
    let catalog_path = catalog_path.replace("/v0_9_1/", "/v1/");
    let relative = catalog_path
        .strip_prefix("../")
        .map_or_else(|| format!("conformance/{catalog_path}"), str::to_owned);
    let catalog = Catalog::from_json(&repo.json(&relative)?, &CatalogOptions::default())
        .map_err(|e| format!("{name}: {relative}: {e}"))?;
    let catalog_id = catalog.id().to_owned();
    let processor = MessageProcessor::new(vec![catalog], None).map_err(|e| e.to_string())?;
    let mut run = Replay {
        processor,
        catalog_id,
        legacy,
        disposed: false,
        initial: None,
        last: None,
        events: Vec::new(),
    };
    if fixture.get("surface") != Some(&Value::Bool(false)) {
        let components = fixture.get("components").cloned().unwrap_or(json!([]));
        let components = run.translate_components(&components);
        let data = fixture.get("data").cloned().unwrap_or(json!({}));
        run.create(&components, &data)
            .map_err(|e| format!("{name}: seeding the fixture: {e}"))?;
    }
    run.snapshot(name)?;
    run.initial.clone_from(&run.last);
    let initial = scenario.get("expect").cloned().unwrap_or(Value::Null);
    run.check(&initial, &allowed, &format!("{name} (initial)"))?;
    let steps = scenario
        .get("steps")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    for (i, step) in steps.iter().enumerate() {
        let at = format!("{name} step {i}");
        run.events.clear();
        run.step(step, &at)?;
        run.snapshot(&at)?;
        let expect = step.get("expect").cloned().unwrap_or(Value::Null);
        run.check(&expect, &allowed, &at)?;
    }
    Ok(())
}

/// Replaces the expectation of `property` on every node of the scenario.
fn adapt(scenario: &mut Value, property: &str) {
    let replaced = json!({"value": null, "writable": false});
    let mut expects: Vec<&mut Value> = Vec::new();
    let Value::Object(fields) = scenario else {
        return;
    };
    for (key, value) in fields.iter_mut() {
        match key.as_str() {
            "expect" => expects.push(value),
            "steps" => {
                for step in value.as_array_mut().into_iter().flatten() {
                    if let Some(expect) = step.get_mut("expect") {
                        expects.push(expect);
                    }
                }
            }
            _ => {}
        }
    }
    for expect in expects {
        for node in expect
            .get_mut("nodes")
            .and_then(Value::as_object_mut)
            .into_iter()
            .flat_map(|m| m.values_mut())
        {
            if let Some(slot) = node.pointer_mut(&format!("/props/{property}")) {
                *slot = replaced.clone();
            }
        }
    }
}

/// The v1.0 form of a v0.9 dynamic value: a one-key `{path: p}` object becomes
/// `{"@path": p}`.
fn binding_v10(value: &Value) -> Value {
    match value {
        Value::Object(fields)
            if fields.len() == 1 && fields.get("path").is_some_and(Value::is_string) =>
        {
            json!({"@path": fields["path"]})
        }
        other => other.clone(),
    }
}

fn component_v10(component: &Value) -> Value {
    let Value::Object(fields) = component else {
        return component.clone();
    };
    let mut out = Map::new();
    for (key, value) in fields {
        let value = if key == "id" || key == "component" {
            value.clone()
        } else if key == "action" {
            let mut action = value.clone();
            if let Some(Value::Object(context)) = action.pointer_mut("/event/context") {
                for entry in context.values_mut() {
                    *entry = binding_v10(entry);
                }
            }
            action
        } else {
            binding_v10(value)
        };
        out.insert(key.clone(), value);
    }
    Value::Object(out)
}

impl Replay {
    fn translate_components(&self, components: &Value) -> Value {
        match components {
            Value::Array(items) if self.legacy => {
                Value::Array(items.iter().map(component_v10).collect())
            }
            other => other.clone(),
        }
    }

    fn translate_message(message: &Value) -> Value {
        if message.get("version").and_then(Value::as_str) != Some("v0.9") {
            return message.clone();
        }
        let mut out = message.clone();
        out["version"] = json!("1.0");
        for action in ["createSurface", "updateComponents"] {
            if let Some(Value::Array(items)) = out.pointer_mut(&format!("/{action}/components")) {
                for item in items.iter_mut() {
                    *item = component_v10(item);
                }
            }
        }
        out
    }

    fn create(&mut self, components: &Value, data: &Value) -> Result<(), String> {
        let mut body = Map::new();
        body.insert("surfaceId".to_owned(), json!(SURFACE));
        body.insert("catalogId".to_owned(), json!(self.catalog_id));
        if data.as_object().is_some_and(|d| !d.is_empty()) {
            body.insert("dataModel".to_owned(), data.clone());
        }
        if components.as_array().is_some_and(|c| !c.is_empty()) {
            body.insert("components".to_owned(), components.clone());
        }
        self.process(&json!({"version": "1.0", "createSurface": body}))
    }

    fn process(&mut self, payload: &Value) -> Result<(), String> {
        self.processor
            .process(payload)
            .map(|_| ())
            .map_err(|r| r.error.to_string())
    }

    fn snapshot(&mut self, at: &str) -> Outcome {
        self.last = if self.disposed {
            None
        } else {
            match self.processor.view(SURFACE) {
                Some(view) => Some(view.resolve(MAX_NODES).map_err(|e| format!("{at}: {e}"))?),
                None => None,
            }
        };
        Ok(())
    }

    fn node_at(&self, address: &str, at: &str) -> Result<Node, String> {
        let nodes = addressed(self.last.as_ref());
        nodes
            .get(address)
            .map(|n| (*n).clone())
            .ok_or_else(|| format!("{at}: no node at {address}"))
    }

    fn step(&mut self, step: &Value, at: &str) -> Outcome {
        let op = step
            .get("op")
            .and_then(Value::as_str)
            .ok_or_else(|| format!("{at}: no op"))?;
        let field = |key: &str| {
            step.get(key)
                .ok_or_else(|| format!("{at}: '{op}' needs '{key}'"))
        };
        match op {
            "set_data" => {
                known_keys(step, &["op", "path", "value", "expect"], "step key", at)?;
                let message = json!({"version": "1.0", "updateDataModel": {
                    "surfaceId": SURFACE, "path": field("path")?, "value": field("value")?
                }});
                self.process(&message).map_err(|e| format!("{at}: {e}"))
            }
            "update_components" => {
                known_keys(step, &["op", "components", "expect"], "step key", at)?;
                let components = self.translate_components(field("components")?);
                let message = json!({"version": "1.0", "updateComponents": {
                    "surfaceId": SURFACE, "components": components
                }});
                self.process(&message).map_err(|e| format!("{at}: {e}"))
            }
            "remove_component" => {
                known_keys(step, &["op", "component_id", "expect"], "step key", at)?;
                self.remove(field("component_id")?, at)
            }
            "write" => {
                known_keys(
                    step,
                    &["op", "node", "property", "value", "expect"],
                    "step key",
                    at,
                )?;
                self.write(
                    text(field("node")?, at)?,
                    text(field("property")?, at)?,
                    field("value")?,
                    at,
                )
            }
            "invoke" => {
                known_keys(
                    step,
                    &["op", "node", "property", "metadata", "expect"],
                    "step key",
                    at,
                )?;
                self.invoke(
                    text(field("node")?, at)?,
                    text(field("property")?, at)?,
                    step.get("metadata"),
                    at,
                )
            }
            "process_messages" => {
                known_keys(step, &["op", "messages", "expect"], "step key", at)?;
                let messages: Vec<Value> = field("messages")?
                    .as_array()
                    .ok_or_else(|| format!("{at}: messages is not a list"))?
                    .iter()
                    .map(Self::translate_message)
                    .collect();
                self.process(&Value::Array(messages))
                    .map_err(|e| format!("{at}: {e}"))
            }
            "dispose" => {
                known_keys(step, &["op", "expect"], "step key", at)?;
                self.disposed = true;
                Ok(())
            }
            other => Err(format!("{at}: unknown op {other}")),
        }
    }

    fn remove(&mut self, gone: &Value, at: &str) -> Outcome {
        let surface = self
            .processor
            .surfaces()
            .get(SURFACE)
            .ok_or_else(|| format!("{at}: no surface"))?;
        let remaining: Vec<Value> = surface
            .components()
            .iter()
            .filter(|(id, _)| Some(id.as_str()) != gone.as_str())
            .map(|(_, c)| c.instance().clone())
            .collect();
        let data = surface.data_model().root().clone();
        self.process(&json!({"version": "1.0", "deleteSurface": {"surfaceId": SURFACE}}))
            .map_err(|e| format!("{at}: {e}"))?;
        self.create(&Value::Array(remaining), &data)
            .map_err(|e| format!("{at}: {e}"))
    }

    fn write(&mut self, address: &str, property: &str, value: &Value, at: &str) -> Outcome {
        let node = self.node_at(address, at)?;
        let Some(Prop::Binding(binding)) = node.props.get(property) else {
            return Err(format!("{at}: {property} is not a binding"));
        };
        let target = binding
            .write
            .clone()
            .ok_or_else(|| format!("{at}: {property} is not writable"))?;
        self.processor
            .write(SURFACE, &target, value.clone())
            .map_err(|r| format!("{at}: {}", r.first()))
    }

    fn invoke(
        &mut self,
        address: &str,
        property: &str,
        metadata: Option<&Value>,
        at: &str,
    ) -> Outcome {
        let action = self.action(address, property, at)?;
        let message = self
            .processor
            .dispatch(&action, metadata, &timestamp())
            .map_err(|e| format!("{at}: {e}"))?;
        let body = &message["action"];
        let mut event = json!({
            "name": body["name"],
            "source_component_id": body["sourceComponentId"],
            "context": body["context"],
        });
        if let Some(metadata) = body.get("metadata") {
            event["metadata"] = metadata.clone();
        }
        self.events.push(event);
        Ok(())
    }

    /// The action to invoke: the one resolved before any step when the node had the same
    /// component and written action then, so the replay shows that context resolves when
    /// the action is invoked; else the current one.
    fn action(&self, address: &str, property: &str, at: &str) -> Result<NodeAction, String> {
        let current = match self.node_at(address, at)?.props.get(property) {
            Some(Prop::Action(action)) => action.clone(),
            _ => return Err(format!("{at}: {property} is not an action")),
        };
        let early = addressed(self.initial.as_ref())
            .get(address)
            .and_then(|n| match n.props.get(property) {
                Some(Prop::Action(action)) => Some(action.clone()),
                _ => None,
            })
            .filter(|a| {
                a.component_id() == current.component_id() && a.action() == current.action()
            });
        Ok(early.unwrap_or(current))
    }

    fn check(&self, expect: &Value, allowed: &BTreeSet<&str>, at: &str) -> Outcome {
        if expect.is_null() {
            return Err(format!("{at}: no expect"));
        }
        known_keys(expect, &EXPECT_KEYS, "expect key", at)?;
        let nodes = addressed(self.last.as_ref());
        let expected_nodes = expect
            .get("nodes")
            .and_then(Value::as_object)
            .ok_or_else(|| format!("{at}: expect has no nodes"))?;
        let actual: BTreeSet<&str> = nodes.keys().map(String::as_str).collect();
        let wanted: BTreeSet<&str> = expected_nodes.keys().map(String::as_str).collect();
        if actual != wanted {
            return Err(format!(
                "{at}: mounted positions {actual:?}, expected {wanted:?}"
            ));
        }
        for (address, spec) in expected_nodes {
            check_node(nodes[address.as_str()], spec, &format!("{at} {address}"))?;
        }
        if let Some(tree) = &self.last {
            distinct_siblings(tree.root.as_ref(), at)?;
        }
        if let Some(Value::Object(data)) = expect.get("data") {
            let surface = &self.processor.surfaces()[SURFACE];
            for (path, want) in data {
                let got = surface.data_model().get(path).map_err(|e| e.to_string())?;
                if got != Some(want) {
                    return Err(format!("{at}: data {path} is {got:?}, expected {want}"));
                }
            }
        }
        let events = expect.get("events").cloned().unwrap_or_else(|| json!([]));
        let events = events
            .as_array()
            .ok_or_else(|| format!("{at}: events is not a list"))?;
        if events.len() != self.events.len() {
            return Err(format!(
                "{at}: events {:?}, expected {events:?}",
                self.events
            ));
        }
        for (want, got) in events.iter().zip(&self.events) {
            known_keys(
                want,
                &["name", "source_component_id", "context", "metadata"],
                "event key",
                at,
            )?;
            for key in ["name", "source_component_id", "context", "metadata"] {
                if let Some(expected) = want.get(key)
                    && got.get(key) != Some(expected)
                {
                    return Err(format!(
                        "{at}: event {key} is {:?}, expected {expected}",
                        got.get(key)
                    ));
                }
            }
        }
        let problems: Vec<Value> = self
            .last
            .iter()
            .flat_map(|t| &t.problems)
            .filter(|p| expect.get("errors").is_some() || !allowed.contains(p.code()))
            .map(|p| json!({"code": p.code(), "surfaceId": p.surface_id()}))
            .collect();
        let errors = expect.get("errors").cloned().unwrap_or_else(|| json!([]));
        if Value::Array(problems.clone()) != errors {
            return Err(format!(
                "{at}: resolver reported {problems:?}, expected {errors}"
            ));
        }
        Ok(())
    }
}

fn text<'a>(value: &'a Value, at: &str) -> Result<&'a str, String> {
    value
        .as_str()
        .ok_or_else(|| format!("{at}: {value} is not a string"))
}

/// Every mounted node by the suite's address: `root`, then the node's path.
fn addressed(tree: Option<&Tree>) -> BTreeMap<String, &Node> {
    fn walk<'a>(node: &'a Node, out: &mut BTreeMap<String, &'a Node>) {
        out.insert(format!("root{}", node.path), node);
        for prop in node.props.values() {
            walk_prop(prop, out);
        }
    }
    fn walk_prop<'a>(prop: &'a Prop, out: &mut BTreeMap<String, &'a Node>) {
        match prop {
            Prop::Child(child) => walk(child, out),
            Prop::Children(children) => children.iter().for_each(|c| walk(c, out)),
            Prop::List(items) => items.iter().for_each(|p| walk_prop(p, out)),
            Prop::Object(members) => members.values().for_each(|p| walk_prop(p, out)),
            Prop::Value(_) | Prop::Binding(_) | Prop::Action(_) => {}
        }
    }
    let mut out = BTreeMap::new();
    if let Some(root) = tree.and_then(|t| t.root.as_ref()) {
        walk(root, &mut out);
    }
    out
}

/// The suite's representation of a property value.
fn represent(prop: &Prop) -> Value {
    match prop {
        Prop::Value(value) => value.clone(),
        Prop::Binding(binding) => {
            json!({"value": binding.value, "writable": binding.write.is_some()})
        }
        Prop::Action(_) => json!({"action": true}),
        Prop::Child(child) => json!({"node": format!("root{}", child.path)}),
        Prop::Children(children) => Value::Array(
            children
                .iter()
                .map(|c| json!({"node": format!("root{}", c.path)}))
                .collect(),
        ),
        Prop::List(items) => Value::Array(items.iter().map(represent).collect()),
        Prop::Object(members) => Value::Object(
            members
                .iter()
                .map(|(k, p)| (k.clone(), represent(p)))
                .collect(),
        ),
    }
}

fn state_name(state: NodeState) -> &'static str {
    match state {
        NodeState::Resolved => "resolved",
        NodeState::Pending => "pending",
        NodeState::UnknownType => "unknown-type",
        NodeState::Cyclic => "cyclic",
    }
}

fn check_node(node: &Node, spec: &Value, at: &str) -> Outcome {
    known_keys(spec, &NODE_KEYS, "node key", at)?;
    let actual = |key: &str| -> Value {
        match key {
            "component_id" => json!(node.component_id),
            "type" => json!(node.type_name),
            "state" => json!(state_name(node.state)),
            "data_path" => json!(node.data_path),
            "metadata" => node.metadata.clone().unwrap_or(Value::Null),
            _ => Value::Null,
        }
    };
    for key in ["component_id", "type", "state", "data_path", "metadata"] {
        if let Some(want) = spec.get(key)
            && actual(key) != *want
        {
            return Err(format!("{at}: {key} is {}, expected {want}", actual(key)));
        }
    }
    for (property, want) in spec
        .get("props")
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
    {
        let got = node.props.get(property).map(represent);
        if got.as_ref() != Some(want) {
            return Err(format!("{at}: prop {property} is {got:?}, expected {want}"));
        }
    }
    Ok(())
}

/// Sibling instance IDs differ under every node.
fn distinct_siblings(node: Option<&Node>, at: &str) -> Outcome {
    let Some(node) = node else {
        return Ok(());
    };
    let mut children = Vec::new();
    for prop in node.props.values() {
        collect(prop, &mut children);
    }
    let ids: BTreeSet<_> = children.iter().map(|c| &c.instance_id).collect();
    if ids.len() != children.len() {
        return Err(format!(
            "{at}: siblings under {} share an instance ID",
            node.path
        ));
    }
    children
        .iter()
        .try_for_each(|c| distinct_siblings(Some(c), at))
}

fn collect<'a>(prop: &'a Prop, out: &mut Vec<&'a Node>) {
    match prop {
        Prop::Child(child) => out.push(child),
        Prop::Children(children) => out.extend(children.iter()),
        Prop::List(items) => items.iter().for_each(|p| collect(p, out)),
        Prop::Object(members) => members.values().for_each(|p| collect(p, out)),
        Prop::Value(_) | Prop::Binding(_) | Prop::Action(_) => {}
    }
}
