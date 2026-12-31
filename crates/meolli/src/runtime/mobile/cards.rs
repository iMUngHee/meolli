//! Session controls share the owner checks and delivery queue of typed commands.
use std::collections::HashMap;
use std::sync::{Condvar, Mutex, PoisonError};
use std::time::Duration;

use meolli_discord::{DiscordClient, Snowflake, nonce};
use meolli_discord_render::{SendMarker, render_plain_text};
use meolli_relay::Session;
use meolli_store::{Notice, PendingSend, Record, Store};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::{
    Clients, Language,
    details::Details,
    displayable, fresh,
    list::{Panel, View},
};
use crate::runtime::{Result, now_ms, relay_delivery::send_body};

const LIST: &str = "sessions:list";

pub(super) fn tag(session: &Session) -> String {
    let digest = Sha256::digest(session.id.as_deref().unwrap_or_default());
    format!(
        "{:016x}",
        u64::from_be_bytes(digest[..8].try_into().expect("eight digest bytes"))
    )
}

pub(in crate::runtime) fn launcher(
    discord: &DiscordClient,
    store: &mut Store,
    place: Snowflake,
    origin: &str,
) -> Result<()> {
    let l = Language::owner(store, discord.dm_owner())?;
    send_body(
        discord,
        store,
        (place, &format!("sessions:{origin}")),
        None,
        |marker| {
            let mut body = render_plain_text(
                l.pick("**이 방의 세션**", "**Sessions in this room**"),
                marker,
            );
            let label = l.pick("세션 보기", "View sessions");
            let row = json!({"type":1,"components":[{"type":2,"style":2,"label":label,"custom_id":LIST}]});
            body["components"]
                .as_array_mut()
                .expect("text has components")
                .push(row);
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
    l: Language,
) -> Result<()> {
    let at = now_ms()?;
    let details = Details::load(clients, sessions);
    let panel = Panel::new(sessions, &details, l, at);
    let previous = store.session_panels(&place.to_string())?;
    let shown =
        if let Some(target) = queued.body["panel"].as_str() {
            if let Some(sent) = previous.first()
                && sent.message.as_deref() == Some(target)
            {
                let view = serde_json::from_value(queued.body["view"].clone())?;
                let marker = SendMarker::new(sent.marker).ok_or("invalid session marker")?;
                let body = panel.render(marker, view);
                match discord.edit_in(place, target.parse()?, sent.marker, &body) {
                    Ok(_) => {
                        store.save_panel(sent.marker, &body)?;
                        Some(target.to_owned())
                    }
                    Err(error) if error.is_refusal() => {
                        tracing::warn!(reason=%error,"Discord refused a session list update");
                        store.refuse_record(&queued.origin, &Notice {
                        origin: format!("sessions:failed:{}",queued.origin),
                        place:place.to_string(),
                        text:l.pick("목록을 갱신하지 못했습니다. `!status`로 새 목록을 여세요.",
                            "Could not refresh the list. Use `!status` to open a new one.").into(),
                    })?;
                        return Ok(());
                    }
                    Err(error) => return Err(error.into()),
                }
            } else {
                None
            }
        } else {
            let origin = format!("sessions:panel:{}", queued.origin);
            send_body(discord, store, (place, &origin), None, |marker| {
                panel.render(marker, View::default())
            })?
            .map(|id| id.to_string())
        };
    if let Some(shown) = shown {
        for sent in previous {
            let Some(id) = sent.message else { continue };
            if id == shown {
                continue;
            }
            let marker = SendMarker::new(sent.marker).ok_or("invalid session marker")?;
            let old = render_plain_text(
                l.pick(
                    "-# 지난 목록 · 아래에서 최신 목록을 확인하세요.",
                    "-# Previous list · See the latest list below.",
                ),
                marker,
            );
            match discord.edit_in(place, id.parse()?, sent.marker, &old) {
                Err(error) if !error.is_missing() => {
                    tracing::warn!(reason=%error,"Could not label the previous session list");
                }
                _ => store.save_panel(sent.marker, &old)?,
            }
        }
    }
    store.acknowledge(&queued.origin)?;
    Ok(())
}

struct Pending {
    place: Snowflake,
    user: Snowflake,
    name: String,
    tag: String,
    at: i64,
    cooperative: bool,
    control: String,
}

#[derive(Default)]
pub(in crate::runtime) struct Confirmations {
    pending: Mutex<HashMap<String, Pending>>,
    publishing: Mutex<Option<Snowflake>>,
    published: Condvar,
}

pub(in crate::runtime) struct Press<'a> {
    pub place: Snowflake,
    pub user: Snowflake,
    pub message: Option<Snowflake>,
    pub id: Snowflake,
    pub control: &'a str,
    pub now: i64,
    pub locale: Option<&'a str>,
}

impl Press<'_> {
    fn record(&self, text: &str) -> Record {
        Record {
            origin: self.id.to_string(),
            place: self.place.to_string(),
            body: json!({"text":text,"author_id":self.user.to_string(),"author":"Owner","attachments":[],"session_locale":self.locale}),
        }
    }
}

type Answer = (Value, Option<Record>);

fn private(text: &str) -> Value {
    json!({"type":4,"data":{"flags":64,"content":text,"allowed_mentions":{"parse":[]}}})
}

fn expired(l: Language) -> Answer {
    (
        private(l.pick(
            "지난 목록이거나 60초가 지났습니다. 최신 목록에서 새로 고침을 누르세요.",
            "This control expired. Refresh the latest session list.",
        )),
        None,
    )
}

fn present(sent: &PendingSend, control: &str) -> Result<bool> {
    let Some(body) = &sent.body else {
        return Ok(false);
    };
    let body: Value = serde_json::from_str(body)?;
    let matches = |b: &Value| b["custom_id"] == control && b["disabled"] != true;
    Ok(body["components"].as_array().is_some_and(|rows| {
        rows.iter().any(|r| {
            matches(&r["accessory"])
                || r["type"] == 1
                    && r["components"]
                        .as_array()
                        .is_some_and(|buttons| buttons.iter().any(matches))
        })
    }))
}

impl Confirmations {
    // One delivery lane publishes lists. Discord can display the new buttons before
    // the HTTP response arrives and their message and controls are saved.
    pub(super) fn publish(
        &self,
        place: Snowflake,
        post: impl FnOnce() -> Result<()>,
    ) -> Result<()> {
        let current = || {
            self.publishing
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
        };
        *current() = Some(place);
        let result = post();
        *current() = None;
        self.published.notify_all();
        result
    }

    pub(in crate::runtime) fn answer(
        &self,
        store: &Store,
        owner: Option<Snowflake>,
        press: &Press<'_>,
        slack: Duration,
    ) -> Result<Answer> {
        let l = Language::of(press.locale);
        if Some(press.user) != owner {
            return Ok((
                private(l.pick(
                    "소유자만 세션을 조작할 수 있습니다.",
                    "Session controls are only available to the owner.",
                )),
                None,
            ));
        }
        let publishing = self
            .publishing
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let (publishing, _) = self
            .published
            .wait_timeout_while(publishing, slack, |place| *place == Some(press.place))
            .unwrap_or_else(PoisonError::into_inner);
        if *publishing == Some(press.place) {
            return Ok((
                private(l.pick(
                    "목록을 갱신하고 있습니다. 잠시 후 다시 누르세요.",
                    "The list is updating. Try again in a moment.",
                )),
                None,
            ));
        }
        let place = press.place.to_string();
        if store.room(&place)?.is_some_and(|room| room.closed) {
            return Ok(expired(l));
        }
        let panels = store.session_panels(&place)?;
        if press.control == LIST {
            let mut request = press.record("!status");
            // Legacy refresh and the room launcher used the same button ID.
            if let Some(message) = press.message
                && panels.iter().any(|p| {
                    p.origin.starts_with("sessions:list:") && p.message == Some(message.to_string())
                })
                && let Some(current) = panels.first()
            {
                request.body["panel"] = json!(current.message);
                request.body["view"] = json!(View::default());
            }
            return Ok((json!({"type":6}), Some(request)));
        }
        let Some(sent) = panels.first() else {
            return Ok(expired(l));
        };
        if let Some(key) = press
            .control
            .strip_prefix("sessions:confirm:")
            .or_else(|| press.control.strip_prefix("sessions:cancel:"))
        {
            return self.confirm(press, sent, key, l);
        }
        let Some(message) = press.message else {
            return Ok(expired(l));
        };
        if sent.message != Some(message.to_string()) || !present(sent, press.control)? {
            return Ok(expired(l));
        }
        if let Some(view) = View::parse(press.control) {
            let mut request = press.record("!status");
            request.body["panel"] = json!(message.to_string());
            request.body["view"] = json!(view);
            return Ok((json!({"type":6}), Some(request)));
        }
        let Some(p) = proposal(press) else {
            return Ok(expired(l));
        };
        let key = nonce()?;
        let mut reply = private(&question(&p, l));
        let confirm = l.pick(
            if p.cooperative {
                "중지 요청 보내기"
            } else {
                "이 작업 중지"
            },
            "Confirm stop",
        );
        let cancel = l.pick("취소", "Cancel");
        reply["data"]["components"] = json!([{"type":1,"components":[
            {"type":2,"style":4,"label":confirm,"custom_id":format!("sessions:confirm:{key}")},
            {"type":2,"style":2,"label":cancel,"custom_id":format!("sessions:cancel:{key}")}
        ]}]);
        let mut pending = self.pending.lock().unwrap_or_else(PoisonError::into_inner);
        pending.retain(|_, p| fresh(p.at, press.now));
        pending.insert(key, p);
        Ok((reply, None))
    }

    fn confirm(
        &self,
        press: &Press<'_>,
        sent: &PendingSend,
        key: &str,
        l: Language,
    ) -> Result<Answer> {
        let mut pending = self.pending.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(p) = pending.get(key) else {
            return Ok(expired(l));
        };
        if p.place != press.place
            || p.user != press.user
            || !fresh(p.at, press.now)
            || !present(sent, &p.control)?
        {
            return Ok(expired(l));
        }
        let p = pending.remove(key).expect("checked under the same lock");
        let cancelled = press.control.starts_with("sessions:cancel:");
        let text = if cancelled {
            l.pick("취소했습니다.", "Cancelled.")
        } else {
            l.pick("세션을 확인하고 있습니다.", "Checking the session…")
        };
        let action = if cancelled {
            None
        } else {
            let mut request = press.record(&format!("!stop @{}", p.name));
            request.body["card_ms"] = json!(p.at);
            request.body["session_tag"] = json!(p.tag);
            Some(request)
        };
        Ok((
            json!({"type":7,"data":{"content":text,"components":[]}}),
            action,
        ))
    }
}

fn question(p: &Pending, l: Language) -> String {
    let name = &p.name;
    if p.cooperative {
        l.pick(
            format!("@{name}에 중지를 요청할까요? Claude가 실행 중인 도구를 마친 뒤 요청을 읽을 수 있습니다."),
            format!("Ask @{name} to stop? Claude may finish the running tool first."),
        )
    } else {
        l.pick(
            format!("@{name}의 현재 작업을 멈출까요? 이미 시작한 명령은 계속 실행될 수 있습니다."),
            format!(
                "Stop the current turn for @{name}? Commands already started can keep running."
            ),
        )
    }
}

fn proposal(press: &Press<'_>) -> Option<Pending> {
    let fields: Vec<_> = press.control.split(':').collect();
    let ["sessions", verb @ ("s" | "r"), _marker, ts, tag, name] = fields.as_slice() else {
        return None;
    };
    let at = i64::from_str_radix(ts, 16).ok()?;
    if !displayable(name) || !fresh(at, press.now) {
        return None;
    }
    Some(Pending {
        place: press.place,
        user: press.user,
        name: (*name).into(),
        tag: (*tag).into(),
        at,
        cooperative: *verb == "r",
        control: press.control.into(),
    })
}
