//! Reads the messages written while no session was open.
//!
//! Requests run in their own thread. Each place is settled by itself, so one that cannot be
//! read holds back only its own messages.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::Instant;

use meolli_discord::{
    ChannelKind, DiscordClient, Error as DiscordError, IncomingMessage, ReplyReference, Snowflake,
    is_written,
};
use meolli_store::{Checkpoint, DispatchCommit, Record, Store};
use tokio::sync::mpsc;

use super::backoff::Backoff;
use super::{Result, Runtime, now_ms, person_record};

pub(super) enum Progress {
    Page {
        session: String,
        messages: Vec<IncomingMessage>,
    },
    /// Everything in the place has been read, or it can never be.
    Read {
        session: String,
        place: Snowflake,
        gone: bool,
    },
    Done {
        session: String,
        complete: bool,
    },
}

/// How far the current session's history has been read.
#[derive(Default)]
pub(super) struct Recovery {
    session: Option<String>,
    running: bool,
    read: BTreeSet<Snowflake>,
    retry: Backoff,
}

impl Recovery {
    pub(super) fn has_read(&self, place: Snowflake) -> bool {
        self.read.contains(&place)
    }

    /// When to read again. None while nothing could be read, so the caller does not wake for it.
    pub(super) fn retry_at(&self, checkpoint: Option<&Checkpoint>) -> Option<Instant> {
        checkpoint.filter(|point| point.needs_history && !self.running)?;
        self.retry.until()
    }
}

/// The messages from which places are served. Older ones stay unread.
#[derive(Clone, Copy)]
pub(super) struct Floors {
    home: Snowflake,
    /// For what is served only as part of the whole server, counted from its opening.
    server: Snowflake,
}

impl Floors {
    /// Stores the floors when the service starts, so that no message sent after an opening is
    /// taken for an older one. Closing the server ends its opening.
    pub(super) fn settle(discord: &DiscordClient, store: &Store) -> Result<Self> {
        let now = Snowflake::after_time(u64::try_from(now_ms()?)?)
            .ok_or("the system clock is before 2015")?
            .to_string();
        let home = store
            .floor(&discord.home_channel().to_string(), &now)?
            .parse()?;
        let guild = discord.guild().to_string();
        let server = if discord.whole_server() {
            store.floor(&guild, &now)?.parse()?
        } else {
            store.close_floor(&guild)?;
            home
        };
        Ok(Self { home, server })
    }

    /// The message after which a place is served, once Discord shows that it is.
    pub(super) fn of(
        self,
        discord: &DiscordClient,
        place: Snowflake,
    ) -> std::result::Result<Snowflake, DiscordError> {
        let kind = discord.verify_place(place)?;
        let at_home = kind == ChannelKind::DirectMessage || discord.is_at_home(place)?;
        Ok(if at_home { self.home } else { self.server })
    }
}

impl Runtime {
    pub(super) fn start_history(&mut self, progress: &mpsc::Sender<Progress>) -> Result<()> {
        let Some(checkpoint) = self.checkpoint.as_ref().filter(|point| point.needs_history) else {
            return Ok(());
        };
        if self.recovery.session.as_ref() != Some(&checkpoint.session) {
            self.recovery = Recovery {
                session: Some(checkpoint.session.clone()),
                ..Recovery::default()
            };
        }
        if self.recovery.running || !self.recovery.retry.ready() {
            return Ok(());
        }
        let known = self
            .store
            .places()?
            .into_iter()
            .map(|place| {
                let cursor = self.store.cursor(&place)?.and_then(|id| id.parse().ok());
                Ok::<_, Box<dyn std::error::Error>>((place.parse()?, cursor))
            })
            .collect::<Result<BTreeMap<Snowflake, Option<Snowflake>>>>()?;
        let reader = Reader {
            discord: Arc::clone(&self.discord),
            session: checkpoint.session.clone(),
            floors: self.floors,
            read: self.recovery.read.clone(),
            progress: progress.clone(),
        };
        self.recovery.running = true;
        std::thread::Builder::new()
            .name("meolli-history".into())
            .spawn(move || reader.run(known))?;
        Ok(())
    }

    pub(super) fn record_history(&mut self, progress: Progress) -> Result<()> {
        let current = self.recovery.session.clone();
        match progress {
            Progress::Page { session, messages } if Some(&session) == current.as_ref() => {
                for message in messages {
                    self.record_past(&message)?;
                }
            }
            Progress::Read {
                session,
                place,
                gone,
            } if Some(&session) == current.as_ref() => {
                if gone {
                    self.surfaces.remove_place(&mut self.store, place)?;
                    self.store.forget_place(&place.to_string())?;
                }
                self.store.finish_place_history(&place.to_string())?;
                self.recovery.read.insert(place);
            }
            Progress::Done { session, complete } if Some(&session) == current.as_ref() => {
                self.recovery.running = false;
                if complete {
                    self.recovery.retry.reset();
                    // A message from a place found meanwhile starts another pass.
                    if self.store.finish_history(&session)?
                        && let Some(point) = &mut self.checkpoint
                    {
                        point.needs_history = false;
                    }
                } else {
                    self.recovery.retry.fail();
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn record_past(&mut self, message: &IncomingMessage) -> Result<()> {
        let author = &message.author;
        let from_person = is_written(message.kind)
            && !author.bot
            && message.webhook_id.is_none()
            && self.discord.user_allowed(author.id);
        let record: Option<Record> = from_person.then(|| {
            let attachments: Vec<_> = message
                .attachments
                .iter()
                .filter_map(|a| a["url"].as_str().map(str::to_owned))
                .collect();
            person_record(
                message.id,
                message.channel_id,
                (
                    author.id,
                    author.global_name.as_ref().unwrap_or(&author.username),
                ),
                &message.content,
                &attachments,
                ReplyReference::target(message.kind, message.message_reference.as_ref()),
            )
        });
        let place = message.channel_id.to_string();
        self.store.commit_dispatch(DispatchCommit {
            record: record.as_ref(),
            cursor: Some((&place, &message.id.to_string())),
            ..DispatchCommit::default()
        })?;
        Ok(())
    }
}

struct Reader {
    discord: Arc<DiscordClient>,
    session: String,
    floors: Floors,
    read: BTreeSet<Snowflake>,
    progress: mpsc::Sender<Progress>,
}

impl Reader {
    fn run(self, known: BTreeMap<Snowflake, Option<Snowflake>>) {
        let complete = self.read_all(known).unwrap_or_else(|error| {
            tracing::warn!(reason = %error, "Discord history will be read again");
            false
        });
        let _ = self.progress.blocking_send(Progress::Done {
            session: self.session,
            complete,
        });
    }

    /// Returns false when a place has to be read or looked for again.
    fn read_all(
        &self,
        mut places: BTreeMap<Snowflake, Option<Snowflake>>,
    ) -> std::result::Result<bool, DiscordError> {
        let home = self.discord.home_channel();
        self.discord.verify_place(home)?;
        places.entry(home).or_insert(None);
        let mut complete = true;
        let mut listings = vec![self.discord.active_threads()];
        if self.discord.whole_server() {
            match self.discord.channels() {
                Ok(channels) => {
                    for channel in channels {
                        if channel.has_messages() {
                            places.entry(channel.id).or_insert(None);
                        }
                        for list in channel.archives() {
                            listings.push(self.discord.archived_threads(channel.id, list));
                        }
                    }
                }
                Err(error) => {
                    tracing::warn!(reason = %error, "Discord channels will be listed again");
                    complete = false;
                }
            }
        } else {
            listings.push(self.discord.archived_threads(home, "public"));
        }
        for listed in listings {
            match listed {
                Ok(threads) => {
                    for thread in threads {
                        places.entry(thread.id).or_insert(None);
                    }
                }
                // The bot may see a channel without being allowed to read its history.
                Err(error) if self.discord.whole_server() && error.is_refusal() => {
                    tracing::warn!(reason = %error, "Discord refused a list of threads");
                }
                Err(error) => {
                    tracing::warn!(reason = %error, "Discord threads will be listed again");
                    complete = false;
                }
            }
        }
        // No listing contains DMs.
        for person in self.discord.allowed_users() {
            match self.discord.open_dm(*person) {
                Ok(place) => {
                    places.entry(place).or_insert(None);
                }
                Err(error) if error.is_refusal() => {
                    tracing::warn!(reason = %error, %person, "Discord refused a DM channel");
                }
                Err(error) => {
                    tracing::warn!(reason = %error, %person, "Discord DM channel will be opened again");
                    complete = false;
                }
            }
        }
        for (place, cursor) in places {
            if self.read.contains(&place) {
                continue;
            }
            let gone = match self.read_place(place, cursor) {
                Ok(()) => false,
                Err(error) if place != home && error.is_missing() => true,
                Err(error) if place != home && error.is_refusal() => {
                    tracing::warn!(reason = %error, %place, "Discord history is not readable");
                    false
                }
                Err(error) => {
                    tracing::warn!(reason = %error, %place, "Discord history will be read again");
                    complete = false;
                    continue;
                }
            };
            self.send(Progress::Read {
                session: self.session.clone(),
                place,
                gone,
            })?;
        }
        Ok(complete)
    }

    fn read_place(
        &self,
        place: Snowflake,
        cursor: Option<Snowflake>,
    ) -> std::result::Result<(), DiscordError> {
        let floor = self.floors.of(&self.discord, place)?;
        // An older cursor is from before the server was closed and opened again.
        let mut cursor = cursor.map_or(floor, |cursor| cursor.max(floor));
        loop {
            let mut page = self.discord.history(place, Some(cursor))?;
            let at_end = page.len() < 100;
            page.retain(|message| message.id > cursor);
            let Some(last) = page.last() else {
                return Ok(());
            };
            cursor = last.id;
            self.send(Progress::Page {
                session: self.session.clone(),
                messages: page,
            })?;
            if at_end {
                return Ok(());
            }
        }
    }

    /// Fails when the service is stopping.
    fn send(&self, progress: Progress) -> std::result::Result<(), DiscordError> {
        self.progress
            .blocking_send(progress)
            .map_err(|_source| DiscordError::Transport)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_retry_is_due_only_while_a_session_needs_history() {
        let mut recovery = Recovery::default();
        recovery.retry.fail();
        let mut checkpoint = Checkpoint {
            session: "session".into(),
            resume_url: "wss://gateway.discord.gg".into(),
            bot: "13".into(),
            sequence: 1,
            needs_history: true,
        };
        assert!(recovery.retry_at(Some(&checkpoint)).is_some());
        assert!(recovery.retry_at(None).is_none());
        recovery.running = true;
        assert!(recovery.retry_at(Some(&checkpoint)).is_none());
        recovery.running = false;
        checkpoint.needs_history = false;
        assert!(recovery.retry_at(Some(&checkpoint)).is_none());
    }
}
