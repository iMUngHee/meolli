//! The link against a Worker played by the test on loopback.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use ed25519_dalek::{Signature, VerifyingKey};
use futures_util::{SinkExt, StreamExt};
use meolli_web::{
    ClientId, Command, Event, Identity, InputValue, LinkConfig, LinkError, PageFrame, Refusal,
    Views,
};
use serde_json::{Value, json};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tokio::time::timeout;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{WebSocketStream, accept_async};

const SOON: Duration = Duration::from_secs(5);
const CHALLENGE: &str = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";

struct Worker {
    listener: TcpListener,
    public: VerifyingKey,
    commands: mpsc::Sender<Command>,
    events: mpsc::Receiver<Event>,
    link: JoinHandle<Result<(), LinkError>>,
}

impl Worker {
    async fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("a port");
        let address = listener.local_addr().expect("an address");
        let identity = Identity::generate().expect("randomness");
        let public = URL_SAFE_NO_PAD
            .decode(identity.public())
            .expect("base64")
            .try_into()
            .expect("32 bytes");
        let config = LinkConfig::loopback(&format!("ws://{address}"), identity).expect("loopback");
        let (commands, outgoing) = mpsc::channel(8);
        let (incoming, events) = mpsc::channel(8);
        Self {
            listener,
            public: VerifyingKey::from_bytes(&public).expect("a public key"),
            commands,
            events,
            link: tokio::spawn(meolli_web::run(Arc::new(config), outgoing, incoming)),
        }
    }

    async fn accept(&self) -> Socket {
        let (stream, _) = timeout(SOON, self.listener.accept())
            .await
            .expect("a connection")
            .expect("accepted");
        Socket(accept_async(stream).await.expect("a WebSocket"))
    }

    async fn linked(&mut self) -> Socket {
        let mut socket = self.accept().await;
        socket.send(&json!({"challenge": CHALLENGE})).await;
        socket.receive().await;
        socket.send(&json!({"linked": {}})).await;
        assert_eq!(self.event().await, Event::Linked);
        socket
    }

    async fn event(&mut self) -> Event {
        timeout(SOON, self.events.recv())
            .await
            .expect("an event in time")
            .expect("the link runs")
    }
}

struct Socket(WebSocketStream<TcpStream>);

impl Socket {
    async fn send(&mut self, frame: &Value) {
        self.0
            .send(Message::Text(frame.to_string().into()))
            .await
            .expect("sent");
    }

    async fn receive(&mut self) -> Value {
        let message = timeout(SOON, self.0.next())
            .await
            .expect("a frame in time")
            .expect("an open connection")
            .expect("a frame");
        serde_json::from_str(message.to_text().expect("text")).expect("JSON")
    }

    async fn closed(&mut self) {
        while let Some(Ok(message)) = timeout(SOON, self.0.next()).await.expect("in time") {
            assert!(message.is_close(), "{message}");
        }
    }
}

#[tokio::test]
async fn the_link_proves_who_it_is_for_this_host_and_challenge_only() {
    let mut worker = Worker::start().await;
    let host = worker.listener.local_addr().expect("an address");
    let mut socket = worker.accept().await;
    socket.send(&json!({"challenge": CHALLENGE})).await;
    let proof = socket.receive().await;
    let proof = proof["proof"].as_str().expect("a proof");
    let signature =
        Signature::from_slice(&URL_SAFE_NO_PAD.decode(proof).expect("base64")).expect("64 bytes");
    let signed = format!("meolli web link 1\n{host}\n{CHALLENGE}");
    worker
        .public
        .verify_strict(signed.as_bytes(), &signature)
        .expect("signed by this identity");
    socket.send(&json!({"linked": {}})).await;
    assert_eq!(worker.event().await, Event::Linked);
}

#[tokio::test]
async fn a_challenge_that_is_not_random_bytes_is_not_signed() {
    let worker = Worker::start().await;
    for challenge in ["", "short", &format!("{CHALLENGE}\nmore"), &"A".repeat(500)] {
        let mut socket = worker.accept().await;
        socket.send(&json!({"challenge": challenge})).await;
        socket.closed().await;
    }
}

#[tokio::test]
async fn nothing_is_told_before_the_worker_accepts_the_proof() {
    let mut worker = Worker::start().await;
    let mut socket = worker.accept().await;
    socket.send(&json!({"challenge": CHALLENGE})).await;
    socket.receive().await;
    socket
        .send(&json!({"enter": {"client": 1, "ticket": "x", "needsApp": true}}))
        .await;
    socket.closed().await;
    worker.events.try_recv().expect_err("nothing was told");
}

#[tokio::test]
async fn browsers_come_speak_and_leave() {
    let mut worker = Worker::start().await;
    let mut socket = worker.linked().await;
    socket
        .send(&json!({"enter": {"client": 7, "ticket": "abc", "needsApp": true}}))
        .await;
    socket
        .send(&json!({"from": {"client": 7, "frame": {"draft": {"text": "고쳐 줘"}}}}))
        .await;
    socket
        .send(&json!({"from": {"client": 7, "frame": {"input": {
            "name": "place", "values": {"row": 8, "mode": "fast"}, "state": 3}}}}))
        .await;
    socket.send(&json!({"left": {"client": 7}})).await;
    let entered = worker.event().await;
    let Event::Enter {
        client,
        ticket,
        needs_app: true,
    } = entered
    else {
        panic!("{entered:?}");
    };
    assert_eq!(client, ClientId::new(1, 7));
    assert_eq!(ticket, "abc");
    assert_eq!(
        worker.event().await,
        Event::From {
            client: ClientId::new(1, 7),
            frame: PageFrame::Draft {
                text: "고쳐 줘".to_owned()
            },
        }
    );
    assert_eq!(
        worker.event().await,
        Event::From {
            client: ClientId::new(1, 7),
            frame: PageFrame::Input {
                name: "place".to_owned(),
                values: BTreeMap::from([
                    ("row".to_owned(), InputValue::Integer(8)),
                    ("mode".to_owned(), InputValue::Choice("fast".to_owned())),
                ]),
                state: 3,
            },
        }
    );
    assert_eq!(
        worker.event().await,
        Event::Left {
            client: ClientId::new(1, 7)
        }
    );
}

#[tokio::test]
async fn frames_a_page_may_not_send_are_dropped_and_the_link_stays() {
    let mut worker = Worker::start().await;
    let mut socket = worker.linked().await;
    for frame in [
        json!({"from": {"client": 1, "frame": {"action": {"name": "run"}}}}),
        json!({"from": {"client": 1, "frame": {"draft": {"text": "a", "confirmed": true}}}}),
        json!({"from": {"client": 1, "frame": {"input": {"name": "p", "values": {"r": 1.5}, "state": 0}}}}),
        json!({"from": {"client": 1, "frame": {"input": {"name": "p", "values": {"r": true}, "state": 0}}}}),
        json!({"enter": {"client": 1, "ticket": "x"}}),
        json!({"from": {"client": 1, "frame": {"input": {"name": "p", "values": {"r": {"x": 1}}, "state": 0}}}}),
        json!({"deliver": {"session": "other", "text": "a"}}),
        json!(["from"]),
        json!({"left": {"client": 1}}),
    ] {
        socket.send(&frame).await;
    }
    assert_eq!(
        worker.event().await,
        Event::Left {
            client: ClientId::new(1, 1)
        }
    );
}

#[tokio::test]
async fn commands_reach_the_worker() {
    let mut worker = Worker::start().await;
    let mut socket = worker.linked().await;
    for command in [
        Command::Admit {
            client: ClientId::new(1, 1),
            app: Some("<p>".to_owned()),
            frame: json!({"title": "t"}),
        },
        Command::To {
            client: ClientId::new(1, 1),
            frame: json!({"latest": 5}),
        },
        Command::Refuse {
            client: ClientId::new(1, 2),
            reason: Refusal::UnknownLink,
        },
        Command::Close {
            client: ClientId::new(1, 1),
            reason: Refusal::Ended,
        },
    ] {
        worker.commands.send(command).await.expect("the link runs");
    }
    assert_eq!(
        socket.receive().await,
        json!({"admit": {"client": 1, "app": "<p>", "frame": {"title": "t"}}})
    );
    assert_eq!(
        socket.receive().await,
        json!({"to": {"client": 1, "frame": {"latest": 5}}})
    );
    assert_eq!(
        socket.receive().await,
        json!({"refuse": {"client": 2, "reason": "unknownLink"}})
    );
    assert_eq!(
        socket.receive().await,
        json!({"close": {"client": 1, "reason": "ended"}})
    );
}

#[tokio::test]
async fn an_answer_to_an_earlier_link_reaches_nobody_on_the_next_one() {
    let mut worker = Worker::start().await;
    let socket = worker.linked().await;
    drop(socket);
    assert_eq!(worker.event().await, Event::Lost);
    let mut socket = worker.linked().await;
    // A Worker that started again gives the same number to someone else.
    for (link, text) in [(1, "old"), (2, "new")] {
        worker
            .commands
            .send(Command::To {
                client: ClientId::new(link, 1),
                frame: json!(text),
            })
            .await
            .expect("the link runs");
    }
    assert_eq!(
        socket.receive().await,
        json!({"to": {"client": 1, "frame": "new"}})
    );
}

#[tokio::test]
async fn a_worker_that_says_too_much_is_cut_off_and_holds_nobody_up() {
    let mut worker = Worker::start().await;
    let mut socket = worker.linked().await;
    for client in 0..500 {
        let left = Message::Text(json!({"left": {"client": client}}).to_string().into());
        if socket.0.send(left).await.is_err() {
            break;
        }
    }
    // Nobody reads the events, as while the other side waits to send.
    for _ in 0..200 {
        let command = Command::To {
            client: ClientId::new(1, 1),
            frame: json!({}),
        };
        timeout(SOON, worker.commands.send(command))
            .await
            .expect("commands are taken")
            .expect("the link runs");
    }
    drop(worker.commands);
    let result = timeout(SOON, worker.link).await.expect("in time");
    assert_eq!(result.expect("no panic"), Ok(()));
}

#[tokio::test]
async fn an_oversized_frame_ends_the_connection() {
    let mut worker = Worker::start().await;
    let mut socket = worker.linked().await;
    socket
        .send(&json!({"from": {"client": 1, "frame": {"draft": {"text": "a".repeat(100_000)}}}}))
        .await;
    assert_eq!(worker.event().await, Event::Lost);
}

#[tokio::test]
async fn the_link_ends_with_its_commands_and_sends_the_last_one() {
    let mut worker = Worker::start().await;
    let mut socket = worker.linked().await;
    let last = Command::Close {
        client: ClientId::new(1, 1),
        reason: Refusal::Ended,
    };
    worker.commands.send(last).await.expect("the link runs");
    drop(worker.commands);
    assert_eq!(
        socket.receive().await,
        json!({"close": {"client": 1, "reason": "ended"}})
    );
    socket.closed().await;
    let result = timeout(SOON, worker.link).await.expect("in time");
    assert_eq!(result.expect("no panic"), Ok(()));
}

#[tokio::test]
async fn the_link_ends_while_it_has_no_connection() {
    let worker = Worker::start().await;
    drop(worker.listener);
    drop(worker.commands);
    let result = timeout(SOON, worker.link).await.expect("in time");
    assert_eq!(result.expect("no panic"), Ok(()));
}

#[test]
fn a_page_address_carries_its_link_only_in_the_fragment() {
    let identity = || Identity::generate().expect("randomness");
    let mut views = Views::default();
    let opened = views
        .open("오목 1", SystemTime::UNIX_EPOCH)
        .expect("randomness");
    let config = LinkConfig::new("web.example.workers.dev", identity()).expect("a host name");
    let page = config.page(&opened);
    assert_eq!(
        page.strip_prefix("https://web.example.workers.dev/%EC%98%A4%EB%AA%A9-1#"),
        Some(opened.link.as_str())
    );
}

#[test]
fn a_page_address_fits_into_a_discord_button() {
    let label = "a".repeat(63);
    let host = format!("{label}.{label}.{label}.{}", "a".repeat(61));
    let identity = Identity::generate().expect("randomness");
    let config = LinkConfig::new(&host, identity).expect("the longest host name");
    for letter in ["a", "가", "𠀀"] {
        let mut views = Views::default();
        let mut open = || {
            views
                .open(&letter.repeat(100), SystemTime::UNIX_EPOCH)
                .expect("randomness")
        };
        let (first, second) = (open(), open());
        assert_ne!(first.name, second.name);
        // The highest number there can be takes 20 digits, 19 more than this one.
        let length = config.page(&second).len() + 19;
        assert!(length <= 512, "{letter}: {length}");
    }
}

#[test]
fn only_a_tls_host_is_taken_as_an_address() {
    let identity = || Identity::generate().expect("randomness");
    for host in [
        "",
        "http://a.workers.dev",
        "a.workers.dev/x",
        "a.workers.dev:80",
        "u@a.workers.dev",
        "a.workers.dev?x",
        "127.0.0.1",
        "localhost",
    ] {
        assert_eq!(
            LinkConfig::new(host, identity()).err(),
            Some(LinkError::InvalidHost),
            "{host:?}"
        );
    }
    LinkConfig::new("web.example.workers.dev", identity()).expect("a host name");
    assert_eq!(
        LinkConfig::loopback("ws://192.0.2.1:80", identity()).err(),
        Some(LinkError::InvalidHost)
    );
}

#[test]
fn an_identity_is_kept_as_text_and_never_printed() {
    let identity = Identity::generate().expect("randomness");
    let text = identity.to_text();
    let again = Identity::from_text(&format!("{}\n", text.as_str())).expect("its own text");
    assert_eq!(again.public(), identity.public());
    assert!(!format!("{identity:?}").contains(text.as_str()));
    assert_eq!(
        Identity::from_text("abc").err(),
        Some(LinkError::InvalidIdentity)
    );
}
