//! Locates and wraps complete Direct JSON blocks while preserving adjacent prose.

use std::sync::LazyLock;

use regex::{Match, Regex};

/// The tag that opens a Direct JSON block.
pub const OPEN_TAG: &str = "<a2ui-json>";
/// The tag that closes a Direct JSON block.
pub const CLOSE_TAG: &str = "</a2ui-json>";

static OPEN: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)<a2ui-json(?:\s[^>]*)?>").expect("valid opening tag regex"));
static CLOSE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)</a2ui-json\s*>").expect("valid closing tag regex"));
static LEADING_FENCE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\x60{3}[a-zA-Z-]*\s*").expect("valid leading fence regex"));
static TRAILING_FENCE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\s*\x60{3}[a-zA-Z-]*$").expect("valid trailing fence regex"));
static FENCE_LINE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?m)^[ \t]*\x60{3}[a-zA-Z0-9_-]*[ \t]*\r?\n?").expect("valid fence line regex")
});
static CLOSING_FENCE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\r?\n?[ \t]*\x60{3}[ \t]*\r?\n?$").expect("valid closing fence regex")
});
static JSON_START: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?m)^[ \t]*(?:\[\s*(?:\{|\]|$)|\{\s*(?:"|\}|$))"#)
        .expect("valid JSON start regex")
});

/// One part of a Direct JSON response before decoding the JSON.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RawPart<'a> {
    /// Prose outside a recognized block.
    Text(&'a str),
    /// The raw text and whether the block has a closing tag.
    Block {
        /// The unwrapped JSON text.
        content: &'a str,
        /// Whether the input contained the block's closing tag.
        is_final: bool,
    },
}

/// Splits prose and Direct JSON blocks in written order.
#[must_use]
pub fn unwrap(mut body: &str) -> Vec<RawPart<'_>> {
    let mut parts = Vec::new();
    let mut recovered_missing_open = false;
    while !body.is_empty() {
        let open = OPEN.find(body);
        let before = &body[..open.map_or(body.len(), |tag| tag.start())];
        if !recovered_missing_open
            && let Some((prose, content, consumed)) = recover_missing_open(before)
        {
            push_text(&mut parts, prose);
            parts.push(RawPart::Block {
                content,
                is_final: true,
            });
            body = &body[consumed..];
            recovered_missing_open = true;
            continue;
        }
        let Some(open) = open else {
            push_text(&mut parts, before);
            break;
        };
        push_text(&mut parts, before.trim_end_matches('`'));
        let contents = &body[open.end()..];
        let close = scan_close(contents);
        let end = close.map_or(contents.len(), |tag| tag.start());
        parts.push(RawPart::Block {
            content: clean_block(&contents[..end]),
            is_final: close.is_some(),
        });
        let Some(close) = close else { break };
        body = contents[close.end()..].trim_start_matches('`');
    }
    parts
}

/// Whether the response contains any Direct JSON block, or only counts closed ones.
#[must_use]
pub fn has_format_content(body: &str, complete: bool) -> bool {
    unwrap(body)
        .iter()
        .any(|part| matches!(part, RawPart::Block { is_final, .. } if !complete || *is_final))
}

/// Renders raw parts with Direct JSON sentinels around each block.
#[must_use]
pub fn wrap(parts: &[RawPart<'_>]) -> String {
    parts
        .iter()
        .map(|part| match part {
            RawPart::Text(text) => (*text).to_owned(),
            RawPart::Block { content, .. } => format!("{OPEN_TAG}\n{content}\n{CLOSE_TAG}"),
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Finds the first closing tag outside a JSON string.
fn scan_close(content: &str) -> Option<Match<'_>> {
    let mut cursor = 0;
    let mut quoted = false;
    let mut escaped = false;
    for tag in CLOSE.find_iter(content) {
        for &byte in &content.as_bytes()[cursor..tag.start()] {
            if escaped {
                escaped = false;
            } else if quoted && byte == b'\\' {
                escaped = true;
            } else if byte == b'"' {
                quoted = !quoted;
            }
        }
        if !quoted {
            return Some(tag);
        }
        // A tag inside a string contains no quotes or backslashes.
        cursor = tag.end();
        escaped = false;
    }
    None
}

fn recover_missing_open(segment: &str) -> Option<(&str, &str, usize)> {
    if !CLOSE.is_match(segment) {
        return None;
    }
    let fences: Vec<_> = FENCE_LINE.find_iter(segment).collect();
    for fence in fences.iter().step_by(2) {
        let Some(close) = scan_close(&segment[fence.end()..]) else {
            continue;
        };
        let body = &segment[fence.end()..fence.end() + close.start()];
        let end = CLOSING_FENCE.find(body).map_or(body.len(), |m| m.start());
        let body = &body[..end];
        let raw = clean_block(body);
        if !raw.is_empty() && !FENCE_LINE.is_match(body) {
            return Some((&segment[..fence.start()], raw, fence.end() + close.end()));
        }
    }

    let mut search_from = 0;
    for [_, closing] in fences.as_chunks::<2>().0 {
        if scan_close(&segment[closing.end()..]).is_none() {
            break;
        }
        search_from = closing.end();
    }
    let start = JSON_START.find_at(segment, search_from)?.start();
    let close = scan_close(&segment[start..])?;
    let raw = clean_block(&segment[start..start + close.start()]);
    (!raw.is_empty()).then_some((&segment[..start], raw, start + close.end()))
}

fn clean(text: &str) -> &str {
    let text = text.trim();
    let start = LEADING_FENCE.find(text).map_or(0, |m| m.end());
    let text = &text[start..];
    let end = TRAILING_FENCE.find(text).map_or(text.len(), |m| m.start());
    let text = text[..end].trim();
    if text.trim_matches('`').is_empty() {
        ""
    } else {
        text
    }
}

pub(crate) fn clean_block(text: &str) -> &str {
    clean(text).trim_matches('`').trim()
}

fn push_text<'a>(parts: &mut Vec<RawPart<'a>>, text: &'a str) {
    let text = clean(text);
    if !text.is_empty() {
        parts.push(RawPart::Text(text));
    }
}

#[cfg(test)]
mod tests {
    use super::{RawPart, unwrap};

    #[test]
    fn an_empty_fence_does_not_recover_a_block() {
        let body = "Before\n\x60\x60\x60json\n\x60\x60\x60\n</a2ui-json>";
        assert_eq!(unwrap(body), vec![RawPart::Text(body)]);
    }
}
