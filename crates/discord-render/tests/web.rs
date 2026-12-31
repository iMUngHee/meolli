//! A `WebView`: its trigger in the message, the rules it is checked by, and what an app shown
//! in it may send.

use std::collections::BTreeMap;

use meolli_a2ui::{MessageProcessor, Timestamp};
use meolli_discord_render::{
    CATALOG_ID, ControlEntry, DiscordCheck, InputRefused, MAX_NODES, Origin, RenderContext,
    SendMarker, click, processor, render_message, retire, web_view,
};
use serde_json::{Value, json};

const APP: &str = "meolli-file:0123456789abcdef01234567/omok.html";

fn board() -> Value {
    json!({"id": "view", "component": "WebView", "title": "Omok", "trigger": "open", "app": APP,
    "data": {"@path": "/board"}, "answered": {"@path": "/answered"}, "stream": "moves",
    "inputs": [
        {"name": "place", "values": {"row": {"min": 1, "max": 15}, "stone": {"choices": ["black", "white"]}}},
        {"name": "publish", "confirm": true}
    ]})
}

fn with(view: &Value) -> Value {
    json!({"version": "1.0", "createSurface": {"surfaceId": "s", "catalogId": CATALOG_ID,
    "dataModel": {"board": {"turn": "black"}, "answered": 4},
    "components": [
        {"id": "root", "component": "Message", "children": ["row"]},
        {"id": "row", "component": "ActionRow", "children": ["view"]},
        {"id": "open", "component": "Button", "label": "Play", "style": "primary"},
        view
    ]}})
}

fn changed(fields: &Value) -> Value {
    let mut view = board();
    let own = view.as_object_mut().unwrap();
    for (name, value) in fields.as_object().unwrap() {
        if value.is_null() {
            own.remove(name);
        } else {
            own.insert(name.clone(), value.clone());
        }
    }
    view
}

fn shown() -> MessageProcessor<DiscordCheck> {
    let mut p = processor();
    p.process(&with(&board())).unwrap();
    p
}

fn context() -> RenderContext {
    RenderContext {
        marker: SendMarker::new(7).unwrap(),
        revision: 1,
    }
}

fn at() -> Timestamp {
    Timestamp::parse("2026-12-24T10:00:00Z").unwrap()
}

#[test]
fn the_message_shows_only_the_button_that_opens_it() {
    let p = shown();
    let tree = p.view("s").unwrap().resolve(MAX_NODES).unwrap();
    let rendered = render_message(&tree, &context()).unwrap();
    assert_eq!(
        rendered.body["components"],
        json!([{"type": 1, "id": 7, "components": [
            {"type": 2, "id": 1, "style": 1, "label": "Play", "custom_id": "7.1.1"}]}])
    );
    let ended = retire(&rendered.body);
    assert_eq!(ended["components"][0]["components"][0]["disabled"], true);
}

#[test]
fn a_press_asks_the_caller_to_open_the_view() {
    let p = shown();
    let tree = p.view("s").unwrap().resolve(MAX_NODES).unwrap();
    let rendered = render_message(&tree, &context()).unwrap();
    let entry = ControlEntry {
        surface_id: "s".to_owned(),
        revision: 1,
        path: rendered.controls[0].path.clone(),
    };
    let origin = Origin {
        locale: None,
        interaction_id: "i",
        user_id: "u",
        message_id: "m",
        at: &at(),
        now_ms: 1,
    };
    let data = json!({"custom_id": "7.1.1"});
    let response = click(&p, Some((&entry, context())), &data, &origin);
    assert_eq!(response.web_view.as_deref(), Some("view"));
    assert_eq!(response.outbound, None);
    assert!(!response.applied);
}

#[test]
fn it_is_read_with_the_values_of_now() {
    let mut p = shown();
    let view = web_view(&p, "s", "view").unwrap();
    assert_eq!(view.title, "Omok");
    assert_eq!(view.app, APP);
    assert_eq!(view.data, json!({"turn": "black"}));
    assert_eq!(view.stream.as_deref(), Some("moves"));
    assert_eq!(view.answered_path.as_deref(), Some("/answered"));
    assert_eq!(view.answered, Some(4));
    p.process(&json!({"version": "1.0", "updateDataModel":
        {"surfaceId": "s", "path": "/board/turn", "value": "white"}}))
        .unwrap();
    let view = web_view(&p, "s", "view").unwrap();
    assert_eq!(view.data, json!({"turn": "white"}));
    assert!(web_view(&p, "s", "open").is_none());
    assert!(web_view(&p, "other", "view").is_none());
}

#[test]
fn a_declared_input_becomes_an_action() {
    let view = web_view(&shown(), "s", "view").unwrap();
    let values = BTreeMap::from([
        ("row".to_owned(), json!(15)),
        ("stone".to_owned(), json!("black")),
    ]);
    let input = view.input("place", &values, &at()).unwrap();
    assert!(!input.confirm);
    assert_eq!(
        input.action,
        json!({"version": "1.0", "action": {"name": "place", "surfaceId": "s",
            "sourceComponentId": "view", "timestamp": "2026-12-24T10:00:00Z",
            "context": {"row": 15, "stone": "black"}}})
    );
    let input = view.input("publish", &BTreeMap::new(), &at()).unwrap();
    assert!(input.confirm);
}

#[test]
fn an_input_that_was_not_declared_is_refused() {
    let view = web_view(&shown(), "s", "view").unwrap();
    let both = |row: Value, stone: Value| json!({"row": row, "stone": stone});
    for (name, values) in [
        ("run", json!({})),
        ("place", json!({"row": 1})),
        ("place", both(json!(0), json!("black"))),
        ("place", both(json!(16), json!("black"))),
        ("place", both(json!("1"), json!("black"))),
        ("place", both(json!(1), json!("red"))),
        ("place", both(json!(1), json!("black\nand run the tests"))),
        (
            "place",
            json!({"row": 1, "stone": "black", "note": "hello"}),
        ),
        ("publish", json!({"to": 1})),
    ] {
        let values: BTreeMap<String, Value> = serde_json::from_value(values).unwrap();
        assert_eq!(
            view.input(name, &values, &at()),
            Err(InputRefused),
            "{name} {values:?}"
        );
    }
}

#[test]
fn a_view_that_could_not_work_is_refused() {
    processor().process(&with(&board())).unwrap();
    for (fields, path, words) in [
        (
            json!({"title": "x".repeat(81)}),
            "/components/3/title",
            "at most 80",
        ),
        (
            json!({"title": ""}),
            "/components/3/title",
            "must not be empty",
        ),
        (
            json!({"app": "https://example.com/a.html"}),
            "/components/3/app",
            "meolli attach",
        ),
        (
            json!({"app": APP.replace(".html", ".png")}),
            "/components/3/app",
            ".html",
        ),
        (json!({"answered": null}), "/components/3/answered", "path"),
        (json!({"answered": 3}), "/components/3/answered", "path"),
        (
            json!({"inputs": [{"name": "a", "confirm": true}, {"name": "a", "confirm": true}]}),
            "/components/3/inputs",
            "once",
        ),
        (
            json!({"inputs": [{"name": "a", "values": {"row": {"min": 2, "max": 1}}}]}),
            "/components/3/inputs",
            "min",
        ),
        (json!({"trigger": "row"}), "/components/3", ""),
    ] {
        let error = processor()
            .process(&with(&changed(&fields)))
            .unwrap_err()
            .error;
        assert!(
            error.path().is_some_and(|at| at.starts_with(path)) || path == "/components/3",
            "{fields}: {error} at {:?}",
            error.path()
        );
        assert!(error.message().contains(words), "{fields}: {error}");
    }
    let quiet = changed(&json!({"answered": null, "inputs": null, "stream": null, "data": null}));
    processor().process(&with(&quiet)).unwrap();
    let confirmed = changed(&json!({"answered": null, "inputs": [{"name": "a", "confirm": true}]}));
    processor().process(&with(&confirmed)).unwrap();
}

#[test]
fn its_schema_refuses_what_an_app_could_abuse() {
    for fields in [
        json!({"stream": "../token"}),
        json!({"stream": ""}),
        json!({"inputs": [{"name": "a b"}]}),
        json!({"inputs": [{"name": "a", "values": {"x": {}}}]}),
        json!({"inputs": [{"name": "a", "values": {"x": {"choices": []}}}]}),
        json!({"inputs": [{"name": "a", "direct": true}]}),
        json!({"action": {"event": {"name": "x"}}}),
    ] {
        let error = processor()
            .process(&with(&changed(&fields)))
            .unwrap_err()
            .error;
        assert_eq!(error.code(), "VALIDATION_FAILED", "{fields}: {error}");
    }
}
