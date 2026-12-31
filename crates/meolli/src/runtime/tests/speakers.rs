//! Messages under the sessions' own names.

use meolli_discord_fake::world::{FACE, Fault, HOME, PERSON, SPOKEN, direct};

use super::{AGENT, HELPER, Harness, create, update};

#[test]
fn sessions_speak_under_their_own_names() {
    let harness = Harness::started();
    let topic = harness.world.say(HOME, "a topic");
    harness.until("the thread names its session", || {
        harness.shows(topic, "-# agent in project receives this conversation.")
    });
    let thread = format!("c{topic}");
    harness.delivered(harness.mail(AGENT, &thread, "An answer."));
    harness.delivered(harness.mail(HELPER, &thread, "A remark."));
    harness.delivered(harness.mail(AGENT, &thread, &create("board")));
    assert_eq!(
        harness.world.speakers(topic),
        ["meolli", "agent", "helper", "agent"]
    );
    let face = format!("https://cdn.discordapp.com/emojis/{FACE}.png?size=128");
    let seen = harness.world.seen();
    let mut spoken = seen.iter().filter(|seen| seen.target.starts_with(SPOKEN));
    assert!(spoken.all(|seen| seen.body["avatar_url"] == face));

    let message = harness.find(topic, "board is open").unwrap();
    harness.delivered(harness.mail(AGENT, &thread, &update("board", "changed")));
    harness.until("the edit is shown", || harness.shows(topic, "changed"));
    let control = harness.control_in(topic, message);
    harness.world.click(topic, message, &control);
    harness.until("the click arrives", || harness.received("meolli action"));
}

#[test]
fn a_lost_answer_does_not_double_what_a_session_said() {
    let harness = Harness::started();
    harness
        .world
        .fault(Fault::lose_reply("POST", SPOKEN).times(1));
    harness.delivered(harness.mail(AGENT, "home", "said once"));
    harness
        .world
        .fault(Fault::lose_reply("POST", SPOKEN).times(1));
    harness.delivered(harness.mail(AGENT, "home", &create("board")));
    harness.delivered(harness.mail(AGENT, "home", &update("board", "changed")));
    harness.until("the edit is shown", || harness.shows(HOME, "changed"));
    assert_eq!(harness.world.speakers(HOME), ["agent", "agent"]);
}

#[test]
fn a_message_that_appears_late_is_found() {
    let harness = Harness::started();
    let lost = Fault::lose_reply("POST", SPOKEN).times(1);
    harness.world.fault(lost);
    harness.world.hide_messages(1);
    harness.delivered(harness.mail(AGENT, "home", &create("board")));
    harness.delivered(harness.mail(AGENT, "home", &update("board", "changed")));
    harness.until("the edit is shown", || harness.shows(HOME, "changed"));
}

#[test]
fn what_never_appears_is_reported_and_not_repeated() {
    let harness = Harness::started();
    harness.world.clear_seen();
    harness
        .world
        .fault(Fault::refuse("POST", SPOKEN, 502, 0).times(1));
    harness.delivered(harness.mail(AGENT, "home", "lost on the way"));
    assert_eq!(harness.requests("POST", SPOKEN), 1);
    assert!(!harness.shows(HOME, "lost on the way"));
    harness.until("the session learns about it", || {
        harness.received("Discord may have posted a text message.")
    });
}

#[test]
fn the_bot_speaks_where_a_webhook_cannot() {
    let harness = Harness::started();
    let refused = Fault::refuse("GET", format!("/channels/{HOME}/webhooks"), 403, 50_013);
    harness.world.fault(refused);
    harness.delivered(harness.mail(AGENT, "home", &create("board")));
    harness.delivered(harness.mail(AGENT, "home", &update("board", "changed")));
    harness.until("the edit is shown", || harness.shows(HOME, "changed"));
    harness.world.heal();
    harness.delivered(harness.mail(AGENT, "home", "under my own name"));
    harness.world.delete_hook();
    harness.delivered(harness.mail(AGENT, "home", "the webhook is gone"));
    harness.delivered(harness.mail(AGENT, "home", "and there is another"));
    assert_eq!(
        harness.world.speakers(HOME),
        ["meolli", "agent", "meolli", "agent"]
    );
    harness.delivered(harness.mail(AGENT, "dm", "a direct message"));
    assert_eq!(harness.world.speakers(direct(PERSON)), ["meolli"]);
}

#[test]
fn a_direct_message_does_not_wait_for_the_webhook() {
    let harness = Harness::started();
    let broken = Fault::refuse("GET", format!("/channels/{HOME}/webhooks"), 503, 0);
    harness.world.fault(broken);
    harness.delivered(harness.mail(AGENT, "dm", "a direct message"));
    assert!(harness.shows(direct(PERSON), "a direct message"));
}

#[test]
fn a_surface_without_its_webhook_ends_and_the_next_one_works() {
    let harness = Harness::started();
    harness.surface("board");
    harness.world.delete_hook();
    harness.delivered(harness.mail(AGENT, "home", &update("board", "changed")));
    harness.until("the owner learns it", || {
        harness.received("can no longer be changed, so the surface has ended")
    });
    harness.until("the reader knows the old card is unavailable", || {
        harness.shows(HOME, "이 카드는 더 이상 쓸 수 없습니다")
    });
    harness.surface("next");
    harness.delivered(harness.mail(AGENT, "home", &update("next", "changed")));
    harness.until("the next one changes", || harness.shows(HOME, "changed"));
    assert_eq!(harness.world.speakers(HOME), ["agent", "meolli", "agent"]);
}
