//! Measures what happens to an ignored finding when the text around it changes.
//!
//! One finding is ignored, the text is edited, and the new text is checked. The
//! edits are made here, so where the finding should be afterwards is known
//! exactly. Two mistakes are counted apart: an ignored finding that is shown
//! again, and another finding that is hidden by the ignore.

use std::ops::Range;

use lang_check::checker::Diagnostic;
use lang_check::hashing::{DiagnosticFingerprint, IgnoreStore};
use lang_check::ignore_tracking::IgnoreTracker;

/// How ignores are applied to the checks of one document, in order.
pub trait Policy {
    /// The findings of `text` that `store` hides, by index.
    fn hidden(&mut self, text: &str, found: &[Diagnostic], store: &mut IgnoreStore) -> Vec<usize>;
}

pub fn fingerprint(text: &str, d: &Diagnostic) -> DiagnosticFingerprint {
    DiagnosticFingerprint::new(&d.message, text, d.start_byte as usize, d.end_byte as usize)
}

/// Only what was saved when the finding was ignored.
pub struct SavedOnly;

impl Policy for SavedOnly {
    fn hidden(&mut self, text: &str, found: &[Diagnostic], store: &mut IgnoreStore) -> Vec<usize> {
        (0..found.len())
            .filter(|&i| store.is_ignored(&fingerprint(text, &found[i])))
            .collect()
    }
}

/// What the server does: ignores are followed over the edits it sees.
#[derive(Default)]
pub struct Followed(IgnoreTracker);

impl Policy for Followed {
    fn hidden(&mut self, text: &str, found: &[Diagnostic], store: &mut IgnoreStore) -> Vec<usize> {
        let carried = self
            .0
            .follow("document", text, found, &(0..text.len()), store);
        store.carry(&carried);
        SavedOnly.hidden(text, found, store)
    }
}

/// Replacements over one text, in order and apart from each other.
#[derive(Debug, Clone, Default)]
pub struct Edit(pub Vec<(Range<usize>, String)>);

impl Edit {
    pub fn apply(&self, text: &str) -> String {
        let mut out = String::new();
        let mut at = 0;
        for (range, new) in &self.0 {
            out.push_str(&text[at..range.start]);
            out.push_str(new);
            at = range.end;
        }
        out + &text[at..]
    }

    /// Where `span` is after the edit, or `None` when the edit changed it.
    pub fn map(&self, span: &Range<usize>) -> Option<Range<usize>> {
        let mut shift = 0_isize;
        for (range, new) in &self.0 {
            if range.start >= span.end {
                break;
            }
            if range.end > span.start {
                return None;
            }
            shift += new.len() as isize - range.len() as isize;
        }
        Some(span.start.strict_add_signed(shift)..span.end.strict_add_signed(shift))
    }
}

pub fn span(d: &Diagnostic) -> Range<usize> {
    d.start_byte as usize..d.end_byte as usize
}

/// What one kind of edit did, over every finding it was tried on.
#[derive(Debug, Default, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Tally {
    /// Ignored findings that the edit left as they were, and that were found again.
    pub still_there: usize,
    /// Of those, the ones still hidden.
    pub kept: usize,
    /// Other findings hidden by the ignore.
    pub wrongly_hidden: usize,
}

impl Tally {
    /// Counts one check: `hidden` of `found`, where the ignored finding should be at
    /// `expected` with the message it had.
    pub fn add(
        &mut self,
        found: &[Diagnostic],
        hidden: &[usize],
        expected: Option<&Range<usize>>,
        message: &str,
    ) {
        let is_it = |d: &Diagnostic| Some(&span(d)) == expected && d.message == message;
        if found.iter().any(is_it) {
            self.still_there += 1;
            self.kept += usize::from(hidden.iter().any(|&i| is_it(&found[i])));
        }
        self.wrongly_hidden += hidden.iter().filter(|&&i| !is_it(&found[i])).count();
    }
}
