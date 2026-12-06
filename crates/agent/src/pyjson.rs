//! JSON text as Python's `json.dumps` writes it, which the reference SDK uses for every
//! schema and example it shows a model: compact with `separators=(",", ":")`, or indented by
//! two spaces, and with its default `ensure_ascii` escaping. Numbers use `serde_json`'s
//! formatting, which equals Python's for integers.

use std::fmt::Write as _;

use serde_json::Value;

/// `json.dumps(value, separators=(",", ":"))`.
pub(crate) fn compact(value: &Value) -> String {
    let mut out = String::new();
    write(value, None, 0, &mut out);
    out
}

/// `json.dumps(value, indent=2)`.
pub(crate) fn indented(value: &Value) -> String {
    let mut out = String::new();
    write(value, Some(2), 0, &mut out);
    out
}

fn write(value: &Value, indent: Option<usize>, depth: usize, out: &mut String) {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Value::Number(n) => out.push_str(&n.to_string()),
        Value::String(s) => string(s, out),
        Value::Array(items) => {
            if items.is_empty() {
                out.push_str("[]");
                return;
            }
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                separator(i, indent, depth + 1, out);
                write(item, indent, depth + 1, out);
            }
            close(indent, depth, out);
            out.push(']');
        }
        Value::Object(fields) => {
            if fields.is_empty() {
                out.push_str("{}");
                return;
            }
            out.push('{');
            for (i, (key, field)) in fields.iter().enumerate() {
                separator(i, indent, depth + 1, out);
                string(key, out);
                out.push_str(if indent.is_some() { ": " } else { ":" });
                write(field, indent, depth + 1, out);
            }
            close(indent, depth, out);
            out.push('}');
        }
    }
}

fn separator(index: usize, indent: Option<usize>, depth: usize, out: &mut String) {
    if index > 0 {
        out.push(',');
    }
    if let Some(width) = indent {
        out.push('\n');
        out.push_str(&" ".repeat(width * depth));
    }
}

fn close(indent: Option<usize>, depth: usize, out: &mut String) {
    if let Some(width) = indent {
        out.push('\n');
        out.push_str(&" ".repeat(width * depth));
    }
}

/// A string literal with `ensure_ascii`: every character outside printable ASCII becomes
/// `\uXXXX` (a surrogate pair above U+FFFF), except the short escapes Python uses.
fn string(text: &str, out: &mut String) {
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            ' '..='~' => out.push(c),
            _ => {
                let mut units = [0u16; 2];
                for unit in c.encode_utf16(&mut units) {
                    let _ = write!(out, "\\u{unit:04x}");
                }
            }
        }
    }
    out.push('"');
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn compact_and_indented_text_follow_python() {
        let value = json!({"a": [1, {"b": "x"}], "e": [], "o": {}, "t": true, "n": null});
        assert_eq!(
            compact(&value),
            r#"{"a":[1,{"b":"x"}],"e":[],"o":{},"t":true,"n":null}"#
        );
        assert_eq!(
            indented(&json!({"a": [1, 2], "b": {}})),
            "{\n  \"a\": [\n    1,\n    2\n  ],\n  \"b\": {}\n}"
        );
    }

    #[test]
    fn strings_are_escaped_as_ascii() {
        assert_eq!(
            compact(&json!("é\u{7f}\u{1}\"\\\n😀")),
            r#""\u00e9\u007f\u0001\"\\\n\ud83d\ude00""#
        );
        assert_eq!(compact(&json!("\r\t\u{8}\u{c}")), r#""\r\t\b\f""#);
        assert_eq!(compact(&json!("\r\t\u{8}\u{c}")), r#""\r\t\b\f""#);
    }
}
