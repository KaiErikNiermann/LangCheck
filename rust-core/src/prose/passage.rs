use super::ProseRange;

/// The text of one prose range, as an engine is given it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct Passage {
    /// The text, with spaces where something was skipped, so that its offsets are the
    /// document's.
    pub text: String,
    /// Which of those spaces stand for something skipped, in order and apart from each
    /// other. The others are the author's.
    pub skipped: Vec<(usize, usize)>,
}

impl From<&str> for Passage {
    fn from(text: &str) -> Self {
        Self {
            text: text.to_string(),
            skipped: Vec::new(),
        }
    }
}

impl From<String> for Passage {
    fn from(text: String) -> Self {
        Self {
            text,
            skipped: Vec::new(),
        }
    }
}

impl ProseRange {
    /// This range of `document`, for an engine.
    #[must_use]
    pub fn passage(&self, document: &str) -> Passage {
        let text = self.extract_text(document).into_owned();
        let mut exclusions = self.exclusions.clone();
        exclusions.sort_unstable();
        let mut skipped: Vec<(usize, usize)> = Vec::with_capacity(exclusions.len());
        for (start, end) in exclusions {
            let start = start.saturating_sub(self.start_byte).min(text.len());
            let mut end = end.saturating_sub(self.start_byte).min(text.len());
            let bytes = text.as_bytes();
            let is_space = |at: Option<&u8>| at.is_none_or(u8::is_ascii_whitespace);
            // A comment is skipped with the line break after it, which was all that kept
            // two words apart. One of the blanks stays, as the author's.
            if start < end
                && start > 0
                && !is_space(bytes.get(start - 1))
                && !is_space(bytes.get(end))
                && document[self.start_byte + start..self.start_byte + end].contains('\n')
            {
                end -= 1;
            }
            // A quote may have been moved into the blanks, to the word it belongs to.
            for run in text[start..end].split_inclusive(|c| c != ' ') {
                let from = run.as_ptr() as usize - text.as_ptr() as usize;
                push_merging(
                    &mut skipped,
                    from,
                    from + run.trim_end_matches(|c| c != ' ').len(),
                );
            }
        }
        Passage { text, skipped }
    }
}

/// Add `start..end` to spans in order, joining it to the last where they meet.
fn push_merging(spans: &mut Vec<(usize, usize)>, start: usize, end: usize) {
    if start >= end {
        return;
    }
    match spans.last_mut() {
        Some(last) if start <= last.1 => last.1 = last.1.max(end),
        _ => spans.push((start, end)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn passage(document: &str, exclusions: &[(usize, usize)]) -> Passage {
        ProseRange {
            start_byte: 0,
            end_byte: document.len(),
            exclusions: exclusions.to_vec(),
            language: None,
            language_span: None,
        }
        .passage(document)
    }

    #[test]
    fn what_was_skipped_is_told_from_the_authors_spaces() {
        let read = passage("As  shown @key here.", &[(10, 14)]);
        assert_eq!(read.text, "As  shown      here.");
        assert_eq!(read.skipped, [(10, 14)]);
    }

    #[test]
    fn overlapping_exclusions_are_one_span() {
        assert_eq!(passage("a bcdefg h", &[(5, 8), (2, 6)]).skipped, [(2, 8)]);
    }

    #[test]
    fn a_quote_moved_into_the_blanks_is_not_skipped() {
        let read = passage("said \"*Rise*\" now", &[(6, 7), (11, 12)]);
        for &(start, end) in &read.skipped {
            assert!(read.text[start..end].chars().all(|c| c == ' '), "{read:?}");
        }
        assert!(read.text.contains("\"Rise\""), "{read:?}");
    }

    #[test]
    fn a_line_break_skipped_with_a_comment_still_parts_two_words() {
        // `one// c\ntwo`, the comment and its line break skipped.
        assert_eq!(passage("one// c\ntwo", &[(3, 8)]).skipped, [(3, 7)]);
    }
}
