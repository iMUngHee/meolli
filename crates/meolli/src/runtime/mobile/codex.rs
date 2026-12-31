//! Interrupt one known turn through the local Codex App Server. No prompt or history is needed.

use std::path::PathBuf;

use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::net::UnixStream;
use tokio_tungstenite::{WebSocketStream, client_async, tungstenite::Message};

use super::{StopOutcome, Wait};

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

#[derive(Deserialize)]
struct Read {
    thread: Thread,
}

#[derive(Deserialize)]
struct Thread {
    status: Status,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Status {
    #[serde(default)]
    active_flags: Vec<String>,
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

async fn connect(path: &std::path::Path) -> Option<Socket> {
    let stream = UnixStream::connect(path).await.ok()?;
    let (mut socket, _) = client_async("ws://localhost/", stream).await.ok()?;
    let info = json!({"name":"meolli","title":"meolli","version":env!("CARGO_PKG_VERSION")});
    call(&mut socket, 1, "initialize", json!({"clientInfo":info})).await?;
    socket
        .send(Message::text(r#"{"method":"initialized"}"#))
        .await
        .ok()?;
    Some(socket)
}

pub(super) async fn starts(
    path: &std::path::Path,
    threads: &[&str],
) -> Option<std::collections::HashMap<String, i64>> {
    let mut socket = connect(path).await?;
    let mut times = std::collections::HashMap::new();
    for (i, thread) in threads.iter().enumerate() {
        if let Some(turn) = latest(&mut socket, u8::try_from(i + 2).ok()?, thread).await
            && turn.status == "inProgress"
            && turn.started_at > 0
        {
            times.insert((*thread).to_owned(), turn.started_at);
        }
    }
    let _closed = socket.close(None).await;
    Some(times)
}

/// Those of the threads whose turn stands still until a person acts.
pub(super) async fn waiting(
    path: &std::path::Path,
    threads: &[&str],
) -> Option<Vec<(String, Wait)>> {
    let mut socket = connect(path).await?;
    let mut waiting = vec![];
    for (i, thread) in threads.iter().enumerate() {
        let id = u8::try_from(i + 2).ok()?;
        let read = call(&mut socket, id, "thread/read", json!({"threadId":thread})).await?;
        let Read { thread: found } = serde_json::from_value(read).ok()?;
        let has = |flag: &str| found.status.active_flags.iter().any(|f| f == flag);
        let wait = if has("waitingOnApproval") {
            Wait::Permission
        } else if has("waitingOnUserInput") {
            Wait::Answer
        } else {
            continue;
        };
        waiting.push(((*thread).to_owned(), wait));
    }
    let _closed = socket.close(None).await;
    Some(waiting)
}

pub(super) async fn interrupt(path: PathBuf, thread: &str, sent_ms: i64) -> Option<StopOutcome> {
    let mut socket = connect(&path).await?;
    let turn = latest(&mut socket, 2, thread).await?;
    // The start time has only second precision. A tie may be the next turn.
    if turn.status != "inProgress"
        || turn.started_at <= 0
        || turn.started_at >= sent_ms / 1000
        || turn.id.is_empty()
    {
        return Some(StopOutcome::NoMatch);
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
        StopOutcome::Interrupted
    } else {
        StopOutcome::Sent
    })
}
