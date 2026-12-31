//! The card with the work of the Gaebu teams.

use super::*;

impl Harness {
    /// How often `gaebu` said that nothing has changed.
    fn quiet(&self) -> usize {
        std::fs::read_to_string(self.path("quiet"))
            .unwrap_or_default()
            .lines()
            .count()
    }

    /// The card with one piece of work, posted by the owner.
    fn follow_work_in(&self, place: u64) -> u64 {
        self.plan(&work("1", &[("Launch", "ready")], &[]));
        self.world.say(place, "!board");
        self.until("the card arrives", || self.shows(place, "진행 0 · 대기 1"));
        self.find(place, "## 답할 것").unwrap()
    }
}

/// What Gaebu prints: open work as (title, stage), and finished titles.
fn work(token: &str, open: &[(&str, &str)], finished: &[&str]) -> String {
    let items: Vec<_> = open
        .iter()
        .map(|(title, stage)| {
            json!({"title":title,"stage":stage,"dispatches":[
                {"status":"accepted","assignee":{"id":"m-1"}}]})
        })
        .collect();
    let finished: Vec<_> = (1..)
        .zip(finished)
        .map(|(at, title)| json!({"title":title,"at":at,"workers":[HELPER]}))
        .collect();
    let members = json!([{"id":"m-1","alias":AGENT,"binding":"bound"}]);
    json!({"token":token,"user_queue":[format!("e-1 {HELPER} (shop): Which domain?")],"teams":[
        {"name":"shop","bus":[{"members":members}],
         "schedule":{"items":items,"finished":finished}},
        {"name":"idle","bus":[],"schedule":null}]})
    .to_string()
}

impl Harness {
    fn plan(&self, board: &str) {
        std::fs::write(self.path("board.new"), board).unwrap();
        std::fs::rename(self.path("board.new"), self.path("board")).unwrap();
    }

    fn edits(&self, place: u64, message: u64) -> usize {
        self.requests("PATCH", &format!("/channels/{place}/messages/{message}"))
    }

    fn card(&self, place: u64, message: u64) -> String {
        let posts = self.world.posts(place);
        let (_, body) = posts.into_iter().find(|(id, _)| *id == message).unwrap();
        let texts: Vec<_> = body[0]["components"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|part| part["content"].as_str())
            .collect();
        texts.join("\n")
    }
}

#[test]
fn one_card_follows_the_work_also_through_a_restart() {
    let mut harness = Harness::started();
    let dm = direct(PERSON);
    let first = [
        ("Fix *the* checkout", "working"),
        ("Pick a host", "blocked"),
        ("Launch", "dependency_wait"),
    ];
    harness.plan(&work("1", &first, &["Draw the logo", "Write the copy"]));
    harness.world.say(dm, "!board");
    harness.until("the card arrives", || harness.shows(dm, "## 답할 것"));
    let id = harness.find(dm, "## 답할 것").unwrap();
    let card = harness.card(dm, id);
    let (title, rest) = card.split_once('\n').unwrap();
    assert_eq!(title, "## 답할 것 1개 · 멈춘 일 1개");
    let (rest, state) = rest.rsplit_once('\n').unwrap();
    let counts = "-# 답할 것 1 · 멈춤 1 · 진행 1 · 대기 1 · 마지막 변경 <t:";
    assert!(state.starts_with(counts), "{state}");
    assert!(state.ends_with(":R>"), "{state}");
    assert_eq!(
        rest,
        "- `@helper` · Which domain\\?\n\
         **멈춘 일 1개**\n- Pick a host · `@agent` · 막힘\n\
         **진행 중 1개**\n- Fix \\*the\\* checkout · `@agent`\n\
         **대기 중 1개**\n- Launch · 앞 일을 기다림\n\
         **지난 24시간에 끝난 일 2개**\n- Write the copy · `@helper`\n- Draw the logo · `@helper`"
    );

    // Neither quiet nor a change that the card does not show costs an edit.
    let quiet = harness.quiet();
    harness.until("quiet time passes", || harness.quiet() > quiet + 3);
    harness.plan(&work("2", &first, &["Draw the logo", "Write the copy"]));
    let quiet = harness.quiet();
    harness.until("the change is read", || harness.quiet() > quiet + 1);
    harness.plan(&work("3", &first[..2], &["Launch"]));
    harness.until("the card follows", || harness.shows(dm, "진행 1 · 대기 0"));
    assert_eq!(harness.edits(dm, id), 1);

    harness.stop();
    harness.plan(&work("4", &first[..1], &[]));
    harness.start();
    harness.until("the card is caught up", || {
        harness.shows(dm, "멈춤 0 · 진행 1 · 대기 0")
    });
    assert_eq!(harness.world.posts(dm).len(), 1);
    assert_eq!(harness.edits(dm, id), 2);
    assert!(!harness.received("> !board"));
}

#[test]
fn the_card_moves_to_where_it_was_last_asked_for() {
    let harness = Harness::started();
    let dm = direct(PERSON);
    harness.plan(&work("1", &[("Launch", "ready")], &[]));
    harness.world.say(dm, "!board");
    harness.until("the first card", || harness.shows(dm, "진행 0 · 대기 1"));
    let old = harness.find(dm, "## 답할 것").unwrap();
    let thread = harness.conversation("elsewhere");
    harness.world.say(thread, "!board");
    harness.until("the second card", || {
        harness.shows(thread, "진행 0 · 대기 1")
    });
    harness.until("the first card ends", || harness.shows(dm, "지난 현황판"));
    let new = harness.find(thread, "## 답할 것").unwrap();
    let edits = harness.edits(dm, old);

    harness.plan(&work("2", &[], &["Launch"]));
    harness.until("the second card follows", || {
        harness.shows(thread, "진행 0 · 대기 0")
    });
    assert_eq!(harness.edits(dm, old), edits);

    // Deleting the card is how a person ends it.
    harness.world.delete_message(thread, new);
    harness.plan(&work("3", &[("Rest", "ready")], &[]));
    harness.until("the last try", || harness.edits(thread, new) == 2);
    harness.plan(&work("4", &[("Sleep", "ready")], &[]));
    harness.settle();
    assert_eq!(harness.edits(thread, new), 2);
}

#[test]
fn a_missing_board_says_why_and_a_standing_one_says_so() {
    let mut harness = Harness::new();
    harness.people.push(OTHER);
    harness.start();
    harness.settle();
    std::fs::write(harness.path("old-gaebu"), "").unwrap();
    let thread = harness.conversation("shared");
    harness.world.say_as(OTHER, thread, "!board");
    harness.until("only the owner may ask", || {
        harness.shows(thread, "소유자만")
    });
    let dm = direct(PERSON);
    harness.world.say(dm, "!board");
    harness.until("the version is named", || {
        harness.shows(dm, "gaebu 0.13.0 이상")
    });

    std::fs::remove_file(harness.path("old-gaebu")).unwrap();
    harness.plan(&work("1", &[("Launch", "ready")], &[]));
    harness.world.say(dm, "!board");
    harness.until("the card", || harness.shows(dm, "진행 0 · 대기 1"));
    std::fs::write(harness.path("old-gaebu"), "").unwrap();
    harness.plan(&work("2", &[], &[]));
    harness.within(Duration::from_secs(40), "the card stands still", || {
        harness.shows(dm, "갱신 멈춤")
    });
    assert!(harness.shows(dm, "진행 0 · 대기 1"));
    std::fs::remove_file(harness.path("old-gaebu")).unwrap();
    harness.within(Duration::from_secs(40), "the card follows again", || {
        harness.shows(dm, "진행 0 · 대기 0")
    });
    assert!(!harness.shows(dm, "갱신 멈춤"));
}

#[test]
fn a_refused_edit_is_tried_again() {
    let harness = Harness::started();
    let dm = direct(PERSON);
    let id = harness.follow_work_in(dm);
    let route = format!("/channels/{dm}/messages/{id}");
    for (status, code) in [(429, 30_046), (403, 50_001)] {
        harness
            .world
            .fault(Fault::refuse("PATCH", &route, status, code).times(1));
    }
    harness.plan(&work("2", &[], &["Launch"]));
    harness.until("the card catches up", || {
        harness.shows(dm, "진행 0 · 대기 0")
    });
    assert_eq!(harness.edits(dm, id), 3);
}

#[test]
fn a_board_that_does_not_arrive_is_reported_and_holds_back_nothing() {
    // Discord refuses the post, or does not say whether it took it.
    for (status, code, times) in [(400, 50_035, 1), (503, 0, 2)] {
        let harness = Harness::started();
        let dm = direct(PERSON);
        harness.plan(&work("1", &[("Launch", "ready")], &[]));
        let posts = format!("/channels/{dm}/messages");
        harness
            .world
            .fault(Fault::refuse("POST", posts, status, code).times(times));
        harness.world.say(dm, "!board");
        harness.until("the person learns it", || {
            harness.shows(dm, "현황판을 올리지 못했습니다")
        });
        harness.world.say(dm, "go on");
        harness.until("the next message arrives", || harness.received("> go on"));
    }
}

#[test]
fn a_gaebu_that_hangs_is_reported() {
    let harness = Harness::started();
    let dm = direct(PERSON);
    harness.follow_work_in(dm);
    std::fs::write(harness.path("stuck-gaebu"), "").unwrap();
    harness.within(Duration::from_secs(40), "the card stands still", || {
        harness.shows(dm, "갱신 멈춤")
    });
}

#[test]
fn an_old_card_that_cannot_be_ended_does_not_stop_the_new_one() {
    let harness = Harness::started();
    let dm = direct(PERSON);
    let old = harness.follow_work_in(dm);
    let route = format!("/channels/{dm}/messages/{old}");
    harness.world.fault(Fault::refuse("PATCH", route, 503, 0));
    let thread = harness.conversation("elsewhere");
    let new = harness.follow_work_in(thread);
    harness.until("the old card is tried", || harness.edits(dm, old) > 0);
    harness.plan(&work("2", &[], &["Launch"]));
    harness.until("the new card follows", || {
        harness.shows(thread, "진행 0 · 대기 0")
    });
    assert_eq!(harness.edits(thread, new), 1);
    harness.world.heal();
    harness.within(Duration::from_secs(70), "the old card ends", || {
        harness.shows(dm, "지난 현황판")
    });
}

#[test]
fn a_card_in_an_archived_thread_follows_until_its_room_closes() {
    let harness = Harness::started();
    let room = harness.room(AGENT, "I am here.");
    let id = harness.follow_work_in(room);
    // Discord takes no edit in an archived thread.
    let archive = || {
        let route = format!("/channels/{room}/messages/{id}");
        let archived = Fault::refuse("PATCH", route, 400, 50_083);
        harness.world.fault(archived.times(1));
        harness.world.archive_thread(room);
    };
    archive();
    harness.plan(&work("2", &[], &["Launch"]));
    harness.until("the card follows", || {
        harness.shows(room, "진행 0 · 대기 0")
    });

    assert!(!harness.world.archived().contains(&room));

    archive();
    harness.delivered(harness.mail(AGENT, &format!("back-c{room}"), "bye"));
    harness.until("the card ends", || {
        harness.shows(room, "현황판도 끝났습니다")
    });
    harness.until("the room stays away", || {
        harness.world.archived().contains(&room)
    });
}

impl Harness {
    /// What Claude says about its sessions, each as (session, status, what it waits for).
    fn claude(&self, sessions: &[(&str, &str, Option<&str>)]) {
        let sessions: Vec<_> = sessions
            .iter()
            .map(|(id, status, on)| json!({"sessionId":id,"status":status,"waitingFor":on}))
            .collect();
        std::fs::write(self.path("activity.new"), json!(sessions).to_string()).unwrap();
        std::fs::rename(self.path("activity.new"), self.path("activity")).unwrap();
    }

    fn colour(&self, place: u64, message: u64) -> Value {
        let posts = self.world.posts(place);
        let (_, body) = posts.into_iter().find(|(id, _)| *id == message).unwrap();
        body[0]["accent_color"].clone()
    }
}

/// A board on which nothing waits.
fn quiet_board(token: &str) -> String {
    json!({"token":token,"teams":[]}).to_string()
}

#[test]
fn a_session_that_waits_in_its_terminal_is_on_the_card_until_it_goes_on() {
    let harness = Harness::started();
    let dm = direct(PERSON);
    harness.roster("agent live /work/secret-name one\nhelper live /work/project two");
    harness.claude(&[
        ("one", "busy", None),
        ("two", "waiting", Some("dialog open")),
    ]);
    harness.plan(&quiet_board("1"));
    harness.world.say(dm, "!board");
    harness.until("the card arrives", || harness.shows(dm, "## 답할 것 없음"));
    let id = harness.find(dm, "## 답할 것").unwrap();
    let calm = harness.colour(dm, id);

    harness.claude(&[
        ("one", "waiting", Some("input needed")),
        ("two", "waiting", Some("sandbox request")),
        ("three", "waiting", None),
    ]);
    harness.until("the card shows who waits", || {
        harness.shows(dm, "## 답할 것 3개")
    });
    let card = harness.card(dm, id);
    let rows = "## 답할 것 3개\n- `@agent` · PC 터미널에서 답을 기다림\n\
                - `@helper` · PC 터미널에서 허락을 기다림\n\
                - 이름 없는 세션 · PC 터미널에서 답을 기다림\n";
    assert!(card.starts_with(rows), "{card}");
    assert!(!card.contains("secret-name"));
    assert_ne!(harness.colour(dm, id), calm);

    harness.claude(&[("one", "busy", None), ("two", "idle", None)]);
    harness.until("nobody waits any more", || {
        harness.shows(dm, "## 답할 것 없음")
    });
    assert_eq!(harness.colour(dm, id), calm);
    assert_eq!(harness.edits(dm, id), 2);
}

#[test]
fn a_card_that_cannot_see_the_sessions_says_so() {
    let harness = Harness::started();
    let dm = direct(PERSON);
    harness.claude(&[("agent", "waiting", Some("input needed"))]);
    harness.plan(&quiet_board("1"));
    harness.world.say(dm, "!board");
    harness.until("the card arrives", || harness.shows(dm, "## 답할 것 1개"));
    let id = harness.find(dm, "## 답할 것").unwrap();
    std::fs::write(harness.path("activity"), "an error").unwrap();
    harness.until("the card is unsure", || {
        harness.shows(dm, "## 답할 것 없음 · 읽지 못한 기록 1개")
    });
    let unsure = harness.colour(dm, id);
    harness.claude(&[("agent", "idle", None)]);
    harness.until("the card is sure again", || {
        !harness.shows(dm, "읽지 못한 기록")
    });
    assert!(harness.shows(dm, "## 답할 것 없음"));
    assert_ne!(harness.colour(dm, id), unsure);
}

#[test]
fn an_approval_in_a_direct_message_can_be_opened_from_elsewhere() {
    let harness = Harness::started();
    let dm = direct(PERSON);
    harness.world.say(dm, "hello");
    harness.until("the owner has written", || harness.received("> hello"));
    let request = crate::approval::Request {
        command: "true",
        target: "me/site",
        folder: "/work/site",
        note: "Nothing is lost.",
    };
    let id = crate::approval::new_id().unwrap();
    harness.delivered(harness.mail(AGENT, "user", &request.card(&id).unwrap()));
    let asked = harness.find(dm, "me/site").unwrap();
    let link = format!("https://discord.com/channels/@me/{dm}/{asked}");
    harness.plan(&quiet_board("1"));
    let thread = harness.conversation("elsewhere");
    harness.world.say(thread, "!board");
    harness.until("the link is on the card", || harness.shows(thread, &link));

    // Nobody can answer where the bot no longer reaches.
    let place = format!("/channels/{dm}");
    harness
        .world
        .fault(Fault::refuse("GET", place, 403, 50_001));
    harness.plan(&quiet_board("2"));
    harness.until("the card is off the board", || {
        harness.shows(thread, "## 답할 것 없음")
    });
}

#[test]
fn a_background_session_that_is_blocked_waits() {
    let harness = Harness::started();
    let dm = direct(PERSON);
    // Without a process there is no status.
    let sessions = json!([
        {"id":"a1","kind":"background","state":"blocked","sessionId":"agent"},
        {"id":"b2","kind":"background","state":"working"}]);
    std::fs::write(harness.path("activity"), sessions.to_string()).unwrap();
    harness.plan(&quiet_board("1"));
    harness.world.say(dm, "!board");
    harness.until("the card shows who waits", || {
        harness.shows(dm, "## 답할 것 1개")
    });
    assert!(harness.shows(dm, "`@agent` · PC 터미널에서 답을 기다림"));
}

#[test]
fn an_unanswered_approval_leads_to_its_card() {
    let harness = Harness::started();
    let dm = direct(PERSON);
    let request = crate::approval::Request {
        command: "git push --force origin main",
        target: "me/site",
        folder: "/work/site",
        note: "Three commits are lost.",
    };
    let id = crate::approval::new_id().unwrap();
    harness.delivered(harness.mail(AGENT, "home", &request.card(&id).unwrap()));
    // Another surface that a session gave a similar name.
    harness.delivered(harness.mail(AGENT, "home", &create("approval_report")));
    let asked = harness.find(HOME, request.command).unwrap();
    harness.plan(&quiet_board("1"));
    harness.world.say(dm, "!board");
    harness.until("the card shows the approval", || {
        harness.shows(dm, "## 답할 것 1개")
    });
    let id = harness.find(dm, "## 답할 것").unwrap();
    let card = harness.card(dm, id);
    let link = format!(
        "- `@agent` · [실행할지 묻는 카드 열기](https://discord.com/channels/{GUILD}/{HOME}/{asked})"
    );
    assert!(card.contains(&link), "{card}");
    assert!(!card.contains(request.command) && !card.contains(request.target));

    // A session that has ended waits for nobody.
    harness.roster("agent gone\nhelper live");
    harness.until("the session has ended", || {
        harness.shows(dm, "## 답할 것 없음")
    });
    harness.roster("agent live\nhelper live");
    harness.until("the session is back", || {
        harness.shows(dm, "## 답할 것 1개")
    });

    let posts = harness.world.posts(HOME);
    let (_, body) = posts.iter().find(|(id, _)| *id == asked).unwrap();
    let row = body[0]["components"].as_array().unwrap().last().unwrap();
    let run = row["components"][0]["custom_id"].as_str().unwrap();
    harness.world.click(HOME, asked, run);
    harness.until("the answer takes it off", || {
        harness.shows(dm, "## 답할 것 없음")
    });
}

#[cfg(unix)]
#[test]
fn a_codex_thread_that_waits_is_on_the_card() {
    use std::os::unix::net::UnixListener;
    use tokio_tungstenite::tungstenite::{Message, accept};

    let harness = Harness::started();
    let dm = direct(PERSON);
    harness.roster(
        "agent live /work/project thread-1 codex active\n\
         helper live /work/project thread-2 codex active\n\
         third live /work/project thread-3 codex active\n\
         fourth live /work/project thread-4 codex idle",
    );
    let listener = UnixListener::bind(harness.path("control.sock")).unwrap();
    let _server = std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut socket = accept(stream.unwrap()).unwrap();
            while let Ok(request) = socket.read() {
                let Ok(call) = serde_json::from_str::<Value>(request.to_text().unwrap()) else {
                    break;
                };
                let result = match call["method"].as_str().unwrap() {
                    "initialize" => json!({}),
                    "initialized" => continue,
                    "thread/read" => {
                        let flags = match call["params"]["threadId"].as_str().unwrap() {
                            "thread-1" => json!(["waitingOnApproval"]),
                            "thread-2" => json!(["waitingOnUserInput"]),
                            "thread-3" => json!([]),
                            other => panic!("{other} is idle"),
                        };
                        json!({"thread":{"status":{"type":"active","activeFlags":flags}}})
                    }
                    other => panic!("unexpected call: {other}"),
                };
                let reply = json!({"id":call["id"],"result":result});
                socket.send(Message::text(reply.to_string())).unwrap();
            }
        }
    });
    harness.plan(&quiet_board("1"));
    harness.world.say(dm, "!board");
    harness.until("the card shows who waits", || {
        harness.shows(dm, "## 답할 것 2개")
    });
    assert!(harness.shows(dm, "`@agent` · PC 터미널에서 허락을 기다림"));
    assert!(harness.shows(dm, "`@helper` · PC 터미널에서 답을 기다림"));
}

#[test]
fn a_card_of_an_earlier_version_is_taken_over() {
    let mut harness = Harness::started();
    let dm = direct(PERSON);
    let id = harness.follow_work_in(dm);
    harness.stop();
    let store = Store::open(&harness.path("discord.sqlite")).unwrap();
    let card = store.boards().unwrap().remove(0);
    let old = json!({"components":[
        {"id":card.marker,"type":10,"content":"## 질문 1 · 멈춤 0\n-# 마지막 변경 <t:1:R> · 자동 갱신"},
        {"type":10,"content":"**대기 중 1개**\n- Launch"}]});
    store.save_panel(card.marker, &old).unwrap();
    drop(store);
    std::fs::write(harness.path("old-gaebu"), "").unwrap();
    harness.start();
    harness.settle();
    std::fs::remove_file(harness.path("old-gaebu")).unwrap();
    harness.plan(&work("2", &[], &["Launch"]));
    harness.within(Duration::from_secs(40), "the card follows", || {
        harness.shows(dm, "진행 0 · 대기 0")
    });
    assert!(harness.shows(dm, "## 답할 것 1개"));
    assert_eq!(harness.world.posts(dm).len(), 1);
    assert_eq!(harness.edits(dm, id), 1);
}
