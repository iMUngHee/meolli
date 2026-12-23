//! Durable surface projections and Discord message identity.

mod interactions;

use std::collections::BTreeMap;
use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};

use meolli_a2ui::{A2uiError, ErrorKind, MessageProcessor, Surface};
use meolli_agent::{ResponsePart, check_body, error_notice, local_error};
use meolli_discord::{ARCHIVED_THREAD, DiscordClient, Error as DiscordError, Snowflake};
use meolli_discord_render::{
    CATALOG_ID, DiscordCheck, MAX_NODES, ModalEntry, RenderContext, Rendered, SendMarker,
    processor, render_message, retire,
};
use meolli_store::{
    DispatchCommit, IncomingPosition, PendingSend, Projection, Record, Store, SurfaceChange,
    SurfaceKey,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::backoff::Backoff;
use super::{Result, now_ms, refused};

/// How long a message whose request got no answer may take to appear in the history.
const APPEARS_MS: i64 = 3_000;

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Saved {
    snapshot: Option<Value>,
    marker: u32,
    revision: u64,
    delivered_revision: Option<u64>,
    /// The newest revision Discord refused. It is not sent again.
    #[serde(default)]
    refused_revision: Option<u64>,
    message: Option<String>,
    rendered: Option<Value>,
    modals: BTreeMap<String, ModalEntry>,
}

struct Live {
    saved: Saved,
    /// A REST edit is running, so no interaction may set the message.
    editing: bool,
    retry: Backoff,
}

/// Every surface, shared by the lane that answers interactions and the one that sends.
///
/// The lock is held while an interaction is answered, so an edit cannot start in the middle
/// of an answer. It is never held during any other request.
pub(super) struct Surfaces {
    live: Mutex<BTreeMap<SurfaceKey, Live>>,
    edited: Condvar,
}

type Board<'a> = MutexGuard<'a, BTreeMap<SurfaceKey, Live>>;

/// What Discord has yet to be told about a surface.
enum Step {
    Create(PendingSend),
    Edit {
        message: Snowflake,
        marker: u32,
        revision: u64,
        /// The message carries the session's name, not the bot's.
        spoken: bool,
        body: Value,
    },
}

impl Surfaces {
    pub(super) fn load(store: &Store) -> Result<Self> {
        let live = store
            .surfaces()?
            .into_iter()
            .map(|(scope, body)| Ok((scope, Live::new(serde_json::from_value(body)?))))
            .collect::<Result<_>>()?;
        Ok(Self {
            live: Mutex::new(live),
            edited: Condvar::new(),
        })
    }

    fn board(&self) -> Board<'_> {
        // Each change is stored before it is applied here, so a panic leaves no partial state.
        self.live.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Applies the surface messages of one block, all or none.
    pub(super) fn stage(
        &self,
        store: &mut Store,
        owner: &str,
        place: Snowflake,
        body: &str,
        part: Option<(&IncomingPosition, u32)>,
    ) -> Result<()> {
        let parts = check_body(body)?;
        let mut messages = BTreeMap::<&str, Vec<&Value>>::new();
        for part in &parts {
            if let ResponsePart::Payload(payload) = part {
                for message in payload.messages() {
                    let name = surface_id(message).ok_or("expected a surface message")?;
                    messages.entry(name).or_default().push(message);
                }
            }
        }
        let mut board = self.board();
        let mut staged = Vec::new();
        let mut updates = Vec::new();
        for (name, messages) in messages {
            let scope = SurfaceKey {
                owner: owner.into(),
                place: place.to_string(),
                name: name.into(),
            };
            if let Some(saved) = prepare(&board, store, &scope, &messages)? {
                let send = if saved.snapshot.is_some() && saved.message.is_none() {
                    saved.rendered.clone().map(|body| (saved.marker, body))
                } else {
                    None
                };
                staged.push(Projection {
                    surface: saved.change(&scope)?,
                    send,
                });
                updates.push((scope, saved));
            }
        }
        store.stage_projections(&staged, part)?;
        for (scope, saved) in updates {
            match board.get_mut(&scope) {
                Some(live) => live.saved = saved,
                None => {
                    board.insert(scope, Live::new(saved));
                }
            }
        }
        Ok(())
    }

    /// Posts one sender's surfaces that have no message in a place yet.
    ///
    /// An error means that a temporary failure left one of them behind.
    pub(super) fn post_new(
        &self,
        store: &mut Store,
        discord: &DiscordClient,
        owner: &str,
        place: Snowflake,
    ) -> Result<()> {
        let place = place.to_string();
        let scopes: Vec<_> = self
            .board()
            .iter()
            .filter(|(scope, live)| {
                scope.owner == owner && scope.place == place && live.saved.message.is_none()
            })
            .map(|(scope, _)| scope.clone())
            .collect();
        for scope in scopes {
            self.deliver(store, discord, &scope)?;
        }
        Ok(())
    }

    /// Makes the edits still to do, and tries again what a temporary failure left behind.
    pub(super) fn deliver_due(&self, store: &mut Store, discord: &DiscordClient) {
        let scopes: Vec<_> = self
            .board()
            .iter()
            .filter(|(_, live)| live.retry.ready())
            .map(|(scope, _)| scope.clone())
            .collect();
        for scope in scopes {
            if let Err(error) = self.deliver(store, discord, &scope) {
                tracing::warn!(reason = %error, surface = scope.name, "surface update will be retried");
            }
        }
    }

    fn deliver(
        &self,
        store: &mut Store,
        discord: &DiscordClient,
        scope: &SurfaceKey,
    ) -> Result<()> {
        while let Some(step) = self.next_step(store, scope)? {
            let outcome = match step {
                Step::Create(send) => self.create(store, discord, scope, &send),
                Step::Edit {
                    message,
                    marker,
                    revision,
                    spoken,
                    body,
                } => {
                    let place = scope.place.parse()?;
                    let result = edit(discord, place, message, (marker, spoken), &body);
                    self.finish_edit(store, scope, (marker, revision), result)
                }
            };
            if let Some(live) = self.board().get_mut(scope) {
                if outcome.is_err() {
                    live.retry.fail();
                } else {
                    live.retry.reset();
                }
            }
            outcome?;
        }
        Ok(())
    }

    fn next_step(&self, store: &mut Store, scope: &SurfaceKey) -> Result<Option<Step>> {
        let mut board = self.board();
        let Some(live) = board.get_mut(scope) else {
            return Ok(None);
        };
        let saved = &live.saved;
        let Some(message) = &saved.message else {
            let send = store.send(saved.marker)?.filter(|send| send.body.is_some());
            if send.as_ref().is_some_and(|send| send.uncertain) {
                let marker = saved.marker;
                abandon(store, &mut board, scope, marker, &unconfirmed(scope))?;
                return Ok(None);
            }
            if send.is_none() && saved.snapshot.is_none() {
                drop_surface(store, &mut board, scope)?;
            }
            return Ok(send.map(Step::Create));
        };
        let settled = Some(saved.revision);
        if saved.delivered_revision == settled || saved.refused_revision == settled {
            return Ok(None);
        }
        let Some(body) = saved.rendered.clone() else {
            return Ok(None);
        };
        let spoken = store
            .send(saved.marker)?
            .is_some_and(|send| send.speaker.is_some());
        let step = Step::Edit {
            spoken,
            message: message.parse()?,
            marker: saved.marker,
            revision: saved.revision,
            body,
        };
        live.editing = true;
        Ok(Some(step))
    }

    fn create(
        &self,
        store: &mut Store,
        discord: &DiscordClient,
        scope: &SurfaceKey,
        send: &PendingSend,
    ) -> Result<()> {
        let problem = match confirm(store, discord, send) {
            Ok(Some(message)) => {
                let mut board = self.board();
                let live = board.get_mut(scope).ok_or("the surface disappeared")?;
                let mut saved = live.saved.clone();
                let posted: Value =
                    serde_json::from_str(send.body.as_deref().ok_or("missing staged body")?)?;
                saved.message = Some(message.to_string());
                saved.delivered_revision =
                    (saved.rendered.as_ref() == Some(&posted)).then_some(saved.revision);
                store.finish_send(
                    send.marker,
                    &message.to_string(),
                    Some(&saved.change(scope)?),
                )?;
                live.saved = saved;
                return Ok(());
            }
            Ok(None) => unconfirmed(scope),
            Err(error) if refused(error.as_ref()) => {
                rejected(scope, &format!("the message was not posted: {error}"))
            }
            Err(error) => return Err(error),
        };
        abandon(store, &mut self.board(), scope, send.marker, &problem)
    }

    fn finish_edit(
        &self,
        store: &mut Store,
        scope: &SurfaceKey,
        (marker, revision): (u32, u64),
        result: std::result::Result<(), DiscordError>,
    ) -> Result<()> {
        let mut board = self.board();
        self.edited.notify_all();
        let Some(live) = board
            .get_mut(scope)
            .filter(|live| live.saved.marker == marker)
        else {
            return Ok(());
        };
        live.editing = false;
        let ended = live.saved.snapshot.is_none() && live.saved.revision == revision;
        match result {
            Ok(()) if ended => drop_surface(store, &mut board, scope),
            Ok(()) => {
                let mut saved = live.saved.clone();
                saved.delivered_revision = Some(revision);
                store.save_surface(&saved.change(scope)?)?;
                live.saved = saved;
                Ok(())
            }
            Err(error) if error.is_missing() => {
                report(
                    store,
                    scope,
                    (marker, revision),
                    "the Discord message is gone or can no longer be changed, so the surface has ended",
                )?;
                drop_surface(store, &mut board, scope)
            }
            Err(error) if error.is_refusal() => {
                let problem = format!("this version was not shown: {error}");
                report(store, scope, (marker, revision), &problem)?;
                if ended {
                    return drop_surface(store, &mut board, scope);
                }
                let mut saved = live.saved.clone();
                saved.refused_revision = Some(revision);
                store.save_surface(&saved.change(scope)?)?;
                live.saved = saved;
                Ok(())
            }
            Err(error) => Err(error.into()),
        }
    }

    /// Ends a surface whose session is gone, keeping its content on screen.
    pub(super) fn retire(&self, store: &mut Store, scope: &SurfaceKey) -> Result<()> {
        let mut board = self.board();
        if let Some(live) = board
            .get_mut(scope)
            .filter(|live| live.saved.snapshot.is_some())
        {
            let mut saved = live.saved.clone();
            saved.snapshot = None;
            saved.revision += 1;
            saved.rendered = saved.rendered.as_ref().map(retire);
            store.save_surface(&saved.change(scope)?)?;
            live.saved = saved;
        }
        Ok(())
    }

    /// Ends every surface in a place and shows that at once.
    pub(super) fn end_place(
        &self,
        store: &mut Store,
        discord: &DiscordClient,
        place: Snowflake,
    ) -> Result<()> {
        let place = place.to_string();
        let scopes: Vec<_> = self
            .board()
            .keys()
            .filter(|scope| scope.place == place)
            .cloned()
            .collect();
        for scope in scopes {
            self.retire(store, &scope)?;
            self.deliver(store, discord, &scope)?;
        }
        Ok(())
    }

    pub(super) fn remove_message(
        &self,
        store: &mut Store,
        place: Snowflake,
        message: Snowflake,
    ) -> Result<()> {
        let place = place.to_string();
        let message = message.to_string();
        let mut board = self.board();
        let found = board.iter().find_map(|(scope, live)| {
            (scope.place == place && live.saved.message.as_ref() == Some(&message))
                .then(|| scope.clone())
        });
        match found {
            Some(scope) => drop_surface(store, &mut board, &scope),
            None => Ok(()),
        }
    }
}

fn drop_surface(store: &mut Store, board: &mut Board<'_>, scope: &SurfaceKey) -> Result<()> {
    store.save_surface(&SurfaceChange {
        scope: scope.clone(),
        body: None,
    })?;
    board.remove(scope);
    Ok(())
}

/// Ends a surface that Discord has not confirmed. Its send stays, so nothing posts it again.
fn abandon(
    store: &mut Store,
    board: &mut Board<'_>,
    scope: &SurfaceKey,
    marker: u32,
    notice: &str,
) -> Result<()> {
    store.abandon_surface(marker, scope, &report_for(scope, (marker, 0), notice))?;
    board.remove(scope);
    Ok(())
}

/// Tells a surface's owner once about a version that Discord does not show.
fn report(store: &mut Store, scope: &SurfaceKey, version: (u32, u64), problem: &str) -> Result<()> {
    store.commit_dispatch(DispatchCommit {
        record: Some(&report_for(scope, version, &rejected(scope, problem))),
        ..DispatchCommit::default()
    })?;
    Ok(())
}

/// Tells the owner that Discord refused what it sent, so that it can send a better version.
fn rejected(scope: &SurfaceKey, problem: &str) -> String {
    error_notice(&A2uiError::new(ErrorKind::Validation, problem).for_surface(&scope.name))
}

/// Does not ask for a new version, which could show the surface twice.
fn unconfirmed(scope: &SurfaceKey) -> String {
    let problem = format!(
        "Discord may or may not have posted the surface {}. \
         Check the conversation before sending it again.",
        scope.name
    );
    local_error(None, &problem)
}

fn report_for(scope: &SurfaceKey, (marker, revision): (u32, u64), notice: &str) -> Record {
    Record {
        origin: format!("surface-error:{marker}:{revision}"),
        place: scope.place.clone(),
        body: json!({"to":scope.owner,"body":notice}),
    }
}

fn edit(
    discord: &DiscordClient,
    place: Snowflake,
    message: Snowflake,
    (marker, spoken): (u32, bool),
    body: &Value,
) -> std::result::Result<(), DiscordError> {
    let edit = || {
        if spoken {
            discord.edit_spoken(place, message, marker, body)
        } else {
            discord.edit_in(place, message, marker, body)
        }
    };
    match edit() {
        Err(DiscordError::Http {
            code: Some(ARCHIVED_THREAD),
            ..
        }) => {
            discord.unarchive_thread(place)?;
            edit()?;
        }
        result => {
            result?;
        }
    }
    Ok(())
}

fn prepare(
    board: &Board<'_>,
    store: &mut Store,
    scope: &SurfaceKey,
    messages: &[&Value],
) -> Result<Option<Saved>> {
    let old = board.get(scope).map(|live| &live.saved);
    let mut state = if messages[0].get("createSurface").is_some() {
        processor()
    } else {
        if old.is_none_or(|old| old.snapshot.is_none())
            && let Some(owner) = other_owner(board, scope)
        {
            let problem = format!("The surface {} belongs to {owner}.", scope.name);
            return Err(A2uiError::new(ErrorKind::Integrity, problem).into());
        }
        restore(old)?
    };
    for message in messages {
        state.process(message).map_err(|failure| failure.error)?;
    }
    let latest = state.surfaces().get(&scope.name).map(snapshot);
    if old.map_or_else(|| latest.is_none(), |old| old.snapshot == latest) {
        return Ok(None);
    }
    let mut saved = match old {
        Some(previous) => {
            let mut saved = previous.clone();
            saved.revision += 1;
            saved
        }
        None => Saved {
            snapshot: None,
            marker: 0,
            revision: 0,
            delivered_revision: None,
            refused_revision: None,
            message: None,
            rendered: None,
            modals: BTreeMap::new(),
        },
    };
    if latest.is_some() && saved.marker == 0 {
        let nonce = meolli_discord::nonce()?;
        saved.marker = store
            .reserve_send(&nonce, &scope.place, &nonce, now_ms()?, Some(&scope.owner))?
            .marker;
    }
    if messages
        .iter()
        .any(|message| message.get("deleteSurface").is_some())
    {
        saved.modals.clear();
    }
    saved.snapshot = latest;
    if saved.snapshot.is_some() {
        saved.rendered = render(&state, &scope.name, &saved)?.map(|rendered| rendered.body);
    } else {
        saved.rendered = saved.rendered.as_ref().map(retire);
    }
    Ok(Some(saved))
}

fn other_owner<'a>(board: &'a Board<'_>, scope: &SurfaceKey) -> Option<&'a str> {
    board.iter().find_map(|(other, live)| {
        (other.place == scope.place && other.name == scope.name && live.saved.snapshot.is_some())
            .then_some(other.owner.as_str())
    })
}

impl Live {
    fn new(saved: Saved) -> Self {
        Self {
            saved,
            editing: false,
            retry: Backoff::default(),
        }
    }
}

impl Saved {
    fn change(&self, scope: &SurfaceKey) -> Result<SurfaceChange> {
        Ok(SurfaceChange {
            scope: scope.clone(),
            body: Some(serde_json::to_value(self)?),
        })
    }

    fn context(&self) -> Result<RenderContext> {
        Ok(RenderContext {
            marker: SendMarker::new(self.marker).ok_or("invalid persisted send marker")?,
            revision: self.revision,
        })
    }
}

fn surface_id(message: &Value) -> Option<&str> {
    [
        "createSurface",
        "updateComponents",
        "updateDataModel",
        "deleteSurface",
    ]
    .iter()
    .find_map(|method| message[method]["surfaceId"].as_str())
}

fn restore(saved: Option<&Saved>) -> Result<MessageProcessor<DiscordCheck>> {
    let mut state = processor();
    if let Some(snapshot) = saved.and_then(|saved| saved.snapshot.as_ref()) {
        state.process(snapshot).map_err(|failure| failure.error)?;
    }
    Ok(state)
}

fn snapshot(surface: &Surface) -> Value {
    let mut body = json!({
        "surfaceId":surface.id(),"catalogId":surface.default_catalog().unwrap_or(CATALOG_ID),
        "sendDataModel":surface.send_data_model(),"dataModel":surface.data_model().root(),
    });
    if !surface.components().is_empty() {
        body["components"] = Value::Array(
            surface
                .components()
                .values()
                .map(|c| c.instance().clone())
                .collect(),
        );
    }
    if let Some(metadata) = surface.metadata() {
        body["@metadata"] = metadata.clone();
    }
    json!({"version":"1.0","createSurface":body})
}

fn render(
    state: &MessageProcessor<DiscordCheck>,
    name: &str,
    saved: &Saved,
) -> Result<Option<Rendered>> {
    let Some(view) = state.view(name) else {
        return Ok(None);
    };
    Ok(render_message(&view.resolve(MAX_NODES)?, &saved.context()?))
}

/// Posts a stored send, or finds the message an earlier request may have created.
///
/// Returns None when nobody can tell whether Discord has it. A refusal is an error only while
/// no request can have reached Discord.
pub(super) fn confirm(
    store: &Store,
    discord: &DiscordClient,
    send: &PendingSend,
) -> Result<Option<Snowflake>> {
    if let Some(speaker) = &send.speaker {
        return confirm_spoken(store, discord, send, speaker);
    }
    let place = send.place.parse()?;
    let now = now_ms()?;
    let mut untouched = send.attempted_ms.is_none();
    if untouched {
        store.set_send_attempt(send.marker, Some(now))?;
    }
    // A clock set back gives a negative age, which says nothing about the real one.
    let age = now.saturating_sub(send.attempted_ms.unwrap_or(now));
    if (0..60_000).contains(&age) {
        let body = staged_body(send)?;
        for _ in 0..2 {
            match discord.post_in(place, &body, &send.nonce) {
                Ok(receipt) => return Ok(Some(receipt.id)),
                Err(DiscordError::UncertainCreate) => untouched = false,
                Err(error) if untouched => {
                    store.set_send_attempt(send.marker, None)?;
                    return Err(error.into());
                }
                // A refusal says nothing about an earlier request, which may have arrived.
                Err(error) if error.is_refusal() => break,
                Err(error) => return Err(error.into()),
            }
        }
    }
    search(discord, send, place)
}

/// Posts under a session's name, at most once: without a nonce, Discord would show a repeated
/// request as a second message. The attempt is dated when its answer was lost, because the
/// request itself may have taken longer than a late message needs to appear.
fn confirm_spoken(
    store: &Store,
    discord: &DiscordClient,
    send: &PendingSend,
    speaker: &str,
) -> Result<Option<Snowflake>> {
    let place = send.place.parse()?;
    let now = now_ms()?;
    if send.attempted_ms.is_none() {
        let body = staged_body(send)?;
        let posted = match discord.voice(place, speaker) {
            Ok(voice) => {
                store.set_send_attempt(send.marker, Some(now_ms()?))?;
                discord.speak_in(place, &body, &voice)
            }
            Err(error) => Err(error),
        };
        match posted {
            Ok(receipt) => return Ok(Some(receipt.id)),
            Err(DiscordError::UncertainCreate) => {
                store.set_send_attempt(send.marker, Some(now_ms()?))?;
            }
            Err(error) if error.is_refusal() => {
                if !matches!(error, DiscordError::Privacy(_)) {
                    tracing::warn!(reason = %error, speaker, "the bot posts for a session");
                }
                store.drop_speaker(send.marker)?;
                let mut send = send.clone();
                send.speaker = None;
                return confirm(store, discord, &send);
            }
            Err(error) => {
                store.set_send_attempt(send.marker, None)?;
                return Err(error.into());
            }
        }
    }
    let found = search(discord, send, place)?;
    let age = now.saturating_sub(send.attempted_ms.unwrap_or(now));
    if found.is_none() && (0..APPEARS_MS).contains(&age) {
        return Err(DiscordError::UncertainCreate.into());
    }
    Ok(found)
}

fn staged_body(send: &PendingSend) -> Result<Value> {
    Ok(serde_json::from_str(
        send.body.as_deref().ok_or("missing staged body")?,
    )?)
}

fn search(
    discord: &DiscordClient,
    send: &PendingSend,
    place: Snowflake,
) -> Result<Option<Snowflake>> {
    match find_message(discord, send, place) {
        Err(error) if refused(error.as_ref()) => {
            tracing::warn!(reason = %error, "Discord history is not readable");
            Ok(None)
        }
        found => found,
    }
}

fn find_message(
    discord: &DiscordClient,
    send: &PendingSend,
    place: Snowflake,
) -> Result<Option<Snowflake>> {
    discord.verify_place(place)?;
    let bot = discord.bot_id()?;
    let hook = if send.speaker.is_some() {
        discord.hook_id(place)?
    } else {
        None
    };
    let mut cursor = Snowflake::after_time(u64::try_from(send.created_ms)?);
    loop {
        let page = discord.history(place, cursor)?;
        if let Some(found) = page.iter().find(|message| {
            let own = match message.webhook_id {
                Some(id) => Some(id) == hook,
                None => message.author.id == bot,
            };
            own && message
                .components
                .first()
                .and_then(|component| component["id"].as_u64())
                == Some(u64::from(send.marker))
        }) {
            return Ok(Some(found.id));
        }
        if page.len() < 100 {
            return Ok(None);
        }
        let next = page.last().map(|message| message.id);
        if next <= cursor {
            return Ok(None);
        }
        cursor = next;
    }
}
