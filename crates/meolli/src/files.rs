//! The files that sessions attach, copied into the state directory.
//!
//! Pager carries only the address of a copy. The service looks a copy up by the ID in that
//! address, so mail cannot name any other file of the machine.

mod message;

use std::collections::BTreeSet;
use std::error::Error;
use std::fs;
use std::io::{self, Read as _};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use meolli_a2ui::{A2uiError, ErrorKind};
use meolli_agent::ResponsePart;
use meolli_discord::Upload;
use meolli_discord_render::FileRef;
use serde_json::Value;

pub(crate) use message::{HeldFiles, Version, show_held};

/// What Discord takes for each file in a server without boosts.
const MAX_BYTES: u64 = 20 * 1024 * 1024;
/// What the web view's Worker takes for an app.
const MAX_APP: u64 = 1024 * 1024;
/// How long a copy is kept at least. One that a surface refers to stays longer.
const KEPT: Duration = Duration::from_hours(7 * 24);

/// The copies beside a state file: a directory for each, named by its ID, with the file in it
/// under its own name.
#[derive(Debug, Clone)]
pub(crate) struct Files {
    directory: PathBuf,
}

impl Files {
    pub(crate) fn beside(state: &Path) -> Self {
        Self {
            directory: state.with_file_name("files"),
        }
    }

    /// Copies a file and returns the address under which a surface can show it.
    pub(crate) fn attach(&self, file: &Path) -> Result<String, Box<dyn Error>> {
        let problem = |what: &str| format!("{} {what}", file.display());
        let unreadable = |error| problem(&format!("cannot be read: {error}"));
        // Opening a pipe would wait for its other end.
        let about = fs::metadata(file).map_err(unreadable)?;
        let name = file.file_name().filter(|_| about.is_file());
        let name = name.ok_or_else(|| problem("is not a file"))?;
        if about.len() == 0 {
            return Err(problem("is empty").into());
        }
        let source = fs::File::open(file).map_err(unreadable)?;
        let id = meolli_discord::nonce()?;
        let place = self.directory.join(&id);
        fs::create_dir_all(&place)?;
        let copied = fs::File::create_new(place.join(name))
            .and_then(|mut copy| io::copy(&mut source.take(MAX_BYTES + 1), &mut copy));
        match copied {
            Ok(size) if size <= MAX_BYTES => Ok(FileRef::make(&id, &name.to_string_lossy())),
            outcome => {
                fs::remove_dir_all(&place)?;
                outcome?;
                Err(problem("is larger than the 20 MiB that Discord takes").into())
            }
        }
    }

    /// Refuses a body that shows a file nobody attached here.
    pub(crate) fn check(&self, parts: &[ResponsePart<'_>]) -> Result<(), A2uiError> {
        for part in parts {
            let ResponsePart::Payload(payload) = part else {
                continue;
            };
            for message in payload.messages() {
                let body = message.as_object().into_iter().flatten();
                for (_, body) in body.filter(|(_, body)| body.is_object()) {
                    let surface = body["surfaceId"].as_str().unwrap_or_default();
                    let mut missing = None;
                    each_text(body, "", &mut |path, text| {
                        if FileRef::parse(text).is_some_and(|file| self.copy(file).is_none()) {
                            missing.get_or_insert_with(|| path.to_owned());
                        }
                    });
                    if let Some(path) = missing {
                        let problem = "There is no attached file under this address on this \
                            machine. Run meolli attach <file> and use the address it prints";
                        return Err(A2uiError::new(ErrorKind::Validation, problem)
                            .with_surface(surface)
                            .with_path(path));
                    }
                }
            }
        }
        Ok(())
    }

    /// The copy behind an address, to go up under `name`.
    fn upload(&self, file: FileRef<'_>, name: String) -> Upload {
        // Without a copy the upload fails and names the file.
        let path = self
            .copy(file)
            .unwrap_or_else(|| self.directory.join(file.id()));
        let own = path.file_name().map(|own| own.to_string_lossy());
        let own = own.filter(|own| *own != name && own != file.id());
        // Discord shows a title with the ending of the name behind it.
        let ending = name.rfind('.').map_or("", |at| &name[at..]);
        Upload {
            title: own.map(|own| own.strip_suffix(ending).unwrap_or(&own).to_owned()),
            name,
            path,
        }
    }

    /// The document of a web view's app, or why it cannot be shown.
    pub(crate) fn app(&self, address: &str) -> Result<String, &'static str> {
        const GONE: &str = "Its file is no longer on the computer.";
        let path = FileRef::parse(address).and_then(|file| self.copy(file));
        let mut document = Vec::new();
        fs::File::open(path.ok_or(GONE)?)
            .and_then(|file| file.take(MAX_APP + 1).read_to_end(&mut document))
            .map_err(|_error| GONE)?;
        if document.len() as u64 > MAX_APP {
            return Err("Its file is larger than 1 MiB.");
        }
        String::from_utf8(document).map_err(|_error| "Its file is not UTF-8 text.")
    }

    fn copy(&self, file: FileRef<'_>) -> Option<PathBuf> {
        let mut copies = fs::read_dir(self.directory.join(file.id())).ok()?;
        Some(copies.next()?.ok()?.path())
    }

    /// Deletes the old copies whose ID is not among `used`.
    pub(crate) fn sweep(&self, used: &BTreeSet<String>, now: SystemTime) -> io::Result<()> {
        let copies = match fs::read_dir(&self.directory) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            copies => copies?,
        };
        for copy in copies {
            let copy = copy?;
            let about = copy.metadata()?;
            let age = now.duration_since(about.modified()?);
            if about.is_dir()
                && age.is_ok_and(|age| age > KEPT)
                && !used.contains(copy.file_name().to_string_lossy().as_ref())
            {
                fs::remove_dir_all(copy.path())?;
            }
        }
        Ok(())
    }
}

/// The addresses of attached files anywhere in a value.
pub(crate) fn addresses(value: &Value) -> BTreeSet<String> {
    let mut found = BTreeSet::new();
    each_text(value, "", &mut |_, text| {
        if FileRef::parse(text).is_some() {
            found.insert(text.to_owned());
        }
    });
    found
}

/// Visits every text in a value with the JSON Pointer to it.
fn each_text(value: &Value, path: &str, visit: &mut impl FnMut(&str, &str)) {
    match value {
        Value::String(text) => visit(path, text),
        Value::Array(items) => {
            for (index, item) in items.iter().enumerate() {
                each_text(item, &format!("{path}/{index}"), visit);
            }
        }
        Value::Object(fields) => {
            for (key, field) in fields {
                let key = key.replace('~', "~0").replace('/', "~1");
                each_text(field, &format!("{path}/{key}"), visit);
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn files_of_one_message_never_share_a_name() {
        let dir = tempfile::tempdir().unwrap();
        let files = Files::beside(&dir.path().join("state"));
        let attach = |name: &str| {
            let file = dir.path().join(name);
            fs::write(&file, name).unwrap();
            files.attach(&file).unwrap()
        };
        let last = attach("a.txt");
        let id = FileRef::parse(&last).unwrap().id();
        let shown = ["a.txt", &format!("{id}-a.txt"), "2-a.txt", "a.txt"];
        let shown = shown.map(attach);
        let body = shown.iter().chain([&last]);
        let body: Vec<_> = body
            .map(|url| json!({"type":13,"file":{"url":url}}))
            .collect();
        let sent = Version::first(&files, &json!({"components": body}));
        let names: BTreeSet<_> = sent.files.added.iter().map(|file| &file.name).collect();
        assert_eq!(names.len(), 5, "{names:?}");
        let again = sent.files.added.last().unwrap();
        assert_eq!(again.title.as_deref(), Some("a"), "Discord adds the ending");
        let korean = attach("보고서 v1.2.pdf");
        let shown = json!({"components": [{"type":13,"file":{"url":korean}}]});
        let sent = Version::first(&files, &shown);
        let [file] = sent.files.added.as_slice() else {
            panic!("one file goes up");
        };
        assert_eq!(file.name, "v1.2.pdf");
        assert_eq!(file.title.as_deref(), Some("보고서 v1.2"));
    }

    #[test]
    fn an_app_is_a_text_of_at_most_a_mebibyte() {
        let dir = tempfile::tempdir().unwrap();
        let files = Files::beside(&dir.path().join("state"));
        let app = |content: &[u8]| {
            let file = dir.path().join("app.html");
            fs::write(&file, content).unwrap();
            files.app(&files.attach(&file).unwrap())
        };
        assert_eq!(app(b"<p>").unwrap(), "<p>");
        app(&vec![b'a'; 1024 * 1024]).unwrap();
        app(&vec![b'a'; 1024 * 1024 + 1]).unwrap_err();
        app(&[0xff, 0xfe]).unwrap_err();
        files
            .app("meolli-file:0123456789abcdef01234567/app.html")
            .unwrap_err();
    }

    #[test]
    fn only_old_copies_that_nothing_shows_are_deleted() {
        let dir = tempfile::tempdir().unwrap();
        let files = Files::beside(&dir.path().join("state"));
        files.sweep(&BTreeSet::new(), SystemTime::now()).unwrap();
        let file = dir.path().join("a.txt");
        fs::write(&file, "a").unwrap();
        let [shown, unused] = [(); 2].map(|()| files.attach(&file).unwrap());
        let copy = |address: &str| files.copy(FileRef::parse(address).unwrap());
        fs::write(files.directory.join("stray"), "not a copy").unwrap();
        let used = BTreeSet::from([FileRef::parse(&shown).unwrap().id().to_owned()]);
        let days = |days: u64| SystemTime::now() + Duration::from_hours(24 * days);
        files.sweep(&used, days(6)).unwrap();
        assert!(copy(&unused).is_some());
        files.sweep(&used, days(8)).unwrap();
        assert!(copy(&shown).is_some());
        assert!(copy(&unused).is_none());
        assert!(files.directory.join("stray").exists());
        assert!(file.exists());
    }
}
