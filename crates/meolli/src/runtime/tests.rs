//! Runs the whole service against a stateful Discord and a stand-in pager.

use std::path::PathBuf;
use std::process::Command;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use meolli_discord::DiscordClient;
use meolli_discord::gateway::GatewayConfig;
use meolli_discord_fake::world::{ELSEWHERE, Fault, GUILD, HOME, PERSON, SPOKEN, World, direct};
use meolli_discord_render::{SendMarker, render_plain_text};
use meolli_relay::Pager;
use meolli_store::Store;
use meolli_web::{Identity, LinkConfig};
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::sync::oneshot;

use super::surface::{confirm, staged_body};
use super::{Endpoints, now_ms, run};

mod boards;
mod contracts;
mod files;
mod local;
mod receivers;
mod restarts;
mod rooms;
mod server;
mod speakers;
mod user;
mod web;

const PAGER: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
/// The session that was active last.
const AGENT: &str = "agent";
/// Another session.
const HELPER: &str = "helper";
/// A second person who may use the bot.
const OTHER: u64 = 21;
/// Longer than any retry the tests wait for.
const PATIENCE: Duration = Duration::from_secs(12);

struct Service {
    stop: oneshot::Sender<()>,
    worker: JoinHandle<Result<(), String>>,
}

struct Harness {
    world: World,
    dir: TempDir,
    /// Who may use the bot.
    people: Vec<u64>,
    /// Whether every channel of the server is served.
    whole: bool,
    /// The Worker for web views and this computer's identity for it.
    web: Option<(String, String)>,
    service: Option<Service>,
}

impl Harness {
    /// A service that has never run, connected to an empty channel.
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let harness = Self {
            world: World::start().unwrap(),
            dir,
            people: vec![PERSON],
            whole: false,
            web: None,
            service: None,
        };
        let compiler = std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into());
        let source = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/pager.rs");
        let built = Command::new(compiler)
            .args(["--edition", "2024", "-o"])
            .arg(harness.path("pager"))
            .arg(source)
            .output()
            .unwrap();
        assert!(
            built.status.success(),
            "{}",
            String::from_utf8_lossy(&built.stderr)
        );
        std::fs::write(harness.path("agents"), format!("{AGENT}\n{HELPER}\n")).unwrap();
        harness
    }

    /// A service that is connected and has finished its first history check.
    fn started() -> Self {
        let mut harness = Self::new();
        harness.start();
        harness.settle();
        harness
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    fn discord(&self) -> DiscordClient {
        let people: Vec<_> = self.people.iter().map(u64::to_string).collect();
        let target = json!({"guild":GUILD.to_string(),"channel":HOME.to_string(),
            "allowed_users":people,"whole_server":self.whole});
        DiscordClient::loopback(
            serde_json::from_value(target).unwrap(),
            "token",
            &self.world.rest_url(),
        )
        .unwrap()
    }

    fn start(&mut self) {
        let endpoints = Endpoints {
            discord: self.discord(),
            clients: super::mobile::Clients {
                claude: self.path("pager"),
                gaebu: self.path("pager"),
                board_wait: Duration::from_secs(1),
                look_pause: Duration::from_millis(50),
                codex_home: Some(self.dir.path().to_path_buf()),
                #[cfg(unix)]
                socket: Some(self.path("control.sock")),
            },
            socket: GatewayConfig::loopback(&self.world.gateway_url(), "token").unwrap(),
            state: self.path("discord.sqlite"),
            pager: Pager::new(self.path("pager"), Some(self.path("pager.db")))
                .with_timeout(Duration::from_secs(5)),
            web: self.web.as_ref().map(|(worker, identity)| {
                LinkConfig::loopback(worker, Identity::from_text(identity).unwrap()).unwrap()
            }),
        };
        let (stop, stopped) = oneshot::channel();
        let worker = thread::spawn(move || {
            run(endpoints, None, async {
                let _ = stopped.await;
            })
            .map_err(|error| error.to_string())
        });
        self.service = Some(Service { stop, worker });
    }

    /// Waits until a new message makes the round trip.
    fn settle(&self) {
        self.until("the service has a session", || self.world.sessions() > 0);
        let text = format!("settle {}", self.inbox().len());
        self.world.say(HOME, &text);
        self.until("the service is running", || {
            self.received(&format!("> {text}"))
        });
    }

    fn stop(&mut self) {
        let service = self.service.take().unwrap();
        // A service that already failed has dropped its receiver. The join reports why.
        let _ = service.stop.send(());
        service.worker.join().unwrap().unwrap();
    }

    /// Waits for the service to end by itself and returns why.
    fn failure(&mut self) -> String {
        let service = self.service.take().unwrap();
        let started = Instant::now();
        while !service.worker.is_finished() {
            assert!(started.elapsed() < PATIENCE, "the service goes on");
            thread::sleep(Duration::from_millis(20));
        }
        service.worker.join().unwrap().unwrap_err()
    }

    /// Fails with `what` when the condition does not hold in time.
    fn until(&self, what: &str, condition: impl Fn() -> bool) {
        self.within(PATIENCE, what, condition);
    }

    fn within(&self, limit: Duration, what: &str, condition: impl Fn() -> bool) {
        let started = Instant::now();
        while !condition() {
            let running = self
                .service
                .as_ref()
                .is_some_and(|service| !service.worker.is_finished());
            assert!(running, "the service stopped before: {what}");
            assert!(
                started.elapsed() < limit,
                "timed out before: {what}\nrequests: {:#?}\ninbox: {:#?}\nacks: {:#?}",
                self.world.seen(),
                self.inbox(),
                self.lines("acks"),
            );
            thread::sleep(Duration::from_millis(20));
        }
    }

    fn lines(&self, name: &str) -> Vec<Value> {
        std::fs::read_to_string(self.path(name))
            .unwrap_or_default()
            .split_inclusive('\n')
            .filter(|line| line.ends_with('\n'))
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }

    /// The mail pager accepted from meolli.
    fn inbox(&self) -> Vec<Value> {
        self.lines("inbox")
    }

    fn received(&self, text: &str) -> bool {
        self.inbox()
            .iter()
            .any(|mail| mail["body"].as_str().unwrap().contains(text))
    }

    /// Sets the sessions pager lists, most recently active first, each with its state.
    fn roster(&self, sessions: &str) {
        std::fs::write(self.path("roster.new"), sessions).unwrap();
        std::fs::rename(self.path("roster.new"), self.path("roster")).unwrap();
    }

    /// Queues mail for Discord and returns its sequence.
    fn mail(&self, from: &str, to: &str, body: &str) -> usize {
        self.queue(Some(from), to, body, 1)
    }

    fn queue(&self, from: Option<&str>, to: &str, body: &str, version: u32) -> usize {
        let seq = self.lines("outbox").len() + 1;
        let store = std::fs::read_to_string(self.path("peer")).unwrap();
        let line = json!({"v":version,"kind":"msg","link":{"store":PAGER,"id":"link","seq":seq},
            "origin":{"store":PAGER,"id":seq},"dst_store":store,"to":to,"from":from,
            "label":"test","hop":0,"body":body});
        let mut outbox = std::fs::read_to_string(self.path("outbox")).unwrap_or_default();
        outbox.push_str(&line.to_string());
        outbox.push('\n');
        // The stand-in reads the file at any time, so it must never see half a line.
        std::fs::write(self.path("outbox.new"), outbox).unwrap();
        std::fs::rename(self.path("outbox.new"), self.path("outbox")).unwrap();
        seq
    }

    /// The final status meolli returned for a sequence.
    fn status(&self, seq: usize) -> Option<String> {
        self.lines("acks")
            .into_iter()
            .find(|ack| ack["link"]["seq"] == seq)
            .map(|ack| ack["status"].as_str().unwrap().to_owned())
    }

    /// Waits for the outcome of a mail and checks it.
    fn delivered(&self, seq: usize) {
        self.until(&format!("mail {seq} has a result"), || {
            self.status(seq).is_some()
        });
        assert_eq!(self.status(seq).as_deref(), Some("imported"));
    }

    fn recipients(&self, text: &str) -> Vec<String> {
        self.inbox()
            .iter()
            .filter(|mail| {
                mail["body"]
                    .as_str()
                    .unwrap()
                    .lines()
                    .any(|line| line == format!("> {text}"))
            })
            .map(|mail| mail["to"].as_str().unwrap().to_owned())
            .collect()
    }

    fn shows(&self, place: u64, text: &str) -> bool {
        self.find(place, text).is_some()
    }

    fn find(&self, place: u64, text: &str) -> Option<u64> {
        self.world
            .posts(place)
            .into_iter()
            .find(|(_, body)| body.to_string().contains(text))
            .map(|(id, _)| id)
    }

    /// Starts a conversation in the home channel and answers in its thread.
    fn conversation(&self, topic: &str) -> u64 {
        let thread = self.world.say(HOME, topic);
        self.until("the thread exists", || {
            self.world.threads().contains(&thread)
        });
        let answer = format!("inside {topic}");
        self.world.say(thread, &answer);
        self.until("the thread message arrives", || self.received(&answer));
        thread
    }

    /// The `custom_id` of a message's first button or select.
    fn control(&self, message: u64) -> String {
        self.control_in(HOME, message)
    }

    fn control_in(&self, place: u64, message: u64) -> String {
        let (_, body) = self
            .world
            .posts(place)
            .into_iter()
            .find(|(id, _)| *id == message)
            .unwrap();
        body[1]["components"][0]["custom_id"]
            .as_str()
            .unwrap()
            .to_owned()
    }

    fn requests(&self, method: &str, route: &str) -> usize {
        self.world
            .seen()
            .iter()
            .filter(|seen| seen.method == method && seen.target.starts_with(route))
            .count()
    }

    /// The names of the surfaces in the store.
    fn stored(&self) -> Vec<String> {
        let store = Store::open(&self.path("discord.sqlite")).unwrap();
        let surfaces = store.surfaces().unwrap();
        surfaces.into_iter().map(|(scope, _)| scope.name).collect()
    }

    /// Mails a surface with one button to the home channel and returns its message.
    fn surface(&self, name: &str) -> u64 {
        let seq = self.mail(AGENT, "home", &create(name));
        self.delivered(seq);
        self.find(HOME, &format!("{name} is open")).unwrap()
    }
}

impl Drop for Harness {
    fn drop(&mut self) {
        if let Some(service) = self.service.take() {
            let _ = service.stop.send(());
            let _ = service.worker.join();
        }
    }
}

fn create(name: &str) -> String {
    let message = json!([{"version":"1.0","createSurface":{
        "surfaceId":name,"catalogId":"urn:meolli:catalog:discord:v1",
        "dataModel":{"status":format!("{name} is open")},
        "components":[
            {"id":"root","component":"Message","children":["status","controls"]},
            {"id":"status","component":"TextDisplay","content":{"@path":"/status"}},
            {"id":"controls","component":"ActionRow","children":["ack"]},
            {"id":"ack","component":"Button","label":"Acknowledge",
                "action":{"event":{"name":"acknowledge"}}}]}}]);
    format!("<a2ui-json>{message}</a2ui-json>")
}

fn update(name: &str, status: &str) -> String {
    let message = json!([{"version":"1.0","updateDataModel":{
        "surfaceId":name,"path":"/status","value":status}}]);
    format!("<a2ui-json>{message}</a2ui-json>")
}

#[test]
fn a_message_survives_a_failed_permission_check() {
    let harness = Harness::started();
    harness
        .world
        .fault(Fault::refuse("GET", "/channels/11", 503, 0).times(1));
    harness.world.say(HOME, "do not lose me");
    harness.until("the message reaches the agent", || {
        harness.received("> do not lose me")
    });
}

#[test]
fn a_deleted_thread_does_not_hold_back_other_threads() {
    let mut harness = Harness::started();
    let deleted = harness.conversation("first");
    let kept = harness.conversation("second");
    harness.stop();
    harness.world.delete_thread(deleted, false);
    harness.world.expire_session();
    harness.start();
    harness.until("the service has a new session", || {
        harness.world.sessions() == 2
    });
    harness.world.say(kept, "after the deletion");
    harness.until("a message in the other thread arrives", || {
        harness.received("> after the deletion")
    });
}

#[test]
fn a_failed_thread_listing_holds_back_no_messages() {
    let mut harness = Harness::started();
    harness.stop();
    let thread = harness.world.id(Duration::ZERO);
    harness.world.add_thread(thread);
    harness
        .world
        .write(HOME, "home during downtime", Duration::ZERO);
    harness
        .world
        .write(thread, "thread during downtime", Duration::ZERO);
    harness.world.fault(Fault::refuse(
        "GET",
        format!("/guilds/{GUILD}/threads/active"),
        503,
        0,
    ));
    harness.world.expire_session();
    harness.start();
    harness.until("the home message arrives", || {
        harness.received("> home during downtime")
    });
    harness.world.say(thread, "thread after downtime");
    harness.world.say(HOME, "home after downtime");
    harness.until("the messages after the downtime arrive", || {
        harness.received("> home after downtime") && harness.received("> thread after downtime")
    });
    let inbox = harness.inbox();
    let place = |text: &str| {
        inbox
            .iter()
            .position(|mail| mail["body"].to_string().contains(text))
    };
    assert!(place("> thread during downtime").unwrap() < place("> thread after downtime").unwrap());
}

#[test]
fn a_reply_in_a_new_thread_survives_downtime() {
    let mut harness = Harness::started();
    harness.stop();
    let thread = harness.world.id(Duration::ZERO);
    harness.world.add_thread(thread);
    harness
        .world
        .write(thread, "written during downtime", Duration::ZERO);
    harness.world.expire_session();
    harness.start();
    harness.until("the reply arrives", || {
        harness.received("> written during downtime")
    });
}

#[test]
fn a_first_direct_message_survives_downtime() {
    let mut harness = Harness::started();
    harness.stop();
    harness
        .world
        .write(direct(PERSON), "direct during downtime", Duration::ZERO);
    harness.world.expire_session();
    harness.start();
    harness.until("the direct message arrives", || {
        harness.received("> direct during downtime")
    });
}

#[test]
fn a_failed_direct_channel_does_not_hold_back_the_others() {
    let mut harness = Harness::started();
    harness.stop();
    let (failing, last) = (20, 21);
    let refused = 22;
    harness.people = vec![PERSON, refused, failing, last];
    for (person, text) in [(PERSON, "from A"), (failing, "from B"), (last, "from C")] {
        harness.world.write(direct(person), text, Duration::ZERO);
    }
    let route = "/users/@me/channels";
    harness
        .world
        .fault(Fault::refuse("POST", route, 503, 0).naming(failing));
    harness
        .world
        .fault(Fault::refuse("POST", route, 403, 50_007).naming(refused));
    harness.world.expire_session();
    harness.start();
    harness.until("the other messages arrive", || {
        harness.received("> from A") && harness.received("> from C")
    });
    assert!(!harness.received("> from B"));
    harness.world.heal();
    harness
        .world
        .fault(Fault::refuse("POST", route, 403, 50_007).naming(refused));
    harness.until("the last message arrives", || harness.received("> from B"));
    harness.settle();
    for text in ["> from A", "> from B", "> from C"] {
        let arrived = harness
            .inbox()
            .iter()
            .filter(|mail| mail["body"].to_string().contains(text))
            .count();
        assert_eq!(arrived, 1, "{text}");
    }
    let state = Store::open(&harness.path("discord.sqlite")).unwrap();
    harness.until("the refused person ends recovery", || {
        !state.checkpoint().unwrap().unwrap().needs_history
    });
}

#[test]
fn a_place_found_while_history_is_read_keeps_its_older_messages() {
    let mut harness = Harness::started();
    harness.stop();
    harness.world.expire_session();
    harness.world.clear_seen();
    let history = format!("/channels/{HOME}/messages");
    harness
        .world
        .fault(Fault::slow("GET", &history, Duration::from_millis(500)).times(1));
    harness.start();
    harness.until("the known places are being read", || {
        harness.requests("GET", &history) == 1
    });
    let thread = harness.world.id(Duration::ZERO);
    harness.world.add_thread(thread);
    harness.world.write(thread, "older", Duration::ZERO);
    harness.world.say(thread, "newer");
    harness.until("both messages arrive", || {
        harness.received("> older") && harness.received("> newer")
    });
    let inbox = harness.inbox();
    let place = |text: &str| {
        inbox
            .iter()
            .position(|mail| mail["body"].to_string().contains(text))
    };
    assert!(place("> older") < place("> newer"));
}

#[test]
fn messages_from_before_the_first_start_stay_in_discord() {
    let mut harness = Harness::new();
    let hour = Duration::from_secs(3600);
    harness.world.write(HOME, "old home message", hour);
    let thread = harness.world.id(hour);
    harness.world.add_thread(thread);
    harness.world.write(thread, "old thread message", hour / 2);
    harness.start();
    harness.settle();
    assert!(!harness.received("old home message"));
    assert!(!harness.received("old thread message"));
}

#[test]
fn a_deleted_surface_message_does_not_fail_other_mail() {
    let mut harness = Harness::started();
    let message = harness.surface("board");
    harness.world.delete_message(HOME, message);
    let edit = harness.mail(AGENT, "home", &update("board", "changed"));
    let text = harness.mail(HELPER, "home", "unrelated text");
    harness.delivered(edit);
    harness.delivered(text);
    assert!(harness.shows(HOME, "unrelated text"));
    harness.until("the owner learns that the message is gone", || {
        harness
            .inbox()
            .iter()
            .any(|mail| mail["to"] == AGENT && mail["body"].to_string().contains("board"))
    });
    harness.stop();
    harness.start();
    harness.settle();
}

#[test]
fn a_refused_edit_does_not_block_other_mail_or_a_restart() {
    let mut harness = Harness::started();
    let message = harness.surface("board");
    harness.world.fault(Fault::refuse(
        "PATCH",
        format!("{SPOKEN}/messages/{message}"),
        400,
        50_035,
    ));
    let edit = harness.mail(AGENT, "home", &update("board", "refused text"));
    let text = harness.mail(HELPER, "home", "unrelated text");
    harness.delivered(edit);
    harness.delivered(text);
    harness.until("the owner learns about the refusal", || {
        harness
            .inbox()
            .iter()
            .any(|mail| mail["to"] == AGENT && mail["body"].to_string().contains("board"))
    });
    harness.until("the reader knows the previous card is stale", || {
        harness.shows(HOME, "카드를 갱신하지 못했습니다")
    });
    assert!(harness.shows(HOME, "board is open"));
    assert!(!harness.shows(HOME, "refused text"));
    assert!(!harness.shows(HOME, "refused by the fake"));
    harness.stop();
    harness.start();
    harness.settle();
    harness.world.heal();
    let edit = harness.mail(AGENT, "home", &update("board", "accepted text"));
    harness.delivered(edit);
    harness.until("the next revision is shown", || {
        harness.shows(HOME, "accepted text")
    });
    assert_eq!(
        harness
            .world
            .posts(HOME)
            .iter()
            .filter(|(_, body)| body.to_string().contains("카드를 갱신하지 못했습니다"))
            .count(),
        1
    );
}

#[test]
fn a_failing_edit_does_not_hold_back_mail() {
    let harness = Harness::started();
    let message = harness.surface("board");
    harness.world.fault(Fault::refuse(
        "PATCH",
        format!("{SPOKEN}/messages/{message}"),
        503,
        0,
    ));
    let edit = harness.mail(AGENT, "home", &update("board", "changed"));
    let text = harness.mail(AGENT, "home", "later text");
    harness.delivered(edit);
    harness.delivered(text);
    assert!(harness.shows(HOME, "later text"));
    harness.world.heal();
    harness.until("the edit is shown", || harness.shows(HOME, "changed"));
    assert!(!harness.shows(HOME, "카드를 갱신하지 못했습니다"));
}

#[test]
fn a_delayed_surface_stays_before_the_text_after_it() {
    let harness = Harness::started();
    // The first attempt to post the surface gives up after four of these.
    harness
        .world
        .fault(Fault::refuse("POST", SPOKEN, 429, 0).times(4));
    let body = format!("{}text after the board", create("board"));
    let seq = harness.mail(AGENT, "home", &body);
    harness.delivered(seq);
    let surface = harness.find(HOME, "board is open").unwrap();
    let text = harness.find(HOME, "text after the board").unwrap();
    assert!(surface < text);
}

#[test]
fn an_unconfirmed_surface_is_reported_to_its_owner() {
    let harness = Harness::started();
    harness.world.fault(Fault::refuse("POST", SPOKEN, 502, 0));
    let seq = harness.mail(AGENT, "home", &create("board"));
    harness.delivered(seq);
    harness.until("the owner learns about the uncertain create", || {
        harness.inbox().iter().any(|mail| {
            mail["to"] == AGENT
                && mail["body"]
                    == "meolli error: Discord may or may not have posted the surface board. \
                        Check the conversation before sending it again."
        })
    });
}

#[test]
fn a_channel_routes_an_at_mention_and_keeps_a_url_as_text() {
    let harness = Harness::started();
    harness.world.say(HOME, "https://example.com is down");
    harness.world.say(HOME, "@helper please look");
    harness.until("both messages arrive", || {
        harness.received("> https://example.com") && harness.received("> @helper please look")
    });
    let to = |text: &str| {
        harness
            .inbox()
            .into_iter()
            .find(|mail| mail["body"].as_str().unwrap().contains(text))
            .unwrap()["to"]
            .clone()
    };
    assert_eq!(to("https://example.com"), AGENT);
    assert_eq!(to("@helper please look"), HELPER);
}

#[test]
fn a_failed_gateway_lookup_is_retried() {
    let mut harness = Harness::new();
    harness
        .world
        .fault(Fault::refuse("GET", "/gateway/bot", 503, 0).times(1));
    harness.start();
    harness.settle();
}

#[test]
fn a_click_reaches_the_owner() {
    let harness = Harness::started();
    let message = harness.surface("board");
    harness
        .world
        .click(HOME, message, &harness.control(message));
    harness.until("the action arrives", || {
        harness.received("meolli action \"acknowledge\" on surface board from Person Name")
    });
}

fn chooser(name: &str) -> String {
    let message = json!([{"version":"1.0","createSurface":{
        "surfaceId":name,"catalogId":"urn:meolli:catalog:discord:v1",
        "dataModel":{"status":format!("{name} is open"),"pick":[]},
        "components":[
            {"id":"root","component":"Message","children":["status","controls"]},
            {"id":"status","component":"TextDisplay","content":{"@path":"/status"}},
            {"id":"controls","component":"ActionRow","children":["pick"]},
            {"id":"pick","component":"StringSelect","value":{"@path":"/pick"},
                "options":[{"label":"Alpha","value":"a"},{"label":"Beta","value":"b"}]}]}}]);
    format!("<a2ui-json>{message}</a2ui-json>")
}

#[test]
fn a_click_is_answered_while_discord_and_pager_are_slow() {
    let harness = Harness::started();
    let message = harness.surface("board");
    let control = harness.control(message);
    let route = format!("{SPOKEN}/messages/{message}");
    harness
        .world
        .fault(Fault::slow("GET", "/", Duration::from_secs(1)));
    harness
        .world
        .fault(Fault::slow("PATCH", route.clone(), Duration::from_secs(4)));
    std::fs::write(harness.path("delay"), "1000").unwrap();
    harness.world.clear_seen();
    harness.mail(AGENT, "home", &update("board", "slow edit"));
    harness.until("the edit is running", || {
        harness.requests("PATCH", &route) == 1
    });

    let clicked = Instant::now();
    let before = harness.world.seen().len();
    let click = harness.world.click(HOME, message, &control);
    harness.until("the click is answered", || {
        harness
            .world
            .callback(click)
            .is_some_and(|seen| seen.answered.is_some())
    });
    assert!(clicked.elapsed() < Duration::from_secs(3));
    let seen = harness.world.seen();
    assert!(
        seen.iter()
            .all(|seen| seen.method != "PATCH" || seen.answered.is_none()),
        "the edit finished before the click was answered"
    );
    assert!(
        seen[before..].iter().all(|seen| seen.method == "POST"),
        "the click needed other requests first"
    );
}

#[test]
fn a_choice_waits_for_a_short_edit_and_then_sets_the_message() {
    let harness = Harness::started();
    harness.delivered(harness.mail(AGENT, "home", &chooser("form")));
    let message = harness.find(HOME, "form is open").unwrap();
    let route = format!("{SPOKEN}/messages/{message}");
    harness.world.fault(Fault::slow(
        "PATCH",
        route.clone(),
        Duration::from_millis(700),
    ));
    harness.mail(AGENT, "home", &update("form", "edited"));
    harness.until("the edit is running", || {
        harness.requests("PATCH", &route) == 1
    });
    // The control of the new version is not on screen yet, so read it from the request.
    let edit = harness.world.seen().pop().unwrap();
    let control = edit.body["components"][1]["components"][0]["custom_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let choice = harness.world.choose(HOME, message, &control, "b");
    harness.until("the choice is answered", || {
        harness.world.callback(choice).is_some()
    });
    let answer = harness.world.callback(choice).unwrap();
    assert_eq!(answer.body["type"], 7);
    let edit = harness
        .world
        .seen()
        .into_iter()
        .find(|seen| seen.method == "PATCH")
        .unwrap();
    assert!(edit.answered.unwrap() <= answer.received);
}

#[test]
fn a_choice_during_a_long_edit_is_shown_by_a_later_edit() {
    let harness = Harness::started();
    harness.delivered(harness.mail(AGENT, "home", &chooser("form")));
    let message = harness.find(HOME, "form is open").unwrap();
    let route = format!("{SPOKEN}/messages/{message}");
    harness
        .world
        .fault(Fault::slow("PATCH", route.clone(), Duration::from_secs(4)).times(1));
    harness.mail(AGENT, "home", &update("form", "edited"));
    harness.until("the edit is running", || {
        harness.requests("PATCH", &route) == 1
    });
    let edit = harness.world.seen().pop().unwrap();
    let control = edit.body["components"][1]["components"][0]["custom_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let choice = harness.world.choose(HOME, message, &control, "b");
    harness.until("the choice is answered", || {
        harness.world.callback(choice).is_some()
    });
    assert_eq!(harness.world.callback(choice).unwrap().body["type"], 6);
    harness.until("the choice is shown", || {
        let posts = harness.world.posts(HOME);
        let (_, body) = posts.iter().find(|(id, _)| *id == message).unwrap();
        body[1]["components"][0]["options"][1]["default"] == true
    });
}

#[test]
fn an_edit_needs_at_most_five_requests() {
    let harness = Harness::started();
    harness.surface("board");
    harness.until("the thread names its session", || {
        let threads = harness.world.threads();
        let mut threads = threads.into_iter();
        threads.any(|thread| harness.shows(thread, "이 대화를 받습니다"))
    });
    harness.world.clear_seen();
    harness.delivered(harness.mail(AGENT, "home", &update("board", "changed")));
    harness.until("the edit is shown", || harness.shows(HOME, "changed"));
    assert!(!harness.shows(HOME, "카드를 갱신하지 못했습니다"));
    let seen = harness.world.seen();
    assert!(seen.len() <= 5, "{seen:#?}");
}

#[test]
fn messages_keep_their_order_across_a_failed_check_and_a_restart() {
    let mut harness = Harness::started();
    harness
        .world
        .fault(Fault::refuse("GET", "/channels/11", 503, 0));
    harness.world.clear_seen();
    harness.world.say(HOME, "message A");
    harness.until("the check fails", || {
        harness
            .world
            .seen()
            .iter()
            .any(|seen| seen.target == "/channels/11" && seen.answered.is_some())
    });
    harness.stop();
    harness.world.heal();
    harness.world.say(HOME, "message B");
    harness.start();
    harness.until("both messages arrive", || {
        harness.received("> message A") && harness.received("> message B")
    });
    let order: Vec<_> = harness
        .inbox()
        .iter()
        .filter_map(|mail| {
            let body = mail["body"].as_str().unwrap();
            ["message A", "message B"]
                .into_iter()
                .find(|text| body.contains(text))
        })
        .collect();
    assert_eq!(order, ["message A", "message B"]);
}

#[test]
fn a_waiting_place_does_not_hold_back_another() {
    let harness = Harness::started();
    let place = harness.world.id(Duration::ZERO);
    harness.world.add_thread(place);
    harness
        .world
        .fault(Fault::refuse("GET", format!("/channels/{place}"), 503, 0));
    for number in 0..10 {
        harness.world.say(place, &format!("waiting {number}"));
    }
    harness.world.say(HOME, "from the healthy place");
    harness.within(
        Duration::from_secs(5),
        "the healthy place is served",
        || harness.received("> from the healthy place"),
    );
    assert!(!harness.received("waiting"));
    harness.world.heal();
    harness.until("the waiting messages arrive", || {
        harness.received("> waiting 9")
    });
}

#[test]
fn a_public_channel_is_not_served() {
    let harness = Harness::started();
    let message = harness.surface("board");
    let control = harness.control(message);
    harness.world.clear_seen();
    harness.world.set_public(true, true);
    harness.until("the new permissions are checked", || {
        harness
            .world
            .seen()
            .iter()
            .any(|seen| seen.target == "/channels/11" && seen.answered.is_some())
    });
    let click = harness.world.click(HOME, message, &control);
    harness.until("the click is refused", || {
        harness.world.callback(click).is_some()
    });
    let answer = harness.world.callback(click).unwrap();
    assert!(
        answer
            .body
            .to_string()
            .contains("이 대화에서는 더 이상 카드를 쓸 수 없습니다")
    );
    harness.world.say(HOME, "said in public");
    harness.world.set_public(false, true);
    let click = harness.world.click(HOME, message, &control);
    harness.until("the action arrives", || harness.received("meolli action"));
    assert_eq!(harness.world.callback(click).unwrap().body["type"], 6);
}

#[test]
fn a_permission_change_missed_between_sessions_is_noticed() {
    let harness = Harness::started();
    let message = harness.surface("board");
    let control = harness.control(message);
    harness.world.set_public(true, false);
    harness.world.expire_session();
    harness.until("the service has a new session", || {
        harness.world.sessions() == 2
    });
    let click = harness.world.click(HOME, message, &control);
    harness.until("the click is answered", || {
        harness.world.callback(click).is_some()
    });
    let answer = harness.world.callback(click).unwrap();
    assert!(
        answer
            .body
            .to_string()
            .contains("이 대화에서는 더 이상 카드를 쓸 수 없습니다")
    );
}

#[test]
fn a_thread_is_named_after_its_message_and_mail_after_its_author() {
    let harness = Harness::started();
    harness.world.clear_seen();
    harness
        .world
        .say(HOME, "\n  Fix the login page  \nIt fails.");
    harness.until("the message arrives", || harness.received("> It fails."));
    let request = harness
        .world
        .seen()
        .into_iter()
        .find(|seen| seen.target.ends_with("/threads"))
        .unwrap();
    assert_eq!(request.body["name"], "Fix the login page");
    let mail = harness.inbox().pop().unwrap();
    assert_eq!(mail["label"], "Person Name (Discord)");
}

#[test]
fn a_surface_stays_between_the_texts_around_it() {
    let harness = Harness::started();
    let body = format!("Before.\n{}\nAfter.", create("board"));
    harness.delivered(harness.mail(AGENT, "home", &body));
    let posts = harness.world.posts(HOME);
    let position = |text: &str| {
        posts
            .iter()
            .position(|(_, body)| body.to_string().contains(text))
            .unwrap()
    };
    assert!(position("Before.") < position("board is open"));
    assert!(position("board is open") < position("After."));
}

#[test]
fn another_session_learns_who_owns_a_surface() {
    let harness = Harness::started();
    harness.surface("board");
    harness.delivered(harness.mail(HELPER, "home", &update("board", "taken over")));
    harness.until("the sender gets the error", || {
        harness.inbox().iter().any(|mail| {
            mail["to"] == HELPER && mail["body"].as_str().unwrap().contains("belongs to agent")
        })
    });
    assert!(!harness.shows(HOME, "taken over"));
}

#[test]
fn a_surface_whose_session_is_gone_is_disabled() {
    let harness = Harness::started();
    let message = harness.surface("board");
    std::fs::write(harness.path("agents"), format!("{HELPER}\n")).unwrap();
    harness
        .world
        .click(HOME, message, &harness.control(message));
    harness.until("the person is told", || {
        harness.shows(HOME, "agent 세션이 끝나 선택이 전달되지 않았습니다.")
    });
    harness.until("the controls are disabled", || {
        let posts = harness.world.posts(HOME);
        let (_, body) = posts.iter().find(|(id, _)| *id == message).unwrap();
        body[1]["components"][0]["disabled"] == true
    });
}

#[test]
fn a_surface_from_a_session_without_an_address_is_reported_in_the_channel() {
    let harness = Harness::started();
    let body = format!("Plain text.\n{}", create("board"));
    harness.delivered(harness.queue(None, "home", &body, 1));
    harness.until("the notice is posted", || {
        harness.shows(HOME, "without an address")
    });
    assert!(harness.shows(HOME, "Plain text."));
    assert!(!harness.shows(HOME, "board is open"));
}

#[test]
fn a_stopped_relay_is_reported_in_the_channel() {
    let harness = Harness::started();
    harness.queue(Some(AGENT), "home", "from the future", 9);
    harness.until("the notice is posted", || {
        harness.shows(HOME, "stopped exchanging messages")
    });
}

#[test]
fn a_person_learns_about_a_rejection_without_reactions() {
    let harness = Harness::started();
    harness.roster("lost live");
    harness.world.fault(Fault::refuse(
        "PUT",
        format!("/channels/{HOME}/messages/"),
        403,
        50_013,
    ));
    let thread = harness.world.say(HOME, "is anyone there");
    harness.until("the rejection is explained", || {
        harness.shows(thread, "이 글이 세션에 전달되지 않았습니다.")
    });
}

#[test]
fn a_message_from_another_channel_is_ignored() {
    let harness = Harness::started();
    harness.world.say(ELSEWHERE, "said elsewhere");
    harness.world.say(HOME, "said at home");
    harness.until("the home message arrives", || {
        harness.received("> said at home")
    });
    harness.until("the other channel is checked", || {
        harness.requests("GET", &format!("/channels/{ELSEWHERE}")) > 0
    });
    assert!(!harness.received("said elsewhere"));
}

#[test]
fn a_thread_deleted_while_connected_is_not_read_again() {
    let mut harness = Harness::started();
    let thread = harness.conversation("short-lived");
    harness.world.delete_thread(thread, true);
    harness.settle();
    harness.stop();
    harness.world.expire_session();
    harness.world.clear_seen();
    harness.start();
    harness
        .world
        .write(HOME, "after the deletion", Duration::ZERO);
    harness.until("the home message arrives", || {
        harness.received("> after the deletion")
    });
    assert_eq!(harness.requests("GET", &format!("/channels/{thread}")), 0);
}

#[test]
fn a_deleted_thread_takes_its_surfaces_along() {
    let harness = Harness::started();
    let thread = harness.conversation("with a screen");
    harness.surface("board");
    let opened = harness.mail(AGENT, &format!("c{thread}"), &create("inner"));
    harness.delivered(opened);
    assert!(harness.shows(thread, "inner is open"));
    harness.world.delete_thread(thread, true);
    harness.until("its surface is gone", || harness.stored() == ["board"]);
}

#[test]
fn a_thread_deleted_during_downtime_takes_its_surfaces_along() {
    let mut harness = Harness::started();
    let thread = harness.conversation("with a screen");
    harness.surface("board");
    let opened = harness.mail(AGENT, &format!("c{thread}"), &create("inner"));
    harness.delivered(opened);
    harness.stop();
    harness.world.delete_thread(thread, false);
    harness.world.expire_session();
    harness.start();
    harness.until("its surface is gone", || harness.stored() == ["board"]);
}

#[test]
fn only_a_send_that_may_have_reached_discord_is_searched_for() {
    let harness = Harness::new();
    let discord = harness.discord();
    let mut store = Store::open(&harness.path("sends.sqlite")).unwrap();
    let long_ago = now_ms().unwrap() - 120_000;
    let mut send = |origin: &str| {
        let send = store
            .reserve_send(origin, &HOME.to_string(), origin, long_ago, None)
            .unwrap();
        let marker = SendMarker::new(send.marker).unwrap();
        store
            .stage_send(send.marker, &render_plain_text(origin, marker), None)
            .unwrap();
        send.marker
    };
    let (delayed, lost) = (send("delayed"), send("lost"));
    let (refused, unreadable, ahead) = (send("refused"), send("unreadable"), send("ahead"));
    let attempt = |marker| {
        let send = store.send(marker).unwrap().unwrap();
        let body = staged_body(&send).unwrap();
        confirm(&store, &discord, &send, (&body).into())
            .map(|receipt| receipt.map(|receipt| receipt.id))
    };
    let posts = format!("/channels/{HOME}/messages");

    harness
        .world
        .fault(Fault::refuse("POST", &posts, 429, 0).times(4));
    attempt(delayed).unwrap_err();
    assert!(
        attempt(delayed).unwrap().is_some(),
        "nothing reached Discord"
    );

    harness.world.fault(Fault::refuse("POST", &posts, 502, 0));
    harness.world.fault(Fault::refuse("GET", &posts, 503, 0));
    attempt(lost).unwrap_err();
    assert!(store.send(lost).unwrap().unwrap().attempted_ms.is_some());
    harness.world.heal();
    store.set_send_attempt(lost, Some(long_ago)).unwrap();
    assert_eq!(attempt(lost).unwrap(), None);

    // A refusal says nothing about the request before it.
    let refuse = |method, status| {
        harness
            .world
            .fault(Fault::refuse(method, &posts, status, 0).times(1));
    };
    refuse("POST", 502);
    refuse("POST", 403);
    assert_eq!(attempt(refused).unwrap(), None);
    refuse("POST", 502);
    refuse("POST", 403);
    refuse("GET", 403);
    assert_eq!(attempt(unreadable).unwrap(), None);
    assert_eq!(harness.world.posts(HOME).len(), 1);

    // The clock was set back after the request.
    store
        .set_send_attempt(ahead, Some(now_ms().unwrap() + 120_000))
        .unwrap();
    assert_eq!(attempt(ahead).unwrap(), None);
}

#[test]
fn a_surface_that_was_given_up_is_not_posted_after_a_restart() {
    let mut harness = Harness::started();
    harness.world.fault(Fault::refuse("POST", SPOKEN, 429, 0));
    let seq = harness.mail(AGENT, "home", &create("board"));
    let state = harness.path("discord.sqlite");
    harness.until("the surface is stored", || {
        !Store::open(&state).unwrap().surfaces().unwrap().is_empty()
    });
    harness.stop();
    let store = Store::open(&state).unwrap();
    let marker = store.surfaces().unwrap()[0].1["marker"].as_u64().unwrap();
    store
        .mark_send_uncertain(u32::try_from(marker).unwrap())
        .unwrap();
    drop(store);
    harness.world.heal();
    harness.start();
    harness.delivered(seq);
    harness.settle();
    harness.until("the reader knows to check before asking again", || {
        harness.shows(HOME, "카드가 도착했는지 확인할 수 없습니다")
    });
    assert_eq!(harness.world.posts(HOME).len(), 1);
    assert!(!harness.shows(HOME, "board is open"));
    assert_eq!(
        Store::open(&state).unwrap().surfaces().unwrap(),
        [],
        "the surface has ended"
    );
    harness.until("the owner learns about it", || {
        harness
            .inbox()
            .iter()
            .any(|mail| mail["to"] == AGENT && mail["body"].to_string().contains("board"))
    });
}
