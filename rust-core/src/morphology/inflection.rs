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

/// Where a word to inflect comes from, which decides how much is assumed about it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    /// One of the thousands of entries of a bundled list, which holds symbols and
    /// inflected forms beside the words.
    Bundled,
    /// A word somebody chose to add: it is taken to be a word in its base form.
    Chosen,
}

impl Origin {
    /// Whether `word` can be inflected at all.
    fn takes(self, word: &str) -> bool {
        match self {
            Self::Bundled => {
                word.len() >= 4
                    && word.chars().all(|c| c.is_ascii_lowercase())
                    && !ALREADY_INFLECTED.iter().any(|end| word.ends_with(end))
            }
            // Letters of any script, and hyphens between them: `quasi-functor`.
            Self::Chosen => {
                word.chars().count() >= 3
                    && word
                        .split('-')
                        .all(|part| !part.is_empty() && part.chars().all(char::is_alphabetic))
            }
        }
    }
}

/// Endings that mean the entry of a bundled list is already an inflected form.
///
/// The lists are full of them — `mathematics.txt` carries `algebras` next to `algebra` —
/// and inflecting an inflection produces only noise (`algebrases`). A chosen word is
/// more likely `class`, `embed`, `ring` or `assembly`.
const ALREADY_INFLECTED: [&str; 4] = ["s", "ed", "ing", "ly"];

/// Endings that mark a verb whose regular past and progressive are worth generating.
///
/// Deliberately narrow. English converts nouns to verbs freely, but generating
/// `quotienting` from the noun `quotient` is the same move that generates `childs` from
/// `child`: it invents a paradigm the word may not have. These four endings are verbal
/// by morphology, not by guess.
const VERBAL_ENDINGS: [&str; 4] = ["ate", "ize", "ise", "ify"];

/// Which affix classes a lemma may take, as rune flags; `None` for no forms at all.
fn flags_for(word: &str, origin: Origin) -> Option<&'static str> {
    if !origin.takes(word) {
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
    /// The first that fits is the one that counts.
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
pub fn expand<'a>(
    lemmas: impl IntoIterator<Item = &'a str>,
    origin: Origin,
) -> Result<HashSet<String>> {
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
        if let Some(flags) = flags_for(word, origin) {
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
    use super::{Origin, expand};

    /// The forms of an entry of a bundled list.
    fn forms(word: &str) -> Vec<String> {
        forms_from(Origin::Bundled, word)
    }

    fn forms_from(origin: Origin, word: &str) -> Vec<String> {
        let mut out: Vec<String> = expand([word], origin).unwrap().into_iter().collect();
        out.sort();
        out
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
    fn the_u_of_qu_is_no_vowel() {
        assert_eq!(forms("soliloquy"), ["soliloquies"]);
        assert_eq!(forms("colloquy"), ["colloquies"]);
        assert_eq!(forms_from(Origin::Chosen, "guy"), ["guys"]);
        assert_eq!(forms("monkey"), ["monkeys"]);
    }

    #[test]
    fn a_compound_follows_the_word_it_ends_in() {
        assert_eq!(forms("presheaf"), ["presheaves"]);
        assert_eq!(forms("undergo"), ["undergoes"]);
        assert_eq!(forms("arise"), ["arises", "arising"]);
        assert_eq!(forms_from(Origin::Chosen, "blorposis"), ["blorposes"]);
        assert_eq!(forms_from(Origin::Chosen, "blorpaxis"), ["blorpaxes"]);
        assert_eq!(forms_from(Origin::Chosen, "blorpfamily"), ["blorpfamilies"]);
        // Not an adverb, though it ends in -bly.
        assert_eq!(forms_from(Origin::Chosen, "subassembly"), ["subassemblies"]);
    }

    #[test]
    fn a_word_that_is_no_noun_or_verb_gets_nothing() {
        for word in ["every", "which", "without", "could"] {
            assert_eq!(forms(word), [] as [String; 0], "{word}");
        }
        for word in ["blorpous", "blorpless", "blorpably", "blorpily", "blorpped"] {
            assert_eq!(
                forms_from(Origin::Chosen, word),
                [] as [String; 0],
                "{word}"
            );
        }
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
    fn an_inflected_entry_of_a_bundled_list_is_left_alone() {
        // The lists carry both; inflecting the inflection yields only noise.
        for word in ["algebras", "quotienting", "formally"] {
            assert_eq!(forms(word), [] as [String; 0], "{word}");
        }
    }

    #[test]
    fn a_chosen_word_is_taken_to_be_in_its_base_form() {
        for (word, plural) in [
            ("class", "classes"),
            ("blorpus", "blorpuses"),
            ("embed", "embeds"),
            ("ring", "rings"),
            ("assembly", "assemblies"),
            ("orq", "orqs"),
            ("z\u{fc}rblat", "z\u{fc}rblats"),
            ("quasi-functor", "quasi-functors"),
        ] {
            assert_eq!(forms_from(Origin::Chosen, word), [plural], "{word}");
        }
    }

    #[test]
    fn a_chosen_word_follows_the_same_exceptions() {
        assert_eq!(forms_from(Origin::Chosen, "child"), ["children"]);
        assert_eq!(forms_from(Origin::Chosen, "data"), [] as [String; 0]);
    }

    #[test]
    fn nouns_are_not_conjugated() {
        // `quotienting` is the same invention as `childs`; the corpus wants it, the
        // safety argument does not allow it.
        assert_eq!(forms("quotient"), ["quotients"]);
    }

    #[test]
    fn short_entries_and_symbols_are_skipped() {
        for word in ["fst", "C++", "Vec", "mp3s"] {
            assert_eq!(forms(word), [] as [String; 0], "{word}");
        }
        for word in ["ml", "c++", "mp3", "-", "chern-", "node.js", "a/b"] {
            assert_eq!(
                forms_from(Origin::Chosen, word),
                [] as [String; 0],
                "{word}"
            );
        }
    }

    #[test]
    fn expansion_excludes_the_input() {
        let out = expand(["algebra", "algebras"], Origin::Bundled).unwrap();
        assert!(!out.contains("algebra"));
        assert!(!out.contains("algebras"));
    }
}
