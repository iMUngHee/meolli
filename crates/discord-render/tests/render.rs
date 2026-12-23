//! Golden render tests: surfaces built through the core with the Discord catalog, resolved
//! with the renderer's node budget and rendered, compared with the JSON files under
//! `tests/golden/` (`docs/roadmap.md`, stage 2; `docs/a2ui/conformance.md`, "Tests meolli
//! owns because of skips").
//!
//! Each golden file is an array of steps, one per payload or write, each holding the
//! message body (`null` when nothing is posted), its controls, and every `Modal` in the tree
//! rendered as a modal. `MEOLLI_UPDATE_GOLDEN=1` rewrites the files instead of comparing.
#![expect(
    clippy::disallowed_methods,
    reason = "golden tests read and rewrite their files and read MEOLLI_UPDATE_GOLDEN; the renderer's no-I/O rule covers the library, not its tests"
)]

use std::collections::BTreeSet;

use meolli_a2ui::{MessageProcessor, Node, PreCommit, Prop, Tree};
use meolli_discord_render::{
    Control, MAX_NODES, RenderContext, SendMarker, catalog, render_message, render_modal, retire,
};
use serde_json::{Value, json};

mod common;

use common::{example, processor, surface_id};

/// The send marker the goldens are rendered with.
const MARKER: u32 = 7;

/// Every golden case, one file each.
const CASES: [&str; 13] = [
    "menus-and-folds",
    "every-component",
    "valid-modal",
    "message-fields",
    "modal-fields",
    "progressive",
    "two-way",
    "template-order",
    "actions",
    "alt-text",
    "markdown",
    "fallbacks",
    "retired",
];

fn context(marker: u32, revision: u64) -> RenderContext {
    RenderContext {
        marker: SendMarker::new(marker).unwrap(),
        revision,
    }
}

fn golden_path(name: &str) -> String {
    format!("{}/tests/golden/{name}.json", env!("CARGO_MANIFEST_DIR"))
}

fn read_golden(name: &str) -> Value {
    let text = std::fs::read_to_string(golden_path(name))
        .unwrap_or_else(|e| panic!("golden {name}: {e}; create it with MEOLLI_UPDATE_GOLDEN=1"));
    serde_json::from_str(&text).unwrap()
}

/// Compares `actual` with the golden file `name`, or rewrites the file when
/// `MEOLLI_UPDATE_GOLDEN=1`.
fn golden(name: &str, actual: &Value) {
    if std::env::var("MEOLLI_UPDATE_GOLDEN").as_deref() == Ok("1") {
        let text = serde_json::to_string_pretty(actual).unwrap() + "\n";
        std::fs::write(golden_path(name), text).unwrap();
        return;
    }
    assert_eq!(
        *actual,
        read_golden(name),
        "golden {name} differs; check the change, then rewrite with MEOLLI_UPDATE_GOLDEN=1"
    );
}

fn control_json(control: &Control) -> Value {
    json!({
        "customId": control.custom_id,
        "path": control.path,
        "componentId": control.instance_id.component_id,
        "dataPath": control.instance_id.data_path,
        "occurrence": control.instance_id.occurrence,
    })
}

fn modal_paths(node: &Node, out: &mut Vec<String>) {
    if node.type_name.as_deref() == Some("Modal") {
        out.push(node.path.clone());
    }
    for prop in node.props.values() {
        match prop {
            Prop::Child(child) => modal_paths(child, out),
            Prop::Children(children) => children.iter().for_each(|c| modal_paths(c, out)),
            _ => {}
        }
    }
}

/// One step: the tree rendered as a message at `revision`, and each of its modals.
fn render_tree(tree: &Tree, revision: u64) -> Value {
    let rendered = render_message(tree, &context(MARKER, revision));
    let mut paths = Vec::new();
    if let Some(root) = &tree.root {
        modal_paths(root, &mut paths);
    }
    let modals: Vec<Value> = paths
        .iter()
        .map(|path| {
            let modal = render_modal(tree, path, &format!("modal:{path}")).unwrap();
            json!({
                "path": path,
                "body": modal.body,
                "inputs": modal.inputs.iter().map(control_json).collect::<Vec<_>>(),
            })
        })
        .collect();
    let controls: Vec<Value> = rendered
        .as_ref()
        .map_or_else(Vec::new, |r| r.controls.iter().map(control_json).collect());
    json!({
        "message": rendered.map(|r| r.body),
        "controls": controls,
        "modals": modals,
    })
}

fn resolve<H: PreCommit>(processor: &MessageProcessor<H>, surface: &str) -> Tree {
    processor.view(surface).unwrap().resolve(MAX_NODES).unwrap()
}

fn step<H: PreCommit>(processor: &MessageProcessor<H>, surface: &str, revision: u64) -> Value {
    render_tree(&resolve(processor, surface), revision)
}

/// A `createSurface` payload for `surface` with the Discord catalog.
fn create(surface: &str, data: &Value, components: &Value) -> Value {
    json!({"version": "1.0", "createSurface": {
        "surfaceId": surface,
        "catalogId": meolli_discord_render::CATALOG_ID,
        "dataModel": data,
        "components": components,
    }})
}

/// Renders the surface a single `createSurface` payload creates.
fn render_created(payload: &Value) -> Value {
    let mut processor = processor();
    processor.process(payload).unwrap();
    json!([step(&processor, surface_id(payload), 1)])
}

#[test]
fn every_component() {
    golden(
        "every-component",
        &render_created(&example("every-component")),
    );
}

#[test]
fn valid_modal() {
    golden("valid-modal", &render_created(&example("valid")));
}

fn message_fields_payload() -> Value {
    create(
        "fields-1",
        &json!({"pick": ["b"]}),
        &json!([
            {"id": "root", "component": "Message", "children": ["box", "promo", "logoSection", "buttons", "pickRow", "channelRow"]},
            {"id": "box", "component": "Container", "accentColor": 16_711_680, "spoiler": true, "children": ["title", "shots", "line", "gap"]},
            {"id": "title", "component": "TextDisplay", "content": "Fields"},
            {"id": "shots", "component": "MediaGallery", "items": [{"url": "https://example.com/a.png", "description": "A", "spoiler": true}]},
            {"id": "line", "component": "Separator", "divider": false, "spacing": "large"},
            {"id": "gap", "component": "Separator"},
            {"id": "promo", "component": "Section", "children": ["promoText"], "accessory": "go"},
            {"id": "promoText", "component": "TextDisplay", "content": "Start now"},
            {"id": "go", "component": "Button", "label": "Go", "style": "primary", "action": {"event": {"name": "go"}}},
            {"id": "logoSection", "component": "Section", "children": ["logoText"], "accessory": "logo"},
            {"id": "logoText", "component": "TextDisplay", "content": "Logo"},
            {"id": "logo", "component": "Thumbnail", "url": "https://example.com/logo.png", "description": "Logo", "spoiler": true},
            {"id": "buttons", "component": "ActionRow", "children": ["docs", "stop", "ok", "plain"]},
            {"id": "docs", "component": "Button", "label": "Docs", "style": "link", "url": "https://example.com/docs", "emoji": {"name": "📘"}},
            {"id": "stop", "component": "Button", "label": "Stop", "style": "danger", "disabled": true, "action": {"event": {"name": "stop"}}},
            {"id": "ok", "component": "Button", "style": "success", "emoji": {"id": "123456789012345678", "name": "ok", "animated": true}, "action": {"event": {"name": "ok"}}},
            {"id": "plain", "component": "Button", "label": "Plain", "action": {"event": {"name": "plain"}}},
            {"id": "pickRow", "component": "ActionRow", "children": ["pick"]},
            {"id": "pick", "component": "StringSelect", "placeholder": "Pick some", "minValues": 0, "maxValues": 2, "required": false,
             "options": [{"label": "A", "value": "a", "description": "First", "emoji": {"name": "🅰"}}, {"label": "B", "value": "b"}],
             "value": {"@path": "/pick"}},
            {"id": "channelRow", "component": "ActionRow", "children": ["channel"]},
            {"id": "channel", "component": "ChannelSelect", "channelTypes": [0, 5], "placeholder": "Channel", "minValues": 1, "maxValues": 3,
             "disabled": true, "value": {"@path": "/channels"}}
        ]),
    )
}

#[test]
fn message_fields() {
    golden("message-fields", &render_created(&message_fields_payload()));
}

#[test]
fn menus_and_folds() {
    let payload = create(
        "menus-1",
        &json!({"open": true, "notes": [{"title": "First", "text": "One"}, {"title": "Second", "text": "Two"}]}),
        &json!([
            {"id": "root", "component": "Message", "children": ["fold", "sec", "row"]},
            {"id": "fold", "component": "Collapsible", "children": {"componentId": "note", "path": "/notes"}},
            {"id": "note", "component": "CollapsibleItem", "label": {"@path": "title"}, "description": "A note",
             "expanded": {"@path": "/open"}, "children": ["noteText", "noteRow"]},
            {"id": "noteText", "component": "TextDisplay", "content": {"@path": "text"}},
            {"id": "noteRow", "component": "ActionRow", "children": ["done"]},
            {"id": "done", "component": "Button", "label": "Done", "action": {"event": {"name": "done"}}},
            {"id": "sec", "component": "Section", "children": ["secText"], "accessory": "secMenu"},
            {"id": "secText", "component": "TextDisplay", "content": "More"},
            {"id": "secMenu", "component": "OverflowMenu", "children": ["single"]},
            {"id": "single", "component": "MenuActionItem", "label": "Single", "action": {"event": {"name": "single"}}},
            {"id": "row", "component": "ActionRow", "children": ["go", "menu"]},
            {"id": "go", "component": "Button", "label": "Go", "action": {"event": {"name": "go"}}},
            {"id": "menu", "component": "OverflowMenu", "children": ["a", "b", "form", "d"]},
            {"id": "a", "component": "MenuActionItem", "label": "A", "group": "Safe", "description": "First", "emoji": {"name": "🅰"},
             "action": {"event": {"name": "a"}}},
            {"id": "b", "component": "MenuActionItem", "label": "B", "group": "Safe", "disabled": true, "action": {"event": {"name": "b"}}},
            {"id": "form", "component": "Modal", "title": "Form", "trigger": "c", "content": ["colorLabel"], "action": {"event": {"name": "form"}}},
            {"id": "c", "component": "MenuActionItem", "label": "C", "group": "Careful", "style": "danger"},
            {"id": "colorLabel", "component": "Label", "label": "Color", "child": "color"},
            {"id": "color", "component": "ColorPicker", "value": {"@path": "/color"}},
            {"id": "d", "component": "MenuActionItem", "label": "D", "style": "link", "url": "https://example.com/d"}
        ]),
    );
    let rendered = render_created(&payload);
    let retired = retire(&rendered[0]["message"]);
    for component in retired["components"].as_array().unwrap() {
        walk(component, &mut |c| {
            assert_eq!(
                c["disabled"] == true,
                c.get("custom_id").is_some(),
                "only what acts is disabled: {c}"
            );
        });
    }
    golden("menus-and-folds", &rendered);
}

#[test]
fn a_thumbnail_takes_every_size() {
    let sizes = [
        "largeResponsive",
        "large",
        "mediumResponsive",
        "medium",
        "small",
    ];
    for (expected, size) in sizes.iter().enumerate() {
        let rendered = render_created(&create(
            "size",
            &json!({}),
            &json!([
                {"id": "root", "component": "Message", "children": ["sec"]},
                {"id": "sec", "component": "Section", "children": ["t"], "accessory": "thumb"},
                {"id": "t", "component": "TextDisplay", "content": "x"},
                {"id": "thumb", "component": "Thumbnail", "url": "https://example.com/a.png", "size": size}
            ]),
        ));
        let accessory = &rendered[0]["message"]["components"][0]["accessory"];
        assert_eq!(accessory["size"], expected, "{size}");
    }
}

#[test]
fn an_empty_optional_text_is_left_out() {
    let rendered = render_created(&create(
        "empty",
        &json!({"none": ""}),
        &json!([
            {"id": "root", "component": "Message", "children": ["fold", "row"]},
            {"id": "fold", "component": "Collapsible", "children": ["item"]},
            {"id": "item", "component": "CollapsibleItem", "label": "Item", "description": {"@path": "/none"}, "children": ["t"]},
            {"id": "t", "component": "TextDisplay", "content": "x"},
            {"id": "row", "component": "ActionRow", "children": ["menu"]},
            {"id": "menu", "component": "OverflowMenu", "children": ["a", "b"]},
            {"id": "a", "component": "MenuActionItem", "label": "A", "group": {"@path": "/none"}, "description": {"@path": "/none"},
             "action": {"event": {"name": "a"}}},
            {"id": "b", "component": "MenuActionItem", "label": "B", "action": {"event": {"name": "b"}}}
        ]),
    ));
    let components = &rendered[0]["message"]["components"];
    assert!(
        components[0]["items"][0].get("description").is_none(),
        "{components}"
    );
    let groups = components[1]["components"][0]["groups"].as_array().unwrap();
    assert_eq!(groups.len(), 1, "{components}");
    assert!(groups[0].get("label").is_none(), "{components}");
    assert!(
        groups[0]["components"][0].get("description").is_none(),
        "{components}"
    );
}

#[test]
fn modal_fields() {
    let payload = create(
        "modal-fields-1",
        &json!({"text": "", "files": [], "pick": ["x"], "roles": []}),
        &json!([
            {"id": "root", "component": "Message", "children": ["row"]},
            {"id": "row", "component": "ActionRow", "children": ["form"]},
            {"id": "form", "component": "Modal", "title": "Report", "trigger": "open", "content": ["textLabel", "fileLabel", "pickLabel", "roleLabel", "note"],
             "action": {"event": {"name": "report", "context": {"text": {"@path": "/text"}, "files": {"@path": "/files"}}}}},
            {"id": "open", "component": "Button", "label": "Report"},
            {"id": "textLabel", "component": "Label", "label": "What happened", "description": "A few sentences", "child": "text"},
            {"id": "text", "component": "TextInput", "style": "paragraph", "minLength": 10, "maxLength": 500, "required": true,
             "placeholder": "Describe it", "value": {"@path": "/text"}},
            {"id": "fileLabel", "component": "Label", "label": "Screenshots", "child": "files"},
            {"id": "files", "component": "FileUpload", "minValues": 0, "maxValues": 3, "required": false, "fileTypes": ["image", ".PDF"],
             "value": {"@path": "/files"}},
            {"id": "pickLabel", "component": "Label", "label": "Area", "child": "pick"},
            {"id": "pick", "component": "StringSelect", "required": true, "disabled": true,
             "options": [{"label": "X", "value": "x"}, {"label": "Y", "value": "y"}], "value": {"@path": "/pick"}},
            {"id": "roleLabel", "component": "Label", "label": "Notify", "child": "roles"},
            {"id": "roles", "component": "RoleSelect", "minValues": 0, "required": false, "value": {"@path": "/roles"}},
            {"id": "note", "component": "TextDisplay", "content": "Thanks."}
        ]),
    );
    golden("modal-fields", &render_created(&payload));
}

#[test]
fn progressive() {
    let mut processor = processor();
    let surface = "progressive-1";
    let mut steps = Vec::new();
    processor
        .process(&json!({"version": "1.0", "createSurface": {
            "surfaceId": surface,
            "catalogId": meolli_discord_render::CATALOG_ID,
            "dataModel": {"greeting": "Hello"}
        }}))
        .unwrap();
    steps.push(step(&processor, surface, 1));
    processor
        .process(&json!({"version": "1.0", "updateComponents": {"surfaceId": surface, "components": [
            {"id": "root", "component": "Message", "children": ["hello", "row"]},
            {"id": "hello", "component": "TextDisplay", "content": {"@path": "/greeting"}},
            {"id": "row", "component": "ActionRow", "children": ["wave"]},
            {"id": "wave", "component": "Button", "label": "Wave", "action": {"event": {"name": "wave"}}}
        ]}}))
        .unwrap();
    steps.push(step(&processor, surface, 2));
    processor
        .process(&json!({"version": "1.0", "updateDataModel": {"surfaceId": surface, "path": "/greeting", "value": "Hello again"}}))
        .unwrap();
    steps.push(step(&processor, surface, 3));
    golden("progressive", &Value::Array(steps));
}

#[test]
fn two_way() {
    let mut processor = processor();
    let surface = "two-way-1";
    processor
        .process(&create(
            surface,
            &json!({
                "pick": ["b"], "users": ["111"], "roles": [], "channels": ["444"],
                "mentions": [{"id": "222", "type": "role"}, {"id": "333", "type": "user"}],
                "text": "draft", "kind": "minor", "tags": ["ops"], "agree": true, "files": []
            }),
            &json!([
                {"id": "root", "component": "Message", "children": ["pickRow", "userRow", "roleRow", "mentionRow", "channelRow", "formRow"]},
                {"id": "pickRow", "component": "ActionRow", "children": ["pick"]},
                {"id": "pick", "component": "StringSelect", "maxValues": 2, "options": [{"label": "A", "value": "a"}, {"label": "B", "value": "b"}], "value": {"@path": "/pick"}},
                {"id": "userRow", "component": "ActionRow", "children": ["users"]},
                {"id": "users", "component": "UserSelect", "value": {"@path": "/users"}},
                {"id": "roleRow", "component": "ActionRow", "children": ["roles"]},
                {"id": "roles", "component": "RoleSelect", "value": {"@path": "/roles"}},
                {"id": "mentionRow", "component": "ActionRow", "children": ["mentions"]},
                {"id": "mentions", "component": "MentionableSelect", "maxValues": 2, "value": {"@path": "/mentions"}},
                {"id": "channelRow", "component": "ActionRow", "children": ["channels"]},
                {"id": "channels", "component": "ChannelSelect", "value": {"@path": "/channels"}},
                {"id": "formRow", "component": "ActionRow", "children": ["form"]},
                {"id": "form", "component": "Modal", "title": "Details", "trigger": "open", "content": ["textLabel", "kindLabel", "tagLabel", "agreeLabel", "fileLabel"],
                 "action": {"event": {"name": "details", "context": {"files": {"@path": "/files"}}}}},
                {"id": "open", "component": "Button", "label": "Details"},
                {"id": "textLabel", "component": "Label", "label": "Text", "child": "text"},
                {"id": "text", "component": "TextInput", "value": {"@path": "/text"}},
                {"id": "kindLabel", "component": "Label", "label": "Kind", "child": "kind"},
                {"id": "kind", "component": "RadioGroup", "options": [{"value": "patch", "label": "Patch"}, {"value": "minor", "label": "Minor"}], "value": {"@path": "/kind"}},
                {"id": "tagLabel", "component": "Label", "label": "Tags", "child": "tags"},
                {"id": "tags", "component": "CheckboxGroup", "options": [{"value": "docs", "label": "Docs"}, {"value": "ops", "label": "Ops"}], "value": {"@path": "/tags"}},
                {"id": "agreeLabel", "component": "Label", "label": "Agree", "child": "agree"},
                {"id": "agree", "component": "Checkbox", "value": {"@path": "/agree"}},
                {"id": "fileLabel", "component": "Label", "label": "Files", "child": "files"},
                {"id": "files", "component": "FileUpload", "value": {"@path": "/files"}}
            ]),
        ))
        .unwrap();
    let mut steps = vec![step(&processor, surface, 1)];
    let upload = json!([{"id": "999", "filename": "shot.png", "url": "https://cdn.discordapp.com/attachments/1/2/shot.png", "contentType": "image/png", "size": 10}]);
    for (pointer, value) in [
        ("/pick", json!(["a", "b"])),
        ("/roles", json!(["555"])),
        ("/mentions", json!([])),
        ("/text", json!("final")),
        ("/kind", json!("patch")),
        ("/tags", json!(["docs", "ops"])),
        ("/agree", json!(false)),
        ("/files", upload),
    ] {
        processor.write(surface, pointer, value).unwrap();
    }
    steps.push(step(&processor, surface, 2));
    let rendered = Value::Array(steps);
    let modal = rendered[1]["modals"][0]["body"].to_string();
    assert!(
        !modal.contains("shot.png"),
        "uploaded files have no prefill in Discord and stay out of the modal body"
    );
    golden("two-way", &rendered);
}

#[test]
fn template_order() {
    let mut processor = processor();
    let surface = "template-1";
    processor
        .process(&create(
            surface,
            &json!({"items": [{"name": "A"}, {"name": "B"}, {"name": "C"}]}),
            &json!([
                {"id": "root", "component": "Message", "children": ["list"]},
                {"id": "list", "component": "Container", "children": {"componentId": "item", "path": "/items"}},
                {"id": "item", "component": "ActionRow", "children": ["choose"]},
                {"id": "choose", "component": "Button", "label": {"@path": "name"},
                 "action": {"event": {"name": "choose", "context": {"name": {"@path": "name"}}}}}
            ]),
        ))
        .unwrap();
    let mut steps = vec![step(&processor, surface, 1)];
    processor
        .process(
            &json!({"version": "1.0", "updateDataModel": {"surfaceId": surface, "path": "/items",
            "value": [{"name": "C"}, {"name": "A"}, {"name": "B"}]}}),
        )
        .unwrap();
    steps.push(step(&processor, surface, 2));
    golden("template-order", &Value::Array(steps));
}

#[test]
fn actions() {
    let payload = create(
        "actions-1",
        &json!({}),
        &json!([
            {"id": "root", "component": "Message", "children": ["row", "offer", "pickRow", "userRow"]},
            {"id": "row", "component": "ActionRow", "children": ["approve", "docs", "askForm"]},
            {"id": "approve", "component": "Button", "label": "Approve", "action": {"event": {"name": "approve"}}},
            {"id": "docs", "component": "Button", "label": "Docs", "style": "link", "url": "https://example.com/docs"},
            {"id": "askForm", "component": "Modal", "title": "Ask", "trigger": "ask", "content": ["askNote"], "action": {"event": {"name": "ask"}}},
            {"id": "ask", "component": "Button", "label": "Ask"},
            {"id": "askNote", "component": "TextDisplay", "content": "Ask anything."},
            {"id": "offer", "component": "Section", "children": ["offerText"], "accessory": "replyForm"},
            {"id": "offerText", "component": "TextDisplay", "content": "Reply to the offer"},
            {"id": "replyForm", "component": "Modal", "title": "Reply", "trigger": "reply", "content": ["replyNote"], "action": {"event": {"name": "reply"}}},
            {"id": "reply", "component": "Button", "label": "Reply"},
            {"id": "replyNote", "component": "TextDisplay", "content": "Say something."},
            {"id": "pickRow", "component": "ActionRow", "children": ["pick"]},
            {"id": "pick", "component": "StringSelect", "options": [{"label": "A", "value": "a"}], "value": {"@path": "/pick"},
             "action": {"event": {"name": "picked"}}},
            {"id": "userRow", "component": "ActionRow", "children": ["user"]},
            {"id": "user", "component": "UserSelect", "value": {"@path": "/user"}}
        ]),
    );
    golden("actions", &render_created(&payload));
}

#[test]
fn alt_text() {
    let payload = create(
        "alt-1",
        &json!({"label": "Screenshots"}),
        &json!([
            {"id": "root", "component": "Message", "children": ["labelled", "described", "shots"]},
            {"id": "labelled", "component": "Section", "children": ["labelledText"], "accessory": "logo"},
            {"id": "labelledText", "component": "TextDisplay", "content": "Label only"},
            {"id": "logo", "component": "Thumbnail", "url": "https://example.com/logo.png", "@accessibility": {"label": "Project logo"}},
            {"id": "described", "component": "Section", "children": ["describedText"], "accessory": "photo"},
            {"id": "describedText", "component": "TextDisplay", "content": "Own description"},
            {"id": "photo", "component": "Thumbnail", "url": "https://example.com/photo.png", "description": "Team photo",
             "@accessibility": {"label": "Not used"}},
            {"id": "shots", "component": "MediaGallery", "@accessibility": {"label": {"@path": "/label"}},
             "items": [{"url": "https://example.com/1.png", "description": "First"}, {"url": "https://example.com/2.png"}]}
        ]),
    );
    golden("alt-text", &render_created(&payload));
}

#[test]
fn markdown() {
    let text = "# Title\n**bold** _it_ `code` <@123> <@&456> @everyone <#789>\n> [docs](https://example.com/docs)";
    let payload = create(
        "markdown-1",
        &json!({}),
        &json!([
            {"id": "root", "component": "Message", "children": ["text"]},
            {"id": "text", "component": "TextDisplay", "content": text}
        ]),
    );
    let rendered = render_created(&payload);
    assert_eq!(rendered[0]["message"]["components"][0]["content"], text);
    assert_eq!(
        rendered[0]["message"]["allowed_mentions"],
        json!({"parse": []})
    );
    golden("markdown", &rendered);
}

#[test]
fn fallbacks() {
    // No ValidationConfig, so a dangling reference reaches the resolver as a pending node.
    let mut processor = MessageProcessor::new(vec![catalog()], None).unwrap();
    let dangling = create(
        "fallback-1",
        &json!({}),
        &json!([
            {"id": "root", "component": "Message", "children": ["here", "missing"]},
            {"id": "here", "component": "TextDisplay", "content": "Still here"}
        ]),
    );
    let empty = create(
        "fallback-2",
        &json!({}),
        &json!([{"id": "root", "component": "Message", "children": []}]),
    );
    processor.process(&dangling).unwrap();
    processor.process(&empty).unwrap();
    let rendered = json!([
        step(&processor, "fallback-1", 1),
        step(&processor, "fallback-2", 1)
    ]);
    assert_eq!(rendered[1]["message"]["components"], json!([]));
    golden("fallbacks", &rendered);
}

/// A body with every `disabled` key removed.
fn without_disabled(value: &Value) -> Value {
    match value {
        Value::Object(fields) => Value::Object(
            fields
                .iter()
                .filter(|(k, _)| k.as_str() != "disabled")
                .map(|(k, v)| (k.clone(), without_disabled(v)))
                .collect(),
        ),
        Value::Array(items) => Value::Array(items.iter().map(without_disabled).collect()),
        other => other.clone(),
    }
}

#[test]
fn retired() {
    let rendered = render_created(&message_fields_payload());
    let body = &rendered[0]["message"];
    let retired = retire(body);
    assert_eq!(without_disabled(&retired), without_disabled(body));
    golden("retired", &retired);
}

/// The message and modal bodies of every golden step.
fn golden_bodies() -> Vec<(String, Value, bool)> {
    let mut bodies = Vec::new();
    for case in CASES {
        let golden = read_golden(case);
        let steps = if case == "retired" {
            vec![json!({"message": golden, "modals": []})]
        } else {
            golden.as_array().unwrap().clone()
        };
        for step in steps {
            if !step["message"].is_null() {
                bodies.push((case.to_owned(), step["message"].clone(), true));
            }
            for modal in step["modals"].as_array().unwrap() {
                bodies.push((case.to_owned(), modal["body"].clone(), false));
            }
        }
    }
    bodies
}

fn walk(component: &Value, f: &mut impl FnMut(&Value)) {
    f(component);
    // Items of a collapsible and groups of a menu are no components of their own.
    for key in ["items", "groups"] {
        for entry in component[key].as_array().into_iter().flatten() {
            for inner in entry["components"].as_array().into_iter().flatten() {
                walk(inner, f);
            }
        }
    }
    for key in ["components", "accessory", "component"] {
        match component.get(key) {
            Some(Value::Array(items)) => items.iter().for_each(|c| walk(c, f)),
            Some(child @ Value::Object(_)) => walk(child, f),
            _ => {}
        }
    }
}

#[test]
fn goldens_cover_every_rendered_component() {
    let mut types = BTreeSet::new();
    let mut modals = 0;
    for (_, body, message) in golden_bodies() {
        modals += usize::from(!message);
        for component in body["components"].as_array().unwrap() {
            walk(component, &mut |c| {
                types.insert(c["type"].as_u64().unwrap());
            });
        }
    }
    let expected: BTreeSet<u64> = [
        1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 17, 18, 19, 21, 22, 23, 24, 25, 26, 28,
    ]
    .into();
    assert_eq!(types, expected);
    assert!(modals > 0, "at least one modal body");
}

#[test]
fn every_body_keeps_the_rendering_rules() {
    for (case, body, message) in golden_bodies() {
        let mut ids = BTreeSet::new();
        let mut tokens = BTreeSet::new();
        let components = body["components"].as_array().unwrap();
        for component in components {
            walk(component, &mut |c| {
                assert!(ids.insert(c["id"].as_u64().unwrap()), "{case}: repeated id");
                if let Some(token) = c.get("custom_id").and_then(Value::as_str) {
                    assert!((1..=100).contains(&token.len()), "{case}: custom_id length");
                    assert!(
                        tokens.insert(token.to_owned()),
                        "{case}: repeated custom_id"
                    );
                }
            });
        }
        if message {
            assert_eq!(body["flags"], 32768, "{case}");
            assert_eq!(body["allowed_mentions"], json!({"parse": []}), "{case}");
            if let Some(first) = components.first() {
                assert_eq!(
                    first["id"], MARKER,
                    "{case}: the first component carries the marker"
                );
            }
        }
    }
}

/// `body` with each `custom_id` replaced, and the replaced tokens.
fn split_tokens(value: &Value, tokens: &mut Vec<String>) -> Value {
    match value {
        Value::Object(fields) => Value::Object(
            fields
                .iter()
                .map(|(k, v)| {
                    if k == "custom_id" {
                        tokens.push(v.as_str().unwrap().to_owned());
                        (k.clone(), json!("token"))
                    } else {
                        (k.clone(), split_tokens(v, tokens))
                    }
                })
                .collect(),
        ),
        Value::Array(items) => {
            Value::Array(items.iter().map(|v| split_tokens(v, tokens)).collect())
        }
        other => other.clone(),
    }
}

fn every_component_tree() -> Tree {
    let payload = example("every-component");
    let mut processor = processor();
    processor.process(&payload).unwrap();
    resolve(&processor, surface_id(&payload))
}

#[test]
fn a_new_revision_changes_only_the_tokens() {
    let tree = every_component_tree();
    let first = render_message(&tree, &context(MARKER, 1)).unwrap();
    let second = render_message(&tree, &context(MARKER, 2)).unwrap();
    let (mut old, mut new) = (Vec::new(), Vec::new());
    assert_eq!(
        split_tokens(&first.body, &mut old),
        split_tokens(&second.body, &mut new)
    );
    assert!(old.iter().all(|token| !new.contains(token)));
    assert_eq!(
        old[0],
        format!(
            "{MARKER}.1.{}",
            first.body["components"][0]["components"][6]["components"][0]["id"]
        )
    );
    let paths = |r: &meolli_discord_render::Rendered| {
        r.controls
            .iter()
            .map(|c| c.path.clone())
            .collect::<Vec<_>>()
    };
    assert_eq!(paths(&first), paths(&second));
}

#[test]
fn ids_start_at_the_marker_and_skip_it() {
    let tree = every_component_tree();
    for marker in [2, 1000] {
        let rendered = render_message(&tree, &context(marker, 1)).unwrap();
        let mut ids = Vec::new();
        for component in rendered.body["components"].as_array().unwrap() {
            walk(component, &mut |c| ids.push(c["id"].as_u64().unwrap()));
        }
        let count = u64::try_from(ids.len()).unwrap();
        let mut expected: Vec<u64> = (1..=count).filter(|&id| id != u64::from(marker)).collect();
        expected.truncate(ids.len() - 1);
        expected.insert(0, u64::from(marker));
        assert_eq!(ids, expected, "marker {marker}");
    }
}

#[test]
fn render_modal_needs_a_modal() {
    let tree = every_component_tree();
    assert!(
        render_modal(&tree, "", "x").is_none(),
        "the root is a Message"
    );
    assert!(render_modal(&tree, "/nowhere", "x").is_none());
    assert!(
        render_message(
            &Tree {
                root: None,
                problems: Vec::new()
            },
            &context(MARKER, 1)
        )
        .is_none()
    );
}
