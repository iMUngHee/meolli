//! Repairs the whole-document JSON input spellings accepted by the A2UI agent SDK.

use std::fmt::Write as _;

use serde_json::Value;

pub(crate) fn read(source: &str) -> Result<Value, String> {
    let first = decode(source);
    if first.is_ok() || !source.contains(['“', '”', '‘', '’']) {
        return first;
    }
    decode(&source.replace(['“', '”'], "\"").replace(['‘', '’'], "'"))
}

fn decode(source: &str) -> Result<Value, String> {
    let mut json = Normalizer {
        rest: source,
        output: String::with_capacity(source.len()),
    };
    json.value("", false, 0)?;
    if json.next().is_some() {
        return Err("unexpected text after the JSON value".to_owned());
    }
    serde_json::from_str(&json.output).map_err(|e| e.to_string())
}

struct Normalizer<'a> {
    rest: &'a str,
    output: String,
}

impl Normalizer<'_> {
    fn next(&mut self) -> Option<char> {
        self.rest = self.rest.trim_start_matches([' ', '\t', '\n', '\r']);
        self.rest.chars().next()
    }

    fn take(&mut self, expected: char) -> bool {
        if self.next() == Some(expected) {
            self.rest = &self.rest[expected.len_utf8()..];
            self.output.push(expected);
            true
        } else {
            false
        }
    }

    fn value(&mut self, key: &str, data: bool, depth: usize) -> Result<(), String> {
        if depth >= 128 {
            return Err("JSON exceeds the decoding depth limit".to_owned());
        }
        match self.next() {
            Some('{') => self.object(key, data, depth + 1),
            Some('[') => self.array(key == "children" && !data, data, depth + 1),
            Some('"') => {
                let identity = matches!(
                    key,
                    "id" | "component"
                        | "child"
                        | "surfaceId"
                        | "catalogId"
                        | "@catalogId"
                        | "componentId"
                );
                self.string(identity && !data)
            }
            Some(_) => self.literal(),
            None => Err("unexpected end of JSON".to_owned()),
        }
    }

    fn object(&mut self, parent: &str, data: bool, depth: usize) -> Result<(), String> {
        self.take('{');
        if self.take('}') {
            return Ok(());
        }
        loop {
            if self.next() != Some('"') {
                return Err("expected a JSON object key".to_owned());
            }
            let start = self.output.len();
            self.string(!data)?;
            let key: String =
                serde_json::from_str(&self.output[start..]).map_err(|error| error.to_string())?;
            if !self.take(':') {
                return Err(format!("expected ':' after JSON key {key:?}"));
            }
            let preserved = matches!(
                (parent, key.as_str()),
                ("updateDataModel", "value") | ("createSurface", "dataModel")
            );
            self.value(&key, data || preserved, depth)?;
            if self.close_or_comma('}')? {
                return Ok(());
            }
        }
    }

    fn array(&mut self, strip_item_lines: bool, data: bool, depth: usize) -> Result<(), String> {
        self.take('[');
        if self.take(']') {
            return Ok(());
        }
        loop {
            if strip_item_lines && self.next() == Some('"') {
                self.string(true)?;
            } else {
                self.value("", data, depth)?;
            }
            if self.close_or_comma(']')? {
                return Ok(());
            }
        }
    }

    fn close_or_comma(&mut self, close: char) -> Result<bool, String> {
        if self.take(close) {
            return Ok(true);
        }
        if !self.take(',') {
            return Err(format!("expected ',' or '{close}'"));
        }
        if self.next() == Some(close) {
            self.output.pop();
            self.take(close);
            return Ok(true);
        }
        Ok(false)
    }

    fn string(&mut self, strip_lines: bool) -> Result<(), String> {
        self.take('"');
        let mut escaped = false;
        for (at, character) in self.rest.char_indices() {
            if escaped {
                self.output.push(character);
                escaped = false;
                continue;
            }
            match character {
                '"' => {
                    self.output.push('"');
                    self.rest = &self.rest[at + 1..];
                    return Ok(());
                }
                '\\' => {
                    self.output.push(character);
                    escaped = true;
                }
                '\r' | '\n' if strip_lines => {}
                control if control < '\u{20}' => {
                    write!(&mut self.output, "\\u{:04x}", u32::from(control))
                        .expect("writing to a String cannot fail");
                }
                other => self.output.push(other),
            }
        }
        Err("unterminated JSON string".to_owned())
    }

    fn literal(&mut self) -> Result<(), String> {
        let end = self
            .rest
            .find([' ', '\t', '\n', '\r', ',', ']', '}', ':', '[', '{', '"'])
            .unwrap_or(self.rest.len());
        if end == 0 {
            return Err("expected a JSON value".to_owned());
        }
        let (literal, rest) = self.rest.split_at(end);
        self.rest = rest;
        let digits = literal.strip_prefix('-').unwrap_or(literal);
        if digits.bytes().all(|b| b.is_ascii_digit())
            && !digits.is_empty()
            && if literal.starts_with('-') {
                literal.parse::<i64>().is_err()
            } else {
                literal.parse::<u64>().is_err()
            }
        {
            return Err(format!("number {literal:?} is out of range"));
        }
        self.output
            .push_str(if literal == "-0" { "0" } else { literal });
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::read;

    #[test]
    fn newline_repairs_use_decoded_keys_and_keep_escaped_newlines() {
        let input = "{\"update\\u0044ataModel\":{\"surfaceId\":\"s\r\n1\",\"value\":{\"literal\nkey\":\"a\r\nb\"}},\"i\nd\":\"escaped\\nline\",\"children\":[\"a\nb\"]}";
        assert_eq!(
            read(input).unwrap(),
            json!({
                "updateDataModel": {"surfaceId": "s1", "value": {"literal\nkey": "a\r\nb"}},
                "id": "escaped\nline", "children": ["ab"]
            })
        );
    }

    #[test]
    fn trailing_commas_need_a_preceding_value() {
        assert_eq!(read("[{\"x\":[1,],},]").unwrap(), json!([{"x": [1]}]));
        for invalid in [
            "[,]",
            "{,}",
            "[1,,]",
            "{\"x\":,}",
            "[1 2]",
            "[1e400]",
            "[18446744073709551616]",
        ] {
            assert!(read(invalid).is_err(), "{invalid}");
        }
    }
    #[test]
    fn array_strings_keep_line_breaks_outside_component_child_lists() {
        let input = r#"{
            "words": ["first
second"],
            "createSurface": {"dataModel": {"children": ["first
second"]}}
        }"#;
        assert_eq!(
            read(input).unwrap(),
            json!({
                "words": ["first\nsecond"],
                "createSurface": {"dataModel": {"children": ["first\nsecond"]}}
            })
        );
    }

    #[test]
    fn normalization_bounds_nesting_before_decoding() {
        for (open, close) in [("[", "]"), ("{\"x\":", "}")] {
            let input = format!("{}null{}", open.repeat(128), close.repeat(128));
            assert_eq!(
                read(&input).unwrap_err(),
                "JSON exceeds the decoding depth limit"
            );
        }
    }
}
