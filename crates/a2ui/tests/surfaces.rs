//! Surfaces through the processor's public API: the pre-commit hook, person input, action
//! dispatch, the write depth limit, and graph checks that follow the catalog's slots.

use meolli_a2ui::{
    A2uiError, Catalog, CatalogOptions, Cause, ErrorKind, MessageProcessor, Node, NodeAction,
    PreCommit, Prop, Refusal, SurfaceView, Timestamp, ValidationConfig, validate_outbound,
};
use serde_json::{Value, json};

fn common(name: &str) -> Value {
    json!({"$ref": format!("common_types.json#/$defs/{name}")})
}

fn catalog_of(components: &Value) -> Catalog {
    let mut defined = serde_json::Map::new();
    for (name, props) in components.as_object().unwrap() {
        let mut properties = json!({"component": {"const": name}});
        properties
            .as_object_mut()
            .unwrap()
            .extend(props.as_object().unwrap().clone());
        defined.insert(
            name.clone(),
            json!({"type": "object", "properties": properties}),
        );
    }
    Catalog::from_json(
        &json!({"catalogId": "c", "protocolVersion": "1.0", "components": defined}),
        &CatalogOptions::default(),
    )
    .unwrap()
}

fn catalog() -> Catalog {
    catalog_of(&json!({
        "Column": {"children": common("ChildList")},
        "Text": {"text": common("DynamicString")},
        "Button": {"child": common("Child"), "action": common("Action")},
        "Field": {"value": common("DynamicString"), "action": common("Action")}
    }))
}

fn create(components: &Value, data: &Value) -> Value {
    json!({"version": "1.0", "createSurface": {
        "surfaceId": "s", "catalogId": "c", "dataModel": data, "components": components
    }})
}

fn set(path: &str, value: &Value) -> Value {
    json!({"version": "1.0", "updateDataModel": {"surfaceId": "s", "path": path, "value": value}})
}

fn at() -> Timestamp {
    Timestamp::parse("2026-12-06T10:00:00Z").unwrap()
}

fn find<'a>(node: &'a Node, path: &str) -> &'a Node {
    if node.path == path {
        return node;
    }
    node.props
        .values()
        .find_map(|prop| match prop {
            Prop::Child(child) if path.starts_with(&child.path) => Some(find(child, path)),
            Prop::Children(nodes) => nodes
                .iter()
                .find(|n| path.starts_with(&n.path))
                .map(|n| find(n, path)),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no node at {path}"))
}

fn action_of<H: PreCommit>(p: &MessageProcessor<H>, path: &str) -> NodeAction {
    let tree = p.view("s").unwrap().resolve(400).unwrap();
    match find(tree.root.as_ref().unwrap(), path).props.get("action") {
        Some(Prop::Action(action)) => action.clone(),
        other => panic!("no action at {path}: {other:?}"),
    }
}

fn write_target<H: PreCommit>(p: &MessageProcessor<H>, path: &str, key: &str) -> String {
    let tree = p.view("s").unwrap().resolve(400).unwrap();
    match find(tree.root.as_ref().unwrap(), path).props.get(key) {
        Some(Prop::Binding(b)) => b.write.clone().unwrap(),
        other => panic!("no binding at {path}/{key}: {other:?}"),
    }
}

/// A hook that refuses a surface with more than `max` components, as the renderer's
/// component budget does.
fn at_most(max: usize) -> impl Fn(&SurfaceView<'_>) -> Result<(), Refusal> {
    move |candidate| {
        if candidate.surface().components().len() > max {
            Err(A2uiError::new(ErrorKind::Validation, "too many components").into())
        } else {
            Ok(())
        }
    }
}

#[test]
fn a_refusing_hook_leaves_every_kind_of_change_uncommitted() {
    let rows = json!([{"id": "root", "component": "Text", "text": {"@path": "/t"}}]);
    let mut p = MessageProcessor::new(vec![catalog()], None)
        .unwrap()
        .with_pre_commit(|candidate: &SurfaceView<'_>| {
            let data = candidate.surface().data_model();
            if data.get("/t").unwrap() == Some(&json!("no")) {
                Err(A2uiError::new(ErrorKind::Validation, "refused").into())
            } else {
                Ok(())
            }
        });
    let refused = p.process(&create(&rows, &json!({"t": "no"}))).unwrap_err();
    assert_eq!(refused.error.message(), "refused");
    assert!(p.surfaces().is_empty());
    p.process(&create(&rows, &json!({"t": "yes"}))).unwrap();
    let before = p.surfaces()["s"].clone();
    p.process(&set("/t", &json!("no"))).unwrap_err();
    assert_eq!(p.surfaces()["s"], before);
    let update = json!({"version": "1.0", "updateComponents": {"surfaceId": "s", "components": [
        {"id": "root", "component": "Text", "text": "plain"}
    ]}});
    p.process(&update).unwrap();
    p.write("s", "/t", json!("no")).unwrap_err();
    assert_eq!(
        p.surfaces()["s"].data_model().get("/t").unwrap(),
        Some(&json!("yes"))
    );
}

#[test]
fn the_hook_sees_what_produced_the_candidate() {
    use std::cell::RefCell;

    let seen = RefCell::new(Vec::new());
    let rows = json!([{"id": "root", "component": "Text", "text": "a"}]);
    let mut p = MessageProcessor::new(vec![catalog()], None)
        .unwrap()
        .with_pre_commit(|candidate: &SurfaceView<'_>| {
            let cause = match candidate.cause() {
                Some(Cause::CreateSurface { components }) => json!({"create": components}),
                Some(Cause::UpdateComponents { components }) => json!({"update": components}),
                Some(Cause::UpdateDataModel) => json!("data"),
                Some(Cause::Write) => json!("write"),
                None => json!(null),
            };
            seen.borrow_mut().push(cause);
            Ok(())
        });
    p.process(&create(&rows, &json!({}))).unwrap();
    let update = json!([{"id": "root", "component": "Text", "text": "b"}]);
    p.process(
        &json!({"version": "1.0", "updateComponents": {"surfaceId": "s", "components": update}}),
    )
    .unwrap();
    p.process(&set("/t", &json!(1))).unwrap();
    p.write("s", "/t", json!(2)).unwrap();
    p.process(&json!({"version": "1.0", "createSurface": {"surfaceId": "bare", "catalogId": "c"}}))
        .unwrap();
    assert_eq!(p.view("s").unwrap().cause(), None);
    drop(p);
    assert_eq!(
        seen.into_inner(),
        [
            json!({"create": rows}),
            json!({"update": update}),
            json!("data"),
            json!("write"),
            json!({"create": []}),
        ]
    );
}

#[test]
fn a_refusal_names_the_candidate_and_keeps_earlier_results() {
    let mut p = MessageProcessor::new(vec![catalog()], None)
        .unwrap()
        .with_pre_commit(|candidate: &SurfaceView<'_>| {
            if candidate.surface().id() == "t" {
                Err(Refusal::from(
                    A2uiError::new(ErrorKind::Validation, "first")
                        .with_surface("elsewhere")
                        .with_function_call("call-1"),
                )
                .with(A2uiError::new(ErrorKind::Data, "second")))
            } else {
                Ok(())
            }
        });
    let one = json!([{"id": "root", "component": "Text", "text": "x"}]);
    let batch = json!([
        {"version": "1.0", "createSurface": {"surfaceId": "s", "catalogId": "c", "components": one}},
        {"version": "1.0", "callRendererFunction": {"surfaceId": "s", "functionCallId": "f1", "callFunction": {"@call": "noop", "catalogId": "c"}}},
        {"version": "1.0", "createSurface": {"surfaceId": "t", "catalogId": "c", "components": one}}
    ]);
    let refused = p.process(&batch).unwrap_err();
    assert!(refused.changed.contains("s"), "{:?}", refused.error);
    assert!(!p.surfaces().contains_key("t"));
    assert_eq!(refused.outbound.len(), 3);
    assert!(
        refused.outbound[0]
            .get("rendererFunctionResponse")
            .is_some()
    );
    for message in &refused.outbound[1..] {
        validate_outbound(message).unwrap();
        assert_eq!(message["error"]["surfaceId"], "t");
        assert!(message["error"].get("functionCallId").is_none());
    }
    assert_eq!(refused.outbound[1]["error"]["message"], "first");
    let all = Refusal::from(A2uiError::new(ErrorKind::Data, "a"))
        .with(A2uiError::new(ErrorKind::Data, "b"))
        .into_errors();
    let messages: Vec<_> = all.iter().map(A2uiError::message).collect();
    assert_eq!(messages, ["a", "b"]);
    assert_eq!(refused.outbound[2]["error"]["code"], "DATA_ERROR");
}

#[test]
fn a_hook_can_hold_a_component_budget() {
    let mut p = MessageProcessor::new(vec![catalog()], None)
        .unwrap()
        .with_pre_commit(at_most(2));
    let two = json!([
        {"id": "root", "component": "Column", "children": ["a"]},
        {"id": "a", "component": "Text", "text": "a"}
    ]);
    p.process(&create(&two, &json!({}))).unwrap();
    let third = json!({"version": "1.0", "updateComponents": {"surfaceId": "s", "components": [
        {"id": "b", "component": "Text", "text": "b"}
    ]}});
    let refused = p.process(&third).unwrap_err();
    assert_eq!(refused.error.surface_id(), Some("s"));
    assert_eq!(p.surfaces()["s"].components().len(), 2);
}

#[test]
fn a_hook_holding_the_node_budget_refuses_node_401() {
    let mut p = MessageProcessor::new(vec![catalog()], None)
        .unwrap()
        .with_pre_commit(|candidate: &SurfaceView<'_>| {
            candidate.resolve(400).map(|_| ()).map_err(Refusal::from)
        });
    let template = json!([
        {"id": "root", "component": "Column", "children": {"componentId": "item", "path": "/rows"}},
        {"id": "item", "component": "Text", "text": "x"}
    ]);
    p.process(&create(&template, &json!({"rows": vec![0; 399]})))
        .unwrap();
    let before = p.surfaces()["s"].clone();
    let refused = p.process(&set("/rows/399", &json!(0))).unwrap_err();
    assert_eq!(refused.error.code(), "VALIDATION_FAILED");
    assert_eq!(refused.error.surface_id(), Some("s"));
    assert_eq!(p.surfaces()["s"], before);
    let tree = p.view("s").unwrap().resolve(400).unwrap();
    match tree.root.unwrap().props.get("children") {
        Some(Prop::Children(items)) => assert_eq!(items.len(), 399),
        other => panic!("{other:?}"),
    }
}

#[test]
fn input_written_through_a_template_binding_reaches_the_next_dispatch() {
    let mut p = MessageProcessor::new(vec![catalog()], None)
        .unwrap()
        .with_pre_commit(|candidate: &SurfaceView<'_>| {
            if candidate
                .surface()
                .data_model()
                .get("/rows/0/nick")
                .unwrap()
                == Some(&json!("bad"))
            {
                Err(A2uiError::new(ErrorKind::Validation, "refused").into())
            } else {
                Ok(())
            }
        });
    let components = json!([
        {"id": "root", "component": "Column", "children": {"componentId": "row", "path": "/rows"}},
        {"id": "row", "component": "Field", "value": {"@path": "nick"},
            "action": {"event": {"name": "save", "context": {"nick": {"@path": "nick"}}}}}
    ]);
    p.process(&create(&components, &json!({"rows": [{}]})))
        .unwrap();
    let target = write_target(&p, "/children/0", "value");
    assert_eq!(target, "/rows/0/nick");
    let retained = action_of(&p, "/children/0");
    p.write("s", &target, json!("Ada")).unwrap();
    let sent = p.dispatch(&retained, None, &at()).unwrap();
    assert_eq!(sent["action"]["context"], json!({"nick": "Ada"}));
    p.write("s", &target, json!("bad")).unwrap_err();
    let sent = p.dispatch(&retained, None, &at()).unwrap();
    assert_eq!(sent["action"]["context"], json!({"nick": "Ada"}));
    validate_outbound(&sent).unwrap();
}

#[test]
fn an_action_resolves_its_context_when_dispatched() {
    let mut p = MessageProcessor::new(vec![catalog()], None).unwrap();
    let components = json!([
        {"id": "root", "component": "Button", "child": "label",
            "action": {"event": {"name": "go", "context": {"z": {"@path": "/v"}, "a": 1}}}},
        {"id": "label", "component": "Text", "text": "Go"}
    ]);
    p.process(&create(&components, &json!({"v": "old"})))
        .unwrap();
    let retained = action_of(&p, "");
    p.process(&set("/v", &json!("new"))).unwrap();
    let sent = p.dispatch(&retained, None, &at()).unwrap();
    assert_eq!(sent["action"]["context"], json!({"z": "new", "a": 1}));
    let keys: Vec<_> = sent["action"]["context"]
        .as_object()
        .unwrap()
        .keys()
        .collect();
    assert_eq!(keys, ["z", "a"]);
    p.process(&json!({"version": "1.0", "deleteSurface": {"surfaceId": "s"}}))
        .unwrap();
    assert_eq!(
        p.dispatch(&retained, None, &at()).unwrap_err().kind(),
        ErrorKind::Integrity
    );
}

#[test]
fn several_writes_commit_together_or_not_at_all() {
    let rows = json!([{"id": "root", "component": "Text", "text": "x"}]);
    let mut p = MessageProcessor::new(vec![catalog()], None)
        .unwrap()
        .with_pre_commit(|candidate: &SurfaceView<'_>| {
            if candidate.surface().data_model().get("/b").unwrap() == Some(&json!("no")) {
                Err(A2uiError::new(ErrorKind::Validation, "refused").into())
            } else {
                Ok(())
            }
        });
    p.process(&create(&rows, &json!({}))).unwrap();
    let before = p.surfaces()["s"].clone();
    let refused = vec![("/a".to_owned(), json!(1)), ("/b".to_owned(), json!("no"))];
    p.write_all("s", &refused).unwrap_err();
    p.preview("s", &refused).unwrap_err();
    assert_eq!(p.surfaces()["s"], before);
    p.write_all(
        "s",
        &[("/a".to_owned(), json!(1)), ("/b".to_owned(), json!(2))],
    )
    .unwrap();
    let data = p.surfaces()["s"].data_model();
    assert_eq!(data.get("/a").unwrap(), Some(&json!(1)));
    assert_eq!(data.get("/b").unwrap(), Some(&json!(2)));
}

#[test]
fn a_preview_shows_and_dispatches_the_writes_without_committing_them() {
    let mut p = MessageProcessor::new(vec![catalog()], None).unwrap();
    let components = json!([
        {"id": "root", "component": "Button", "child": "label",
            "action": {"event": {"name": "go", "context": {"v": {"@path": "/v"}}}}},
        {"id": "label", "component": "Text", "text": {"@path": "/v"}}
    ]);
    p.process(&create(&components, &json!({"v": "old"})))
        .unwrap();
    let action = action_of(&p, "");
    let writes = [("/v".to_owned(), json!("new"))];
    let preview = p.preview("s", &writes).unwrap();
    let tree = preview.view().resolve(400).unwrap();
    let label = &find(tree.root.as_ref().unwrap(), "/child").props["text"];
    assert!(matches!(label, Prop::Binding(b) if b.value == json!("new")));
    let sent = preview.dispatch(&action, None, &at()).unwrap();
    assert_eq!(sent["action"]["context"], json!({"v": "new"}));
    assert_eq!(
        p.surfaces()["s"].data_model().get("/v").unwrap(),
        Some(&json!("old"))
    );

    let other = json!({"version": "1.0", "createSurface": {"surfaceId": "t", "catalogId": "c", "components": components}});
    p.process(&other).unwrap();
    let preview = p.preview("t", &[]).unwrap();
    assert_eq!(
        preview.dispatch(&action, None, &at()).unwrap_err().kind(),
        ErrorKind::Integrity
    );
}

#[test]
fn deep_writes_are_refused_before_anything_is_created() {
    let mut p = MessageProcessor::new(vec![catalog()], None).unwrap();
    p.process(&create(
        &json!([{"id": "root", "component": "Text", "text": "x"}]),
        &json!({}),
    ))
    .unwrap();
    let before = p.surfaces()["s"].clone();
    let deep = "/a".repeat(60);
    let refused = p.process(&set(&deep, &json!(1))).unwrap_err();
    assert_eq!(refused.error.kind(), ErrorKind::Recursion);
    let written = p.write("s", &deep, json!({"b": 1})).unwrap_err();
    assert_eq!(written.first().kind(), ErrorKind::Recursion);
    assert_eq!(p.surfaces()["s"], before);
    p.process(&set(&deep, &Value::Null)).unwrap();
    p.write("s", &deep, Value::Null).unwrap();
    assert_eq!(p.surfaces()["s"], before);
    let fifty = format!("{}/b", "/a".repeat(48));
    p.process(&set(&fifty, &json!({"c": 1}))).unwrap();
}

#[test]
fn accessibility_bindings_and_template_paths_are_checked_before_commit() {
    let mut p = MessageProcessor::new(vec![catalog()], Some(ValidationConfig::STRICT)).unwrap();
    let with = |accessibility: Value| {
        create(
            &json!([{"id": "root", "component": "Text", "text": "x", "@accessibility": accessibility}]),
            &json!({}),
        )
    };
    p.process(&with(json!({"hidden": {"@path": "/a~2"}})))
        .unwrap_err();
    let call = p
        .process(&with(json!({"label": {"@call": "undeclared"}})))
        .unwrap_err();
    assert!(call.error.is_validation(), "{:?}", call.error);
    let bare = create(
        &json!([{"id": "root", "component": "Text", "text": "x", "accessibility": {"hidden": {"@path": 7}}}]),
        &json!({}),
    );
    assert!(p.process(&bare).unwrap_err().error.is_validation());
    p.process(&with(json!({"hidden": {"@path": "/h"}})))
        .unwrap();
    let mut q = MessageProcessor::new(vec![catalog()], None).unwrap();
    let template = |path: &str| {
        create(
            &json!([{"id": "root", "component": "Column", "children": {"componentId": "x", "path": path}},
                {"id": "x", "component": "Text", "text": "x"}]),
            &json!({}),
        )
    };
    assert!(
        q.process(&template("/a~2"))
            .unwrap_err()
            .error
            .is_validation()
    );
    assert_eq!(
        q.process(&template("/__proto__")).unwrap_err().error.kind(),
        ErrorKind::Data
    );
}

fn strict_with(property: &Value) -> MessageProcessor {
    let c = catalog_of(&json!({"T": {"p": property}, "Text": {"text": common("DynamicString")}}));
    MessageProcessor::new(vec![c], Some(ValidationConfig::STRICT)).unwrap()
}

fn accepts(p: &mut MessageProcessor, value: &Value, leaf: bool) -> Result<(), A2uiError> {
    let mut components = vec![json!({"id": "root", "component": "T", "p": value})];
    if leaf {
        components.push(json!({"id": "leaf", "component": "Text", "text": "x"}));
    }
    let result = p
        .process(&create(&Value::Array(components), &json!({})))
        .map(|_| ())
        .map_err(|r| r.error);
    p.process(&json!({"version": "1.0", "deleteSurface": {"surfaceId": "s"}}))
        .unwrap();
    result
}

fn is_dangling(result: Result<(), A2uiError>) -> bool {
    result.is_err_and(|e| e.message().contains("Dangling reference"))
}

#[test]
fn strict_graph_checks_follow_the_slots() {
    let mut mixed = strict_with(&json!({"oneOf": [common("ComponentId"), common("DataBinding")]}));
    assert!(is_dangling(accepts(&mut mixed, &json!("missing"), false)));
    accepts(&mut mixed, &json!({"@path": "/v"}), false).unwrap();

    let mut nested = strict_with(&json!({"oneOf": [
        common("DataBinding"),
        {"type": "object", "properties": {"child": common("ComponentId")}, "required": ["child"]}
    ]}));
    assert!(is_dangling(accepts(
        &mut nested,
        &json!({"child": "missing"}),
        false
    )));
    accepts(&mut nested, &json!({"@path": "/v"}), false).unwrap();

    let value = common("DynamicValue");
    let child = json!({"type": "object", "properties": {"child": common("ComponentId")}});
    for parts in [json!([value, child]), json!([child, value])] {
        let mut all_of = strict_with(&json!({"allOf": parts}));
        assert!(is_dangling(accepts(
            &mut all_of,
            &json!({"child": "missing"}),
            false
        )));
        accepts(&mut all_of, &json!({"child": "leaf"}), true).unwrap();
    }
    let mut any_of = strict_with(&json!({"anyOf": [value, child]}));
    accepts(&mut any_of, &json!({"child": "missing"}), false).unwrap();

    let mut tuple =
        strict_with(&json!({"prefixItems": [common("ComponentId")], "items": {"type": "string"}}));
    assert!(is_dangling(accepts(
        &mut tuple,
        &json!(["missing", "literal"]),
        false
    )));
    accepts(&mut tuple, &json!(["leaf", "literal"]), true).unwrap();

    let mut closed = strict_with(&json!({"oneOf": [
        {"type": "object", "properties": {"child": common("ComponentId")}, "required": ["child"], "additionalProperties": false},
        {"type": "string"}
    ]}));
    assert!(is_dangling(accepts(
        &mut closed,
        &json!({"child": "missing"}),
        false
    )));
}

#[test]
fn a_long_alias_chain_still_finds_its_child() {
    let mut defs = serde_json::Map::new();
    for i in 0..66 {
        let next = if i == 65 {
            common("ComponentId")
        } else {
            json!({"$ref": format!("#/$defs/A{}", i + 1)})
        };
        defs.insert(format!("A{i}"), next);
    }
    let c = Catalog::from_json(
        &json!({"catalogId": "c", "protocolVersion": "1.0", "$defs": defs, "components": {
            "T": {"type": "object", "properties": {"component": {"const": "T"}, "p": {"$ref": "#/$defs/A0"}}}
        }}),
        &CatalogOptions::default(),
    )
    .unwrap();
    let mut p = MessageProcessor::new(vec![c], Some(ValidationConfig::STRICT)).unwrap();
    assert!(is_dangling(accepts(&mut p, &json!("missing"), false)));
}
