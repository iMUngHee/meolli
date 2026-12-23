//! Who gets into a view, and until when.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use meolli_web::{Entry, Refusal, Views};

const MINUTE: Duration = Duration::from_mins(1);

fn start() -> SystemTime {
    UNIX_EPOCH + Duration::from_hours(400_000)
}

#[test]
fn a_link_opens_its_view_once() {
    let mut views = Views::default();
    let opened = views.open(start()).expect("randomness");
    let entry = views
        .enter(opened.link.as_str(), 1, start() + MINUTE)
        .expect("the first use");
    assert_eq!(entry.view, opened.view);
    assert_eq!(entry.replaced, None);
    assert_eq!(
        views.enter(opened.link.as_str(), 2, start() + MINUTE),
        Err(Refusal::UnknownLink)
    );
    assert_eq!(views.client(opened.view, start() + MINUTE), Some(1));
}

#[test]
fn a_link_works_for_two_minutes() {
    let mut views = Views::default();
    let opened = views.open(start()).expect("randomness");
    assert_eq!(
        views.enter(opened.link.as_str(), 1, start() + 2 * MINUTE),
        Err(Refusal::UnknownLink)
    );
}

#[test]
fn guesses_do_not_use_the_link_up() {
    let mut views = Views::default();
    let opened = views.open(start()).expect("randomness");
    for guess in ["", "x", &opened.link.as_str()[1..]] {
        assert_eq!(
            views.enter(guess, 1, start()),
            Err(Refusal::UnknownLink),
            "{guess:?}"
        );
    }
    views
        .enter(opened.link.as_str(), 1, start())
        .expect("the link itself");
}

#[test]
fn a_page_returns_to_its_view_and_takes_the_place_of_its_old_connection() {
    let mut views = Views::default();
    let opened = views.open(start()).expect("randomness");
    let first = views
        .enter(opened.link.as_str(), 1, start())
        .expect("the first use");
    let again = views
        .enter(first.pass.as_str(), 2, start() + 30 * MINUTE)
        .expect("the same page");
    assert_eq!(
        again,
        Entry {
            view: opened.view,
            pass: first.pass,
            replaced: Some(1),
        }
    );
    views.leave(1);
    assert_eq!(views.client(opened.view, start() + 30 * MINUTE), Some(2));
    views.leave(2);
    assert_eq!(views.client(opened.view, start() + 30 * MINUTE), None);
}

#[test]
fn a_view_ends_with_its_unused_link_or_when_it_is_closed() {
    let mut views = Views::default();
    let opened = views.open(start()).expect("randomness");
    assert_eq!(views.ends(opened.view), Some(start() + 2 * MINUTE));
    views
        .enter(opened.link.as_str(), 4, start() + MINUTE)
        .expect("the first use");
    assert_eq!(views.end(opened.view), Some(4));
    assert_eq!(views.ends(opened.view), None);
    let next = views.open(start()).expect("randomness");
    assert_eq!(views.end(opened.view), None, "it has ended already");
    assert!(views.ends(next.view).is_some());
}

#[test]
fn returning_does_not_lengthen_a_view() {
    let mut views = Views::default();
    let opened = views.open(start()).expect("randomness");
    let first = views
        .enter(opened.link.as_str(), 1, start() + MINUTE)
        .expect("the first use");
    let last = start() + 60 * MINUTE - Duration::from_secs(1);
    let again = views.enter(first.pass.as_str(), 2, last).expect("in time");
    assert_eq!(views.ends(opened.view), Some(start() + 60 * MINUTE));
    assert_eq!(
        views.enter(again.pass.as_str(), 3, start() + 60 * MINUTE),
        Err(Refusal::Ended)
    );
    assert_eq!(views.client(opened.view, start() + 60 * MINUTE), None);
}

#[test]
fn a_new_view_ends_the_earlier_one_and_its_unused_link() {
    let mut views = Views::default();
    let first = views.open(start()).expect("randomness");
    let entered = views
        .enter(first.link.as_str(), 1, start())
        .expect("the first use");
    let second = views.open(start() + MINUTE).expect("randomness");
    assert_eq!(second.displaced, Some(1));
    assert_ne!(first.view, second.view);
    assert_eq!(views.client(first.view, start() + MINUTE), None);
    assert_eq!(
        views.enter(entered.pass.as_str(), 2, start() + MINUTE),
        Err(Refusal::UnknownLink)
    );
    let third = views.open(start() + MINUTE).expect("randomness");
    assert_eq!(third.displaced, None);
    assert_eq!(
        views.enter(second.link.as_str(), 3, start() + MINUTE),
        Err(Refusal::UnknownLink)
    );
}

#[test]
fn a_clock_that_goes_back_ends_the_view() {
    let mut views = Views::default();
    let opened = views.open(start()).expect("randomness");
    assert_eq!(
        views.enter(opened.link.as_str(), 1, start() - MINUTE),
        Err(Refusal::Ended)
    );
}

#[test]
fn links_are_long_random_and_never_printed() {
    let mut views = Views::default();
    let first = views.open(start()).expect("randomness");
    let second = views.open(start()).expect("randomness");
    assert_eq!(first.link.as_str().len(), 43);
    assert_ne!(first.link, second.link);
    let printed = format!("{first:?} {views:?}");
    assert!(!printed.contains(first.link.as_str()), "{printed}");
    assert!(!printed.contains(second.link.as_str()), "{printed}");
}
