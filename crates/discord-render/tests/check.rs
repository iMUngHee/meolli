//! The Discord check through the real core: every slot rule, limit and budget of
//! `docs/discord/catalog.md` and `docs/discord/renderer.md` has a case that is refused and
//! leaves the surface unchanged, every count or length limit a case accepted at its limit,
//! and refusals point into the refused message (`docs/roadmap.md`, stage 2).

use std::collections::BTreeSet;

use meolli_discord_render::{CATALOG_ID, MAX_ACTION_BYTES, check_action, processor};
use serde_json::{Value, json};

/// Every individual rule and limit the check and the core enforce for the Discord catalog.
const RULES: &[&str] = &[
    "budget.components",
    "budget.data",
    "budget.nodes",
    "file",
    "message.empty",
    "row.children",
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
    "emitted.components",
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
/// budget is left out: the Discord catalog cannot reach exactly 400 nodes without passing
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
    "emitted.components",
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
                &json!({"items": vec![json!({}); 401]}),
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
            "/components/2",
            "not supported yet",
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
            "trigger is a non-link button",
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
            "link button has no action",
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
            "Only a link button",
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
        refuse(
            "dynamic.type",
            message_with(
                &json!({"n": 5}),
                &["t"],
                &[json!({"id": "t", "component": "TextDisplay", "content": {"@path": "/n"}})],
            ),
            "/components/1/content",
            "content must resolve to text",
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
            step: Step::Process(set("/n", &json!(5))),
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
            step: Step::Process(set("/items", &Value::Array(vec![json!({}); 401]))),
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
