//! Mail to `user`: the conversation where the owner is.

use meolli_discord_fake::world::{ELSEWHERE, Fault, HOME, PERSON, SPOKEN, direct};

use super::{AGENT, HELPER, Harness, OTHER, create};

const PROJECT: u64 = 34;

/// A thread in which the owner talks with the first session.
fn conversation(harness: &Harness) -> u64 {
    let thread = harness.conversation("a topic");
    harness.delivered(harness.mail(AGENT, &format!("c{thread}"), "An answer."));
    thread
}

fn received_by(harness: &Harness, text: &str, session: &str) {
    harness.until(&format!("{text} arrives"), || {
        !harness.recipients(text).is_empty()
    });
    assert_eq!(harness.recipients(text), [session], "{text}");
}

#[test]
fn a_question_and_its_result_stay_in_the_conversation_of_another_session() {
    let harness = Harness::started();
    let thread = conversation(&harness);
    harness.delivered(harness.mail(HELPER, "user", &create("card")));
    let card = harness.find(thread, "card is open").unwrap();
    assert!(!harness.shows(HOME, "card is open"));

    let control = harness.control_in(thread, card);
    harness.world.click(thread, card, &control);
    harness.until("the press arrives", || harness.received("meolli action"));
    let mail = harness.inbox();
    let press = mail.iter().find(|mail| {
        let body = mail["body"].as_str().unwrap();
        body.starts_with("meolli action")
    });
    assert_eq!(press.unwrap()["to"], HELPER);
    assert_eq!(press.unwrap()["from"], format!("c{thread}"));

    harness.delivered(harness.mail(HELPER, &format!("c{thread}"), "It is done."));
    harness.world.say(thread, "back to the topic");
    received_by(&harness, "back to the topic", AGENT);
    let result = harness.find(thread, "It is done.").unwrap();
    harness.world.reply(thread, result, "tell me more");
    received_by(&harness, "tell me more", HELPER);
}

#[test]
fn a_session_the_owner_wrote_to_takes_over_the_thread() {
    let harness = Harness::started();
    let thread = conversation(&harness);
    harness.world.say(thread, "both @agent @helper");
    harness.until("both receive it", || {
        harness.recipients("both @agent @helper").len() == 2
    });
    harness.delivered(harness.mail(HELPER, &format!("c{thread}"), "My part."));
    harness.world.say(thread, "go on");
    received_by(&harness, "go on", HELPER);
}

#[test]
fn a_session_that_writes_a_direct_message_receives_the_answer() {
    let harness = Harness::started();
    harness.world.say(direct(PERSON), "hello in private");
    received_by(&harness, "hello in private", AGENT);
    harness.delivered(harness.mail(AGENT, "dm", "Hello."));
    harness.delivered(harness.mail(HELPER, "dm", "A question."));
    harness.world.say(direct(PERSON), "an answer");
    received_by(&harness, "an answer", HELPER);
    harness.delivered(harness.mail(AGENT, "user", "Here too."));
    assert!(harness.shows(direct(PERSON), "Here too."));
}

#[test]
fn without_a_conversation_it_is_the_home_channel() {
    let mut harness = Harness::new();
    harness.start();
    harness.until("pager is paired", || harness.path("peer").exists());
    harness.delivered(harness.mail(AGENT, "user", "Before anyone wrote."));
    assert!(harness.shows(HOME, "Before anyone wrote."));
    let thread = conversation(&harness);
    harness.world.delete_thread(thread, false);
    harness.delivered(harness.mail(AGENT, "user", "After the thread."));
    assert!(harness.shows(HOME, "After the thread."));
}

#[test]
fn a_conversation_that_others_can_read_gets_nothing() {
    let mut harness = Harness::new();
    harness.whole = true;
    harness.world.add_channel(PROJECT, 0, "project");
    harness.world.restrict_channel(PROJECT);
    harness.start();
    harness.settle();
    let private = harness.world.say(PROJECT, "a private topic");
    received_by(&harness, "a private topic", AGENT);
    harness.delivered(harness.mail(HELPER, "user", "For the owner."));
    assert!(harness.shows(private, "For the owner."));
    let open = harness.world.say(ELSEWHERE, "an open topic");
    received_by(&harness, "an open topic", AGENT);
    harness.delivered(harness.mail(HELPER, "user", "Not for others."));
    assert!(harness.shows(HOME, "Not for others."));
    assert!(!harness.shows(open, "Not for others."));
}

/// A room of one session with a card from another, and the card's message.
fn room_with_a_guest(harness: &Harness) -> (u64, u64) {
    let room = harness.room(AGENT, "opening words");
    harness.world.say(room, "I am here");
    received_by(harness, "I am here", AGENT);
    harness.refused(harness.mail(HELPER, &format!("c{room}"), "Can I write?"));
    harness.delivered(harness.mail(HELPER, "user", &create("card")));
    (room, harness.find(room, "card is open").unwrap())
}

fn is_disabled(harness: &Harness, place: u64, message: u64) -> bool {
    let posts = harness.world.posts(place);
    let (_, body) = posts.iter().find(|(id, _)| *id == message).unwrap();
    body[1]["components"][0]["disabled"] == true
}

#[test]
fn a_room_takes_a_question_and_its_result_from_outside() {
    let harness = Harness::started();
    let (room, card) = room_with_a_guest(&harness);
    let address = format!("c{room}");
    let control = harness.control_in(room, card);
    harness.world.click(room, card, &control);
    harness.until("the press arrives", || {
        harness.inbox().iter().any(|mail| {
            mail["to"] == HELPER && mail["body"].as_str().unwrap().contains("your user pressed")
        })
    });
    harness.delivered(harness.mail(HELPER, &address, "It is done."));
    let result = harness.find(room, "It is done.").unwrap();
    harness.world.say(room, "thanks, @helper");
    received_by(&harness, "thanks, @helper", AGENT);
    for (message, text) in [(card, "why this one?"), (result, "and the rest?")] {
        harness.world.reply(room, message, text);
        received_by(&harness, text, HELPER);
    }
    harness.roster("agent live\nhelper gone");
    harness.world.reply(room, result, "still there?");
    received_by(&harness, "still there?", AGENT);
    harness.roster("agent live\nhelper live");

    harness.refused(harness.mail(HELPER, &format!("back-{address}"), "Bye."));
    harness.delivered(harness.mail(AGENT, &format!("back-{address}"), "Bye."));
    assert!(is_disabled(&harness, room, card));
    harness.refused(harness.mail(HELPER, &address, "One more thing."));
    harness.delivered(harness.mail(HELPER, "user", "After the room."));
    assert!(harness.shows(HOME, "After the room."));
}

#[test]
fn a_room_that_ends_with_its_last_session_ends_the_cards_of_others() {
    let harness = Harness::started();
    let (room, card) = room_with_a_guest(&harness);
    harness.roster("helper live\nagent gone");
    harness.world.say(room, "still there?");
    harness.until("the card has ended", || is_disabled(&harness, room, card));
}

#[test]
fn a_session_that_comes_by_leaves_a_thread_whose_session_has_not_answered_yet() {
    let harness = Harness::started();
    let thread = harness.world.say(HOME, "@agent a long task");
    received_by(&harness, "@agent a long task", AGENT);
    harness.delivered(harness.mail(HELPER, "user", "It is done."));
    assert!(harness.shows(thread, "It is done."));
    harness.world.say(thread, "how far are you?");
    received_by(&harness, "how far are you?", AGENT);
}

#[test]
fn a_successor_takes_over_the_thread_of_a_session_that_is_gone() {
    for roster in [
        "helper live\nnext live\nagent gone",
        "helper live\nnext live",
    ] {
        let harness = Harness::started();
        let thread = conversation(&harness);
        std::fs::write(harness.path("agents"), "agent\nhelper\nnext\n").unwrap();
        harness.roster(roster);
        harness.delivered(harness.mail("next", &format!("c{thread}"), "I go on."));
        harness.world.say(thread, "good");
        received_by(&harness, "good", "next");
    }
}

#[test]
fn a_conversation_that_meolli_cannot_reach_gives_way_to_the_home_channel() {
    let harness = Harness::started();
    let thread = conversation(&harness);
    let path = format!("/channels/{thread}");
    harness.world.fault(Fault::refuse("GET", path, 403, 50_001));
    harness.delivered(harness.mail(HELPER, "user", "For the owner."));
    assert!(harness.shows(HOME, "For the owner."));
}

#[test]
fn another_allowed_person_does_not_move_the_owners_place() {
    let mut harness = Harness::new();
    harness.people.push(OTHER);
    harness.start();
    harness.settle();
    let thread = conversation(&harness);
    harness
        .world
        .say_as(OTHER, direct(OTHER), "from someone else");
    received_by(&harness, "from someone else", AGENT);
    harness.delivered(harness.mail(HELPER, "user", "For the owner."));
    assert!(harness.shows(thread, "For the owner."));
}

#[test]
fn a_question_that_is_tried_again_appears_once() {
    let harness = Harness::started();
    let first = conversation(&harness);
    harness.world.fault(Fault::refuse("POST", SPOKEN, 429, 0));
    harness.world.clear_seen();
    let mail = harness.mail(HELPER, "user", &create("card"));
    harness.until("the first attempt", || harness.requests("POST", SPOKEN) > 0);
    let second = harness.world.say(HOME, "another topic");
    harness.until("the owner moved on", || harness.received("> another topic"));
    harness.world.heal();
    harness.delivered(mail);
    // A card that Discord could not take at first is posted by itself.
    harness.until("the card appears", || harness.shows(first, "card is open"));
    harness.settle();
    let posts = harness.world.posts(first);
    let cards = posts
        .iter()
        .filter(|(_, body)| body.to_string().contains("card is open"));
    assert_eq!(cards.count(), 1);
    assert!(!harness.shows(second, "card is open"));
}
