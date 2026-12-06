//! Binds a Direct JSON prompt and its parsers to the same catalogs.

use meolli_a2ui::{A2uiError, Catalog};
use serde_json::Value;

use crate::{DirectJsonParser, prompt_snippet};

/// The catalogs and examples to use for a Direct JSON conversation.
#[derive(Debug)]
pub struct DirectJsonFormat<'a> {
    catalogs: &'a [Catalog],
    examples: &'a [Value],
    allowed_messages: Option<&'a [String]>,
}

impl<'a> DirectJsonFormat<'a> {
    /// Uses already configured catalogs and optional restrictions for the prompt schema.
    #[must_use]
    pub fn new(
        catalogs: &'a [Catalog],
        examples: &'a [Value],
        allowed_messages: Option<&'a [String]>,
    ) -> Self {
        Self {
            catalogs,
            examples,
            allowed_messages,
        }
    }

    /// Generates the rules, catalogs and validated examples for the Direct JSON prompt.
    ///
    /// # Errors
    ///
    /// Returns a catalog or example error from [`prompt_snippet`].
    pub fn prompt(&self) -> Result<String, A2uiError> {
        prompt_snippet(self.catalogs, self.examples, self.allowed_messages)
    }

    /// Creates an independent parser using these catalogs.
    #[must_use]
    pub fn create_parser(&self) -> DirectJsonParser<'a> {
        DirectJsonParser::new(self.catalogs)
    }
}
