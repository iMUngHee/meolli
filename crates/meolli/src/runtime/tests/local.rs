//! Controls that change the screen without the session.

use super::*;

fn answer(harness: &Harness, interaction: u64) -> Value {
    harness.until("the interaction is answered", || {
        harness.world.callback(interaction).is_some()
    });
    harness.world.callback(interaction).unwrap().body
}

/// A surface with two tabs, the second of which holds `texts` texts.
fn tabs(texts: usize) -> String {
    let set = |value: &str| json!({"functionCall":{"@call":"setValue","args":{"path":"/tab","value":value}}});
    let items = vec![json!({}); texts];
    let message = json!([{"version":"1.0","createSurface":{
        "surfaceId":"tabs","catalogId":"urn:meolli:catalog:discord:v1",
        "dataModel":{"tab":"one","items":items},
        "components":[
            {"id":"root","component":"Message","children":["title","row","one","two"]},
            {"id":"title","component":"TextDisplay","content":"tabs are open"},
            {"id":"row","component":"ActionRow","children":["next"]},
            {"id":"next","component":"Button","label":"Next","action":set("two")},
            {"id":"one","component":"Show","value":{"@path":"/tab"},"matches":"one","children":["oneText"]},
            {"id":"oneText","component":"TextDisplay","content":"first tab"},
            {"id":"two","component":"Show","value":{"@path":"/tab"},"matches":"two",
                "children":{"componentId":"twoText","path":"/items"}},
            {"id":"twoText","component":"TextDisplay","content":"second tab"}]}}]);
    format!("<a2ui-json>{message}</a2ui-json>")
}

#[test]
fn a_tab_changes_although_its_session_is_gone() {
    let harness = Harness::started();
    harness.delivered(harness.mail(AGENT, "home", &tabs(1)));
    let message = harness.find(HOME, "tabs are open").unwrap();
    harness.roster("helper live\nagent gone");
    let before = harness.inbox().len();
    let click = harness
        .world
        .click(HOME, message, &harness.control(message));
    let answer = answer(&harness, click);
    assert_eq!(answer["type"], 7);
    assert!(answer.to_string().contains("second tab"), "{answer}");
    harness.until("the message changes", || harness.shows(HOME, "second tab"));
    assert!(!harness.shows(HOME, "first tab"));
    // Mail that was sent later has arrived, so nothing about the press is on its way.
    harness.settle();
    assert_eq!(harness.inbox().len(), before + 1);
    assert!(!harness.shows(HOME, "전달되지 않았습니다"));
}

/// The first button in the last row of an approval card.
fn run_button(card: &Value) -> String {
    let row = card[0]["components"].as_array().unwrap().last().unwrap();
    row["components"][0]["custom_id"].as_str().unwrap().into()
}

#[test]
fn an_approval_shows_its_answer_at_once_and_reaches_the_session_once() {
    let harness = Harness::started();
    let command = "git push --force origin main";
    let request = crate::approval::Request {
        command,
        target: "me/site",
        folder: "/work/site",
        note: "Three commits are lost.",
    };
    harness.delivered(harness.mail(AGENT, "home", &request.card("approval_1").unwrap()));
    let message = harness.find(HOME, command).unwrap();
    let posts = harness.world.posts(HOME);
    let (_, body) = posts.iter().find(|(id, _)| *id == message).unwrap();
    let run = run_button(body);
    let click = harness.world.click(HOME, message, &run);
    let answered = answer(&harness, click);
    assert_eq!(answered["type"], 7);
    assert!(
        answered.to_string().contains("Run was chosen."),
        "{answered}"
    );
    assert!(!answered.to_string().contains("Don't run"), "{answered}");
    let rows = answered["data"]["components"][0]["components"]
        .as_array()
        .unwrap();
    assert!(
        rows[0]["content"]
            .as_str()
            .unwrap()
            .contains("Run was chosen.")
    );
    assert!(!answered.to_string().contains("Run this command once?"));
    assert!(answered.to_string().contains(command));
    assert!(answered.to_string().contains(request.note));
    // A second tap that was already on its way.
    let again = harness.world.click(HOME, message, &run);
    answer(&harness, again);
    harness.settle();
    let mail = harness.inbox();
    let bodies = mail.iter().map(|mail| mail["body"].as_str().unwrap());
    let presses: Vec<_> = bodies
        .filter(|body| body.starts_with("meolli action"))
        .collect();
    let [press] = presses[..] else {
        panic!("one press, not {presses:?}")
    };
    let mut lines = press.lines();
    assert!(
        lines
            .next()
            .unwrap()
            .starts_with("meolli action \"approve\" ")
    );
    assert_eq!(lines.next(), Some("meolli user: your user pressed this."));
    assert_eq!(lines.next(), Some("<a2ui-event>"));
    let event: Value = serde_json::from_str(lines.next().unwrap()).unwrap();
    assert_eq!(
        event["action"]["context"],
        json!({"command": command, "target": "me/site", "folder": "/work/site"})
    );
}

#[test]
fn an_approval_says_on_its_card_what_came_of_it() {
    let harness = Harness::started();
    for (id, outcome, shown) in [
        ("approval_1", "done", "**It ran.**"),
        ("approval_2", "failed", "**It did not run.**"),
    ] {
        let request = crate::approval::Request {
            command: id,
            target: "me/site",
            folder: "/work/site",
            note: "Three commits are lost.",
        };
        harness.delivered(harness.mail(AGENT, "home", &request.card(id).unwrap()));
        let card = harness.find(HOME, "Run this command once?").unwrap();
        let posts = harness.world.posts(HOME);
        let (_, body) = posts.iter().find(|(id, _)| *id == card).unwrap();
        harness.world.click(HOME, card, &run_button(body));
        harness.until("the card shows the choice", || {
            harness.find(HOME, "Run was chosen.") == Some(card)
        });
        let next = crate::approval::next(id);
        let block = next.lines().find(|line| line.contains("<a2ui-json>"));
        let block = block
            .unwrap()
            .replace("\"done\"", &format!("\"{outcome}\""));
        let report = format!("What came of {id}.");
        harness.delivered(harness.mail(AGENT, "home", &format!("{report}\n{block}")));
        harness.until("the card shows the outcome", || {
            harness.find(HOME, shown) == Some(card)
        });
        assert!(!harness.shows(HOME, "Run was chosen."));
        assert!(harness.shows(HOME, &report));
    }
}

#[test]
fn a_press_that_makes_the_message_too_big_is_reported_once() {
    let harness = Harness::started();
    harness.delivered(harness.mail(AGENT, "home", &tabs(41)));
    let message = harness.find(HOME, "tabs are open").unwrap();
    for _ in 0..2 {
        let click = harness
            .world
            .click(HOME, message, &harness.control(message));
        assert_eq!(answer(&harness, click)["type"], 4);
    }
    harness.until("the session learns why", || {
        harness.received("component next was refused: A message shows at most 40")
    });
    harness.settle();
    let reports = harness.inbox().into_iter();
    let reports = reports.filter(|mail| {
        mail["body"]
            .as_str()
            .unwrap()
            .contains("at most 40 components")
    });
    assert_eq!(reports.count(), 1);
    assert!(harness.shows(HOME, "first tab"));
}
