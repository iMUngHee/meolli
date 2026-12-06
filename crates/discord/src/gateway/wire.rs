//! The JSON envelopes exchanged with the Discord Gateway.

use std::num::NonZeroU64;

use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use super::{Event, GatewayError, ResumeCheckpoint};
use crate::Snowflake;

const INTENTS: u32 = 1 | 512 | 4096 | 32768;
const OUTBOUND_BYTES: usize = 4096;

#[derive(Deserialize)]
struct Envelope {
    op: u8,
    s: Option<u64>,
    t: Option<String>,
    #[serde(default)]
    d: Value,
}

#[derive(Deserialize)]
struct Hello {
    heartbeat_interval: NonZeroU64,
}

#[derive(Deserialize)]
struct Bot {
    id: Snowflake,
}

#[derive(Deserialize)]
pub(super) struct Ready {
    session_id: String,
    resume_gateway_url: String,
    user: Bot,
}

impl Ready {
    pub(super) fn checkpoint(self, seq: u64) -> ResumeCheckpoint {
        ResumeCheckpoint {
            session_id: self.session_id,
            resume_url: self.resume_gateway_url,
            bot_user_id: self.user.id,
            seq,
        }
    }
}

pub(super) enum Frame {
    Hello(NonZeroU64),
    Ack,
    Heartbeat,
    Reconnect,
    InvalidSession(bool),
    Ready { seq: u64, ready: Ready },
    Dispatch { seq: u64, event: Event },
    Ignored,
}

pub(super) fn decode(text: &str) -> Result<Frame, GatewayError> {
    let wire: Envelope =
        serde_json::from_str(text).map_err(|_error| GatewayError::InvalidResponse)?;
    Ok(match wire.op {
        0 => {
            let seq = wire.s.ok_or(GatewayError::InvalidResponse)?;
            let kind = wire.t.as_deref().ok_or(GatewayError::InvalidResponse)?;
            if kind == "READY" {
                Frame::Ready {
                    seq,
                    ready: payload(wire.d)?,
                }
            } else {
                Frame::Dispatch {
                    seq,
                    event: event(kind, wire.d)?,
                }
            }
        }
        1 => Frame::Heartbeat,
        7 => Frame::Reconnect,
        9 => Frame::InvalidSession(payload(wire.d)?),
        10 => Frame::Hello(payload::<Hello>(wire.d)?.heartbeat_interval),
        11 => Frame::Ack,
        _ => Frame::Ignored,
    })
}

fn event(kind: &str, data: Value) -> Result<Event, GatewayError> {
    Ok(match kind {
        "RESUMED" => Event::Resumed,
        "MESSAGE_CREATE" => Event::MessageCreate(payload(data)?),
        "MESSAGE_DELETE" => Event::MessageDelete(payload(data)?),
        "INTERACTION_CREATE" => Event::InteractionCreate(payload(data)?),
        "GUILD_CREATE" => Event::GuildCreate(payload(data)?),
        "GUILD_ROLE_UPDATE" => Event::GuildRoleUpdate(payload(data)?),
        "CHANNEL_UPDATE" => Event::ChannelUpdate(payload(data)?),
        "THREAD_CREATE" => Event::ThreadCreate(payload(data)?),
        "THREAD_UPDATE" => Event::ThreadUpdate(payload(data)?),
        "THREAD_DELETE" => Event::ThreadDelete(payload(data)?),
        "THREAD_LIST_SYNC" => Event::ThreadListSync(payload(data)?),
        _ => Event::Ignored,
    })
}

fn payload<T: DeserializeOwned>(data: Value) -> Result<T, GatewayError> {
    serde_json::from_value(data).map_err(|_error| GatewayError::InvalidResponse)
}

pub(super) fn authenticate(
    token: &str,
    resume: Option<&ResumeCheckpoint>,
) -> Result<String, GatewayError> {
    let request = if let Some(checkpoint) = resume {
        json!({
            "op": 6, "d": {
                "token": token, "session_id": checkpoint.session_id, "seq": checkpoint.seq,
            }
        })
    } else {
        json!({
            "op": 2, "d": {
                "token": token, "intents": INTENTS,
                "properties": {"os": std::env::consts::OS, "browser": "meolli", "device": "meolli"},
            }
        })
    };
    let text = request.to_string();
    if text.len() > OUTBOUND_BYTES {
        return Err(GatewayError::RequestTooLarge);
    }
    Ok(text)
}

pub(super) fn heartbeat(seq: Option<u64>) -> String {
    json!({"op": 1, "d": seq}).to_string()
}
