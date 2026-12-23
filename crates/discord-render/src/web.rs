//! A `WebView`: an app that a session wrote, opened from its trigger in a browser. The
//! message holds only the trigger; this reads the rest for whoever shows the app, and
//! decides which of the app's inputs were declared.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use meolli_a2ui::{MessageProcessor, Node, PROTOCOL_VERSION, Prop, Timestamp};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::component::{string, value};
use crate::render::find_component;
use crate::{DiscordCheck, FileRef, MAX_NODES};

/// A view with the values its bindings have now.
#[derive(Debug, Clone, PartialEq)]
pub struct WebView {
    surface_id: String,
    component_id: String,
    pub title: String,
    /// The address of the app's document, as `meolli attach` printed it.
    pub app: String,
    /// What the app is shown; null without a binding.
    pub data: Value,
    /// Where the session writes the number of the input it has answered.
    pub answered_path: Option<String>,
    /// That number.
    pub answered: Option<u64>,
    pub stream: Option<String>,
    inputs: Vec<Declared>,
}

/// An input of an app that its session declared.
#[derive(Debug, Clone, PartialEq)]
pub struct WebInput {
    /// The action message for the session.
    pub action: Value,
    /// It starts work, so the person confirms it in Discord first.
    pub confirm: bool,
}

/// The app sent something its session did not declare.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("the web view's session declared no such input")]
pub struct InputRefused;

#[derive(Debug, Clone, PartialEq, Deserialize)]
struct Declared {
    name: String,
    #[serde(default)]
    values: BTreeMap<String, Allowed>,
    #[serde(default)]
    confirm: bool,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(untagged)]
enum Allowed {
    Range { min: i64, max: i64 },
    Choices { choices: Vec<String> },
}

impl Allowed {
    fn holds(&self, value: &Value) -> bool {
        match self {
            Self::Range { min, max } => value
                .as_i64()
                .is_some_and(|number| (*min..=*max).contains(&number)),
            Self::Choices { choices } => value
                .as_str()
                .is_some_and(|text| choices.iter().any(|choice| choice == text)),
        }
    }
}

impl WebView {
    /// The action for an input of the app, which has exactly the declared values.
    ///
    /// # Errors
    ///
    /// No input of this name and with these values was declared.
    pub fn input(
        &self,
        name: &str,
        values: &BTreeMap<String, Value>,
        at: &Timestamp,
    ) -> Result<WebInput, InputRefused> {
        let input = self
            .inputs
            .iter()
            .find(|input| input.name == name)
            .ok_or(InputRefused)?;
        let declared = input.values.len() == values.len()
            && input
                .values
                .iter()
                .all(|(name, allowed)| values.get(name).is_some_and(|value| allowed.holds(value)));
        if !declared {
            return Err(InputRefused);
        }
        Ok(WebInput {
            action: json!({"version": PROTOCOL_VERSION, "action": {
                "name": name, "surfaceId": self.surface_id,
                "sourceComponentId": self.component_id,
                "timestamp": at.as_str(), "context": values,
            }}),
            confirm: input.confirm,
        })
    }
}

/// The view made from a component of a surface, or nothing when it is not shown now.
#[must_use]
pub fn web_view(
    p: &MessageProcessor<DiscordCheck>,
    surface_id: &str,
    component_id: &str,
) -> Option<WebView> {
    let tree = p.view(surface_id)?.resolve(MAX_NODES).ok()?;
    let node = find_component(tree.root.as_ref()?, "WebView", component_id)?;
    Some(WebView {
        surface_id: surface_id.to_owned(),
        component_id: component_id.to_owned(),
        title: string(node, "title")?,
        app: string(node, "app")?,
        data: value(node, "data").unwrap_or_default(),
        answered_path: answered_path(node),
        answered: value(node, "answered").as_ref().and_then(Value::as_u64),
        stream: string(node, "stream"),
        inputs: inputs(node),
    })
}

fn answered_path(node: &Node) -> Option<String> {
    match node.props.get("answered") {
        Some(Prop::Binding(binding)) => binding.write.clone(),
        _ => None,
    }
}

fn inputs(node: &Node) -> Vec<Declared> {
    value(node, "inputs")
        .and_then(|inputs| serde_json::from_value(inputs).ok())
        .unwrap_or_default()
}

fn is_document(name: &str) -> bool {
    Path::new(name)
        .extension()
        .is_some_and(|ending| ending == "html")
}

/// What is wrong with a view beyond its schema: a property and why.
pub(crate) fn problems(node: &Node) -> Vec<(&'static str, &'static str)> {
    let mut problems = Vec::new();
    let app = string(node, "app").unwrap_or_default();
    match FileRef::parse(&app) {
        None => problems.push((
            "/app",
            "app is the address that meolli attach printed (meolli-file:...)",
        )),
        Some(file) if !is_document(&file.name()) => {
            problems.push(("/app", "app is one HTML document whose name ends in .html"));
        }
        Some(_) => {}
    }
    let inputs = inputs(node);
    let names: BTreeSet<_> = inputs.iter().map(|input| &input.name).collect();
    if names.len() != inputs.len() {
        problems.push(("/inputs", "Each input name appears once"));
    }
    let empty = |allowed: &Allowed| matches!(allowed, Allowed::Range { min, max } if min > max);
    if inputs
        .iter()
        .flat_map(|input| input.values.values())
        .any(empty)
    {
        problems.push(("/inputs", "min is not above max"));
    }
    if inputs.iter().any(|input| !input.confirm) && answered_path(node).is_none() {
        problems.push((
            "/answered",
            "A view with inputs that need no confirmation has an answered path, where you write \
             the number of the input you have answered",
        ));
    }
    problems
}
