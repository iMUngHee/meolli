//! Which files a message holds, and what a new version of it uploads.

use std::collections::{BTreeMap, BTreeSet};

use meolli_discord::{Attachments, Receipt, Snowflake};
use meolli_discord_render::{FileRef, MAX_FILES, show_uploads, shown_files};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::Files;

/// A file that a message holds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Held {
    id: Snowflake,
    /// Its name in the message.
    name: String,
}

/// The files of a message, each by its address.
pub(crate) type HeldFiles = BTreeMap<String, Held>;

/// A version of a message, ready to be sent.
#[derive(Debug)]
pub(crate) struct Version {
    pub(crate) body: Value,
    pub(crate) files: Attachments,
    kept: HeldFiles,
    /// The name in the message of each file that goes up, by address.
    added: BTreeMap<String, String>,
}

impl Version {
    /// The first version of a message.
    pub(crate) fn first(files: &Files, rendered: &Value) -> Self {
        Self::new(files, rendered, &HeldFiles::new(), &BTreeSet::new())
    }

    /// Uploads what `rendered` shows and the message does not hold. Of the files it holds,
    /// those in `wanted` stay although they are not shown, as far as there is room.
    pub(crate) fn new(
        files: &Files,
        rendered: &Value,
        held: &HeldFiles,
        wanted: &BTreeSet<String>,
    ) -> Self {
        let shown = shown_files(rendered);
        let is_shown = |address: &String| shown.contains(&address.as_str());
        let room = MAX_FILES.saturating_sub(shown.len());
        let hidden = held
            .iter()
            .filter(|(address, _)| wanted.contains(*address) && !is_shown(address));
        let kept: HeldFiles = held
            .iter()
            .filter(|(address, _)| is_shown(address))
            .chain(hidden.take(room))
            .map(|(address, file)| (address.clone(), file.clone()))
            .collect();
        let mut files_after = Attachments {
            kept: kept
                .values()
                .map(|file| (file.name.clone(), file.id))
                .collect(),
            added: Vec::new(),
        };
        let mut added = BTreeMap::new();
        for address in &shown {
            let Some(file) = FileRef::parse(address).filter(|_| !kept.contains_key(*address))
            else {
                continue;
            };
            let taken = |name: &String| {
                files_after.kept.contains_key(name) || added.values().any(|other| other == name)
            };
            let mut name = file.name().to_owned();
            let mut number = 2;
            while taken(&name) {
                name = format!("{number}-{}", file.name());
                number += 1;
            }
            files_after.added.push(files.upload(file, name.clone()));
            added.insert((*address).to_owned(), name);
        }
        let mut body = rendered.clone();
        show_uploads(&mut body, &|address| {
            let held = kept.get(address).map(|file| &file.name);
            held.or_else(|| added.get(address)).cloned()
        });
        Self {
            body,
            files: files_after,
            kept,
            added,
        }
    }

    /// Whether sending it adds or removes files.
    pub(crate) fn changes(&self, held: &HeldFiles) -> bool {
        !self.added.is_empty() || self.kept.len() != held.len()
    }

    /// What the message holds after Discord took this version. An upload that the answer does
    /// not name goes up again with the next version.
    pub(crate) fn held(&self, sent: &Receipt) -> HeldFiles {
        let added = self.added.iter().filter_map(|(address, name)| {
            let held = Held {
                id: *sent.files.get(name)?,
                name: name.clone(),
            };
            Some((address.clone(), held))
        });
        added.chain(self.kept.clone()).collect()
    }
}

/// Shows the files a message holds in an answer that cannot upload any. False when one is
/// missing.
pub(crate) fn show_held(body: &mut Value, held: &HeldFiles) -> bool {
    show_uploads(body, &|address| {
        held.get(address).map(|file| file.name.clone())
    });
    shown_files(body).is_empty()
}
