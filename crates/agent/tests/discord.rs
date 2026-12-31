//! The Discord catalog through the agent tooling: the prompt names every component and the
//! function a control may call, the same each time, and the skill leaves the schemas to a lookup.

use meolli_agent::{discord_schema, discord_skill, prompt_snippet};
use meolli_discord_render::catalog;

#[test]
fn the_discord_prompt_is_complete_and_stable() {
    let catalog = catalog();
    let snippet = prompt_snippet(std::slice::from_ref(&catalog), &[], None).unwrap();
    for name in catalog.components().keys() {
        assert!(snippet.contains(&format!(r#""{name}":{{"#)), "{name}");
    }
    assert!(snippet.contains(r#""setValue":{"#));
    assert_eq!(snippet, prompt_snippet(&[catalog], &[], None).unwrap());
}

#[test]
fn the_skill_keeps_its_rules_through_a_compaction() {
    let catalog = catalog();
    let skill = discord_skill().unwrap();
    let text = skill.content();
    let at = |heading: &str| text.find(heading).unwrap_or_else(|| panic!("{heading}"));
    let order = [
        "## Sending and receiving",
        "## When your user leaves the terminal",
        "## Composing a surface",
        "## The server's channels",
        "### Examples:",
    ];
    assert!(order.is_sorted_by_key(|heading| at(heading)));
    // Claude Code keeps the first 5,000 tokens of a skill. This text takes one for every three
    // bytes (measured on Claude Opus 5.6), so 14,800 bytes stay within them. Only the examples
    // may lie beyond.
    assert!(at("### Examples:") < 14_800, "{}", at("### Examples:"));
    for name in catalog.components().keys() {
        assert!(text.contains(&format!("\n- {name}: ")), "{name}");
    }
    assert!(text.contains(&format!("`{}`", catalog.id())));
    assert!(!text.contains("\"allowedParents\""));
    assert!(text.contains("Leave only when your user tells you to close or leave the room"));
}

#[test]
fn every_schema_and_every_type_it_refers_to_is_found_by_name() {
    let catalog = catalog();
    let names: Vec<String> = catalog.components().keys().cloned().collect();
    let schemas = discord_schema(&names).unwrap();
    assert_eq!(schemas.matches("### ").count(), names.len());
    let shared: Vec<String> = schemas
        .split("/$defs/")
        .skip(1)
        .map(|rest| rest.split('"').next().unwrap().to_owned())
        .collect();
    assert!(shared.contains(&"Action".to_owned()));
    discord_schema(&shared).unwrap();
    discord_schema(&["setValue".to_owned(), "CreateSurfaceMessage".to_owned()]).unwrap();

    let error = discord_schema(&["Button".to_owned(), "Buton".to_owned()]).unwrap_err();
    assert!(error.message().contains("'Buton'"), "{error}");
    assert!(error.message().contains("CheckboxGroup"), "{error}");
}

#[test]
fn the_agent_check_refuses_calls_in_the_discord_catalog() {
    let discord = catalog();
    let call = r#"{"version":"1.0","callRendererFunction":{"functionCallId":"c1","callFunction":{"@call":"post","catalogId":"urn:meolli:catalog:discord:v1"}}}"#;
    let error = meolli_agent::DirectJsonParser::new(std::slice::from_ref(&discord))
        .compile(call)
        .unwrap_err();
    assert_eq!(error.code(), "INVALID_FUNCTION_CALL");
    assert_eq!(error.function_call_id(), Some("c1"));
    assert!(error.message().contains("post"));
}

#[test]
fn whole_response_topology_and_discord_application_use_different_boundaries() {
    use meolli_a2ui::SurfaceMode;
    use meolli_agent::{DirectJsonParser, ResponsePart, ResponseSyntax};
    use serde_json::{Value, json};

    let discord = catalog();
    let parser = DirectJsonParser::new(std::slice::from_ref(&discord));
    let opening = json!([
        {"version": "1.0", "createSurface": {"surfaceId": "screen", "catalogId": discord.id()}},
        {"version": "1.0", "updateComponents": {
            "surfaceId": "screen",
            "components": [{"id": "root", "component": "Message", "children": ["caption"]}]
        }}
    ]);
    let closing = json!([{"version": "1.0", "updateComponents": {
        "surfaceId": "screen",
        "components": [{"id": "caption", "component": "TextDisplay", "content": "Hello"}]
    }}]);
    let prefix = format!("Here it is.\n<a2ui-json>{opening}</a2ui-json>");
    let response = format!("{prefix}\n<a2ui-json>{closing}</a2ui-json>\nDone.");
    let parts = parser
        .parse_response(&response, ResponseSyntax::Tagged, SurfaceMode::Fresh)
        .unwrap();
    let [
        ResponsePart::Text("Here it is."),
        ResponsePart::Payload(first),
        ResponsePart::Payload(second),
        ResponsePart::Text("Done."),
    ] = parts.as_slice()
    else {
        panic!("unexpected response parts: {parts:?}");
    };
    assert_eq!(first.messages(), opening.as_array().unwrap());
    assert_eq!(second.messages(), closing.as_array().unwrap());
    let incomplete = parser
        .parse_response(&prefix, ResponseSyntax::Tagged, SurfaceMode::Fresh)
        .unwrap_err();
    assert!(incomplete.message().contains("Dangling reference"));

    let error = meolli_discord_render::processor()
        .process(&Value::Array(first.messages().to_vec()))
        .unwrap_err();
    assert!(error.error.message().contains("Dangling reference"));
}
