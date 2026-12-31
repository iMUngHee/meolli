//! The per-node rules of the Discord check over a resolved tree: slot and context rules,
//! minimums, bound values, upload forwarding, field lengths and item counts, and URLs
//! (`docs/discord/catalog.md`, "Slot rules and Discord limits"; `docs/discord/renderer.md`,
//! "Content policy").
//!
//! Findings name a node and a pointer inside its component, and a message that names the
//! property and the limit but never the value, so agent data such as a signed attachment
//! URL is not echoed.

use meolli_a2ui::{
    Binding, Component, Node, NodeState, Pointer, Prop, function_calls, resolve_path,
};
use serde_json::Value;

use crate::catalog;
use crate::component::{bound, label, string, value};
use crate::files::FileRef;
use crate::render::is_resolved;
use crate::shown;

/// One rule broken at one place.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Finding {
    /// The tree path of the node whose component breaks the rule.
    pub(crate) node_path: String,
    /// Where inside the component, such as `/children`.
    pub(crate) pointer: String,
    pub(crate) message: String,
}

impl Finding {
    pub(crate) fn new(node_path: impl Into<String>, pointer: &str, message: String) -> Self {
        Self {
            node_path: node_path.into(),
            pointer: pointer.to_owned(),
            message,
        }
    }
}

/// The length of `text` as the limits count it: Unicode scalar values.
pub(crate) fn text_length(text: &str) -> usize {
    text.chars().count()
}

/// Every finding below `root`: what a person sees in tree order, then what a press could show.
pub(crate) fn check_tree(root: &Node, send_data_model: bool) -> Vec<Finding> {
    let mut walker = Walker {
        findings: Vec::new(),
        send_data_model,
    };
    for node in shown::in_place_of(root) {
        walker.visit(&node, &Scope::default());
    }
    walker.unseen(root, None);
    walker.findings
}

/// Checks a component with only the properties and relationships known from the body.
pub(crate) fn check_literal_node(node: &Node) -> Vec<Finding> {
    let mut walker = Walker {
        findings: Vec::new(),
        send_data_model: true,
    };
    // A button without an action is valid when used as a modal trigger.
    walker.rules(
        node,
        &Scope {
            trigger: true,
            ..Scope::default()
        },
    );
    walker.findings
}

pub(crate) const SELECTS: [&str; 5] = [
    "StringSelect",
    "UserSelect",
    "RoleSelect",
    "MentionableSelect",
    "ChannelSelect",
];

/// What a node's position adds to its rules.
#[derive(Debug, Clone, Default)]
struct Scope {
    /// Inside a modal's content: the data pointers its action's context reads.
    modal_reads: Option<Vec<String>>,
    /// The node is a modal's trigger.
    trigger: bool,
}

/// The shape of one entry of a bound `options` or `items` array.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Text,
    Flag,
    Emoji,
}

/// What opens and closes a code block in Discord's Markdown.
const FENCE: &str = "```";

const SELECT_OPTION: &[(&str, Kind, bool)] = &[
    ("label", Kind::Text, true),
    ("value", Kind::Text, true),
    ("description", Kind::Text, false),
    ("emoji", Kind::Emoji, false),
];
const GROUP_OPTION: &[(&str, Kind, bool)] = &[
    ("value", Kind::Text, true),
    ("label", Kind::Text, true),
    ("description", Kind::Text, false),
];
const GALLERY_ITEM: &[(&str, Kind, bool)] = &[
    ("url", Kind::Text, true),
    ("description", Kind::Text, false),
    ("spoiler", Kind::Flag, false),
];

struct Walker {
    findings: Vec<Finding>,
    send_data_model: bool,
}

impl Walker {
    fn find(&mut self, node: &Node, pointer: &str, message: impl Into<String>) {
        self.findings
            .push(Finding::new(node.path.clone(), pointer, message.into()));
    }

    fn visit(&mut self, node: &Node, scope: &Scope) {
        if node.state != NodeState::Resolved {
            return;
        }
        self.rules(node, scope);
        let modal = is_resolved(node, "Modal");
        for (name, prop) in &node.props {
            let inner = Scope {
                modal_reads: if modal && name == "content" {
                    Some(action_reads(node))
                } else {
                    scope.modal_reads.clone()
                },
                trigger: name == "trigger" && (modal || is_resolved(node, "WebView")),
            };
            match prop {
                Prop::Child(child) => self.visit(child, &inner),
                Prop::Children(children) => children.iter().for_each(|c| self.visit(c, &inner)),
                _ => {}
            }
        }
    }

    /// Checks every `Show` and `Pages` below `node` and the children they do not show now.
    /// `holder` is the component around them that Discord sees.
    fn unseen(&mut self, node: &Node, holder: Option<&str>) {
        let kind = node.type_name.as_deref().unwrap_or_default();
        if shown::is_wrapper(node) {
            let hidden: Vec<&Node> = if kind == "Show" {
                self.compares(node);
                let hidden = if shown::matches(node) {
                    &[]
                } else {
                    shown::children(node)
                };
                hidden.iter().collect()
            } else {
                if value(node, "page").is_some_and(|page| !page.is_u64()) {
                    self.find(node, "/page", "The bound page is a whole number from 1");
                }
                shown::Paged::of(node).elsewhere().collect()
            };
            for child in hidden {
                for node in shown::in_place_of(child) {
                    self.visit(&node, &Scope::default());
                }
            }
            if let Some(holder) = holder {
                self.fit(node, holder);
            }
        } else if node.state == NodeState::Resolved && shown::in_place_of(node).is_empty() {
            // It is left out only because its children are, which is no mistake.
            let before = self.findings.len();
            self.visit(&shown::emptied(node), &Scope::default());
            let own = self.findings.split_off(before);
            let own = own
                .into_iter()
                .filter(|f| f.node_path != node.path || f.pointer != "/children");
            self.findings.extend(own);
        }
        let holder = if shown::is_wrapper(node) {
            holder
        } else {
            Some(kind)
        };
        for prop in node.props.values() {
            match prop {
                Prop::Child(child) => self.unseen(child, holder),
                Prop::Children(all) => all.iter().for_each(|child| self.unseen(child, holder)),
                _ => {}
            }
        }
    }

    /// The core allows a type inside `Show` and `Pages` wherever they are, so what they hold
    /// is compared with the component that shows it.
    fn fit(&mut self, wrapper: &Node, holder: &str) {
        let catalog = catalog();
        for child in shown::children(wrapper) {
            let kind = child.type_name.as_deref().unwrap_or_default();
            let parents = catalog
                .components()
                .get(kind)
                .and_then(Component::allowed_parents);
            if parents.is_some_and(|parents| parents.iter().all(|parent| parent != holder)) {
                self.find(
                    child,
                    "",
                    format!("{kind} is not allowed in the {holder} that shows it"),
                );
            }
        }
    }

    fn compares(&mut self, show: &Node) {
        for name in ["value", "matches"] {
            // The core resolves a call to null, which the schema does not take as a literal.
            let call = Binding {
                value: Value::Null,
                write: None,
            };
            if show.props.get(name) == Some(&Prop::Binding(call)) {
                self.find(
                    show,
                    &format!("/{name}"),
                    "A Show cannot compare the result of a function",
                );
            }
        }
    }

    fn rules(&mut self, node: &Node, scope: &Scope) {
        let kind = node.type_name.as_deref().unwrap_or_default();
        match kind {
            "File" => {
                if let Some(url) = self.text(node, "url", true)
                    && FileRef::parse(&url).is_none()
                {
                    self.find(
                        node,
                        "/url",
                        "A File shows a file that meolli attach copied, by the address it printed",
                    );
                }
            }
            "Message" => {
                if resolved(node, "children").is_empty() {
                    self.find(node, "/children", "A message needs at least one component");
                }
            }
            "ActionRow" => self.action_row(node),
            "Section" => self.section(node),
            "Collapsible" => self.count(
                node,
                "/children",
                resolved(node, "children").len(),
                1,
                10,
                "A collapsible holds 1-10 items",
            ),
            "CollapsibleItem" => {
                if resolved(node, "children").is_empty() {
                    self.find(
                        node,
                        "/children",
                        "A collapsible item needs at least one component",
                    );
                }
                self.text_limit(node, "label", true, 100);
                self.text_limit(node, "description", false, 100);
            }
            "OverflowMenu" => self.menu(node),
            "MenuActionItem" => {
                self.action_or_link(node, scope);
                self.text_limit(node, "label", true, 80);
                self.text_limit(node, "group", false, 80);
                self.text_limit(node, "description", false, 100);
            }
            "Modal" => self.modal(node),
            "WebView" => self.web_view(node),
            "Button" => {
                self.action_or_link(node, scope);
                self.text_limit(node, "label", false, 80);
                if node.props.contains_key("pressed") && !shown::sends_event(node) {
                    self.find(node, "/pressed", "pressed needs an action with an event");
                }
            }
            "TextDisplay" => {
                if let Some(content) = self.text(node, "content", true)
                    && !links_use_https(&content)
                {
                    self.find(node, "/content", "Links in a text display must use https");
                }
            }
            "Thumbnail" => self.thumbnail(node),
            "MediaGallery" => self.gallery(node),
            "Label" => {
                self.text_limit(node, "label", true, 45);
                self.text_limit(node, "description", false, 100);
            }
            "TextInput" => self.text_input(node),
            "FileUpload" => self.file_upload(node, scope),
            "RadioGroup" => self.radio_group(node),
            "CheckboxGroup" => self.checkbox_group(node),
            "Checkbox" => {
                if !bound(node).is_none_or(|v| v.is_boolean()) {
                    self.find(node, "/value", "A checkbox's bound value is a boolean");
                }
            }
            "ColorPicker" => {
                if bound(node).is_some_and(|v| v.as_u64().is_none_or(|color| color > 0xFF_FFFF)) {
                    self.find(
                        node,
                        "/value",
                        "A color picker's bound value is an integer from 0 to 16777215",
                    );
                }
            }
            select if SELECTS.contains(&select) => self.select(node, scope),
            _ => {}
        }
    }

    fn action_row(&mut self, node: &Node) {
        let children = resolved(node, "children");
        let buttons = (1..=5).contains(&children.len())
            && children
                .iter()
                .all(|c| is_resolved(c, "OverflowMenu") || acts_as(c, "Button"));
        let select = children.len() == 1 && is_select(children[0]);
        if !buttons && !select {
            self.find(
                node,
                "/children",
                "An action row holds 1-5 buttons, overflow menus or modals opened by a button, or exactly one select",
            );
        }
    }

    fn section(&mut self, node: &Node) {
        let children = resolved(node, "children");
        if !(1..=3).contains(&children.len())
            || !children.iter().all(|c| is_resolved(c, "TextDisplay"))
        {
            self.find(node, "/children", "A section holds 1-3 text displays");
        }
        let accessory = child(node, "accessory");
        if !accessory.is_some_and(|a| {
            is_resolved(a, "Thumbnail") || is_resolved(a, "OverflowMenu") || acts_as(a, "Button")
        }) {
            self.find(
                node,
                "/accessory",
                "A section's accessory is a button, a thumbnail, an overflow menu or a modal opened by a button",
            );
        }
    }

    fn menu(&mut self, node: &Node) {
        let items = resolved(node, "children");
        if !(1..=8).contains(&items.len()) || !items.iter().all(|c| acts_as(c, "MenuActionItem")) {
            self.find(
                node,
                "/children",
                "An overflow menu holds 1-8 items: menu action items, or modals opened by one",
            );
        }
    }

    fn trigger(&mut self, node: &Node, message: &str) {
        if !child(node, "trigger").is_some_and(|t| {
            (is_resolved(t, "Button") || is_resolved(t, "MenuActionItem"))
                && !is_link(t)
                && !t.props.contains_key("action")
        }) {
            self.find(node, "/trigger", message);
        }
    }

    fn web_view(&mut self, node: &Node) {
        self.trigger(
            node,
            "A web view's trigger is a button or menu item that is no link and has no action",
        );
        self.text_limit(node, "title", true, 80);
        for (pointer, message) in crate::web::problems(node) {
            self.find(node, pointer, message);
        }
    }

    fn modal(&mut self, node: &Node) {
        self.trigger(
            node,
            "A modal's trigger is a button or menu item that is no link and has no action",
        );
        let content = resolved(node, "content");
        if !(1..=5).contains(&content.len())
            || !content
                .iter()
                .all(|c| is_resolved(c, "Label") || is_resolved(c, "TextDisplay"))
        {
            self.find(
                node,
                "/content",
                "A modal holds 1-5 labels or text displays",
            );
        }
        self.text_limit(node, "title", true, 45);
    }

    /// The action or URL a button or menu item needs.
    fn action_or_link(&mut self, node: &Node, scope: &Scope) {
        let has_action = node.props.contains_key("action");
        if is_link(node) {
            if has_action {
                self.find(node, "/action", "A link has no action");
            }
            if let Some(url) = self.text(node, "url", true) {
                self.link(node, &url);
            }
        } else {
            if !has_action && !scope.trigger {
                self.find(
                    node,
                    "/action",
                    "A button or menu item needs an action unless it opens a modal or a web view",
                );
            }
            if node.props.contains_key("url") {
                self.find(node, "/url", "Only a link has a url");
            }
        }
        self.set_value(node);
    }

    fn set_value(&mut self, node: &Node) {
        let Some((call, scope)) = shown::set_value_call(node) else {
            return;
        };
        let path = call.pointer("/args/path").and_then(Value::as_str);
        if path.is_none_or(|path| Pointer::parse(&resolve_path(path, scope)).is_err()) {
            self.find(
                node,
                "/action",
                "setValue needs a path that is a JSON Pointer",
            );
        }
        if call
            .pointer("/args/value")
            .is_some_and(|value| !function_calls(value).is_empty())
        {
            self.find(
                node,
                "/action",
                "setValue cannot write the result of a function",
            );
        }
    }

    fn thumbnail(&mut self, node: &Node) {
        if let Some(url) = self.text(node, "url", true) {
            self.media(node, "/url", &url);
        }
        let own = self.text_limit(node, "description", false, 1024);
        let label = label(node);
        if own.is_none() {
            self.alt_label_limit(node, label.as_deref());
        }
    }

    fn gallery(&mut self, node: &Node) {
        let label = label(node);
        let Some((items, bound)) = self.entries(node, "items", GALLERY_ITEM) else {
            return;
        };
        self.count(
            node,
            "/items",
            items.len(),
            1,
            10,
            "A media gallery has 1-10 items",
        );
        let mut unlabelled = false;
        for (i, item) in items.iter().enumerate() {
            let at = |key: &str| {
                if bound {
                    "/items".to_owned()
                } else {
                    format!("/items/{i}/{key}")
                }
            };
            if let Some(url) = item.get("url").and_then(Value::as_str) {
                self.media(node, &at("url"), url);
            }
            match item.get("description").and_then(Value::as_str) {
                Some(text) if text_length(text) > 1024 => self.find(
                    node,
                    &at("description"),
                    "Alt text holds at most 1024 characters",
                ),
                Some(_) => {}
                None => unlabelled = true,
            }
        }
        if unlabelled {
            self.alt_label_limit(node, label.as_deref());
        }
    }

    fn text_input(&mut self, node: &Node) {
        match bound(node) {
            None => {}
            Some(Value::String(text)) => {
                if text_length(&text) > 4000 {
                    self.find(
                        node,
                        "/value",
                        "A text input's value holds at most 4000 characters",
                    );
                }
            }
            Some(_) => self.find(node, "/value", "A text input's bound value is a string"),
        }
        self.text_limit(node, "placeholder", false, 100);
    }

    fn file_upload(&mut self, node: &Node, scope: &Scope) {
        self.minimums(node, 1);
        if !bound(node).is_none_or(|v| is_list_of(&v, is_attachment)) {
            self.find(
                node,
                "/value",
                "A file upload's bound value is a list of attachments",
            );
        }
        if let Some(Value::Array(types)) = value(node, "fileTypes")
            && types.len() > 10
        {
            self.find(
                node,
                "/fileTypes",
                "A file upload has at most 10 file type filters",
            );
        }
        let write = match node.props.get("value") {
            Some(Prop::Binding(binding)) => binding.write.clone(),
            _ => None,
        };
        let reads = scope.modal_reads.as_deref().unwrap_or_default();
        if let Some(write) = write
            && !self.send_data_model
            && !reads.iter().any(|read| covers(read, &write))
        {
            self.find(
                node,
                "/value",
                "Uploaded files never reach the agent: read the upload's path in the modal's action context, or set sendDataModel",
            );
        }
    }

    fn radio_group(&mut self, node: &Node) {
        let Some(values) =
            self.options(node, GROUP_OPTION, 2, 10, "A radio group has 2-10 options")
        else {
            return;
        };
        match bound(node) {
            None => {}
            Some(Value::String(chosen)) => {
                if !values.contains(&chosen) {
                    self.find(
                        node,
                        "/value",
                        "The bound value names an option not in options",
                    );
                }
            }
            Some(_) => self.find(node, "/value", "A radio group's bound value is a string"),
        }
    }

    fn checkbox_group(&mut self, node: &Node) {
        let Some(values) = self.options(
            node,
            GROUP_OPTION,
            1,
            10,
            "A checkbox group has 1-10 options",
        ) else {
            return;
        };
        self.minimums(node, values.len());
        self.chosen_in(
            node,
            &values,
            "A checkbox group's bound value is a list of strings",
        );
    }

    fn select(&mut self, node: &Node, scope: &Scope) {
        if scope.modal_reads.is_some() && node.props.contains_key("disabled") {
            self.find(node, "/disabled", "A select in a modal cannot be disabled");
        }
        if scope.modal_reads.is_some() && node.props.contains_key("action") {
            self.find(
                node,
                "/action",
                "A select in a modal has no action of its own: the modal's action reports the submit",
            );
        }
        self.text_limit(node, "placeholder", false, 150);
        let (min, max) = self.minimums(node, 1);
        let kind = node.type_name.as_deref().unwrap_or_default();
        if kind == "StringSelect" {
            if let Some(values) = self.options(
                node,
                SELECT_OPTION,
                1,
                25,
                "A string select has 1-25 options",
            ) {
                self.chosen_in(
                    node,
                    &values,
                    "A string select's bound value is a list of strings",
                );
            }
            return;
        }
        let entries = match bound(node) {
            None => return,
            Some(Value::Array(entries)) => entries,
            Some(_) => {
                self.find(node, "/value", "An entity select's bound value is a list");
                return;
            }
        };
        let typed = if kind == "MentionableSelect" {
            entries.iter().all(is_mention)
        } else {
            entries.iter().all(Value::is_string)
        };
        if !typed {
            let message = if kind == "MentionableSelect" {
                "A mentionable select's bound value is a list of {id, type} with type user or role"
            } else {
                "An entity select's bound value is a list of ID strings"
            };
            self.find(node, "/value", message);
        } else if !entries.is_empty() && !(min..=max).contains(&entries.len()) {
            self.find(
                node,
                "/value",
                "The bound selection has fewer entries than minValues or more than maxValues",
            );
        }
    }

    /// Checks `minValues` against `required` and `maxValues`, returning both with
    /// Discord's defaults (1, and `default_max`).
    fn minimums(&mut self, node: &Node, default_max: usize) -> (usize, usize) {
        let number = |name| {
            value(node, name)
                .and_then(|v| v.as_u64())
                .and_then(|n| usize::try_from(n).ok())
        };
        let min = number("minValues").unwrap_or(1);
        let max = number("maxValues").unwrap_or(default_max);
        let required = value(node, "required").and_then(|v| v.as_bool()) != Some(false);
        if min == 0 && required {
            self.find(node, "/minValues", "minValues 0 needs required false");
        }
        if min > max {
            self.find(node, "/minValues", "minValues is above maxValues");
        }
        (min, max)
    }

    /// The option values of a select or group, after checking the options' shape, count
    /// and field lengths; `None` when they cannot be read.
    fn options(
        &mut self,
        node: &Node,
        shape: &[(&str, Kind, bool)],
        least: usize,
        most: usize,
        message: &str,
    ) -> Option<Vec<String>> {
        let (options, bound) = self.entries(node, "options", shape)?;
        self.count(node, "/options", options.len(), least, most, message);
        let mut values = Vec::new();
        for (i, option) in options.iter().enumerate() {
            for key in ["label", "value", "description"] {
                let Some(text) = option.get(key).and_then(Value::as_str) else {
                    continue;
                };
                if text_length(text) > 100 {
                    let at = if bound {
                        "/options".to_owned()
                    } else {
                        format!("/options/{i}/{key}")
                    };
                    self.find(
                        node,
                        &at,
                        format!("An option's {key} holds at most 100 characters"),
                    );
                }
            }
            if let Some(value) = option.get("value").and_then(Value::as_str) {
                values.push(value.to_owned());
            }
        }
        Some(values)
    }

    /// Checks that a bound selection is a list of strings naming options in `values`.
    fn chosen_in(&mut self, node: &Node, values: &[String], type_message: &str) {
        match bound(node) {
            None => {}
            Some(Value::Array(chosen)) if chosen.iter().all(Value::is_string) => {
                if !chosen
                    .iter()
                    .filter_map(Value::as_str)
                    .all(|c| values.iter().any(|v| v == c))
                {
                    self.find(
                        node,
                        "/value",
                        "The bound value names an option not in options",
                    );
                }
            }
            Some(_) => self.find(node, "/value", type_message),
        }
    }

    /// The entries of the array property `name` and whether it is a data binding. A bound
    /// array must hold entries of `shape`; a literal one was checked by the schema.
    fn entries(
        &mut self,
        node: &Node,
        name: &str,
        shape: &[(&str, Kind, bool)],
    ) -> Option<(Vec<Value>, bool)> {
        // A literal array resolves as a binding without a write target.
        let bound = matches!(node.props.get(name), Some(Prop::Binding(b)) if b.write.is_some());
        let entries = value(node, name);
        let Some(Value::Array(entries)) = entries else {
            self.find(node, &format!("/{name}"), format!("{name} must be a list"));
            return None;
        };
        if bound && !entries.iter().all(|e| fits(e, shape)) {
            self.find(
                node,
                &format!("/{name}"),
                format!("The bound {name} must be a list of objects with the catalog's fields"),
            );
            return None;
        }
        Some((entries, bound))
    }

    fn count(
        &mut self,
        node: &Node,
        pointer: &str,
        n: usize,
        least: usize,
        most: usize,
        message: &str,
    ) {
        if !(least..=most).contains(&n) {
            self.find(node, pointer, message);
        }
    }

    /// The text of the dynamic property `name`, reporting a missing one when `required`.
    fn text(&mut self, node: &Node, name: &str, required: bool) -> Option<String> {
        let text = string(node, name);
        if text.is_none() && required {
            self.find(
                node,
                &format!("/{name}"),
                format!("{name} must resolve to text"),
            );
        }
        text
    }

    fn text_limit(
        &mut self,
        node: &Node,
        name: &str,
        required: bool,
        most: usize,
    ) -> Option<String> {
        let text = self.text(node, name, required)?;
        if required && text.is_empty() {
            self.find(
                node,
                &format!("/{name}"),
                format!("{name} must not be empty"),
            );
        }
        if text_length(&text) > most {
            self.find(
                node,
                &format!("/{name}"),
                format!("{name} holds at most {most} characters"),
            );
        }
        Some(text)
    }

    /// The label used as alt text where no description is given (F-RND-15).
    fn alt_label_limit(&mut self, node: &Node, label: Option<&str>) {
        if label.is_some_and(|l| text_length(l) > 1024) {
            self.find(
                node,
                "/@accessibility/label",
                "Alt text holds at most 1024 characters",
            );
        }
    }

    fn media(&mut self, node: &Node, pointer: &str, url: &str) {
        if !is_https(url) && FileRef::parse(url).is_none() {
            self.find(
                node,
                pointer,
                "A media URL must use https or be an address that meolli attach printed",
            );
        }
    }

    fn link(&mut self, node: &Node, url: &str) {
        if !is_https(url) {
            self.find(node, "/url", "A link URL must use https");
        }
        if text_length(url) > 512 {
            self.find(node, "/url", "A link URL holds at most 512 characters");
        }
    }
}

fn resolved<'n>(node: &'n Node, name: &str) -> Vec<&'n Node> {
    match node.props.get(name) {
        Some(Prop::Children(children)) => children
            .iter()
            .filter(|c| c.state == NodeState::Resolved)
            .collect(),
        _ => Vec::new(),
    }
}

fn child<'n>(node: &'n Node, name: &str) -> Option<&'n Node> {
    match node.props.get(name) {
        Some(Prop::Child(child)) if child.state == NodeState::Resolved => Some(child),
        _ => None,
    }
}

fn is_select(node: &Node) -> bool {
    SELECTS.iter().any(|t| is_resolved(node, t))
}

/// Whether `node` is a component of type `kind`, or a modal or web view that one opens.
fn acts_as(node: &Node, kind: &str) -> bool {
    is_resolved(node, kind)
        || (is_resolved(node, "Modal") || is_resolved(node, "WebView"))
            && child(node, "trigger").is_none_or(|trigger| is_resolved(trigger, kind))
}

fn is_link(node: &Node) -> bool {
    value(node, "style").as_ref().and_then(Value::as_str) == Some("link")
}

/// The absolute data pointers a modal's action context reads.
fn action_reads(modal: &Node) -> Vec<String> {
    // The same reading as the core's `resolve_value`: an object whose only key is `@path`
    // is a binding; other objects and arrays are resolved element by element.
    fn collect(value: &Value, out: &mut Vec<String>) {
        match value {
            Value::Object(fields) => {
                if let (Some(Value::String(path)), 1) = (fields.get("@path"), fields.len()) {
                    out.push(path.clone());
                } else {
                    fields.values().for_each(|v| collect(v, out));
                }
            }
            Value::Array(items) => items.iter().for_each(|v| collect(v, out)),
            _ => {}
        }
    }
    let Some(Prop::Action(action)) = modal.props.get("action") else {
        return Vec::new();
    };
    let mut paths = Vec::new();
    if let Some(context) = action.action().pointer("/event/context") {
        collect(context, &mut paths);
    }
    paths
        .iter()
        .map(|p| resolve_path(p, action.data_path()))
        .collect()
}

/// Whether reading `read` includes the data at `write`.
fn covers(read: &str, write: &str) -> bool {
    read.is_empty()
        || read == "/"
        || read == write
        || write
            .strip_prefix(read)
            .is_some_and(|rest| rest.starts_with('/'))
}

fn is_list_of(value: &Value, item: fn(&Value) -> bool) -> bool {
    value.as_array().is_some_and(|items| items.iter().all(item))
}

fn is_attachment(value: &Value) -> bool {
    let text = |key| value.get(key).is_some_and(Value::is_string);
    text("id")
        && text("filename")
        && text("url")
        && value
            .get("contentType")
            .is_some_and(|v| v.is_string() || v.is_null())
        && value.get("size").is_some_and(Value::is_number)
}

fn is_mention(value: &Value) -> bool {
    value.get("id").is_some_and(Value::is_string)
        && matches!(
            value.get("type").and_then(Value::as_str),
            Some("user" | "role")
        )
}

/// Whether `entry` is an object with exactly the fields `shape` allows, typed as it says.
fn fits(entry: &Value, shape: &[(&str, Kind, bool)]) -> bool {
    let Some(fields) = entry.as_object() else {
        return false;
    };
    let known = fields
        .keys()
        .all(|k| shape.iter().any(|(name, ..)| name == k));
    known
        && shape
            .iter()
            .all(|(name, kind, required)| match fields.get(*name) {
                None => !required,
                Some(field) => match kind {
                    Kind::Text => field.is_string(),
                    Kind::Flag => field.is_boolean(),
                    Kind::Emoji => is_emoji(field),
                },
            })
}

fn is_emoji(value: &Value) -> bool {
    value.as_object().is_some_and(|fields| {
        fields.iter().all(|(key, field)| match key.as_str() {
            "id" | "name" => field.is_string(),
            "animated" => field.is_boolean(),
            _ => false,
        })
    })
}

fn is_https(url: &str) -> bool {
    url.get(..8)
        .is_some_and(|scheme| scheme.eq_ignore_ascii_case("https://"))
}

/// Whether every `scheme://` in `text` is `https://` and every Markdown link target
/// `](...)` starts with `https:` (`docs/discord/renderer.md`, "Content policy"). Discord makes
/// no link in a code block, but only a text that is one block as a whole is known to be one.
pub(crate) fn links_use_https(text: &str) -> bool {
    is_code_block(text) || prose_links_use_https(text)
}

fn is_code_block(text: &str) -> bool {
    text.strip_prefix(FENCE)
        .and_then(|rest| {
            rest.strip_suffix(FENCE)?
                .strip_suffix('\n')?
                .split_once('\n')
        })
        .is_some_and(|(language, code)| {
            language.chars().all(|c| c.is_ascii_alphanumeric()) && !code.contains(FENCE)
        })
}

fn prose_links_use_https(text: &str) -> bool {
    let schemes_ok = text.match_indices("://").all(|(at, _)| {
        let scheme: String = text[..at]
            .chars()
            .rev()
            .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '.' | '-'))
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        scheme.is_empty() || scheme.eq_ignore_ascii_case("https")
    });
    let targets_ok = text.match_indices("](").all(|(at, _)| {
        let target = text[at + 2..].trim_start();
        let target = target.strip_prefix('<').unwrap_or(target);
        target
            .get(..6)
            .is_some_and(|scheme| scheme.eq_ignore_ascii_case("https:"))
    });
    schemes_ok && targets_ok
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_in_text_must_use_https() {
        assert!(links_use_https(
            "see https://example.com and [docs](https://example.com/d)"
        ));
        assert!(links_use_https(
            "[docs](<HTTPS://example.com/d>) plain text"
        ));
        assert!(!links_use_https("see http://example.com"));
        assert!(!links_use_https("a ftp://host link"));
        assert!(!links_use_https("[x](javascript:alert(1))"));
        assert!(!links_use_https("[x](example.com)"));
        assert!(links_use_https("no links at all: 3 < 4"));
        assert!(links_use_https("```sh\ncurl http://localhost\n```"));
        for no_block in [
            "```sh\ntrue\n```\nsee http://a.example",
            "see http://a.example\n```sh\ntrue\n```",
            "```\nhttp://a.example",
            "```http://a.example```",
            "\\```\nhttp://a.example\n\\```",
            "`` ``` `` http://a.example `` ``` ``",
            "```\na ``` http://a.example ``` b\n```",
            "`` \n```\n``\nhttp://a.example\n```",
        ] {
            assert!(!links_use_https(no_block), "{no_block}");
        }
    }

    #[test]
    fn reads_cover_their_descendants() {
        assert!(covers("/files", "/files"));
        assert!(covers("/form", "/form/files"));
        assert!(covers("/", "/files"));
        assert!(covers("", "/files"));
        assert!(!covers("/file", "/files"));
        assert!(!covers("/files/0", "/files"));
    }
}
