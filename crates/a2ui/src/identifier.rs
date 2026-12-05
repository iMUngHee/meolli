//! Unicode identifiers (UAX #31 default identifier syntax), as A2UI v1.0 requires for
//! component, property, function and argument names and extension keys.

/// Whether `name` is a UAX #31 identifier: an `XID_Start` character or `_`, followed by
/// `XID_Continue` characters, scanned by code point.
#[must_use]
pub fn is_identifier(name: &str) -> bool {
    let mut chars = name.chars();
    chars
        .next()
        .is_some_and(|c| c == '_' || unicode_ident::is_xid_start(c))
        && chars.all(unicode_ident::is_xid_continue)
}

#[cfg(test)]
mod tests {
    use super::is_identifier;

    #[test]
    fn accepts_unicode_identifiers() {
        for name in [
            "Text",
            "_private",
            "format_text_1",
            "Component_ℓ",
            "ünïcode",
            "名前",
            "a\u{301}",
        ] {
            assert!(is_identifier(name), "{name}");
        }
    }

    #[test]
    fn rejects_non_identifiers() {
        for name in [
            "",
            "1st",
            "My-Component",
            "has space",
            "Component–Name",
            "prop—name",
            "func֊name",
            "@index",
            "x!",
        ] {
            assert!(!is_identifier(name), "{name}");
        }
    }
}
