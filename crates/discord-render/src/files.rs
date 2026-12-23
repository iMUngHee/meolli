//! References to the files a session attached (`docs/discord/renderer.md`, "Files").
//!
//! A surface names a file as `meolli-file:<id>/<name>`. The rendered body keeps that
//! reference; whoever sends it uploads the bytes and puts Discord's `attachment://` address
//! in its place.

use serde_json::Value;

/// How many files Discord takes in one message.
pub const MAX_FILES: usize = 10;

const SCHEME: &str = "meolli-file:";
const ID_LENGTH: usize = 24;
const MAX_NAME: usize = 100;
/// What Discord takes off the start of a name.
const DROPPED: [char; 2] = ['.', '_'];
/// The name of a file whose own has nothing that Discord keeps.
const UNNAMED: &str = "file";

/// A file copied by `meolli attach`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileRef<'a> {
    id: &'a str,
    name: &'a str,
}

impl<'a> FileRef<'a> {
    /// Reads a reference: 24 lowercase hexadecimal digits, and a name without characters that
    /// Discord would change.
    #[must_use]
    pub fn parse(text: &'a str) -> Option<Self> {
        let (id, name) = text.strip_prefix(SCHEME)?.split_once('/')?;
        let hex = |c: u8| matches!(c, b'0'..=b'9' | b'a'..=b'f');
        let plain = |c: u8| c.is_ascii_alphanumeric() || b"._-".contains(&c);
        (id.len() == ID_LENGTH
            && id.bytes().all(hex)
            && (1..=MAX_NAME).contains(&name.len())
            && !name.starts_with('.')
            && name.bytes().all(plain))
        .then_some(Self { id, name })
    }

    /// The reference to a copied file. Characters of its name that Discord would change are
    /// replaced; the ending stays, because Discord decides by it how to show the file.
    #[must_use]
    pub fn make(id: &str, file_name: &str) -> String {
        let plain: String = file_name
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || "._-".contains(c) {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        format!("{SCHEME}{id}/{}", kept_name(&plain))
    }

    #[must_use]
    pub fn id(&self) -> &'a str {
        self.id
    }

    /// The name to upload it under.
    #[must_use]
    pub fn name(&self) -> String {
        kept_name(self.name)
    }
}

/// What Discord leaves of a name of plain characters, or a name in place of nothing.
fn kept_name(plain: &str) -> String {
    let plain = plain.trim_end_matches('.');
    let end = &plain[plain.len().saturating_sub(MAX_NAME - UNNAMED.len())..];
    let (stem, ending) = end.split_at(end.rfind('.').unwrap_or(end.len()));
    let stem = match stem.trim_start_matches(DROPPED) {
        "" => UNNAMED,
        stem => stem,
    };
    format!("{stem}{ending}")
}

/// The references a rendered body shows, each once, in their order.
#[must_use]
pub fn shown_files(body: &Value) -> Vec<&str> {
    let mut found = Vec::new();
    walk(body, &mut |url| {
        if FileRef::parse(url).is_some() && !found.contains(&url) {
            found.push(url);
        }
    });
    found
}

/// Puts the uploaded file that `name_of` gives for a reference in its place.
pub fn show_uploads(body: &mut Value, name_of: &impl Fn(&str) -> Option<String>) {
    match body {
        Value::Array(items) => items
            .iter_mut()
            .for_each(|item| show_uploads(item, name_of)),
        Value::Object(fields) => {
            for (key, value) in fields {
                if is_media(key)
                    && let Some(url) = value.get("url").and_then(Value::as_str)
                    && FileRef::parse(url).is_some()
                    && let Some(name) = name_of(url)
                {
                    value["url"] = format!("attachment://{name}").into();
                } else {
                    show_uploads(value, name_of);
                }
            }
        }
        _ => {}
    }
}

fn walk<'a>(body: &'a Value, found: &mut impl FnMut(&'a str)) {
    match body {
        Value::Array(items) => items.iter().for_each(|item| walk(item, found)),
        Value::Object(fields) => {
            for (key, value) in fields {
                match value.get("url").and_then(Value::as_str) {
                    Some(url) if is_media(key) => found(url),
                    _ => walk(value, found),
                }
            }
        }
        _ => {}
    }
}

/// Whether a field of a Discord component holds an unfurled media item.
fn is_media(key: &str) -> bool {
    matches!(key, "media" | "file")
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    const ID: &str = "0123456789abcdef01234567";

    #[test]
    fn a_reference_holds_an_id_and_a_plain_name() {
        let made = |name: &str| FileRef::make(ID, name);
        for (file, name) in [
            ("chart.png", "chart.png"),
            ("Q3 report (1).pdf", "Q3_report__1_.pdf"),
            ("보고서.pdf", "file.pdf"),
            ("보고서 1.pdf", "1.pdf"),
            ("보고서", "file"),
            (".hidden", "file.hidden"),
            ("..", "file"),
        ] {
            let text = made(file);
            let reference = FileRef::parse(&text).unwrap();
            assert_eq!((reference.id(), reference.name().as_str()), (ID, name));
        }
        let long = made(&format!(".{}", "보".repeat(300)));
        assert!(FileRef::parse(&long).is_some());
        let long = made(&format!("{}.png", "x".repeat(300)));
        let long = FileRef::parse(&long).unwrap();
        assert!(long.name().len() <= MAX_NAME);
        assert!(long.name().ends_with("x.png"));
        for (written, name) in [("_a.png", "a.png"), ("___.pdf", "file.pdf")] {
            let text = format!("meolli-file:{ID}/{written}");
            assert_eq!(FileRef::parse(&text).unwrap().name(), name);
        }
        for bad in [
            format!("meolli-file:{ID}"),
            format!("meolli-file:{ID}/"),
            format!("meolli-file:{ID}/../token"),
            format!("meolli-file:{ID}/a b"),
            "meolli-file:../token/a.png".into(),
            format!("meolli-file:{}/a.png", ID.to_uppercase()),
            format!("https://example.com/{ID}/a.png"),
        ] {
            assert_eq!(FileRef::parse(&bad), None, "{bad}");
        }
    }

    #[test]
    fn only_media_addresses_are_replaced() {
        let one = FileRef::make(ID, "a.png");
        let body = json!({"components": [
            {"type": 10, "content": one},
            {"type": 13, "file": {"url": one}},
            {"type": 12, "items": [{"media": {"url": one}}, {"media": {"url": "https://example.com/b.png"}}]},
        ]});
        assert_eq!(shown_files(&body), [one.as_str()]);
        let mut sent = body.clone();
        show_uploads(&mut sent, &|_| Some("a.png".into()));
        assert_eq!(sent["components"][0]["content"], json!(one));
        assert_eq!(sent["components"][1]["file"]["url"], "attachment://a.png");
        assert_eq!(
            sent["components"][2]["items"],
            json!([{"media": {"url": "attachment://a.png"}}, {"media": {"url": "https://example.com/b.png"}}])
        );
    }
}
