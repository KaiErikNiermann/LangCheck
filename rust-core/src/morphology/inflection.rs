//! Regular inflections, generated rather than stripped.
//!
//! Stripping `-ed` off `occured` finds `occur` and accepts a misspelling; generating
//! from `occur` produces `occurred` and never proposes `occured` at all. The difference
//! is the orthographic conditions — `y`→`ies`, e-deletion, consonant doubling — which
//! only exist in the forward direction. So the inflected forms of every dictionary word
//! are materialised once and looked up like any other entry.
//!
//! The expander is harper's, driven by the attribute list in
//! `dictionaries/affixes/attributes.json`. What is *not* borrowed from harper is the
//! decision about which words get which flags: harper's own flags are editorial rather
//! than grammatical — 68% of its `-ation` lemmas carry no plural flag, and 29,584 of its
//! 53,304 lemmas carry no inflection flag at all — because they record which forms
//! harper chose to list, not which forms English allows. Inferring a paradigm from them
//! teaches that `-ation` has no plural, so the profile below is stated outright instead.
//!
//! Rules cannot know that `child` has no `childs`. Words whose regular form is a
//! misspelling are listed with the forms they do have in
//! `dictionaries/affixes/exceptions.txt`, and harper's table of irregular nouns adds the
//! plurals no rule produces (`matrix`→`matrices`).

use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use anyhow::{Context, Result};
use harper_core::IrregularNouns;
use harper_core::spell::{Dictionary as HarperDictionary, MutableDictionary};

/// The affix classes, in harper's rune format.
static ATTRIBUTES: &str = include_str!("../../dictionaries/affixes/attributes.json");

/// The words the rules get wrong. The file explains its own format.
static EXCEPTIONS: LazyLock<Exceptions> =
    LazyLock::new(|| Exceptions::parse(include_str!("../../dictionaries/affixes/exceptions.txt")));

/// Shortest lemma worth inflecting. Below this a "word" is an initialism or a symbol.
const MIN_LEMMA_CHARS: usize = 4;

/// Endings that mean the word is already an inflected form.
///
/// Wordlists are full of them — `mathematics.txt` carries `algebras` next to `algebra` —
/// and inflecting an inflection produces only noise (`algebrases`).
const ALREADY_INFLECTED: [&str; 4] = ["s", "ed", "ing", "ly"];

/// Endings that mark a verb whose regular past and progressive are worth generating.
///
/// Deliberately narrow. English converts nouns to verbs freely, but generating
/// `quotienting` from the noun `quotient` is the same move that generates `childs` from
/// `child`: it invents a paradigm the word may not have. These four endings are verbal
/// by morphology, not by guess.
const VERBAL_ENDINGS: [&str; 4] = ["ate", "ize", "ise", "ify"];

/// Which affix classes a lemma may take, as rune flags.
///
/// `None` means "generate nothing" — the word is already inflected, too short, or not
/// plain letters.
#[must_use]
pub fn flags_for(word: &str) -> Option<&'static str> {
    if word.chars().count() < MIN_LEMMA_CHARS || !word.chars().all(|c| c.is_ascii_lowercase()) {
        return None;
    }
    if ALREADY_INFLECTED
        .iter()
        .any(|ending| word.ends_with(ending))
    {
        return None;
    }
    if VERBAL_ENDINGS.iter().any(|ending| word.ends_with(ending)) {
        return Some("SdG");
    }
    Some("S")
}

/// The words the rules get wrong, each with exactly the forms it has.
struct Exceptions {
    words: HashMap<&'static str, Vec<&'static str>>,
    /// Entries written with a leading `*`: an ending, and the endings of its forms.
    endings: Vec<(&'static str, Vec<&'static str>)>,
}

impl Exceptions {
    fn parse(source: &'static str) -> Self {
        let mut exceptions = Self {
            words: HashMap::new(),
            endings: Vec::new(),
        };
        for line in source.lines().filter(|line| !line.starts_with('#')) {
            let mut fields = line.split_whitespace();
            let Some(word) = fields.next() else { continue };
            let forms = fields
                .filter(|form| *form != "-")
                .map(|form| form.trim_start_matches('*'))
                .collect();
            match word.strip_prefix('*') {
                Some(ending) => exceptions.endings.push((ending, forms)),
                None => {
                    exceptions.words.insert(word, forms);
                }
            }
        }
        exceptions
    }

    /// Every form of `word`, or `None` when the rules are right about it.
    fn forms_of(&self, word: &str) -> Option<Vec<String>> {
        if let Some(forms) = self.words.get(word) {
            return Some(forms.iter().map(ToString::to_string).collect());
        }
        self.endings.iter().find_map(|(ending, forms)| {
            let beginning = word.strip_suffix(ending)?;
            Some(forms.iter().map(|f| format!("{beginning}{f}")).collect())
        })
    }
}

/// Every inflection of `lemmas` that is not already among them.
///
/// Returns the delta rather than the whole expansion so callers can keep generated forms
/// in their own set — the user's dictionary file must go on recording what the user
/// typed, not what was derived from it.
pub fn expand<'a>(lemmas: impl IntoIterator<Item = &'a str>) -> Result<HashSet<String>> {
    // Everything handed in counts as already-present, not just the words that were
    // inflectable: a list carrying both `algebra` and `algebras` must yield neither.
    let originals: HashSet<&str> = lemmas.into_iter().collect();
    let irregular_nouns = IrregularNouns::curated();
    let mut forms: HashSet<String> = HashSet::new();
    let mut annotated: Vec<String> = Vec::new();
    for word in &originals {
        if let Some(exact) = EXCEPTIONS.forms_of(word) {
            forms.extend(exact);
            continue;
        }
        let irregular = irregular_nouns.get_plural_for_singular(word);
        if let Some(plural) = irregular {
            // Trimmed: harper-core 3.2.0 lists the plural of `lira` with a space before it.
            forms.insert(plural.trim().to_string());
        }
        // The other irregular plurals have a regular rival in use (`indexes`,
        // `forums`). Those in `-men` do not.
        if irregular.is_some() && word.ends_with("man") {
            continue;
        }
        if let Some(flags) = flags_for(word) {
            annotated.push(format!("{word}/{flags}"));
        }
    }
    forms.extend(expand_annotated(&annotated)?);
    forms.retain(|form| !originals.contains(form.as_str()));
    Ok(forms)
}

/// Apply the affix rules to `annotated`, lemmas written as `word/flags`.
///
/// The lemmas themselves are part of what comes back.
fn expand_annotated(annotated: &[String]) -> Result<HashSet<String>> {
    if annotated.is_empty() {
        return Ok(HashSet::new());
    }

    // The first line is an item count, which the rune parser requires.
    let word_list = format!("{}\n{}", annotated.len(), annotated.join("\n"));
    let expanded = MutableDictionary::from_rune_files(&word_list, ATTRIBUTES)
        // `rune::Error` is not nameable outside harper, so it cannot be propagated.
        .map_err(|e| anyhow::anyhow!("{e}"))
        .context("expanding dictionary inflections")?;

    Ok(expanded
        .words_iter()
        .map(|chars| chars.iter().collect())
        .collect())
}

#[cfg(test)]
mod tests {
    use super::{expand, flags_for};

    fn forms(word: &str) -> Vec<String> {
        let mut forms: Vec<String> = expand([word]).unwrap().into_iter().collect();
        forms.sort();
        forms
    }

    #[test]
    fn a_noun_gets_its_plural() {
        assert_eq!(forms("algebra"), ["algebras"]);
        assert_eq!(forms("functor"), ["functors"]);
        assert_eq!(forms("category"), ["categories"]);
    }

    #[test]
    fn a_verbal_ending_also_gets_past_and_progressive() {
        assert_eq!(forms("quantize"), ["quantized", "quantizes", "quantizing"]);
    }

    #[test]
    fn a_doubling_stem_is_given_no_past_or_progressive() {
        // `occur` + `ed` would be spelled `occured` by these rules, which is a typo.
        assert_eq!(forms("occur"), ["occurs"]);
    }

    #[test]
    fn an_irregular_word_gets_its_own_forms_and_not_the_regular_one() {
        for (word, expected) in [
            ("child", "children"),
            ("datum", "data"),
            ("half", "halves"),
            ("life", "lives"),
            ("shelf", "shelves"),
            ("bookshelf", "bookshelves"),
            ("potato", "potatoes"),
            ("mouse", "mice"),
            ("salesman", "salesmen"),
            ("epoch", "epochs"),
        ] {
            assert_eq!(forms(word), [expected], "{word}");
        }
        assert_eq!(forms("quiz"), ["quizzed", "quizzes", "quizzing"]);
    }

    #[test]
    fn an_irregular_plural_joins_a_regular_one_that_is_also_in_use() {
        assert_eq!(forms("index"), ["indexes", "indices"]);
        assert_eq!(forms("matrix"), ["matrices", "matrixes"]);
        assert_eq!(forms("lira"), ["liras", "lire"]);
        // No rule reaches a word that ends in `s`; the table does.
        assert_eq!(forms("hypothesis"), ["hypotheses"]);
    }

    #[test]
    fn a_word_that_is_not_counted_or_is_plural_already_gets_nothing() {
        for word in ["information", "software", "equipment", "data", "children"] {
            assert_eq!(forms(word), [] as [String; 0], "{word}");
        }
    }

    #[test]
    fn a_name_that_ends_like_an_irregular_word_keeps_its_regular_plural() {
        assert_eq!(forms("schwarzschild"), ["schwarzschilds"]);
        assert_eq!(forms("bluetooth"), ["bluetooths"]);
        assert_eq!(forms("talisman"), ["talismans"]);
    }

    #[test]
    fn only_ch_and_sh_take_es() {
        assert_eq!(forms("path"), ["paths"]);
        assert_eq!(forms("graph"), ["graphs"]);
        assert_eq!(forms("length"), ["lengths"]);
        assert_eq!(forms("branch"), ["branches"]);
        assert_eq!(forms("hash"), ["hashes"]);
    }

    #[test]
    fn a_noun_or_adjective_that_ends_like_a_verb_is_not_conjugated() {
        assert_eq!(forms("chocolate"), ["chocolates"]);
        assert_eq!(forms("private"), ["privates"]);
        // A noun in assembler: the constant inside an instruction.
        assert_eq!(forms("immediate"), ["immediates"]);
        assert_eq!(forms("accurate"), [] as [String; 0]);
        assert_eq!(forms("pointwise"), [] as [String; 0]);
    }

    #[test]
    fn every_exception_is_well_formed_and_listed_once() {
        let source = include_str!("../../dictionaries/affixes/exceptions.txt");
        let mut seen = std::collections::HashSet::new();
        for line in source
            .lines()
            .filter(|l| !l.is_empty() && !l.starts_with('#'))
        {
            let fields: Vec<&str> = line.split_whitespace().collect();
            let word = fields[0];
            assert!(fields.len() > 1, "{line}: no forms and no `-`");
            assert!(seen.insert(word), "{word} is listed twice");
            assert!(
                fields[1..]
                    .iter()
                    .all(|f| *f == "-" || f.starts_with('*') == word.starts_with('*')),
                "{line}: `*` on one side only"
            );
        }
    }

    #[test]
    fn already_inflected_entries_are_left_alone() {
        // Wordlists carry both; inflecting the inflection yields only noise.
        assert_eq!(flags_for("algebras"), None);
        assert_eq!(flags_for("quotienting"), None);
        assert_eq!(flags_for("formally"), None);
        assert!(forms("algebras").is_empty());
    }

    #[test]
    fn nouns_are_not_conjugated() {
        // `quotienting` is the same invention as `childs`; the corpus wants it, the
        // safety argument does not allow it.
        assert_eq!(flags_for("quotient"), Some("S"));
    }

    #[test]
    fn short_entries_and_symbols_are_skipped() {
        assert_eq!(flags_for("fst"), None);
        assert_eq!(flags_for("C++"), None);
        assert_eq!(flags_for("Vec"), None);
    }

    #[test]
    fn expansion_excludes_the_input() {
        let out = expand(["algebra", "algebras"]).unwrap();
        assert!(!out.contains("algebra"));
        assert!(!out.contains("algebras"));
    }
}
