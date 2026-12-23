//! The files that go up with a message and those it already holds.

#[cfg(test)]
mod tests;

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Duration;

use reqwest::blocking::RequestBuilder;
use reqwest::blocking::multipart::{Form, Part};
use serde_json::{Map, Value, json};

use crate::{Error, Snowflake};

/// The slowest upload that is still waited for.
const BYTES_PER_SECOND: u64 = 128 * 1024;

/// A file to send with a message.
#[derive(Debug, Clone)]
pub struct Upload {
    /// Its name in the message, where components show it as `attachment://<name>`.
    pub name: String,
    /// The name people read when it differs from that. Discord adds the ending of `name`.
    pub title: Option<String>,
    /// Where its bytes are.
    pub path: PathBuf,
}

/// All files of a message after it is sent or edited.
#[derive(Debug, Clone, Default)]
pub struct Attachments {
    /// Those it already holds and keeps, each ID by its name. The rest of what it holds goes.
    pub kept: BTreeMap<String, Snowflake>,
    pub added: Vec<Upload>,
}

/// A message body, with its files when they are to be set.
#[derive(Debug, Clone, Copy)]
pub struct Outgoing<'a> {
    pub(crate) body: &'a Value,
    pub(crate) files: Option<&'a Attachments>,
}

impl<'a> From<&'a Value> for Outgoing<'a> {
    fn from(body: &'a Value) -> Self {
        Self { body, files: None }
    }
}

impl<'a> From<(&'a Value, &'a Attachments)> for Outgoing<'a> {
    fn from((body, files): (&'a Value, &'a Attachments)) -> Self {
        Self {
            body,
            files: Some(files),
        }
    }
}

impl Attachments {
    /// What the body says about them. A new file has its number among the uploads as its ID.
    /// Without the name of a kept file, no component of the body could show it.
    pub(crate) fn listed(&self) -> Value {
        let kept = self.kept.iter();
        let kept = kept.map(|(name, id)| json!({"id":id,"filename":name}));
        let added = self.added.iter().enumerate().map(|(number, upload)| {
            let mut entry = json!({"id":number,"filename":upload.name});
            if let Some(title) = &upload.title {
                entry["title"] = json!(title);
            }
            entry
        });
        kept.chain(added).collect()
    }

    /// Puts the body and the new files in the request, and gives them the time they need.
    pub(crate) fn upload(
        &self,
        request: RequestBuilder,
        body: &Value,
        base: Duration,
    ) -> Result<RequestBuilder, Error> {
        let json = Part::text(body.to_string())
            .mime_str("application/json")
            .map_err(|_source| Error::Transport)?;
        let mut form = Form::new().part("payload_json", json);
        let mut size = 0;
        for (number, upload) in self.added.iter().enumerate() {
            let unreadable = |_source| Error::Unreadable(upload.name.clone());
            size += std::fs::metadata(&upload.path).map_err(unreadable)?.len();
            let part = Part::file(&upload.path).map_err(unreadable)?;
            form = form.part(
                format!("files[{number}]"),
                part.file_name(upload.name.clone()),
            );
        }
        Ok(request
            .timeout(base + Duration::from_secs(size / BYTES_PER_SECOND))
            .multipart(form))
    }
}

/// Names the files that components show the way an edit has to.
pub(crate) fn name_held(value: &mut Value) {
    match value {
        Value::Array(items) => items.iter_mut().for_each(name_held),
        Value::Object(fields) => {
            if let Some((name, _)) = held(fields) {
                let address = format!("attachment://{name}");
                fields.clear();
                fields.insert("url".into(), address.into());
            } else {
                fields.values_mut().for_each(name_held);
            }
        }
        _ => {}
    }
}

/// The name and ID of the message's own file in an unfurled media item.
fn held(item: &Map<String, Value>) -> Option<(&str, Snowflake)> {
    let id = item.get("attachment_id")?.as_str()?.parse().ok()?;
    let path = item.get("url")?.as_str()?.split(['?', '#']).next()?;
    Some((path.rsplit('/').next()?, id))
}

/// The files that the components of a message show, each ID by its name. Discord does not tell
/// of the others that the message holds.
pub(crate) fn shown(components: &[Value]) -> BTreeMap<String, Snowflake> {
    let mut found = BTreeMap::new();
    for component in components {
        collect(component, &mut found);
    }
    found
}

fn collect(value: &Value, found: &mut BTreeMap<String, Snowflake>) {
    match value {
        Value::Array(items) => items.iter().for_each(|item| collect(item, found)),
        Value::Object(fields) => {
            if let Some((name, id)) = held(fields) {
                found.insert(name.to_owned(), id);
            }
            fields.values().for_each(|field| collect(field, found));
        }
        _ => {}
    }
}
