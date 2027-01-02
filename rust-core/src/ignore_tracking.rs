//! Keeping an ignored finding ignored while the text around it changes.
//!
//! An ignore is saved as a hash of the finding's message and the text beside it
//! ([`DiagnosticFingerprint`]), so a change to a neighbouring word loses it. Making
//! that match looser would hide other findings. Instead, the text of the last check
//! is compared with the new one: a finding that was ignored there, and whose own
//! words the edit left alone, is saved again with the text now beside it.
//!
//! Only edits between two checks of this process are followed. A file changed
//! while nothing was watching is matched by what was saved, as before.

use std::collections::HashSet;
use std::num::NonZeroUsize;
use std::ops::Range;
use std::time::{Duration, Instant};

use lru::LruCache;
use similar::{Algorithm, DiffOp, capture_diff_slices_deadline};

use crate::checker::Diagnostic;
use crate::hashing::{CarriedIgnores, DiagnosticFingerprint, IgnoreStore};
use crate::text_util::safe_slice;

/// How many documents are followed at once, each with its text.
const DOCUMENTS: NonZeroUsize = NonZeroUsize::new(64).unwrap();

/// How many words on each side say that a finding is where it was.
const NEARBY: usize = 3;

/// How many of those words have to be there still.
///
/// With none, a word of a rewritten sentence passes for the one that was ignored
/// because it is spelled the same.
const STILL_NEARBY: usize = 2;

/// The longest two texts are compared for. What is not aligned by then is not followed.
const COMPARE_FOR: Duration = Duration::from_millis(100);

/// A finding of the last check.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct Place {
    message: String,
    span: Range<usize>,
}

impl Place {
    fn of(diagnostic: &Diagnostic) -> Self {
        Self {
            message: diagnostic.message.clone(),
            span: diagnostic.start_byte as usize..diagnostic.end_byte as usize,
        }
    }

    fn fingerprint(&self, text: &str) -> DiagnosticFingerprint {
        DiagnosticFingerprint::new(&self.message, text, self.span.start, self.span.end)
    }
}

struct Checked {
    text: String,
    places: HashSet<Place>,
}

/// The last check of each document, to follow its ignored findings from.
pub struct IgnoreTracker {
    documents: LruCache<String, Checked>,
    /// What this tracker saved and may remove again. What an earlier process saved
    /// stays: the file on disk may be the one it was saved for.
    saved_here: HashSet<u64>,
}

impl Default for IgnoreTracker {
    fn default() -> Self {
        Self {
            documents: LruCache::new(DOCUMENTS),
            saved_here: HashSet::new(),
        }
    }
}

impl IgnoreTracker {
    /// Follow the ignored findings of `document` to where they are in `text`, and
    /// remember `found`, what the engines reported there before anything was hidden.
    ///
    /// `covered` is the part of `text` that was checked. Returns what `store` has to
    /// take over before it is asked about `found`.
    #[must_use]
    pub fn follow(
        &mut self,
        document: &str,
        text: &str,
        found: &[Diagnostic],
        covered: &Range<usize>,
        store: &IgnoreStore,
    ) -> CarriedIgnores {
        let mut carried = CarriedIgnores::default();
        let mut places: HashSet<Place> = found.iter().map(Place::of).collect();

        if let Some(last) = self.documents.pop(document)
            && !(store.is_empty() && *covered == (0..text.len()))
        {
            let spans: Vec<_> = last.places.iter().map(|place| place.span.clone()).collect();
            let moved = follow_spans(&last.text, text, &spans);
            for (place, span) in last.places.iter().zip(moved) {
                let Some(span) = span else { continue };
                let now = Place {
                    message: place.message.clone(),
                    span,
                };
                let was = place.fingerprint(&last.text);
                let is_ignored = store.is_ignored(&was);
                if is_ignored {
                    let here = now.fingerprint(text);
                    if !store.is_ignored(&here) {
                        carried.reached.insert(here.combined_hash());
                    }
                    if self.saved_here.contains(&was.combined_hash()) {
                        carried.left.insert(was.combined_hash());
                    }
                }
                // An ignored finding is remembered even when it is not reported: a
                // sentence being typed loses its findings for a moment.
                if is_ignored || !covered.contains(&now.span.start) {
                    places.insert(now);
                }
            }
            if !carried.left.is_empty() {
                // Where another finding, or this one, still is.
                for place in &places {
                    carried
                        .left
                        .remove(&place.fingerprint(text).combined_hash());
                }
            }
            self.saved_here.retain(|hash| !carried.left.contains(hash));
            self.saved_here.extend(&carried.reached);
        }

        let text = text.to_string();
        self.documents
            .put(document.to_string(), Checked { text, places });
        carried
    }
}

/// The words and the single marks of `text`, without the blanks between them, so
/// that a paragraph wrapped anew still reads the same.
fn tokens(text: &str) -> Vec<Range<usize>> {
    let mut tokens: Vec<Range<usize>> = Vec::new();
    let mut in_word = false;
    for (at, c) in text.char_indices() {
        let end = at + c.len_utf8();
        let continues = is_word_char(c);
        match tokens.last_mut() {
            Some(last) if continues && in_word => last.end = end,
            _ if c.is_whitespace() => {}
            _ => tokens.push(at..end),
        }
        in_word = continues;
    }
    tokens
}

fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '\'' | '\u{2019}')
}

/// Where each of `spans` of `old` is in `new`, or `None` for one that was changed,
/// or that stands among other words now.
fn follow_spans(old: &str, new: &str, spans: &[Range<usize>]) -> Vec<Option<Range<usize>>> {
    if old == new {
        return spans.iter().cloned().map(Some).collect();
    }
    if spans.is_empty() {
        return Vec::new();
    }
    let alignment = Alignment::new(old, new);
    spans.iter().map(|span| alignment.follow(span)).collect()
}

/// Which token of one text is which of another.
struct Alignment<'a> {
    old: &'a str,
    new: &'a str,
    old_tokens: Vec<Range<usize>>,
    new_tokens: Vec<Range<usize>>,
    /// For each token of `old`, its index in `new`.
    matches: Vec<Option<usize>>,
}

impl<'a> Alignment<'a> {
    fn new(old: &'a str, new: &'a str) -> Self {
        let (old_tokens, new_tokens) = (tokens(old), tokens(new));
        let words = |text: &'a str, tokens: &[Range<usize>]| -> Vec<&'a str> {
            tokens.iter().map(|token| &text[token.clone()]).collect()
        };
        let operations = capture_diff_slices_deadline(
            Algorithm::Myers,
            &words(old, &old_tokens),
            &words(new, &new_tokens),
            Some(Instant::now() + COMPARE_FOR),
        );
        let mut matches = vec![None; old_tokens.len()];
        for operation in operations {
            if let DiffOp::Equal {
                old_index,
                new_index,
                len,
            } = operation
            {
                for i in 0..len {
                    matches[old_index + i] = Some(new_index + i);
                }
            }
        }
        Self {
            old,
            new,
            old_tokens,
            new_tokens,
            matches,
        }
    }

    fn follow(&self, span: &Range<usize>) -> Option<Range<usize>> {
        // The tokens the span touches: `first..after`. None for a span of blanks.
        let first = self.old_tokens.partition_point(|t| t.end <= span.start);
        let after = self.old_tokens.partition_point(|t| t.start < span.end);
        // What holds it in place: its own tokens, or those around its blanks.
        let (head, tail) = if first < after {
            (first, after - 1)
        } else {
            (first.checked_sub(1)?, first)
        };
        let new_head = self.match_of(head)?;
        for i in head..=tail {
            if self.match_of(i)? != new_head + (i - head) {
                return None;
            }
        }
        if !self.stands_among_the_same(head, tail, new_head) {
            return None;
        }

        let new_tail = new_head + (tail - head);
        let start = shifted(
            span.start,
            self.old_tokens[head].start,
            self.new_tokens[new_head].start,
        )?;
        let end = shifted(
            span.end,
            self.old_tokens[tail].end,
            self.new_tokens[new_tail].end,
        )?;
        let was = safe_slice(self.old, span.start, span.end);
        let is = self.new.get(start..end)?;
        // Words may have been wrapped anew. Blanks are all there is to a span of them.
        let is_the_same = is == was
            || (!was.trim().is_empty() && is.split_whitespace().eq(was.split_whitespace()));
        is_the_same.then_some(start..end)
    }

    fn match_of(&self, token: usize) -> Option<usize> {
        self.matches.get(token).copied().flatten()
    }

    /// Whether enough of the words near `head..=tail` are still near it.
    fn stands_among_the_same(&self, head: usize, tail: usize, new_head: usize) -> bool {
        let is_word = |i: &usize| {
            let token = &self.old[self.old_tokens[*i].clone()];
            token.starts_with(is_word_char)
        };
        let before = (0..head).rev().filter(is_word).take(NEARBY);
        let after = (tail + 1..self.old_tokens.len())
            .filter(is_word)
            .take(NEARBY);
        let (mut words, mut kept) = (0, 0);
        for i in before.chain(after) {
            words += 1;
            // Tokens between may have been added or removed, but not many.
            let was = i.abs_diff(head);
            kept += usize::from(
                self.match_of(i)
                    .is_some_and(|new| new.abs_diff(new_head) <= was + 2 * NEARBY),
            );
        }
        kept >= STILL_NEARBY.min(words)
    }
}

/// `at`, as far from `new` as it was from `old`.
const fn shifted(at: usize, old: usize, new: usize) -> Option<usize> {
    (at + new).checked_sub(old)
}

#[cfg(test)]
mod tests {
    use super::*;

    const MESSAGE: &str = "misspelled";

    /// A check of `text` that finds every one of `slips`.
    fn found(text: &str, slips: &[&str]) -> Vec<Diagnostic> {
        slips
            .iter()
            .flat_map(|slip| text.match_indices(slip))
            .map(|(at, slip)| Diagnostic {
                start_byte: u32::try_from(at).unwrap(),
                end_byte: u32::try_from(at + slip.len()).unwrap(),
                message: MESSAGE.to_string(),
                ..Diagnostic::default()
            })
            .collect()
    }

    /// One open document, checked again after each edit.
    #[derive(Default)]
    struct Session {
        tracker: IgnoreTracker,
        store: IgnoreStore,
    }

    impl Session {
        /// Checks `text` and returns where the findings still shown start.
        fn check(&mut self, text: &str, slips: &[&str]) -> Vec<usize> {
            self.check_part(text, &(0..text.len()), slips)
        }

        fn check_part(&mut self, text: &str, part: &Range<usize>, slips: &[&str]) -> Vec<usize> {
            let mut found = found(text, slips);
            found.retain(|d| part.contains(&(d.start_byte as usize)));
            let carried = self.tracker.follow("a", text, &found, part, &self.store);
            self.store.carry(&carried);
            found.retain(|d| !self.store.is_ignored(&Place::of(d).fingerprint(text)));
            found.iter().map(|d| d.start_byte as usize).collect()
        }

        fn ignore(&mut self, text: &str, slip: &str) {
            let at = Place::of(&found(text, &[slip])[0]);
            self.store.ignore(&at.fingerprint(text));
        }
    }

    fn follow(old: &str, new: &str, slip: &str) -> Option<usize> {
        let at = old.find(slip).unwrap();
        let span = at..at + slip.len();
        follow_spans(old, new, &[span])[0].clone().map(|s| s.start)
    }

    #[test]
    fn a_sentence_typed_beside_it_word_by_word_keeps_it_ignored() {
        let mut session = Session::default();
        let before = "We recieve mail.";
        session.check(before, &["recieve"]);
        session.ignore(before, "recieve");
        let mut text = before.to_string();
        for word in "Every day of the week, and for years by now,".split(' ') {
            let at = text.find("We ").unwrap();
            text.insert_str(at, &format!("{word} "));
            assert_eq!(
                session.check(&text, &["recieve"]),
                [] as [usize; 0],
                "{text}"
            );
        }
        // One place is kept for where it is, beside the one it was ignored in.
        assert_eq!(session.tracker.saved_here.len(), 1);
    }

    #[test]
    fn a_finding_not_reported_for_a_moment_is_still_ignored_after() {
        let mut session = Session::default();
        session.check("We recieve mail.", &["recieve"]);
        session.ignore("We recieve mail.", "recieve");
        session.check("We recieve (mail.", &[]);
        session.check("We recieve (big mail.", &[]);
        let text = "We recieve (big) mail.";
        assert_eq!(session.check(text, &["recieve"]), [] as [usize; 0]);
    }

    #[test]
    fn the_same_slip_written_beside_it_is_reported() {
        let mut session = Session::default();
        let text = "We recieve mail today.";
        session.check(text, &["recieve"]);
        session.ignore(text, "recieve");
        assert_eq!(
            session.check("We recieve mail and recieve boats today.", &["recieve"]),
            [20]
        );
    }

    #[test]
    fn taking_an_edit_back_finds_it_ignored() {
        let mut session = Session::default();
        let before = "We recieve mail today.";
        session.check(before, &["recieve"]);
        session.ignore(before, "recieve");
        session.check("They recieve mail today.", &["recieve"]);
        session.check("They receive mail today.", &["recieve"]);
        for text in ["They recieve mail today.", before] {
            assert_eq!(session.check(text, &["recieve"]), [] as [usize; 0]);
        }
    }

    #[test]
    fn a_part_that_is_not_checked_yet_is_followed_too() {
        let mut session = Session::default();
        let text = "Teh first line.\n\nWe recieve mail.";
        session.check(text, &["Teh", "recieve"]);
        session.ignore(text, "recieve");
        // The edit is in one part, and another is checked first.
        let edited = "Teh first line.\n\nThey recieve mail.";
        assert_eq!(
            session.check_part(edited, &(0..17), &["Teh", "recieve"]),
            [0]
        );
        let rest = 17..edited.len();
        let shown = session.check_part(edited, &rest, &["Teh", "recieve"]);
        assert_eq!(shown, [] as [usize; 0]);
    }

    #[test]
    fn a_span_moves_with_its_words() {
        let old = "Für die Küche: the the gap, öfter.";
        assert_eq!(
            follow(old, "Für die große Küche:\nthe the gap, öfter.", "the the"),
            Some(24)
        );
        // Its own blanks may be a line break now.
        assert_eq!(
            follow(old, "Für die Küche: the\nthe gap, öfter.", "the the"),
            Some(17)
        );
        assert_eq!(
            follow(old, "Für die Küche: the gap, öfter.", "the the"),
            None
        );
    }

    #[test]
    fn a_span_of_blanks_or_marks_moves_with_what_is_beside_it() {
        let old = "One  two, three four.";
        assert_eq!(
            follow(old, "And one. One  two, three four.", "  "),
            Some(12)
        );
        assert_eq!(follow(old, "One two, three four.", "  "), None);
        assert_eq!(follow(old, "One  two and two, three four.", ","), Some(16));
    }

    #[test]
    fn a_word_that_got_letters_is_another_word() {
        assert_eq!(
            follow("We recieve mail.", "We recieves mail.", "recieve"),
            None
        );
    }

    #[test]
    fn the_same_word_in_another_sentence_is_not_followed() {
        let old = "We recieve mail from the islands.";
        assert_eq!(
            follow(old, "Nobody here did recieve any parcels yet.", "recieve"),
            None
        );
    }
}
