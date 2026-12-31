use std::sync::{Arc, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use meolli_a2ui::{MessageProcessor, Timestamp};
use meolli_agent::error_notice;
use meolli_discord::gateway::InteractionCreate;
use meolli_discord::{CallbackOutcome, DiscordClient, Snowflake};
use meolli_discord_render::{
    ControlEntry, DiscordCheck, Origin, Response, click, processor, submit, token,
};
use meolli_store::{CallbackEffect, Checkpoint, DispatchCommit, Record, Store, SurfaceKey};
use serde_json::{Value, json};

use super::{Board, Live, Saved, Surfaces, render, report_for, restore, snapshot};
use crate::files::show_held;
use crate::runtime::access::Access;
use crate::runtime::web::{DraftPress, Press, Settling, Web};
use crate::runtime::{Result, now_ms};

const MODAL_MS: u64 = 15 * 60 * 1000;

/// What must remain of the response deadline when an answer goes out.
const ANSWER_TIME: Duration = Duration::from_millis(1_200);

struct Interaction<'a> {
    event: &'a InteractionCreate,
    user: Snowflake,
    name: String,
    place: Snowflake,
    data: &'a Value,
    deadline_ms: i64,
    now_ms: i64,
}

impl Interaction<'_> {
    /// How long something else may still take before the answer has to go out.
    fn slack(&self) -> Result<Duration> {
        let left = u64::try_from(self.deadline_ms.saturating_sub(now_ms()?).max(0))?;
        Ok(Duration::from_millis(left).saturating_sub(ANSWER_TIME))
    }

    fn unavailable(&self) -> Value {
        ephemeral(super::Language::of(self.event.locale.as_deref()).pick(
            "이 대화에서는 더 이상 카드를 쓸 수 없습니다.",
            "This meolli conversation is unavailable.",
        ))
    }

    fn session_press(&self) -> Option<crate::runtime::mobile::cards::Press<'_>> {
        let control = self.data["custom_id"].as_str()?;
        if self.event.kind != 3 || !control.starts_with("sessions:") {
            return None;
        }
        Some(crate::runtime::mobile::cards::Press {
            place: self.place,
            user: self.user,
            message: self.event.message.as_ref().map(|m| m.id),
            id: self.event.id,
            control,
            locale: self.event.locale.as_deref(),
            now: self.now_ms,
        })
    }

    fn draft_press(&self) -> DraftPress<'_> {
        DraftPress {
            control: token(self.data).unwrap_or_default(),
            person: self.user,
            name: &self.name,
            locale: self.event.locale.as_deref(),
            at: SystemTime::now(),
        }
    }
}

impl Surfaces {
    /// Decides, records and answers one interaction.
    pub(in crate::runtime) fn interact(
        &self,
        store: &mut Store,
        discord: &Arc<DiscordClient>,
        (access, web): (&Access, &Web),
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
            name: user.display_name(),
            place,
            data,
            deadline_ms,
            now_ms: now,
        };
        if !discord.user_allowed(user.id)
            || (event.guild_id.is_some() && !access.private_within(interaction.slack()?))
        {
            let reply = interaction.unavailable();
            let nothing = CallbackEffect {
                surface: None,
                record: None,
            };
            send_callback(store, discord, &interaction, &reply, &nothing, checkpoint)?;
            return Ok(());
        }
        if let Some(press) = interaction.session_press() {
            let (reply, record) =
                self.controls
                    .answer(store, discord.dm_owner(), &press, interaction.slack()?)?;
            let effect = CallbackEffect {
                surface: None,
                record,
            };
            send_callback(store, discord, &interaction, &reply, &effect, checkpoint)?;
            return Ok(());
        }
        if let Some(press) = web.drafts.press(&interaction.draft_press()) {
            return settle_draft(store, discord, web, &interaction, press, checkpoint);
        }
        let (mut board, scope, mut response) = self.answer(&interaction)?;
        let found = scope
            .as_ref()
            .and_then(|scope| Some((scope, board.get(scope)?)));
        if let Some((scope, live)) = found {
            show_link(web, &interaction, scope, &live.saved, &mut response)?;
        }
        let updated = found
            .and_then(|(scope, live)| {
                update_surface(scope, &live.saved, &response, &interaction).transpose()
            })
            .transpose()?;
        let record =
            found.and_then(|(scope, live)| record_for(scope, &live.saved, &response, &interaction));
        let effect = CallbackEffect {
            surface: scope
                .as_ref()
                .zip(updated.as_ref())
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
        ) && let (Some(scope), Some(mut saved)) = (&scope, updated)
            && let Some(live) = board.get_mut(scope)
        {
            if outcome == CallbackOutcome::Accepted && response.callback["type"] == 7 {
                saved.delivered_revision = Some(saved.revision);
                store.save_surface(&saved.change(scope)?)?;
            }
            live.saved = saved;
        }
        drop(board);
        if outcome == CallbackOutcome::Accepted && !response.followups.is_empty() {
            follow_up(discord, event, response.followups)?;
        }
        Ok(())
    }

    /// Decides the answer. One that would set the message waits for a running edit, and
    /// leaves the change to a later edit when the deadline does not allow the wait.
    fn answer(
        &self,
        interaction: &Interaction<'_>,
    ) -> Result<(Board<'_>, Option<SurfaceKey>, Response)> {
        let mut board = self.board();
        loop {
            let found = find(&board, interaction);
            let mut response =
                decide(interaction, found.map(|(scope, live)| (scope, &live.saved)))?;
            let editing = found.is_some_and(|(_, live)| live.editing);
            let refused = found
                .is_some_and(|(_, live)| live.saved.refused_revision == Some(live.saved.revision));
            let scope = found.map(|(scope, _)| scope.clone());
            if response.callback["type"] == 7 {
                if refused && !response.applied {
                    response.callback =
                        ephemeral(super::Language::of(interaction.event.locale.as_deref()).pick("최신 카드를 표시하지 못했습니다. 세션에 최신 상태를 물어보세요.","Discord could not show the current version of this screen. Ask the session for an update."));
                } else if editing {
                    let slack = interaction.slack()?;
                    if !slack.is_zero() {
                        (board, _) = self
                            .edited
                            .wait_timeout(board, slack)
                            .unwrap_or_else(PoisonError::into_inner);
                        continue;
                    }
                    response.callback = json!({"type":6});
                } else if let Some((_, live)) = found
                    && !show_held(&mut response.callback, &live.saved.held)
                {
                    // An answer cannot upload. The edit that follows does.
                    response.callback = json!({"type":6});
                }
            }
            return Ok((board, scope, response));
        }
    }
}

fn find<'a>(
    board: &'a Board<'_>,
    interaction: &Interaction<'_>,
) -> Option<(&'a SurfaceKey, &'a Live)> {
    let place = interaction.place.to_string();
    let custom = token(interaction.data)?;
    let message = interaction
        .event
        .message
        .as_ref()
        .map(|message| message.id.to_string());
    board.iter().find(|(scope, Live { saved, .. })| {
        scope.place == place
            && saved.snapshot.is_some()
            && match interaction.event.kind {
                3 => saved.message.is_some() && saved.message == message,
                5 => saved.modals.contains_key(custom),
                _ => false,
            }
    })
}

fn ephemeral(text: &str) -> Value {
    json!({"type":4,"data":{"flags":64,"content":text}})
}

/// Sends the rest of a long notice without holding up the next interaction.
fn follow_up(
    discord: &Arc<DiscordClient>,
    event: &InteractionCreate,
    bodies: Vec<Value>,
) -> Result<()> {
    let discord = Arc::clone(discord);
    let application = event.application_id;
    let secret = event.token.clone();
    std::thread::Builder::new()
        .name("meolli-follow-up".into())
        .spawn(move || {
            for body in bodies {
                if let Err(error) = discord.followup(application, &secret, &body) {
                    tracing::warn!(reason = %error, "Discord interaction follow-up failed");
                }
            }
        })?;
    Ok(())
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
        locale: interaction.event.locale.as_deref(),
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
    let state = restore(saved.snapshot.as_ref())?;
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

/// Answers a press on a draft, which reaches its session once Discord has taken the answer.
fn settle_draft(
    store: &mut Store,
    discord: &DiscordClient,
    web: &Web,
    interaction: &Interaction<'_>,
    mut press: Settling,
    checkpoint: &Checkpoint,
) -> Result<()> {
    let effect = CallbackEffect {
        surface: None,
        record: press.record.take(),
    };
    let outcome = send_callback(
        store,
        discord,
        interaction,
        &press.callback,
        &effect,
        checkpoint,
    )?;
    if outcome != CallbackOutcome::Unsent {
        web.drafts.settle(&press);
    }
    Ok(())
}

/// Opens the web view that a press asks for, and answers with its link.
fn show_link(
    web: &Web,
    interaction: &Interaction<'_>,
    scope: &SurfaceKey,
    saved: &Saved,
    response: &mut Response,
) -> Result<()> {
    let Some(component) = response.web_view.take() else {
        return Ok(());
    };
    let Some(view) = saved.web_view(&scope.name, &component)? else {
        return Ok(());
    };
    let answer = web.open(&Press {
        scope,
        component: &component,
        title: &view.title,
        app: &view.app,
        person: interaction.user,
        guild: interaction.event.guild_id,
        locale: interaction.event.locale.as_deref(),
    })?;
    if let Some(answer) = answer {
        response.callback = answer;
    }
    Ok(())
}

/// What the session hears of an interaction: its action, or why the screen could not follow.
fn record_for(
    scope: &SurfaceKey,
    saved: &Saved,
    response: &Response,
    interaction: &Interaction<'_>,
) -> Option<Record> {
    if let Some(outbound) = &response.outbound {
        return Some(Record {
            origin: interaction.event.id.to_string(),
            place: interaction.place.to_string(),
            body: json!({"to":scope.owner,"surface":scope.name,
                "author_id":interaction.user.to_string(),"body":meolli_agent::action_notice(
                &outbound.action, outbound.data_model.as_ref(), &interaction.name)}),
        });
    }
    let problem = response.problem.as_ref()?;
    let notice = error_notice(&problem.clone().for_surface(&scope.name));
    Some(report_for(scope, (saved.marker, saved.revision), &notice))
}

fn update_surface(
    scope: &SurfaceKey,
    saved: &Saved,
    response: &Response,
    interaction: &Interaction<'_>,
) -> Result<Option<Saved>> {
    if !response.applied && response.opened.is_none() {
        return Ok(None);
    }
    let mut saved = saved.clone();
    if response.applied {
        // A press that the agent hears of cannot be taken back.
        let waits = response.callback["type"] == 6 && response.outbound.is_none();
        saved.undo = waits
            .then(|| saved.undo.take().or_else(|| saved.snapshot.clone()))
            .flatten();
        let mut state = restore(saved.snapshot.as_ref())?;
        state
            .write_all(&scope.name, &response.writes)
            .map_err(|failure| failure.first().clone())?;
        saved.revision += 1;
        saved.snapshot = state.surfaces().get(&scope.name).map(snapshot);
        saved.rendered = render(&state, &scope.name, &saved)?.map(|rendered| rendered.body);
        if interaction.event.kind == 5
            && let Some(used) =
                token(interaction.data).and_then(|custom| saved.modals.remove(custom))
            && let Some(form) = used.form
        {
            // The same form that another person still has open was answered.
            for other in saved.modals.values_mut() {
                other
                    .form
                    .take_if(|other| other.component_id == form.component_id);
            }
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
    Ok(Some(saved))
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

fn mark_handled(store: &mut Store, point: &Checkpoint) -> Result<()> {
    Ok(store.commit_dispatch(DispatchCommit {
        checkpoint: Some(point),
        ..DispatchCommit::default()
    })?)
}
