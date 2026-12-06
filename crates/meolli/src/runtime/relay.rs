//! Connects persisted relay records to the Discord runtime.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use meolli_discord::{ChannelKind, DiscordClient, Snowflake};
use meolli_relay::{
    End, IncomingRecord, Pager, PairMode, Record, RelayError, RelayResult, Status, StorePair, Wait,
};
use meolli_store::{IncomingPosition, IncomingState, RelayIdentity, RelayMail, Store};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};

use super::relay_delivery::{Delivery, deliver, permanent, resolve_place, show_reply};
use super::surface::Surfaces;
use super::{Result, now_ms};

const BATCH: u32 = 8;

pub(crate) struct Bridge {
    pager: Pager,
    pair: StorePair,
    identity: RelayIdentity,
    alias: String,
    blocked: bool,
    import_after: Option<Instant>,
    waiter: Option<Waiter>,
    wait_enabled: bool,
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
    pub(crate) fn open(store: &Store, alias: &str) -> Result<Self> {
        if !valid_alias(alias) {
            return Err("invalid default pager alias".into());
        }
        let pager = Pager::new("pager", None).with_timeout(Duration::from_secs(1));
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
            alias: alias.into(),
            blocked: false,
            import_after: None,
            waiter: None,
            wait_enabled: true,
        })
    }

    pub(super) fn round(
        &mut self,
        store: &mut Store,
        discord: &DiscordClient,
        surfaces: &mut Surfaces,
    ) -> Result<()> {
        if self.blocked {
            return Ok(());
        }
        self.import(store, discord)?;
        let now = now_ms()?;
        for reply in store.pending_replies(now, BATCH)? {
            match show_reply(discord, store, &reply) {
                Ok(()) => store.save_reply(&reply.origin, Some(&reply.desired), 0)?,
                Err(error) if permanent(error.as_ref()) => {
                    store.save_reply(&reply.origin, Some(&reply.desired), 0)?;
                }
                Err(error) => {
                    tracing::debug!(reason = %error, "Discord reply reaction deferred");
                    store.save_reply(&reply.origin, reply.shown.as_deref(), now + 60_000)?;
                }
            }
        }
        if self.blocked {
            return Ok(());
        }
        if let Some(waiter) = self.waiter.as_ref()
            && !waiter.worker.is_finished()
        {
            return Ok(());
        }
        if let Some(waiter) = self.waiter.take()
            && matches!(waiter.worker.join(), Ok(Ok(Wait::PollFallback)))
        {
            self.wait_enabled = false;
        }
        let batch = self.pager.out(&self.pair, BATCH as usize)?;
        if batch.lines.is_empty() && batch.end == End::Complete && self.wait_enabled {
            let pager = self.pager.clone();
            let cancelled = Arc::new(AtomicBool::new(false));
            let signal = Arc::clone(&cancelled);
            let worker = std::thread::spawn(move || pager.wait(Duration::from_secs(5), &signal));
            self.waiter = Some(Waiter { cancelled, worker });
            return Ok(());
        }
        let mut results = Vec::new();
        for input in &batch.lines {
            let result = self.receive(store, discord, surfaces, input);
            match result {
                Ok(Some(result)) => {
                    results.push(result);
                    if self.blocked {
                        break;
                    }
                }
                Ok(None) => break,
                Err(error) => {
                    tracing::warn!(reason = %error, "Discord delivery deferred");
                    break;
                }
            }
        }
        if !results.is_empty() {
            let end = self.pager.ack(&self.pair, &results)?;
            if end == End::Refused {
                self.blocked = true;
            }
        }
        if batch.end == End::Refused {
            self.blocked = true;
        }
        Ok(())
    }

    fn import(&mut self, store: &mut Store, discord: &DiscordClient) -> Result<()> {
        if self
            .import_after
            .is_some_and(|after| after > Instant::now())
        {
            return Ok(());
        }
        for queued in store.records(BATCH)? {
            if store.relay_mail_staged(&queued.origin)? {
                continue;
            }
            let place: Snowflake = queued.place.parse()?;
            let body = queued.body["body"]
                .as_str()
                .ok_or("missing Discord mail body")?;
            let explicit = queued.body["text"].as_str().and_then(alias_prefix);
            let address = if queued.body["to"].is_null() && place == discord.home_channel() {
                home_thread(discord, &queued.origin).unwrap_or(place)
            } else {
                place
            };
            let prior = store.thread_receiver(&address.to_string())?;
            let alias = queued.body["to"]
                .as_str()
                .or(explicit)
                .or(prior.as_deref())
                .unwrap_or(&self.alias);
            let body = if place == discord.home_channel()
                && address == place
                && queued.body["to"].is_null()
            {
                format!(
                    "{body}\nmeolli could not confirm the public thread. Reply in the private home channel."
                )
            } else {
                body.to_owned()
            };
            let author = queued.body["author"].as_str().unwrap_or("meolli");
            store.stage_relay_mail(
                &self.identity,
                &RelayMail {
                    origin: &queued.origin,
                    from: &format!("c{address}"),
                    to: alias,
                    label: &format!("{author} (Discord)"),
                    body: &body,
                },
            )?;
        }
        let messages: Vec<Record> = store
            .relay_mail(BATCH)?
            .into_iter()
            .map(serde_json::from_value)
            .collect::<std::result::Result<_, _>>()?;
        if messages.is_empty() {
            return Ok(());
        }
        let batch = self.pager.import(&self.pair, &messages)?;
        for result in batch.lines {
            match result.status {
                Status::Imported | Status::Duplicate | Status::Rejected => {
                    if result.status == Status::Rejected {
                        tracing::warn!(
                            sequence = result.link.seq,
                            "pager refused delivery to the requested alias"
                        );
                    }
                    store.finish_relay_mail(
                        result.link.seq,
                        if result.status == Status::Rejected {
                            "rejected"
                        } else {
                            "sent"
                        },
                        now_ms()?,
                        result.reason.as_deref(),
                    )?;
                }
                Status::Deferred => {
                    let delay = result.retry_after_ms.unwrap_or(1_000);
                    self.import_after = Instant::now().checked_add(Duration::from_millis(delay));
                    break;
                }
                Status::Refused => {
                    self.blocked = true;
                    break;
                }
            }
        }
        if batch.end == End::Refused {
            self.blocked = true;
        }
        Ok(())
    }

    fn receive(
        &mut self,
        store: &mut Store,
        discord: &DiscordClient,
        surfaces: &mut Surfaces,
        input: &IncomingRecord,
    ) -> Result<Option<RelayResult>> {
        let IncomingRecord::Supported { record, .. } = input else {
            tracing::warn!("pager relay offered an unsupported wire version");
            self.blocked = true;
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
                self.blocked = true;
                tracing::warn!("pager relay origin conflicts with an earlier record");
                return Ok(Some(RelayResult::answer(
                    input,
                    Status::Refused,
                    Some("conflicting origin or body".into()),
                )));
            }
            IncomingState::Pending => {
                let result = deliver_one(store, discord, surfaces, &position, record, &self.alias)?;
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
    surfaces: &mut Surfaces,
    position: &IncomingPosition,
    record: &Record,
    alias: &str,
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
            alias,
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
        Err(error) if permanent(error.as_ref()) => Ok(Terminal {
            status: Status::Rejected,
            reason: Some("Discord destination is unavailable".into()),
        }),
        Err(error) => Err(error),
    }
}

fn home_thread(discord: &DiscordClient, origin: &str) -> Option<Snowflake> {
    let message = origin.parse().ok()?;
    if matches!(discord.verify_place(message), Ok(ChannelKind::PublicThread)) {
        return Some(message);
    }
    discord
        .create_thread(message, "meolli conversation")
        .ok()
        .or_else(|| {
            matches!(discord.verify_place(message), Ok(ChannelKind::PublicThread))
                .then_some(message)
        })
}

fn alias_prefix(text: &str) -> Option<&str> {
    let (prefix, _) = text.split_once(':')?;
    valid_alias(prefix).then_some(prefix)
}

pub(crate) fn valid_alias(alias: &str) -> bool {
    !alias.is_empty()
        && alias.len() <= 128
        && alias
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"_-".contains(&c))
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
