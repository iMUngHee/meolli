//! Action dispatch (F-CORE-23): a person's click turned into the renderer-to-agent `action`
//! message, with the action's context resolved against the data model at that moment.

use serde_json::{Map, Value, json};

use crate::message::PROTOCOL_VERSION;
use crate::processor::check_metadata;
use crate::schema::pointer_token;
use crate::{A2uiError, DataModel, ErrorKind, Pointer, resolve_value};

/// When an action happened: an RFC 3339 date-time, parsed once where it enters the core.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Timestamp(String);

impl Timestamp {
    /// Parses an RFC 3339 date-time such as `2026-12-06T10:15:30Z` or
    /// `2026-12-06T19:15:30.5+09:00`.
    ///
    /// # Errors
    ///
    /// A [`ErrorKind::Validation`] error for anything else.
    pub fn parse(text: &str) -> Result<Self, A2uiError> {
        if is_rfc3339(text) {
            Ok(Self(text.to_owned()))
        } else {
            Err(A2uiError::new(
                ErrorKind::Validation,
                format!("'{text}' is not an RFC 3339 date-time"),
            ))
        }
    }

    /// The timestamp as written.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

fn digits(text: &str) -> Option<u32> {
    (!text.is_empty() && text.bytes().all(|b| b.is_ascii_digit()))
        .then(|| text.parse().ok())
        .flatten()
}

fn is_rfc3339(text: &str) -> bool {
    let Some((date, time)) = text.split_once(['T', 't']) else {
        return false;
    };
    let date: Vec<&str> = date.split('-').collect();
    let [year, month, day] = date.as_slice() else {
        return false;
    };
    let (Some(year), Some(month), Some(day)) = (digits(year), digits(month), digits(day)) else {
        return false;
    };
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let days = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => return false,
    };
    if date[0].len() != 4 || date[1].len() != 2 || date[2].len() != 2 || day == 0 || day > days {
        return false;
    }
    let (clock, offset) = if let Some(clock) = time.strip_suffix(['Z', 'z']) {
        (clock, None)
    } else if let Some(at) = time.rfind(['+', '-']) {
        (&time[..at], Some(&time[at + 1..]))
    } else {
        return false;
    };
    let (clock, fraction) = clock
        .split_once('.')
        .map_or((clock, None), |(c, f)| (c, Some(f)));
    if fraction.is_some_and(|f| f.is_empty() || !f.bytes().all(|b| b.is_ascii_digit())) {
        return false;
    }
    let in_range = |part: &str, max: u32| part.len() == 2 && digits(part).is_some_and(|v| v <= max);
    let clock: Vec<&str> = clock.split(':').collect();
    let [hour, minute, second] = clock.as_slice() else {
        return false;
    };
    if !(in_range(hour, 23) && in_range(minute, 59) && in_range(second, 60)) {
        return false;
    }
    offset.is_none_or(|offset| {
        offset
            .split_once(':')
            .is_some_and(|(h, m)| in_range(h, 23) && in_range(m, 59))
    })
}

/// Where an action comes from: its surface, the component carrying it, and the data scope
/// its context resolves in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ActionSource<'a> {
    /// The surface.
    pub surface_id: &'a str,
    /// The component that carries the action.
    pub component_id: &'a str,
    /// The component's catalog, when it is not the surface's default one.
    pub catalog_id: Option<&'a str>,
    /// The data scope, `/` for the surface root.
    pub data_path: &'a str,
}

/// Builds the renderer-to-agent `action` message for `action` as the agent wrote it,
/// resolving its context and `userMessage` against `data` now.
///
/// Context entries are resolved in the order they were written and the first that fails
/// stops the dispatch, so no message leaves. A written function call, a malformed binding
/// (an `@path` with other keys or an invalid pointer) and any other single-`@` key are
/// expression errors; an `@@` key and a value read from the data model are data.
///
/// # Errors
///
/// `INVALID_ACTION` (a validation error) for a function action, an action with neither
/// `event` nor `functionCall`, a missing or empty event name, a context that is not an
/// object, or a `userMessage` that does not resolve to a string; an `EXPRESSION_ERROR` for
/// a malformed expression; a validation error for metadata whose extension keys are not
/// UAX #31 identifiers. Each names the surface.
pub fn dispatch_action(
    action: &Value,
    source: &ActionSource<'_>,
    data: &DataModel,
    metadata: Option<&Value>,
    at: &Timestamp,
) -> Result<Value, A2uiError> {
    let surface = source.surface_id;
    let invalid = |message: &str| {
        A2uiError::new(ErrorKind::Validation, message)
            .with_code("INVALID_ACTION")
            .with_surface(surface)
    };
    let event = match action.as_object() {
        Some(fields) if fields.contains_key("functionCall") => {
            return Err(invalid(
                "Function actions are not supported: meolli does not run renderer functions",
            ));
        }
        Some(fields) => match fields.get("event") {
            Some(Value::Object(event)) => event,
            _ => return Err(invalid("An action must hold an event or a functionCall")),
        },
        None => return Err(invalid("An action must be an object")),
    };
    let name = match event.get("name") {
        Some(Value::String(name)) if !name.is_empty() => name,
        _ => return Err(invalid("Action event is missing required string 'name'.")),
    };
    let mut context = Map::new();
    match event.get("context") {
        None => {}
        Some(Value::Object(entries)) => {
            for (key, value) in entries {
                let path = format!("/event/context/{}", pointer_token(key));
                check_expression(value, &path).map_err(|e| e.with_surface(surface))?;
                context.insert(key.clone(), resolve_value(value, data, source.data_path));
            }
        }
        Some(_) => return Err(invalid("Action event 'context' must be an object.")),
    }
    let mut body = Map::new();
    body.insert("name".to_owned(), json!(name));
    body.insert("surfaceId".to_owned(), json!(surface));
    body.insert("sourceComponentId".to_owned(), json!(source.component_id));
    if let Some(catalog) = source.catalog_id {
        body.insert("catalogId".to_owned(), json!(catalog));
    }
    body.insert("timestamp".to_owned(), json!(at.as_str()));
    body.insert("context".to_owned(), Value::Object(context));
    if let Some(written) = event.get("userMessage").filter(|v| !v.is_null()) {
        check_expression(written, "/event/userMessage").map_err(|e| e.with_surface(surface))?;
        match resolve_value(written, data, source.data_path) {
            Value::Null => {}
            Value::String(text) if text.is_empty() => {}
            Value::String(text) => {
                body.insert("userMessage".to_owned(), Value::String(text));
            }
            _ => {
                return Err(invalid(
                    "Action event 'userMessage' must resolve to a string.",
                ));
            }
        }
    }
    if let Some(metadata) = metadata {
        check_metadata(metadata).map_err(|e| e.with_surface(surface))?;
        body.insert("metadata".to_owned(), metadata.clone());
    }
    Ok(json!({"version": PROTOCOL_VERSION, "action": body}))
}

/// Fails on a written expression dispatch cannot resolve.
fn check_expression(value: &Value, path: &str) -> Result<(), A2uiError> {
    let expression =
        |message: String| A2uiError::new(ErrorKind::Expression, message).with_path(path.to_owned());
    match value {
        Value::Object(fields) => {
            let directive = fields
                .keys()
                .find(|k| k.starts_with('@') && !k.starts_with("@@"));
            match directive.map(String::as_str) {
                None => fields.iter().try_for_each(|(key, member)| {
                    check_expression(member, &format!("{path}/{}", pointer_token(key)))
                }),
                Some("@path") if fields.len() == 1 => match fields.get("@path") {
                    Some(Value::String(pointer)) => {
                        let absolute = if pointer.starts_with('/') {
                            pointer.clone()
                        } else {
                            format!("/{pointer}")
                        };
                        Pointer::parse(&absolute).map(|_| ()).map_err(|e| {
                            expression(format!("Invalid binding path '{pointer}': {}", e.message()))
                        })
                    }
                    other => Err(expression(format!(
                        "A binding path must be a string, not {}",
                        other.unwrap_or(&Value::Null)
                    ))),
                },
                Some("@path") => Err(expression(
                    "A binding must hold '@path' and nothing else".to_owned(),
                )),
                Some("@call") => Err(expression(
                    "Function calls in an action are not evaluated: meolli validates function calls but does not run them".to_owned(),
                )),
                Some(other) => Err(expression(format!(
                    "'{other}' is not a binding or a function call; escape a literal key as '@{other}'"
                ))),
            }
        }
        Value::Array(items) => items
            .iter()
            .enumerate()
            .try_for_each(|(i, item)| check_expression(item, &format!("{path}/{i}"))),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::validate_outbound;

    fn at() -> Timestamp {
        Timestamp::parse("2026-12-06T10:15:30.25+09:00").unwrap()
    }

    fn source(data_path: &str) -> ActionSource<'_> {
        ActionSource {
            surface_id: "s",
            component_id: "btn",
            catalog_id: None,
            data_path,
        }
    }

    fn send(action: &Value, data: &Value, scope: &str) -> Result<Value, A2uiError> {
        dispatch_action(
            action,
            &source(scope),
            &DataModel::new(data.clone()),
            None,
            &at(),
        )
    }

    #[test]
    fn timestamps_are_rfc3339() {
        for ok in [
            "2026-12-06T10:15:30Z",
            "2026-12-06t10:15:30z",
            "2024-02-29T23:59:60.123456789-05:30",
            "2000-02-29T00:00:00Z",
            "2026-02-28T00:00:00Z",
            "2026-04-30T00:00:00Z",
            "2026-06-30T00:00:00+09:30",
        ] {
            Timestamp::parse(ok).unwrap();
        }
        for bad in [
            "2026-12-06",
            "2026-12-06 10:15:30Z",
            "2026-02-29T10:15:30Z",
            "2026-13-01T10:15:30Z",
            "2026-12-06T24:00:00Z",
            "2026-12-06T10:15:30",
            "2026-12-06T10:15:30.Z",
            "2026-12-06T10:15:30+0900",
            "2026-12-06T10:15:30+09:99",
            "1900-02-29T00:00:00Z",
            "2026-04-31T00:00:00Z",
            "2026-+1-06T10:15:30Z",
            "26-12-06T10:15:30Z",
            "2026-1-06T10:15:30Z",
            "2026-12-6T10:15:30Z",
            "2026-12-00T10:15:30Z",
        ] {
            assert_eq!(
                Timestamp::parse(bad).unwrap_err().kind(),
                ErrorKind::Validation,
                "{bad}"
            );
        }
        let first = Timestamp::parse("2026-12-06T10:00:00Z").unwrap();
        let second = Timestamp::parse("2026-12-07T11:30:00Z").unwrap();
        let action = json!({"event": {"name": "go"}});
        for stamp in [&first, &second] {
            let sent =
                dispatch_action(&action, &source("/"), &DataModel::default(), None, stamp).unwrap();
            assert_eq!(sent["action"]["timestamp"], stamp.as_str());
        }
    }

    #[test]
    fn context_resolves_in_its_scope_at_dispatch() {
        let data = json!({"items": [{"title": "First"}, {"title": "Second"}], "user": "Ada"});
        let action = json!({"event": {"name": "pick", "context": {
            "title": {"@path": "title"},
            "user": {"@path": "/user"},
            "escaped": {"@@path": "/not/bound"},
            "literal": [1, {"k": "v"}]
        }}});
        let sent = send(&action, &data, "/items/1").unwrap();
        validate_outbound(&sent).unwrap();
        assert_eq!(
            sent["action"],
            json!({
                "name": "pick", "surfaceId": "s", "sourceComponentId": "btn",
                "timestamp": "2026-12-06T10:15:30.25+09:00",
                "context": {"title": "Second", "user": "Ada", "escaped": {"@path": "/not/bound"}, "literal": [1, {"k": "v"}]}
            })
        );
        let read = send(
            &json!({"event": {"name": "n", "context": {"v": {"@path": "/raw"}}}}),
            &json!({"raw": {"@call": "f", "@foo": 1}}),
            "/",
        )
        .unwrap();
        assert_eq!(
            read["action"]["context"]["v"],
            json!({"@call": "f", "@foo": 1})
        );
    }

    #[test]
    fn defaults_and_optional_parts() {
        let bare = send(&json!({"event": {"name": "go"}}), &json!({}), "/").unwrap();
        assert_eq!(bare["action"]["context"], json!({}));
        assert!(bare["action"].get("userMessage").is_none());
        assert!(bare["action"].get("metadata").is_none());
        for empty in [json!(""), json!({"@path": "/missing"})] {
            let sent = send(
                &json!({"event": {"name": "go", "userMessage": empty}}),
                &json!({}),
                "/",
            )
            .unwrap();
            assert!(sent["action"].get("userMessage").is_none());
        }
        let said = send(
            &json!({"event": {"name": "go", "userMessage": {"@path": "/m"}}}),
            &json!({"m": "hi"}),
            "/",
        )
        .unwrap();
        assert_eq!(said["action"]["userMessage"], "hi");
        let metadata = json!({"extensions": {"com_example": {"trace": 7}}});
        let sent = dispatch_action(
            &json!({"event": {"name": "go"}}),
            &source("/"),
            &DataModel::default(),
            Some(&metadata),
            &at(),
        )
        .unwrap();
        assert_eq!(sent["action"]["metadata"], metadata);
        validate_outbound(&sent).unwrap();
        let bad = json!({"extensions": {"com-example": 1}});
        let e = dispatch_action(
            &json!({"event": {"name": "go"}}),
            &source("/"),
            &DataModel::default(),
            Some(&bad),
            &at(),
        )
        .unwrap_err();
        assert_eq!(
            (e.kind(), e.surface_id()),
            (ErrorKind::Validation, Some("s"))
        );
    }

    #[test]
    fn broken_actions_are_invalid() {
        for action in [
            json!({"functionCall": {"@call": "openUrl", "args": {}}}),
            json!({"name": "click"}),
            json!({"event": {"context": {}}}),
            json!({"event": {"name": ""}}),
            json!({"event": {"name": "go", "context": "x"}}),
            json!({"event": {"name": "go", "userMessage": 12345}}),
            json!({"event": {"name": "go", "userMessage": {"@path": "/n"}}}),
        ] {
            let e = send(&action, &json!({"n": 3}), "/").unwrap_err();
            assert_eq!(
                (e.code(), e.surface_id()),
                ("INVALID_ACTION", Some("s")),
                "{action}"
            );
        }
        let function = send(
            &json!({"functionCall": {"@call": "f"}, "event": {"name": "x"}}),
            &json!({}),
            "/",
        )
        .unwrap_err();
        assert!(
            function.message().contains("Function actions"),
            "{function}"
        );
    }

    #[test]
    fn malformed_expressions_stop_dispatch_in_written_order() {
        for value in [
            json!({"@call": "f"}),
            json!({"@foo": 1}),
            json!({"@path": "/a~2"}),
            json!({"@path": "/x", "extra": true}),
            json!({"@path": 7}),
            json!({"nested": [{"@call": "f"}]}),
        ] {
            let e = send(
                &json!({"event": {"name": "go", "context": {"v": value}}}),
                &json!({}),
                "/",
            )
            .unwrap_err();
            assert_eq!(
                (e.code(), e.surface_id()),
                ("EXPRESSION_ERROR", Some("s")),
                "{value}"
            );
        }
        let both =
            json!({"event": {"name": "go", "context": {"z": {"@call": "f"}, "a": {"@foo": 1}}}});
        let e = send(&both, &json!({}), "/").unwrap_err();
        assert_eq!(e.path(), Some("/event/context/z"));
    }
}
