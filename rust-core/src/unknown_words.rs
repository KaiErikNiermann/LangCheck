//! The words the engines do not know, counted over the files they were found in.
//!
//! For going through them in one pass and adding the real ones to the dictionary, as after
//! setting the checker up on a document that already exists.

use std::cmp::Reverse;
use std::collections::HashMap;

use serde::Serialize;

use crate::checker::Diagnostic;
use crate::dictionary::is_one_word;
use crate::text_util::{composed, safe_slice};

/// How many suggestions are kept for a word.
const SUGGESTIONS: usize = 3;

/// A word no engine or dictionary knows, and where it is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct UnknownWord {
    /// As it is written most often. The dictionary ignores case.
    pub word: String,
    pub count: usize,
    /// The files it is in, in the order they were read.
    pub files: Vec<String>,
    pub suggestions: Vec<String>,
}

#[derive(Default)]
struct Entry {
    /// Each way it is written, first seen first.
    spellings: Vec<(String, usize)>,
    files: Vec<String>,
    suggestions: Vec<String>,
}

/// The unknown words of the files added so far.
#[derive(Default)]
pub struct UnknownWords {
    /// By the word in lower case, as the dictionary compares.
    entries: HashMap<String, Entry>,
}

impl UnknownWords {
    /// Counts the spelling findings among `diagnostics`, whose offsets are into `text`.
    ///
    /// Two engines can report one place, and one of them only a part of what the other
    /// reports (`Harper` splits `quasi-functor`). The longest span counts, once. A finding
    /// over several words is left out: no dictionary entry would silence it.
    pub fn add_file(&mut self, file: &str, text: &str, diagnostics: &[Diagnostic]) {
        let mut found: Vec<&Diagnostic> = diagnostics
            .iter()
            .filter(|d| d.unified_id.starts_with("spelling."))
            .filter(|d| is_one_word(&composed(flagged(text, d))))
            .collect();
        found.sort_by_key(|d| (d.start_byte, Reverse(d.end_byte)));

        let mut counted_to = 0;
        for d in found {
            if d.end_byte <= counted_to {
                continue;
            }
            counted_to = d.end_byte;
            self.count(file, &composed(flagged(text, d)), &d.suggestions);
        }
    }

    fn count(&mut self, file: &str, word: &str, suggestions: &[String]) {
        let entry = self.entries.entry(word.to_lowercase()).or_default();
        match entry.spellings.iter_mut().find(|(s, _)| s == word) {
            Some((_, times)) => *times += 1,
            None => entry.spellings.push((word.to_string(), 1)),
        }
        // Files are added one after another, so a repeat is always the last.
        if entry.files.last().is_none_or(|last| last != file) {
            entry.files.push(file.to_string());
        }
        if entry.suggestions.is_empty() {
            entry.suggestions = suggestions.iter().take(SUGGESTIONS).cloned().collect();
        }
    }

    /// The words, most frequent first, and in alphabetical order where that is equal.
    #[must_use]
    pub fn into_sorted(self) -> Vec<UnknownWord> {
        let mut words: Vec<(String, UnknownWord)> = self
            .entries
            .into_iter()
            .map(|(key, entry)| (key, entry.into_word()))
            .collect();
        words
            .sort_by(|(a_key, a), (b_key, b)| b.count.cmp(&a.count).then_with(|| a_key.cmp(b_key)));
        words.into_iter().map(|(_, word)| word).collect()
    }
}

impl Entry {
    fn into_word(self) -> UnknownWord {
        let count = self.spellings.iter().map(|(_, times)| times).sum();
        // The last of equals is what `max_by_key` returns, so go backwards for the first.
        let word = self
            .spellings
            .into_iter()
            .rev()
            .max_by_key(|(_, times)| *times)
            .map_or_else(String::new, |(spelling, _)| spelling);
        UnknownWord {
            word,
            count,
            files: self.files,
            suggestions: self.suggestions,
        }
    }
}

/// The text `diagnostic` is about.
fn flagged<'a>(text: &'a str, diagnostic: &Diagnostic) -> &'a str {
    safe_slice(
        text,
        diagnostic.start_byte as usize,
        diagnostic.end_byte as usize,
    )
}

#[cfg(test)]
mod tests {
    use super::{UnknownWord, UnknownWords};
    use crate::checker::Diagnostic;

    /// A finding on the `nth` occurrence of `needle` in `text`.
    #[allow(clippy::cast_possible_truncation)]
    fn finding(text: &str, needle: &str, nth: usize, unified_id: &str) -> Diagnostic {
        let (start, _) = text.match_indices(needle).nth(nth).expect("it is there");
        Diagnostic {
            start_byte: start as u32,
            end_byte: (start + needle.len()) as u32,
            unified_id: unified_id.to_string(),
            suggestions: vec!["one".into(), "two".into(), "three".into(), "four".into()],
            ..Default::default()
        }
    }

    fn typo(text: &str, needle: &str, nth: usize) -> Diagnostic {
        finding(text, needle, nth, "spelling.typo")
    }

    fn words(files: &[(&str, &str, Vec<Diagnostic>)]) -> Vec<UnknownWord> {
        let mut unknown = UnknownWords::default();
        for (file, text, diagnostics) in files {
            unknown.add_file(file, text, diagnostics);
        }
        unknown.into_sorted()
    }

    fn counts(words: &[UnknownWord]) -> Vec<(&str, usize)> {
        words.iter().map(|w| (w.word.as_str(), w.count)).collect()
    }

    #[test]
    fn the_most_frequent_word_comes_first_and_equals_are_alphabetical() {
        let text = "zeta blorp Ärger blorp";
        let found = vec![
            typo(text, "zeta", 0),
            typo(text, "blorp", 0),
            typo(text, "Ärger", 0),
            typo(text, "blorp", 1),
        ];
        let words = words(&[("a.md", text, found)]);
        assert_eq!(counts(&words), [("blorp", 2), ("zeta", 1), ("Ärger", 1)]);
        assert_eq!(words[0].suggestions, ["one", "two", "three"]);
    }

    #[test]
    fn case_does_not_make_two_words_and_the_usual_spelling_is_shown() {
        let text = "blorp Blorp Blorp";
        let found = vec![
            typo(text, "blorp", 0),
            typo(text, "Blorp", 0),
            typo(text, "Blorp", 1),
        ];
        assert_eq!(counts(&words(&[("a.md", text, found)])), [("Blorp", 3)]);
    }

    #[test]
    fn a_word_lists_each_of_its_files_once() {
        let text = "blorp blorp";
        let found = || vec![typo(text, "blorp", 0), typo(text, "blorp", 1)];
        let words = words(&[("a.md", text, found()), ("b.md", text, found())]);
        assert_eq!(counts(&words), [("blorp", 4)]);
        assert_eq!(words[0].files, ["a.md", "b.md"]);
    }

    #[test]
    fn a_place_two_engines_report_counts_once_by_the_longest_span() {
        let text = "a quasi-blorp here";
        let found = vec![
            typo(text, "blorp", 0),
            typo(text, "quasi-blorp", 0),
            typo(text, "quasi-blorp", 0),
        ];
        assert_eq!(
            counts(&words(&[("a.md", text, found)])),
            [("quasi-blorp", 1)]
        );
    }

    #[test]
    fn only_spelling_findings_over_one_word_count() {
        let text = "schon alot of";
        let found = vec![
            finding(text, "schon", 0, "typography.capitalization"),
            typo(text, "alot of", 0),
        ];
        assert_eq!(words(&[("a.md", text, found)]), []);
    }
}
