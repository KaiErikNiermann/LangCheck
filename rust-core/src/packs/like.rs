//! New words that inflect like the words of a Hunspell dictionary.
//!
//! `Zorbhaus/Haus` gives `Zorbhaus` the flags that `Haus` has in the dictionary, which
//! are its forms (`Zorbhäuser`) and its compounds (`Zorbhaustür`). Nobody has to know
//! the flags, and it is what Hunspell does with such a line itself.

use std::collections::HashMap;

use super::{PackError, ResolvedPack};

/// The words of a user in a Hunspell dictionary.
pub struct WordsLike {
    /// The new words with the rules of the dictionary, and none of its words.
    alone: spellbook::Dictionary,
    /// The dictionary as it came, and with the new words: a compound of both is known to
    /// the second and not to the first.
    without: spellbook::Dictionary,
    with: spellbook::Dictionary,
}

impl std::fmt::Debug for WordsLike {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WordsLike").finish_non_exhaustive()
    }
}

impl WordsLike {
    /// The `pairs` of a word and its model in `pack`, and the places of the pairs whose
    /// model is no entry of the dictionary.
    ///
    /// # Errors
    ///
    /// When the pack cannot be read or parsed.
    pub fn new(
        pack: &ResolvedPack,
        pairs: &[(String, String)],
    ) -> Result<(Self, Vec<usize>), PackError> {
        let malformed = |detail: String| PackError::Malformed {
            path: pack.aff.clone(),
            detail,
        };
        let (aff, dic) = super::read(pack)?;
        let parse =
            |dic: &str| spellbook::Dictionary::new(&aff, dic).map_err(|e| malformed(e.to_string()));
        let without = parse(&dic)?;

        let models = pairs
            .iter()
            .flat_map(|(_, model)| [Some(model.clone()), with_other_first_case(model)])
            .flatten();
        let flags = flags_of(&dic, models);
        let mut lines = Vec::new();
        let mut unknown = Vec::new();
        for (index, (word, model)) in pairs.iter().enumerate() {
            let Some(own) = flags.get(model).filter(|entries| !entries.is_empty()) else {
                unknown.push(index);
                continue;
            };
            lines.extend(own.iter().map(|flags| format!("{word}/{flags}")));
            // German lists `haus` beside `Haus`, for the end of a compound. An entry
            // that is a word by itself (`Arm` and `arm`) is another word.
            if let (Some(word), Some(model)) =
                (with_other_first_case(word), with_other_first_case(model))
                && !without.check(&model)
            {
                let entries = flags.get(&model).into_iter().flatten();
                lines.extend(entries.map(|flags| format!("{word}/{flags}")));
            }
        }

        let alone = parse(&format!("{}\n{}\n", lines.len(), lines.join("\n")))?;
        let mut with = without.clone();
        for line in &lines {
            with.add(line).map_err(|e| malformed(e.to_string()))?;
        }
        Ok((
            Self {
                alone,
                without,
                with,
            },
            unknown,
        ))
    }

    /// Whether `word` is a form or a compound of a new word. A word the dictionary has
    /// without them is none of this list's business.
    #[must_use]
    pub fn accepts(&self, word: &str) -> bool {
        self.alone.check(word) || (self.with.check(word) && !self.without.check(word))
    }
}

/// `haus` for `Haus` and the other way round, `None` for a word that starts with no letter.
fn with_other_first_case(word: &str) -> Option<String> {
    let first = word.chars().next()?;
    let other: String = if first.is_uppercase() {
        first.to_lowercase().collect()
    } else {
        first.to_uppercase().collect()
    };
    let rest = &word[first.len_utf8()..];
    (!other.starts_with(first)).then(|| other + rest)
}

/// The flags of every entry that `dic` has for `words`.
fn flags_of(dic: &str, words: impl Iterator<Item = String>) -> HashMap<String, Vec<String>> {
    let mut flags: HashMap<String, Vec<String>> = words.map(|word| (word, Vec::new())).collect();
    for line in dic.lines().skip(1) {
        // `word/FLAGS`, with other fields after a space or a tab.
        let entry = line.split_whitespace().next().unwrap_or_default();
        let (word, of_word) = entry.split_once('/').unwrap_or((entry, ""));
        if let Some(found) = flags.get_mut(word) {
            found.push(of_word.to_string());
        }
    }
    flags
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::packs::PackSource;

    /// German in miniature, with the flags of the real files: `x`, `y` and `z` begin, go
    /// on and end a compound, `o` is a word only within one.
    const AFF: &str = "SET UTF-8\nCOMPOUNDMIN 2\nCOMPOUNDBEGIN x\nCOMPOUNDMIDDLE y\n\
        COMPOUNDEND z\nONLYINCOMPOUND o\n\
        SFX S Y 1\nSFX S 0 es .\n\
        SFX P Y 1\nSFX P aus äuser aus\n";
    const DIC: &str = "7\nHaus/SPx\nhaus/SPoz\nTür/x\ntür/oz\nArm/Sx\narm/P\nalt\n";

    fn like(pairs: &[(&str, &str)]) -> (WordsLike, Vec<usize>) {
        let dir = tempfile::tempdir().unwrap();
        let pack = ResolvedPack {
            language: "de".to_string(),
            stem: "de_DE".to_string(),
            aff: dir.path().join("de_DE.aff"),
            dic: dir.path().join("de_DE.dic"),
            source: PackSource::Configured,
        };
        std::fs::write(&pack.aff, AFF).unwrap();
        std::fs::write(&pack.dic, DIC).unwrap();
        let pairs: Vec<_> = pairs
            .iter()
            .map(|(word, model)| ((*word).to_string(), (*model).to_string()))
            .collect();
        WordsLike::new(&pack, &pairs).unwrap()
    }

    #[test]
    fn a_word_gets_the_forms_and_the_compounds_of_its_model() {
        let (words, unknown) = like(&[("Zorbhaus", "Haus")]);
        assert!(unknown.is_empty());
        for word in [
            "Zorbhaus",
            "ZORBHAUS",
            "Zorbhauses",
            "Zorbhäuser",
            "Zorbhaustür",
            "Türzorbhaus",
        ] {
            assert!(words.accepts(word), "{word}");
        }
        for word in ["zorbhaus", "Zorbhausen", "zorbhäuser", "Zorbhausalt"] {
            assert!(!words.accepts(word), "{word}");
        }
    }

    #[test]
    fn the_words_of_the_dictionary_are_not_accepted_for_the_user() {
        let (words, _) = like(&[("Zorbhaus", "Haus")]);
        for word in ["Haus", "Haustür", "alt"] {
            assert!(!words.accepts(word), "{word}");
        }
    }

    #[test]
    fn a_new_word_the_dictionary_takes_for_a_compound_is_still_accepted() {
        let (words, _) = like(&[("Türhaus", "Haus")]);
        assert!(words.accepts("Türhaus") && words.accepts("Türhäuser"));
    }

    #[test]
    fn a_word_that_differs_in_its_capital_only_is_another_model() {
        let (words, _) = like(&[("Zorbaus", "Arm")]);
        assert!(words.accepts("Zorbauses"));
        assert!(!words.accepts("zorbaus") && !words.accepts("zorbäuser"));
    }

    #[test]
    fn a_model_without_an_entry_is_told_apart() {
        let (words, unknown) = like(&[("Quux", "Blorp"), ("Zorbtür", "Tür")]);
        assert_eq!(unknown, [0]);
        assert!(words.accepts("Zorbtür") && !words.accepts("Quux"));
    }
}
