//! Decodes Direct JSON and checks the resulting agent messages through the A2UI core.

use meolli_a2ui::{
    A2uiError, Catalog, ErrorKind, SurfaceMode, parse_messages, validate_agent_payload,
};
use serde_json::Value;

use crate::blocks::{OPEN_TAG, RawPart, clean_block, unwrap};
use crate::{lenient_json, pyjson};

/// How the caller supplied the complete response.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResponseSyntax {
    /// Prose mixed with Direct JSON blocks delimited by tags.
    Tagged,
    /// One JSON object or array, without tags or prose.
    Bare,
}

/// One part of a decoded and verified response.
#[derive(Debug, PartialEq)]
pub enum ResponsePart<'a> {
    /// Prose outside a Direct JSON block.
    Text(&'a str),
    /// The messages from a Direct JSON block, in order.
    Payload(DirectJsonPayload),
}

/// An ordered list of checked messages retaining its wire fields.
#[derive(Debug, PartialEq)]
pub struct DirectJsonPayload(Vec<Value>);

impl DirectJsonPayload {
    /// The original wire values after the format's syntax repairs.
    #[must_use]
    pub fn messages(&self) -> &[Value] {
        &self.0
    }
}

/// Checks complete Direct JSON outputs against the configured catalogs.
#[derive(Debug)]
pub struct DirectJsonParser<'a> {
    catalogs: &'a [Catalog],
}

impl<'a> DirectJsonParser<'a> {
    /// Uses the given catalogs for message validation.
    #[must_use]
    pub fn new(catalogs: &'a [Catalog]) -> Self {
        Self { catalogs }
    }

    /// Compiles one bare block using stateless agent-side validation.
    ///
    /// # Errors
    ///
    /// Returns a parse error for unreadable JSON or a core validation error.
    pub fn compile(&self, block: &str) -> Result<DirectJsonPayload, A2uiError> {
        let wire = read_block(block, true)?;
        self.check(wire.iter(), SurfaceMode::AssumeUnknown)?;
        Ok(DirectJsonPayload(wire))
    }

    /// Checks a whole response and returns prose and payloads in their written order.
    ///
    /// # Errors
    ///
    /// Returns a parse error for an unclosed or unreadable block, or a core validation error.
    pub fn parse_response<'b>(
        &self,
        body: &'b str,
        syntax: ResponseSyntax,
        mode: SurfaceMode,
    ) -> Result<Vec<ResponsePart<'b>>, A2uiError> {
        let raw = match syntax {
            ResponseSyntax::Tagged => unwrap(body),
            ResponseSyntax::Bare => vec![RawPart::Block {
                content: body,
                is_final: true,
            }],
        };
        let parts = raw
            .into_iter()
            .enumerate()
            .map(|(index, part)| match part {
                RawPart::Text(text) => Ok(ResponsePart::Text(text)),
                RawPart::Block { content, is_final } => read_block(content, is_final)
                    .map(|wire| ResponsePart::Payload(DirectJsonPayload(wire)))
                    .map_err(|e| e.with_path(format!("/parts/{}", index + 1))),
            })
            .collect::<Result<Vec<_>, _>>()?;
        let wire = parts.iter().flat_map(|part| match part {
            ResponsePart::Text(_) => &[],
            ResponsePart::Payload(payload) => payload.messages(),
        });
        self.check(wire, mode)?;
        Ok(parts)
    }

    fn check<'b>(
        &self,
        wire: impl IntoIterator<Item = &'b Value>,
        mode: SurfaceMode,
    ) -> Result<(), A2uiError> {
        validate_agent_payload(self.catalogs, &parse_messages(wire)?, mode)
    }
}

/// Serializes the supplied v1.0 wire messages as an indented, unwrapped Direct JSON block.
///
/// # Errors
///
/// Returns a core validation error for a malformed message envelope.
pub fn decompile(messages: &[Value]) -> Result<String, A2uiError> {
    parse_messages(messages)?;
    Ok(pyjson::indented(&Value::Array(messages.to_vec())))
}

fn read_block(content: &str, is_final: bool) -> Result<Vec<Value>, A2uiError> {
    if !is_final {
        return Err(A2uiError::new(
            ErrorKind::Parse,
            format!("The response ended inside an unclosed {OPEN_TAG} block"),
        ));
    }
    let cleaned = clean_block(content);
    if cleaned.is_empty() {
        return Err(A2uiError::new(
            ErrorKind::Parse,
            "The direct JSON block is empty",
        ));
    }
    match lenient_json::read(cleaned) {
        Ok(Value::Array(wire)) => Ok(wire),
        Ok(single) => Ok(vec![single]),
        Err(error) => Err(A2uiError::new(
            ErrorKind::Parse,
            format!("The direct JSON block is not JSON: {error}"),
        )),
    }
}
