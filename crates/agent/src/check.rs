//! Offline validation shared by commands that check or send an agent's body.

use std::collections::BTreeMap;

use meolli_a2ui::{A2uiError, SurfaceMode};
use meolli_discord_render::{
    check_partial_components, check_partial_data, processor, split_plain_text,
};
use serde_json::Value;

use crate::{DirectJsonParser, ResponsePart, ResponseSyntax, discord_catalog};

/// Splits and checks prose and A2UI against the facts available in the body.
///
/// # Errors
///
/// A format, A2UI or Discord validation error. Stateless checking cannot see the earlier
/// contents of a surface that the body updates without creating.
pub fn check_body(body: &str) -> Result<Vec<ResponsePart<'_>>, A2uiError> {
    let catalog = discord_catalog()?;
    let parser = DirectJsonParser::new(std::slice::from_ref(&catalog));
    let parts = parser.parse_response(body, ResponseSyntax::Tagged, SurfaceMode::AssumeUnknown)?;
    let mut known = processor();
    let mut partial: BTreeMap<&str, BTreeMap<&str, &Value>> = BTreeMap::new();
    for (index, part) in parts.iter().enumerate() {
        let ResponsePart::Payload(payload) = part else {
            if let ResponsePart::Text(text) = part {
                split_plain_text(text).map_err(|e| e.with_path(format!("/parts/{}", index + 1)))?;
            }
            continue;
        };
        for message in payload.messages() {
            if let Some(update) = message.get("updateComponents")
                && let Some(id) = update["surfaceId"].as_str()
                && known.view(id).is_none()
            {
                let surface = partial.entry(id).or_default();
                for component in update["components"].as_array().into_iter().flatten() {
                    if let Some(key) = component["id"].as_str() {
                        surface.insert(key, component);
                    }
                }
                let components: Vec<_> = surface.values().copied().collect();
                check_partial_components(&components).map_err(|e| e.with_surface(id))?;
            } else if let Some(update) = message.get("updateDataModel")
                && let Some(id) = update["surfaceId"].as_str()
                && known.view(id).is_none()
            {
                check_partial_data(&update["value"]).map_err(|e| e.with_surface(id))?;
            } else {
                if let Some(id) = message["deleteSurface"]["surfaceId"].as_str() {
                    partial.remove(id);
                }
                known.process(message).map_err(|failure| failure.error)?;
            }
        }
    }
    Ok(parts)
}
