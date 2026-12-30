use anyhow::Result;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use tracing::warn;

use crate::morphology::AffixAnalyzer;
use crate::names::NameFilter;
use crate::path_filter::{PathFilter, pattern_problem};

#[derive(Debug, Serialize, Deserialize, JsonSchema, Clone)]
pub struct Config {
    /// The workspace this is the config of. Not a key of the file: it is where the engines'
    /// programs run, which look for their own files from there.
    #[serde(skip)]
    pub root: Option<PathBuf>,
    #[serde(default)]
    pub engines: EngineConfig,
    #[serde(default)]
    pub rules: HashMap<String, RuleConfig>,
    /// Which files this project checks, as workspace-relative globs.
    ///
    /// Empty means every file the editor opens and every file the indexer
    /// finds, which is the behaviour this had before the key existed and the
    /// right default for a repository that is mostly prose. It is the wrong
    /// one for a repository that is mostly code with a `docs/` in it: there
    /// the exclude list has to name every directory that is *not* prose, and
    /// it silently stops being right the moment someone adds another one.
    ///
    /// `include` and `exclude` compose the way a type-checker's do -- include
    /// selects, exclude subtracts from the selection -- so narrowing to
    /// `docs/**` and then dropping `docs/_build/**` needs no knowledge of
    /// what else is in the tree.
    ///
    /// `*` and `?` stay within one folder and `**` goes through any number of
    /// them; `docs`, `docs/` and `./docs` are everything in that folder.
    #[serde(default)]
    pub include: Vec<String>,
    /// Which file types to check, as extensions without the leading dot.
    ///
    /// Empty means every type the grammars recognise, which is the default
    /// and what this did before the key existed. `["md"]` restricts the whole
    /// project to Markdown however wide `include` is, which is the common
    /// case that `include` alone can only express by repeating the extension
    /// in every pattern.
    ///
    /// Matched case-insensitively, and a leading dot is accepted and ignored,
    /// because `.md` is how half of everyone will write it.
    #[serde(default)]
    pub file_types: Vec<String>,
    /// Paths not to check, as workspace-relative globs, written as in `include`.
    ///
    /// The built-in list is always in force; anything written here is added
    /// to it. Replacing it instead was the obvious reading and the wrong one:
    /// a config that excluded one directory of its own silently stopped
    /// excluding `node_modules/**`, so adding a single pattern could multiply
    /// the work by a hundred with nothing to say it had.
    #[serde(default = "default_exclude")]
    pub exclude: Vec<String>,
    #[serde(default)]
    pub auto_fix: Vec<AutoFixRule>,
    #[serde(default)]
    pub performance: PerformanceConfig,
    #[serde(default)]
    pub dictionaries: DictionaryConfig,
    #[serde(default)]
    pub languages: LanguageConfig,
    #[serde(default)]
    pub typst: TypstConfig,
    #[serde(default)]
    pub workspace: WorkspaceConfig,
    #[serde(default)]
    pub names: NameConfig,
    #[serde(default)]
    pub morphology: MorphologyConfig,
    #[serde(default)]
    pub identifiers: IdentifierConfig,
}

/// Opt-in suppression of spelling diagnostics on human names.
///
/// Off by default: the failure mode is silently hiding a real misspelling, which is
/// much harder to notice than a stray squiggle on a surname.
///
/// ```yaml
/// names:
///   enabled: true
///   aggressiveness: balanced   # conservative | balanced | aggressive
/// ```
#[derive(Debug, Serialize, Deserialize, JsonSchema, Clone, Default)]
pub struct NameConfig {
    /// Whether to drop spelling diagnostics on tokens detected as human names.
    /// Default: what the editor's own setting says, else `false`.
    #[serde(default)]
    pub enabled: Option<bool>,
    /// How much corroborating evidence a name needs before its diagnostic is dropped.
    /// Default: what the editor's own setting says, else `balanced`.
    #[serde(default)]
    pub aggressiveness: Option<crate::names::Aggressiveness>,
}

impl NameConfig {
    /// How names are looked for, or `None` when they are not. `editor` is what the
    /// editor's settings say, which counts for the keys that are not written here.
    #[must_use]
    pub fn level(&self, editor: &Self) -> Option<crate::names::Aggressiveness> {
        let enabled = self.enabled.or(editor.enabled).unwrap_or_default();
        enabled.then(|| {
            self.aggressiveness
                .or(editor.aggressiveness)
                .unwrap_or_default()
        })
    }
}

/// Acceptance of words built by affixation on material already known.
///
/// On by default, unlike [`NameConfig`]: a name verdict is a guess about a token, while
/// a decomposition is a claim that can be checked — `subalgebra` is accepted only
/// because `algebra` is a word. The failure mode both share is silently hiding a real
/// misspelling, and here it is bounded by the engine's own suggestions.
///
/// ```yaml
/// morphology:
///   enabled: true       # accept prefixed and derived forms of known words
///   inflections: true   # also accept plurals, and some verb forms, of listed words
/// ```
#[derive(Debug, Serialize, Deserialize, JsonSchema, Clone)]
#[schemars(
    description = "Accept words built by affixation on known words: `subalgebra` is accepted because `algebra` is a word."
)]
pub struct MorphologyConfig {
    /// Accept a flagged token that decomposes into a known root.
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// Accept the plurals, and some verb forms, of the words in every list too.
    #[serde(default = "default_true")]
    pub inflections: bool,
}

impl Default for MorphologyConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            inflections: true,
        }
    }
}

/// Silencing of everything engines report inside identifier-shaped tokens.
///
/// On by default, like [`MorphologyConfig`] and for a stronger reason: the decision
/// reads the token's shape and nothing else, so it cannot be fooled by a gazetteer or
/// an unlucky suggestion list. `parse_json_blob` and `getElementById` are not words.
///
/// ```yaml
/// identifiers:
///   enabled: true   # skip snake_case and camelCase tokens
/// ```
#[derive(Debug, Serialize, Deserialize, JsonSchema, Clone)]
#[schemars(
    description = "Skip identifier-shaped tokens: nothing reported inside `parse_json_blob` or `getElementById` is shown."
)]
pub struct IdentifierConfig {
    /// Drop diagnostics whose span lies inside a `snake_case` or `camelCase` token.
    #[serde(default = "default_true")]
    pub enabled: bool,
}

impl Default for IdentifierConfig {
    fn default() -> Self {
        Self { enabled: true }
    }
}

/// Language extension aliasing configuration.
///
/// Maps canonical language IDs to additional file extensions.
/// Built-in extensions (e.g. `.md` → markdown, `.htm` → html) are always
/// included; entries here add to them.
///
/// ```yaml
/// languages:
///   extensions:
///     markdown: [mdx, Rmd]
///     latex: [sty]
/// ```
#[derive(Debug, Serialize, Deserialize, JsonSchema, Clone, Default)]
pub struct LanguageConfig {
    /// Additional file extensions per language ID (without leading dots).
    #[serde(default)]
    pub extensions: HashMap<String, Vec<String>>,
    /// LaTeX-specific settings.
    #[serde(default)]
    pub latex: LaTeXConfig,
}

/// LaTeX-specific configuration.
///
/// ```yaml
/// languages:
///   latex:
///     skip_environments:
///       - prooftree
///       - mycustomenv
/// ```
#[derive(Debug, Serialize, Deserialize, JsonSchema, Clone, Default, PartialEq, Eq)]
pub struct LaTeXConfig {
    /// Extra environment names to skip during prose extraction.
    /// These are checked in addition to the built-in skip list.
    #[serde(default)]
    pub skip_environments: Vec<String>,
    /// Extra command names whose arguments should be skipped during prose
    /// extraction. These are checked in addition to the built-in skip list
    /// (which includes `texttt`, `verb`, `url`, etc.).
    #[serde(default)]
    pub skip_commands: Vec<String>,
    /// Environment names whose text is prose. They are checked like any other;
    /// the editor stops showing its hint to skip them.
    #[serde(default)]
    pub prose_environments: Vec<String>,
}

/// How Typst functions of your own, or from packages, are read.
///
/// Without an entry a function is judged by where its call stands: with text on its
/// line it is part of the sentence, alone on its lines it is not.
///
/// ```yaml
/// typst:
///   inline_functions: [mybold, gls]
///   aside_functions: [todo, sidenote]
/// ```
#[derive(Debug, Serialize, Deserialize, JsonSchema, Clone, Default, PartialEq, Eq)]
pub struct TypstConfig {
    /// Functions whose result stands in the sentence, wherever the call is written.
    /// Named as the call writes it, without `#`: `gls`, `theme.term`.
    #[serde(default)]
    pub inline_functions: Vec<String>,
    /// Functions whose content stands beside the sentence, as a footnote's does: it
    /// is checked by itself and the sentence goes on after the call.
    #[serde(default)]
    pub aside_functions: Vec<String>,
}

impl TypstConfig {
    /// The entries that cannot be meant, as the key they are under and why.
    #[must_use]
    pub fn issues(&self) -> Vec<(&'static str, String)> {
        let lists = [
            ("typst.inline_functions", &self.inline_functions),
            ("typst.aside_functions", &self.aside_functions),
        ];
        let mut out = Vec::new();
        for (key, names) in lists {
            out.extend(
                names
                    .iter()
                    .filter_map(|name| Some((key, not_a_function_name(name)?))),
            );
        }
        out.extend(
            self.aside_functions
                .iter()
                .filter(|name| self.inline_functions.contains(name))
                .map(|name| {
                    (
                        "typst.aside_functions",
                        format!(
                            "\"{name}\" is also in typst.inline_functions; it is read as an \
                             aside. Remove it from one of the two."
                        ),
                    )
                }),
        );
        out
    }
}

/// Why no call could be of a function called `name`, if none could.
fn not_a_function_name(name: &str) -> Option<String> {
    if name.is_empty() {
        return Some("An empty name matches no function; remove it.".to_string());
    }
    let is_identifier = |part: &str| {
        part.starts_with(|c: char| c.is_alphabetic() || c == '_')
            && part
                .chars()
                .all(|c| c.is_alphanumeric() || matches!(c, '_' | '-'))
    };
    if name.split('.').all(is_identifier) {
        return None;
    }
    let meant = name.trim().trim_start_matches('#');
    let meant = meant.split(['(', '[']).next().unwrap_or(meant);
    let hint = if meant != name && meant.split('.').all(is_identifier) {
        format!(" Write \"{meant}\".")
    } else {
        String::new()
    };
    Some(format!(
        "\"{name}\" is not a function name, so it matches no call.{hint}"
    ))
}

/// Workspace-level settings.
///
/// ```yaml
/// workspace:
///   index_on_open: true
/// ```
#[derive(Debug, Serialize, Deserialize, JsonSchema, Clone, Default)]
pub struct WorkspaceConfig {
    /// Whether to run a full workspace index when the project is opened.
    /// Default: what the editor's own setting says, else `false` (only check documents
    /// on open/change).
    #[serde(default)]
    pub index_on_open: Option<bool>,
    /// Custom path for the workspace database file. When empty (default),
    /// databases are stored in the user data directory.
    #[serde(default)]
    pub db_path: Option<String>,
}

/// Performance tuning options. High Performance Mode (HPM) disables
/// expensive engines and external providers, using only harper-core.
#[derive(Debug, Serialize, Deserialize, JsonSchema, Clone)]
pub struct PerformanceConfig {
    /// Enable High Performance Mode (only harper, no LT/externals).
    #[serde(default)]
    pub high_performance_mode: bool,
    /// How long after the last keystroke a check runs, in milliseconds.
    ///
    /// Read by the editor clients, which own the typing loop; the core checks
    /// whatever it is handed, whenever it is handed it.
    #[serde(default = "default_debounce_ms")]
    pub debounce_ms: u64,
    /// The largest file that is checked, in bytes (0 = any). A larger one is not checked
    /// at all, and says so.
    #[serde(default)]
    pub max_file_size: usize,
    /// How many engine answers to keep, keyed by the prose that produced them.
    ///
    /// A keystroke re-checks the whole document although one prose range
    /// changed, so the cache is what keeps a long file responsive. `0`
    /// disables it and re-checks every range on every keystroke.
    #[serde(default = "default_result_cache_entries")]
    pub result_cache_entries: usize,
    /// Longest prose range handed on, in bytes; longer ones are split at
    /// sentence boundaries. `0` disables splitting.
    ///
    /// A range is one cache key and one box in the inspector, so a document
    /// written without blank lines between paragraphs otherwise becomes a
    /// single range and neither the cache nor the inspector can say anything
    /// useful about it.
    #[serde(default = "default_max_range_bytes")]
    pub max_range_bytes: usize,
}

impl Default for PerformanceConfig {
    fn default() -> Self {
        Self {
            high_performance_mode: false,
            debounce_ms: 500,
            max_file_size: 0,
            result_cache_entries: default_result_cache_entries(),
            max_range_bytes: default_max_range_bytes(),
        }
    }
}

/// Long enough that a burst of typing produces one check, short enough that a
/// pause feels answered. The VS Code extension defaults to the same number.
const fn default_debounce_ms() -> u64 {
    500
}

/// Room for the longest document a client sends, for every engine at once,
/// and then some. It has to be: a check walks every range in order, so a
/// document with more ranges than the cache holds evicts each answer before
/// the next check asks for it, and every keystroke re-checks the whole file.
/// A 1 MB Typst file is about 10 000 ranges (headings, list items and
/// paragraphs are each one), and the browser client sends up to 2 Mi
/// characters: some 21 000 ranges, for each of up to four engines. Entries
/// are small (most ranges have no findings), so this costs little memory.
const fn default_result_cache_entries() -> usize {
    131_072
}

/// Several sentences, so the cross-sentence rules still have something to work
/// with, while a keystroke dirties a paragraph's worth of cache rather than a
/// chapter's. Splitting costs nothing on a cold check: the engines pack ranges
/// back together up to `max_request_bytes` before sending them.
const fn default_max_range_bytes() -> usize {
    2048
}

/// Configuration for bundled and additional wordlist dictionaries.
#[derive(Debug, Serialize, Deserialize, JsonSchema, Clone)]
pub struct DictionaryConfig {
    /// Whether to load the bundled domain-specific dictionaries (software terms,
    /// TypeScript, companies, jargon, mathematics). Default: true.
    #[serde(default = "default_true")]
    pub bundled: bool,
    /// Names of individual bundled dictionaries to skip, e.g.
    /// `["companies", "mathematics"]`. Every set loads by default; listing one
    /// here turns off just that one. Ignored when `bundled` is false.
    #[serde(default)]
    pub disabled: Vec<String>,
    /// Paths to additional wordlist files (one word per line, `#` comments).
    /// Relative paths are resolved from the workspace root.
    #[serde(default)]
    pub paths: Vec<String>,
    /// The dictionary of the site the document is edited on, which the web
    /// extension reads there: Typst's personal dictionary, Overleaf's learned
    /// words. `merge` (default) uses it beside the checker's own, `ignore` leaves
    /// it out, `only` uses it instead of the checker's `dictionary.txt` (bundled
    /// sets and `paths` still apply).
    #[serde(default)]
    pub site: SiteDictionaryMode,
    /// Where "Add to dictionary" puts a word: `languagecheck` (default),
    /// the checker's own `dictionary.txt`; `site`, the dictionary of the site
    /// the document is edited on (in the web extension), so the site stops
    /// marking it too; or the path of a wordlist file in the workspace, which
    /// is then read as if it were listed in `paths`.
    #[serde(default)]
    pub add_to: AddTarget,
}

/// The dictionary "Add to dictionary" writes to ([`DictionaryConfig::add_to`]):
/// one of the names, or a wordlist's path.
#[derive(Debug, Serialize, Deserialize, JsonSchema, Clone, PartialEq, Eq)]
#[serde(untagged)]
pub enum AddTarget {
    Named(AddTargetName),
    /// A wordlist file, relative to the workspace root; inside the workspace.
    Path(String),
}

impl Default for AddTarget {
    fn default() -> Self {
        Self::Named(AddTargetName::Languagecheck)
    }
}

impl AddTarget {
    /// The wordlist's path, when the target is one.
    #[must_use]
    pub fn path(&self) -> Option<&str> {
        match self {
            Self::Path(path) => Some(path),
            Self::Named(_) => None,
        }
    }
}

/// The dictionaries "Add to dictionary" can name.
#[derive(Debug, Serialize, Deserialize, JsonSchema, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum AddTargetName {
    /// the checker's own `dictionary.txt`.
    Languagecheck,
    /// The site's own dictionary (Typst's personal dictionary, Overleaf's learned words).
    Site,
}

/// What becomes of a site's own dictionary ([`DictionaryConfig::site`]).
#[derive(Debug, Serialize, Deserialize, JsonSchema, Clone, Copy, Default, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum SiteDictionaryMode {
    /// The site's words and the checker's own.
    #[default]
    Merge,
    /// the checker's own words only.
    Ignore,
    /// The site's words instead of the checker's `dictionary.txt`.
    Only,
}

impl SiteDictionaryMode {
    /// Whether the site's words are accepted.
    #[must_use]
    pub const fn uses_site(self) -> bool {
        !matches!(self, Self::Ignore)
    }

    /// Whether the checker's own `dictionary.txt` is accepted.
    #[must_use]
    pub const fn uses_own(self) -> bool {
        !matches!(self, Self::Only)
    }
}

impl Default for DictionaryConfig {
    fn default() -> Self {
        Self {
            bundled: true,
            disabled: Vec::new(),
            paths: Vec::new(),
            site: SiteDictionaryMode::Merge,
            add_to: AddTarget::Named(AddTargetName::Languagecheck),
        }
    }
}

/// A user-defined find->replace auto-fix rule.
#[derive(Debug, Serialize, Deserialize, JsonSchema, Clone)]
pub struct AutoFixRule {
    /// Pattern to find (plain text, case-sensitive).
    pub find: String,
    /// Replacement text.
    pub replace: String,
    /// Optional context filter: only apply when surrounding text matches.
    #[serde(default)]
    pub context: Option<String>,
    /// Optional description for the rule.
    #[serde(default)]
    pub description: Option<String>,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema, Clone)]
#[serde(from = "EngineConfigWire")]
pub struct EngineConfig {
    pub harper: HarperConfig,
    pub languagetool: LanguageToolConfig,
    pub vale: ValeConfig,
    pub proselint: ProselintConfig,
    pub hunspell: HunspellConfig,
    /// External checker providers registered via config.
    pub external: Vec<ExternalProvider>,
    /// WASM checker plugins loaded via Extism.
    pub wasm_plugins: Vec<WasmPlugin>,
    /// BCP-47 natural language tag for spell/grammar checking (e.g. "en-US", "de-DE").
    pub spell_language: String,
}

/// On-disk form of [`EngineConfig`], carrying the flat pre-nesting keys next to
/// the nested ones.
///
/// `engines.languagetool_url` and `engines.vale_config` were folded into
/// `engines.languagetool.url` and `engines.vale.config` when engine settings
/// became nested structs. serde drops unknown keys without a word, so every
/// config still written the flat way — including the one in our own README —
/// silently fell back to the default `http://localhost:8010`, and the only
/// symptom was a connection error naming a server the user never configured
/// (issue #86). Both spellings are read here, and the flat one warns.
#[derive(Deserialize, JsonSchema)]
#[schemars(
    rename = "EngineConfig",
    description = "Checking engines. Each one takes `true`/`false` or a table of its settings."
)]
struct EngineConfigWire {
    #[serde(
        default = "default_harper_config",
        deserialize_with = "deser_engine_or_bool"
    )]
    #[schemars(with = "EngineSetting<HarperConfig>")]
    harper: HarperConfig,
    #[serde(default, deserialize_with = "deser_engine_or_bool")]
    #[schemars(with = "EngineSetting<LanguageToolConfig>")]
    languagetool: LanguageToolConfig,
    #[serde(default, deserialize_with = "deser_engine_or_bool")]
    #[schemars(with = "EngineSetting<ValeConfig>")]
    vale: ValeConfig,
    #[serde(default, deserialize_with = "deser_engine_or_bool")]
    #[schemars(with = "EngineSetting<ProselintConfig>")]
    proselint: ProselintConfig,
    #[serde(default, deserialize_with = "deser_engine_or_bool")]
    #[schemars(with = "EngineSetting<HunspellConfig>")]
    hunspell: HunspellConfig,
    #[serde(default)]
    external: Vec<ExternalProvider>,
    #[serde(default)]
    wasm_plugins: Vec<WasmPlugin>,
    #[serde(default = "default_spell_language")]
    spell_language: String,
    /// Deprecated alias for `engines.languagetool.url`.
    #[serde(default)]
    #[schemars(extend("deprecated" = true, "deprecationMessage" = "Use `engines.languagetool.url`."))]
    languagetool_url: Option<String>,
    /// Deprecated alias for `engines.vale.config`.
    #[serde(default)]
    #[schemars(extend("deprecated" = true, "deprecationMessage" = "Use `engines.vale.config`."))]
    vale_config: Option<String>,
}

impl From<EngineConfigWire> for EngineConfig {
    fn from(wire: EngineConfigWire) -> Self {
        let EngineConfigWire {
            harper,
            mut languagetool,
            mut vale,
            proselint,
            hunspell,
            external,
            wasm_plugins,
            spell_language,
            languagetool_url,
            vale_config,
        } = wire;

        // The nested key wins when both are present: it is the supported
        // spelling, so a config carrying both is mid-migration.
        if let Some(url) = languagetool_url {
            if languagetool.url == default_lt_url() {
                warn_deprecated_engine_key("engines.languagetool_url", "engines.languagetool.url");
                languagetool.url = url;
            } else {
                warn_ignored_engine_key("engines.languagetool_url", "engines.languagetool.url");
            }
        }
        if let Some(path) = vale_config {
            if vale.config.is_none() {
                warn_deprecated_engine_key("engines.vale_config", "engines.vale.config");
                vale.config = Some(path);
            } else {
                warn_ignored_engine_key("engines.vale_config", "engines.vale.config");
            }
        }

        Self {
            harper,
            languagetool,
            vale,
            proselint,
            hunspell,
            external,
            wasm_plugins,
            spell_language,
        }
    }
}

/// Report a flat pre-nesting key that was honoured but should be rewritten.
fn warn_deprecated_engine_key(old: &str, new: &str) {
    warn!(
        "`{old}` is deprecated and will be removed in a future release; \
         rename it to `{new}`. Honouring it for now."
    );
}

/// Report a flat pre-nesting key that the nested key already overrode.
fn warn_ignored_engine_key(old: &str, new: &str) {
    warn!("`{old}` is ignored because `{new}` is also set; delete the deprecated key.");
}

/// An engine written either as a bool shorthand or as its full settings table.
// The shape for the schema; `deser_engine_or_bool` is what reads it.
#[derive(JsonSchema)]
#[schemars(untagged, rename = "{T}OrBool")]
#[allow(dead_code)]
enum EngineSetting<T> {
    // First, so an editor reporting a typo in the table blames the key, not the type.
    Settings(T),
    /// `true` or `false`: turn the engine on or off with its default settings.
    Enabled(bool),
}

/// Deserialize an engine config from either a bool shorthand or the full struct.
/// `harper: true` → `HarperConfig { enabled: true, ..default }`.
///
/// Read by way of a YAML value and not an untagged enum, which refuses a key
/// with nothing after it (`linters:`) that the rest of the config takes as
/// unset, and says of any mistake only that no variant matched.
fn deser_engine_or_bool<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::de::DeserializeOwned + EngineToggle + Default,
{
    match serde_yaml::Value::deserialize(deserializer)? {
        serde_yaml::Value::Bool(enabled) => {
            let mut cfg = T::default();
            cfg.set_enabled(enabled);
            Ok(cfg)
        }
        settings => serde_yaml::from_value(settings).map_err(serde::de::Error::custom),
    }
}

/// Trait for engine configs that can be toggled with a bool shorthand.
pub trait EngineToggle {
    fn enabled(&self) -> bool;
    fn set_enabled(&mut self, v: bool);
}

/// Harper engine configuration.
#[derive(Debug, Serialize, Deserialize, JsonSchema, Clone)]
pub struct HarperConfig {
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// Harper dialect: `American`, `British`, `Canadian`, `Australian` or `Indian`.
    #[serde(default = "default_dialect")]
    #[schemars(extend("enum" = ["American", "British", "Canadian", "Australian", "Indian"]))]
    pub dialect: String,
    /// Per-rule toggles. Key is the rule name (e.g. `LongSentences`), value
    /// is `true`/`false`. Omitted rules use the curated default.
    #[serde(default)]
    pub linters: HashMap<String, bool>,
}

impl Default for HarperConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            dialect: "American".to_string(),
            linters: HashMap::new(),
        }
    }
}

fn default_harper_config() -> HarperConfig {
    HarperConfig::default()
}

fn default_dialect() -> String {
    "American".to_string()
}

impl EngineToggle for HarperConfig {
    fn enabled(&self) -> bool {
        self.enabled
    }
    fn set_enabled(&mut self, v: bool) {
        self.enabled = v;
    }
}

/// `LanguageTool` engine configuration.
#[derive(Debug, Serialize, Deserialize, JsonSchema, Clone)]
pub struct LanguageToolConfig {
    #[serde(default)]
    pub enabled: bool,
    /// `LanguageTool` server URL.
    #[serde(default = "default_lt_url")]
    pub url: String,
    /// Checking level: `default` or `picky` (enables stricter rules).
    #[serde(default = "default_lt_level")]
    #[schemars(extend("enum" = ["default", "picky"]))]
    pub level: String,
    /// User's native language for false-friends detection (BCP-47 tag).
    #[serde(default)]
    pub mother_tongue: Option<String>,
    /// Rule IDs to disable (e.g. `["WHITESPACE_RULE"]`).
    #[serde(default)]
    pub disabled_rules: Vec<String>,
    /// Rule IDs to enable beyond defaults.
    #[serde(default)]
    pub enabled_rules: Vec<String>,
    /// Category IDs to disable.
    #[serde(default)]
    pub disabled_categories: Vec<String>,
    /// Category IDs to enable.
    #[serde(default)]
    pub enabled_categories: Vec<String>,
    /// How many `/v2/check` requests may be in flight at once.
    ///
    /// Lower this when pointing at a shared or rate-limited server; `1`
    /// restores serial checking.
    #[serde(default = "default_lt_max_concurrent_requests")]
    pub max_concurrent_requests: usize,
    /// How much prose to put in one `/v2/check`, in bytes.
    ///
    /// Prose ranges are packed up to this size before being sent. A range that
    /// exceeds it on its own still gets a request of its own; `0` disables
    /// packing and restores one request per range.
    #[serde(default = "default_lt_max_request_bytes")]
    pub max_request_bytes: usize,
}

impl Default for LanguageToolConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            url: default_lt_url(),
            level: "default".to_string(),
            mother_tongue: None,
            disabled_rules: Vec::new(),
            enabled_rules: Vec::new(),
            disabled_categories: Vec::new(),
            enabled_categories: Vec::new(),
            max_concurrent_requests: default_lt_max_concurrent_requests(),
            max_request_bytes: default_lt_max_request_bytes(),
        }
    }
}

fn default_lt_level() -> String {
    "default".to_string()
}

/// Enough parallelism to hide per-request latency on a local server without
/// swamping a shared one — measured saturation point is around 8.
const fn default_lt_max_concurrent_requests() -> usize {
    8
}

/// Measured against a local `LanguageTool` 6.x, a `/v2/check` costs about
/// 8 ms flat plus 20.6 us per byte. Per prose range that flat cost dominates —
/// a 36 kB Typst document is 109 ranges of median 156 bytes, so 872 ms of the
/// wall clock is request overhead alone. Packing to 4 kB leaves overhead under
/// a tenth of the request and keeps each one short enough that the concurrency
/// window stays full; 8 kB and above buys little and delays the first result.
const fn default_lt_max_request_bytes() -> usize {
    4096
}

/// Hunspell: spelling for the languages the other engines do not read.
///
/// ```yaml
/// engines:
///   hunspell:
///     enabled: true
///     languages: ["he", "la"]
///     dictionary_paths:
///       la: /opt/dictionaries/latin
/// ```
#[derive(Debug, Default, Serialize, Deserialize, JsonSchema, Clone)]
pub struct HunspellConfig {
    /// Off by default, like every engine that needs something installed.
    #[serde(default)]
    pub enabled: bool,
    /// Languages to check with Hunspell, as BCP-47 tags.
    ///
    /// Naming them ahead of time is what lets a pack be fetched before it is
    /// needed rather than mid-document, and what keeps this engine to the gaps
    /// -- leave English out and Harper keeps it. Empty means any language with
    /// a pack behind it, which is the discovery mode and not the tidy one.
    #[serde(default)]
    pub languages: Vec<String>,
    /// Per-language override: a directory, an `.aff`/`.dic` stem, or either
    /// file of the pair. Beats every search path, so a pinned dictionary is
    /// definitely the one in use.
    #[serde(default)]
    pub dictionary_paths: HashMap<String, String>,
    /// Extra directories to search, before the platform's own.
    #[serde(default)]
    pub search_paths: Vec<String>,
}

impl EngineToggle for HunspellConfig {
    fn enabled(&self) -> bool {
        self.enabled
    }
    fn set_enabled(&mut self, v: bool) {
        self.enabled = v;
    }
}

impl EngineToggle for LanguageToolConfig {
    fn enabled(&self) -> bool {
        self.enabled
    }
    fn set_enabled(&mut self, v: bool) {
        self.enabled = v;
    }
}

/// Vale engine configuration.
#[derive(Debug, Default, Serialize, Deserialize, JsonSchema, Clone)]
pub struct ValeConfig {
    #[serde(default)]
    pub enabled: bool,
    /// Path to `.vale.ini`. When empty, Vale uses its own search logic.
    #[serde(default)]
    pub config: Option<String>,
}

impl EngineToggle for ValeConfig {
    fn enabled(&self) -> bool {
        self.enabled
    }
    fn set_enabled(&mut self, v: bool) {
        self.enabled = v;
    }
}

/// Proselint engine configuration.
#[derive(Debug, Default, Serialize, Deserialize, JsonSchema, Clone)]
pub struct ProselintConfig {
    #[serde(default)]
    pub enabled: bool,
    /// Path to `proselint.json` config. When empty, proselint uses its own search logic.
    #[serde(default)]
    pub config: Option<String>,
}

impl EngineToggle for ProselintConfig {
    fn enabled(&self) -> bool {
        self.enabled
    }
    fn set_enabled(&mut self, v: bool) {
        self.enabled = v;
    }
}

/// An external checker binary that communicates via stdin/stdout JSON.
///
/// The binary receives `{"text": "...", "language_id": "..."}` on stdin
/// and returns `[{"start_byte": N, "end_byte": N, "message": "...", ...}]` on stdout.
#[derive(Debug, Serialize, Deserialize, JsonSchema, Clone)]
pub struct ExternalProvider {
    /// Display name for this provider.
    pub name: String,
    /// Path to the executable.
    pub command: String,
    /// Optional arguments to pass to the command.
    #[serde(default)]
    pub args: Vec<String>,
    /// File extensions this provider parses, without the dot (empty = all).
    ///
    /// The markup it understands, which is a different question from the
    /// language it speaks.
    #[serde(default)]
    pub extensions: Vec<String>,
    /// BCP-47 tags this provider checks (empty = all).
    ///
    /// Without this a provider claims every language, including ones it has
    /// no idea what to do with -- and claiming a language suppresses the
    /// report that says nothing could check it.
    #[serde(default)]
    pub languages: Vec<String>,
}

/// A WASM plugin loaded via Extism.
///
/// Plugins must export a `check` function that receives a JSON string
/// `{"text": "...", "language_id": "..."}` and returns a JSON array of diagnostics.
#[derive(Debug, Serialize, Deserialize, JsonSchema, Clone)]
pub struct WasmPlugin {
    /// Display name for this plugin.
    pub name: String,
    /// Path to the `.wasm` file (relative to workspace root or absolute).
    pub path: String,
    /// File extensions this plugin parses, without the dot (empty = all).
    #[serde(default)]
    pub extensions: Vec<String>,
    /// BCP-47 tags this plugin checks (empty = all).
    #[serde(default)]
    pub languages: Vec<String>,
}

impl Default for EngineConfig {
    fn default() -> Self {
        Self {
            harper: HarperConfig::default(),
            languagetool: LanguageToolConfig::default(),
            vale: ValeConfig::default(),
            proselint: ProselintConfig::default(),
            hunspell: HunspellConfig::default(),
            external: Vec::new(),
            wasm_plugins: Vec::new(),
            spell_language: default_spell_language(),
        }
    }
}

#[derive(Debug, Serialize, Deserialize, JsonSchema, Clone)]
pub struct RuleConfig {
    /// Severity to report this rule at, or `off` to drop it. Case-insensitive.
    #[schemars(extend("enum" = ["error", "warning", "info", "information", "hint", "off", null]))]
    pub severity: Option<String>,
}

const fn default_true() -> bool {
    true
}
fn default_lt_url() -> String {
    "http://localhost:8010".to_string()
}
fn default_spell_language() -> String {
    "en-US".to_string()
}
/// Fit the schema's defaults to what an editor makes of them.
///
/// yaml-language-server writes a `default` out as text when its key is
/// completed, and does it wrongly for two kinds of value. The items of a list
/// are not quoted, so `**/target/**` is read as an alias and the file no longer
/// parses. An empty list or map inside a table is left out after its key, which
/// is then null and of the wrong type.
fn make_completions_safe(schema: &mut serde_json::Value) {
    drop_empty_defaults(schema);
    if let Some(exclude) = schema.pointer_mut("/properties/exclude") {
        // What a config adds to the built-in list, which is nothing.
        exclude["default"] = serde_json::json!([]);
    }
    // A leading `^` has the rest inserted as it stands, quotes included.
    let quoted: Vec<String> = default_exclude()
        .iter()
        .map(|pattern| format!("^\"{pattern}\""))
        .collect();
    schema["defaultSnippets"] = serde_json::json!([{
        "label": "exclude (built-in list)",
        "description": "The patterns that are always excluded, written out. \
                        They hold without being in the config.",
        "body": { "exclude": quoted },
    }]);
}

/// Take the empty lists and maps out of every table given as a `default`.
///
/// A null stays: only a key that may be null has one.
fn drop_empty_defaults(schema: &mut serde_json::Value) {
    use serde_json::Value;

    fn is_empty(value: &Value) -> bool {
        match value {
            Value::Array(items) => items.is_empty(),
            Value::Object(table) => table.is_empty(),
            _ => false,
        }
    }
    fn prune(value: &mut Value) {
        if let Value::Object(table) = value {
            table.values_mut().for_each(prune);
            table.retain(|_, entry| !is_empty(entry));
        }
    }
    match schema {
        Value::Object(table) => {
            for (key, value) in table {
                if key == "default" {
                    prune(value);
                } else {
                    drop_empty_defaults(value);
                }
            }
        }
        Value::Array(items) => items.iter_mut().for_each(drop_empty_defaults),
        _ => {}
    }
}

/// The excludes that hold in every project, on top of a config's own.
pub(crate) fn default_exclude() -> Vec<String> {
    // Each directory name carries a `**/` prefix because a glob is anchored
    // at the start of the workspace-relative path. Written as `.venv/**`
    // these covered a virtualenv at the repository root and nothing else, so
    // `docs/.venv/` was walked in full -- a thousand findings from
    // site-packages READMEs nobody here wrote.
    vec![
        "**/node_modules/**".to_string(),
        "**/.git/**".to_string(),
        "**/target/**".to_string(),
        "**/dist/**".to_string(),
        "**/build/**".to_string(),
        "**/.next/**".to_string(),
        "**/.nuxt/**".to_string(),
        "**/vendor/**".to_string(),
        "**/__pycache__/**".to_string(),
        "**/.venv/**".to_string(),
        "**/venv/**".to_string(),
        "**/.tox/**".to_string(),
        "**/.mypy_cache/**".to_string(),
        "**/*.min.js".to_string(),
        "**/*.min.css".to_string(),
        "**/*.bundle.js".to_string(),
        "package-lock.json".to_string(),
        "yarn.lock".to_string(),
        "pnpm-lock.yaml".to_string(),
    ]
}

impl Config {
    /// Load configuration, warning and falling back to defaults if it cannot be read.
    ///
    /// `load` fails on a malformed `.languagecheck.yaml` — a bad indent, a typo'd enum — and
    /// callers used to answer that with a bare `Config::default()`, so a rejected file was
    /// indistinguishable from an absent one and the user's overrides silently did nothing.
    /// A missing file is not an error and is not reported; an unreadable one is.
    ///
    /// Callers with no `tracing` subscriber installed (the CLI binary) must report to stderr
    /// themselves rather than call this, or the warning goes nowhere.
    #[must_use]
    pub fn load_or_warn(workspace_root: &Path) -> Self {
        Self::load(workspace_root).unwrap_or_else(|e| {
            warn!(
                root = %workspace_root.display(),
                "Ignoring unreadable workspace config, using defaults: {e}"
            );
            Self::default_in(workspace_root)
        })
    }

    /// The config of a workspace that has none.
    fn default_in(workspace_root: &Path) -> Self {
        Self {
            root: Some(workspace_root.to_path_buf()),
            ..Self::default()
        }
    }

    /// What accepts the affixed forms of known words, unless the config has it off.
    #[must_use]
    pub fn affix_analyzer(&self) -> Option<AffixAnalyzer> {
        self.morphology
            .enabled
            .then(|| AffixAnalyzer::new(&self.engines.spell_language))
    }

    /// What tells names from misspellings, when that is on. `editor` is what the
    /// editor's own settings say, which counts where the config is silent.
    #[must_use]
    pub fn name_filter(&self, editor: &NameConfig) -> Option<NameFilter> {
        self.names
            .level(editor)
            .map(|level| NameFilter::new(level, &self.engines.spell_language))
    }

    /// Whether `exclude` covers this path.
    ///
    /// Relative to the workspace, as [`PathFilter`] reads the patterns. To ask about
    /// many files, make one of those.
    #[must_use]
    pub fn excludes(&self, path: &Path, workspace_root: &Path) -> bool {
        PathFilter::new(self, workspace_root).excludes(path)
    }

    /// Whether `include` selects this path.
    ///
    /// An empty `include` selects everything, so a config that never mentions
    /// the key behaves as it always did.
    #[must_use]
    pub fn includes(&self, path: &Path, workspace_root: &Path) -> bool {
        PathFilter::new(self, workspace_root).includes(path)
    }

    /// Whether `file_types` admits this path's extension.
    ///
    /// An empty list admits everything, so a config that never mentions the
    /// key behaves as it always did. A path with no extension is admitted
    /// too: the list is a restriction on types, and a file that has no type
    /// was never selected by one.
    #[must_use]
    pub fn admits_type(&self, path: &Path) -> bool {
        path.extension()
            .and_then(|e| e.to_str())
            .is_none_or(|ext| crate::engines::declares_extension(&self.file_types, Some(ext)))
    }

    /// Whether this project checks this file at all.
    ///
    /// The one question the indexer, the CLI and the editor all have to
    /// answer the same way: a file the editor still checks after the indexer
    /// skipped it is the inconsistency this exists to avoid. `include`
    /// selects and `exclude` subtracts, so an excluded path stays excluded
    /// however explicitly `include` names it. A config file is never checked,
    /// whatever the lists say.
    #[must_use]
    pub fn checks(&self, path: &Path, workspace_root: &Path) -> bool {
        PathFilter::new(self, workspace_root).checks(path)
    }
}

impl Config {
    /// Fold the built-in excludes into whatever the file supplied.
    ///
    /// Done at load so every later reader -- the editor, the indexer, the
    /// CLI and `config show` -- sees one list, and the list it sees is the
    /// one in force.
    fn merge_default_excludes(&mut self) {
        for pattern in default_exclude() {
            if !self.exclude.contains(&pattern) {
                self.exclude.push(pattern);
            }
        }
    }

    /// Make workspace-relative paths in the config absolute.
    ///
    /// A path in `.languagecheck.yaml` means "relative to the workspace",
    /// which is the only reading that makes sense to whoever wrote it. It was
    /// reaching Vale as written, and Vale is spawned by the core, whose
    /// working directory is wherever the editor started it -- so the
    /// documented `config: ".vale.ini"` worked from the CLI, where the two
    /// coincide, and silently did nothing in VS Code, where they do not. The
    /// dictionary paths were already resolved against the root; this brings
    /// the rest into line.
    ///
    /// An absolute path is left alone. So is an external provider's command
    /// when it is a bare name: that form is looked up on PATH, and making it
    /// workspace-relative would break the one spelling that has no reason to
    /// be.
    fn resolve_paths(&mut self, workspace_root: &Path) {
        self.root = Some(workspace_root.to_path_buf());
        let absolute = |value: &str| -> String {
            let path = Path::new(value);
            if path.is_absolute() {
                value.to_string()
            } else {
                workspace_root.join(path).to_string_lossy().into_owned()
            }
        };

        if let Some(vale_config) = &self.engines.vale.config {
            self.engines.vale.config = Some(absolute(vale_config));
        }
        if let Some(proselint_config) = &self.engines.proselint.config {
            self.engines.proselint.config = Some(absolute(proselint_config));
        }
        let hunspell = &mut self.engines.hunspell;
        for path in hunspell
            .search_paths
            .iter_mut()
            .chain(hunspell.dictionary_paths.values_mut())
        {
            *path = absolute(path);
        }
        for plugin in &mut self.engines.wasm_plugins {
            plugin.path = absolute(&plugin.path);
        }
        for provider in &mut self.engines.external {
            // Only when it is written as a path. A bare name is looked up on
            // PATH, and turning `my-checker` into `<root>/my-checker` would
            // break the one form that has no reason to be workspace-relative.
            if provider.command.contains(std::path::MAIN_SEPARATOR)
                || provider.command.contains('/')
            {
                provider.command = absolute(&provider.command);
            }
        }
    }

    /// Remove the keys that run or load code, returning the names of those
    /// that held anything.
    ///
    /// `engines.external` runs programs and `engines.wasm_plugins` loads
    /// modules. A workspace file is written by whoever wrote the repository,
    /// so an editor that opens a cloned repository must not run them until the
    /// user has said the workspace is trusted.
    pub fn drop_code(&mut self) -> Vec<&'static str> {
        let mut dropped = Vec::new();
        if !self.engines.external.is_empty() {
            dropped.push("engines.external");
            self.engines.external.clear();
        }
        if !self.engines.wasm_plugins.is_empty() {
            dropped.push("engines.wasm_plugins");
            self.engines.wasm_plugins.clear();
        }
        dropped
    }

    /// What a config for a browser extension's workspace may not hold, as
    /// messages naming the key; empty when it may be used. Such a workspace
    /// is a directory of the native host's, and its config is written from a
    /// browser, so it may not run or load code (external providers, WASM
    /// plugins), choose where the core writes (`workspace.db_path`), or name
    /// files outside the workspace (absolute paths, `~`, `..`). Text that
    /// does not parse holds nothing to refuse: the loader rejects it whole.
    #[must_use]
    pub fn web_confinement_violations(text: &str, format: &str) -> Vec<String> {
        let parsed: std::result::Result<Self, String> = if format.eq_ignore_ascii_case("json") {
            serde_json::from_str(text).map_err(|e| e.to_string())
        } else {
            serde_yaml::from_str(text).map_err(|e| e.to_string())
        };
        let Ok(config) = parsed else {
            return Vec::new();
        };
        let mut out = Vec::new();
        if !config.engines.external.is_empty() {
            out.push(
                "engines.external runs programs, which a browser workspace's config may not."
                    .to_owned(),
            );
        }
        if !config.engines.wasm_plugins.is_empty() {
            out.push(
                "engines.wasm_plugins loads code, which a browser workspace's config may not."
                    .to_owned(),
            );
        }
        if config.workspace.db_path.is_some() {
            out.push("workspace.db_path chooses where the core writes, which a browser workspace's config may not.".to_owned());
        }
        let outside = |value: &str| {
            value.starts_with('~')
                || Path::new(value).components().any(|part| {
                    matches!(
                        part,
                        std::path::Component::ParentDir
                            | std::path::Component::Prefix(_)
                            | std::path::Component::RootDir
                    )
                })
        };
        let mut check = |key: &str, value: &str| {
            if outside(value) {
                out.push(format!(
                    "{key} must name a file inside the workspace, not {value}."
                ));
            }
        };
        if let Some(path) = &config.engines.vale.config {
            check("engines.vale.config", path);
        }
        if let Some(path) = &config.engines.proselint.config {
            check("engines.proselint.config", path);
        }
        for path in &config.dictionaries.paths {
            check("dictionaries.paths", path);
        }
        if let Some(path) = config.dictionaries.add_to.path() {
            check("dictionaries.add_to", path);
        }
        for path in config.engines.hunspell.dictionary_paths.values() {
            check("engines.hunspell.dictionary_paths", path);
        }
        for path in &config.engines.hunspell.search_paths {
            check("engines.hunspell.search_paths", path);
        }
        out
    }

    /// Parse a config from text that is not on disk yet.
    ///
    /// The editor asks about the buffer it is showing, which is not the file
    /// the engines are running under: a half-typed URL has to be answerable
    /// before it is saved, or the feedback arrives after the mistake has
    /// already been committed. Relative paths still resolve against
    /// `workspace_root`, because that is what they will mean once the file is
    /// written.
    ///
    /// `format` is the file's extension when the caller knows it. YAML 1.2 is
    /// a superset of JSON, so the YAML parser reads both and "json" only
    /// picks the stricter reader for a better error message.
    pub fn parse_text(text: &str, workspace_root: &Path, format: &str) -> Result<Self> {
        let mut config: Self = if format.eq_ignore_ascii_case("json") {
            serde_json::from_str(text)?
        } else {
            serde_yaml::from_str(text)?
        };
        config.merge_default_excludes();
        config.resolve_paths(workspace_root);
        Ok(config)
    }

    /// Every unknown key in `text`, as dotted paths, for a caller that wants
    /// to report them against a position instead of a log line.
    ///
    /// [`warn_unknown_keys`] writes the same finding to the log, which is
    /// where it went before anything could draw it.
    #[must_use]
    pub fn unknown_key_paths(text: &str) -> Vec<String> {
        let Ok(value) = serde_yaml::from_str::<serde_yaml::Value>(text) else {
            return Vec::new();
        };
        unknown_keys(&value)
    }

    /// The values that cannot be meant, as the key they are under and why.
    #[must_use]
    pub fn issues(&self) -> Vec<(String, String)> {
        let mut out: Vec<(String, String)> = self
            .rules
            .iter()
            .filter_map(|(rule, config)| {
                let severity = config.severity.as_deref()?;
                crate::rules::severity_named(severity).is_none().then(|| {
                    let message = format!(
                        "\"{severity}\" is not a severity, so the rule keeps its own; use error, \
                         warning, info, hint or off."
                    );
                    (format!("rules.{rule}.severity"), message)
                })
            })
            .collect();
        out.sort();
        for (list, patterns) in [("include", &self.include), ("exclude", &self.exclude)] {
            out.extend(patterns.iter().enumerate().filter_map(|(index, pattern)| {
                Some((format!("{list}.{index}"), pattern_problem(pattern)?))
            }));
        }
        let typst = self.typst.issues().into_iter();
        out.extend(typst.map(|(key, message)| (key.to_string(), message)));
        out
    }

    /// JSON Schema for `.languagecheck.yaml`, for editor completion and validation.
    ///
    /// Every table is closed to unknown keys, which serde drops without a word; see
    /// [`Self::unknown_key_paths`].
    #[must_use]
    pub fn json_schema() -> serde_json::Value {
        let mut schema = schemars::generate::SchemaSettings::draft07()
            .with_transform(schemars::transform::RecursiveTransform(
                |schema: &mut schemars::Schema| {
                    if schema.get("properties").is_some()
                        && schema.get("additionalProperties").is_none()
                    {
                        schema.insert("additionalProperties".into(), false.into());
                    }
                    // VS Code renders `markdownDescription` and shows `description` verbatim.
                    if let Some(text) = schema.get("description").cloned() {
                        schema.insert("markdownDescription".into(), text);
                    }
                },
            ))
            .into_generator()
            .into_root_schema_for::<Self>();
        schema.insert("title".into(), ".languagecheck.yaml".into());
        let mut schema = schema.to_value();
        make_completions_safe(&mut schema);
        schema
    }

    /// The names a workspace config may have, in the order they are tried.
    ///
    /// The first one present is the config, whole: a `.yml` beside a `.yaml`
    /// is never read, let alone merged.
    pub const FILE_NAMES: [&'static str; 3] = [
        ".languagecheck.yaml",
        ".languagecheck.yml",
        ".languagecheck.json",
    ];

    /// Whether `path` is a workspace config, of this workspace or of one
    /// nested in it. Its keys and values are not prose, and a correction
    /// applied to one breaks the config.
    #[must_use]
    pub fn is_config_file(path: &Path) -> bool {
        path.file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| Self::FILE_NAMES.contains(&name))
    }

    /// The config file in force for `workspace_root`, if there is one.
    #[must_use]
    pub fn file_in(workspace_root: &Path) -> Option<PathBuf> {
        Self::FILE_NAMES
            .iter()
            .map(|name| workspace_root.join(name))
            .find(|path| path.exists())
    }

    /// Largest config text an editor may write through the core.
    pub const MAX_TEXT_BYTES: usize = 256 * 1024;

    /// The config text in force for `workspace_root`: its file name and text,
    /// or the name a write would create and `None` when there is no config.
    pub fn read_text(workspace_root: &Path) -> std::io::Result<(&'static str, Option<String>)> {
        for name in Self::FILE_NAMES {
            let path = workspace_root.join(name);
            if path.exists() {
                return Ok((name, Some(std::fs::read_to_string(path)?)));
            }
        }
        Ok((Self::FILE_NAMES[0], None))
    }

    /// Replaces the config in force with `text`, or creates
    /// `.languagecheck.yaml`. Written to a temporary file beside it and
    /// renamed over it, so the loader never reads half a file.
    pub fn write_text(workspace_root: &Path, text: &str) -> Result<PathBuf> {
        use std::io::Write as _;
        if text.len() > Self::MAX_TEXT_BYTES {
            anyhow::bail!(
                "the config is {} bytes; at most {} are written",
                text.len(),
                Self::MAX_TEXT_BYTES
            );
        }
        let target = Self::file_in(workspace_root)
            .unwrap_or_else(|| workspace_root.join(Self::FILE_NAMES[0]));
        // A name no one can have prepared, created only if nothing is there:
        // `create_new` refuses an existing file and does not follow a
        // symlink, so the write cannot be redirected elsewhere.
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_nanos());
        let staging = workspace_root.join(format!(
            ".languagecheck.writing-{}-{nonce}",
            std::process::id()
        ));
        let written = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&staging)
            .and_then(|mut file| {
                file.write_all(text.as_bytes())
                    .and_then(|()| file.sync_all())
            });
        if let Err(error) = written {
            std::fs::remove_file(&staging).ok();
            return Err(error.into());
        }
        if let Err(error) = std::fs::rename(&staging, &target) {
            std::fs::remove_file(&staging).ok();
            return Err(error.into());
        }
        Ok(target)
    }

    pub fn load(workspace_root: &Path) -> Result<Self> {
        let Some(path) = Self::file_in(workspace_root) else {
            return Ok(Self::default_in(workspace_root));
        };
        let content = std::fs::read_to_string(&path)?;
        let mut config: Self = if path.extension().is_some_and(|ext| ext == "json") {
            serde_json::from_str(&content)?
        } else {
            warn_duplicate_rule_keys(&content);
            serde_yaml::from_str(&content)?
        };
        // YAML 1.2 is a superset of JSON, so one key scanner covers both formats.
        warn_unknown_keys(&serde_yaml::from_str(&content)?);
        for (key, message) in config.issues() {
            warn!("{key}: {message}");
        }
        config.merge_default_excludes();
        config.resolve_paths(workspace_root);
        Ok(config)
    }

    /// Apply user-defined auto-fix rules to the given text, returning the modified text
    /// and the number of replacements made.
    #[must_use]
    pub fn apply_auto_fixes(&self, text: &str) -> (String, usize) {
        let mut result = text.to_string();
        let mut total = 0;

        for rule in &self.auto_fix {
            if let Some(ctx) = &rule.context
                && !result.contains(ctx.as_str())
            {
                continue;
            }
            let count = result.matches(&rule.find).count();
            if count > 0 {
                result = result.replace(&rule.find, &rule.replace);
                total += count;
            }
        }

        (result, total)
    }
}

/// Collect rule keys that appear more than once under the top-level `rules:`
/// mapping of a raw YAML config, in first-seen order.
///
/// `serde_yaml` silently keeps only the last value for a duplicated mapping
/// key, so duplicates vanish after parsing; this scans the raw text so they can
/// be surfaced. Recognizes block-style child keys (`  some.rule:` on its own
/// line) at the mapping's first child indentation.
fn duplicate_rule_keys(content: &str) -> Vec<String> {
    let mut in_rules = false;
    let mut child_indent: Option<usize> = None;
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut duplicates: Vec<String> = Vec::new();

    for line in content.lines() {
        if line.trim().is_empty() {
            continue;
        }
        let indent = line.len() - line.trim_start().len();

        if !in_rules {
            if indent == 0 && line.trim() == "rules:" {
                in_rules = true;
            }
            continue;
        }

        // A new top-level key ends the rules block.
        if indent == 0 {
            break;
        }

        let child = *child_indent.get_or_insert(indent);
        if indent != child {
            continue; // deeper line (e.g. `severity: ...`), not a rule key
        }
        if let Some(key) = line.trim().strip_suffix(':') {
            let key = key.trim().to_string();
            if !key.is_empty() && !seen.insert(key.clone()) && !duplicates.contains(&key) {
                duplicates.push(key);
            }
        }
    }

    duplicates
}

/// The dotted paths of the keys in `value` that the schema of [`Config`] does not have.
///
/// From the schema, which is generated from the types that are read, so a key that is
/// added or removed there is known or unknown here too.
fn unknown_keys(value: &serde_yaml::Value) -> Vec<String> {
    static SCHEMA: LazyLock<serde_json::Value> = LazyLock::new(Config::json_schema);
    let mut found = Vec::new();
    find_unknown_keys(value, &shapes(&SCHEMA, &SCHEMA), &SCHEMA, "", &mut found);
    found
}

/// Adds the unknown keys of `value`, which stands at `path` and has one of `allowed`.
fn find_unknown_keys(
    value: &serde_yaml::Value,
    allowed: &[&serde_json::Value],
    root: &serde_json::Value,
    path: &str,
    found: &mut Vec<String>,
) {
    let below = |key: &str| {
        if path.is_empty() {
            key.to_string()
        } else {
            format!("{path}.{key}")
        }
    };
    if let Some(items) = value.as_sequence() {
        let inner: Vec<_> = allowed
            .iter()
            .filter_map(|shape| shape.get("items"))
            .flat_map(|items| shapes(items, root))
            .collect();
        for (index, item) in items.iter().enumerate() {
            find_unknown_keys(item, &inner, root, &below(&index.to_string()), found);
        }
    }
    let Some(map) = value.as_mapping() else {
        return;
    };
    let tables: Vec<_> = allowed
        .iter()
        .filter(|shape| shape.get("additionalProperties").is_some())
        .collect();
    // A table where something else belongs is an error of its own.
    if tables.is_empty() {
        return;
    }
    for (key, value) in map {
        let Some(key) = key.as_str() else { continue };
        let inner: Vec<_> = tables
            .iter()
            .filter_map(|table| {
                let named = table.get("properties").and_then(|keys| keys.get(key));
                named.or_else(|| {
                    table
                        .get("additionalProperties")
                        .filter(|any| any.is_object())
                })
            })
            .collect();
        if inner.is_empty() {
            found.push(below(key));
            continue;
        }
        let inner: Vec<_> = inner.into_iter().flat_map(|s| shapes(s, root)).collect();
        find_unknown_keys(value, &inner, root, &below(key), found);
    }
}

/// `schema` and every schema it refers to or is put together from.
fn shapes<'a>(
    schema: &'a serde_json::Value,
    root: &'a serde_json::Value,
) -> Vec<&'a serde_json::Value> {
    let mut all = vec![schema];
    let mut next = 0;
    while let Some(&schema) = all.get(next) {
        next += 1;
        let referred = schema.get("$ref").and_then(serde_json::Value::as_str);
        all.extend(referred.and_then(|to| root.pointer(to.trim_start_matches('#'))));
        for parts in ["allOf", "anyOf", "oneOf"] {
            all.extend(
                schema
                    .get(parts)
                    .and_then(serde_json::Value::as_array)
                    .into_iter()
                    .flatten(),
            );
        }
    }
    all
}

/// Warn about config keys nothing reads.
///
/// serde ignores what it does not recognise, so a typo'd or renamed key is
/// indistinguishable from an absent one: the setting simply never takes effect
/// and the user is left debugging the default. Reporting them turns a silent
/// no-op into a line in the log.
fn warn_unknown_keys(value: &serde_yaml::Value) {
    let unknown = unknown_keys(value);
    if !unknown.is_empty() {
        warn!(keys = ?unknown, "Unknown keys in workspace config; they have no effect.");
    }
}

/// Log a warning if a raw YAML config contains duplicate rule keys.
fn warn_duplicate_rule_keys(content: &str) {
    let duplicates = duplicate_rule_keys(content);
    if !duplicates.is_empty() {
        warn!(
            duplicates = ?duplicates,
            "Duplicate rule keys in .languagecheck.yaml; only the last entry for each takes \
             effect. Remove the extra copies to keep the ignore list clean."
        );
    }
}

impl Default for Config {
    fn default() -> Self {
        Self {
            root: None,
            engines: EngineConfig::default(),
            rules: HashMap::new(),
            // Empty: a config that never mentions `include` checks
            // everything, which is what this did before the key existed.
            include: Vec::new(),
            file_types: Vec::new(),
            exclude: default_exclude(),
            auto_fix: Vec::new(),
            performance: PerformanceConfig::default(),
            dictionaries: DictionaryConfig::default(),
            languages: LanguageConfig::default(),
            typst: TypstConfig::default(),
            workspace: WorkspaceConfig::default(),
            names: NameConfig::default(),
            morphology: MorphologyConfig::default(),
            identifiers: IdentifierConfig::default(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_browser_workspace_config_may_not_run_code_write_elsewhere_or_name_outside_files() {
        let refused = |text: &str| Config::web_confinement_violations(text, "yaml");
        assert!(refused("engines:\n  harper: true\n  vale:\n    enabled: true\n    config: styles/.vale.ini\ndictionaries:\n  paths: [words.txt]\n").is_empty());
        assert_eq!(
            refused("engines:\n  external:\n    - name: x\n      command: /bin/sh\n").len(),
            1
        );
        assert_eq!(
            refused("engines:\n  wasm_plugins:\n    - name: p\n      path: p.wasm\n").len(),
            1
        );
        assert_eq!(refused("workspace:\n  db_path: index.db\n").len(), 1);
        for path in [
            "/etc/passwd",
            "~/.ssh/id_rsa",
            "../outside.ini",
            "styles/../../x",
        ] {
            let text = format!("engines:\n  vale:\n    config: '{path}'\n");
            assert_eq!(refused(&text).len(), 1, "{path}");
        }
        assert_eq!(
            refused("dictionaries:\n  paths: ['/home/u/words.txt']\n").len(),
            1
        );
        assert_eq!(
            refused("engines:\n  hunspell:\n    search_paths: ['..']\n").len(),
            1
        );
        assert_eq!(
            Config::web_confinement_violations(
                "{\"engines\": {\"external\": [{\"name\": \"x\", \"command\": \"x\"}]}}",
                "json"
            )
            .len(),
            1
        );
        // Text that does not parse holds nothing the loader would use.
        assert!(refused("engines: [unclosed").is_empty());
    }

    #[test]
    fn a_config_write_leaves_only_the_config_behind() {
        let dir = tempfile::tempdir().unwrap();
        let written = Config::write_text(dir.path(), "engines: {}\n").unwrap();
        assert_eq!(written, dir.path().join(".languagecheck.yaml"));
        let names: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .filter_map(|e| e.ok()?.file_name().into_string().ok())
            .collect();
        assert_eq!(names, vec![".languagecheck.yaml".to_owned()]);
        assert!(Config::write_text(dir.path(), &"#".repeat(Config::MAX_TEXT_BYTES + 1)).is_err());
    }

    #[test]
    fn duplicate_rule_keys_detects_repeats() {
        let yaml = "rules:\n  languagetool.ARROWS:\n    severity: \"off\"\n  \
                    languagetool.UPPERCASE_SENTENCE_START:\n    severity: \"off\"\n  \
                    languagetool.ARROWS:\n    severity: \"off\"\n  \
                    languagetool.UPPERCASE_SENTENCE_START:\n    severity: \"off\"\n  \
                    languagetool.THE_SUPERLATIVE:\n    severity: \"off\"\n";
        let dups = duplicate_rule_keys(yaml);
        assert_eq!(
            dups,
            vec![
                "languagetool.ARROWS".to_string(),
                "languagetool.UPPERCASE_SENTENCE_START".to_string()
            ]
        );
    }

    #[test]
    fn duplicate_rule_keys_clean_list_is_empty() {
        let yaml = "rules:\n  a.B:\n    severity: \"off\"\n  c.D:\n    severity: \"off\"\n";
        assert!(duplicate_rule_keys(yaml).is_empty());
    }

    #[test]
    fn duplicate_rule_keys_stops_at_next_section() {
        // A repeat under a *different* top-level section must not count.
        let yaml = "rules:\n  a.B:\n    severity: \"off\"\nengines:\n  harper: false\n";
        assert!(duplicate_rule_keys(yaml).is_empty());
    }

    #[test]
    fn morphology_is_on_by_default() {
        let config = Config::default();
        assert!(config.morphology.enabled);
        assert!(config.morphology.inflections);
    }

    #[test]
    fn morphology_can_be_switched_off_from_yaml() {
        let yaml = "morphology:\n  enabled: false\n";
        let config: Config = serde_yaml::from_str(yaml).unwrap();
        assert!(!config.morphology.enabled);
        // An unmentioned field keeps its default rather than falling to `false`.
        assert!(config.morphology.inflections);
    }

    #[test]
    fn identifiers_are_skipped_by_default_and_can_be_checked() {
        assert!(Config::default().identifiers.enabled);
        let yaml = "identifiers:\n  enabled: false\n";
        let config: Config = serde_yaml::from_str(yaml).unwrap();
        assert!(!config.identifiers.enabled);
    }

    #[test]
    fn default_dictionaries_load_all_bundled_sets() {
        let config = Config::default();
        assert!(config.dictionaries.bundled);
        assert!(config.dictionaries.disabled.is_empty());
        assert!(config.dictionaries.paths.is_empty());
    }

    #[test]
    fn dictionaries_disabled_from_yaml() {
        let config: Config = serde_yaml::from_str(
            r"
dictionaries:
  disabled: [companies, mathematics]
",
        )
        .unwrap();
        assert_eq!(config.dictionaries.disabled, ["companies", "mathematics"]);
        // The master switch is untouched by listing individual sets.
        assert!(config.dictionaries.bundled);
    }

    #[test]
    fn default_config_has_harper_enabled_lt_disabled() {
        let config = Config::default();
        assert!(config.engines.harper.enabled);
        assert!(!config.engines.languagetool.enabled);
    }

    #[test]
    fn default_config_has_standard_excludes() {
        // Asserted through `checks` rather than on the pattern strings: what
        // matters is that these directories are skipped wherever they sit,
        // and spelling them out again here only pins the spelling.
        let config = Config::default();
        let root = Path::new("/ws");
        for directory in ["node_modules", ".git", "target", "dist", "vendor"] {
            assert!(
                !config.checks(&root.join(directory).join("a.md"), root),
                "{directory} at the root should be skipped"
            );
            assert!(
                !config.checks(&root.join("nested").join(directory).join("a.md"), root),
                "{directory} one level down should be skipped too"
            );
        }
    }

    #[test]
    fn default_lt_url() {
        let config = Config::default();
        assert_eq!(config.engines.languagetool.url, "http://localhost:8010");
    }

    #[test]
    fn load_from_json_string() {
        let json = r#"{
            "engines": { "harper": true, "languagetool": false },
            "rules": { "spelling.typo": { "severity": "warning" } }
        }"#;
        let config: Config = serde_json::from_str(json).unwrap();
        assert!(config.engines.harper.enabled);
        assert!(!config.engines.languagetool.enabled);
        assert!(config.rules.contains_key("spelling.typo"));
        assert_eq!(
            config.rules["spelling.typo"].severity.as_deref(),
            Some("warning")
        );
    }

    #[test]
    fn load_partial_json_uses_defaults() {
        let json = r#"{}"#;
        let config: Config = serde_json::from_str(json).unwrap();
        assert!(config.engines.harper.enabled);
        assert!(!config.engines.languagetool.enabled);
        assert!(config.rules.is_empty());
    }

    #[test]
    fn load_from_json_file() {
        let dir = std::env::temp_dir().join("lang_check_test_config_json");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let config_path = dir.join(".languagecheck.json");
        std::fs::write(
            &config_path,
            r#"{"engines": {"harper": false, "languagetool": true}}"#,
        )
        .unwrap();

        let config = Config::load(&dir).unwrap();
        assert!(!config.engines.harper.enabled);
        assert!(config.engines.languagetool.enabled);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn load_from_yaml_file() {
        let dir = std::env::temp_dir().join("lang_check_test_config_yaml");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let config_path = dir.join(".languagecheck.yaml");
        std::fs::write(
            &config_path,
            "engines:\n  harper: false\n  languagetool: true\n",
        )
        .unwrap();

        let config = Config::load(&dir).unwrap();
        assert!(!config.engines.harper.enabled);
        assert!(config.engines.languagetool.enabled);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn yaml_takes_precedence_over_json() {
        let dir = std::env::temp_dir().join("lang_check_test_config_precedence");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        // Write both files with different values
        std::fs::write(
            dir.join(".languagecheck.yaml"),
            "engines:\n  harper: false\n",
        )
        .unwrap();
        std::fs::write(
            dir.join(".languagecheck.json"),
            r#"{"engines": {"harper": true}}"#,
        )
        .unwrap();

        let config = Config::load(&dir).unwrap();
        // YAML should win
        assert!(!config.engines.harper.enabled);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn load_missing_file_returns_default() {
        let dir = std::env::temp_dir().join("lang_check_test_config_missing");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let config = Config::load(&dir).unwrap();
        assert!(config.engines.harper.enabled);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn exclude_matches_a_path_relative_to_the_workspace() {
        let config = Config {
            exclude: vec!["drafts/**".to_string(), "node_modules/**".to_string()],
            ..Config::default()
        };
        let root = Path::new("/home/someone/project");

        assert!(config.excludes(&root.join("drafts/notes.md"), root));
        assert!(config.excludes(&root.join("node_modules/pkg/README.md"), root));
        assert!(!config.excludes(&root.join("docs/notes.md"), root));
    }

    #[test]
    fn exclude_accepts_a_path_that_is_already_relative() {
        // The indexer has relative paths and the editor absolute ones, and
        // both ask the same question.
        let config = Config {
            exclude: vec!["drafts/**".to_string()],
            ..Config::default()
        };
        let root = Path::new("/home/someone/project");
        assert!(config.excludes(Path::new("drafts/notes.md"), root));
    }

    #[test]
    fn exclude_matches_whichever_separator_the_platform_uses() {
        // The patterns are written with `/` on every platform; the path
        // arrives with the platform's own separator. Matching the two
        // literally meant `exclude` never matched anything on Windows.
        let config = Config {
            exclude: vec!["drafts/**".to_string()],
            ..Config::default()
        };
        let root = Path::new("/home/someone/project");
        let with_backslashes = root.join("drafts").join("notes.md");
        assert!(config.excludes(&with_backslashes, root));
    }

    #[test]
    fn a_config_that_excludes_something_of_its_own_still_excludes_node_modules() {
        // The trap this closes: writing one exclude used to replace the
        // built-in list wholesale, so adding a pattern could multiply the
        // work by a hundred and nothing said so.
        let config = Config::parse_text(
            "exclude:\n  - \"docs/_build/**\"\n",
            Path::new("/ws"),
            "yaml",
        )
        .expect("parses");
        let root = Path::new("/ws");
        assert!(!config.checks(&root.join("docs/_build/html/a.md"), root));
        assert!(!config.checks(&root.join("docs/.venv/lib/pkg/README.md"), root));
        assert!(!config.checks(&root.join("extension/node_modules/p/readme.md"), root));
        assert!(config.checks(&root.join("docs/guide.md"), root));
    }

    #[test]
    fn merging_the_defaults_does_not_duplicate_a_pattern_the_file_repeats() {
        let config = Config::parse_text(
            "exclude:\n  - \"**/node_modules/**\"\n",
            Path::new("/ws"),
            "yaml",
        )
        .expect("parses");
        assert_eq!(
            config
                .exclude
                .iter()
                .filter(|p| p.as_str() == "**/node_modules/**")
                .count(),
            1
        );
    }

    #[test]
    fn an_absent_file_types_list_admits_every_type() {
        let config = Config::default();
        let root = Path::new("/ws");
        assert!(config.checks(&root.join("docs/a.md"), root));
        assert!(config.checks(&root.join("docs/a.tex"), root));
    }

    #[test]
    fn file_types_restricts_to_the_extensions_it_names() {
        let config = Config {
            file_types: vec!["md".to_string()],
            exclude: Vec::new(),
            ..Config::default()
        };
        let root = Path::new("/ws");
        assert!(config.checks(&root.join("docs/a.md"), root));
        assert!(!config.checks(&root.join("docs/a.tex"), root));
        assert!(!config.checks(&root.join("docs/a.typ"), root));
    }

    #[test]
    fn file_types_accepts_a_leading_dot_and_ignores_case() {
        // `.md` is how half of everyone will write it, and `MD` is how the
        // other half will write it on a case-insensitive filesystem.
        let config = Config {
            file_types: vec![".MD".to_string()],
            exclude: Vec::new(),
            ..Config::default()
        };
        let root = Path::new("/ws");
        assert!(config.checks(&root.join("docs/a.md"), root));
        assert!(!config.checks(&root.join("docs/a.rst"), root));
    }

    #[test]
    fn file_types_and_include_both_have_to_admit_a_path() {
        let config = Config {
            file_types: vec!["md".to_string()],
            include: vec!["docs/**".to_string()],
            exclude: Vec::new(),
            ..Config::default()
        };
        let root = Path::new("/ws");
        assert!(config.checks(&root.join("docs/a.md"), root));
        // Right type, wrong place.
        assert!(!config.checks(&root.join("src/a.md"), root));
        // Right place, wrong type.
        assert!(!config.checks(&root.join("docs/a.tex"), root));
    }

    #[test]
    fn an_absent_include_selects_everything() {
        // The key is new, so every config written before it exists has to go
        // on meaning what it meant.
        let config = Config::default();
        let root = Path::new("/ws");
        assert!(config.checks(&root.join("docs/guide.md"), root));
        assert!(config.checks(&root.join("src/deep/notes.md"), root));
    }

    #[test]
    fn an_include_narrows_to_what_it_names() {
        let config = Config {
            include: vec!["docs/**".to_string(), "README.md".to_string()],
            exclude: Vec::new(),
            ..Config::default()
        };
        let root = Path::new("/ws");
        assert!(config.checks(&root.join("docs/guide/languages.md"), root));
        assert!(config.checks(&root.join("README.md"), root));
        // The point of the key: everything else stops being looked at
        // without having to be named.
        assert!(!config.checks(&root.join("extension/src/test/fixtures/a.md"), root));
        assert!(!config.checks(&root.join("rust-core/target/doc/x.md"), root));
    }

    #[test]
    fn a_star_stays_in_its_folder_in_both_lists() {
        let root = Path::new("/ws");
        let include = Config {
            include: vec!["*.md".to_string()],
            ..Config::default()
        };
        assert!(include.checks(&root.join("note.md"), root));
        assert!(!include.checks(&root.join("deep/note.md"), root));
        let exclude = Config {
            exclude: vec!["*.md".to_string()],
            ..Config::default()
        };
        assert!(!exclude.checks(&root.join("note.md"), root));
        assert!(exclude.checks(&root.join("deep/note.md"), root));
    }

    #[test]
    fn the_built_in_excludes_of_file_names_hold_in_every_folder() {
        let root = Path::new("/ws");
        for name in ["a.min.js", "a.min.css", "a.bundle.js"] {
            assert!(Config::default().excludes(&root.join(name), root), "{name}");
            let deep = root.join("web/lib").join(name);
            assert!(Config::default().excludes(&deep, root), "{name}");
        }
    }

    #[test]
    fn a_pattern_that_cannot_be_read_is_an_issue_at_its_place() {
        let config = Config {
            include: vec!["docs".into(), "/docs".into()],
            exclude: vec!["docs/[ab".into()],
            ..Config::default()
        };
        let keys: Vec<String> = config.issues().into_iter().map(|(key, _)| key).collect();
        assert_eq!(keys, ["include.1", "exclude.0"]);
    }

    #[test]
    fn a_nested_build_directory_is_excluded_by_default() {
        // `docs/.venv/` is the case that motivated the `**/` prefixes: a
        // virtualenv one level down was checked in full.
        let config = Config::default();
        let root = Path::new("/ws");
        assert!(!config.checks(&root.join("docs/.venv/lib/pkg/README.md"), root));
        assert!(!config.checks(&root.join("extension/node_modules/p/readme.md"), root));
        assert!(!config.checks(&root.join(".venv/lib/a.md"), root));
    }

    #[test]
    fn exclude_subtracts_from_include_and_not_the_other_way_round() {
        // A path both name is excluded. Otherwise narrowing to `docs/**` and
        // then dropping `docs/_build/**` would be impossible to express.
        let config = Config {
            include: vec!["docs/**".to_string()],
            exclude: vec!["docs/_build/**".to_string()],
            ..Config::default()
        };
        let root = Path::new("/ws");
        assert!(config.checks(&root.join("docs/index.md"), root));
        assert!(!config.checks(&root.join("docs/_build/html/index.md"), root));
    }

    #[test]
    fn a_config_file_is_never_checked_whatever_the_lists_say() {
        let config = Config {
            include: vec!["**".to_string()],
            file_types: vec!["yaml".to_string(), "yml".to_string(), "json".to_string()],
            exclude: Vec::new(),
            ..Config::default()
        };
        let root = Path::new("/ws");
        for name in Config::FILE_NAMES {
            assert!(!config.checks(&root.join(name), root), "{name}");
            assert!(!config.checks(&root.join("nested").join(name), root));
            assert!(!config.checks(Path::new(name), root));
        }
        // Only the config: another YAML file is the lists' to decide.
        assert!(config.checks(&root.join("notes.yaml"), root));
    }

    #[test]
    fn an_empty_include_list_is_not_an_empty_selection() {
        // `include: []` reads as "no opinion", not "check nothing". The
        // opposite reading turns an accidental empty list into a checker
        // that silently does nothing at all.
        let config = Config {
            include: Vec::new(),
            exclude: Vec::new(),
            ..Config::default()
        };
        assert!(config.checks(Path::new("/ws/anything.md"), Path::new("/ws")));
    }

    #[test]
    fn an_empty_exclude_list_excludes_nothing() {
        let config = Config::default();
        let root = Path::new("/tmp");
        assert!(!config.excludes(&root.join("anything.md"), root));
    }

    #[test]
    fn a_malformed_pattern_excludes_nothing_rather_than_everything() {
        // Refusing to check a file because a glob had a typo is the worse of
        // the two failures: the user sees silence and no reason for it.
        let config = Config {
            exclude: vec!["[unclosed".to_string(), "drafts/**".to_string()],
            ..Config::default()
        };
        let root = Path::new("/tmp");
        assert!(!config.excludes(&root.join("notes.md"), root));
        assert!(config.excludes(&root.join("drafts/notes.md"), root));
    }

    #[test]
    fn a_relative_vale_config_is_resolved_against_the_workspace() {
        // Vale is spawned by the core, whose working directory is wherever
        // the editor started it. A path left as written reached Vale meaning
        // something else entirely, so `config: ".vale.ini"` -- the documented
        // form -- worked from the CLI and silently did nothing in VS Code.
        let dir = std::env::temp_dir().join(format!("lc_resolve_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join(".languagecheck.yaml"),
            "engines:\n  vale:\n    enabled: true\n    config: \".vale.ini\"\n",
        )
        .unwrap();

        let config = Config::load(&dir).expect("config");
        let resolved = config.engines.vale.config.expect("a config path");
        assert!(
            Path::new(&resolved).is_absolute(),
            "left relative: {resolved}"
        );
        assert!(resolved.ends_with(".vale.ini"), "{resolved}");
        assert!(resolved.starts_with(&*dir.to_string_lossy()), "{resolved}");

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn an_absolute_path_in_the_config_is_left_alone() {
        let dir = std::env::temp_dir().join(format!("lc_resolve_abs_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();

        // Taken from the platform rather than written out. `/etc/vale.ini` is
        // absolute on Unix and merely rooted on Windows, where it has no drive
        // -- so it is resolved against the workspace's drive, correctly, and a
        // test that hard-coded it would be testing the wrong thing there.
        let elsewhere = std::env::temp_dir().join("vale.ini");
        let elsewhere = elsewhere.to_string_lossy().into_owned();
        // Single-quoted, because a backslash inside a double-quoted YAML
        // scalar is an escape and a Windows path is full of them.
        std::fs::write(
            dir.join(".languagecheck.yaml"),
            format!("engines:\n  vale:\n    enabled: true\n    config: '{elsewhere}'\n"),
        )
        .unwrap();

        let config = Config::load(&dir).expect("config");
        assert_eq!(
            config.engines.vale.config.as_deref(),
            Some(elsewhere.as_str())
        );

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_wasm_plugin_path_is_resolved_too() {
        // Same reasoning, same failure: a plugin named relative to the
        // workspace was looked for relative to the editor's cwd.
        let dir = std::env::temp_dir().join(format!("lc_resolve_wasm_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join(".languagecheck.yaml"),
            "engines:\n  wasm_plugins:\n    - name: p\n      path: plugins/p.wasm\n",
        )
        .unwrap();

        let config = Config::load(&dir).expect("config");
        let resolved = &config.engines.wasm_plugins[0].path;
        assert!(
            Path::new(resolved).is_absolute(),
            "left relative: {resolved}"
        );
        // Compared with separators normalised: the join uses the platform's.
        assert!(
            resolved.replace('\\', "/").ends_with("plugins/p.wasm"),
            "{resolved}"
        );

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_relative_proselint_config_is_resolved_too() {
        // Same shape as Vale's, spawned the same way, with the same failure.
        let dir = std::env::temp_dir().join(format!("lc_resolve_pl_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join(".languagecheck.yaml"),
            "engines:\n  proselint:\n    enabled: true\n    config: \"proselint.json\"\n",
        )
        .unwrap();

        let config = Config::load(&dir).expect("config");
        let resolved = config.engines.proselint.config.expect("a config path");
        assert!(
            Path::new(&resolved).is_absolute(),
            "left relative: {resolved}"
        );
        assert!(resolved.ends_with("proselint.json"), "{resolved}");

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn an_external_command_written_as_a_path_is_resolved() {
        let dir = std::env::temp_dir().join(format!("lc_resolve_ext_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join(".languagecheck.yaml"),
            "engines:\n  external:\n    - name: c\n      command: ./my-checker\n",
        )
        .unwrap();

        let config = Config::load(&dir).expect("config");
        let command = &config.engines.external[0].command;
        assert!(Path::new(command).is_absolute(), "left relative: {command}");
        assert!(command.ends_with("my-checker"), "{command}");

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn an_external_command_that_is_a_bare_name_is_left_for_path_lookup() {
        // The one spelling that must not be touched: `vale` means "whatever
        // PATH finds", and `<root>/vale` means a file that is not there.
        let dir = std::env::temp_dir().join(format!("lc_resolve_bare_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join(".languagecheck.yaml"),
            "engines:\n  external:\n    - name: c\n      command: my-checker\n",
        )
        .unwrap();

        let config = Config::load(&dir).expect("config");
        assert_eq!(config.engines.external[0].command, "my-checker");

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn auto_fix_simple_replacement() {
        let config = Config {
            auto_fix: vec![AutoFixRule {
                find: "teh".to_string(),
                replace: "the".to_string(),
                context: None,
                description: None,
            }],
            ..Config::default()
        };
        let (result, count) = config.apply_auto_fixes("Fix teh typo in teh text.");
        assert_eq!(result, "Fix the typo in the text.");
        assert_eq!(count, 2);
    }

    #[test]
    fn auto_fix_with_context_filter() {
        let config = Config {
            auto_fix: vec![AutoFixRule {
                find: "colour".to_string(),
                replace: "color".to_string(),
                context: Some("American".to_string()),
                description: Some("Use American spelling".to_string()),
            }],
            ..Config::default()
        };
        // Context matches — replacement should happen
        let (result, count) = config.apply_auto_fixes("American English: the colour is red.");
        assert_eq!(result, "American English: the color is red.");
        assert_eq!(count, 1);

        // Context does not match — no replacement
        let (result, count) = config.apply_auto_fixes("British English: the colour is red.");
        assert_eq!(result, "British English: the colour is red.");
        assert_eq!(count, 0);
    }

    #[test]
    fn auto_fix_no_match() {
        let config = Config {
            auto_fix: vec![AutoFixRule {
                find: "foo".to_string(),
                replace: "bar".to_string(),
                context: None,
                description: None,
            }],
            ..Config::default()
        };
        let (result, count) = config.apply_auto_fixes("No matches here.");
        assert_eq!(result, "No matches here.");
        assert_eq!(count, 0);
    }

    #[test]
    fn auto_fix_multiple_rules() {
        let config = Config {
            auto_fix: vec![
                AutoFixRule {
                    find: "recieve".to_string(),
                    replace: "receive".to_string(),
                    context: None,
                    description: None,
                },
                AutoFixRule {
                    find: "seperate".to_string(),
                    replace: "separate".to_string(),
                    context: None,
                    description: None,
                },
            ],
            ..Config::default()
        };
        let (result, count) = config.apply_auto_fixes("Please recieve the seperate package.");
        assert_eq!(result, "Please receive the separate package.");
        assert_eq!(count, 2);
    }

    #[test]
    fn auto_fix_loads_from_yaml() {
        let yaml = r#"
auto_fix:
  - find: "teh"
    replace: "the"
    description: "Fix common typo"
  - find: "colour"
    replace: "color"
    context: "American"
"#;
        let config: Config = serde_yaml::from_str(yaml).unwrap();
        assert_eq!(config.auto_fix.len(), 2);
        assert_eq!(config.auto_fix[0].find, "teh");
        assert_eq!(config.auto_fix[0].replace, "the");
        assert_eq!(
            config.auto_fix[0].description.as_deref(),
            Some("Fix common typo")
        );
        assert_eq!(config.auto_fix[1].context.as_deref(), Some("American"));
    }

    #[test]
    fn default_config_has_empty_auto_fix() {
        let config = Config::default();
        assert!(config.auto_fix.is_empty());
    }

    #[test]
    fn external_providers_from_yaml() {
        let yaml = r#"
engines:
  harper: true
  languagetool: false
  external:
    - name: vale
      command: /usr/bin/vale
      args: ["--output", "JSON"]
      extensions: [md, rst]
    - name: custom-checker
      command: ./my-checker
"#;
        let config: Config = serde_yaml::from_str(yaml).unwrap();
        assert_eq!(config.engines.external.len(), 2);
        assert_eq!(config.engines.external[0].name, "vale");
        assert_eq!(config.engines.external[0].command, "/usr/bin/vale");
        assert_eq!(config.engines.external[0].args, vec!["--output", "JSON"]);
        assert_eq!(config.engines.external[0].extensions, vec!["md", "rst"]);
        assert_eq!(config.engines.external[1].name, "custom-checker");
        assert!(config.engines.external[1].args.is_empty());
    }

    #[test]
    fn default_config_has_no_external_providers() {
        let config = Config::default();
        assert!(config.engines.external.is_empty());
    }

    #[test]
    fn wasm_plugins_from_yaml() {
        let yaml = r#"
engines:
  harper: true
  wasm_plugins:
    - name: custom-checker
      path: .languagecheck/plugins/checker.wasm
      extensions: [md, html]
    - name: style-linter
      path: /opt/plugins/style.wasm
"#;
        let config: Config = serde_yaml::from_str(yaml).unwrap();
        assert_eq!(config.engines.wasm_plugins.len(), 2);
        assert_eq!(config.engines.wasm_plugins[0].name, "custom-checker");
        assert_eq!(
            config.engines.wasm_plugins[0].path,
            ".languagecheck/plugins/checker.wasm"
        );
        assert_eq!(
            config.engines.wasm_plugins[0].extensions,
            vec!["md", "html"]
        );
        assert_eq!(config.engines.wasm_plugins[1].name, "style-linter");
        assert!(config.engines.wasm_plugins[1].extensions.is_empty());
    }

    #[test]
    fn default_config_has_no_wasm_plugins() {
        let config = Config::default();
        assert!(config.engines.wasm_plugins.is_empty());
    }

    #[test]
    fn performance_config_defaults() {
        let config = Config::default();
        assert!(!config.performance.high_performance_mode);
        assert_eq!(config.performance.debounce_ms, 500);
        assert_eq!(config.performance.max_file_size, 0);
    }

    #[test]
    fn performance_config_from_yaml() {
        let yaml = r#"
performance:
  high_performance_mode: true
  debounce_ms: 500
  max_file_size: 1048576
"#;
        let config: Config = serde_yaml::from_str(yaml).unwrap();
        assert!(config.performance.high_performance_mode);
        assert_eq!(config.performance.debounce_ms, 500);
        assert_eq!(config.performance.max_file_size, 1_048_576);
    }

    #[test]
    fn latex_skip_environments_from_yaml() {
        let yaml = r#"
languages:
  latex:
    skip_environments:
      - prooftree
      - mycustomenv
"#;
        let config: Config = serde_yaml::from_str(yaml).unwrap();
        assert_eq!(
            config.languages.latex.skip_environments,
            vec!["prooftree", "mycustomenv"]
        );
    }

    #[test]
    fn default_config_has_empty_latex_skip_environments() {
        let config = Config::default();
        assert!(config.languages.latex.skip_environments.is_empty());
    }

    #[test]
    fn typst_function_lists_from_yaml() {
        let yaml = "typst:\n  inline_functions: [mybold, gls]\n  aside_functions: [todo]\n";
        let config: Config = serde_yaml::from_str(yaml).unwrap();
        assert_eq!(config.typst.inline_functions, ["mybold", "gls"]);
        assert_eq!(config.typst.aside_functions, ["todo"]);
    }

    fn typst_issues(inline: &[&str], aside: &[&str]) -> Vec<(&'static str, String)> {
        TypstConfig {
            inline_functions: inline.iter().map(ToString::to_string).collect(),
            aside_functions: aside.iter().map(ToString::to_string).collect(),
        }
        .issues()
    }

    #[test]
    fn sensible_typst_function_names_raise_nothing() {
        let issues = typst_issues(
            &["gls", "theme.term", "my-bold", "_x", "Größe"],
            &["footnote"],
        );
        assert_eq!(issues, []);
    }

    #[test]
    fn a_typst_name_that_matches_no_call_is_reported() {
        for (name, says) in [
            ("", "An empty name"),
            ("#gls", "Write \"gls\"."),
            ("gls()", "Write \"gls\"."),
            (" gls", "Write \"gls\"."),
            ("two words", "not a function name"),
            ("1st", "not a function name"),
        ] {
            let issues = typst_issues(&[name], &[]);
            assert_eq!(issues.len(), 1, "{name:?}");
            assert_eq!(issues[0].0, "typst.inline_functions", "{name:?}");
            assert!(issues[0].1.contains(says), "{name:?}: {}", issues[0].1);
        }
    }

    #[test]
    fn a_typst_name_in_both_lists_is_reported() {
        let issues = typst_issues(&["todo", "gls"], &["todo"]);
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].0, "typst.aside_functions");
        assert!(issues[0].1.contains("also in typst.inline_functions"));
    }

    #[test]
    fn an_unknown_typst_key_is_named() {
        let text = "typst:\n  inline_function: [gls]\n";
        assert_eq!(Config::unknown_key_paths(text), ["typst.inline_function"]);
        assert_eq!(
            Config::unknown_key_paths("typst:\n  aside_functions: [todo]\n"),
            Vec::<String>::new()
        );
    }

    #[test]
    fn latex_skip_commands_from_yaml() {
        let yaml = r#"
languages:
  latex:
    skip_commands:
      - codefont
      - myverb
"#;
        let config: Config = serde_yaml::from_str(yaml).unwrap();
        assert_eq!(
            config.languages.latex.skip_commands,
            vec!["codefont", "myverb"]
        );
    }

    #[test]
    fn default_spell_language_is_en_us() {
        let config = Config::default();
        assert_eq!(config.engines.spell_language, "en-US");
    }

    #[test]
    fn spell_language_from_yaml() {
        let yaml = r#"
engines:
  spell_language: de-DE
"#;
        let config: Config = serde_yaml::from_str(yaml).unwrap();
        assert_eq!(config.engines.spell_language, "de-DE");
    }

    #[test]
    fn default_config_has_empty_latex_skip_commands() {
        let config = Config::default();
        assert!(config.languages.latex.skip_commands.is_empty());
    }

    #[test]
    fn default_vale_is_disabled() {
        let config = Config::default();
        assert!(!config.engines.vale.enabled);
        assert!(config.engines.vale.config.is_none());
    }

    #[test]
    fn vale_bool_shorthand_from_yaml() {
        let yaml = r#"
engines:
  vale: true
"#;
        let config: Config = serde_yaml::from_str(yaml).unwrap();
        assert!(config.engines.vale.enabled);
    }

    #[test]
    fn vale_nested_config_from_yaml() {
        let yaml = r#"
engines:
  vale:
    enabled: true
    config: ".vale.ini"
"#;
        let config: Config = serde_yaml::from_str(yaml).unwrap();
        assert!(config.engines.vale.enabled);
        assert_eq!(config.engines.vale.config.as_deref(), Some(".vale.ini"));
    }

    #[test]
    fn harper_nested_config_from_yaml() {
        let yaml = r#"
engines:
  harper:
    enabled: true
    dialect: "British"
    linters:
      LongSentences: false
"#;
        let config: Config = serde_yaml::from_str(yaml).unwrap();
        assert!(config.engines.harper.enabled);
        assert_eq!(config.engines.harper.dialect, "British");
        assert_eq!(
            config.engines.harper.linters.get("LongSentences"),
            Some(&false)
        );
    }

    #[test]
    fn languagetool_nested_config_from_yaml() {
        let yaml = r#"
engines:
  languagetool:
    enabled: true
    url: "http://localhost:9090"
    level: "picky"
    disabled_rules:
      - WHITESPACE_RULE
"#;
        let config: Config = serde_yaml::from_str(yaml).unwrap();
        assert!(config.engines.languagetool.enabled);
        assert_eq!(config.engines.languagetool.url, "http://localhost:9090");
        assert_eq!(config.engines.languagetool.level, "picky");
        assert_eq!(
            config.engines.languagetool.disabled_rules,
            vec!["WHITESPACE_RULE"]
        );
        assert_eq!(config.engines.languagetool.max_concurrent_requests, 8);
    }

    /// Issue #86: the flat key our own docs advertised was dropped on the floor,
    /// so a self-hosted server was checked against `localhost:8010` instead.
    #[test]
    fn legacy_flat_languagetool_url_is_honoured() {
        let yaml = r#"
engines:
  spell_language: fr
  proselint: false
  vale: false
  languagetool: true
  languagetool_url: "http://10.0.10.3:8003"
  harper: false
"#;
        let config: Config = serde_yaml::from_str(yaml).unwrap();
        assert!(config.engines.languagetool.enabled);
        assert_eq!(config.engines.languagetool.url, "http://10.0.10.3:8003");
        assert_eq!(config.engines.spell_language, "fr");
        assert!(!config.engines.harper.enabled);
    }

    #[test]
    fn nested_languagetool_url_beats_the_legacy_key() {
        let yaml = r#"
engines:
  languagetool:
    enabled: true
    url: "http://nested:9090"
  languagetool_url: "http://flat:8003"
"#;
        let config: Config = serde_yaml::from_str(yaml).unwrap();
        assert_eq!(config.engines.languagetool.url, "http://nested:9090");
    }

    #[test]
    fn legacy_flat_vale_config_is_honoured() {
        let yaml = "engines:\n  vale: true\n  vale_config: \"config/.vale.ini\"\n";
        let config: Config = serde_yaml::from_str(yaml).unwrap();
        assert!(config.engines.vale.enabled);
        assert_eq!(
            config.engines.vale.config.as_deref(),
            Some("config/.vale.ini")
        );
    }

    #[test]
    fn unknown_keys_are_reported_at_every_depth() {
        let text = "\
engines:
  languagetol: true
  harper: true
  hunspell: {enabled: true, auto_install: true}
  external: [{name: a, command: b}, {name: c, comand: d}]
rules: {spelling.typo: {severty: off}}
languages: {latex: {skip_envs: [x]}}
rulez: {}
";
        assert_eq!(
            Config::unknown_key_paths(text),
            [
                "engines.languagetol",
                "engines.hunspell.auto_install",
                "engines.external.1.comand",
                "rules.spelling.typo.severty",
                "languages.latex.skip_envs",
                "rulez",
            ]
        );
    }

    #[test]
    fn a_severity_that_is_none_is_reported() {
        let config: Config = serde_yaml::from_str(
            "rules:\n  b.b: {severity: loud}\n  a.a: {severity: warn}\n  c: {severity: Information}\n  \
             d: {severity: off}\n  e: {}\n",
        )
        .unwrap();
        let issues = config.issues();
        let keys: Vec<_> = issues.iter().map(|(key, _)| key.as_str()).collect();
        assert_eq!(keys, ["rules.a.a.severity", "rules.b.b.severity"]);
        assert!(issues[1].1.contains("\"loud\" is not a severity"));
    }

    #[test]
    fn what_the_config_says_of_names_beats_the_editor() {
        use crate::names::Aggressiveness::{Aggressive, Balanced, Conservative};
        let editor = NameConfig {
            enabled: Some(true),
            aggressiveness: Some(Aggressive),
        };
        for (yaml, with_editor, alone) in [
            ("{}", Some(Aggressive), None),
            ("{enabled: false}", None, None),
            ("{enabled: true}", Some(Aggressive), Some(Balanced)),
            ("{aggressiveness: conservative}", Some(Conservative), None),
        ] {
            let config: NameConfig = serde_yaml::from_str(yaml).unwrap();
            assert_eq!(config.level(&editor), with_editor, "{yaml}");
            assert_eq!(config.level(&NameConfig::default()), alone, "{yaml}");
        }
    }

    #[test]
    fn recognised_keys_are_not_reported() {
        let mut every = serde_yaml::to_value(Config::default()).unwrap();
        assert_eq!(unknown_keys(&every), [] as [String; 0]);
        // Names the user makes up, a deprecated key, and an engine as a switch.
        every = serde_yaml::from_str(
            "engines:\n  languagetool_url: \"http://x:1\"\n  harper: {linters: {SpellCheck: false}}\n  \
             vale: true\n  hunspell: {dictionary_paths: {la: x}}\nrules: {a.b: {severity: hint}}\n\
             languages: {extensions: {latex: [sty]}}\ndictionaries: {add_to: words.txt}\n",
        )
        .unwrap();
        assert_eq!(unknown_keys(&every), [] as [String; 0]);
    }

    #[test]
    fn languagetool_concurrency_can_be_pinned_to_serial() {
        // Shared or rate-limited servers need the old one-at-a-time behaviour back.
        let yaml = r"
engines:
  languagetool:
    enabled: true
    max_concurrent_requests: 1
";
        let config: Config = serde_yaml::from_str(yaml).unwrap();
        assert_eq!(config.engines.languagetool.max_concurrent_requests, 1);
    }

    #[test]
    fn default_proselint_is_disabled() {
        let config = Config::default();
        assert!(!config.engines.proselint.enabled);
        assert!(config.engines.proselint.config.is_none());
    }

    #[test]
    fn proselint_bool_shorthand_from_yaml() {
        let yaml = r#"
engines:
  proselint: true
"#;
        let config: Config = serde_yaml::from_str(yaml).unwrap();
        assert!(config.engines.proselint.enabled);
    }

    #[test]
    fn proselint_nested_config_from_yaml() {
        let yaml = r#"
engines:
  proselint:
    enabled: true
    config: "proselint.json"
"#;
        let config: Config = serde_yaml::from_str(yaml).unwrap();
        assert!(config.engines.proselint.enabled);
        assert_eq!(
            config.engines.proselint.config.as_deref(),
            Some("proselint.json")
        );
    }

    #[test]
    fn schema_accepts_every_config_in_the_repository() {
        let validator = jsonschema::draft7::new(&Config::json_schema()).expect("schema compiles");
        let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        let configs = [
            ".languagecheck.yaml",
            "examples/latex/.languagecheck.yaml",
            "examples/markdown/.languagecheck.yaml",
            "examples/typst/.languagecheck.yaml",
            "examples/typst-overlapping-checkers/.languagecheck.yaml",
        ];
        for relative in configs {
            let path = repo.join(relative);
            let Ok(text) = std::fs::read_to_string(&path) else {
                // Built from the published crate, which ships none of these.
                assert!(!repo.join("extension").exists(), "{relative} is missing");
                continue;
            };
            let value: serde_json::Value = serde_yaml::from_str(&text).expect("valid YAML");
            let errors: Vec<String> = validator
                .iter_errors(&value)
                .map(|e| e.to_string())
                .collect();
            assert!(errors.is_empty(), "{relative}: {errors:#?}");
        }
    }

    #[test]
    fn schema_rejects_typos_and_bad_values() {
        let validator = jsonschema::draft7::new(&Config::json_schema()).expect("schema compiles");
        for bad in [
            "engines: { harper: { enabeld: true } }",
            "engines: { languagetool: { level: strict } }",
            "rules: { spelling.typo: { severity: loud } }",
            "names: { aggressiveness: extreme }",
        ] {
            let value: serde_json::Value = serde_yaml::from_str(bad).expect("valid YAML");
            assert!(!validator.is_valid(&value), "accepted: {bad}");
        }
        let good: serde_json::Value =
            serde_yaml::from_str("engines: { harper: false, vale: { enabled: true } }")
                .expect("valid YAML");
        assert!(validator.is_valid(&good));
    }

    #[test]
    fn an_engine_setting_with_nothing_after_it_is_unset() {
        let config = Config::parse_text(
            "engines:\n  external:\n  harper:\n    dialect: British\n    linters:\n  \
             languagetool:\n    enabled: true\n    disabled_rules:\n    mother_tongue:\n  \
             hunspell:\n    languages:\n",
            Path::new("/ws"),
            "yaml",
        )
        .expect("empty keys are read");
        assert_eq!(config.engines.harper.dialect, "British");
        assert!(config.engines.languagetool.enabled);
        assert!(!config.engines.hunspell.enabled);
    }

    #[test]
    fn no_default_in_the_schema_is_completed_to_broken_yaml() {
        fn check(value: &serde_json::Value, at: &str) {
            match value {
                serde_json::Value::Object(table) => {
                    for (key, value) in table {
                        let at = format!("{at}/{key}");
                        if key == "default" {
                            // Written out item by item, without quotes.
                            assert!(value.as_array().is_none_or(Vec::is_empty), "{at}");
                            for (name, entry) in value.as_object().into_iter().flatten() {
                                let empty =
                                    entry.as_object().is_some_and(serde_json::Map::is_empty);
                                assert!(!entry.is_array() && !empty, "{at}/{name}");
                            }
                        }
                        check(value, &at);
                    }
                }
                serde_json::Value::Array(items) => {
                    items.iter().for_each(|item| check(item, at));
                }
                _ => {}
            }
        }
        check(&Config::json_schema(), "");
    }

    /// The extension ships a copy of the schema. Regenerate it with
    /// `LANGCHECK_UPDATE_SCHEMA=1 cargo test schema_file_is_current`.
    #[test]
    fn schema_file_is_current() {
        let extension = Path::new(env!("CARGO_MANIFEST_DIR")).join("../extension");
        if !extension.exists() {
            // Built from the published crate, which does not include the extension.
            return;
        }
        let path = extension.join("schemas/languagecheck.schema.json");
        let generated = serde_json::to_string_pretty(&Config::json_schema()).unwrap() + "\n";
        if std::env::var_os("LANGCHECK_UPDATE_SCHEMA").is_some() {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, &generated).unwrap();
        }
        let on_disk = std::fs::read_to_string(&path).unwrap_or_default();
        assert!(
            on_disk == generated,
            "{} is stale; regenerate it with `LANGCHECK_UPDATE_SCHEMA=1 cargo test schema_file_is_current`",
            path.display()
        );
    }
}
