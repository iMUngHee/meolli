//! Discord controls use the same owner checks and delivery queue as typed commands.
use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};

use meolli_discord::{DiscordClient, Snowflake, nonce};
use meolli_discord_render::{SendMarker, render_plain_text};
use meolli_relay::{Activity, Client, Session};
use meolli_store::{Record, Store};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::{Clients, details::Details, displayable, fresh};
use crate::runtime::{Result, relay_delivery::send_body};

const LIST: &str = "sessions:list";
const EXPIRED: &str = "This control expired. Refresh the session list.";
const PAGE: usize = 6;

// Distinguish a reused alias without putting a session ID in the message.
pub(super) fn tag(session: &Session) -> String {
    let digest = Sha256::digest(session.id.as_deref().unwrap_or_default());
    format!(
        "{:016x}",
        u64::from_be_bytes(digest[..8].try_into().expect("eight digest bytes"))
    )
}

fn row(label: &str) -> Value {
    json!({"type":1,"components":[{"type":2,"style":2,"label":label,"custom_id":LIST}]})
}

pub(in crate::runtime) fn launcher(
    discord: &DiscordClient,
    store: &mut Store,
    place: Snowflake,
    origin: &str,
) -> Result<()> {
    send_body(
        discord,
        store,
        (place, &format!("sessions:{origin}")),
        None,
        |marker| {
            let mut body = render_plain_text("**Session controls**", marker);
            body["components"]
                .as_array_mut()
                .expect("text has components")
                .push(row("View sessions"));
            body
        },
    )?;
    Ok(())
}

pub(super) fn post(
    clients: &Clients,
    store: &mut Store,
    discord: &DiscordClient,
    place: Snowflake,
    queued: &Record,
    sessions: &[Session],
) -> Result<()> {
    let details = Details::load(clients, sessions);
    let pages = sessions.len().div_ceil(PAGE).max(1);
    for i in 0..pages {
        let page = &sessions[i * PAGE..sessions.len().min((i + 1) * PAGE)];
        let origin = format!("sessions:list:{}:{i}", queued.origin);
        send_body(discord, store, (place, &origin), None, |marker| {
            render(marker, page, &details)
        })?;
    }
    store.acknowledge(&queued.origin)?;
    Ok(())
}

fn render(marker: SendMarker, sessions: &[Session], details: &Details) -> Value {
    let heading = if sessions.is_empty() {
        "No live sessions here."
    } else {
        "## Sessions\n-# Stop buttons expire in 60 seconds."
    };
    let mut body = render_plain_text(heading, marker);
    let components = body["components"]
        .as_array_mut()
        .expect("text has components");
    for session in sessions {
        let (verb, label) = if session.client == Client::Claude {
            ("request", "Ask to stop")
        } else {
            ("stop", "Stop")
        };
        let id = format!(
            "sessions:{verb}:{}:{}:{}",
            marker.get(),
            tag(session),
            session.name
        );
        let disabled = session.id.is_none()
            || match session.client {
                Client::Claude => false,
                Client::Codex => session.activity != Activity::Active,
                Client::Unknown => true,
            };
        let description = details.describe(session);

        components.push(
            json!({"type":9,"components":[{"type":10,"content":description}],
            "accessory":{"type":2,"style":2,"label":label,"custom_id":id,"disabled":disabled}}),
        );
    }
    components.push(row("Refresh"));
    body
}

struct Pending {
    place: Snowflake,
    user: Snowflake,
    name: String,
    tag: String,
    at: i64,
    cooperative: bool,
}

#[derive(Default)]
pub(in crate::runtime) struct Confirmations(Mutex<HashMap<String, Pending>>);

pub(in crate::runtime) struct Press<'a> {
    pub place: Snowflake,
    pub user: Snowflake,
    pub message: Option<Snowflake>,
    pub id: Snowflake,
    pub control: &'a str,
    pub now: i64,
}

fn private(text: &str) -> Value {
    json!({"type":4,"data":{"flags":64,"content":text,"allowed_mentions":{"parse":[]}}})
}

impl Confirmations {
    pub(in crate::runtime) fn answer(
        &self,
        store: &Store,
        owner: Option<Snowflake>,
        press: &Press<'_>,
    ) -> Result<(Value, Option<Record>)> {
        if Some(press.user) != owner {
            return Ok((
                private("Session controls are only available to the owner."),
                None,
            ));
        }
        let expired = || (private(EXPIRED), None);
        if store
            .room(&press.place.to_string())?
            .is_some_and(|room| room.closed)
        {
            return Ok(expired());
        }
        let record = |text: &str| Record {
            origin: press.id.to_string(),
            place: press.place.to_string(),
            body: json!({"text":text,"author_id":press.user.to_string(),"author":"Owner","attachments":[]}),
        };
        if press.control == LIST {
            return Ok((json!({"type":6}), Some(record("!status"))));
        }
        let mut pending = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        pending.retain(|_, p| fresh(p.at, press.now));
        if let Some(key) = press
            .control
            .strip_prefix("sessions:confirm:")
            .or_else(|| press.control.strip_prefix("sessions:cancel:"))
        {
            let Some(p) = pending.get(key) else {
                return Ok(expired());
            };
            if p.place != press.place || p.user != press.user {
                return Ok(expired());
            }
            let p = pending.remove(key).expect("checked under the same lock");
            let cancelled = press.control.starts_with("sessions:cancel:");
            let text = if cancelled {
                "Cancelled."
            } else {
                "Checking the session…"
            };
            let action = if cancelled {
                None
            } else {
                let mut request = record(&format!("!stop @{}", p.name));
                request.body["card_ms"] = json!(p.at);
                request.body["session_tag"] = json!(p.tag);
                Some(request)
            };
            return Ok((
                json!({"type":7,"data":{"content":text,"components":[]}}),
                action,
            ));
        }
        let Some(p) = proposal(store, press)? else {
            return Ok(expired());
        };
        let key = nonce()?;
        let mut reply = if p.cooperative {
            private(&format!(
                "Ask @{} to stop? Claude may finish the running tool first.",
                p.name
            ))
        } else {
            private(&format!(
                "Stop the current turn for @{}? Commands already started can keep running.",
                p.name
            ))
        };
        reply["data"]["components"] = json!([{"type":1,"components":[
            {"type":2,"style":4,"label":"Confirm stop","custom_id":format!("sessions:confirm:{key}")},
            {"type":2,"style":2,"label":"Cancel","custom_id":format!("sessions:cancel:{key}")}
        ]}]);
        pending.insert(key, p);
        Ok((reply, None))
    }
}

fn proposal(store: &Store, press: &Press<'_>) -> Result<Option<Pending>> {
    let mut words = press.control.split(':');
    let (
        Some("sessions"),
        Some(verb @ ("stop" | "request")),
        Some(marker),
        Some(tag),
        Some(name),
        None,
    ) = (
        words.next(),
        words.next(),
        words.next(),
        words.next(),
        words.next(),
        words.next(),
    )
    else {
        return Ok(None);
    };
    let (Ok(marker), Some(message)) = (marker.parse(), press.message) else {
        return Ok(None);
    };
    let Some(sent) = store.send(marker)? else {
        return Ok(None);
    };
    if !displayable(name)
        || !sent.origin.starts_with("sessions:list:")
        || sent.place != press.place.to_string()
        || sent.message != Some(message.to_string())
        || !fresh(sent.created_ms, press.now)
    {
        return Ok(None);
    }
    let Some(body) = sent.body else {
        return Ok(None);
    };
    let body: Value = serde_json::from_str(&body)?;
    let Some(_button) = body["components"].as_array().and_then(|rows| {
        rows.iter()
            .map(|r| &r["accessory"])
            .find(|b| b["custom_id"] == press.control && b["disabled"] == false)
    }) else {
        return Ok(None);
    };
    Ok(Some(Pending {
        place: press.place,
        user: press.user,
        name: name.into(),
        tag: tag.into(),
        at: sent.created_ms,
        cooperative: verb == "request",
    }))
}
