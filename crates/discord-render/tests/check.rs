//! The Discord check through the real core: every slot rule, limit and budget of
//! `docs/discord/catalog.md` and `docs/discord/renderer.md` has a case that is refused and
//! leaves the surface unchanged, every count or length limit a case accepted at its limit,
//! and refusals point into the refused message (`docs/roadmap.md`, stage 2).

use std::collections::BTreeSet;

use meolli_discord_render::{
    CATALOG_ID, MAX_ACTION_BYTES, check_action, check_partial_components, processor,
};
use serde_json::{Value, json};

/// Every individual rule and limit the check and the core enforce for the Discord catalog.
const RULES: &[&str] = &[
    "budget.components",
    "budget.data",
    "budget.nodes",
    "file",
    "message.empty",
    "row.children",
    "collapsible.item",
    "menu.trigger",
    "menu.action",
    "menu.link-action",
    "menu.link-url",
    "menu.url-non-link",
    "show.slot",
    "show.hidden",
    "show.call",
    "pages.page",
    "set.path",
    "set.value",
    "section.children",
    "section.accessory",
    "modal.trigger",
    "modal.content",
    "button.action",
    "button.link-action",
    "button.link-url",
    "button.url-non-link",
    "context.disabled",
    "context.select-action",
    "min.zero-required",
    "min.above-max",
    "defaults.entity-count",
    "defaults.unknown-option",
    "forwarding",
    "bound.string-select",
    "bound.entity",
    "bound.mentionable",
    "bound.text-input",
    "bound.radio",
    "bound.checkbox-group",
    "bound.checkbox",
    "bound.color",
    "bound.file-upload",
    "dynamic.type",
    "dynamic.required",
    "dynamic.options-shape",
    "dynamic.items-shape",
    "dynamic.emoji",
    "len.button-label",
    "len.link-url",
    "len.select-placeholder",
    "len.option-label",
    "len.option-value",
    "len.option-description",
    "len.text-input-value",
    "len.text-input-placeholder",
    "len.label",
    "len.label-description",
    "len.alt-text",
    "len.alt-label",
    "len.item-description",
    "len.modal-title",
    "count.string-options",
    "count.radio-options",
    "count.checkbox-options",
    "count.gallery-items",
    "count.file-types",
    "count.collapsible-items",
    "count.menu-items",
    "len.item-label",
    "len.item-text",
    "len.menu-label",
    "len.menu-group",
    "len.menu-text",
    "emitted.components",
    "emitted.nested",
    "text.message",
    "text.modal",
    "url.thumbnail",
    "url.item",
    "url.link",
    "url.text-scheme",
    "url.text-target",
    "core.label-child",
    "core.text-input-length",
    "core.file-upload-count",
    "core.select-count",
];

/// Rules with a count or length limit, each needing a case accepted at the limit. The node
/// budget is left out: the Discord catalog cannot reach exactly 1000 nodes without passing
/// the 40-component limit first, and the core's own tests cover its boundary.
const LIMITS: &[&str] = &[
    "budget.components",
    "budget.data",
    "len.button-label",
    "len.link-url",
    "len.select-placeholder",
    "len.option-label",
    "len.option-value",
    "len.option-description",
    "len.text-input-value",
    "len.text-input-placeholder",
    "len.label",
    "len.label-description",
    "len.alt-text",
    "len.alt-label",
    "len.item-description",
    "len.modal-title",
    "count.string-options",
    "count.radio-options",
    "count.checkbox-options",
    "count.gallery-items",
    "count.file-types",
    "count.collapsible-items",
    "count.menu-items",
    "len.item-label",
    "len.item-text",
    "len.menu-label",
    "len.menu-group",
    "len.menu-text",
    "emitted.components",
    "emitted.nested",
    "text.message",
    "text.modal",
];

enum Step {
    Process(Value),
    Write(&'static str, Value),
}

struct Case {
    key: &'static str,
    setup: Vec<Value>,
    step: Step,
    /// `None` when the step must be accepted; else the code, path and a message fragment.
    refused: Option<(&'static str, String, &'static str)>,
}

fn refuse(key: &'static str, payload: Value, path: &str, fragment: &'static str) -> Case {
    Case {
        key,
        setup: Vec::new(),
        step: Step::Process(payload),
        refused: Some(("VALIDATION_FAILED", path.to_owned(), fragment)),
    }
}

fn accept(key: &'static str, payload: Value) -> Case {
    Case {
        key,
        setup: Vec::new(),
        step: Step::Process(payload),
        refused: None,
    }
}

fn s(n: usize) -> String {
    "x".repeat(n)
}

fn create(data: &Value, components: &Value) -> Value {
    json!({"version": "1.0", "createSurface": {
        "surfaceId": "s", "catalogId": CATALOG_ID, "dataModel": data, "components": components
    }})
}

/// A message whose root holds `children`, followed by `rest`.
fn message(children: &[&str], rest: &[Value]) -> Value {
    let mut components = vec![json!({"id": "root", "component": "Message", "children": children})];
    components.extend_from_slice(rest);
    create(&json!({}), &Value::Array(components))
}

fn message_with(data: &Value, children: &[&str], rest: &[Value]) -> Value {
    let mut payload = message(children, rest);
    payload["createSurface"]["dataModel"] = data.clone();
    payload
}

fn update(components: &Value) -> Value {
    json!({"version": "1.0", "updateComponents": {"surfaceId": "s", "components": components}})
}

fn set(path: &str, value: &Value) -> Value {
    json!({"version": "1.0", "updateDataModel": {"surfaceId": "s", "path": path, "value": value}})
}

fn text(id: &str, content: &str) -> Value {
    json!({"id": id, "component": "TextDisplay", "content": content})
}

fn row(id: &str, children: &[&str]) -> Value {
    json!({"id": id, "component": "ActionRow", "children": children})
}

fn button(id: &str) -> Value {
    json!({"id": id, "component": "Button", "label": id, "action": {"event": {"name": id}}})
}

/// A message holding one row with one component built from `component` (its `id` is "c").
fn in_row(component: Value) -> Value {
    message(&["row"], &[row("row", &["c"]), component])
}

/// A message holding a modal whose content is `content`, followed by `rest`; its action
/// reads `/files`.
fn in_modal(content: &[&str], rest: &[Value]) -> Value {
    let mut parts = vec![
        row("row", &["form"]),
        json!({"id": "form", "component": "Modal", "title": "Form", "trigger": "open", "content": content,
               "action": {"event": {"name": "form", "context": {"files": {"@path": "/files"}}}}}),
        json!({"id": "open", "component": "Button", "label": "Open"}),
    ];
    parts.extend_from_slice(rest);
    message(&["row"], &parts)
}

/// A modal holding one label around the input `input` (its `id` is "c").
fn labelled(input: Value) -> Value {
    in_modal(
        &["field"],
        &[
            json!({"id": "field", "component": "Label", "label": "Field", "child": "c"}),
            input,
        ],
    )
}

fn section(children: &[&str], accessory: &str, rest: &[Value]) -> Value {
    let mut parts = vec![
        json!({"id": "sec", "component": "Section", "children": children, "accessory": accessory}),
    ];
    parts.extend_from_slice(rest);
    message(&["sec"], &parts)
}

/// A section that nobody sees, because its only child is hidden.
fn vanishing_section(accessory: &str) -> Value {
    message(
        &["t", "sec"],
        &[
            text("t", "x"),
            json!({"id": "sec", "component": "Section", "children": ["when"], "accessory": accessory}),
            json!({"id": "when", "component": "Show", "value": "yes", "matches": "no", "children": ["c"]}),
            text("c", "x"),
            text("t2", "x"),
            json!({"id": "bad", "component": "Thumbnail", "url": "http://example.com/b.png"}),
            button("go"),
        ],
    )
}

fn file(id: &str, url: &str) -> Value {
    json!({"id": id, "component": "File", "url": url})
}

/// The reference to the `n`th file a session attached.
fn attached(n: usize) -> String {
    format!("meolli-file:{n:024x}/a.pdf")
}

/// A gallery of ten attached images and a file, `different` of them not the same.
fn files(gallery: usize, different: usize) -> Value {
    let items: Vec<_> = (1..=gallery).map(|n| json!({"url": attached(n)})).collect();
    message(
        &["shots", "f"],
        &[
            json!({"id": "shots", "component": "MediaGallery", "items": items}),
            file("f", &attached(different)),
        ],
    )
}

fn thumbnail(url: &str) -> Value {
    json!({"id": "thumb", "component": "Thumbnail", "url": url})
}

fn options(n: usize) -> Value {
    (0..n)
        .map(|i| json!({"label": format!("L{i}"), "value": format!("v{i}")}))
        .collect()
}

fn gallery(items: &Value) -> Value {
    message(
        &["gal"],
        &[json!({"id": "gal", "component": "MediaGallery", "items": items})],
    )
}

fn items(n: usize) -> Value {
    (0..n)
        .map(|i| json!({"url": format!("https://example.com/{i}.png")}))
        .collect()
}

fn texts(n: usize) -> (Vec<String>, Vec<Value>) {
    let ids: Vec<String> = (0..n).map(|i| format!("t{i}")).collect();
    let components = ids.iter().map(|id| text(id, "x")).collect();
    (ids, components)
}

fn many_texts(n: usize) -> Value {
    let (ids, components) = texts(n);
    let ids: Vec<&str> = ids.iter().map(String::as_str).collect();
    message(&ids, &components)
}

fn components_budget(total: usize) -> Value {
    let orphans: Vec<Value> = (0..total - 2)
        .map(|i| text(&format!("o{i}"), "x"))
        .collect();
    let mut rest = vec![text("t", "x")];
    rest.extend(orphans);
    message(&["t"], &rest)
}

fn link(url: &str) -> Value {
    in_row(json!({"id": "c", "component": "Button", "label": "Docs", "style": "link", "url": url}))
}

fn https_of_len(n: usize) -> String {
    let base = "https://example.com/";
    format!("{base}{}", s(n - base.len()))
}

fn upload(extra: &Value) -> Value {
    let mut input = json!({"id": "c", "component": "FileUpload", "value": {"@path": "/files"}});
    input
        .as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    labelled(input)
}

/// A message with one collapsible of `n` items, each holding `texts` text displays.
fn collapsible(n: usize, texts: usize, extra: &Value) -> Value {
    let ids: Vec<String> = (0..n).map(|i| format!("i{i}")).collect();
    let mut rest = vec![json!({"id": "fold", "component": "Collapsible", "children": ids})];
    for id in &ids {
        let children: Vec<String> = (0..texts).map(|t| format!("{id}t{t}")).collect();
        rest.extend(children.iter().map(|child| text(child, "x")));
        let mut item = json!({"id": id, "component": "CollapsibleItem", "label": "Item", "children": children});
        item.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        rest.push(item);
    }
    message(&["fold"], &rest)
}

/// A row with one overflow menu of `n` items, the first one changed by `extra`.
fn menu(n: usize, extra: &Value) -> Value {
    let ids: Vec<String> = (0..n).map(|i| format!("m{i}")).collect();
    let mut rest = vec![
        row("row", &["menu"]),
        json!({"id": "menu", "component": "OverflowMenu", "children": ids}),
    ];
    for (i, id) in ids.iter().enumerate() {
        let mut item = json!({"id": id, "component": "MenuActionItem", "label": "Item", "action": {"event": {"name": "go"}}});
        if i == 0 {
            item.as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
        }
        rest.push(item);
    }
    message(&["row"], &rest)
}

/// Rows that each hold a menu of 8 items, and one text after them when `more`.
fn menus(rows: usize, more: bool) -> Value {
    let mut top: Vec<String> = (0..rows).map(|i| format!("r{i}")).collect();
    let mut rest = vec![text("last", "x")];
    for i in 0..rows {
        let items: Vec<String> = (0..8).map(|n| format!("i{i}_{n}")).collect();
        rest.push(row(&format!("r{i}"), &[&format!("m{i}")]));
        rest.push(json!({"id": format!("m{i}"), "component": "OverflowMenu", "children": items}));
        for id in items {
            rest.push(json!({"id": id, "component": "MenuActionItem", "label": "Item", "action": {"event": {"name": "go"}}}));
        }
    }
    if more {
        top.push("last".into());
    }
    message(&top.iter().map(String::as_str).collect::<Vec<_>>(), &rest)
}

/// A `Show` in a component of type `holder` around `child`, whose ID is `c`.
fn shown(holder: &str, extra: &Value, child: Value) -> Value {
    let mut show = json!({"id": "when", "component": "Show", "value": "yes", "children": ["c"]});
    show.as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    let mut box_ = json!({"id": "box", "component": holder, "children": ["when"]});
    match holder {
        "Message" => return message(&["last", "when"], &[text("last", "x"), show, child]),
        "Section" => {
            box_["accessory"] = json!("go");
            return message(&["box"], &[box_, show, child, button("go")]);
        }
        _ => {}
    }
    message(&["box", "last"], &[box_, show, child, text("last", "x")])
}

/// Pages of five texts, the last of which is `last`.
fn pages(texts: usize, page: &Value, last: &str) -> Value {
    let ids: Vec<String> = (1..=texts).map(|i| format!("t{i}")).collect();
    let mut rest = vec![json!({"id": "list", "component": "Pages", "page": page, "children": ids})];
    for id in &ids {
        rest.push(text(id, if ids.last() == Some(id) { last } else { "x" }));
    }
    message_with(&json!({"page": 1, "bad": "two"}), &["list"], &rest)
}

fn set_value(args: &Value) -> Value {
    in_row(
        json!({"id": "c", "component": "Button", "label": "Set", "action": {"functionCall": {"@call": "setValue", "args": args}}}),
    )
}

fn pressed(action: &Value) -> Value {
    in_row(
        json!({"id": "c", "component": "Button", "label": "Yes", "pressed": {"@path": "/answer"}, "action": action}),
    )
}

fn menu_link(url: &Value) -> Value {
    let mut payload = menu(1, &json!({"style": "link", "url": url}));
    let item = &mut payload["createSurface"]["components"][3];
    item.as_object_mut().unwrap().remove("action");
    if url.is_null() {
        item.as_object_mut().unwrap().remove("url");
    }
    payload
}

fn bound_color(color: &Value) -> Value {
    let mut payload =
        labelled(json!({"id": "c", "component": "ColorPicker", "value": {"@path": "/color"}}));
    payload["createSurface"]["dataModel"] = json!({"color": color});
    payload
}

/// A modal in a row or menu (`holder`) whose trigger is a component of type `trigger`.
fn triggered(holder: &str, trigger: &str) -> Value {
    let mut rest = vec![
        json!({"id": "form", "component": "Modal", "title": "Form", "trigger": "open", "content": ["note"],
               "action": {"event": {"name": "form"}}}),
        json!({"id": "open", "component": trigger, "label": "Open"}),
        text("note", "x"),
    ];
    if holder == "OverflowMenu" {
        rest.push(row("row", &["menu"]));
        rest.push(json!({"id": "menu", "component": "OverflowMenu", "children": ["form"]}));
    } else {
        rest.push(row("row", &["form"]));
    }
    message(&["row"], &rest)
}

fn string_select(extra: &Value) -> Value {
    let mut select = json!({"id": "c", "component": "StringSelect", "options": options(2), "value": {"@path": "/pick"}});
    select
        .as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    select
}

#[expect(
    clippy::too_many_lines,
    reason = "one table holds every rule's cases so the coverage assertion sees them all"
)]
fn cases() -> Vec<Case> {
    let mut cases = vec![
        refuse(
            "count.collapsible-items",
            collapsible(11, 1, &json!({})),
            "/components/1/children",
            "1-10 items",
        ),
        accept("count.collapsible-items", collapsible(10, 1, &json!({}))),
        refuse(
            "collapsible.item",
            collapsible(1, 0, &json!({})),
            "/components/2/children",
            "at least one component",
        ),
        refuse(
            "len.item-label",
            collapsible(1, 1, &json!({"label": s(101)})),
            "/components/3/label",
            "at most 100",
        ),
        accept(
            "len.item-label",
            collapsible(1, 1, &json!({"label": s(100)})),
        ),
        refuse(
            "len.item-label",
            collapsible(1, 1, &json!({"label": ""})),
            "/components/3/label",
            "must not be empty",
        ),
        refuse(
            "len.item-text",
            collapsible(1, 1, &json!({"description": s(101)})),
            "/components/3/description",
            "at most 100",
        ),
        accept(
            "len.item-text",
            collapsible(1, 1, &json!({"description": s(100)})),
        ),
        // The collapsible and what its items hold count, the items do not: 1 + 3 * 13.
        accept("emitted.nested", collapsible(3, 13, &json!({}))),
        refuse(
            "emitted.nested",
            collapsible(4, 10, &json!({})),
            "/components/44",
            "at most 40 components",
        ),
        refuse(
            "count.menu-items",
            menu(9, &json!({})),
            "/components/2/children",
            "1-8 items",
        ),
        accept("count.menu-items", menu(8, &json!({}))),
        refuse(
            "len.menu-label",
            menu(1, &json!({"label": s(81)})),
            "/components/3/label",
            "at most 80",
        ),
        accept("len.menu-label", menu(1, &json!({"label": s(80)}))),
        refuse(
            "len.menu-label",
            menu(1, &json!({"label": ""})),
            "/components/3/label",
            "must not be empty",
        ),
        refuse(
            "len.menu-group",
            menu(1, &json!({"group": s(81)})),
            "/components/3/group",
            "at most 80",
        ),
        accept("len.menu-group", menu(1, &json!({"group": s(80)}))),
        refuse(
            "len.menu-text",
            menu(1, &json!({"description": s(101)})),
            "/components/3/description",
            "at most 100",
        ),
        accept("len.menu-text", menu(1, &json!({"description": s(100)}))),
        refuse(
            "menu.action",
            message(
                &["row"],
                &[
                    row("row", &["menu"]),
                    json!({"id": "menu", "component": "OverflowMenu", "children": ["c"]}),
                    json!({"id": "c", "component": "MenuActionItem", "label": "Item"}),
                ],
            ),
            "/components/3/action",
            "needs an action",
        ),
        refuse(
            "menu.link-action",
            menu(1, &json!({"style": "link", "url": "https://example.com"})),
            "/components/3/action",
            "no action",
        ),
        refuse(
            "menu.link-url",
            menu_link(&Value::Null),
            "/components/3/url",
            "must resolve to text",
        ),
        refuse(
            "menu.link-url",
            menu_link(&json!("http://example.com")),
            "/components/3/url",
            "https",
        ),
        accept("menu.link-url", menu_link(&json!(https_of_len(512)))),
        refuse(
            "menu.url-non-link",
            menu(1, &json!({"url": "https://example.com"})),
            "/components/3/url",
            "Only a link",
        ),
        // 4 rows with a menu of 8 items each: 4 * (1 + 1 + 8).
        accept("emitted.nested", menus(4, false)),
        refuse(
            "emitted.nested",
            menus(4, true),
            "/components/1",
            "at most 40 components",
        ),
        refuse(
            "row.children",
            message(
                &["row"],
                &[
                    row("row", &["menu", "pick"]),
                    json!({"id": "menu", "component": "OverflowMenu", "children": ["item"]}),
                    json!({"id": "item", "component": "MenuActionItem", "label": "Item", "action": {"event": {"name": "go"}}}),
                    json!({"id": "pick", "component": "StringSelect", "options": options(2), "value": {"@path": "/pick"}}),
                ],
            ),
            "/components/1/children",
            "exactly one select",
        ),
        refuse(
            "section.accessory",
            message(
                &["sec"],
                &[
                    json!({"id": "sec", "component": "Section", "children": ["t"], "accessory": "form"}),
                    text("t", "x"),
                    json!({"id": "form", "component": "Modal", "title": "Form", "trigger": "open", "content": ["note"],
                           "action": {"event": {"name": "form"}}}),
                    json!({"id": "open", "component": "MenuActionItem", "label": "Open"}),
                    text("note", "x"),
                ],
            ),
            "/components/1/accessory",
            "a modal opened by a button",
        ),
        // What a Show or Pages holds must fit where the Show or Pages sits.
        refuse(
            "show.slot",
            shown("ActionRow", &json!({"matches": "no"}), text("c", "x")),
            "/components/3",
            "ActionRow",
        ),
        refuse(
            "show.slot",
            shown(
                "Section",
                &json!({}),
                json!({"id": "c", "component": "Separator"}),
            ),
            "/components/1/children",
            "1-3 text displays",
        ),
        accept(
            "show.slot",
            shown("ActionRow", &json!({"matches": "no"}), button("c")),
        ),
        refuse(
            "show.slot",
            message(
                &["sec"],
                &[
                    json!({"id": "sec", "component": "Section", "children": ["t"], "accessory": "when"}),
                    text("t", "x"),
                    json!({"id": "when", "component": "Show", "children": ["c"]}),
                    button("c"),
                ],
            ),
            "/components/1/accessory",
            "accessory is a button",
        ),
        // What nobody sees yet is checked too, or a press would run into the mistake.
        refuse(
            "show.hidden",
            shown(
                "Message",
                &json!({"matches": "no"}),
                text("c", "http://example.com"),
            ),
            "/components/3/content",
            "https",
        ),
        refuse(
            "show.hidden",
            pages(6, &json!({"@path": "/page"}), "http://example.com"),
            "/components/7/content",
            "https",
        ),
        // A component that is left out with its children keeps its other rules.
        refuse(
            "show.hidden",
            vanishing_section("t2"),
            "/components/2/accessory",
            "accessory is a button",
        ),
        refuse(
            "show.hidden",
            vanishing_section("bad"),
            "/components/6/url",
            "https",
        ),
        accept("show.hidden", vanishing_section("go")),
        refuse(
            "show.call",
            shown(
                "Message",
                &json!({"matches": {"@call": "@index"}}),
                text("c", "x"),
            ),
            "/components/2/matches",
            "function",
        ),
        // Page 2 of these holds a text that makes the message too long.
        refuse(
            "text.message",
            pages(6, &json!({"@path": "/page"}), &s(4001)),
            "/components/7/content",
            "message hold at most 4000",
        ),
        refuse(
            "pages.page",
            pages(6, &json!({"@path": "/bad"}), "x"),
            "/components/1/page",
            "whole number",
        ),
        accept("pages.page", pages(6, &json!({"@path": "/page"}), "x")),
        refuse(
            "set.path",
            set_value(&json!({"path": "/a~2", "value": 1})),
            "/components/2/action",
            "path",
        ),
        refuse(
            "set.value",
            set_value(&json!({"path": "/a", "value": {"@call": "@index"}})),
            "/components/2/action",
            "function",
        ),
        accept(
            "set.value",
            set_value(&json!({"path": "/a", "value": {"b": [1]}})),
        ),
        refuse(
            "button.pressed",
            pressed(
                &json!({"functionCall": {"@call": "setValue", "args": {"path": "/a", "value": 1}}}),
            ),
            "/components/2/pressed",
            "event",
        ),
        accept(
            "button.pressed",
            pressed(&json!({"event": {"name": "yes"}})),
        ),
        accept("menu.trigger", triggered("OverflowMenu", "MenuActionItem")),
        refuse(
            "menu.trigger",
            triggered("OverflowMenu", "Button"),
            "/components/5/children",
            "1-8 items",
        ),
        refuse(
            "menu.trigger",
            triggered("ActionRow", "MenuActionItem"),
            "/components/4/children",
            "An action row holds",
        ),
        refuse(
            "bound.color",
            bound_color(&json!("#ff0000")),
            "/components/5/value",
            "0 to 16777215",
        ),
        refuse(
            "bound.color",
            bound_color(&json!(16_777_216)),
            "/components/5/value",
            "0 to 16777215",
        ),
        accept("bound.color", bound_color(&json!(16_777_215))),
        accept("bound.color", bound_color(&Value::Null)),
        refuse(
            "budget.components",
            components_budget(201),
            "/components",
            "at most 200 components",
        ),
        accept("budget.components", components_budget(200)),
        refuse(
            "budget.data",
            message_with(&json!({"big": s(32_759)}), &["t"], &[text("t", "x")]),
            "/dataModel",
            "data model takes",
        ),
        accept(
            "budget.data",
            message_with(&json!({"big": s(32_758)}), &["t"], &[text("t", "x")]),
        ),
        refuse(
            "budget.nodes",
            message_with(
                &json!({"items": vec![json!({}); 1001]}),
                &["box"],
                &[
                    json!({"id": "box", "component": "Container", "children": {"componentId": "item", "path": "/items"}}),
                    text("item", "x"),
                ],
            ),
            "/components",
            "",
        ),
        refuse(
            "file",
            message(
                &["box"],
                &[
                    json!({"id": "box", "component": "Container", "children": ["f"]}),
                    json!({"id": "f", "component": "File", "url": "https://example.com/a.pdf"}),
                ],
            ),
            "/components/2/url",
            "meolli attach",
        ),
        refuse(
            "file",
            message(&["f"], &[file("f", "meolli-file:../../token/a.pdf")]),
            "/components/1/url",
            "meolli attach",
        ),
        accept("file", message(&["f"], &[file("f", &attached(1))])),
        accept(
            "file",
            section(&["t"], "thumb", &[text("t", "x"), thumbnail(&attached(1))]),
        ),
        refuse(
            "file",
            message(
                &["row"],
                &[
                    json!({"id": "row", "component": "ActionRow", "children": ["b"]}),
                    json!({"id": "b", "component": "Button", "label": "x", "style": "link", "url": attached(1)}),
                ],
            ),
            "/components/2/url",
            "must use https",
        ),
        accept("file.count", files(10, 10)),
        refuse(
            "file.count",
            files(10, 11),
            "/components/2",
            "at most 10 attached files",
        ),
        refuse(
            "message.empty",
            message(&[], &[]),
            "/components/0/children",
            "at least one component",
        ),
        refuse(
            "row.children",
            message(
                &["row"],
                &[
                    row("row", &["a", "b", "c", "d", "e", "f"]),
                    button("a"),
                    button("b"),
                    button("c"),
                    button("d"),
                    button("e"),
                    button("f"),
                ],
            ),
            "/components/1/children",
            "1-5 buttons",
        ),
        refuse(
            "row.children",
            message(
                &["row"],
                &[
                    row("row", &["a", "c"]),
                    button("a"),
                    string_select(&json!({})),
                ],
            ),
            "/components/1/children",
            "exactly one select",
        ),
        refuse(
            "section.children",
            section(
                &["a", "b", "c", "d"],
                "thumb",
                &[
                    text("a", "a"),
                    text("b", "b"),
                    text("c", "c"),
                    text("d", "d"),
                    thumbnail("https://example.com/t.png"),
                ],
            ),
            "/components/1/children",
            "1-3 text displays",
        ),
        refuse(
            "section.children",
            section(
                &["go"],
                "thumb",
                &[button("go"), thumbnail("https://example.com/t.png")],
            ),
            "/components/1/children",
            "1-3 text displays",
        ),
        refuse(
            "section.accessory",
            section(&["a"], "b", &[text("a", "a"), text("b", "b")]),
            "/components/1/accessory",
            "accessory is a button",
        ),
        refuse(
            "modal.trigger",
            message(
                &["row"],
                &[
                    row("row", &["form"]),
                    json!({"id": "form", "component": "Modal", "title": "F", "trigger": "open", "content": ["note"], "action": {"event": {"name": "f"}}}),
                    button("open"),
                    text("note", "n"),
                ],
            ),
            "/components/2/trigger",
            "no link and has no action",
        ),
        refuse(
            "modal.content",
            in_modal(
                &["n1", "n2", "n3", "n4", "n5", "n6"],
                &[
                    text("n1", "1"),
                    text("n2", "2"),
                    text("n3", "3"),
                    text("n4", "4"),
                    text("n5", "5"),
                    text("n6", "6"),
                ],
            ),
            "/components/2/content",
            "1-5 labels",
        ),
        refuse(
            "button.action",
            in_row(json!({"id": "c", "component": "Button", "label": "Go"})),
            "/components/2/action",
            "needs an action",
        ),
        refuse(
            "button.link-action",
            in_row(
                json!({"id": "c", "component": "Button", "label": "Docs", "style": "link", "url": "https://example.com", "action": {"event": {"name": "x"}}}),
            ),
            "/components/2/action",
            "link has no action",
        ),
        refuse(
            "button.link-url",
            in_row(json!({"id": "c", "component": "Button", "label": "Docs", "style": "link"})),
            "/components/2/url",
            "url must resolve to text",
        ),
        refuse(
            "button.url-non-link",
            in_row(
                json!({"id": "c", "component": "Button", "label": "Go", "url": "https://example.com", "action": {"event": {"name": "x"}}}),
            ),
            "/components/2/url",
            "Only a link has a url",
        ),
        refuse(
            "context.disabled",
            labelled(string_select(&json!({"disabled": true}))),
            "/components/5/disabled",
            "cannot be disabled",
        ),
        refuse(
            "context.select-action",
            labelled(string_select(
                &json!({"action": {"event": {"name": "picked"}}}),
            )),
            "/components/5/action",
            "no action of its own",
        ),
        refuse(
            "min.zero-required",
            in_row(string_select(&json!({"minValues": 0}))),
            "/components/2/minValues",
            "minValues 0 needs required false",
        ),
        accept(
            "min.zero-required",
            in_row(string_select(&json!({"minValues": 0, "required": false}))),
        ),
        refuse(
            "min.above-max",
            in_row(string_select(&json!({"minValues": 2, "maxValues": 1}))),
            "/components/2/minValues",
            "above maxValues",
        ),
        refuse(
            "defaults.entity-count",
            {
                let mut p = in_row(
                    json!({"id": "c", "component": "UserSelect", "value": {"@path": "/users"}}),
                );
                p["createSurface"]["dataModel"] = json!({"users": ["1", "2"]});
                p
            },
            "/components/2/value",
            "fewer entries than minValues or more than maxValues",
        ),
        refuse(
            "defaults.unknown-option",
            {
                let mut p = in_row(string_select(&json!({})));
                p["createSurface"]["dataModel"] = json!({"pick": ["zzz"]});
                p
            },
            "/components/2/value",
            "not in options",
        ),
        refuse(
            "forwarding",
            {
                let mut p = upload(&json!({}));
                p["createSurface"]["components"][2]["action"] = json!({"event": {"name": "form"}});
                p
            },
            "/components/5/value",
            "never reach the agent",
        ),
        accept("forwarding", {
            let mut p = upload(&json!({}));
            p["createSurface"]["components"][2]["action"] = json!({"event": {"name": "form"}});
            p["createSurface"]["sendDataModel"] = json!(true);
            p
        }),
    ];
    cases.extend(bound_value_cases());
    cases.extend(dynamic_cases());
    cases.extend(length_cases());
    cases.extend(count_cases());
    cases.extend(aggregate_cases());
    cases.extend(url_cases());
    cases.extend(core_cases());
    cases.extend(path_cases());
    cases.extend(placement_cases());
    cases.extend(accepted_shapes());
    cases
}

fn with_data(mut payload: Value, data: Value) -> Value {
    payload["createSurface"]["dataModel"] = data;
    payload
}

fn bound_value_cases() -> Vec<Case> {
    let select = |component: &str, data: Value| {
        with_data(
            in_row(json!({"id": "c", "component": component, "value": {"@path": "/v"}})),
            json!({"v": data}),
        )
    };
    vec![
        refuse(
            "bound.string-select",
            with_data(in_row(string_select(&json!({}))), json!({"pick": "v0"})),
            "/components/2/value",
            "list of strings",
        ),
        refuse(
            "bound.entity",
            select("RoleSelect", json!([1])),
            "/components/2/value",
            "list of ID strings",
        ),
        refuse(
            "bound.string-select",
            with_data(in_row(string_select(&json!({}))), json!({"pick": [1]})),
            "/components/2/value",
            "list of strings",
        ),
        refuse(
            "bound.mentionable",
            select("MentionableSelect", json!([{"id": "1", "type": "channel"}])),
            "/components/2/value",
            "type user or role",
        ),
        refuse(
            "bound.text-input",
            with_data(
                labelled(json!({"id": "c", "component": "TextInput", "value": {"@path": "/v"}})),
                json!({"v": 3}),
            ),
            "/components/5/value",
            "text input's bound value is a string",
        ),
        refuse(
            "bound.radio",
            with_data(
                labelled(
                    json!({"id": "c", "component": "RadioGroup", "options": options(2), "value": {"@path": "/v"}}),
                ),
                json!({"v": ["v0"]}),
            ),
            "/components/5/value",
            "radio group's bound value is a string",
        ),
        refuse(
            "bound.checkbox-group",
            with_data(
                labelled(
                    json!({"id": "c", "component": "CheckboxGroup", "options": options(2), "value": {"@path": "/v"}}),
                ),
                json!({"v": "v0"}),
            ),
            "/components/5/value",
            "list of strings",
        ),
        refuse(
            "bound.checkbox",
            with_data(
                labelled(json!({"id": "c", "component": "Checkbox", "value": {"@path": "/v"}})),
                json!({"v": "yes"}),
            ),
            "/components/5/value",
            "is a boolean",
        ),
        refuse(
            "bound.file-upload",
            with_data(
                upload(&json!({})),
                json!({"files": [{"id": "1", "filename": "a.png"}]}),
            ),
            "/components/5/value",
            "list of attachments",
        ),
    ]
}

fn dynamic_cases() -> Vec<Case> {
    vec![
        accept(
            "dynamic.type",
            message_with(
                &json!({"n": 5}),
                &["t"],
                &[json!({"id": "t", "component": "TextDisplay", "content": {"@path": "/n"}})],
            ),
        ),
        refuse(
            "dynamic.type",
            message_with(
                &json!({"n": ["x".repeat(4000)]}),
                &["t"],
                &[json!({"id": "t", "component": "TextDisplay", "content": {"@path": "/n"}})],
            ),
            "/components/1/content",
            "4000",
        ),
        refuse(
            "dynamic.type",
            message_with(
                &json!({"n": {"url": "https://example.com"}}),
                &["r"],
                &[
                    json!({"id": "r", "component": "ActionRow", "children": ["b"]}),
                    json!({"id": "b", "component": "Button", "label": "Docs", "style": "link", "url": {"@path": "/n"}}),
                ],
            ),
            "/components/2/url",
            "http",
        ),
        refuse(
            "dynamic.required",
            message(
                &["t"],
                &[json!({"id": "t", "component": "TextDisplay", "content": {"@path": "/missing"}})],
            ),
            "/components/1/content",
            "content must resolve to text",
        ),
        refuse(
            "dynamic.options-shape",
            with_data(
                in_row(string_select(&json!({"options": {"@path": "/opts"}}))),
                json!({"opts": [{"label": "A"}]}),
            ),
            "/components/2/options",
            "catalog's fields",
        ),
        refuse(
            "dynamic.items-shape",
            message_with(
                &json!({"items": [{"url": 5}]}),
                &["gal"],
                &[json!({"id": "gal", "component": "MediaGallery", "items": {"@path": "/items"}})],
            ),
            "/components/1/items",
            "catalog's fields",
        ),
        refuse(
            "dynamic.emoji",
            with_data(
                in_row(string_select(&json!({"options": {"@path": "/opts"}}))),
                json!({"opts": [{"label": "A", "value": "a", "emoji": {"id": 123}}]}),
            ),
            "/components/2/options",
            "catalog's fields",
        ),
    ]
}

/// A refused case over the limit and an accepted case at it.
fn pair(
    key: &'static str,
    build: impl Fn(usize) -> Value,
    limit: usize,
    path: &str,
    fragment: &'static str,
) -> [Case; 2] {
    [
        refuse(key, build(limit + 1), path, fragment),
        accept(key, build(limit)),
    ]
}

#[expect(clippy::too_many_lines, reason = "a table of cases reads best whole")]
fn length_cases() -> Vec<Case> {
    let option = |key: &'static str| {
        move |n: usize| {
            let mut opts = options(2);
            opts[0][key] = json!(s(n));
            in_row(string_select(&json!({"options": opts})))
        }
    };
    let mut cases = Vec::new();
    cases.extend(pair(
        "len.button-label",
        |n| in_row(json!({"id": "c", "component": "Button", "label": s(n), "action": {"event": {"name": "x"}}})),
        80,
        "/components/2/label",
        "label holds at most 80",
    ));
    cases.extend(pair(
        "len.link-url",
        |n| link(&https_of_len(n)),
        512,
        "/components/2/url",
        "at most 512",
    ));
    cases.extend(pair(
        "len.select-placeholder",
        |n| in_row(string_select(&json!({"placeholder": s(n)}))),
        150,
        "/components/2/placeholder",
        "at most 150",
    ));
    cases.extend(pair(
        "len.option-label",
        option("label"),
        100,
        "/components/2/options/0/label",
        "label holds at most 100",
    ));
    cases.extend(pair(
        "len.option-value",
        option("value"),
        100,
        "/components/2/options/0/value",
        "value holds at most 100",
    ));
    cases.extend(pair(
        "len.option-description",
        option("description"),
        100,
        "/components/2/options/0/description",
        "description holds at most 100",
    ));
    cases.extend(pair(
        "len.text-input-value",
        |n| {
            with_data(
                labelled(json!({"id": "c", "component": "TextInput", "value": {"@path": "/v"}})),
                json!({"v": s(n)}),
            )
        },
        4000,
        "/components/5/value",
        "at most 4000",
    ));
    cases.extend(pair(
        "len.text-input-placeholder",
        |n| labelled(json!({"id": "c", "component": "TextInput", "placeholder": s(n), "value": {"@path": "/v"}})),
        100,
        "/components/5/placeholder",
        "at most 100",
    ));
    let label = |key: &'static str| {
        move |n: usize| {
            let mut p =
                labelled(json!({"id": "c", "component": "Checkbox", "value": {"@path": "/v"}}));
            p["createSurface"]["components"][4][key] = json!(s(n));
            p
        }
    };
    cases.extend(pair(
        "len.label",
        label("label"),
        45,
        "/components/4/label",
        "at most 45",
    ));
    cases.extend(pair(
        "len.label-description",
        label("description"),
        100,
        "/components/4/description",
        "at most 100",
    ));
    cases.extend(pair(
        "len.alt-text",
        |n| section(&["a"], "thumb", &[text("a", "a"), json!({"id": "thumb", "component": "Thumbnail", "url": "https://example.com/t.png", "description": s(n)})]),
        1024,
        "/components/3/description",
        "at most 1024",
    ));
    cases.extend(pair(
        "len.alt-label",
        |n| section(&["a"], "thumb", &[text("a", "a"), json!({"id": "thumb", "component": "Thumbnail", "url": "https://example.com/t.png", "@accessibility": {"label": s(n)}})]),
        1024,
        "/components/3/@accessibility/label",
        "at most 1024",
    ));
    cases.extend(pair(
        "len.item-description",
        |n| gallery(&json!([{"url": "https://example.com/a.png", "description": s(n)}])),
        1024,
        "/components/1/items/0/description",
        "at most 1024",
    ));
    cases.extend(pair(
        "len.modal-title",
        |n| {
            let mut p = in_modal(&["note"], &[text("note", "n")]);
            p["createSurface"]["components"][2]["title"] = json!(s(n));
            p
        },
        45,
        "/components/2/title",
        "at most 45",
    ));
    cases
}

fn count_cases() -> Vec<Case> {
    let group = |component: &'static str| {
        move |n: usize| {
            labelled(
                json!({"id": "c", "component": component, "options": options(n), "value": {"@path": "/v"}}),
            )
        }
    };
    let mut cases = Vec::new();
    cases.extend(pair(
        "count.string-options",
        |n| in_row(string_select(&json!({"options": options(n)}))),
        25,
        "/components/2/options",
        "1-25 options",
    ));
    cases.push(refuse(
        "count.string-options",
        in_row(string_select(&json!({"options": []}))),
        "/components/2/options",
        "1-25 options",
    ));
    cases.extend(pair(
        "count.radio-options",
        group("RadioGroup"),
        10,
        "/components/5/options",
        "2-10 options",
    ));
    cases.push(refuse(
        "count.radio-options",
        group("RadioGroup")(1),
        "/components/5/options",
        "2-10 options",
    ));
    cases.push(accept("count.radio-options", group("RadioGroup")(2)));
    cases.extend(pair(
        "count.checkbox-options",
        group("CheckboxGroup"),
        10,
        "/components/5/options",
        "1-10 options",
    ));
    cases.extend(pair(
        "count.gallery-items",
        |n| gallery(&items(n)),
        10,
        "/components/1/items",
        "1-10 items",
    ));
    cases.push(refuse(
        "count.gallery-items",
        gallery(&json!([])),
        "/components/1/items",
        "1-10 items",
    ));
    cases.extend(pair(
        "count.file-types",
        |n| upload(&json!({"fileTypes": (0..n).map(|i| format!(".e{i}")).collect::<Vec<_>>()})),
        10,
        "/components/5/fileTypes",
        "at most 10 file type",
    ));
    cases
}

fn aggregate_cases() -> Vec<Case> {
    let two_texts =
        |a: usize, b: usize| message(&["a", "b"], &[text("a", &s(a)), text("b", &s(b))]);
    let modal_texts =
        |a: usize, b: usize| in_modal(&["a", "b"], &[text("a", &s(a)), text("b", &s(b))]);
    vec![
        refuse(
            "emitted.components",
            many_texts(41),
            "/components/41",
            "at most 40 components",
        ),
        accept("emitted.components", many_texts(40)),
        refuse(
            "text.message",
            two_texts(2000, 2001),
            "/components/2/content",
            "message hold at most 4000",
        ),
        accept("text.message", two_texts(2000, 2000)),
        refuse(
            "text.modal",
            modal_texts(2000, 2001),
            "/components/5/content",
            "modal hold at most 4000",
        ),
        accept("text.modal", modal_texts(2000, 2000)),
    ]
}

fn url_cases() -> Vec<Case> {
    vec![
        refuse(
            "url.thumbnail",
            section(
                &["a"],
                "thumb",
                &[text("a", "a"), thumbnail("http://example.com/t.png")],
            ),
            "/components/3/url",
            "must use https",
        ),
        refuse(
            "url.item",
            gallery(&json!([{"url": "http://example.com/a.png"}])),
            "/components/1/items/0/url",
            "must use https",
        ),
        refuse(
            "url.link",
            link("http://example.com"),
            "/components/2/url",
            "must use https",
        ),
        refuse(
            "url.text-scheme",
            message(&["t"], &[text("t", "see http://example.com")]),
            "/components/1/content",
            "must use https",
        ),
        refuse(
            "url.text-target",
            message(&["t"], &[text("t", "[docs](example.com)")]),
            "/components/1/content",
            "must use https",
        ),
    ]
}

/// Rules that depend on where a component sits: the order inside a row, a modal reached
/// through a section's accessory, selects and radio values inside and outside a modal.
fn placement_cases() -> Vec<Case> {
    let accessory_modal = |a: usize, b: usize| {
        section(
            &["t"],
            "form",
            &[
                text("t", "t"),
                json!({"id": "form", "component": "Modal", "title": "F", "trigger": "open", "content": ["x", "y"], "action": {"event": {"name": "f"}}}),
                json!({"id": "open", "component": "Button", "label": "Open"}),
                text("x", &s(a)),
                text("y", &s(b)),
            ],
        )
    };
    let radio = |chosen: &str| {
        with_data(
            labelled(
                json!({"id": "c", "component": "RadioGroup", "options": options(2), "value": {"@path": "/v"}}),
            ),
            json!({"v": chosen}),
        )
    };
    vec![
        refuse(
            "row.children",
            message(
                &["row"],
                &[
                    row("row", &["c", "a"]),
                    string_select(&json!({})),
                    button("a"),
                ],
            ),
            "/components/1/children",
            "exactly one select",
        ),
        refuse(
            "text.modal",
            accessory_modal(2000, 2001),
            "/components/6/content",
            "modal hold at most 4000",
        ),
        accept("text.modal", accessory_modal(2000, 2000)),
        refuse(
            "defaults.unknown-option",
            radio("zzz"),
            "/components/5/value",
            "not in options",
        ),
        accept("defaults.unknown-option", radio("v1")),
        accept(
            "context.disabled",
            in_row(string_select(&json!({"disabled": true}))),
        ),
        accept("context.disabled", labelled(string_select(&json!({})))),
    ]
}

/// Valid bound values and context reads that must pass, next to near misses that must not.
fn accepted_shapes() -> Vec<Case> {
    let attachment = |content_type: Value| json!({"id": "1", "filename": "a.png", "url": "https://cdn.discordapp.com/a.png", "contentType": content_type, "size": 10});
    let mut no_size = attachment(json!("image/png"));
    no_size.as_object_mut().unwrap().remove("size");
    let option = json!({"label": "A", "value": "a", "description": "d", "emoji": {"id": "1", "name": "e", "animated": true}});
    let mut extra = option.clone();
    extra["extra"] = json!(1);
    let bound_options = |opts: Value| {
        with_data(
            in_row(string_select(&json!({"options": {"@path": "/opts"}}))),
            json!({"opts": opts}),
        )
    };
    vec![
        accept(
            "bound.file-upload",
            with_data(
                upload(&json!({"maxValues": 2})),
                json!({"files": [attachment(json!("image/png")), attachment(json!(null))]}),
            ),
        ),
        refuse(
            "bound.file-upload",
            with_data(upload(&json!({})), json!({"files": [no_size]})),
            "/components/5/value",
            "list of attachments",
        ),
        refuse(
            "bound.file-upload",
            with_data(upload(&json!({})), json!({"files": [attachment(json!(5))]})),
            "/components/5/value",
            "list of attachments",
        ),
        accept(
            "bound.mentionable",
            with_data(
                in_row(
                    json!({"id": "c", "component": "MentionableSelect", "maxValues": 2, "value": {"@path": "/v"}}),
                ),
                json!({"v": [{"id": "1", "type": "user"}, {"id": "2", "type": "role"}]}),
            ),
        ),
        accept("dynamic.options-shape", bound_options(json!([option]))),
        refuse(
            "dynamic.options-shape",
            bound_options(json!([extra])),
            "/components/2/options",
            "catalog's fields",
        ),
        accept("forwarding", {
            let mut p = upload(&json!({}));
            p["createSurface"]["components"][2]["action"] =
                json!({"event": {"name": "form", "context": {"all": [{"@path": "/files"}]}}});
            p
        }),
    ]
}

fn core_cases() -> Vec<Case> {
    let core = |key, payload, code, path: &str| Case {
        key,
        setup: Vec::new(),
        step: Step::Process(payload),
        refused: Some((code, path.to_owned(), "")),
    };
    vec![
        core(
            "core.label-child",
            in_modal(
                &["field"],
                &[
                    json!({"id": "field", "component": "Label", "label": "F", "child": "c"}),
                    text("c", "x"),
                ],
            ),
            "UNALLOWED_PARENT",
            "/components/5",
        ),
        core(
            "core.text-input-length",
            labelled(
                json!({"id": "c", "component": "TextInput", "maxLength": 4001, "value": {"@path": "/v"}}),
            ),
            "VALIDATION_FAILED",
            "/components/5/maxLength",
        ),
        core(
            "core.file-upload-count",
            upload(&json!({"maxValues": 11})),
            "VALIDATION_FAILED",
            "/components/5/maxValues",
        ),
        core(
            "core.select-count",
            in_row(string_select(&json!({"maxValues": 26}))),
            "VALIDATION_FAILED",
            "/components/2/maxValues",
        ),
    ]
}

/// Cases for where a refusal points (`docs/discord/catalog.md`, "Error reporting").
#[expect(clippy::too_many_lines, reason = "a table of cases reads best whole")]
fn path_cases() -> Vec<Case> {
    let six = ["a", "b", "c", "d", "e", "f"];
    let mut orphans = vec![row("bad", &six)];
    orphans.extend(six.iter().map(|id| button(id)));
    let mut setup_parts = vec![
        json!({"id": "box", "component": "Container", "children": ["t"]}),
        text("t", "x"),
    ];
    setup_parts.extend(orphans);
    let (ids, mut forty) = texts(40);
    let mut children: Vec<&str> = ids.iter().map(String::as_str).collect();
    children.push("extra");
    let mut crossing = vec![
        text("extra", "x"),
        json!({"id": "root", "component": "Message", "children": children}),
    ];
    crossing.append(&mut forty);
    vec![
        Case {
            key: "path.ancestor",
            setup: vec![message(&["box"], &setup_parts)],
            step: Step::Process(update(
                &json!([{"id": "box", "component": "Container", "children": ["t", "bad"]}]),
            )),
            refused: Some((
                "VALIDATION_FAILED",
                "/components/0/children".to_owned(),
                "1-5 buttons",
            )),
        },
        Case {
            key: "path.data",
            setup: vec![message_with(
                &json!({"n": "ok"}),
                &["t"],
                &[json!({"id": "t", "component": "TextDisplay", "content": {"@path": "/n"}})],
            )],
            step: Step::Process(set("/n", &json!(null))),
            refused: Some((
                "VALIDATION_FAILED",
                "/value".to_owned(),
                "must resolve to text",
            )),
        },
        Case {
            key: "path.write",
            setup: vec![labelled(
                json!({"id": "c", "component": "TextInput", "value": {"@path": "/v"}}),
            )],
            step: Step::Write("/v", json!(s(4001))),
            refused: Some(("VALIDATION_FAILED", "/value".to_owned(), "at most 4000")),
        },
        Case {
            key: "path.bound-items",
            setup: Vec::new(),
            step: Step::Process(message_with(
                &json!({"items": [{"url": "http://example.com/a.png"}]}),
                &["gal"],
                &[json!({"id": "gal", "component": "MediaGallery", "items": {"@path": "/items"}})],
            )),
            refused: Some((
                "VALIDATION_FAILED",
                "/components/1/items".to_owned(),
                "must use https",
            )),
        },
        Case {
            key: "path.aggregate",
            setup: Vec::new(),
            step: Step::Process(create(
                &json!({}),
                &json!([
                    {"id": "gap", "component": "Separator"},
                    {"id": "root", "component": "Message", "children": ["gap", "a", "b"]},
                    text("a", &s(2000)),
                    text("b", &s(2001))
                ]),
            )),
            refused: Some((
                "VALIDATION_FAILED",
                "/components/3/content".to_owned(),
                "at most 4000",
            )),
        },
        Case {
            key: "path.partial",
            setup: vec![message(
                &["a", "b"],
                &[text("a", &s(1000)), text("b", &s(2500))],
            )],
            step: Step::Process(update(&json!([text("a", &s(2000))]))),
            refused: Some((
                "VALIDATION_FAILED",
                "/components/0/content".to_owned(),
                "at most 4000",
            )),
        },
        Case {
            key: "path.count",
            setup: Vec::new(),
            step: Step::Process(create(&json!({}), &Value::Array(crossing))),
            refused: Some((
                "VALIDATION_FAILED",
                "/components/0".to_owned(),
                "at most 40 components",
            )),
        },
        Case {
            key: "path.nodes-data",
            setup: vec![message_with(
                &json!({"items": []}),
                &["box"],
                &[
                    json!({"id": "box", "component": "Container", "children": {"componentId": "item", "path": "/items"}}),
                    text("item", "x"),
                ],
            )],
            step: Step::Process(set("/items", &Value::Array(vec![json!({}); 1001]))),
            refused: Some(("VALIDATION_FAILED", "/value".to_owned(), "")),
        },
        Case {
            key: "path.ancestor-child",
            setup: vec![section(
                &["a"],
                "good",
                &[
                    text("a", "a"),
                    json!({"id": "good", "component": "Thumbnail", "url": "https://example.com/g.png"}),
                    json!({"id": "bad", "component": "Thumbnail", "url": "http://example.com/b.png"}),
                ],
            )],
            step: Step::Process(update(&json!([
                {"id": "sec", "component": "Section", "children": ["a"], "accessory": "bad"}
            ]))),
            refused: Some((
                "VALIDATION_FAILED",
                "/components/0/accessory".to_owned(),
                "must use https",
            )),
        },
    ]
}

/// The counts that need no surface are refused before the rest of the message is known.
#[test]
fn a_part_alone_is_refused_for_what_it_already_breaks() {
    for (payload, ok) in [
        (collapsible(11, 1, &json!({})), false),
        (collapsible(1, 0, &json!({})), false),
        (collapsible(10, 1, &json!({})), true),
        (menu(9, &json!({})), false),
        (menu(8, &json!({})), true),
    ] {
        let components: Vec<&Value> = payload["createSurface"]["components"]
            .as_array()
            .unwrap()
            .iter()
            .collect();
        assert_eq!(
            check_partial_components(&components).is_ok(),
            ok,
            "{payload}"
        );
    }
}

/// What a `Show` or `Pages` puts in place is known only with the whole surface.
#[test]
fn a_part_with_a_show_is_not_judged_by_what_the_show_may_hide() {
    let row = |ids: &[&str]| json!({"id": "row", "component": "ActionRow", "children": ids});
    let show = |id: &str| json!({"id": id, "component": "Show", "value": "yes", "matches": "yes", "children": ["go"]});
    let go = json!({"id": "go", "component": "Button", "label": "Go", "action": {"event": {"name": "go"}}});
    let names = ["a", "b", "c", "d", "e", "f"];
    let shows: Vec<Value> = names.iter().map(|id| show(id)).collect();
    let buttons: Vec<Value> = names
        .iter()
        .map(|id| {
            let mut button = go.clone();
            button["id"] = json!(id);
            button
        })
        .collect();
    let with = |row: Value, rest: &[Value]| [&[row], rest].concat();
    for (components, ok) in [
        (with(row(&["wrap"]), &[show("wrap"), go.clone()]), true),
        (with(row(&names), &[shows, vec![go.clone()]].concat()), true),
        (with(row(&names), &[]), true),
        (with(row(&names), &buttons), false),
        (with(row(&[]), &[]), false),
        (
            with(
                json!({"id": "sec", "component": "Section", "children": ["wrap"], "accessory": "go"}),
                &[show("wrap"), go.clone()],
            ),
            true,
        ),
    ] {
        let parts: Vec<&Value> = components.iter().collect();
        let result = check_partial_components(&parts);
        assert_eq!(result.is_ok(), ok, "{components:?}: {result:?}");
    }
}

fn run(case: &Case) {
    let mut p = processor();
    for payload in &case.setup {
        p.process(payload)
            .unwrap_or_else(|r| panic!("{}: setup refused: {}", case.key, r.error));
    }
    let before = p.surfaces().get("s").cloned();
    let result = match &case.step {
        Step::Process(payload) => p.process(payload).map(|_| ()).map_err(|r| r.error),
        Step::Write(pointer, value) => p
            .write("s", pointer, value.clone())
            .map_err(|r| r.first().clone()),
    };
    match (&case.refused, result) {
        (None, Ok(())) => {}
        (None, Err(error)) => panic!("{}: refused: {error} at {:?}", case.key, error.path()),
        (Some(_), Ok(())) => panic!("{}: accepted", case.key),
        (Some((code, path, fragment)), Err(error)) => {
            assert_eq!(error.code(), *code, "{}: {error}", case.key);
            assert_eq!(error.path(), Some(path.as_str()), "{}: {error}", case.key);
            assert!(error.message().contains(fragment), "{}: {error}", case.key);
            assert_eq!(
                p.surfaces().get("s"),
                before.as_ref(),
                "{}: surface changed",
                case.key
            );
        }
    }
}

#[test]
fn every_case_gives_its_result() {
    for case in cases() {
        run(&case);
    }
}

#[test]
fn every_rule_has_a_refused_case_and_every_limit_an_accepted_one() {
    let cases = cases();
    let refused: BTreeSet<&str> = cases
        .iter()
        .filter(|c| c.refused.is_some())
        .map(|c| c.key)
        .collect();
    let accepted: BTreeSet<&str> = cases
        .iter()
        .filter(|c| c.refused.is_none())
        .map(|c| c.key)
        .collect();
    let missing: Vec<&&str> = RULES.iter().filter(|k| !refused.contains(*k)).collect();
    assert_eq!(missing, Vec::<&&str>::new(), "rules without a refused case");
    let missing: Vec<&&str> = LIMITS.iter().filter(|k| !accepted.contains(*k)).collect();
    assert_eq!(
        missing,
        Vec::<&&str>::new(),
        "limits without an accepted case at the limit"
    );
}

#[test]
fn refusals_do_not_echo_values() {
    let payload = section(
        &["a"],
        "thumb",
        &[
            text("a", "a"),
            thumbnail("http://cdn.example.com/a.png?ex=secret&hm=signature"),
        ],
    );
    let refused = processor().process(&payload).unwrap_err();
    for message in &refused.outbound {
        let text = message.to_string();
        assert!(
            !text.contains("secret") && !text.contains("signature"),
            "{text}"
        );
    }
    assert!(refused.error.message().contains("https"));
}

#[test]
fn actions_are_limited_with_their_data_model() {
    let action =
        json!({"version": "1.0", "action": {"name": "go", "context": {"note": s(50_000)}}});
    check_action(&action, None).unwrap();
    let data = json!({"version": "1.0", "surfaces": {"s": {"blob": s(MAX_ACTION_BYTES - 50_000)}}});
    let error = check_action(&action, Some(&data)).unwrap_err();
    assert_eq!(error.code(), "VALIDATION_FAILED");
    assert!(error.message().contains("over the 61440-byte limit"));

    let sized =
        |n: usize| json!({"version": "1.0", "action": {"name": "go", "context": {"note": s(n)}}});
    let fill = MAX_ACTION_BYTES - sized(0).to_string().len();
    check_action(&sized(fill), None).unwrap();
    check_action(&sized(fill + 1), None).unwrap_err();
}
