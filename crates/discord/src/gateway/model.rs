//! Gateway dispatch payloads consumed by the application.

use std::fmt;

use serde::Deserialize;
use serde_json::Value;

use crate::Snowflake;

/// A Discord user referenced in a dispatch.
#[derive(Debug, Deserialize)]
pub struct User {
    pub id: Snowflake,
    #[serde(default)]
    pub bot: bool,
    pub username: Option<String>,
    pub global_name: Option<String>,
}

impl User {
    /// The name Discord shows, or the ID when the payload carries no name.
    #[must_use]
    pub fn display_name(&self) -> String {
        self.global_name
            .as_ref()
            .or(self.username.as_ref())
            .map_or_else(|| self.id.to_string(), Clone::clone)
    }
}

/// A file attached to a Discord message. Its URL can carry signed query parameters.
#[derive(Deserialize)]
pub struct Attachment {
    pub id: Snowflake,
    pub filename: String,
    pub url: String,
    pub size: u64,
    pub content_type: Option<String>,
}

impl fmt::Debug for Attachment {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Attachment")
            .field("id", &self.id)
            .field("size", &self.size)
            .finish_non_exhaustive()
    }
}

/// The nonce echoed by Discord for a created message.
#[derive(Deserialize)]
#[serde(untagged)]
pub enum MessageNonce {
    Text(String),
    Number(i64),
}

impl fmt::Debug for MessageNonce {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("MessageNonce(..)")
    }
}

/// A newly received message.
#[derive(Deserialize)]
pub struct MessageCreate {
    pub message_reference: Option<crate::ReplyReference>,
    pub id: Snowflake,
    pub channel_id: Snowflake,
    pub guild_id: Option<Snowflake>,
    pub author: User,
    #[serde(default)]
    pub content: String,
    #[serde(default)]
    pub attachments: Vec<Attachment>,
    pub webhook_id: Option<Snowflake>,
    pub nonce: Option<MessageNonce>,
    #[serde(rename = "type", default)]
    pub kind: u8,
}

impl fmt::Debug for MessageCreate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MessageCreate")
            .field("id", &self.id)
            .field("channel_id", &self.channel_id)
            .finish_non_exhaustive()
    }
}

/// A removed message.
#[derive(Debug, Deserialize)]
pub struct MessageDelete {
    pub id: Snowflake,
    pub channel_id: Snowflake,
    pub guild_id: Option<Snowflake>,
}

/// The guild membership fields needed to identify an interaction's sender.
#[derive(Debug, Deserialize)]
pub struct Member {
    pub user: User,
}

/// A reference to a message or channel in an interaction.
#[derive(Debug, Deserialize)]
pub struct ResourceId {
    pub id: Snowflake,
}

/// An interaction delivered by Discord. The renderer owns the component or modal data.
#[derive(Deserialize)]
pub struct InteractionCreate {
    pub id: Snowflake,
    pub application_id: Snowflake,
    #[serde(rename = "type")]
    pub kind: u8,
    pub guild_id: Option<Snowflake>,
    pub channel_id: Option<Snowflake>,
    pub channel: Option<ResourceId>,
    pub member: Option<Member>,
    pub user: Option<User>,
    pub message: Option<ResourceId>,
    /// The language of the person's Discord, such as `ko` or `en-US`.
    pub locale: Option<String>,
    pub token: String,
    pub data: Option<Value>,
}

impl fmt::Debug for InteractionCreate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("InteractionCreate")
            .field("id", &self.id)
            .field("kind", &self.kind)
            .finish_non_exhaustive()
    }
}

/// A channel change that calls for refreshing permission information.
#[derive(Debug, Deserialize)]
pub struct ChannelUpdate {
    pub id: Snowflake,
    pub guild_id: Option<Snowflake>,
}

/// A guild role change that can affect effective channel permissions.
#[derive(Debug, Deserialize)]
pub struct GuildRoleUpdate {
    pub guild_id: Snowflake,
}

/// The archive status and timing fields of a thread.
#[derive(Deserialize)]
pub struct ThreadMetadata {
    pub archived: bool,
    pub archive_timestamp: Option<String>,
}

impl fmt::Debug for ThreadMetadata {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ThreadMetadata")
            .field("archived", &self.archived)
            .finish_non_exhaustive()
    }
}

/// A created, changed or listed thread.
#[derive(Debug, Deserialize)]
pub struct Thread {
    pub id: Snowflake,
    pub guild_id: Option<Snowflake>,
    pub parent_id: Option<Snowflake>,
    #[serde(rename = "type")]
    pub kind: u8,
    pub thread_metadata: Option<ThreadMetadata>,
}

/// A deleted thread.
#[derive(Debug, Deserialize)]
pub struct ThreadDelete {
    pub id: Snowflake,
    pub guild_id: Snowflake,
    pub parent_id: Snowflake,
}

/// The active threads for a guild or the listed parent channels.
#[derive(Debug, Deserialize)]
pub struct ThreadListSync {
    pub guild_id: Snowflake,
    pub channel_ids: Option<Vec<Snowflake>>,
    pub threads: Vec<Thread>,
}

/// A guild coming online with its current active threads.
#[derive(Debug, Deserialize)]
pub struct GuildCreate {
    pub id: Snowflake,
    #[serde(default)]
    pub threads: Vec<Thread>,
}

/// A typed dispatch. READY metadata is carried by the enclosing checkpoint.
#[derive(Debug)]
pub enum Event {
    Ready,
    Resumed,
    MessageCreate(MessageCreate),
    MessageDelete(MessageDelete),
    InteractionCreate(Box<InteractionCreate>),
    GuildCreate(GuildCreate),
    GuildRoleUpdate(GuildRoleUpdate),
    ChannelUpdate(ChannelUpdate),
    ThreadCreate(Thread),
    ThreadUpdate(Thread),
    ThreadDelete(ThreadDelete),
    ThreadListSync(ThreadListSync),
    /// The caller still records this sequence as handled.
    Ignored,
}
