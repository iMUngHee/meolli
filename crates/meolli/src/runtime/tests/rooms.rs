//! Rooms: shared threads while the user is away.

use std::time::Duration;

use meolli_discord_fake::world::{Fault, HOME, PERSON, SPOKEN};
use meolli_store::{ReplyState, Store};
use serde_json::json;

use super::super::relay::project;
use super::super::relay_delivery::show_reply;
use super::{AGENT, HELPER, Harness, OTHER, create};

const MARK: &str = "meolli room: your user ";

impl Harness {
    /// Opens a session's room and returns its thread.
    pub(super) fn room(&self, session: &str, text: &str) -> u64 {
        self.delivered(self.mail(session, "away", text));
        self.world
            .threads()
            .into_iter()
            .find(|thread| self.shows(*thread, text))
            .expect("the room shows the text")
    }

    /// The mail that carries a text a person wrote.
    fn quoted(&self, text: &str) -> serde_json::Value {
        let line = format!("> {text}");
        let find = || {
            self.inbox()
                .into_iter()
                .find(|mail| mail["body"].as_str().unwrap().lines().any(|l| l == line))
        };
        self.until(&format!("{text} arrives"), || find().is_some());
        find().unwrap()
    }

    fn marked(&self, text: &str) -> bool {
        self.quoted(text)["body"].as_str().unwrap().contains(MARK)
    }

    pub(super) fn refused(&self, seq: usize) {
        self.until(&format!("mail {seq} has a result"), || {
            self.status(seq).is_some()
        });
        assert_eq!(self.status(seq).as_deref(), Some("rejected"));
    }
}

#[test]
fn a_session_opens_one_room_and_learns_its_address() {
    let harness = Harness::started();
    let room = harness.room(AGENT, "I am fixing the tests.");
    assert!(harness.shows(HOME, "**agent · project**"));
    assert!(harness.shows(HOME, "방 전체에 전달됩니다."));
    assert!(harness.shows(HOME, "한 세션에만 보내려면 `@이름`"));
    assert_eq!(harness.room(AGENT, "They pass now."), room);
    let follow = format!("/channels/{room}/thread-members/{PERSON}");
    assert_eq!(harness.requests("PUT", &follow), 1);
    let mentions: Vec<_> = harness
        .world
        .seen()
        .into_iter()
        .filter(|seen| {
            seen.method == "POST"
                && seen.body["allowed_mentions"] == json!({"users":[PERSON.to_string()]})
        })
        .collect();
    assert_eq!(mentions.len(), 1);
    assert!(
        mentions[0]
            .body
            .to_string()
            .contains(&format!("<@{PERSON}> I am fixing the tests."))
    );
    assert!(
        mentions[0]
            .target
            .starts_with(&format!("{SPOKEN}?thread_id={room}&"))
    );
    harness.until("the session learns the address", || {
        harness.received(&format!("meolli room: open at c{room}@discord"))
    });
    assert!(harness.received("until they tell you to close or leave it"));
}

#[test]
fn what_the_user_writes_in_a_room_is_marked_for_its_session_only() {
    let mut harness = Harness::new();
    harness.people.push(OTHER);
    harness.start();
    harness.settle();
    let first = harness.room(AGENT, "first room");
    let second = harness.room(HELPER, "second room");
    harness.world.say(first, "helper: go on");
    harness.world.say(second, "stop there");
    harness.world.say_as(OTHER, first, "me too");
    harness.world.say(HOME, "a public topic");

    let mail = harness.quoted("helper: go on");
    assert_eq!(mail["to"], AGENT);
    assert_eq!(mail["from"], format!("c{first}"));
    assert!(harness.marked("helper: go on"));
    assert_eq!(harness.quoted("stop there")["to"], HELPER);
    assert!(harness.marked("stop there"));
    assert_eq!(harness.quoted("me too")["to"], AGENT);
    assert!(!harness.marked("me too"));
    assert!(!harness.marked("a public topic"));
}

#[test]
fn a_closed_room_stays_closed() {
    let harness = Harness::started();
    let room = harness.room(AGENT, "opening words");
    harness.delivered(harness.mail(AGENT, &format!("back-c{room}"), "See you in the terminal."));
    assert!(harness.shows(room, "See you in the terminal."));
    assert!(harness.world.archived().contains(&room));
    assert!(harness.shows(HOME, "**agent · project**\\n-# 이 방은 닫혔습니다."));
    assert!(!harness.shows(HOME, "스레드에 쓰면"));

    harness.refused(harness.mail(AGENT, &format!("c{room}"), "a late answer"));
    harness.refused(harness.mail(AGENT, &format!("back-c{room}"), "again"));
    assert!(harness.world.archived().contains(&room));
    assert!(!harness.shows(room, "a late answer"));

    harness.world.say(room, "are you there");
    harness.until("the room says that it is closed", || {
        harness.shows(room, "이 방은 닫혔습니다")
    });
    harness.settle();
    assert!(!harness.received("> are you there"));
    assert!(harness.world.archived().contains(&room));
    let next = harness.room(AGENT, "the next time");
    assert_ne!(next, room);
    harness.refused(harness.mail(AGENT, &format!("back-c{room}"), "a stale goodbye"));
    assert!(!harness.world.archived().contains(&next));
}

#[test]
fn a_room_does_not_pass_to_another_session() {
    let harness = Harness::started();
    let room = harness.room(AGENT, "opening words");
    harness.refused(harness.mail(HELPER, &format!("c{room}"), "let me in"));
    harness.roster("helper live\nagent gone");
    harness.world.say(room, "go on");
    harness.until("the room says that its session ended", || {
        harness.shows(room, "agent 세션이 끝나 글이 전달되지 않았습니다.")
    });
    harness.settle();
    assert!(!harness.received("> go on"));
    harness.roster("agent live");
    harness.world.say(room, "and now");
    harness.until("the room stays closed", || {
        harness.shows(room, "이 방은 닫혔습니다")
    });
}

#[test]
fn a_click_in_a_room_is_marked_and_a_closed_room_has_no_controls() {
    let harness = Harness::started();
    let room = harness.room(AGENT, "opening words");
    harness.delivered(harness.mail(AGENT, &format!("c{room}"), &create("board")));
    let message = harness.find(room, "board is open").unwrap();
    let control = harness.control_in(room, message);
    harness.world.click(room, message, &control);
    harness.until("the click arrives", || {
        harness.inbox().iter().any(|mail| {
            let body = mail["body"].as_str().unwrap();
            body.starts_with("meolli action") && body.contains("your user pressed this")
        })
    });
    harness.delivered(harness.mail(AGENT, &format!("back-c{room}"), "Done."));
    let (_, body) = harness
        .world
        .posts(room)
        .into_iter()
        .find(|(id, _)| *id == message)
        .unwrap();
    assert_eq!(body[1]["components"][0]["disabled"], true);
    assert!(harness.world.archived().contains(&room));
}

#[test]
fn an_interrupted_opening_leaves_one_room() {
    let harness = Harness::started();
    harness
        .world
        .fault(Fault::refuse("POST", format!("/channels/{HOME}/messages/"), 503, 0).times(1));
    let threads = harness.world.threads().len();
    let room = harness.room(AGENT, "opening words");
    assert_eq!(harness.world.threads().len(), threads + 1);
    harness.within(Duration::from_secs(12), "the address arrives", || {
        harness.received(&format!("c{room}@discord"))
    });
}

#[test]
fn a_click_for_an_ended_session_does_not_vanish() {
    let harness = Harness::started();
    let message = harness.surface("board");
    harness.roster("helper live\nagent gone");
    let control = harness.control(message);
    harness.world.click(HOME, message, &control);
    harness.until("the person learns it", || {
        harness.shows(HOME, "agent 세션이 끝나 선택이 전달되지 않았습니다.")
    });
    assert!(!harness.received("meolli action"));
}

#[test]
fn an_opening_begins_with_words_for_the_user() {
    let harness = Harness::started();
    harness.refused(harness.mail(AGENT, "away", &create("board")));
    let session = "0f8fad5b-d9cb-469f-a165-70867728950e";
    harness.refused(harness.mail(session, "away", "Hello."));
    assert!(!harness.shows(HOME, "스레드에 쓰면"));
}

#[test]
fn a_room_that_closed_before_its_first_words_does_not_hold_back_mail() {
    let harness = Harness::started();
    let starts = format!("/channels/{HOME}/messages/");
    harness
        .world
        .fault(Fault::slow("POST", starts, Duration::from_millis(500)).times(1));
    let opening = harness.mail(AGENT, "away", "opening words");
    harness.until("the card is posted", || {
        harness.shows(HOME, "스레드에 쓰면")
    });
    let room = harness.find(HOME, "스레드에 쓰면").unwrap();
    for route in [SPOKEN, &format!("/channels/{room}/messages")] {
        harness.world.fault(Fault::refuse("POST", route, 429, 0));
    }
    harness.until("the room is open", || {
        harness.world.threads().contains(&room)
    });
    harness.roster("helper live\nagent gone");
    harness.world.say(room, "hello");
    let closed = || {
        let store = Store::open(&harness.path("discord.sqlite")).unwrap();
        let found = store.room(&room.to_string()).unwrap();
        found.is_some_and(|room| room.closed)
    };
    harness.until("the room closes", closed);
    harness.world.heal();
    let after = harness.mail(HELPER, "home", "unrelated");
    harness.refused(opening);
    harness.delivered(after);
}

#[test]
fn a_deleted_thread_makes_way_for_a_new_room() {
    let harness = Harness::started();
    let mut rooms = vec![harness.room(AGENT, "opening words")];
    for announced in [true, false] {
        harness.world.delete_thread(rooms[0], announced);
        let text = format!("once more, {announced}");
        let next = harness.room(AGENT, &text);
        assert!(!rooms.contains(&next));
        rooms.insert(0, next);
    }
}

#[test]
fn a_room_closes_although_the_answer_is_lost() {
    let harness = Harness::started();
    let room = harness.room(AGENT, "opening words");
    harness
        .world
        .fault(Fault::lose_reply("PATCH", format!("/channels/{room}")).times(1));
    harness.delivered(harness.mail(AGENT, &format!("back-c{room}"), "Done."));
    harness.world.say(room, "are you there");
    harness.until("the room says that it is closed", || {
        harness.shows(room, "이 방은 닫혔습니다")
    });
}

#[test]
fn a_room_that_cannot_open_leaves_no_card() {
    let harness = Harness::started();
    let long = "a".repeat(120);
    harness.roster(&format!("{long} live\nagent live"));
    harness.room(&long, "a long name");
    harness
        .world
        .delete_message(HOME, harness.find(HOME, "스레드에 쓰면").unwrap());

    let starts = format!("/channels/{HOME}/messages/");
    harness
        .world
        .fault(Fault::refuse("POST", starts, 403, 50_013));
    harness.refused(harness.mail(AGENT, "away", "opening words"));
    assert!(!harness.shows(HOME, "스레드에 쓰면"));
}

#[test]
fn a_late_failure_does_not_wake_a_closed_room() {
    let harness = Harness::new();
    harness.world.add_thread(500);
    harness.world.archive_thread(500);
    let mut store = Store::open(&harness.path("rooms.sqlite")).unwrap();
    store.open_room("500", AGENT, "opening", None).unwrap();
    store.close_room("500").unwrap();
    let state = ReplyState {
        origin: "501".into(),
        place: "500".into(),
        address: "c500".into(),
        shown: None,
        desired: "rejected".into(),
        reason: None,
    };
    show_reply(&harness.discord(), &mut store, &state).unwrap();
    assert!(harness.shows(HOME, "<#500>에 쓰신 글이 세션에 전달되지 않았습니다."));
    assert_eq!(harness.world.archived(), [500]);
}

#[test]
fn a_worktree_goes_by_its_project() {
    for root in ["/src/api", "/src/api/", "/src/api/.agents/worktrees/fix"] {
        assert_eq!(project(root), "api");
    }
}

#[test]
fn a_shared_room_has_one_responder_and_private_addresses() {
    let mut harness = Harness::started();
    let room = harness.room(AGENT, "opening words");
    harness.delivered(harness.mail(HELPER, &format!("away-c{room}"), "I joined."));
    harness.delivered(harness.mail(HELPER, &format!("c{room}"), "A second update."));
    assert!(harness.shows(room, "A second update."));
    let speakers = harness.world.speakers(room);
    for member in [AGENT, HELPER] {
        assert!(speakers.iter().any(|name| name == member));
    }
    harness.stop();
    harness.start();
    harness.settle();
    harness.world.say(room, "tell me what changed");
    harness.world.say(room, "your part @helper야?");
    harness.quoted("your part @helper야?");
    harness.world.say(room, "@전체 stop here");
    harness.quoted("@전체 stop here");
    harness.settle();
    assert_eq!(harness.recipients("@전체 stop here"), [AGENT, HELPER]);
    assert!(!harness.shows(room, "이 방에 없습니다"));
    assert_eq!(harness.recipients("tell me what changed"), [AGENT, HELPER]);
    assert_eq!(harness.recipients("your part @helper야?"), [HELPER]);
    for mail in harness.inbox() {
        let body = mail["body"].as_str().unwrap();
        if body.contains("> tell me what changed") {
            assert!(body.contains(MARK));
            assert_eq!(
                body.starts_with("meolli copy: agent answers by default."),
                mail["to"] == HELPER
            );
        }
    }
}

#[test]
fn a_call_to_everyone_stays_in_its_room_and_with_the_owner() {
    let mut harness = Harness::new();
    harness.people.push(OTHER);
    std::fs::write(harness.path("agents"), "agent\nhelper\nthird\n").unwrap();
    harness.start();
    harness.settle();
    harness.roster("agent unknown\nhelper live\nthird live");
    let room = harness.room(AGENT, "opening words");
    harness.delivered(harness.mail(HELPER, &format!("away-c{room}"), "I joined."));
    harness.world.say(room, "where the owner is");
    harness.quoted("where the owner is");
    // A session outside the room asks there, which lets it hear the answer to its card only.
    harness.delivered(harness.mail("third", "user", &create("question")));

    let post = harness.find(room, "I joined.").unwrap();
    harness.world.reply(room, post, "@all @third between us");
    harness
        .world
        .say_as(OTHER, room, "@agent @all from someone else");
    harness.world.say(room, "@전체 who leads");
    harness.quoted("@전체 who leads");
    harness.settle();
    assert_eq!(
        harness.recipients("@all @third between us"),
        [HELPER, AGENT]
    );
    assert_eq!(harness.recipients("@agent @all from someone else"), [AGENT]);
    assert_eq!(harness.recipients("@전체 who leads"), [HELPER, AGENT]);
}

#[test]
fn an_outsider_cannot_post_or_receive_the_users_words() {
    let harness = Harness::started();
    let room = harness.room(AGENT, "opening words");
    harness.refused(harness.mail(HELPER, &format!("c{room}"), "Can I write?"));
    harness.world.say(room, "still private @helper");
    harness.quoted("still private @helper");
    harness.settle();
    assert_eq!(harness.recipients("still private @helper"), [AGENT]);
    assert!(harness.shows(room, "세션이 이 방에 없습니다"));
}

#[test]
fn three_sessions_share_until_the_last_one_leaves() {
    let mut harness = Harness::new();
    std::fs::write(harness.path("agents"), "agent\nhelper\nthird\n").unwrap();
    harness.start();
    harness.settle();
    let room = harness.room(AGENT, "opening words");
    for name in [HELPER, "third"] {
        harness.delivered(harness.mail(name, &format!("away-c{room}"), "Joining you."));
    }
    harness.world.say(room, "hello @helper @third");
    harness
        .world
        .say(room, "ask helper about mail@third.com and <@123>");
    harness.quoted("ask helper about mail@third.com and <@123>");
    harness.settle();
    assert_eq!(
        harness.recipients("hello @helper @third"),
        [HELPER, "third"]
    );
    assert_eq!(
        harness.recipients("ask helper about mail@third.com and <@123>"),
        [AGENT, HELPER, "third"]
    );
    let back = format!("back-c{room}");
    harness.delivered(harness.mail(AGENT, &back, "Done here."));
    assert!(!harness.world.archived().contains(&room));
    harness.refused(harness.mail(AGENT, &format!("c{room}"), "late note"));
    harness.roster("helper gone\nthird live\nagent live");
    harness.world.say(room, "who is left?");
    assert_eq!(harness.quoted("who is left?")["to"], "third");
    harness.delivered(harness.mail("third", &back, "Done too."));
    assert!(harness.world.archived().contains(&room));
    harness.refused(harness.mail(HELPER, &format!("away-c{room}"), "back again"));
}

#[test]
fn replies_find_the_speaker_of_a_surface_and_each_part_of_a_long_message() {
    let harness = Harness::started();
    let room = harness.room(AGENT, "opening words");
    let address = format!("c{room}");
    harness.delivered(harness.mail(HELPER, &format!("away-{address}"), "I joined."));
    harness.delivered(harness.mail(HELPER, &address, &create("board")));
    harness.delivered(harness.mail(
        HELPER,
        &address,
        &format!("start {} finish", "a".repeat(6000)),
    ));
    for target in ["board is open", "start ", " finish"] {
        let id = harness.find(room, target).unwrap();
        let answer = format!("reply to {id}");
        harness.world.reply(room, id, &answer);
        assert_eq!(harness.quoted(&answer)["to"], HELPER);
        harness.settle();
        assert_eq!(harness.recipients(&answer), [HELPER]);
    }
}

#[test]
fn a_reply_finds_its_session_even_when_the_bot_posted_for_it() {
    let harness = Harness::started();
    harness.world.fault(Fault::refuse(
        "GET",
        format!("/channels/{HOME}/webhooks"),
        403,
        50_013,
    ));
    let room = harness.room(AGENT, "opening words");
    harness.delivered(harness.mail(
        HELPER,
        &format!("away-c{room}"),
        "A post without a webhook.",
    ));
    let post = harness.find(room, "A post without a webhook.").unwrap();
    harness.world.reply(room, post, "this one");
    assert_eq!(harness.quoted("this one")["to"], HELPER);
}

#[test]
fn leaving_keeps_other_members_and_their_surfaces() {
    let mut harness = Harness::new();
    harness.people.push(OTHER);
    harness.start();
    harness.settle();
    let room = harness.room(AGENT, "opening words");
    let address = format!("c{room}");
    let join = format!("away-{address}");
    harness.delivered(harness.mail(HELPER, &join, "Joining you."));
    harness.until("joining is visible", || {
        harness.shows(room, "helper 세션이 방에 들어왔습니다")
    });
    harness.delivered(harness.mail(HELPER, &join, "Another word."));
    harness
        .world
        .say_as(OTHER, room, "from a different account");
    harness.until("both hear it before one of them leaves", || {
        harness.recipients("from a different account").len() == 2
    });
    harness.delivered(harness.mail(AGENT, &address, &create("first")));
    harness.delivered(harness.mail(HELPER, &address, &create("second")));
    let first = harness.find(room, "first is open").unwrap();
    let second = harness.find(room, "second is open").unwrap();
    harness.delivered(harness.mail(AGENT, &format!("back-{address}"), "All done."));
    assert!(!harness.world.archived().contains(&room));
    let posts = harness.world.posts(room);
    let controls =
        |id| &posts.iter().find(|(key, _)| *key == id).unwrap().1[1]["components"][0]["disabled"];
    assert_eq!(controls(first), true);
    assert_ne!(controls(second), true);
    harness
        .world
        .click(room, second, &harness.control_in(room, second));
    harness.until("the member still gets presses", || {
        harness.inbox().iter().any(|mail| {
            mail["to"] == HELPER && mail["body"].as_str().unwrap().contains("your user pressed")
        })
    });
    assert_eq!(
        harness.recipients("from a different account"),
        [AGENT, HELPER]
    );
    assert!(harness.inbox().iter().all(|mail| {
        let text = mail["body"].as_str().unwrap();
        !text.contains("> from a different account") || !text.contains(MARK)
    }));
    harness.world.say(room, "still here");
    assert_eq!(harness.quoted("still here")["to"], HELPER);
}

#[test]
fn a_session_cannot_join_two_rooms_or_leave_another_sessions_room() {
    let harness = Harness::started();
    let first = harness.room(AGENT, "first room");
    let second = harness.room(HELPER, "second room");
    harness.refused(harness.mail(HELPER, &format!("away-c{first}"), "May I join?"));
    harness.refused(harness.mail(HELPER, &format!("back-c{first}"), "Goodbye"));
    harness.world.say(first, "hello there");
    assert_eq!(harness.quoted("hello there")["to"], AGENT);
    harness.delivered(harness.mail(HELPER, &format!("back-c{second}"), "Leaving now"));
    harness.delivered(harness.mail(HELPER, &format!("away-c{first}"), "Now I can join."));
    harness.world.say(first, "hello again");
    harness.quoted("hello again");
    harness.settle();
    assert_eq!(harness.recipients("hello again"), [AGENT, HELPER]);
}

#[test]
fn goodbye_errors_still_reach_the_departing_session() {
    let harness = Harness::started();
    let room = harness.room(AGENT, "opening words");
    harness.delivered(harness.mail(
        AGENT,
        &format!("back-c{room}"),
        "goodbye\n<a2ui-json>{bad}</a2ui-json>",
    ));
    harness.settle();
    assert!(harness.inbox().iter().any(|mail| {
        let body = mail["body"].as_str().unwrap();
        mail["to"] == AGENT && body.starts_with("meolli error") && !body.contains(MARK)
    }));
}

#[test]
fn goodbye_does_not_require_a_working_roster() {
    let harness = Harness::started();
    let room = harness.room(AGENT, "opening words");
    harness.roster("agent invalid");
    let bye = harness.mail(AGENT, &format!("back-c{room}"), "goodbye");
    let next = harness.mail(HELPER, "home", "another delivery");
    harness.delivered(bye);
    harness.delivered(next);
    assert!(harness.world.archived().contains(&room));
    assert!(harness.shows(HOME, "another delivery"));
}

#[test]
fn shared_routing_prefers_a_listed_responder() {
    let harness = Harness::started();
    let room = harness.room(AGENT, "opening words");
    harness.delivered(harness.mail(HELPER, &format!("away-c{room}"), "joining"));
    harness.roster("helper live");
    harness.world.say(room, "who answers?");
    assert_eq!(harness.quoted("who answers?")["to"], HELPER);
    harness.settle();
    assert_eq!(harness.recipients("who answers?"), [HELPER, AGENT]);
}

#[test]
fn shared_routing_checks_when_the_person_wrote_before_each_join() {
    let harness = Harness::started();
    let room = harness.room(AGENT, "opening words");
    for text in ["before joining", "while absent"] {
        let id = harness.world.id(Duration::ZERO);
        harness.delivered(harness.mail(HELPER, &format!("away-c{room}"), "joining"));
        harness.world.dispatch(
            "MESSAGE_CREATE",
            json!({
                "id":id.to_string(), "channel_id":room.to_string(),
                "guild_id":meolli_discord_fake::world::GUILD.to_string(),
                "author":{"id":PERSON.to_string(),"username":"person"}, "content":text
            }),
        );
        assert!(harness.marked(text));
        harness.settle();
        assert_eq!(harness.recipients(text), [AGENT]);
        harness.delivered(harness.mail(HELPER, &format!("back-c{room}"), "bye"));
    }
}

#[test]
fn shared_routing_counts_a_renamed_member_once() {
    let harness = Harness::started();
    harness.roster("agent live /work/project one");
    let room = harness.room(AGENT, "opening words");
    std::fs::write(harness.path("agents"), "agent\nrenamed\n").unwrap();
    harness.roster("renamed live /work/project one");
    harness.delivered(harness.mail("renamed", &format!("away-c{room}"), "new name"));
    harness.world.say(room, "only once");
    harness.quoted("only once");
    harness.settle();
    assert_eq!(harness.recipients("only once"), ["renamed"]);
    harness.delivered(harness.mail("renamed", &format!("back-c{room}"), "bye"));
    assert!(harness.world.archived().contains(&room));
}

#[test]
fn shared_routing_skips_links_code_and_package_names() {
    let harness = Harness::started();
    let room = harness.room(AGENT, "opening words");
    harness.delivered(harness.mail(HELPER, &format!("away-c{room}"), "joining"));
    let plain = [
        "https://medium.com/@helper/post",
        "https://www.youtube.com/@mkbhd",
        "try `@helper` and `call @helper now`",
        "example:\n```sh\ncall @helper\n```",
    ];
    for text in plain {
        harness.world.say(room, text);
    }
    let request = "(@helper) npm i @types/node";
    harness.world.say(room, request);
    harness.quoted(request);
    harness.settle();
    for text in plain {
        assert_eq!(
            harness.recipients(text.lines().next().unwrap()),
            [AGENT, HELPER]
        );
    }
    assert_eq!(harness.recipients(request), [HELPER]);
    assert!(!harness.shows(room, "세션이 이 방에 없습니다"));
    let mixed = "@missing @helper";
    harness.world.say(room, mixed);
    harness.quoted(mixed);
    harness.settle();
    assert_eq!(harness.recipients(mixed), [HELPER]);
    harness.until("missing name is shown", || {
        harness.shows(room, "missing 세션이 이 방에 없습니다")
    });
}

#[test]
fn shared_routing_uses_the_longest_name_outside_the_room_too() {
    let harness = Harness::started();
    harness.roster("agent live\nhelper live\nhelper봄 live");
    let room = harness.room(AGENT, "opening words");
    harness.delivered(harness.mail(HELPER, &format!("away-c{room}"), "joining"));
    harness.world.say(room, "tell @helper봄");
    harness.quoted("tell @helper봄");
    harness.settle();
    assert_eq!(harness.recipients("tell @helper봄"), [AGENT, HELPER]);
    harness.until("longer name is shown", || {
        harness.shows(room, "helper봄 세션이 이 방에 없습니다")
    });
}

#[test]
fn shared_routing_keeps_table_only_pager_compatible() {
    let harness = Harness::started();
    std::fs::write(harness.path("table-only"), "").unwrap();
    let room = harness.room(AGENT, "opening words");
    harness.delivered(harness.mail(HELPER, &format!("away-c{room}"), "joining"));
    harness.world.say(room, "@helper answer");
    assert_eq!(harness.quoted("@helper answer")["to"], HELPER);
}

#[test]
fn a_room_from_before_session_ids_allows_status_but_stops_need_a_direct_message() {
    let harness = Harness::started();
    std::fs::write(harness.path("table-only"), "").unwrap();
    let room = harness.room(AGENT, "old room");
    std::fs::remove_file(harness.path("table-only")).unwrap();
    harness.roster("agent live /work/project thread-1 codex idle");
    harness.world.say(room, "!status");
    harness.until("status by alias", || harness.shows(room, "쉬는 중 1개"));
    harness.world.say(room, "!stop @agent");
    harness.until("the old room lacks an ID", || {
        harness.shows(room, "봇과의 DM")
    });
    let dm = super::direct(PERSON);
    harness.world.say(dm, "!status");
    harness.until("direct status", || harness.shows(dm, "쉬는 중 1개"));
    harness.world.say(dm, "!stop @agent");
    harness.until("the bot checks the current alias", || {
        harness.shows(dm, "진행 중인 작업을 확인할 수 없습니다")
    });
    assert!(!harness.received("> !stop"));
}

#[test]
fn the_owner_can_follow_a_task_and_request_a_stop_without_leaving_the_room() {
    let harness = Harness::started();
    std::fs::write(
        harness.path("activity"),
        json!([
            {"sessionId":HELPER,"status":"busy"},
            {"sessionId":AGENT,"status":"waiting","title":"private task"}
        ])
        .to_string(),
    )
    .unwrap();
    let room = harness.room(AGENT, "ready for work");
    harness.world.say(room, "@agent check the preview");
    assert_eq!(harness.quoted("@agent check the preview")["to"], AGENT);
    harness.world.say(room, "!status");
    harness.until("only the room member is listed", || {
        harness.shows(room, "`@agent` · Claude · 응답 대기")
    });
    assert!(!harness.shows(room, "@helper"));
    assert!(!harness.shows(room, "/work/project"));
    assert!(!harness.shows(room, "private task"));
    assert!(!harness.received("> !status"));
    harness.world.say(room, "!stop @agent");
    assert!(harness.marked("!stop @agent"));
    harness.until("the stop is only a request", || {
        harness.shows(room, "실행 중인 도구는 계속 작동합니다")
    });
    harness.delivered(harness.mail(AGENT, &format!("c{room}"), &create("preview")));
    let message = harness.find(room, "preview is open").unwrap();
    harness
        .world
        .click(room, message, &harness.control_in(room, message));
    harness.until("the owner acknowledges the preview", || {
        harness.received("your user pressed this")
    });
    harness.delivered(harness.mail(AGENT, &format!("c{room}"), "Stopped at the preview."));
    assert!(harness.shows(room, "Stopped at the preview."));
}

#[test]
fn session_controls_reject_another_person_another_room_and_a_reused_name() {
    let mut harness = Harness::new();
    harness.people.push(OTHER);
    harness.start();
    harness.settle();
    let room = harness.room(AGENT, "ready");
    harness.world.say_as(OTHER, room, "!stop @agent");
    harness.until("only the owner controls sessions", || {
        harness.shows(room, "소유자만")
    });
    harness.world.say(room, "!stop @agent @helper");
    harness.until("a single target is required", || {
        harness.shows(room, "세션 이름은 하나만")
    });
    harness.world.say(room, "!stop @helper");
    harness.until("no stop outside the room", || {
        harness.shows(room, "이름이 일치하는 세션")
    });
    harness.roster("agent live /work/project replacement");
    harness.world.say(room, "!status");
    harness.until("the old member left", || {
        harness.shows(room, "연결된 세션이 없습니다")
    });
    harness.world.say(room, "describe !stop @agent");
    assert_eq!(harness.quoted("describe !stop @agent")["to"], AGENT);
    assert!(!harness.received("> !stop"));
}

#[cfg(unix)]
#[test]
fn a_codex_stop_addresses_the_turn_that_was_active_when_the_owner_wrote() {
    use serde_json::Value;
    use std::os::unix::net::UnixListener;
    use tokio_tungstenite::tungstenite::{Message, accept};

    let harness = Harness::started();
    harness.roster("agent live /work/project thread-1 codex active");
    let room = harness.room(AGENT, "working");
    harness.world.say(room, "!status");
    harness.until("Codex is active", || harness.shows(room, "Codex · 작업 중"));
    let listener = UnixListener::bind(harness.path("control.sock")).unwrap();
    let worker = std::thread::spawn(move || {
        for started in [10, i64::MAX] {
            let (stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut socket = accept(stream).unwrap();
            for method in [
                "initialize",
                "initialized",
                "thread/turns/list",
                "turn/interrupt",
                "thread/turns/list",
            ] {
                let request = socket.read().unwrap();
                let call: Value = serde_json::from_str(request.to_text().unwrap()).unwrap();
                assert_eq!(call["method"], method);
                let result = match method {
                    "initialize" => json!({}),
                    "initialized" => continue,
                    "turn/interrupt" => {
                        assert_eq!(
                            call["params"],
                            json!({"threadId":"thread-1","turnId":"turn-1"})
                        );
                        json!({})
                    }
                    _ => {
                        assert_eq!(
                            call["params"],
                            json!({"threadId":"thread-1","itemsView":"notLoaded","limit":1,"sortDirection":"desc"})
                        );
                        let status = if call["id"] == 2 {
                            "inProgress"
                        } else {
                            "interrupted"
                        };
                        json!({"data":[{"id":"turn-1","status":status,"startedAt":started}]})
                    }
                };
                let reply = json!({"id":call["id"],"result":result});
                socket.send(Message::text(reply.to_string())).unwrap();
                if started == i64::MAX && method == "thread/turns/list" {
                    socket.read().unwrap_err();
                    break;
                }
            }
        }
    });
    for expected in ["현재 작업을 중지했습니다.", "중지하지 않았습니다."] {
        harness.world.say(room, "!stop @agent");
        harness.until(expected, || harness.shows(room, expected));
    }
    worker.join().unwrap();
    assert!(!harness.received("> !stop"));
}

impl Harness {
    fn button_reply(
        &self,
        person: u64,
        room: u64,
        message: u64,
        control: &str,
    ) -> serde_json::Value {
        let id = self.world.click_as(person, room, message, control);
        self.until("button reply", || self.world.callback(id).is_some());
        self.world.callback(id).unwrap().body
    }

    fn open_sessions(&self, room: u64) -> (u64, serde_json::Value) {
        self.until("session button", || self.shows(room, "세션 보기"));
        let open = self.find(room, "세션 보기").unwrap();
        let response = self.button_reply(PERSON, room, open, &self.control_in(room, open));
        assert_eq!(response["type"], 6);
        self.until("session list", || self.shows(room, "## 세션"));
        let (message, components) = self
            .world
            .posts(room)
            .into_iter()
            .find(|(_, body)| body.to_string().contains("## 세션"))
            .unwrap();
        (message, json!(components))
    }
}

#[test]
fn a_stop_button_is_private_confirmed_once_and_bound_to_one_session() {
    let mut harness = Harness::new();
    harness.people.push(OTHER);
    harness.start();
    harness.settle();
    std::fs::write(
        harness.path("board"),
        json!({"teams":[{"bus":[{"members":[
        {"id":"member","binding":"bound","alias":AGENT}]}],
        "schedule":{"items":[{"title":"Check the preview","dispatches":[
        {"status":"accepted","assignee":{"id":"member"}}]}]}}]})
        .to_string(),
    )
    .unwrap();
    let room = harness.room(AGENT, "working on a preview");
    let (message, rows) = harness.open_sessions(room);
    assert!(
        rows[1]["components"][0]["content"]
            .as_str()
            .unwrap()
            .contains("**project** · Check the preview")
    );
    assert_eq!(rows[1]["accessory"]["label"], "중지 요청");
    let stop = rows[1]["accessory"]["custom_id"].as_str().unwrap();
    let other = harness.button_reply(OTHER, room, message, stop);
    assert!(
        other["data"]["content"]
            .as_str()
            .unwrap()
            .contains("소유자만")
    );
    let ask = harness.button_reply(PERSON, room, message, stop);
    assert_eq!(ask["data"]["flags"], 64);
    let buttons = &ask["data"]["components"][0]["components"];
    let confirm = buttons[0]["custom_id"].as_str().unwrap();
    let cancel = buttons[1]["custom_id"].as_str().unwrap();
    assert_eq!(
        harness.button_reply(PERSON, room, message, cancel)["type"],
        7
    );
    assert_eq!(
        harness.button_reply(PERSON, room, message, confirm)["type"],
        4
    );
    assert!(!harness.received("> !stop"));
    let ask = harness.button_reply(PERSON, room, message, stop);
    let confirm = ask["data"]["components"][0]["components"][0]["custom_id"]
        .as_str()
        .unwrap();
    assert_eq!(
        harness.button_reply(OTHER, room, message, confirm)["type"],
        4
    );
    assert_eq!(
        harness.button_reply(PERSON, room, message, confirm)["type"],
        7
    );
    assert!(harness.marked("!stop @agent"));
    assert_eq!(
        harness.button_reply(PERSON, room, message, confirm)["type"],
        4
    );
    assert_eq!(
        harness
            .inbox()
            .iter()
            .filter(|mail| mail["body"].to_string().contains("> !stop"))
            .count(),
        1
    );
}

impl Harness {
    fn panel(&self, room: u64, message: u64) -> serde_json::Value {
        self.world
            .posts(room)
            .into_iter()
            .find(|(id, _)| *id == message)
            .unwrap()
            .1
    }

    fn press_panel(&self, room: u64, message: u64, label: &str) {
        let before = self.panel(room, message);
        let row = before.as_array().unwrap().last().unwrap();
        let id = row["components"]
            .as_array()
            .unwrap()
            .iter()
            .find(|b| b["label"] == label)
            .unwrap()["custom_id"]
            .as_str()
            .unwrap();
        let path = format!("/channels/{room}/messages/{message}");
        let edits = self.requests("PATCH", &path);
        let answer = self.button_reply(PERSON, room, message, id);
        assert_eq!(answer["type"], 6, "{answer}");
        self.until("the same list is updated", || {
            self.requests("PATCH", &path) > edits
        });
    }
}

#[test]
fn pressing_a_visible_list_before_discord_replies_uses_the_displayed_controls() {
    let harness = Harness::started();
    let dm = super::direct(PERSON);
    for method in ["POST", "PATCH"] {
        let mut fault = Fault::slow(method, format!("/channels/{dm}/messages"), Duration::ZERO);
        fault.reply_delay = Duration::from_millis(240);
        harness.world.fault(fault.times(1));
    }
    harness.world.say(dm, "!status");
    harness.until("the list appears", || harness.shows(dm, "## 세션"));
    let id = harness.find(dm, "## 세션").unwrap();
    let first = harness.panel(dm, id);
    harness.press_panel(dm, id, "새로 고침");
    harness.until("the new controls appear", || harness.panel(dm, id) != first);
    harness.press_panel(dm, id, "새로 고침");
    assert_eq!(harness.world.posts(dm).len(), 1);
}

#[test]
fn a_slow_list_gives_a_private_retry_before_the_interaction_deadline() {
    let harness = Harness::started();
    let dm = super::direct(PERSON);
    let path = format!("/channels/{dm}/messages");
    let mut fault = Fault::slow("POST", &path, Duration::ZERO);
    fault.reply_delay = Duration::from_millis(2500);
    harness.world.fault(fault.times(1));
    harness.world.say(dm, "!status");
    harness.until("the list appears", || harness.shows(dm, "## 세션"));
    let id = harness.find(dm, "## 세션").unwrap();
    let rows = harness.panel(dm, id);
    let buttons = rows.as_array().unwrap().last().unwrap();
    let control = buttons["components"][0]["custom_id"].as_str().unwrap();
    let reply = harness.button_reply(PERSON, dm, id, control);
    assert_eq!(reply["data"]["flags"], 64);
    assert!(
        reply["data"]["content"]
            .as_str()
            .unwrap()
            .contains("다시 누르세요")
    );
    assert_eq!(harness.requests("PATCH", &path), 0);
}

#[test]
fn one_list_survives_three_refreshes_and_pages_through_twenty_sessions() {
    let mut harness = Harness::started();
    let dm = super::direct(PERSON);
    let roster = (0..20)
        .map(|i| {
            format!(
                "helper{i:02} live /work/studio thread-{i} codex {}",
                if i % 2 == 0 { "idle" } else { "active" }
            )
        })
        .collect::<Vec<_>>()
        .join("\n");
    harness.roster(&roster);
    harness.world.say(dm, "!status");
    harness.until("the first page arrives", || {
        harness.shows(dm, "세션 20개 · 작업 중 10개")
    });
    let id = harness.find(dm, "## 세션").unwrap();
    let first = harness.panel(dm, id);
    assert!(
        first[1]["components"][0]["content"]
            .as_str()
            .unwrap()
            .contains("@helper01")
    );
    assert!(first.to_string().contains("쉬는 중 10개"));
    assert!(first.to_string().contains("@helper18"));
    assert!(first.to_string().contains("1/2쪽"));
    let stale = first[1]["accessory"]["custom_id"].as_str().unwrap();
    let ask = harness.button_reply(PERSON, dm, id, stale);
    let confirm = ask["data"]["components"][0]["components"][0]["custom_id"]
        .as_str()
        .unwrap();
    for _ in 0..3 {
        harness.press_panel(dm, id, "새로 고침");
    }
    for control in [stale, confirm] {
        let reply = harness.button_reply(PERSON, dm, id, control);
        assert!(
            reply["data"]["content"]
                .as_str()
                .unwrap()
                .contains("지난 목록")
        );
    }
    harness.press_panel(dm, id, "다음");
    assert!(harness.shows(dm, "2/2쪽"));
    harness.press_panel(dm, id, "이전");
    harness.press_panel(dm, id, "쉬는 세션 보기");
    assert!(harness.shows(dm, "3/4쪽"));
    assert!(harness.shows(dm, "@helper00"));
    harness.press_panel(dm, id, "다음");
    assert!(harness.shows(dm, "@helper18"));
    harness.press_panel(dm, id, "접기");
    assert_eq!(harness.world.posts(dm).len(), 1);
    harness.stop();
    harness.roster("");
    harness.start();
    harness.settle();
    harness.roster(&roster);
    harness.press_panel(dm, id, "새로 고침");
    harness.world.say(dm, "!status");
    harness.until("the earlier list retires", || {
        harness.panel(dm, id).to_string().contains("지난 목록")
    });
    assert!(!harness.panel(dm, id).to_string().contains("custom_id"));
    assert_eq!(harness.world.posts(dm).len(), 2);
    assert_ne!(harness.find(dm, "## 세션"), Some(id));
    assert!(!harness.received("> !stop"));
}

#[test]
fn refresh_from_an_old_page_upgrades_the_last_message_in_place() {
    let harness = Harness::started();
    let dm = super::direct(PERSON);
    let place = dm.to_string().parse().unwrap();
    let mut store = Store::open(&harness.path("discord.sqlite")).unwrap();
    let mut send = |origin| {
        super::super::relay_delivery::send_body(
            &harness.discord(),
            &mut store,
            (place, origin),
            None,
            |marker| {
                let mut body = meolli_discord_render::render_plain_text("Sessions", marker);
                body["components"]
                    .as_array_mut()
                    .unwrap()
                    .push(json!({"type":1,"components":[
                        {"type":2,"style":2,"custom_id":"sessions:list","label":"Refresh"}
                    ]}));
                body
            },
        )
        .unwrap()
        .unwrap()
        .to_string()
        .parse::<u64>()
        .unwrap()
    };
    let first = send("sessions:list:1:0");
    let last = send("sessions:list:1:1");
    let reply = harness.button_reply(PERSON, dm, first, "sessions:list");
    assert_eq!(reply["type"], 6);
    harness.until("the new list replaces the last page", || {
        harness.shows(dm, "## 세션")
    });
    assert_eq!(harness.find(dm, "## 세션"), Some(last));
    harness.until("previous pages lose their controls", || {
        harness.shows(dm, "지난 목록")
    });
    assert!(!harness.panel(dm, first).to_string().contains("custom_id"));
    harness.press_panel(dm, last, "새로 고침");
    assert_eq!(harness.world.posts(dm).len(), 2);
}

#[test]
fn a_refused_refresh_points_to_a_fresh_list_in_the_same_conversation() {
    let harness = Harness::started();
    let dm = super::direct(PERSON);
    harness.world.say(dm, "!status");
    harness.until("list is ready", || harness.shows(dm, "## 세션"));
    let id = harness.find(dm, "## 세션").unwrap();
    harness.world.fault(Fault::refuse(
        "PATCH",
        format!("/channels/{dm}/messages/{id}"),
        400,
        50_035,
    ));
    harness.press_panel(dm, id, "새로 고침");
    harness.until("the owner can open a new list", || {
        harness.shows(dm, "목록을 갱신하지 못했습니다")
    });
    assert!(harness.shows(dm, "!status"));
    assert!(!harness.shows(HOME, "목록을 갱신하지 못했습니다"));
}
