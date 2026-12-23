#[cfg(test)]
mod tests;

use std::collections::HashSet;
use std::sync::{MutexGuard, PoisonError};
use std::thread;
use std::time::Instant;

use reqwest::Method;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{DiscordClient, Error, Snowflake, decode_response};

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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChannelKind {
    Text,
    PublicThread,
    DirectMessage,
}

#[derive(Debug, Deserialize)]
pub struct IncomingMessage {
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

#[derive(Deserialize)]
struct Place {
    id: Snowflake,
    guild_id: Option<Snowflake>,
    parent_id: Option<Snowflake>,
    #[serde(rename = "type")]
    kind: u8,
    #[serde(default)]
    recipients: Vec<crate::User>,
}

#[derive(Deserialize)]
struct ThreadPage {
    threads: Vec<ArchivedThread>,
    has_more: bool,
}

#[derive(Deserialize)]
struct ArchivedThread {
    id: Snowflake,
    parent_id: Snowflake,
    thread_metadata: ThreadMetadata,
}

#[derive(Deserialize)]
struct ThreadMetadata {
    archive_timestamp: String,
}

#[derive(Deserialize)]
struct ActiveThreads {
    threads: Vec<Place>,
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

    /// Verifies access to the configured guild channel, its public thread or an allowed user's DM.
    ///
    /// # Errors
    /// The channel is inaccessible, outside the configured scope or has a broad view grant.
    pub fn verify_place(&self, id: Snowflake) -> Result<ChannelKind, Error> {
        if id == self.home_channel() {
            self.verify_private()?;
            return Ok(ChannelKind::Text);
        }
        if self.threads().contains(&id) {
            self.verify_private()?;
            return Ok(ChannelKind::PublicThread);
        }
        let place: Place = self.get(&format!("/channels/{id}"))?;
        if place.id != id {
            return Err(Error::InvalidResponse);
        }
        match place.kind {
            11 if place.guild_id == Some(self.guild())
                && place.parent_id == Some(self.home_channel()) =>
            {
                self.verify_private()?;
                self.threads().insert(id);
                Ok(ChannelKind::PublicThread)
            }
            1 if place.guild_id.is_none()
                && matches!(place.recipients.as_slice(), [user] if self.user_allowed(user.id)) =>
            {
                Ok(ChannelKind::DirectMessage)
            }
            _ => Err(Error::Privacy(
                "the place is outside the served channel or allowed DMs",
            )),
        }
    }

    /// Asks Discord whether a thread still exists, instead of trusting an earlier check.
    ///
    /// # Errors
    /// As [`verify_place`](Self::verify_place).
    pub fn verify_again(&self, id: Snowflake) -> Result<ChannelKind, Error> {
        self.threads().remove(&id);
        self.verify_place(id)
    }

    pub(crate) fn threads(&self) -> MutexGuard<'_, HashSet<Snowflake>> {
        self.threads.lock().unwrap_or_else(PoisonError::into_inner)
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

    /// Discovers archived public threads of the served channel.
    ///
    /// # Errors
    /// A privacy refusal, malformed pagination or Discord API failure.
    pub fn archived_threads(&self) -> Result<Vec<Snowflake>, Error> {
        let place = self.home_channel();
        let path = format!("/channels/{place}/threads/archived/public");
        let mut before = None;
        let mut threads = Vec::new();
        self.verify_private()?;
        loop {
            let mut query = vec![("limit", "100".to_owned())];
            if let Some(before) = &before {
                query.push(("before", String::clone(before)));
            }
            let page: ThreadPage = self.request(&Method::GET, &path, &query, None)?;
            if page.threads.iter().any(|thread| thread.parent_id != place) {
                return Err(Error::InvalidResponse);
            }
            threads.extend(page.threads.iter().map(|thread| thread.id));
            if !page.has_more {
                return Ok(threads);
            }
            let last = &page
                .threads
                .last()
                .ok_or(Error::InvalidResponse)?
                .thread_metadata
                .archive_timestamp;
            if before
                .as_ref()
                .is_some_and(|previous: &String| previous <= last)
            {
                return Err(Error::InvalidResponse);
            }
            before = Some(last.clone());
        }
    }

    /// Lists the active public threads under the served channel.
    ///
    /// # Errors
    /// A privacy refusal or Discord API failure.
    pub fn active_threads(&self) -> Result<Vec<Snowflake>, Error> {
        self.verify_private()?;
        let page: ActiveThreads = self.get(&format!("/guilds/{}/threads/active", self.guild()))?;
        Ok(page
            .threads
            .into_iter()
            .filter(|thread| {
                thread.kind == 11
                    && thread.parent_id == Some(self.home_channel())
                    && thread.guild_id == Some(self.guild())
            })
            .map(|thread| thread.id)
            .collect())
    }

    /// Starts a public thread attached to a message in the served channel. Discord hides it
    /// after so many minutes without a message.
    ///
    /// # Errors
    /// A privacy refusal, a Discord rejection or an invalid thread response.
    pub fn create_thread(
        &self,
        message: Snowflake,
        name: &str,
        minutes: u32,
    ) -> Result<Snowflake, Error> {
        self.verify_private()?;
        let home = self.home_channel();
        let thread: Place = self.request(
            &Method::POST,
            &format!("/channels/{home}/messages/{message}/threads"),
            &[],
            Some(&json!({"name":name,"auto_archive_duration":minutes})),
        )?;
        if thread.kind != 11
            || thread.parent_id != Some(home)
            || thread.guild_id != Some(self.guild())
        {
            return Err(Error::InvalidResponse);
        }
        Ok(thread.id)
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

    /// Unarchives a verified public thread. A lock is reported by Discord.
    ///
    /// # Errors
    /// Invalid thread, refusal or transport failure.
    pub fn unarchive_thread(&self, place: Snowflake) -> Result<(), Error> {
        self.set_archived(place, false)
    }

    /// Archives a verified public thread. The next message in it brings it back.
    ///
    /// # Errors
    /// Invalid thread, refusal or transport failure.
    pub fn archive_thread(&self, place: Snowflake) -> Result<(), Error> {
        self.set_archived(place, true)
    }

    fn set_archived(&self, place: Snowflake, archived: bool) -> Result<(), Error> {
        if self.verify_place(place)? != ChannelKind::PublicThread {
            return Err(Error::Privacy("the place is not a served public thread"));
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
