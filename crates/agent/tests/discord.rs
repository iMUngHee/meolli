//! The Discord catalog through the agent tooling: pruned of `File`, which the renderer does
//! not render yet (`docs/discord/renderer.md`, "`File` rendering"), it makes a prompt that
//! never mentions the component, the same each time.

use meolli_agent::{Transformer, prompt_snippet, transform};
use meolli_discord_render::catalog;

#[test]
fn the_discord_prompt_leaves_out_file_and_is_stable() {
    let full = catalog();
    let kept: Vec<String> = full
        .components()
        .keys()
        .filter(|name| name.as_str() != "File")
        .cloned()
        .collect();
    let pruned = transform(&full, &[Transformer::Components(kept.clone())]).unwrap();
    assert_eq!(
        pruned.components().keys().cloned().collect::<Vec<_>>(),
        kept
    );
    let snippet = prompt_snippet(std::slice::from_ref(&pruned), &[], None).unwrap();
    assert!(
        !snippet.contains(r#""File":{"#),
        "the File component is in the catalog block"
    );
    assert!(
        !snippet.contains("#/components/File\""),
        "anyComponent still lists File"
    );
    assert!(snippet.contains(r#""FileUpload":{"#));
    assert_eq!(snippet, prompt_snippet(&[pruned], &[], None).unwrap());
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
