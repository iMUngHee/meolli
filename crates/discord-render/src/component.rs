//! One builder per Discord catalog component: the catalog properties of a resolved node
//! turned into the fields of its Discord component (`docs/discord/catalog.md`, "Field
//! decisions").
//!
//! A dynamic value of the wrong JSON type leaves its field out; the Discord check refuses
//! such a surface before commit, so the gap never reaches a sent message.

use meolli_a2ui::{Node, NodeState, Prop};
use serde_json::{Map, Value, json};

use crate::render::{Emitter, Place, is_resolved};

/// Discord's `type` for a button.
pub(crate) const BUTTON: u64 = 2;
/// Discord's button style for a link button.
pub(crate) const LINK_STYLE: u64 = 5;
/// Discord's `type` for an item of an overflow menu.
pub(crate) const MENU_ITEM: u64 = 26;
/// Discord's style for a link item of an overflow menu.
pub(crate) const MENU_LINK_STYLE: u64 = 3;
/// Discord's `type`s for the string, user, role, mentionable and channel selects.
pub(crate) const SELECTS: [u64; 5] = [3, 5, 6, 7, 8];

impl Emitter {
    /// The component `node` emits: `None` for a node that is not resolved and a `Message`
    /// below the root.
    pub(crate) fn emit(&mut self, node: &Node) -> Option<Value> {
        if node.state != NodeState::Resolved {
            return None;
        }
        let kind = node.type_name.as_deref()?;
        if matches!(kind, "Modal" | "WebView") {
            return self.trigger(node);
        }
        let discord_type = discord_type(kind)?;
        let id = self.start(node);
        let mut out = Map::new();
        out.insert("type".into(), discord_type.into());
        out.insert("id".into(), id.into());
        match kind {
            "ActionRow" => {
                let components = self.children(node, "children");
                out.insert("components".into(), components.into());
            }
            "Container" => {
                let components = self.children(node, "children");
                out.insert("components".into(), components.into());
                put(&mut out, "accent_color", number(node, "accentColor"));
                put(&mut out, "spoiler", boolean(node, "spoiler"));
            }
            "Section" => {
                let components = self.children(node, "children");
                out.insert("components".into(), components.into());
                put(&mut out, "accessory", self.child(node, "accessory"));
            }
            "Collapsible" => {
                let items = self.items(node);
                out.insert("items".into(), items.into());
            }
            "OverflowMenu" => {
                let groups = self.groups(node);
                out.insert("groups".into(), groups.into());
            }
            "MenuActionItem" => self.menu_item(&mut out, id, node, node),
            "TextDisplay" => put(&mut out, "content", string(node, "content")),
            "Thumbnail" => {
                put(&mut out, "media", string(node, "url").as_deref().map(media));
                let own = value(node, "description");
                put(&mut out, "description", alt_text(own.as_ref(), node));
                put(&mut out, "spoiler", boolean(node, "spoiler"));
                let size = match string(node, "size").as_deref() {
                    Some("largeResponsive") => Some(0),
                    Some("large") => Some(1),
                    Some("mediumResponsive") => Some(2),
                    Some("medium") => Some(3),
                    Some("small") => Some(4),
                    _ => None,
                };
                put(&mut out, "size", size);
            }
            "MediaGallery" => put(&mut out, "items", gallery_items(node)),
            "File" => {
                put(&mut out, "file", string(node, "url").as_deref().map(media));
                put(&mut out, "spoiler", boolean(node, "spoiler"));
            }
            "Separator" => {
                put(&mut out, "divider", boolean(node, "divider"));
                let spacing = match string(node, "spacing").as_deref() {
                    Some("small") => Some(json!(1)),
                    Some("large") => Some(json!(2)),
                    _ => None,
                };
                put(&mut out, "spacing", spacing);
            }
            "Label" => {
                put(&mut out, "label", string(node, "label"));
                put(&mut out, "description", string(node, "description"));
                put(&mut out, "component", self.child(node, "child"));
            }
            "Button" => self.button(&mut out, id, node, node),
            _ => self.input(&mut out, id, node, kind),
        }
        Some(Value::Object(out))
    }

    /// The fields of an input: a select, text input, file upload, group or checkbox.
    fn input(&mut self, out: &mut Map<String, Value>, id: u32, node: &Node, kind: &str) {
        match kind {
            "TextInput" => self.text_input(out, id, node),
            "StringSelect" => {
                self.select(out, id, node);
                let selected = selection(node);
                put(
                    out,
                    "options",
                    options(node, &["label", "value", "description", "emoji"], |v| {
                        selected.iter().any(|s| s == v)
                    }),
                );
            }
            "UserSelect" => self.entity_select(out, id, node, Some("user")),
            "RoleSelect" => self.entity_select(out, id, node, Some("role")),
            "MentionableSelect" => self.entity_select(out, id, node, None),
            "ChannelSelect" => {
                self.entity_select(out, id, node, Some("channel"));
                put(out, "channel_types", value(node, "channelTypes"));
            }
            "FileUpload" => {
                self.control(out, id, node);
                put(out, "min_values", number(node, "minValues"));
                put(out, "max_values", number(node, "maxValues"));
                put(out, "required", boolean(node, "required"));
                put(out, "file_types", value(node, "fileTypes"));
            }
            "RadioGroup" => {
                self.control(out, id, node);
                let chosen = bound(node).and_then(|v| v.as_str().map(str::to_owned));
                put(
                    out,
                    "options",
                    options(node, &["value", "label", "description"], |v| {
                        chosen.as_deref() == Some(v)
                    }),
                );
                put(out, "required", boolean(node, "required"));
            }
            "CheckboxGroup" => {
                self.control(out, id, node);
                let selected = selection(node);
                put(
                    out,
                    "options",
                    options(node, &["value", "label", "description"], |v| {
                        selected.iter().any(|s| s == v)
                    }),
                );
                put(out, "min_values", number(node, "minValues"));
                put(out, "max_values", number(node, "maxValues"));
                put(out, "required", boolean(node, "required"));
            }
            "Checkbox" => {
                self.control(out, id, node);
                if bound(node) == Some(Value::Bool(true)) {
                    out.insert("default".into(), Value::Bool(true));
                }
            }
            "ColorPicker" => {
                self.control(out, id, node);
                put(out, "required", boolean(node, "required"));
                put(out, "default", bound(node).filter(Value::is_u64));
            }
            _ => {}
        }
    }

    /// The items of a `Collapsible`. They are entries of it, not components of their own.
    fn items(&mut self, collapsible: &Node) -> Vec<Value> {
        let Some(Prop::Children(items)) = collapsible.props.get("children") else {
            return Vec::new();
        };
        items
            .iter()
            .filter(|item| is_resolved(item, "CollapsibleItem"))
            .map(|item| {
                let mut out = Map::new();
                put(&mut out, "label", string(item, "label"));
                put(&mut out, "description", filled(item, "description"));
                put(&mut out, "expanded", boolean(item, "expanded"));
                let components = self.children(item, "children");
                out.insert("components".into(), components.into());
                Value::Object(out)
            })
            .collect()
    }

    /// The groups of an `OverflowMenu`: neighbouring items with the same `group`.
    fn groups(&mut self, menu: &Node) -> Vec<Value> {
        let Some(Prop::Children(items)) = menu.props.get("children") else {
            return Vec::new();
        };
        let mut groups: Vec<(Option<String>, Vec<Value>)> = Vec::new();
        for item in items {
            let labelled = match item.props.get("trigger") {
                Some(Prop::Child(trigger)) => trigger,
                _ => item,
            };
            let label = filled(labelled, "group");
            let Some(component) = self.emit(item) else {
                continue;
            };
            match groups.last_mut() {
                Some((last, components)) if *last == label => components.push(component),
                _ => groups.push((label, vec![component])),
            }
        }
        groups
            .into_iter()
            .map(|(label, components)| {
                let mut out = Map::new();
                put(&mut out, "label", label);
                out.insert("components".into(), components.into());
                Value::Object(out)
            })
            .collect()
    }

    /// The fields of a menu item; a click on one that is no link acts on `target`.
    fn menu_item(&mut self, out: &mut Map<String, Value>, id: u32, node: &Node, target: &Node) {
        let style = match string(node, "style").as_deref() {
            Some("danger") => 2,
            Some("link") => MENU_LINK_STYLE,
            _ => 1,
        };
        out.insert("style".into(), style.into());
        put(out, "label", string(node, "label"));
        put(out, "description", filled(node, "description"));
        put(out, "emoji", value(node, "emoji").filter(Value::is_object));
        if style == MENU_LINK_STYLE {
            put(out, "url", string(node, "url"));
        } else {
            self.control(out, id, target);
        }
        self.disabled(out, node);
    }

    /// A `Modal` in a message: its trigger, whose clicks open the modal.
    fn trigger(&mut self, modal: &Node) -> Option<Value> {
        let Some(Prop::Child(trigger)) = modal.props.get("trigger") else {
            return None;
        };
        let item = is_resolved(trigger, "MenuActionItem");
        if !item && !is_resolved(trigger, "Button") {
            return None;
        }
        let id = self.start(trigger);
        let mut out = Map::new();
        out.insert("type".into(), if item { MENU_ITEM } else { BUTTON }.into());
        out.insert("id".into(), id.into());
        if item {
            self.menu_item(&mut out, id, trigger, modal);
        } else {
            self.button(&mut out, id, trigger, modal);
        }
        Some(Value::Object(out))
    }

    /// A button's fields; a click on a non-link button acts on `target`.
    fn button(&mut self, out: &mut Map<String, Value>, id: u32, node: &Node, target: &Node) {
        let style = match string(node, "style").as_deref() {
            Some("primary") => 1,
            Some("success") => 3,
            Some("danger") => 4,
            Some("link") => LINK_STYLE,
            _ => 2,
        };
        out.insert("style".into(), style.into());
        put(out, "label", string(node, "label"));
        put(out, "emoji", value(node, "emoji").filter(Value::is_object));
        if style == LINK_STYLE {
            put(out, "url", string(node, "url"));
        } else {
            self.control(out, id, target);
        }
        self.disabled(out, node);
    }

    fn text_input(&mut self, out: &mut Map<String, Value>, id: u32, node: &Node) {
        self.control(out, id, node);
        let style = if string(node, "style").as_deref() == Some("paragraph") {
            2
        } else {
            1
        };
        out.insert("style".into(), style.into());
        put(out, "min_length", number(node, "minLength"));
        put(out, "max_length", number(node, "maxLength"));
        put(out, "required", boolean(node, "required"));
        let prefill = bound(node).filter(|v| v.as_str().is_some_and(|s| !s.is_empty()));
        put(out, "value", prefill);
        put(out, "placeholder", string(node, "placeholder"));
    }

    /// The fields every select has.
    fn select(&mut self, out: &mut Map<String, Value>, id: u32, node: &Node) {
        self.control(out, id, node);
        put(out, "placeholder", string(node, "placeholder"));
        put(out, "min_values", number(node, "minValues"));
        put(out, "max_values", number(node, "maxValues"));
        // Discord ignores `required` in messages, but its `min_values` rule reads it there
        // too (reference.mdx:313), so it is passed through everywhere.
        put(out, "required", boolean(node, "required"));
        self.disabled(out, node);
    }

    /// A user, role, mentionable or channel select. Its defaults come from the bound
    /// selection, typed by `kind`, or for a mentionable select by each entry's own `type`.
    fn entity_select(
        &mut self,
        out: &mut Map<String, Value>,
        id: u32,
        node: &Node,
        kind: Option<&str>,
    ) {
        self.select(out, id, node);
        let entries = bound(node)
            .and_then(|v| v.as_array().cloned())
            .unwrap_or_default();
        let defaults: Vec<Value> = entries
            .iter()
            .filter_map(|entry| {
                if let Some(kind) = kind {
                    return entry.as_str().map(|id| json!({"id": id, "type": kind}));
                }
                let id = entry.get("id").and_then(Value::as_str)?;
                let kind = entry.get("type").and_then(Value::as_str)?;
                matches!(kind, "user" | "role").then(|| json!({"id": id, "type": kind}))
            })
            .collect();
        // Discord's count range applies to `default_values` (reference.mdx:618), so an
        // empty selection sends none rather than an empty array.
        if !defaults.is_empty() {
            out.insert("default_values".into(), defaults.into());
        }
    }

    /// `disabled: true` for a disabled component in a message; Discord refuses `disabled`
    /// in a modal (reference.mdx:317).
    fn disabled(&self, out: &mut Map<String, Value>, node: &Node) {
        if matches!(self.place, Place::Message(_))
            && boolean(node, "disabled") == Some(Value::Bool(true))
        {
            out.insert("disabled".into(), Value::Bool(true));
        }
    }
}

/// Discord's component `type` for a catalog component that emits one of its own.
fn discord_type(kind: &str) -> Option<u64> {
    Some(match kind {
        "ActionRow" => 1,
        "Button" => BUTTON,
        "StringSelect" => 3,
        "TextInput" => 4,
        "UserSelect" => 5,
        "RoleSelect" => 6,
        "MentionableSelect" => 7,
        "ChannelSelect" => 8,
        "Section" => 9,
        "TextDisplay" => 10,
        "Thumbnail" => 11,
        "MediaGallery" => 12,
        "File" => 13,
        "Separator" => 14,
        "Container" => 17,
        "Label" => 18,
        "FileUpload" => 19,
        "RadioGroup" => 21,
        "CheckboxGroup" => 22,
        "Checkbox" => 23,
        "Collapsible" => 24,
        "OverflowMenu" => 25,
        "MenuActionItem" => MENU_ITEM,
        "ColorPicker" => 28,
        _ => return None,
    })
}

/// Alt text for media (F-RND-15, F-BP-07): the media's own description wins; without one,
/// the resolved `@accessibility.label` of `labelled`, the thumbnail itself or the gallery
/// that holds the item.
fn alt_text(own: Option<&Value>, labelled: &Node) -> Option<Value> {
    if let Some(own) = own.filter(|v| v.is_string()) {
        return Some(own.clone());
    }
    label(labelled).map(Value::String)
}

/// The resolved `@accessibility.label`.
pub(crate) fn label(node: &Node) -> Option<String> {
    let Some(Prop::Object(accessibility)) = node.props.get("@accessibility") else {
        return None;
    };
    match accessibility.get("label").and_then(plain)? {
        Value::String(label) => Some(label),
        _ => None,
    }
}

fn gallery_items(gallery: &Node) -> Option<Value> {
    let items = value(gallery, "items")?;
    let items = items
        .as_array()?
        .iter()
        .filter_map(|item| {
            let url = item.get("url").and_then(Value::as_str)?;
            let mut out = Map::new();
            out.insert("media".into(), media(url));
            put(
                &mut out,
                "description",
                alt_text(item.get("description"), gallery),
            );
            put(
                &mut out,
                "spoiler",
                item.get("spoiler").filter(|v| v.is_boolean()).cloned(),
            );
            Some(Value::Object(out))
        })
        .collect::<Vec<_>>();
    Some(items.into())
}

/// The options of a select or group, keeping only the keys the catalog defines (a bound
/// array comes from the agent's data model), each marked `default` when `chosen` holds
/// for its value.
fn options(node: &Node, keys: &[&str], chosen: impl Fn(&str) -> bool) -> Option<Value> {
    let options = value(node, "options")?;
    let options = options
        .as_array()?
        .iter()
        .filter_map(|option| {
            let option = option.as_object()?;
            let mut out = Map::new();
            for key in keys {
                put(&mut out, key, option.get(*key).cloned());
            }
            if option
                .get("value")
                .and_then(Value::as_str)
                .is_some_and(&chosen)
            {
                out.insert("default".into(), Value::Bool(true));
            }
            Some(Value::Object(out))
        })
        .collect::<Vec<_>>();
    Some(options.into())
}

fn media(url: &str) -> Value {
    json!({ "url": url })
}

/// The current value of an input's `value` binding; `None` when absent or `null`.
pub(crate) fn bound(node: &Node) -> Option<Value> {
    value(node, "value")
}

/// The strings in an input's bound selection.
fn selection(node: &Node) -> Vec<String> {
    bound(node)
        .and_then(|v| {
            v.as_array().map(|items| {
                items
                    .iter()
                    .filter_map(|item| item.as_str().map(str::to_owned))
                    .collect()
            })
        })
        .unwrap_or_default()
}

/// The resolved value of property `name`, as plain JSON; `None` when absent or `null`.
pub(crate) fn value(node: &Node, name: &str) -> Option<Value> {
    node.props
        .get(name)
        .and_then(plain)
        .filter(|v| !v.is_null())
}

pub(crate) fn string(node: &Node, name: &str) -> Option<String> {
    value(node, name).and_then(|v| v.as_str().map(str::to_owned))
}

/// An optional text that Discord takes only with at least one character.
fn filled(node: &Node, name: &str) -> Option<String> {
    string(node, name).filter(|text| !text.is_empty())
}

fn boolean(node: &Node, name: &str) -> Option<Value> {
    value(node, name).filter(Value::is_boolean)
}

fn number(node: &Node, name: &str) -> Option<Value> {
    value(node, name).filter(Value::is_number)
}

/// A resolved property as plain JSON; `None` for children and actions.
pub(crate) fn plain(prop: &Prop) -> Option<Value> {
    match prop {
        Prop::Value(value) => Some(value.clone()),
        Prop::Binding(binding) => Some(binding.value.clone()),
        Prop::List(items) => Some(items.iter().filter_map(plain).collect()),
        Prop::Object(fields) => Some(Value::Object(
            fields
                .iter()
                .filter_map(|(key, field)| plain(field).map(|v| (key.clone(), v)))
                .collect(),
        )),
        Prop::Action(_) | Prop::Child(_) | Prop::Children(_) => None,
    }
}

fn put(out: &mut Map<String, Value>, key: &str, value: Option<impl Into<Value>>) {
    if let Some(value) = value {
        out.insert(key.into(), value.into());
    }
}
