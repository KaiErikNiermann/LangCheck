use super::ProseRange;
use super::markup_edge::parts_words;

/// Something a format shows with another character than it is written with.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Sign {
    pub start: usize,
    pub end: usize,
    /// What it is shown as: a no-break space for the `~` of Typst, `–` for its `--`.
    pub shown: char,
}

impl Sign {
    #[must_use]
    pub const fn is_space(&self) -> bool {
        self.shown.is_whitespace()
    }
}

/// The text of one prose range, as an engine is given it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct Passage {
    /// The text, with spaces where something was skipped, so that its offsets are the
    /// document's.
    pub text: String,
    /// Which of those spaces stand for something skipped, in order and apart from each
    /// other. The others are the author's.
    pub skipped: Vec<(usize, usize)>,
    /// What an engine that can be told so should read as another character, in order and
    /// apart from what was skipped.
    pub signs: Vec<Sign>,
}

impl From<&str> for Passage {
    fn from(text: &str) -> Self {
        Self {
            text: text.to_string(),
            ..Self::default()
        }
    }
}

impl From<String> for Passage {
    fn from(text: String) -> Self {
        Self {
            text,
            ..Self::default()
        }
    }
}

impl ProseRange {
    /// Where `sign` is in this range's text, or `None` when it is outside it.
    pub(super) fn local(&self, sign: &Sign) -> Option<(usize, usize)> {
        (self.start_byte <= sign.start && sign.end <= self.end_byte)
            .then(|| (sign.start - self.start_byte, sign.end - self.start_byte))
    }

    /// This range of `document`, for an engine.
    #[must_use]
    pub fn passage(&self, document: &str) -> Passage {
        let text = self.extract_text(document).into_owned();
        let mut exclusions = self.exclusions.clone();
        exclusions.sort_unstable();
        let mut skipped: Vec<(usize, usize)> = Vec::with_capacity(exclusions.len());
        let signs: Vec<Sign> = self
            .signs
            .iter()
            .filter_map(|sign| {
                let (start, end) = self.local(sign)?;
                Some(Sign {
                    start,
                    end,
                    ..*sign
                })
            })
            .collect();
        for (start, end) in exclusions
            .into_iter()
            .map(|(start, end)| {
                let local = |at: usize| at.saturating_sub(self.start_byte).min(text.len());
                (local(start), local(end))
            })
            .flat_map(|span| around(span, &signs))
        {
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
        // What was skipped may be all that kept two words apart, a `<br>` or the space
        // before a call. One of its blanks stays then, as the author's.
        let bytes = text.as_bytes();
        let is_space = |at: Option<&u8>| at.is_none_or(u8::is_ascii_whitespace);
        for (start, end) in &mut skipped {
            if *start > 0
                && !is_space(bytes.get(*start - 1))
                && !is_space(bytes.get(*end))
                && parts_words(&document[self.start_byte + *start..self.start_byte + *end])
            {
                *end -= 1;
            }
        }
        skipped.retain(|(start, end)| start < end);
        Passage {
            text,
            skipped,
            signs,
        }
    }
}

/// The parts of `start..end` outside `signs`, which are in order.
fn around((start, end): (usize, usize), signs: &[Sign]) -> Vec<(usize, usize)> {
    let mut parts = Vec::new();
    let mut at = start;
    for sign in signs {
        if at < sign.end && sign.start < end {
            parts.push((at, sign.start.max(at)));
            at = sign.end;
        }
    }
    parts.push((at, end.max(at)));
    parts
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
            signs: Vec::new(),
            format: None,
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

    #[test]
    fn markup_shown_as_a_space_leaves_one() {
        // `one<br>two`.
        assert_eq!(passage("one<br>two", &[(3, 7)]).skipped, [(3, 6)]);
        assert_eq!(
            passage("one~two", &[(3, 4)]).skipped,
            [] as [(usize, usize); 0]
        );
        assert_eq!(passage("one #f[two", &[(3, 7)]).skipped, [(3, 6)]);
        assert_eq!(passage("one<b>two", &[(3, 6)]).skipped, [(3, 6)]);
        // The author's own space is enough.
        assert_eq!(passage("one <br>two", &[(4, 8)]).skipped, [(4, 8)]);
    }
}
