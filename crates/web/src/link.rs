//! The outbound connection to the Worker.

use std::net::IpAddr;
use std::sync::Arc;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use tokio::net::TcpStream;
use tokio::sync::mpsc;
use tokio::sync::mpsc::error::TrySendError;
use tokio::time::{MissedTickBehavior, interval, sleep, timeout};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::http::Uri;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, connect_async_with_config};

use crate::frame::{Command, Event, Incoming};
use crate::identity::Identity;
use crate::{ClientId, Opened};

const IO_TIMEOUT: Duration = Duration::from_secs(10);
/// A connection that says nothing for two of these is dead: the Worker answers each ping.
const PING_INTERVAL: Duration = Duration::from_secs(20);
const INITIAL_BACKOFF: Duration = Duration::from_millis(250);
const MAX_BACKOFF: Duration = Duration::from_secs(15);
const MAX_INCOMING: usize = 16 * 1024;
/// What has to be encoded in the name of a view.
const IN_PATH: &AsciiSet = &NON_ALPHANUMERIC.remove(b'-');

type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;

/// Where the Worker is and who this computer is to it.
#[derive(Debug)]
pub struct LinkConfig {
    address: String,
    host: String,
    identity: Identity,
}

impl LinkConfig {
    /// A Worker on the internet, by its host name, always over TLS.
    ///
    /// # Errors
    ///
    /// The text is not a plain host name.
    pub fn new(host: &str, identity: Identity) -> Result<Self, LinkError> {
        let label = |label: &str| {
            !label.is_empty()
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        };
        if host.len() > 253
            || !host.contains('.')
            || host.parse::<IpAddr>().is_ok()
            || !host.split('.').all(label)
        {
            return Err(LinkError::InvalidHost);
        }
        let host = host.to_ascii_lowercase();
        Ok(Self {
            address: format!("wss://{host}/link"),
            host,
            identity,
        })
    }

    /// A Worker on this computer, as in a test: `ws://` and a numeric loopback address.
    ///
    /// # Errors
    ///
    /// The address is outside loopback.
    pub fn loopback(address: &str, identity: Identity) -> Result<Self, LinkError> {
        let uri: Uri = address.parse().map_err(|_error| LinkError::InvalidHost)?;
        let local = uri.scheme_str() == Some("ws")
            && uri.host().is_some_and(|host| {
                host.trim_matches(['[', ']'])
                    .parse::<IpAddr>()
                    .is_ok_and(|ip| ip.is_loopback())
            });
        let host = uri
            .authority()
            .filter(|authority| local && !authority.as_str().contains('@'))
            .ok_or(LinkError::InvalidHost)?
            .to_string();
        Ok(Self {
            address: format!("ws://{host}/link"),
            host,
            identity,
        })
    }

    /// The address that opens a view, with its name for the person to read. A browser does not
    /// send the part after `#` to anyone.
    #[must_use]
    pub fn page(&self, view: &Opened) -> String {
        let scheme = if self.address.starts_with("wss") {
            "https"
        } else {
            "http"
        };
        let name = utf8_percent_encode(&view.name, IN_PATH);
        format!("{scheme}://{}/{name}#{}", self.host, view.link.as_str())
    }
}

/// Why there is no link. None of these is worth another attempt.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum LinkError {
    #[error("invalid host name of the web view's Worker")]
    InvalidHost,
    #[error("invalid private key of the web view")]
    InvalidIdentity,
    #[error("the web view's consumer stopped")]
    ConsumerClosed,
}

/// Keeps the link, making it again when it is lost, until the sender of the commands is dropped.
/// The commands sent before that still go out.
///
/// Commands for a browser of an earlier link are dropped, because it is gone with that link.
///
/// # Errors
///
/// The consumer of the events stopped.
pub async fn run(
    config: Arc<LinkConfig>,
    mut commands: mpsc::Receiver<Command>,
    events: mpsc::Sender<Event>,
) -> Result<(), LinkError> {
    let mut backoff = INITIAL_BACKOFF;
    let mut link = 0;
    loop {
        let linked = tokio::select! {
            socket = open(&config) => socket,
            () = drain(&mut commands) => return Ok(()),
        };
        if let Some(mut socket) = linked {
            link += 1;
            if tell(&events, Event::Linked, &mut commands).await? == Told::Finished {
                return Ok(());
            }
            if relay(&mut socket, link, &mut commands, &events).await? == Relayed::Finished {
                // The Worker notices a lost connection as well; this only spares it the wait.
                let _closed = timeout(IO_TIMEOUT, socket.close(None)).await;
                return Ok(());
            }
            // Ends the connection before the wait, so that a Worker cannot hold it open.
            drop(socket);
            if tell(&events, Event::Lost, &mut commands).await? == Told::Finished {
                return Ok(());
            }
            backoff = INITIAL_BACKOFF;
        }
        tokio::select! {
            () = sleep(backoff) => backoff = (backoff * 2).min(MAX_BACKOFF),
            () = drain(&mut commands) => return Ok(()),
        }
    }
}

/// Drops commands until their sender is gone.
async fn drain(commands: &mut mpsc::Receiver<Command>) {
    while commands.recv().await.is_some() {}
}

#[derive(PartialEq, Eq)]
enum Relayed {
    /// The sender of the commands is gone and all of them were sent.
    Finished,
    Lost,
}

#[derive(PartialEq, Eq)]
enum Told {
    Delivered,
    /// The sender of the commands was dropped before there was room for the event.
    Finished,
}

/// Waits for room for an event, dropping commands meanwhile: the consumer may itself be waiting
/// for room for a command.
async fn tell(
    events: &mpsc::Sender<Event>,
    event: Event,
    commands: &mut mpsc::Receiver<Command>,
) -> Result<Told, LinkError> {
    tokio::select! {
        biased;
        sent = events.send(event) => match sent {
            Ok(()) => Ok(Told::Delivered),
            Err(_closed) => Err(LinkError::ConsumerClosed),
        },
        () = drain(commands) => Ok(Told::Finished),
    }
}

/// Connects and proves who this is.
async fn open(config: &LinkConfig) -> Option<Socket> {
    let limits = WebSocketConfig::default()
        .max_message_size(Some(MAX_INCOMING))
        .max_frame_size(Some(MAX_INCOMING));
    let connecting = connect_async_with_config(config.address.as_str(), Some(limits), false);
    let (mut socket, _response) = timeout(IO_TIMEOUT, connecting).await.ok()?.ok()?;
    let proof = match read(&mut socket).await? {
        Incoming::Challenge(challenge) => config.identity.prove(&config.host, &challenge)?,
        _ => return None,
    };
    let proof = serde_json::json!({ "proof": proof }).to_string();
    send(&mut socket, Message::Text(proof.into())).await?;
    match read(&mut socket).await? {
        Incoming::Linked {} => Some(socket),
        _ => None,
    }
}

/// The next frame of the handshake, where anything unexpected ends the attempt.
async fn read(socket: &mut Socket) -> Option<Incoming> {
    let message = timeout(IO_TIMEOUT, socket.next()).await.ok()??.ok()?;
    serde_json::from_str(message.to_text().ok()?).ok()
}

async fn send(socket: &mut Socket, message: Message) -> Option<()> {
    timeout(IO_TIMEOUT, socket.send(message)).await.ok()?.ok()
}

async fn relay(
    socket: &mut Socket,
    link: u64,
    commands: &mut mpsc::Receiver<Command>,
    events: &mpsc::Sender<Event>,
) -> Result<Relayed, LinkError> {
    let mut ping = interval(PING_INTERVAL);
    ping.set_missed_tick_behavior(MissedTickBehavior::Delay);
    ping.reset();
    let mut silent = false;
    loop {
        tokio::select! {
            command = commands.recv() => {
                let Some(command) = command else {
                    return Ok(Relayed::Finished);
                };
                // It answers an event from before the connection was lost.
                if command.client().link != link {
                    continue;
                }
                let text = serde_json::to_string(&command)
                    .expect("a command holds only JSON values and string keys");
                if send(socket, Message::Text(text.into())).await.is_none() {
                    return Ok(Relayed::Lost);
                }
            }
            message = socket.next() => {
                silent = false;
                match message {
                    Some(Ok(Message::Text(text))) => match serde_json::from_str(&text) {
                        Ok(frame) => {
                            if let Some(event) = event(link, frame) {
                                match events.try_send(event) {
                                    Ok(()) => {}
                                    // Only a Worker that floods the link says so much at once.
                                    Err(TrySendError::Full(_)) => return Ok(Relayed::Lost),
                                    Err(TrySendError::Closed(_)) => {
                                        return Err(LinkError::ConsumerClosed);
                                    }
                                }
                            }
                        }
                        Err(_error) => tracing::debug!("web view frame dropped"),
                    },
                    Some(Ok(Message::Ping(_) | Message::Pong(_))) => {}
                    _ => return Ok(Relayed::Lost),
                }
            }
            _ = ping.tick() => {
                if silent || send(socket, Message::Ping(Vec::new().into())).await.is_none() {
                    return Ok(Relayed::Lost);
                }
                silent = true;
            }
        }
    }
}

fn event(link: u64, frame: Incoming) -> Option<Event> {
    let client = |number| ClientId::new(link, number);
    match frame {
        Incoming::Enter {
            client: number,
            ticket,
            needs_app,
        } => Some(Event::Enter {
            client: client(number),
            ticket,
            needs_app,
        }),
        Incoming::From {
            client: number,
            frame,
        } => Some(Event::From {
            client: client(number),
            frame,
        }),
        Incoming::Left { client: number } => Some(Event::Left {
            client: client(number),
        }),
        Incoming::Challenge(_) | Incoming::Linked {} => None,
    }
}
