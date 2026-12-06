//! Helpers the renderer's test files share: catalog.md's examples and a processor that runs
//! the core with the Discord catalog and the renderer's validation settings.

use meolli_a2ui::MessageProcessor;
use meolli_discord_render::{VALIDATION, catalog};
use serde_json::Value;

pub const SCOPE: &str = include_str!("../../../../docs/discord/catalog.md");

/// The payload under `<!-- example: name -->` in catalog.md.
pub fn example(name: &str) -> Value {
    let marker = format!("<!-- example: {name} -->");
    let start = SCOPE
        .find(&marker)
        .unwrap_or_else(|| panic!("no example {name}"));
    let body = &SCOPE[start..];
    let open = body.find("```json\n").expect("a json block") + "```json\n".len();
    let close = body[open..].find("\n```").expect("a closed block");
    serde_json::from_str(&body[open..open + close]).expect("the example is JSON")
}

pub fn processor() -> MessageProcessor {
    MessageProcessor::new(vec![catalog()], Some(VALIDATION)).unwrap()
}

pub fn surface_id(payload: &Value) -> &str {
    payload["createSurface"]["surfaceId"].as_str().unwrap()
}
