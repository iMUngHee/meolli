//! Reads the messages written while no session was open.
//!
//! Requests run in their own thread. Each place is settled by itself, so one that cannot be
//! read holds back only its own messages.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::Instant;

use meolli_discord::{DiscordClient, Error as DiscordError, IncomingMessage, Snowflake};
use meolli_store::{Checkpoint, DispatchCommit, Record};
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
        let now = Snowflake::after_time(u64::try_from(now_ms()?)?)
            .ok_or("the system clock is before 2015")?;
        let home = self.discord.home_channel().to_string();
        let reader = Reader {
            discord: Arc::clone(&self.discord),
            session: checkpoint.session.clone(),
            floor: self.store.floor(&home, &now.to_string())?.parse()?,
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
        let from_person =
            !author.bot && message.webhook_id.is_none() && self.discord.user_allowed(author.id);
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
    /// Messages before this ID were written before meolli served the channel.
    floor: Snowflake,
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
        for listed in [
            self.discord.active_threads(),
            self.discord.archived_threads(),
        ] {
            match listed {
                Ok(threads) => {
                    for thread in threads {
                        places.entry(thread).or_insert(None);
                    }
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
            // A thread's ID is also the ID of the message that started it.
            let start = cursor.unwrap_or(if place == home {
                self.floor
            } else {
                self.floor.max(place)
            });
            let gone = match self.read_place(place, start) {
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
        mut cursor: Snowflake,
    ) -> std::result::Result<(), DiscordError> {
        self.discord.verify_place(place)?;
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
