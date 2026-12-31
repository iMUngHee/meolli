//! Discord REST and Gateway transport.

mod api;
mod attachments;
mod channels;
mod furnish;
mod limits;
mod rest;
mod setup;
mod webhook;

pub mod gateway;

pub use attachments::{Attachments, Outgoing, Upload};
pub use channels::{ChannelKind, NewKind, ServerChannel, Thread, same_name};
pub use furnish::Furnished;
pub use rest::{
    ARCHIVED_THREAD, CallbackOutcome, GatewayInfo, GatewayLimit, IncomingMessage, is_written,
};
pub use setup::{Provision, Setup, SetupTarget};

use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::io::Read;
use std::net::SocketAddr;
use std::num::NonZeroU64;
use std::str::FromStr;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use reqwest::blocking::{Client, Response};
use reqwest::header::{AUTHORIZATION, HeaderMap, HeaderValue, RETRY_AFTER};
use reqwest::{Method, StatusCode, Url};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize, Serializer};
use serde_json::{Value, json};

const API: &str = "https://discord.com/api/v10";
const VIEW_CHANNEL: u64 = 1 << 10;
const ADMINISTRATOR: u64 = 1 << 3;
/// How long a request without files may take.
const TIMEOUT: Duration = Duration::from_secs(15);
const MAX_REPLY_BYTES: u64 = 512 * 1024;

/// An ID accepted by Discord's REST routes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Deserialize)]
#[serde(try_from = "String")]
pub struct Snowflake(NonZeroU64);

impl FromStr for Snowflake {
    type Err = Error;

    fn from_str(text: &str) -> Result<Self, Error> {
        if text.starts_with('0') || !text.bytes().all(|c| c.is_ascii_digit()) {
            return Err(Error::InvalidId);
        }
        text.parse().map(Self).map_err(|_source| Error::InvalidId)
    }
}

impl TryFrom<String> for Snowflake {
    type Error = Error;

    fn try_from(text: String) -> Result<Self, Error> {
        text.parse()
    }
}

impl fmt::Display for Snowflake {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

impl Serialize for Snowflake {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl Snowflake {
    /// UTC milliseconds embedded in this identifier.
    #[must_use]
    pub fn timestamp_ms(self) -> u64 {
        (self.0.get() >> 22) + 1_420_070_400_000
    }

    /// A starting cursor for a timestamp inside Discord's Snowflake epoch.
    #[must_use]
    pub fn after_time(ms: u64) -> Option<Self> {
        let ticks = ms.checked_sub(1_420_070_400_000)?;
        (ticks <= (u64::MAX >> 22))
            .then_some(ticks << 22)
            .and_then(NonZeroU64::new)
            .map(Self)
    }
}

/// What the bot serves: one private channel of a guild, or all of the guild.
///
/// Unknown fields are ignored, because older configurations also name agents.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Target {
    guild: Snowflake,
    channel: Snowflake,
    allowed_users: Vec<Snowflake>,
    /// Serves every channel of the guild. The channel above stays the home of notices and rooms.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    whole_server: bool,
}

/// Discord failures with diagnostic details safe to print.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// A route ID failed validation.
    #[error("invalid Discord ID")]
    InvalidId,
    /// The configured token could not be used as an HTTP header.
    #[error("invalid Discord bot token")]
    InvalidToken,
    /// An HTTP request or client setup failed.
    #[error("Discord transport failed")]
    Transport,
    /// The request may have reached Discord.
    #[error("Discord create may have succeeded; check the channel before posting again")]
    UncertainCreate,
    /// The answer to a change was lost.
    #[error("Discord may have made the change; look before making it again")]
    Uncertain,
    /// An explicit Discord refusal.
    #[error("Discord refused the request with HTTP {status} (code {code:?})")]
    Http {
        /// HTTP status.
        status: u16,
        /// Discord's numerical API error code, when provided.
        code: Option<u64>,
        /// Discord's explanation. It can quote the request, so it is not printed with the error.
        detail: Option<String>,
    },
    /// A response was too large or did not have the expected fields.
    #[error("invalid Discord response")]
    InvalidResponse,
    /// The channel's permissions could not be shown to meet the test contract.
    #[error("Discord test channel privacy check refused the request: {0}")]
    Privacy(&'static str),
    /// The place is not one of those the bot serves.
    #[error("Discord place is not served: {0}")]
    Outside(&'static str),
    /// The message is not editable through this test connection.
    #[error("Discord message does not belong to this bot in the configured test channel")]
    NotOwned,
    /// Discord setup requires user input or a change to the selected target.
    #[error("{0}")]
    Setup(&'static str),
    /// The bot is in more than one server.
    #[error("the bot is in several servers; choose one with --guild: {0}")]
    SeveralGuilds(String),
    /// Effective permissions are missing on the selected private channel.
    #[error("the private channel is missing bot permissions: {0}")]
    SetupPermissions(String),
    /// The payload does not contain the render marker.
    #[error("Discord payload is missing its send marker")]
    MissingMarker,
    /// The edit would change the send marker.
    #[error("Discord edit would change the message's send marker")]
    ChangedMarker,
    /// A file to send is gone or cannot be opened.
    #[error("the attached file {0} cannot be read")]
    Unreadable(String),
    /// System randomness was unavailable for the create nonce.
    #[error("could not create a Discord send nonce")]
    Nonce,
}

impl Error {
    /// Whether repeating the same request cannot succeed until a person changes something.
    #[must_use]
    pub fn is_refusal(&self) -> bool {
        match self {
            // 30046: a message older than an hour spent its edit budget, which refills.
            Self::Http {
                code: Some(30_046), ..
            }
            | Self::Transport
            | Self::UncertainCreate
            | Self::Uncertain
            | Self::InvalidResponse
            | Self::Nonce => false,
            Self::Http { status, .. } => (400..500).contains(status) && *status != 429,
            _ => true,
        }
    }

    /// What Discord says is wrong with a refused request.
    #[must_use]
    pub fn detail(&self) -> Option<&str> {
        match self {
            Self::Http { detail, .. } => detail.as_deref(),
            _ => None,
        }
    }

    /// The error with what Discord says is wrong. It can quote the request, so it is only for
    /// whoever made that.
    #[must_use]
    pub fn explained(&self) -> String {
        match self.detail() {
            Some(detail) => format!("{self}: {detail}"),
            None => self.to_string(),
        }
    }

    /// Whether Discord says that the requested object does not exist.
    #[must_use]
    pub fn is_missing(&self) -> bool {
        matches!(self, Self::Http { status: 404, .. })
    }
}

/// A message created or edited in the configured channel.
#[derive(Debug)]
pub struct Receipt {
    /// The ID returned by Discord.
    pub id: Snowflake,
    /// The files its components show, each ID by its name.
    pub files: BTreeMap<String, Snowflake>,
}

/// The message a Discord reply points to. A forward is not a reply.
#[derive(Debug, serde::Deserialize)]
pub struct ReplyReference {
    pub message_id: Option<Snowflake>,
}

impl ReplyReference {
    /// Only a reply identifies a recipient. Other messages can reference posts too.
    #[must_use]
    pub fn target(kind: u8, reference: Option<&Self>) -> Option<Snowflake> {
        reference.filter(|_| kind == 19).and_then(|r| r.message_id)
    }
}

/// A previously posted Discord message confirmed to belong to this bot.
#[derive(Debug)]
pub struct EditableMessage {
    place: Snowflake,
    id: Snowflake,
    marker: u32,
    body: Value,
}

impl EditableMessage {
    /// The marker carried by the original first component.
    #[must_use]
    pub fn marker(&self) -> u32 {
        self.marker
    }

    /// The components and flags from the original message. It shows its files by name, so an
    /// edit without [`Attachments`] can send it back.
    #[must_use]
    pub fn body(&self) -> &Value {
        &self.body
    }
}

/// A REST client for the served channel or guild, the threads in it and allowed DMs.
#[derive(Debug)]
pub struct DiscordClient {
    http: Client,
    callbacks: Client,
    limits: limits::Limits,
    endpoint: String,
    target: Target,
    bot: OnceLock<Snowflake>,
    /// Places seen in the served scope. A thread never changes its parent, and a channel
    /// never its guild.
    places: Mutex<HashMap<Snowflake, channels::Served>>,
    /// The webhook of each channel that posts under the sessions' names, once found.
    hooks: Mutex<HashMap<Snowflake, webhook::Hook>>,
    faces: OnceLock<Vec<Snowflake>>,
}

impl DiscordClient {
    /// Creates a client using the bot token supplied by its caller.
    ///
    /// # Errors
    ///
    /// An invalid token or HTTP client setup failure.
    pub fn new(target: Target, token: &str) -> Result<Self, Error> {
        Self::at(target, token, API)
    }

    /// Uses an explicit local Discord emulator on a numeric loopback address.
    ///
    /// # Errors
    ///
    /// The URL is outside loopback, the token is invalid or HTTP client setup fails.
    pub fn loopback(target: Target, token: &str, endpoint: &str) -> Result<Self, Error> {
        let address = endpoint
            .strip_prefix("http://")
            .and_then(|address| address.parse::<SocketAddr>().ok());
        if !address.is_some_and(|address| address.ip().is_loopback()) {
            return Err(Error::Setup("the Discord emulator must be on loopback"));
        }
        Self::at(target, token, endpoint)
    }

    fn at(target: Target, token: &str, endpoint: &str) -> Result<Self, Error> {
        if token.trim().is_empty() {
            return Err(Error::InvalidToken);
        }
        let mut auth = HeaderValue::from_str(&format!("Bot {}", token.trim()))
            .map_err(|_source| Error::InvalidToken)?;
        auth.set_sensitive(true);
        let mut headers = HeaderMap::new();
        headers.insert(AUTHORIZATION, auth);
        let http = Self::http_builder(endpoint)
            .default_headers(headers)
            .build()
            .map_err(|_source| Error::Transport)?;
        let callbacks = Self::http_builder(endpoint)
            .build()
            .map_err(|_source| Error::Transport)?;
        Ok(Self {
            http,
            callbacks,
            limits: limits::Limits::default(),
            endpoint: endpoint.to_owned(),
            target,
            bot: OnceLock::new(),
            places: Mutex::default(),
            hooks: Mutex::default(),
            faces: OnceLock::new(),
        })
    }

    fn http_builder(endpoint: &str) -> reqwest::blocking::ClientBuilder {
        Client::builder()
            .user_agent(concat!(
                "DiscordBot (https://github.com/iMUngHee/meolli, ",
                env!("CARGO_PKG_VERSION"),
                ")"
            ))
            .https_only(endpoint.starts_with("https:"))
            .no_proxy()
            .timeout(TIMEOUT)
            .retry(reqwest::retry::never())
            .redirect(reqwest::redirect::Policy::none())
    }

    /// Posts a rendered message to the private test channel.
    ///
    /// # Errors
    ///
    /// A refused privacy check, invalid payload, Discord refusal, or transport error.
    pub fn post<'a>(&self, message: impl Into<Outgoing<'a>>) -> Result<Receipt, Error> {
        self.post_in(self.target.channel, message, &nonce()?)
    }

    /// Creates a message in a served place using the stored send nonce.
    ///
    /// It notifies only the people its body allows mentions for.
    ///
    /// # Errors
    /// A privacy refusal, invalid body, Discord rejection or uncertain create.
    pub fn post_in<'a>(
        &self,
        place: Snowflake,
        message: impl Into<Outgoing<'a>>,
        nonce: &str,
    ) -> Result<Receipt, Error> {
        let message = message.into();
        if nonce.is_empty() || nonce.len() > 25 || !nonce.bytes().all(|c| c.is_ascii_alphanumeric())
        {
            return Err(Error::Nonce);
        }
        let mut body = new_message(message)?;
        body["nonce"] = json!(nonce);
        body["enforce_nonce"] = json!(true);
        let path = format!("/channels/{place}/messages");
        let message = Outgoing {
            body: &body,
            ..message
        };
        self.mutate(place, &Method::POST, &path, &[], message)
    }

    /// Reads an existing bot-owned message and its marker.
    ///
    /// # Errors
    ///
    /// When the message does not belong to this bot, lacks its marker or cannot be read.
    pub fn editable(&self, id: Snowflake) -> Result<EditableMessage, Error> {
        self.editable_in(self.target.channel, id)
    }

    /// Reads a bot-owned message in the indicated place.
    ///
    /// # Errors
    /// An inaccessible message, an ownership mismatch or a missing marker.
    pub fn editable_in(&self, place: Snowflake, id: Snowflake) -> Result<EditableMessage, Error> {
        if place != self.target.channel {
            self.verify_place(place)?;
        }
        let bot = self.bot_id()?;
        let current: ExistingMessage = self.get(&format!("/channels/{place}/messages/{id}"))?;
        if current.id != id || current.channel_id != place || current.author.id != bot {
            return Err(Error::NotOwned);
        }
        let mut body = json!({"flags": 32768, "components": current.components});
        attachments::name_held(&mut body);
        let marker = marker(&body)?;
        Ok(EditableMessage {
            place,
            id,
            marker,
            body,
        })
    }

    /// Edits the verified message, preserving its send marker.
    ///
    /// # Errors
    ///
    /// A changed marker, refused privacy check, Discord refusal, or transport error.
    pub fn edit<'a>(
        &self,
        current: &EditableMessage,
        message: impl Into<Outgoing<'a>>,
    ) -> Result<Receipt, Error> {
        self.edit_in(current.place, current.id, current.marker, message)
    }

    /// Edits a message this bot posted with a known marker, without reading it first.
    ///
    /// # Errors
    ///
    /// A changed marker, refused privacy check, Discord refusal, or transport error.
    pub fn edit_in<'a>(
        &self,
        place: Snowflake,
        id: Snowflake,
        sent: u32,
        message: impl Into<Outgoing<'a>>,
    ) -> Result<Receipt, Error> {
        let message = message.into();
        if marker(message.body)? != sent {
            return Err(Error::ChangedMarker);
        }
        let path = format!("/channels/{place}/messages/{id}");
        self.edit_at(place, id, &path, &[], message)
    }

    fn edit_at(
        &self,
        place: Snowflake,
        id: Snowflake,
        path: &str,
        query: &[(&str, String)],
        message: Outgoing<'_>,
    ) -> Result<Receipt, Error> {
        let mut body = json!({"flags": 32768, "allowed_mentions": mention_settings(), "components": message.body["components"]});
        if let Some(files) = message.files {
            body["attachments"] = files.listed();
        }
        let message = Outgoing {
            body: &body,
            ..message
        };
        let result = self.mutate(place, &Method::PATCH, path, query, message)?;
        if result.id != id {
            return Err(Error::InvalidResponse);
        }
        Ok(result)
    }

    fn verify_private(&self) -> Result<(), Error> {
        let bot = self.bot_id()?;
        let guild: Guild = self.get(&format!("/guilds/{}", self.target.guild))?;
        let channel: Channel = self.get(&format!("/channels/{}", self.target.channel))?;
        let everyone_denied = channel.permission_overwrites.iter().any(|entry| {
            entry.id == guild.id && entry.kind == 0 && entry.deny.0 & VIEW_CHANNEL != 0
        });
        let view_grants = || {
            channel
                .permission_overwrites
                .iter()
                .filter(|entry| entry.allow.0 & VIEW_CHANNEL != 0)
        };
        if guild.id != self.target.guild
            || channel.id != self.target.channel
            || channel.guild_id != guild.id
            || channel.kind != 0
        {
            return Err(Error::Privacy(
                "the channel does not match the configured guild text channel",
            ));
        }
        self.verify_trusted_guild(&guild, bot)?;
        if !everyone_denied {
            return Err(Error::Privacy(
                "the channel does not deny viewing to everyone",
            ));
        }
        if channel
            .permission_overwrites
            .iter()
            .any(|entry| !matches!(entry.kind, 0 | 1))
        {
            return Err(Error::Privacy("Discord reported an unknown overwrite type"));
        }
        if view_grants().any(|entry| entry.kind == 0) {
            return Err(Error::Privacy("the channel grants VIEW_CHANNEL to a role"));
        }
        if view_grants()
            .any(|entry| entry.id != bot && !self.target.allowed_users.contains(&entry.id))
        {
            return Err(Error::Privacy(
                "the channel grants VIEW_CHANNEL to an unlisted member",
            ));
        }
        Ok(())
    }

    fn verify_trusted_guild(&self, guild: &Guild, bot: Snowflake) -> Result<(), Error> {
        if !self.target.allowed_users.contains(&guild.owner_id) {
            return Err(Error::Privacy(
                "the guild owner is not in the configured allow list",
            ));
        }
        if !guild.roles.iter().any(|role| role.id == guild.id) {
            return Err(Error::Privacy(
                "Discord did not report the guild's everyone role",
            ));
        }
        // An administrator sees the private channel, which matters only where privacy is asked for.
        let administered = guild
            .roles
            .iter()
            .any(|role| role.permissions.0 & ADMINISTRATOR != 0 && role.tags.bot_id != Some(bot));
        if administered && !self.whole_server() {
            return Err(Error::Privacy(
                "the test guild has a role with ADMINISTRATOR",
            ));
        }
        Ok(())
    }

    fn get<T: DeserializeOwned>(&self, path: &str) -> Result<T, Error> {
        self.request(&Method::GET, path, &[], None)
    }

    /// Sends a request that is safe to repeat after a rate limit.
    fn request<T: DeserializeOwned>(
        &self,
        method: &Method,
        path: &str,
        query: &[(&str, String)],
        body: Option<&Value>,
    ) -> Result<T, Error> {
        self.limited(method, path, query, body.map(Outgoing::from), || Ok(()))
    }

    /// Creates or edits a message, checking the place again before every attempt.
    fn mutate(
        &self,
        place: Snowflake,
        method: &Method,
        path: &str,
        query: &[(&str, String)],
        message: Outgoing<'_>,
    ) -> Result<Receipt, Error> {
        let create = *method == Method::POST;
        let mut sent = false;
        let result = self.limited(method, path, query, Some(message), || {
            sent = false;
            self.verify_place(place)?;
            sent = true;
            Ok(())
        });
        let result = result.and_then(|result: MessageRef| {
            if result.channel_id == place {
                Ok(Receipt {
                    id: result.id,
                    files: attachments::shown(&result.components),
                })
            } else {
                Err(Error::InvalidResponse)
            }
        });
        result.map_err(|error| match error {
            Error::Transport
            | Error::InvalidResponse
            | Error::Http {
                status: 500..=599, ..
            } if create && sent => Error::UncertainCreate,
            other => other,
        })
    }

    fn limited<T: DeserializeOwned>(
        &self,
        method: &Method,
        path: &str,
        query: &[(&str, String)],
        message: Option<Outgoing<'_>>,
        mut before: impl FnMut() -> Result<(), Error>,
    ) -> Result<T, Error> {
        let mut url = Url::parse(&format!("{}{path}", self.endpoint))
            .map_err(|_source| Error::InvalidResponse)?;
        if !query.is_empty() {
            url.query_pairs_mut().extend_pairs(query);
        }
        for attempt in 0..=3 {
            self.limits.wait(method, path);
            before()?;
            // A webhook's token in the path is all the authorization it takes.
            let http = if has_webhook_token(path) {
                &self.callbacks
            } else {
                &self.http
            };
            let mut request = http.request(method.clone(), url.clone());
            if let Some(Outgoing { body, files }) = message {
                request = match files.filter(|files| !files.added.is_empty()) {
                    Some(files) => files.upload(request, body, TIMEOUT)?,
                    None => request.json(body),
                };
            }
            let response = request.send().map_err(|_source| Error::Transport)?;
            let global = response
                .headers()
                .get("x-ratelimit-global")
                .is_some_and(|value| value == "true");
            self.limits.observe(method, path, response.headers());
            match decode_response(response) {
                Err((_, Some(wait))) if attempt < 3 => {
                    tracing::debug!(wait_ms = wait.as_millis(), "Discord rate-limited a request");
                    self.limits.defer(method, path, wait, global);
                }
                result => return result.map_err(|(error, _)| error),
            }
        }
        unreachable!("the last attempt always returns")
    }
}

/// The error of a change that Discord may have made although its answer is missing.
fn uncertain(error: Error) -> Error {
    match error {
        Error::Transport
        | Error::InvalidResponse
        | Error::Http {
            status: 500..=599, ..
        } => Error::Uncertain,
        other => other,
    }
}

/// Whether the path carries a webhook's token. A webhook named by its ID alone needs the bot's.
fn has_webhook_token(path: &str) -> bool {
    path.strip_prefix("/webhooks/")
        .is_some_and(|rest| rest.contains('/'))
}

/// The fields every new message has.
fn new_message(message: Outgoing<'_>) -> Result<Value, Error> {
    marker(message.body)?;
    let mut body = message.body.clone();
    if body["allowed_mentions"].is_null() {
        body["allowed_mentions"] = mention_settings();
    }
    if let Some(files) = message.files.filter(|files| !files.added.is_empty()) {
        body["attachments"] = files.listed();
    }
    Ok(body)
}

fn mention_settings() -> Value {
    json!({"parse": []})
}

fn marker(body: &Value) -> Result<u32, Error> {
    body["components"][0]["id"]
        .as_u64()
        .filter(|n| (1..=2_147_483_647).contains(n))
        .and_then(|n| u32::try_from(n).ok())
        .ok_or(Error::MissingMarker)
}

/// Discord's message about a refused request, with the fields it complains about.
fn explain(refused: &Value) -> Option<String> {
    let message = refused["message"].as_str()?;
    Some(match &refused["errors"] {
        Value::Null => message.to_owned(),
        errors => format!("{message} {errors}"),
    })
}

fn decode_response<T: DeserializeOwned>(
    response: Response,
) -> Result<T, (Error, Option<Duration>)> {
    let status = response.status();
    let wait_header = response
        .headers()
        .get(RETRY_AFTER)
        .and_then(|h| h.to_str().ok())
        .and_then(|s| s.parse::<f64>().ok());
    let mut reader = response.take(MAX_REPLY_BYTES + 1);
    let mut data = Vec::new();
    reader
        .read_to_end(&mut data)
        .map_err(|_source| (Error::InvalidResponse, None))?;
    if data.len() as u64 > MAX_REPLY_BYTES {
        return Err((Error::InvalidResponse, None));
    }
    if status.is_success() {
        let data = if status == StatusCode::NO_CONTENT {
            b"null"
        } else {
            data.as_slice()
        };
        return serde_json::from_slice(data).map_err(|_source| (Error::InvalidResponse, None));
    }
    let refused: Value = serde_json::from_slice(&data).unwrap_or(Value::Null);
    let wait = if status == StatusCode::TOO_MANY_REQUESTS {
        refused["retry_after"]
            .as_f64()
            .or(wait_header)
            .filter(|&n| (0.0..=30.0).contains(&n))
            .and_then(|n| Duration::try_from_secs_f64(n).ok())
    } else {
        None
    };
    Err((
        Error::Http {
            status: status.as_u16(),
            code: refused["code"].as_u64(),
            detail: explain(&refused),
        },
        wait,
    ))
}

/// Generates a nonce suitable for recording before a Discord create.
///
/// # Errors
/// The system randomness source is unavailable.
pub fn nonce() -> Result<String, Error> {
    use std::fmt::Write as _;
    let mut bytes = [0; 12];
    getrandom::fill(&mut bytes).map_err(|_source| Error::Nonce)?;
    let mut nonce = String::with_capacity(24);
    for byte in bytes {
        write!(nonce, "{byte:02x}").expect("writing to a String cannot fail");
    }
    Ok(nonce)
}

#[derive(Deserialize)]
struct User {
    id: Snowflake,
}

#[derive(Deserialize)]
struct Guild {
    id: Snowflake,
    owner_id: Snowflake,
    roles: Vec<Role>,
}

#[derive(Deserialize)]
struct Role {
    id: Snowflake,
    permissions: Permissions,
    #[serde(default)]
    tags: RoleTags,
}

#[derive(Default, Deserialize)]
struct RoleTags {
    /// The bot whose own role this is. Discord gives that role to nobody else.
    bot_id: Option<Snowflake>,
}

#[derive(Deserialize)]
struct Channel {
    id: Snowflake,
    guild_id: Snowflake,
    #[serde(rename = "type")]
    kind: u8,
    permission_overwrites: Vec<Overwrite>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct Overwrite {
    id: Snowflake,
    #[serde(rename = "type")]
    kind: u8,
    allow: Permissions,
    deny: Permissions,
}

impl Overwrite {
    /// Whose sight of the channel it settles, and whether it allows or denies it.
    pub(crate) fn view(&self) -> (Snowflake, bool, bool) {
        let views = |permissions: &Permissions| permissions.0 & VIEW_CHANNEL != 0;
        (self.id, views(&self.allow), views(&self.deny))
    }
}

#[derive(Debug, Deserialize)]
#[serde(try_from = "String")]
struct Permissions(u64);

impl Permissions {
    /// An administrator holds every permission, whichever ones Discord lists.
    fn everything(&self) -> u64 {
        if self.0 & ADMINISTRATOR == 0 {
            self.0
        } else {
            u64::MAX
        }
    }
}

impl TryFrom<String> for Permissions {
    type Error = std::num::ParseIntError;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        text.parse().map(Self)
    }
}

#[derive(Deserialize)]
struct MessageRef {
    id: Snowflake,
    channel_id: Snowflake,
    #[serde(default)]
    components: Vec<Value>,
}

#[derive(Deserialize)]
struct ExistingMessage {
    id: Snowflake,
    channel_id: Snowflake,
    author: User,
    components: Vec<Value>,
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;
    use std::sync::mpsc::{self, Receiver};
    use std::thread;

    use super::*;

    fn target() -> Target {
        serde_json::from_value(json!({"guild":"10","channel":"11","allowed_users":["12"]})).unwrap()
    }

    fn private(guild: &str, deny: &str) -> [(u16, Value); 3] {
        [
            (200, json!({"id":"13"})),
            (
                200,
                json!({"id":"10","owner_id":"12","roles":[{"id":"10","permissions":"0"}]}),
            ),
            (
                200,
                json!({"id":"11","guild_id":guild,"type":0,"permission_overwrites":[
                    {"id":"10","type":0,"allow":"0","deny":deny},
                ]}),
            ),
        ]
    }

    fn message() -> Value {
        json!({"flags":32768,"components":[{"id":7,"type":10,"content":"Hello"}]})
    }

    fn server(replies: Vec<(u16, Value)>) -> (DiscordClient, Receiver<(String, Value)>) {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let endpoint = format!("http://{}", listener.local_addr().unwrap());
        let (sender, received) = mpsc::channel();
        thread::spawn(move || {
            for (status, reply) in replies {
                let (mut stream, _) = listener.accept().unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                let mut reader = BufReader::new(&mut stream);
                let mut request = String::new();
                reader.read_line(&mut request).unwrap();
                let mut size = 0;
                for line in reader.by_ref().lines() {
                    let line = line.unwrap();
                    if line.is_empty() {
                        break;
                    }
                    if let Some((key, value)) = line.split_once(':')
                        && key.eq_ignore_ascii_case("content-length")
                    {
                        size = value.trim().parse::<usize>().unwrap();
                    }
                }
                let mut body = vec![0; size];
                reader.read_exact(&mut body).unwrap();
                let sent = if body.is_empty() {
                    Value::Null
                } else {
                    serde_json::from_slice(&body).unwrap()
                };
                sender.send((request, sent)).unwrap();
                let reply = reply.to_string();
                write!(stream, "HTTP/1.1 {status} Result\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}", reply.len()).unwrap();
            }
        });
        (
            DiscordClient::at(target(), "example-value", &endpoint).unwrap(),
            received,
        )
    }

    #[test]
    fn post_checks_the_guild_and_does_not_issue_a_request_on_mismatch() {
        let (client, requests) = server(private("20", "1024").into());
        assert!(matches!(client.post(&message()), Err(Error::Privacy(_))));
        let received: Vec<_> = requests.into_iter().collect();
        assert_eq!(received.len(), 3);
        assert!(received.iter().all(|(line, _)| line.starts_with("GET ")));
    }

    #[test]
    fn a_rate_limit_cannot_reuse_a_stale_privacy_check() {
        let mut replies = private("10", "1024").to_vec();
        replies.push((429, json!({"retry_after":0})));
        replies.extend_from_slice(&private("10", "0")[1..]);
        let (client, requests) = server(replies);
        assert!(matches!(client.post(&message()), Err(Error::Privacy(_))));
        let received: Vec<_> = requests.into_iter().collect();
        let posts: Vec<_> = received
            .iter()
            .filter(|(line, _)| line.starts_with("POST "))
            .collect();
        assert_eq!(posts.len(), 1);
        assert_eq!(posts[0].1["enforce_nonce"], true);
        assert_eq!(posts[0].1["nonce"].as_str().unwrap().len(), 24);
        assert_eq!(posts[0].1["allowed_mentions"]["parse"], json!([]));
        assert_eq!(posts[0].1["components"][0]["id"], 7);
    }

    #[test]
    fn the_retirement_patch_keeps_the_marker_and_disables_mentions() {
        let mut replies = vec![
            (200, json!({"id":"13"})),
            (
                200,
                json!({"id":"20","channel_id":"11","author":{"id":"13"},"components":[
                    {"type":10,"id":7,"content":"Kept"},
                    {"type":1,"id":1,"components":[{"type":2,"id":2,"label":"Acknowledge"}]}
                ]}),
            ),
        ];
        replies.extend_from_slice(&private("10", "1024")[1..]);
        replies.push((200, json!({"id":"20","channel_id":"11"})));
        let (client, requests) = server(replies);
        let current = client.editable("20".parse().unwrap()).unwrap();
        let mut retired = current.body().clone();
        retired["components"][1]["components"][0]["disabled"] = json!(true);
        retired["allowed_mentions"] = json!({"parse":["everyone"]});
        let result = client.edit(&current, &retired).unwrap();
        assert_eq!(result.id.to_string(), "20");
        let (line, patch) = requests.into_iter().last().unwrap();
        assert!(line.starts_with("PATCH /channels/11/messages/20 "));
        assert_eq!(patch["allowed_mentions"]["parse"], json!([]));
        assert_eq!(
            patch["components"][0],
            json!({"id":7,"type":10,"content":"Kept"})
        );
        assert_eq!(patch["components"][1]["components"][0]["disabled"], true);
    }

    #[test]
    fn post_confirms_a_created_message_in_the_configured_channel() {
        let mut replies = private("10", "1024").to_vec();
        replies.push((200, json!({"id":"20","channel_id":"11"})));
        let (client, requests) = server(replies);
        let receipt = client.post(&message()).unwrap();
        assert_eq!(receipt.id.to_string(), "20");
        let (route, body) = requests.into_iter().last().unwrap();
        assert!(route.starts_with("POST /channels/11/messages "));
        assert_eq!(body["flags"], 32768);
        assert_eq!(body["components"][0]["content"], "Hello");
    }

    #[test]
    fn a_http_error_never_exposes_the_http_body() {
        let mut replies = private("10", "1024").to_vec();
        replies.push((
            403,
            json!({"code":50013,"message":"example-value response details"}),
        ));
        let (client, _requests) = server(replies);
        let error = client.post(&message()).unwrap_err().to_string();
        assert!(error.contains("403") && error.contains("50013"));
        assert!(!error.contains("example-value") && !error.contains("response details"));
    }
}
