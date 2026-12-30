//! Which session receives what a person writes.

use meolli_discord_fake::world::HOME;

use super::{AGENT, HELPER, Harness, create};

/// The session that received a text, if any has.
fn receiver(harness: &Harness, text: &str) -> Option<String> {
    let mail = harness.inbox().into_iter().find(|mail| {
        mail["body"]
            .as_str()
            .unwrap()
            .lines()
            .any(|line| line == format!("> {text}"))
    })?;
    Some(mail["to"].as_str().unwrap().to_owned())
}

fn received_by(harness: &Harness, text: &str, session: &str) {
    harness.until(&format!("{text} arrives"), || {
        receiver(harness, text).is_some()
    });
    assert_eq!(receiver(harness, text).as_deref(), Some(session), "{text}");
}

#[test]
fn a_new_conversation_goes_to_the_session_that_was_active_last() {
    let harness = Harness::started();
    harness.roster("agent gone\nidle unknown\nhelper live\nlater live");
    let thread = harness.world.say(HOME, "a new topic");
    received_by(&harness, "a new topic", HELPER);
    harness.until("the thread names the session", || {
        harness.shows(thread, "helper in project receives this conversation.")
    });
}

#[test]
fn a_new_conversation_stays_with_the_session_a_person_wrote_to_last() {
    let harness = Harness::started();
    harness.world.say(HOME, "@helper a request");
    received_by(&harness, "@helper a request", HELPER);
    harness.world.say(HOME, "another topic");
    received_by(&harness, "another topic", HELPER);
    harness.roster("agent live\nhelper gone");
    harness.world.say(HOME, "a third topic");
    received_by(&harness, "a third topic", AGENT);
}

#[test]
fn an_ordinary_thread_uses_replies_before_mentions_and_treats_a_colon_as_text() {
    let harness = Harness::started();
    let thread = harness.world.say(HOME, "a topic");
    received_by(&harness, "a topic", AGENT);
    harness.world.say(thread, "helper: plain text");
    received_by(&harness, "helper: plain text", AGENT);
    harness.delivered(harness.mail(HELPER, &format!("c{thread}"), "my part"));
    let post = harness.find(thread, "my part").unwrap();
    harness.world.reply(thread, post, "tell @agent later");
    received_by(&harness, "tell @agent later", HELPER);
    harness.world.say(thread, "both @agent @helper");
    harness.until("both recipients", || {
        harness.recipients("both @agent @helper").len() == 2
    });
    harness.settle();
    assert_eq!(harness.recipients("tell @agent later"), [HELPER]);
    assert_eq!(harness.recipients("both @agent @helper"), [AGENT, HELPER]);
}

#[test]
fn a_thread_keeps_its_session_until_that_ends() {
    let harness = Harness::started();
    let thread = harness.world.say(HOME, "a topic");
    received_by(&harness, "a topic", AGENT);
    harness.world.say(HOME, "@helper something else");
    received_by(&harness, "@helper something else", HELPER);
    harness.roster("helper live\nagent unknown");
    harness.world.say(thread, "more on the topic");
    received_by(&harness, "more on the topic", AGENT);

    harness.roster("helper live\nagent gone");
    harness.world.say(thread, "still there?");
    received_by(&harness, "still there?", HELPER);
    harness.until("the thread names the new session", || {
        harness.shows(
            thread,
            "-# agent has ended. helper in project receives this conversation from here on \
             and has not seen the earlier messages.",
        )
    });
}

#[test]
fn a_session_that_lost_its_name_is_not_called_ended() {
    let harness = Harness::started();
    let thread = harness.world.say(HOME, "a topic");
    received_by(&harness, "a topic", AGENT);
    std::fs::write(harness.path("agents"), "agent\nrenamed\n").unwrap();
    harness.roster("renamed live");
    harness.world.say(thread, "more");
    received_by(&harness, "more", "renamed");
    harness.until("the thread names the session", || {
        harness.shows(
            thread,
            "-# No session is called agent any more. renamed in project receives this \
             conversation from here on and may not have seen the earlier messages.",
        )
    });
}

#[test]
fn a_sender_without_a_name_does_not_take_over_a_thread() {
    let harness = Harness::started();
    let thread = harness.world.say(HOME, "a topic");
    received_by(&harness, "a topic", AGENT);
    let session = "0f8fad5b-d9cb-469f-a165-70867728950e";
    harness.delivered(harness.mail(session, &format!("c{thread}"), "A remark."));
    harness.roster("helper live\nagent live");
    harness.world.say(thread, "go on");
    received_by(&harness, "go on", AGENT);
}

#[test]
fn a_person_learns_that_no_session_is_running() {
    let harness = Harness::started();
    harness.roster("agent gone");
    let thread = harness.world.say(HOME, "is anyone there");
    harness.until("the thread says so", || {
        harness.shows(
            thread,
            "No agent session is running, so nobody received this.",
        )
    });
    harness.roster("agent live");
    harness.world.say(thread, "and now?");
    received_by(&harness, "and now?", AGENT);
    assert_eq!(receiver(&harness, "is anyone there"), None);
}

#[test]
fn a_message_for_an_ended_session_goes_to_nobody_else() {
    let harness = Harness::started();
    harness.roster("agent live\nhelper gone");
    let thread = harness.world.say(HOME, "@helper only you know this");
    harness.until("the thread says so", || {
        harness.shows(thread, "helper has ended, so nobody received this.")
    });
    harness.settle();
    assert_eq!(receiver(&harness, "@helper only you know this"), None);
}

#[test]
fn every_named_session_can_show_a_surface() {
    let harness = Harness::started();
    harness.delivered(harness.mail("newcomer", "home", &create("board")));
    assert!(harness.shows(HOME, "board is open"));
    let session = "0f8fad5b-d9cb-469f-a165-70867728950e";
    harness.delivered(harness.mail(session, "home", &create("other")));
    harness.until("the channel says why", || {
        harness.shows(HOME, "sent a screen that meolli cannot show")
    });
    assert!(!harness.shows(HOME, "other is open"));
}

#[test]
fn an_unknown_session_list_stops_the_relay_visibly() {
    let harness = Harness::started();
    harness.roster("agent sleeping");
    harness.world.say(HOME, "a question");
    harness.until("the channel says so", || {
        harness.shows(HOME, "Update meolli or pager")
    });
}

#[test]
fn shared_routing_keeps_live_addressees_when_another_has_ended() {
    let harness = Harness::started();
    harness.roster("agent live\nhelper gone");
    let text = "@agent @helper a request";
    let thread = harness.world.say(HOME, text);
    harness.settle();
    assert_eq!(harness.recipients(text), [AGENT]);
    harness.until("mentions the ended session", || {
        harness.shows(thread, "helper has ended")
    });
}

#[test]
fn shared_routing_never_reassigns_a_reply_to_a_missing_writer() {
    let harness = Harness::started();
    let thread = harness.conversation("a topic");
    harness.delivered(harness.mail(HELPER, &format!("c{thread}"), "my post"));
    let post = harness.find(thread, "my post").unwrap();
    harness.roster("agent live\nrenamed live");
    harness.world.reply(thread, post, "for the author");
    harness.settle();
    assert!(
        !harness
            .recipients("for the author")
            .iter()
            .any(|s| s == AGENT)
    );
    harness.until("notice about missing author", || {
        harness.shows(thread, "helper is no longer listed")
    });
}
