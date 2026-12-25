//! A text for `LanguageTool` with what is markup in it, its `data` parameter.
//!
//! Sent as plain text, whatever was skipped is a run of spaces, and a citation of twelve
//! or more ended the sentence: its length was not reported, and the next word was taken
//! for the start of one. As markup it is not there at all, and the offsets in the answer
//! still count it.

use serde_json::{Value, json};

/// The request parameter that carries `text`: `text` itself where nothing was skipped in
/// it, and `data` otherwise.
pub fn parameter(text: &str, skipped: &[(usize, usize)]) -> (&'static str, String) {
    if skipped.is_empty() {
        ("text", text.to_string())
    } else {
        ("data", annotated(text, skipped))
    }
}

/// The `data` parameter for `text`, with `skipped` spans of it as markup.
///
/// The space after a skipped span goes with it where there is one before it too, or the
/// text would have two spaces there that the author did not write.
fn annotated(text: &str, skipped: &[(usize, usize)]) -> String {
    let mut parts: Vec<Value> = Vec::with_capacity(2 * skipped.len() + 1);
    let mut at = 0;
    let mut space_before = true;
    for &(start, end) in skipped {
        // Taken with the span before this one.
        let start = start.max(at);
        let end = end.max(start);
        if at < start {
            space_before = text[at..start].ends_with(char::is_whitespace);
            parts.push(json!({ "text": &text[at..start] }));
        }
        let end = if space_before {
            end + blanks_at(&text[end..])
        } else {
            end
        };
        if start < end {
            parts.push(json!({ "markup": &text[start..end] }));
        }
        at = end;
    }
    if at < text.len() {
        parts.push(json!({ "text": &text[at..] }));
    }
    json!({ "annotation": parts }).to_string()
}

/// Length of the space `text` starts with, up to an empty line, which parts paragraphs.
fn blanks_at(text: &str) -> usize {
    let blanks = text.len() - text.trim_start_matches([' ', '\t', '\r', '\n']).len();
    if text[..blanks].matches('\n').count() > 1 {
        0
    } else {
        blanks
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What `LanguageTool` reads, and what it is told is markup.
    fn read(text: &str, skipped: &[(usize, usize)]) -> (String, String) {
        let data: Value = serde_json::from_str(&annotated(text, skipped)).unwrap();
        let of = |key: &str| {
            data["annotation"]
                .as_array()
                .unwrap()
                .iter()
                .filter_map(|part| part[key].as_str())
                .collect::<String>()
        };
        let whole: usize = of("text").len() + of("markup").len();
        assert_eq!(whole, text.len(), "every byte is in one or the other");
        (of("text"), of("markup"))
    }

    #[test]
    fn one_space_is_left_around_what_was_skipped() {
        assert_eq!(read("As      here.", &[(3, 7)]).0, "As here.");
        assert_eq!(read("As     .", &[(3, 7)]).0, "As .");
        assert_eq!(read("As     here.", &[(2, 6)]).0, "As here.");
        assert_eq!(read("    Here.", &[(0, 3)]).0, "Here.");
    }

    #[test]
    fn two_skipped_in_a_row_leave_one_space() {
        assert_eq!(read("As           here.", &[(3, 7), (8, 12)]).0, "As here.");
    }

    #[test]
    fn markup_inside_a_word_leaves_it_whole() {
        assert_eq!(read("un believ able", &[(2, 3), (9, 10)]).0, "unbelievable");
    }

    #[test]
    fn the_authors_own_double_space_is_sent() {
        assert_eq!(read("The  cat     sat.", &[(9, 12)]).0, "The  cat sat.");
    }

    #[test]
    fn an_empty_line_is_kept() {
        assert_eq!(read("One    \n\nTwo.", &[(4, 7)]).0, "One \n\nTwo.");
    }
}
