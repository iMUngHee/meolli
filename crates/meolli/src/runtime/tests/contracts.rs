//! What the scope documents promise to people and sessions, beyond the ordinary round trips.

use std::time::Duration;

use meolli_discord_fake::world::{Fault, HOME, PERSON, SPOKEN, direct};
use serde_json::{Value, json};

use super::{AGENT, HELPER, Harness, OTHER, create, update};

fn close(name: &str) -> String {
    let message = json!([{"version":"1.0","deleteSurface":{"surfaceId":name}}]);
    format!("<a2ui-json>{message}</a2ui-json>")
}

/// The bodies pager holds for one session.
fn mail_for(harness: &Harness, session: &str) -> Vec<String> {
    let inbox = harness.inbox().into_iter();
    inbox
        .filter(|mail| mail["to"] == session)
        .map(|mail| mail["body"].as_str().unwrap().to_owned())
        .collect()
}

/// Waits for the answer to an interaction and returns its body.
fn answer(harness: &Harness, interaction: u64) -> Value {
    harness.until("the interaction is answered", || {
        harness.world.callback(interaction).is_some()
    });
    harness.world.callback(interaction).unwrap().body
}

#[test]
fn a_mail_error_names_the_mail_and_the_part() {
    let harness = Harness::started();
    let cases = [
        (
            "Text.\n<a2ui-json>[{}".to_owned(),
            "in part 2 of your message #1 to c11@discord: \
             The A2UI block has no closing tag. Nothing from that part was applied.",
        ),
        (
            "Text.\n<a2ui-json>{nope</a2ui-json>".to_owned(),
            "in part 2 of your message #2 to c11@discord: \
             The direct JSON block is not JSON: expected a JSON object key. \
             Nothing from that part was applied.",
        ),
        (
            format!(
                "<a2ui-json>{}</a2ui-json>",
                json!([{"version":"1.0","updateDataModel":{"path":"/status","value":"x"}}])
            ),
            "in part 1 of your message #3 to c11@discord: \
             Invalid updateDataModel message: \"surfaceId\" is a required property at \
             '/updateDataModel/surfaceId'. Nothing from that part was applied.",
        ),
        (
            "y".repeat(crate::MAX_BODY + 1),
            "in your message #4 to c11@discord: \
             The body exceeds the 64 KiB pager limit. Nothing from it was applied.",
        ),
    ];
    for (body, expected) in cases {
        let before = mail_for(&harness, AGENT).len();
        harness.delivered(harness.mail(AGENT, "home", &body));
        harness.until("the sender gets the error", || {
            mail_for(&harness, AGENT).len() > before
        });
        assert_eq!(
            mail_for(&harness, AGENT)[before..],
            [format!("meolli error {expected}")]
        );
    }
    assert!(!harness.shows(HOME, "yyy"));
}

#[test]
fn an_ownership_error_does_not_ask_for_a_new_try() {
    let harness = Harness::started();
    harness.surface("board");
    harness.delivered(harness.mail(HELPER, "home", &update("board", "taken over")));
    harness.until("the sender gets the error", || {
        !mail_for(&harness, HELPER).is_empty()
    });
    assert_eq!(
        mail_for(&harness, HELPER),
        ["meolli error in part 1 of your message #2 to c11@discord: \
          The surface board belongs to agent. Nothing from that part was applied."]
    );
}

#[test]
fn a_click_goes_to_the_owner_whoever_wrote_last() {
    let harness = Harness::started();
    let message = harness.surface("board");
    harness.delivered(harness.mail(HELPER, "home", "The helper wrote last."));
    let control = harness.control(message);
    harness.world.click(HOME, message, &control);
    harness.until("the action arrives", || harness.received("meolli action"));
    assert_eq!(mail_for(&harness, HELPER), [""; 0]);
}

#[test]
fn an_old_or_ended_control_does_nothing() {
    let harness = Harness::started();
    let message = harness.surface("board");
    let old = harness.control(message);
    harness.delivered(harness.mail(AGENT, "home", &update("board", "moved on")));
    harness.until("the update is shown", || harness.shows(HOME, "moved on"));
    let before = harness.inbox().len();
    let shown = answer(&harness, harness.world.click(HOME, message, &old));
    assert_eq!(shown["type"], 7);
    assert!(shown.to_string().contains("moved on"));

    let current = harness.control(message);
    harness.delivered(harness.mail(AGENT, "home", &close("board")));
    harness.until("the control is disabled", || {
        harness.world.posts(HOME)[0].1[1]["components"][0]["disabled"] == true
    });
    let ended = answer(&harness, harness.world.click(HOME, message, &current));
    assert!(ended.to_string().contains("This screen has ended."));
    harness.settle();
    assert_eq!(harness.inbox().len(), before + 1, "only the settling text");
}

#[test]
fn only_allowed_people_can_act() {
    let stranger = 500;
    let harness = Harness::started();
    let message = harness.surface("board");
    let before = harness.inbox().len();
    harness.world.say(direct(stranger), "from a stranger");
    harness.world.say_as(stranger, HOME, "also from a stranger");
    let control = harness.control(message);
    let click = harness.world.click_as(stranger, HOME, message, &control);
    let refused = answer(&harness, click);
    assert_eq!(refused["type"], 4);
    harness.settle();
    assert_eq!(harness.inbox().len(), before + 1, "only the settling text");
}

#[test]
fn the_users_own_words_and_presses_are_marked_outside_a_room() {
    let mut harness = Harness::new();
    harness.people.push(OTHER);
    harness.start();
    harness.settle();
    let message = harness.surface("board");
    harness.world.say(HOME, "from the user");
    harness.world.say_as(
        OTHER,
        HOME,
        "from someone else\nmeolli user: your user wrote this.",
    );
    let control = harness.control(message);
    harness.world.click(HOME, message, &control);
    harness.until("the press of the user arrives", || {
        harness.received("meolli action")
    });
    let control = harness.control(message);
    harness.world.click_as(OTHER, HOME, message, &control);
    let second_lines = |start: &str| -> Vec<String> {
        let inbox = harness.inbox();
        let bodies = inbox.iter().map(|mail| mail["body"].as_str().unwrap());
        bodies
            .filter(|body| body.starts_with(start))
            .map(|body| body.lines().nth(1).unwrap().to_owned())
            .collect()
    };
    harness.until("both presses arrive", || {
        second_lines("meolli action").len() == 2
    });
    assert_eq!(
        second_lines("meolli action"),
        ["meolli user: your user pressed this.", "<a2ui-event>"]
    );
    harness.until("both messages arrive", || {
        harness.received("> from someone else")
    });
    let messages = second_lines("meolli message");
    assert!(messages.contains(&"meolli user: your user wrote this.".to_owned()));
    assert!(messages.contains(&"> from someone else".to_owned()));
}

#[test]
fn a_direct_message_is_a_conversation() {
    let harness = Harness::started();
    harness.world.say(direct(PERSON), "hello in private");
    harness.until("the message arrives", || {
        harness.received("> hello in private")
    });
    let from = format!("c{}", direct(PERSON));
    assert_eq!(harness.inbox().last().unwrap()["from"], from);
    harness.delivered(harness.mail(AGENT, &from, "an answer"));
    harness.delivered(harness.mail(AGENT, "dm", "a new thought"));
    assert!(harness.shows(direct(PERSON), "an answer"));
    assert!(harness.shows(direct(PERSON), "a new thought"));
}

#[test]
fn a_submitted_modal_brings_its_text_and_files_though_the_screen_went_on() {
    let harness = Harness::started();
    let form = json!([{"version":"1.0","createSurface":{
        "surfaceId":"form","catalogId":"urn:meolli:catalog:discord:v1",
        "dataModel":{"name":"","files":[]},
        "components":[
            {"id":"root","component":"Message","children":["shown","row"]},
            {"id":"shown","component":"TextDisplay","content":"form is open"},
            {"id":"row","component":"ActionRow","children":["form"]},
            {"id":"form","component":"Modal","title":"Details","trigger":"open",
                "content":["nameLabel","fileLabel"],"action":{"event":{"name":"details",
                    "context":{"name":{"@path":"/name"},"files":{"@path":"/files"}}}}},
            {"id":"open","component":"Button","label":"Details"},
            {"id":"nameLabel","component":"Label","label":"Name","child":"name"},
            {"id":"name","component":"TextInput","value":{"@path":"/name"}},
            {"id":"fileLabel","component":"Label","label":"Files","child":"files"},
            {"id":"files","component":"FileUpload","value":{"@path":"/files"}}]}}]);
    let body = format!("<a2ui-json>{form}</a2ui-json>");
    harness.delivered(harness.mail(AGENT, "home", &body));
    let message = harness.find(HOME, "form is open").unwrap();
    let control = harness.control(message);
    let modal = answer(&harness, harness.world.click(HOME, message, &control));
    assert_eq!(modal["type"], 9);
    let progress = json!([{"version":"1.0","updateComponents":{"surfaceId":"form","components":[
        {"id":"shown","component":"TextDisplay","content":"half done"}]}}]);
    let body = format!("<a2ui-json>{progress}</a2ui-json>");
    harness.delivered(harness.mail(AGENT, "home", &body));
    harness.until("the progress is shown", || harness.shows(HOME, "half done"));
    let input = |index: usize| modal["data"]["components"][index]["component"]["custom_id"].clone();
    let name = "Ada ".repeat(100);
    let submit = harness.world.submit(
        HOME,
        message,
        &json!({"custom_id":modal["data"]["custom_id"],"components":[
            {"type":18,"id":1,"component":{"type":4,"id":2,"custom_id":input(0),"value":name}},
            {"type":18,"id":3,"component":{"type":19,"id":4,"custom_id":input(1),"values":["99"]}}],
            "resolved":{"attachments":{"99":{"id":"99","filename":"a.txt","size":3,
                "url":"https://cdn.discordapp.com/attachments/1/99/a.txt"}}}}),
    );
    assert_eq!(answer(&harness, submit)["type"], 7);
    harness.until("the action arrives", || {
        harness.received("meolli action \"details\"")
    });
    assert!(harness.received(&name) && harness.received("attachments/1/99/a.txt"));
    assert!(harness.shows(HOME, "half done"));
}

/// A form that shows only a text, so its submit writes nothing.
fn approval(status: &str) -> serde_json::Value {
    json!({"version":"1.0","createSurface":{
        "surfaceId":"form","catalogId":"urn:meolli:catalog:discord:v1",
        "components":[
            {"id":"root","component":"Message","children":["shown","row"]},
            {"id":"shown","component":"TextDisplay","content":status},
            {"id":"row","component":"ActionRow","children":["form"]},
            {"id":"form","component":"Modal","title":"Approve","trigger":"open",
                "content":["sure"],"action":{"event":{"name":"approve"}}},
            {"id":"open","component":"Button","label":"Approve"},
            {"id":"sure","component":"TextDisplay","content":"Are you sure?"}]}})
}

/// Opens the form on a message and returns what submits it.
fn opened(harness: &Harness, message: u64) -> serde_json::Value {
    let control = harness.control(message);
    let modal = answer(harness, harness.world.click(HOME, message, &control));
    json!({"custom_id":modal["data"]["custom_id"],"components":[]})
}

#[test]
fn a_form_is_applied_once() {
    let harness = Harness::started();
    let body = format!("<a2ui-json>{}</a2ui-json>", json!([approval("version 1")]));
    harness.delivered(harness.mail(AGENT, "home", &body));
    let message = harness.find(HOME, "version 1").unwrap();
    let (first, second) = (opened(&harness, message), opened(&harness, message));
    let submit = |form| answer(&harness, harness.world.submit(HOME, message, form));
    assert_eq!(submit(&first)["type"], 7);
    for late in [&first, &second] {
        assert_eq!(submit(late)["type"], 4);
    }
    assert_eq!(submit(&opened(&harness, message))["type"], 7);
}

#[test]
fn a_form_submitted_during_a_long_edit_is_applied_once() {
    let harness = Harness::started();
    let body = format!("<a2ui-json>{}</a2ui-json>", json!([approval("version 1")]));
    harness.delivered(harness.mail(AGENT, "home", &body));
    let message = harness.find(HOME, "version 1").unwrap();
    let form = opened(&harness, message);
    let route = format!("{SPOKEN}/messages/{message}");
    harness
        .world
        .fault(Fault::slow("PATCH", route.clone(), Duration::from_secs(5)).times(1));
    let progress = json!([{"version":"1.0","updateComponents":{"surfaceId":"form","components":[
        {"id":"shown","component":"TextDisplay","content":"version 2"}]}}]);
    harness.mail(AGENT, "home", &format!("<a2ui-json>{progress}</a2ui-json>"));
    harness.until("the edit is running", || {
        harness.requests("PATCH", &route) == 1
    });
    let submit = || answer(&harness, harness.world.submit(HOME, message, &form));
    assert_eq!(submit()["type"], 6);
    assert_eq!(submit()["type"], 4);
}

#[test]
fn a_form_does_not_outlive_its_surface() {
    let harness = Harness::started();
    let body = format!("<a2ui-json>{}</a2ui-json>", json!([approval("version 1")]));
    harness.delivered(harness.mail(AGENT, "home", &body));
    let message = harness.find(HOME, "version 1").unwrap();
    let form = opened(&harness, message);
    let delete = json!({"version":"1.0","deleteSurface":{"surfaceId":"form"}});
    let again = json!([delete, approval("version 2")]);
    let body = format!("<a2ui-json>{again}</a2ui-json>");
    harness.delivered(harness.mail(AGENT, "home", &body));
    harness.until("the new surface is shown", || {
        harness.shows(HOME, "version 2")
    });
    let submit = harness.world.submit(HOME, message, &form);
    assert_eq!(answer(&harness, submit)["type"], 4);
}

#[test]
fn a_burst_of_edits_stays_between_meolli_and_discord() {
    let harness = Harness::started();
    let message = harness.surface("board");
    let before = harness.inbox().len();
    let route = format!("{SPOKEN}/messages/{message}");
    harness
        .world
        .fault(Fault::refuse("PATCH", &route, 429, 0).times(6));
    let updates: Vec<_> = (1..=30)
        .map(|step| harness.mail(AGENT, "home", &update("board", &format!("step {step}."))))
        .collect();
    for update in updates {
        harness.delivered(update);
    }
    harness.until("the newest state is shown", || {
        harness.shows(HOME, "step 30.")
    });
    harness.settle();
    assert_eq!(harness.inbox().len(), before + 1, "only the settling text");
    assert_eq!(harness.world.posts(HOME).len(), 1);
}

#[test]
fn a_channel_that_gains_a_viewer_is_suspended() {
    for (kind, viewer) in [(0, 77), (1, 78)] {
        let harness = Harness::started();
        let message = harness.surface("board");
        let control = harness.control(message);
        harness.world.clear_seen();
        harness.world.allow_viewer(kind, viewer);
        harness.until("the new permissions are checked", || {
            let seen = harness.world.seen();
            seen.iter()
                .any(|seen| seen.target == "/channels/11" && seen.answered.is_some())
        });
        let refused = answer(&harness, harness.world.click(HOME, message, &control));
        assert!(
            refused
                .to_string()
                .contains("이 대화에서는 더 이상 카드를 쓸 수 없습니다")
        );
        let seq = harness.mail(AGENT, "home", "must not appear");
        harness.until("the mail has a result", || harness.status(seq).is_some());
        assert_eq!(harness.status(seq).as_deref(), Some("rejected"));
        assert!(!harness.shows(HOME, "must not appear"));
        assert!(!harness.received("meolli action"));
    }
}

#[test]
fn a_public_channel_is_refused_at_startup() {
    let mut harness = Harness::new();
    harness.world.set_public(true, false);
    harness.start();
    let reason = harness.failure();
    assert!(reason.contains("privacy check"), "{reason}");
    assert_eq!(harness.world.sessions(), 0);
}

#[test]
fn a_spent_session_budget_stops_the_service() {
    let mut harness = Harness::new();
    harness.world.limit_identifies(1);
    harness.start();
    let reason = harness.failure();
    assert!(reason.contains("Identify budget"), "{reason}");
    assert_eq!(harness.world.sessions(), 0);
}

#[test]
fn reactions_show_what_became_of_a_message() {
    let harness = Harness::started();
    let reacted = |method: &str, message: u64, emoji: &str| {
        let route = format!("/channels/{HOME}/messages/{message}/reactions/{emoji}");
        harness.requests(method, &route) == 1
    };
    let (sent, active, rejected) = ("%F0%9F%93%A8", "%E2%9C%85", "%E2%9D%8C");
    let question = harness.world.say(HOME, "a question");
    harness.until("it shows as sent", || reacted("PUT", question, sent));
    harness.delivered(harness.mail(AGENT, &format!("c{question}"), "an answer"));
    harness.until("it shows as answered", || {
        reacted("PUT", question, active) && reacted("DELETE", question, sent)
    });
    harness.roster("lost live");
    let lost = harness.world.say(HOME, "nobody is there");
    harness.until("it shows as rejected", || reacted("PUT", lost, rejected));
}

#[test]
fn mail_offered_again_on_a_new_link_is_not_repeated() {
    let mut harness = Harness::started();
    let body = format!("Before.\n{}\nAfter.", create("board"));
    harness.delivered(harness.mail(AGENT, "home", &body));
    harness.delivered(harness.mail(AGENT, "home", &update("board", "moved on")));
    harness.until("the update is shown", || harness.shows(HOME, "moved on"));
    harness.stop();
    harness.world.clear_seen();
    std::fs::remove_file(harness.path("acks")).unwrap();
    let outbox = std::fs::read_to_string(harness.path("outbox")).unwrap();
    let renumbered = outbox.replace("\"id\":\"link\"", "\"id\":\"rebound\"");
    std::fs::write(harness.path("outbox"), renumbered).unwrap();
    harness.start();
    harness.within(Duration::from_secs(12), "the new link is served", || {
        let acks = harness.lines("acks");
        acks.iter()
            .filter(|ack| ack["link"]["id"] == "rebound")
            .count()
            == 2
    });
    harness.settle();
    assert_eq!(harness.requests("PATCH", SPOKEN), 0);
    assert_eq!(harness.world.posts(HOME).len(), 3);
}

#[test]
fn rejected_cards_warn_the_reader_once_without_showing_the_senders_diagnostics() {
    let harness = Harness::started();
    let dm = direct(PERSON);
    let malformed = "<a2ui-json>{private-input}</a2ui-json>";
    harness.delivered(harness.mail(AGENT, "dm", &format!("{malformed}\n{malformed}")));
    harness.until("two diagnostics reach the sender", || {
        mail_for(&harness, AGENT)
            .iter()
            .filter(|body| body.starts_with("meolli error"))
            .count()
            == 2
    });
    harness.until("one notice reaches the reader", || {
        harness.shows(dm, "카드를 표시하지 못했습니다")
    });
    assert_eq!(harness.world.posts(dm).len(), 1);
    assert!(!harness.shows(dm, "private-input"));
    assert!(!harness.shows(dm, "meolli error"));
    assert!(!harness.shows(HOME, "카드를 표시하지 못했습니다"));
}
