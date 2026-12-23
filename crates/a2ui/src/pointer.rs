//! JSON Pointers (RFC 6901) as A2UI uses them, with its relative-path extension.

use crate::{A2uiError, ErrorKind};

/// Path segments the data model refuses in every language, so a payload that pollutes an
/// object prototype in one SDK is rejected everywhere.
const FORBIDDEN_SEGMENTS: [&str; 3] = ["__proto__", "constructor", "prototype"];

/// An absolute JSON Pointer split into unescaped reference tokens.
///
/// `/` and the empty string both name the document root, and extra slashes mean nothing:
/// `//a//b/` is `/a/b` (`a2ui_protocol.md`, "Path normalization"). Parsing rejects a pointer that
/// does not start with `/`, an escape other than `~0` or `~1`, and any of the forbidden
/// segments `__proto__`, `constructor` and `prototype`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pointer {
    segments: Vec<String>,
}

impl Pointer {
    /// Parses an absolute pointer.
    ///
    /// # Errors
    ///
    /// A [`ErrorKind::Data`] error for a relative or malformed pointer or a forbidden segment.
    pub fn parse(path: &str) -> Result<Self, A2uiError> {
        if !path.is_empty() && !path.starts_with('/') {
            return Err(A2uiError::new(
                ErrorKind::Data,
                format!("Invalid JSON Pointer '{path}': an absolute pointer starts with '/'"),
            ));
        }
        let segments = tokens(path)
            .map(|raw| unescape(raw, path))
            .collect::<Result<Vec<_>, _>>()?;
        if let Some(bad) = segments
            .iter()
            .find(|s| FORBIDDEN_SEGMENTS.contains(&s.as_str()))
        {
            return Err(A2uiError::new(
                ErrorKind::Data,
                format!("Forbidden path segment '{bad}' in '{path}'"),
            ));
        }
        Ok(Self { segments })
    }

    /// The unescaped reference tokens, empty for the root.
    #[must_use]
    pub fn segments(&self) -> &[String] {
        &self.segments
    }
}

/// The tokens of `path` as written, without the empty ones that extra slashes make.
fn tokens(path: &str) -> impl Iterator<Item = &str> {
    path.split('/').filter(|token| !token.is_empty())
}

fn unescape(raw: &str, path: &str) -> Result<String, A2uiError> {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars();
    while let Some(c) = chars.next() {
        if c != '~' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('0') => out.push('~'),
            Some('1') => out.push('/'),
            _ => {
                return Err(A2uiError::new(
                    ErrorKind::Data,
                    format!("Invalid JSON Pointer '{path}': '~' must be followed by '0' or '1'"),
                ));
            }
        }
    }
    Ok(out)
}

/// Resolves `path` against the scope `context` and returns an absolute pointer.
///
/// An absolute `path` (starting with `/`) ignores the context. `""` and `"."` name the
/// context itself. Any other relative path is appended to the context, so `name` in
/// `/user` is `/user/name`. Pointers to the same place come back as the same string.
#[must_use]
pub fn resolve(path: &str, context: &str) -> String {
    let (context, path) = match path {
        "." => (context, ""),
        _ if path.starts_with('/') => ("", path),
        _ => (context, path),
    };
    let tokens: Vec<_> = tokens(context).chain(tokens(path)).collect();
    format!("/{}", tokens.join("/"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn segments(p: &str) -> Vec<String> {
        Pointer::parse(p).unwrap().segments().to_vec()
    }

    #[test]
    fn root_has_no_segments() {
        assert_eq!(segments("/"), Vec::<String>::new());
        assert_eq!(segments(""), Vec::<String>::new());
    }

    #[test]
    fn unescapes_tilde_one_before_tilde_zero() {
        assert_eq!(segments("/a~1b"), ["a/b"]);
        assert_eq!(segments("/a~0b"), ["a~b"]);
        assert_eq!(segments("/a~01b"), ["a~1b"]);
        assert_eq!(segments("/a~0b~1c"), ["a~b/c"]);
    }

    #[test]
    fn extra_slashes_name_the_same_place() {
        assert_eq!(segments("//a///b//"), ["a", "b"]);
        assert_eq!(segments("/a/"), ["a"]);
        assert_eq!(segments("///"), Vec::<String>::new());
        assert_eq!(resolve("//a///b//", "/user"), "/a/b");
        assert_eq!(resolve("a//b/", "/user//x/"), "/user/x/a/b");
        assert_eq!(resolve("//", "/user"), "/");
    }

    #[test]
    fn rejects_relative_bad_escape_and_forbidden_segments() {
        for p in [
            "a/b",
            "/a~2",
            "/a~",
            "/__proto__/x",
            "/x/constructor",
            "/prototype",
        ] {
            assert_eq!(
                Pointer::parse(p).unwrap_err().kind(),
                ErrorKind::Data,
                "{p}"
            );
        }
        assert!(
            Pointer::parse("/__proto__")
                .unwrap_err()
                .message()
                .contains("Forbidden path segment")
        );
    }

    #[test]
    fn resolves_relative_paths_against_the_context() {
        assert_eq!(resolve("name", "/user"), "/user/name");
        assert_eq!(resolve("address/city", "/user"), "/user/address/city");
        assert_eq!(resolve("/list/0", "/user"), "/list/0");
        assert_eq!(resolve("user/name", "/"), "/user/name");
        assert_eq!(resolve("foo", "/bar/"), "/bar/foo");
        assert_eq!(resolve("", "/user/"), "/user");
        assert_eq!(resolve(".", "/user"), "/user");
        assert_eq!(resolve("", "/"), "/");
        assert_eq!(resolve(".", "/"), "/");
    }
}
