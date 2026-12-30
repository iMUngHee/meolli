#[cfg(test)]
mod tests;

use std::collections::BTreeMap;
use std::thread;
use std::time::Instant;

use reqwest::Method;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::attachments::shown;
use crate::channels::{ChannelKind, Place};
use crate::{DiscordClient, Error, Snowflake, decode_response};

/// Whether a person wrote a message of this type. Discord also names a person as the author of
/// its own messages, for example when that person pins something or starts a thread.
#[must_use]
pub const fn is_written(kind: u8) -> bool {
    const DEFAULT: u8 = 0;
    const REPLY: u8 = 19;
    matches!(kind, DEFAULT | REPLY)
}

/// Discord's error for a change to an archived thread.
pub const ARCHIVED_THREAD: u64 = 50_083;

#[derive(Debug, Deserialize)]
pub struct GatewayInfo {
    pub url: String,
    pub session_start_limit: GatewayLimit,
}

#[derive(Debug, Deserialize)]
pub struct GatewayLimit {
    pub remaining: u32,
    pub reset_after: u64,
    pub max_concurrency: u32,
}

#[derive(Debug, Deserialize)]
pub struct IncomingMessage {
    pub message_reference: Option<crate::ReplyReference>,
    pub id: Snowflake,
    pub channel_id: Snowflake,
    pub author: MessageAuthor,
    #[serde(default)]
    pub content: String,
    #[serde(default)]
    pub attachments: Vec<Value>,
    #[serde(default)]
    pub components: Vec<Value>,
    pub webhook_id: Option<Snowflake>,
    #[serde(rename = "type", default)]
    pub kind: u8,
}

impl IncomingMessage {
    /// The files its components show, each ID by its name.
    #[must_use]
    pub fn files(&self) -> BTreeMap<String, Snowflake> {
        shown(&self.components)
    }
}

#[derive(Debug, Deserialize)]
pub struct MessageAuthor {
    pub id: Snowflake,
    pub username: String,
    pub global_name: Option<String>,
    #[serde(default)]
    pub bot: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CallbackOutcome {
    Accepted,
    Expired,
    Unsent,
    Uncertain,
}

impl DiscordClient {
    #[must_use]
    pub fn dm_owner(&self) -> Option<Snowflake> {
        self.target.allowed_users.first().copied()
    }

    /// Gets the gateway endpoint and current Identify budget.
    ///
    /// # Errors
    /// A Discord rejection, invalid response or transport failure.
    pub fn gateway_info(&self) -> Result<GatewayInfo, Error> {
        self.get("/gateway/bot")
    }

    /// Resolves the authenticated bot's ID.
    ///
    /// # Errors
    /// Discord transport or identity decoding failure.
    pub fn bot_id(&self) -> Result<Snowflake, Error> {
        if let Some(bot) = self.bot.get() {
            return Ok(*bot);
        }
        let user: crate::User = self.get("/users/@me")?;
        Ok(*self.bot.get_or_init(|| user.id))
    }

    #[must_use]
    pub fn home_channel(&self) -> Snowflake {
        self.target.channel
    }

    #[must_use]
    pub fn guild(&self) -> Snowflake {
        self.target.guild
    }

    /// The people allowed to use the bot.
    #[must_use]
    pub fn allowed_users(&self) -> &[Snowflake] {
        &self.target.allowed_users
    }

    #[must_use]
    pub fn user_allowed(&self, id: Snowflake) -> bool {
        self.target.allowed_users.contains(&id)
    }

    /// Reads up to 100 messages and returns them in ascending Snowflake order.
    ///
    /// The caller checks the place with [`verify_place`](Self::verify_place) before the
    /// first page.
    ///
    /// # Errors
    /// Discord API failure or invalid message response.
    pub fn history(
        &self,
        place: Snowflake,
        after: Option<Snowflake>,
    ) -> Result<Vec<IncomingMessage>, Error> {
        let mut query = vec![("limit", "100".to_owned())];
        if let Some(after) = after {
            query.push(("after", after.to_string()));
        }
        let mut messages: Vec<IncomingMessage> = self.request(
            &Method::GET,
            &format!("/channels/{place}/messages"),
            &query,
            None,
        )?;
        if messages.len() > 100 || messages.iter().any(|m| m.channel_id != place) {
            return Err(Error::InvalidResponse);
        }
        messages.sort_unstable_by_key(|message| message.id);
        messages.dedup_by_key(|message| message.id);
        Ok(messages)
    }

    /// Puts a thread among those a person follows, so that Discord shows and announces it.
    ///
    /// # Errors
    /// A privacy refusal, a Discord rejection or a transport failure.
    pub fn follow_thread(&self, thread: Snowflake, person: Snowflake) -> Result<(), Error> {
        self.verify_place(thread)?;
        let _: Value = self.request(
            &Method::PUT,
            &format!("/channels/{thread}/thread-members/{person}"),
            &[],
            None,
        )?;
        Ok(())
    }

    /// Opens the DM place for a configured person.
    ///
    /// # Errors
    /// An unlisted person, Discord API failure or unexpected DM response.
    pub fn open_dm(&self, user: Snowflake) -> Result<Snowflake, Error> {
        if !self.user_allowed(user) {
            return Err(Error::Privacy("DM target is not configured"));
        }
        let place: Place = self.request(
            &Method::POST,
            "/users/@me/channels",
            &[],
            Some(&json!({"recipient_id":user.to_string()})),
        )?;
        if place.kind != 1
            || !matches!(place.recipients.as_slice(), [recipient] if recipient.id == user)
        {
            return Err(Error::InvalidResponse);
        }
        Ok(place.id)
    }

    /// Deletes a message in a verified place, using the bot's granted permissions.
    ///
    /// # Errors
    /// A privacy refusal, missing permissions or Discord API failure.
    pub fn delete_message(&self, place: Snowflake, message: Snowflake) -> Result<(), Error> {
        self.verify_place(place)?;
        let _: Value = self.request(
            &Method::DELETE,
            &format!("/channels/{place}/messages/{message}"),
            &[],
            None,
        )?;
        Ok(())
    }

    /// Adds or removes the bot's reply-state reaction.
    ///
    /// # Errors
    /// An invalid reaction, privacy refusal or Discord API failure.
    pub fn reply_reaction(
        &self,
        place: Snowflake,
        message: Snowflake,
        emoji: &str,
        active: bool,
    ) -> Result<(), Error> {
        self.verify_place(place)?;
        let emoji = match emoji {
            "📨" => "%F0%9F%93%A8",
            "👀" => "%F0%9F%91%80",
            "✅" => "%E2%9C%85",
            "❌" => "%E2%9D%8C",
            "⏳" => "%E2%8F%B3",
            _ => return Err(Error::InvalidResponse),
        };
        let method = if active { Method::PUT } else { Method::DELETE };
        let _: Value = self.request(
            &method,
            &format!("/channels/{place}/messages/{message}/reactions/{emoji}/@me"),
            &[],
            None,
        )?;
        Ok(())
    }

    /// Sends an interaction callback with the remaining response deadline.
    ///
    /// # Errors
    /// Invalid route data or a definite Discord refusal.
    pub fn callback(
        &self,
        id: Snowflake,
        secret: &str,
        body: &Value,
        deadline: Instant,
    ) -> Result<CallbackOutcome, Error> {
        validate_callback_secret(secret)?;
        let url = format!("{}/interactions/{id}/{secret}/callback", self.endpoint);
        loop {
            let timeout = deadline.saturating_duration_since(Instant::now());
            if timeout.is_zero() {
                return Ok(CallbackOutcome::Unsent);
            }
            let response = self.callbacks.post(&url).timeout(timeout).json(body).send();
            let Ok(response) = response else {
                return Ok(CallbackOutcome::Uncertain);
            };
            if response.status().is_success() {
                return Ok(CallbackOutcome::Accepted);
            }
            let Err((error, delay)) = decode_response::<Value>(response) else {
                return Ok(CallbackOutcome::Uncertain);
            };
            match error {
                Error::Http {
                    code: Some(40_060), ..
                } => return Ok(CallbackOutcome::Accepted),
                Error::Http {
                    code: Some(10_062), ..
                } => return Ok(CallbackOutcome::Expired),
                Error::Http { status: 429, .. } => {
                    let Some(delay) = delay
                        .filter(|wait| *wait < deadline.saturating_duration_since(Instant::now()))
                    else {
                        return Ok(CallbackOutcome::Unsent);
                    };
                    thread::sleep(delay);
                }
                Error::Http {
                    status: 500..=599, ..
                }
                | Error::InvalidResponse => return Ok(CallbackOutcome::Uncertain),
                other => return Err(other),
            }
        }
    }

    /// Unarchives a verified thread. A lock is reported by Discord.
    ///
    /// # Errors
    /// Invalid thread, refusal or transport failure.
    pub fn unarchive_thread(&self, place: Snowflake) -> Result<(), Error> {
        self.set_archived(place, false)
    }

    /// Archives a verified thread. The next message in it brings it back.
    ///
    /// # Errors
    /// Invalid thread, refusal or transport failure.
    pub fn archive_thread(&self, place: Snowflake) -> Result<(), Error> {
        self.set_archived(place, true)
    }

    fn set_archived(&self, place: Snowflake, archived: bool) -> Result<(), Error> {
        if self.verify_place(place)? != ChannelKind::Thread {
            return Err(Error::Privacy("the place is not a served thread"));
        }
        let updated: Result<Place, Error> = self.request(
            &Method::PATCH,
            &format!("/channels/{place}"),
            &[],
            Some(&json!({"archived":archived})),
        );
        match updated {
            Ok(updated) if updated.id == place => Ok(()),
            Ok(_) => Err(Error::InvalidResponse),
            // An earlier request archived it although its answer was lost.
            Err(Error::Http {
                code: Some(ARCHIVED_THREAD),
                ..
            }) if archived => Ok(()),
            Err(error) => Err(error),
        }
    }

    /// Sends an ephemeral follow-up with the interaction authorization.
    ///
    /// # Errors
    /// Invalid route data, Discord refusal or transport failure.
    pub fn followup(
        &self,
        application: Snowflake,
        secret: &str,
        body: &Value,
    ) -> Result<(), Error> {
        validate_callback_secret(secret)?;
        let response = self
            .callbacks
            .post(format!("{}/webhooks/{application}/{secret}", self.endpoint))
            .json(body)
            .send()
            .map_err(|_source| Error::Transport)?;
        if response.status().is_success() {
            return Ok(());
        }
        decode_response::<Value>(response).map_err(|(error, _)| error)?;
        Ok(())
    }
}

fn validate_callback_secret(secret: &str) -> Result<(), Error> {
    if secret.is_empty()
        || !secret
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-_.".contains(&byte))
    {
        return Err(Error::InvalidResponse);
    }
    Ok(())
}
