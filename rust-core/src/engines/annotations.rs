//! A text for `LanguageTool` with what is markup in it, its `data` parameter.
//!
//! Sent as plain text, whatever was skipped is a run of spaces, and a citation of twelve
//! or more ended the sentence: its length was not reported, and the next word was taken
//! for the start of one. As markup it is not there at all, and the offsets in the answer
//! still count it.

use serde_json::{Value, json};

use crate::prose::Sign;

/// The request parameter that carries `text`: `text` itself where nothing in it is
/// markup, and `data` otherwise.
pub fn parameter(text: &str, skipped: &[(usize, usize)], signs: &[Sign]) -> (&'static str, String) {
    if skipped.is_empty() && signs.is_empty() {
        ("text", text.to_string())
    } else {
        ("data", annotated(text, skipped, signs))
    }
}

/// The `data` parameter for `text`, with `skipped` spans of it as markup, and `signs` as
/// markup to read as the character shown.
///
/// The space after a skipped span goes with it where there is one before it too, or the
/// text would have two spaces there that the author did not write.
fn annotated(text: &str, skipped: &[(usize, usize)], signs: &[Sign]) -> String {
    let mut marks: Vec<(usize, usize, Option<char>)> = skipped
        .iter()
        .map(|&(start, end)| (start, end, None))
        .chain(signs.iter().map(|s| (s.start, s.end, Some(s.shown))))
        .collect();
    marks.sort_unstable();
    let mut parts: Vec<Value> = Vec::with_capacity(2 * marks.len() + 1);
    let mut at = 0;
    let mut space_before = true;
    for (start, end, shown) in marks {
        // Taken with the span before this one.
        let start = start.max(at);
        let end = end.max(start);
        if at < start {
            space_before = text[at..start].ends_with(char::is_whitespace);
            parts.push(json!({ "text": &text[at..start] }));
        }
        at = start;
        if let Some(shown) = shown {
            if start < end {
                let shown = shown.to_string();
                space_before = shown.ends_with(char::is_whitespace);
                parts.push(json!({ "markup": &text[start..end], "interpretAs": shown }));
                at = end;
            }
            continue;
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
        let data: Value = serde_json::from_str(&annotated(text, skipped, &[])).unwrap();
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

    #[test]
    fn a_sign_is_read_as_what_it_is_shown_as() {
        let sign = |start, end, shown| Sign { start, end, shown };
        let signs = [sign(3, 4, '\u{a0}'), sign(6, 9, '\u{2014}')];
        let sent: Value =
            serde_json::from_str(&annotated("(\u{a7} 42---x   y", &[(10, 12)], &signs)).unwrap();
        assert_eq!(
            sent["annotation"],
            json!([
                { "text": "(\u{a7}" },
                { "markup": " ", "interpretAs": "\u{a0}" },
                { "text": "42" },
                { "markup": "---", "interpretAs": "\u{2014}" },
                { "text": "x" },
                { "markup": "  " },
                { "text": " y" },
            ])
        );
    }

    proptest::proptest! {
        /// Whatever the document, the parts sent are the passage, byte for byte: a finding
        /// is placed by counting through them.
        #[test]
        fn the_parts_of_a_typst_passage_add_up_to_it(pieces in proptest::collection::vec(
            proptest::sample::select(vec![
                "~", "--", "---", "...", "-?", " ", "\n", "\n\n", "Wort", "\u{e9}t\u{e9}", "a", "(", ")",
                "*", "_", "\"", "'", "$x$", "@ref", "\\&", "\\u{e9}", "\\u{a0}", "\\", "// c\n",
                "#emph[", "]", "#footnote[", "= ", "- ", "5", ".", "o\u{308}",
            ]), 1..24)) {
            let text = pieces.concat();
            let ranges = crate::prose::extract_with_fallback(
                &text, "typst", None, None, &crate::prose::ExtractOptions::default(),
            ).unwrap();
            for range in &ranges {
                let written = range.passage(&text);
                proptest::prop_assert_eq!(written.text.len(), range.end_byte - range.start_byte);
                let read = written.composed().map_or(written, |(read, _)| read);
                let data: Value =
                    serde_json::from_str(&annotated(&read.text, &read.skipped, &read.signs)).unwrap();
                let sent: String = data["annotation"].as_array().unwrap().iter()
                    .filter_map(|part| part["text"].as_str().or(part["markup"].as_str()))
                    .collect();
                proptest::prop_assert_eq!(&sent, &read.text);
            }
        }
    }
}
