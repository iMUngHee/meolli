//! What a person sees of a text in Discord.

/// Whether a text says something and is seen as it is. Characters that reorder or hide text
/// could make a message show something else than the session gets.
pub(crate) fn is_visible(text: &str) -> bool {
    !text.trim().is_empty() && !text.chars().any(hides_text) && joins_only_what_is_seen(text)
}

/// Whether each character of a text can be told from every other by looking at it, but for
/// letters that look alike or run from right to left.
pub(crate) fn is_literal(text: &str) -> bool {
    is_visible(text)
        && !text
            .chars()
            .any(|c| (c.is_whitespace() && !is_blank(c)) || matches!(c, '\u{200d}' | '\u{fe0f}'))
}

/// Whether blanks in a text could push a part of it out of sight.
pub(crate) fn has_gap(text: &str) -> bool {
    text.split(|c| !is_blank(c))
        .any(|run| run.len() > 40 || run.matches('\n').count() > 3)
}

/// The text without formatting, mentions and links: Discord shows an escaped sign as it is.
pub(crate) fn escaped(text: &str) -> String {
    let mut shown = String::with_capacity(text.len());
    for c in text.chars() {
        if c.is_ascii_punctuation() {
            shown.push('\\');
        }
        shown.push(c);
    }
    shown
}

fn is_blank(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n')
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
            | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{2800}' | '\u{3164}' | '\u{feff}'
            | '\u{fe00}'..='\u{fe0e}' | '\u{ffa0}' | '\u{fff0}'..='\u{fffb}' | '\u{1bca0}'..='\u{1bca3}'
            | '\u{1d159}' | '\u{1d173}'..='\u{1d17a}' | '\u{e0000}'..='\u{e0fff}')
}
