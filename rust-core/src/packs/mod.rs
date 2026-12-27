//! Finding, naming and validating Hunspell dictionary packs.
//!
//! A pack is an `.aff`/`.dic` pair for one language, in the format Hunspell
//! established and Nuspell, `LibreOffice`, Firefox and every desktop spell
//! checker reads. `lang-check` ships none of them: Hspell, which supplies
//! Hebrew, is AGPL-3.0, and the Latin dictionary is GPL, so bundling either
//! into an MIT binary published to crates.io and the Marketplace is not
//! something a licence permits. They are installed on request instead, into
//! the user's own data directory, which is how VS Code, Firefox and
//! `LibreOffice` handle the same problem.
//!
//! Resolution is deliberately generous about where a pack may already be,
//! because a Linux user who has run `pacman -S hunspell-he` should not be
//! asked to download a second copy.

pub mod catalogue;
mod flags;
pub mod forms;
pub mod install;
pub mod like;

use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use catalogue::CataloguePack;

/// Where a resolved pack came from, which decides what the user is told when
/// it misbehaves: a system pack is the distribution's to fix, a managed one is
/// ours to re-install.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PackSource {
    /// Named outright in `engines.hunspell.dictionary_paths`.
    Configured,
    /// Already on the machine, in a directory the platform's spell checkers use.
    System,
    /// Installed by `lang-check` into the user data directory.
    Managed,
}

impl fmt::Display for PackSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Configured => "configured",
            Self::System => "system",
            Self::Managed => "managed",
        })
    }
}

/// An `.aff`/`.dic` pair that exists on disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedPack {
    /// The tag asked for, as given: `he`, `la`, `en-GB`.
    pub language: String,
    /// The pack's own stem, which is often more specific: `he_IL` for `he`.
    pub stem: String,
    pub aff: PathBuf,
    pub dic: PathBuf,
    pub source: PackSource,
}

/// Why a pack could not be used.
///
/// Separate variants rather than one string because the caller acts on them
/// differently: a missing pack is an offer to install, a malformed one is a
/// bug report against whoever shipped it, and neither should read as "the
/// spell checker is broken".
#[derive(Debug)]
pub enum PackError {
    /// No `.aff`/`.dic` pair for this language anywhere that was looked.
    NotFound {
        language: String,
        searched: Vec<PathBuf>,
        /// Folders of `engines.hunspell.search_paths` that are not there, which is
        /// the likelier reason than a dictionary nobody has installed.
        absent: Vec<PathBuf>,
        /// Folders that are there and cannot be listed, with the reason. The dictionary
        /// may well be in one.
        closed: Vec<(PathBuf, String)>,
    },
    /// The folder `engines.hunspell.dictionary_paths` names for this language has none
    /// for it. Installing one would not help: what is named wins over what is installed.
    NotInNamedFolder { language: String, folder: PathBuf },
    /// Half a pack: one file of the pair is there and the other is not.
    Incomplete { language: String, missing: PathBuf },
    /// On disk but unreadable — permissions, a broken symlink, a bad encoding.
    Unreadable { path: PathBuf, detail: String },
    /// Readable, and rejected by the parser.
    ///
    /// Real dictionaries carry real defects. The 2013 Latin pack has two lines
    /// reading `SFK` where `SFX` belongs, so its affix header promises 129
    /// rows and the parser finds 2. Hunspell skips a line it does not
    /// recognise and Nuspell does not, which is why a pack can work in
    /// `LibreOffice` and fail here -- and why saying which file and which line
    /// matters more than the parser's own wording.
    Malformed { path: PathBuf, detail: String },
}

impl fmt::Display for PackError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotFound {
                language,
                searched,
                absent,
                closed,
            } => {
                write!(f, "no Hunspell dictionary for \"{language}\"")?;
                if !searched.is_empty() {
                    write!(f, "; looked in {}", listed(searched))?;
                }
                if !absent.is_empty() {
                    write!(
                        f,
                        "; engines.hunspell.search_paths names what is not a folder: {}",
                        listed(absent)
                    )?;
                }
                for (folder, detail) in closed {
                    write!(f, "; cannot read the folder {}: {detail}", folder.display())?;
                }
                Ok(())
            }
            Self::NotInNamedFolder { language, folder } => write!(
                f,
                "no Hunspell dictionary for \"{language}\" in {}, the folder engines.hunspell.dictionary_paths names for it",
                folder.display()
            ),
            Self::Incomplete { language, missing } => write!(
                f,
                "the Hunspell dictionary for \"{language}\" is missing {}; an .aff and a .dic are both needed",
                missing.display()
            ),
            Self::Unreadable { path, detail } => {
                write!(f, "cannot read {}: {detail}", path.display())
            }
            Self::Malformed { path, detail } => write!(
                f,
                "{} is not a dictionary this checker can read: {detail}",
                path.display()
            ),
        }
    }
}

/// `paths` as a reader sees them, in one line.
fn listed(paths: &[PathBuf]) -> String {
    let shown: Vec<String> = paths.iter().map(|p| p.display().to_string()).collect();
    shown.join(", ")
}

impl std::error::Error for PackError {}

impl PackError {
    /// Whether installing a pack would fix this.
    ///
    /// The editor offers an install for exactly this case and stays quiet for
    /// the rest, because re-downloading a pack that is present and broken
    /// helps nobody.
    #[must_use]
    pub const fn is_installable(&self) -> bool {
        matches!(self, Self::NotFound { .. })
    }

    /// The download that would solve this for `language`: of a dictionary that is not
    /// there, or of a damaged one that was installed by this program.
    #[must_use]
    pub fn solved_by_installing(&self, language: &str) -> Option<&'static CataloguePack> {
        match self {
            Self::NotFound { .. } => catalogue::find(language),
            Self::NotInNamedFolder { .. } => None,
            Self::Incomplete { missing: file, .. }
            | Self::Unreadable { path: file, .. }
            | Self::Malformed { path: file, .. } => reinstallable(file),
        }
    }
}

/// Directories to look in, and the packs found in them.
#[derive(Debug, Clone, Default)]
pub struct PackRegistry {
    /// `language` -> a directory or an `.aff`/`.dic` stem named in config.
    overrides: Vec<(String, PathBuf)>,
    /// Searched in order after the overrides.
    search_paths: Vec<PathBuf>,
    /// Those of them the config names. Any other may well be missing: no system has all
    /// the folders a dictionary can be in.
    named: Vec<PathBuf>,
}

/// Where `lang-check` installs packs it fetches.
///
/// Beside the workspace databases, under the same `language-check` directory,
/// so everything the tool writes for a user lives in one place.
#[must_use]
pub fn managed_dir() -> Option<PathBuf> {
    dirs::data_dir().map(|d| d.join("language-check").join("dictionaries"))
}

/// The download that replaces the dictionary file at `file`, if it is one this program
/// installs. Any other file is not ours to replace, and installing would leave it there.
#[must_use]
pub fn reinstallable(file: &Path) -> Option<&'static CataloguePack> {
    installed_in(file, managed_dir().as_deref())
}

fn installed_in(file: &Path, managed: Option<&Path>) -> Option<&'static CataloguePack> {
    let stem = file.file_stem()?.to_str()?;
    (file.parent() == Some(managed?))
        .then(|| catalogue::CATALOGUE.iter().find(|pack| pack.stem == stem))
        .flatten()
}

/// Directories the platform's own spell checkers keep dictionaries in.
///
/// Listed so a pack the user already installed through their package manager
/// is found rather than downloaded a second time.
#[must_use]
pub fn system_dirs() -> Vec<PathBuf> {
    let mut dirs_out: Vec<PathBuf> = Vec::new();

    #[cfg(target_os = "macos")]
    {
        if let Some(home) = dirs::home_dir() {
            dirs_out.push(home.join("Library/Spelling"));
        }
        dirs_out.push(PathBuf::from("/Library/Spelling"));
        dirs_out.push(PathBuf::from("/System/Library/Spelling"));
    }

    #[cfg(target_os = "windows")]
    {
        // Windows has no shared convention; LibreOffice keeps its own, and a
        // user who wants one elsewhere names it in config.
        if let Some(data) = dirs::data_dir() {
            dirs_out.push(data.join("hunspell"));
        }
    }

    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        dirs_out.push(PathBuf::from("/usr/share/hunspell"));
        dirs_out.push(PathBuf::from("/usr/share/myspell"));
        dirs_out.push(PathBuf::from("/usr/share/myspell/dicts"));
        dirs_out.push(PathBuf::from("/usr/local/share/hunspell"));
        if let Some(home) = dirs::home_dir() {
            dirs_out.push(home.join(".local/share/hunspell"));
        }
    }

    dirs_out
}

impl PackRegistry {
    /// A registry searching the managed directory and the system ones.
    #[must_use]
    pub fn new() -> Self {
        let mut search_paths = Vec::new();
        // The managed directory first: a pack the user asked us to install
        // beats a stale system one.
        search_paths.extend(managed_dir());
        search_paths.extend(system_dirs());
        Self {
            overrides: Vec::new(),
            search_paths,
            named: Vec::new(),
        }
    }

    /// Point one language at a directory or an explicit `.aff`/`.dic` stem.
    ///
    /// An override wins over everything, including a pack we installed, so a
    /// user can pin a dictionary they prefer and know it is the one in use.
    #[must_use]
    pub fn with_override(mut self, language: &str, path: impl Into<PathBuf>) -> Self {
        self.overrides.push((normalise_tag(language), path.into()));
        self
    }

    /// Add the directories a config names, searched in the order given, after the
    /// overrides and before the defaults.
    #[must_use]
    pub fn with_search_paths<P: Into<PathBuf>>(
        mut self,
        paths: impl IntoIterator<Item = P>,
    ) -> Self {
        self.named = paths.into_iter().map(Into::into).collect();
        self.search_paths.splice(0..0, self.named.iter().cloned());
        self
    }

    /// Replace the default search paths entirely. For tests, and for a
    /// deployment that wants nothing but what it names.
    #[must_use]
    pub fn with_only_search_paths(mut self, paths: Vec<PathBuf>) -> Self {
        self.search_paths = paths;
        self
    }

    /// The directories this registry would look in, in order.
    #[must_use]
    pub fn search_paths(&self) -> &[PathBuf] {
        &self.search_paths
    }

    /// Find the pack for `language`, or say precisely why there is none.
    ///
    /// `language` is a BCP-47 tag. Hunspell packs are named with an underscore
    /// and are often more specific than the tag asked for -- `he` is shipped
    /// as `he_IL` -- so an exact match is tried first, then the primary subtag
    /// alone, then any pack whose primary subtag agrees.
    /// A registry built the way the Hunspell engine's is.
    ///
    /// Shared so the engine and the check cache cannot disagree about which
    /// packs are in play -- the cache has to look at exactly what the engine
    /// would find, or it will serve an answer from before a pack was there.
    #[must_use]
    pub fn for_hunspell(config: &crate::config::HunspellConfig) -> Self {
        let mut registry = Self::new().with_search_paths(&config.search_paths);
        for (language, path) in &config.dictionary_paths {
            registry = registry.with_override(language, path);
        }
        registry
    }

    /// A value that changes when the packs available for `languages` do.
    ///
    /// Read by the check cache. Installing a dictionary changes neither the
    /// document nor the config, so without this the stored result from before
    /// the install still applied -- and a language the user had just made
    /// readable went on being reported as unreadable until they edited
    /// something.
    ///
    /// Size and modification time are in it as well as the path, so replacing
    /// a pack in place counts as a change.
    #[must_use]
    pub fn fingerprint(&self, languages: &[String]) -> u64 {
        let mut parts: Vec<String> = Vec::new();

        if languages.is_empty() {
            // Discovery mode: any pack in any of the folders may be used, so what they hold
            // is what matters. An override may be a stem, which stands beside its files.
            let overrides = self.overrides.iter().filter_map(|(_, path)| {
                if path.is_dir() {
                    Some(path.as_path())
                } else {
                    path.parent()
                }
            });
            for dir in self
                .search_paths
                .iter()
                .map(PathBuf::as_path)
                .chain(overrides)
            {
                parts.extend(crate::file_stamp::of_folder(dir, false));
            }
        } else {
            for language in languages {
                match self.resolve(language) {
                    Ok(pack) => parts.push(format!(
                        "{language}={}|{}|{}",
                        pack.stem,
                        crate::file_stamp::of_file(&pack.aff),
                        crate::file_stamp::of_file(&pack.dic),
                    )),
                    Err(_) => parts.push(format!("{language}=none")),
                }
            }
        }

        crate::hashing::stable_hash(&parts.join("\x1e"))
    }

    /// The dictionary named for `tag`, or else for its language: one named for `de` is
    /// for `de_DE` too, and the other way round.
    fn override_for(&self, tag: &str) -> Option<&Path> {
        let primary = tag.split('_').next().unwrap_or(tag);
        let named = |wanted: &str| self.overrides.iter().find(|(lang, _)| lang == wanted);
        named(tag)
            .or_else(|| named(primary))
            .or_else(|| {
                // Sorted, so the choice among regions is the same every run.
                self.overrides
                    .iter()
                    .filter(|(lang, _)| tag == primary && lang.split('_').next() == Some(primary))
                    .min_by(|a, b| a.0.cmp(&b.0))
            })
            .map(|(_, path)| path.as_path())
    }

    pub fn resolve(&self, language: &str) -> Result<ResolvedPack, PackError> {
        let tag = normalise_tag(language);

        if let Some(path) = self.override_for(&tag) {
            return resolve_override(language, path);
        }

        let mut searched = Vec::new();
        let mut closed = Vec::new();
        for dir in &self.search_paths {
            if !dir.is_dir() {
                continue;
            }
            let stem = match find_stem(dir, &tag) {
                Ok(stem) => stem,
                Err(error) => {
                    closed.push((dir.clone(), error.to_string()));
                    continue;
                }
            };
            searched.push(dir.clone());
            if let Some(stem) = stem {
                let source = if managed_dir().is_some_and(|m| dir.starts_with(&m)) {
                    PackSource::Managed
                } else {
                    PackSource::System
                };
                return complete_pair(language, dir, &stem, source);
            }
        }

        Err(PackError::NotFound {
            language: language.to_string(),
            searched,
            absent: self
                .named
                .iter()
                .filter(|dir| !dir.is_dir())
                .cloned()
                .collect(),
            closed,
        })
    }

    /// Every language this registry can resolve, for the inspector and for
    /// `language-check packs list`.
    #[must_use]
    pub fn installed(&self) -> Vec<ResolvedPack> {
        let mut found: Vec<ResolvedPack> = Vec::new();
        for dir in &self.search_paths {
            let Ok(entries) = std::fs::read_dir(dir) else {
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if path.extension().is_some_and(|e| e == "aff")
                    && let Some(stem) = path.file_stem().and_then(|s| s.to_str())
                {
                    let source = if managed_dir().is_some_and(|m| dir.starts_with(&m)) {
                        PackSource::Managed
                    } else {
                        PackSource::System
                    };
                    if let Ok(pack) = complete_pair(stem, dir, stem, source)
                        && !found.iter().any(|p| p.stem == pack.stem)
                    {
                        found.push(pack);
                    }
                }
            }
        }
        found.sort_by(|a, b| a.stem.cmp(&b.stem));
        found
    }
}

/// `en-GB` and `en_GB` name the same pack; compare them the same way.
fn normalise_tag(language: &str) -> String {
    language.replace('-', "_").to_ascii_lowercase()
}

/// An override may name a directory, or an `.aff`/`.dic` stem, or either file
/// of the pair. All three are what a user reaches for, so all three work.
fn resolve_override(language: &str, path: &Path) -> Result<ResolvedPack, PackError> {
    let tag = normalise_tag(language);
    if path.is_dir() {
        let stem = find_stem(path, &tag).map_err(|error| PackError::Unreadable {
            path: path.to_path_buf(),
            detail: error.to_string(),
        })?;
        return stem.map_or_else(
            || {
                Err(PackError::NotInNamedFolder {
                    language: language.to_string(),
                    folder: path.to_path_buf(),
                })
            },
            |stem| complete_pair(language, path, &stem, PackSource::Configured),
        );
    }

    // A file, or a stem with no extension.
    let stem_path = if matches!(
        path.extension().and_then(|e| e.to_str()),
        Some("aff" | "dic")
    ) {
        path.with_extension("")
    } else {
        path.to_path_buf()
    };
    let dir = stem_path.parent().unwrap_or_else(|| Path::new("."));
    let stem = stem_path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .to_string();
    complete_pair(language, dir, &stem, PackSource::Configured)
}

/// The best-matching pack stem in `dir`, if one is there.
///
/// # Errors
///
/// When the folder cannot be listed.
fn find_stem(dir: &Path, tag: &str) -> std::io::Result<Option<String>> {
    let mut stems: Vec<String> = std::fs::read_dir(dir)?
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            (path.extension()? == "aff")
                .then(|| path.file_stem()?.to_str().map(str::to_string))
                .flatten()
        })
        .collect();
    stems.sort();
    Ok(best_stem(&stems, tag))
}

/// The one of `stems`, which are sorted, that fits `tag` best.
fn best_stem(stems: &[String], tag: &str) -> Option<String> {
    // Exact: `he_il` for `he_il`.
    if let Some(hit) = stems.iter().find(|s| normalise_tag(s) == tag) {
        return Some(hit.clone());
    }
    // The tag's primary subtag as a whole stem: `la` for `la_la`.
    let primary = tag.split('_').next().unwrap_or(tag);
    if let Some(hit) = stems.iter().find(|s| normalise_tag(s) == primary) {
        return Some(hit.clone());
    }
    // Any pack of the same language: `he_il` for `he`. Sorted, so the choice
    // is the same on every machine rather than whatever the directory yields.
    stems
        .iter()
        .find(|s| {
            normalise_tag(s)
                .split('_')
                .next()
                .is_some_and(|p| p == primary)
        })
        .cloned()
}

/// Both halves of a pair, or a report of which half is missing.
fn complete_pair(
    language: &str,
    dir: &Path,
    stem: &str,
    source: PackSource,
) -> Result<ResolvedPack, PackError> {
    let aff = dir.join(format!("{stem}.aff"));
    let dic = dir.join(format!("{stem}.dic"));
    for path in [&aff, &dic] {
        if !path.is_file() {
            return Err(PackError::Incomplete {
                language: language.to_string(),
                missing: path.clone(),
            });
        }
    }
    Ok(ResolvedPack {
        language: language.to_string(),
        stem: stem.to_string(),
        aff,
        dic,
        source,
    })
}

/// Something wrong with a pack that does not stop it being used.
///
/// Separate from [`PackError`] because the two need opposite handling: an
/// error means the language goes unchecked, a warning means it is checked and
/// something about the pack is worth saying out loud.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackWarning {
    pub path: PathBuf,
    pub detail: String,
}

impl fmt::Display for PackWarning {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.path.display(), self.detail)
    }
}

/// What validation found.
#[derive(Debug, Clone)]
pub struct PackReport {
    pub pack: ResolvedPack,
    /// Entries counted in the `.dic`, which is not always what it declares.
    pub entries: usize,
    pub warnings: Vec<PackWarning>,
    /// What [`cut_off`] says of the `.dic`; it is among the warnings too.
    pub cut_off: Option<String>,
}

/// One entry in how many may be missing from the declared count before it is
/// worth mentioning.
///
/// Real dictionaries disagree with their own header: Hspell's Hebrew declares
/// 469,509 and carries 469,750, the Latin pack declares 129,290 and carries
/// 129,285. Hunspell treats the number as a hint for sizing a table, so this
/// cannot be an invariant -- enforcing it would reject both. A large gap still
/// suggests a truncated download, which is the case worth catching.
const COUNT_DRIFT: usize = 20;

/// The number of entries the first line of `dic` states.
fn declared_count(dic: &str) -> Option<usize> {
    let header = dic.lines().next()?.trim_start_matches('\u{feff}');
    header.split_whitespace().next()?.parse().ok()
}

/// What to say of a `.dic` with far fewer entries than it states, or `None`.
///
/// It loads like any other, and then every word that was in the lost part is a
/// misspelling.
#[must_use]
pub fn cut_off(dic: &str) -> Option<String> {
    let declared = declared_count(dic)?;
    let carried = dic.lines().skip(1).filter(|l| !l.trim().is_empty()).count();
    let lost = declared.saturating_sub(carried);
    (lost > declared / COUNT_DRIFT).then(|| {
        format!(
            "it states {declared} entries and has {carried}, so the end of the file is \
             probably missing"
        )
    })
}

/// What [`examine`] says of a pack: why it is unusable, or what is wrong with it.
type Finding = Result<Option<String>, String>;

/// The stamps of a pack's two files, and what was found in them then.
type Examined = ([String; 2], Finding);

/// Whether `pack` can be used, and what is wrong with it if it can.
///
/// The answer is kept while the files stay the same: the config is examined again
/// after every pause in typing, and a folder can hold dozens of dictionaries.
///
/// # Errors
///
/// The reason it cannot be used, as [`validate`] gives it.
pub fn examine(pack: &ResolvedPack) -> Finding {
    // Of each pack the last answer alone: a file can have the size and the time of
    // one it had before, when it is written several times within a tick of the clock.
    static KNOWN: Mutex<BTreeMap<[PathBuf; 2], Examined>> = Mutex::new(BTreeMap::new());
    let files = [pack.aff.clone(), pack.dic.clone()];
    let stamps = [&pack.aff, &pack.dic].map(|path| crate::file_stamp::of_file(path));
    let known = || KNOWN.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some((_, finding)) = known().get(&files).filter(|(seen, _)| *seen == stamps) {
        return finding.clone();
    }
    let finding = match validate(pack) {
        Ok(report) => Ok(report.cut_off),
        // Permissions can change without the size or the time of a file doing so.
        Err(error @ PackError::Unreadable { .. }) => return Err(error.to_string()),
        Err(error) => Err(error.to_string()),
    };
    known().insert(files, (stamps, finding.clone()));
    finding
}

/// How many `.dic` entries to feed back through the loaded dictionary.
///
/// The parser accepting a file does not mean the affix rules survived it. A
/// word taken from the dictionary's own list must be spelled correctly by the
/// dictionary that contains it; if it is not, something is wrong that no
/// amount of structural checking would have found.
const SELFTEST_SAMPLE: usize = 64;

/// Check a pack completely, before anything depends on it.
///
/// Run at install time rather than at first use, so a pack that downloads
/// cleanly and then will not load fails while the user is looking at the
/// install rather than three keystrokes into a paragraph.
///
/// # Errors
///
/// Returns [`PackError`] when the pack cannot be used at all: a path that is
/// not a readable file, a `.dic` without its entry count, a file the parser
/// rejects, or a dictionary that misspells its own entries.
pub fn validate(pack: &ResolvedPack) -> Result<PackReport, PackError> {
    let mut warnings = Vec::new();

    let (aff, dic) = read(pack)?;

    // The .dic opens with its entry count. A file that does not is either not
    // a dictionary or has lost its head.
    let mut lines = dic.lines();
    let header = lines
        .next()
        .unwrap_or_default()
        .trim_start_matches('\u{feff}');
    if declared_count(&dic).is_none() {
        return Err(PackError::Malformed {
            path: pack.dic.clone(),
            detail: format!(
                "the first line should be the entry count, and reads {:?}",
                header.chars().take(40).collect::<String>()
            ),
        });
    }

    let entries: Vec<&str> = lines.filter(|l| !l.trim().is_empty()).collect();
    let counted = entries.len();
    let cut_off = cut_off(&dic);
    if let Some(detail) = &cut_off {
        warnings.push(PackWarning {
            path: pack.dic.clone(),
            detail: detail.clone(),
        });
    }

    // Encoding is declared in the .aff. Without it Hunspell assumes Latin-1,
    // which is wrong for every language this engine exists to serve.
    if !aff.lines().any(|l| l.trim_start().starts_with("SET ")) {
        warnings.push(PackWarning {
            path: pack.aff.clone(),
            detail: "no SET line, so the encoding is assumed rather than declared".to_string(),
        });
    }

    let dictionary = spellbook::Dictionary::new(&aff, &dic).map_err(|e| PackError::Malformed {
        path: pack.aff.clone(),
        detail: e.to_string(),
    })?;

    // The dictionary must agree with itself.
    let step = (counted / SELFTEST_SAMPLE).max(1);
    let mut checked = 0usize;
    let mut rejected = Vec::new();
    for entry in entries.iter().step_by(step).take(SELFTEST_SAMPLE) {
        // An entry is `word/FLAGS`, sometimes with a morphological field after
        // a tab; only the stem is a word.
        let word = entry.split(['/', '\t']).next().unwrap_or_default().trim();
        if word.is_empty() || word.starts_with('#') {
            continue;
        }
        checked += 1;
        if !dictionary.check(word) {
            rejected.push(word.to_string());
        }
    }
    if checked > 0 && rejected.len() * 2 > checked {
        return Err(PackError::Malformed {
            path: pack.dic.clone(),
            detail: format!(
                "the dictionary rejects its own entries ({} of {checked} sampled, \
                 including {:?}); the affix rules do not match the word list",
                rejected.len(),
                rejected.iter().take(3).collect::<Vec<_>>()
            ),
        });
    }

    Ok(PackReport {
        pack: pack.clone(),
        entries: counted,
        warnings,
        cut_off,
    })
}

/// Both halves of a pack as text, `.aff` first.
///
/// The `.aff` names the encoding of the two, and many a pack still has one from
/// before UTF-8: the German one is ISO 8859-1.
///
/// # Errors
///
/// Returns [`PackError::Unreadable`] when a file cannot be read or is not in the
/// encoding it should be.
pub fn read(pack: &ResolvedPack) -> Result<(String, String), PackError> {
    let aff = read_pack_file(&pack.aff)?;
    let dic = read_pack_file(&pack.dic)?;
    let encoding = declared_encoding(&aff).map_err(|name| PackError::Unreadable {
        path: pack.aff.clone(),
        detail: format!("written in {name}, an encoding this build cannot read"),
    })?;
    Ok((
        decode(&pack.aff, &aff, encoding)?,
        decode(&pack.dic, &dic, encoding)?,
    ))
}

/// The encoding the `SET` line of an `.aff` names, UTF-8 without one, or the name when
/// it is of none we know.
fn declared_encoding(aff: &[u8]) -> Result<&'static encoding_rs::Encoding, String> {
    let named = aff
        .split(|&byte| byte == b'\n')
        .find_map(|line| line.trim_ascii().strip_prefix(b"SET "));
    let Some(name) = named.map(|name| String::from_utf8_lossy(name.trim_ascii())) else {
        return Ok(encoding_rs::UTF_8);
    };
    // Hunspell writes `microsoft-cp1251` for what the web calls `cp1251`.
    let label = name.strip_prefix("microsoft-").unwrap_or(&name);
    encoding_rs::Encoding::for_label(label.as_bytes()).ok_or_else(|| name.to_string())
}

fn decode(
    path: &Path,
    bytes: &[u8],
    encoding: &'static encoding_rs::Encoding,
) -> Result<String, PackError> {
    encoding
        .decode_without_bom_handling_and_without_replacement(bytes)
        .map(std::borrow::Cow::into_owned)
        .ok_or_else(|| PackError::Unreadable {
            path: path.to_path_buf(),
            detail: format!(
                "not valid {}, the encoding it should be in",
                encoding.name()
            ),
        })
}

/// Read one half of a pack, saying which path failed and how.
///
/// Checked rather than assumed: a resolved path can still be a directory, a
/// symlink to nothing, unreadable, or empty, and each of those produces a
/// different unhelpful error further down if it is not caught here.
fn read_pack_file(path: &Path) -> Result<Vec<u8>, PackError> {
    let metadata = std::fs::metadata(path).map_err(|e| PackError::Unreadable {
        path: path.to_path_buf(),
        detail: e.to_string(),
    })?;
    if !metadata.is_file() {
        return Err(PackError::Unreadable {
            path: path.to_path_buf(),
            detail: "not a regular file".to_string(),
        });
    }
    if metadata.len() == 0 {
        return Err(PackError::Unreadable {
            path: path.to_path_buf(),
            detail: "the file is empty".to_string(),
        });
    }
    std::fs::read(path).map_err(|e| PackError::Unreadable {
        path: path.to_path_buf(),
        detail: e.to_string(),
    })
}

#[cfg(test)]
mod tests {

    #[test]
    fn the_fingerprint_changes_when_a_pack_appears() {
        // Installing a dictionary changes neither the document nor the
        // config, so this is the only thing that can tell the check cache
        // that a language has become readable.
        let dir = std::env::temp_dir().join(format!("lc_packfp_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let registry = PackRegistry::new().with_only_search_paths(vec![dir.clone()]);
        let asked = vec!["he".to_string()];

        let before = registry.fingerprint(&asked);
        std::fs::write(dir.join("he_IL.aff"), "SET UTF-8\n").unwrap();
        std::fs::write(dir.join("he_IL.dic"), "1\nword\n").unwrap();
        let after = registry.fingerprint(&asked);

        assert_ne!(before, after, "a newly installed pack went unnoticed");

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn the_fingerprint_is_stable_while_nothing_changes() {
        // Otherwise every check would miss the cache and the whole stored
        // result would be pointless.
        let dir = std::env::temp_dir().join(format!("lc_packfp_stable_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("he_IL.aff"), "SET UTF-8\n").unwrap();
        std::fs::write(dir.join("he_IL.dic"), "1\nword\n").unwrap();
        let registry = PackRegistry::new().with_only_search_paths(vec![dir.clone()]);
        let asked = vec!["he".to_string()];

        assert_eq!(registry.fingerprint(&asked), registry.fingerprint(&asked));

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn replacing_a_pack_in_place_counts_as_a_change() {
        // The path is the same, so the path alone would say nothing changed.
        let dir = std::env::temp_dir().join(format!("lc_packfp_replace_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("he_IL.aff"), "SET UTF-8\n").unwrap();
        std::fs::write(dir.join("he_IL.dic"), "1\nword\n").unwrap();
        let registry = PackRegistry::new().with_only_search_paths(vec![dir.clone()]);
        let asked = vec!["he".to_string()];

        let before = registry.fingerprint(&asked);
        std::fs::write(dir.join("he_IL.dic"), "2\nword\nanother\n").unwrap();
        assert_ne!(before, registry.fingerprint(&asked));

        std::fs::remove_dir_all(&dir).ok();
    }
    use super::*;

    /// A directory holding the named `.aff`/`.dic` stems, plus any lone files.
    fn pack_dir(stems: &[&str], lone: &[&str]) -> tempfile::TempDir {
        let dir = tempfile::tempdir().expect("temp dir");
        for stem in stems {
            std::fs::write(dir.path().join(format!("{stem}.aff")), "SET UTF-8\n").unwrap();
            std::fs::write(dir.path().join(format!("{stem}.dic")), "1\nword\n").unwrap();
        }
        for name in lone {
            std::fs::write(dir.path().join(name), "").unwrap();
        }
        dir
    }

    fn registry(dir: &tempfile::TempDir) -> PackRegistry {
        PackRegistry::new().with_only_search_paths(vec![dir.path().to_path_buf()])
    }

    #[test]
    fn an_exact_tag_wins() {
        let dir = pack_dir(&["en_GB", "en_US"], &[]);
        assert_eq!(registry(&dir).resolve("en-GB").unwrap().stem, "en_GB");
    }

    #[test]
    fn a_bare_tag_finds_the_regional_pack_it_is_shipped_as() {
        // Hspell ships Hebrew as he_IL; a document that says `lang: "he"` has
        // to find it or the language is unsupported for no good reason.
        let dir = pack_dir(&["he_IL"], &[]);
        let pack = registry(&dir).resolve("he").unwrap();
        assert_eq!(pack.stem, "he_IL");
        assert_eq!(pack.language, "he");
    }

    #[test]
    fn a_bare_stem_is_found_for_a_bare_tag() {
        let dir = pack_dir(&["la"], &[]);
        assert_eq!(registry(&dir).resolve("la").unwrap().stem, "la");
    }

    #[test]
    fn a_bare_stem_beats_a_regional_one_for_a_bare_tag() {
        let dir = pack_dir(&["la", "la_LA"], &[]);
        assert_eq!(registry(&dir).resolve("la").unwrap().stem, "la");
    }

    #[test]
    fn the_choice_among_regional_packs_is_the_same_every_run() {
        // Directory order is not stable, and a checker that picks en_AU on one
        // machine and en_ZA on another is not reproducible.
        let dir = pack_dir(&["en_ZA", "en_AU", "en_CA"], &[]);
        for _ in 0..8 {
            assert_eq!(registry(&dir).resolve("en").unwrap().stem, "en_AU");
        }
    }

    #[test]
    fn a_language_with_no_pack_says_where_it_looked() {
        let dir = pack_dir(&["en_GB"], &[]);
        let err = registry(&dir).resolve("he").unwrap_err();
        assert!(err.is_installable(), "a missing pack is installable");
        let message = err.to_string();
        assert!(message.contains("\"he\""), "{message}");
        assert!(
            message.contains(&dir.path().display().to_string()),
            "{message}"
        );
    }

    #[test]
    fn half_a_pack_is_not_a_missing_one() {
        // An .aff with no .dic is a broken install, not an absent one, and
        // offering to download over it would hide the real problem.
        let dir = pack_dir(&[], &["he_IL.aff"]);
        let err = registry(&dir).resolve("he").unwrap_err();
        assert!(matches!(err, PackError::Incomplete { .. }), "{err}");
        assert!(!err.is_installable());
        assert!(err.to_string().contains("he_IL.dic"), "{err}");
    }

    #[test]
    fn an_override_beats_every_search_path() {
        let installed = pack_dir(&["he_IL"], &[]);
        let preferred = pack_dir(&["he_IL"], &[]);
        let pack = registry(&installed)
            .with_override("he", preferred.path())
            .resolve("he")
            .unwrap();
        assert_eq!(pack.source, PackSource::Configured);
        assert!(pack.aff.starts_with(preferred.path()), "{:?}", pack.aff);
    }

    #[test]
    fn an_override_for_a_language_is_for_its_regions_too() {
        let dir = pack_dir(&["de_DE", "de_AT"], &[]);
        let named = |keys: &[&str]| {
            let start = PackRegistry::new().with_only_search_paths(Vec::new());
            keys.iter().fold(start, |registry, key| {
                registry.with_override(key, dir.path().join(key.replace('-', "_") + "_x"))
            })
        };
        // The files do not exist, so the error says which override was taken.
        let taken = |keys: &[&str], wanted: &str| match named(keys).resolve(wanted) {
            Err(PackError::Incomplete { missing, .. }) => {
                missing.file_stem().unwrap().to_str().unwrap().to_string()
            }
            other => format!("{other:?}").chars().take(8).collect(),
        };
        assert_eq!(taken(&["de"], "de-DE"), "de_x");
        assert_eq!(taken(&["de-DE", "de-AT"], "de"), "de_AT_x");
        assert_eq!(taken(&["de", "de-DE"], "de-DE"), "de_DE_x");
        // Austrian is not checked with a dictionary named for Germany.
        assert_eq!(taken(&["de-DE"], "de-AT"), "Err(NotF");
        assert_eq!(taken(&["de"], "fr"), "Err(NotF");
    }

    #[test]
    fn an_override_may_name_a_directory_a_stem_or_either_file() {
        let dir = pack_dir(&["he_IL"], &[]);
        let stem = dir.path().join("he_IL");
        for form in [
            dir.path().to_path_buf(),
            stem.clone(),
            stem.with_extension("aff"),
            stem.with_extension("dic"),
        ] {
            let pack = PackRegistry::new()
                .with_only_search_paths(Vec::new())
                .with_override("he", &form)
                .resolve("he")
                .unwrap_or_else(|e| panic!("override {form:?} did not resolve: {e}"));
            assert_eq!(pack.stem, "he_IL");
            assert_eq!(pack.source, PackSource::Configured);
        }
    }

    #[test]
    fn an_override_pointing_nowhere_reports_the_path_it_was_given() {
        let missing = PathBuf::from("/nonexistent/dictionaries/he_IL");
        let err = PackRegistry::new()
            .with_only_search_paths(Vec::new())
            .with_override("he", &missing)
            .resolve("he")
            .unwrap_err();
        assert!(matches!(err, PackError::Incomplete { .. }), "{err}");
        assert!(err.to_string().contains("he_IL"), "{err}");
    }

    #[test]
    fn an_earlier_search_path_wins() {
        let first = pack_dir(&["he_IL"], &[]);
        let second = pack_dir(&["he_IL"], &[]);
        let pack = PackRegistry::new()
            .with_only_search_paths(vec![
                first.path().to_path_buf(),
                second.path().to_path_buf(),
            ])
            .resolve("he")
            .unwrap();
        assert!(pack.aff.starts_with(first.path()));
    }

    #[test]
    fn the_folders_a_config_names_are_searched_in_its_order() {
        let first = pack_dir(&["he_IL"], &[]);
        let second = pack_dir(&["he_IL"], &[]);
        let config = crate::config::HunspellConfig {
            search_paths: [&first, &second]
                .map(|dir| dir.path().to_string_lossy().into_owned())
                .to_vec(),
            ..Default::default()
        };
        let pack = PackRegistry::for_hunspell(&config).resolve("he").unwrap();
        assert!(pack.aff.starts_with(first.path()), "{pack:?}");
    }

    #[test]
    fn a_folder_the_config_names_and_nobody_has_is_told() {
        let start = || PackRegistry::new().with_only_search_paths(Vec::new());
        let err = start()
            .with_search_paths(["/nonexistent/packs"])
            .resolve("he")
            .unwrap_err();
        assert!(err.to_string().contains("/nonexistent/packs"), "{err}");
        // A folder of the platform that is not there is nothing to tell.
        let err = start()
            .with_only_search_paths(vec![PathBuf::from("/nonexistent/system")])
            .resolve("he")
            .unwrap_err();
        assert!(!err.to_string().contains("/nonexistent"), "{err}");
    }

    #[test]
    fn a_named_folder_without_the_language_is_not_solved_by_installing() {
        let dir = pack_dir(&["la"], &[]);
        let err = PackRegistry::new()
            .with_override("he", dir.path())
            .resolve("he")
            .unwrap_err();
        assert!(!err.is_installable(), "{err}");
        assert!(err.to_string().contains("dictionary_paths"), "{err}");
    }

    #[test]
    fn listing_installed_packs_reports_each_stem_once() {
        let first = pack_dir(&["he_IL", "la"], &[]);
        let second = pack_dir(&["he_IL", "en_GB"], &[]);
        let installed = PackRegistry::new()
            .with_only_search_paths(vec![
                first.path().to_path_buf(),
                second.path().to_path_buf(),
            ])
            .installed();
        let stems: Vec<&str> = installed.iter().map(|p| p.stem.as_str()).collect();
        assert_eq!(stems, vec!["en_GB", "he_IL", "la"]);
    }

    #[test]
    fn a_missing_directory_is_skipped_rather_than_fatal() {
        let dir = pack_dir(&["he_IL"], &[]);
        let pack = PackRegistry::new()
            .with_only_search_paths(vec![
                PathBuf::from("/nonexistent/one"),
                dir.path().to_path_buf(),
            ])
            .resolve("he")
            .unwrap();
        assert_eq!(pack.stem, "he_IL");
    }

    #[test]
    fn tags_compare_without_case_or_separator() {
        let dir = pack_dir(&["en_GB"], &[]);
        for tag in ["en-GB", "en_gb", "EN-gb", "en_GB"] {
            assert_eq!(registry(&dir).resolve(tag).unwrap().stem, "en_GB", "{tag}");
        }
    }

    // ── validation ─────────────────────────────────────────────────────────

    /// A pack whose halves are written verbatim, so a test can break one.
    fn raw_pack(aff: &str, dic: &str) -> (tempfile::TempDir, ResolvedPack) {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("xx.aff"), aff).unwrap();
        std::fs::write(dir.path().join("xx.dic"), dic).unwrap();
        let pack = ResolvedPack {
            language: "xx".to_string(),
            stem: "xx".to_string(),
            aff: dir.path().join("xx.aff"),
            dic: dir.path().join("xx.dic"),
            source: PackSource::Managed,
        };
        (dir, pack)
    }

    const GOOD_AFF: &str = "SET UTF-8\n";
    const GOOD_DIC: &str = "3\nalpha\nbeta\ngamma\n";

    #[test]
    fn a_sound_pack_validates_without_warnings() {
        let (_dir, pack) = raw_pack(GOOD_AFF, GOOD_DIC);
        let report = validate(&pack).expect("should validate");
        assert_eq!(report.entries, 3);
        assert_eq!(
            report.warnings,
            Vec::new(),
            "a sound pack has nothing to report"
        );
    }

    #[test]
    fn a_dic_without_its_entry_count_is_malformed() {
        // Not a dictionary, or one that lost its head to a bad download.
        let (_dir, pack) = raw_pack(GOOD_AFF, "alpha\nbeta\n");
        let err = validate(&pack).unwrap_err();
        assert!(matches!(err, PackError::Malformed { .. }), "{err}");
        assert!(err.to_string().contains("entry count"), "{err}");
    }

    #[test]
    fn an_affix_file_the_parser_rejects_names_the_file() {
        // The real defect: the 2013 Latin pack says SFK where SFX belongs, so
        // its header promises 129 rows and the parser finds 2. Hunspell skips
        // the unknown line; Nuspell and this do not.
        let (_dir, pack) = raw_pack("SET UTF-8\nSFX k Y 129\nSFK k idis idos idis\n", GOOD_DIC);
        let err = validate(&pack).unwrap_err();
        assert!(matches!(err, PackError::Malformed { .. }), "{err}");
        assert!(err.to_string().contains("xx.aff"), "{err}");
    }

    #[test]
    fn a_truncated_dic_is_flagged_without_being_rejected() {
        // Still usable, and the user should know a third of the words are gone.
        let mut dic = String::from("300\n");
        for i in 0..100 {
            use std::fmt::Write as _;
            let _ = writeln!(dic, "word{i}a");
        }
        let (_dir, pack) = raw_pack(GOOD_AFF, &dic);
        let report = validate(&pack).expect("a short file is still a usable one");
        assert_eq!(report.entries, 100);
        assert_eq!(report.warnings.len(), 1, "{:?}", report.warnings);
        assert!(
            report.warnings[0].detail.contains("missing"),
            "{:?}",
            report.warnings
        );
    }

    #[test]
    fn more_entries_than_stated_is_no_damage() {
        assert_eq!(cut_off("2\none\ntwo\nthree\nfour\n"), None);
        assert_eq!(cut_off("0\none\n"), None);
        assert!(cut_off(&format!("{}\none\n", usize::MAX)).is_some());
    }

    #[test]
    fn a_repaired_pack_is_examined_again() {
        let (_dir, pack) = raw_pack("SET UTF-8\n", "100\none\ntwo\n");
        let first = std::fs::metadata(&pack.dic).unwrap().modified().unwrap();
        assert!(examine(&pack).unwrap().unwrap().contains("missing"));
        std::fs::write(&pack.dic, "2\none\ntwo\n").unwrap();
        assert_eq!(examine(&pack), Ok(None));
        std::fs::write(&pack.dic, "not a count\n").unwrap();
        // As long as the first, and written in the same tick of a coarse clock.
        let written = std::fs::File::options()
            .write(true)
            .open(&pack.dic)
            .unwrap();
        written.set_modified(first).unwrap();
        assert!(examine(&pack).is_err());
    }

    #[test]
    fn only_a_pack_this_program_installs_is_replaced() {
        let managed = Path::new("/data/dictionaries");
        let found = |file: &str| installed_in(Path::new(file), Some(managed)).map(|p| p.language);
        assert_eq!(found("/data/dictionaries/de_DE.dic"), Some("de"));
        assert_eq!(found("/data/dictionaries/zxx.dic"), None);
        assert_eq!(found("/usr/share/hunspell/de_DE.dic"), None);
        assert!(installed_in(Path::new("de_DE.dic"), None).is_none());
    }

    #[cfg(unix)]
    #[test]
    fn a_folder_that_cannot_be_listed_is_named() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = pack_dir(&["la"], &[]);
        let mode = |mode| {
            std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(mode)).unwrap();
        };
        mode(0o000);
        // An administrator can list it all the same.
        let closed = std::fs::read_dir(dir.path()).is_err();
        let searched = registry(&dir).resolve("la");
        let named = PackRegistry::new()
            .with_override("la", dir.path())
            .resolve("la");
        mode(0o755);
        if closed {
            let said = searched.unwrap_err().to_string();
            let folder = format!("cannot read the folder {}", dir.path().display());
            assert!(said.contains(&folder), "{said}");
            assert!(
                matches!(named, Err(PackError::Unreadable { .. })),
                "{named:?}"
            );
        }
    }

    #[test]
    fn a_small_count_disagreement_is_not_worth_mentioning() {
        // Every real dictionary disagrees with its own header a little.
        let mut dic = String::from("100\n");
        for i in 0..99 {
            use std::fmt::Write as _;
            let _ = writeln!(dic, "word{i}a");
        }
        let (_dir, pack) = raw_pack(GOOD_AFF, &dic);
        assert_eq!(validate(&pack).unwrap().warnings, Vec::new());
    }

    #[test]
    fn an_affix_file_with_no_declared_encoding_is_flagged() {
        let (_dir, pack) = raw_pack("# no SET line here\n", GOOD_DIC);
        let report = validate(&pack).expect("still usable");
        assert!(
            report
                .warnings
                .iter()
                .any(|w| w.detail.contains("encoding")),
            "{:?}",
            report.warnings
        );
    }

    #[test]
    fn an_empty_file_is_reported_as_such() {
        let (_dir, pack) = raw_pack("", GOOD_DIC);
        let err = validate(&pack).unwrap_err();
        assert!(matches!(err, PackError::Unreadable { .. }), "{err}");
        assert!(err.to_string().contains("empty"), "{err}");
    }

    #[test]
    fn a_directory_where_a_file_belongs_is_reported_as_such() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("xx.aff")).unwrap();
        std::fs::write(dir.path().join("xx.dic"), GOOD_DIC).unwrap();
        let pack = ResolvedPack {
            language: "xx".to_string(),
            stem: "xx".to_string(),
            aff: dir.path().join("xx.aff"),
            dic: dir.path().join("xx.dic"),
            source: PackSource::Managed,
        };
        let err = validate(&pack).unwrap_err();
        assert!(err.to_string().contains("not a regular file"), "{err}");
    }

    #[test]
    fn a_missing_file_is_reported_with_its_path() {
        let dir = tempfile::tempdir().unwrap();
        let pack = ResolvedPack {
            language: "xx".to_string(),
            stem: "xx".to_string(),
            aff: dir.path().join("gone.aff"),
            dic: dir.path().join("gone.dic"),
            source: PackSource::Managed,
        };
        let err = validate(&pack).unwrap_err();
        assert!(matches!(err, PackError::Unreadable { .. }), "{err}");
        assert!(err.to_string().contains("gone.aff"), "{err}");
    }

    #[test]
    fn a_pack_is_read_in_the_encoding_it_declares() {
        for (set, word, bytes) in [
            ("ISO8859-1", "T\u{fc}r", &b"T\xfcr"[..]),
            ("ISO8859-2", "\u{17c}aba", &b"\xbfaba"[..]),
            ("microsoft-cp1251", "\u{434}\u{430}", &b"\xe4\xe0"[..]),
            ("UTF-8", "T\u{fc}r", "T\u{fc}r".as_bytes()),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let pack = ResolvedPack {
                language: "xx".to_string(),
                stem: "xx".to_string(),
                aff: dir.path().join("xx.aff"),
                dic: dir.path().join("xx.dic"),
                source: PackSource::Configured,
            };
            // Windows line ends too, which some packs have.
            std::fs::write(&pack.aff, format!("# a pack\r\nSET {set}\r\n")).unwrap();
            std::fs::write(&pack.dic, [b"1\n", bytes, b"\n"].concat()).unwrap();
            let (_, dic) = read(&pack).unwrap();
            assert_eq!(dic.lines().nth(1), Some(word), "{set}");
            assert_eq!(validate(&pack).unwrap().entries, 1, "{set}");

            std::fs::write(&pack.aff, "SET KLINGON-1\n").unwrap();
            let refused = read(&pack).unwrap_err().to_string();
            assert!(refused.contains("KLINGON-1"), "{refused}");
        }
    }

    #[test]
    fn a_non_utf8_file_says_so_rather_than_failing_obscurely() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("xx.aff"), b"SET UTF-8\n# \xff\xfe\n").unwrap();
        std::fs::write(dir.path().join("xx.dic"), GOOD_DIC).unwrap();
        let pack = ResolvedPack {
            language: "xx".to_string(),
            stem: "xx".to_string(),
            aff: dir.path().join("xx.aff"),
            dic: dir.path().join("xx.dic"),
            source: PackSource::Managed,
        };
        let err = validate(&pack).unwrap_err();
        assert!(err.to_string().contains("UTF-8"), "{err}");
    }

    #[test]
    fn a_dictionary_that_rejects_its_own_entries_is_malformed() {
        // Structure intact, parser happy, and the affix rules do not match the
        // word list -- which no amount of shape checking would have caught.
        let aff = "SET UTF-8\nFORBIDDENWORD X\n";
        let dic = "3\nalpha/X\nbeta/X\ngamma/X\n";
        let (_dir, pack) = raw_pack(aff, dic);
        let err = validate(&pack).unwrap_err();
        assert!(matches!(err, PackError::Malformed { .. }), "{err}");
        assert!(err.to_string().contains("its own entries"), "{err}");
    }

    #[test]
    fn a_byte_order_mark_does_not_hide_the_entry_count() {
        // The Latin pack ships one; without stripping it the count fails to
        // parse and a perfectly good dictionary reads as malformed.
        let (_dir, pack) = raw_pack(GOOD_AFF, "\u{feff}3\nalpha\nbeta\ngamma\n");
        assert_eq!(validate(&pack).expect("BOM is not corruption").entries, 3);
    }
}
