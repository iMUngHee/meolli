//! Local status and stop requests from the configured Discord owner.

#[cfg(unix)]
mod codex;

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use meolli_discord::{DiscordClient, Snowflake};
use meolli_relay::{Activity, Client, Pager, Presence, Session};
use meolli_store::{Notice, Record, Room, Store};
use serde::Deserialize;

use super::relay::{eligible, is_alias};
use super::{Result, now_ms};

const USAGE: &str = "Use !status or !stop @name with one session name.";
const UNCONFIRMED: &str = "Stop not confirmed. Check !status before trying again.";

/// The relay forwards only an ordinary message or an explicit cooperative stop.
pub(super) enum Delivery {
    Ordinary,
    Handled,
    RequestStop(String, Notice),
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Agent {
    session_id: String,
    status: String,
}

fn bounded<T>(work: impl Future<Output = Option<T>>) -> Option<T> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .ok()?
        .block_on(async {
            tokio::time::timeout(Duration::from_secs(3), work)
                .await
                .ok()
                .flatten()
        })
}

async fn agents(program: &Path) -> Option<Vec<Agent>> {
    let output = tokio::process::Command::new(program)
        .args(["agents", "--json"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .output()
        .await
        .ok()?;
    if !output.status.success() {
        return None;
    }
    serde_json::from_slice(&output.stdout).ok()
}

fn status(sessions: &[Session], program: &Path) -> String {
    if sessions.is_empty() {
        return "No live sessions here.".into();
    }
    let claude = if sessions
        .iter()
        .any(|session| session.client == Client::Claude)
    {
        bounded(agents(program)).unwrap_or_default()
    } else {
        vec![]
    };
    let mut lines = vec!["Write @name and a task, or !stop @name to request a stop.".into()];
    for session in sessions.iter().take(20) {
        let state = match session.client {
            Client::Codex => match session.activity {
                Activity::Active => "Codex · working",
                Activity::Idle => "Codex · idle",
                Activity::Unknown => "Codex · available",
            },
            Client::Claude => match claude
                .iter()
                .find(|a| Some(&a.session_id) == session.id.as_ref())
                .map(|a| a.status.as_str())
            {
                Some("busy") => "Claude · working",
                Some("idle") => "Claude · idle",
                Some("waiting") => "Claude · waiting",
                _ => "Claude · available",
            },
            Client::Unknown => "available",
        };
        lines.push(format!("`@{}` · {state}", session.name));
    }
    if sessions.len() > 20 {
        lines.push(format!("{} more live sessions.", sessions.len() - 20));
    }
    lines.join("\n")
}

fn fresh(sent: i64, now: i64) -> bool {
    (0..60_000).contains(&(now - sent))
}

fn displayable(name: &str) -> bool {
    is_alias(name)
        && name.len() <= 48
        && name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c))
}

fn visible(
    store: &Store,
    room: Option<&Room>,
    queued: &Record,
    pager: &Pager,
) -> Result<Vec<Session>> {
    let mut sessions = pager.sessions()?;
    sessions.retain(|s| s.presence == Presence::Live && displayable(&s.name));
    sessions.sort_by(|a, b| a.name.cmp(&b.name));
    let members = room.map(|r| eligible(store, r, queued)).transpose()?;
    let mut visible = vec![];
    for group in sessions.chunk_by(|a, b| a.name == b.name) {
        let [session] = group else { continue };
        if let (Some(room), Some(members)) = (room, &members) {
            if room.closed || !members.contains(&session.name) {
                continue;
            }
            if let Some(id) = store.member_session(&room.place, &session.name)?
                && session.id.as_ref() != Some(&id)
            {
                continue;
            }
        }
        visible.push(session.clone());
    }
    Ok(visible)
}

#[derive(Default)]
pub(super) struct Clients {
    pub(super) claude: PathBuf,
    #[cfg(unix)]
    pub(super) socket: Option<PathBuf>,
}

impl Clients {
    pub(super) fn installed() -> Self {
        Self {
            claude: "claude".into(),
            #[cfg(unix)]
            socket: codex::socket_path(),
        }
    }

    pub(super) fn handle(
        &self,
        store: &mut Store,
        discord: &DiscordClient,
        pager: &Pager,
        queued: &Record,
        room: Option<&Room>,
        address: Snowflake,
    ) -> Result<Delivery> {
        let text = queued.body["text"].as_str().unwrap_or_default().trim();
        let mut words = text.split_whitespace();
        let command = words.next();
        if !matches!(command, Some("!status" | "!stop")) || !queued.body["to"].is_null() {
            return Ok(Delivery::Ordinary);
        }
        let notice = |text: String| Notice {
            origin: format!("control:{}", queued.origin),
            place: address.to_string(),
            text,
        };
        let reply = |store: &mut Store, message: String| -> Result<Delivery> {
            store.refuse_record(&queued.origin, &notice(message))?;
            Ok(Delivery::Handled)
        };
        if !discord
            .dm_owner()
            .is_some_and(|owner| queued.body["author_id"] == owner.to_string())
        {
            return reply(
                store,
                "Session controls are only available to the owner.".into(),
            );
        }
        if queued.body["attachments"]
            .as_array()
            .is_some_and(|files| !files.is_empty())
        {
            return reply(store, USAGE.into());
        }
        let sent = i64::try_from(queued.origin.parse::<Snowflake>()?.timestamp_ms())?;
        let sessions = visible(store, room, queued, pager)?;
        let name = words.next();
        if command == Some("!status") && name.is_none() {
            return reply(store, status(&sessions, &self.claude));
        }
        let Some(target) = name.and_then(|word| word.strip_prefix('@')) else {
            return reply(store, USAGE.into());
        };
        if command != Some("!stop") || words.next().is_some() {
            return reply(store, USAGE.into());
        }
        let Some(session) = sessions.iter().find(|s| s.name == target) else {
            return reply(store, "No such live session here. Check !status.".into());
        };
        if !fresh(sent, now_ms()?) {
            return reply(store, "That stop request is stale. Check !status.".into());
        }
        if let Some(room) = room
            && store.member_session(&room.place, target)?.is_none()
        {
            return reply(store, "This room saved only the alias. DM the bot, check !status and send !stop @name there.".into());
        }
        if session.client == Client::Claude {
            return Ok(Delivery::RequestStop(
                target.to_owned(),
                notice(format!(
                    "{target} · Stop queued for Claude to read. This does not interrupt a running tool."
                )),
            ));
        }
        if session.client != Client::Codex || session.activity != Activity::Active {
            return reply(
                store,
                "No confirmed active turn to interrupt. Check !status.".into(),
            );
        }
        // Settle the incoming record first. Recovery must never retry a stop against a later turn.
        store.refuse_record(
            &queued.origin,
            &notice(format!("{target} · Checking the current turn.")),
        )?;
        let result = self.interrupt(session, sent).unwrap_or(UNCONFIRMED);
        store.post_notice(&Notice {
            origin: format!("stop:{}", queued.origin),
            place: address.to_string(),
            text: format!("{target} · {result}"),
        })?;
        Ok(Delivery::Handled)
    }

    #[cfg(unix)]
    fn interrupt(&self, session: &Session, sent: i64) -> Option<&'static str> {
        bounded(codex::interrupt(
            self.socket.clone()?,
            session.id.as_deref()?,
            sent,
        ))
    }

    #[cfg(not(unix))]
    fn interrupt(&self, _session: &Session, _sent: i64) -> Option<&'static str> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::{displayable, fresh};

    #[test]
    fn stop_requests_expire_and_cannot_be_dated_in_the_future() {
        assert!(fresh(1, 60_000));
        assert!(!fresh(0, 60_000));
        assert!(!fresh(60_001, 60_000));
    }

    #[test]
    fn status_omits_identifiers_paths_and_discord_markup() {
        assert!(displayable("helper-2"));
        for name in [
            "",
            "91e6079f-b987-4888-b30a-b3189852122c",
            "/work",
            "<@123>",
            "a\nb",
            "`text`",
        ] {
            assert!(!displayable(name));
        }
    }
}
