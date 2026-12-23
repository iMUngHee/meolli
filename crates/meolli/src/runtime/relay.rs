//! Connects persisted relay records to the Discord runtime.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::Duration;

use meolli_discord::{ChannelKind, DiscordClient, Snowflake};
use meolli_relay::{
    End, IncomingRecord, Pager, PairMode, Presence, Record, RelayError, RelayResult, Session,
    Status, StorePair, Wait,
};
use meolli_store::{
    IncomingPosition, IncomingState, Notice, Record as Queued, RelayIdentity, RelayMail, Store,
    SurfaceKey,
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};

use super::backoff::Backoff;
use super::outbound::{Nudge, Places};
use super::relay_delivery::{Delivery, deliver, resolve_place};
use super::surface::Surfaces;
use super::{Result, now_ms, refused};

const BATCH: u32 = 8;
/// Discord allows 100 characters in a thread name.
const TITLE: usize = 80;

/// The installed pager with a deadline that keeps a relay round short.
pub(crate) fn installed() -> Pager {
    Pager::new("pager", None).with_timeout(Duration::from_secs(1))
}

pub(crate) struct Bridge {
    pager: Pager,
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
    pub(super) fn nudging(mut self, nudge: Nudge) -> Self {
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
            match self.address(store, discord, record) {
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
                    reject(store, surfaces, &result)?;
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
    fn address(&self, store: &mut Store, discord: &DiscordClient, queued: &Queued) -> Result<()> {
        let place: Snowflake = queued.place.parse()?;
        let mut body = queued.body["body"]
            .as_str()
            .ok_or("missing Discord mail body")?
            .to_owned();
        let text = queued.body["text"].as_str().unwrap_or_default();
        let mut address = place;
        if queued.body["to"].is_null() && place == discord.home_channel() {
            if let Some(thread) = home_thread(discord, &queued.origin, text)? {
                address = thread;
            } else {
                body.push_str(
                    "\nmeolli could not start a public thread. Reply in the private home channel.",
                );
            }
        }
        let notice = |text| Notice {
            origin: format!("receiver:{}", queued.origin),
            place: address.to_string(),
            text,
        };
        let (receiver, handover) = match queued.body["to"].as_str() {
            Some(owner) => (owner.to_owned(), None),
            None => match self.receiver(store, &address.to_string(), text)? {
                Choice::Known(receiver) => (receiver, None),
                Choice::Changed(receiver, text) => (receiver, Some(notice(text))),
                Choice::Nobody(text) => {
                    store.refuse_record(&queued.origin, &notice(text))?;
                    return Ok(());
                }
            },
        };
        let author = queued.body["author"].as_str().unwrap_or("meolli");
        store.stage_relay_mail(
            &self.identity,
            &RelayMail {
                origin: &queued.origin,
                from: &format!("c{address}"),
                to: &receiver,
                label: &format!("{author} (Discord)"),
                body: &body,
                handover: handover.as_ref(),
            },
        )?;
        Ok(())
    }

    /// Chooses the session that receives what a person wrote in a place.
    fn receiver(&self, store: &Store, place: &str, text: &str) -> Result<Choice> {
        let mut sessions = self.pager.sessions()?;
        sessions.retain(|session| is_alias(&session.name));
        let find = |name: &str| sessions.iter().find(|session| session.name == name);
        // Any word before a colon looks like an alias.
        if let Some(named) = text.split_once(':').and_then(|(name, _)| find(name)) {
            return Ok(if named.presence == Presence::Gone {
                Choice::Nobody(format!(
                    "{} has ended, so nobody received this.",
                    named.name
                ))
            } else {
                Choice::Known(named.name.clone())
            });
        }
        let bound = store.thread_receiver(place)?;
        let listed = bound.as_deref().and_then(find);
        if let Some(session) = listed.filter(|session| session.presence != Presence::Gone) {
            return Ok(Choice::Known(session.name.clone()));
        }
        let live = |session: &&Session| session.presence == Presence::Live;
        let last = store.last_receiver()?;
        let last = last.as_deref().and_then(find).filter(live);
        let Some(next) = last.or_else(|| sessions.iter().find(live)) else {
            return Ok(Choice::Nobody(
                "No agent session is running, so nobody received this. Start one and write again."
                    .into(),
            ));
        };
        let project = next.root.rsplit('/').next().unwrap_or_default();
        let receives = format!("{} in {project} receives this conversation", next.name);
        Ok(Choice::Changed(
            next.name.clone(),
            match (bound, listed) {
                (None, _) => format!("{receives}."),
                (Some(old), Some(_)) => format!(
                    "{old} has ended. {receives} from here on and has not seen the earlier messages."
                ),
                // A session that got another name still runs, and may be the one chosen here.
                (Some(old), None) => format!(
                    "pager no longer lists a session named {old}. {receives} from here on and may not have seen the earlier messages."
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
                let result = deliver_one(store, discord, surfaces, &position, record)?;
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
    store: &mut Store,
    discord: &DiscordClient,
    surfaces: &Surfaces,
    position: &IncomingPosition,
    record: &Record,
) -> Result<Terminal> {
    if !matches!(record.to.as_str(), "home" | "dm") && !record.to.starts_with('c') {
        return Ok(Terminal {
            status: Status::Rejected,
            reason: Some("unknown Discord destination".into()),
        });
    }
    let result = resolve_place(discord, &record.to).and_then(|place| {
        deliver(
            discord,
            store,
            surfaces,
            &Delivery {
                position,
                from: record.from.as_deref(),
                place,
                body: &record.body,
            },
        )?;
        if let Some(sender) = &record.from {
            store.advance_replies(&format!("c{place}"), sender)?;
        }
        Ok(())
    });
    match result {
        Ok(()) => Ok(Terminal {
            status: Status::Imported,
            reason: None,
        }),
        Err(error) if refused(error.as_ref()) => Ok(Terminal {
            status: Status::Rejected,
            reason: Some(format!("Discord destination is unavailable: {error}")),
        }),
        Err(error) => Err(error),
    }
}

/// Settles mail that pager refused.
fn reject(store: &mut Store, surfaces: &Surfaces, result: &RelayResult) -> Result<()> {
    let sequence = result.link.seq;
    tracing::warn!(sequence, "pager refused delivery to the requested alias");
    if let Some(action) = store.relay_source(sequence)?
        && let (Some(owner), Some(name)) =
            (action.body["to"].as_str(), action.body["surface"].as_str())
    {
        surfaces.retire(
            store,
            &SurfaceKey {
                owner: owner.into(),
                place: action.place.clone(),
                name: name.into(),
            },
        )?;
        store.post_notice(&Notice {
            origin: format!("owner-gone:{}", action.origin),
            place: action.place.clone(),
            text: "The session that made this screen is gone, so your input did not arrive.".into(),
        })?;
    }
    store.finish_relay_mail(sequence, "rejected", now_ms()?, result.reason.as_deref())?;
    Ok(())
}

/// Finds or starts the thread of a message in the home channel. None means that Discord
/// refuses to start one.
fn home_thread(discord: &DiscordClient, origin: &str, text: &str) -> Result<Option<Snowflake>> {
    let message = origin.parse()?;
    let existing = |discord: &DiscordClient| match discord.verify_place(message) {
        Ok(kind) => Ok(kind == ChannelKind::PublicThread),
        Err(error) if error.is_refusal() => Ok(false),
        Err(error) => Err(error),
    };
    if existing(discord)? {
        return Ok(Some(message));
    }
    match discord.create_thread(message, &thread_title(text)) {
        Ok(thread) => Ok(Some(thread)),
        // An earlier request may have started it although its answer was lost.
        Err(error) if error.is_refusal() => Ok(existing(discord)?.then_some(message)),
        Err(error) => Err(error.into()),
    }
}

/// The first line with words, cut to what a channel list shows.
fn thread_title(text: &str) -> String {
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
