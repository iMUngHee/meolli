//! Read only existing titles and clocks. Activity never comes from message content.
use std::collections::HashMap;
use std::io::{BufRead, BufReader};
use std::path::Path;

use meolli_relay::{Activity, Client, Session};
use serde::Deserialize;

use super::gaebu::{Board, read};
use super::{Clients, Wait, bounded};
use crate::runtime::relay::project;

/// A Claude session. One without a process has no status, and one in the terminal no state.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Agent {
    pub(super) session_id: Option<String>,
    status: Option<String>,
    state: Option<String>,
    waiting_for: Option<String>,
    name: Option<String>,
}

impl Agent {
    /// What it waits for a person to do. A dialog is one that the person opened there.
    pub(super) fn waits_for(&self) -> Option<Wait> {
        match (self.status.as_deref(), self.waiting_for.as_deref()) {
            (Some("waiting"), Some("dialog open")) => None,
            (Some("waiting"), Some("permission prompt" | "sandbox request" | "worker request")) => {
                Some(Wait::Permission)
            }
            (Some("waiting"), _) => Some(Wait::Answer),
            _ => (self.state.as_deref() == Some("blocked")).then_some(Wait::Answer),
        }
    }
}

pub(super) async fn agents(claude: &Path) -> Option<Vec<Agent>> {
    read(claude, "agents", &[]).await
}

fn assignments(board: Board) -> HashMap<String, String> {
    let mut names = HashMap::new();
    for team in board.teams {
        let Some(schedule) = team.schedule else {
            continue;
        };
        let members: HashMap<_, _> = team
            .bus
            .into_iter()
            .flat_map(|unit| unit.members)
            .filter(|m| m.binding == "bound")
            .filter_map(|m| Some((m.id, m.alias?)))
            .collect();
        for item in schedule.items {
            if let Some(d) = item.dispatches.last()
                && d.status == "accepted"
                && let Some(alias) = members.get(&d.assignee.id)
            {
                names.insert(alias.clone(), item.title);
            }
        }
    }
    names
}

#[derive(Deserialize)]
struct Entry {
    id: String,
    thread_name: String,
}

fn index(home: &Path) -> Option<HashMap<String, String>> {
    let file = std::fs::File::open(home.join("session_index.jsonl")).ok()?;
    Some(
        BufReader::new(file)
            .lines()
            .map_while(std::result::Result::ok)
            .filter_map(|line| serde_json::from_str::<Entry>(&line).ok())
            .map(|entry| (entry.id, entry.thread_name))
            .collect(),
    )
}

#[derive(Default)]
pub(super) struct Details {
    tasks: HashMap<String, String>,
    claude: Vec<Agent>,
    titles: HashMap<String, String>,
    starts: HashMap<String, i64>,
}

impl Details {
    pub(super) fn load(clients: &Clients, sessions: &[Session]) -> Self {
        let has_claude = sessions.iter().any(|s| s.client == Client::Claude);
        let mut result = bounded(async {
            let (board, agents, starts) = tokio::join!(
                read(&clients.gaebu, "board", &[]),
                async {
                    if has_claude {
                        agents(&clients.claude).await
                    } else {
                        None
                    }
                },
                turn_starts(clients, sessions)
            );
            Some(Self {
                tasks: board.map_or_default(assignments),
                claude: agents.unwrap_or_default(),
                starts: starts.unwrap_or_default(),
                titles: HashMap::new(),
            })
        })
        .unwrap_or_default();
        result.titles = clients
            .codex_home
            .as_deref()
            .and_then(index)
            .unwrap_or_default();
        result
    }

    pub(super) fn entry<'a>(&self, session: &'a Session) -> EntryView<'a> {
        let id = session.id.as_deref().unwrap_or_default();
        let (state, title, start) = match session.client {
            Client::Codex => {
                let state = match session.activity {
                    Activity::Active => State::Working,
                    Activity::Idle => State::Idle,
                    Activity::Unknown => State::Available,
                };
                (state, self.titles.get(id), self.starts.get(id).copied())
            }
            Client::Claude => {
                let agent = self
                    .claude
                    .iter()
                    .find(|a| a.session_id.as_deref() == Some(id));
                let state = match agent.and_then(|a| a.status.as_deref()) {
                    Some("busy") => State::Working,
                    Some("waiting") => State::Waiting,
                    Some("idle") => State::Idle,
                    _ => State::Available,
                };
                (state, agent.and_then(|a| a.name.as_ref()), None)
            }
            Client::Unknown => (State::Available, None, None),
        };
        let task = self
            .tasks
            .get(&session.name)
            .or(title)
            .filter(|t| *t != &session.name)
            .and_then(|t| label(t, 72));
        EntryView {
            session,
            state,
            task,
            folder: label(project(&session.root), 24),
            start,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum State {
    Working,
    Waiting,
    Available,
    Idle,
}

pub(super) struct EntryView<'a> {
    pub session: &'a Session,
    pub state: State,
    pub task: Option<String>,
    pub folder: Option<String>,
    pub start: Option<i64>,
}

#[cfg(unix)]
async fn turn_starts(clients: &Clients, sessions: &[Session]) -> Option<HashMap<String, i64>> {
    let threads: Vec<_> = sessions
        .iter()
        .filter(|s| s.client == Client::Codex && s.activity == Activity::Active)
        .filter_map(|s| s.id.as_deref())
        .collect();
    if threads.is_empty() {
        return None;
    }
    super::codex::starts(clients.socket.as_deref()?, &threads).await
}

#[cfg(not(unix))]
fn turn_starts(_: &Clients, _: &[Session]) -> impl Future<Output = Option<HashMap<String, i64>>> {
    std::future::ready(None)
}

// Metadata can contain pasted commands, links, mentions or opaque identifiers.
fn label(text: &str, limit: usize) -> Option<String> {
    let text = text.trim();
    let lower = text.to_ascii_lowercase();
    if text.is_empty()
        || text.chars().any(char::is_control)
        || text.contains([
            '@', '<', '>', '`', '$', '|', ';', '=', '/', '\\', '&', '[', ']',
        ])
        || [
            "bearer ", "token", "password", "secret", "api key", "api_key", "sk-", "ghp_", " --",
            "://",
        ]
        .iter()
        .any(|word| lower.contains(word))
        || [
            "git ", "npm ", "cargo ", "python ", "curl ", "sudo ", "bash ", "sh ", "node ", "rm ",
        ]
        .iter()
        .any(|word| lower.starts_with(word))
        || text
            .split(|c: char| !c.is_ascii_alphanumeric() && c != '_' && c != '-')
            .any(|word| word.len() >= 24)
    {
        return None;
    }
    let mut line: String = text.chars().take(limit).collect();
    if line.len() < text.len() {
        line.push('…');
    }
    Some(line.replace(['*', '~'], ""))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_prompt_but_a_dialog_of_the_person_waits() {
        for (agent, wait) in [
            (
                r#"{"status":"waiting","waitingFor":"permission prompt"}"#,
                Some(Wait::Permission),
            ),
            (
                r#"{"status":"waiting","waitingFor":"sandbox request"}"#,
                Some(Wait::Permission),
            ),
            (
                r#"{"status":"waiting","waitingFor":"worker request"}"#,
                Some(Wait::Permission),
            ),
            (
                r#"{"status":"waiting","waitingFor":"input needed"}"#,
                Some(Wait::Answer),
            ),
            (r#"{"status":"waiting","waitingFor":"dialog open"}"#, None),
            (r#"{"status":"idle","state":"blocked"}"#, Some(Wait::Answer)),
            (r#"{"status":"idle","state":"done"}"#, None),
            (r#"{"status":"busy"}"#, None),
        ] {
            let parsed: Agent = serde_json::from_str(agent).unwrap();
            assert_eq!(parsed.waits_for(), wait, "{agent}");
        }
    }

    #[test]
    fn labels_do_not_repeat_commands_paths_or_mentions() {
        assert_eq!(label("Review the preview", 6).as_deref(), Some("Review…"));
        for text in [
            "git status",
            "hello\nworld",
            "@everyone",
            "/private/file",
            "token: value",
            "a0123456789012345678901234567",
        ] {
            assert_eq!(label(text, 10), None);
        }
    }
}
