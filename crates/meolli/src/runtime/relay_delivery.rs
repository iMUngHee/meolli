//! Processes the Discord side of a pager record in durable parts.

use meolli_a2ui::A2uiError;
use meolli_agent::{RawPart, error_notice, local_error, unwrap};
use meolli_discord::{DiscordClient, Error as DiscordError, Snowflake};
use meolli_discord_render::{SendMarker, render_plain_text, split_plain_text};
use meolli_store::{DispatchCommit, IncomingPosition, Record, ReplyState, Store};
use serde_json::json;

use super::surface::{Surfaces, confirm};
use super::{Result, now_ms};

pub(super) struct Delivery<'a> {
    pub position: &'a IncomingPosition,
    pub from: Option<&'a str>,
    pub place: Snowflake,
    pub body: &'a str,
}

pub(super) fn resolve_place(discord: &DiscordClient, address: &str) -> Result<Snowflake> {
    let place = match address {
        "home" => discord.home_channel(),
        "dm" => discord.open_dm(discord.dm_owner().ok_or("no configured Discord DM owner")?)?,
        raw => raw
            .strip_prefix('c')
            .ok_or("unknown Discord address")?
            .parse()?,
    };
    discord.verify_place(place)?;
    Ok(place)
}

pub(super) fn deliver(
    discord: &DiscordClient,
    store: &mut Store,
    surfaces: &mut Surfaces,
    delivery: &Delivery<'_>,
    default_agent: &str,
) -> Result<()> {
    if delivery.body.len() > crate::MAX_BODY {
        notice(
            store,
            delivery,
            0,
            "The response exceeds the 64 KiB pager body limit.",
        )?;
        return Ok(());
    }
    for (index, part) in unwrap(delivery.body).into_iter().enumerate() {
        let index = u32::try_from(index + 1)?;
        if store.relay_part_done(delivery.position, index)? {
            continue;
        }
        match part {
            RawPart::Text(text) => deliver_text(discord, store, delivery, text, index)?,
            RawPart::Block {
                is_final: false, ..
            } => {
                notice(store, delivery, index, "The A2UI block has no closing tag.")?;
            }
            RawPart::Block {
                content,
                is_final: true,
            } => {
                let Some(owner) = delivery
                    .from
                    .filter(|owner| *owner == default_agent || discord.agent_allowed(owner))
                else {
                    notice(
                        store,
                        delivery,
                        index,
                        "This sender cannot own a Discord surface.",
                    )?;
                    store.finish_relay_part(delivery.position, index)?;
                    continue;
                };
                let body = format!("<a2ui-json>\n{content}\n</a2ui-json>");
                match surfaces.stage(
                    store,
                    owner,
                    delivery.place,
                    &body,
                    Some((delivery.position, index)),
                ) {
                    Ok(()) => {}
                    Err(error) if error.downcast_ref::<A2uiError>().is_some() => {
                        let detail = error
                            .downcast_ref::<A2uiError>()
                            .expect("checked error type");
                        store_notice(store, delivery, index, &error_notice(detail))?;
                    }
                    Err(error) => return Err(error),
                }
            }
        }
        store.finish_relay_part(delivery.position, index)?;
    }
    surfaces.recover_sends(store, discord)?;
    surfaces.flush(store, discord)
}

fn deliver_text(
    discord: &DiscordClient,
    store: &mut Store,
    delivery: &Delivery<'_>,
    text: &str,
    part: u32,
) -> Result<()> {
    let chunks = match split_plain_text(text) {
        Ok(chunks) => chunks,
        Err(error) => return notice(store, delivery, part, &error.to_string()),
    };
    for (index, chunk) in chunks.iter().enumerate() {
        let origin = format!(
            "relay-text:{}:{}:{part}:{index}",
            delivery.position.source_store, delivery.position.origin
        );
        if !send_text(discord, store, delivery.place, &origin, chunk)? {
            notice(
                store,
                delivery,
                part,
                "Discord may have posted a text message. Check the conversation.",
            )?;
        }
    }
    if let Some(from) = delivery.from
        && !chunks.is_empty()
    {
        store.bind_thread(&delivery.place.to_string(), from)?;
    }
    Ok(())
}

fn send_text(
    discord: &DiscordClient,
    store: &mut Store,
    place: Snowflake,
    origin: &str,
    text: &str,
) -> Result<bool> {
    let send = store.reserve_send(
        origin,
        &place.to_string(),
        &meolli_discord::nonce()?,
        now_ms()?,
    )?;
    if send.message.is_some() || send.uncertain {
        return Ok(!send.uncertain);
    }
    let marker = SendMarker::new(send.marker).ok_or("invalid send marker")?;
    if send.body.is_none() {
        store.stage_send(send.marker, &render_plain_text(text, marker), None)?;
    }
    let send = store
        .send(send.marker)?
        .ok_or("the relay send reservation disappeared")?;
    if let Some(id) = confirm(discord, &send)? {
        store.finish_send(send.marker, &id.to_string(), None)?;
        Ok(true)
    } else {
        store.mark_send_uncertain(send.marker)?;
        Ok(false)
    }
}

pub(super) fn show_reply(
    discord: &DiscordClient,
    store: &mut Store,
    state: &ReplyState,
) -> Result<()> {
    let message = state.origin.parse()?;
    let place = state.place.parse()?;
    discord.reply_reaction(place, message, reply_emoji(&state.desired)?, true)?;
    if let Some(previous) = &state.shown {
        discord.reply_reaction(place, message, reply_emoji(previous)?, false)?;
    }
    if state.desired == "rejected" {
        let destination = resolve_place(discord, &state.address)?;
        let reason = state
            .reason
            .as_deref()
            .unwrap_or("the receiving session was unavailable");
        let reason: String = reason.chars().take(1000).collect();
        let body = format!("Pager could not deliver this message. {reason}");
        send_text(
            discord,
            store,
            destination,
            &format!("relay-rejection:{}", state.origin),
            &body,
        )?;
    }
    Ok(())
}

fn reply_emoji(state: &str) -> Result<&'static str> {
    match state {
        "sent" => Ok("📨"),
        "waiting" => Ok("⏳"),
        "active" => Ok("✅"),
        "rejected" => Ok("❌"),
        _ => Err("unknown stored reply state".into()),
    }
}

fn notice(store: &mut Store, delivery: &Delivery<'_>, part: u32, message: &str) -> Result<()> {
    let summary = local_error(Some(part as usize), message);
    store_notice(store, delivery, part, &summary)
}

fn store_notice(
    store: &mut Store,
    delivery: &Delivery<'_>,
    part: u32,
    summary: &str,
) -> Result<()> {
    let Some(to) = delivery.from else {
        return Ok(());
    };
    let source = &delivery.position.source_store;
    let id = delivery.position.origin;
    let record = Record {
        origin: format!("relay-error:{source}:{id}:{part}"),
        place: delivery.place.to_string(),
        body: json!({"to":to,"body":format!("{summary}\nPager origin {id}.")}),
    };
    store.commit_dispatch(DispatchCommit {
        record: Some(&record),
        ..DispatchCommit::default()
    })?;
    Ok(())
}

pub(super) fn permanent(error: &(dyn std::error::Error + 'static)) -> bool {
    matches!(
        error.downcast_ref::<DiscordError>(),
        Some(
            DiscordError::Privacy(_)
                | DiscordError::InvalidId
                | DiscordError::NotOwned
                | DiscordError::Http {
                    status: 401 | 403 | 404,
                    ..
                }
        )
    )
}
