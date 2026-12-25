//! Suggestions from the user's own words.
//!
//! An engine suggests from its own word list, so a typo of a word only the user
//! knows gets another word as its correction. The words close to it among the
//! user's own, their wordlists' and the site dictionary's go in front.
//!
//! The bundled lists are not searched: they are large, and the engines have
//! words of their own.
//!
//! The words are kept in an FST and searched with a Levenshtein automaton, so a
//! lookup walks only the part of the list that can still match, not every word.

use std::collections::BTreeMap;
use std::sync::LazyLock;

use fst::{IntoStreamer, Streamer};
use levenshtein_automata::{Distance, LevenshteinAutomatonBuilder};
use tracing::warn;

/// How many of the user's words one finding is given, so that the engines'
/// suggestions stay in reach.
const MAX_OWN_SUGGESTIONS: usize = 3;

/// One automaton builder per distance [`max_distance`] allows, with a swap of
/// neighbours counted as one edit.
static BUILDERS: LazyLock<[LevenshteinAutomatonBuilder; 2]> = LazyLock::new(|| {
    [
        LevenshteinAutomatonBuilder::new(1, true),
        LevenshteinAutomatonBuilder::new(2, true),
    ]
});

/// The most edits between two words of which the shorter has `chars` letters.
///
/// Up to three letters nearly every word is one edit from another, so none is
/// offered.
const fn max_distance(chars: usize) -> u8 {
    match chars {
        0..=3 => 0,
        4..=7 => 1,
        _ => 2,
    }
}

/// The user's words, ready to be searched for the ones near a misspelling.
#[derive(Clone)]
pub struct NearWords {
    /// Lower-cased word to its place in `typed`.
    index: fst::Map<Vec<u8>>,
    typed: Vec<String>,
}

impl NearWords {
    /// Takes `(lower-cased, as typed)` pairs. Of two spellings of one word the
    /// first is kept.
    pub fn new<'a>(words: impl IntoIterator<Item = (&'a str, &'a str)>) -> Self {
        let mut sorted = BTreeMap::new();
        for (lower, typed) in words {
            sorted.entry(lower).or_insert(typed);
        }
        let entries = sorted.keys().zip(0u64..);
        let index = fst::Map::from_iter(entries).unwrap_or_else(|error| {
            warn!(%error, "Could not index the dictionary; no suggestions from it");
            fst::Map::default()
        });
        Self {
            index,
            typed: sorted.values().map(ToString::to_string).collect(),
        }
    }

    /// The words close to `word`, closest first, as they were typed.
    ///
    /// A possessive is matched by its owner and keeps its ending.
    #[must_use]
    pub fn closest(&self, word: &str) -> Vec<String> {
        let lower = word.to_lowercase();
        let found = self.search(&lower);
        if !found.is_empty() {
            return found;
        }
        for ending in ["'s", "\u{2019}s"] {
            if let Some(owner) = lower.strip_suffix(ending) {
                let owners = self.search(owner);
                return owners.into_iter().map(|o| o + ending).collect();
            }
        }
        Vec::new()
    }

    fn search(&self, lower: &str) -> Vec<String> {
        let length = lower.chars().count();
        // A longer candidate does not raise the limit: the shorter word sets it.
        let radius = max_distance(length);
        if radius == 0 || self.typed.is_empty() {
            return Vec::new();
        }
        let automaton = BUILDERS[usize::from(radius) - 1].build_dfa(lower);
        let mut matches = self.index.search(&automaton).into_stream();
        let mut found = Vec::new();
        while let Some((key, place)) = matches.next() {
            let Distance::Exact(distance) = automaton.eval(key) else {
                continue;
            };
            let candidate = String::from_utf8_lossy(key).chars().count();
            if distance > 0 && distance <= max_distance(length.min(candidate)) {
                found.push((distance, place));
            }
        }
        found.sort_unstable();
        found
            .into_iter()
            .take(MAX_OWN_SUGGESTIONS)
            .filter_map(|(_, place)| self.typed.get(usize::try_from(place).ok()?).cloned())
            .collect()
    }
}

/// Puts `own` in front of the engines' `suggestions`, dropping theirs that say
/// the same word.
pub fn put_first(suggestions: &mut Vec<String>, own: Vec<String>) {
    if own.is_empty() {
        return;
    }
    let taken: Vec<String> = own.iter().map(|word| word.to_lowercase()).collect();
    suggestions.retain(|s| !taken.contains(&s.to_lowercase()));
    suggestions.splice(0..0, own);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn near(words: &[&str]) -> NearWords {
        let lower: Vec<String> = words.iter().map(|w| w.to_lowercase()).collect();
        NearWords::new(lower.iter().map(String::as_str).zip(words.iter().copied()))
    }

    #[test]
    fn a_near_word_comes_back_as_it_was_typed() {
        let words = near(&["Kubernetix", "blorpword"]);
        for slip in ["Kuberentix", "Kubernetx", "kubernetixx", "KUBERENTIX"] {
            assert_eq!(words.closest(slip), ["Kubernetix"], "{slip}");
        }
        assert_eq!(words.closest("blorpwrod"), ["blorpword"]);
    }

    #[test]
    fn a_word_that_is_not_close_is_not_offered() {
        let words = near(&["Kubernetix"]);
        assert_eq!(words.closest("Kubrenetics"), [] as [&str; 0]);
        assert_eq!(words.closest("banana"), [] as [&str; 0]);
    }

    #[test]
    fn short_words_have_a_stricter_limit() {
        // Three letters: none. Four to seven: one edit. Eight on: two.
        assert_eq!(near(&["Zox"]).closest("Zux"), [] as [&str; 0]);
        assert_eq!(near(&["Zorb"]).closest("Zorp"), ["Zorb"]);
        assert_eq!(near(&["Zorbix"]).closest("Zarbux"), [] as [&str; 0]);
        assert_eq!(near(&["Zorbixen"]).closest("Zarbuxen"), ["Zorbixen"]);
        // The shorter of the two words sets the limit.
        assert_eq!(near(&["Zorbixe"]).closest("Zorbixeqq"), [] as [&str; 0]);
    }

    #[test]
    fn the_closest_come_first_and_only_a_few() {
        let words = near(&["Quuxlands", "Quuxlane", "Quuxland", "Quuxlant", "Quuxlank"]);
        let found = words.closest("Quuxlanx");
        assert_eq!(found.len(), MAX_OWN_SUGGESTIONS);
        assert_eq!(found, ["Quuxland", "Quuxlane", "Quuxlank"]);
    }

    #[test]
    fn letters_outside_ascii_count_as_one() {
        assert_eq!(near(&["Grünwald"]).closest("Grunwald"), ["Grünwald"]);
    }

    #[test]
    fn a_possessive_keeps_its_ending() {
        assert_eq!(
            near(&["Kubernetix"]).closest("Kuberentix's"),
            ["Kubernetix's"]
        );
    }

    #[test]
    fn own_words_go_first_and_are_not_repeated() {
        let mut suggestions = vec!["Kubernetes".to_string(), "kubernetix".to_string()];
        put_first(&mut suggestions, vec!["Kubernetix".to_string()]);
        assert_eq!(suggestions, ["Kubernetix", "Kubernetes"]);
    }
}
