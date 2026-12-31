//! Interrupt one known turn through the local Codex App Server. No prompt or history is needed.

use std::path::PathBuf;

use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::net::UnixStream;
use tokio_tungstenite::{WebSocketStream, client_async, tungstenite::Message};

type Socket = WebSocketStream<UnixStream>;

#[derive(Deserialize)]
struct Page {
    data: Vec<Turn>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Turn {
    id: String,
    status: String,
    started_at: i64,
}

pub(super) fn socket_path() -> Option<PathBuf> {
    let home = std::env::var_os("CODEX_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::home_dir().map(|home| home.join(".codex")))?;
    Some(home.join("app-server-control/app-server-control.sock"))
}

/// Responses can be interleaved with notifications. Never forward their contents.
async fn call(socket: &mut Socket, id: u8, method: &str, params: Value) -> Option<Value> {
    let request = json!({"method":method, "id":id, "params":params});
    socket.send(Message::text(request.to_string())).await.ok()?;
    while let Some(Ok(message)) = socket.next().await {
        if let Message::Text(text) = message {
            let reply: Value = serde_json::from_str(&text).ok()?;
            if reply["id"] == id {
                return reply.get("result").filter(|r| r.is_object()).cloned();
            }
        }
    }
    None
}

async fn latest(socket: &mut Socket, id: u8, thread: &str) -> Option<Turn> {
    let params =
        json!({"threadId":thread,"limit":1,"sortDirection":"desc","itemsView":"notLoaded"});
    let page: Page =
        serde_json::from_value(call(socket, id, "thread/turns/list", params).await?).ok()?;
    page.data.into_iter().next()
}

pub(super) async fn interrupt(path: PathBuf, thread: &str, sent_ms: i64) -> Option<&'static str> {
    let stream = UnixStream::connect(path).await.ok()?;
    let (mut socket, _) = client_async("ws://localhost/", stream).await.ok()?;
    let info = json!({"name":"meolli","title":"meolli","version":env!("CARGO_PKG_VERSION")});
    call(&mut socket, 1, "initialize", json!({"clientInfo":info})).await?;
    socket
        .send(Message::text(r#"{"method":"initialized"}"#))
        .await
        .ok()?;
    let turn = latest(&mut socket, 2, thread).await?;
    // The start time has only second precision. A tie may be the next turn.
    if turn.status != "inProgress"
        || turn.started_at <= 0
        || turn.started_at >= sent_ms / 1000
        || turn.id.is_empty()
    {
        return Some("No matching active turn. Nothing interrupted.");
    }
    call(
        &mut socket,
        3,
        "turn/interrupt",
        json!({"threadId":thread,"turnId":turn.id}),
    )
    .await?;
    let next = latest(&mut socket, 4, thread).await?;
    Some(if next.id == turn.id && next.status == "interrupted" {
        "Turn interrupted."
    } else {
        "Interrupt sent. Check !status for the current state."
    })
}
