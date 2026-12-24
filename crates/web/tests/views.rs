//! Who gets into a view, and until when.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use meolli_web::{ClientId, Entry, Refusal, Views};

const MINUTE: Duration = Duration::from_mins(1);

fn browser(number: u64) -> ClientId {
    ClientId::new(1, number)
}

fn start() -> SystemTime {
    UNIX_EPOCH + Duration::from_hours(400_000)
}

#[test]
fn a_link_opens_its_view_once() {
    let mut views = Views::default();
    let opened = views.open("Omok", start()).expect("randomness");
    let entry = views
        .enter(opened.link.as_str(), browser(1), start() + MINUTE)
        .expect("the first use");
    assert_eq!(entry.view, opened.view);
    assert_eq!(entry.replaced, None);
    assert_eq!(
        views.enter(opened.link.as_str(), browser(2), start() + MINUTE),
        Err(Refusal::UnknownLink)
    );
    assert_eq!(
        views.client(opened.view, start() + MINUTE),
        Some(browser(1))
    );
}

#[test]
fn a_link_works_for_two_minutes() {
    let mut views = Views::default();
    let opened = views.open("Omok", start()).expect("randomness");
    assert_eq!(
        views.enter(opened.link.as_str(), browser(1), start() + 2 * MINUTE),
        Err(Refusal::UnknownLink)
    );
}

#[test]
fn guesses_do_not_use_the_link_up() {
    let mut views = Views::default();
    let opened = views.open("Omok", start()).expect("randomness");
    for guess in ["", "x", &opened.link.as_str()[1..]] {
        assert_eq!(
            views.enter(guess, browser(1), start()),
            Err(Refusal::UnknownLink),
            "{guess:?}"
        );
    }
    views
        .enter(opened.link.as_str(), browser(1), start())
        .expect("the link itself");
}

#[test]
fn a_page_returns_to_its_view_and_takes_the_place_of_its_old_connection() {
    let mut views = Views::default();
    let opened = views.open("Omok", start()).expect("randomness");
    let first = views
        .enter(opened.link.as_str(), browser(1), start())
        .expect("the first use");
    let again = views
        .enter(first.pass.as_str(), browser(2), start() + 30 * MINUTE)
        .expect("the same page");
    assert_eq!(
        again,
        Entry {
            view: opened.view,
            pass: first.pass,
            replaced: Some(browser(1)),
        }
    );
    views.leave(browser(1), start() + 30 * MINUTE);
    assert_eq!(
        views.client(opened.view, start() + 30 * MINUTE),
        Some(browser(2))
    );
    views.leave(browser(2), start() + 30 * MINUTE);
    assert_eq!(views.client(opened.view, start() + 30 * MINUTE), None);
}

#[test]
fn a_view_ends_with_its_unused_link_or_when_it_is_closed() {
    let mut views = Views::default();
    let opened = views.open("Omok", start()).expect("randomness");
    assert_eq!(views.ends(opened.view), Some(start() + 2 * MINUTE));
    views
        .enter(opened.link.as_str(), browser(4), start() + MINUTE)
        .expect("the first use");
    assert_eq!(views.end(opened.view), Some(browser(4)));
    assert_eq!(views.ends(opened.view), None);
    let next = views.open("Omok", start()).expect("randomness");
    assert_eq!(views.end(opened.view), None, "it has ended already");
    assert!(views.ends(next.view).is_some());
}

#[test]
fn returning_does_not_lengthen_a_view() {
    let mut views = Views::default();
    let opened = views.open("Omok", start()).expect("randomness");
    let first = views
        .enter(opened.link.as_str(), browser(1), start() + MINUTE)
        .expect("the first use");
    let last = start() + 60 * MINUTE - Duration::from_secs(1);
    let again = views
        .enter(first.pass.as_str(), browser(2), last)
        .expect("in time");
    assert_eq!(views.ends(opened.view), Some(start() + 60 * MINUTE));
    assert_eq!(
        views.enter(again.pass.as_str(), browser(3), start() + 60 * MINUTE),
        Err(Refusal::Ended)
    );
    assert_eq!(views.client(opened.view, start() + 60 * MINUTE), None);
}

#[test]
fn views_are_open_side_by_side() {
    let mut views = Views::default();
    let opened: Vec<_> = (0..20)
        .map(|_| views.open("Omok", start()).expect("randomness"))
        .collect();
    for (client, opened) in (1..).zip(&opened) {
        let entry = views
            .enter(opened.link.as_str(), browser(client), start())
            .expect("each link opens its view");
        assert_eq!((entry.view, entry.replaced), (opened.view, None));
    }
    for (client, opened) in (1..).zip(&opened) {
        assert_eq!(views.client(opened.view, start()), Some(browser(client)));
        assert_eq!(
            views.looking_at(browser(client), start()),
            Some(opened.view)
        );
    }
    assert_eq!(views.end(opened[4].view), Some(browser(5)));
    assert_eq!(views.looking_at(browser(5), start()), None);
    assert_eq!(views.client(opened[5].view, start()), Some(browser(6)));
}

#[test]
fn a_view_ends_ten_minutes_after_its_browser_left() {
    let mut views = Views::default();
    let opened = views.open("Omok", start()).expect("randomness");
    let pass = views
        .enter(opened.link.as_str(), browser(1), start())
        .expect("the first use")
        .pass;
    views.leave(browser(1), start() + 20 * MINUTE);
    assert_eq!(views.ends(opened.view), Some(start() + 30 * MINUTE));
    views
        .enter(pass.as_str(), browser(2), start() + 29 * MINUTE)
        .expect("back in time");
    assert_eq!(views.ends(opened.view), Some(start() + 60 * MINUTE));
    views.leave(browser(1), start() + 30 * MINUTE);
    assert_eq!(
        views.ends(opened.view),
        Some(start() + 60 * MINUTE),
        "an old connection says nothing about the new one"
    );
    views.leave(browser(2), start() + 30 * MINUTE);
    assert_eq!(
        views.enter(pass.as_str(), browser(3), start() + 40 * MINUTE),
        Err(Refusal::Ended)
    );
    let late = views.open("Omok", start()).expect("randomness");
    views
        .enter(late.link.as_str(), browser(4), start())
        .expect("the first use");
    views.leave(browser(4), start() + 55 * MINUTE);
    assert_eq!(views.ends(late.view), Some(start() + 60 * MINUTE));
}

#[test]
fn a_clock_that_goes_back_ends_the_view() {
    let mut views = Views::default();
    let opened = views.open("Omok", start()).expect("randomness");
    assert_eq!(
        views.enter(opened.link.as_str(), browser(1), start() - MINUTE),
        Err(Refusal::UnknownLink)
    );
}

#[test]
fn links_are_long_random_and_never_printed() {
    let mut views = Views::default();
    let first = views.open("Omok", start()).expect("randomness");
    let second = views.open("Omok", start()).expect("randomness");
    assert_eq!(first.link.as_str().len(), 43);
    assert_ne!(first.link, second.link);
    let printed = format!("{first:?} {views:?}");
    assert!(!printed.contains(first.link.as_str()), "{printed}");
    assert!(!printed.contains(second.link.as_str()), "{printed}");
}

#[test]
fn a_view_is_named_after_its_title() {
    for (title, name) in [
        ("오목", "오목"),
        ("Test run: 905 tests!", "test-run-905-tests"),
        ("  ../a?b#c  ", "a-b-c"),
        ("🎮", "app"),
        ("", "app"),
        ("Link", "app"),
        ("view", "app"),
        (
            "a title that is much too long for the address of a view",
            "a-title-that-is-much-too-long-fo",
        ),
    ] {
        let opened = Views::default().open(title, start()).expect("randomness");
        assert_eq!(opened.name, name, "{title:?}");
    }
}

#[test]
fn views_of_one_name_are_numbered_and_a_number_is_free_after_its_view() {
    let mut views = Views::default();
    let mut open = |title| views.open(title, start()).expect("randomness");
    let first = open("Omok");
    assert_eq!(first.name, "omok");
    assert_eq!(open("Omok 2").name, "omok-2");
    let third = open("omok");
    assert_eq!(third.name, "omok-3");
    assert_eq!(open("Sky").name, "sky");
    views.end(first.view);
    let again = views.open("Omok", start()).expect("randomness");
    assert_eq!(again.name, "omok");
}
