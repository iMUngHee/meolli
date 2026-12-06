//! Error matching for the agent cases: the reference maps each category to an exception
//! class and matches the message as a regular expression.

use meolli_a2ui::{A2uiError, ErrorKind};
use meolli_conformance::{Outcome, known_keys, message_matches};
use serde_json::Value;

fn category_matches(error: &A2uiError, category: &str) -> Result<bool, String> {
    Ok(match category {
        "ValidationError" => error.is_validation(),
        "CatalogError" => error.kind() == ErrorKind::Catalog,
        "ParseError" => error.kind() == ErrorKind::Parse,
        other => return Err(format!("unknown error category '{other}'")),
    })
}

/// Checks that `result` failed as `spec` (`{category, message?}`) says.
pub fn expect_error(result: Result<(), A2uiError>, spec: &Value, name: &str) -> Outcome {
    known_keys(spec, &["category", "message"], "expect_error key", name)?;
    let category = spec["category"]
        .as_str()
        .ok_or("category must be a string")?;
    let error = match result {
        Ok(()) => return Err(format!("expected a {category}, got success")),
        Err(error) => error,
    };
    if !category_matches(&error, category)? {
        return Err(format!(
            "expected a {category}, got {:?}: {error}",
            error.kind()
        ));
    }
    if let Some(message) = spec.get("message").and_then(Value::as_str)
        && !message_matches(error.message(), message)
    {
        return Err(format!(
            "message {:?} does not match {message:?}",
            error.message()
        ));
    }
    Ok(())
}
