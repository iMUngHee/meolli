//! The Discord catalog loads with the core's loader, and catalog.md's examples give their
//! documented results through the core.

use std::collections::BTreeSet;

use meolli_a2ui::{Node, Prop};
use meolli_discord_render::{CATALOG_ID, MAX_NODES, VALIDATION, catalog};
use serde_json::{Value, json};

mod common;

use common::{SCOPE, example, processor, surface_id};

fn types(node: &Node, out: &mut BTreeSet<String>) {
    out.insert(node.type_name.clone().unwrap_or_default());
    for prop in node.props.values() {
        collect(prop, out);
    }
}

fn collect(prop: &Prop, out: &mut BTreeSet<String>) {
    match prop {
        Prop::Child(child) => types(child, out),
        Prop::Children(children) => children.iter().for_each(|c| types(c, out)),
        Prop::List(items) => items.iter().for_each(|p| collect(p, out)),
        Prop::Object(members) => members.values().for_each(|p| collect(p, out)),
        Prop::Value(_) | Prop::Binding(_) | Prop::Action(_) => {}
    }
}

#[test]
fn the_catalog_loads_with_the_core_loader() {
    let catalog = catalog();
    assert_eq!(catalog.id(), CATALOG_ID);
    assert_eq!(CATALOG_ID, "urn:meolli:catalog:discord:v1");
    assert_eq!(catalog.components().len(), 29);
    let file: Value = serde_json::from_str(include_str!("../catalog/discord.json")).unwrap();
    assert_eq!(catalog.to_json(), file);
}

#[test]
fn accepted_examples_create_their_surfaces() {
    for name in [
        "valid",
        "every-component",
        "over-limit",
        "file-not-supported",
    ] {
        let payload = example(name);
        let mut p = processor();
        p.process(&payload)
            .unwrap_or_else(|r| panic!("{name}: {}", r.error));
        assert!(p.surfaces().contains_key(surface_id(&payload)), "{name}");
    }
}

/// Every `<!-- expect: name result [path] -->` line in catalog.md runs through the real
/// core and Discord check: `accepted` creates the surface, an error code refuses it at the
/// path and creates nothing.
#[test]
fn examples_give_their_documented_results_through_the_discord_check() {
    let mut checked = 0;
    for line in SCOPE.lines() {
        let Some(rest) = line
            .strip_prefix("<!-- expect: ")
            .and_then(|r| r.strip_suffix(" -->"))
        else {
            continue;
        };
        let words: Vec<&str> = rest.split_whitespace().collect();
        let payload = example(words[0]);
        let mut p = meolli_discord_render::processor();
        match words[1..] {
            ["accepted"] => {
                p.process(&payload)
                    .unwrap_or_else(|r| panic!("{}: {}", words[0], r.error));
                assert!(p.surfaces().contains_key(surface_id(&payload)), "{rest}");
            }
            [code, path] => {
                let refused = p.process(&payload).unwrap_err();
                assert_eq!(refused.error.code(), code, "{rest}: {}", refused.error);
                assert_eq!(refused.error.path(), Some(path), "{rest}");
                assert!(p.surfaces().is_empty(), "{rest}");
            }
            _ => panic!("unreadable expectation: {rest}"),
        }
        checked += 1;
    }
    assert!(
        checked >= 5,
        "catalog.md holds the five documented examples"
    );
}

#[test]
fn the_invalid_parent_example_is_refused_by_the_core() {
    let payload = example("invalid-parent");
    let mut p = processor();
    let refused = p.process(&payload).unwrap_err();
    assert_eq!(refused.error.code(), "UNALLOWED_PARENT");
    assert_eq!(refused.error.path(), Some("/components/1"));
    assert!(p.surfaces().is_empty());
}

#[test]
fn every_rendered_type_resolves() {
    let payload = example("every-component");
    let mut p = processor();
    p.process(&payload).unwrap();
    let tree = p
        .view(surface_id(&payload))
        .unwrap()
        .resolve(MAX_NODES)
        .unwrap();
    let mut seen = BTreeSet::new();
    types(tree.root.as_ref().unwrap(), &mut seen);
    let expected: BTreeSet<String> = catalog()
        .components()
        .keys()
        .filter(|name| name.as_str() != "File")
        .cloned()
        .collect();
    assert_eq!(seen, expected);
    assert_eq!(seen.len(), 28);
    assert!(tree.problems.is_empty(), "{:?}", tree.problems);
}

fn message(components: &Value) -> Value {
    json!({"version": "1.0", "createSurface": {
        "surfaceId": "s", "catalogId": CATALOG_ID, "components": components
    }})
}

#[test]
fn function_actions_are_refused_and_value_calls_accepted() {
    let row = |action: Value| {
        message(&json!([
            {"id": "root", "component": "Message", "children": ["row"]},
            {"id": "row", "component": "ActionRow", "children": ["go"]},
            {"id": "go", "component": "Button", "label": "Go", "action": action}
        ]))
    };
    processor()
        .process(&row(json!({"event": {"name": "go"}})))
        .unwrap();
    let refused = processor()
        .process(&row(json!({"functionCall": {"@call": "@index"}})))
        .unwrap_err();
    assert_eq!(refused.error.code(), "VALIDATION_FAILED");
    processor()
        .process(&message(&json!([
            {"id": "root", "component": "Message", "children": ["text"]},
            {"id": "text", "component": "TextDisplay", "content": {"@call": "@index"}}
        ])))
        .unwrap();
}

#[test]
fn the_renderer_settings_allow_waiting_for_a_root_but_not_holes() {
    const {
        assert!(VALIDATION.allow_missing_root && VALIDATION.allow_orphan_components);
        assert!(!VALIDATION.allow_dangling_references && !VALIDATION.allow_unknown_elements);
    }
    let text = json!({"id": "loose", "component": "TextDisplay", "content": "x"});
    processor().process(&message(&json!([text]))).unwrap();
    processor()
        .process(&message(&json!([
            {"id": "root", "component": "Message", "children": ["shown"]},
            {"id": "shown", "component": "TextDisplay", "content": "y"},
            text
        ])))
        .unwrap();
    let hole = processor()
        .process(&message(&json!([
            {"id": "root", "component": "Message", "children": ["missing"]}
        ])))
        .unwrap_err();
    assert!(
        hole.error.message().contains("Dangling reference"),
        "{}",
        hole.error
    );
}

#[test]
fn file_type_filters_follow_discord() {
    let upload = |types: Value| {
        message(&json!([
            {"id": "root", "component": "Message", "children": ["row"]},
            {"id": "row", "component": "ActionRow", "children": ["form"]},
            {"id": "form", "component": "Modal", "title": "Files", "trigger": "open", "content": ["field"],
             "action": {"event": {"name": "files", "context": {"files": {"@path": "/files"}}}}},
            {"id": "open", "component": "Button", "label": "Upload"},
            {"id": "field", "component": "Label", "label": "Files", "child": "pick"},
            {"id": "pick", "component": "FileUpload", "fileTypes": types, "value": {"@path": "/files"}}
        ]))
    };
    for ok in [
        "image", "video", "audio", ".pdf", ".PDF", ".tar.gz", ".예시",
    ] {
        processor()
            .process(&upload(json!([ok])))
            .unwrap_or_else(|r| panic!("{ok}: {}", r.error));
    }
    for bad in [
        "pdf",
        "Image",
        ".",
        "..pdf",
        ". pdf",
        ".pdf/readme",
        ".pdf\\readme",
        ".pdf\n",
        ".pdf\u{feff}",
        "",
    ] {
        assert!(
            processor().process(&upload(json!([bad]))).is_err(),
            "{bad:?}"
        );
    }
}
