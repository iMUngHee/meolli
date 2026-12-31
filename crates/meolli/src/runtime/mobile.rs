//! Local status, board and stop requests from the configured Discord owner.

pub(super) mod board;
pub(super) mod cards;
#[cfg(unix)]
mod codex;
mod details;
mod gaebu;
mod list;
mod waiting;

use std::path::PathBuf;

use std::time::Duration;

use meolli_discord::{DiscordClient, Snowflake};
use meolli_relay::{Activity, Client, Pager, Presence, Session};
use meolli_store::{Notice, Record, Room, Store};

use super::relay::{eligible, is_alias};
use super::surface::Surfaces;
use super::{Result, now_ms};

use super::words::Language;

enum StopOutcome {
    #[cfg(unix)]
    NoMatch,
    #[cfg(unix)]
    Interrupted,
    #[cfg(unix)]
    Sent,
    Unconfirmed,
}

impl StopOutcome {
    fn message(self, l: Language) -> &'static str {
        match self {
            #[cfg(unix)]
            Self::NoMatch => l.pick(
                "일치하는 작업이 없어 중지하지 않았습니다.",
                "No matching active turn. Nothing interrupted.",
            ),
            #[cfg(unix)]
            Self::Interrupted => l.pick(
                "현재 작업을 중지했습니다. 이미 시작한 명령은 계속 실행될 수 있습니다.",
                "Turn interrupted. Commands already started can keep running.",
            ),
            #[cfg(unix)]
            Self::Sent => l.pick(
                "중지 신호를 보냈습니다. !status로 확인하세요.",
                "Interrupt sent. Check !status for the current state.",
            ),
            Self::Unconfirmed => l.pick(
                "중지 여부를 확인하지 못했습니다. 다시 시도하기 전에 !status로 확인하세요.",
                "Stop not confirmed. Check !status before trying again.",
            ),
        }
    }
}

/// What a session stands still for until a person acts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Wait {
    Answer,
    Permission,
    /// The answer to an approval card, by its place and message.
    Card(Snowflake, Snowflake),
}

/// The relay forwards only an ordinary message or an explicit cooperative stop.
pub(super) enum Delivery {
    Ordinary,
    Handled,
    RequestStop(String, Notice),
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

#[derive(Clone, Default)]
pub(super) struct Clients {
    pub(super) claude: PathBuf,
    pub(super) gaebu: PathBuf,
    /// How long one `gaebu` waits for a change of the board.
    pub(super) board_wait: Duration,
    /// How often the board looks for sessions that wait.
    pub(super) look_pause: Duration,
    pub(super) codex_home: Option<PathBuf>,
    #[cfg(unix)]
    pub(super) socket: Option<PathBuf>,
}

impl Clients {
    pub(super) fn installed() -> Self {
        Self {
            claude: "claude".into(),
            gaebu: "gaebu".into(),
            board_wait: Duration::from_mins(1),
            look_pause: Duration::from_secs(10),
            codex_home: std::env::var_os("CODEX_HOME")
                .map(PathBuf::from)
                .or_else(|| std::env::home_dir().map(|home| home.join(".codex"))),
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
        (address, room): (Snowflake, Option<&Room>),
        surfaces: &Surfaces,
    ) -> Result<Delivery> {
        let text = queued.body["text"].as_str().unwrap_or_default().trim();
        let mut words = text.split_whitespace();
        let command = words.next();
        if !matches!(command, Some("!status" | "!stop" | "!board")) || !queued.body["to"].is_null()
        {
            return Ok(Delivery::Ordinary);
        }
        let l = Language::owner(store, discord.dm_owner())?;
        let usage = l.pick(
            "!status, !board 또는 !stop @이름을 입력하세요. 세션 이름은 하나만 쓸 수 있습니다.",
            "Use !status, !board or !stop @name with one session name.",
        );
        let control = Control {
            queued,
            address,
            language: l,
        };
        if !discord
            .dm_owner()
            .is_some_and(|owner| queued.body["author_id"] == owner.to_string())
        {
            return control.reply(
                store,
                l.pick(
                    "소유자만 세션을 보고 조작할 수 있습니다.",
                    "Session controls are only available to the owner.",
                )
                .into(),
            );
        }
        if queued.body["attachments"]
            .as_array()
            .is_some_and(|files| !files.is_empty())
        {
            return control.reply(store, usage.into());
        }
        let name = words.next();
        if matches!(command, Some("!status" | "!board")) && name.is_none() {
            if room.is_some_and(|r| r.closed) {
                store.acknowledge(&queued.origin)?;
            } else if command == Some("!status") {
                let sessions = visible(store, room, queued, pager)?;
                surfaces.controls.publish(address, || {
                    cards::post(self, store, discord, address, queued, &sessions, l)
                })?;
            } else if let Some(problem) =
                board::post(self, pager, store, discord, surfaces, (address, queued), l)?
            {
                return control.reply(store, problem.into());
            }
            return Ok(Delivery::Handled);
        }
        let Some(target) = name.and_then(|word| word.strip_prefix('@')) else {
            return control.reply(store, usage.into());
        };
        if command != Some("!stop") || words.next().is_some() {
            return control.reply(store, usage.into());
        }
        let sessions = visible(store, room, queued, pager)?;
        let Some(session) = sessions.iter().find(|s| s.name == target) else {
            return control.reply(
                store,
                l.pick(
                    "이름이 일치하는 세션이 없습니다. !status로 확인하세요.",
                    "No such live session here. Check !status.",
                )
                .into(),
            );
        };
        control.stop(self, store, room, session)
    }

    #[cfg(unix)]
    fn interrupt(&self, session: &Session, sent: i64) -> Option<StopOutcome> {
        bounded(codex::interrupt(
            self.socket.clone()?,
            session.id.as_deref()?,
            sent,
        ))
    }

    #[cfg(not(unix))]
    #[expect(
        clippy::unused_self,
        reason = "only the Unix version has a socket to ask"
    )]
    fn interrupt(&self, _session: &Session, _sent: i64) -> Option<StopOutcome> {
        None
    }
}

struct Control<'a> {
    queued: &'a Record,
    address: Snowflake,
    language: Language,
}

impl Control<'_> {
    fn notice(&self, text: String) -> Notice {
        Notice {
            origin: format!("control:{}", self.queued.origin),
            place: self.address.to_string(),
            text,
        }
    }

    fn reply(&self, store: &mut Store, message: String) -> Result<Delivery> {
        store.refuse_record(&self.queued.origin, &self.notice(message))?;
        Ok(Delivery::Handled)
    }

    fn stop(
        &self,
        clients: &Clients,
        store: &mut Store,
        room: Option<&Room>,
        session: &Session,
    ) -> Result<Delivery> {
        let queued = self.queued;
        let target = &session.name;
        let l = self.language;
        let sent = i64::try_from(queued.origin.parse::<Snowflake>()?.timestamp_ms())?;
        let sent = queued.body["card_ms"]
            .as_i64()
            .map_or(sent, |card| card.min(sent));
        if queued.body["session_tag"]
            .as_str()
            .is_some_and(|tag| tag != cards::tag(session))
        {
            return self.reply(
                store,
                l.pick(
                    "세션이 바뀌었습니다. 목록을 새로 고치세요.",
                    "Session changed. Refresh the session list.",
                )
                .into(),
            );
        }
        if !fresh(sent, now_ms()?) {
            return self.reply(
                store,
                l.pick(
                    "중지 요청이 만료됐습니다. !status로 확인하세요.",
                    "That stop request is stale. Check !status.",
                )
                .into(),
            );
        }
        if let Some(room) = room
            && store.member_session(&room.place, target)?.is_none()
        {
            return self.reply(
                store,
                l.pick(
                    "이 방에는 이름만 저장돼 있습니다. 봇과의 DM에서 !status로 확인한 뒤 !stop @이름을 보내세요.",
                    "This room saved only the alias. DM the bot, check !status and send !stop @name there.",
                ).into(),
            );
        }
        if session.client == Client::Claude {
            return Ok(Delivery::RequestStop(
                target.to_owned(),
                self.notice(format!(
                    "{target} · {}",
                    l.pick(
                        "Claude에 중지를 요청했습니다. 실행 중인 도구는 계속 작동합니다.",
                        "Stop queued for Claude to read. This does not interrupt a running tool."
                    )
                )),
            ));
        }
        if session.client != Client::Codex || session.activity != Activity::Active {
            return self.reply(
                store,
                l.pick(
                    "진행 중인 작업을 확인할 수 없습니다. !status로 확인하세요.",
                    "No confirmed active turn to interrupt. Check !status.",
                )
                .into(),
            );
        }
        // Settle the incoming record first. Recovery must never retry a stop against a later turn.
        store.refuse_record(
            &queued.origin,
            &self.notice(format!(
                "{target} · {}",
                l.pick(
                    "현재 작업을 확인하고 있습니다.",
                    "Checking the current turn."
                )
            )),
        )?;
        let result = clients
            .interrupt(session, sent)
            .unwrap_or(StopOutcome::Unconfirmed)
            .message(l);
        store.post_notice(&Notice {
            origin: format!("stop:{}", queued.origin),
            place: self.address.to_string(),
            text: format!("{target} · {result}"),
        })?;
        Ok(Delivery::Handled)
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
