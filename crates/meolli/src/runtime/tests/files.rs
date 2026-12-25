//! Files that a session attached, in its surfaces.

use std::path::Path;

use super::*;
use crate::files::Files;

/// Attaches a file and returns its address.
fn attach(harness: &Harness, name: &str, bytes: &str) -> String {
    let file = harness.path(name);
    std::fs::write(&file, bytes).unwrap();
    Files::beside(&harness.path("discord.sqlite"))
        .attach(Path::new(&file))
        .unwrap()
}

fn tagged(message: &Value) -> String {
    format!("<a2ui-json>{message}</a2ui-json>")
}

/// A surface with a tab for each file: a press of the first button shows the second.
fn tabs(first: &str, second: &str) -> String {
    let set = |value: &str| json!({"functionCall":{"@call":"setValue","args":{"path":"/tab","value":value}}});
    let show = |id: &str, file: &str| json!({"id":id,"component":"Show","value":id,"matches":{"@path":"/tab"},"children":[file]});
    tagged(&json!({"version":"1.0","createSurface":{
        "surfaceId":"tabs","catalogId":"urn:meolli:catalog:discord:v1","dataModel":{"tab":"one"},
        "components":[
            {"id":"root","component":"Message","children":["title","row","one","two"]},
            {"id":"title","component":"TextDisplay","content":"tabs are open"},
            {"id":"row","component":"ActionRow","children":["next","back"]},
            {"id":"next","component":"Button","label":"Next","action":set("two")},
            {"id":"back","component":"Button","label":"Back","action":set("one")},
            show("one","firstFile"), show("two","secondFile"),
            {"id":"firstFile","component":"File","url":first},
            {"id":"secondFile","component":"File","url":second}]}}))
}

/// Presses one of the buttons and returns the type of the answer.
fn press(harness: &Harness, message: u64, button: usize) -> Value {
    let posts = harness.world.posts(HOME);
    let (_, body) = posts.iter().find(|(id, _)| *id == message).unwrap();
    let custom = body[1]["components"][button]["custom_id"].as_str().unwrap();
    let click = harness.world.click(HOME, message, custom);
    harness.until("the press is answered", || {
        harness.world.callback(click).is_some()
    });
    harness.world.callback(click).unwrap().body["type"].clone()
}

fn names(harness: &Harness, message: u64) -> Vec<String> {
    let files = harness.world.files(message);
    files.into_iter().map(|(name, _)| name).collect()
}

/// The files each post or edit has uploaded so far, without the requests that had none.
fn uploads(harness: &Harness) -> Vec<Vec<String>> {
    let seen = harness.world.seen().into_iter();
    seen.map(|seen| seen.files)
        .filter(|files| !files.is_empty())
        .collect()
}

#[test]
fn an_edit_uploads_only_what_the_message_lacks() {
    let mut harness = Harness::started();
    let report = attach(&harness, "분기 보고서.pdf", "report");
    let shots = [
        attach(&harness, "a.png", "one"),
        attach(&harness, "a.png", "two"),
    ];
    let show = |children: &[&str]| json!({"id":"root","component":"Message","children":children});
    let gallery = json!({"id":"shots","component":"MediaGallery","items":{"@path":"/shots"}});
    let create = tagged(&json!({"version":"1.0","createSurface":{
        "surfaceId":"files","catalogId":"urn:meolli:catalog:discord:v1",
        "dataModel":{"shots":[{"url":shots[0]}]},
        "components":[show(&["title","shots"]),
            {"id":"title","component":"TextDisplay","content":"files are open"}, gallery]}}));
    harness.delivered(harness.mail(AGENT, "home", &create));
    let message = harness.find(HOME, "files are open").unwrap();
    assert_eq!(
        harness.world.files(message),
        [("a.png".into(), b"one".to_vec())]
    );

    // What the message holds is known after a restart, too.
    harness.stop();
    harness.start();
    harness.settle();
    let update = tagged(&json!([
        {"version":"1.0","updateDataModel":{"surfaceId":"files","path":"/shots",
            "value":[{"url":shots[0]},{"url":shots[1]}]}},
        {"version":"1.0","updateComponents":{"surfaceId":"files","components":[
            show(&["title","shots","report"]),
            {"id":"report","component":"File","url":report}]}}]));
    harness.delivered(harness.mail(AGENT, "home", &update));
    harness.until("the files are there", || {
        names(&harness, message).len() == 3
    });
    let files = harness.world.files(message);
    assert_eq!(files[0], ("a.png".into(), b"one".to_vec()));
    assert!(files[1].0.ends_with("-a.png") && files[1].1 == b"two");
    assert_eq!(files[2].1, b"report");
    let uploaded = uploads(&harness);
    assert_eq!(uploaded.len(), 2);
    assert_eq!(uploaded[1].len(), 2, "{uploaded:?}");
    let edit = harness
        .world
        .seen()
        .into_iter()
        .rfind(|seen| !seen.files.is_empty());
    let listed = &edit.unwrap().body["attachments"];
    assert_eq!(listed[2]["title"], "분기 보고서");

    let less = tagged(&json!({"version":"1.0","updateDataModel":{
        "surfaceId":"files","path":"/shots","value":[{"url":shots[1]}]}}));
    harness.delivered(harness.mail(AGENT, "home", &less));
    harness.until("the first file goes", || {
        names(&harness, message).len() == 2
    });
    assert_eq!(uploads(&harness).len(), 2);
    assert!(!harness.received("meolli error"));
}

#[test]
fn a_file_nobody_attached_is_refused_before_anything_is_posted() {
    let harness = Harness::started();
    let known = attach(&harness, "a.txt", "a");
    let body = tabs(&known, "meolli-file:0123456789abcdef01234567/b.txt");
    let seq = harness.mail(AGENT, "home", &body);
    harness.until("the mail has a result", || harness.status(seq).is_some());
    harness.until("the session learns why", || {
        harness.received("VALIDATION_FAILED") && harness.received("meolli attach")
    });
    assert!(!harness.shows(HOME, "tabs are open"));
}

#[test]
fn a_tab_uploads_its_file_once() {
    let harness = Harness::started();
    let (first, second) = (
        attach(&harness, "a.txt", "a"),
        attach(&harness, "b.txt", "b"),
    );
    harness.delivered(harness.mail(AGENT, "home", &tabs(&first, &second)));
    let message = harness.find(HOME, "tabs are open").unwrap();
    harness.roster("helper live\nagent gone");
    // The answer cannot carry the file, so an edit follows.
    assert_eq!(press(&harness, message, 0), 6);
    harness.until("the second file shows", || harness.shows(HOME, "/b.txt"));
    assert!(!harness.shows(HOME, "/a.txt"));
    assert_eq!(names(&harness, message), ["a.txt", "b.txt"]);
    harness.settle();
    for (button, shown) in [(1, "/a.txt"), (0, "/b.txt")] {
        assert_eq!(press(&harness, message, button), 7);
        assert!(harness.shows(HOME, shown));
    }
    assert_eq!(uploads(&harness), [["a.txt"], ["b.txt"]]);
}

#[test]
fn files_with_korean_names_open_and_go_up_once() {
    let harness = Harness::started();
    let (first, second) = (
        attach(&harness, "그림 1.png", "a"),
        attach(&harness, "보고서.txt", "b"),
    );
    harness.delivered(harness.mail(AGENT, "home", &tabs(&first, &second)));
    let message = harness.find(HOME, "tabs are open").unwrap();
    assert_eq!(press(&harness, message, 0), 6);
    harness.until("the second file shows", || harness.shows(HOME, "/file.txt"));
    harness.settle();
    for button in [1, 0] {
        assert_eq!(press(&harness, message, button), 7);
    }
    assert_eq!(uploads(&harness), [["1.png"], ["file.txt"]]);
}

#[test]
fn a_lost_answer_leaves_no_wrong_belief_about_the_files() {
    let harness = Harness::started();
    let (first, second) = (
        attach(&harness, "a.txt", "a"),
        attach(&harness, "b.txt", "b"),
    );
    harness
        .world
        .fault(Fault::lose_reply("POST", SPOKEN).times(1));
    harness.delivered(harness.mail(AGENT, "home", &tabs(&first, &second)));
    let message = harness.find(HOME, "tabs are open").unwrap();
    let edits = format!("{SPOKEN}/messages/");
    harness
        .world
        .fault(Fault::lose_reply("PATCH", edits).times(1));
    assert_eq!(press(&harness, message, 0), 6);
    harness.until("the edit is repeated", || uploads(&harness).len() == 3);
    harness.settle();
    assert_eq!(names(&harness, message), ["b.txt"]);
    // The first file went with the uncertain edit, so its tab uploads it again.
    assert_eq!(press(&harness, message, 1), 6);
    harness.until("the first file shows", || harness.shows(HOME, "/a.txt"));
    harness.settle();
    assert_eq!(press(&harness, message, 0), 7);
    assert!(!harness.received("meolli error"));
}

#[test]
fn a_copy_that_is_gone_is_reported() {
    let harness = Harness::started();
    let (first, second) = (
        attach(&harness, "a.txt", "a"),
        attach(&harness, "b.txt", "b"),
    );
    harness.delivered(harness.mail(AGENT, "home", &tabs(&first, &second)));
    let message = harness.find(HOME, "tabs are open").unwrap();
    std::fs::remove_dir_all(harness.path("files")).unwrap();
    assert_eq!(press(&harness, message, 0), 6);
    harness.until("the session learns why", || {
        harness.received("the attached file b.txt cannot be read")
    });
    assert!(harness.shows(HOME, "/a.txt"));
    harness.settle();
    assert_eq!(press(&harness, message, 1), 7, "the screen still works");
}

#[test]
fn a_refused_upload_leaves_the_screen_usable() {
    let harness = Harness::started();
    let (first, second) = (
        attach(&harness, "a.txt", "a"),
        attach(&harness, "b.txt", "b"),
    );
    harness.delivered(harness.mail(AGENT, "home", &tabs(&first, &second)));
    let message = harness.find(HOME, "tabs are open").unwrap();
    let edits = format!("{SPOKEN}/messages/");
    harness
        .world
        .fault(Fault::refuse("PATCH", edits, 413, 40_005).times(1));
    assert_eq!(press(&harness, message, 0), 6);
    harness.until("the session learns why", || {
        harness.received("this version was not shown") && harness.received("refused by the fake")
    });
    harness.settle();
    assert_eq!(press(&harness, message, 1), 7);
    assert_eq!(press(&harness, message, 0), 6);
    harness.until("the second file shows", || harness.shows(HOME, "/b.txt"));
    assert_eq!(names(&harness, message), ["a.txt", "b.txt"]);
    assert_eq!(uploads(&harness).last().unwrap(), &["b.txt"]);
}

#[test]
fn a_press_is_taken_back_after_failures_and_a_restart() {
    let mut harness = Harness::started();
    let (first, second) = (
        attach(&harness, "a.txt", "a"),
        attach(&harness, "b.txt", "b"),
    );
    harness.delivered(harness.mail(AGENT, "home", &tabs(&first, &second)));
    let message = harness.find(HOME, "tabs are open").unwrap();
    let edits = format!("{SPOKEN}/messages/");
    harness.world.fault(Fault::refuse("PATCH", &edits, 502, 0));
    assert_eq!(press(&harness, message, 0), 6);
    let tries = || {
        let seen = harness.world.seen().into_iter();
        seen.filter(|seen| seen.method == "PATCH").count()
    };
    harness.until("the edit is tried", || tries() > 0);
    harness.stop();
    harness.world.heal();
    harness
        .world
        .fault(Fault::refuse("PATCH", &edits, 413, 40_005).times(1));
    harness.start();
    harness.settle();
    harness.until("the session learns why", || {
        harness.received("this version was not shown")
    });
    harness.until("the message is confirmed as it was", || {
        harness.world.seen().last().unwrap().files.is_empty() && harness.shows(HOME, "/a.txt")
    });
    harness.settle();
    assert_eq!(press(&harness, message, 0), 6);
    harness.until("the second file shows", || harness.shows(HOME, "/b.txt"));
}

#[test]
fn each_refused_version_is_reported() {
    let harness = Harness::started();
    let (first, second) = (
        attach(&harness, "a.txt", "a"),
        attach(&harness, "b.txt", "b"),
    );
    harness.delivered(harness.mail(AGENT, "home", &tabs(&first, &second)));
    let message = harness.find(HOME, "tabs are open").unwrap();
    let edits = format!("{SPOKEN}/messages/");
    let errors = || {
        let inbox = harness.inbox();
        let bodies = inbox.iter().filter_map(|mail| mail["body"].as_str());
        bodies
            .filter(|body| body.contains("this version was not shown"))
            .count()
    };
    let refuse = || {
        let fault = Fault::refuse("PATCH", &edits, 413, 40_005).times(1);
        harness.world.fault(fault);
    };
    refuse();
    assert_eq!(press(&harness, message, 0), 6);
    harness.until("the press is reported", || errors() == 1);
    harness.settle();
    refuse();
    let update =
        json!({"version":"1.0","updateDataModel":{"surfaceId":"tabs","path":"/tab","value":"two"}});
    harness.delivered(harness.mail(AGENT, "home", &tagged(&update)));
    harness.until("the update is reported", || errors() == 2);
}

/// A directory opened so that its date can be set.
#[cfg(not(windows))]
fn opened(directory: &std::path::Path) -> std::fs::File {
    std::fs::File::open(directory).unwrap()
}

#[cfg(windows)]
fn opened(directory: &std::path::Path) -> std::fs::File {
    use std::os::windows::fs::OpenOptionsExt as _;
    const FILE_WRITE_ATTRIBUTES: u32 = 0x100;
    // Windows opens a directory only with this flag.
    const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
    std::fs::OpenOptions::new()
        .access_mode(FILE_WRITE_ATTRIBUTES)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(directory)
        .unwrap()
}

#[test]
fn the_file_of_a_screen_that_may_come_back_is_kept() {
    let mut harness = Harness::started();
    let files = ["a.txt", "b.txt"].map(|name| attach(&harness, name, name));
    let set =
        json!({"functionCall":{"@call":"setValue","args":{"path":"/current","value":files[1]}}});
    let create = json!({"version":"1.0","createSurface":{
        "surfaceId":"viewer","catalogId":"urn:meolli:catalog:discord:v1",
        "dataModel":{"current":files[0]},"components":[
            {"id":"root","component":"Message","children":["title","row","file"]},
            {"id":"title","component":"TextDisplay","content":"the viewer is open"},
            {"id":"row","component":"ActionRow","children":["next"]},
            {"id":"next","component":"Button","label":"Next","action":set},
            {"id":"file","component":"File","url":{"@path":"/current"}}]}});
    harness.delivered(harness.mail(AGENT, "home", &tagged(&create)));
    let message = harness.find(HOME, "the viewer is open").unwrap();
    let edits = format!("{SPOKEN}/messages/");
    harness.world.fault(Fault::refuse("PATCH", &edits, 502, 0));
    assert_eq!(press(&harness, message, 0), 6);
    harness.stop();
    let old = std::time::SystemTime::now() - Duration::from_hours(8 * 24);
    for copy in std::fs::read_dir(harness.path("files")).unwrap() {
        let copy = opened(&copy.unwrap().path());
        copy.set_modified(old).unwrap();
    }
    harness.start();
    harness.settle();
    harness.settle();
    harness.world.heal();
    harness
        .world
        .fault(Fault::refuse("PATCH", &edits, 413, 40_005).times(1));
    harness.until("the session learns why", || {
        harness.received("this version was not shown")
    });
    harness.settle();
    assert_eq!(names(&harness, message), ["a.txt"]);
    assert_eq!(
        harness
            .inbox()
            .iter()
            .filter(|mail| mail["body"].as_str().unwrap().contains("cannot be read"))
            .count(),
        0
    );
}

#[test]
fn only_files_that_no_tab_shows_are_deleted() {
    let mut harness = Harness::started();
    let files = ["a.txt", "b.txt", "c.txt"].map(|name| attach(&harness, name, name));
    let copies = files.each_ref().map(|address| {
        let id = address.trim_start_matches("meolli-file:");
        harness.path("files").join(id.split('/').next().unwrap())
    });
    harness.delivered(harness.mail(AGENT, "home", &tabs(&files[0], &files[1])));
    let message = harness.find(HOME, "tabs are open").unwrap();
    harness.stop();
    let old = std::time::SystemTime::now() - Duration::from_hours(8 * 24);
    for copy in &copies {
        let copy = opened(copy);
        copy.set_modified(old).unwrap();
    }
    harness.start();
    harness.settle();
    harness.until("the unused copy goes", || !copies[2].exists());
    assert_eq!(press(&harness, message, 0), 6);
    harness.until("the hidden tab has its file", || {
        harness.shows(HOME, "/b.txt")
    });
}

#[test]
fn an_ended_surface_keeps_the_files_it_shows() {
    let harness = Harness::started();
    let (first, second) = (
        attach(&harness, "a.txt", "a"),
        attach(&harness, "b.txt", "b"),
    );
    harness.delivered(harness.mail(AGENT, "home", &tabs(&first, &second)));
    let message = harness.find(HOME, "tabs are open").unwrap();
    press(&harness, message, 0);
    harness.until("the second file shows", || harness.shows(HOME, "/b.txt"));
    assert_eq!(names(&harness, message), ["a.txt", "b.txt"]);
    let end = tagged(&json!({"version":"1.0","deleteSurface":{"surfaceId":"tabs"}}));
    harness.delivered(harness.mail(AGENT, "home", &end));
    harness.until("the hidden file goes", || {
        names(&harness, message) == ["b.txt"]
    });
    assert!(harness.shows(HOME, "/b.txt"));
}
