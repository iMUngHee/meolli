//! History requests run separately from the interaction callback lane.

use std::collections::BTreeMap;
use std::sync::Arc;

use meolli_discord::{DiscordClient, IncomingMessage, Snowflake};
use meolli_store::DispatchCommit;
use tokio::sync::mpsc;

use super::{Result, Runtime, now_ms, person_record};

pub(super) enum Progress {
    Page {
        session: String,
        messages: Vec<IncomingMessage>,
    },
    Done {
        session: String,
        success: bool,
    },
}

impl Runtime {
    pub(super) fn start_history(&mut self, outbound: &mpsc::Sender<Progress>) -> Result<()> {
        let Some(checkpoint) = &self.checkpoint else {
            return Ok(());
        };
        if !checkpoint.needs_history || self.history_session.as_ref() == Some(&checkpoint.session) {
            return Ok(());
        }
        let session = checkpoint.session.clone();
        let client = Arc::clone(&self.discord);
        let places = self
            .store
            .places()?
            .into_iter()
            .map(|place| {
                let cursor = self.store.cursor(&place)?.and_then(|id| id.parse().ok());
                Ok::<_, Box<dyn std::error::Error>>((place.parse()?, cursor))
            })
            .collect::<Result<BTreeMap<_, _>>>()?;
        let initial = Snowflake::after_time(u64::try_from(now_ms()?)?);
        let outbound = outbound.clone();
        self.history_session = Some(session.clone());
        std::thread::Builder::new()
            .name("meolli-history".into())
            .spawn(move || {
                let result = collect(&client, places, initial, &outbound, &session);
                if let Err(error) = &result {
                    tracing::warn!(reason = %error, "Discord history recovery incomplete");
                }
                let _ = outbound.blocking_send(Progress::Done {
                    session,
                    success: result.is_ok(),
                });
            })?;
        Ok(())
    }

    pub(super) fn finish_history(&mut self, progress: Progress) -> Result<()> {
        let Some(current) = &self.checkpoint else {
            return Ok(());
        };
        match progress {
            Progress::Page { session, messages } if session == current.session => {
                for message in messages {
                    let place = message.channel_id.to_string();
                    let id = message.id.to_string();
                    let authorized = !message.author.bot
                        && message.webhook_id.is_none()
                        && self.discord.user_allowed(message.author.id);
                    let record = authorized.then(|| {
                        let attachments = message
                            .attachments
                            .into_iter()
                            .filter_map(|a| {
                                a.get("url")
                                    .and_then(serde_json::Value::as_str)
                                    .map(str::to_owned)
                            })
                            .collect::<Vec<_>>();
                        person_record(
                            message.id,
                            message.channel_id,
                            message
                                .author
                                .global_name
                                .as_deref()
                                .unwrap_or(&message.author.username),
                            &message.content,
                            &attachments,
                        )
                    });
                    self.store.commit_dispatch(DispatchCommit {
                        checkpoint: None,
                        record: record.as_ref(),
                        cursor: Some((&place, &id)),
                    })?;
                }
            }
            Progress::Done { session, success } if session == current.session => {
                if success {
                    self.store.finish_history(&session)?;
                    if let Some(current) = &mut self.checkpoint {
                        current.needs_history = false;
                    }
                }
                self.history_session = None;
            }
            _ => {}
        }
        Ok(())
    }
}

fn collect(
    client: &DiscordClient,
    mut places: BTreeMap<Snowflake, Option<Snowflake>>,
    initial: Option<Snowflake>,
    outbound: &mpsc::Sender<Progress>,
    session: &str,
) -> Result<()> {
    for place in std::iter::once(client.home_channel())
        .chain(client.active_threads()?)
        .chain(client.archived_threads()?)
    {
        places.entry(place).or_insert(initial);
    }
    for (place, mut cursor) in places {
        loop {
            let mut page = client.history(place, cursor)?;
            let at_end = page.len() < 100;
            page.retain(|message| cursor.is_none_or(|last| message.id > last));
            let Some(last) = page.last() else { break };
            cursor = Some(last.id);
            if outbound
                .blocking_send(Progress::Page {
                    session: session.to_owned(),
                    messages: page,
                })
                .is_err()
            {
                return Ok(());
            }
            if at_end {
                break;
            }
        }
    }
    Ok(())
}
