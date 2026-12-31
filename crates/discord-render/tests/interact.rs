//! Interactions offline: clicks, select changes, modal opening and submits, stale clicks
//! after a list reorder and modals opened before an agent update
//! (`docs/discord/renderer.md`, "Stale interactions"; `docs/roadmap.md`, stage 2).
//!
//! `Session` plays the caller: it keeps the token tables, bumps the revision on every
//! accepted change and commits a response's writes with `write_all`.

use std::collections::BTreeMap;

use meolli_a2ui::{MessageProcessor, Timestamp};
use meolli_discord_render::{
    CATALOG_ID, ControlEntry, DiscordCheck, MAX_NODES, ModalEntry, Origin, RenderContext, Response,
    SendMarker, click, processor, render_message, submit, token,
};
use serde_json::{Value, json};

const SURFACE: &str = "s";
const MESSAGE: &str = "message-1";

struct Session {
    p: MessageProcessor<DiscordCheck>,
    revision: u64,
    controls: BTreeMap<String, ControlEntry>,
    modals: BTreeMap<String, ModalEntry>,
    body: Value,
    interactions: u64,
    now_ms: u64,
    at: Timestamp,
}

impl Session {
    fn new(data: &Value, components: &Value) -> Self {
        Self::create(&json!({"version": "1.0", "createSurface": {
            "surfaceId": SURFACE, "catalogId": CATALOG_ID, "dataModel": data, "components": components
        }}))
    }

    fn create(payload: &Value) -> Self {
        let mut session = Self {
            p: processor(),
            revision: 0,
            controls: BTreeMap::new(),
            modals: BTreeMap::new(),
            body: Value::Null,
            interactions: 0,
            now_ms: 1_000_000,
            at: Timestamp::parse("2026-12-06T10:00:00Z").unwrap(),
        };
        session.agent(payload);
        session
    }

    fn current(&self) -> RenderContext {
        RenderContext {
            marker: SendMarker::new(7).unwrap(),
            revision: self.revision,
        }
    }

    /// An accepted agent message: the revision grows and the message is rendered again.
    fn agent(&mut self, payload: &Value) {
        self.p.process(payload).unwrap();
        self.revision += 1;
        self.render();
    }

    fn render(&mut self) {
        let Some(view) = self.p.view(SURFACE) else {
            return;
        };
        let tree = view.resolve(MAX_NODES).unwrap();
        let rendered = render_message(&tree, &self.current()).unwrap();
        self.remember(&rendered.controls);
        self.body = rendered.body;
    }

    fn remember(&mut self, controls: &[meolli_discord_render::Control]) {
        for control in controls {
            self.controls.insert(
                control.custom_id.clone(),
                ControlEntry {
                    surface_id: SURFACE.to_owned(),
                    revision: self.revision,
                    path: control.path.clone(),
                },
            );
        }
    }

    fn origin(&mut self, user: &'static str) -> (String, &'static str) {
        self.interactions += 1;
        (format!("i{}", self.interactions), user)
    }

    fn click(&mut self, custom_id: &str, extra: &Value) -> Response {
        self.click_as("u1", custom_id, extra)
    }

    fn click_as(&mut self, user: &'static str, custom_id: &str, extra: &Value) -> Response {
        let mut data = json!({"custom_id": custom_id});
        data.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        let (id, user) = self.origin(user);
        let origin = Origin {
            locale: None,
            interaction_id: &id,
            user_id: user,
            message_id: MESSAGE,
            at: &self.at,
            now_ms: self.now_ms,
        };
        let found = token(&data)
            .and_then(|t| self.controls.get(t))
            .map(|entry| (entry, self.current()));
        let response = click(&self.p, found, &data, &origin);
        if let Some(opened) = &response.opened {
            let custom_id = response.callback["data"]["custom_id"].as_str().unwrap();
            self.modals.insert(custom_id.to_owned(), opened.clone());
        }
        response
    }

    fn submit(&mut self, user: &'static str, message: &str, data: &Value) -> Response {
        let (id, user) = self.origin(user);
        let origin = Origin {
            locale: None,
            interaction_id: &id,
            user_id: user,
            message_id: message,
            at: &self.at,
            now_ms: self.now_ms,
        };
        let found = token(data)
            .and_then(|t| self.modals.get(t))
            .map(|entry| (entry, self.current()));
        submit(&self.p, found, data, &origin)
    }

    /// The caller after a successful callback: the writes are committed and the type 7
    /// body's controls are stored under the new revision.
    fn commit(&mut self, response: &Response) {
        assert_ne!(response.writes, []);
        self.p.write_all(SURFACE, &response.writes).unwrap();
        self.revision += 1;
        self.remember(&response.controls);
        self.body = response.callback["data"].clone();
    }

    fn data(&self, pointer: &str) -> Value {
        self.p
            .view(SURFACE)
            .unwrap()
            .surface()
            .data_model()
            .get(pointer)
            .unwrap()
            .cloned()
            .unwrap_or(Value::Null)
    }
}

/// The `custom_id`s of a body in order.
fn tokens(body: &Value) -> Vec<String> {
    fn walk(component: &Value, out: &mut Vec<String>) {
        if let Some(id) = component.get("custom_id").and_then(Value::as_str) {
            out.push(id.to_owned());
        }
        for key in ["items", "groups"] {
            for entry in component[key].as_array().into_iter().flatten() {
                for inner in entry["components"].as_array().into_iter().flatten() {
                    walk(inner, out);
                }
            }
        }
        for key in ["components", "accessory", "component"] {
            match component.get(key) {
                Some(Value::Array(items)) => items.iter().for_each(|c| walk(c, out)),
                Some(child @ Value::Object(_)) => walk(child, out),
                _ => {}
            }
        }
    }
    let mut out = Vec::new();
    for component in body["components"].as_array().into_iter().flatten() {
        walk(component, &mut out);
    }
    out
}

fn assert_controls_match(response: &Response) {
    let ids: Vec<String> = response
        .controls
        .iter()
        .map(|c| c.custom_id.clone())
        .collect();
    assert_eq!(ids, tokens(&response.callback["data"]));
}

fn notice_text(response: &Response) -> String {
    let mut parts = vec![&response.callback["data"]];
    parts.extend(response.followups.iter());
    parts
        .iter()
        .map(|body| {
            body["components"][0]["content"]
                .as_str()
                .unwrap()
                .to_owned()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn assert_notice(response: &Response, fragment: &str) {
    assert_eq!(response.callback["type"], 4, "{}", response.callback);
    assert_eq!(response.callback["data"]["flags"], 64 | 32768);
    assert_eq!(
        response.callback["data"]["allowed_mentions"],
        json!({"parse": []})
    );
    assert!(
        notice_text(response).contains(fragment),
        "{}",
        notice_text(response)
    );
    assert!(response.writes.is_empty() && response.outbound.is_none() && response.opened.is_none());
}

fn unescape(text: &str) -> String {
    let mut out = String::new();
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            if let Some(next) = chars.next() {
                out.push(next);
            }
        } else {
            out.push(c);
        }
    }
    out
}

fn list() -> Session {
    Session::new(
        &json!({"items": [{"name": "A"}, {"name": "B"}, {"name": "C"}]}),
        &json!([
            {"id": "root", "component": "Message", "children": ["list"]},
            {"id": "list", "component": "Container", "children": {"componentId": "item", "path": "/items"}},
            {"id": "item", "component": "ActionRow", "children": ["choose"]},
            {"id": "choose", "component": "Button", "label": {"@path": "name"},
             "action": {"event": {"name": "choose", "context": {"name": {"@path": "name"}}}}}
        ]),
    )
}

#[test]
fn a_list_reorder_makes_an_old_click_stale() {
    let mut s = list();
    let first = tokens(&s.body)[0].clone();
    s.agent(
        &json!({"version": "1.0", "updateDataModel": {"surfaceId": SURFACE, "path": "/items",
        "value": [{"name": "C"}, {"name": "A"}, {"name": "B"}]}}),
    );

    let stale = s.click(&first, &json!({"component_type": 2}));
    assert_eq!(stale.callback["type"], 7);
    assert_eq!(stale.callback["data"], s.body, "the current render");
    assert!(stale.writes.is_empty() && stale.outbound.is_none());
    assert_controls_match(&stale);

    let routed = stale.controls[0].custom_id.clone();
    let fresh = s.click(&routed, &json!({"component_type": 2}));
    assert_eq!(fresh.callback, json!({"type": 6}));
    let action = &fresh.outbound.unwrap().action;
    assert_eq!(action["action"]["name"], "choose");
    assert_eq!(action["action"]["context"], json!({"name": "C"}));
}

fn form(extra_data: &Value, send_data_model: bool) -> Session {
    let mut data =
        json!({"name": "", "kind": null, "tags": [], "agree": false, "files": [], "note": ""});
    data.as_object_mut()
        .unwrap()
        .extend(extra_data.as_object().unwrap().clone());
    Session::create(&json!({"version": "1.0", "createSurface": {
        "surfaceId": SURFACE, "catalogId": CATALOG_ID, "sendDataModel": send_data_model, "dataModel": data,
        "components": [
            {"id": "root", "component": "Message", "children": ["row", "shown"]},
            {"id": "shown", "component": "TextDisplay", "content": {"@path": "/name"}},
            {"id": "row", "component": "ActionRow", "children": ["form"]},
            {"id": "form", "component": "Modal", "title": "Details", "trigger": "open",
             "content": ["nameLabel", "kindLabel", "tagLabel", "agreeLabel", "fileLabel"],
             "action": {"event": {"name": "details", "context": {
                 "name": {"@path": "/name"}, "kind": {"@path": "/kind"}, "tags": {"@path": "/tags"},
                 "agree": {"@path": "/agree"}, "files": {"@path": "/files"}}}}},
            {"id": "open", "component": "Button", "label": "Details"},
            {"id": "nameLabel", "component": "Label", "label": "Name", "child": "name"},
            {"id": "name", "component": "TextInput", "value": {"@path": "/name"}},
            {"id": "kindLabel", "component": "Label", "label": "Kind", "child": "kind"},
            {"id": "kind", "component": "RadioGroup", "required": false,
             "options": [{"value": "patch", "label": "Patch"}, {"value": "minor", "label": "Minor"}], "value": {"@path": "/kind"}},
            {"id": "tagLabel", "component": "Label", "label": "Tags", "child": "tags"},
            {"id": "tags", "component": "CheckboxGroup", "minValues": 0, "required": false,
             "options": [{"value": "docs", "label": "Docs"}, {"value": "ops", "label": "Ops"}], "value": {"@path": "/tags"}},
            {"id": "agreeLabel", "component": "Label", "label": "Agree", "child": "agree"},
            {"id": "agree", "component": "Checkbox", "value": {"@path": "/agree"}},
            {"id": "fileLabel", "component": "Label", "label": "Files", "child": "files"},
            {"id": "files", "component": "FileUpload", "minValues": 0, "required": false, "value": {"@path": "/files"}}
        ]
    }}))
}

fn open_form(s: &mut Session) -> String {
    let trigger = tokens(&s.body)[0].clone();
    let opened = s.click(&trigger, &json!({"component_type": 2}));
    assert_eq!(opened.callback["type"], 9);
    let entry = opened.opened.as_ref().unwrap();
    assert_eq!(
        (
            entry.revision,
            entry.opener_id.as_str(),
            entry.message_id.as_str()
        ),
        (s.revision, "u1", MESSAGE)
    );
    assert_eq!(entry.labels[0], ("2".to_owned(), "Name".to_owned()));
    opened.callback["data"]["custom_id"]
        .as_str()
        .unwrap()
        .to_owned()
}

fn answers(custom_id: &str, name: &str) -> Value {
    json!({"custom_id": custom_id, "components": [
        {"type": 18, "id": 1, "component": {"type": 4, "id": 2, "custom_id": "2", "value": name}},
        {"type": 18, "id": 3, "component": {"type": 21, "id": 4, "custom_id": "4", "value": "minor"}},
        {"type": 18, "id": 5, "component": {"type": 22, "id": 6, "custom_id": "6", "values": ["docs", "ops"]}},
        {"type": 18, "id": 7, "component": {"type": 23, "id": 8, "custom_id": "8", "value": true}},
        {"type": 18, "id": 9, "component": {"type": 19, "id": 10, "custom_id": "10", "values": ["99"]}}
    ], "resolved": {"attachments": {"99": {
        "id": "99", "filename": "shot.png", "url": "https://cdn.discordapp.com/attachments/1/99/shot.png", "size": 10
    }}}})
}

#[test]
fn a_submit_is_refused_when_its_form_changed() {
    let title = |title: &str| {
        let context = json!({"name": {"@path": "/name"}});
        json!({"updateComponents": {"surfaceId": SURFACE, "components": [
            {"id": "form", "component": "Modal", "title": title, "trigger": "open", "content": ["nameLabel"],
             "action": {"event": {"name": "details", "context": context}}}]}})
    };
    for mut change in [
        json!({"updateDataModel": {"surfaceId": SURFACE, "path": "/name", "value": "Bob"}}),
        json!({"updateDataModel": {"surfaceId": SURFACE, "path": "/files", "value": [
            {"id": "1", "filename": "a.png", "url": "https://cdn.discordapp.com/a.png", "contentType": null, "size": 1}]}}),
        json!({"updateComponents": {"surfaceId": SURFACE, "components": [
            {"id": "nameLabel", "component": "Label", "label": "Reviewer", "child": "name"}]}}),
        json!({"updateComponents": {"surfaceId": SURFACE, "components": [
            {"id": "name", "component": "TextInput", "value": {"@path": "/other"}}]}}),
        json!({"updateComponents": {"surfaceId": SURFACE, "components": [
            {"id": "form", "component": "Modal", "title": "Details", "trigger": "open",
             "content": ["nameLabel", "kindLabel", "tagLabel", "agreeLabel", "fileLabel"],
             "action": {"event": {"name": "details", "context": {
                 "name": {"@path": "/other"}, "kind": {"@path": "/kind"}, "tags": {"@path": "/tags"},
                 "agree": {"@path": "/agree"}, "files": {"@path": "/files"}}}}}]}}),
        title("Details"),
        title("Other details"),
    ] {
        let mut s = form(&json!({"other": ""}), false);
        let modal = open_form(&mut s);
        change["version"] = json!("1.0");
        s.agent(&change);
        let response = s.submit("u1", MESSAGE, &answers(&modal, "Ada"));
        assert_notice(&response, "The screen changed while the form was open.");
        let text = unescape(&notice_text(&response));
        assert!(
            text.contains("Name: Ada") && text.contains("Files: shot.png"),
            "{text}"
        );
        assert_eq!(response.writes, []);
    }
}

#[test]
fn a_submit_is_applied_when_only_the_rest_of_the_screen_changed() {
    let mut s = form(&json!({}), false);
    let modal = open_form(&mut s);
    s.agent(&json!({"version": "1.0", "updateDataModel": {"surfaceId": SURFACE, "path": "/note", "value": "busy"}}));
    // The form moves within the message too.
    s.agent(
        &json!({"version": "1.0", "updateComponents": {"surfaceId": SURFACE, "components": [
        {"id": "root", "component": "Message", "children": ["note", "row", "shown"]},
        {"id": "note", "component": "TextDisplay", "content": {"@path": "/note"}}]}}),
    );
    let response = s.submit("u1", MESSAGE, &answers(&modal, "Ada"));
    assert_eq!(response.callback["type"], 7);
    let outbound = response.outbound.clone().unwrap();
    assert_eq!(outbound.action["action"]["context"]["name"], "Ada");
    assert_controls_match(&response);
    s.commit(&response);
    assert_eq!(
        (s.data("/name"), s.data("/note")),
        (json!("Ada"), json!("busy"))
    );
}

#[test]
fn a_form_of_a_list_item_is_refused_after_any_change() {
    let mut s = Session::create(&json!({"version": "1.0", "createSurface": {
    "surfaceId": SURFACE, "catalogId": CATALOG_ID,
    "dataModel": {"items": [{"id": "a", "why": ""}, {"id": "b", "why": ""}]},
    "components": [
        {"id": "root", "component": "Message", "children": {"componentId": "row", "path": "/items"}},
        {"id": "row", "component": "ActionRow", "children": ["form"]},
        {"id": "form", "component": "Modal", "title": "Reject", "trigger": "open", "content": ["label"],
         "action": {"event": {"name": "reject"}}},
        {"id": "open", "component": "Button", "label": "Reject"},
        {"id": "label", "component": "Label", "label": "Reason", "child": "why"},
        {"id": "why", "component": "TextInput", "value": {"@path": "why"}}
    ]}}));
    let trigger = tokens(&s.body)[0].clone();
    let opened = s.click(&trigger, &json!({"component_type": 2}));
    let modal = &opened.callback["data"]["custom_id"];
    let answer = json!({"custom_id": modal, "components": [
        {"type": 18, "id": 1, "component": {"type": 4, "id": 2, "custom_id": "2", "value": "late"}}]});
    assert_eq!(
        s.submit("u1", MESSAGE, &answer).writes,
        [("/items/0/why".to_owned(), json!("late"))]
    );
    let swapped = json!([{"id": "b", "why": ""}, {"id": "a", "why": ""}]);
    s.agent(&json!({"version": "1.0", "updateDataModel": {"surfaceId": SURFACE, "path": "/items", "value": swapped}}));
    let response = s.submit("u1", MESSAGE, &answer);
    assert_notice(&response, "The screen changed while the form was open.");
}

#[test]
fn a_submit_writes_every_input_then_sends_the_modal_action() {
    let mut s = form(&json!({}), false);
    let modal = open_form(&mut s);
    let response = s.submit("u1", MESSAGE, &answers(&modal, "Ada"));
    assert_eq!(response.callback["type"], 7);
    let files = json!([{"id": "99", "filename": "shot.png", "url": "https://cdn.discordapp.com/attachments/1/99/shot.png",
        "contentType": null, "size": 10}]);
    assert_eq!(
        response.writes,
        [
            ("/name".to_owned(), json!("Ada")),
            ("/kind".to_owned(), json!("minor")),
            ("/tags".to_owned(), json!(["docs", "ops"])),
            ("/agree".to_owned(), json!(true)),
            ("/files".to_owned(), files.clone()),
        ]
    );
    let outbound = response.outbound.clone().unwrap();
    assert_eq!(outbound.action["action"]["context"]["name"], "Ada");
    assert_eq!(outbound.action["action"]["context"]["files"], files);
    assert_eq!(outbound.data_model, None);
    assert_eq!(
        s.data("/name"),
        json!(""),
        "nothing is committed before the caller answers"
    );
    assert_controls_match(&response);

    s.commit(&response);
    let tree = s.p.view(SURFACE).unwrap().resolve(MAX_NODES).unwrap();
    assert_eq!(
        render_message(&tree, &s.current()).unwrap().body,
        response.callback["data"]
    );
    let routed = response.controls[0].custom_id.clone();
    assert_eq!(
        s.click(&routed, &json!({"component_type": 2})).callback["type"],
        9
    );
}

#[test]
fn stale_submits_are_refused_with_the_values() {
    let mut s = form(&json!({}), false);
    let modal = open_form(&mut s);
    let other = s.submit("u2", MESSAGE, &answers(&modal, "Ada"));
    assert_notice(&other, "changed while the form was open");
    let elsewhere = s.submit("u1", "message-2", &answers(&modal, "Ada"));
    assert_notice(&elsewhere, "changed while the form was open");
    s.now_ms += 15 * 60 * 1000 + 1;
    let late = s.submit("u1", MESSAGE, &answers(&modal, "Ada"));
    assert_notice(&late, "changed while the form was open");
    let unknown = s.submit("u1", MESSAGE, &answers("m.unknown", "Ada"));
    assert_notice(&unknown, "This screen has ended.");
    assert!(unescape(&notice_text(&unknown)).contains("Field 2: Ada"));

    s.now_ms -= 15 * 60 * 1000 + 1;
    s.now_ms += 15 * 60 * 1000;
    let in_time = s.submit("u1", MESSAGE, &answers(&modal, "Ada"));
    assert_eq!(
        in_time.callback["type"], 7,
        "fifteen minutes to the millisecond still counts"
    );
    s.now_ms -= 15 * 60 * 1000;

    let mut missing = answers(&modal, "Ada");
    missing["resolved"]["attachments"] = json!({});
    assert_notice(
        &s.submit("u1", MESSAGE, &missing),
        "That input could not be applied.",
    );
}

#[test]
fn controls_of_a_deleted_surface_have_ended() {
    let mut s = list();
    let first = tokens(&s.body)[0].clone();
    s.p.process(&json!({"version": "1.0", "deleteSurface": {"surfaceId": SURFACE}}))
        .unwrap();
    assert_notice(&s.click(&first, &json!({})), "This screen has ended.");
    assert_notice(&s.click("unknown", &json!({})), "This screen has ended.");
}

fn selects() -> Session {
    Session::new(
        &json!({"pick": [], "who": []}),
        &json!([
            {"id": "root", "component": "Message", "children": ["pickRow", "whoRow"]},
            {"id": "pickRow", "component": "ActionRow", "children": ["pick"]},
            {"id": "pick", "component": "StringSelect", "options": [{"label": "A", "value": "a"}, {"label": "B", "value": "b"}],
             "value": {"@path": "/pick"}, "action": {"event": {"name": "picked", "context": {"pick": {"@path": "/pick"}}}}},
            {"id": "whoRow", "component": "ActionRow", "children": ["who"]},
            {"id": "who", "component": "MentionableSelect", "maxValues": 2, "value": {"@path": "/who"}}
        ]),
    )
}

#[test]
fn a_select_change_writes_then_sends_its_action() {
    let mut s = selects();
    let pick = tokens(&s.body)[0].clone();
    let response = s.click(&pick, &json!({"component_type": 3, "values": ["b"]}));
    assert_eq!(response.callback["type"], 7);
    assert_eq!(response.writes, [("/pick".to_owned(), json!(["b"]))]);
    assert_eq!(
        response.outbound.as_ref().unwrap().action["action"]["context"],
        json!({"pick": ["b"]})
    );
    let option_b = &response.callback["data"]["components"][0]["components"][0]["options"][1];
    assert_eq!(option_b["default"], true);
    assert_controls_match(&response);
    s.commit(&response);
    let routed = response.controls[0].custom_id.clone();
    let again = s.click(&routed, &json!({"component_type": 3, "values": ["a"]}));
    assert_eq!(
        again.writes,
        [("/pick".to_owned(), json!(["a"]))],
        "applied, not stale"
    );
}

#[test]
fn a_mentionable_selection_is_typed_by_what_discord_resolved() {
    let mut s = selects();
    let who = tokens(&s.body)[1].clone();
    let response = s.click(
        &who,
        &json!({"component_type": 7, "values": ["1", "2"],
        "resolved": {"users": {"1": {}}, "roles": {"2": {}}}}),
    );
    assert_eq!(
        response.writes,
        [(
            "/who".to_owned(),
            json!([{"id": "1", "type": "user"}, {"id": "2", "type": "role"}])
        )]
    );
    assert!(response.outbound.is_none());
    let unresolved = s.click(&who, &json!({"component_type": 7, "values": ["3"]}));
    assert_notice(&unresolved, "That input could not be applied.");
}

#[test]
fn refused_input_writes_nothing() {
    // The written name also labels the modal's first field, where Discord allows 45
    // characters, so a long name is refused by the Discord check on the preview.
    let mut s = form(&json!({}), false);
    let payload = json!([{"id": "nameLabel", "component": "Label", "label": {"@path": "/name"}, "child": "name"}]);
    s.p.process(&json!({"version": "1.0", "updateDataModel": {"surfaceId": SURFACE, "path": "/name", "value": "Name"}})).unwrap();
    s.agent(&json!({"version": "1.0", "updateComponents": {"surfaceId": SURFACE, "components": payload}}));
    let modal = open_form(&mut s);
    let before = s.data("");
    let response = s.submit("u1", MESSAGE, &answers(&modal, &"x".repeat(46)));
    assert_notice(&response, "That input could not be applied.");
    assert_eq!(s.data(""), before);
}

#[test]
fn a_failed_dispatch_writes_nothing() {
    let mut s = Session::new(
        &json!({"n": 5}),
        &json!([
            {"id": "root", "component": "Message", "children": ["row"]},
            {"id": "row", "component": "ActionRow", "children": ["go"]},
            {"id": "go", "component": "Button", "label": "Go", "action": {"event": {"name": "go", "userMessage": {"@path": "/n"}}}}
        ]),
    );
    let go = tokens(&s.body)[0].clone();
    assert_notice(
        &s.click(&go, &json!({"component_type": 2})),
        "That input could not be applied.",
    );
}

#[test]
fn an_action_with_its_data_model_over_the_budget_writes_nothing() {
    let mut s = form(&json!({"big": "x".repeat(31_000)}), true);
    let mut payload = s.p.view(SURFACE).unwrap().surface().components()["form"]
        .instance()
        .clone();
    payload["action"]["event"]["context"]["big"] = json!({"@path": "/big"});
    s.agent(&json!({"version": "1.0", "updateComponents": {"surfaceId": SURFACE, "components": [payload]}}));
    let modal = open_form(&mut s);
    let before = s.data("");
    let response = s.submit("u1", MESSAGE, &answers(&modal, "Ada"));
    assert_notice(&response, "That input is too large.");
    assert_eq!(s.data(""), before);
}

#[test]
fn uploads_reach_the_agent_through_the_data_model() {
    let mut s = form(&json!({}), true);
    let mut payload = s.p.view(SURFACE).unwrap().surface().components()["form"]
        .instance()
        .clone();
    payload["action"]["event"]["context"] = json!({"name": {"@path": "/name"}});
    s.agent(&json!({"version": "1.0", "updateComponents": {"surfaceId": SURFACE, "components": [payload]}}));
    let modal = open_form(&mut s);
    let response = s.submit("u1", MESSAGE, &answers(&modal, "Ada"));
    let outbound = response.outbound.unwrap();
    assert!(outbound.action["action"]["context"].get("files").is_none());
    let block = outbound.data_model.unwrap();
    assert_eq!(
        block["surfaces"][SURFACE]["files"][0]["filename"],
        "shot.png"
    );
}

#[test]
fn stale_values_are_kept_whole_and_literal_across_messages() {
    let mut s = form(&json!({}), false);
    let modal = open_form(&mut s);
    // The agent replaces the form; the labels stored at opening still name the values.
    s.agent(
        &json!({"version": "1.0", "updateComponents": {"surfaceId": SURFACE, "components": [
            {"id": "root", "component": "Message", "children": ["shown"]}
        ]}}),
    );
    let tricky = format!("**x** http://localhost:3000 {}", "*".repeat(3900));
    let long = "y".repeat(4000);
    let mut data = answers(&modal, &tricky);
    data["components"][0]["component"]["value"] = json!(tricky);
    data["components"].as_array_mut().unwrap().insert(
        1,
        json!({"type": 18, "id": 11, "component": {"type": 4, "id": 12, "custom_id": "12", "value": long}}),
    );
    let response = s.submit("u1", MESSAGE, &data);
    assert_notice(&response, "changed while the form was open");
    assert_ne!(response.followups, Vec::<Value>::new());
    let mut bodies = vec![response.callback["data"].clone()];
    bodies.extend(response.followups.iter().cloned());
    for body in &bodies {
        assert_eq!(body["flags"], 64 | 32768);
        let content = body["components"][0]["content"].as_str().unwrap();
        assert!(content.chars().count() <= 4000);
        let trailing = content.chars().rev().take_while(|c| *c == '\\').count();
        assert_eq!(trailing % 2, 0, "no message ends inside an escape");
        assert!(
            !content.contains("://") && !content.contains("**"),
            "shown literally"
        );
    }
    // A line split over messages continues in the next one, so the parts join without a
    // separator.
    let joined: String = bodies
        .iter()
        .map(|body| body["components"][0]["content"].as_str().unwrap())
        .collect();
    let text = unescape(&joined);
    assert!(
        text.contains(&format!("Name: {tricky}")),
        "the value survives whole"
    );
    assert!(text.contains(&format!("Field 12: {long}")));
}

#[test]
fn a_select_inside_a_modal_is_written_on_submit() {
    let mut s = Session::new(
        &json!({"area": [], "note": ""}),
        &json!([
            {"id": "root", "component": "Message", "children": ["row"]},
            {"id": "row", "component": "ActionRow", "children": ["form"]},
            {"id": "form", "component": "Modal", "title": "Area", "trigger": "open", "content": ["areaLabel", "noteLabel"],
             "action": {"event": {"name": "area", "context": {"area": {"@path": "/area"}}}}},
            {"id": "open", "component": "Button", "label": "Area"},
            {"id": "areaLabel", "component": "Label", "label": "Area", "child": "area"},
            {"id": "area", "component": "StringSelect", "options": [{"label": "X", "value": "x"}, {"label": "Y", "value": "y"}],
             "value": {"@path": "/area"}},
            {"id": "noteLabel", "component": "Label", "label": "Note", "child": "note"},
            {"id": "note", "component": "TextInput", "value": {"@path": "/note"}}
        ]),
    );
    let trigger = tokens(&s.body)[0].clone();
    let opened = s.click(&trigger, &json!({"component_type": 2}));
    let modal = opened.callback["data"]["custom_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let submitted = |area: Value, note: Value| {
        json!({"custom_id": modal, "components": [
            {"type": 18, "id": 1, "component": area},
            {"type": 18, "id": 3, "component": note}
        ]})
    };
    let good = s.submit(
        "u1",
        MESSAGE,
        &submitted(
            json!({"type": 3, "id": 2, "custom_id": "2", "values": ["y"]}),
            json!({"type": 4, "id": 4, "custom_id": "4", "value": "ok"}),
        ),
    );
    assert_eq!(
        good.writes,
        [
            ("/area".to_owned(), json!(["y"])),
            ("/note".to_owned(), json!("ok"))
        ]
    );
    assert_eq!(
        good.outbound.unwrap().action["action"]["context"],
        json!({"area": ["y"]})
    );
    let mismatched = s.submit(
        "u1",
        MESSAGE,
        &submitted(
            json!({"type": 3, "id": 2, "custom_id": "2", "values": ["y"]}),
            json!({"type": 3, "id": 4, "custom_id": "4", "values": ["ok"]}),
        ),
    );
    assert_notice(&mismatched, "That input could not be applied.");
}

fn color_menu() -> Session {
    Session::new(
        &json!({"color": 255}),
        &json!([
            {"id": "root", "component": "Message", "children": ["row"]},
            {"id": "row", "component": "ActionRow", "children": ["menu"]},
            {"id": "menu", "component": "OverflowMenu", "children": ["ping", "form"]},
            {"id": "ping", "component": "MenuActionItem", "label": "Ping", "action": {"event": {"name": "ping"}}},
            {"id": "form", "component": "Modal", "title": "Color", "trigger": "pick", "content": ["label"],
             "action": {"event": {"name": "color", "context": {"color": {"@path": "/color"}}}}},
            {"id": "pick", "component": "MenuActionItem", "label": "Color"},
            {"id": "label", "component": "Label", "label": "Badge", "child": "color"},
            {"id": "color", "component": "ColorPicker", "required": false, "value": {"@path": "/color"}}
        ]),
    )
}

#[test]
fn a_menu_item_sends_its_action() {
    let mut s = color_menu();
    let item = tokens(&s.body)[0].clone();
    let response = s.click(&item, &json!({"component_type": 26}));
    assert_eq!(response.callback, json!({"type": 6}));
    assert_eq!(
        response.outbound.unwrap().action["action"]["sourceComponentId"],
        "ping"
    );
}

#[test]
fn a_menu_item_opens_a_modal_with_a_color() {
    let mut s = color_menu();
    let item = tokens(&s.body)[1].clone();
    let opened = s.click(&item, &json!({"component_type": 26}));
    assert_eq!(opened.callback["type"], 9);
    assert_eq!(
        opened.callback["data"]["components"][0]["component"]["default"],
        255
    );
    let modal = opened.callback["data"]["custom_id"].clone();
    let answer = |value: Value| {
        json!({"custom_id": modal, "components": [
            {"type": 18, "id": 1, "component": {"type": 28, "id": 2, "custom_id": "2", "value": value}}]})
    };
    for (value, shown) in [(json!(16_711_680), "#FF0000"), (Value::Null, "(none)")] {
        let response = s.submit("u1", MESSAGE, &answer(value.clone()));
        assert_eq!(response.writes, [("/color".to_owned(), value.clone())]);
        let late = s.submit("u2", MESSAGE, &answer(value));
        assert!(unescape(&notice_text(&late)).contains(&format!("Badge: {shown}")));
    }
    let wrong = s.submit("u1", MESSAGE, &answer(json!("red")));
    assert_notice(&wrong, "That input could not be applied.");
}

/// The text and button labels of a message, top to bottom.
fn seen(body: &Value) -> Vec<String> {
    fn walk(value: &Value, out: &mut Vec<String>) {
        match value {
            Value::Object(fields) => {
                for key in ["content", "label"] {
                    out.extend(fields.get(key).and_then(Value::as_str).map(str::to_owned));
                }
                fields.values().for_each(|field| walk(field, out));
            }
            Value::Array(items) => items.iter().for_each(|item| walk(item, out)),
            _ => {}
        }
    }
    let mut out = Vec::new();
    walk(&body["components"], &mut out);
    out
}

/// The `custom_id` of the button labelled `label`.
fn button(body: &Value, label: &str) -> String {
    fn walk(value: &Value, label: &str) -> Option<String> {
        match value {
            Value::Object(fields) => {
                if fields.get("label").and_then(Value::as_str) == Some(label) {
                    return fields.get("custom_id")?.as_str().map(str::to_owned);
                }
                fields.values().find_map(|field| walk(field, label))
            }
            Value::Array(items) => items.iter().find_map(|item| walk(item, label)),
            _ => None,
        }
    }
    walk(&body["components"], label).unwrap_or_else(|| panic!("no button {label} in {body}"))
}

impl Session {
    /// Presses a button that only changes the screen.
    fn press(&mut self, label: &str) {
        let response = self.click(&button(&self.body.clone(), label), &json!({}));
        assert_eq!(response.callback["type"], 7, "{}", response.callback);
        assert_eq!(response.outbound, None, "the session hears nothing of it");
        self.commit(&response);
    }
}

fn tabs() -> Session {
    let set = |value: Value| json!({"functionCall": {"@call": "setValue", "args": {"path": "/tab", "value": value}}});
    Session::new(
        &json!({"tab": "overview", "tests": {"name": "tests"}}),
        &json!([
            {"id": "root", "component": "Message", "children": ["bar", "one", "two"]},
            {"id": "bar", "component": "ActionRow", "children": ["goOne", "menu"]},
            {"id": "goOne", "component": "Button", "label": "Overview", "action": set(json!("overview"))},
            {"id": "menu", "component": "OverflowMenu", "children": ["goTwo"]},
            {"id": "goTwo", "component": "MenuActionItem", "label": "Tests", "action": set(json!({"@path": "/tests/name"}))},
            {"id": "one", "component": "Show", "value": {"@path": "/tab"}, "matches": "overview", "children": ["oneText"]},
            {"id": "oneText", "component": "TextDisplay", "content": "All is well"},
            {"id": "two", "component": "Show", "value": {"@path": "/tab"}, "matches": ["tests", "checks"], "children": ["twoBox"]},
            {"id": "twoBox", "component": "Container", "children": ["twoText"]},
            {"id": "twoText", "component": "TextDisplay", "content": "859 passed"}
        ]),
    )
}

#[test]
fn a_tab_changes_the_screen_without_the_session() {
    let mut s = tabs();
    assert_eq!(seen(&s.body), ["Overview", "Tests", "All is well"]);
    let stale = button(&s.body, "Tests");
    s.press("Tests");
    assert_eq!(s.data("/tab"), "tests");
    assert_eq!(seen(&s.body), ["Overview", "Tests", "859 passed"]);
    s.press("Overview");
    assert_eq!(seen(&s.body), ["Overview", "Tests", "All is well"]);

    // A control of an earlier version only brings the screen up to date.
    let response = s.click(&stale, &json!({}));
    assert_eq!(response.callback["type"], 7);
    assert_eq!(response.writes, []);
    assert_eq!(seen(&response.callback["data"]), seen(&s.body));
}

#[test]
fn a_press_shows_its_answer_at_once_and_tells_the_session() {
    let choice = |id: &str, label: &str| {
        json!({"id": id, "component": "Button", "label": label, "pressed": {"@path": "/answer"},
        "action": {"event": {"name": id, "context": {"version": "2.3", "answer": {"@path": "/answer"}}}}})
    };
    let mut s = Session::new(
        &json!({"answer": null}),
        &json!([
            {"id": "root", "component": "Message", "children": ["question", "open", "yes", "no"]},
            {"id": "question", "component": "TextDisplay", "content": "Release?"},
            {"id": "open", "component": "Show", "matches": {"@path": "/answer"}, "children": ["row"]},
            {"id": "row", "component": "ActionRow", "children": ["approve", "decline"]},
            choice("approve", "Release"),
            choice("decline", "Wait"),
            {"id": "yes", "component": "Show", "value": "approve", "matches": {"@path": "/answer"}, "whenEmpty": "hide", "children": ["yesText"]},
            {"id": "yesText", "component": "TextDisplay", "content": "Released"},
            {"id": "no", "component": "Show", "value": "decline", "matches": {"@path": "/answer"}, "whenEmpty": "hide", "children": ["noText"]},
            {"id": "noText", "component": "TextDisplay", "content": "Waiting"}
        ]),
    );
    assert_eq!(seen(&s.body), ["Release?", "Release", "Wait"]);
    let (approve, decline) = (button(&s.body, "Release"), button(&s.body, "Wait"));
    let response = s.click(&approve, &json!({}));
    assert_eq!(response.callback["type"], 7);
    assert_eq!(seen(&response.callback["data"]), ["Release?", "Released"]);
    let action = response.outbound.as_ref().unwrap().action["action"].clone();
    assert_eq!(action["name"], "approve");
    assert_eq!(
        action["context"],
        json!({"version": "2.3", "answer": "approve"})
    );
    s.commit(&response);
    assert_eq!(s.data("/answer"), "approve");

    // The buttons of the answered version neither tell the session again nor change the answer.
    for late in [approve, decline] {
        let response = s.click(&late, &json!({}));
        assert!(response.outbound.is_none());
        assert_eq!(response.writes, []);
    }
}

#[test]
fn a_path_in_a_list_is_relative_to_its_item() {
    let mut s = Session::new(
        &json!({"open": null, "jobs": [{"id": "a", "done": false}, {"id": "b", "done": false}]}),
        &json!([
            {"id": "root", "component": "Message", "children": {"componentId": "job", "path": "/jobs"}},
            {"id": "job", "component": "Container", "children": ["row", "detail"]},
            {"id": "row", "component": "ActionRow", "children": ["open", "done"]},
            {"id": "open", "component": "Button", "label": {"@path": "id"},
             "action": {"functionCall": {"@call": "setValue", "args": {"path": "/open", "value": {"@path": "id"}}}}},
            {"id": "done", "component": "Button", "label": "Done",
             "action": {"functionCall": {"@call": "setValue", "args": {"path": "done", "value": true}}}},
            {"id": "detail", "component": "Show", "value": {"@path": "id"}, "matches": {"@path": "/open"}, "whenEmpty": "hide",
             "children": ["text"]},
            {"id": "text", "component": "TextDisplay", "content": {"@path": "id"}}
        ]),
    );
    assert_eq!(seen(&s.body), ["a", "Done", "b", "Done"]);
    s.press("b");
    assert_eq!(seen(&s.body), ["a", "Done", "b", "Done", "b"]);
    s.press("Done");
    assert_eq!(
        s.data("/jobs"),
        json!([{"id": "a", "done": true}, {"id": "b", "done": false}])
    );
}

/// A list of `n` items with a status filter and pages of two.
fn paged(n: usize) -> Session {
    let items: Vec<Value> = (1..=n)
        .map(|i| json!({"name": format!("item {i}"), "status": if i % 2 == 0 { "even" } else { "odd" }}))
        .collect();
    Session::new(
        &json!({"items": items, "filter": [], "page": null}),
        &json!([
            {"id": "root", "component": "Message", "children": ["pick", "list"]},
            {"id": "pick", "component": "ActionRow", "children": ["filter"]},
            {"id": "filter", "component": "StringSelect", "minValues": 0, "required": false, "value": {"@path": "/filter"},
             "options": [{"label": "Even", "value": "even"}, {"label": "Odd", "value": "odd"}, {"label": "None", "value": "none"}]},
            {"id": "list", "component": "Pages", "page": {"@path": "/page"}, "pageSize": 2, "children": {"componentId": "item", "path": "/items"}},
            {"id": "item", "component": "Show", "value": {"@path": "status"}, "matches": {"@path": "/filter"}, "children": ["name"]},
            {"id": "name", "component": "TextDisplay", "content": {"@path": "name"}}
        ]),
    )
}

/// What [`seen`] shows below the filter.
fn listed(body: &Value) -> Vec<String> {
    seen(body).split_off(3)
}

#[test]
fn pages_turn_and_stop_at_both_ends() {
    let mut s = paged(5);
    assert_eq!(listed(&s.body), ["item 1", "item 2", "◀", "1 / 3", "▶"]);
    let pager = |s: &Session| {
        let row = s.body["components"].as_array().unwrap().last().unwrap()["components"].clone();
        [0, 1, 2].map(|i| row[i]["disabled"] == true)
    };
    assert_eq!(pager(&s), [true, true, false]);
    s.press("▶");
    assert_eq!(listed(&s.body), ["item 3", "item 4", "◀", "2 / 3", "▶"]);
    assert_eq!(pager(&s), [false, true, false]);
    s.press("▶");
    assert_eq!(listed(&s.body), ["item 5", "◀", "3 / 3", "▶"]);
    assert_eq!(pager(&s), [false, true, true]);
    s.press("◀");
    assert_eq!(s.data("/page"), 2);
    let ids = tokens(&s.body);
    let unique: std::collections::BTreeSet<_> = ids.iter().collect();
    assert_eq!(ids.len(), unique.len(), "{ids:?}");
}

#[test]
fn a_filter_and_its_pages_work_together() {
    let mut s = paged(9);
    for _ in 0..4 {
        s.press("▶");
    }
    assert_eq!(listed(&s.body), ["item 9", "◀", "5 / 5", "▶"]);
    let filter = |s: &mut Session, values: Value| {
        let id = s.body["components"][0]["components"][0]["custom_id"]
            .as_str()
            .unwrap()
            .to_owned();
        let response = s.click(&id, &json!({"values": values}));
        s.commit(&response);
    };
    // Four items are left, so page 5 becomes the last of two.
    filter(&mut s, json!(["even"]));
    assert_eq!(listed(&s.body), ["item 6", "item 8", "◀", "2 / 2", "▶"]);
    // The number of the page stays until a button turns it.
    assert_eq!(s.data("/page"), 5);
    filter(&mut s, json!([]));
    assert_eq!(listed(&s.body), ["item 9", "◀", "5 / 5", "▶"]);
    filter(&mut s, json!(["even"]));
    s.press("◀");
    assert_eq!(listed(&s.body), ["item 2", "item 4", "◀", "1 / 2", "▶"]);
    // Nothing is left, so there are no items and no page buttons.
    filter(&mut s, json!(["none"]));
    assert_eq!(listed(&s.body), Vec::<String>::new());
    filter(&mut s, json!([]));
    assert_eq!(listed(&s.body), ["item 1", "item 2", "◀", "1 / 5", "▶"]);
}

#[test]
fn a_container_with_nothing_to_show_disappears() {
    let mut s = Session::new(
        &json!({"on": true}),
        &json!([
            {"id": "root", "component": "Message", "children": ["text", "box"]},
            {"id": "text", "component": "TextDisplay", "content": "Always"},
            {"id": "box", "component": "Container", "children": ["row"]},
            {"id": "row", "component": "ActionRow", "children": ["when"]},
            {"id": "when", "component": "Show", "value": {"@path": "/on"}, "matches": true, "children": ["off"]},
            {"id": "off", "component": "Button", "label": "Hide",
             "action": {"functionCall": {"@call": "setValue", "args": {"path": "/on", "value": false}}}}
        ]),
    );
    s.press("Hide");
    assert_eq!(seen(&s.body), ["Always"]);
    assert_eq!(s.body["components"].as_array().unwrap().len(), 1);
}

#[test]
fn a_screen_that_does_not_fit_is_refused_and_reported() {
    let mut s = Session::new(
        &json!({"all": false, "items": vec![json!({}); 41]}),
        &json!([
            {"id": "root", "component": "Message", "children": ["row", "rest"]},
            {"id": "row", "component": "ActionRow", "children": ["more"]},
            {"id": "more", "component": "Button", "label": "All",
             "action": {"functionCall": {"@call": "setValue", "args": {"path": "/all", "value": true}}}},
            {"id": "rest", "component": "Show", "value": {"@path": "/all"}, "matches": true, "children": {"componentId": "t", "path": "/items"}},
            {"id": "t", "component": "TextDisplay", "content": "x"}
        ]),
    );
    let response = s.click(&button(&s.body.clone(), "All"), &json!({}));
    assert_notice(&response, "could not be applied");
    assert_eq!(response.writes, []);
    let problem = response.problem.expect("the session learns of it");
    assert!(problem.message().contains("component more"), "{problem}");
    assert!(problem.message().contains("at most 40"), "{problem}");
    assert_eq!(s.data("/all"), false);
}

#[test]
fn a_korean_reader_can_recover_from_an_expired_form() {
    let at = Timestamp::parse("2026-01-01T00:00:00Z").unwrap();
    let origin = Origin {
        locale: Some("ko"),
        interaction_id: "1",
        user_id: "2",
        message_id: MESSAGE,
        at: &at,
        now_ms: 0,
    };
    let ended = click(&processor(), None, &json!({}), &origin);
    assert_notice(&ended, "새 카드를 요청하세요");
    let submit = submit(
        &processor(),
        None,
        &json!({"custom_id":"m.1","components":[{"type":18,"component":{"type":4,"custom_id":"field","value":"my answer"}}]}),
        &origin,
    );
    assert_notice(&submit, "새 카드를 요청하세요");
    assert!(notice_text(&submit).contains("my answer"));
}
