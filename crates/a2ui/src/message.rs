//! Parsing agent-to-renderer payloads into v1.0 messages.

use serde_json::Value;

use crate::{A2uiError, ErrorDetail, ErrorKind, schema};

/// The protocol version meolli speaks.
pub const PROTOCOL_VERSION: &str = "1.0";

/// How deep `{messages: [...]}` wrappers and nested arrays may go, and how deep the JSON of
/// one message may nest.
pub const MAX_DEPTH: usize = 50;

const ACTIONS: [&str; 6] = [
    "createSurface",
    "updateComponents",
    "updateDataModel",
    "deleteSurface",
    "callRendererFunction",
    "agentFunctionResponse",
];

/// One v1.0 agent-to-renderer message, checked against the envelope schema.
#[derive(Debug, Clone, PartialEq)]
pub enum Message {
    /// Creates a surface, optionally with its first data model and components.
    CreateSurface {
        /// The new surface's ID.
        surface_id: String,
        /// The surface's default catalog.
        catalog_id: Option<String>,
        /// Whether renderer-to-agent messages carry the surface's data model.
        send_data_model: bool,
        /// The initial data model, applied before the components.
        data_model: Option<Value>,
        /// The initial components.
        components: Option<Vec<Value>>,
        /// Surface metadata.
        metadata: Option<Value>,
    },
    /// Adds or replaces components on a surface.
    UpdateComponents {
        /// The surface.
        surface_id: String,
        /// The components, each a JSON object with `id` and `component`.
        components: Vec<Value>,
    },
    /// Writes a value into a surface's data model; `null` removes.
    UpdateDataModel {
        /// The surface.
        surface_id: String,
        /// The JSON Pointer to write at; `None` and `/` mean the whole model.
        path: Option<String>,
        /// The value.
        value: Value,
    },
    /// Removes a surface and its state.
    DeleteSurface {
        /// The surface.
        surface_id: String,
    },
    /// Asks the renderer to run one of its functions.
    CallRendererFunction {
        /// The surface whose data model the call reads, if any.
        surface_id: Option<String>,
        /// The ID the response must carry.
        function_call_id: String,
        /// The call.
        call: Value,
    },
    /// Answers a call the renderer made to an agent function.
    AgentFunctionResponse(Value),
}

/// Parses a payload: one message, an array of messages, or a `{messages: [...]}` wrapper,
/// nested at most [`MAX_DEPTH`] deep.
///
/// # Errors
///
/// A [`ErrorKind::Validation`] error for a message that is not v1.0, that carries no or
/// several action keys, or that breaks the envelope schema; its path and details point into
/// the flattened list as `/messages/<index>/...`. A [`ErrorKind::Recursion`] error for
/// nesting past [`MAX_DEPTH`].
pub fn parse_payload(payload: &Value) -> Result<Vec<Message>, A2uiError> {
    let mut flat = Vec::new();
    flatten(payload, 0, &mut flat)?;
    parse_messages(flat)
}

/// Parses a flat sequence of v1.0 wire messages, as a Direct JSON block carries.
///
/// # Errors
///
/// As in [`parse_payload`], with indices in the original message sequence.
pub fn parse_messages<'a>(
    messages: impl IntoIterator<Item = &'a Value>,
) -> Result<Vec<Message>, A2uiError> {
    messages
        .into_iter()
        .enumerate()
        .map(|(i, m)| parse_message(m).map_err(|e| in_context(e, m, i)))
        .collect()
}

/// Places an error from message `index` in context: details point into the flattened
/// payload, the error's own path points into the message body, and it names the surface or
/// the function call the message is about.
fn in_context(error: A2uiError, message: &Value, index: usize) -> A2uiError {
    let Some(action) = ACTIONS.iter().find(|a| message.get(**a).is_some()) else {
        return error.with_detail_prefix(&format!("/messages/{index}"));
    };
    let body = &message[*action];
    let prefix = format!("/{action}");
    let body_path = error
        .path()
        .map(|p| p.strip_prefix(prefix.as_str()).unwrap_or(p).to_owned());
    let mut error = error.with_detail_prefix(&format!("/messages/{index}"));
    if let Some(path) = body_path {
        error = error.with_path(if path.is_empty() {
            "/".to_owned()
        } else {
            path
        });
    }
    if *action == "callRendererFunction" {
        error = error.with_code("INVALID_FUNCTION_CALL");
        if let Some(id) = body.get("functionCallId").and_then(Value::as_str) {
            error = error.with_function_call(id);
        }
        error
    } else if *action == "agentFunctionResponse" {
        error
    } else {
        error.with_surface(
            body.get("surfaceId")
                .and_then(Value::as_str)
                .unwrap_or_default(),
        )
    }
}

fn flatten<'a>(
    payload: &'a Value,
    depth: usize,
    out: &mut Vec<&'a Value>,
) -> Result<(), A2uiError> {
    if depth > MAX_DEPTH {
        return Err(A2uiError::new(
            ErrorKind::Recursion,
            format!("The payload nests deeper than {MAX_DEPTH} levels"),
        ));
    }
    match payload {
        Value::Array(items) => items
            .iter()
            .try_for_each(|item| flatten(item, depth + 1, out)),
        Value::Object(map) if map.contains_key("messages") && !map.contains_key("version") => {
            match &map["messages"] {
                Value::Array(items) => items
                    .iter()
                    .try_for_each(|item| flatten(item, depth + 1, out)),
                other => Err(A2uiError::new(
                    ErrorKind::Validation,
                    format!("'messages' must be a list, not {other}"),
                )),
            }
        }
        other => {
            out.push(other);
            Ok(())
        }
    }
}

pub(crate) fn json_depth(value: &Value) -> usize {
    match value {
        Value::Array(items) => 1 + items.iter().map(json_depth).max().unwrap_or(0),
        Value::Object(map) => 1 + map.values().map(json_depth).max().unwrap_or(0),
        _ => 0,
    }
}

fn missing(field: &str) -> A2uiError {
    let detail = ErrorDetail {
        path: format!("/{field}"),
        code: "missing_field".to_owned(),
        message: format!("'{field}' is a required property"),
        surface_id: None,
    };
    A2uiError::new(
        ErrorKind::Validation,
        format!("'{field}' is a required property"),
    )
    .with_path(format!("/{field}"))
    .with_details([detail])
}

fn text(body: &Value, key: &str) -> Option<String> {
    body.get(key).and_then(Value::as_str).map(str::to_owned)
}

fn parse_message(message: &Value) -> Result<Message, A2uiError> {
    let Some(map) = message.as_object() else {
        return Err(A2uiError::new(
            ErrorKind::Validation,
            format!("A message must be a JSON object, not {message}"),
        ));
    };
    match map.get("version") {
        None => {
            let e = missing("version");
            let message = format!("Missing required version field: {}", e.message());
            return Err(A2uiError::new(ErrorKind::Validation, message)
                .with_path("/version")
                .with_details(e.details().to_vec()));
        }
        Some(Value::String(v)) if v == PROTOCOL_VERSION => {}
        Some(other) => {
            return Err(A2uiError::new(
                ErrorKind::Validation,
                format!("Unsupported protocol version {other}; meolli accepts only \"{PROTOCOL_VERSION}\""),
            )
            .with_path("/version"));
        }
    }
    let actions: Vec<&str> = ACTIONS
        .iter()
        .copied()
        .filter(|a| map.contains_key(*a))
        .collect();
    if actions.is_empty()
        && let Some(legacy) = ["beginRendering", "surfaceUpdate", "dataModelUpdate"]
            .iter()
            .find(|k| map.contains_key(**k))
    {
        return Err(A2uiError::new(
            ErrorKind::Validation,
            format!("action '{legacy}' is not supported in protocol version {PROTOCOL_VERSION}"),
        ));
    }
    let [action] = actions.as_slice() else {
        return Err(A2uiError::new(
            ErrorKind::Validation,
            if actions.is_empty() {
                format!("A message must carry one of {ACTIONS:?}")
            } else {
                format!("Message contains multiple conflicting update actions: {actions:?}")
            },
        ));
    };
    if json_depth(message) > MAX_DEPTH {
        return Err(A2uiError::new(
            ErrorKind::Recursion,
            format!(
                "Global recursion limit exceeded: the {action} message nests deeper than {MAX_DEPTH} levels"
            ),
        ));
    }
    schema::validate_message(action, message)?;
    let body = &map[*action];
    let surface_id = || text(body, "surfaceId").unwrap_or_default();
    Ok(match *action {
        "createSurface" => Message::CreateSurface {
            surface_id: surface_id(),
            catalog_id: text(body, "catalogId"),
            send_data_model: body
                .get("sendDataModel")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            data_model: body.get("dataModel").cloned(),
            components: body.get("components").and_then(Value::as_array).cloned(),
            metadata: body.get("metadata").cloned(),
        },
        "updateComponents" => Message::UpdateComponents {
            surface_id: surface_id(),
            components: body
                .get("components")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default(),
        },
        "updateDataModel" => Message::UpdateDataModel {
            surface_id: surface_id(),
            path: text(body, "path"),
            value: body.get("value").cloned().unwrap_or(Value::Null),
        },
        "deleteSurface" => Message::DeleteSurface {
            surface_id: surface_id(),
        },
        "callRendererFunction" => Message::CallRendererFunction {
            surface_id: text(body, "surfaceId"),
            function_call_id: text(body, "functionCallId").unwrap_or_default(),
            call: body.get("callFunction").cloned().unwrap_or(Value::Null),
        },
        _ => Message::AgentFunctionResponse(body.clone()),
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn accepts_single_list_and_wrapped_payloads() {
        let one = json!({"version": "1.0", "deleteSurface": {"surfaceId": "s"}});
        assert_eq!(parse_payload(&one).unwrap().len(), 1);
        assert_eq!(parse_payload(&json!([one, one])).unwrap().len(), 2);
        assert_eq!(
            parse_payload(&json!({"messages": [one, [one]]}))
                .unwrap()
                .len(),
            2
        );
    }

    #[test]
    fn rejects_bad_envelopes() {
        let cases = [
            json!({"deleteSurface": {"surfaceId": "s"}}),
            json!({"version": "0.9", "deleteSurface": {"surfaceId": "s"}}),
            json!({"version": "1.0", "createSurface": {"surfaceId": "s"}, "deleteSurface": {"surfaceId": "s"}}),
            json!({"version": "1.0"}),
            json!({"version": "1.0", "createSurface": {"surfaceId": 1}}),
            json!({"version": "1.0", "createSurface": {"surfaceId": "s", "theme": {}}}),
        ];
        for payload in &cases {
            let e = parse_payload(payload).unwrap_err();
            assert_eq!(e.kind(), ErrorKind::Validation, "{payload}");
        }
        let e = parse_payload(&json!([{"version": "1.0", "deleteSurface": {"surfaceId": "s"}}, {"deleteSurface": {}}])).unwrap_err();
        assert_eq!(e.details()[0].path, "/messages/1/version");
        assert_eq!(e.details()[0].code, "missing_field");
    }

    #[test]
    fn bounds_nesting() {
        let mut deep = json!({"version": "1.0", "deleteSurface": {"surfaceId": "s"}});
        for _ in 0..=MAX_DEPTH {
            deep = json!([deep]);
        }
        assert_eq!(
            parse_payload(&deep).unwrap_err().kind(),
            ErrorKind::Recursion
        );
    }

    #[test]
    fn depth_limits_are_inclusive() {
        let message = json!({"version": "1.0", "deleteSurface": {"surfaceId": "s"}});
        let wrap = |n: usize| (0..n).fold(message.clone(), |inner, _| json!([inner]));
        assert_eq!(parse_payload(&wrap(MAX_DEPTH)).unwrap().len(), 1);
        assert_eq!(
            parse_payload(&wrap(MAX_DEPTH + 1)).unwrap_err().kind(),
            ErrorKind::Recursion
        );
        let nested = |n: usize| (2..n).fold(json!(1), |inner, _| json!({"a": inner}));
        let with_depth = |n: usize| json!({"version": "1.0", "updateDataModel": {"surfaceId": "s", "value": nested(n)}});
        parse_payload(&with_depth(MAX_DEPTH)).unwrap();
        let wrapped =
            |n: usize| (0..n).fold(message.clone(), |inner, _| json!({"messages": [inner]}));
        assert_eq!(parse_payload(&wrapped(MAX_DEPTH)).unwrap().len(), 1);
        assert_eq!(
            parse_payload(&wrapped(MAX_DEPTH + 1)).unwrap_err().kind(),
            ErrorKind::Recursion
        );
        let listed = |n: usize| (2..n).fold(json!(1), |inner, _| json!([inner]));
        let with_list_depth = |n: usize| json!({"version": "1.0", "updateDataModel": {"surfaceId": "s", "value": listed(n)}});
        parse_payload(&with_list_depth(MAX_DEPTH)).unwrap();
        assert_eq!(
            parse_payload(&with_list_depth(MAX_DEPTH + 1))
                .unwrap_err()
                .kind(),
            ErrorKind::Recursion
        );
        assert_eq!(
            parse_payload(&with_depth(MAX_DEPTH + 1))
                .unwrap_err()
                .kind(),
            ErrorKind::Recursion
        );
    }

    #[test]
    fn reads_the_message_fields() {
        let msg = json!({"version": "1.0", "createSurface": {"surfaceId": "s", "catalogId": "c", "sendDataModel": true, "dataModel": {"a": 1}}});
        let parsed = parse_payload(&msg).unwrap();
        let [
            Message::CreateSurface {
                surface_id,
                catalog_id,
                send_data_model,
                data_model,
                ..
            },
        ] = parsed.as_slice()
        else {
            panic!("not a createSurface");
        };
        assert_eq!(
            (surface_id.as_str(), catalog_id.as_deref(), *send_data_model),
            ("s", Some("c"), true)
        );
        assert_eq!(data_model.as_ref(), Some(&json!({"a": 1})));
    }
}
