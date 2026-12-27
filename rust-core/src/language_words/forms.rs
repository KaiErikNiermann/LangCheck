//! The forms a line with a model word brings, for the editor to show.

use super::{Entry, LanguageWords, english_forms_like};
use crate::morphology::is_english;
use crate::packs::forms::pick_forms;
use crate::text_util::composed;

impl LanguageWords {
    /// The first `max` forms that `line`, of a file of the language `tag`, brings and
    /// `accepted` holds of, and whether there are more.
    ///
    /// Only for what was loaded: a line that was edited since has none, unless its
    /// forms happen to be accepted already.
    pub(crate) fn forms(
        &self,
        tag: &str,
        line: &str,
        max: usize,
        accepted: impl Fn(&str) -> bool,
    ) -> (Vec<String>, bool) {
        let line = composed(line.trim());
        if line.starts_with('#') {
            return (Vec::new(), false);
        }
        let Ok(Entry::Like { word, model }) = Entry::parse(&line) else {
            return (Vec::new(), false);
        };
        if is_english(tag) {
            let forms = english_forms_like(word, model).unwrap_or_default();
            return pick_forms(word, forms, max, accepted);
        }
        self.like
            .iter()
            .filter(|(of, _)| of == tag)
            .map(|(_, words)| words.forms(word, model, max, &accepted))
            .find(|(forms, _)| !forms.is_empty())
            .unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use crate::config::Config;
    use crate::dictionary::Dictionary;

    const AFF: &str = "SET UTF-8\nSFX S Y 1\nSFX S 0 es .\n\
        SFX P Y 2\nSFX P aus äuser aus\nSFX P aus äusern aus\n";
    const DIC: &str = "1\nHaus/SP\n";

    fn workspace(files: &[(&str, &str)]) -> (tempfile::TempDir, Dictionary) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join(".languagecheck")).unwrap();
        std::fs::create_dir_all(root.join("packs")).unwrap();
        std::fs::write(root.join("packs/de_DE.aff"), AFF).unwrap();
        std::fs::write(root.join("packs/de_DE.dic"), DIC).unwrap();
        for (name, content) in files {
            std::fs::write(root.join(name), content).unwrap();
        }
        let yaml = "engines:\n  hunspell:\n    search_paths: [packs]\n";
        std::fs::write(root.join(".languagecheck.yaml"), yaml).unwrap();
        let config = Config::load_or_warn(root);
        let (dictionary, problems) =
            Dictionary::for_workspace(root, &config, &config.dictionaries).unwrap();
        assert!(problems.is_empty(), "{problems:?}");
        (dir, dictionary)
    }

    fn forms(dictionary: &Dictionary, root: &Path, file: &str, line: &str) -> (Vec<String>, bool) {
        dictionary.word_forms(&root.join(file), line, 3)
    }

    #[test]
    fn every_kind_of_list_brings_the_forms_it_accepts() {
        const GERMAN: &str = ".languagecheck/dictionary.de.txt";
        const ENGLISH: &str = ".languagecheck/dictionary.en.txt";
        const PLAIN: &str = ".languagecheck/dictionary.txt";
        let (dir, dictionary) = workspace(&[
            (GERMAN, "Zorbhaus/Haus\nQuux\n*Zorbhauses\n"),
            (ENGLISH, "blorpfer/refer\nGlorp\n"),
            (PLAIN, "Vlork\n"),
        ]);
        let root = dir.path();
        for (file, line, expected, more) in [
            (
                GERMAN,
                "  Zorbhaus/Haus ",
                &["Zorbhäusern", "Zorbhäuser"][..],
                false,
            ),
            (
                ENGLISH,
                "blorpfer/refer",
                &["blorpferring", "blorpferred", "blorpfers"],
                false,
            ),
            (PLAIN, "Vlork", &["Vlorks"], false),
            // As written only, a comment, ruled out, and not in the file.
            (GERMAN, "Quux", &[], false),
            (GERMAN, "# Zorbhaus/Haus", &[], false),
            (GERMAN, "*Zorbhauses", &[], false),
            (GERMAN, "Zorbix/Haus", &[], false),
            (ENGLISH, "Glorp", &[], false),
            (ENGLISH, "zorb/refer", &[], false),
            (PLAIN, "unsaved", &[], false),
        ] {
            let (found, further) = forms(&dictionary, root, file, line);
            assert_eq!(
                (found, further),
                (strings(expected), more),
                "{file}: {line}"
            );
        }
        for (file, line) in [(GERMAN, "Zorbhaus/Haus"), (PLAIN, "Vlork")] {
            for form in forms(&dictionary, root, file, line).0 {
                assert!(dictionary.contains(&form), "{form}");
            }
        }
    }

    fn strings(words: &[&str]) -> Vec<String> {
        words.iter().map(|word| (*word).to_string()).collect()
    }
}
