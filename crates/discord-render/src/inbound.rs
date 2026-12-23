//! The `data` of a component or modal-submit interaction, read once into typed values
//! (`docs/discord/catalog.md`, the Inbound rows of "Field decisions"). Nothing else in
//! the crate reads interaction JSON.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Map, Value};

/// The `custom_id` of an interaction's `data`, which the caller looks its stored entry up
/// by.
#[must_use]
pub fn token(data: &Value) -> Option<&str> {
    data.get("custom_id").and_then(Value::as_str)
}

/// IDs Discord resolved for an interaction (interactions/receiving-and-responding.mdx,
/// "Resolved Data Structure").
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Resolved {
    pub(crate) users: BTreeSet<String>,
    pub(crate) roles: BTreeSet<String>,
    pub(crate) attachments: BTreeMap<String, Map<String, Value>>,
}

impl Resolved {
    fn parse(data: &Value) -> Self {
        let keys = |name: &str| -> BTreeSet<String> {
            data.pointer(&format!("/resolved/{name}"))
                .and_then(Value::as_object)
                .map_or_else(BTreeSet::new, |map| map.keys().cloned().collect())
        };
        let attachments = data
            .pointer("/resolved/attachments")
            .and_then(Value::as_object)
            .map_or_else(BTreeMap::new, |map| {
                map.iter()
                    .filter_map(|(id, a)| a.as_object().map(|a| (id.clone(), a.clone())))
                    .collect()
            });
        Self {
            users: keys("users"),
            roles: keys("roles"),
            attachments,
        }
    }
}

/// What a person entered in one input.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Answer {
    /// A text input's text.
    Text(String),
    /// The chosen values of a select or checkbox group, or a file upload's attachment IDs.
    Values(Vec<String>),
    /// A radio group's choice.
    Choice(Option<String>),
    /// A checkbox's state.
    Checked(bool),
    /// A color picker's color.
    Color(Option<u64>),
}

/// The `data` of a message component interaction (a click on a button or menu item, or a select change).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ComponentData {
    pub(crate) values: Vec<String>,
    pub(crate) resolved: Resolved,
}

impl ComponentData {
    /// `None` when `values` is present but not a list of strings.
    pub(crate) fn parse(data: &Value) -> Option<Self> {
        let values = match data.get("values") {
            None => Vec::new(),
            Some(values) => strings(values)?,
        };
        Some(Self {
            values,
            resolved: Resolved::parse(data),
        })
    }
}

/// One input of a submitted modal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Submitted {
    pub(crate) custom_id: String,
    pub(crate) answer: Answer,
}

/// The `data` of a modal submit: each `Label` wraps its input's answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ModalData {
    pub(crate) inputs: Vec<Submitted>,
    pub(crate) resolved: Resolved,
}

impl ModalData {
    /// `None` when an input's answer does not have the shape of its type
    /// (components/reference.mdx, the interaction response structures).
    pub(crate) fn parse(data: &Value) -> Option<Self> {
        let mut inputs = Vec::new();
        let components = data.get("components").and_then(Value::as_array);
        for component in components.into_iter().flatten() {
            let Some(input) = component.get("component") else {
                continue;
            };
            let custom_id = input.get("custom_id").and_then(Value::as_str)?.to_owned();
            let answer = match input.get("type").and_then(Value::as_u64)? {
                4 => Answer::Text(input.get("value")?.as_str()?.to_owned()),
                21 => match input.get("value") {
                    None | Some(Value::Null) => Answer::Choice(None),
                    Some(value) => Answer::Choice(Some(value.as_str()?.to_owned())),
                },
                23 => Answer::Checked(input.get("value")?.as_bool()?),
                28 => match input.get("value") {
                    None | Some(Value::Null) => Answer::Color(None),
                    Some(value) => Answer::Color(Some(value.as_u64()?)),
                },
                _ => Answer::Values(strings(input.get("values")?)?),
            };
            inputs.push(Submitted { custom_id, answer });
        }
        Some(Self {
            inputs,
            resolved: Resolved::parse(data),
        })
    }
}

fn strings(value: &Value) -> Option<Vec<String>> {
    value
        .as_array()?
        .iter()
        .map(|v| v.as_str().map(str::to_owned))
        .collect()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn component_data_reads_values_and_resolved_ids() {
        let data = json!({"custom_id": "7.1.3", "component_type": 7, "values": ["1", "2"],
            "resolved": {"users": {"1": {}}, "roles": {"2": {}}}});
        assert_eq!(token(&data), Some("7.1.3"));
        let read = ComponentData::parse(&data).unwrap();
        assert_eq!(read.values, ["1", "2"]);
        assert!(read.resolved.users.contains("1") && read.resolved.roles.contains("2"));
        assert_eq!(
            ComponentData::parse(&json!({"custom_id": "x"}))
                .unwrap()
                .values,
            Vec::<String>::new()
        );
        assert!(ComponentData::parse(&json!({"values": [1]})).is_none());
    }

    #[test]
    fn modal_data_reads_each_label_answer() {
        let data = json!({"custom_id": "m.1", "components": [
            {"type": 18, "id": 1, "component": {"type": 4, "id": 2, "custom_id": "2", "value": "hi"}},
            {"type": 18, "id": 3, "component": {"type": 21, "id": 4, "custom_id": "4", "value": null}},
            {"type": 18, "id": 5, "component": {"type": 23, "id": 6, "custom_id": "6", "value": true}},
            {"type": 18, "id": 7, "component": {"type": 19, "id": 8, "custom_id": "8", "values": ["99"]}},
            {"type": 10, "id": 9}
        ], "resolved": {"attachments": {"99": {"id": "99", "filename": "a.png"}}}});
        let read = ModalData::parse(&data).unwrap();
        let answers: Vec<_> = read
            .inputs
            .iter()
            .map(|i| (i.custom_id.as_str(), i.answer.clone()))
            .collect();
        assert_eq!(
            answers,
            [
                ("2", Answer::Text("hi".into())),
                ("4", Answer::Choice(None)),
                ("6", Answer::Checked(true)),
                ("8", Answer::Values(vec!["99".into()])),
            ]
        );
        assert!(read.resolved.attachments.contains_key("99"));
        let bad = json!({"components": [{"type": 18, "component": {"type": 23, "custom_id": "1", "value": "yes"}}]});
        assert!(ModalData::parse(&bad).is_none());
    }
}
