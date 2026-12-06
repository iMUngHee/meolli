//! Discord Gateway transport and the durable dispatch boundary.

mod model;
mod wire;

use std::fmt;
use std::net::IpAddr;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use reqwest::Url;
use tokio::net::TcpStream;
use tokio::sync::{mpsc, oneshot, watch};
use tokio::time::{Instant, MissedTickBehavior, interval_at, sleep, sleep_until, timeout};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, connect_async};

use crate::Snowflake;

pub use model::{
    Attachment, ChannelUpdate, Event, GuildCreate, GuildRoleUpdate, InteractionCreate, Member,
    MessageCreate, MessageDelete, MessageNonce, ResourceId, Thread, ThreadDelete, ThreadListSync,
    ThreadMetadata, User,
};

const IO_TIMEOUT: Duration = Duration::from_secs(15);
const IDENTIFY_INTERVAL: Duration = Duration::from_secs(5);
const INITIAL_BACKOFF: Duration = Duration::from_millis(250);
const MAX_BACKOFF: Duration = Duration::from_secs(30);

type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;

/// A validated Gateway endpoint and its bot credential.
pub struct GatewayConfig {
    endpoint: Url,
    token: String,
    loopback: bool,
}

impl GatewayConfig {
    /// Uses an official Discord Gateway URL obtained by discovery.
    ///
    /// # Errors
    ///
    /// The URL or credential is invalid.
    pub fn new(url: &str, token: &str) -> Result<Self, GatewayError> {
        Self::at(url, token, false)
    }

    /// Uses an explicit local Discord emulator on a numeric loopback address.
    ///
    /// # Errors
    ///
    /// The URL is outside loopback or the credential is invalid.
    pub fn loopback(url: &str, token: &str) -> Result<Self, GatewayError> {
        Self::at(url, token, true)
    }

    fn at(url: &str, token: &str, loopback: bool) -> Result<Self, GatewayError> {
        let endpoint = endpoint(url, loopback)?;
        let token = token.trim();
        if token.is_empty() || !token.bytes().all(|byte| byte.is_ascii_graphic()) {
            return Err(GatewayError::InvalidToken);
        }
        Ok(Self {
            endpoint,
            token: token.to_owned(),
            loopback,
        })
    }

    fn resume_endpoint(&self, checkpoint: &ResumeCheckpoint) -> Result<Url, GatewayError> {
        let id = &checkpoint.session_id;
        if id.is_empty() || id.len() > 256 || !id.bytes().all(|byte| byte.is_ascii_graphic()) {
            return Err(GatewayError::InvalidResponse);
        }
        endpoint(&checkpoint.resume_url, self.loopback)
    }
}

impl fmt::Debug for GatewayConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GatewayConfig")
            .field("loopback", &self.loopback)
            .finish_non_exhaustive()
    }
}

/// The session and highest contiguous sequence stored by the application.
#[derive(Clone, PartialEq, Eq)]
pub struct ResumeCheckpoint {
    pub session_id: String,
    pub resume_url: String,
    pub bot_user_id: Snowflake,
    pub seq: u64,
}

impl fmt::Debug for ResumeCheckpoint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ResumeCheckpoint")
            .field("bot_user_id", &self.bot_user_id)
            .field("seq", &self.seq)
            .finish_non_exhaustive()
    }
}

/// One dispatch and its candidate checkpoint, before the application has stored it.
#[derive(Debug)]
pub struct Dispatch {
    pub checkpoint: ResumeCheckpoint,
    pub event: Event,
    pub received_at: std::time::Instant,
}

/// Before allowing Identify, invalidate the named old session and reserve the attempt.
/// Reply false to refuse the attempt and stop the driver.
pub struct IdentifyRequest {
    pub invalidate: Option<String>,
    pub permit: oneshot::Sender<bool>,
}

impl fmt::Debug for IdentifyRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("IdentifyRequest")
            .field("invalidates_session", &self.invalidate.is_some())
            .finish_non_exhaustive()
    }
}

/// Ordered work for the application.
#[derive(Debug)]
pub enum Work {
    Dispatch(Box<Dispatch>),
    PrepareIdentify(IdentifyRequest),
}

/// Gateway failures safe to print in diagnostics.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum GatewayError {
    #[error("invalid Discord Gateway URL")]
    InvalidUrl,
    #[error("invalid Discord bot token")]
    InvalidToken,
    #[error("invalid Discord Gateway response")]
    InvalidResponse,
    #[error("Discord Gateway payload exceeds 4096 bytes")]
    RequestTooLarge,
    #[error("Discord Gateway Identify budget refused the attempt")]
    IdentifyRefused,
    #[error("Discord Gateway consumer stopped")]
    ConsumerClosed,
    #[error("system randomness unavailable for Gateway heartbeat jitter")]
    Randomness,
    #[error("Discord Gateway closed with fatal code {0}")]
    FatalClose(u16),
}

/// Runs the socket driver until shutdown or a terminal failure.
///
/// Publish the separately stored initial checkpoint as the first watch value.
/// Advance it only after this dispatch and all previous dispatches in its
/// session have been stored or recorded as ignored. The driver may replay
/// already delivered work after a reconnect.
///
/// # Errors
///
/// The consumer stopped, Identify was refused, or the Gateway protocol or
/// authentication failed with a terminal error.
pub async fn run(
    config: GatewayConfig,
    work: mpsc::Sender<Work>,
    committed: watch::Receiver<Option<ResumeCheckpoint>>,
    mut shutdown: oneshot::Receiver<()>,
) -> Result<(), GatewayError> {
    tokio::select! {
        result = drive(&config, &work, committed) => result,
        () = work.closed() => Err(GatewayError::ConsumerClosed),
        _ = &mut shutdown => Ok(()),
    }
}

#[derive(Default)]
struct ConnectionState {
    ready: Option<ResumeCheckpoint>,
    last_identify: Option<Instant>,
    established: bool,
}

#[derive(Debug, PartialEq, Eq)]
enum Reconnect {
    Resume,
    Identify,
    Backpressure,
}

async fn drive(
    config: &GatewayConfig,
    work: &mpsc::Sender<Work>,
    mut committed: watch::Receiver<Option<ResumeCheckpoint>>,
) -> Result<(), GatewayError> {
    let mut state = ConnectionState {
        ready: committed.borrow().clone(),
        ..ConnectionState::default()
    };
    let mut invalidate = None;
    let mut backoff = Duration::ZERO;
    loop {
        if !backoff.is_zero() {
            sleep(backoff).await;
        }
        let resume = if let Some(ready) = &state.ready {
            Some(wait_for_checkpoint(&mut committed, ready).await?)
        } else {
            if let Some(last) = state.last_identify {
                sleep_until(last + IDENTIFY_INTERVAL).await;
            }
            let (permit, decision) = oneshot::channel();
            work.send(Work::PrepareIdentify(IdentifyRequest {
                invalidate: invalidate.take(),
                permit,
            }))
            .await
            .map_err(|_error| GatewayError::ConsumerClosed)?;
            if !decision
                .await
                .map_err(|_error| GatewayError::ConsumerClosed)?
            {
                return Err(GatewayError::IdentifyRefused);
            }
            None
        };
        state.established = false;
        let outcome = connection(config, resume.as_ref(), work, &mut state).await?;
        tracing::debug!(reason = ?outcome, "Discord Gateway reconnecting");
        if outcome == Reconnect::Identify {
            invalidate = state.ready.take().map(|ready| ready.session_id);
        }
        if outcome == Reconnect::Backpressure {
            let permit = work
                .reserve()
                .await
                .map_err(|_error| GatewayError::ConsumerClosed)?;
            drop(permit);
        }
        backoff = if state.established {
            Duration::ZERO
        } else {
            (backoff * 2).clamp(INITIAL_BACKOFF, MAX_BACKOFF)
        };
    }
}

async fn wait_for_checkpoint(
    committed: &mut watch::Receiver<Option<ResumeCheckpoint>>,
    ready: &ResumeCheckpoint,
) -> Result<ResumeCheckpoint, GatewayError> {
    loop {
        if let Some(checkpoint) = committed.borrow_and_update().as_ref()
            && checkpoint.session_id == ready.session_id
            && checkpoint.seq >= ready.seq
        {
            return Ok(checkpoint.clone());
        }
        committed
            .changed()
            .await
            .map_err(|_error| GatewayError::ConsumerClosed)?;
    }
}

async fn connection(
    config: &GatewayConfig,
    resume: Option<&ResumeCheckpoint>,
    work: &mpsc::Sender<Work>,
    state: &mut ConnectionState,
) -> Result<Reconnect, GatewayError> {
    let url = if let Some(checkpoint) = resume {
        config.resume_endpoint(checkpoint)?
    } else {
        config.endpoint.clone()
    };
    let auth = wire::authenticate(&config.token, resume)?;
    let Ok(Ok((mut socket, _))) = timeout(IO_TIMEOUT, connect_async(url.as_str())).await else {
        return Ok(Reconnect::Resume);
    };
    let Ok(frame) = timeout(IO_TIMEOUT, read_live(&mut socket)).await else {
        return Ok(Reconnect::Resume);
    };
    let Some(frame) = frame? else {
        return Ok(Reconnect::Resume);
    };
    let Read::Frame(wire::Frame::Hello(interval)) = frame else {
        return frame.into_reconnect();
    };
    if resume.is_none() {
        state.last_identify = Some(Instant::now());
    }
    if !send(&mut socket, auth).await {
        return Ok(Reconnect::Resume);
    }
    let phase = if resume.is_some() {
        "resume"
    } else {
        "identify"
    };
    tracing::debug!(phase, "Discord Gateway authentication sent");

    let millis = interval.get();
    let mut sample = [0; 8];
    getrandom::fill(&mut sample).map_err(|_error| GatewayError::Randomness)?;
    let jitter = Duration::from_millis(u64::from_ne_bytes(sample) % millis);
    let mut heartbeat = interval_at(Instant::now() + jitter, Duration::from_millis(millis));
    heartbeat.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let mut last_received = resume.map(|checkpoint| checkpoint.seq);
    let mut waiting_for_ack = false;
    loop {
        let frame = tokio::select! {
            _ = heartbeat.tick() => {
                if waiting_for_ack {
                    // Dropping the TCP connection preserves the resumable session.
                    return Ok(Reconnect::Resume);
                }
                wire::Frame::Heartbeat
            }
            incoming = read_live(&mut socket) => match incoming? {
                Some(Read::Frame(frame)) => frame,
                Some(frame) => return frame.into_reconnect(),
                None => return Ok(Reconnect::Resume),
            },
        };

        match frame {
            wire::Frame::Heartbeat => {
                if !send(&mut socket, wire::heartbeat(last_received)).await {
                    return Ok(Reconnect::Resume);
                }
                waiting_for_ack = true;
            }
            wire::Frame::Ack => waiting_for_ack = false,
            wire::Frame::Reconnect | wire::Frame::InvalidSession(true) => {
                return Ok(Reconnect::Resume);
            }
            wire::Frame::InvalidSession(false) => return Ok(Reconnect::Identify),
            wire::Frame::Ready { seq, ready } if state.ready.is_none() => {
                let checkpoint = ready.checkpoint(seq);
                config.resume_endpoint(&checkpoint)?;
                if !dispatch(work, checkpoint.clone(), Event::Ready)? {
                    return Ok(Reconnect::Backpressure);
                }
                last_received = Some(seq);
                state.ready = Some(checkpoint);
                state.established = true;
                tracing::debug!(seq, "Discord Gateway ready");
            }
            wire::Frame::Dispatch { seq, event } => {
                let ready = state.ready.as_ref().ok_or(GatewayError::InvalidResponse)?;
                last_received = last_received.max(Some(seq));
                if matches!(event, Event::Resumed) {
                    state.established = true;
                    tracing::debug!(seq, "Discord Gateway resumed");
                }
                let checkpoint = ResumeCheckpoint {
                    seq,
                    ..ready.clone()
                };
                if !dispatch(work, checkpoint, event)? {
                    return Ok(Reconnect::Backpressure);
                }
            }
            wire::Frame::Ignored => {}
            wire::Frame::Ready { .. } | wire::Frame::Hello(_) => {
                return Err(GatewayError::InvalidResponse);
            }
        }
    }
}

fn dispatch(
    work: &mpsc::Sender<Work>,
    checkpoint: ResumeCheckpoint,
    event: Event,
) -> Result<bool, GatewayError> {
    match work.try_send(Work::Dispatch(Box::new(Dispatch {
        checkpoint,
        event,
        received_at: std::time::Instant::now(),
    }))) {
        Ok(()) => Ok(true),
        Err(mpsc::error::TrySendError::Full(_)) => Ok(false),
        Err(mpsc::error::TrySendError::Closed(_)) => Err(GatewayError::ConsumerClosed),
    }
}

enum Read {
    Frame(wire::Frame),
    Close(Option<u16>),
}

impl Read {
    fn into_reconnect(self) -> Result<Reconnect, GatewayError> {
        match self {
            Self::Close(Some(code @ (4004 | 4010..=4014))) => Err(GatewayError::FatalClose(code)),
            Self::Close(Some(4007 | 4009)) | Self::Frame(wire::Frame::InvalidSession(false)) => {
                Ok(Reconnect::Identify)
            }
            Self::Close(_)
            | Self::Frame(wire::Frame::Reconnect | wire::Frame::InvalidSession(true)) => {
                Ok(Reconnect::Resume)
            }
            Self::Frame(_) => Err(GatewayError::InvalidResponse),
        }
    }
}

async fn read_live(socket: &mut Socket) -> Result<Option<Read>, GatewayError> {
    while let Some(Ok(message)) = socket.next().await {
        match message {
            Message::Text(text) => return wire::decode(text.as_str()).map(Read::Frame).map(Some),
            Message::Close(frame) => {
                return Ok(Some(Read::Close(frame.map(|frame| frame.code.into()))));
            }
            Message::Ping(_) => {
                // Tungstenite queued the Pong while reading the Ping.
                if !matches!(timeout(IO_TIMEOUT, socket.flush()).await, Ok(Ok(()))) {
                    return Ok(None);
                }
            }
            Message::Pong(_) => {}
            Message::Binary(_) | Message::Frame(_) => return Err(GatewayError::InvalidResponse),
        }
    }
    Ok(None)
}

async fn send(socket: &mut Socket, text: String) -> bool {
    matches!(
        timeout(IO_TIMEOUT, socket.send(Message::Text(text.into()))).await,
        Ok(Ok(()))
    )
}

fn endpoint(address: &str, loopback: bool) -> Result<Url, GatewayError> {
    let mut url = Url::parse(address).map_err(|_error| GatewayError::InvalidUrl)?;
    let host = url.host_str().ok_or(GatewayError::InvalidUrl)?;
    let allowed = if loopback {
        host.trim_matches(['[', ']'])
            .parse::<IpAddr>()
            .is_ok_and(|ip| ip.is_loopback() && url.scheme() == "ws")
    } else {
        url.scheme() == "wss"
            && url.port().is_none()
            && (host == "gateway.discord.gg"
                || host
                    .strip_suffix(".discord.gg")
                    .is_some_and(|label| label.starts_with("gateway-") && !label.contains('.')))
    };
    if !allowed
        || !url.username().is_empty()
        || url.password().is_some()
        || (!loopback && url.path() != "/")
    {
        return Err(GatewayError::InvalidUrl);
    }
    url.set_fragment(None);
    url.set_query(Some("v=10&encoding=json"));
    Ok(url)
}
