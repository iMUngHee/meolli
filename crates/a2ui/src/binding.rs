//! Resolving dynamic values against a data model.

use serde_json::{Map, Value};

use crate::DataModel;
use crate::pointer::resolve;

/// Resolves a property value in the data scope `scope` (an absolute pointer, `/` for the
/// surface root).
///
/// A `{"@path": ...}` binding becomes the value at that path, resolved against the scope,
/// or `null` when nothing is stored there. A function call is returned as it is: meolli
/// validates calls but does not evaluate them. Plain objects and arrays are resolved
/// element by element, and an escaped key such as `@@path` loses one `@`, so a literal
/// object that looks like a binding survives as data.
#[must_use]
pub fn resolve_value(value: &Value, data: &DataModel, scope: &str) -> Value {
    match value {
        Value::Object(fields) => {
            if let (Some(Value::String(path)), 1) = (fields.get("@path"), fields.len()) {
                return data
                    .get(&resolve(path, scope))
                    .ok()
                    .flatten()
                    .cloned()
                    .unwrap_or(Value::Null);
            }
            if fields.contains_key("@call") {
                return value.clone();
            }
            let resolved: Map<String, Value> = fields
                .iter()
                .map(|(key, child)| {
                    let key = key
                        .strip_prefix("@@")
                        .map_or_else(|| key.clone(), |rest| format!("@{rest}"));
                    (key, resolve_value(child, data, scope))
                })
                .collect();
            Value::Object(resolved)
        }
        Value::Array(items) => Value::Array(
            items
                .iter()
                .map(|item| resolve_value(item, data, scope))
                .collect(),
        ),
        other => other.clone(),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn resolves_bindings_escapes_and_nesting() {
        let data = DataModel::new(json!({"user": {"name": "Ada"}, "items": [{"label": "x"}]}));
        assert_eq!(
            resolve_value(&json!({"@path": "/user/name"}), &data, "/"),
            json!("Ada")
        );
        assert_eq!(
            resolve_value(&json!({"@path": "label"}), &data, "/items/0"),
            json!("x")
        );
        assert_eq!(
            resolve_value(&json!({"@path": "/missing"}), &data, "/"),
            Value::Null
        );
        assert_eq!(
            resolve_value(
                &json!({"style": {"color": {"@path": "/user/name"}}, "list": [{"@path": "/user/name"}]}),
                &data,
                "/"
            ),
            json!({"style": {"color": "Ada"}, "list": ["Ada"]})
        );
        assert_eq!(
            resolve_value(&json!({"@@path": "/user/name"}), &data, "/"),
            json!({"@path": "/user/name"})
        );
        let call = json!({"@call": "now"});
        assert_eq!(resolve_value(&call, &data, "/"), call);
    }
}
