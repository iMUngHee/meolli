//! Splits and renders prose using the same limits as Discord Text Display.

use meolli_a2ui::{A2uiError, ErrorKind};
use serde_json::{Value, json};

use crate::check::MAX_TEXT;
use crate::render::SendMarker;
use crate::rules::links_use_https;

/// Splits prose into at most five pieces of at most 4,000 characters.
///
/// # Errors
///
/// When the text exceeds the message limit or contains a disallowed URL.
pub fn split_plain_text(mut text: &str) -> Result<Vec<&str>, A2uiError> {
    if !links_use_https(text) {
        return Err(A2uiError::new(
            ErrorKind::Validation,
            "Links in text must use https",
        ));
    }
    let mut parts = Vec::new();
    while !text.is_empty() {
        if parts.len() == 5 {
            return Err(A2uiError::new(
                ErrorKind::Validation,
                "A text part needs more than five Discord messages",
            ));
        }
        let mut cut = text.len();
        if let Some((limit, _)) = text.char_indices().nth(MAX_TEXT) {
            let prefix = &text[..limit];
            cut = prefix
                .rfind("\n\n")
                .map(|i| i + 2)
                .or_else(|| prefix.rfind('\n').map(|i| i + 1))
                .or_else(|| {
                    prefix
                        .rmatch_indices(char::is_whitespace)
                        .next()
                        .map(|(i, s)| i + s.len())
                })
                .unwrap_or(limit);
        }
        let (part, remaining) = text.split_at(cut);
        parts.push(part);
        text = remaining;
    }
    Ok(parts)
}

/// Sends validated prose as a Text Display, with mentions off and the supplied marker.
#[must_use]
pub fn render_plain_text(text: &str, marker: SendMarker) -> Value {
    json!({"flags": 32768, "allowed_mentions": {"parse": []},
        "components": [{"id": marker.get(), "type": 10, "content": text}]})
}

/// Sends validated prose as Text Displays in one Container with a colour at its side and a line
/// between two groups of texts.
#[must_use]
pub fn render_text_box(groups: &[Vec<String>], colour: u32, marker: SendMarker) -> Value {
    let mut parts = vec![];
    for group in groups.iter().filter(|group| !group.is_empty()) {
        if !parts.is_empty() {
            parts.push(json!({"type": 14}));
        }
        parts.extend(
            group
                .iter()
                .map(|text| json!({"type": 10, "content": text})),
        );
    }
    json!({"flags": 32768, "allowed_mentions": {"parse": []}, "components": [
        {"id": marker.get(), "type": 17, "accent_color": colour, "components": parts}]})
}
