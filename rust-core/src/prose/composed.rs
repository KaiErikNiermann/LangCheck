//! A passage as the engines read it: `ö` as one character, however it was typed.
//!
//! Harper takes an `o` with a combining mark for the end of a word, and the word lists
//! have the one character. The document stays as it is, so what an engine finds is
//! given back at the document's offsets.

use unicode_normalization::UnicodeNormalization;
use unicode_normalization::char::is_combining_mark;

use super::{Passage, Sign};
use crate::checker::Diagnostic;

/// One letter that was composed: where it is in the document, and in the passage.
struct Letter {
    typed: (usize, usize),
    composed: (usize, usize),
}

/// The letters of a passage that were composed, in order.
pub struct Composed(Vec<Letter>);

impl Passage {
    /// This passage with its letters composed, or `None` when they are already.
    #[must_use]
    pub fn composed(&self) -> Option<(Self, Composed)> {
        if self.text.is_ascii() {
            return None;
        }
        let mut letters = Vec::new();
        let mut text = String::new();
        // Up to where the text has been taken over.
        let mut done = 0;
        let mut chars = self.text.char_indices().peekable();
        while let Some((start, _)) = chars.next() {
            let mut end = start;
            while let Some((at, mark)) = chars.next_if(|(_, c)| is_combining_mark(*c)) {
                end = at + mark.len_utf8();
            }
            if end == start {
                continue;
            }
            let letter: String = self.text[start..end].nfc().collect();
            if letter == self.text[start..end] {
                continue;
            }
            text.push_str(&self.text[done..start]);
            let from = text.len();
            text.push_str(&letter);
            letters.push(Letter {
                typed: (start, end),
                composed: (from, text.len()),
            });
            done = end;
        }
        if letters.is_empty() {
            return None;
        }
        text.push_str(&self.text[done..]);
        let place = |at| moved(&letters, |l| (l.typed, l.composed), at, false);
        let skipped = self
            .skipped
            .iter()
            .map(|&(start, end)| (place(start), place(end)))
            .collect();
        let signs = self
            .signs
            .iter()
            .map(|sign| Sign {
                start: place(sign.start),
                end: place(sign.end),
                ..*sign
            })
            .collect();
        let read = Self {
            text,
            skipped,
            signs,
        };
        Some((read, Composed(letters)))
    }
}

impl Composed {
    /// Puts findings in the composed passage where they are in the document's text.
    #[allow(clippy::cast_possible_truncation)]
    pub fn put_back(&self, diagnostics: &mut [Diagnostic]) {
        let place =
            |at: u32, is_end| moved(&self.0, |l| (l.composed, l.typed), at as usize, is_end) as u32;
        for diagnostic in diagnostics {
            diagnostic.start_byte = place(diagnostic.start_byte, false);
            diagnostic.end_byte = place(diagnostic.end_byte, true);
        }
    }
}

/// The offset `at` in the other text, `sides` giving a letter's place in this one and in
/// the other. An offset inside a letter goes to its start, or to its end.
fn moved(
    letters: &[Letter],
    sides: impl Fn(&Letter) -> ((usize, usize), (usize, usize)),
    at: usize,
    is_end: bool,
) -> usize {
    let before = letters.partition_point(|letter| sides(letter).0.0 < at);
    let Some(letter) = before.checked_sub(1).map(|last| &letters[last]) else {
        return at;
    };
    let (here, there) = sides(letter);
    if at >= here.1 {
        there.1 + (at - here.1)
    } else if is_end {
        there.1
    } else {
        there.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn passage(text: &str, skipped: &[(usize, usize)]) -> Passage {
        Passage {
            text: text.to_string(),
            skipped: skipped.to_vec(),
            signs: Vec::new(),
        }
    }

    #[test]
    fn a_finding_is_put_back_where_it_was_typed() {
        let typed = "Ein Kro\u{308}zlig   u\u{308}ber na\u{ef}ve a\u{323}\u{302} Tag.";
        let gap = typed.find("   ").unwrap();
        let (read, letters) = passage(typed, &[(gap, gap + 2)]).composed().unwrap();
        assert_eq!(read.text, "Ein Krözlig   über na\u{ef}ve \u{1ead} Tag.");
        let gap = read.text.find("   ").unwrap();
        assert_eq!(read.skipped, [(gap, gap + 2)]);
        for (word, as_typed) in [
            ("Ein", "Ein"),
            ("Krözlig", "Kro\u{308}zlig"),
            ("über", "u\u{308}ber"),
            ("na\u{ef}ve", "na\u{ef}ve"),
            ("\u{1ead}", "a\u{323}\u{302}"),
            ("Tag.", "Tag."),
        ] {
            let start = read.text.find(word).unwrap();
            let mut found = [Diagnostic {
                start_byte: u32::try_from(start).unwrap(),
                end_byte: u32::try_from(start + word.len()).unwrap(),
                ..Default::default()
            }];
            letters.put_back(&mut found);
            let span = found[0].start_byte as usize..found[0].end_byte as usize;
            assert_eq!(&typed[span], as_typed);
        }
    }

    #[test]
    fn text_with_nothing_to_compose_is_left_as_it_is() {
        // The last has a mark that no single character stands for.
        for text in [
            "plain",
            "Krözlig",
            "",
            "\u{308}",
            "x\u{308} q\u{308}\u{301}",
        ] {
            let read = passage(text, &[]).composed();
            assert!(read.is_none_or(|(read, _)| read.text != text), "{text:?}");
        }
    }
}
