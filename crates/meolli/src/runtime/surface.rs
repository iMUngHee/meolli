//! Durable surface projections and Discord message identity.

mod interactions;

use std::collections::BTreeMap;

use meolli_a2ui::{MessageProcessor, Surface};
use meolli_agent::{ResponsePart, check_body};
use meolli_discord::{DiscordClient, Error as DiscordError, Snowflake};
use meolli_discord_render::{
    CATALOG_ID, DiscordCheck, MAX_NODES, ModalEntry, RenderContext, Rendered, SendMarker,
    processor, render_message, retire,
};
use meolli_store::{IncomingPosition, PendingSend, Projection, Store, SurfaceChange, SurfaceKey};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{Result, now_ms};

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Saved {
    snapshot: Option<Value>,
    marker: u32,
    revision: u64,
    delivered_revision: Option<u64>,
    message: Option<String>,
    rendered: Option<Value>,
    modals: BTreeMap<String, ModalEntry>,
}

pub(super) struct Surfaces(BTreeMap<SurfaceKey, Saved>);

impl Surfaces {
    pub(super) fn load(store: &Store) -> Result<Self> {
        store
            .surfaces()?
            .into_iter()
            .map(|(scope, body)| Ok((scope, serde_json::from_value(body)?)))
            .collect::<Result<_>>()
            .map(Self)
    }

    pub(super) fn publish(
        &mut self,
        store: &mut Store,
        discord: &DiscordClient,
        owner: &str,
        place: Snowflake,
        body: &str,
    ) -> Result<()> {
        self.stage(store, owner, place, body, None)?;
        self.recover_sends(store, discord)?;
        self.flush(store, discord)
    }

    pub(super) fn stage(
        &mut self,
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
        let mut staged = Vec::new();
        let mut updates = Vec::new();
        for (name, messages) in messages {
            let scope = SurfaceKey {
                owner: owner.into(),
                place: place.to_string(),
                name: name.into(),
            };
            if let Some(saved) = self.prepare(store, &scope, &messages)? {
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
        self.0.extend(updates);
        Ok(())
    }

    fn prepare(
        &self,
        store: &mut Store,
        scope: &SurfaceKey,
        messages: &[&Value],
    ) -> Result<Option<Saved>> {
        let old = self.0.get(scope);
        let mut state = if messages[0].get("createSurface").is_some() {
            processor()
        } else {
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
                message: None,
                rendered: None,
                modals: BTreeMap::new(),
            },
        };
        if latest.is_some() && saved.marker == 0 {
            let nonce = meolli_discord::nonce()?;
            saved.marker = store
                .reserve_send(&nonce, &scope.place, &nonce, now_ms()?)?
                .marker;
        }
        saved.snapshot = latest;
        if saved.snapshot.is_some() {
            saved.rendered = render(&state, &scope.name, &saved)?.map(|rendered| rendered.body);
        } else {
            saved.rendered = saved.rendered.as_ref().map(retire);
        }
        Ok(Some(saved))
    }

    pub(super) fn flush(&mut self, store: &mut Store, discord: &DiscordClient) -> Result<()> {
        let mut removed = Vec::new();
        for (scope, saved) in &mut self.0 {
            if saved.delivered_revision == Some(saved.revision) {
                continue;
            }
            let (Some(message), Some(rendered)) = (&saved.message, &saved.rendered) else {
                continue;
            };
            let place = scope.place.parse()?;
            let editable = discord.editable_in(place, message.parse()?)?;
            match discord.edit(&editable, rendered) {
                Ok(_) => {}
                Err(DiscordError::Http {
                    code: Some(50_083), ..
                }) => {
                    discord.unarchive_thread(place)?;
                    discord.edit(&editable, rendered)?;
                }
                Err(error) => return Err(error.into()),
            }
            saved.delivered_revision = Some(saved.revision);
            if saved.snapshot.is_none() {
                store.save_surface(&SurfaceChange {
                    scope: scope.clone(),
                    body: None,
                })?;
                removed.push(scope.clone());
            } else {
                store.save_surface(&saved.change(scope)?)?;
            }
        }
        for scope in removed {
            self.0.remove(&scope);
        }
        Ok(())
    }

    pub(super) fn recover_sends(
        &mut self,
        store: &mut Store,
        discord: &DiscordClient,
    ) -> Result<()> {
        for send in store.pending_sends()? {
            let Some((scope, saved)) = self
                .0
                .iter_mut()
                .find(|(_, saved)| saved.marker == send.marker)
            else {
                continue;
            };
            if let Some(message) = confirm(discord, &send)? {
                saved.message = Some(message.to_string());
                let recorded: Value =
                    serde_json::from_str(send.body.as_deref().ok_or("missing staged body")?)?;
                saved.delivered_revision =
                    (saved.rendered.as_ref() == Some(&recorded)).then_some(saved.revision);
                store.finish_send(
                    send.marker,
                    &message.to_string(),
                    Some(&saved.change(scope)?),
                )?;
            } else {
                store.mark_send_uncertain(send.marker)?;
                tracing::warn!(marker = send.marker, "Discord create not confirmed");
            }
        }
        Ok(())
    }

    pub(super) fn remove_message(
        &mut self,
        store: &mut Store,
        place: Snowflake,
        message: Snowflake,
    ) -> Result<()> {
        let place = place.to_string();
        let message = message.to_string();
        if let Some(scope) = self.0.iter().find_map(|(scope, state)| {
            (scope.place == place && state.message.as_ref() == Some(&message))
                .then(|| scope.clone())
        }) {
            store.save_surface(&SurfaceChange {
                scope: scope.clone(),
                body: None,
            })?;
            self.0.remove(&scope);
        }
        Ok(())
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

pub(super) fn confirm(discord: &DiscordClient, send: &PendingSend) -> Result<Option<Snowflake>> {
    let place = send.place.parse()?;
    let age = now_ms()?.saturating_sub(send.created_ms);
    if age < 60_000 {
        let body = serde_json::from_str(send.body.as_deref().ok_or("missing staged body")?)?;
        match discord.post_in(place, &body, &send.nonce) {
            Ok(receipt) => return Ok(Some(receipt.id)),
            Err(DiscordError::UncertainCreate) => {
                match discord.post_in(place, &body, &send.nonce) {
                    Ok(receipt) => return Ok(Some(receipt.id)),
                    Err(DiscordError::UncertainCreate) => {
                        return find_message(discord, send, place);
                    }
                    Err(error) => return Err(error.into()),
                }
            }
            Err(error) => return Err(error.into()),
        }
    }
    find_message(discord, send, place)
}

fn find_message(
    discord: &DiscordClient,
    send: &PendingSend,
    place: Snowflake,
) -> Result<Option<Snowflake>> {
    let bot = discord.bot_id()?;
    let mut cursor = Snowflake::after_time(u64::try_from(send.created_ms)?);
    loop {
        let page = discord.history(place, cursor)?;
        if let Some(found) = page.iter().find(|message| {
            message.author.id == bot
                && message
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
