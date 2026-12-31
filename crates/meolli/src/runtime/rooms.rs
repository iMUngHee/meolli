//! Rooms: threads where a user away from the terminal talks to one or more sessions.

use meolli_agent::{RawPart, unwrap};
use meolli_discord::{DiscordClient, Error as DiscordError, Snowflake};
use meolli_discord_render::{SendMarker, render_plain_text};
use meolli_relay::{Pager, RelayError, Session};
use meolli_store::{DispatchCommit, IncomingPosition, Notice, Record, Room, Store};
use serde_json::{Value, json};

use super::relay::{is_alias, project, thread_title, thread_under};
use super::relay_delivery::{resolve_place, send_text};
use super::surface::Surfaces;
use super::words::Language;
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
    /// The sender leaves after this mail. The last departure closes the room.
    Closing(Snowflake),
    /// The sender has already left.
    Done,
    Refused(String),
}

/// Finds the place a session addressed, opening its room when it asks for one.
pub(super) fn destination(
    pager: &Pager,
    store: &mut Store,
    discord: &DiscordClient,
    surfaces: &Surfaces,
    position: &IncomingPosition,
    (from, to, body): (Option<&str>, &str, &str),
) -> Result<Destination> {
    let refused = |reason: String| Ok(Destination::Refused(reason));
    if let Some(channel) = to.strip_prefix("away") {
        // The first sentence is what the user's phone shows.
        if !matches!(unwrap(body).first(), Some(RawPart::Text(_))) {
            return refused("Begin with a sentence for your user.".into());
        }
        let Some(owner) = from.filter(|from| is_alias(from)) else {
            return refused("A session needs a pager alias to open or join a room.".into());
        };
        let sessions = match pager.sessions() {
            Err(RelayError::Protocol) => {
                return refused("pager lists its sessions in an unknown format.".into());
            }
            sessions => sessions?,
        };

        let session = sessions.iter().find(|s| s.name == owner);
        let channel = match channel.strip_prefix('-') {
            None if channel.is_empty() => None,
            Some(address) if address.starts_with('c') => {
                let channel = resolve_place(discord, address)?;
                if let Some(room) = store.room(&channel.to_string())? {
                    return join(
                        store,
                        Language::owner(store, discord.dm_owner())?,
                        position,
                        owner,
                        session.and_then(|s| s.id.as_deref()),
                        &room,
                        channel,
                    );
                }
                if !discord.starts_threads(channel)? {
                    return refused("A room needs a text or announcement channel.".into());
                }
                Some(channel)
            }
            _ => return refused("unknown Discord destination".into()),
        };
        return enter(session, store, discord, position, owner, channel);
    }
    if to == "user" {
        return Ok(Destination::Place(where_the_user_is(store, discord)?));
    }
    let (closing, address) = to
        .strip_prefix("back-")
        .map_or((false, to), |address| (true, address));
    if let Some(id) = address.strip_prefix('c')
        && let Ok(place) = id.parse::<Snowflake>()
        && let Some(room) = store.room(&place.to_string())?
    {
        let members = store.room_members(&room.place, None)?;
        let is_member = members.iter().any(|name| Some(name.as_str()) == from);
        // A session that asked the user something here may say what came of the answer.
        let has_asked = !closing
            && !room.closed
            && from.is_some_and(|name| surfaces.has_live(name, &room.place));
        if !is_member && !has_asked {
            return if closing && store.relay_part_done(position, 1)? {
                Ok(Destination::Done)
            } else if room.closed {
                refused(CLOSED.into())
            } else {
                refused("You are not in this room.".into())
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

/// The conversation where the user last wrote, whichever session they wrote to. The home channel
/// takes its place when meolli cannot reach it or when others can read along.
fn where_the_user_is(store: &Store, discord: &DiscordClient) -> Result<Snowflake> {
    let last = match discord.dm_owner() {
        Some(user) => store.last_conversation(&user.to_string())?,
        None => None,
    };
    let last = last.and_then(|address| address.strip_prefix('c')?.parse::<Snowflake>().ok());
    if let Some(last) = last
        && store
            .room(&last.to_string())?
            .is_none_or(|room| !room.closed)
    {
        match discord
            .verify_again(last)
            .and_then(|_| discord.is_private_as_home(last))
        {
            Ok(true) => return Ok(last),
            Ok(false) => {}
            Err(error) if error.is_refusal() => {}
            Err(error) => return Err(error.into()),
        }
    }
    resolve_place(discord, "home")
}

/// Joins only an existing room. Ordinary mail to its thread never opts the sender in.
fn join(
    store: &mut Store,
    lang: Language,
    position: &IncomingPosition,
    alias: &str,
    session: Option<&str>,
    room: &Room,
    place: Snowflake,
) -> Result<Destination> {
    if room.closed {
        return Ok(Destination::Refused(CLOSED.into()));
    }
    if let Some(current) = store.room_of(alias, session)? {
        if current.place != room.place {
            return Ok(Destination::Refused(format!(
                "Leave your current room with back-c{}@discord first.",
                current.place
            )));
        }
        if store.room_of(alias, None)?.is_some() {
            return Ok(Destination::Place(place));
        }
        // The same session is explicitly rejoining under its new alias.
    }
    let origin = opening(position);
    let notice = Notice {
        origin: format!("{origin}:joined"),
        place: room.place.clone(),
        text: lang.pick(
            format!("-# {alias} 세션이 방에 들어왔습니다."),
            format!("-# {alias} joined this room."),
        ),
    };
    let address = confirmation(&origin, place, alias);
    if store.join_room(alias, session, now_ms()?, &notice, &address)? {
        Ok(Destination::Place(place))
    } else {
        Ok(Destination::Refused(CLOSED.into()))
    }
}

fn confirmation(origin: &str, place: Snowflake, alias: &str) -> Record {
    Record {
        origin: format!("{origin}:address"),
        place: place.to_string(),
        body: json!({"to":alias,"body":format!(
            "meolli room: open at c{place}@discord. Answer there what your user writes there. \
             It stays open, also when they write in your terminal, until they tell you to close \
             or leave it: then mail back-c{place}@discord."
        )}),
    }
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
    let state = Language::owner(store, discord.dm_owner())?
        .pick("이 방은 닫혔습니다.", "This room is closed.");
    let closed = render_plain_text(&format!("{title}\n-# {state}"), marker);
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
    session: Option<&Session>,
    store: &mut Store,
    discord: &DiscordClient,
    position: &IncomingPosition,
    owner: &str,
    channel: Option<Snowflake>,
) -> Result<Destination> {
    let id = session.and_then(|s| s.id.as_deref());
    if let Some(room) = store.room_of(owner, id)? {
        if store.room_of(owner, None)?.is_none() {
            return Ok(Destination::Refused(format!(
                "Rejoin your room with away-c{}@discord under your new name.",
                room.place
            )));
        }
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
                    "Your room is open at c{place}@discord, in another channel. Leave it with \
                     back-c{place}@discord first."
                )));
            }
            Err(error) if error.is_missing() || is_outside(&error) => close(store, discord, &room)?,
            Err(error) => return Err(error.into()),
        }
    }
    let title = thread_title(&match session {
        Some(session) => format!("{owner} · {}", project(&session.root)),
        None => owner.to_owned(),
    });
    let origin = opening(position);
    let channel = channel.unwrap_or_else(|| discord.home_channel());
    // Discord shows this message at the top of the thread too.
    let instructions = Language::owner(store,discord.dm_owner())?.pick(
        "스레드에 쓰면 방 전체에 전달됩니다.\n한 세션에만 보내려면 `@이름`을 붙이거나 해당 글에 답장하세요.",
        "Write in the thread to reach everyone.\nTo reach one session, reply to its post or use `@name`.",
    );
    let card = format!("**{title}**\n{instructions}");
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
    let record = confirmation(&origin, place, owner);
    store.commit_dispatch(DispatchCommit {
        record: Some(&record),
        ..DispatchCommit::default()
    })?;
    store.open_room(&place.to_string(), owner, &origin, id)?;
    Ok(Destination::Place(place))
}

/// Remove only sessions pager knows have ended. An unknown presence can recover.
/// Returns the last session's name if no one remains.
pub(super) fn prune(
    sessions: &[Session],
    store: &mut Store,
    discord: &DiscordClient,
    surfaces: &Surfaces,
    room: &Room,
) -> Result<Option<String>> {
    let members = store.room_members(&room.place, None)?;
    let mut remaining = members.len();
    for name in members {
        if sessions
            .iter()
            .any(|s| s.name == name && s.presence == meolli_relay::Presence::Gone)
        {
            // The last one takes the cards of sessions outside the room along.
            let ending = (remaining > 1).then_some(name.as_str());
            surfaces.end_place(store, discord, room.place.parse()?, ending)?;
            if remaining == 1 {
                close(store, discord, room)?;
                return Ok(Some(name));
            }
            store.leave_room(&room.place, &name)?;
            remaining -= 1;
        }
    }
    Ok(None)
}
