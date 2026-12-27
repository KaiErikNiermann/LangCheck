//! Joining the text nodes of a syntax tree into sentences.
//!
//! For formats whose grammar gives the text between markup as nodes of its own. The
//! format's walk says what it meets, in document order, and [`Sentences`] decides what is
//! one range:
//!
//! - [`Sentences::text`]: text to check;
//! - [`Sentences::skip`]: something that stands in the sentence and is not checked, such as
//!   a citation or a tag. The sentence goes on after it;
//! - [`Sentences::sign`]: text shown as another character, such as the `--` of Typst;
//! - [`Sentences::end_block`]: the text before and after is not one sentence;
//! - [`Sentences::aside`]: something in the sentence with prose of its own, a footnote.
//!
//! What is met and not said, such as a figure, ends the sentence: only space and the
//! format's delimiters may lie between two texts outside what was skipped.
//!
//! Which node is which is the format's to know. Formats read as a run of words, with the
//! markup found by scanning the gaps, use [`super::gap`] instead.

use super::shared::{absorb_linebreak_left, absorb_linebreak_right, dedup_exclusions};
use super::{LanguageSpan, ProseRange, Sign};

/// Characters between two texts that do not end the sentence, besides space.
#[derive(Clone, Copy)]
pub struct Delimiters {
    /// Markup, which the checker must not see: `*` and `_` around emphasis.
    pub excluded: &'static [char],
    /// Part of the text, though the grammar leaves it out: quotes, in Typst.
    pub kept: &'static [char],
}

impl Delimiters {
    /// For a format whose every delimiter is in a node of its own.
    pub const NONE: Self = Self {
        excluded: &[],
        kept: &[],
    };
}

/// The language a piece of text is declared to be in, and where that was said.
pub type Language<'l> = Option<(&'l str, LanguageSpan)>;

/// The ranges of one document, or of one footnote in it, as they are read.
pub struct Sentences<'t> {
    text: &'t str,
    delimiters: Delimiters,
    ranges: Vec<ProseRange>,
    /// What was skipped since the last text, in order.
    skipped: Vec<(usize, usize)>,
    /// The signs among those.
    escaped: Vec<Sign>,
    /// The next text belongs to another block, whatever is before it.
    block_ended: bool,
    /// Where the last aside since the last text ends.
    aside_end: Option<usize>,
}

impl<'t> Sentences<'t> {
    #[must_use]
    pub const fn new(text: &'t str, delimiters: Delimiters) -> Self {
        Self {
            text,
            delimiters,
            ranges: Vec::new(),
            skipped: Vec::new(),
            escaped: Vec::new(),
            block_ended: false,
            aside_end: None,
        }
    }

    /// `start..end` stands in the sentence and is not checked.
    pub fn skip(&mut self, start: usize, end: usize) {
        if start < end {
            self.skipped.push((start, end));
        }
    }

    /// `start..end` is text, shown as the character `shown`, or as written when `None`.
    ///
    /// Left out before the first text of a sentence.
    pub fn sign(&mut self, start: usize, end: usize, shown: Option<char>, language: Language) {
        if self.block_ended || !self.goes_on_at(start, language) {
            return;
        }
        self.text(start, end, language);
        if let (Some(shown), Some(last)) = (shown, self.ranges.last_mut()) {
            last.signs.push(Sign { start, end, shown });
        }
    }

    /// `start..end` is a character of a word written as `shown` in another way, which only
    /// some engines can be told.
    pub fn escaped(&mut self, start: usize, end: usize, shown: char) {
        self.skip(start, end);
        self.escaped.push(Sign { start, end, shown });
    }

    /// The next text does not go on the sentence of the last.
    pub const fn end_block(&mut self) {
        self.block_ended = true;
    }

    /// `start..end` stands in the sentence and has the prose in `content`, which is
    /// checked apart from it.
    pub fn aside(&mut self, start: usize, end: usize, content: Self) {
        // The last range is the one the next text may join, so it stays the last.
        let at = self.ranges.len().saturating_sub(1);
        self.ranges.splice(at..at, content.finish());
        self.skip(start, end);
        self.aside_end = Some(end);
    }

    /// Take an aside into the sentence that carries it, when no text of the sentence
    /// follows. Left after the sentence, its prose could be read as going on from it.
    fn close_over_aside(&mut self) {
        let Some(end) = self.aside_end.take() else {
            return;
        };
        let Some(last) = self.ranges.last_mut() else {
            return;
        };
        let upto = self.skipped.partition_point(|&(_, to)| to <= end);
        let skipped = &self.skipped[..upto];
        if is_bridgeable(self.text, last.end_byte, end, skipped, self.delimiters) {
            exclude_gap(
                self.text,
                (last.end_byte, end),
                skipped,
                self.delimiters.excluded,
                &mut last.exclusions,
            );
            last.end_byte = end;
        }
    }

    /// Whether a text from `start` goes on the last sentence, if no block ended.
    ///
    /// Only one written in the same language, or the two halves would be checked as one
    /// under whichever came first.
    fn goes_on_at(&self, start: usize, language: Language) -> bool {
        self.ranges.last().is_some_and(|last| {
            last.language.as_deref() == language.map(|(tag, _)| tag)
                && is_bridgeable(
                    self.text,
                    last.end_byte,
                    start,
                    &self.skipped,
                    self.delimiters,
                )
        })
    }

    /// Add the text `start..end` without the space around it, to the last range where
    /// the sentence goes on.
    pub fn text(&mut self, start: usize, end: usize, language: Language) {
        let piece = &self.text[start..end];
        let end = start + piece.trim_end().len();
        let start = start + piece.len() - piece.trim_start().len();
        if start >= end {
            return;
        }
        let block_ended = std::mem::take(&mut self.block_ended);
        let tag = language.map(|(tag, _)| tag);
        let goes_on = !block_ended && self.goes_on_at(start, language);
        if goes_on {
            self.aside_end = None;
        } else {
            self.close_over_aside();
        }
        let skipped = std::mem::take(&mut self.skipped);
        let escaped = std::mem::take(&mut self.escaped);
        if goes_on && let Some(last) = self.ranges.last_mut() {
            exclude_gap(
                self.text,
                (last.end_byte, start),
                &skipped,
                self.delimiters.excluded,
                &mut last.exclusions,
            );
            last.signs.extend(escaped);
            last.end_byte = end;
            return;
        }
        self.ranges.push(ProseRange {
            start_byte: start,
            end_byte: end,
            exclusions: Vec::new(),
            language: tag.map(str::to_string),
            language_span: language.map(|(_, span)| span),
            signs: Vec::new(),
            format: None,
        });
    }

    /// The ranges, which may be out of order where there was an aside.
    #[must_use]
    pub fn finish(mut self) -> Vec<ProseRange> {
        self.close_over_aside();
        dedup_exclusions(&mut self.ranges);
        self.ranges
    }
}

/// Whether the sentence goes on from `from` to `to`: outside the `skipped` spans there is
/// only space, without an empty line, and `delimiters`.
fn is_bridgeable(
    text: &str,
    from: usize,
    to: usize,
    skipped: &[(usize, usize)],
    delimiters: Delimiters,
) -> bool {
    let plain = |gap: &str| {
        !gap.contains("\n\n")
            && !gap.contains("\r\n\r\n")
            && gap.chars().all(|c| {
                c.is_whitespace()
                    || delimiters.excluded.contains(&c)
                    || delimiters.kept.contains(&c)
            })
    };
    let mut at = from;
    for &(start, end) in skipped {
        if !text.get(at..start).is_some_and(plain) {
            return false;
        }
        at = end;
    }
    text.get(at..to).is_some_and(plain)
}

/// Record what is between two texts of one sentence as exclusions: the `skipped` spans,
/// and the markup delimiters between those.
///
/// A line break next to a skipped span goes with it, or a comment on a line of its own
/// would leave the engines an empty line in the middle of the sentence.
fn exclude_gap(
    text: &str,
    (from, to): (usize, usize),
    skipped: &[(usize, usize)],
    delimiters: &[char],
    out: &mut Vec<(usize, usize)>,
) {
    let mut at = from;
    for &(start, end) in skipped {
        exclude_delimiters(text, at, start, delimiters, out);
        out.push((
            absorb_linebreak_left(text.as_bytes(), from, start),
            absorb_linebreak_right(text.as_bytes(), to, end),
        ));
        at = end;
    }
    exclude_delimiters(text, at, to, delimiters, out);
}

/// Record the runs of `delimiters` in `from..to` as exclusions.
///
/// Per run rather than the whole gap, so the whitespace and quotes between the
/// delimiters survive as the word boundaries they are.
fn exclude_delimiters(
    text: &str,
    from: usize,
    to: usize,
    delimiters: &[char],
    out: &mut Vec<(usize, usize)>,
) {
    let mut run: Option<usize> = None;
    for (offset, ch) in text[from..to].char_indices() {
        let at = from + offset;
        if delimiters.contains(&ch) {
            run.get_or_insert(at);
        } else if let Some(start) = run.take() {
            out.push((start, at));
        }
    }
    if let Some(start) = run {
        out.push((start, to));
    }
}
