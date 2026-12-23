//! Restarts from the state that a killed process leaves behind.

use std::time::Duration;

use meolli_discord_fake::world::{Fault, HOME, SPOKEN};
use meolli_store::{Store, SurfaceChange};
use serde_json::{Value, json};

use super::{AGENT, Harness, create, now_ms, update};

/// What a kill leaves: the database with its log, and what pager had taken and offered.
const REMAINS: [&str; 4] = ["discord.sqlite", "discord.sqlite-wal", "inbox", "acks"];

impl Harness {
    /// Keeps the files as they are now.
    fn remember(&self) {
        for name in REMAINS {
            if self.path(name).exists() {
                std::fs::copy(self.path(name), self.path(&format!("kept-{name}"))).unwrap();
            }
        }
    }

    /// Continues from the remembered files, as if the process had been killed at that moment.
    fn kill(&mut self) {
        self.stop();
        let _ = std::fs::remove_file(self.path("discord.sqlite-shm"));
        for name in REMAINS {
            let _ = std::fs::remove_file(self.path(name));
            let _ = std::fs::rename(self.path(&format!("kept-{name}")), self.path(name));
        }
    }
}

/// Kills the service after Discord got a new surface and before its answer arrived.
fn killed_while_posting(waited: Duration) {
    let mut harness = Harness::started();
    harness.world.clear_seen();
    harness
        .world
        .fault(Fault::slow("POST", SPOKEN, Duration::from_millis(700)));
    let body = format!("Before.\n{}\nAfter.", create("board"));
    let seq = harness.mail(AGENT, "home", &body);
    harness.until("the surface is on its way", || {
        harness.requests("POST", SPOKEN) == 2
    });
    harness.remember();
    // Discord takes the request that is on its way, and the old process gets no further.
    harness.world.heal();
    for route in [SPOKEN, "/channels/"] {
        harness
            .world
            .fault(Fault::refuse("POST", route, 403, 50_013));
    }
    harness.until("Discord has the surface", || {
        harness.shows(HOME, "board is open")
    });
    harness.kill();
    harness.world.heal();
    let store = Store::open(&harness.path("discord.sqlite")).unwrap();
    let marker = store.surfaces().unwrap()[0].1["marker"].as_u64().unwrap();
    let marker = u32::try_from(marker).unwrap();
    let send = store.send(marker).unwrap().unwrap();
    assert_eq!(send.message, None);
    assert!(send.attempted_ms.is_some());
    let attempt = now_ms().unwrap() - i64::try_from(waited.as_millis()).unwrap();
    store.set_send_attempt(marker, Some(attempt)).unwrap();
    drop(store);

    harness.start();
    harness.delivered(seq);
    harness.settle();
    let posts = harness.world.posts(HOME);
    for text in ["Before.", "board is open", "After."] {
        let shown = posts
            .iter()
            .filter(|(_, body)| body.to_string().contains(text));
        assert_eq!(shown.count(), 1, "{text}");
    }
    harness.delivered(harness.mail(AGENT, "home", &update("board", "still mine")));
    harness.until("the surface can be edited", || {
        harness.shows(HOME, "still mine")
    });
}

#[test]
fn a_surface_on_its_way_at_a_kill_is_found() {
    killed_while_posting(Duration::ZERO);
}

#[test]
fn a_surface_on_its_way_long_before_a_restart_is_found() {
    killed_while_posting(Duration::from_secs(120));
}

#[test]
fn a_click_answered_at_a_kill_reaches_the_owner_once() {
    let mut harness = Harness::started();
    let message = harness.surface("board");
    let control = harness.control(message);
    let answers = Fault::slow("POST", "/interactions/", Duration::from_secs(1));
    harness.world.fault(answers.times(1));
    let click = harness.world.click(HOME, message, &control);
    harness.until("the answer is on its way", || {
        harness.world.callback(click).is_some()
    });
    harness.remember();
    harness.kill();
    assert!(!harness.received("meolli action"));
    harness.start();
    harness.until("the action arrives", || harness.received("meolli action"));
    harness.settle();
    let actions = harness.inbox().into_iter();
    let actions = actions.filter(|mail| mail["body"].to_string().contains("meolli action"));
    assert_eq!(actions.count(), 1);
}

#[test]
fn a_long_absence_is_filled_in_order_in_an_archived_thread() {
    let mut harness = Harness::started();
    harness.stop();
    let thread = harness.world.id(Duration::ZERO);
    harness.world.add_thread(thread);
    let expected: Vec<_> = (0..250).map(|n| format!("> gap {n:03}")).collect();
    for text in &expected {
        harness
            .world
            .write(thread, text.trim_start_matches("> "), Duration::ZERO);
    }
    harness.world.archive_thread(thread);
    harness.world.expire_session();
    harness.start();
    harness.within(Duration::from_secs(60), "the last message arrives", || {
        harness.received(expected.last().unwrap())
    });
    let inbox = harness.inbox();
    let arrived: Vec<_> = inbox
        .iter()
        .filter_map(|mail| mail["body"].as_str().unwrap().lines().nth(1))
        .filter(|line| line.starts_with("> gap "))
        .collect();
    assert_eq!(arrived, expected);
}

/// Changes the stored screen `old` into what an earlier version could have left.
fn outdate(harness: &Harness, change: impl FnOnce(&mut Value)) {
    let mut store = Store::open(&harness.path("discord.sqlite")).unwrap();
    let surfaces = store.surfaces().unwrap();
    let (scope, mut body) = surfaces
        .into_iter()
        .find(|(scope, _)| scope.name == "old")
        .unwrap();
    change(&mut body);
    let body = Some(body);
    store.save_surface(&SurfaceChange { scope, body }).unwrap();
}

#[test]
fn a_stored_screen_that_is_refused_now_ends_alone() {
    let mut harness = Harness::started();
    let old = harness.surface("old");
    let board = harness.surface("board");
    let control = harness.control(old);
    harness.stop();
    outdate(&harness, |body| {
        let parts = &mut body["snapshot"]["createSurface"]["components"];
        let parts = parts.as_array_mut().unwrap();
        parts.push(json!({"id":"extra","component":"NoLongerThere"}));
    });
    harness.start();
    harness.settle();
    harness.until("the session learns that its screen ended", || {
        harness.received("NoLongerThere")
    });
    harness.until("the old screen stays without its control", || {
        let posts = harness.world.posts(HOME);
        let post = posts.iter().find(|(id, _)| *id == old).unwrap();
        post.1[1]["components"][0]["disabled"] == true && harness.shows(HOME, "old is open")
    });
    harness.world.click(HOME, old, &control);
    harness.world.click(HOME, board, &harness.control(board));
    harness.until("the other screen still works", || {
        harness.received("meolli action")
    });
    let reports = |harness: &Harness| {
        let inbox = harness.inbox().into_iter();
        inbox
            .filter(|mail| mail.to_string().contains("NoLongerThere"))
            .count()
    };
    harness.stop();
    harness.start();
    harness.settle();
    assert_eq!(reports(&harness), 1);
}

#[test]
fn a_stored_screen_that_looks_different_now_gets_new_controls() {
    replaced_at_start(|body| {
        body["rendered"]["components"][0]["content"] = json!("how it looked");
    });
}

/// The same drawing can hide that a control or an open form means something else now.
#[test]
fn a_stored_screen_read_by_older_rules_gets_new_controls() {
    replaced_at_start(|body| {
        body.as_object_mut().unwrap().remove("rules");
    });
}

fn replaced_at_start(change: impl FnOnce(&mut Value)) {
    let mut harness = Harness::started();
    let old = harness.surface("old");
    let control = harness.control(old);
    harness.stop();
    outdate(&harness, change);
    harness.start();
    harness.settle();
    harness.until("the screen is drawn again", || {
        harness.control(old) != control
    });
    let before = harness.inbox().len();
    harness.world.click(HOME, old, &control);
    harness.settle();
    assert_eq!(harness.inbox().len(), before + 1, "only the settling text");
    harness.world.click(HOME, old, &harness.control(old));
    harness.until("its new control works", || {
        harness.received("meolli action")
    });
    let shown = harness.control(old);
    harness.stop();
    harness.start();
    harness.settle();
    assert_eq!(harness.control(old), shown, "nothing changed this time");
}
