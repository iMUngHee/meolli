//! A stateful Discord with one private channel, its threads and one person.
//!
//! Tests drive it from ordinary threads while the service under test runs against it.

use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use axum::body::Bytes;
use axum::extract::State as Shared;
use axum::http::{Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::{Json, Router};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::watch;
use tokio_tungstenite::accept_async;
use tokio_tungstenite::tungstenite::protocol::Message;

pub const GUILD: u64 = 10;
pub const HOME: u64 = 11;
pub const PERSON: u64 = 12;
pub const BOT: u64 = 13;
/// The webhook under whose token sessions post.
pub const HOOK: u64 = 15;
/// The emoji that serves as every session's avatar.
pub const FACE: u64 = 16;
const HOOK_TOKEN: &str = "hook-token";
/// Where sessions post. Their edits go to `/messages/{id}` below it.
pub const SPOKEN: &str = "/webhooks/15/hook-token";
/// A guild channel the service does not serve.
pub const ELSEWHERE: u64 = 14;
/// Added to a person's ID, this gives the ID of their direct message channel with the bot.
const DIRECT: u64 = 1000;

const EPOCH_MS: u64 = 1_420_070_400_000;
const VIEW_CHANNEL: &str = "1024";

/// The direct message channel between a person and the bot.
#[must_use]
pub const fn direct(person: u64) -> u64 {
    DIRECT + person
}

/// The person at the other end of a direct message channel.
fn recipient(place: u64) -> Option<u64> {
    place.checked_sub(DIRECT).filter(|person| *person < DIRECT)
}

/// A deviation from normal service for the requests it matches.
#[derive(Debug, Clone)]
pub struct Fault {
    pub method: &'static str,
    /// The start of the request target.
    pub path: String,
    /// The person the request has to name, if it matters.
    pub person: Option<String>,
    /// The refusal to answer with. None delays the ordinary answer.
    pub refusal: Option<(u16, u64)>,
    /// Does what was asked before refusing.
    pub lost: bool,
    pub delay: Duration,
    /// How many requests it applies to. None keeps it until [`World::heal`].
    pub times: Option<usize>,
}

impl Fault {
    #[must_use]
    pub fn refuse(method: &'static str, path: impl Into<String>, status: u16, code: u64) -> Self {
        Self {
            method,
            path: path.into(),
            person: None,
            refusal: Some((status, code)),
            lost: false,
            delay: Duration::ZERO,
            times: None,
        }
    }

    #[must_use]
    pub fn slow(method: &'static str, path: impl Into<String>, delay: Duration) -> Self {
        Self {
            method,
            path: path.into(),
            person: None,
            refusal: None,
            lost: false,
            delay,
            times: None,
        }
    }

    /// Serves the request, but answers as if it had failed on the way.
    #[must_use]
    pub fn lose_reply(method: &'static str, path: impl Into<String>) -> Self {
        Self {
            lost: true,
            ..Self::refuse(method, path, 502, 0)
        }
    }

    /// Limits the fault to requests that open this person's direct message channel.
    #[must_use]
    pub fn naming(mut self, person: u64) -> Self {
        self.person = Some(person.to_string());
        self
    }

    #[must_use]
    pub fn times(mut self, times: usize) -> Self {
        self.times = Some(times);
        self
    }
}

/// One request the service made.
#[derive(Debug, Clone)]
pub struct Seen {
    pub method: String,
    pub target: String,
    pub body: Value,
    pub received: Instant,
    pub answered: Option<Instant>,
}

#[derive(Debug)]
struct Guild {
    threads: BTreeSet<u64>,
    /// The threads that only the archive listing names.
    archived: BTreeSet<u64>,
    messages: BTreeMap<u64, BTreeMap<u64, Value>>,
    public: bool,
    /// Whether the home channel has the webhook.
    hook: bool,
    /// What setup changed about the server, the channel, the bot, its application and webhook.
    look: BTreeMap<&'static str, Value>,
    emojis: Vec<String>,
    pins: Vec<u64>,
    /// How many more requests for messages find none.
    hidden: usize,
    /// Another role (type 0) or member (type 1) that may view the home channel.
    viewer: Option<(u8, u64)>,
    /// How many more sessions Discord allows today.
    identifies: u32,
    /// The place and message each interaction came from.
    interactions: BTreeMap<u64, (u64, u64)>,
    faults: Vec<Fault>,
    seen: Vec<Seen>,
    events: Vec<(&'static str, Value)>,
    session: u64,
    forget_session: bool,
    last_id: u64,
}

impl Default for Guild {
    fn default() -> Self {
        Self {
            threads: BTreeSet::new(),
            archived: BTreeSet::new(),
            messages: BTreeMap::new(),
            public: false,
            hook: false,
            look: BTreeMap::new(),
            emojis: vec!["meolli_teal".into()],
            pins: Vec::new(),
            hidden: 0,
            viewer: None,
            identifies: 900,
            interactions: BTreeMap::new(),
            faults: Vec::new(),
            seen: Vec::new(),
            events: Vec::new(),
            session: 0,
            forget_session: false,
            last_id: 0,
        }
    }
}

type State = Arc<Mutex<Guild>>;

/// The running fake. Dropping it closes every connection.
#[derive(Debug)]
pub struct World {
    state: State,
    changed: watch::Sender<u64>,
    rest: SocketAddr,
    gateway: SocketAddr,
    _runtime: tokio::runtime::Runtime,
}

impl World {
    /// Starts REST and Gateway listeners on loopback.
    ///
    /// # Errors
    /// A listener or the runtime could not start.
    pub fn start() -> io::Result<Self> {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()?;
        let state = State::default();
        let (changed, events) = watch::channel(0);
        let (rest, gateway) = runtime.block_on(async {
            let listener = TcpListener::bind("127.0.0.1:0").await?;
            let rest = listener.local_addr()?;
            let app = Router::new().fallback(http).with_state(Arc::clone(&state));
            tokio::spawn(async move { axum::serve(listener, app).await });
            let listener = TcpListener::bind("127.0.0.1:0").await?;
            let gateway = listener.local_addr()?;
            let state = Arc::clone(&state);
            tokio::spawn(async move {
                while let Ok((stream, _)) = listener.accept().await {
                    tokio::spawn(serve_socket(
                        stream,
                        gateway,
                        Arc::clone(&state),
                        events.clone(),
                    ));
                }
            });
            io::Result::Ok((rest, gateway))
        })?;
        Ok(Self {
            state,
            changed,
            rest,
            gateway,
            _runtime: runtime,
        })
    }

    #[must_use]
    pub fn rest_url(&self) -> String {
        format!("http://{}", self.rest)
    }

    #[must_use]
    pub fn gateway_url(&self) -> String {
        format!("ws://{}/gateway", self.gateway)
    }

    fn state(&self) -> MutexGuard<'_, Guild> {
        lock(&self.state)
    }

    pub fn fault(&self, fault: Fault) {
        self.state().faults.push(fault);
    }

    pub fn heal(&self) {
        self.state().faults.clear();
    }

    /// Ends the session. An open connection closes and the next Resume is refused.
    pub fn expire_session(&self) {
        self.state().forget_session = true;
        self.changed.send_modify(|count| *count += 1);
    }

    /// How many sessions the service has opened with Identify.
    #[must_use]
    pub fn sessions(&self) -> u64 {
        self.state().session
    }

    /// An ID as Discord would have assigned it that long ago.
    #[must_use]
    pub fn id(&self, ago: Duration) -> u64 {
        self.state().id(ago)
    }

    /// Creates a public thread in the home channel without telling the service.
    pub fn add_thread(&self, id: u64) {
        self.state().threads.insert(id);
    }

    /// Archives a thread without telling the service.
    pub fn archive_thread(&self, id: u64) {
        self.state().archived.insert(id);
    }

    /// Pins a message in the home channel.
    pub fn pin(&self, id: u64) {
        self.state().pins.push(id);
    }

    /// Answers the next requests for a place's messages as if there were none.
    pub fn hide_messages(&self, times: usize) {
        self.state().hidden = times;
    }

    /// Deletes the webhook without telling the service.
    pub fn delete_hook(&self) {
        self.state().hook = false;
    }

    /// Sets how many more sessions Discord allows today.
    pub fn limit_identifies(&self, remaining: u32) {
        self.state().identifies = remaining;
    }

    /// Deletes a thread. The event reaches a connected service only when `announce` is set.
    pub fn delete_thread(&self, id: u64, announce: bool) {
        let mut state = self.state();
        state.threads.remove(&id);
        state.messages.remove(&id);
        drop(state);
        if announce {
            self.dispatch(
                "THREAD_DELETE",
                json!({"id":id.to_string(),"guild_id":GUILD.to_string(),"parent_id":HOME.to_string()}),
            );
        }
    }

    /// Opens the home channel to everyone, or closes it again, and announces the change.
    ///
    /// The service hears of it only when `announce` is set.
    pub fn set_public(&self, public: bool, announce: bool) {
        self.state().public = public;
        if announce {
            self.dispatch(
                "CHANNEL_UPDATE",
                json!({"id":HOME.to_string(),"guild_id":GUILD.to_string()}),
            );
        }
    }

    /// Lets a role (type 0) or member (type 1) view the home channel and announces the change.
    pub fn allow_viewer(&self, kind: u8, id: u64) {
        self.state().viewer = Some((kind, id));
        self.dispatch(
            "CHANNEL_UPDATE",
            json!({"id":HOME.to_string(),"guild_id":GUILD.to_string()}),
        );
    }

    /// Stores a person's message as if it was written while the service was away.
    pub fn write(&self, place: u64, text: &str, ago: Duration) -> u64 {
        let mut state = self.state();
        let id = state.id(ago);
        let author = recipient(place).unwrap_or(PERSON);
        let message = person_message(id, author, place, text);
        state.messages.entry(place).or_default().insert(id, message);
        id
    }

    /// Stores a person's message and announces it.
    pub fn say(&self, place: u64, text: &str) -> u64 {
        self.say_as(recipient(place).unwrap_or(PERSON), place, text)
    }

    /// Stores and announces a message by someone else.
    pub fn say_as(&self, person: u64, place: u64, text: &str) -> u64 {
        let mut state = self.state();
        let id = state.id(Duration::ZERO);
        let message = person_message(id, person, place, text);
        let messages = state.messages.entry(place).or_default();
        messages.insert(id, message.clone());
        drop(state);
        self.dispatch("MESSAGE_CREATE", message);
        id
    }

    /// Deletes a message without telling the service.
    pub fn delete_message(&self, place: u64, id: u64) {
        if let Some(messages) = self.state().messages.get_mut(&place) {
            messages.remove(&id);
        }
    }

    /// Clicks a button and returns the interaction ID.
    pub fn click(&self, place: u64, message: u64, custom_id: &str) -> u64 {
        self.click_as(PERSON, place, message, custom_id)
    }

    /// Clicks a button as someone else and returns the interaction ID.
    pub fn click_as(&self, person: u64, place: u64, message: u64, custom_id: &str) -> u64 {
        let data = json!({"component_type":2,"custom_id":custom_id});
        self.interact(person, 3, place, message, &data)
    }

    /// Submits a modal that a message opened and returns the interaction ID.
    pub fn submit(&self, place: u64, message: u64, data: &Value) -> u64 {
        self.interact(PERSON, 5, place, message, data)
    }

    /// Chooses one value of a string select and returns the interaction ID.
    pub fn choose(&self, place: u64, message: u64, custom_id: &str, value: &str) -> u64 {
        let data = json!({"component_type":3,"custom_id":custom_id,"values":[value]});
        self.interact(PERSON, 3, place, message, &data)
    }

    fn interact(&self, user: u64, kind: u8, place: u64, message: u64, data: &Value) -> u64 {
        let id = {
            let mut state = self.state();
            let id = state.id(Duration::ZERO);
            state.interactions.insert(id, (place, message));
            id
        };
        self.dispatch(
            "INTERACTION_CREATE",
            json!({
                "id":id.to_string(),"application_id":BOT.to_string(),"type":kind,
                "guild_id":GUILD.to_string(),"channel_id":place.to_string(),
                "member":{"user":person(user)},"message":{"id":message.to_string()},
                "token":format!("token-{id}"),"data":data,
            }),
        );
        id
    }

    /// The service's answer to an interaction.
    #[must_use]
    pub fn callback(&self, interaction: u64) -> Option<Seen> {
        let route = format!("/interactions/{interaction}/");
        self.state()
            .seen
            .iter()
            .find(|seen| seen.target.starts_with(&route))
            .cloned()
    }

    /// Sends an event on the current session, now or when the service resumes it.
    pub fn dispatch(&self, kind: &'static str, data: Value) {
        self.state().events.push((kind, data));
        self.changed.send_modify(|count| *count += 1);
    }

    #[must_use]
    pub fn seen(&self) -> Vec<Seen> {
        self.state().seen.clone()
    }

    pub fn clear_seen(&self) {
        self.state().seen.clear();
    }

    /// The bot's messages in a place, oldest first, as they look now.
    #[must_use]
    pub fn posts(&self, place: u64) -> Vec<(u64, Value)> {
        self.state()
            .messages
            .get(&place)
            .into_iter()
            .flatten()
            .filter(|(_, message)| message["author"]["bot"] == true)
            .map(|(id, message)| (*id, message["components"].clone()))
            .collect()
    }

    /// The names over the bot's and the sessions' messages in a place, oldest first.
    #[must_use]
    pub fn speakers(&self, place: u64) -> Vec<String> {
        self.state()
            .messages
            .get(&place)
            .into_iter()
            .flatten()
            .filter(|(_, message)| message["author"]["bot"] == true)
            .filter_map(|(_, message)| message["author"]["username"].as_str().map(str::to_owned))
            .collect()
    }

    /// What setup changed about a "server", "channel", "bot", "application" or "webhook".
    #[must_use]
    pub fn look(&self, thing: &str) -> Value {
        self.state().look.get(thing).cloned().unwrap_or_default()
    }

    #[must_use]
    pub fn emojis(&self) -> Vec<String> {
        self.state().emojis.clone()
    }

    #[must_use]
    pub fn archived(&self) -> Vec<u64> {
        self.state().archived.iter().copied().collect()
    }

    #[must_use]
    pub fn threads(&self) -> Vec<u64> {
        self.state().threads.iter().copied().collect()
    }
}

fn lock(state: &State) -> MutexGuard<'_, Guild> {
    state.lock().expect("the fake's state")
}

fn person(id: u64) -> Value {
    json!({"id":id.to_string(),"username":"person","global_name":"Person Name"})
}

fn person_message(id: u64, author: u64, place: u64, text: &str) -> Value {
    let guild = recipient(place).is_none().then(|| GUILD.to_string());
    json!({"id":id.to_string(),"channel_id":place.to_string(),"guild_id":guild,
        "author":person(author),"content":text,"attachments":[],"components":[]})
}

struct Answer {
    status: StatusCode,
    body: Option<Value>,
}

fn ok(body: Value) -> Answer {
    Answer {
        status: StatusCode::OK,
        body: Some(body),
    }
}

fn empty() -> Answer {
    Answer {
        status: StatusCode::NO_CONTENT,
        body: None,
    }
}

fn refuse(status: u16, code: u64) -> Answer {
    Answer {
        status: StatusCode::from_u16(status).expect("a valid fixture status"),
        body: Some(json!({"code":code,"message":"refused by the fake","retry_after":0})),
    }
}

async fn http(Shared(state): Shared<State>, method: Method, uri: Uri, body: Bytes) -> Response {
    let target = uri.path_and_query().map_or("", |path| path.as_str());
    let body: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
    let (index, fault) = {
        let mut state = lock(&state);
        state.seen.push(Seen {
            method: method.to_string(),
            target: target.to_owned(),
            body: body.clone(),
            received: Instant::now(),
            answered: None,
        });
        (
            state.seen.len() - 1,
            state.take_fault(&method, target, &body),
        )
    };
    if let Some(fault) = &fault {
        tokio::time::sleep(fault.delay).await;
    }
    let answer = {
        let mut state = lock(&state);
        let refusal = fault.as_ref().and_then(|fault| fault.refusal);
        let answer =
            |state: &mut Guild| state.answer(&method, uri.path(), uri.query().unwrap_or(""), &body);
        let answer = match refusal {
            Some((status, code)) => {
                if fault.is_some_and(|fault| fault.lost) {
                    answer(&mut state);
                }
                refuse(status, code)
            }
            None => answer(&mut state),
        };
        if let Some(seen) = state.seen.get_mut(index) {
            seen.answered = Some(Instant::now());
        }
        answer
    };
    match answer.body {
        Some(body) => (answer.status, Json(body)).into_response(),
        None => answer.status.into_response(),
    }
}

impl Guild {
    fn id(&mut self, ago: Duration) -> u64 {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("a clock after 1970");
        let ms = u64::try_from(now.saturating_sub(ago).as_millis()).expect("a current time");
        let id = (ms - EPOCH_MS) << 22;
        // IDs made in one millisecond still differ.
        self.last_id += 1;
        id + (self.last_id & 0xfff)
    }

    fn take_fault(&mut self, method: &Method, target: &str, body: &Value) -> Option<Fault> {
        let index = self.faults.iter().position(|fault| {
            fault.method == method.as_str()
                && target.starts_with(&fault.path)
                && fault
                    .person
                    .as_ref()
                    .is_none_or(|person| body["recipient_id"] == *person)
        })?;
        let fault = &mut self.faults[index];
        let taken = fault.clone();
        if let Some(times) = &mut fault.times {
            *times -= 1;
            if *times == 0 {
                self.faults.remove(index);
            }
        }
        Some(taken)
    }

    fn serves(&self, place: u64) -> bool {
        place == HOME || recipient(place).is_some() || self.threads.contains(&place)
    }

    fn channel(&self, id: u64) -> Option<Value> {
        if id == HOME {
            let deny = if self.public { "0" } else { VIEW_CHANNEL };
            let mut overwrites =
                vec![json!({"id":GUILD.to_string(),"type":0,"allow":"0","deny":deny})];
            if let Some((kind, viewer)) = self.viewer {
                overwrites.push(
                    json!({"id":viewer.to_string(),"type":kind,"allow":VIEW_CHANNEL,"deny":"0"}),
                );
            }
            Some(self.looks(
                "channel",
                json!({"id":id.to_string(),"guild_id":GUILD.to_string(),"type":0,
                    "name":"meolli","topic":format!("Managed by meolli for bot {BOT}"),
                    "permission_overwrites":overwrites}),
            ))
        } else if let Some(user) = recipient(id) {
            Some(json!({"id":id.to_string(),"type":1,"recipients":[person(user)]}))
        } else if id == ELSEWHERE {
            Some(json!({"id":id.to_string(),"guild_id":GUILD.to_string(),"type":0}))
        } else {
            self.threads.contains(&id).then(|| thread(id))
        }
    }

    fn answer(&mut self, method: &Method, path: &str, query: &str, body: &Value) -> Answer {
        let parts: Vec<&str> = path.trim_matches('/').split('/').collect();
        let number = |text: &str| text.parse::<u64>().unwrap_or(0);
        match (method.as_str(), parts.as_slice()) {
            ("GET", ["gateway", "bot"]) => ok(json!({"url":"wss://gateway.discord.gg",
                "session_start_limit":{"remaining":self.identifies,"reset_after":0,"max_concurrency":1}})),
            ("GET", ["guilds", _, "threads", "active"]) => {
                let active = self.threads.difference(&self.archived);
                let threads: Vec<_> = active.map(|id| thread(*id)).collect();
                ok(json!({"threads":threads}))
            }
            ("GET", ["channels", _, "threads", "archived", "public"]) => {
                let archived = self.threads.intersection(&self.archived);
                let threads: Vec<_> = archived.map(|id| thread(*id)).collect();
                ok(json!({"threads":threads,"has_more":false}))
            }
            ("POST", ["users", "@me", "channels"]) => {
                let user = body["recipient_id"].as_str().map_or(0, number);
                self.channel(direct(user))
                    .map_or_else(|| refuse(404, 10_003), ok)
            }
            ("GET", ["channels", id]) => self
                .channel(number(id))
                .map_or_else(|| refuse(404, 10_003), ok),
            ("PATCH", ["channels", id]) if number(id) != HOME => {
                if body["archived"] == true {
                    if !self.archived.insert(number(id)) {
                        return refuse(400, 50_083);
                    }
                } else {
                    self.archived.remove(&number(id));
                }
                ok(thread(number(id)))
            }
            ("GET", ["channels", place, "messages"]) if self.serves(number(place)) => {
                let after = query
                    .split('&')
                    .find_map(|field| field.strip_prefix("after="))
                    .map_or(0, number);
                let page: Vec<_> = self
                    .messages
                    .get(&number(place))
                    .into_iter()
                    .flat_map(|messages| messages.range(after + 1..))
                    .take(if self.hidden > 0 { 0 } else { 100 })
                    .map(|(_, message)| message.clone())
                    .collect();
                self.hidden = self.hidden.saturating_sub(1);
                ok(Value::Array(page))
            }
            ("POST", ["channels", place, "messages"]) if self.serves(number(place)) => {
                let author = json!({"id":BOT.to_string(),"username":"meolli","bot":true});
                self.post(number(place), &author, body)
            }
            ("GET" | "PATCH", ["channels", place, "messages", id]) if *id != "pins" => {
                let Some(message) = self.message(number(place), number(id)) else {
                    return refuse(404, 10_008);
                };
                if method == Method::PATCH {
                    // Nobody but the author may edit a message.
                    if !message["webhook_id"].is_null() {
                        return refuse(403, 50_005);
                    }
                    message["components"] = body["components"].clone();
                }
                ok(message.clone())
            }
            ("POST", ["channels", _, "messages", id, "threads"]) => {
                if body["name"]
                    .as_str()
                    .is_none_or(|name| name.chars().count() > 100)
                {
                    return refuse(400, 50_035);
                }
                self.threads.insert(number(id));
                ok(thread(number(id)))
            }
            ("DELETE", ["channels", place, "messages", id]) => {
                let messages = self.messages.entry(number(place)).or_default();
                let found = messages.remove(&number(id));
                found.map_or_else(|| refuse(404, 10_008), |_| empty())
            }
            ("PUT" | "DELETE", ["channels", _, "messages", _, "reactions", ..])
            | ("PUT", ["channels", _, "thread-members", _]) => empty(),
            ("POST", ["interactions", id, _, "callback"]) => {
                if body["type"] == 7
                    && let Some((place, message)) = self.interactions.get(&number(id))
                    && let Some(message) = self
                        .messages
                        .get_mut(place)
                        .and_then(|messages| messages.get_mut(message))
                {
                    message["components"] = body["data"]["components"].clone();
                }
                empty()
            }
            (_, ["webhooks", ..] | ["channels", _, "webhooks"]) => {
                self.answer_hook(method, &parts, query, body)
            }
            _ => self.answer_look(method, &parts, query, body),
        }
    }

    fn looks(&self, thing: &str, mut plain: Value) -> Value {
        if let Some(Value::Object(changes)) = self.look.get(thing) {
            for (field, value) in changes {
                plain[field] = value.clone();
            }
        }
        plain
    }

    fn dress(&mut self, thing: &'static str, plain: Value, changes: &Value) -> Answer {
        let look = self.look.entry(thing).or_insert_with(|| json!({}));
        for (field, value) in changes.as_object().into_iter().flatten() {
            // Discord answers with a short name for an image.
            look[field] = match value.as_str() {
                Some(text) if text.starts_with("data:") => json!(&text[..40]),
                _ => value.clone(),
            };
        }
        ok(self.looks(thing, plain))
    }

    /// The requests about how the server, the channel and the bot look.
    fn answer_look(
        &mut self,
        method: &Method,
        parts: &[&str],
        query: &str,
        body: &Value,
    ) -> Answer {
        let guild = json!({"id":GUILD.to_string(),"name":"A server","owner_id":PERSON.to_string(),
            "roles":[{"id":GUILD.to_string(),"permissions":"0"}]});
        let app = json!({"id":BOT.to_string(),"flags":0});
        let bot = json!({"id":BOT.to_string()});
        match (method.as_str(), parts) {
            ("GET", ["users", "@me"]) => ok(self.looks("bot", bot)),
            ("PATCH", ["users", "@me"]) => self.dress("bot", bot, body),
            ("GET", ["guilds", _]) => ok(self.looks("server", guild)),
            ("PATCH", ["guilds", _]) => self.dress("server", guild, body),
            ("GET", ["applications", "@me"]) => ok(self.looks("application", app)),
            ("PATCH", ["applications", "@me"]) => self.dress("application", app, body),
            ("PATCH", ["channels", _]) => self.dress("channel", json!({}), body),
            ("GET", ["applications", _, "emojis"]) => {
                let emojis = self.emojis.iter().zip(FACE..);
                let items: Vec<_> = emojis
                    .map(|(name, id)| json!({"id":id.to_string(),"name":name}))
                    .collect();
                ok(json!({"items":items}))
            }
            ("POST", ["applications", _, "emojis"]) => {
                self.emojis
                    .push(body["name"].as_str().unwrap_or_default().into());
                ok(json!({}))
            }
            ("GET", ["channels", _, "messages", "pins"]) => {
                let before = query
                    .strip_prefix("before=")
                    .map(|time| time.replace("%3A", ":"));
                let messages = self.messages.get(&HOME);
                let mut items: Vec<_> = (0..)
                    .map(|n| format!("2026-01-01T00:{:02}:{:02}Z", n / 60, n % 60))
                    .zip(&self.pins)
                    .filter(|(time, _)| before.as_ref().is_none_or(|before| time < before))
                    .filter_map(|(time, id)| {
                        Some(json!({"pinned_at":time,"message":messages?.get(id)?}))
                    })
                    .collect();
                items.reverse();
                let more = items.len() > 50;
                items.truncate(50);
                ok(json!({"items":items,"has_more":more}))
            }
            ("PUT", ["channels", _, "messages", "pins", id]) => {
                self.pins.push(id.parse().unwrap_or(0));
                empty()
            }
            _ => refuse(404, 0),
        }
    }

    /// The requests with which sessions speak under their own names.
    fn answer_hook(
        &mut self,
        method: &Method,
        parts: &[&str],
        query: &str,
        body: &Value,
    ) -> Answer {
        match (method.as_str(), parts) {
            ("GET", ["channels", _, "webhooks"]) => {
                // A person's webhook, and one of the bot that only repeats another channel.
                let others = [
                    json!({"id":"17","type":1,"token":"other","user":{"id":PERSON.to_string()}}),
                    json!({"id":"18","type":2,"user":{"id":BOT.to_string()}}),
                ];
                ok(others.into_iter().chain(self.hook.then(hook)).collect())
            }
            ("POST", ["channels", _, "webhooks"]) => {
                self.hook = true;
                ok(hook())
            }
            ("GET", ["webhooks", _, _]) => ok(self.looks("webhook", hook())),
            ("PATCH", ["webhooks", _, _]) => self.dress("webhook", hook(), body),
            (_, ["webhooks", _, token, ..]) if *token == HOOK_TOKEN && !self.hook => {
                refuse(404, 10_015)
            }
            ("POST", ["webhooks", _, token]) if *token == HOOK_TOKEN => {
                let author = json!({"id":HOOK.to_string(),"username":body["username"],"bot":true});
                self.post(hook_place(query), &author, body)
            }
            ("PATCH", ["webhooks", _, token, "messages", id]) if *token == HOOK_TOKEN => {
                match self.message(hook_place(query), id.parse().unwrap_or(0)) {
                    Some(message) if !message["webhook_id"].is_null() => {
                        message["components"] = body["components"].clone();
                        ok(message.clone())
                    }
                    _ => refuse(404, 10_008),
                }
            }
            // A follow-up to an interaction.
            ("POST", ["webhooks", ..]) => ok(json!({})),
            _ => refuse(404, 0),
        }
    }

    fn message(&mut self, place: u64, id: u64) -> Option<&mut Value> {
        self.messages.get_mut(&place)?.get_mut(&id)
    }

    fn post(&mut self, place: u64, author: &Value, body: &Value) -> Answer {
        self.archived.remove(&place);
        let nonce = body["nonce"].clone();
        let id = self
            .messages
            .get(&place)
            .into_iter()
            .flatten()
            .find_map(|(id, message)| {
                (!nonce.is_null() && message["nonce"] == nonce).then_some(*id)
            });
        let hook = (author["username"] != "meolli").then(|| author["id"].clone());
        let id = id.unwrap_or_else(|| self.id(Duration::ZERO));
        let message = json!({"id":id.to_string(),"channel_id":place.to_string(),"nonce":nonce,
            "author":author,"webhook_id":hook,"components":body["components"]});
        self.messages
            .entry(place)
            .or_default()
            .entry(id)
            .or_insert_with(|| message.clone());
        ok(message)
    }
}

fn hook() -> Value {
    json!({"id":HOOK.to_string(),"type":1,"token":HOOK_TOKEN,"user":{"id":BOT.to_string()}})
}

/// Where a request to the webhook posts or edits.
fn hook_place(query: &str) -> u64 {
    query
        .split('&')
        .find_map(|field| field.strip_prefix("thread_id="))
        .and_then(|id| id.parse().ok())
        .unwrap_or(HOME)
}

fn thread(id: u64) -> Value {
    json!({"id":id.to_string(),"guild_id":GUILD.to_string(),"parent_id":HOME.to_string(),"type":11,
        "thread_metadata":{"archive_timestamp":"2026-01-01T00:00:00.000000+00:00"}})
}

/// Plays one Gateway connection: Identify or Resume, then every event of the session.
async fn serve_socket(
    stream: TcpStream,
    address: SocketAddr,
    state: State,
    mut changed: watch::Receiver<u64>,
) -> Option<()> {
    let mut socket = accept_async(stream).await.ok()?;
    let text = |value: Value| Message::Text(value.to_string().into());
    let hello = json!({"op":10,"d":{"heartbeat_interval":45_000}});
    socket.send(text(hello)).await.ok()?;
    let login: Value = loop {
        if let Message::Text(frame) = socket.next().await?.ok()? {
            let frame: Value = serde_json::from_str(&frame).ok()?;
            if frame["op"] != 1 {
                break frame;
            }
            socket.send(text(json!({"op":11}))).await.ok()?;
        }
    };
    let (mut sent, greeting) = {
        let mut state = lock(&state);
        if login["op"] == 6 {
            let current = login["d"]["session_id"] == format!("session-{}", state.session);
            if !current || std::mem::take(&mut state.forget_session) {
                state.events.clear();
                (0, json!({"op":9,"d":false}))
            } else {
                // READY was sequence 1, so event n has sequence n + 2.
                let seen = login["d"]["seq"].as_u64()?.saturating_sub(1);
                let seq = state.events.len() + 1;
                (
                    usize::try_from(seen).ok()?.min(state.events.len()),
                    json!({"op":0,"s":seq,"t":"RESUMED","d":{}}),
                )
            }
        } else {
            state.session += 1;
            state.forget_session = false;
            state.events.clear();
            (
                0,
                json!({"op":0,"s":1,"t":"READY","d":{"session_id":format!("session-{}", state.session),
                    "resume_gateway_url":format!("ws://{address}/gateway"),"user":{"id":BOT.to_string()}}}),
            )
        }
    };
    if greeting["t"] != "RESUMED" {
        socket.send(text(greeting.clone())).await.ok()?;
        if greeting["op"] == 9 {
            return None;
        }
    }
    let session = lock(&state).session;
    let mut resumed = (greeting["t"] == "RESUMED").then_some(greeting);
    loop {
        let due: Vec<_> = {
            let state = lock(&state);
            if state.session != session || state.forget_session {
                return None;
            }
            state.events[sent..].to_vec()
        };
        for (kind, data) in due {
            sent += 1;
            let frame = json!({"op":0,"s":sent + 1,"t":kind,"d":data});
            socket.send(text(frame)).await.ok()?;
        }
        if let Some(greeting) = resumed.take() {
            socket.send(text(greeting)).await.ok()?;
        }
        tokio::select! {
            change = changed.changed() => change.ok()?,
            frame = socket.next() => {
                if let Message::Text(frame) = frame?.ok()?
                    && serde_json::from_str::<Value>(&frame).ok()?["op"] == 1
                {
                    socket.send(text(json!({"op":11}))).await.ok()?;
                }
            }
        }
    }
}
