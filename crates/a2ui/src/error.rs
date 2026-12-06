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
    /// A dynamic value that cannot be evaluated, such as a function call, which meolli
    /// validates but does not run, or a malformed binding in an action.
    Expression,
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
            Self::Expression => "ExpressionError",
        }
    }
}

/// One finding inside an error: where it is, what kind it is and what went wrong.
///
/// Codes follow the reference SDKs: `missing_field`, `type_mismatch`, `invalid_value`,
/// `unknown_field` for schema findings, and the canonical codes such as `UNALLOWED_PARENT`
/// for structural ones.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ErrorDetail {
    /// A JSON Pointer to the offending value.
    pub path: String,
    /// The finding's code.
    pub code: String,
    /// A human-readable description.
    pub message: String,
    /// The surface the finding is about, when there is one.
    pub surface_id: Option<String>,
}

/// An error raised by the A2UI core.
///
/// Besides its kind and message it may carry what the protocol's outbound `error` message
/// reports: a canonical code, the surface, a JSON Pointer path, the function call, and
/// details.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct A2uiError(Box<Inner>);

/// The fields of an [`A2uiError`], boxed so a `Result` carrying one stays small.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Inner {
    kind: ErrorKind,
    message: String,
    code: Option<&'static str>,
    surface_id: Option<String>,
    path: Option<String>,
    function_call_id: Option<String>,
    details: Vec<ErrorDetail>,
}

impl A2uiError {
    /// An error of `kind` with a message for the agent or the operator.
    #[must_use]
    pub fn new(kind: ErrorKind, message: impl Into<String>) -> Self {
        Self(Box::new(Inner {
            kind,
            message: message.into(),
            code: None,
            surface_id: None,
            path: None,
            function_call_id: None,
            details: Vec::new(),
        }))
    }

    /// The same error with a canonical code other than its kind's default.
    #[must_use]
    pub fn with_code(mut self, code: &'static str) -> Self {
        self.0.code = Some(code);
        self
    }

    /// The same error about `surface_id`, unless it already names a surface.
    #[must_use]
    pub fn with_surface(mut self, surface_id: &str) -> Self {
        if self.0.surface_id.is_none() {
            self.0.surface_id = Some(surface_id.to_owned());
        }
        for detail in &mut self.0.details {
            detail
                .surface_id
                .get_or_insert_with(|| surface_id.to_owned());
        }
        self
    }

    /// The same error about `surface_id` alone: its surface replaced and any function call
    /// dropped, as a refusal of that surface reports it.
    #[must_use]
    pub fn for_surface(mut self, surface_id: &str) -> Self {
        self.0.surface_id = Some(surface_id.to_owned());
        self.0.function_call_id = None;
        for detail in &mut self.0.details {
            detail.surface_id = Some(surface_id.to_owned());
        }
        self
    }

    /// The same error at the JSON Pointer `path`.
    #[must_use]
    pub fn with_path(mut self, path: impl Into<String>) -> Self {
        self.0.path = Some(path.into());
        self
    }

    /// The same error with `prefix` prepended to its path; details keep their own paths.
    #[must_use]
    pub fn within(mut self, prefix: &str) -> Self {
        self.0.path = Some(format!("{prefix}{}", self.0.path.as_deref().unwrap_or("")));
        self
    }

    /// The same error with `prefix` prepended to its details' paths only.
    #[must_use]
    pub fn with_detail_prefix(mut self, prefix: &str) -> Self {
        for detail in &mut self.0.details {
            detail.path = format!("{prefix}{}", detail.path);
        }
        self
    }

    /// The same error about the function call `id`.
    #[must_use]
    pub fn with_function_call(mut self, id: &str) -> Self {
        self.0.function_call_id = Some(id.to_owned());
        self
    }

    /// The same error with `details` added.
    #[must_use]
    pub fn with_details(mut self, details: impl IntoIterator<Item = ErrorDetail>) -> Self {
        self.0.details.extend(details);
        self
    }

    /// The error's category.
    #[must_use]
    pub fn kind(&self) -> ErrorKind {
        self.0.kind
    }

    /// The human-readable message.
    #[must_use]
    pub fn message(&self) -> &str {
        &self.0.message
    }

    /// The canonical code the protocol's outbound `error` message carries.
    #[must_use]
    pub fn code(&self) -> &'static str {
        self.0.code.unwrap_or(match self.0.kind {
            ErrorKind::Parse | ErrorKind::Validation => "VALIDATION_FAILED",
            ErrorKind::Integrity => "INTEGRITY_ERROR",
            ErrorKind::Recursion => "RECURSION_LIMIT_EXCEEDED",
            ErrorKind::Catalog => "CATALOG_NOT_FOUND",
            ErrorKind::Data => "DATA_ERROR",
            ErrorKind::State => "STATE_ERROR",
            ErrorKind::Expression => "EXPRESSION_ERROR",
        })
    }

    /// The surface the error is about.
    #[must_use]
    pub fn surface_id(&self) -> Option<&str> {
        self.0.surface_id.as_deref()
    }

    /// A JSON Pointer to the offending value.
    #[must_use]
    pub fn path(&self) -> Option<&str> {
        self.0.path.as_deref()
    }

    /// The function call the error is about.
    #[must_use]
    pub fn function_call_id(&self) -> Option<&str> {
        self.0.function_call_id.as_deref()
    }

    /// The individual findings.
    #[must_use]
    pub fn details(&self) -> &[ErrorDetail] {
        &self.0.details
    }

    /// Whether this is a validation error, including its integrity and recursion kinds.
    #[must_use]
    pub fn is_validation(&self) -> bool {
        matches!(
            self.0.kind,
            ErrorKind::Validation | ErrorKind::Integrity | ErrorKind::Recursion
        )
    }
}

impl fmt::Display for A2uiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.0.kind.category(), self.0.message)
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
