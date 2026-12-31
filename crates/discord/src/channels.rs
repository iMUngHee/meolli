//! The channels and threads the bot serves, and which of them a message may go to.

#[cfg(test)]
mod tests;

use std::collections::{BTreeSet, HashMap};
use std::sync::{MutexGuard, PoisonError};

use reqwest::Method;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{DiscordClient, Error, Overwrite, Snowflake, VIEW_CHANNEL, uncertain};

const TEXT: u8 = 0;
const DIRECT_MESSAGE: u8 = 1;
const VOICE: u8 = 2;
const ANNOUNCEMENT: u8 = 5;
const ANNOUNCEMENT_THREAD: u8 = 10;
const PUBLIC_THREAD: u8 = 11;
const PRIVATE_THREAD: u8 = 12;
const STAGE: u8 = 13;
const FORUM: u8 = 15;
const MEDIA: u8 = 16;

/// The archive of private threads.
const PRIVATE: &str = "private";

/// How a place holds a conversation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChannelKind {
    /// A channel whose messages can start threads.
    Text,
    /// A thread or a forum post.
    Thread,
    /// The chat of a voice or stage channel, which has no threads.
    Chat,
    DirectMessage,
}

/// Whether two names give the same channel. Discord writes the names of text channels in lower
/// case with hyphens for spaces.
#[must_use]
pub fn same_name(one: &str, other: &str) -> bool {
    let words = |name: &str| {
        name.to_lowercase()
            .split(|c: char| !c.is_alphanumeric())
            .filter(|word| !word.is_empty())
            .map(str::to_owned)
            .collect::<Vec<_>>()
    };
    let (left, right) = (words(one), words(other));
    if left.is_empty() && right.is_empty() {
        // Names of symbols alone, such as emoji.
        return one.trim() == other.trim();
    }
    left == right
}

/// A place known to be served.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Served {
    pub(crate) kind: ChannelKind,
    /// The place itself, or the channel a thread belongs to.
    pub(crate) channel: Snowflake,
    /// Whether it is served even when only the home channel is.
    at_home: bool,
}

#[derive(Deserialize)]
pub(crate) struct Place {
    pub(crate) id: Snowflake,
    guild_id: Option<Snowflake>,
    parent_id: Option<Snowflake>,
    #[serde(rename = "type")]
    pub(crate) kind: u8,
    #[serde(default)]
    pub(crate) recipients: Vec<crate::User>,
}

/// A channel in the guild's list.
#[derive(Debug, Deserialize)]
pub struct ServerChannel {
    pub id: Snowflake,
    pub name: String,
    #[serde(rename = "type")]
    kind: u8,
    pub parent_id: Option<Snowflake>,
    pub topic: Option<String>,
    #[serde(default)]
    permission_overwrites: Vec<Overwrite>,
}

/// A kind of channel that can be created for conversations.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NewKind {
    Text,
    Voice,
    Announcement,
    Forum,
}

impl NewKind {
    const fn number(self) -> u8 {
        match self {
            Self::Text => TEXT,
            Self::Voice => VOICE,
            Self::Announcement => ANNOUNCEMENT,
            Self::Forum => FORUM,
        }
    }
}

impl ServerChannel {
    /// Whether people can write in the channel itself.
    #[must_use]
    pub fn has_messages(&self) -> bool {
        matches!(self.kind, TEXT | ANNOUNCEMENT | VOICE | STAGE)
    }

    /// The archive listings that name the channel's threads.
    #[must_use]
    pub fn archives(&self) -> &'static [&'static str] {
        match self.kind {
            TEXT => &["public", PRIVATE],
            ANNOUNCEMENT | FORUM | MEDIA => &["public"],
            _ => &[],
        }
    }

    /// Whether this is the channel that creating one with this name and kind would repeat.
    #[must_use]
    pub fn is(&self, name: &str, kind: NewKind) -> bool {
        self.kind == kind.number() && same_name(&self.name, name)
    }

    /// Whether the channel's own rules close it to the server's other members.
    #[must_use]
    pub fn is_closed(&self, guild: Snowflake) -> bool {
        self.permission_overwrites
            .iter()
            .any(|entry| entry.id == guild && entry.deny.0 & VIEW_CHANNEL != 0)
    }

    /// What Discord calls this kind of channel.
    #[must_use]
    pub fn kind(&self) -> &'static str {
        match self.kind {
            TEXT => "text",
            VOICE => "voice",
            4 => "category",
            ANNOUNCEMENT => "announcement",
            STAGE => "stage",
            FORUM => "forum",
            MEDIA => "media",
            _ => "other",
        }
    }
}

/// A thread in one of Discord's lists.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Thread {
    pub id: Snowflake,
    pub channel: Snowflake,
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
    #[serde(rename = "type")]
    kind: u8,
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
    /// Whether every channel of the guild is served, not only the home channel.
    #[must_use]
    pub fn whole_server(&self) -> bool {
        self.target.whole_server
    }

    /// Verifies that a place belongs to what the bot serves: the home channel and its public
    /// threads or, when it serves the whole guild, any place in that guild, and allowed
    /// people's DMs in both cases.
    ///
    /// # Errors
    /// The place is inaccessible or outside that scope, or a home channel served alone is
    /// open to others.
    pub fn verify_place(&self, id: Snowflake) -> Result<ChannelKind, Error> {
        Ok(self.serve(id)?.kind)
    }

    /// Asks Discord whether a place still exists, instead of trusting an earlier check.
    ///
    /// # Errors
    /// As [`verify_place`](Self::verify_place).
    pub fn verify_again(&self, id: Snowflake) -> Result<ChannelKind, Error> {
        self.places().remove(&id);
        self.verify_place(id)
    }

    /// The channel that holds a place: the parent of a thread, otherwise the place itself.
    ///
    /// # Errors
    /// As [`verify_place`](Self::verify_place), when the place is not known yet.
    pub fn channel_of(&self, id: Snowflake) -> Result<Snowflake, Error> {
        Ok(self.known(id).map_or_else(|| self.serve(id), Ok)?.channel)
    }

    /// Whether a place is served even when only the home channel is: that channel, its public
    /// threads and allowed people's DMs.
    ///
    /// # Errors
    /// As [`verify_place`](Self::verify_place), when the place is not known yet.
    pub fn is_at_home(&self, id: Snowflake) -> Result<bool, Error> {
        Ok(self.known(id).map_or_else(|| self.serve(id), Ok)?.at_home)
    }

    /// Whether nobody can read a place who cannot read the home channel.
    ///
    /// # Errors
    /// As [`verify_place`](Self::verify_place).
    pub fn is_private_as_home(&self, id: Snowflake) -> Result<bool, Error> {
        #[derive(Deserialize)]
        struct Rules {
            permission_overwrites: Vec<Overwrite>,
        }
        let served = self.serve(id)?;
        if served.at_home {
            return Ok(true);
        }
        let views = |channel: Snowflake| -> Result<BTreeSet<_>, Error> {
            let rules: Rules = self.get(&format!("/channels/{channel}"))?;
            let views = rules.permission_overwrites.iter().map(Overwrite::view);
            Ok(views
                .filter(|(_, allows, denies)| *allows || *denies)
                .collect())
        };
        Ok(views(served.channel)? == views(self.home_channel())?)
    }

    /// Whether a message in this place gets a thread of its own.
    ///
    /// # Errors
    /// As [`verify_place`](Self::verify_place), when the place is not known yet.
    pub fn starts_threads(&self, id: Snowflake) -> Result<bool, Error> {
        if !self.whole_server() {
            return Ok(id == self.home_channel());
        }
        Ok(self.known(id).map_or_else(|| self.serve(id), Ok)?.kind == ChannelKind::Text)
    }

    /// The current name of the channel that holds a place.
    ///
    /// # Errors
    /// As [`verify_place`](Self::verify_place), or a place without a name.
    pub fn channel_name(&self, id: Snowflake) -> Result<String, Error> {
        #[derive(Deserialize)]
        struct Named {
            name: String,
        }
        let channel: Named = self.get(&format!("/channels/{}", self.channel_of(id)?))?;
        Ok(channel.name)
    }

    /// What an earlier check found, without asking whether the scope is still private.
    pub(crate) fn known(&self, id: Snowflake) -> Option<Served> {
        let home = Served {
            kind: ChannelKind::Text,
            channel: id,
            at_home: true,
        };
        let known = self.places().get(&id).copied();
        known.or_else(|| (id == self.home_channel()).then_some(home))
    }

    /// Whether an earlier check or list found the place in the guild. DMs are not kept there.
    pub(crate) fn is_known_in_guild(&self, id: Snowflake) -> bool {
        self.places().contains_key(&id)
    }

    fn serve(&self, id: Snowflake) -> Result<Served, Error> {
        let whole = self.whole_server();
        let known = if whole {
            self.places().get(&id).copied()
        } else {
            self.known(id)
        };
        if let Some(known) = known {
            if !whole {
                self.verify_private()?;
            }
            return Ok(known);
        }
        let place: Place = self.get(&format!("/channels/{id}"))?;
        if place.id != id {
            return Err(Error::InvalidResponse);
        }
        if place.kind == DIRECT_MESSAGE {
            let allowed = place.guild_id.is_none()
                && matches!(place.recipients.as_slice(), [user] if self.user_allowed(user.id));
            return if allowed {
                Ok(Served {
                    kind: ChannelKind::DirectMessage,
                    channel: id,
                    at_home: true,
                })
            } else {
                Err(Error::Privacy("the direct message channel is not allowed"))
            };
        }
        let served = self.within(&place).ok_or(Error::Outside(if whole {
            "the place is outside the served server or holds no messages"
        } else {
            "the place is outside the served channel or allowed DMs"
        }))?;
        if !whole {
            self.verify_private()?;
        }
        self.places().insert(id, served);
        Ok(served)
    }

    /// The conversation a guild place holds, or None when it is not served.
    fn within(&self, place: &Place) -> Option<Served> {
        if place.guild_id != Some(self.guild()) {
            return None;
        }
        let (kind, channel) = match place.kind {
            TEXT | ANNOUNCEMENT => (ChannelKind::Text, place.id),
            VOICE | STAGE => (ChannelKind::Chat, place.id),
            ANNOUNCEMENT_THREAD | PUBLIC_THREAD | PRIVATE_THREAD => {
                (ChannelKind::Thread, place.parent_id?)
            }
            _ => return None,
        };
        let at_home = channel == self.home_channel()
            && (place.kind == PUBLIC_THREAD || kind == ChannelKind::Text);
        (self.whole_server() || at_home).then_some(Served {
            kind,
            channel,
            at_home,
        })
    }

    fn places(&self) -> MutexGuard<'_, HashMap<Snowflake, Served>> {
        self.places.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Lists every channel of the guild, also those without messages.
    ///
    /// # Errors
    /// Discord API failure or an invalid response.
    pub fn channels(&self) -> Result<Vec<ServerChannel>, Error> {
        self.get(&format!("/guilds/{}/channels", self.guild()))
    }

    /// Creates a channel. Unless it is for everyone in the server, the people who can read the
    /// home channel can read it.
    ///
    /// # Errors
    /// A Discord rejection, or [`Error::Uncertain`] when the answer was lost.
    pub fn create_channel(
        &self,
        name: &str,
        kind: NewKind,
        topic: Option<&str>,
        everyone: bool,
    ) -> Result<ServerChannel, Error> {
        #[derive(Deserialize)]
        struct Rules {
            permission_overwrites: Value,
        }
        let mut wanted = json!({"name":name,"type":kind.number()});
        if let Some(topic) = topic {
            wanted["topic"] = json!(topic);
        }
        if !everyone {
            let home: Rules = self.get(&format!("/channels/{}", self.home_channel()))?;
            wanted["permission_overwrites"] = home.permission_overwrites;
        }
        let path = format!("/guilds/{}/channels", self.guild());
        self.request(&Method::POST, &path, &[], Some(&wanted))
            .map_err(uncertain)
    }

    /// Discovers a channel's archived threads in one of its [`archives`](ServerChannel::archives).
    /// Of the private ones, a bot that may not manage threads finds those it is a member of.
    ///
    /// # Errors
    /// A privacy refusal, malformed pagination or Discord API failure.
    pub fn archived_threads(
        &self,
        channel: Snowflake,
        archive: &str,
    ) -> Result<Vec<Thread>, Error> {
        if !self.whole_server() {
            self.verify_place(channel)?;
        }
        let list = format!("threads/archived/{archive}");
        let listed = self.archive_pages(channel, &list, |thread| {
            thread.thread_metadata.archive_timestamp.clone()
        });
        match listed {
            Err(Error::Http { status: 403, .. }) if archive == PRIVATE => {
                let list = format!("users/@me/threads/archived/{archive}");
                self.archive_pages(channel, &list, |thread| thread.id)
            }
            listed => listed,
        }
    }

    /// Reads a list to its end. Each page starts before the position of the last thread.
    fn archive_pages<P: PartialOrd + ToString>(
        &self,
        channel: Snowflake,
        archive: &str,
        position: impl Fn(&ArchivedThread) -> P,
    ) -> Result<Vec<Thread>, Error> {
        let path = format!("/channels/{channel}/{archive}");
        let mut before: Option<P> = None;
        let mut threads = Vec::new();
        loop {
            let mut query = vec![("limit", "100".to_owned())];
            if let Some(before) = &before {
                query.push(("before", before.to_string()));
            }
            let page: ThreadPage = self.request(&Method::GET, &path, &query, None)?;
            for thread in &page.threads {
                if thread.parent_id != channel {
                    return Err(Error::InvalidResponse);
                }
                let place = Place {
                    id: thread.id,
                    guild_id: Some(self.guild()),
                    parent_id: Some(channel),
                    kind: thread.kind,
                    recipients: Vec::new(),
                };
                if let Some(served) = self.within(&place) {
                    self.places().insert(thread.id, served);
                    threads.push(Thread {
                        id: thread.id,
                        channel,
                    });
                }
            }
            if !page.has_more {
                return Ok(threads);
            }
            let last = position(page.threads.last().ok_or(Error::InvalidResponse)?);
            if before.is_some_and(|previous| previous <= last) {
                return Err(Error::InvalidResponse);
            }
            before = Some(last);
        }
    }

    /// Lists the active threads that are served.
    ///
    /// # Errors
    /// A privacy refusal or Discord API failure.
    pub fn active_threads(&self) -> Result<Vec<Thread>, Error> {
        if !self.whole_server() {
            self.verify_private()?;
        }
        let page: ActiveThreads = self.get(&format!("/guilds/{}/threads/active", self.guild()))?;
        let mut places = self.places();
        let threads = page.threads.iter().filter_map(|thread| {
            let served = self.within(thread)?;
            places.insert(thread.id, served);
            (served.kind == ChannelKind::Thread).then_some(Thread {
                id: thread.id,
                channel: served.channel,
            })
        });
        Ok(threads.collect())
    }

    /// Starts a thread attached to a message. Discord hides it after so many minutes without
    /// a message.
    ///
    /// # Errors
    /// A place without threads, a privacy refusal, a Discord rejection or an invalid response.
    pub fn create_thread(
        &self,
        channel: Snowflake,
        message: Snowflake,
        name: &str,
        minutes: u32,
    ) -> Result<Snowflake, Error> {
        if self.verify_place(channel)? != ChannelKind::Text {
            return Err(Error::Privacy("the place cannot hold threads"));
        }
        let thread: Place = self.request(
            &Method::POST,
            &format!("/channels/{channel}/messages/{message}/threads"),
            &[],
            Some(&json!({"name":name,"auto_archive_duration":minutes})),
        )?;
        let served = self.within(&thread).ok_or(Error::InvalidResponse)?;
        if served.kind != ChannelKind::Thread || served.channel != channel {
            return Err(Error::InvalidResponse);
        }
        Ok(thread.id)
    }
}
