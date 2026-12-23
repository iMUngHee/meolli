//! Part that a command writes while it runs, for an app in a web view to follow.
//!
//! A stream is a file of JSON lines in the state directory. The first one holds the ID of this
//! run of the stream, every other the milliseconds since it began and a text, or null at the end.

use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, Read as _, Seek as _, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use serde::Deserialize;
use serde_json::{Value, json};

/// What one stream keeps of its lines. The page holds as much.
const MAX_BYTES: u64 = 8 * 1024 * 1024;
/// A longer line is cut.
const MAX_LINE: usize = 4 * 1024;
/// How much one read passes on. It holds every line, whose characters JSON may write as six.
const CHUNK: u64 = 128 * 1024;
const KEPT: Duration = Duration::from_hours(7 * 24);

/// The streams beside a state file, one file for each name.
#[derive(Debug, Clone)]
pub(crate) struct Streams {
    directory: PathBuf,
}

#[derive(Deserialize)]
struct Header {
    id: String,
}

/// The next lines of a stream.
#[derive(Debug, PartialEq)]
pub(crate) struct Part {
    pub(crate) stream: String,
    /// The index of the first line.
    pub(crate) from: u64,
    pub(crate) lines: Vec<Value>,
    pub(crate) ended: bool,
}

/// Follows one stream from its first line.
#[derive(Debug)]
pub(crate) struct Tail {
    file: PathBuf,
    id: Option<String>,
    offset: u64,
    next: u64,
}

impl Streams {
    pub(crate) fn beside(state: &Path) -> Self {
        Self {
            directory: state.with_file_name("streams"),
        }
    }

    /// Writes `input` to a new run of the stream, line by line, and repeats it on `echo`.
    pub(crate) fn write(
        &self,
        name: &str,
        mut input: impl BufRead,
        mut echo: impl Write,
    ) -> io::Result<()> {
        if !is_name(name) {
            return Err(io::Error::other(
                "a stream name has at most 32 lowercase letters, digits and hyphens, and no \
                 hyphen first",
            ));
        }
        fs::create_dir_all(&self.directory)?;
        // An old stream that stays does no harm.
        let _ = self.sweep(SystemTime::now());
        let started = Instant::now();
        let mut draft = tempfile::NamedTempFile::new_in(&self.directory)?;
        let id = meolli_discord::nonce().map_err(io::Error::other)?;
        writeln!(draft, "{}", json!({ "id": id }))?;
        let mut file = draft.persist(self.directory.join(name))?;
        let mut room = MAX_BYTES;
        let mut line = Vec::new();
        loop {
            line.clear();
            if input.read_until(b'\n', &mut line)? == 0 {
                break;
            }
            // The command goes on when nobody reads what it prints.
            let _ = echo.write_all(&line).and_then(|()| echo.flush());
            let record = format!("{}\n", json!([elapsed(started), text(&line)]));
            if let Some(left) = room.checked_sub(record.len() as u64) {
                room = left;
                file.write_all(record.as_bytes())?;
            } else {
                room = 0;
            }
        }
        writeln!(file, "{}", json!([elapsed(started), null]))
    }

    pub(crate) fn follow(&self, name: &str) -> Tail {
        Tail {
            file: self.directory.join(name),
            id: None,
            offset: 0,
            next: 0,
        }
    }

    /// Deletes the streams to which nothing was written for a week.
    fn sweep(&self, now: SystemTime) -> io::Result<()> {
        let streams = match fs::read_dir(&self.directory) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            streams => streams?,
        };
        for stream in streams {
            let stream = stream?;
            let age = now.duration_since(stream.metadata()?.modified()?);
            if age.is_ok_and(|age| age > KEPT) {
                fs::remove_file(stream.path())?;
            }
        }
        Ok(())
    }
}

impl Tail {
    /// Reads from the first line again.
    pub(crate) fn restart(&mut self) {
        self.id = None;
    }

    /// The lines since the last read, if any. Another run of the stream begins at 0 again.
    pub(crate) fn read(&mut self) -> io::Result<Option<Part>> {
        let mut file = match File::open(&self.file) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            file => BufReader::new(file?),
        };
        let mut header = String::new();
        let size = (&mut file).take(CHUNK).read_line(&mut header)?;
        let id = serde_json::from_str::<Header>(&header)?.id;
        if self.id.as_ref() != Some(&id) {
            self.id = Some(id.clone());
            self.offset = size as u64;
            self.next = 0;
        }
        file.seek(SeekFrom::Start(self.offset))?;
        let mut bytes = Vec::new();
        file.take(CHUNK).read_to_end(&mut bytes)?;
        // The last line may not be complete yet.
        let whole = bytes
            .iter()
            .rposition(|byte| *byte == b'\n')
            .map_or(0, |at| at + 1);
        if whole == 0 {
            return Ok(None);
        }
        let mut lines = serde_json::Deserializer::from_slice(&bytes[..whole])
            .into_iter::<Value>()
            .collect::<Result<Vec<_>, _>>()?;
        let ended = lines.pop_if(|line| line[1].is_null()).is_some();
        let from = self.next;
        self.offset += whole as u64;
        self.next += lines.len() as u64;
        Ok(Some(Part {
            stream: id,
            from,
            lines,
            ended,
        }))
    }
}

/// The names that the catalog allows as well.
fn is_name(name: &str) -> bool {
    name.len() <= 32
        && name.starts_with(|c: char| c.is_ascii_lowercase() || c.is_ascii_digit())
        && name
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
}

fn elapsed(started: Instant) -> u64 {
    u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX)
}

fn text(line: &[u8]) -> String {
    let line = String::from_utf8_lossy(line);
    let line = line.trim_end_matches(['\n', '\r']);
    if line.len() <= MAX_LINE {
        return line.to_owned();
    }
    format!("{}…", &line[..line.floor_char_boundary(MAX_LINE)])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(lines: &Part) -> Vec<&str> {
        lines.lines.iter().map(|l| l[1].as_str().unwrap()).collect()
    }

    #[test]
    fn a_stream_is_followed_line_by_line_and_repeated() {
        let dir = tempfile::tempdir().unwrap();
        let streams = Streams::beside(&dir.path().join("state"));
        let mut tail = streams.follow("run");
        assert_eq!(tail.read().unwrap(), None, "nobody wrote yet");
        let mut echo = Vec::new();
        let input = "one\r\ntwo\n\nlast".as_bytes();
        streams.write("run", input, &mut echo).unwrap();
        assert_eq!(echo, input);
        let lines = tail.read().unwrap().unwrap();
        assert_eq!(texts(&lines), ["one", "two", "", "last"]);
        assert_eq!((lines.from, lines.ended), (0, true));
        assert_eq!(tail.read().unwrap(), None);
        streams
            .write("run", "again\n".as_bytes(), &mut echo)
            .unwrap();
        let again = tail.read().unwrap().unwrap();
        assert_eq!((texts(&again), again.from), (vec!["again"], 0));
        assert_ne!(again.stream, lines.stream);
    }

    #[test]
    fn half_a_line_waits_for_its_end() {
        let dir = tempfile::tempdir().unwrap();
        let streams = Streams::beside(&dir.path().join("state"));
        fs::create_dir(&streams.directory).unwrap();
        let file = streams.directory.join("run");
        let begun = "{\"id\":\"a\"}\n[1,\"one\"]\n[2,\"tw";
        fs::write(&file, begun).unwrap();
        let mut tail = streams.follow("run");
        assert_eq!(texts(&tail.read().unwrap().unwrap()), ["one"]);
        assert_eq!(tail.read().unwrap(), None);
        fs::write(&file, format!("{begun}o\"]\n")).unwrap();
        let lines = tail.read().unwrap().unwrap();
        assert_eq!(
            (texts(&lines), lines.from, lines.ended),
            (vec!["two"], 1, false)
        );
    }

    #[test]
    fn long_lines_and_long_streams_are_cut_and_still_end() {
        let dir = tempfile::tempdir().unwrap();
        let streams = Streams::beside(&dir.path().join("state"));
        // Control characters take the most room in JSON.
        let line = format!("{}\n", "\u{1}".repeat(MAX_LINE + 5));
        let input = line.repeat(400);
        streams.write("run", input.as_bytes(), io::sink()).unwrap();
        let size = fs::metadata(streams.directory.join("run")).unwrap().len();
        assert!(size <= MAX_BYTES + 100, "{size}");
        let mut tail = streams.follow("run");
        let mut count = 0;
        let mut ended = false;
        while let Some(lines) = tail.read().unwrap() {
            assert_eq!(lines.from, count);
            count += lines.lines.len() as u64;
            ended = lines.ended;
        }
        assert!(ended);
        assert!(count > 300, "{count}");
    }

    #[test]
    fn only_plain_names_are_taken() {
        let dir = tempfile::tempdir().unwrap();
        let streams = Streams::beside(&dir.path().join("state"));
        for name in ["", "../run", "-run", "Run", "a/b", &"a".repeat(33)] {
            streams.write(name, io::empty(), io::sink()).unwrap_err();
        }
        streams.write("run-2", io::empty(), io::sink()).unwrap();
        streams.sweep(SystemTime::now()).unwrap();
        assert!(streams.directory.join("run-2").exists());
        streams
            .sweep(SystemTime::now() + KEPT + Duration::from_mins(1))
            .unwrap();
        assert!(!streams.directory.join("run-2").exists());
    }
}
