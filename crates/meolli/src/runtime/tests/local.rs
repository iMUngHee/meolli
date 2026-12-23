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
    assert!(!harness.shows(HOME, "is gone"));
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
