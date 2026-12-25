//! Web views against a Worker that the test plays.

use futures_util::{SinkExt as _, StreamExt as _};
use tokio::net::{TcpListener, TcpStream};
use tokio::runtime::Runtime;
use tokio::time::timeout;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{WebSocketStream, accept_async};

use super::*;
use crate::files::Files;
use crate::streams::Streams;

const APP: &str = "<!doctype html><p>board</p>";

struct Worker {
    runtime: Runtime,
    listener: TcpListener,
}

/// The Worker's end of a link that has proved itself.
struct Linked<'a> {
    runtime: &'a Runtime,
    socket: WebSocketStream<TcpStream>,
}

impl Worker {
    fn listen(harness: &mut Harness) -> Self {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let listener = runtime.block_on(TcpListener::bind("127.0.0.1:0")).unwrap();
        let address = format!("ws://{}", listener.local_addr().unwrap());
        let identity = Identity::generate().unwrap().to_text();
        harness.web = Some((address, identity.as_str().to_owned()));
        Self { runtime, listener }
    }

    fn accept(&self) -> Linked<'_> {
        let socket = self.runtime.block_on(async {
            let (stream, _) = timeout(PATIENCE, self.listener.accept())
                .await
                .expect("a link in time")
                .unwrap();
            accept_async(stream).await.unwrap()
        });
        let mut linked = Linked {
            runtime: &self.runtime,
            socket,
        };
        linked.send(&json!({"challenge": "A".repeat(43)}));
        assert!(linked.next()["proof"].is_string());
        linked.send(&json!({"linked": {}}));
        linked
    }

    /// Nobody connects for a moment.
    fn is_quiet(&self) -> bool {
        let moment = Duration::from_millis(300);
        self.runtime
            .block_on(async { timeout(moment, self.listener.accept()).await })
            .is_err()
    }
}

impl Linked<'_> {
    fn send(&mut self, frame: &Value) {
        let message = Message::Text(frame.to_string().into());
        self.runtime.block_on(self.socket.send(message)).unwrap();
    }

    /// The next frame, or null once the connection is closed.
    fn next(&mut self) -> Value {
        self.runtime.block_on(async {
            loop {
                let message = timeout(PATIENCE, self.socket.next())
                    .await
                    .expect("a frame in time");
                match message {
                    Some(Ok(Message::Text(text))) => return serde_json::from_str(&text).unwrap(),
                    Some(Ok(Message::Ping(_) | Message::Pong(_))) => {}
                    _ => return Value::Null,
                }
            }
        })
    }

    fn enter(&mut self, client: u64, ticket: &str, needs_app: bool) -> Value {
        self.send(&json!({"enter": {"client": client, "ticket": ticket, "needsApp": needs_app}}));
        self.next()
    }

    /// Says something as the page of client 1.
    fn say(&mut self, frame: &Value) {
        self.send(&json!({"from": {"client": 1, "frame": frame}}));
    }

    fn place(&mut self, row: i64, state: &Value) {
        self.say(&json!({"input": {"name": "place", "values": {"row": row}, "state": state}}));
    }

    /// The next frame for client 1 of this kind.
    fn told(&mut self, kind: &str) -> Value {
        self.told_to(1, kind)
    }

    fn told_to(&mut self, client: u64, kind: &str) -> Value {
        loop {
            let frame = self.next();
            assert_ne!(frame, Value::Null, "the link closed before a {kind}");
            assert_eq!(frame["to"]["client"], client, "{frame}");
            if let Some(told) = frame["to"]["frame"].get(kind) {
                return told.clone();
            }
        }
    }
}

fn board(app: &str) -> String {
    let message = json!([{"version":"1.0","createSurface":{
        "surfaceId":"omok","catalogId":"urn:meolli:catalog:discord:v1",
        "dataModel":{"board":[],"answered":0},
        "components":[
            {"id":"root","component":"Message","children":["status","controls"]},
            {"id":"status","component":"TextDisplay","content":"omok is open"},
            {"id":"controls","component":"ActionRow","children":["view"]},
            {"id":"open","component":"Button","label":"Play"},
            {"id":"view","component":"WebView","title":"Omok","trigger":"open","app":app,
                "data":{"@path":"/board"},"answered":{"@path":"/answered"},"stream":"moves",
                "inputs":[{"name":"place","values":{"row":{"min":1,"max":15}}},
                    {"name":"fix","confirm":true}]}]}}]);
    format!("<a2ui-json>{message}</a2ui-json>")
}

fn change(path: &str, value: &Value) -> String {
    let message = json!([{"version":"1.0","updateDataModel":{
        "surfaceId":"omok","path":path,"value":value}}]);
    format!("<a2ui-json>{message}</a2ui-json>")
}

fn delete() -> String {
    let message = json!([{"version":"1.0","deleteSurface":{"surfaceId":"omok"}}]);
    format!("<a2ui-json>{message}</a2ui-json>")
}

impl Harness {
    /// Mails a surface with a web view and returns its message.
    fn board(&self) -> u64 {
        self.board_in(HOME, "home")
    }

    fn board_in(&self, place: u64, address: &str) -> u64 {
        let file = self.path("omok.html");
        std::fs::write(&file, APP).unwrap();
        let files = Files::beside(&self.path("discord.sqlite"));
        let seq = self.mail(AGENT, address, &board(&files.attach(&file).unwrap()));
        self.delivered(seq);
        self.find(place, "omok is open").unwrap()
    }

    /// Presses a button and returns the service's answer.
    fn press(&self, person: u64, message: u64, control: &str) -> Value {
        self.press_in(HOME, person, message, control)
    }

    fn press_in(&self, place: u64, person: u64, message: u64, control: &str) -> Value {
        let pressed = self.world.click_as(person, place, message, control);
        self.until("the press is answered", || {
            self.world.callback(pressed).is_some()
        });
        self.world.callback(pressed).unwrap().body
    }

    /// Opens the view and returns the ticket of its link.
    fn ticket(&self, message: u64) -> String {
        self.ticket_in(HOME, message)
    }

    fn ticket_in(&self, place: u64, message: u64) -> String {
        let control = self.control_in(place, message);
        let answer = self.press_in(place, PERSON, message, &control);
        assert_eq!(answer["data"]["flags"], 64, "only the presser sees it");
        let url = &answer["data"]["components"][0]["components"][0]["url"];
        let (_, named) = url.as_str().unwrap().split_once("/omok").unwrap();
        let (_, ticket) = named.split_once('#').unwrap();
        ticket.to_owned()
    }

    fn mails(&self, text: &str) -> usize {
        let inbox = self.inbox();
        let bodies = inbox.iter().map(|mail| mail["body"].as_str().unwrap());
        bodies.filter(|body| body.contains(text)).count()
    }
}

fn served() -> (Harness, Worker) {
    let mut harness = Harness::new();
    let worker = Worker::listen(&mut harness);
    harness.people = vec![PERSON, OTHER];
    harness.start();
    harness.settle();
    (harness, worker)
}

#[test]
fn a_view_shows_the_app_and_every_change_until_its_surface_ends() {
    let (harness, worker) = served();
    let message = harness.board();
    assert!(worker.is_quiet(), "nothing connects before the press");
    let ticket = harness.ticket(message);
    let mut link = worker.accept();
    assert_eq!(
        link.enter(9, "guess", true),
        json!({"refuse": {"client": 9, "reason": "unknownLink"}})
    );
    let admitted = link.enter(1, &ticket, true);
    let view = &admitted["admit"]["frame"]["view"];
    assert_eq!(admitted["admit"]["app"], APP);
    assert_eq!(view["title"], "Omok");
    assert_eq!(view["data"], json!([]));
    assert_eq!(view["waiting"], false);
    assert!(view["endsInMs"].as_u64().unwrap() <= 60 * 60 * 1000);
    assert_eq!(
        link.enter(2, &ticket, true)["refuse"]["reason"],
        "unknownLink",
        "the link works once"
    );
    harness.delivered(harness.mail(AGENT, "home", &change("/board", &json!([8]))));
    let changed = link.told("view");
    assert_eq!(changed["data"], json!([8]));
    assert!(changed["state"].as_u64() > view["state"].as_u64());

    let back = link.enter(3, view["pass"].as_str().unwrap(), false);
    assert_eq!(
        back,
        json!({"close": {"client": 1, "reason": "replaced"}}),
        "one browser at a time"
    );
    let back = link.next();
    assert_eq!(back["admit"]["client"], 3);
    assert_eq!(back["admit"].get("app"), None);
    assert_eq!(back["admit"]["frame"]["view"]["data"], json!([8]));

    harness.delivered(harness.mail(AGENT, "home", &delete()));
    assert_eq!(
        link.next(),
        json!({"close": {"client": 3, "reason": "ended"}})
    );
    assert_eq!(
        link.next(),
        Value::Null,
        "the connection ends with the view"
    );
    assert!(worker.is_quiet());
}

#[test]
fn a_view_ends_with_the_thread_it_was_opened_in() {
    let (harness, worker) = served();
    let thread = harness.conversation("a game");
    let message = harness.board_in(thread, &format!("c{thread}"));
    let ticket = harness.ticket_in(thread, message);
    let mut link = worker.accept();
    assert!(link.enter(1, &ticket, true)["admit"].is_object());
    harness.world.delete_thread(thread, true);
    assert_eq!(
        link.next(),
        json!({"close": {"client": 1, "reason": "ended"}})
    );
    assert_eq!(link.next(), Value::Null);
}

#[test]
fn an_input_reaches_the_session_at_once_and_the_next_one_waits_for_the_answer() {
    let (harness, worker) = served();
    let ticket = harness.ticket(harness.board());
    let mut link = worker.accept();
    let view = link.enter(1, &ticket, true)["admit"]["frame"]["view"].clone();
    link.place(16, &view["state"]);
    let refused = |reason: &str| json!({"what": "input", "reason": reason});
    assert_eq!(link.told("refused"), refused("undeclared"));
    link.place(8, &json!(99));
    assert_eq!(link.told("refused"), refused("outdated"));
    link.place(8, &view["state"]);
    assert_eq!(link.told("view")["waiting"], true);
    harness.until("the input arrives", || {
        harness.received("meolli web input 1")
    });
    link.place(9, &view["state"]);
    assert_eq!(link.told("refused"), refused("busy"));

    // Another change does not answer it.
    harness.delivered(harness.mail(AGENT, "home", &change("/board", &json!([8]))));
    assert_eq!(link.told("view")["waiting"], true);
    harness.delivered(harness.mail(AGENT, "home", &change("/answered", &json!(1))));
    let answered = link.told("view");
    assert_eq!(answered["waiting"], false);
    link.place(9, &answered["state"]);
    harness.until("the next input arrives", || {
        harness.received("meolli web input 2")
    });
    assert_eq!(harness.mails("meolli web input"), 2);
    harness.delivered(harness.mail(AGENT, "home", &change("/answered", &json!(2))));
    let answered = loop {
        let view = link.told("view");
        if view["waiting"] == false {
            break view;
        }
    };
    link.place(10, &answered["state"]);
    assert_eq!(link.told("refused"), refused("limit"));
    let mail = harness
        .inbox()
        .into_iter()
        .find(|mail| mail["body"].as_str().unwrap().contains("web input 2"))
        .unwrap();
    assert_eq!(mail["to"], AGENT);
    let body = mail["body"].as_str().unwrap();
    assert!(body.contains(r#""context":{"row":9}"#), "{body}");
    assert!(body.contains(r#""path":"/answered","value":2"#), "{body}");
    harness.until("the thread counts them", || {
        harness.shows(HOME, "Inputs from the web: 2, last: `place`")
    });
}

#[test]
fn views_of_two_surfaces_are_open_side_by_side() {
    let (harness, worker) = served();
    let thread = harness.conversation("another game");
    let there = format!("c{thread}");
    let ticket = harness.ticket(harness.board());
    let mut link = worker.accept();
    let first = link.enter(1, &ticket, true)["admit"]["frame"]["view"].clone();
    let message = harness.board_in(thread, &there);
    let ticket = harness.ticket_in(thread, message);
    let second = link.enter(2, &ticket, true)["admit"]["frame"]["view"].clone();

    harness.delivered(harness.mail(AGENT, &there, &change("/board", &json!([1]))));
    assert_eq!(link.told_to(2, "view")["data"], json!([1]));
    harness.delivered(harness.mail(AGENT, "home", &change("/board", &json!([2]))));
    assert_eq!(link.told_to(1, "view")["data"], json!([2]));

    harness.world.delete_thread(thread, true);
    assert_eq!(
        link.next(),
        json!({"close": {"client": 2, "reason": "ended"}})
    );
    let late = link.enter(4, second["pass"].as_str().unwrap(), false);
    assert_eq!(
        late["refuse"]["reason"], "ended",
        "a page hears that its view is over"
    );
    let back = link.enter(3, first["pass"].as_str().unwrap(), false);
    assert_eq!(back["close"]["client"], 1, "the link stays for the other");
    assert_eq!(link.next()["admit"]["client"], 3);
    harness.delivered(harness.mail(AGENT, "home", &delete()));
    assert_eq!(link.next()["close"]["client"], 3);
    assert_eq!(link.next(), Value::Null, "the last view takes it along");
    assert!(worker.is_quiet());
}

#[test]
fn a_draft_that_discord_is_slow_to_take_holds_up_no_other_view() {
    let (harness, worker) = served();
    let message = harness.board();
    let ticket = harness.ticket(message);
    let mut link = worker.accept();
    let view = link.enter(1, &ticket, true)["admit"]["frame"]["view"].clone();
    let other = harness.ticket(message);
    let posts = format!("/channels/{HOME}/messages");
    harness.world.clear_seen();
    harness
        .world
        .fault(Fault::slow("POST", &posts, Duration::from_secs(2)).times(1));
    link.say(&json!({"draft": {"text": "slow"}}));
    harness.until("Discord has the draft", || {
        harness.requests("POST", &posts) > 0
    });
    link.say(&json!({"input": {"name": "fix", "values": {}, "state": view["state"]}}));
    assert_eq!(
        link.told("refused"),
        json!({"what": "input", "reason": "busy"})
    );
    assert_eq!(link.enter(2, &other, true)["admit"]["client"], 2);
    assert_eq!(link.told_to(1, "view")["draft"]["state"], "waiting");

    harness
        .world
        .fault(Fault::refuse("POST", &posts, 403, 50_013).times(1));
    link.send(&json!({"from": {"client": 2, "frame": {"draft": {"text": "refused"}}}}));
    assert_eq!(
        link.told_to(2, "refused"),
        json!({"what": "draft", "reason": "failed"})
    );
}

#[test]
fn two_views_of_one_surface_wait_for_the_same_answer() {
    let (harness, worker) = served();
    let message = harness.board();
    let ticket = harness.ticket(message);
    let mut link = worker.accept();
    let other = harness.ticket(message);
    let view = link.enter(1, &ticket, true)["admit"]["frame"]["view"].clone();
    assert_eq!(link.enter(2, &other, true)["admit"]["client"], 2);
    link.place(8, &view["state"]);
    assert_eq!(link.told_to(1, "view")["waiting"], true);
    assert_eq!(link.told_to(2, "view")["waiting"], true);
    let place = json!({"input": {"name": "place", "values": {"row": 9}, "state": view["state"]}});
    link.send(&json!({"from": {"client": 2, "frame": place}}));
    assert_eq!(link.told_to(2, "refused")["reason"], "busy");
    harness.until("the session has the input", || {
        harness.mails("meolli web input") == 1
    });
    harness.delivered(harness.mail(AGENT, "home", &change("/answered", &json!(1))));
    assert_eq!(link.told_to(1, "view")["waiting"], false);
    assert_eq!(link.told_to(2, "view")["waiting"], false);
    assert_eq!(harness.mails("meolli web input"), 1);
}

#[test]
fn a_page_returns_after_the_link_was_lost_and_a_new_press_leaves_it() {
    let (harness, worker) = served();
    let message = harness.board();
    let ticket = harness.ticket(message);
    let mut link = worker.accept();
    let view = link.enter(1, &ticket, true)["admit"]["frame"]["view"].clone();
    drop(link);
    let mut link = worker.accept();
    let back = link.enter(1, view["pass"].as_str().unwrap(), false);
    assert_eq!(back["admit"]["client"], 1);
    let ticket = harness.ticket(message);
    assert_eq!(link.enter(2, &ticket, true)["admit"]["client"], 2);
    harness.delivered(harness.mail(AGENT, "home", &change("/board", &json!([8]))));
    assert_eq!(link.told_to(1, "view")["data"], json!([8]));
    assert_eq!(link.told_to(2, "view")["data"], json!([8]));
}

#[test]
fn a_worker_that_floods_the_service_does_not_keep_it_from_stopping() {
    let (mut harness, worker) = served();
    let streams = Streams::beside(&harness.path("discord.sqlite"));
    let long = "a long line of a stream\n".repeat(200_000);
    streams
        .write("moves", long.as_bytes(), std::io::sink())
        .unwrap();
    let ticket = harness.ticket(harness.board());
    let mut link = worker.accept();
    let view = link.enter(1, &ticket, true)["admit"]["frame"]["view"].clone();
    let (mut out, mut incoming) = link.socket.split();
    worker.runtime.block_on(async {
        let flood = async {
            for client in 2..400 {
                let enter = json!({"enter": {
                    "client": client, "ticket": view["pass"], "needsApp": false}});
                if out
                    .send(Message::Text(enter.to_string().into()))
                    .await
                    .is_err()
                {
                    break;
                }
            }
        };
        let quiet = Duration::from_millis(500);
        let read = async { while let Ok(Some(Ok(_))) = timeout(quiet, incoming.next()).await {} };
        tokio::join!(flood, read);
    });
    let service = harness.service.take().unwrap();
    service.stop.send(()).unwrap();
    let begun = Instant::now();
    while !service.worker.is_finished() {
        assert!(begun.elapsed() < PATIENCE, "the service hangs");
        thread::sleep(Duration::from_millis(20));
    }
    service.worker.join().unwrap().unwrap();
}

#[test]
fn an_answer_with_the_highest_number_takes_no_further_input() {
    let (harness, worker) = served();
    let ticket = harness.ticket(harness.board());
    let mut link = worker.accept();
    link.enter(1, &ticket, true);
    harness.delivered(harness.mail(AGENT, "home", &change("/answered", &json!(u64::MAX))));
    harness.delivered(harness.mail(AGENT, "home", &change("/board", &json!([1]))));
    let mut view = link.told("view");
    while view["data"] != json!([1]) {
        view = link.told("view");
    }
    link.place(8, &view["state"]);
    assert_eq!(link.told("refused")["what"], "input");
}

#[test]
fn a_text_reaches_the_session_only_after_the_press_in_discord() {
    let (harness, worker) = served();
    let ticket = harness.ticket(harness.board());
    let mut link = worker.accept();
    let view = link.enter(1, &ticket, true)["admit"]["frame"]["view"].clone();
    link.say(&json!({"draft": {"text": "a\u{202e}b"}}));
    assert_eq!(link.told("refused")["reason"], "text");
    link.say(&json!({"draft": {"text": "fix @everyone"}}));
    let told = link.told("view");
    assert_eq!(told["draft"]["state"], "waiting");
    let message = harness.find(HOME, "fix \\\\@everyone").unwrap();
    let url = format!("https://discord.com/channels/{GUILD}/{HOME}/{message}");
    assert_eq!(told["draft"]["url"], json!(url));
    // An input that starts work waits in the same way.
    link.say(&json!({"input": {"name": "fix", "values": {}, "state": view["state"]}}));
    assert_eq!(
        link.told("refused"),
        json!({"what": "input", "reason": "busy"})
    );
    harness.settle();
    assert_eq!(harness.mails("fix @everyone"), 0);

    let (_, body) = harness
        .world
        .posts(HOME)
        .into_iter()
        .find(|(id, _)| *id == message)
        .unwrap();
    let control = body[0]["components"][2]["components"][0]["custom_id"]
        .as_str()
        .unwrap();
    let other = harness.press(OTHER, message, control);
    assert_eq!(other["type"], 4, "someone else cannot send it");
    let sent = harness.press(PERSON, message, control);
    assert_eq!(sent["type"], 7);
    assert!(!sent.to_string().contains("custom_id"));
    harness.until("the text arrives", || harness.received("> fix @everyone"));
    assert_eq!(link.told("view")["draft"]["state"], "sent");
    harness.press(PERSON, message, control);

    link.say(&json!({"input": {"name": "fix", "values": {}, "state": view["state"]}}));
    let told = link.told("view");
    let message = told["draft"]["url"].as_str().unwrap();
    let message = message.rsplit('/').next().unwrap().parse().unwrap();
    let marker = harness.world.posts(HOME);
    let marker = marker.iter().find(|(id, _)| *id == message).unwrap();
    let marker = marker.1[0]["id"].as_u64().unwrap();
    assert_eq!(harness.mails(r#""name":"fix""#), 0);
    harness.press(PERSON, message, &format!("web-send.{marker}"));
    harness.until("the action arrives", || {
        harness.mails(r#""name":"fix""#) == 1
    });
    assert_eq!(harness.mails("> fix @everyone"), 1, "a draft is sent once");
}

#[test]
fn a_restart_ends_the_view_and_its_draft_and_keeps_the_numbers() {
    let (mut harness, worker) = served();
    let board = harness.board();
    let ticket = harness.ticket(board);
    let mut link = worker.accept();
    let view = link.enter(1, &ticket, true)["admit"]["frame"]["view"].clone();
    link.place(8, &view["state"]);
    harness.until("the input arrives", || {
        harness.received("meolli web input 1")
    });
    link.say(&json!({"draft": {"text": "later"}}));
    harness.until("the draft is posted", || harness.shows(HOME, "later"));
    harness.stop();
    let last = std::iter::repeat_with(|| link.next()).find(|frame| frame.get("to").is_none());
    assert_eq!(
        last,
        Some(json!({"close": {"client": 1, "reason": "ended"}}))
    );
    harness.start();
    harness.settle();
    let draft = harness.find(HOME, "later").unwrap();
    let answer = harness.press(PERSON, draft, "web-send.3");
    assert_eq!(answer["type"], 4);
    let ticket = harness.ticket(board);
    let mut link = worker.accept();
    let view = link.enter(1, &ticket, true)["admit"]["frame"]["view"].clone();
    assert_eq!(view["draft"], Value::Null);
    assert_eq!(view["waiting"], false, "a new press starts anew");
    link.place(8, &view["state"]);
    harness.until("the next number is used", || {
        harness.received("meolli web input 2")
    });
    assert_eq!(harness.mails("> later"), 0);
}

#[test]
fn a_stream_reaches_the_page_and_comes_again_when_it_returns() {
    let (harness, worker) = served();
    let streams = Streams::beside(&harness.path("discord.sqlite"));
    let ticket = harness.ticket(harness.board());
    let mut link = worker.accept();
    let view = link.enter(1, &ticket, true)["admit"]["frame"]["view"].clone();
    streams
        .write("moves", "one\ntwo\n".as_bytes(), std::io::sink())
        .unwrap();
    let mut lines = Vec::new();
    loop {
        let told = link.told("lines");
        assert_eq!(told["from"], lines.len());
        lines.extend(told["lines"].as_array().unwrap().clone());
        if told["ended"] == true {
            break;
        }
    }
    let texts: Vec<_> = lines.iter().map(|line| line[1].clone()).collect();
    assert_eq!(texts, ["one", "two"]);
    link.send(&json!({"left": {"client": 1}}));
    let back = link.enter(1, view["pass"].as_str().unwrap(), false);
    assert_eq!(back["admit"].get("app"), None);
    let again = link.told("lines");
    assert_eq!((&again["from"], &again["ended"]), (&json!(0), &json!(true)));
}

#[test]
fn a_press_says_when_there_is_no_worker_or_no_app() {
    let mut harness = Harness::started();
    let message = harness.board();
    let answer = harness.press(PERSON, message, &harness.control(message));
    assert!(answer.to_string().contains("not set up"), "{answer}");
    harness.stop();
    let worker = Worker::listen(&mut harness);
    harness.start();
    harness.settle();
    std::fs::remove_dir_all(harness.path("files")).unwrap();
    let answer = harness.press(PERSON, message, &harness.control(message));
    assert!(answer.to_string().contains("file is gone"), "{answer}");
    assert!(worker.is_quiet());
}
