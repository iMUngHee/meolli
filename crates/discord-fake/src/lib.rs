//! Loopback Discord servers for tests: a scripted transport and a stateful guild.

pub mod world;

use std::collections::VecDeque;
use std::io;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::{Json, Router};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinHandle;
use tokio_tungstenite::tungstenite::protocol::{CloseFrame, Message};
use tokio_tungstenite::{WebSocketStream, accept_async};

#[derive(Debug)]
pub struct Reply {
    pub method: Method,
    pub target: String,
    pub status: StatusCode,
    pub headers: HeaderMap,
    pub body: Option<Value>,
}

#[derive(Debug)]
pub enum GatewayStep {
    Send(Value),
    ExpectOp(u64),
    Close(u16),
}

#[derive(Debug, Default)]
struct Script {
    replies: VecDeque<Reply>,
    connections: VecDeque<Vec<GatewayStep>>,
    failures: Vec<String>,
    /// The JSON body of each request so far, null for none.
    bodies: Vec<Value>,
}

#[derive(Debug)]
pub struct FakeDiscord {
    addr: SocketAddr,
    gateway_addr: SocketAddr,
    state: Arc<Mutex<Script>>,
    server: JoinHandle<io::Result<()>>,
    gateway: JoinHandle<()>,
}

impl FakeDiscord {
    /// Starts the server on a free loopback port.
    ///
    /// # Errors
    /// Failure to bind a listener.
    pub async fn start(
        replies: impl IntoIterator<Item = Reply>,
        connections: impl IntoIterator<Item = Vec<GatewayStep>>,
    ) -> io::Result<Self> {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let addr = listener.local_addr()?;
        let socket_listener = TcpListener::bind("127.0.0.1:0").await?;
        let gateway_addr = socket_listener.local_addr()?;
        let state = Arc::new(Mutex::new(Script {
            replies: replies.into_iter().collect(),
            connections: connections.into_iter().collect(),
            failures: Vec::new(),
            bodies: Vec::new(),
        }));
        let app = Router::new().fallback(http).with_state(Arc::clone(&state));
        let server = tokio::spawn(async move { axum::serve(listener, app).await });
        let gateway = tokio::spawn(gateway(socket_listener, Arc::clone(&state)));
        Ok(Self {
            addr,
            gateway_addr,
            state,
            server,
            gateway,
        })
    }

    #[must_use]
    pub fn rest_url(&self) -> String {
        format!("http://{}", self.addr)
    }

    #[must_use]
    pub fn gateway_url(&self) -> String {
        format!("ws://{}/gateway", self.gateway_addr)
    }

    /// Checks that the expected traffic consumed the script.
    ///
    /// # Errors
    /// A request diverged from the script, or the script is incomplete.
    ///
    /// # Panics
    /// A previous fixture panic poisoned the script mutex.
    pub fn verify(&self) -> Result<(), String> {
        let script = self.state.lock().expect("script mutex");
        if script.failures.is_empty() && script.replies.is_empty() && script.connections.is_empty()
        {
            Ok(())
        } else {
            Err(format!(
                "HTTP remaining={}, Gateway remaining={}, failures={:?}",
                script.replies.len(),
                script.connections.len(),
                script.failures
            ))
        }
    }

    /// The JSON bodies of the requests so far, null for one without a body.
    ///
    /// # Panics
    /// A previous fixture panic poisoned the script mutex.
    #[must_use]
    pub fn bodies(&self) -> Vec<Value> {
        self.state.lock().expect("script mutex").bodies.clone()
    }
}

impl Drop for FakeDiscord {
    fn drop(&mut self) {
        self.server.abort();
        self.gateway.abort();
    }
}

async fn http(
    State(state): State<Arc<Mutex<Script>>>,
    method: Method,
    uri: Uri,
    body: Bytes,
) -> Response {
    let mut script = state.lock().expect("script mutex");
    script
        .bodies
        .push(serde_json::from_slice(&body).unwrap_or(Value::Null));
    let Some(reply) = script.replies.pop_front() else {
        script
            .failures
            .push(format!("unexpected {method} {}", uri.path()));
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    if method != reply.method
        || uri
            .path_and_query()
            .map(axum::http::uri::PathAndQuery::as_str)
            != Some(&reply.target)
    {
        script.failures.push(format!(
            "expected {} {}, received {method} {}",
            reply.method,
            reply.target,
            uri.path()
        ));
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    }
    match reply.body {
        Some(body) => (reply.status, reply.headers, Json(body)).into_response(),
        None => (reply.status, reply.headers).into_response(),
    }
}

async fn gateway(listener: TcpListener, state: Arc<Mutex<Script>>) {
    while let Ok((stream, _)) = listener.accept().await {
        let script = state.lock().expect("script mutex").connections.pop_front();
        let state = Arc::clone(&state);
        tokio::spawn(async move {
            let result = match (script, accept_async(stream).await) {
                (Some(script), Ok(socket)) => play(socket, script).await,
                (None, _) => Err("unexpected Gateway connection".into()),
                (_, Err(_source)) => Err("could not accept Gateway fixture connection".into()),
            };
            if let Err(error) = result {
                state.lock().expect("script mutex").failures.push(error);
            }
        });
    }
}

async fn play(
    mut socket: WebSocketStream<TcpStream>,
    script: Vec<GatewayStep>,
) -> Result<(), String> {
    for step in script {
        match step {
            GatewayStep::Send(value) => socket
                .send(Message::Text(value.to_string().into()))
                .await
                .map_err(|_source| "could not send Gateway fixture")?,
            GatewayStep::ExpectOp(expected) => {
                let Some(Ok(Message::Text(frame))) = socket.next().await else {
                    return Err(format!("no frame for Gateway opcode {expected}"));
                };
                let actual = serde_json::from_str::<Value>(&frame)
                    .ok()
                    .and_then(|value| value.get("op").and_then(Value::as_u64));
                if actual != Some(expected) {
                    return Err(format!(
                        "expected Gateway opcode {expected}, received {actual:?}"
                    ));
                }
            }
            GatewayStep::Close(code) => socket
                .send(Message::Close(Some(CloseFrame {
                    code: code.into(),
                    reason: "".into(),
                })))
                .await
                .map_err(|_source| "could not close the Gateway fixture")?,
        }
    }
    Ok(())
}

/// Checks a fixture's JSON body against the pinned `OpenAPI` response schema.
///
/// # Errors
/// The route or schema is missing, the schema is invalid or the response violates it.
pub fn validate_reply(
    document: &Value,
    method: &str,
    path: &str,
    status: u16,
    body: &Value,
) -> Result<(), String> {
    let responses = &document["paths"][path][method]["responses"];
    let response = responses.get(status.to_string()).or_else(|| {
        (400..500)
            .contains(&status)
            .then(|| responses.get("4XX"))
            .flatten()
    });
    let schema = response
        .and_then(|r| r.pointer("/content/application~1json/schema"))
        .ok_or_else(|| format!("no JSON response schema for {method} {path} {status}"))?;
    let wrapper = json!({ "$ref": "#/response", "response": schema,
        "components": &document["components"] });
    jsonschema::options()
        .with_draft(jsonschema::Draft::Draft202012)
        .build(&wrapper)
        .map_err(|error| error.to_string())?
        .validate(body)
        .map_err(|error| error.to_string())
}
