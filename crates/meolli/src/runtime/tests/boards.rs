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
        self.find(place, "## 질문").unwrap()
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
    json!({"token":token,"user_queue":["Which domain?"],"teams":[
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
        let texts: Vec<_> = body
            .as_array()
            .unwrap()
            .iter()
            .map(|part| part["content"].as_str().unwrap().to_owned())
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
    harness.until("the card arrives", || harness.shows(dm, "## 질문"));
    let id = harness.find(dm, "## 질문").unwrap();
    let card = harness.card(dm, id);
    let (title, rest) = card.split_once('\n').unwrap();
    assert_eq!(title, "## 질문 1 · 멈춤 1 · 진행 1 · 대기 1");
    let (state, rest) = rest.split_once('\n').unwrap();
    assert!(state.starts_with("-# 마지막 변경 <t:"), "{state}");
    assert!(state.ends_with(":R> · 자동 갱신"), "{state}");
    assert_eq!(
        rest,
        "**답을 기다리는 질문 1개**\n- Which domain\\?\n\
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
    harness.until("the card follows", || {
        harness.shows(dm, "멈춤 1 · 진행 1 · 대기 0")
    });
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
    let old = harness.find(dm, "## 질문").unwrap();
    let thread = harness.conversation("elsewhere");
    harness.world.say(thread, "!board");
    harness.until("the second card", || {
        harness.shows(thread, "진행 0 · 대기 1")
    });
    harness.until("the first card ends", || harness.shows(dm, "지난 현황판"));
    let new = harness.find(thread, "## 질문").unwrap();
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
        harness.shows(dm, "갱신이 멈췄습니다")
    });
    assert!(harness.shows(dm, "진행 0 · 대기 1"));
    std::fs::remove_file(harness.path("old-gaebu")).unwrap();
    harness.within(Duration::from_secs(40), "the card follows again", || {
        harness.shows(dm, "진행 0 · 대기 0")
    });
    assert!(!harness.shows(dm, "갱신이 멈췄습니다"));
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
        harness.shows(dm, "갱신이 멈췄습니다")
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
