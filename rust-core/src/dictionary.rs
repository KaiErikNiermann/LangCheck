use anyhow::Result;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use tracing::{debug, warn};

use crate::config::{AddTarget, AddTargetName, Config, DictionaryConfig};
use crate::fs_util::leads_inside;
use crate::language_words::LanguageWords;
use crate::language_words::language_of;
use crate::morphology::inflection::{self, Origin};
use crate::morphology::{self, HYPHENS};
use crate::near_words::NearWords;
use crate::packs::PackRegistry;
use crate::packs::forms::pick_forms;
use crate::site_dictionary::SiteWords;
use crate::text_util::{composed, without_bom};
use crate::word_list_problem::WordListProblem;

/// An apostrophe as it stands in a word, `d'Quaz`, typed or typeset.
pub(crate) const APOSTROPHES: [char; 2] = ['\'', '\u{2019}'];

/// The user's own list, in the workspace.
const OWN_LIST: &str = ".languagecheck/dictionary.txt";

/// Manages custom dictionaries for the language checker.
/// Words in the dictionary are excluded from spelling diagnostics.
///
/// Internally, user-added words and bundled words are kept in separate sets.
/// Only user words are persisted to `dictionary.txt`.
#[derive(Clone)]
pub struct Dictionary {
    user_words: HashSet<String>,
    bundled_words: HashSet<String>,
    /// The words of the wordlists the config names.
    listed_words: HashSet<String>,
    /// Regular inflections generated from the other two sets by
    /// [`crate::morphology::inflection`].
    ///
    /// Third set rather than folded into `user_words`, so that no derived form can
    /// ever reach the file that records what the user actually typed.
    derived_words: HashSet<String>,
    /// The site's own dictionary (`crate::site_dictionary`), lowercased, and its
    /// inflections: apart from the rest so it can be swapped whole when the site
    /// sends a new list, and left out whole when the config says so.
    site_words: HashSet<String>,
    site_derived: HashSet<String>,
    /// The words of the files named for a language (`crate::language_words`).
    language_words: LanguageWords,
    /// How the user's own and listed words were typed, and the site's: the
    /// lower-cased word to its spelling, for those that have capitals.
    typed: HashMap<String, String>,
    site_typed: HashMap<String, String>,
    /// The words [`Self::near`] searches, built on the first search and
    /// dropped whenever they change.
    near: OnceLock<NearWords>,
    /// Which of the user's own words and the site's are accepted (`dictionaries.site`).
    use_own: bool,
    use_site: bool,
    /// Whether an accepted word brings its inflections, now and when one is added.
    inflect: bool,
    /// What was wrong with the list read last, until the loader takes it.
    problem: Option<WordListProblem>,
    own_list: OwnList,
}

/// Where the user's own list is.
#[derive(Debug, Clone, PartialEq, Eq)]
enum OwnList {
    /// There is no workspace: an added word is kept for the session.
    Nowhere,
    /// In the workspace at this root.
    Inside(PathBuf),
    /// Linked to a file outside the workspace. A repository can link it to a
    /// private file of the user's, so what is read from there is accepted, and
    /// neither suggested nor written anywhere.
    Outside,
}

/// Where [`Dictionary::add_as_configured`] put a word.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Added {
    /// In the workspace's `dictionary.txt`.
    Own,
    /// In the wordlist at this path.
    Wordlist(String),
    /// Nowhere yet: accepted from now on, but only the page of the site named
    /// here can write to the site's dictionary.
    OnSite(String),
}

/// Why [`Dictionary::add_as_configured`] did not put a word anywhere.
#[derive(Debug, thiserror::Error)]
pub enum AddError {
    /// The config rules it out. A sentence for the person who asked.
    #[error("{0}")]
    Refused(&'static str),
    #[error("Failed to add word to {target}: {source}")]
    Failed {
        target: String,
        source: anyhow::Error,
    },
}

impl Default for Dictionary {
    fn default() -> Self {
        Self::new()
    }
}

impl Dictionary {
    #[must_use]
    pub fn new() -> Self {
        Self {
            user_words: HashSet::new(),
            bundled_words: HashSet::new(),
            listed_words: HashSet::new(),
            derived_words: HashSet::new(),
            site_words: HashSet::new(),
            site_derived: HashSet::new(),
            language_words: LanguageWords::default(),
            typed: HashMap::new(),
            site_typed: HashMap::new(),
            near: OnceLock::new(),
            use_own: true,
            use_site: true,
            inflect: true,
            problem: None,
            own_list: OwnList::Nowhere,
        }
    }

    /// The dictionary `config` describes for the workspace at `root`.
    ///
    /// The one way the command line, the servers and the editors build it, so
    /// they accept the same words: the steps that read files are private to keep it so. `dictionaries` is passed apart from the rest
    /// because an editor adds its own settings to it. The second value says
    /// what could not be used, for the caller to report its own way.
    ///
    /// # Errors
    ///
    /// When the workspace's own word list cannot be read: going on without it
    /// would report every word in it.
    pub fn for_workspace(
        root: &Path,
        config: &Config,
        dictionaries: &DictionaryConfig,
    ) -> Result<(Self, Vec<WordListProblem>)> {
        let mut dict = Self::load(root)?;
        let mut problems = Vec::from_iter(dict.problem.take());
        dict.inflect = inflects(config);
        dict.set_site_mode(dictionaries.site);
        if dictionaries.bundled {
            dict.load_bundled_except(&dictionaries.disabled);
        }
        // The wordlist "Add to dictionary" writes to is read too, whether or
        // not `paths` lists it. It may not have been created yet.
        let added_to = dictionaries.add_to.path().filter(|path| {
            !dictionaries.paths.iter().any(|p| p == path) && root.join(path).exists()
        });
        for path in dictionaries
            .paths
            .iter()
            .map(String::as_str)
            .chain(added_to)
        {
            if let Err(e) = dict.load_wordlist_file(Path::new(path), root) {
                problems.push(WordListProblem::without_file(e.to_string()));
            }
            problems.extend(dict.problem.take());
        }
        let packs = PackRegistry::for_hunspell(&config.engines.hunspell);
        let (language_words, unusable) = LanguageWords::load(root, &packs);
        dict.language_words = language_words;
        problems.extend(unusable);
        if let Some(site) = SiteWords::load(root) {
            dict.set_site_words(&site.words);
        }
        dict.derive_inflections();
        debug!(
            words = dict.len(),
            site_words = dict.site_len(),
            derived = dict.derived_len(),
            "Dictionary loaded"
        );
        Ok((dict, problems))
    }

    /// Adds `word` where `add_to` says, and accepts it from now on.
    ///
    /// A refusal changes nothing. After [`AddError::Failed`] the word may still
    /// be accepted for this session.
    ///
    /// # Errors
    ///
    /// [`AddError::Refused`] when the config rules it out, [`AddError::Failed`]
    /// when the word is not one word or could not be written.
    pub fn add_as_configured(
        &mut self,
        word: &str,
        add_to: &AddTarget,
        root: Option<&Path>,
    ) -> Result<Added, AddError> {
        if self.refuses(word) {
            return Err(AddError::Refused(
                "A line with `*` in a dictionary file of this workspace (.languagecheck/dictionary.<language>.txt) rules this word out. Remove that line first.",
            ));
        }
        match add_to {
            AddTarget::Path(path) => {
                let root = root.ok_or(AddError::Refused("No workspace yet to add the word to."))?;
                self.add_to_wordlist(Path::new(path), root, word)
                    .map(|()| Added::Wordlist(path.clone()))
                    .map_err(|source| AddError::Failed {
                        target: path.clone(),
                        source,
                    })
            }
            AddTarget::Named(AddTargetName::Site) => {
                if !self.use_site {
                    return Err(AddError::Refused(
                        "Words are added to the site's dictionary (dictionaries.add_to: site), which this workspace leaves out (dictionaries.site: ignore). Set dictionaries.site to merge or only.",
                    ));
                }
                let site = root.and_then(SiteWords::load).ok_or(AddError::Refused(
                    "There is no site dictionary to add to here (dictionaries.add_to: site): that works in the browser extension, on Overleaf and Typst.",
                ))?;
                self.add_site_word(word);
                Ok(Added::OnSite(site.source))
            }
            AddTarget::Named(AddTargetName::Languagecheck) => {
                if !self.use_own {
                    return Err(AddError::Refused(
                        "This workspace uses the site's dictionary only (dictionaries.site: only). Set dictionaries.add_to to site to add words there.",
                    ));
                }
                if self.own_list == OwnList::Outside {
                    return Err(AddError::Refused(
                        "This workspace's .languagecheck/dictionary.txt is a link to a file outside the workspace, so no word is added to it. Put a file in its place, or set dictionaries.add_to to a wordlist of the workspace.",
                    ));
                }
                self.add_word(word)
                    .map(|()| Added::Own)
                    .map_err(|source| AddError::Failed {
                        target: "dictionary".into(),
                        source,
                    })
            }
        }
    }

    /// Which dictionaries are accepted, as `dictionaries.site` says. Set before
    /// [`Self::derive_inflections`], which leaves out the words this turns off.
    fn set_site_mode(&mut self, mode: crate::config::SiteDictionaryMode) {
        self.use_own = mode.uses_own();
        self.use_site = mode.uses_site();
        self.near.take();
    }

    /// Replaces the site's words.
    pub fn set_site_words(&mut self, words: &[String]) {
        let words: Vec<_> = words.iter().map(|word| composed(word)).collect();
        self.site_words = words.iter().map(|w| w.to_lowercase()).collect();
        self.site_typed.clear();
        for word in &words {
            note_spelling(&mut self.site_typed, word);
        }
        self.near.take();
        self.site_derived = self.forms_of(&self.site_words, Origin::Chosen);
    }

    /// Accepts one more of the site's words until the site's next list
    /// replaces them all: the word a user just asked to add to the site's
    /// dictionary, applied before the site has it.
    fn add_site_word(&mut self, word: &str) {
        let word = &*composed(word);
        let lower = word.to_lowercase();
        let forms = self.forms_of([&lower], Origin::Chosen);
        self.site_derived.extend(forms);
        self.site_words.insert(lower);
        note_spelling(&mut self.site_typed, word);
        self.near.take();
    }

    /// The forms accepted along with `words`: none when inflecting is off.
    ///
    /// A failed expansion costs the forms, never the words, so it is reported
    /// and stepped over.
    fn forms_of<'a>(
        &self,
        words: impl IntoIterator<Item = &'a String>,
        origin: Origin,
    ) -> HashSet<String> {
        if !self.inflect {
            return HashSet::new();
        }
        inflection::expand(words.into_iter().map(String::as_str), origin).unwrap_or_else(|error| {
            warn!(%error, "Could not inflect dictionary words; exact matching only");
            HashSet::new()
        })
    }

    /// How many of the site's words are loaded (accepted or not).
    #[must_use]
    pub fn site_len(&self) -> usize {
        self.site_words.len()
    }

    /// Load dictionaries from a workspace root.
    /// Reads from .languagecheck/dictionary.txt (one word per line).
    fn load(workspace_root: &Path) -> Result<Self> {
        let mut dict = Self::new();
        let dict_path = workspace_root.join(OWN_LIST);
        dict.own_list = OwnList::Inside(workspace_root.to_path_buf());

        if dict_path.exists() {
            if !leads_inside(&dict_path, workspace_root) {
                dict.own_list = OwnList::Outside;
            }
            let content = std::fs::read_to_string(&dict_path)?;
            dict.problem = parse_wordlist_into(
                &content,
                &dict_path,
                &mut dict.user_words,
                Some(&mut dict.typed),
            );
        }

        Ok(dict)
    }

    /// Load the bundled dictionaries that ship with the extension.
    /// These contain domain-specific technical terms from open-source wordlists.
    /// Bundled words are kept separate and never persisted to the user's dictionary file.
    pub fn load_bundled(&mut self) {
        self.load_bundled_except(&[]);
    }

    /// Load every bundled dictionary whose name is not listed in `disabled`.
    ///
    /// Names match those in `bundled::ALL` and the section headings of
    /// `dictionaries/THIRD_PARTY_NOTICES.md`, case-insensitively. An unrecognised
    /// name is warned about rather than rejected: a config that silently does
    /// nothing is harder to diagnose than one that says so.
    fn load_bundled_except(&mut self, disabled: &[String]) {
        for name in disabled {
            if !bundled::ALL
                .iter()
                .any(|(known, _)| known.eq_ignore_ascii_case(name))
            {
                warn!(
                    name,
                    known = ?bundled::NAMES,
                    "Unknown bundled dictionary in dictionaries.disabled; ignoring"
                );
            }
        }

        for (name, words_str) in bundled::ALL {
            if disabled.iter().any(|d| d.eq_ignore_ascii_case(name)) {
                debug!(name, "Skipping bundled dictionary");
                continue;
            }
            // The lists' own tests keep every line one word.
            let _ = parse_wordlist_into(words_str, Path::new(name), &mut self.bundled_words, None);
        }
    }

    /// Load additional words from a file path. The file is expected to contain
    /// one word per line; lines starting with `#` and blank lines are skipped.
    ///
    /// Paths are resolved relative to `base` if they are not absolute.
    fn load_wordlist_file(&mut self, path: &Path, base: &Path) -> Result<()> {
        let resolved = Self::wordlist_path(path, base)?;
        let content = std::fs::read_to_string(&resolved)
            .map_err(|e| anyhow::anyhow!("Cannot read wordlist {}: {e}", resolved.display()))?;
        self.problem = parse_wordlist_into(
            &content,
            &resolved,
            &mut self.listed_words,
            Some(&mut self.typed),
        );
        self.near.take();
        Ok(())
    }

    /// Adds `word` to the wordlist file at `path`, creating it when it is not
    /// there yet, and accepts it at once with its inflections.
    ///
    /// Stricter than reading ([`Self::load_wordlist_file`], which also takes
    /// the user's config directories): a word can come from a web page, so it
    /// is written only to a file inside the workspace, and only when it is one
    /// plain token. A config naming `~/.config/fish/config.fish` would
    /// otherwise have a page's `$(...)` appended to a shell's startup file.
    /// Symlinks are followed only to check where they lead: a directory or a
    /// file linked out of the workspace is refused, and a new file is created
    /// without following anything already at its path.
    pub fn add_to_wordlist(&mut self, path: &Path, base: &Path, word: &str) -> Result<()> {
        let word = &*composed(single_word(word)?);
        let resolved = Self::writable_wordlist(path, base)?;
        append_word(&resolved, std::fs::read_to_string(&resolved)?, word)?;
        let lower = word.to_lowercase();
        let forms = self.forms_of([&lower], Origin::Chosen);
        self.derived_words.extend(forms);
        self.listed_words.insert(lower);
        note_spelling(&mut self.typed, word);
        self.near.take();
        Ok(())
    }

    /// The real path of the wordlist at `path`, created empty when missing,
    /// inside the workspace `base` or refused.
    fn writable_wordlist(path: &Path, base: &Path) -> Result<PathBuf> {
        use std::path::Component;
        let root = base.canonicalize()?;
        let outside =
            || anyhow::anyhow!("Wordlist path {} is outside the workspace", path.display());
        // Lexically first: no climbing out, and an absolute path only into the workspace.
        anyhow::ensure!(
            !path.components().any(|c| c == Component::ParentDir),
            outside()
        );
        let target = if path.is_absolute() {
            path.to_path_buf()
        } else {
            root.join(path)
        };
        anyhow::ensure!(target.starts_with(&root), outside());
        // Before any directory is created, and again below once links are resolved.
        refuse_repository_internals(target.strip_prefix(&root)?)?;
        let name = target.file_name().ok_or_else(outside)?.to_owned();
        let parent = target.parent().ok_or_else(outside)?;
        // The nearest directory that exists must really be inside (a link
        // there would carry the new ones elsewhere); then create the rest.
        let existing = parent
            .ancestors()
            .find(|a| a.exists())
            .ok_or_else(outside)?;
        anyhow::ensure!(existing.canonicalize()?.starts_with(&root), outside());
        std::fs::create_dir_all(parent)?;
        let real_parent = parent.canonicalize()?;
        anyhow::ensure!(real_parent.starts_with(&root), outside());
        let file = real_parent.join(name);
        // create_new refuses anything already at the path, a dangling link
        // included, so a missing file is never created through one.
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&file)
        {
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e.into()),
        }
        let real = file.canonicalize().map_err(|_| outside())?;
        anyhow::ensure!(real.starts_with(&root) && real.is_file(), outside());
        refuse_repository_internals(real.strip_prefix(&root)?)?;
        Ok(real)
    }

    /// Where a wordlist path names, refused outside the workspace and the
    /// user's config directories.
    pub(crate) fn wordlist_path(path: &Path, base: &Path) -> Result<PathBuf> {
        let resolved = if path.is_absolute() {
            path.to_path_buf()
        } else {
            base.join(path)
        };

        let resolved = resolved.canonicalize().map_err(|e| {
            anyhow::anyhow!("Cannot resolve wordlist path {}: {e}", resolved.display())
        })?;

        // Security: refuse to read files outside the workspace or common config dirs.
        // Canonicalize base too — on macOS /var → /private/var, on Windows UNC prefixes differ.
        let canonical_base = base.canonicalize().unwrap_or_else(|_| base.to_path_buf());
        if !resolved.starts_with(&canonical_base)
            && !resolved.starts_with(dirs::config_dir().unwrap_or_default())
            && !resolved.starts_with(dirs::home_dir().unwrap_or_default().join(".config"))
        {
            anyhow::bail!(
                "Wordlist path {} is outside the workspace and known config directories",
                resolved.display()
            );
        }
        Ok(resolved)
    }

    /// Add a word to the user dictionary and persist to disk.
    ///
    /// The word's inflections are accepted at the same time, so adding `functor` also
    /// accepts `functors` — that is the whole point of the feature, and a user who has
    /// to add both has not been helped. Only the word itself is written to disk.
    ///
    /// # Errors
    ///
    /// When `word` is not a single word, which could never match, or the file cannot
    /// be written.
    pub fn add_word(&mut self, word: &str) -> Result<()> {
        let word = &*composed(single_word(word)?);
        let lower = word.to_lowercase();
        if self.user_words.insert(lower.clone()) {
            let forms = self.forms_of([&lower], Origin::Chosen);
            self.derived_words.extend(forms);
            note_spelling(&mut self.typed, word);
            self.near.take();
            self.persist(word)?;
        }
        Ok(())
    }

    /// Generate the inflections of every word loaded so far, unless inflecting is off.
    ///
    /// Call once, after every wordlist is in place: the expansion is a snapshot, and
    /// words added later are inflected by [`Self::add_word`] instead.
    pub fn derive_inflections(&mut self) {
        let own = self.user_words.iter().filter(|_| self.use_own);
        let mut derived = self.forms_of(own.chain(&self.listed_words), Origin::Chosen);
        derived.extend(self.forms_of(&self.bundled_words, Origin::Bundled));
        self.derived_words = derived;
    }

    /// Check if a word is in the dictionary (case-insensitive).
    /// Checks both user words and bundled/external wordlists.
    ///
    /// A hyphenated compound also matches when every one of its parts is known
    /// on its own, so `Chern-Simons` resolves from `chern` and `simons`. The
    /// word handed to us is whatever span the engine reported, and the engines
    /// disagree about whether a compound is one token or two — matching both
    /// shapes here is the only place that can be correct for either.
    ///
    /// The possessive of a known word is known too: some engines report `LangCheck's`
    /// as one word, others split it.
    #[must_use]
    pub fn contains(&self, word: &str) -> bool {
        let word = &*composed(word);
        let known = |word: &str| self.is_known(word) || self.is_known_compound(word);
        !self.refuses(word)
            && (known(word)
                || ["'s", "\u{2019}s", "'S", "\u{2019}S"]
                    .iter()
                    .find_map(|ending| word.strip_suffix(ending))
                    .is_some_and(known))
    }

    /// The first `max` forms that `line` of the word list `file` brings, and whether
    /// there are more. Every one of them is accepted.
    ///
    /// A list of a language brings the forms of its model words. Any other one brings
    /// the English forms of its words, where [`Self::contains`] accepts those.
    #[must_use]
    pub fn word_forms(&self, file: &Path, line: &str, max: usize) -> (Vec<String>, bool) {
        let accepted = |form: &str| self.contains(form);
        let in_folder = file
            .parent()
            .and_then(Path::file_name)
            .is_some_and(|folder| folder == ".languagecheck");
        let name = file.file_name().unwrap_or_default().to_string_lossy();
        if let Some(tag) = language_of(&name).filter(|_| in_folder) {
            return self.language_words.forms(tag, line, max, accepted);
        }
        let line = composed(line.trim());
        let Ok(word) = single_word(&line) else {
            return (Vec::new(), false);
        };
        let lower = word.to_lowercase();
        let loaded = (self.use_own && self.user_words.contains(&lower))
            || self.listed_words.contains(&lower);
        if !loaded {
            return (Vec::new(), false);
        }
        let forms = self
            .forms_of([&lower], Origin::Chosen)
            .into_iter()
            .map(|form| capitalized_as(&form, word));
        pick_forms(word, forms, max, accepted)
    }

    /// Whether the user ruled `word` out, so that no list or guess may accept it.
    #[must_use]
    pub fn refuses(&self, word: &str) -> bool {
        self.use_own && self.language_words.refuses(&composed(word))
    }

    /// Whether the word at `start..end` of `text` is part of an entry with a hyphen or an
    /// apostrophe in it.
    ///
    /// Engines that split there report the `blorv` of `quasi-blorv`, or the `Quaz` of
    /// `d'Quaz`, which an entry for the whole does not match. Only that entry counts:
    /// `blorv` alone, or in another compound, is still unknown.
    #[must_use]
    pub fn contains_around(&self, text: &str, start: usize, end: usize) -> bool {
        let joins = |c: char| HYPHENS.contains(&c) || APOSTROPHES.contains(&c);
        widened(text, start, end, joins).is_some_and(|whole| {
            let whole = composed(&text[whole]);
            let whole = whole.trim_matches(APOSTROPHES).replace(HYPHENS, "-");
            whole.len() > end - start
                && whole.contains(|c: char| c == '-' || APOSTROPHES.contains(&c))
                && (self.is_known(&whole)
                    || self.is_known(&whole.replace(APOSTROPHES, "'"))
                    || self.is_known(&whole.replace(APOSTROPHES, "\u{2019}")))
        })
    }

    /// What the word at `start..end` of `text` should be, when it is one part of a compound
    /// that is a slip of one of the user's: `Fizz` for the `Fiz` of `Zorblat-Fiz`.
    ///
    /// `None` when no listed compound is near. An empty list when the slip is in another
    /// part: this one is written as listed.
    #[must_use]
    pub fn near_in_compound(&self, text: &str, start: usize, end: usize) -> Option<Vec<String>> {
        let whole = widened(text, start, end, |c| HYPHENS.contains(&c))?;
        let before = text[whole.start..start].matches(HYPHENS).count();
        let compound = composed(&text[whole]).replace(HYPHENS, "-");
        let parts = compound.split('-').count();
        let part = composed(&text[start..end]);
        if parts < 2 || compound.split('-').nth(before) != Some(&*part) {
            return None;
        }
        let near: Vec<String> = self
            .near(&compound)
            .iter()
            .filter(|own| own.split(HYPHENS).count() == parts)
            .filter_map(|own| own.split(HYPHENS).nth(before).map(str::to_string))
            .collect();
        if near.first()? == &*part {
            return Some(Vec::new());
        }
        let mut offered = Vec::new();
        for own in near {
            if own != part && !offered.contains(&own) {
                offered.push(own);
            }
        }
        Some(offered)
    }

    /// The words of the user's own lists, their wordlists and the site's
    /// dictionary that are close to `word`, closest first, as they were typed.
    #[must_use]
    pub fn near(&self, word: &str) -> Vec<String> {
        let index = self.near.get_or_init(|| {
            // First, since their capitals are the ones that count.
            let by_language = self.language_words.suggested().iter();
            let own = self
                .user_words
                .iter()
                .filter(|_| self.own_list != OwnList::Outside);
            let site = self.site_words.iter().filter(|_| self.use_site);
            NearWords::new(
                by_language
                    .chain(own.map(|w| spelled(&self.typed, w)))
                    .filter(|_| self.use_own)
                    .chain(self.listed_words.iter().map(|w| spelled(&self.typed, w)))
                    .chain(site.map(|w| spelled(&self.site_typed, w)))
                    .filter(|word| !self.refuses(word))
                    .map(String::as_str),
            )
        });
        index.closest(&composed(word))
    }

    /// Look a single token up in every list. Only the files named for a language
    /// mind its capitals.
    fn is_known(&self, word: &str) -> bool {
        if self.refuses(word) {
            return false;
        }
        let lower = &word.to_lowercase();
        (self.use_own && (self.language_words.accepts(word) || self.user_words.contains(lower)))
            || self.bundled_words.contains(lower)
            || self.listed_words.contains(lower)
            || self.derived_words.contains(lower)
            || (self.use_site
                && (self.site_words.contains(lower) || self.site_derived.contains(lower)))
    }

    /// Whether `word` is a hyphenated compound whose every part is known.
    ///
    /// A present hyphen always yields at least two parts, so the only shapes to
    /// reject are the ones with an empty part — a bare `-`, a trailing `chern-`,
    /// or a doubled `--` — which would otherwise decide "every part is known"
    /// over a single token, or over nothing at all.
    fn is_known_compound(&self, word: &str) -> bool {
        word.contains(HYPHENS)
            && word
                .split(HYPHENS)
                .all(|part| !part.is_empty() && self.is_known(part))
    }

    /// Return every word accepted (user, bundled, site, as the config allows), excluding derived forms.
    pub fn words(&self) -> impl Iterator<Item = &String> {
        self.user_words
            .iter()
            .chain(self.language_words.listed())
            .filter(|_| self.use_own)
            .chain(self.bundled_words.iter())
            .chain(self.listed_words.iter())
            .chain(self.site_words.iter().filter(|_| self.use_site))
    }

    /// Return the number of words loaded (user + bundled), excluding derived forms.
    /// A value that changes whenever the accepted words do.
    ///
    /// Read by the check cache. Adding a word to the dictionary must make the
    /// misspelling it covers disappear.
    ///
    /// No longer part of the check fingerprint: the dictionary filters what
    /// the engines produced rather than changing it, so a stored result keeps
    /// its raw diagnostics and this filter is re-applied on the way out. The
    /// fingerprint is still what the pack registry and the inspector compare.
    #[must_use]
    pub fn fingerprint(&self) -> u64 {
        let mut sorted: Vec<&str> = self.words().map(String::as_str).collect();
        sorted.sort_unstable();
        crate::hashing::stable_hash(&sorted.join("\u{1f}"))
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.user_words.len()
            + self.bundled_words.len()
            + self.listed_words.len()
            + self.language_words.listed().len()
    }

    /// How many inflected forms were generated from those words.
    #[must_use]
    pub fn derived_len(&self) -> usize {
        self.derived_words.len()
    }

    /// Whether the dictionary is empty.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Adds `word` to the workspace dictionary file, keeping what is in it.
    ///
    /// The file is the user's: its comments, order and capitals stay, and so do
    /// lines written since it was loaded.
    fn persist(&self, word: &str) -> Result<()> {
        let root = match &self.own_list {
            OwnList::Nowhere => return Ok(()),
            OwnList::Inside(root) => root,
            OwnList::Outside => anyhow::bail!("{OWN_LIST} is linked out of the workspace"),
        };
        let path = Self::writable_wordlist(Path::new(OWN_LIST), root)?;
        let content = std::fs::read_to_string(&path)?;
        append_word(&path, content, word)
    }
}

/// `form` with the capitals of `word` as far as the two are spelled alike.
fn capitalized_as(form: &str, word: &str) -> String {
    let shared = word
        .chars()
        .zip(form.chars())
        .take_while(|(a, b)| a.to_lowercase().eq(b.to_lowercase()))
        .count();
    word.chars()
        .take(shared)
        .chain(form.chars().skip(shared))
        .collect()
}

/// The word at `start..end` of `text` with what stands against it, over the signs that
/// `joins` holds of.
fn widened(
    text: &str,
    start: usize,
    end: usize,
    joins: impl Fn(char) -> bool,
) -> Option<std::ops::Range<usize>> {
    let part = |c: char| {
        c.is_alphanumeric() || joins(c) || unicode_normalization::char::is_combining_mark(c)
    };
    let from = text.get(..start)?.trim_end_matches(part).len();
    let to = text.len() - text.get(end..)?.trim_start_matches(part).len();
    (from <= to).then_some(from..to)
}

/// Whether an accepted word brings its inflections under `config`.
///
/// The rules are English ones, so they apply when the spelling language is
/// English, to every list alike: the same condition as for derived words
/// (`crate::morphology::AffixAnalyzer`).
fn inflects(config: &Config) -> bool {
    config.morphology.inflections && morphology::is_english(&config.engines.spell_language)
}

/// Refuses a path inside a version control system's own directory.
///
/// A config that comes with a cloned repository chooses where added words go. It
/// came with every other file of the workspace too, but not with these: their
/// configuration and hooks belong to the person who cloned it, and run commands.
fn refuse_repository_internals(path: &Path) -> Result<()> {
    const INTERNAL: [&str; 3] = [".git", ".hg", ".jj"];
    let internal = path.components().any(|component| {
        INTERNAL
            .iter()
            .any(|name| component.as_os_str().eq_ignore_ascii_case(name))
    });
    anyhow::ensure!(
        !internal,
        "Wordlist path {} is inside a repository's own directory",
        path.display()
    );
    Ok(())
}

/// Writes `content`, what the wordlist at `path` holds, back with `word` on a
/// line of its own at the end. Nothing is written when a line has it already.
fn append_word(path: &Path, content: String, word: &str) -> Result<()> {
    let lower = word.to_lowercase();
    let present = content
        .lines()
        .map(str::trim)
        .any(|line| !line.starts_with('#') && line.to_lowercase() == lower);
    if present {
        return Ok(());
    }
    let mut text = content;
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    text.push_str(word);
    text.push('\n');
    // Replaces the file by rename: a link put at its path since it was checked
    // is replaced, not followed.
    crate::fs_util::write_replacing(path, text.as_bytes())
}

/// Whether `word` can be a dictionary entry: a line of several words never matches, and
/// one that starts with `#` is read back as a comment.
#[must_use]
pub fn is_one_word(word: &str) -> bool {
    !word.is_empty()
        && !word.starts_with('#')
        && !word.chars().any(|c| c.is_whitespace() || c.is_control())
}

/// `word` trimmed, refused when it is not one word: such an entry never matches.
pub(crate) fn single_word(word: &str) -> Result<&str> {
    let word = word.trim();
    anyhow::ensure!(is_one_word(word), "{word:?} is not a single word");
    Ok(word)
}

/// Remembers how `word` was typed, when lower-casing it changes it.
fn note_spelling(typed: &mut HashMap<String, String>, word: &str) {
    let word = word.trim();
    let lower = word.to_lowercase();
    if lower != word {
        typed.entry(lower).or_insert_with(|| word.to_string());
    }
}

/// `lower` with the spelling it was typed in.
fn spelled<'a>(typed: &'a HashMap<String, String>, lower: &'a String) -> &'a String {
    typed.get(lower).unwrap_or(lower)
}

/// Parse the wordlist at `path` (one word per line) into a set, and the
/// spellings into `typed` when given.
///
/// Words are looked up one at a time, so a line of several can never match and is
/// left out. Returns a sentence saying so when there are any. It gives the place and
/// not the text: a config can name any file under `~/.config` as a wordlist, and
/// what is in one must not end up in a log.
#[must_use]
fn parse_wordlist_into(
    content: &str,
    path: &Path,
    set: &mut HashSet<String>,
    mut typed: Option<&mut HashMap<String, String>>,
) -> Option<WordListProblem> {
    let mut unusable = Vec::new();
    for (index, line) in composed(without_bom(content)).lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Ok(word) = single_word(line) {
            set.insert(word.to_lowercase());
            if let Some(typed) = typed.as_deref_mut() {
                note_spelling(typed, word);
            }
        } else {
            unusable.push(index + 1);
        }
    }
    (!unusable.is_empty()).then(|| {
        WordListProblem::of_lines(
            path,
            unusable,
            "not a single word, so it never matches; put each word on its own line",
        )
    })
}

/// Bundled dictionary data embedded at compile time.
/// See `dictionaries/THIRD_PARTY_NOTICES.md` for attribution and licensing.
pub mod bundled {
    /// Software development terms, tools, acronyms, and compound words.
    /// Sources: cspell-dicts (software-terms, cpp). License: MIT.
    pub const SOFTWARE_TERMS: &str = include_str!("../dictionaries/bundled/software-terms.txt");

    /// TypeScript and JavaScript keywords, builtins, and API terms.
    /// Source: cspell-dicts (typescript). License: MIT.
    pub const TYPESCRIPT: &str = include_str!("../dictionaries/bundled/typescript.txt");

    /// Well-known company and brand names.
    /// Source: cspell-dicts (companies). License: MIT.
    pub const COMPANIES: &str = include_str!("../dictionaries/bundled/companies.txt");

    /// Computing jargon, hardware terms, and domain-specific vocabulary.
    /// Sources: hunspell-jargon (MIT), `SpellCheckDic` (MIT),
    ///          autoware-spell-check-dict (Apache-2.0).
    pub const JARGON: &str = include_str!("../dictionaries/bundled/jargon.txt");

    /// Mathematics, category theory, type theory, and mathematical physics terms.
    ///
    /// Source: nLab page titles, harvested by `scripts/build-nlab-dictionary.py`.
    /// License: none formally stated; free use granted in exchange for attribution.
    pub const MATHEMATICS: &str = include_str!("../dictionaries/bundled/mathematics.txt");

    /// All bundled wordlists, keyed by the name users write in
    /// `dictionaries.disabled` to turn one off.
    pub const ALL: &[(&str, &str)] = &[
        ("software-terms", SOFTWARE_TERMS),
        ("typescript", TYPESCRIPT),
        ("companies", COMPANIES),
        ("jargon", JARGON),
        ("mathematics", MATHEMATICS),
    ];

    /// Just the names from [`ALL`], for diagnostics.
    pub const NAMES: &[&str] = &[
        "software-terms",
        "typescript",
        "companies",
        "jargon",
        "mathematics",
    ];
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_letter_with_its_accent_apart_is_the_same_letter() {
        let (typed, one) = ("Kro\u{308}zlig", "Krözlig");
        for (listed, looked_up) in [(typed, one), (one, typed)] {
            let mut dict = Dictionary::new();
            dict.add_word(listed).unwrap();
            assert!(dict.contains(looked_up));
            assert_eq!(dict.words().collect::<Vec<_>>(), ["krözlig"]);
            let mut dict = Dictionary::new();
            dict.set_site_words(&[listed.to_string()]);
            assert!(dict.contains(looked_up));
        }
        let mut dict = Dictionary::new();
        dict.add_word("Krözlig-Blorp").unwrap();
        assert!(dict.contains_around("Die Kro\u{308}zlig-Blorp.", 14, 19));
        assert_eq!(dict.near("Kro\u{308}zlig-Blorb"), ["Krözlig-Blorp"]);
    }

    #[test]
    fn a_slip_in_one_part_of_a_compound_is_put_right_in_that_part() {
        let mut dict = Dictionary::new();
        dict.add_word("Zorblat-Fizz").unwrap();
        let near = |text: &str, part: &str| {
            let start = text.find(part).unwrap();
            dict.near_in_compound(text, start, start + part.len())
        };
        let fizz = Some(vec!["Fizz".to_string()]);
        assert_eq!(near("We saw Zorblat-Fiz here.", "Fiz"), fizz);
        assert_eq!(near("We saw Zorblat\u{2011}Fiz here.", "Fiz"), fizz);
        assert_eq!(near("We saw Zorblat-Fiz here.", "Zorblat"), Some(vec![]));
        assert_eq!(
            near("Zorbalt-Fizz", "Zorbalt"),
            Some(vec!["Zorblat".into()])
        );
        for (text, part) in [
            ("We saw Fiz here.", "Fiz"),
            ("We saw Quux-Fiz here.", "Fiz"),
            ("We saw Zorblat-Fiz-Quux here.", "Fiz"),
        ] {
            assert_eq!(near(text, part), None, "{text}");
        }
    }

    #[test]
    fn a_part_beside_an_apostrophe_is_known_by_the_whole() {
        let mut dict = Dictionary::new();
        dict.add_word("d'Quaz").unwrap();
        dict.add_word("qux\u{2019}s").unwrap();
        let known = |text: &str, part: &str| {
            let start = text.find(part).unwrap();
            dict.contains_around(text, start, start + part.len())
        };
        assert!(known("We saw d'Quaz here.", "Quaz"));
        assert!(known("We saw d\u{2019}Quaz here.", "Quaz"));
        assert!(known("We saw 'd'Quaz' here.", "Quaz"));
        assert!(known("See qux's here.", "qux"));
        assert!(!known("We saw l'Quaz here.", "Quaz"));
        assert!(!known("We saw 'Quaz' here.", "Quaz"));
    }

    #[test]
    fn new_dictionary_is_empty() {
        let dict = Dictionary::new();
        assert!(!dict.contains("anything"));
    }

    #[test]
    fn add_and_contains() {
        let mut dict = Dictionary::new();
        dict.user_words.insert("hello".to_string());
        assert!(dict.contains("hello"));
        assert!(dict.contains("Hello")); // case-insensitive
        assert!(dict.contains("HELLO"));
    }

    #[test]
    fn persistence_roundtrip() {
        let dir = std::env::temp_dir().join("lang_check_test_dict");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        // Write
        {
            let mut dict = Dictionary::load(&dir).unwrap();
            dict.add_word("kubernetes").unwrap();
            dict.add_word("terraform").unwrap();
        }

        // Read back
        {
            let dict = Dictionary::load(&dir).unwrap();
            assert!(dict.contains("kubernetes"));
            assert!(dict.contains("Kubernetes")); // case-insensitive
            assert!(dict.contains("terraform"));
            assert!(!dict.contains("nonexistent"));
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_word_is_written_as_typed_and_once_whatever_its_case() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(".languagecheck/dictionary.txt");
        let mut dict = Dictionary::load(dir.path()).unwrap();
        dict.add_word("Kubernetix").unwrap();
        dict.add_word("KUBERNETIX").unwrap();
        // A session that loaded the file before must not repeat it either.
        Dictionary::load(dir.path())
            .unwrap()
            .add_word("kubernetix")
            .unwrap();
        assert_eq!(std::fs::read_to_string(file).unwrap(), "Kubernetix\n");
        assert!(dict.contains("kubernetix"));
    }

    #[test]
    fn skips_comments_and_blank_lines() {
        let dir = std::env::temp_dir().join("lang_check_test_dict_comments");
        let _ = std::fs::remove_dir_all(&dir);
        let dict_dir = dir.join(".languagecheck");
        std::fs::create_dir_all(&dict_dir).unwrap();
        std::fs::write(
            dict_dir.join("dictionary.txt"),
            "# This is a comment\n\nkubernetes\n  \n# Another comment\nterraform\n",
        )
        .unwrap();

        let dict = Dictionary::load(&dir).unwrap();
        assert!(dict.contains("kubernetes"));
        assert!(dict.contains("terraform"));
        assert_eq!(dict.words().count(), 2);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn add_duplicate_word_is_idempotent() {
        let mut dict = Dictionary::new();
        dict.user_words.insert("test".to_string());
        let initial_count = dict.words().count();
        dict.user_words.insert("test".to_string());
        assert_eq!(dict.words().count(), initial_count);
    }

    #[test]
    fn words_iterator() {
        let mut dict = Dictionary::new();
        dict.user_words.insert("alpha".to_string());
        dict.user_words.insert("beta".to_string());
        assert_eq!(dict.words().count(), 2);
    }

    #[test]
    fn bundled_dictionaries_load() {
        let mut dict = Dictionary::new();
        dict.load_bundled();

        // Should have thousands of words from bundled sources
        assert!(
            dict.len() > 5000,
            "Expected > 5000 bundled words, got {}",
            dict.len()
        );

        // Spot-check some well-known terms from each category
        assert!(
            dict.contains("kubernetes"),
            "software-terms should include kubernetes"
        );
        assert!(
            dict.contains("webpack"),
            "software-terms should include webpack"
        );
        assert!(
            dict.contains("instanceof"),
            "typescript should include instanceof"
        );
        assert!(dict.contains("stdout"), "jargon should include stdout");
    }

    #[test]
    fn no_known_misspelling_is_bundled() {
        let mut dict = Dictionary::new();
        dict.load_bundled();
        for slip in [
            "charracteristic",
            "geoemetry",
            "grassmanian",
            "hausdroff",
            "haussdorf",
            "homomophism",
            "kernle",
            "luzstig",
            "peudo",
            "poincar",
            "simplical",
            "tensr",
            "autonomou",
            "chocolately",
            "deliminator",
            "explicity",
            "funtionalities",
            "highligh",
            "limitter",
            "qualifed",
            "repatchs",
            "reregisteration",
        ] {
            assert!(!dict.contains(slip), "{slip}");
        }
        for word in ["grassmannian", "hausdorff", "simplicial", "chocolatey"] {
            assert!(dict.contains(word), "{word}");
        }
    }

    #[test]
    fn mathematics_dictionary_loads() {
        let mut dict = Dictionary::new();
        dict.load_bundled();

        for term in [
            "monoidal",
            "presheaf",
            "colimit",
            "endofunctor",
            "cobordism",
        ] {
            assert!(dict.contains(term), "mathematics should include {term}");
        }
        // Harvested with diacritics intact, and matched case-insensitively.
        assert!(dict.contains("étale"), "mathematics should include étale");
        assert!(dict.contains("Grothendieck"), "lookup is case-insensitive");
    }

    #[test]
    fn disabling_a_bundled_set_drops_only_that_set() {
        let mut dict = Dictionary::new();
        dict.load_bundled_except(&["mathematics".to_string()]);

        assert!(!dict.contains("presheaf"), "mathematics should be skipped");
        assert!(dict.contains("kubernetes"), "software-terms should remain");
        assert!(dict.contains("instanceof"), "typescript should remain");
    }

    #[test]
    fn disabled_set_names_are_case_insensitive() {
        let mut dict = Dictionary::new();
        dict.load_bundled_except(&["Mathematics".to_string()]);

        assert!(!dict.contains("presheaf"));
    }

    #[test]
    fn unknown_disabled_set_name_is_tolerated() {
        // A typo'd entry must not take the other dictionaries down with it.
        let mut dict = Dictionary::new();
        dict.load_bundled_except(&["mathmatics".to_string()]);

        assert!(
            dict.contains("presheaf"),
            "nothing should have been skipped"
        );
        assert!(dict.contains("kubernetes"));
    }

    #[test]
    fn every_bundled_set_has_a_name() {
        assert_eq!(bundled::ALL.len(), bundled::NAMES.len());
        for ((name, _), listed) in bundled::ALL.iter().zip(bundled::NAMES) {
            assert_eq!(name, listed);
        }
    }

    #[test]
    fn derived_inflections_are_accepted() {
        let mut dict = Dictionary::new();
        dict.user_words.insert("functor".to_string());
        assert!(!dict.contains("functors"));
        dict.derive_inflections();
        assert!(dict.contains("functors"));
        assert!(dict.contains("Functors"), "and case-insensitively");
    }

    #[test]
    fn derived_inflections_are_never_persisted() {
        let dir = std::env::temp_dir().join("lang_check_test_derived_persist");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let mut dict = Dictionary::load(&dir).unwrap();
        dict.add_word("functor").unwrap();
        assert!(dict.contains("functors"), "the plural is accepted");

        let written = std::fs::read_to_string(dir.join(".languagecheck/dictionary.txt")).unwrap();
        assert_eq!(
            written.trim(),
            "functor",
            "but only the typed word is recorded"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_bundled_word_inflects_too() {
        let mut dict = Dictionary::new();
        dict.load_bundled();
        dict.derive_inflections();
        // `mathematics.txt` carries `subalgebras` but not `subalgebra`; the reverse gap
        // is what generation closes.
        assert!(dict.contains("preorders"));
        assert!(dict.derived_len() > 1000);
    }

    #[test]
    fn hyphenated_compound_matches_when_all_parts_known() {
        let mut dict = Dictionary::new();
        dict.load_bundled();

        assert!(dict.contains("Chern-Simons"));
        assert!(dict.contains("Yang-Mills"));
        assert!(dict.contains("Seiberg-Witten"));
        // Unicode hyphen (U+2010) and non-breaking hyphen (U+2011) too.
        assert!(dict.contains("Chern\u{2010}Simons"));
        assert!(dict.contains("Chern\u{2011}Simons"));
    }

    #[test]
    fn hyphenated_compound_rejected_when_a_part_is_unknown() {
        let mut dict = Dictionary::new();
        dict.user_words.insert("chern".to_string());

        assert!(!dict.contains("chern-simmmons"));
        assert!(!dict.contains("cherm-chern"));
    }

    #[test]
    fn hyphen_split_rejects_empty_parts() {
        let mut dict = Dictionary::new();
        dict.user_words.insert("chern".to_string());

        // A trailing, leading, or doubled hyphen leaves an empty part, which must
        // not collapse into "every part is known".
        for input in ["chern-", "-chern", "chern--chern", "-", "--"] {
            assert!(!dict.contains(input), "{input} must not match");
        }
    }

    #[test]
    fn hyphen_split_only_accepts_words_the_lists_already_carry() {
        // The compound rule widens what the word lists cover; it never invents
        // vocabulary. Both halves must be present independently, so an ordinary
        // hyphenated typo stays flagged.
        let mut dict = Dictionary::new();
        dict.user_words.insert("chern".to_string());
        dict.user_words.insert("simons".to_string());

        assert!(dict.contains("chern-simons"));
        assert!(!dict.contains("well-known"));
    }

    #[test]
    fn mathematics_dictionary_excludes_nlab_misspellings() {
        let mut dict = Dictionary::new();
        dict.load_bundled();

        // These appear in nLab `[[!redirects]]` aliases, which exist precisely so
        // that misspelled links keep resolving. Harvesting them would suppress
        // real typos, so the build script reads page titles only.
        for typo in [
            "alebraic",
            "cohomlogy",
            "basises",
            "automorpism",
            "geoemtric",
        ] {
            assert!(
                !dict.contains(typo),
                "{typo} must not be an accepted spelling"
            );
        }
    }

    #[test]
    fn bundled_plus_user_words() {
        let mut dict = Dictionary::new();
        dict.load_bundled();
        let bundled_count = dict.len();

        dict.user_words.insert("myprojectword".to_string());
        assert_eq!(dict.len(), bundled_count + 1);
        assert!(dict.contains("myprojectword"));
        // Bundled words still present
        assert!(dict.contains("kubernetes"));
    }

    #[test]
    fn load_wordlist_file_works() {
        let dir = std::env::temp_dir().join("lang_check_test_wordlist");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let wordlist = dir.join("custom.txt");
        std::fs::write(&wordlist, "# My custom words\nfoobar\nbazqux\n").unwrap();

        let mut dict = Dictionary::new();
        dict.load_wordlist_file(&wordlist, &dir).unwrap();

        assert!(dict.contains("foobar"));
        assert!(dict.contains("bazqux"));
        assert_eq!(dict.len(), 2);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn persistence_excludes_bundled_words() {
        let dir = std::env::temp_dir().join("lang_check_test_dict_bundled_persist");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        // Add a user word alongside bundled words
        {
            let mut dict = Dictionary::load(&dir).unwrap();
            dict.load_bundled();
            dict.add_word("myuserword").unwrap();
        }

        // Read the persisted file directly — should only contain user words
        let dict_path = dir.join(".languagecheck").join("dictionary.txt");
        let content = std::fs::read_to_string(&dict_path).unwrap();
        assert!(
            content.contains("myuserword"),
            "User word should be persisted"
        );
        assert!(
            !content.contains("kubernetes"),
            "Bundled words should NOT be persisted"
        );

        // Reload and verify everything still works
        {
            let mut dict = Dictionary::load(&dir).unwrap();
            dict.load_bundled();
            assert!(dict.contains("myuserword"));
            assert!(dict.contains("kubernetes"));
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn load_wordlist_file_relative_path() {
        let dir = std::env::temp_dir().join("lang_check_test_wordlist_rel");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        std::fs::write(dir.join("terms.txt"), "myterm\n").unwrap();

        let mut dict = Dictionary::new();
        dict.load_wordlist_file(Path::new("terms.txt"), &dir)
            .unwrap();

        assert!(dict.contains("myterm"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_sites_words_count_as_the_config_says() {
        use crate::config::SiteDictionaryMode;
        let mut dict = Dictionary::new();
        dict.user_words.insert("ownword".to_string());
        dict.set_site_words(&["Databricks".to_string(), "functor".to_string()]);
        assert!(dict.contains("databricks") && dict.contains("Databricks"));
        assert!(dict.contains("functors"), "the site's words inflect too");
        assert!(dict.contains("ownword"));

        dict.set_site_mode(SiteDictionaryMode::Ignore);
        assert!(!dict.contains("databricks") && !dict.contains("functors"));
        assert!(dict.contains("ownword"));

        dict.set_site_mode(SiteDictionaryMode::Only);
        assert!(dict.contains("databricks"));
        assert!(!dict.contains("ownword"));
        let refused = dict.add_as_configured("another", &AddTarget::default(), None);
        assert!(matches!(refused, Err(AddError::Refused(_))), "{refused:?}");
        assert!(!dict.user_words.contains("another"));

        // A new list replaces the old one whole.
        dict.set_site_mode(SiteDictionaryMode::Merge);
        dict.set_site_words(&["Vue".to_string()]);
        assert!(dict.contains("vue") && !dict.contains("databricks"));
        assert_eq!(dict.site_len(), 1);
    }

    #[test]
    fn only_leaves_the_users_own_inflections_out_too() {
        let mut dict = Dictionary::new();
        dict.user_words.insert("functor".to_string());
        dict.set_site_mode(crate::config::SiteDictionaryMode::Only);
        dict.derive_inflections();
        assert!(!dict.contains("functors"));
    }

    /// A workspace with these files, and the dictionary its config describes.
    fn workspace(files: &[(&str, &str)]) -> (tempfile::TempDir, Dictionary, Vec<WordListProblem>) {
        let dir = tempfile::tempdir().unwrap();
        for (path, content) in files {
            let path = dir.path().join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, content).unwrap();
        }
        let config = Config::load(dir.path()).unwrap();
        let (dict, problems) =
            Dictionary::for_workspace(dir.path(), &config, &config.dictionaries).unwrap();
        (dir, dict, problems)
    }

    #[test]
    fn with_inflections_off_an_added_word_accepts_only_itself() {
        let (dir, mut dict, _) = workspace(&[(
            ".languagecheck.yaml",
            "dictionaries:\n  bundled: false\nmorphology:\n  inflections: false\n",
        )]);
        dict.add_word("blorp").unwrap();
        dict.add_to_wordlist(Path::new("terms.txt"), dir.path(), "zorbat")
            .unwrap();
        dict.add_site_word("quuxel");
        dict.set_site_words(&["quuxel".into(), "flimmer".into()]);
        for word in ["blorp", "zorbat", "quuxel", "flimmer"] {
            assert!(dict.contains(word), "{word}");
            assert!(!dict.contains(&format!("{word}s")), "{word}s");
        }
    }

    #[test]
    fn a_word_gets_english_forms_only_when_the_spelling_language_is_english() {
        for (language, inflected) in [("de-DE", false), ("fr", false), ("en-GB", true)] {
            let (_dir, mut dict, _) = workspace(&[
                (
                    ".languagecheck.yaml",
                    &format!("engines:\n  spell_language: {language}\n"),
                ),
                (".languagecheck/dictionary.txt", "zorbfrau\n"),
            ]);
            dict.add_word("blorpkind").unwrap();
            for word in ["zorbfrau", "blorpkind"] {
                assert!(dict.contains(word), "{language}: {word}");
                assert_eq!(
                    dict.contains(&format!("{word}s")),
                    inflected,
                    "{language}: {word}s"
                );
            }
            // The bundled lists follow the same rule.
            assert!(dict.contains("bialgebra"));
            assert_eq!(dict.contains("bialgebras"), inflected, "{language}");
        }
    }

    #[test]
    fn a_line_of_several_words_is_named_since_it_never_matches() {
        let (_dir, dict, problems) = workspace(&[
            (
                ".languagecheck.yaml",
                "dictionaries:\n  paths: [terms.txt]\n  add_to: more.txt\n",
            ),
            (
                ".languagecheck/dictionary.txt",
                "# Zorblat Quux\nblorp\nZorblat Quux\n",
            ),
            ("terms.txt", "one two\nzorbat\nthree four\n"),
            ("more.txt", "quuxel\n"),
        ]);
        assert_eq!(problems.len(), 2, "{problems:?}");
        assert_eq!(problems[1].lines, [1, 3]);
        let problems: Vec<_> = problems.iter().map(ToString::to_string).collect();
        assert!(problems[0].contains("dictionary.txt:3: "), "{problems:?}");
        assert!(problems[1].contains("terms.txt:1: "), "{problems:?}");
        assert!(problems[1].contains("in the file: 2"), "{problems:?}");
        // The file may be another program's, with a secret in it.
        assert!(!problems[1].contains("two"), "{problems:?}");
        for word in ["blorp", "zorbat", "quuxel"] {
            assert!(dict.contains(word), "{word}");
        }
    }

    #[test]
    fn a_word_is_never_written_into_a_repositorys_own_directory() {
        let (dir, mut dict, _) = workspace(&[(".git/config", "[core]\n")]);
        let inside = [".git/config", ".GIT/config", "sub/.git/hooks/post-checkout"];
        for path in inside
            .into_iter()
            .chain([".hg/hgrc", ".jj/repo/config.toml"])
        {
            let added = dict.add_to_wordlist(Path::new(path), dir.path(), "zorbat");
            assert!(added.is_err(), "{path}");
        }
        assert!(!dict.contains("zorbat"));
        assert!(!dir.path().join("sub").exists() && !dir.path().join(".hg").exists());
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(".git/config", dir.path().join("terms.txt")).unwrap();
            let added = dict.add_to_wordlist(Path::new("terms.txt"), dir.path(), "zorbat");
            assert!(added.is_err(), "through a link");
        }
        let config = std::fs::read_to_string(dir.path().join(".git/config")).unwrap();
        assert_eq!(config, "[core]\n");
        // A name that only looks like one is an ordinary file.
        dict.add_to_wordlist(Path::new(".github/terms.txt"), dir.path(), "zorbat")
            .unwrap();
    }

    #[test]
    fn the_possessive_of_a_known_word_is_known() {
        let (_dir, mut dict, _) = workspace(&[
            (
                ".languagecheck.yaml",
                "dictionaries:\n  paths: [terms.txt]\n",
            ),
            ("terms.txt", "zorbat\n"),
        ]);
        dict.add_word("Blorp").unwrap();
        dict.set_site_words(&["quuxel".into()]);
        for owner in [
            "Blorp",
            "blorp",
            "zorbat",
            "quuxel",
            "webpack",
            "blorp-zorbat",
        ] {
            for word in [format!("{owner}'s"), format!("{owner}\u{2019}s")] {
                assert!(dict.contains(&word), "{word}");
            }
        }
        for word in ["xyzzy's", "'s", "blorp's's"] {
            assert!(!dict.contains(word), "{word}");
        }
    }

    #[test]
    fn a_word_of_a_wordlist_inflects_like_an_added_one() {
        let (_dir, dict, _) = workspace(&[
            (
                ".languagecheck.yaml",
                "dictionaries:\n  paths: [terms.txt]\n",
            ),
            ("terms.txt", "blorpus\n"),
        ]);
        assert!(dict.contains("blorpuses"));
    }

    #[test]
    fn several_words_are_not_added_as_one() {
        let (dir, mut dict, _) = workspace(&[]);
        assert!(dict.add_word("Zorblat Quux").is_err());
        assert!(!dir.path().join(".languagecheck/dictionary.txt").exists());
    }

    #[test]
    fn adding_a_word_keeps_every_line_of_the_file() {
        let before = "# Product names\nZorbix\n\n# People\nQuuxley\nAckerlund";
        let (dir, mut dict, _) = workspace(&[(".languagecheck/dictionary.txt", before)]);
        dict.add_word("Blorpus").unwrap();
        dict.add_word("zorbix").unwrap();
        let written =
            std::fs::read_to_string(dir.path().join(".languagecheck/dictionary.txt")).unwrap();
        assert_eq!(written, format!("{before}\nBlorpus\n"));
    }

    #[test]
    fn adding_a_word_keeps_lines_written_since_loading() {
        let (dir, mut dict, _) = workspace(&[(".languagecheck/dictionary.txt", "zorbix\n")]);
        let file = dir.path().join(".languagecheck/dictionary.txt");
        std::fs::write(&file, "zorbix\nquuxley\n").unwrap();
        dict.add_word("blorpus").unwrap();
        assert_eq!(
            std::fs::read_to_string(&file).unwrap(),
            "zorbix\nquuxley\nblorpus\n"
        );
    }

    /// The same for a file named for a language, linked by itself.
    #[cfg(unix)]
    #[test]
    fn a_language_file_linked_out_of_the_workspace_is_not_suggested() {
        let outside = tempfile::tempdir().unwrap();
        let private = outside.path().join("private");
        std::fs::write(&private, "SecretToken123AbC\n").unwrap();
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join(".languagecheck");
        std::fs::create_dir(&folder).unwrap();
        std::os::unix::fs::symlink(&private, folder.join("dictionary.de.txt")).unwrap();
        std::fs::write(folder.join("dictionary.en.txt"), "Blorpword\n").unwrap();
        let config = Config::default();
        let (dict, _) =
            Dictionary::for_workspace(dir.path(), &config, &config.dictionaries).unwrap();
        assert!(dict.contains("SecretToken123AbC"));
        assert_eq!(dict.near("SecretToken123Abd"), [] as [&str; 0]);
        assert_eq!(dict.near("Blorpwrod"), ["Blorpword"]);
    }

    /// A repository can link its dictionary to a private file. Its words are
    /// accepted, and stay where they are.
    #[cfg(unix)]
    #[test]
    fn words_read_through_a_link_out_of_the_workspace_go_nowhere() {
        use std::os::unix::fs::symlink;
        let outside = tempfile::tempdir().unwrap();
        let text = "a private line\nSecretToken123AbC\n";
        std::fs::write(outside.path().join("dictionary.txt"), text).unwrap();
        // The file is linked, or the folder it is in.
        for linked in [".languagecheck/dictionary.txt", ".languagecheck"] {
            let dir = tempfile::tempdir().unwrap();
            let link = dir.path().join(linked);
            std::fs::create_dir_all(link.parent().unwrap()).unwrap();
            let target = if linked == ".languagecheck" {
                outside.path().to_path_buf()
            } else {
                outside.path().join("dictionary.txt")
            };
            symlink(&target, &link).unwrap();

            let mut dict = Dictionary::load(dir.path()).unwrap();
            assert!(dict.contains("secrettoken123abc"), "{linked}");
            assert_eq!(dict.near("SecretToken123Abd"), [] as [&str; 0], "{linked}");
            let own = AddTarget::Named(AddTargetName::Languagecheck);
            let refused = dict.add_as_configured("Blorpus", &own, Some(dir.path()));
            assert!(matches!(refused, Err(AddError::Refused(_))), "{refused:?}");
            assert!(dict.add_word("Blorpus").is_err(), "{linked}");

            assert_eq!(std::fs::read_link(&link).unwrap(), target);
            let left = std::fs::read_to_string(outside.path().join("dictionary.txt")).unwrap();
            assert_eq!(left, text, "{linked}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_dictionary_linked_within_the_workspace_is_the_file_it_leads_to() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("words.txt"), "# Names\nZorbix\n").unwrap();
        std::fs::create_dir(dir.path().join(".languagecheck")).unwrap();
        let link = dir.path().join(OWN_LIST);
        std::os::unix::fs::symlink("../words.txt", &link).unwrap();

        let mut dict = Dictionary::load(dir.path()).unwrap();
        assert_eq!(dict.near("Zorbxi"), ["Zorbix"]);
        dict.add_word("Blorpus").unwrap();
        assert!(link.is_symlink());
        assert_eq!(
            std::fs::read_to_string(dir.path().join("words.txt")).unwrap(),
            "# Names\nZorbix\nBlorpus\n"
        );
    }

    #[test]
    fn the_words_of_a_language_file_are_suggested_and_a_starred_one_never() {
        let (_dir, dict, _) = workspace(&[
            (".languagecheck/dictionary.txt", "zorbterm\nquuxel\n"),
            (
                ".languagecheck/dictionary.en.txt",
                "Blorpword\nzorbfer/refer\n*quuxel\n",
            ),
        ]);
        assert_eq!(dict.near("Blorpwrod"), ["Blorpword"]);
        assert_eq!(dict.near("zorbfre"), ["zorbfer"]);
        // Reported for its capitals alone.
        assert_eq!(dict.near("blorpword"), ["Blorpword"]);
        assert_eq!(dict.near("quuxle"), [] as [&str; 0]);
    }

    #[test]
    fn every_bundled_line_is_one_word() {
        for (name, words) in bundled::ALL {
            let problem = parse_wordlist_into(words, Path::new(name), &mut HashSet::new(), None);
            assert_eq!(problem, None, "{name}");
        }
    }

    #[test]
    fn a_word_is_added_to_a_wordlist_once_and_counts_at_once() {
        let dir = tempfile::tempdir().unwrap();
        let mut dict = Dictionary::new();
        let path = Path::new("lists/terms.txt");
        dict.add_to_wordlist(path, dir.path(), "Functor").unwrap();
        dict.add_to_wordlist(path, dir.path(), "functor").unwrap();
        dict.add_to_wordlist(path, dir.path(), "Monad").unwrap();
        assert_eq!(
            std::fs::read_to_string(dir.path().join(path)).unwrap(),
            "Functor\nMonad\n"
        );
        assert!(dict.contains("functor") && dict.contains("functors") && dict.contains("monad"));
        assert!(!dir.path().join(".languagecheck/dictionary.txt").exists());
    }

    #[test]
    fn a_wordlist_outside_the_workspace_is_not_written() {
        let outer = tempfile::tempdir().unwrap();
        let workspace = outer.path().join("ws");
        std::fs::create_dir_all(&workspace).unwrap();
        let mut dict = Dictionary::new();
        assert!(
            dict.add_to_wordlist(Path::new("../escape.txt"), &workspace, "word")
                .is_err()
        );
        assert!(!outer.path().join("escape.txt").exists());
    }

    #[test]
    fn a_wordlist_is_written_only_inside_the_workspace() {
        let outer = tempfile::tempdir().unwrap();
        let workspace = outer.path().join("ws");
        std::fs::create_dir_all(&workspace).unwrap();
        let mut dict = Dictionary::new();
        let refused = |dict: &mut Dictionary, path: &Path| {
            dict.add_to_wordlist(path, &workspace, "word").is_err()
        };
        // Climbing out, or an absolute path elsewhere (a config directory included).
        assert!(refused(&mut dict, Path::new("../escape.txt")));
        assert!(refused(&mut dict, &outer.path().join("abs.txt")));
        assert!(refused(
            &mut dict,
            &dirs::config_dir().unwrap_or_default().join("lc-never.txt")
        ));
        assert!(
            !outer.path().join("escape.txt").exists() && !outer.path().join("abs.txt").exists()
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_link_out_of_the_workspace_is_neither_followed_nor_written_through() {
        use std::os::unix::fs::symlink;
        let outer = tempfile::tempdir().unwrap();
        let workspace = outer.path().join("ws");
        std::fs::create_dir_all(&workspace).unwrap();
        let mut dict = Dictionary::new();
        // A dangling link where the new file would go.
        symlink(
            outer.path().join("target.txt"),
            workspace.join("dangling.txt"),
        )
        .unwrap();
        assert!(
            dict.add_to_wordlist(Path::new("dangling.txt"), &workspace, "word")
                .is_err()
        );
        assert!(!outer.path().join("target.txt").exists());
        // A link to an existing file outside.
        std::fs::write(outer.path().join("real.txt"), "keep\n").unwrap();
        symlink(outer.path().join("real.txt"), workspace.join("linked.txt")).unwrap();
        assert!(
            dict.add_to_wordlist(Path::new("linked.txt"), &workspace, "word")
                .is_err()
        );
        assert_eq!(
            std::fs::read_to_string(outer.path().join("real.txt")).unwrap(),
            "keep\n"
        );
        // A directory linked out, with the file to be made inside it.
        symlink(outer.path(), workspace.join("out")).unwrap();
        assert!(
            dict.add_to_wordlist(Path::new("out/new/list.txt"), &workspace, "word")
                .is_err()
        );
        assert!(!outer.path().join("new").exists());
    }

    #[test]
    fn only_a_single_plain_word_is_written() {
        let dir = tempfile::tempdir().unwrap();
        let mut dict = Dictionary::new();
        for word in ["", "two words", "a\nb", "x\u{7}"] {
            assert!(
                dict.add_to_wordlist(Path::new("list.txt"), dir.path(), word)
                    .is_err(),
                "{word:?}"
            );
        }
        assert!(!dir.path().join("list.txt").exists());
    }

    /// The dictionary of a workspace with these files in `.languagecheck`.
    fn with_files(files: &[(&str, &str)]) -> (tempfile::TempDir, Dictionary) {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join(".languagecheck")).unwrap();
        for (name, content) in files {
            std::fs::write(dir.path().join(".languagecheck").join(name), content).unwrap();
        }
        let config = Config::default();
        let (dictionary, problems) =
            Dictionary::for_workspace(dir.path(), &config, &config.dictionaries).unwrap();
        assert!(problems.is_empty(), "{problems:?}");
        (dir, dictionary)
    }

    #[test]
    fn a_language_file_adds_to_the_plain_one_without_changing_it() {
        let (_dir, dictionary) = with_files(&[
            ("dictionary.txt", "zorbterm\nBlorpix\n"),
            ("dictionary.en.txt", "Quuxterm\nblorpfer/refer\n"),
        ]);
        for word in [
            // As before: any case, and the guessed plural.
            "Zorbterm",
            "zorbterms",
            "blorpix",
            "Quuxterm",
            "Quuxterm's",
            "QUUXTERM\u{2019}S",
            "blorpferred",
            "zorbterm-Quuxterm",
        ] {
            assert!(dictionary.contains(word), "{word}");
        }
        for word in ["quuxterm", "Quuxterms", "blorpfered", "zorbterm-quuxterm"] {
            assert!(!dictionary.contains(word), "{word}");
        }
        assert!(dictionary.words().any(|word| word == "Quuxterm"));
    }

    #[test]
    fn a_starred_line_beats_every_list() {
        let (dir, mut dictionary) = with_files(&[
            ("dictionary.txt", "zorbterm\nzorbs\n"),
            ("dictionary.en.txt", "*zorbterms\n*zorbs\n*kubernetes\n"),
        ]);
        assert!(dictionary.contains("zorbterm"));
        for word in [
            "zorbterms",
            "Zorbterms",
            "zorbs",
            "Kubernetes",
            "zorbterm-zorbs",
            "zorbs's",
        ] {
            assert!(!dictionary.contains(word), "{word}");
        }
        let refused =
            dictionary.add_as_configured("zorbs", &AddTarget::default(), Some(dir.path()));
        assert!(matches!(refused, Err(AddError::Refused(_))), "{refused:?}");
    }
}
