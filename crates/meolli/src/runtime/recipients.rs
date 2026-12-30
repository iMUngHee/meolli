//! Session addresses in a person's message. A Discord reply identifies a stored
//! post in the same place, never a display name supplied in the reply.

use meolli_store::{Record, Store};

use super::Result;

pub(super) fn replied_to(store: &Store, message: &Record) -> Result<Option<String>> {
    match message.body["reply"].as_str() {
        Some(id) => Ok(store.speaker_of(&message.place, id)?),
        None => Ok(None),
    }
}

/// An exact alias takes priority over reading a Korean particle after a name.
pub(super) fn mentions<'a>(text: &'a str, known: &[&str]) -> Vec<&'a str> {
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
    use super::mentions;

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
