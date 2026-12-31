//! Processes the Discord side of a pager record in durable parts.

use meolli_a2ui::A2uiError;
use meolli_agent::{RawPart, error_notice, local_error, mail_error, mail_refusal, unwrap};
use meolli_discord::{ChannelKind, DiscordClient, Error as DiscordError, Snowflake};
use meolli_discord_render::{SendMarker, render_plain_text, split_plain_text};
use meolli_relay::{Pager, Presence};
use meolli_store::{DispatchCommit, IncomingPosition, Notice, Record, ReplyState, Store};
use serde_json::{Value, json};

use super::relay::is_alias;
use super::surface::{Surfaces, confirm, staged_body};
use super::words::{CardIssue, Language};
use super::{Result, now_ms, refused};

/// Discord's message flag for one that sends no push or desktop notification.
const SUPPRESS_NOTIFICATIONS: u64 = 1 << 12;
/// How many reply states one round shows.
const BATCH: u32 = 8;

pub(super) struct Delivery<'a> {
    pub pager: &'a Pager,
    pub position: &'a IncomingPosition,
    pub from: Option<&'a str>,
    pub place: Snowflake,
    /// The person whom the first text notifies.
    pub calls: Option<Snowflake>,
    /// Whether its texts notify nobody. Its surfaces still do, because they may ask something.
    pub quiet: bool,
    pub body: &'a str,
}

impl Delivery<'_> {
    /// The mail as its sender knows it.
    fn name(&self) -> String {
        format!("#{} to c{}@discord", self.position.origin, self.place)
    }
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

/// Handles the parts of one mail in order. An error means that Discord could not take one of
/// them, and the parts already done are not repeated.
pub(super) fn deliver(
    discord: &DiscordClient,
    store: &mut Store,
    surfaces: &Surfaces,
    delivery: &Delivery<'_>,
) -> Result<()> {
    if delivery.body.len() > crate::MAX_BODY {
        let problem = "The body exceeds the 64 KiB pager limit.";
        let summary = mail_refusal(&delivery.name(), None, problem);
        return store_notice(store, delivery, 0, &summary, None);
    }
    for (index, part) in unwrap(delivery.body).into_iter().enumerate() {
        let index = u32::try_from(index + 1)?;
        if store.relay_part_done(delivery.position, index)? {
            continue;
        }
        // The surfaces of earlier parts come first, also when this mail is tried again.
        post_surfaces(discord, store, surfaces, delivery)?;
        match part {
            RawPart::Text(text) => deliver_text(discord, store, delivery, text, index)?,
            RawPart::Block {
                is_final: false, ..
            } => {
                let reason = "The A2UI block has no closing tag.";
                if delivery.from.is_some() {
                    card_failure(
                        store,
                        surfaces,
                        delivery,
                        index,
                        &mail_refusal(&delivery.name(), Some(index), reason),
                    )?;
                } else {
                    refuse_part(store, delivery, index, reason)?;
                }
            }
            RawPart::Block {
                content,
                is_final: true,
            } => {
                // Pager delivers clicks to aliases only.
                if let Some(owner) = delivery.from.filter(|from| is_alias(from)) {
                    stage_block(store, surfaces, delivery, owner, content, index)?;
                } else {
                    refuse_block(store, delivery, index)?;
                }
            }
        }
        store.finish_relay_part(delivery.position, index)?;
    }
    post_surfaces(discord, store, surfaces, delivery)
}

/// Posts the surfaces this mail has created so far. Edits follow by themselves, because they
/// have no place among the messages.
fn post_surfaces(
    discord: &DiscordClient,
    store: &mut Store,
    surfaces: &Surfaces,
    delivery: &Delivery<'_>,
) -> Result<()> {
    delivery.from.map_or(Ok(()), |sender| {
        surfaces.post_new(store, discord, sender, delivery.place)
    })
}

fn stage_block(
    store: &mut Store,
    surfaces: &Surfaces,
    delivery: &Delivery<'_>,
    owner: &str,
    content: &str,
    part: u32,
) -> Result<()> {
    let body = format!("<a2ui-json>\n{content}\n</a2ui-json>");
    let position = Some((delivery.position, part));
    let Err(error) = surfaces.stage(store, owner, delivery.place, &body, position) else {
        return Ok(());
    };
    match error.downcast_ref::<A2uiError>() {
        // An error about a message that names no surface has an empty surface ID.
        Some(detail)
            if detail.surface_id().is_some_and(|id| !id.is_empty())
                || detail.function_call_id().is_some() =>
        {
            card_failure(store, surfaces, delivery, part, &error_notice(detail))
        }
        Some(detail) => card_failure(
            store,
            surfaces,
            delivery,
            part,
            &mail_refusal(&delivery.name(), Some(part), detail.message()),
        ),
        None => Err(error),
    }
}

/// Reports a surface from a sender whose clicks would have nowhere to go.
fn refuse_block(store: &mut Store, delivery: &Delivery<'_>, part: u32) -> Result<()> {
    if delivery.from.is_some() {
        let problem = "This sender cannot own a Discord surface.";
        refuse_part(store, delivery, part, problem)?;
    }
    let sender = delivery.from.unwrap_or("A session without an address");
    let position = delivery.position;
    store.post_notice(&Notice {
        origin: format!(
            "relay-owner:{}:{}:{part}",
            position.source_store, position.origin
        ),
        place: delivery.place.to_string(),
        text: format!(
            "{sender} sent a screen that meolli cannot show, because replies could not reach that session."
        ),
    })?;
    Ok(())
}

fn deliver_text(
    discord: &DiscordClient,
    store: &mut Store,
    delivery: &Delivery<'_>,
    text: &str,
    part: u32,
) -> Result<()> {
    let calls = delivery.calls.filter(|_| part == 1);
    let text = match calls {
        Some(person) => format!("<@{person}> {}", text.trim_start()),
        None => text.to_owned(),
    };
    let chunks = match split_plain_text(&text) {
        Ok(chunks) => chunks,
        Err(error) => return refuse_part(store, delivery, part, error.message()),
    };
    for (index, chunk) in chunks.iter().enumerate() {
        let origin = format!(
            "relay-text:{}:{}:{part}:{index}",
            delivery.position.source_store, delivery.position.origin
        );
        let voice = Voice {
            speaker: delivery.from.filter(|from| is_alias(from)),
            calls: calls.filter(|_| index == 0),
            quiet: delivery.quiet,
        };
        match send_as(discord, store, delivery.place, &origin, chunk, voice) {
            Ok(Some(_)) => {}
            Ok(None) => notice(
                store,
                delivery,
                part,
                "Discord may have posted a text message. Check the conversation.",
            )?,
            // Only this content is at fault, so the rest of the mail still goes out.
            Err(error) if status(error.as_ref()) == Some(400) => {
                notice(store, delivery, part, &error.to_string())?;
            }
            Err(error) => return Err(error),
        }
    }
    if let Some(from) = delivery.from.filter(|from| is_alias(from))
        && !chunks.is_empty()
    {
        if takes_part(discord, store, delivery, from)? {
            store.bind_thread(&delivery.place.to_string(), from)?;
        }
        if let Some(room) = store.room(&delivery.place.to_string())?
            && !room.closed
            && let Err(error) =
                super::mobile::cards::launcher(discord, store, delivery.place, &room.origin)
        {
            tracing::warn!(reason=%error,"Could not show session controls");
        }
    }
    Ok(())
}

/// Whether later messages in a place go to a session that just wrote there. One that only came
/// by, as with a card, leaves the thread to the session that the person talks with, as long as
/// that one runs.
fn takes_part(
    discord: &DiscordClient,
    store: &Store,
    delivery: &Delivery<'_>,
    session: &str,
) -> Result<bool> {
    let (place, address) = (delivery.place, format!("c{}", delivery.place));
    let partner = match store.thread_receiver(&place.to_string())? {
        Some(bound) => Some(bound),
        None => store.last_receiver_in(&address)?,
    };
    let Some(partner) = partner.filter(|partner| partner != session) else {
        return Ok(true);
    };
    if store.was_addressed(&address, session)?
        || discord.verify_place(place)? == ChannelKind::DirectMessage
    {
        return Ok(true);
    }
    // A roster that cannot be read does not say that anyone has ended.
    Ok(delivery.pager.sessions().is_ok_and(|sessions| {
        !sessions
            .iter()
            .any(|one| one.name == partner && one.presence != Presence::Gone)
    }))
}

/// Posts a text of meolli's own once per origin and returns its message, or None when Discord
/// may or may not have posted it.
pub(super) fn send_text(
    discord: &DiscordClient,
    store: &mut Store,
    place: Snowflake,
    origin: &str,
    text: &str,
) -> Result<Option<Snowflake>> {
    // Small print goes with what the person has just written, or with a text that notifies.
    let voice = Voice {
        quiet: text.starts_with("-# "),
        ..Voice::default()
    };
    let message = send_as(discord, store, place, origin, text, voice)?;
    keep_closed(discord, store, place)?;
    Ok(message)
}

/// Puts a closed room away again after a post or an edit has brought its thread back.
pub(super) fn keep_closed(discord: &DiscordClient, store: &Store, place: Snowflake) -> Result<()> {
    if store
        .room(&place.to_string())?
        .is_some_and(|room| room.closed)
        && let Err(error) = discord.archive_thread(place)
    {
        tracing::warn!(reason = %error, "Discord keeps showing a closed room");
    }
    Ok(())
}

/// In whose name a text appears, and whom it notifies.
#[derive(Default, Clone, Copy)]
struct Voice<'a> {
    speaker: Option<&'a str>,
    calls: Option<Snowflake>,
    quiet: bool,
}

fn send_as(
    discord: &DiscordClient,
    store: &mut Store,
    place: Snowflake,
    origin: &str,
    text: &str,
    voice: Voice<'_>,
) -> Result<Option<Snowflake>> {
    send_body(discord, store, (place, origin), voice.speaker, |marker| {
        let mut body = render_plain_text(text, marker);
        if let Some(person) = voice.calls {
            body["allowed_mentions"] = json!({"users":[person.to_string()]});
        }
        if voice.quiet {
            let flags = body["flags"].as_u64().unwrap_or_default();
            body["flags"] = json!(flags | SUPPRESS_NOTIFICATIONS);
        }
        body
    })
}

/// Posts a message once per origin. `body` makes it when nothing was posted for the origin yet.
pub(super) fn send_body(
    discord: &DiscordClient,
    store: &mut Store,
    (place, origin): (Snowflake, &str),
    speaker: Option<&str>,
    body: impl FnOnce(SendMarker) -> Value,
) -> Result<Option<Snowflake>> {
    let send = store.reserve_send(
        origin,
        &place.to_string(),
        &meolli_discord::nonce()?,
        now_ms()?,
        speaker,
    )?;
    if let Some(message) = &send.message {
        return Ok(Some(message.parse()?));
    }
    if send.uncertain {
        return Ok(None);
    }
    let marker = SendMarker::new(send.marker).ok_or("invalid send marker")?;
    if send.body.is_none() {
        store.stage_send(send.marker, &body(marker), None)?;
    }
    let send = store
        .send(send.marker)?
        .ok_or("the relay send reservation disappeared")?;
    let body = staged_body(&send)?;
    let message = confirm(store, discord, &send, (&body).into())?.map(|sent| sent.id);
    match message {
        Some(id) => store.finish_send(send.marker, &id.to_string(), None)?,
        None => store.mark_send_uncertain(send.marker)?,
    }
    Ok(message)
}

/// Shows people what became of their messages.
pub(super) fn show_replies(store: &mut Store, discord: &DiscordClient) -> Result<()> {
    let now = now_ms()?;
    for reply in store.pending_replies(now, BATCH)? {
        match show_reply(discord, store, &reply) {
            Ok(()) => store.save_reply(&reply.origin, Some(&reply.desired), 0)?,
            Err(error) if refused(error.as_ref()) => {
                tracing::warn!(reason = %error, message = reply.origin, "Discord refused a reply state");
                store.save_reply(&reply.origin, Some(&reply.desired), 0)?;
            }
            Err(error) => {
                tracing::debug!(reason = %error, "Discord reply reaction deferred");
                store.save_reply(&reply.origin, reply.shown.as_deref(), now + 60_000)?;
            }
        }
    }
    Ok(())
}

pub(super) fn show_reply(
    discord: &DiscordClient,
    store: &mut Store,
    state: &ReplyState,
) -> Result<()> {
    let message = state.origin.parse()?;
    let place = state.place.parse()?;
    let reacted = discord.reply_reaction(place, message, reply_emoji(&state.desired)?, true);
    match reacted {
        // The explanation of a rejection has to reach the person without the reaction too.
        Err(error) if error.is_refusal() && state.desired == "rejected" => {
            tracing::warn!(reason = %error, "Discord refused a reply reaction");
        }
        reacted => {
            reacted?;
            if let Some(previous) = &state.shown {
                discord.reply_reaction(place, message, reply_emoji(previous)?, false)?;
            }
        }
    }
    if state.desired == "rejected" {
        // Nobody looks into a closed room any more.
        let thread = state.address.trim_start_matches('c');
        let closed = store.room(thread)?.is_some_and(|room| room.closed);
        let lang = Language::owner(store, discord.dm_owner())?;
        let (destination, message) = if closed {
            (
                discord.home_channel(),
                lang.pick(
                    format!("<#{thread}>에 쓰신 글이"),
                    format!("Your message in <#{thread}>"),
                ),
            )
        } else {
            (
                resolve_place(discord, &state.address)?,
                lang.pick("이 글이", "This message").into(),
            )
        };
        let reason = state.reason.as_deref().unwrap_or(lang.pick(
            "받을 세션이 없었습니다.",
            "The receiving session was unavailable.",
        ));
        let reason: String = reason.chars().take(1000).collect();
        let body = lang.pick(
            format!("{message} 세션에 전달되지 않았습니다. {reason}"),
            format!("{message} did not reach the session. {reason}"),
        );
        let posted = send_text(
            discord,
            store,
            destination,
            &format!("relay-rejection:{}", state.origin),
            &body,
        )?;
        if posted.is_none() {
            tracing::warn!(
                message = state.origin,
                "Discord may not have posted a rejection"
            );
        }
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
    let summary = match delivery.from {
        Some(_) => mail_error(&delivery.name(), Some(part), message),
        None => local_error(Some(part as usize), message),
    };
    store_notice(store, delivery, part, &summary, None)
}

/// Reports a part that had no effect.
fn refuse_part(store: &mut Store, delivery: &Delivery<'_>, part: u32, problem: &str) -> Result<()> {
    let summary = match delivery.from {
        Some(_) => mail_refusal(&delivery.name(), Some(part), problem),
        None => local_error(Some(part as usize), problem),
    };
    store_notice(store, delivery, part, &summary, None)
}

// Keep a diagnostic per rejected block, but only one warning per incoming message.
fn card_failure(
    store: &mut Store,
    surfaces: &Surfaces,
    delivery: &Delivery<'_>,
    part: u32,
    summary: &str,
) -> Result<()> {
    let position = delivery.position;
    let origin = format!("card-error:{}:{}", position.source_store, position.origin);
    let reader = CardIssue::Invalid.notice(
        Language::owner(store, surfaces.owner)?,
        origin,
        &delivery.place.to_string(),
    );
    store_notice(store, delivery, part, summary, Some(&reader))
}

fn store_notice(
    store: &mut Store,
    delivery: &Delivery<'_>,
    part: u32,
    summary: &str,
    notice: Option<&Notice>,
) -> Result<()> {
    let source = &delivery.position.source_store;
    let id = delivery.position.origin;
    let origin = format!("relay-error:{source}:{id}:{part}");
    let place = delivery.place.to_string();
    let Some(to) = delivery.from else {
        // Nobody can receive the error, so the people in the place see it.
        store.post_notice(&Notice {
            origin,
            place,
            text: summary.to_owned(),
        })?;
        return Ok(());
    };
    let record = Record {
        origin,
        place,
        body: json!({"to":to,"body":summary}),
    };
    store.commit_dispatch(DispatchCommit {
        record: Some(&record),
        notice,
        ..DispatchCommit::default()
    })?;
    Ok(())
}

fn status(error: &(dyn std::error::Error + 'static)) -> Option<u16> {
    match error.downcast_ref()? {
        DiscordError::Http { status, .. } => Some(*status),
        _ => None,
    }
}
