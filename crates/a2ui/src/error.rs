use std::fmt;

/// The category of an [`A2uiError`], following the A2UI exception hierarchy.
///
/// Integrity and recursion errors are kinds of validation error: [`A2uiError::is_validation`]
/// is true for all three, as the blueprint defines them as subclasses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorKind {
    /// Malformed JSON or an envelope that cannot be read.
    Parse,
    /// Valid syntax that breaks a schema or a structural rule.
    Validation,
    /// A surface lifecycle fault: duplicate surface, unknown surface, dangling reference.
    Integrity,
    /// A component graph cycle or nesting past the depth limit.
    Recursion,
    /// A catalog that cannot be loaded or resolved.
    Catalog,
    /// An invalid JSON Pointer or a write the data model refuses.
    Data,
    /// An operation on an object that can no longer be used.
    State,
}

impl ErrorKind {
    /// The category name the A2UI conformance suites use for this kind.
    #[must_use]
    pub fn category(self) -> &'static str {
        match self {
            Self::Parse => "ParseError",
            Self::Validation => "ValidationError",
            Self::Integrity => "IntegrityError",
            Self::Recursion => "RecursionError",
            Self::Catalog => "CatalogError",
            Self::Data => "DataError",
            Self::State => "StateError",
        }
    }
}

/// An error raised by the A2UI core.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct A2uiError {
    kind: ErrorKind,
    message: String,
}

impl A2uiError {
    /// An error of `kind` with a message for the agent or the operator.
    #[must_use]
    pub fn new(kind: ErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
        }
    }

    /// The error's category.
    #[must_use]
    pub fn kind(&self) -> ErrorKind {
        self.kind
    }

    /// The human-readable message.
    #[must_use]
    pub fn message(&self) -> &str {
        &self.message
    }

    /// Whether this is a validation error, including its integrity and recursion kinds.
    #[must_use]
    pub fn is_validation(&self) -> bool {
        matches!(
            self.kind,
            ErrorKind::Validation | ErrorKind::Integrity | ErrorKind::Recursion
        )
    }
}

impl fmt::Display for A2uiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.kind.category(), self.message)
    }
}

impl std::error::Error for A2uiError {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn integrity_and_recursion_are_validation_errors() {
        for kind in [
            ErrorKind::Validation,
            ErrorKind::Integrity,
            ErrorKind::Recursion,
        ] {
            assert!(A2uiError::new(kind, "x").is_validation(), "{kind:?}");
        }
        for kind in [
            ErrorKind::Parse,
            ErrorKind::Catalog,
            ErrorKind::Data,
            ErrorKind::State,
        ] {
            assert!(!A2uiError::new(kind, "x").is_validation(), "{kind:?}");
        }
    }

    #[test]
    fn display_names_the_category() {
        let e = A2uiError::new(ErrorKind::Data, "Forbidden path segment");
        assert_eq!(e.to_string(), "DataError: Forbidden path segment");
    }
}
