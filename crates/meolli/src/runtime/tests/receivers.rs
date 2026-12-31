//! Which session receives what a person writes.

use meolli_discord_fake::world::HOME;

use super::{AGENT, HELPER, Harness, OTHER, create};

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
        harness.shows(thread, "helper 세션(project)이 이 대화를 받습니다.")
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
            "-# agent 세션이 끝났습니다. 이제 helper 세션(project)이 받으며, \
             앞의 대화는 보지 못했습니다.",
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
            "-# 이름이 agent인 세션이 더는 없습니다. 이제 renamed 세션(project)이 받으며, \
             앞의 대화를 보지 못했을 수 있습니다.",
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
        harness.shows(thread, "실행 중인 세션이 없어 아무도 받지 못했습니다.")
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
        harness.shows(thread, "helper 세션이 끝나 아무도 받지 못했습니다.")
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
        harness.shows(
            thread,
            "helper 세션은 끝났습니다. agent 세션에만 전달했습니다.",
        )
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
        harness.shows(
            thread,
            "helper 세션이 더는 목록에 없어 이 답장을 아무도 받지 못했습니다.",
        )
    });
}

/// The flags of the only post in a place that holds a text.
fn flags(harness: &Harness, place: u64, text: &str) -> u64 {
    let route = format!("/channels/{place}/messages");
    let hook = "/webhooks/";
    let seen = harness.world.seen();
    let mut posts = seen.iter().filter(|seen| {
        seen.method == "POST"
            && (seen.target.contains(&route) || seen.target.contains(hook))
            && seen.body.to_string().contains(text)
    });
    let flags = posts.next().unwrap().body["flags"].as_u64().unwrap();
    assert!(posts.next().is_none(), "{text} was posted twice");
    flags
}

const SILENT: u64 = 1 << 12;

#[test]
fn the_owner_reaches_everyone_who_takes_part_in_a_thread() {
    let harness = Harness::started();
    std::fs::write(harness.path("agents"), "agent\nhelper\nthird\ndoubtful\n").unwrap();
    harness
        .roster("agent live\nhelper live\nthird live\nabsent live\nformer gone\ndoubtful unknown");
    let thread = harness.world.say(HOME, "a topic");
    received_by(&harness, "a topic", AGENT);
    // Two come by with a word of their own, one is called and has not answered yet.
    for session in [HELPER, "former", "doubtful"] {
        let words = format!("from {session}");
        harness.delivered(harness.mail(session, &format!("c{thread}"), &words));
    }
    harness.world.say(thread, "@third look");
    received_by(&harness, "@third look", "third");

    harness.world.say(thread, "@전체에게 the plan changed");
    harness.until("the thread says who heard it", || {
        harness.shows(
            thread,
            "세션에 전달했습니다. doubtful 세션은 실행 중인지 알 수 없습니다.",
        )
    });
    let mut heard = harness.recipients("@전체에게 the plan changed");
    assert_eq!(heard.remove(0), AGENT);
    heard.sort();
    assert_eq!(heard, ["doubtful", HELPER, "third"]);
    let copies = |mail: &&serde_json::Value| {
        let body = mail["body"].as_str().unwrap();
        body.contains("the plan changed")
            && body.starts_with("meolli copy: agent answers by default.")
    };
    assert_eq!(harness.inbox().iter().filter(copies).count(), 3);

    // One answer notifies the owner. What a session has to say after its first word does too.
    for (session, text) in [
        (AGENT, "noted"),
        (HELPER, "same here"),
        (HELPER, "it broke"),
    ] {
        harness.delivered(harness.mail(session, &format!("c{thread}"), text));
    }
    let silent = |text| flags(&harness, thread, text) & SILENT != 0;
    assert_eq!(
        ["noted", "same here", "it broke"].map(silent),
        [false, true, false]
    );
    assert!(silent("세션에 전달했습니다."));
    // Nobody but the one it talks with takes the thread over.
    harness.world.say(thread, "go on");
    received_by(&harness, "go on", AGENT);
}

#[test]
fn a_call_to_everyone_in_a_reply_keeps_who_it_answers_and_who_it_names() {
    let harness = Harness::started();
    std::fs::write(harness.path("agents"), "agent\nhelper\nthird\nfourth\n").unwrap();
    harness.roster("agent live\nhelper live\nthird live\nfourth live");
    let thread = harness.world.say(HOME, "a topic");
    received_by(&harness, "a topic", AGENT);
    for session in [HELPER, "third"] {
        let words = format!("from {session}");
        harness.delivered(harness.mail(session, &format!("c{thread}"), &words));
    }
    let post = harness.find(thread, "from helper").unwrap();
    let text = "@all @fourth is this right?";
    harness.world.reply(thread, post, text);
    harness.until("everyone hears it", || harness.recipients(text).len() == 4);
    assert_eq!(harness.recipients(text), [HELPER, "fourth", AGENT, "third"]);

    // What was asked by name and what asks for a press must not come unnoticed.
    let card = format!("just so you know {}", create("question"));
    for (session, text) in [("fourth", "my view"), ("third", &card)] {
        harness.delivered(harness.mail(session, &format!("c{thread}"), text));
    }
    let silent = |text| flags(&harness, thread, text) & SILENT != 0;
    let seen = ["my view", "just so you know", "question is open"].map(silent);
    assert_eq!(seen, [false, true, false]);
}

#[test]
fn only_the_owner_calls_everyone_and_an_answer_is_never_missed() {
    let mut harness = Harness::new();
    harness.people.push(OTHER);
    harness.start();
    harness.settle();
    let thread = harness.world.say(HOME, "a topic");
    received_by(&harness, "a topic", AGENT);
    harness.delivered(harness.mail(HELPER, &format!("c{thread}"), "my part"));
    harness.world.say_as(OTHER, thread, "@all come here");
    received_by(&harness, "@all come here", AGENT);

    // Nobody knows whether the one that should answer first still runs.
    harness.roster("agent unknown\nhelper unknown");
    harness.world.say(thread, "@all anyone?");
    harness.until("both hear it", || {
        harness.recipients("@all anyone?").len() == 2
    });
    harness.delivered(harness.mail(HELPER, &format!("c{thread}"), "I am here"));
    assert_eq!(flags(&harness, thread, "I am here") & SILENT, 0);

    harness.roster("agent gone\nhelper gone");
    harness.world.say(thread, "@all still there?");
    let nobody = "실행 중인 세션이 없어 아무도 받지 못했습니다.";
    harness.until("the thread says so", || harness.shows(thread, nobody));
    assert_eq!(flags(&harness, thread, nobody) & SILENT, 0);
    assert_eq!(harness.recipients("@all come here"), [AGENT]);
}
