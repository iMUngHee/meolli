//! What a view is called in the address of its link. A name only labels; the ticket lets in.

/// The most letters of a name.
const LETTERS: usize = 32;
/// The most characters they may take in the address. A Discord button holds 512, of which the
/// longest host name, the ticket and the highest number leave this many.
const ENCODED: usize = 180;

/// The letters and digits of a title, with a dash for whatever stands between them.
pub(crate) fn from_title(title: &str) -> String {
    let mut name = String::new();
    for letter in title.chars().flat_map(char::to_lowercase) {
        if letter.is_alphanumeric() {
            name.push(letter);
        } else if !name.is_empty() && !name.ends_with('-') {
            name.push('-');
        }
    }
    let mut room = ENCODED;
    let fits = |letter: &char| {
        // Each byte of a letter outside ASCII becomes `%` and two digits.
        let taken = if letter.is_ascii() {
            1
        } else {
            3 * letter.len_utf8()
        };
        let left = room.checked_sub(taken);
        room = left.unwrap_or(0);
        left.is_some()
    };
    let name: String = name.chars().take(LETTERS).take_while(fits).collect();
    match name.trim_end_matches('-') {
        // The Worker keeps the last two for itself.
        "" | "link" | "view" => "app".to_owned(),
        name => name.to_owned(),
    }
}
