//! Read only existing titles and clocks. Activity never comes from message content.
use std::collections::HashMap;
use std::io::{BufRead, BufReader};
use std::path::Path;
use std::process::Stdio;

use meolli_relay::{Activity, Client, Session};
use serde::{Deserialize, de::DeserializeOwned};

use super::{Clients, bounded};
use crate::runtime::relay::project;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Agent {
    session_id: String,
    status: String,
    name: Option<String>,
    started_at: Option<i64>,
}

#[derive(Deserialize)]
struct Board {
    teams: Vec<Team>,
}
#[derive(Deserialize)]
struct Team {
    bus: Vec<Unit>,
    schedule: Option<Schedule>,
}
#[derive(Deserialize)]
struct Unit {
    members: Vec<Member>,
}
#[derive(Deserialize)]
struct Member {
    id: String,
    alias: Option<String>,
    binding: String,
}
#[derive(Deserialize)]
struct Schedule {
    items: Vec<Item>,
}
#[derive(Deserialize)]
struct Item {
    title: String,
    dispatches: Vec<Dispatch>,
}
#[derive(Deserialize)]
struct Dispatch {
    status: String,
    assignee: Assignee,
}
#[derive(Deserialize)]
struct Assignee {
    id: String,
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

async fn read<T: DeserializeOwned>(path: &Path, command: &str) -> Option<T> {
    let output = tokio::process::Command::new(path)
        .args([command, "--json"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .output()
        .await
        .ok()?;
    output
        .status
        .success()
        .then(|| serde_json::from_slice(&output.stdout).ok())?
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
                read(&clients.gaebu, "board"),
                async {
                    if has_claude {
                        read(&clients.claude, "agents").await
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

    pub(super) fn describe(&self, session: &Session) -> String {
        let id = session.id.as_deref().unwrap_or_default();
        let (state, title, start, clock) = match session.client {
            Client::Codex => {
                let state = match session.activity {
                    Activity::Active => "Codex · working",
                    Activity::Idle => "Codex · idle",
                    Activity::Unknown => "Codex · available",
                };
                (
                    state,
                    self.titles.get(id),
                    self.starts.get(id).copied(),
                    "Turn",
                )
            }
            Client::Claude => {
                let agent = self.claude.iter().find(|a| a.session_id == id);
                let state = match agent.map(|a| a.status.as_str()) {
                    Some("busy") => "Claude · working",
                    Some("idle") => "Claude · idle",
                    Some("waiting") => "Claude · waiting",
                    _ => "Claude · available",
                };
                (
                    state,
                    agent.and_then(|a| a.name.as_ref()),
                    agent.and_then(|a| a.started_at).map(|ms| ms / 1000),
                    "Session",
                )
            }
            Client::Unknown => ("available", None, None, "Session"),
        };
        let task = self
            .tasks
            .get(&session.name)
            .or(title)
            .filter(|t| *t != &session.name)
            .and_then(|t| label(t, 120))
            .unwrap_or_else(|| "No task title".into());
        let folder = label(project(&session.root), 42).unwrap_or_else(|| "Unknown folder".into());
        let note = start.filter(|t| *t > 0).map_or_else(
            || match session.client {
                Client::Claude => "Stop request only".into(),
                Client::Codex if session.activity == Activity::Active => {
                    "Turn time unavailable".into()
                }
                _ => "No active turn".into(),
            },
            |t| format!("{clock} started <t:{t}:R>"),
        );
        format!(
            "`@{}` · {state}\n**{folder}** · {task}\n-# {note}",
            session.name
        )
    }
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
async fn turn_starts(_: &Clients, _: &[Session]) -> Option<HashMap<String, i64>> {
    None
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
