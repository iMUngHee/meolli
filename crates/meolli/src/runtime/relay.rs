//! Connects persisted relay records to the Discord runtime.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::Duration;

use meolli_agent::{from_user, person_message};
use meolli_discord::{ChannelKind, DiscordClient, Error as DiscordError, Snowflake, same_name};
use meolli_relay::{
    End, IncomingRecord, Pager, PairMode, Presence, Record, RelayError, RelayResult, Session,
    Status, StorePair, Wait,
};
use meolli_store::{
    IncomingPosition, IncomingState, MailCopy, Notice, Record as Queued, RelayIdentity, RelayMail,
    Room, Store, SurfaceKey,
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};

use super::backoff::Backoff;
use super::outbound::{Nudge, Places};
use super::recipients::{addressed, audience, presence, replied_to};
use super::relay_delivery::{Delivery, deliver, show_replies};
use super::rooms::{self, Destination, called, destination};
use super::surface::Surfaces;
use super::words::Language;
use super::{Result, now_ms, refused};

const BATCH: u32 = 8;
/// Discord allows 100 characters in a thread name.
const TITLE: usize = 80;
/// Milliseconds after which an answer to everyone's message is news and notifies again.
const HUSH: u64 = 5 * 60 * 1000;
/// Minutes without a message until Discord hides a conversation's thread.
const QUIET: u32 = 1440;

/// The installed pager with a deadline that keeps a relay round short.
pub(crate) fn installed() -> Pager {
    Pager::new("pager", None).with_timeout(Duration::from_secs(1))
}

pub(crate) struct Bridge {
    pager: Pager,
    clients: super::mobile::Clients,
    pair: StorePair,
    identity: RelayIdentity,
    blocked: bool,
    exports: Backoff,
    imports: Backoff,
    waiter: Option<Waiter>,
    wait_enabled: bool,
    nudge: Option<Nudge>,
}

/// Who receives what a person wrote, and what the place shows about it.
enum Choice {
    Known(String),
    Group(Vec<String>),
    /// Everyone in the conversation, and those of them the person named.
    Everyone(Vec<String>, Vec<String>),
    Changed(String, String),
    Nobody(String),
}

struct Waiter {
    cancelled: Arc<AtomicBool>,
    worker: JoinHandle<std::result::Result<Wait, RelayError>>,
}

impl Drop for Bridge {
    fn drop(&mut self) {
        if let Some(waiter) = self.waiter.take() {
            waiter.cancelled.store(true, Ordering::Release);
            let _ = waiter.worker.join();
        }
    }
}

#[derive(Serialize, Deserialize)]
struct Terminal {
    status: Status,
    reason: Option<String>,
}

impl Bridge {
    pub(crate) fn open(store: &Store, pager: Pager) -> Result<Self> {
        let actual = pager.id()?;
        let identity = if let Some(identity) = store.relay_identity()? {
            identity
        } else {
            let identity = RelayIdentity {
                local_store: random_id()?,
                pager_store: actual.to_string(),
                link: random_id()?,
            };
            store.install_relay(&identity)?;
            identity
        };
        if identity.pager_store != actual.as_str() {
            return Err("the configured pager store has changed".into());
        }
        let pair = StorePair {
            pager: actual,
            meolli: identity.local_store.parse()?,
        };
        pager.pair(&pair, PairMode::Ensure)?;
        Ok(Self {
            pager,
            clients: super::mobile::Clients::default(),
            pair,
            identity,
            blocked: false,
            exports: Backoff::default(),
            imports: Backoff::default(),
            waiter: None,
            wait_enabled: true,
            nudge: None,
        })
    }

    /// Asks for a round as soon as pager has mail.
    pub(super) fn connected(mut self, nudge: Nudge, clients: super::mobile::Clients) -> Self {
        self.clients = clients;
        self.nudge = Some(nudge);
        self
    }

    /// Stops the relay until a restart, and says in Discord why and what to do before it.
    fn block(&mut self, store: &Store, discord: &DiscordClient, reason: &str) -> Result<()> {
        tracing::warn!(reason, "pager relay stopped");
        if !self.blocked {
            self.blocked = true;
            store.post_notice(&Notice {
                origin: format!("relay-blocked:{}", now_ms()?),
                place: discord.home_channel().to_string(),
                text: format!(
                    "meolli stopped exchanging messages with the agents: {reason}, then restart meolli."
                ),
            })?;
        }
        Ok(())
    }

    /// Hands people's messages, actions and errors to pager. Returns true when more are due.
    pub(super) fn export(
        &mut self,
        store: &mut Store,
        discord: &DiscordClient,
        surfaces: &Surfaces,
        places: &mut Places,
    ) -> Result<bool> {
        if self.blocked {
            return Ok(false);
        }
        let queued = store.records(&places.waiting(), BATCH)?;
        let mut more = queued.len() == BATCH as usize;
        for record in &queued {
            if places.waiting().contains(&record.place) {
                continue;
            }
            match self.address(store, discord, surfaces, record) {
                Ok(()) => places.reset(&record.place),
                Err(error) if matches!(error.downcast_ref(), Some(RelayError::Protocol)) => {
                    self.block(
                        store,
                        discord,
                        "pager lists its sessions in an unknown format. Update meolli or pager",
                    )?;
                    return Ok(false);
                }
                Err(error) => {
                    tracing::warn!(reason = %error, place = record.place, "Discord message waits to be sent");
                    places.fail(&record.place);
                }
            }
        }
        if !self.exports.ready() {
            return Ok(false);
        }
        let messages: Vec<Record> = store
            .relay_mail(BATCH)?
            .into_iter()
            .map(serde_json::from_value)
            .collect::<std::result::Result<_, _>>()?;
        if messages.is_empty() {
            return Ok(false);
        }
        more |= messages.len() == BATCH as usize;
        let batch = match self.pager.import(&self.pair, &messages) {
            Ok(batch) => batch,
            Err(error) => {
                self.exports.fail();
                return Err(error.into());
            }
        };
        for result in batch.lines {
            match result.status {
                Status::Imported | Status::Duplicate => {
                    store.finish_relay_mail(result.link.seq, "sent", now_ms()?, None)?;
                }
                Status::Rejected => {
                    let lang = Language::owner(store, discord.dm_owner())?;
                    reject(store, surfaces, lang, &result)?;
                }
                Status::Deferred => {
                    let asked = result.retry_after_ms.map(Duration::from_millis);
                    self.exports.fail_for(asked);
                    return Ok(false);
                }
                Status::Refused => {}
            }
        }
        match batch.end {
            End::Complete => self.exports.reset(),
            End::Refused => {
                self.block(
                    store,
                    discord,
                    "pager refused a message from Discord. Check the pager pairing",
                )?;
                more = false;
            }
            End::Deferred | End::Retry | End::Cut | End::TimedOut => {
                self.exports.fail();
                more = false;
            }
        }
        Ok(more)
    }

    /// Chooses a message's thread and agent, and allocates its place on the link.
    fn address(
        &self,
        store: &mut Store,
        discord: &DiscordClient,
        surfaces: &Surfaces,
        queued: &Queued,
    ) -> Result<()> {
        let place: Snowflake = queued.place.parse()?;
        let author = queued.body["author"].as_str().unwrap_or("meolli");
        let (address, remark) = conversation(discord, place, queued)?;
        let room = store.room(&address.to_string())?;
        let notice = |text| Notice {
            origin: format!("receiver:{}", queued.origin),
            place: address.to_string(),
            text,
        };
        let control = self.clients.handle(
            store,
            discord,
            &self.pager,
            queued,
            (address, room.as_ref()),
            &surfaces.controls,
        )?;
        // Who a message to everyone names besides, when it is one.
        let mut chosen = None;
        let (receivers, handover) =
            if let super::mobile::Delivery::RequestStop(name, notice) = control {
                (vec![name], Some(notice))
            } else if matches!(control, super::mobile::Delivery::Handled) {
                return Ok(());
            } else if let Some(owner) = queued.body["to"].as_str() {
                if let Some(name) = queued.body["surface"].as_str()
                    && self.ended(owner)?
                {
                    surfaces.retire(store, &surface_key(owner, &queued.place, name))?;
                    let lang = Language::owner(store, discord.dm_owner())?;
                    store.refuse_record(&queued.origin, &owner_gone(lang, owner, queued))?;
                    return Ok(());
                }
                (vec![owner.to_owned()], None)
            } else {
                let choice = match &room {
                    Some(room) => self.occupants(store, discord, surfaces, room, queued)?,
                    None => self.receiver(store, discord, place, address, queued)?,
                };
                match choice {
                    Choice::Known(receiver) => (vec![receiver], None),
                    Choice::Group(names) => (names, None),
                    Choice::Everyone(names, singled_out) => {
                        chosen = Some(singled_out);
                        (names, None)
                    }
                    // Smaller than what the session itself says.
                    Choice::Changed(receiver, text) => {
                        (vec![receiver], Some(notice(format!("-# {text}"))))
                    }
                    Choice::Nobody(text) => {
                        store.refuse_record(&queued.origin, &notice(text))?;
                        return Ok(());
                    }
                }
            };
        let mut body = conversation_body(queued, author, address)?;
        body.push_str(remark);
        let Some((receiver, others)) = receivers.split_first() else {
            return Err("a delivery needs a recipient".into());
        };
        if let Some(room) = room.as_ref().filter(|_| !diagnostic(queued))
            && !all_present(store, surfaces, room, queued, &receivers)?
        {
            let lang = Language::owner(store, discord.dm_owner())?;
            let left = lang.pick(
                "이 세션은 방을 나갔습니다.",
                "The session has left this room.",
            );
            store.refuse_record(&queued.origin, &notice(left.into()))?;
            return Ok(());
        }
        if by_owner(discord, queued) {
            body = from_user(&body, queued.body["to"].is_string(), room.is_some());
        }
        let copy = if others.is_empty() {
            String::new()
        } else {
            meolli_agent::conversation_copy(&body, receiver)
        };
        let copies: Vec<_> = others
            .iter()
            .map(|name| MailCopy {
                to: name,
                body: &copy,
                to_all: chosen.as_ref().is_some_and(|chosen| !chosen.contains(name)),
            })
            .collect();
        store.stage_conversation(
            &self.identity,
            &RelayMail {
                origin: &queued.origin,
                from: &format!("c{address}"),
                to: receiver,
                label: &format!("{author} (Discord)"),
                body: &body,
                handover: handover.as_ref(),
            },
            &copies,
        )?;
        Ok(())
    }

    /// Whether pager knows that a session has ended. A renamed one is not listed by its old
    /// name, yet still gets its mail.
    fn ended(&self, name: &str) -> Result<bool> {
        let sessions = self.pager.sessions()?;
        Ok(sessions
            .iter()
            .any(|session| session.name == name && session.presence == Presence::Gone))
    }

    fn occupants(
        &self,
        store: &mut Store,
        discord: &DiscordClient,
        surfaces: &Surfaces,
        room: &Room,
        queued: &Queued,
    ) -> Result<Choice> {
        if room.closed {
            let lang = Language::owner(store, discord.dm_owner())?;
            return Ok(Choice::Nobody(
                lang.pick(
                    "이 방은 닫혔습니다. 글이 전달되지 않았으니 상위 채널에 다시 써 주세요.",
                    "This room is closed, so nobody received this. Write in the channel above it instead.",
                ).into(),
            ));
        }
        let sessions = self.pager.sessions()?;
        if let Some(last) = rooms::prune(&sessions, store, discord, surfaces, room)? {
            let lang = Language::owner(store, discord.dm_owner())?;
            return Ok(Choice::Nobody(lang.pick(
                format!("{last} 세션이 끝나 글이 전달되지 않았습니다. 이 방은 닫혔습니다."),
                format!("{last} has ended, so nobody received this. This room is closed."),
            )));
        }
        let members = eligible(store, room, queued)?;
        if members.is_empty() {
            let lang = Language::owner(store, discord.dm_owner())?;
            return Ok(Choice::Nobody(
                lang.pick(
                    "이전 글을 받을 수 있는 세션이 이 방에 없습니다.",
                    "Nobody in this room could receive the earlier message.",
                )
                .into(),
            ));
        }
        let names: Vec<_> = members
            .iter()
            .map(String::as_str)
            .chain(sessions.iter().map(|s| s.name.as_str()))
            .collect();
        let reply = replied_to(store, queued)?;
        let owner = by_owner(discord, queued);
        let (targets, everyone) = addressed(reply.as_deref(), queued, &names, owner);
        let is_guest = |name: &str| {
            let runs = |s: &Session| s.name == name && s.presence != Presence::Gone;
            surfaces.has_live(name, &room.place) && sessions.iter().any(runs)
        };
        let (mut selected, missing): (Vec<_>, Vec<_>) =
            targets.into_iter().map(str::to_owned).partition(|name| {
                members.contains(name) || (reply.as_ref() == Some(name) && is_guest(name))
            });
        let chosen = selected.clone();
        let broadcast = everyone || selected.is_empty();
        if !missing.is_empty() {
            let lang = Language::owner(store, discord.dm_owner())?;
            let names = missing.join(", ");
            let who = if broadcast {
                lang.pick(
                    "방 전체에 전달했습니다.",
                    "Everyone here received the message.",
                )
            } else {
                lang.pick(
                    "지목한 참여 세션에만 전달했습니다.",
                    "Only the named members received the message.",
                )
            };
            store.post_notice(&Notice {
                origin: format!("missing:{}", queued.origin),
                place: room.place.clone(),
                text: lang.pick(
                    format!("-# {names} 세션이 이 방에 없습니다. {who}"),
                    format!("-# {names} not in this room. {who}"),
                ),
            })?;
        }
        if broadcast {
            selected.extend(members.into_iter().filter(|name| !chosen.contains(name)));
        }
        // An unlisted alias may still receive mail, but should not lead the reply. The others
        // answer a call to everyone quietly, so the one that leads it has to run.
        let first = |fits: fn(Presence) -> bool| {
            let fits = |name: &String| presence(&sessions, name).is_some_and(fits);
            selected.iter().position(fits)
        };
        let live = first(|state| state == Presence::Live).filter(|_| everyone);
        if let Some(index) = live.or_else(|| first(|_| true)) {
            selected[..=index].rotate_right(1);
        }
        Ok(if everyone {
            to_everyone(&sessions, selected, &chosen)
        } else {
            Choice::Group(selected)
        })
    }

    /// Chooses the session that receives what a person wrote in a place.
    ///
    /// The address is the thread their message started, or else the place itself.
    fn receiver(
        &self,
        store: &mut Store,
        discord: &DiscordClient,
        place: Snowflake,
        address: Snowflake,
        queued: &Queued,
    ) -> Result<Choice> {
        let lang = Language::owner(store, discord.dm_owner())?;
        let mut sessions = self.pager.sessions()?;
        sessions.retain(|session| is_alias(&session.name));
        let find = |name: &str| sessions.iter().find(|session| session.name == name);
        let names: Vec<_> = sessions.iter().map(|s| s.name.as_str()).collect();
        let reply = replied_to(store, queued)?;
        // Waking every session costs, so only the owner can.
        let owner = by_owner(discord, queued);
        let (mut targets, everyone) = addressed(reply.as_deref(), queued, &names, owner);
        targets.retain(|name| names.contains(name) || reply.as_deref() == Some(name));
        if everyone
            && let Some(heard) = audience(store, &sessions, address, queued, &targets, lang)?
        {
            return Ok(to_everyone(&sessions, heard, &targets));
        }
        let mut selected = Vec::new();
        let mut ended = Vec::new();
        for target in targets {
            match find(target) {
                Some(session) if session.presence == Presence::Gone => ended.push(target),
                Some(session) => selected.push(session.name.clone()),
                None if reply.is_some() => {
                    return Ok(Choice::Nobody(lang.pick(
                        format!(
                            "{target} 세션이 더는 목록에 없어 이 답장을 아무도 받지 못했습니다."
                        ),
                        format!("{target} is no longer listed, so nobody received this reply."),
                    )));
                }
                None => {}
            }
        }
        if !ended.is_empty() {
            let have = if ended.len() == 1 { "has" } else { "have" };
            let ended = ended.join(", ");
            if selected.is_empty() {
                return Ok(Choice::Nobody(lang.pick(
                    format!("{ended} 세션이 끝나 아무도 받지 못했습니다."),
                    format!("{ended} {have} ended, so nobody received this."),
                )));
            }
            let received = selected.join(", ");
            store.post_notice(&Notice {
                origin: format!("ended:{}", queued.origin),
                place: address.to_string(),
                text: lang.pick(
                    format!("-# {ended} 세션은 끝났습니다. {received} 세션에만 전달했습니다."),
                    format!("-# {ended} {have} ended. Only {received} received this."),
                ),
            })?;
        }
        if !selected.is_empty() {
            return Ok(Choice::Group(selected));
        }
        let bound = store.thread_receiver(&address.to_string())?;
        let listed = bound.as_deref().and_then(find);
        if let Some(session) = listed.filter(|session| session.presence != Presence::Gone) {
            return Ok(Choice::Known(session.name.clone()));
        }
        let live = |session: &&Session| session.presence == Presence::Live;
        let last = store.last_receiver()?;
        let last = last.as_deref().and_then(find).filter(live);
        let channel = channel_name(discord, place)?;
        let next = channel
            .and_then(|channel| namesake(&sessions, &channel, last))
            .or(last);
        let Some(next) = next.or_else(|| sessions.iter().find(live)) else {
            return Ok(Choice::Nobody(
                lang.pick(
                    "실행 중인 세션이 없어 아무도 받지 못했습니다. PC에서 세션을 연 뒤 다시 써 주세요.",
                    "No agent session is running, so nobody received this. Start one on your computer and write again.",
                )
                .into(),
            ));
        };
        let (name, project) = (&next.name, project(&next.root));
        Ok(Choice::Changed(
            next.name.clone(),
            match (bound, listed) {
                (None, _) => lang.pick(
                    format!("{name} 세션({project})이 이 대화를 받습니다."),
                    format!("{name} in {project} receives this conversation."),
                ),
                (Some(old), Some(_)) => lang.pick(
                    format!(
                        "{old} 세션이 끝났습니다. 이제 {name} 세션({project})이 받으며, 앞의 대화는 보지 못했습니다."
                    ),
                    format!(
                        "{old} has ended. {name} in {project} receives this conversation from here on and has not seen the earlier messages."
                    ),
                ),
                // A session that got another name still runs, and may be the one chosen here.
                (Some(old), None) => lang.pick(
                    format!(
                        "이름이 {old}인 세션이 더는 없습니다. 이제 {name} 세션({project})이 받으며, 앞의 대화를 보지 못했을 수 있습니다."
                    ),
                    format!(
                        "No session is called {old} any more. {name} in {project} receives this conversation from here on and may not have seen the earlier messages."
                    ),
                ),
            },
        ))
    }

    /// Delivers the mail pager offers. Returns true when it may have more.
    pub(super) fn receive(
        &mut self,
        store: &mut Store,
        discord: &DiscordClient,
        surfaces: &Surfaces,
    ) -> Result<bool> {
        if self.blocked || !self.imports.ready() {
            return Ok(false);
        }
        if let Some(waiter) = self.waiter.as_ref()
            && !waiter.worker.is_finished()
        {
            return Ok(false);
        }
        if let Some(waiter) = self.waiter.take()
            && matches!(waiter.worker.join(), Ok(Ok(Wait::PollFallback)))
        {
            self.wait_enabled = false;
        }
        let batch = match self.pager.out(&self.pair, BATCH as usize) {
            Ok(batch) => batch,
            Err(error) => {
                self.imports.fail();
                return Err(error.into());
            }
        };
        if batch.lines.is_empty() && batch.end == End::Complete {
            self.imports.reset();
            self.wait();
            return Ok(false);
        }
        let mut results = Vec::new();
        let mut failure = None;
        for input in &batch.lines {
            match self.receive_one(store, discord, surfaces, input) {
                Ok(Some(result)) => {
                    results.push(result);
                    if self.blocked {
                        break;
                    }
                }
                Ok(None) => {
                    failure = Some("pager left a gap in its mail".into());
                    break;
                }
                Err(error) => {
                    failure = Some(error);
                    break;
                }
            }
        }
        let end = if results.is_empty() {
            batch.end
        } else {
            match self.pager.ack(&self.pair, &results) {
                Ok(End::Complete) => batch.end,
                Ok(end) => end,
                Err(error) => {
                    failure = Some(error.into());
                    batch.end
                }
            }
        };
        if end == End::Refused {
            self.block(
                store,
                discord,
                "pager refused the relay exchange. Check the pager pairing",
            )?;
        }
        if failure.is_some() || end != End::Complete {
            self.imports.fail();
        } else {
            self.imports.reset();
        }
        failure.map_or(Ok(!self.blocked && end == End::Complete), Err)
    }

    fn wait(&mut self) {
        if !self.wait_enabled {
            return;
        }
        let pager = self.pager.clone();
        let nudge = self.nudge.clone();
        let cancelled = Arc::new(AtomicBool::new(false));
        let signal = Arc::clone(&cancelled);
        let worker = std::thread::spawn(move || {
            let result = pager.wait(Duration::from_secs(5), &signal);
            if let Some(nudge) = nudge {
                nudge.send();
            }
            result
        });
        self.waiter = Some(Waiter { cancelled, worker });
    }

    fn receive_one(
        &mut self,
        store: &mut Store,
        discord: &DiscordClient,
        surfaces: &Surfaces,
        input: &IncomingRecord,
    ) -> Result<Option<RelayResult>> {
        let IncomingRecord::Supported { record, .. } = input else {
            self.block(
                store,
                discord,
                "pager uses a newer relay version. Update meolli",
            )?;
            return Ok(Some(RelayResult::answer(
                input,
                Status::Refused,
                Some("unsupported version".into()),
            )));
        };
        let position = IncomingPosition {
            link: record.link.id.clone(),
            sequence: record.link.seq,
            source_store: record.origin.store.to_string(),
            origin: record.origin.id,
        };
        let fingerprint = hex(&Sha256::digest(serde_json::to_vec(&json!({
            "from":record.from,"to":record.to,"body":record.body,"hop":record.hop,
        }))?));
        let final_result = match store.begin_incoming(&position, &fingerprint)? {
            IncomingState::Finished(result) => serde_json::from_str(&result)?,
            IncomingState::Gap => return Ok(None),
            IncomingState::Conflict => {
                self.block(
                    store,
                    discord,
                    "pager reused the identity of an earlier message. Check the pager pairing",
                )?;
                return Ok(Some(RelayResult::answer(
                    input,
                    Status::Refused,
                    Some("conflicting origin or body".into()),
                )));
            }
            IncomingState::Pending => {
                let result = deliver_one(&self.pager, store, discord, surfaces, &position, record)?;
                store.finish_incoming(&position, &serde_json::to_string(&result)?)?;
                result
            }
        };
        Ok(Some(RelayResult::answer(
            input,
            final_result.status,
            final_result.reason,
        )))
    }
}

fn deliver_one(
    pager: &Pager,
    store: &mut Store,
    discord: &DiscordClient,
    surfaces: &Surfaces,
    position: &IncomingPosition,
    record: &Record,
) -> Result<Terminal> {
    let rejected = |reason| Terminal {
        status: Status::Rejected,
        reason: Some(reason),
    };
    let addressed = (
        record.from.as_deref(),
        record.to.as_str(),
        record.body.as_str(),
    );
    let found = destination(pager, store, discord, surfaces, position, addressed);
    let delivered = found.and_then(|found| {
        let (place, closing) = match found {
            Destination::Place(place) => (place, false),
            Destination::Closing(place) => (place, true),
            Destination::Done => {
                return Ok(Terminal {
                    status: Status::Imported,
                    reason: None,
                });
            }
            Destination::Refused(reason) => return Ok(rejected(reason)),
        };
        deliver(
            discord,
            store,
            surfaces,
            &Delivery {
                pager,
                position,
                from: record.from.as_deref(),
                place,
                calls: called(store, discord, position, place)?,
                quiet: match &record.from {
                    Some(from) if !closing => hushed(store, place, from)?,
                    _ => false,
                },
                body: &record.body,
            },
        )?;
        if let Some(sender) = &record.from {
            store.advance_replies(&format!("c{place}"), sender)?;
        }
        if closing {
            let address = place.to_string();
            if let (Some(sender), Some(room)) = (&record.from, store.room(&address)?) {
                // A failed roster lookup must not stall this goodbye or later mail.
                if store.room_members(&address, None)?.len() > 1
                    && let Ok(sessions) = pager.sessions()
                {
                    rooms::prune(&sessions, store, discord, surfaces, &room)?;
                }
                let members = store.room_members(&address, None)?;
                if members.iter().any(|name| name != sender) {
                    surfaces.end_place(store, discord, place, Some(sender))?;
                    store.leave_room(&address, sender)?;
                    return Ok(Terminal {
                        status: Status::Imported,
                        reason: None,
                    });
                }
            }
            // Anything posted or edited after the archiving would bring the thread back.
            surfaces.end_place(store, discord, place, None)?;
            show_replies(store, discord)?;
            discord.archive_thread(place)?;
            if let Some(room) = store.room(&place.to_string())? {
                rooms::close(store, discord, &room)?;
            }
        }
        Ok(Terminal {
            status: Status::Imported,
            reason: None,
        })
    });
    match delivered {
        Err(error) if refused(error.as_ref()) => Ok(rejected(format!(
            "Discord destination is unavailable: {error}"
        ))),
        delivered => delivered,
    }
}

/// Settles mail that pager refused.
fn reject(
    store: &mut Store,
    surfaces: &Surfaces,
    lang: Language,
    result: &RelayResult,
) -> Result<()> {
    let sequence = result.link.seq;
    tracing::warn!(sequence, "pager refused delivery to the requested alias");
    if let Some(action) = store.relay_source(sequence)?
        && let (Some(owner), Some(name)) =
            (action.body["to"].as_str(), action.body["surface"].as_str())
    {
        surfaces.retire(store, &surface_key(owner, &action.place, name))?;
        store.post_notice(&owner_gone(lang, owner, &action))?;
    }
    store.finish_relay_mail(sequence, "rejected", now_ms()?, result.reason.as_deref())?;
    Ok(())
}

/// Whether everyone who is to receive a message in a room still belongs there.
fn all_present(
    store: &Store,
    surfaces: &Surfaces,
    room: &Room,
    queued: &Queued,
    receivers: &[String],
) -> Result<bool> {
    let members = eligible(store, room, queued)?;
    // A press and a reply belong to the card's session, which may have asked from outside.
    let has_asked = |name: &str| !room.closed && surfaces.has_live(name, &room.place);
    Ok(receivers
        .iter()
        .all(|name| members.contains(name) || has_asked(name)))
}

/// Whether a session's text should leave the phone alone: it is the first one after a message to
/// everyone, which another session answers by default.
fn hushed(store: &Store, place: Snowflake, session: &str) -> Result<bool> {
    let Some(call) = store.unanswered_call(&place.to_string(), session)? else {
        return Ok(false);
    };
    let asked = call.parse::<Snowflake>()?.timestamp_ms();
    Ok(u64::try_from(now_ms()?)?.saturating_sub(asked) < HUSH)
}

/// Without a session that surely runs, any answer has to be noticed.
fn to_everyone(sessions: &[Session], heard: Vec<String>, chosen: &[impl AsRef<str>]) -> Choice {
    if presence(sessions, &heard[0]) == Some(Presence::Live) {
        Choice::Everyone(
            heard,
            chosen.iter().map(|name| name.as_ref().into()).collect(),
        )
    } else {
        Choice::Group(heard)
    }
}

/// Whether the owner wrote or pressed this, as Discord identifies them.
fn by_owner(discord: &DiscordClient, queued: &Queued) -> bool {
    discord
        .dm_owner()
        .is_some_and(|owner| queued.body["author_id"].as_str() == Some(&owner.to_string()))
}

fn surface_key(owner: &str, place: &str, name: &str) -> SurfaceKey {
    SurfaceKey {
        owner: owner.into(),
        place: place.into(),
        name: name.into(),
    }
}

/// Tells a person that their click or input has no receiver any more.
fn owner_gone(lang: Language, owner: &str, action: &Queued) -> Notice {
    Notice {
        origin: format!("owner-gone:{}", action.origin),
        place: action.place.clone(),
        text: lang.pick(
            format!("{owner} 세션이 끝나 선택이 전달되지 않았습니다."),
            format!("{owner} has ended, so your choice did not arrive."),
        ),
    }
}

/// The name of the project a session works in. A worktree lies inside its project.
pub(super) fn project(root: &str) -> &str {
    let root = ["/.agents/worktrees/", "/.claude/worktrees/"]
        .iter()
        .find_map(|inside| root.split_once(inside))
        .map_or(root, |(project, _)| project);
    root.trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or_default()
}

fn conversation_body(queued: &Queued, author: &str, address: Snowflake) -> Result<String> {
    // Records of an earlier version hold the finished text.
    if let Some(body) = queued.body["body"].as_str() {
        return Ok(body.to_owned());
    }
    Ok(person_message(
        author,
        &format!("c{address}"),
        queued.body["text"].as_str().unwrap_or_default(),
        &Vec::deserialize(&queued.body["attachments"])?,
    ))
}

fn conversation(
    discord: &DiscordClient,
    place: Snowflake,
    queued: &Queued,
) -> Result<(Snowflake, &'static str)> {
    let mut address = place;
    let mut remark = "";
    if queued.body["to"].is_null() && starts_threads(discord, place)? {
        let title = thread_title(queued.body["text"].as_str().unwrap_or_default());
        let message = queued.origin.parse()?;
        if let Some(thread) = thread_under(discord, place, message, &title, QUIET)? {
            address = thread;
        } else {
            remark = "\nmeolli could not start a thread. Reply in the channel.";
        }
    }
    Ok((address, remark))
}

/// Whether a message in this place gets a thread. A place that is gone holds none.
fn starts_threads(discord: &DiscordClient, place: Snowflake) -> Result<bool> {
    match discord.starts_threads(place) {
        Err(error) if error.is_refusal() => Ok(false),
        starts => Ok(starts?),
    }
}

/// The name of the channel around a place, if it can name a session. The home channel alone is
/// for everyone.
fn channel_name(discord: &DiscordClient, place: Snowflake) -> Result<Option<String>> {
    if !discord.whole_server() {
        return Ok(None);
    }
    match discord.channel_name(place) {
        // A DM has no name.
        Err(error) if error.is_refusal() => Ok(None),
        Err(DiscordError::InvalidResponse) => Ok(None),
        name => Ok(Some(name?)),
    }
}

/// The running session a channel is named after, by its own name or by its project. Among
/// several in one project it is the last one a person wrote to, or else the most active.
fn namesake<'a>(
    sessions: &'a [Session],
    channel: &str,
    last: Option<&'a Session>,
) -> Option<&'a Session> {
    let live = || {
        sessions
            .iter()
            .filter(|session| session.presence == Presence::Live)
    };
    let in_project = |session: &&Session| same_name(project(&session.root), channel);
    live()
        .find(|session| same_name(&session.name, channel))
        .or_else(|| last.filter(in_project))
        .or_else(|| live().find(in_project))
}

/// Finds or starts the thread of a message in a channel. None means that Discord refuses to
/// start one.
pub(super) fn thread_under(
    discord: &DiscordClient,
    channel: Snowflake,
    message: Snowflake,
    title: &str,
    minutes: u32,
) -> Result<Option<Snowflake>> {
    let existing = |discord: &DiscordClient| match discord.verify_place(message) {
        Ok(kind) => Ok(kind == ChannelKind::Thread),
        Err(error) if error.is_refusal() => Ok(false),
        Err(error) => Err(error),
    };
    if existing(discord)? {
        return Ok(Some(message));
    }
    match discord.create_thread(channel, message, title, minutes) {
        Ok(thread) => Ok(Some(thread)),
        // An earlier request may have started it although its answer was lost.
        Err(error) if error.is_refusal() => Ok(existing(discord)?.then_some(message)),
        Err(error) => Err(error.into()),
    }
}

/// The first line with words, cut to what a channel list shows.
pub(super) fn thread_title(text: &str) -> String {
    let line = text
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("meolli conversation");
    if line.chars().count() <= TITLE {
        return line.to_owned();
    }
    let cut: String = line.chars().take(TITLE - 1).collect();
    format!("{}…", cut.trim_end())
}

/// A diagnostic about the sender's own mail can outlive their membership.
/// It never represents a person, even when it concerns a goodbye.
fn diagnostic(record: &Queued) -> bool {
    record.body["author_id"].is_null()
        && (record.origin.starts_with("relay-error:")
            || record.origin.starts_with("surface-error:"))
}

/// Discord message and interaction IDs carry the original timestamp. Local
/// confirmations and errors have no such ID and cannot assert authorship.
pub(super) fn eligible(store: &Store, room: &Room, record: &Queued) -> Result<Vec<String>> {
    let event = if record.origin.starts_with("web-draft:") {
        // A confirmed local draft has a marker, not a Discord snowflake.
        // Its surface owner is still subject to the stored ordering check.
        Some((record.origin.as_str(), i64::MAX))
    } else if record.body["author_id"].is_string() {
        let id: Snowflake = record.origin.parse()?;
        Some((record.origin.as_str(), i64::try_from(id.timestamp_ms())?))
    } else {
        None
    };
    Ok(store.room_members(&room.place, event)?)
}

/// Whether pager delivers to this name. A session without an alias goes by its session ID.
pub(super) fn is_alias(name: &str) -> bool {
    let session_id = name.len() == 36
        && name.bytes().enumerate().all(|(index, c)| match index {
            8 | 13 | 18 | 23 => c == b'-',
            _ => c.is_ascii_hexdigit(),
        });
    !session_id && !name.is_empty() && name.len() <= 128 && !name.contains('@')
}

fn random_id() -> Result<String> {
    let mut data = [0; 16];
    getrandom::fill(&mut data).map_err(|_source| "could not create a pager relay identity")?;
    Ok(hex(&data))
}

fn hex(data: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut output = String::with_capacity(data.len() * 2);
    for byte in data {
        write!(output, "{byte:02x}").expect("String writes do not fail");
    }
    output
}
