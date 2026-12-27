//! The word lists of one language: `.languagecheck/dictionary.<language>.txt`.
//!
//! `dictionary.txt` guesses: it ignores case and brings the regular English forms of
//! every word. A file named for a language does what each line says, and no more. The
//! three kinds of line are those of Hunspell's personal dictionary:
//!
//! - `Quux` accepts the word as written, and no other form of it;
//! - `blorpfer/refer` accepts it and every form that `refer`, the model word, has;
//! - `*Quuxs` never accepts the word, whatever another list says.
//!
//! The language only says how a model word inflects: the words are accepted in every
//! passage, as those of `dictionary.txt` are.

mod forms;

use std::collections::HashSet;
use std::path::Path;
use std::sync::Arc;

use tracing::debug;

use crate::dictionary::single_word;
use crate::fs_util::leads_inside;
use crate::languages::primary_subtag;
use crate::morphology::{analogy, is_english};
use crate::packs::catalogue::{self, CataloguePack};
use crate::packs::like::WordsLike;
use crate::packs::{PackError, PackRegistry};
use crate::text_util::{composed, without_bom};
use crate::word_list_problem::WordListProblem;

/// What the language files of a workspace say.
#[derive(Debug, Clone, Default)]
pub struct LanguageWords {
    /// The words as listed, for whoever wants to show them.
    listed: Vec<String>,
    /// Those of them read from inside the workspace. A repository can link a file
    /// to a private one of the user's, whose words must not end up in a document.
    suggested: Vec<String>,
    accepted: CasedWords,
    never: CasedWords,
    /// The words with a model word, one set for each file of a language whose
    /// inflection a Hunspell dictionary knows. Loaded only for those, and shared: a
    /// dictionary is tens of megabytes.
    like: Vec<(String, Arc<WordsLike>)>,
}

/// A line with a model word that waits for the dictionary of its language.
struct Waiting {
    line: usize,
    /// The word, and its model.
    pair: (String, String),
}

/// What a line with a model word still does when the model is of no use.
const AS_WRITTEN: &str = "; only the word as written is accepted";

/// Words whose capitals count.
///
/// As in Hunspell: a word written without capitals may begin a sentence or stand in a
/// heading (`quux`, `Quux`, `QUUX`), one with capitals is itself or all in capitals.
#[derive(Debug, Clone, Default)]
struct CasedWords {
    written: HashSet<String>,
    in_capitals: HashSet<String>,
}

impl CasedWords {
    fn insert(&mut self, word: String) {
        self.in_capitals.insert(word.to_uppercase());
        self.written.insert(word);
    }

    fn contains(&self, word: &str) -> bool {
        if self.written.contains(word) || self.in_capitals.contains(word) {
            return true;
        }
        let mut chars = word.chars();
        chars.next().is_some_and(char::is_uppercase)
            && !chars.any(char::is_uppercase)
            && self.written.contains(&word.to_lowercase())
    }
}

/// One line of a language file.
#[derive(Debug, PartialEq, Eq)]
enum Entry<'a> {
    Exact(&'a str),
    Like { word: &'a str, model: &'a str },
    Never(&'a str),
}

impl<'a> Entry<'a> {
    /// What `line` says, or what is wrong with it.
    fn parse(line: &'a str) -> Result<Self, &'static str> {
        const ONE_WORD: &str = "not a single word, so it never matches";
        let (never, rest) = line
            .strip_prefix('*')
            .map_or((false, line), |rest| (true, rest));
        let Some((word, model)) = rest.split_once('/') else {
            let word = single_word(rest).map_err(|_| ONE_WORD)?;
            return Ok(if never {
                Self::Never(word)
            } else {
                Self::Exact(word)
            });
        };
        if never {
            return Err("`*` rules out one word as written, so it takes no model word");
        }
        let word = single_word(word).map_err(|_| ONE_WORD)?;
        let model =
            single_word(model).map_err(|_| "the model word after `/` is not a single word")?;
        if model.contains('/') {
            return Err("a word has one model word");
        }
        Ok(Self::Like { word, model })
    }
}

impl LanguageWords {
    /// The language files of the workspace at `root`, and what could not be used in them.
    ///
    /// `packs` has the Hunspell dictionaries, whether or not they check anything: here
    /// they only say how a model word inflects.
    #[must_use]
    pub fn load(root: &Path, packs: &PackRegistry) -> (Self, Vec<WordListProblem>) {
        let mut words = Self::default();
        let mut problems = Vec::new();
        let Ok(folder) = std::fs::read_dir(root.join(".languagecheck")) else {
            return (words, problems);
        };
        let mut files: Vec<_> = folder.flatten().map(|entry| entry.path()).collect();
        files.sort_unstable();
        for path in files {
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            let Some(tag) = language_of(&name) else {
                continue;
            };
            if !is_language_tag(tag) {
                let why = format!(
                    "not read, because \"{tag}\" is not a language code such as `en` or `de`"
                );
                problems.push(WordListProblem::of_file(&path, why));
                continue;
            }
            match std::fs::read_to_string(&path) {
                Ok(content) => {
                    let before = words.listed.len();
                    words.read(&content, &path, tag, packs, &mut problems);
                    if leads_inside(&path, root) {
                        words.suggested.extend_from_slice(&words.listed[before..]);
                    }
                }
                Err(error) => problems.push(WordListProblem::of_file(
                    &path,
                    format!("cannot be read: {error}"),
                )),
            }
        }
        (words, problems)
    }

    /// Takes in `content`, the file `path` of the language `tag`.
    fn read(
        &mut self,
        content: &str,
        path: &Path,
        tag: &str,
        packs: &PackRegistry,
        problems: &mut Vec<WordListProblem>,
    ) {
        const BOTH: &str =
            "one line accepts this word and another rules it out with `*`; it is not accepted";
        let mut waiting = Vec::new();
        for (index, line) in composed(without_bom(content)).lines().enumerate() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let mut report = |problem: &str| {
                problems.push(WordListProblem::of_lines(path, vec![index + 1], problem));
            };
            match Entry::parse(line) {
                Err(problem) => report(problem),
                Ok(Entry::Never(word)) => {
                    if self.listed.iter().any(|listed| listed == word) {
                        report(BOTH);
                    }
                    self.never.insert(word.to_string());
                }
                Ok(Entry::Exact(word)) => {
                    if self.never.contains(word) {
                        report(BOTH);
                    }
                    self.accept(word);
                }
                Ok(Entry::Like { word, model }) => {
                    if self.never.contains(word) {
                        report(BOTH);
                    }
                    self.accept(word);
                    if !is_english(tag) {
                        waiting.push(Waiting {
                            line: index + 1,
                            pair: (word.to_string(), model.to_string()),
                        });
                        continue;
                    }
                    match english_forms_like(word, model) {
                        Ok(forms) => forms
                            .into_iter()
                            .for_each(|form| self.accepted.insert(form)),
                        Err(problem) => report(&format!("{problem}{AS_WRITTEN}")),
                    }
                }
            }
        }
        if !waiting.is_empty() {
            self.inflect(waiting, path, tag, packs, problems);
        }
    }

    /// Gives the words of `waiting` the forms their models have in the Hunspell
    /// dictionary of the language `tag`.
    fn inflect(
        &mut self,
        waiting: Vec<Waiting>,
        path: &Path,
        tag: &str,
        packs: &PackRegistry,
        problems: &mut Vec<WordListProblem>,
    ) {
        let (lines, pairs): (Vec<_>, Vec<_>) =
            waiting.into_iter().map(|w| (w.line, w.pair)).unzip();
        let started = std::time::Instant::now();
        let loaded = packs
            .resolve(tag)
            .and_then(|pack| Ok((WordsLike::new(&pack, &pairs)?, pack)));
        let ((words, idle), pack) = match loaded {
            Ok(loaded) => loaded,
            Err(error) => {
                problems.push(WordListProblem {
                    installable: error
                        .solved_by_installing(tag)
                        .map(|pack| pack.language.to_string()),
                    ..WordListProblem::of_lines(
                        path,
                        lines,
                        format!("{}{AS_WRITTEN}", no_dictionary(tag, &error)),
                    )
                });
                return;
            }
        };
        debug!(path = %path.display(), words = pairs.len(), took = ?started.elapsed(), "Loaded a dictionary for its inflections");
        // Every line is in doubt then, and a model that is not found is probably lost.
        if let Some(why) = words.cut_off() {
            let download = crate::packs::reinstallable(&pack.dic);
            let message = format!(
                "the \"{tag}\" dictionary {} is damaged: {why}; forms of this word may not be \
                 accepted{}",
                pack.dic.display(),
                download.map_or_else(String::new, |pack| format!("; {}", again(pack))),
            );
            problems.push(WordListProblem {
                installable: download.map(|pack| pack.language.to_string()),
                ..WordListProblem::of_lines(path, lines, message)
            });
        } else {
            let mut report = |index: usize, why: String| {
                let why = format!("{why}{AS_WRITTEN}");
                problems.push(WordListProblem::of_lines(path, vec![lines[index]], why));
            };
            for index in idle.unknown {
                report(
                    index,
                    format!(
                        "the model word is no entry of the \"{tag}\" dictionary; use one in its \
                         base form"
                    ),
                );
            }
            for index in idle.formless {
                report(
                    index,
                    format!("the model word has no other forms in the \"{tag}\" dictionary"),
                );
            }
        }
        self.like.push((tag.to_string(), Arc::new(words)));
    }

    fn accept(&mut self, word: &str) {
        self.listed.push(word.to_string());
        self.accepted.insert(word.to_string());
    }

    /// Whether a line accepts `word`, written as it is.
    #[must_use]
    pub fn accepts(&self, word: &str) -> bool {
        self.accepted.contains(word) || self.like.iter().any(|(_, words)| words.accepts(word))
    }

    /// Whether a line rules `word` out.
    #[must_use]
    pub fn refuses(&self, word: &str) -> bool {
        self.never.contains(word)
    }

    /// The words listed to be accepted, without their forms.
    #[must_use]
    pub fn listed(&self) -> &[String] {
        &self.listed
    }

    /// The listed words that may be offered for a misspelling.
    #[must_use]
    pub fn suggested(&self) -> &[String] {
        &self.suggested
    }
}

/// The forms of `word` when it inflects like `model` in English.
fn english_forms_like(word: &str, model: &str) -> Result<Vec<String>, &'static str> {
    match analogy::forms_like(word, model) {
        None => Err("the model word is not in the English word list"),
        Some(forms) if forms.is_empty() => Err("the model word has no other forms"),
        Some(forms) => Ok(forms),
    }
}

/// Why there is no dictionary to look a model word up in, and what to do about it.
fn no_dictionary(tag: &str, error: &PackError) -> String {
    let PackError::NotFound { absent, closed, .. } = error else {
        let remedy = error
            .solved_by_installing(tag)
            .map_or_else(String::new, |pack| format!("; {}", again(pack)));
        return format!(
            "a model word needs the \"{tag}\" dictionary, which is not usable: {error}{remedy}"
        );
    };
    // Before what to install: a dictionary that is there under another name is the
    // likelier reason, and installing a second one would leave the config wrong.
    let absent = if absent.is_empty() {
        String::new()
    } else {
        let folders: Vec<String> = absent.iter().map(|dir| dir.display().to_string()).collect();
        format!(
            "engines.hunspell.search_paths names what is not a folder: {}; correct that, or ",
            folders.join(", ")
        )
    };
    let closed: String = closed.iter().fold(String::new(), |said, (folder, why)| {
        said + &format!(
            "the folder {} cannot be read: {why}; correct that, or ",
            folder.display()
        )
    });
    let remedy = if catalogue::find(tag).is_some() {
        format!(
            "install it with `language-check packs install {}`",
            primary_subtag(tag)
        )
    } else {
        "install one, or name it under engines.hunspell.dictionary_paths".to_string()
    };
    format!("a model word needs a Hunspell dictionary for \"{tag}\"; {absent}{closed}{remedy}")
}

/// How to replace a damaged dictionary.
fn again(pack: &CataloguePack) -> String {
    format!(
        "install it again with `language-check packs install {}`",
        pack.language
    )
}

/// The languages the workspace at `root` has a word list for.
#[must_use]
pub fn languages_of(root: &Path) -> Vec<String> {
    let folder = std::fs::read_dir(root.join(".languagecheck"));
    let mut languages: Vec<String> = folder
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| language_of(&entry.file_name().to_string_lossy()).map(String::from))
        .collect();
    languages.sort_unstable();
    languages
}

/// The language a file name of `.languagecheck` is for: `de` in `dictionary.de.txt`.
pub(crate) fn language_of(name: &str) -> Option<&str> {
    name.strip_prefix("dictionary.")?.strip_suffix(".txt")
}

/// Whether `tag` reads like `de` or `de-AT`, and not like the `old` of a copy.
fn is_language_tag(tag: &str) -> bool {
    tag.split(['-', '_'])
        .all(|part| !part.is_empty() && part.chars().all(|c| c.is_ascii_alphanumeric()))
        && matches!(primary_subtag(tag).len(), 2 | 3)
        && !matches!(primary_subtag(tag), "old" | "bak" | "tmp" | "new")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Not the machine's own, which would decide what the tests see.
    fn no_packs() -> PackRegistry {
        PackRegistry::new().with_only_search_paths(Vec::new())
    }

    fn read(tag: &str, content: &str) -> (LanguageWords, Vec<String>) {
        let (words, problems) = read_with(&no_packs(), tag, content);
        (words, problems.iter().map(ToString::to_string).collect())
    }

    fn read_with(
        packs: &PackRegistry,
        tag: &str,
        content: &str,
    ) -> (LanguageWords, Vec<WordListProblem>) {
        let mut words = LanguageWords::default();
        let mut problems = Vec::new();
        let name = format!("dictionary.{tag}.txt");
        words.read(content, Path::new(&name), tag, packs, &mut problems);
        (words, problems)
    }

    #[test]
    fn a_plain_line_is_the_word_as_written_and_no_other_form() {
        let (words, problems) = read("en", "# mine\n\nQuux\nblorp\n");
        assert!(problems.is_empty(), "{problems:?}");
        for accepted in ["Quux", "QUUX", "blorp", "Blorp", "BLORP"] {
            assert!(words.accepts(accepted), "{accepted}");
        }
        for unknown in ["quux", "QuuX", "Quuxs", "blorps", "bLorp"] {
            assert!(!words.accepts(unknown), "{unknown}");
        }
        assert_eq!(words.listed(), ["Quux", "blorp"]);
    }

    #[test]
    fn a_model_word_brings_its_forms() {
        let (words, problems) = read("en-US", "blorpfer/refer\nKubernetix/box\n");
        assert!(problems.is_empty(), "{problems:?}");
        for accepted in [
            "blorpfer",
            "blorpferred",
            "Blorpferring",
            "blorpfers",
            "Kubernetixes",
        ] {
            assert!(words.accepts(accepted), "{accepted}");
        }
        for unknown in ["blorpfered", "blorpfering", "kubernetixes", "Kubernetixs"] {
            assert!(!words.accepts(unknown), "{unknown}");
        }
    }

    #[test]
    fn a_starred_line_rules_a_word_out() {
        let (words, problems) = read("en", "*quuxs\n");
        assert!(problems.is_empty(), "{problems:?}");
        assert!(words.refuses("quuxs") && words.refuses("Quuxs"));
        assert!(!words.refuses("quux"));
        assert!(words.listed().is_empty());
    }

    #[test]
    fn a_word_both_accepted_and_ruled_out_is_reported() {
        for content in ["quux\n*quux\n", "*quux\nquux\n", "*quux\nquux/box\n"] {
            let (_, problems) = read("en", content);
            assert_eq!(problems.len(), 1, "{content}: {problems:?}");
            assert!(problems[0].contains(":2: one line accepts"), "{problems:?}");
        }
        // The way to take one form out of those a model word brings.
        let (words, problems) = read("en", "*quuxes\nquux/box\n");
        assert!(
            problems.is_empty() && words.refuses("quuxes"),
            "{problems:?}"
        );
        let (_, problems) = read("en", "quux/box\n*quuxes\n");
        assert!(problems.is_empty(), "{problems:?}");
    }

    #[test]
    fn a_line_that_cannot_work_is_reported_by_its_place() {
        for (line, problem) in [
            ("two words", "not a single word"),
            ("*", "not a single word"),
            ("/refer", "not a single word"),
            ("blorpfer/", "the model word after `/` is not a single word"),
            (
                "blorpfer/to refer",
                "the model word after `/` is not a single word",
            ),
            ("blorpfer/refer/walk", "one model word"),
            ("*blorpfer/refer", "takes no model word"),
            ("blorpfer/zorbqux", "not in the English word list"),
            ("blorpfer/the", "has no other forms"),
        ] {
            let (_, problems) = read("en", &format!("Quux\n{line}\n"));
            assert_eq!(problems.len(), 1, "{line}: {problems:?}");
            assert!(
                problems[0].starts_with("dictionary.en.txt:2: "),
                "{problems:?}"
            );
            assert!(problems[0].contains(problem), "{line}: {problems:?}");
            assert!(!problems[0].contains("blorpfer"), "{problems:?}");
        }
    }

    #[test]
    fn without_its_dictionary_a_model_word_says_what_to_install() {
        for (tag, remedy) in [
            ("de", "`language-check packs install de`"),
            ("de-AT", "`language-check packs install de`"),
            ("la", "engines.hunspell.dictionary_paths"),
        ] {
            let (words, problems) = read(tag, "Quux\nZorbhaus/Haus\nZorbtag/Tag\n");
            assert_eq!(problems.len(), 1, "{problems:?}");
            assert!(problems[0].starts_with(&format!("dictionary.{tag}.txt:2: ")));
            assert!(problems[0].contains(remedy), "{problems:?}");
            assert!(problems[0].ends_with("in the file: 2)"), "{problems:?}");
            assert!(words.accepts("Quux") && words.accepts("Zorbhaus"));
            assert!(!words.accepts("zorbhaus"));
        }
        // Nothing is looked for when no line needs it.
        assert!(read("la", "Quux\n*Quuxa\n").1.is_empty());
    }

    #[test]
    fn a_missing_dictionary_is_told_for_every_line_that_needs_it() {
        let content = "Quux\nZorbhaus/Haus\n\nZorbtag/Tag\n";
        let (_, problems) = read_with(&no_packs(), "de-AT", content);
        assert_eq!(problems[0].lines, [2, 4]);
        assert_eq!(problems[0].installable.as_deref(), Some("de"));
        // No download is published for it.
        assert_eq!(read_with(&no_packs(), "la", "a/b\n").1[0].installable, None);
    }

    #[test]
    fn a_folder_that_is_missing_is_named_before_what_to_install() {
        let packs = no_packs().with_search_paths(["/nonexistent/packs"]);
        let (_, problems) = read_with(&packs, "de", "Zorbhaus/Haus\n");
        let message = &problems[0].message;
        let folder = message.find("not a folder: /nonexistent/packs; correct that, or install");
        assert!(
            folder.is_some() && message.contains("packs install de"),
            "{message}"
        );
    }

    #[test]
    fn a_named_folder_without_the_language_is_what_to_correct() {
        let dir = tempfile::tempdir().unwrap();
        let packs = no_packs().with_override("de", dir.path());
        let (_, problems) = read_with(&packs, "de", "Zorbhaus/Haus\n");
        assert_eq!(problems[0].installable, None);
        assert!(
            problems[0].message.contains("dictionary_paths"),
            "{problems:?}"
        );
        assert!(!problems[0].message.contains("install"), "{problems:?}");
    }

    #[test]
    fn a_damaged_dictionary_is_told_on_every_line_that_needs_it() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("de_DE.aff"), "SET UTF-8\n").unwrap();
        std::fs::write(dir.path().join("de_DE.dic"), "100\nHaus\n").unwrap();
        let packs = PackRegistry::new().with_only_search_paths(vec![dir.path().to_path_buf()]);
        let (_, problems) = read_with(&packs, "de", "Zorbhaus/Haus\nZorbtag/Tag\n");
        assert_eq!(problems.len(), 1, "{problems:?}");
        assert_eq!(problems[0].lines, [1, 2]);
        assert!(problems[0].message.contains("states 100 entries and has 1"));
        // Installing puts one in another folder, and this one is found first.
        assert_eq!(problems[0].installable, None);
    }

    #[test]
    fn only_files_named_for_a_language_are_read() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join(".languagecheck");
        std::fs::create_dir(&folder).unwrap();
        for (name, word) in [
            ("dictionary.txt", "plain"),
            ("dictionary.en.txt", "english"),
            ("dictionary.de-AT.txt", "austrian"),
            ("dictionary.old.txt", "copy"),
            ("dictionary.backup.txt", "backup"),
            ("site-dictionary.txt", "site"),
        ] {
            std::fs::write(folder.join(name), word).unwrap();
        }
        let (words, problems) = LanguageWords::load(dir.path(), &no_packs());
        assert_eq!(words.listed(), ["austrian", "english"]);
        assert_eq!(problems.len(), 2, "{problems:?}");
        assert!(
            problems[0]
                .to_string()
                .contains("\"backup\" is not a language code")
        );
    }

    #[test]
    fn a_workspace_without_a_folder_has_no_such_words() {
        let dir = tempfile::tempdir().unwrap();
        let (words, problems) = LanguageWords::load(dir.path(), &no_packs());
        assert!(words.listed().is_empty() && problems.is_empty());
    }
}
