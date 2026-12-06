use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use meolli_discord::gateway::{
    self, Dispatch, Event, GatewayConfig, GatewayError, ResumeCheckpoint, Work,
};
use serde_json::{Value, json};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, oneshot, watch};
use tokio::task::JoinHandle;
use tokio::time::timeout;
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;
use tokio_tungstenite::tungstenite::{Message, protocol::CloseFrame};
use tokio_tungstenite::{WebSocketStream, accept_hdr_async};

const TIMEOUT: Duration = Duration::from_secs(4);
const QUIET: Duration = Duration::from_millis(375);

type Peer = WebSocketStream<TcpStream>;

struct Driver {
    work: mpsc::Receiver<Work>,
    committed: watch::Sender<Option<ResumeCheckpoint>>,
    stop: oneshot::Sender<()>,
    task: JoinHandle<Result<(), GatewayError>>,
}

impl Driver {
    fn start(listener: &TcpListener, initial: Option<ResumeCheckpoint>, capacity: usize) -> Self {
        let config = GatewayConfig::loopback(&address(listener), "local-bot-token").unwrap();
        let (work_tx, work) = mpsc::channel(capacity);
        let (committed, checkpoint) = watch::channel(initial);
        let (stop, shutdown) = oneshot::channel();
        let task = tokio::spawn(gateway::run(config, work_tx, checkpoint, shutdown));
        Self {
            work,
            committed,
            stop,
            task,
        }
    }

    async fn receive(&mut self) -> Work {
        timeout(TIMEOUT, self.work.recv()).await.unwrap().unwrap()
    }

    async fn dispatch(&mut self, seq: u64) -> Box<Dispatch> {
        let Work::Dispatch(dispatch) = self.receive().await else {
            panic!("expected Gateway dispatch {seq}");
        };
        assert_eq!(dispatch.checkpoint.seq, seq);
        dispatch
    }

    async fn stop(self) {
        self.stop.send(()).unwrap();
        assert_eq!(timeout(TIMEOUT, self.task).await.unwrap().unwrap(), Ok(()));
    }
}

async fn listen() -> TcpListener {
    TcpListener::bind("127.0.0.1:0").await.unwrap()
}

fn address(listener: &TcpListener) -> String {
    format!("ws://{}/gateway", listener.local_addr().unwrap())
}

fn checkpoint(listener: &TcpListener, session: &str, seq: u64) -> ResumeCheckpoint {
    ResumeCheckpoint {
        session_id: session.to_owned(),
        resume_url: address(listener),
        bot_user_id: "100".parse().unwrap(),
        seq,
    }
}

async fn accept(listener: &TcpListener) -> Peer {
    let (tcp, _) = timeout(TIMEOUT, listener.accept()).await.unwrap().unwrap();
    timeout(
        TIMEOUT,
        accept_hdr_async(
            tcp,
            |request: &tokio_tungstenite::tungstenite::handshake::server::Request, response| {
                assert_eq!(request.uri().path(), "/gateway");
                assert_eq!(request.uri().query(), Some("v=10&encoding=json"));
                Ok(response)
            },
        ),
    )
    .await
    .unwrap()
    .unwrap()
}

async fn send(peer: &mut Peer, frame: Value) {
    peer.send(Message::Text(frame.to_string().into()))
        .await
        .unwrap();
}

async fn receive(peer: &mut Peer) -> Value {
    let Some(Ok(Message::Text(text))) = timeout(TIMEOUT, peer.next()).await.unwrap() else {
        panic!("expected a Gateway text payload");
    };
    serde_json::from_str(text.as_str()).unwrap()
}

async fn hello(peer: &mut Peer, milliseconds: u64, expected_opcode: u8) -> Value {
    send(
        peer,
        json!({"op":10,"d":{"heartbeat_interval":milliseconds}}),
    )
    .await;
    let packet = receive(peer).await;
    assert_eq!(packet["op"], expected_opcode);
    assert_eq!(packet["d"]["token"], "local-bot-token");
    packet
}

async fn ready(peer: &mut Peer, listener: &TcpListener, session: &str, seq: u64) {
    send(
        peer,
        json!({"op":0,"t":"READY","s":seq,"d":{
            "session_id":session,"resume_gateway_url":address(listener),"user":{"id":"100"}
        }}),
    )
    .await;
}

async fn unrecognized(peer: &mut Peer, seq: u64) {
    send(
        peer,
        json!({"op":0,"t":"UNUSED","s":seq,"d":{"private":"never logged"}}),
    )
    .await;
}

async fn quiet(listener: &TcpListener) {
    timeout(QUIET, listener.accept())
        .await
        .expect_err("Gateway should wait before opening another socket");
}

async fn disconnected(peer: &mut Peer) {
    timeout(TIMEOUT, async {
        while let Some(Ok(message)) = peer.next().await {
            if let Message::Close(frame) = message {
                assert!(frame.is_none_or(|frame| !matches!(
                    frame.code,
                    CloseCode::Normal | CloseCode::Away
                )));
                break;
            }
        }
    })
    .await
    .expect("Gateway socket should close");
}

#[tokio::test]
async fn waits_for_the_ready_commit_and_replays_uncommitted_dispatch() {
    let listener = listen().await;
    let resume_listener = listen().await;
    let mut driver = Driver::start(&listener, None, 4);
    let Work::PrepareIdentify(request) = driver.receive().await else {
        panic!("expected initial Identify permission request");
    };
    assert_eq!(request.invalidate, None);
    request.permit.send(true).unwrap();
    let mut first = accept(&listener).await;
    assert_eq!(hello(&mut first, 30_000, 2).await["d"]["intents"], 37_377);
    ready(&mut first, &resume_listener, "new-session", 41).await;
    let first_ready = driver.dispatch(41).await;
    assert!(matches!(first_ready.event, Event::Ready));
    unrecognized(&mut first, 42).await;
    assert!(matches!(driver.dispatch(42).await.event, Event::Ignored));

    send(&mut first, json!({"op":7})).await;
    disconnected(&mut first).await;
    driver
        .committed
        .send(Some(checkpoint(&resume_listener, "different", 99)))
        .unwrap();
    quiet(&resume_listener).await;

    driver.committed.send(Some(first_ready.checkpoint)).unwrap();
    let mut resumed = accept(&resume_listener).await;
    let auth = hello(&mut resumed, 30_000, 6).await;
    assert_eq!(auth["d"]["session_id"], "new-session");
    assert_eq!(auth["d"]["seq"], 41);
    unrecognized(&mut resumed, 42).await;
    send(&mut resumed, json!({"op":0,"t":"RESUMED","s":43,"d":{}})).await;
    assert!(matches!(driver.dispatch(42).await.event, Event::Ignored));
    assert!(matches!(driver.dispatch(43).await.event, Event::Resumed));
    driver.stop().await;
}

#[tokio::test]
async fn tracks_received_sequence_for_immediate_heartbeats_while_consumer_waits() {
    let listener = listen().await;
    let state = checkpoint(&listener, "known", 41);
    let driver = Driver::start(&listener, Some(state), 4);
    let mut first = accept(&listener).await;
    assert_eq!(hello(&mut first, 750, 6).await["d"]["seq"], 41);
    assert_eq!(receive(&mut first).await, json!({"op":1,"d":41}));
    send(&mut first, json!({"op":11})).await;
    unrecognized(&mut first, 42).await;
    send(&mut first, json!({"op":1})).await;
    let echo = timeout(Duration::from_millis(350), receive(&mut first))
        .await
        .expect("server-requested heartbeat should arrive before the next interval");
    assert_eq!(echo, json!({"op":1,"d":42}));
    send(&mut first, json!({"op":11})).await;
    driver.stop().await;
}

#[tokio::test]
async fn emits_typed_messages_and_interactions_with_redacted_debug_output() {
    let listener = listen().await;
    let mut driver = Driver::start(&listener, Some(checkpoint(&listener, "known", 40)), 4);
    let mut peer = accept(&listener).await;
    hello(&mut peer, 30_000, 6).await;
    send(
        &mut peer,
        json!({"op":0,"t":"MESSAGE_CREATE","s":41,"d":{
            "id":"101","channel_id":"102","guild_id":"103","content":"private message",
            "author":{"id":"104"},"attachments":[{
                "id":"105","filename":"private.png","size":42,
                "url":"https://cdn.discordapp.com/private.png?signature=private"
            }]
        }}),
    )
    .await;
    let message = driver.dispatch(41).await;
    let Event::MessageCreate(message) = message.event else {
        panic!("expected a typed message");
    };
    assert_eq!(message.author.id.to_string(), "104");
    assert_eq!(message.content, "private message");
    assert_eq!(message.attachments[0].filename, "private.png");
    assert_eq!(
        format!("{message:?}"),
        "MessageCreate { id: Snowflake(101), channel_id: Snowflake(102), .. }",
    );

    send(
        &mut peer,
        json!({"op":0,"t":"INTERACTION_CREATE","s":42,"d":{
            "id":"106","application_id":"100","type":3,"token":"private-component-token",
            "channel_id":"102","member":{"user":{"id":"104"}},
            "message":{"id":"101"},"data":{"custom_id":"component"}
        }}),
    )
    .await;
    let interaction = driver.dispatch(42).await;
    let Event::InteractionCreate(interaction) = interaction.event else {
        panic!("expected a typed interaction");
    };
    assert_eq!(interaction.token, "private-component-token");
    assert_eq!(interaction.data.as_ref().unwrap()["custom_id"], "component");
    assert_eq!(
        format!("{interaction:?}"),
        "InteractionCreate { id: Snowflake(106), kind: 3, .. }",
    );
    driver.stop().await;
}

#[tokio::test]
async fn acknowledges_periodic_heartbeats_then_reconnects_on_a_missing_ack() {
    let listener = listen().await;
    let driver = Driver::start(&listener, Some(checkpoint(&listener, "known", 41)), 4);
    let mut first = accept(&listener).await;
    hello(&mut first, 300, 6).await;
    assert_eq!(receive(&mut first).await, json!({"op":1,"d":41}));
    send(&mut first, json!({"op":11})).await;

    assert_eq!(receive(&mut first).await, json!({"op":1,"d":41}));
    disconnected(&mut first).await;
    let mut resumed = accept(&listener).await;
    assert_eq!(hello(&mut resumed, 30_000, 6).await["d"]["seq"], 41);
    driver.stop().await;
}

#[tokio::test]
async fn full_queue_waits_for_capacity_and_replays_from_the_durable_checkpoint() {
    let listener = listen().await;
    let mut driver = Driver::start(&listener, Some(checkpoint(&listener, "known", 41)), 1);
    let mut first = accept(&listener).await;
    hello(&mut first, 30_000, 6).await;
    unrecognized(&mut first, 42).await;
    unrecognized(&mut first, 43).await;
    disconnected(&mut first).await;
    quiet(&listener).await;

    assert!(matches!(driver.dispatch(42).await.event, Event::Ignored));
    let mut resumed = accept(&listener).await;
    assert_eq!(hello(&mut resumed, 30_000, 6).await["d"]["seq"], 41);
    unrecognized(&mut resumed, 42).await;
    driver.dispatch(42).await;
    unrecognized(&mut resumed, 43).await;
    driver.dispatch(43).await;
    driver.stop().await;
}

async fn replacement_session(failure: Message) {
    let listener = listen().await;
    let mut driver = Driver::start(&listener, Some(checkpoint(&listener, "expired", 41)), 4);
    let mut peer = accept(&listener).await;
    hello(&mut peer, 30_000, 6).await;
    peer.send(failure).await.unwrap();
    let Work::PrepareIdentify(request) = driver.receive().await else {
        panic!("expected checkpoint invalidation and Identify permission request");
    };
    assert_eq!(request.invalidate.as_deref(), Some("expired"));
    quiet(&listener).await;
    driver.committed.send(None).unwrap();
    request.permit.send(true).unwrap();

    let mut fresh = accept(&listener).await;
    hello(&mut fresh, 30_000, 2).await;
    ready(&mut fresh, &listener, "replacement", 1).await;
    let first = driver.dispatch(1).await;
    assert_eq!(first.checkpoint.session_id, "replacement");
    assert!(matches!(first.event, Event::Ready));
    driver.stop().await;
}

fn close(code: u16) -> Message {
    Message::Close(Some(CloseFrame {
        code: code.into(),
        reason: "private remote reason".into(),
    }))
}

#[tokio::test]
async fn invalid_session_and_stale_sequence_require_invalidation_before_identify() {
    replacement_session(Message::Text(json!({"op":9,"d":false}).to_string().into())).await;
    replacement_session(close(4007)).await;
    replacement_session(close(4009)).await;
}

#[tokio::test]
async fn refused_budget_never_opens_a_socket() {
    let listener = listen().await;
    let mut driver = Driver::start(&listener, None, 1);
    let Work::PrepareIdentify(request) = driver.receive().await else {
        panic!("expected Identify budget request");
    };
    request.permit.send(false).unwrap();
    assert_eq!(
        timeout(TIMEOUT, driver.task).await.unwrap().unwrap(),
        Err(GatewayError::IdentifyRefused)
    );
    quiet(&listener).await;
}

#[tokio::test]
async fn unexpected_ready_does_not_emit_a_replacement_session() {
    let listener = listen().await;
    let mut driver = Driver::start(&listener, Some(checkpoint(&listener, "known", 41)), 4);
    let mut peer = accept(&listener).await;
    hello(&mut peer, 30_000, 6).await;
    ready(&mut peer, &listener, "unexpected-replacement", 1).await;
    assert_eq!(
        timeout(TIMEOUT, driver.task).await.unwrap().unwrap(),
        Err(GatewayError::InvalidResponse),
    );
    assert!(matches!(
        driver.work.try_recv(),
        Err(mpsc::error::TryRecvError::Disconnected),
    ));
    quiet(&listener).await;
}

#[tokio::test]
async fn reports_fatal_close_as_only_a_numeric_code() {
    let listener = listen().await;
    let driver = Driver::start(&listener, Some(checkpoint(&listener, "known", 41)), 4);
    let mut peer = accept(&listener).await;
    peer.send(close(4014)).await.unwrap();
    let error = timeout(TIMEOUT, driver.task)
        .await
        .unwrap()
        .unwrap()
        .unwrap_err();
    assert_eq!(error, GatewayError::FatalClose(4014));
    assert_eq!(
        error.to_string(),
        "Discord Gateway closed with fatal code 4014"
    );
    quiet(&listener).await;
}

#[test]
fn validates_gateway_hosts_and_redacts_the_bot_token() {
    let trusted =
        GatewayConfig::new("wss://gateway-us-east1-b.discord.gg", "local-bot-token").unwrap();
    assert_eq!(
        format!("{trusted:?}"),
        "GatewayConfig { loopback: false, .. }"
    );
    for address in [
        "ws://gateway.discord.gg",
        "wss://example.com",
        "wss://gateway.discord.gg.example.com",
        "wss://gateway.discord.gg@127.0.0.1",
        "wss://gateway.discord.gg:8443",
        "ws://127.0.0.1:9000",
    ] {
        assert!(matches!(
            GatewayConfig::new(address, "local-bot-token"),
            Err(GatewayError::InvalidUrl)
        ));
    }
    assert!(matches!(
        GatewayConfig::loopback("ws://192.0.2.1", "local-bot-token"),
        Err(GatewayError::InvalidUrl)
    ));
}
