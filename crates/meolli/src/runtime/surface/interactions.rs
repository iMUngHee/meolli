use std::time::{Duration, Instant};

use meolli_a2ui::{MessageProcessor, Timestamp};
use meolli_discord::gateway::InteractionCreate;
use meolli_discord::{CallbackOutcome, DiscordClient, Snowflake};
use meolli_discord_render::{
    ControlEntry, DiscordCheck, Origin, Response, click, processor, submit, token,
};
use meolli_store::{CallbackEffect, Checkpoint, DispatchCommit, Record, Store, SurfaceKey};
use serde_json::{Value, json};

use super::{Saved, Surfaces, render, restore, snapshot};
use crate::runtime::{Result, now_ms};

const MODAL_MS: u64 = 15 * 60 * 1000;

struct Interaction<'a> {
    event: &'a InteractionCreate,
    user: Snowflake,
    place: Snowflake,
    data: &'a Value,
    deadline_ms: i64,
    now_ms: i64,
}

impl Surfaces {
    pub(in crate::runtime) fn interact(
        &mut self,
        store: &mut Store,
        discord: &DiscordClient,
        event: &InteractionCreate,
        checkpoint: &Checkpoint,
    ) -> Result<()> {
        let now = now_ms()?;
        let deadline_ms = i64::try_from(event.id.timestamp_ms())? + 3_000;
        let user = event
            .member
            .as_ref()
            .map(|member| &member.user)
            .or(event.user.as_ref());
        let place = event
            .channel_id
            .or_else(|| event.channel.as_ref().map(|place| place.id));
        let (Some(user), Some(place), Some(data)) = (user, place, &event.data) else {
            return mark_handled(store, checkpoint);
        };
        if deadline_ms <= now || !matches!(event.kind, 3 | 5) {
            return mark_handled(store, checkpoint);
        }
        let interaction = Interaction {
            event,
            user: user.id,
            place,
            data,
            deadline_ms,
            now_ms: now,
        };
        if !discord.user_allowed(user.id) || discord.verify_place(place).is_err() {
            let reply = json!({"type":4,"data":{"flags":64,"content":"This meolli conversation is unavailable."}});
            send_callback(
                store,
                discord,
                &interaction,
                &reply,
                &empty_effect(),
                checkpoint,
            )?;
            return Ok(());
        }
        let found = self.find(&interaction);
        let response = decide(&interaction, found)?;
        let mut surface = found
            .and_then(|(scope, saved)| {
                update_surface(scope, saved, &response, &interaction).transpose()
            })
            .transpose()?;
        let record = found
            .zip(response.outbound.as_ref())
            .map(|((scope, _), outbound)| Record {
                origin: event.id.to_string(),
                place: place.to_string(),
                body: json!({"to":scope.owner,"body":meolli_agent::action_notice(
                &outbound.action, outbound.data_model.as_ref(), &user.id.to_string())}),
            });
        let effect = CallbackEffect {
            surface: surface
                .as_ref()
                .map(|(scope, saved)| saved.change(scope))
                .transpose()?,
            record,
        };
        let outcome = send_callback(
            store,
            discord,
            &interaction,
            &response.callback,
            &effect,
            checkpoint,
        )?;
        if matches!(
            outcome,
            CallbackOutcome::Accepted | CallbackOutcome::Uncertain
        ) && let Some((scope, mut saved)) = surface.take()
        {
            if outcome == CallbackOutcome::Accepted && response.callback["type"] == 7 {
                saved.delivered_revision = Some(saved.revision);
                store.save_surface(&saved.change(&scope)?)?;
            }
            self.0.insert(scope, saved);
        }
        if outcome == CallbackOutcome::Accepted {
            for body in response.followups {
                if let Err(error) = discord.followup(event.application_id, &event.token, &body) {
                    tracing::warn!(reason = %error, "Discord interaction follow-up failed");
                }
            }
        }
        Ok(())
    }

    fn find(&self, interaction: &Interaction<'_>) -> Option<(&SurfaceKey, &Saved)> {
        let place = interaction.place.to_string();
        let custom = token(interaction.data)?;
        let message = interaction
            .event
            .message
            .as_ref()
            .map(|message| message.id.to_string());
        self.0.iter().find(|(scope, saved)| {
            scope.place == place
                && saved.snapshot.is_some()
                && match interaction.event.kind {
                    3 => saved.message.is_some() && saved.message == message,
                    5 => saved.modals.contains_key(custom),
                    _ => false,
                }
        })
    }
}

fn decide(interaction: &Interaction<'_>, found: Option<(&SurfaceKey, &Saved)>) -> Result<Response> {
    let at =
        jiff::Timestamp::from_millisecond(i64::try_from(interaction.event.id.timestamp_ms())?)?
            .to_string();
    let time = Timestamp::parse(&at)?;
    let interaction_id = interaction.event.id.to_string();
    let user = interaction.user.to_string();
    let custom = token(interaction.data).unwrap_or_default();
    let message = interaction
        .event
        .message
        .as_ref()
        .map(|m| m.id.to_string())
        .or_else(|| found.and_then(|(_, saved)| saved.message.clone()))
        .unwrap_or_default();
    let origin = Origin {
        interaction_id: &interaction_id,
        user_id: &user,
        message_id: &message,
        at: &time,
        now_ms: u64::try_from(interaction.now_ms)?,
    };
    let Some((scope, saved)) = found else {
        return Ok(if interaction.event.kind == 5 {
            submit(&processor(), None, interaction.data, &origin)
        } else {
            click(&processor(), None, interaction.data, &origin)
        });
    };
    let state = restore(Some(saved))?;
    let context = saved.context()?;
    if interaction.event.kind == 5 {
        return Ok(submit(
            &state,
            saved.modals.get(custom).map(|entry| (entry, context)),
            interaction.data,
            &origin,
        ));
    }
    let entry = control(&state, scope, saved, custom)?;
    Ok(click(
        &state,
        entry.as_ref().map(|entry| (entry, context)),
        interaction.data,
        &origin,
    ))
}

fn control(
    state: &MessageProcessor<DiscordCheck>,
    scope: &SurfaceKey,
    saved: &Saved,
    custom: &str,
) -> Result<Option<ControlEntry>> {
    let mut fields = custom.split('.');
    let marker = fields.next().and_then(|field| field.parse::<u32>().ok());
    let revision = fields.next().and_then(|field| field.parse::<u64>().ok());
    let Some(revision) = revision.filter(|revision| *revision <= saved.revision) else {
        return Ok(None);
    };
    if marker != Some(saved.marker)
        || fields
            .next()
            .and_then(|field| field.parse::<u32>().ok())
            .is_none()
        || fields.next().is_some()
    {
        return Ok(None);
    }
    let path = if revision < saved.revision {
        Some(String::new())
    } else {
        render(state, &scope.name, saved)?.and_then(|rendered| {
            rendered
                .controls
                .into_iter()
                .find(|item| item.custom_id == custom)
                .map(|item| item.path)
        })
    };
    Ok(path.map(|path| ControlEntry {
        surface_id: scope.name.clone(),
        revision,
        path,
    }))
}

fn update_surface(
    scope: &SurfaceKey,
    saved: &Saved,
    response: &Response,
    interaction: &Interaction<'_>,
) -> Result<Option<(SurfaceKey, Saved)>> {
    if response.writes.is_empty() && response.opened.is_none() {
        return Ok(None);
    }
    let mut saved = saved.clone();
    if !response.writes.is_empty() {
        let mut state = restore(Some(&saved))?;
        state
            .write_all(&scope.name, &response.writes)
            .map_err(|failure| failure.first().clone())?;
        saved.revision += 1;
        saved.snapshot = state.surfaces().get(&scope.name).map(snapshot);
        saved.rendered = render(&state, &scope.name, &saved)?.map(|rendered| rendered.body);
        if interaction.event.kind == 5
            && let Some(custom) = token(interaction.data)
        {
            saved.modals.remove(custom);
        }
    }
    if let Some(opened) = &response.opened
        && let Some(custom) = response
            .callback
            .pointer("/data/custom_id")
            .and_then(Value::as_str)
    {
        let now = u64::try_from(interaction.now_ms)?;
        saved
            .modals
            .retain(|_, modal| now.saturating_sub(modal.opened_ms) <= MODAL_MS);
        saved.modals.insert(custom.to_owned(), opened.clone());
    }
    Ok(Some((scope.clone(), saved)))
}

fn send_callback(
    store: &mut Store,
    discord: &DiscordClient,
    interaction: &Interaction<'_>,
    body: &Value,
    effect: &CallbackEffect,
    checkpoint: &Checkpoint,
) -> Result<CallbackOutcome> {
    let id = interaction.event.id.to_string();
    if !store.stage_callback(&id, interaction.deadline_ms, effect, Some(checkpoint))?
        || !store.begin_callback(&id, now_ms()?)?
    {
        return Ok(CallbackOutcome::Unsent);
    }
    let remaining = u64::try_from(interaction.deadline_ms.saturating_sub(now_ms()?).max(0))?;
    let deadline = Instant::now() + Duration::from_millis(remaining);
    match discord.callback(
        interaction.event.id,
        &interaction.event.token,
        body,
        deadline,
    ) {
        Ok(outcome @ (CallbackOutcome::Accepted | CallbackOutcome::Uncertain)) => {
            store.release_callback(&id)?;
            Ok(outcome)
        }
        Ok(outcome) => {
            store.discard_callback(&id)?;
            Ok(outcome)
        }
        Err(error) => {
            store.discard_callback(&id)?;
            tracing::warn!(reason = %error, "Discord interaction refused");
            Ok(CallbackOutcome::Unsent)
        }
    }
}

fn empty_effect() -> CallbackEffect {
    CallbackEffect {
        surface: None,
        record: None,
    }
}

fn mark_handled(store: &mut Store, point: &Checkpoint) -> Result<()> {
    Ok(store.commit_dispatch(DispatchCommit {
        checkpoint: Some(point),
        ..DispatchCommit::default()
    })?)
}
