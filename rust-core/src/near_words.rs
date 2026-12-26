//! Suggestions from the user's own words.
//!
//! An engine suggests from its own word list, so a typo of a word only the user
//! knows gets another word as its correction. The words close to it among the
//! user's own, their wordlists' and the site dictionary's go in front, unless the
//! engine has a closer one.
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

use crate::dictionary::APOSTROPHES;
use crate::text_util::min_suggestion_distance;

/// How many of the user's words one finding is given, so that the engines'
/// suggestions stay in reach.
const MAX_OWN_SUGGESTIONS: usize = 3;

/// The ending of an owner, typed or typeset.
const POSSESSIVE: [&str; 2] = ["'s", "\u{2019}s"];

/// The longest word indexed or searched for, in letters.
///
/// An automaton is built for each word searched, and both the text and the
/// site's words can come from a web page.
const MAX_WORD_CHARS: usize = 64;

/// The most edits [`max_distance`] ever allows.
const MAX_DISTANCE: usize = 2;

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
    /// The longest word indexed, in letters.
    longest: usize,
}

impl NearWords {
    /// Takes the words as typed. Of two spellings of one word the first is kept.
    pub fn new<'a>(words: impl IntoIterator<Item = &'a str>) -> Self {
        let mut sorted = BTreeMap::new();
        for typed in words {
            if is_longer_than(typed, MAX_WORD_CHARS) {
                continue;
            }
            sorted.entry(typed.to_lowercase()).or_insert(typed);
        }
        let longest = sorted.keys().map(|w| w.chars().count()).max();
        let entries = sorted.keys().zip(0u64..);
        let index = fst::Map::from_iter(entries).unwrap_or_else(|error| {
            warn!(%error, "Could not index the dictionary; no suggestions from it");
            fst::Map::default()
        });
        Self {
            index,
            typed: sorted.values().map(ToString::to_string).collect(),
            longest: longest.unwrap_or(0),
        }
    }

    /// The words close to `word`, closest first, as they were typed. One typed without
    /// capitals gets that of `word`, which may begin a sentence.
    ///
    /// A possessive is matched by its owner and keeps its ending.
    #[must_use]
    pub fn closest(&self, word: &str) -> Vec<String> {
        // Two more for a possessive ending; `search` holds the word itself to
        // the limit.
        if is_longer_than(word, self.reach() + 2) {
            return Vec::new();
        }
        let lower = word.to_lowercase();
        // The word itself, reported for its capitals alone.
        if let Some(typed) = self.index.get(&lower).and_then(|place| self.at(place))
            && typed != word
        {
            return vec![typed.clone()];
        }
        let mut letters = word.chars();
        let begins_with_capital =
            letters.next().is_some_and(char::is_uppercase) && !letters.any(char::is_uppercase);
        let as_written = |found: String| {
            if begins_with_capital && !found.chars().any(char::is_uppercase) {
                capitalized(&found)
            } else {
                found
            }
        };
        let found = self.search(&lower);
        if !found.is_empty() {
            return found.into_iter().map(as_written).collect();
        }
        for ending in POSSESSIVE {
            if let Some(owner) = lower.strip_suffix(ending) {
                let owners = self.search(owner);
                return owners.into_iter().map(|o| as_written(o) + ending).collect();
            }
        }
        Vec::new()
    }

    /// The longest word that can be near an indexed one, within the cap.
    fn reach(&self) -> usize {
        MAX_WORD_CHARS.min(self.longest + MAX_DISTANCE)
    }

    fn search(&self, lower: &str) -> Vec<String> {
        if is_longer_than(lower, self.reach()) {
            return Vec::new();
        }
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
            .filter_map(|(_, place)| self.at(place).cloned())
            .collect()
    }

    fn at(&self, place: u64) -> Option<&String> {
        self.typed.get(usize::try_from(place).ok()?)
    }
}

/// Whether `replacement` is close enough to `word` to be put in its place unasked.
///
/// The limit is that of the user's own words, but for a swap in a short one (`teh`). An
/// engine with nothing near offers what is far: `rockwool` for `rock'n'rol`. One that has
/// lost an apostrophe is another word: `oeuvres` for `d'oeuvres`.
#[must_use]
pub fn is_near(word: &str, replacement: &str) -> bool {
    let apostrophes = |text: &str| text.matches(APOSTROPHES).count();
    if apostrophes(replacement) < apostrophes(word) {
        return false;
    }
    let stem = |text: &str| {
        let text = text.to_lowercase();
        let owner = POSSESSIVE.iter().find_map(|end| text.strip_suffix(end));
        owner.unwrap_or(&text).to_string()
    };
    let (word, replacement) = (stem(word), stem(replacement));
    let limit = max_distance(word.chars().count().min(replacement.chars().count()));
    let letters = |text: &str| {
        let mut letters: Vec<char> = text.chars().collect();
        letters.sort_unstable();
        letters
    };
    min_suggestion_distance(&word, std::slice::from_ref(&replacement)).is_none_or(|distance| {
        distance <= usize::from(limit) || (distance <= 2 && letters(&word) == letters(&replacement))
    })
}

/// `word` with its first letter as a capital.
fn capitalized(word: &str) -> String {
    let mut chars = word.chars();
    chars.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(chars).collect()
    })
}

/// Whether `word` has more than `chars` letters, reading no further than that.
fn is_longer_than(word: &str, chars: usize) -> bool {
    word.chars().nth(chars).is_some()
}

/// Adds `own`, the user's words near `word`, to the engines' `suggestions`,
/// dropping theirs that say the same word.
///
/// They go in front, or second when the engines have a word closer than any of
/// them: the first suggestion is the one a fix without a question applies.
pub fn add_own(suggestions: &mut Vec<String>, own: Vec<String>, word: &str) {
    if own.is_empty() {
        return;
    }
    let taken: Vec<String> = own.iter().map(|word| word.to_lowercase()).collect();
    suggestions.retain(|s| !taken.contains(&s.to_lowercase()));
    let engines = min_suggestion_distance(word, suggestions);
    let theirs_is_closer = engines.is_some_and(|theirs| {
        min_suggestion_distance(word, &own).is_none_or(|nearest| theirs < nearest)
    });
    let at = usize::from(theirs_is_closer);
    suggestions.splice(at..at, own);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn near(words: &[&str]) -> NearWords {
        NearWords::new(words.iter().copied())
    }

    #[test]
    fn only_a_slip_is_near() {
        for (word, right) in [
            ("teh", "the"),
            ("recieve", "receive"),
            ("tommorow", "tomorrow"),
            ("dont", "don't"),
            ("alot", "a lot"),
            ("Teacer's", "Teacher's"),
            ("berlin", "Berlin"),
            ("Krözlg", "Krözlig"),
        ] {
            assert!(is_near(word, right), "{word} {right}");
        }
        for (word, other) in [
            ("d'oeuvres", "oeuvres"),
            ("qux's", "tux's"),
            ("rock'n'rol", "rockwool"),
            ("Fiz", "Fez"),
            ("Zorbalt", "Cobalt"),
        ] {
            assert!(!is_near(word, other), "{word} {other}");
        }
    }

    #[test]
    fn a_word_typed_without_capitals_keeps_that_of_the_text() {
        let words = near(&["zorvexes", "Kubernetix", "iPhonix"]);
        assert_eq!(words.closest("Zorvxees"), ["Zorvexes"]);
        assert_eq!(words.closest("Zorvxees's"), ["Zorvexes's"]);
        assert_eq!(words.closest("zorvxees"), ["zorvexes"]);
        // Capitals that were typed are the word's own.
        assert_eq!(words.closest("kuberentix"), ["Kubernetix"]);
        assert_eq!(words.closest("Iphonx"), ["iPhonix"]);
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
    fn over_long_words_are_neither_indexed_nor_searched_for() {
        let longest = "zorbix".repeat(11);
        let long: String = longest.chars().take(64).collect();
        let too_long = format!("{long}q");
        let slip_of = |word: &str| format!("{}y", &word[..word.len() - 1]);
        assert_eq!(near(&[&long]).closest(&slip_of(&long)), [long.clone()]);
        assert_eq!(
            near(&[&too_long]).closest(&slip_of(&too_long)),
            [] as [&str; 0]
        );
        // Nor is a word over the cap searched for, however near an entry is.
        assert_eq!(near(&[&long]).closest(&too_long), [] as [&str; 0]);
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
        add_own(
            &mut suggestions,
            vec!["Kubernetix".to_string()],
            "Kuberentix",
        );
        assert_eq!(suggestions, ["Kubernetix", "Kubernetes"]);
    }

    #[test]
    fn a_closer_word_of_the_engines_stays_first() {
        let own = || vec!["Kubernetix".to_string()];
        let mut suggestions = vec!["Kubernetes".to_string(), "Cabinets".to_string()];
        add_own(&mut suggestions, own(), "Kubernets");
        assert_eq!(suggestions, ["Kubernetes", "Kubernetix", "Cabinets"]);
        // None at all, or two as close: the user's.
        let mut none = Vec::new();
        add_own(&mut none, own(), "Kubernets");
        assert_eq!(none, ["Kubernetix"]);
        let mut equal = vec!["Kubernetic".to_string()];
        add_own(&mut equal, own(), "Kubernetiq");
        assert_eq!(equal, ["Kubernetix", "Kubernetic"]);
    }
}
