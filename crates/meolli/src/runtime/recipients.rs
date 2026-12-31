//! Session addresses in a person's message. A Discord reply identifies a stored
//! post in the same place, never a display name supplied in the reply.

use meolli_discord::Snowflake;
use meolli_relay::{Presence, Session};
use meolli_store::{Notice, Record, Store};

use super::Result;
use super::words::Language;

pub(super) fn replied_to(store: &Store, message: &Record) -> Result<Option<String>> {
    match message.body["reply"].as_str() {
        Some(id) => Ok(store.speaker_of(&message.place, id)?),
        None => Ok(None),
    }
}

/// The sessions a message calls, and whether its writer, if they may, calls everyone in the
/// conversation. An answer calls the session it answers. Names in its text count only beside a
/// call to everyone.
pub(super) fn addressed<'a>(
    reply: Option<&'a str>,
    message: &'a Record,
    known: &[&str],
    may_call_everyone: bool,
) -> (Vec<&'a str>, bool) {
    let text = message.body["text"].as_str().unwrap_or_default();
    let mut names = mentions(text, known);
    let count = names.len();
    if may_call_everyone {
        names.retain(|name| known.contains(name) || !means_everyone(name));
    }
    let everyone = names.len() < count;
    let Some(answered) = reply else {
        return (names, everyone);
    };
    names.retain(|name| everyone && *name != answered);
    names.insert(0, answered);
    (names, everyone)
}

/// `전체` begins ordinary words too, so it takes only the endings that address somebody.
fn means_everyone(word: &str) -> bool {
    let endings = [
        "",
        "에게",
        "에게도",
        "한테",
        "한테도",
        "께",
        "께서",
        "에",
        "는",
        "은",
        "가",
        "도",
        "야",
    ];
    ["전체", "all"].iter().any(|name| {
        word.strip_prefix(name)
            .is_some_and(|ending| endings.contains(&ending))
    })
}

/// Finds the running sessions that hear a message to everyone in a thread, the one that answers
/// first, and tells the thread who they are: those it calls besides, and those that take part
/// because they wrote there or a person wrote to them there. Returns None when none of them runs.
pub(super) fn audience(
    store: &Store,
    sessions: &[Session],
    thread: Snowflake,
    message: &Record,
    called: &[&str],
    lang: Language,
) -> Result<Option<Vec<String>>> {
    let state = |name: &str| presence(sessions, name);
    let runs = |name: &str| state(name).is_some_and(|state| state != Presence::Gone);
    let place = thread.to_string();
    let mut heard: Vec<String> = Vec::new();
    let known = called.iter().map(|name| (*name).to_owned());
    for name in known
        .chain(store.thread_receiver(&place)?)
        .chain(store.participants(&place)?)
    {
        if runs(&name) && !heard.contains(&name) {
            heard.push(name);
        }
    }
    // One that may have ended still gets the message, but nobody should wait for its answer.
    if let Some(index) = heard
        .iter()
        .position(|name| state(name) == Some(Presence::Live))
    {
        heard[..=index].rotate_right(1);
    }
    if heard.is_empty() {
        return Ok(None);
    }
    let names = heard.join(", ");
    let mut text = lang.pick(
        format!("-# {names} 세션에 전달했습니다."),
        format!("-# Sent to {names}."),
    );
    let missed: Vec<_> = called.iter().copied().filter(|name| !runs(name)).collect();
    if !missed.is_empty() {
        let missed = missed.join(", ");
        text += &lang.pick(
            format!(" {missed} 세션은 끝났거나 목록에 없어 받지 못했습니다."),
            format!(" Ended or no longer listed, so not reached: {missed}."),
        );
    }
    let mut doubtful = heard.clone();
    doubtful.retain(|name| state(name) == Some(Presence::Unknown));
    if !doubtful.is_empty() {
        let doubtful = doubtful.join(", ");
        text += &lang.pick(
            format!(" {doubtful} 세션은 실행 중인지 알 수 없습니다."),
            format!(" May have ended: {doubtful}."),
        );
    }
    if heard.len() == 1 {
        text += lang.pick(
            " 다른 세션은 @이름으로 부르시면 이 대화에 참여합니다.",
            " Call another session with @name to bring it in.",
        );
    }
    store.post_notice(&Notice {
        origin: format!("everyone:{}", message.origin),
        place,
        text,
    })?;
    Ok(Some(heard))
}

pub(super) fn presence(sessions: &[Session], name: &str) -> Option<Presence> {
    let session = sessions.iter().find(|session| session.name == name);
    session.map(|session| session.presence)
}

/// An exact alias takes priority over reading a Korean particle after a name.
fn mentions<'a>(text: &'a str, known: &[&str]) -> Vec<&'a str> {
    let mut names = Vec::new();
    let mut fence = 0;
    let mut chars = text.char_indices().peekable();
    while let Some((at, c)) = chars.next() {
        if c == '`' {
            let mut width = 1;
            while chars.next_if(|(_, next)| *next == '`').is_some() {
                width += 1;
            }
            if fence == 0 {
                fence = width;
            } else if width == fence {
                fence = 0;
            }
            continue;
        }
        if c != '@'
            || fence != 0
            || text[..at].ends_with(|c: char| !c.is_whitespace() && !"([{（,·*".contains(c))
        {
            continue;
        }
        let tail = &text[at + 1..];
        let word = tail
            .split(|c: char| !c.is_alphanumeric() && !"-_.".contains(c))
            .next()
            .unwrap_or_default();
        if tail[word.len()..].starts_with('/') {
            continue;
        }
        let word = word.trim_end_matches('.');
        if word.is_empty() {
            continue;
        }
        let name = known
            .iter()
            .filter_map(|alias| {
                let (stem, ending) = word.split_at_checked(alias.len())?;
                (stem == *alias && ending.chars().all(|c| matches!(c, '가'..='힣'))).then_some(stem)
            })
            .max_by_key(|stem| stem.len())
            .unwrap_or(word);
        if !names.contains(&name) {
            names.push(name);
        }
    }
    names
}

#[cfg(test)]
mod tests {
    use super::{means_everyone, mentions};

    #[test]
    fn a_word_that_only_begins_like_everyone_calls_nobody() {
        for word in ["all", "all에게", "전체", "전체에게", "전체는"] {
            assert!(means_everyone(word), "{word}");
        }
        for word in ["allow", "전체회의", "전체적으로"] {
            assert!(!means_everyone(word), "{word}");
        }
    }

    #[test]
    fn a_korean_ending_keeps_the_whole_alias() {
        let known = ["helper", "helper봄", "달"];
        assert_eq!(
            mentions("also @helper봄에게 @달아, @helper봄", &known),
            ["helper봄", "달"]
        );
    }

    #[test]
    fn names_can_be_listed_without_spaces_or_set_in_bold() {
        let known = ["agent", "helper"];
        for text in [
            "@agent,@helper look",
            "@agent·@helper",
            "**@agent** **@helper**",
        ] {
            assert_eq!(mentions(text, &known), known, "{text}");
        }
    }
}
