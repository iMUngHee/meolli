//! A service that listens in every channel of its server.

use std::time::Duration;

use meolli_discord_fake::world::{ELSEWHERE, Fault, HOME, PERSON, direct};

use super::{AGENT, HELPER, Harness, create};

const FORUM: u64 = 31;
const VOICE: u64 = 32;
const NEWS: u64 = 33;
const PROJECT: u64 = 34;

fn harness() -> Harness {
    let mut harness = Harness::new();
    harness.whole = true;
    harness.world.add_channel(FORUM, 15, "ideas");
    harness.world.add_channel(VOICE, 2, "Lounge");
    harness.world.add_channel(NEWS, 5, "news");
    harness.start();
    harness.settle();
    harness
}

/// Who received a text and the address to answer at.
fn received(harness: &Harness, text: &str) -> (String, String) {
    let find = || {
        harness.inbox().into_iter().find(|mail| {
            let body = mail["body"].as_str().unwrap();
            body.lines().any(|line| line == format!("> {text}"))
        })
    };
    harness.until(&format!("{text} arrives"), || find().is_some());
    let mail = find().unwrap();
    let field = |name: &str| mail[name].as_str().unwrap().to_owned();
    (field("to"), field("from"))
}

#[test]
fn a_message_in_any_channel_gets_an_answer_there() {
    let harness = harness();
    let post = harness.world.id(Duration::ZERO);
    harness.world.add_thread_in(FORUM, post);
    let chats = [
        (ELSEWHERE, true),
        (NEWS, true),
        (VOICE, false),
        (post, false),
    ];
    for (place, starts_thread) in chats {
        let text = format!("hello in {place}");
        let message = harness.world.say(place, &text);
        let answered = if starts_thread { message } else { place };
        let (_, address) = received(&harness, &text);
        assert_eq!(address, format!("c{answered}"));
        harness.until("the place names its session", || {
            harness.shows(answered, "-# agent in project receives this conversation.")
        });
        let answer = format!("An answer in {place}.");
        harness.delivered(harness.mail(AGENT, &address, &answer));
        assert!(harness.shows(answered, &answer));
        let speakers = harness.world.speakers(answered);
        assert_eq!(speakers.last().map(String::as_str), Some(AGENT));
    }
}

#[test]
fn what_discord_writes_in_a_persons_name_is_no_message() {
    let harness = harness();
    let before = harness.inbox().len();
    // A person starts a thread without a message, and pins something.
    for kind in [18, 6] {
        harness.world.announce(ELSEWHERE, kind, "a new thread");
    }
    harness.settle();
    assert_eq!(harness.inbox().len(), before + 1);
}

#[test]
fn messages_written_meanwhile_arrive_from_every_channel() {
    let mut harness = harness();
    harness.stop();
    let thread = harness.world.id(Duration::from_secs(30));
    harness.world.add_thread_in(ELSEWHERE, thread);
    harness.world.archive_thread(thread);
    let ago = Duration::from_millis(1);
    harness.world.write(thread, "in an archived thread", ago);
    harness.world.write(ELSEWHERE, "in the channel", ago);
    harness.world.write(NEWS, "in a closed channel", ago);
    harness.world.expire_session();
    let closed = format!("/channels/{NEWS}/");
    harness
        .world
        .fault(Fault::refuse("GET", closed, 403, 50_001));
    harness.start();
    received(&harness, "in the channel");
    received(&harness, "in an archived thread");
    harness.settle();
    assert!(!harness.received("in a closed channel"));
}

#[test]
fn nothing_from_before_the_server_was_opened_arrives() {
    let mut harness = Harness::started();
    harness.world.say(ELSEWHERE, "not for meolli");
    harness.settle();
    harness.stop();
    harness.whole = true;
    harness.world.expire_session();
    harness.start();
    harness.settle();
    harness.world.say(ELSEWHERE, "for meolli");
    received(&harness, "for meolli");
    assert!(!harness.received("not for meolli"));
}

#[test]
fn a_channel_finds_the_session_it_is_named_after() {
    let harness = harness();
    let sessions = "agent live /work/one\nhelper live /work/Big_Project\nthird live /work/one";
    std::fs::write(harness.path("agents"), "agent\nhelper\nthird\n").unwrap();
    harness.roster(sessions);
    harness.world.add_channel(PROJECT, 0, "big-project");
    harness.world.add_channel(PROJECT + 1, 0, "third");
    harness.world.add_channel(PROJECT + 2, 0, "one");
    harness.world.say(PROJECT, "for the project");
    assert_eq!(received(&harness, "for the project").0, HELPER);
    harness.world.say(PROJECT + 1, "for the session");
    assert_eq!(received(&harness, "for the session").0, "third");
    // Two sessions share this project, and the third is the one spoken to last.
    harness.world.say(PROJECT + 2, "for one of them");
    assert_eq!(received(&harness, "for one of them").0, "third");
    harness.world.say(PROJECT, "@agent for you");
    assert_eq!(received(&harness, "@agent for you").0, AGENT);
    harness.world.say(PROJECT + 2, "for the other one");
    assert_eq!(received(&harness, "for the other one").0, AGENT);
}

#[test]
fn a_room_opens_in_a_chosen_channel() {
    let harness = harness();
    let to = format!("away-c{ELSEWHERE}");
    harness.delivered(harness.mail(AGENT, &to, "Let us go on here."));
    let room = *harness.world.threads().last().unwrap();
    assert!(harness.shows(room, "Let us go on here."));
    assert!(harness.shows(ELSEWHERE, "스레드에 쓰면"));
    assert!(!harness.shows(HOME, "스레드에 쓰면"));

    let elsewhere = harness.mail(AGENT, &format!("away-c{NEWS}"), "And here?");
    harness.until("the second room is refused", || {
        harness.status(elsewhere).as_deref() == Some("rejected")
    });
    let chat = harness.mail(HELPER, &format!("away-c{VOICE}"), "Hello.");
    harness.until("a room without threads is refused", || {
        harness.status(chat).as_deref() == Some("rejected")
    });

    harness.delivered(harness.mail(AGENT, &format!("back-c{room}"), "Done."));
    harness.until("the card says that it closed", || {
        harness.shows(ELSEWHERE, "이 방은 닫혔습니다.")
    });
}

#[test]
fn a_room_elsewhere_needs_the_whole_server() {
    let harness = Harness::started();
    let mail = harness.mail(AGENT, &format!("away-c{ELSEWHERE}"), "Hello.");
    harness.until("it is refused", || {
        harness.status(mail).as_deref() == Some("rejected")
    });
    assert!(!harness.shows(ELSEWHERE, "Hello."));
}

#[test]
fn a_room_closes_with_the_server_around_it() {
    let mut harness = harness();
    let open = |harness: &Harness| {
        harness.delivered(harness.mail(AGENT, &format!("away-c{ELSEWHERE}"), "Here."));
        *harness.world.threads().last().unwrap()
    };
    let rejected = |harness: &Harness, to: &str| {
        let mail = harness.mail(AGENT, to, "Done.");
        harness.until("the mail is rejected", || {
            harness.status(mail).as_deref() == Some("rejected")
        });
    };
    let room = open(&harness);
    harness.delivered(harness.mail(AGENT, &format!("c{room}"), &create("card")));
    let card = harness.find(room, "card is open").unwrap();
    harness.stop();
    harness.whole = false;
    harness.start();
    rejected(&harness, &format!("back-c{room}"));
    harness.delivered(harness.mail(AGENT, "away", "At home, then."));
    assert!(harness.shows(HOME, "스레드에 쓰면"));

    let home = *harness.world.threads().last().unwrap();
    harness.delivered(harness.mail(AGENT, &format!("back-c{home}"), "Done."));
    harness.stop();
    harness.whole = true;
    harness.start();
    rejected(&harness, &format!("c{room}"));
    let control = harness.control_in(room, card);
    harness.world.click(room, card, &control);
    harness.settle();
    assert!(!harness.received("meolli action"));
    open(&harness);
    harness.stop();
    harness.whole = false;
    harness.start();
    harness.delivered(harness.mail(AGENT, "away", "At home again."));
}

#[test]
fn a_private_thread_at_home_opens_with_the_server() {
    let mut harness = Harness::started();
    let hour = Duration::from_secs(3600);
    harness.stop();
    let thread = harness.world.id(hour);
    harness.world.add_private_thread(HOME, thread);
    harness.world.write(thread, "in private", Duration::ZERO);
    harness.whole = true;
    harness.world.expire_session();
    harness.start();
    harness.settle();
    harness.world.say(thread, "in the open");
    received(&harness, "in the open");
    assert!(!harness.received("in private"));
}

#[test]
fn a_forum_post_written_meanwhile_arrives_from_its_first_message() {
    let mut harness = harness();
    harness.stop();
    // Discord gives the first message of a post the ID of its thread.
    let post = harness
        .world
        .write(FORUM, "the post itself", Duration::ZERO);
    harness.world.move_messages(FORUM, post);
    harness.world.add_thread_in(FORUM, post);
    harness.world.write(post, "a later reply", Duration::ZERO);
    harness.world.expire_session();
    harness.start();
    received(&harness, "the post itself");
    received(&harness, "a later reply");
    harness.settle();
    let posts = harness.inbox().into_iter();
    let count = posts.filter(|mail| mail["body"].as_str().unwrap().contains("the post itself"));
    assert_eq!(count.count(), 1);
}

#[test]
fn a_first_direct_message_from_before_the_opening_still_arrives() {
    let mut harness = Harness::started();
    harness.stop();
    harness
        .world
        .write(direct(PERSON), "a first word", Duration::from_millis(1));
    harness.whole = true;
    harness.world.expire_session();
    harness.start();
    received(&harness, "a first word");
}

#[test]
fn the_opening_counts_from_the_start_and_not_from_a_later_session() {
    let mut harness = Harness::started();
    harness.stop();
    harness.whole = true;
    // This start resumes the session, so it reads no history.
    harness.start();
    harness.settle();
    harness.stop();
    harness
        .world
        .write(ELSEWHERE, "written meanwhile", Duration::from_millis(1));
    harness.world.expire_session();
    harness.start();
    received(&harness, "written meanwhile");
}

#[test]
fn a_resumed_session_brings_nothing_from_before_the_opening() {
    let mut harness = Harness::started();
    harness.stop();
    harness.world.say(ELSEWHERE, "before the opening");
    harness.world.say(direct(PERSON), "a direct word");
    // IDs of one millisecond do not show which came first.
    std::thread::sleep(Duration::from_millis(5));
    harness.whole = true;
    harness.start();
    received(&harness, "a direct word");
    harness.world.say(ELSEWHERE, "after the opening");
    received(&harness, "after the opening");
    assert!(!harness.received("before the opening"));
}

#[test]
fn what_was_written_while_the_server_was_closed_stays_unread() {
    let mut harness = harness();
    harness.world.say(ELSEWHERE, "while open");
    received(&harness, "while open");
    harness.stop();
    harness.whole = false;
    harness.start();
    harness.settle();
    harness.world.say(ELSEWHERE, "while closed");
    harness.settle();
    harness.stop();
    harness.whole = true;
    harness.world.expire_session();
    harness.start();
    harness.settle();
    harness.world.say(ELSEWHERE, "open again");
    received(&harness, "open again");
    assert!(!harness.received("while closed"));
}
