//! What a web view may not send by itself: it waits in the thread for a press in Discord.

use std::collections::BTreeMap;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime};

use meolli_agent::{action_notice, web_text};
use meolli_discord::Snowflake;
use meolli_discord_render::SendMarker;
use meolli_store::{Record, SurfaceKey};
use serde_json::{Value, json};

use super::ephemeral;
use super::words::Words;

const LIFE: Duration = Duration::from_mins(60);
/// Escaped, it still fits into the 4,000 characters of a Discord message.
const MAX_TEXT: usize = 1_500;
const SEND: &str = "web-send.";
const DROP: &str = "web-drop.";

#[derive(Debug, Clone, PartialEq)]
pub(super) enum Content {
    /// The person wrote it.
    Text(String),
    /// The action of a declared input that starts work.
    Action(Value),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum State {
    Waiting,
    Sent,
    Dropped,
}

/// Never changes but for its state, so that the press sends exactly what the thread shows.
pub(super) struct Draft {
    pub(super) scope: SurfaceKey,
    pub(super) person: Snowflake,
    pub(super) words: &'static Words,
    pub(super) content: Content,
}

struct Kept {
    draft: Draft,
    state: State,
    made: SystemTime,
}

/// The drafts since the service started, each under the marker of its message.
#[derive(Default)]
pub(in crate::runtime) struct Drafts(Mutex<BTreeMap<u32, Kept>>);

/// A press on any control of a message in Discord.
pub(in crate::runtime) struct DraftPress<'a> {
    /// The control's `custom_id`.
    pub(in crate::runtime) control: &'a str,
    pub(in crate::runtime) person: Snowflake,
    pub(in crate::runtime) name: &'a str,
    pub(in crate::runtime) locale: Option<&'a str>,
    pub(in crate::runtime) at: SystemTime,
}

/// What a press on a draft does once Discord has taken the answer.
pub(in crate::runtime) struct Settling {
    pub(in crate::runtime) callback: Value,
    pub(in crate::runtime) record: Option<Record>,
    settled: Option<(u32, State)>,
}

impl Drafts {
    /// Keeps a draft and returns the message that shows it.
    pub(super) fn add(&self, marker: SendMarker, draft: Draft, now: SystemTime) -> Value {
        let body = body(marker.get(), &draft, State::Waiting);
        let mut drafts = self.lock();
        drafts.retain(|_, kept| kept.is_young(now));
        let kept = Kept {
            draft,
            state: State::Waiting,
            made: now,
        };
        drafts.insert(marker.get(), kept);
        body
    }

    /// Forgets a draft that Discord did not take.
    pub(super) fn remove(&self, marker: u32) {
        self.lock().remove(&marker);
    }

    pub(super) fn state(&self, marker: u32, now: SystemTime) -> Option<State> {
        let drafts = self.lock();
        let kept = drafts.get(&marker).filter(|kept| kept.is_young(now))?;
        Some(kept.state)
    }

    /// Decides a press on a draft's button, or returns None when the control is not one.
    pub(in crate::runtime) fn press(&self, press: &DraftPress<'_>) -> Option<Settling> {
        let words = Words::of(press.locale);
        let (marker, wanted) = press
            .control
            .strip_prefix(SEND)
            .map(|marker| (marker, State::Sent))
            .or_else(|| Some((press.control.strip_prefix(DROP)?, State::Dropped)))?;
        let only = |callback| Settling {
            callback,
            record: None,
            settled: None,
        };
        let notice = |text: &str| Some(only(ephemeral(&json!({"content": text}))));
        let marker: Option<u32> = marker.parse().ok();
        let drafts = self.lock();
        let kept = marker.and_then(|marker| Some((marker, drafts.get(&marker)?)));
        let Some((marker, kept)) = kept.filter(|(_, kept)| kept.is_young(press.at)) else {
            return notice(words.too_late);
        };
        let draft = &kept.draft;
        if draft.person != press.person {
            return notice(words.not_yours);
        }
        let shown = |state| json!({"type": 7, "data": body(marker, draft, state)});
        if kept.state != State::Waiting {
            return Some(only(shown(kept.state)));
        }
        let record = (wanted == State::Sent).then(|| Record {
            origin: format!("web-draft:{marker}"),
            place: draft.scope.place.clone(),
            body: json!({"to": draft.scope.owner, "surface": draft.scope.name,
                "author": press.name, "author_id": press.person.to_string(),
                "body": draft.mail(press.name)}),
        });
        Some(Settling {
            callback: shown(wanted),
            record,
            settled: Some((marker, wanted)),
        })
    }

    /// Applies a press whose answer Discord has taken.
    pub(in crate::runtime) fn settle(&self, press: &Settling) {
        if let Some((marker, state)) = press.settled
            && let Some(kept) = self.lock().get_mut(&marker)
        {
            kept.state = state;
        }
    }

    fn lock(&self) -> MutexGuard<'_, BTreeMap<u32, Kept>> {
        // Every change is one assignment, so a panic leaves no partial state.
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Kept {
    fn is_young(&self, now: SystemTime) -> bool {
        now.duration_since(self.made).is_ok_and(|age| age < LIFE)
    }
}

impl Draft {
    fn mail(&self, name: &str) -> String {
        match &self.content {
            Content::Text(text) => web_text(name, &self.scope.name, text),
            Content::Action(action) => action_notice(action, None, name),
        }
    }
}

/// Whether a text can be shown whole and as it is. Characters that reorder or hide text could
/// make the thread show something else than the session gets.
pub(super) fn is_showable(text: &str) -> bool {
    !text.trim().is_empty()
        && text.chars().count() <= MAX_TEXT
        && !text.chars().any(hides_text)
        && joins_only_what_is_seen(text)
}

/// Emoji need the variation selector 16 and the zero width joiner, one at a time behind
/// something visible. A run of them is invisible text.
fn joins_only_what_is_seen(text: &str) -> bool {
    let mut before = ' ';
    text.chars().all(|c| {
        let fits = match c {
            '\u{fe0f}' => !before.is_whitespace() && !matches!(before, '\u{fe0f}' | '\u{200d}'),
            '\u{200d}' => !before.is_whitespace() && before != '\u{200d}',
            _ => true,
        };
        before = c;
        fits
    })
}

fn hides_text(c: char) -> bool {
    (c.is_control() && !matches!(c, '\n' | '\t'))
        || matches!(c,
            '\u{ad}' | '\u{34f}' | '\u{61c}' | '\u{115f}' | '\u{1160}' | '\u{17b4}' | '\u{17b5}'
            | '\u{180b}'..='\u{180f}' | '\u{200b}' | '\u{200c}' | '\u{200e}' | '\u{200f}'
            | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{3164}' | '\u{feff}'
            | '\u{fe00}'..='\u{fe0e}' | '\u{ffa0}' | '\u{fff0}'..='\u{fffb}' | '\u{e0000}'..='\u{e0fff}')
}

fn body(marker: u32, draft: &Draft, state: State) -> Value {
    let words = draft.words;
    let (title, shown) = match &draft.content {
        Content::Text(text) => (words.written, escaped(text)),
        Content::Action(action) => (words.chosen, escaped(&summary(action))),
    };
    let text = |content: &str| json!({"type": 10, "content": content});
    let small = |note: &str| text(&format!("-# {note}"));
    let button = |style: u8, label: &str, control: &str| {
        json!({"type": 2, "style": style, "label": label,
            "custom_id": format!("{control}{marker}")})
    };
    let (head, last) = match state {
        State::Waiting => (
            title,
            json!({"type": 1, "components": [
                button(1, words.send, SEND), button(2, words.discard, DROP)]}),
        ),
        State::Sent => (title, small(words.sent)),
        State::Dropped => (title, small(words.dropped)),
    };
    json!({"flags": 32768, "allowed_mentions": {"parse": []}, "components": [
        {"type": 17, "id": marker, "components": [small(head), text(&shown), last]}]})
}

/// An input as the person knows it: its name and values, one on each line.
fn summary(action: &Value) -> String {
    let action = &action["action"];
    let mut text = action["name"].as_str().unwrap_or_default().to_owned();
    for (name, value) in action["context"].as_object().into_iter().flatten() {
        let value = value
            .as_str()
            .map_or_else(|| value.to_string(), str::to_owned);
        text.extend(["\n", name, ": ", &value]);
    }
    text
}

/// The text without formatting, mentions and links: Discord shows an escaped sign as it is.
fn escaped(text: &str) -> String {
    let mut shown = String::with_capacity(text.len());
    for c in text.chars() {
        if c.is_ascii_punctuation() {
            shown.push('\\');
        }
        shown.push(c);
    }
    shown
}

#[cfg(test)]
mod tests {
    use super::*;

    fn person() -> Snowflake {
        "20".parse().unwrap()
    }

    fn by(control: &'static str, person: Snowflake, at: SystemTime) -> DraftPress<'static> {
        DraftPress {
            control,
            person,
            name: "Owner",
            locale: Some("ko"),
            at,
        }
    }

    fn draft(text: &str) -> Draft {
        Draft {
            scope: SurfaceKey {
                owner: "agent".into(),
                place: "11".into(),
                name: "board".into(),
            },
            person: person(),
            words: Words::of(Some("ko")),
            content: Content::Text(text.into()),
        }
    }

    #[test]
    fn a_text_is_shown_without_formatting_mentions_or_links() {
        assert_eq!(
            escaped("**a** <@1> https://a.b\n- 한글"),
            "\\*\\*a\\*\\* \\<\\@1\\> https\\:\\/\\/a\\.b\n\\- 한글"
        );
        let longest = "*".repeat(MAX_TEXT);
        assert!(is_showable(&longest));
        assert!(escaped(&longest).len() + 200 < 4_000);
    }

    #[test]
    fn a_text_that_would_not_be_shown_as_it_is_is_refused() {
        for text in [
            "",
            " \n",
            "a\u{202e}b",
            "a\u{200b}b",
            "a\u{1b}[0m",
            "\u{e0041}",
            "a\u{fe0f}\u{fe0f}b",
            "a\u{fe00}b",
            "a\u{200d}\u{200d}b",
            "\u{200d}",
            &"a".repeat(MAX_TEXT + 1),
        ] {
            assert!(!is_showable(text), "{text:?}");
        }
        assert!(is_showable("고쳐 줘\n\t👩‍👩‍👧 ❤️‍🔥 1️⃣ ok"));
    }

    #[test]
    fn a_draft_is_sent_once_and_only_by_its_person() {
        let drafts = Drafts::default();
        let now = SystemTime::now();
        let marker = SendMarker::new(7).unwrap();
        drafts.add(marker, draft("고쳐 줘"), now);
        let press = |control, person, at| drafts.press(&by(control, person, at)).unwrap();
        assert!(drafts.press(&by("7.1.1", person(), now)).is_none());
        let other = "21".parse().unwrap();
        assert!(press("web-send.7", other, now).record.is_none());
        assert!(press("web-send.8", person(), now).record.is_none());
        assert!(press("web-send.7", person(), now + LIFE).record.is_none());
        let first = press("web-send.7", person(), now);
        let mail = first.record.as_ref().unwrap();
        assert!(mail.body["body"].as_str().unwrap().ends_with("\n> 고쳐 줘"));
        // Until Discord takes the answer nothing has happened.
        assert!(press("web-send.7", person(), now).record.is_some());
        drafts.settle(&first);
        assert_eq!(drafts.state(7, now), Some(State::Sent));
        let again = press("web-drop.7", person(), now);
        assert!(again.record.is_none());
        assert_eq!(again.callback, first.callback);
    }

    #[test]
    fn a_discarded_draft_reaches_nobody() {
        let drafts = Drafts::default();
        let now = SystemTime::now();
        drafts.add(SendMarker::new(7).unwrap(), draft("x"), now);
        let dropped = drafts.press(&by("web-drop.7", person(), now)).unwrap();
        assert!(dropped.record.is_none());
        drafts.settle(&dropped);
        assert_eq!(drafts.state(7, now), Some(State::Dropped));
    }
}
