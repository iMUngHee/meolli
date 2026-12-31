//! The sessions that `pager who` lists.

use serde::Deserialize;

/// Whether a session still runs, as far as pager can tell.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Presence {
    #[serde(rename = "available")]
    Live,
    Unknown,
    Gone,
}

/// A client the local session controls can identify.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Client {
    Claude,
    Codex,
    Unknown,
}

/// Whether pager saw an active turn on a loaded thread.
#[derive(Debug, Default, Deserialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Activity {
    Active,
    Idle,
    #[default]
    #[serde(other)]
    Unknown,
}

/// A session as pager lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Session {
    /// Stable across alias changes. Older pager tables omit this column.
    pub id: Option<String>,
    /// Its alias, or its session ID when it has none.
    pub name: String,
    /// The directory it works in.
    pub root: String,
    pub presence: Presence,
    pub client: Client,
    pub activity: Activity,
}

#[derive(Deserialize)]
struct Roster {
    sessions: Vec<Entry>,
}

#[derive(Deserialize)]
struct Entry {
    name: String,
    session: String,
    root: String,
    tool: String,
    #[serde(default)]
    thread: Activity,
    presence: Presence,
}

pub(crate) fn from_json(line: &[u8]) -> Result<Vec<Session>, ()> {
    let roster: Roster = serde_json::from_slice(line).map_err(|_error| ())?;
    roster
        .sessions
        .into_iter()
        .filter(|e| e.tool != "human")
        .map(|entry| {
            if entry.session.is_empty() || entry.name.is_empty() {
                return Err(());
            }
            Ok(Session {
                id: Some(entry.session),
                name: entry.name,
                root: entry.root,
                presence: entry.presence,
                client: match entry.tool.as_str() {
                    "codex" => Client::Codex,
                    "claude" => Client::Claude,
                    _ => Client::Unknown,
                },
                activity: entry.thread,
            })
        })
        .collect()
}

/// Where the columns after NAME start, in characters.
struct Columns {
    tool: usize,
    root: usize,
    host: usize,
    last: usize,
    thread: usize,
}

/// Reads the table line by line.
#[derive(Default)]
pub(crate) struct Table {
    columns: Option<Columns>,
    /// Only notes follow the sessions.
    ended: bool,
    pub(crate) sessions: Vec<Session>,
}

impl Table {
    pub(crate) fn read(&mut self, line: &[u8]) -> Result<(), ()> {
        let line = std::str::from_utf8(line).map_err(|_error| ())?;
        if self.ended {
            return Ok(());
        }
        let Some(columns) = &self.columns else {
            if line.starts_with("no recent ") {
                self.ended = true;
                return Ok(());
            }
            if !line.starts_with("NAME ") {
                return Err(());
            }
            let start = |title: &str| line.find(title).map(|space| space + 1).ok_or(());
            self.columns = Some(Columns {
                tool: start(" TOOL ")?,
                root: start(" ROOT ")?,
                host: start(" HOST ")?,
                last: start(" LAST ")?,
                thread: start(" THREAD")?,
            });
            return Ok(());
        };
        if line.starts_with("peers: ") || line.contains(" older session(s) have unknown presence") {
            self.ended = true;
            return Ok(());
        }
        let characters: Vec<char> = line.chars().collect();
        let cell = |from: usize, to: usize| -> Result<String, ()> {
            let cell: String = characters.get(from..to).ok_or(())?.iter().collect();
            Ok(cell.trim_end().to_owned())
        };
        let tool = cell(columns.tool, columns.root)?;
        // A person's own inbox, which no agent reads.
        if tool == "human" {
            return Ok(());
        }
        let host = match cell(columns.host, columns.last)?.as_str() {
            "live" => Presence::Live,
            "unknown" => Presence::Unknown,
            "gone" => Presence::Gone,
            _ => return Err(()),
        };
        // Codex sessions can share a host, so only their loaded thread shows that one runs.
        let presence = if tool == "codex" {
            match cell(columns.thread, characters.len())?.as_str() {
                "active" | "idle" => Presence::Live,
                _ => Presence::Unknown,
            }
        } else {
            host
        };
        self.sessions.push(Session {
            id: None,
            client: Client::Unknown,
            activity: Activity::Unknown,
            name: cell(0, columns.tool)?,
            root: cell(columns.root, columns.host)?,
            presence,
        });
        Ok(())
    }

    pub(crate) fn complete(&self) -> bool {
        self.ended || self.columns.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(text: &str) -> Result<Vec<Session>, ()> {
        let mut table = Table::default();
        for line in text.lines() {
            table.read(line.as_bytes())?;
        }
        if table.complete() {
            Ok(table.sessions)
        } else {
            Err(())
        }
    }

    #[test]
    fn sessions_keep_their_order_and_state() {
        let table = "\
NAME  TOOL    ROOT             HOST     LAST      THREAD
hita  claude  /work/\u{ac00}\u{b098} \u{b2e4}/x     live     just now  unknown
haki  codex   /work/meolli     unknown  2h ago    idle
fima  codex   /work/config     live     7h ago    unknown
tehe  codex   /work/mu         gone     5h ago    notLoaded
zone  claude  /work/tmp        gone     6h ago    unknown
dang  human   /work/tmp        unknown  just now  unknown
574 older session(s) have unknown presence; use pager who --all or an exact alias.
peers: discord (last relay 24m ago, observed locally)
";
        let session = |name: &str, root: &str, presence| Session {
            id: None,
            client: Client::Unknown,
            activity: Activity::Unknown,
            name: name.into(),
            root: root.into(),
            presence,
        };
        assert_eq!(
            read(table).unwrap(),
            [
                session("hita", "/work/\u{ac00}\u{b098} \u{b2e4}/x", Presence::Live),
                session("haki", "/work/meolli", Presence::Live),
                session("fima", "/work/config", Presence::Unknown),
                session("tehe", "/work/mu", Presence::Unknown),
                session("zone", "/work/tmp", Presence::Gone),
            ]
        );
    }

    #[test]
    fn the_list_of_peers_is_no_session() {
        let table = "\
NAME   TOOL    ROOT       HOST  LAST      THREAD
first  claude  /tmp/proj  live  just now  unknown
peers: discord (no relay seen)
";
        assert_eq!(read(table).unwrap().len(), 1);
    }

    #[test]
    fn an_empty_list_differs_from_an_unknown_format() {
        let empty = "no recent or confirmed available sessions\n574 older session(s) have unknown presence; x\n";
        assert_eq!(read(empty).unwrap(), []);
        for unknown in [
            "",
            "{\"sessions\":[]}\n",
            "NAME  TOOL  ROOT  HOST  LAST  THREAD\nhita  claude  /w  asleep  now  idle\n",
        ] {
            assert_eq!(read(unknown), Err(()), "{unknown}");
        }
    }
}
