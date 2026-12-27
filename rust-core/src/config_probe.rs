//! Resolving the config's references against the world outside the file.
//!
//! A config key is one of two kinds. `dialect: "American"` is settled by
//! reading it -- the value is in a fixed set, and the file alone says whether
//! it is right. `url: "http://localhost:8010"` is not: the text can be
//! perfectly well-formed and still name a server that is not running, and no
//! amount of staring at the file will say which. Only the second kind is
//! probed here, and only the second kind earns a mark in the editor's gutter.
//!
//! That split is the whole design. A mark means a probe ran and produced an
//! outcome; anything decidable from the text is a diagnostic with no mark.
//! Marking the first kind too would put a green tick next to an enum check,
//! and once a few of those are on screen the column stops carrying
//! information.
//!
//! Every probe is reported against the dotted path of the key it is about, so
//! the editor can put the squiggle under the value that failed rather than
//! over the block that contains it.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::checker;
use crate::config::Config;
use crate::dictionary::Dictionary;
use crate::languages::primary_subtag;
use crate::packs::{PackRegistry, ResolvedPack, catalogue};
use crate::path_filter::{List, PathFilter, relative, single_pattern};

/// How long any one probe may take before it is called down.
///
/// Short on purpose: this runs while someone is typing, and an answer that
/// arrives after they have moved on is worse than no answer. The engines
/// themselves are given much longer, because there the user is waiting for a
/// result they asked for.
const PROBE_TIMEOUT: Duration = Duration::from_secs(4);

/// What a probe found.
///
/// Declared in order of how much it should worry the reader, which the
/// derived `Ord` follows: of two outcomes an engine's line shows the `max`,
/// so a block with one broken reference reads as broken however many of its
/// other keys resolved.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ProbeStatus {
    /// Not probed, because the engine is switched off.
    Skipped,
    /// Resolved: the server answered, the file was read, the name is real.
    Ok,
    /// Reached, but not entirely as configured.
    Degraded,
    /// Did not resolve.
    Down,
}

impl ProbeStatus {
    #[must_use]
    const fn wire(self) -> checker::ProbeStatus {
        match self {
            Self::Ok => checker::ProbeStatus::Ok,
            Self::Degraded => checker::ProbeStatus::Degraded,
            Self::Down => checker::ProbeStatus::Down,
            Self::Skipped => checker::ProbeStatus::Skipped,
        }
    }
}

/// One key's outcome.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Probe {
    /// Dotted path to the key, e.g. `engines.languagetool.url`.
    pub key: String,
    pub status: ProbeStatus,
    /// One line naming what was reached and what it answered.
    pub detail: String,
    /// The owning engine, empty for a top-level key.
    pub engine: String,
    /// Whether the key is at fault rather than its value.
    pub blames_key: bool,
}

impl Probe {
    fn new(
        key: impl Into<String>,
        engine: &str,
        status: ProbeStatus,
        detail: impl Into<String>,
    ) -> Self {
        Self {
            key: key.into(),
            status,
            detail: detail.into(),
            engine: engine.to_string(),
            blames_key: false,
        }
    }

    /// Mark this as a finding about the key itself.
    ///
    /// A rule name the engine does not have is a bad key; underlining the
    /// `false` beside it would point at the wrong token.
    #[must_use]
    const fn blaming_key(mut self) -> Self {
        self.blames_key = true;
        self
    }

    #[must_use]
    pub fn into_wire(self) -> checker::ConfigProbe {
        checker::ConfigProbe {
            key: self.key,
            status: self.status.wire() as i32,
            detail: self.detail,
            engine: self.engine,
            blames_key: self.blames_key,
        }
    }
}

/// Probe every external reference in `config`, concurrently.
///
/// The engines do not depend on each other, and the slowest of them is a
/// network round trip, so running them in sequence would add their latencies
/// for no reason.
pub async fn probe_config(config: &Config, workspace_root: &Path) -> Vec<Probe> {
    let files = {
        let (config, root) = (config.clone(), workspace_root.to_path_buf());
        // Folders are listed and word lists read, on whatever disk they are.
        tokio::task::spawn_blocking(move || {
            let mut probes = probe_hunspell(&config);
            probes.extend(probe_wordlists(&config, &root));
            probes.extend(probe_plugins(&config));
            probes.extend(probe_exclude(&config, &root));
            probes
        })
    };
    let (harper, languagetool, vale, proselint, spell, files, include) = tokio::join!(
        probe_harper(config),
        probe_languagetool(config),
        probe_vale(config),
        probe_proselint(config),
        probe_spell_language(config),
        files,
        probe_include(config, workspace_root),
    );

    let mut out = Vec::new();
    out.extend(harper);
    out.extend(languagetool);
    out.extend(vale);
    out.extend(proselint);
    out.extend(spell);
    out.extend(files.unwrap_or_default());
    out.extend(include);
    out.push(probe_site_dictionary(
        config,
        workspace_root,
        crate::site_dictionary::now(),
    ));
    out.push(probe_add_to(config, workspace_root));
    out
}

/// The folders and dictionaries the config names for Hunspell.
///
/// Also with the engine off: a word list takes the forms of its model words from them.
/// Then they do not count towards the engine's own line, which says nothing is on.
fn probe_hunspell(config: &Config) -> Vec<Probe> {
    let hunspell = &config.engines.hunspell;
    let engine = if hunspell.enabled { "hunspell" } else { "" };
    let mut probes = Vec::new();

    for (index, folder) in hunspell.search_paths.iter().enumerate() {
        let key = format!("engines.hunspell.search_paths.{index}");
        let (status, detail) = probe_pack_folder(Path::new(folder));
        probes.push(Probe::new(key, engine, status, detail));
    }

    let mut named: Vec<_> = hunspell.dictionary_paths.iter().collect();
    named.sort_unstable();
    for (language, path) in named {
        let key = format!("engines.hunspell.dictionary_paths.{language}");
        let registry = PackRegistry::new().with_override(language, path);
        // Down, unlike a folder to look in: this names the one dictionary to use, and
        // no other is used in its place.
        let (status, detail) = match registry.resolve(language) {
            Ok(pack) => condition(&pack, format!("Uses {}.", pack.aff.display())),
            Err(error) => (ProbeStatus::Down, sentence(&error.to_string())),
        };
        probes.push(Probe::new(key, engine, status, detail));
    }

    if hunspell.enabled {
        let registry = PackRegistry::for_hunspell(hunspell);
        for (index, language) in hunspell.languages.iter().enumerate() {
            let key = format!("engines.hunspell.languages.{index}");
            let (status, detail) = match registry.resolve(language) {
                Ok(pack) => condition(
                    &pack,
                    format!("\"{language}\" is checked with {}.", pack.aff.display()),
                ),
                Err(error) if error.is_installable() && catalogue::find(language).is_some() => (
                    ProbeStatus::Down,
                    format!(
                        "No Hunspell dictionary for \"{language}\" was found. Install it with \
                         `language-check packs install {}`.",
                        primary_subtag(language)
                    ),
                ),
                Err(error) => (ProbeStatus::Down, sentence(&error.to_string())),
            };
            probes.push(Probe::new(key, engine, status, detail));
        }
    }
    probes
}

/// Whether there are dictionaries in `folder`.
///
/// Never worse than degraded: a config shared between machines may name a folder only
/// one of them has, and the other places are still looked in.
fn probe_pack_folder(folder: &Path) -> (ProbeStatus, String) {
    let shown = folder.display();
    if !folder.is_dir() {
        let what = if folder.exists() {
            format!("{shown} is a file, not a folder with dictionaries.")
        } else {
            format!("There is no folder {shown}, so no dictionary is read from it.")
        };
        return (ProbeStatus::Degraded, what);
    }
    if let Err(error) = std::fs::read_dir(folder) {
        let what = format!("The folder {shown} cannot be read: {error}.");
        return (ProbeStatus::Degraded, what);
    }
    let packs = PackRegistry::new()
        .with_only_search_paths(vec![folder.to_path_buf()])
        .installed();
    if packs.is_empty() {
        let what = format!(
            "There is no Hunspell dictionary in {shown}: one is an .aff and a .dic file of the \
             same name."
        );
        return (ProbeStatus::Degraded, what);
    }
    let names: Vec<&str> = packs.iter().map(|pack| pack.stem.as_str()).collect();
    let mut said = format!("Dictionaries in {shown}: {}.", names.join(", "));
    let mut status = ProbeStatus::Ok;
    for damage in packs
        .iter()
        .filter_map(|pack| damage(pack).map(|(_, why)| why))
    {
        status = ProbeStatus::Degraded;
        said = format!("{said} {damage}");
    }
    (status, said)
}

/// `sound` for a dictionary with nothing wrong with it, else what is.
fn condition(pack: &ResolvedPack, sound: String) -> (ProbeStatus, String) {
    damage(pack).unwrap_or((ProbeStatus::Ok, sound))
}

/// What is wrong with a dictionary that is there, and what to do about it.
fn damage(pack: &ResolvedPack) -> Option<(ProbeStatus, String)> {
    let (status, what) = match crate::packs::examine(pack) {
        Ok(None) => return None,
        Ok(Some(why)) => (
            ProbeStatus::Degraded,
            format!("{} is damaged: {why}.", pack.dic.display()),
        ),
        Err(why) => (ProbeStatus::Down, sentence(&why)),
    };
    let remedy = crate::packs::reinstallable(&pack.dic).map_or_else(String::new, |pack| {
        format!(
            " Install it again with `language-check packs install {}`.",
            pack.language
        )
    });
    Some((status, what + &remedy))
}

/// The word lists of `dictionaries.paths`: one that cannot be read accepts no word.
fn probe_wordlists(config: &Config, root: &Path) -> Vec<Probe> {
    let lists = config.dictionaries.paths.iter().enumerate();
    lists
        .map(|(index, path)| {
            let key = format!("dictionaries.paths.{index}");
            let read = Dictionary::wordlist_path(Path::new(path), root)
                .and_then(|file| Ok(std::fs::read_to_string(file)?));
            let (status, detail) = match read {
                Ok(_) => (ProbeStatus::Ok, format!("Words are read from {path}.")),
                // The first word added creates it.
                Err(_)
                    if config.dictionaries.add_to.path() == Some(path.as_str())
                        && !root.join(path).exists() =>
                {
                    let what = format!("{path} is created with the first word added.");
                    (ProbeStatus::Skipped, what)
                }
                Err(error) => {
                    let what = format!("No word is read from {path}: {error}");
                    (ProbeStatus::Down, sentence(&what))
                }
            };
            Probe::new(key, "", status, detail)
        })
        .collect()
}

/// The patterns of `exclude` written with a `!`, as `.gitignore` has it for a
/// file to keep. Here it is part of the name, and few names begin with one.
fn probe_exclude(config: &Config, root: &Path) -> Vec<Probe> {
    let negated = |pattern: &str| pattern.trim_start_matches("./").starts_with('!');
    let Ok(entries) = std::fs::read_dir(root) else {
        return Vec::new();
    };
    if !config.exclude.iter().any(|pattern| negated(pattern))
        || entries
            .flatten()
            .any(|entry| entry.file_name().to_string_lossy().starts_with('!'))
    {
        return Vec::new();
    }
    (config.exclude.iter().enumerate())
        .filter(|(_, pattern)| negated(pattern))
        .map(|(index, pattern)| {
            let what = format!(
                "\"{pattern}\" leaves nothing out, and keeps nothing in: a leading ! has no \
                 meaning here. Write narrower patterns in exclude, or name what to check in include."
            );
            Probe::new(
                format!("exclude.{index}"),
                "",
                ProbeStatus::Degraded,
                what,
            )
        })
        .collect()
}

/// Whether each pattern of `include` selects a file, when that is known in time.
async fn probe_include(config: &Config, root: &Path) -> Vec<Probe> {
    if config.include.is_empty() {
        return Vec::new();
    }
    let (config, root) = (config.clone(), root.to_path_buf());
    let deadline = Instant::now() + PROBE_TIMEOUT;
    let walk = move || include_probes(&config, &root, deadline);
    let probes = tokio::task::spawn_blocking(walk).await;
    probes.ok().flatten().unwrap_or_default()
}

/// Walk the workspace until every pattern has a file, or `None` past `deadline`.
///
/// Also `None` in a folder without any file that could be checked: a browser
/// site's documents are not on disk.
fn include_probes(config: &Config, root: &Path, deadline: Instant) -> Option<Vec<Probe>> {
    let filter = PathFilter::new(config, root);
    // One that cannot be read is reported as an issue of the config.
    let mut patterns: Vec<_> = (config.include.iter().enumerate())
        .filter_map(|(index, pattern)| {
            Some((
                index,
                pattern,
                single_pattern(pattern, List::Include)?,
                false,
            ))
        })
        .collect();
    let mut any_file = false;
    for entry in crate::selection::walk(root, Some(&filter)) {
        if patterns.iter().all(|(.., found)| *found) {
            break;
        }
        // Folders and what cannot be read take time too.
        if Instant::now() > deadline {
            return None;
        }
        let Some(file) = entry
            .ok()
            .filter(|entry| entry.file_type().is_file() && !Config::is_config_file(entry.path()))
        else {
            continue;
        };
        any_file |= crate::languages::has_grammar(file.path(), config);
        if !filter.excludes(file.path()) {
            let path = relative(file.path(), root);
            for (_, _, files, found) in &mut patterns {
                *found |= files.is_match(&path);
            }
        }
    }
    if !any_file {
        return None;
    }
    let probe = |(index, pattern, _, found): (usize, &String, _, bool)| {
        let (status, detail) = if found {
            let what = "Selects files of this workspace.".to_string();
            (ProbeStatus::Ok, what)
        } else {
            (ProbeStatus::Degraded, selects_nothing(pattern, root))
        };
        Probe::new(format!("include.{index}"), "", status, detail)
    };
    Some(patterns.into_iter().map(probe).collect())
}

/// What to say of a pattern that selects no file, with what was probably meant.
fn selects_nothing(pattern: &str, root: &Path) -> String {
    let hint = if pattern.starts_with('!') {
        " To leave files out, write them in exclude, without the !."
    } else if pattern.contains('[') && root.join(pattern).exists() {
        " Brackets stand for one of the characters in them; write [[] for a [ of the name."
    } else {
        ""
    };
    format!("No file that is checked matches \"{pattern}\".{hint}")
}

/// The plugin files: one that is not there leaves its checks out, and only a log says so.
fn probe_plugins(config: &Config) -> Vec<Probe> {
    let plugins = config.engines.wasm_plugins.iter().enumerate();
    plugins
        .map(|(index, plugin)| {
            let key = format!("engines.wasm_plugins.{index}.path");
            readable_file(&key, "", &plugin.path, "plugin")
        })
        .collect()
}

/// An error message as a sentence.
fn sentence(error: &str) -> String {
    let mut chars = error.chars();
    let first = chars.next().map(char::to_uppercase);
    let text: String = first.into_iter().flatten().chain(chars).collect();
    format!("{}.", text.trim_end_matches('.'))
}

/// Where "Add to dictionary" puts a word, or why it cannot.
///
/// The default draws nothing: it is where words always went.
fn probe_add_to(config: &Config, workspace_root: &Path) -> Probe {
    use crate::config::{AddTarget, AddTargetName, SiteDictionaryMode};
    const KEY: &str = "dictionaries.add_to";
    let site_mode = config.dictionaries.site;
    match &config.dictionaries.add_to {
        AddTarget::Named(AddTargetName::Languagecheck) if site_mode == SiteDictionaryMode::Only => {
            Probe::new(
                KEY,
                "",
                ProbeStatus::Degraded,
                "Words are added to LangCheck's dictionary.txt, which dictionaries.site: only leaves out; adding is refused. Set add_to to site.",
            )
        }
        AddTarget::Named(AddTargetName::Languagecheck) => Probe::new(
            KEY,
            "",
            ProbeStatus::Skipped,
            "Words are added to LangCheck's dictionary.txt.",
        ),
        AddTarget::Named(AddTargetName::Site) if site_mode == SiteDictionaryMode::Ignore => {
            Probe::new(
                KEY,
                "",
                ProbeStatus::Down,
                "Words would go to the site's dictionary, which dictionaries.site: ignore leaves out; adding is refused.",
            )
        }
        AddTarget::Named(AddTargetName::Site) => crate::site_dictionary::SiteWords::load(workspace_root).map_or_else(
            || {
                Probe::new(
                    KEY,
                    "",
                    ProbeStatus::Degraded,
                    "Words would go to the site's dictionary, and none has arrived: that works in the browser extension, on Overleaf and Typst.",
                )
            },
            |site| Probe::new(KEY, "", ProbeStatus::Ok, format!("Words are added to the {}.", site.title())),
        ),
        AddTarget::Path(path) => probe_add_to_path(workspace_root, path),
    }
}

/// A wordlist "Add to dictionary" writes to: inside the workspace, and readable or not there yet.
fn probe_add_to_path(workspace_root: &Path, path: &str) -> Probe {
    const KEY: &str = "dictionaries.add_to";
    let full = absolute_against(workspace_root, path);
    let inside = full
        .parent()
        .and_then(|parent| parent.canonicalize().ok())
        .zip(workspace_root.canonicalize().ok())
        .is_none_or(|(parent, root)| parent.starts_with(root));
    if !inside {
        return Probe::new(
            KEY,
            "",
            ProbeStatus::Down,
            format!("{path} is outside the workspace; words cannot be added there."),
        );
    }
    match std::fs::read_to_string(&full) {
        Ok(text) => {
            let words = text
                .lines()
                .map(str::trim)
                .filter(|l| !l.is_empty() && !l.starts_with('#'))
                .count();
            Probe::new(
                KEY,
                "",
                ProbeStatus::Ok,
                format!("Words are added to {path} ({words} there now)."),
            )
        }
        Err(_) if !full.exists() => Probe::new(
            KEY,
            "",
            ProbeStatus::Ok,
            format!("Words are added to {path}, created with the first one."),
        ),
        Err(e) => Probe::new(
            KEY,
            "",
            ProbeStatus::Down,
            format!("{path} cannot be read: {e}"),
        ),
    }
}

/// Whether the site's own dictionary is registered, and what came of it.
///
/// Nothing is reached over the network here: the web extension sent the
/// words, and the question the config page answers is whether they arrived
/// and are in use. Skipped when there are none (a VS Code workspace has no
/// site, and a mark there would be noise), with the sentence the web config
/// page shows on its own.
fn probe_site_dictionary(config: &Config, workspace_root: &Path, now: u64) -> Probe {
    use crate::config::SiteDictionaryMode;
    const KEY: &str = "dictionaries.site";
    let mode = config.dictionaries.site;
    if mode == SiteDictionaryMode::Ignore {
        return Probe::new(
            KEY,
            "",
            ProbeStatus::Skipped,
            "The site's dictionary is not used (dictionaries.site: ignore).",
        );
    }
    let Some(site) = crate::site_dictionary::SiteWords::load(workspace_root) else {
        return Probe::new(
            KEY,
            "",
            ProbeStatus::Skipped,
            "No site dictionary received yet: the web extension sends it when it opens a project on Overleaf or Typst.",
        );
    };
    let words = match site.words.len() {
        1 => "1 word".to_string(),
        n => format!("{n} words"),
    };
    let dropped = match site.dropped {
        0 => String::new(),
        1 => "; 1 entry left out, not a single word".to_string(),
        n => format!("; {n} entries left out, not single words"),
    };
    let role = if mode == SiteDictionaryMode::Only {
        ", used instead of LangCheck's dictionary.txt"
    } else {
        ", used beside LangCheck's own"
    };
    Probe::new(
        KEY,
        "",
        ProbeStatus::Ok,
        format!(
            "{}: {words}, received {}{role}{dropped}.",
            site.title(),
            ago(now.saturating_sub(site.received))
        ),
    )
}

/// `seconds` as a reader says it: "just now", "5 minutes ago", "3 days ago".
fn ago(seconds: u64) -> String {
    let (n, unit) = match seconds {
        0..60 => return "just now".to_string(),
        60..3600 => (seconds / 60, "minute"),
        3600..86_400 => (seconds / 3600, "hour"),
        _ => (seconds / 86_400, "day"),
    };
    format!("{n} {unit}{} ago", if n == 1 { "" } else { "s" })
}

/// Harper runs in this process, so the engine itself cannot be unreachable.
///
/// Its rule names can still be wrong, and that is the failure worth catching:
/// a misspelled linter key is accepted in silence today and simply does not
/// apply, so the rule the user switched off stays on with nothing to say so.
async fn probe_harper(config: &Config) -> Vec<Probe> {
    const ENGINE: &str = "harper";
    if !config.engines.harper.enabled {
        return vec![Probe::new(
            "engines.harper",
            ENGINE,
            ProbeStatus::Skipped,
            "Harper is switched off.",
        )];
    }

    let linters = config.engines.harper.linters.clone();
    // Building the curated lint group loads the bundled FST dictionary, which
    // is worth keeping off the thread the editor is talking to.
    let unknown: Vec<String> = tokio::task::spawn_blocking(move || {
        if linters.is_empty() {
            return Vec::new();
        }
        let dict = harper_core::spell::FstDictionary::curated();
        let group =
            harper_core::linting::LintGroup::new_curated(dict, harper_core::Dialect::American);
        let mut unknown: Vec<String> = linters
            .keys()
            .filter(|name| !group.contains_key(name))
            .cloned()
            .collect();
        unknown.sort();
        unknown
    })
    .await
    .unwrap_or_default();

    let mut probes = vec![Probe::new(
        "engines.harper",
        ENGINE,
        ProbeStatus::Ok,
        "Harper is built in and always available.",
    )];
    for name in unknown {
        probes.push(
            Probe::new(
                format!("engines.harper.linters.{name}"),
                ENGINE,
                ProbeStatus::Down,
                format!(
                    "Harper has no linter called \"{name}\", so this setting does nothing. \
                     Rule names are case-sensitive and spelled like LongSentences."
                ),
            )
            .blaming_key(),
        );
    }
    probes
}

/// Whether the configured `LanguageTool` server is up, and whether it serves
/// the language it is being asked for.
///
/// `GET /v2/languages` rather than a `/v2/check` with sample text: it is the
/// cheapest endpoint that proves the server is a `LanguageTool` and not
/// merely something listening on that port, and its answer is exactly the
/// list needed to tell whether `spell_language` is servable.
async fn probe_languagetool(config: &Config) -> Vec<Probe> {
    const ENGINE: &str = "languagetool";
    let lt = &config.engines.languagetool;
    if !lt.enabled {
        return vec![Probe::new(
            "engines.languagetool",
            ENGINE,
            ProbeStatus::Skipped,
            "LanguageTool is switched off.",
        )];
    }

    // Reported against the block and against the URL both: the block is what
    // carries the gutter mark, and the URL is what the squiggle goes under.
    let blame_url = |why: String| {
        vec![
            Probe::new(
                "engines.languagetool",
                ENGINE,
                ProbeStatus::Down,
                why.clone(),
            ),
            Probe::new("engines.languagetool.url", ENGINE, ProbeStatus::Down, why),
        ]
    };

    if let Err(why) = crate::engines::usable_languagetool_url(&lt.url) {
        return blame_url(why);
    }

    let endpoint = format!("{}/v2/languages", lt.url.trim_end_matches('/'));
    let entries = match languagetool_languages(&endpoint).await {
        Ok(entries) => entries,
        Err(why) => return blame_url(why),
    };

    let served: BTreeSet<String> = entries
        .iter()
        .flat_map(|entry| [entry.code.to_lowercase(), entry.long_code.to_lowercase()])
        .collect();

    let reached = format!(
        "LanguageTool answered at {}, serving {} languages.",
        lt.url,
        entries.len()
    );
    let mut probes = vec![
        Probe::new(
            "engines.languagetool",
            ENGINE,
            ProbeStatus::Ok,
            reached.clone(),
        ),
        Probe::new("engines.languagetool.url", ENGINE, ProbeStatus::Ok, reached),
    ];

    // A server that is up but does not serve the language being checked is
    // the case a bare reachability probe calls healthy and the user
    // experiences as LanguageTool silently doing nothing.
    if !serves(&served, &config.engines.spell_language) {
        probes.push(Probe::new(
            "engines.languagetool",
            ENGINE,
            ProbeStatus::Degraded,
            format!(
                "LanguageTool is up at {} but does not serve \"{}\", so it will not report \
                 anything for this workspace.",
                lt.url, config.engines.spell_language
            ),
        ));
    }

    if let Some(mother) = &lt.mother_tongue
        && !serves(&served, mother)
    {
        probes.push(Probe::new(
            "engines.languagetool.mother_tongue",
            ENGINE,
            ProbeStatus::Degraded,
            format!(
                "This server does not serve \"{mother}\", so false-friend detection will \
                 not run."
            ),
        ));
    }

    probes
}

/// Whether a served-language set covers a BCP-47 tag.
///
/// `en-US` is covered by a server offering plain `en`, because that is what
/// `LanguageTool` does with the tag when it receives it. An empty tag is
/// nothing to complain about and counts as covered.
fn serves(served: &BTreeSet<String>, tag: &str) -> bool {
    if tag.is_empty() {
        return true;
    }
    let tag = tag.to_lowercase();
    if served.contains(&tag) {
        return true;
    }
    served.contains(primary_subtag(&tag))
}

/// `GET /v2/languages`, with the failure phrased as advice.
async fn languagetool_languages(endpoint: &str) -> Result<Vec<LanguageEntry>, String> {
    let client = reqwest::Client::builder()
        .connect_timeout(PROBE_TIMEOUT)
        .timeout(PROBE_TIMEOUT)
        .build()
        .map_err(|e| format!("Could not build an HTTP client to reach LanguageTool: {e}"))?;

    let response = client.get(endpoint).send().await.map_err(|e| {
        format!(
            "Could not reach {endpoint}: {}. Start the server, or set \
             engines.languagetool.enabled to false.",
            terse_reqwest_error(&e)
        )
    })?;

    if !response.status().is_success() {
        return Err(format!(
            "{endpoint} answered {}. Check that engines.languagetool.url points at a \
             LanguageTool server.",
            response.status()
        ));
    }

    response.json::<Vec<LanguageEntry>>().await.map_err(|e| {
        format!(
            "{endpoint} answered, but not with a LanguageTool language list ({e}). Check \
             that engines.languagetool.url points at a LanguageTool server."
        )
    })
}

#[derive(serde::Deserialize)]
struct LanguageEntry {
    code: String,
    #[serde(rename = "longCode")]
    long_code: String,
}

/// Vale: the binary has to be on PATH, and the config file has to be readable.
async fn probe_vale(config: &Config) -> Vec<Probe> {
    let vale = &config.engines.vale;
    probe_cli_engine("vale", "Vale", vale.enabled, vale.config.as_deref()).await
}

/// Proselint, on the same two questions as Vale.
async fn probe_proselint(config: &Config) -> Vec<Probe> {
    let proselint = &config.engines.proselint;
    probe_cli_engine(
        "proselint",
        "Proselint",
        proselint.enabled,
        proselint.config.as_deref(),
    )
    .await
}

/// An engine that is an external binary plus an optional config file.
///
/// Both are reported separately because the fixes are different -- one is an
/// install, the other is a path in this file. `engine` is both the binary name
/// and the key under `engines.`; `display` is how the detail text names it.
async fn probe_cli_engine(
    engine: &str,
    display: &str,
    enabled: bool,
    config_path: Option<&str>,
) -> Vec<Probe> {
    let key = format!("engines.{engine}");
    if !enabled {
        return vec![Probe::new(
            key,
            engine,
            ProbeStatus::Skipped,
            format!("{display} is switched off."),
        )];
    }

    let mut probes = match binary_version(engine, &["--version"]).await {
        Ok(version) => vec![Probe::new(
            &key,
            engine,
            ProbeStatus::Ok,
            format!("Found {version} on PATH."),
        )],
        Err(why) => return vec![Probe::new(key, engine, ProbeStatus::Down, why)],
    };

    if let Some(path) = config_path {
        probes.push(readable_file(
            &format!("{key}.config"),
            engine,
            path,
            &format!("{display} config"),
        ));
    }
    probes
}

/// Whether anything can actually spell-check the configured language.
///
/// Harper reads English only, so a workspace set to `de-DE` with Harper alone
/// is configured to check nothing -- which today produces a clean document
/// and no explanation.
async fn probe_spell_language(config: &Config) -> Vec<Probe> {
    let written = &config.engines.spell_language;
    // Probed as the engines receive it, so a bare `en` is asked about as
    // `en-US` -- the tag LanguageTool and Hunspell are actually handed.
    let tag = crate::languages::resolve_default_spell_language(written);
    if tag.is_empty() {
        return vec![Probe::new(
            "engines.spell_language",
            "",
            ProbeStatus::Down,
            "engines.spell_language is empty. Set it to a BCP-47 tag such as en-US.",
        )];
    }

    let base = primary_subtag(&tag).to_lowercase();
    let mut servers: Vec<String> = Vec::new();
    if config.engines.harper.enabled && base == "en" {
        servers.push("Harper".to_string());
    }
    if config.engines.languagetool.enabled {
        servers.push("LanguageTool".to_string());
    }

    let mut damaged = None;
    if config.engines.hunspell.enabled {
        let hunspell = config.engines.hunspell.clone();
        let wanted = tag.clone();
        let found = tokio::task::spawn_blocking(move || {
            let pack = PackRegistry::for_hunspell(&hunspell)
                .resolve(&wanted)
                .ok()?;
            Some(damage(&pack))
        })
        .await
        .ok()
        .flatten();
        if let Some(damage) = found {
            if !matches!(damage, Some((ProbeStatus::Down, _))) {
                servers.push("Hunspell".to_string());
            }
            damaged = damage.map(|(_, why)| why);
        }
    }

    if servers.is_empty() {
        return vec![Probe::new(
            "engines.spell_language",
            "",
            ProbeStatus::Down,
            damaged.map_or_else(
                || {
                    format!(
                        "Nothing enabled here checks \"{tag}\". Harper reads English only; \
                         enable LanguageTool or install a Hunspell dictionary for it."
                    )
                },
                |why| format!("Nothing enabled here checks \"{tag}\". {why}"),
            ),
        )];
    }

    let by = servers.join(" and ");
    let checked = if *written == tag {
        format!("\"{tag}\" is checked by {by}.")
    } else {
        format!("\"{written}\" is checked as \"{tag}\" by {by}.")
    };
    let (status, detail) = damaged.map_or_else(
        || (ProbeStatus::Ok, checked.clone()),
        |why| (ProbeStatus::Degraded, format!("{checked} {why}")),
    );
    vec![Probe::new("engines.spell_language", "", status, detail)]
}

fn absolute_against(root: &Path, value: &str) -> PathBuf {
    let path = Path::new(value);
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        root.join(path)
    }
}

/// Whether a path in the config names a file that can be opened.
fn readable_file(key: &str, engine: &str, path: &str, what: &str) -> Probe {
    match std::fs::metadata(path) {
        Ok(meta) if meta.is_dir() => Probe::new(
            key,
            engine,
            ProbeStatus::Down,
            format!("{path} is a directory, not a {what} file."),
        ),
        Ok(_) => match std::fs::File::open(path) {
            Ok(_) => Probe::new(key, engine, ProbeStatus::Ok, format!("Read {path}.")),
            Err(e) => Probe::new(
                key,
                engine,
                ProbeStatus::Down,
                format!("{path} exists but could not be opened: {e}"),
            ),
        },
        Err(_) => Probe::new(
            key,
            engine,
            ProbeStatus::Down,
            format!("No {what} at {path}."),
        ),
    }
}

/// Run `binary --version` and return the first line it prints.
///
/// The version is worth having in the hover: "found vale 3.7.1 on PATH"
/// answers a different question from "vale is installed", and the difference
/// matters when a config uses a style only newer versions ship.
async fn binary_version(binary: &str, args: &[&str]) -> Result<String, String> {
    let mut command = tokio::process::Command::new(binary);
    command
        .args(args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());

    let run = tokio::time::timeout(PROBE_TIMEOUT, command.output()).await;
    match run {
        Ok(Ok(output)) => {
            // Some print the version to stderr, some to stdout, and which one
            // is not worth depending on.
            let text = if output.stdout.is_empty() {
                String::from_utf8_lossy(&output.stderr).to_string()
            } else {
                String::from_utf8_lossy(&output.stdout).to_string()
            };
            let line = text.lines().next().unwrap_or("").trim().to_string();
            if line.is_empty() {
                Ok(binary.to_string())
            } else {
                Ok(line)
            }
        }
        Ok(Err(e)) if e.kind() == std::io::ErrorKind::NotFound => Err(format!(
            "{binary} is not on PATH. Install it, or set engines.{binary}.enabled to false."
        )),
        Ok(Err(e)) => Err(format!("Could not run {binary}: {e}")),
        Err(_) => Err(format!(
            "{binary} did not answer within {}s.",
            PROBE_TIMEOUT.as_secs()
        )),
    }
}

/// The part of a `reqwest` error worth putting in front of a user.
///
/// The `Display` of a transport error is a chain that ends in the useful
/// sentence and begins with three that are not.
fn terse_reqwest_error(error: &reqwest::Error) -> String {
    let mut source: &dyn std::error::Error = error;
    let mut last = error.to_string();
    while let Some(next) = source.source() {
        last = next.to_string();
        source = next;
    }
    last
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::io::Write;

    fn config_from(yaml: &str) -> Config {
        Config::parse_text(yaml, Path::new("/tmp"), "yaml").expect("fixture parses")
    }

    fn find<'a>(probes: &'a [Probe], key: &str) -> Option<&'a Probe> {
        probes.iter().find(|p| p.key == key)
    }

    fn include_outcomes(files: &[&str], yaml: &str) -> Option<Vec<(ProbeStatus, String)>> {
        let dir = tempfile::tempdir().unwrap();
        for file in files {
            let path = dir.path().join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, "Prose.").unwrap();
        }
        let deadline = Instant::now() + Duration::from_secs(60);
        let probes = include_probes(&config_from(yaml), dir.path(), deadline)?;
        Some(probes.into_iter().map(|p| (p.status, p.detail)).collect())
    }

    #[test]
    fn an_include_pattern_without_a_file_is_pointed_out() {
        let yaml = "include: [./Abschnitte/**.typ, Kapitel, 'docs/[ab', '!main.typ', '[slug]']\n\
                    exclude: [Kapitel/alt]\n";
        let files = [
            "Abschnitte/tief/1.typ",
            "Kapitel/alt/1.typ",
            "[slug]/a.md",
            "main.typ",
        ];
        let found = include_outcomes(&files, yaml).unwrap();
        let statuses: Vec<ProbeStatus> = found.iter().map(|(status, _)| *status).collect();
        // The third cannot be read, which is an issue of the config and no probe.
        let nothing = ProbeStatus::Degraded;
        assert_eq!(statuses, [ProbeStatus::Ok, nothing, nothing, nothing]);
        assert!(
            found[2].1.contains("in exclude, without the !"),
            "{found:?}"
        );
        assert!(found[3].1.contains("write [[]"), "{found:?}");
    }

    #[test]
    fn an_exclude_pattern_with_an_exclamation_mark_is_pointed_out() {
        let dir = tempfile::tempdir().unwrap();
        let config = config_from("exclude: [docs, '!docs/a.md', 'docs/!b.md']\n");
        let found = probe_exclude(&config, dir.path());
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].key, "exclude.1");
        assert_eq!(found[0].status, ProbeStatus::Degraded);
        // A name that begins with one is a name.
        std::fs::create_dir(dir.path().join("!docs")).unwrap();
        assert_eq!(probe_exclude(&config, dir.path()).len(), 0);
    }

    #[test]
    fn a_folder_with_nothing_to_check_says_nothing_of_include() {
        let files = [".languagecheck.yaml", "photo.png"];
        assert_eq!(include_outcomes(&files, "include: [docs]\n"), None);
    }

    #[test]
    fn the_site_dictionary_is_reported_as_registered_or_not() {
        let dir = tempfile::tempdir().unwrap();
        let none = probe_site_dictionary(&Config::default(), dir.path(), 1000);
        assert_eq!(none.status, ProbeStatus::Skipped);
        assert!(
            none.detail.starts_with("No site dictionary received yet"),
            "{}",
            none.detail
        );

        let words = ["Databricks", "Vrije", "New York"].map(String::from);
        crate::site_dictionary::SiteWords::coerce("typst", &words, 1000)
            .unwrap()
            .store(dir.path())
            .unwrap();
        let merged = probe_site_dictionary(&Config::default(), dir.path(), 1000 + 180);
        assert_eq!(merged.status, ProbeStatus::Ok);
        assert_eq!(
            merged.detail,
            "Typst personal dictionary: 2 words, received 3 minutes ago, used beside LangCheck's own; 1 entry left out, not a single word."
        );
        let only = probe_site_dictionary(
            &config_from("dictionaries:\n  site: only\n"),
            dir.path(),
            1000,
        );
        assert!(
            only.detail
                .contains("instead of LangCheck's dictionary.txt"),
            "{}",
            only.detail
        );
        let ignored = probe_site_dictionary(
            &config_from("dictionaries:\n  site: ignore\n"),
            dir.path(),
            1000,
        );
        assert_eq!(ignored.status, ProbeStatus::Skipped);
    }

    #[test]
    fn the_add_to_target_is_reported_with_why_it_cannot_work() {
        let dir = tempfile::tempdir().unwrap();
        let probe = |yaml: &str| probe_add_to(&config_from(yaml), dir.path());
        assert_eq!(probe("dictionaries: {}\n").status, ProbeStatus::Skipped);
        assert_eq!(
            probe("dictionaries:\n  site: only\n").status,
            ProbeStatus::Degraded
        );
        assert_eq!(
            probe("dictionaries:\n  add_to: site\n  site: ignore\n").status,
            ProbeStatus::Down
        );
        assert_eq!(
            probe("dictionaries:\n  add_to: site\n").status,
            ProbeStatus::Degraded
        );
        crate::site_dictionary::SiteWords::coerce("overleaf", &["Vrije".to_string()], 0)
            .unwrap()
            .store(dir.path())
            .unwrap();
        assert_eq!(
            probe("dictionaries:\n  add_to: site\n").detail,
            "Words are added to the Overleaf learned words."
        );

        let fresh = probe("dictionaries:\n  add_to: terms.txt\n");
        assert_eq!(
            (fresh.status, fresh.detail.as_str()),
            (
                ProbeStatus::Ok,
                "Words are added to terms.txt, created with the first one."
            )
        );
        std::fs::write(dir.path().join("terms.txt"), "# terms\nfunctor\nmonad\n").unwrap();
        assert_eq!(
            probe("dictionaries:\n  add_to: terms.txt\n").detail,
            "Words are added to terms.txt (2 there now)."
        );
        assert_eq!(
            probe("dictionaries:\n  add_to: ../outside.txt\n").status,
            ProbeStatus::Down
        );
    }

    #[test]
    fn ages_read_as_a_person_says_them() {
        assert_eq!(
            [0, 59, 60, 119, 3600, 7200, 86_400, 200_000].map(ago),
            [
                "just now",
                "just now",
                "1 minute ago",
                "1 minute ago",
                "1 hour ago",
                "2 hours ago",
                "1 day ago",
                "2 days ago"
            ]
        );
    }

    /// A server that answers `/v2/languages` with `codes`, and 404 elsewhere.
    ///
    /// Written out rather than mocked because the probe's whole claim is that
    /// a real request reached a real socket; a stubbed client would leave the
    /// URL handling, the timeout and the JSON shape untested.
    async fn fake_languagetool(codes: &[(&str, &str)]) -> (String, tokio::task::JoinHandle<()>) {
        let body = format!(
            "[{}]",
            codes
                .iter()
                .map(|(code, long)| format!(
                    r#"{{"name":"Test","code":"{code}","longCode":"{long}"}}"#
                ))
                .collect::<Vec<_>>()
                .join(",")
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind an ephemeral port");
        let url = format!("http://{}", listener.local_addr().expect("local addr"));
        let handle = tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                use tokio::io::{AsyncReadExt, AsyncWriteExt};
                let mut buffer = vec![0u8; 2048];
                let read = socket.read(&mut buffer).await.unwrap_or(0);
                let request = String::from_utf8_lossy(&buffer[..read]).to_string();
                let response = if request.contains("/v2/languages") {
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\
                         Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    )
                } else {
                    "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                        .to_string()
                };
                let _ = socket.write_all(response.as_bytes()).await;
                let _ = socket.shutdown().await;
            }
        });
        (url, handle)
    }

    #[test]
    fn the_worst_of_two_outcomes_is_the_one_that_should_worry_the_reader() {
        assert_eq!(ProbeStatus::Ok.max(ProbeStatus::Down), ProbeStatus::Down);
        assert_eq!(ProbeStatus::Down.max(ProbeStatus::Ok), ProbeStatus::Down);
        assert_eq!(
            ProbeStatus::Degraded.max(ProbeStatus::Ok),
            ProbeStatus::Degraded
        );
        assert_eq!(
            ProbeStatus::Down.max(ProbeStatus::Degraded),
            ProbeStatus::Down
        );
        // Skipped loses to everything: an engine that is off contributes
        // nothing to a line that has something else to say.
        assert_eq!(ProbeStatus::Skipped.max(ProbeStatus::Ok), ProbeStatus::Ok);
    }

    #[test]
    fn a_server_offering_a_bare_tag_serves_the_regional_one() {
        let served: BTreeSet<String> = ["en", "de-de"].iter().map(|s| (*s).to_string()).collect();
        assert!(serves(&served, "en-US"));
        assert!(serves(&served, "de-DE"));
        assert!(!serves(&served, "fr"));
        // Nothing asked for is nothing to complain about.
        assert!(serves(&served, ""));
    }

    #[tokio::test]
    async fn a_disabled_engine_is_skipped_and_not_called_broken() {
        let config = config_from("engines:\n  vale: false\n  proselint: false\n");
        let probes = probe_config(&config, Path::new("/tmp")).await;
        assert_eq!(
            find(&probes, "engines.vale").map(|p| p.status),
            Some(ProbeStatus::Skipped)
        );
        assert_eq!(
            find(&probes, "engines.proselint").map(|p| p.status),
            Some(ProbeStatus::Skipped)
        );
    }

    #[tokio::test]
    async fn harper_is_always_available_because_it_is_built_in() {
        let config = config_from("engines:\n  harper: true\n");
        let probes = probe_harper(&config).await;
        assert_eq!(
            find(&probes, "engines.harper").map(|p| p.status),
            Some(ProbeStatus::Ok)
        );
    }

    #[tokio::test]
    async fn a_misspelled_harper_linter_is_reported_against_its_own_key() {
        let mut config = config_from("engines:\n  harper: true\n");
        config
            .engines
            .harper
            .linters
            .insert("LongSentance".to_string(), false);
        let probes = probe_harper(&config).await;
        let probe = find(&probes, "engines.harper.linters.LongSentance")
            .expect("the unknown linter is reported");
        assert_eq!(probe.status, ProbeStatus::Down);
        assert!(probe.detail.contains("LongSentance"));
    }

    #[tokio::test]
    async fn a_real_harper_linter_is_not_reported() {
        let mut config = config_from("engines:\n  harper: true\n");
        let mut linters = HashMap::new();
        linters.insert("LongSentences".to_string(), false);
        config.engines.harper.linters = linters;
        let probes = probe_harper(&config).await;
        assert!(
            !probes
                .iter()
                .any(|p| p.key.starts_with("engines.harper.linters.")),
            "a linter Harper does have should produce nothing: {probes:#?}"
        );
    }

    #[tokio::test]
    async fn a_languagetool_url_that_is_not_a_url_is_reported_without_a_request() {
        let config = config_from(
            "engines:\n  languagetool:\n    enabled: true\n    url: \"localhost:8010\"\n",
        );
        let probes = probe_languagetool(&config).await;
        assert_eq!(
            find(&probes, "engines.languagetool.url").map(|p| p.status),
            Some(ProbeStatus::Down)
        );
    }

    #[tokio::test]
    async fn a_languagetool_that_answers_is_reported_with_what_it_serves() {
        let (url, server) = fake_languagetool(&[("en", "en-US")]).await;
        let config = config_from(&format!(
            "engines:\n  languagetool:\n    enabled: true\n    url: \"{url}\"\n  \
             spell_language: \"en-US\"\n"
        ));
        let probes = probe_languagetool(&config).await;
        server.abort();

        let block = find(&probes, "engines.languagetool").expect("the block is reported");
        assert_eq!(block.status, ProbeStatus::Ok);
        assert!(
            block.detail.contains("serving 1 languages"),
            "{}",
            block.detail
        );
        assert_eq!(
            find(&probes, "engines.languagetool.url").map(|p| p.status),
            Some(ProbeStatus::Ok)
        );
    }

    #[tokio::test]
    async fn a_languagetool_up_but_without_the_workspace_language_is_degraded() {
        let (url, server) = fake_languagetool(&[("de", "de-DE")]).await;
        let config = config_from(&format!(
            "engines:\n  languagetool:\n    enabled: true\n    url: \"{url}\"\n  \
             spell_language: \"en-US\"\n"
        ));
        let probes = probe_languagetool(&config).await;
        server.abort();

        // Reachability and usefulness are different answers, and the block
        // carries both: the reader needs to know it connected *and* that the
        // connection buys nothing here.
        assert!(
            probes
                .iter()
                .any(|p| p.key == "engines.languagetool" && p.status == ProbeStatus::Degraded),
            "{probes:#?}"
        );
    }

    #[tokio::test]
    async fn a_languagetool_that_refuses_the_connection_says_so_against_the_url() {
        // Bound and dropped, so the port is one nothing is listening on.
        let port = {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            listener.local_addr().unwrap().port()
        };
        let config = config_from(&format!(
            "engines:\n  languagetool:\n    enabled: true\n    \
             url: \"http://127.0.0.1:{port}\"\n"
        ));
        let probes = probe_languagetool(&config).await;
        let probe = find(&probes, "engines.languagetool.url").expect("the url is reported");
        assert_eq!(probe.status, ProbeStatus::Down);
        assert!(probe.detail.contains("v2/languages"), "{}", probe.detail);
    }

    /// The outcome for `key` under `yaml`, in a workspace with these files.
    async fn outcome(files: &[&str], yaml: &str, key: &str) -> Option<Probe> {
        let dir = tempfile::tempdir().unwrap();
        for file in files {
            let path = dir.path().join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            let content = match path.extension().and_then(|kind| kind.to_str()) {
                Some("aff") => "SET UTF-8\n",
                Some("dic") => "1\nword\n",
                _ => "",
            };
            std::fs::write(path, content).unwrap();
        }
        let config = Config::parse_text(yaml, dir.path(), "yaml").unwrap();
        let probes = probe_config(&config, dir.path()).await;
        probes.into_iter().find(|probe| probe.key == key)
    }

    #[tokio::test]
    async fn a_folder_without_dictionaries_is_reported_with_the_engine_off_too() {
        const PACK: &[&str] = &["packs/de_DE.aff", "packs/de_DE.dic"];
        let cases: &[(&[&str], ProbeStatus, &str)] = &[
            (PACK, ProbeStatus::Ok, "de_DE"),
            (&[], ProbeStatus::Degraded, "no folder"),
            (&["packs"], ProbeStatus::Degraded, "is a file"),
            (
                &["packs/de_DE.aff"],
                ProbeStatus::Degraded,
                "an .aff and a .dic",
            ),
        ];
        for (enabled, engine) in [(true, "hunspell"), (false, "")] {
            for (files, status, detail) in cases {
                let yaml = format!(
                    "engines:\n  hunspell: {{enabled: {enabled}, search_paths: [packs]}}\n"
                );
                let probe = outcome(files, &yaml, "engines.hunspell.search_paths.0").await;
                let probe = probe.unwrap();
                assert_eq!(probe.status, *status, "{probe:?}");
                assert!(probe.detail.contains(detail), "{probe:?}");
                assert_eq!(probe.engine, engine);
            }
        }
    }

    #[tokio::test]
    async fn a_damaged_dictionary_is_not_reported_as_fine() {
        const DIC: &str = "engines.hunspell.dictionary_paths.la";
        const FOLDER: &str = "engines.hunspell.search_paths.0";
        const CHECKED: &str = "engines.hunspell.languages.0";
        const SPELLED: &str = "engines.spell_language";
        let yaml = "engines:\n  harper: false\n  spell_language: la\n  hunspell: {enabled: true, \
                    languages: [la], search_paths: [packs], dictionary_paths: {la: packs}}\n";
        for (dic, says, statuses) in [
            ("2\namo\namas\n", "", [ProbeStatus::Ok; 4]),
            ("90\namo\n", "states 90", [ProbeStatus::Degraded; 4]),
            (
                "amo\n",
                "entry count",
                [
                    ProbeStatus::Down,
                    ProbeStatus::Degraded,
                    ProbeStatus::Down,
                    ProbeStatus::Down,
                ],
            ),
        ] {
            let dir = tempfile::tempdir().unwrap();
            std::fs::create_dir(dir.path().join("packs")).unwrap();
            std::fs::write(dir.path().join("packs/la.aff"), "SET UTF-8\n").unwrap();
            std::fs::write(dir.path().join("packs/la.dic"), dic).unwrap();
            let config = Config::parse_text(yaml, dir.path(), "yaml").unwrap();
            let probes = probe_config(&config, dir.path()).await;
            for (key, status) in [DIC, FOLDER, CHECKED, SPELLED].iter().zip(statuses) {
                let probe = probes.iter().find(|probe| probe.key == *key).unwrap();
                assert_eq!(probe.status, status, "{dic:?} {probe:?}");
                assert!(probe.detail.contains(says), "{dic:?} {probe:?}");
            }
        }
    }

    #[tokio::test]
    async fn a_named_dictionary_that_is_not_there_is_an_error() {
        const KEY: &str = "engines.hunspell.dictionary_paths.la";
        let yaml =
            |path: &str| format!("engines:\n  hunspell: {{dictionary_paths: {{la: {path}}}}}\n");
        let files = &[
            "latin/la.aff",
            "latin/la.dic",
            "greek/el.aff",
            "greek/el.dic",
        ];
        for (path, status) in [
            ("latin", ProbeStatus::Ok),
            ("latin/la", ProbeStatus::Ok),
            ("greek", ProbeStatus::Down),
            ("nowhere", ProbeStatus::Down),
        ] {
            let probe = outcome(files, &yaml(path), KEY).await.unwrap();
            assert_eq!(probe.status, status, "{probe:?}");
            assert!(
                probe.detail.contains(path.split('/').next().unwrap()),
                "{probe:?}"
            );
        }
    }

    #[tokio::test]
    async fn a_language_hunspell_has_no_dictionary_for_is_reported() {
        const KEY: &str = "engines.hunspell.languages.0";
        let yaml = |enabled: bool| {
            format!(
                "engines:\n  hunspell: {{enabled: {enabled}, languages: [zxx], search_paths: [packs]}}\n"
            )
        };
        let probe = outcome(&[], &yaml(true), KEY).await.unwrap();
        assert_eq!(probe.status, ProbeStatus::Down, "{probe:?}");
        let files = &["packs/zxx.aff", "packs/zxx.dic"];
        let probe = outcome(files, &yaml(true), KEY).await.unwrap();
        assert_eq!(probe.status, ProbeStatus::Ok, "{probe:?}");
        assert_eq!(outcome(&[], &yaml(false), KEY).await, None);
    }

    #[tokio::test]
    async fn a_word_list_or_plugin_that_is_not_there_is_reported() {
        let yaml = "dictionaries: {paths: [terms.txt, gone.txt, new.txt], add_to: new.txt}\n\
                    engines:\n  wasm_plugins: [{name: p, path: gone.wasm}]\n";
        for (key, status) in [
            ("dictionaries.paths.0", ProbeStatus::Ok),
            ("dictionaries.paths.1", ProbeStatus::Down),
            ("dictionaries.paths.2", ProbeStatus::Skipped),
            ("engines.wasm_plugins.0.path", ProbeStatus::Down),
        ] {
            let probe = outcome(&["terms.txt"], yaml, key).await.unwrap();
            assert_eq!(probe.status, status, "{probe:?}");
        }
    }

    #[test]
    fn a_config_path_that_does_not_exist_names_the_path() {
        let probe = readable_file(
            "engines.vale.config",
            "vale",
            "/definitely/not/here/.vale.ini",
            "Vale config",
        );
        assert_eq!(probe.status, ProbeStatus::Down);
        assert!(probe.detail.contains("/definitely/not/here/.vale.ini"));
    }

    #[test]
    fn a_path_with_spaces_is_reported_whole() {
        // The shape a Windows path takes. A message that stopped at the first
        // space would name a file nobody wrote.
        let probe = readable_file(
            "engines.vale.config",
            "vale",
            "C:/Program Files/vale/.vale.ini",
            "Vale config",
        );
        assert_eq!(probe.status, ProbeStatus::Down);
        assert!(
            probe.detail.contains("C:/Program Files/vale/.vale.ini"),
            "{}",
            probe.detail
        );
    }

    #[test]
    fn a_path_with_non_ascii_is_reported_whole() {
        let probe = readable_file(
            "engines.vale.config",
            "vale",
            "/tmp/café—ü/.vale.ini",
            "Vale config",
        );
        assert_eq!(probe.status, ProbeStatus::Down);
        assert!(probe.detail.contains("café—ü"), "{}", probe.detail);
    }

    #[tokio::test]
    async fn a_config_whose_paths_are_odd_still_answers() {
        // The probe has to report rather than fail: a path that cannot be
        // opened is the ordinary case it exists to describe.
        let config = config_from(
            "engines:\n  vale:\n    enabled: true\n    config: \"C:/Program Files/x y/.vale.ini\"\n",
        );
        let probes = probe_config(&config, Path::new("/tmp")).await;
        assert!(
            probes.iter().any(|p| p.key == "engines.vale"),
            "{probes:#?}"
        );
    }

    #[test]
    fn a_config_path_that_is_a_directory_says_so() {
        let dir = tempfile::tempdir().expect("tempdir");
        let probe = readable_file(
            "engines.vale.config",
            "vale",
            &dir.path().to_string_lossy(),
            "Vale config",
        );
        assert_eq!(probe.status, ProbeStatus::Down);
        assert!(probe.detail.contains("is a directory"));
    }

    #[test]
    fn a_readable_config_path_is_ok() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join(".vale.ini");
        let mut file = std::fs::File::create(&path).expect("create");
        writeln!(file, "StylesPath = styles").expect("write");
        let probe = readable_file(
            "engines.vale.config",
            "vale",
            &path.to_string_lossy(),
            "Vale config",
        );
        assert_eq!(probe.status, ProbeStatus::Ok);
    }

    #[tokio::test]
    async fn harper_alone_cannot_serve_a_language_it_does_not_read() {
        let config = config_from("engines:\n  harper: true\n  spell_language: \"de-DE\"\n");
        let probes = probe_spell_language(&config).await;
        let probe = find(&probes, "engines.spell_language").expect("reported");
        assert_eq!(probe.status, ProbeStatus::Down);
        assert!(probe.detail.contains("de-DE"), "{}", probe.detail);
    }

    #[tokio::test]
    async fn harper_serves_english_on_its_own() {
        let config = config_from("engines:\n  harper: true\n  spell_language: \"en-GB\"\n");
        let probes = probe_spell_language(&config).await;
        let probe = find(&probes, "engines.spell_language").expect("reported");
        assert_eq!(probe.status, ProbeStatus::Ok);
        assert!(probe.detail.contains("Harper"), "{}", probe.detail);
    }

    #[tokio::test]
    async fn a_bare_spell_language_names_what_it_is_checked_as() {
        let config = config_from("engines:\n  harper: true\n  spell_language: en\n");
        let probes = probe_spell_language(&config).await;
        let probe = find(&probes, "engines.spell_language").expect("reported");
        assert!(
            probe.detail.contains("\"en\" is checked as \"en-US\""),
            "{}",
            probe.detail
        );
    }

    #[tokio::test]
    async fn an_empty_spell_language_is_reported_as_such() {
        let config = config_from("engines:\n  spell_language: \"\"\n");
        let probes = probe_spell_language(&config).await;
        assert_eq!(
            find(&probes, "engines.spell_language").map(|p| p.status),
            Some(ProbeStatus::Down)
        );
    }

    #[tokio::test]
    async fn a_missing_binary_is_reported_as_an_install_not_a_config_error() {
        let error = binary_version("definitely-not-a-real-binary-xyz", &["--version"])
            .await
            .expect_err("a missing binary is an error");
        assert!(error.contains("not on PATH"), "{error}");
    }
}
