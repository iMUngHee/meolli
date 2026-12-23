//! Rooms: the thread in which a session's user talks with it while away from the terminal.

use meolli_agent::{RawPart, unwrap};
use meolli_discord::{DiscordClient, Error as DiscordError, Snowflake};
use meolli_discord_render::{SendMarker, render_plain_text};
use meolli_relay::{Pager, RelayError};
use meolli_store::{DispatchCommit, IncomingPosition, Record, Room, Store};
use serde_json::{Value, json};

use super::relay::{is_alias, project, thread_title, thread_under};
use super::relay_delivery::{resolve_place, send_text};
use super::{Result, now_ms};

/// Minutes without a message until Discord hides the thread: the longest it allows.
const LIFE: u32 = 10_080;
const CLOSED: &str = "This room is closed. Only your user's word in your terminal opens another.";
const UNSERVED: &str = "Your user closed this room's channel to meolli, so the room is closed.";
const NO_CARD: &str =
    "Discord may or may not have opened the room. Look for it before trying again.";

/// Where a mail goes, or why it goes nowhere.
pub(super) enum Destination {
    Place(Snowflake),
    /// The place is a room that closes behind the mail.
    Closing(Snowflake),
    /// This mail has closed its room already.
    Done,
    Refused(String),
}

/// Finds the place a session addressed, opening its room when it asks for one.
pub(super) fn destination(
    pager: &Pager,
    store: &mut Store,
    discord: &DiscordClient,
    position: &IncomingPosition,
    (from, to, body): (Option<&str>, &str, &str),
) -> Result<Destination> {
    let refused = |reason: String| Ok(Destination::Refused(reason));
    if let Some(channel) = to.strip_prefix("away") {
        let channel = match channel.strip_prefix('-') {
            None if channel.is_empty() => None,
            Some(address) if address.starts_with('c') => {
                let channel = resolve_place(discord, address)?;
                if !discord.starts_threads(channel)? {
                    return refused("A room needs a text or announcement channel.".into());
                }
                Some(channel)
            }
            _ => return refused("unknown Discord destination".into()),
        };
        // The first sentence is what the user's phone shows.
        if !matches!(unwrap(body).first(), Some(RawPart::Text(_))) {
            return refused("Begin with a sentence for your user.".into());
        }
        return match from.filter(|from| is_alias(from)) {
            Some(owner) => enter(pager, store, discord, position, owner, channel),
            None => refused("A session needs a pager alias to open a room.".into()),
        };
    }
    let (closing, address) = to
        .strip_prefix("back-")
        .map_or((false, to), |address| (true, address));
    if let Some(id) = address.strip_prefix('c')
        && let Some(room) = store.room(id)?
    {
        if from != Some(room.owner.as_str()) {
            return refused(format!("This room belongs to {}.", room.owner));
        }
        if room.closed {
            return if closing && store.relay_part_done(position, 1)? {
                Ok(Destination::Done)
            } else {
                refused(CLOSED.into())
            };
        }
        let place = match resolve_place(discord, address) {
            Err(error) if is_outside(error.as_ref()) => {
                close(store, discord, &room)?;
                return refused(UNSERVED.into());
            }
            place => place?,
        };
        return Ok(if closing {
            Destination::Closing(place)
        } else {
            Destination::Place(place)
        });
    }
    if closing {
        return refused("This is not a room.".into());
    }
    if !matches!(to, "home" | "dm") && !to.starts_with('c') {
        return refused("unknown Discord destination".into());
    }
    Ok(Destination::Place(resolve_place(discord, to)?))
}

/// Whether a place stopped being served, as when only the home channel is left.
fn is_outside(error: &(dyn std::error::Error + 'static)) -> bool {
    matches!(error.downcast_ref(), Some(DiscordError::Outside(_)))
}

/// Closes a room for good and says so on its card, which otherwise invites people to write.
pub(super) fn close(store: &mut Store, discord: &DiscordClient, room: &Room) -> Result<()> {
    store.close_room(&room.place)?;
    let home = discord.home_channel();
    let nonce = meolli_discord::nonce()?;
    // The card was sent under the room's origin, so this finds that send.
    let card = store.reserve_send(&room.origin, &home.to_string(), &nonce, now_ms()?, None)?;
    let (Some(message), Some(body)) = (card.message, card.body) else {
        return Ok(());
    };
    let body: Value = serde_json::from_str(&body)?;
    let text = body["components"][0]["content"].as_str();
    let title = text
        .and_then(|text| text.lines().next())
        .unwrap_or(&room.owner);
    let marker = SendMarker::new(card.marker).ok_or("invalid send marker")?;
    let closed = render_plain_text(&format!("{title}\n-# This room is closed."), marker);
    if let Err(error) = discord.edit_in(card.place.parse()?, message.parse()?, card.marker, &closed)
    {
        tracing::warn!(reason = %error, "Discord kept the card of a closed room");
    }
    Ok(())
}

/// The person to notify with a mail: the user, by the mail that opened the room.
pub(super) fn called(
    store: &Store,
    discord: &DiscordClient,
    position: &IncomingPosition,
    place: Snowflake,
) -> Result<Option<Snowflake>> {
    let room = store.room(&place.to_string())?;
    Ok(room
        .filter(|room| room.origin == opening(position))
        .and_then(|_| discord.dm_owner()))
}

fn opening(position: &IncomingPosition) -> String {
    format!("room:{}:{}", position.source_store, position.origin)
}

/// Finds the session's open room or opens one, telling both sides about it. Without a channel
/// it opens in the home channel.
fn enter(
    pager: &Pager,
    store: &mut Store,
    discord: &DiscordClient,
    position: &IncomingPosition,
    owner: &str,
    channel: Option<Snowflake>,
) -> Result<Destination> {
    if let Some(room) = store.room_of(owner)? {
        let place = room.place.parse()?;
        match discord.verify_again(place) {
            Ok(_)
                if channel
                    .is_none_or(|channel| discord.channel_of(place).ok() == Some(channel)) =>
            {
                return Ok(Destination::Place(place));
            }
            Ok(_) => {
                return Ok(Destination::Refused(format!(
                    "Your room is open at c{place}@discord, in another channel. Close it with \
                     back-c{place}@discord first."
                )));
            }
            Err(error) if error.is_missing() || is_outside(&error) => close(store, discord, &room)?,
            Err(error) => return Err(error.into()),
        }
    }
    let sessions = match pager.sessions() {
        Err(RelayError::Protocol) => {
            return Ok(Destination::Refused(
                "pager lists its sessions in an unknown format.".into(),
            ));
        }
        sessions => sessions?,
    };
    let title = thread_title(
        &match sessions.iter().find(|session| session.name == owner) {
            Some(session) => format!("{owner} · {}", project(&session.root)),
            None => owner.to_owned(),
        },
    );
    let origin = opening(position);
    let channel = channel.unwrap_or_else(|| discord.home_channel());
    // Discord shows this message at the top of the thread too.
    let card = format!(
        "**{title}**\nWrite in the thread. {owner} gets everything there until you are back \
         and say so in its terminal."
    );
    let Some(card) = send_text(discord, store, channel, &origin, &card)? else {
        return Ok(Destination::Refused(NO_CARD.into()));
    };
    let Some(place) = thread_under(discord, channel, card, &title, LIFE)? else {
        // It invites the user to a thread that does not exist.
        if let Err(error) = discord.delete_message(channel, card) {
            tracing::warn!(reason = %error, "Discord kept the card of a room that did not open");
        }
        return Ok(Destination::Refused(
            "Discord does not let meolli start a thread.".into(),
        ));
    };
    // The room may have closed since an earlier attempt at this mail opened it.
    if store.room(&place.to_string())?.is_some() {
        return Ok(Destination::Refused(CLOSED.into()));
    }
    if let Some(user) = discord.dm_owner() {
        match discord.follow_thread(place, user) {
            Err(error) if error.is_refusal() => {
                tracing::warn!(reason = %error, "Discord did not add the user to a room");
            }
            followed => followed?,
        }
    }
    let record = Record {
        origin: format!("{origin}:address"),
        place: place.to_string(),
        body: json!({"to":owner,"body":format!(
            "meolli room: open at c{place}@discord. Send every answer for your user there. \
             Close it with back-c{place}@discord when they are back."
        )}),
    };
    store.commit_dispatch(DispatchCommit {
        record: Some(&record),
        ..DispatchCommit::default()
    })?;
    store.open_room(&place.to_string(), owner, &origin)?;
    Ok(Destination::Place(place))
}
