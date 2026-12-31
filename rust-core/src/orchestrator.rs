use crate::cache::ResultCache;
use crate::checker::{Diagnostic, EngineHealth, Severity};
use crate::config::Config;
use crate::engines::hunspell::HunspellEngine;
use crate::engines::{
    Engine, ExternalEngine, HarperEngine, LanguageToolEngine, ProselintEngine, ValeEngine,
    WasmEngine, engine_handles_extension, engine_supports_language, is_unsupported_language,
};
use crate::packs::PackRegistry;
use crate::prose::{Passage, ProseUnit};
use crate::rules::RuleNormalizer;
use anyhow::Result;
use std::collections::{BTreeMap, HashMap};
use std::time::{Instant, SystemTime, UNIX_EPOCH};
use tracing::{debug, info, warn};

/// What the engines are told about the document a check came from.
///
/// Separate from [`ProseUnit`], which describes one range: an extension is a
/// fact about the file, and every range in it shares one.
#[derive(Debug, Clone, Default)]
pub struct CheckContext {
    /// The document's file extension, without the dot.
    pub extension: Option<String>,
}

impl CheckContext {
    /// The context for a document at `path`.
    #[must_use]
    pub fn for_path(path: Option<&std::path::Path>) -> Self {
        Self {
            extension: path
                .and_then(std::path::Path::extension)
                .and_then(|e| e.to_str())
                .map(str::to_ascii_lowercase),
        }
    }
}

#[derive(Default)]
struct EngineHealthTracker {
    consecutive_failures: u32,
    last_error: Option<String>,
    last_success: Option<Instant>,
    last_success_epoch_ms: u64,
}

/// An engine that ships with the checker, and when and how to start it.
struct BuiltinEngine {
    enabled: fn(&Config) -> bool,
    /// Whether it still runs in High Performance Mode.
    runs_in_hpm: bool,
    start: fn(&Config) -> Box<dyn Engine + Send>,
}

/// The built-in engines, in the order they are asked.
const BUILTIN_ENGINES: &[BuiltinEngine] = &[
    BuiltinEngine {
        enabled: |config| config.engines.harper.enabled,
        runs_in_hpm: true,
        start: |config| Box::new(HarperEngine::new(&config.engines.harper)),
    },
    BuiltinEngine {
        enabled: |config| config.engines.languagetool.enabled,
        runs_in_hpm: false,
        start: |config| Box::new(LanguageToolEngine::new(&config.engines.languagetool)),
    },
    BuiltinEngine {
        enabled: |config| config.engines.vale.enabled,
        runs_in_hpm: false,
        start: |config| {
            Box::new(ValeEngine::new(
                config.engines.vale.config.clone(),
                config.root.clone(),
            ))
        },
    },
    BuiltinEngine {
        enabled: |config| config.engines.proselint.enabled,
        runs_in_hpm: false,
        start: |config| {
            Box::new(ProselintEngine::new(
                config.engines.proselint.config.clone(),
                config.root.clone(),
            ))
        },
    },
    BuiltinEngine {
        enabled: |config| config.engines.hunspell.enabled,
        runs_in_hpm: false,
        start: |config| {
            let hunspell = &config.engines.hunspell;
            Box::new(HunspellEngine::new(
                PackRegistry::for_hunspell(hunspell),
                hunspell.languages.clone(),
            ))
        },
    },
];

pub struct Orchestrator {
    engines: Vec<Box<dyn Engine + Send>>,
    normalizer: RuleNormalizer,
    config: Config,
    /// By [`Engine::id`], in a fixed order for the report.
    engine_health: BTreeMap<String, EngineHealthTracker>,
    /// See [`Self::answered_in_full`].
    answered_in_full: bool,
    results: ResultCache,
    /// The files the engines read, as they were when the engines were started, see
    /// [`crate::file_stamp::of_engine_files`].
    engine_files: u64,
}

impl Orchestrator {
    #[must_use]
    pub fn new(config: Config) -> Self {
        let mut orchestrator = Self {
            engines: Vec::new(),
            normalizer: RuleNormalizer::new(),
            results: ResultCache::new(config.performance.result_cache_entries),
            engine_files: crate::file_stamp::of_engine_files(&config),
            config,
            engine_health: BTreeMap::new(),
            answered_in_full: true,
        };

        orchestrator.initialize_engines();
        orchestrator
    }

    fn initialize_engines(&mut self) {
        self.engines.clear();
        let hpm = self.config.performance.high_performance_mode;

        self.engines.extend(
            BUILTIN_ENGINES
                .iter()
                .filter(|engine| (engine.enabled)(&self.config) && (engine.runs_in_hpm || !hpm))
                .map(|engine| (engine.start)(&self.config)),
        );

        // External providers and plugins are skipped in HPM for speed.
        if !hpm {
            for provider in &self.config.engines.external {
                let engine = ExternalEngine::new(
                    provider.name.clone(),
                    provider.command.clone(),
                    provider.args.clone(),
                    provider.extensions.clone(),
                    provider.languages.clone(),
                );
                self.engines
                    .push(Box::new(engine.in_folder(self.config.root.clone())));
            }

            for wasm_plugin in &self.config.engines.wasm_plugins {
                match WasmEngine::new(
                    wasm_plugin.name.clone(),
                    std::path::PathBuf::from(&wasm_plugin.path),
                    wasm_plugin.extensions.clone(),
                    wasm_plugin.languages.clone(),
                ) {
                    Ok(engine) => self.engines.push(Box::new(engine)),
                    Err(e) => warn!(
                        plugin = %wasm_plugin.name,
                        path = %wasm_plugin.path,
                        "Failed to load WASM plugin: {e}"
                    ),
                }
            }
        }
        let running: Vec<String> = self.engines.iter().map(|engine| engine.id()).collect();
        info!(engines = ?running, high_performance = hpm, "Engines started");
    }

    pub fn update_config(&mut self, config: Config) {
        // Every cached answer was produced by the engines that are about to be
        // rebuilt, under settings that may have just changed.
        self.results = ResultCache::new(config.performance.result_cache_entries);
        self.config = config;
        self.engine_files = crate::file_stamp::of_engine_files(&self.config);
        self.initialize_engines();
        // An engine still running keeps its health. One that is gone would keep
        // its last failure for good, as nothing asks it again.
        let running: Vec<String> = self.engines.iter().map(|engine| engine.id()).collect();
        self.engine_health.retain(|id, _| running.contains(id));
    }

    /// Start the engines anew when a file one of them reads has changed: a style of Vale's, a
    /// provider's script, a pack. The answers kept are of the file as it was.
    fn follow_engine_files(&mut self) {
        if self.engine_files != crate::file_stamp::of_engine_files(&self.config) {
            debug!("A file an engine reads has changed, starting the engines anew");
            self.update_config(self.config.clone());
        }
    }

    #[must_use]
    pub const fn get_config(&self) -> &Config {
        &self.config
    }

    /// Whether no engine failed on any passage of the last [`Self::check_units_in`].
    ///
    /// Not the same as every engine being healthy: one that fails on a single
    /// passage is, and one that failed a while ago may not have been needed
    /// this time.
    #[must_use]
    pub const fn answered_in_full(&self) -> bool {
        self.answered_in_full
    }

    /// Returns health status for each engine that has been tracked.
    #[must_use]
    pub fn engine_health_report(&self) -> Vec<EngineHealth> {
        self.engine_health
            .iter()
            .map(|(name, tracker)| {
                let status = if tracker.consecutive_failures == 0 {
                    "ok"
                } else if tracker.consecutive_failures <= 2 {
                    "degraded"
                } else {
                    "down"
                };
                EngineHealth {
                    name: name.clone(),
                    status: status.to_string(),
                    consecutive_failures: tracker.consecutive_failures,
                    last_error: tracker.last_error.clone().unwrap_or_default(),
                    last_success_epoch_ms: tracker.last_success_epoch_ms,
                }
            })
            .collect()
    }

    /// Check a single text. Thin wrapper over [`Self::check_batch`].
    pub async fn check(&mut self, text: &str, language: &str) -> Result<Vec<Diagnostic>> {
        let texts = [text.to_string()];
        let mut batch = self.check_batch(&texts, language).await?;
        Ok(batch.pop().unwrap_or_default())
    }

    /// What the engines need to know about the document, as opposed to about
    /// one range of it.
    ///
    /// Only the extension so far. A provider that declares which markup it
    /// parses has to be told what it is being handed, and a prose range on its
    /// own does not say.
    ///
    /// Check one document's prose, each range in the language it is written in.
    ///
    /// A document is not always in one language — a French thesis quoting
    /// English, a German paper with an English abstract — and the engines have
    /// to be told which, or `LanguageTool` reports every correctly spelled word
    /// as a misspelling. Ranges are grouped by language and each group checked
    /// on its own, so a group still batches.
    pub async fn check_units(&mut self, units: &[ProseUnit]) -> Result<Vec<Vec<Diagnostic>>> {
        self.check_units_in(units, &CheckContext::default()).await
    }

    /// [`Self::check_units`], told what document the prose came from.
    pub async fn check_units_in(
        &mut self,
        units: &[ProseUnit],
        context: &CheckContext,
    ) -> Result<Vec<Vec<Diagnostic>>> {
        self.follow_engine_files();
        self.answered_in_full = true;
        // First-seen order, so a single-language document keeps its one batch
        // and the common case is unchanged.
        let mut groups: Vec<(&str, Vec<usize>)> = Vec::new();
        for (idx, unit) in units.iter().enumerate() {
            match groups.iter_mut().find(|(lang, _)| *lang == unit.language) {
                Some((_, slots)) => slots.push(idx),
                None => groups.push((&unit.language, vec![idx])),
            }
        }

        let mut out: Vec<Vec<Diagnostic>> = vec![Vec::new(); units.len()];
        for (language, slots) in groups {
            let passages: Vec<Passage> = slots.iter().map(|&i| units[i].passage.clone()).collect();
            let checked = self.check_batch_in(&passages, language, context).await?;
            for (&slot, diagnostics) in slots.iter().zip(checked) {
                out[slot] = diagnostics;
            }
        }
        Ok(out)
    }

    /// Check independent texts, all in `language`, returning one diagnostic
    /// list per input, in order.
    ///
    /// Batching exists so latency-bound engines can overlap their work: checking
    /// range-by-range turns a page of prose into hundreds of serial round trips.
    /// Engines still run one after another — most hold mutable state — but each
    /// sees the whole batch and decides its own concurrency (see
    /// [`Engine::check_many`]).
    #[allow(clippy::too_many_lines)]
    pub async fn check_batch(
        &mut self,
        texts: &[String],
        language: &str,
    ) -> Result<Vec<Vec<Diagnostic>>> {
        let passages: Vec<Passage> = texts.iter().map(|t| t.as_str().into()).collect();
        self.check_batch_in(&passages, language, &CheckContext::default())
            .await
    }

    /// [`Self::check_batch`], told what document the prose came from.
    pub async fn check_batch_in(
        &mut self,
        texts: &[Passage],
        language: &str,
        context: &CheckContext,
    ) -> Result<Vec<Vec<Diagnostic>>> {
        let composed: Vec<_> = texts.iter().map(Passage::composed).collect();
        if composed.iter().all(Option::is_none) {
            return self.check_passages(texts, language, context).await;
        }
        let (read, letters): (Vec<Passage>, Vec<_>) = composed
            .into_iter()
            .zip(texts)
            .map(|(composed, typed)| match composed {
                Some((read, letters)) => (read, Some(letters)),
                None => (typed.clone(), None),
            })
            .unzip();
        let mut checked = self.check_passages(&read, language, context).await?;
        for (found, letters) in checked.iter_mut().zip(letters) {
            if let Some(letters) = letters {
                letters.put_back(found);
            }
        }
        Ok(checked)
    }

    /// Check `texts`, whose letters are composed.
    #[allow(clippy::too_many_lines)]
    async fn check_passages(
        &mut self,
        texts: &[Passage],
        language: &str,
        context: &CheckContext,
    ) -> Result<Vec<Vec<Diagnostic>>> {
        let spell_language = language.to_string();
        let mut per_text: Vec<Vec<Diagnostic>> = vec![Vec::new(); texts.len()];
        let mut engines_ran = 0u32;
        // The engines that failed on each text, with why. A failure that only
        // reaches the log leaves the prose looking checked and clean, which is
        // the worst of the three possible answers.
        let mut failures: Vec<Vec<String>> = vec![Vec::new(); texts.len()];
        // Decided once: whether this language is one a pack can be fetched for.
        let installable = crate::packs::catalogue::find(&spell_language).is_some();

        for (place, engine) in self.engines.iter_mut().enumerate() {
            let engine_name = &engine.id();
            let provider = engine.name();

            // Skip engines that don't support the configured language
            if !engine_supports_language(engine.as_ref(), &spell_language) {
                continue;
            }

            // And ones that parse a markup this document is not written in.
            // Declining on either axis is declining, not failing: the engine
            // has nothing to say here, which is what no-provider reports.
            if !engine_handles_extension(engine.as_ref(), context.extension.as_deref()) {
                continue;
            }

            // Serve what this engine has already answered for and ask only for
            // the rest. On a keystroke that is one range out of a hundred.
            let mut results: Vec<Option<Result<Vec<Diagnostic>>>> = Vec::with_capacity(texts.len());
            let mut misses: Vec<Passage> = Vec::new();
            let mut miss_slots: Vec<usize> = Vec::new();
            for (slot, text) in texts.iter().enumerate() {
                let cached = self.results.get(place, &spell_language, text);
                if cached.is_none() {
                    miss_slots.push(slot);
                    misses.push(text.clone());
                }
                results.push(cached.map(Ok));
            }
            let hits = texts.len() - misses.len();

            let fresh = if misses.is_empty() {
                Vec::new()
            } else {
                engine.check_many(&misses, &spell_language).await
            };
            for (&slot, result) in miss_slots.iter().zip(fresh) {
                let result = result.map(|found| drop_reversed_spans(engine_name, found));
                if let Ok(ref diagnostics) = result {
                    self.results
                        .put(place, &spell_language, &texts[slot], diagnostics.clone());
                }
                results[slot] = Some(result);
            }
            let results: Vec<Result<Vec<Diagnostic>>> = results
                .into_iter()
                .map(|slot| slot.unwrap_or_else(|| Ok(Vec::new())))
                .collect();

            // An engine that has no dictionary for this language has not run,
            // has not failed, and must not count towards either. LanguageTool
            // answers 400 for a language it was never built with -- Hebrew, for
            // one -- and reading that as a failure reports a healthy server as
            // unreachable.
            if !results.is_empty() && results.iter().all(is_unsupported_language) {
                debug!(
                    engine = engine_name,
                    language = %spell_language,
                    "Engine cannot check this language"
                );
                continue;
            }
            engines_ran += 1;

            debug!(
                engine = engine_name,
                hits,
                misses = miss_slots.len(),
                "Result cache"
            );

            // A batch is healthy if the engine answered at all: one bad text
            // among hundreds says nothing about reachability, whereas a down
            // server fails every one it is asked. Those are the misses: after
            // an edit that is one text, and the rest come from the cache.
            //
            // A batch served entirely from cache says nothing either way, so it
            // leaves health alone rather than reporting a server it never
            // reached as reachable.
            if misses.is_empty() {
                adopt_results(
                    &self.normalizer,
                    &self.config,
                    provider,
                    &mut per_text,
                    results,
                );
                continue;
            }

            let first_error = results.iter().find_map(|r| r.as_ref().err());
            let failed = results.iter().filter(|r| r.is_err()).count();
            for (reasons, result) in failures.iter_mut().zip(&results) {
                if let Err(e) = result {
                    reasons.push(format!("{engine_name}: {e}"));
                    self.answered_in_full = false;
                }
            }
            if failed > 0 && failed < misses.len() {
                warn!(
                    engine = engine_name,
                    failed,
                    asked = misses.len(),
                    "Some texts went unchecked; their diagnostics are missing"
                );
            }
            let tracker = self.engine_health.entry(engine_name.clone()).or_default();
            match first_error {
                Some(e) if failed == misses.len() => {
                    tracker.consecutive_failures += 1;
                    tracker.last_error = Some(e.to_string());
                    warn!(engine = engine_name, "Engine error: {e}");
                }
                _ => {
                    tracker.consecutive_failures = 0;
                    tracker.last_error = None;
                    tracker.last_success = Some(Instant::now());
                    #[allow(clippy::cast_possible_truncation)]
                    {
                        tracker.last_success_epoch_ms = SystemTime::now()
                            .duration_since(UNIX_EPOCH)
                            .unwrap_or_default()
                            .as_millis()
                            as u64;
                    }
                }
            }

            adopt_results(
                &self.normalizer,
                &self.config,
                provider,
                &mut per_text,
                results,
            );
        }

        for (all_diagnostics, failures) in per_text.iter_mut().zip(&failures) {
            // Say so when nothing could read this language, rather than
            // leaving prose that was never checked looking clean. Covers both
            // an engine that declines the language up front (Harper outside
            // English) and one that declines it on the wire (LanguageTool
            // without the language module).
            if engines_ran == 0 && all_diagnostics.is_empty() {
                all_diagnostics.extend(notice(
                    &self.config,
                    "languagecheck.no-provider",
                    Severity::Information,
                    format!(
                        "No enabled engine reads \"{spell_language}\", \
                         so this passage went unchecked."
                    ),
                    &spell_language,
                    // Carried rather than left for the editor to recover from
                    // the message: a tag parsed out of prose is exactly where a
                    // spurious install prompt would come from.
                    installable,
                ));
            } else if !failures.is_empty() && all_diagnostics.is_empty() {
                // An engine failed here and no other found anything. Without this the
                // passage reads as clean and the reason is a line in a log the
                // user has no reason to open -- a broken dictionary would
                // silently stop checking a language and look like success.
                all_diagnostics.extend(notice(
                    &self.config,
                    "languagecheck.engine-error",
                    Severity::Warning,
                    format!("This passage went unchecked: {}", failures.join("; ")),
                    &spell_language,
                    // A pack that is present and broken is not fixed by
                    // fetching it again, so nothing is offered.
                    false,
                ));
            }
            *all_diagnostics = merge_duplicates(std::mem::take(all_diagnostics));
        }

        Ok(per_text)
    }
}

/// A finding of our own about what was not checked, unless the config switches it off.
/// It stands at the start of its passage.
fn notice(
    config: &Config,
    rule: &str,
    severity: Severity,
    message: String,
    language: &str,
    pack_installable: bool,
) -> Option<Diagnostic> {
    let mut notice = Diagnostic {
        message,
        rule_id: rule.to_string(),
        unified_id: rule.to_string(),
        severity: severity as i32,
        confidence: 1.0,
        language: language.to_string(),
        pack_installable,
        ..Diagnostic::default()
    };
    assign_severity(config, &mut notice);
    (notice.severity != -1).then_some(notice)
}

/// What is said of the directives in `text` that do nothing, or not what they say.
///
/// Nothing when the config switches the rule off. A directive does not hide these: one that
/// was to end a disabled region stands inside it.
#[must_use]
pub fn bad_directives(config: &Config, text: &str) -> Vec<Diagnostic> {
    let at = |offset: usize| u32::try_from(offset).unwrap_or(u32::MAX);
    crate::ignore_rules::IgnoreParser::problems(text)
        .into_iter()
        .filter_map(|problem| {
            let mut said = notice(
                config,
                "languagecheck.bad-directive",
                Severity::Warning,
                problem.message,
                &config.engines.spell_language,
                false,
            )?;
            said.start_byte = at(problem.byte_range.start);
            said.end_byte = at(problem.byte_range.end);
            Some(said)
        })
        .collect()
}

/// What is said of a document over `performance.max_file_size`, which is then not
/// checked, or `None` for one within it. Nothing is said when the config switches the
/// notice off.
#[must_use]
pub fn too_large(config: &Config, text: &str) -> Option<Vec<Diagnostic>> {
    let max = config.performance.max_file_size;
    if max == 0 || text.len() <= max {
        return None;
    }
    let mut said = notice(
        config,
        "languagecheck.file-too-large",
        Severity::Information,
        format!(
            "This file has {} bytes and `performance.max_file_size` is {max}, so it was not \
             checked.",
            text.len()
        ),
        &config.engines.spell_language,
        false,
    );
    if let Some(notice) = &mut said {
        // The first line with text, which is in view when the file is opened.
        let start = text.len() - text.trim_start().len();
        let line = text[start..].lines().next().unwrap_or_default().trim_end();
        let at = |offset: usize| u32::try_from(offset).unwrap_or(u32::MAX);
        (notice.start_byte, notice.end_byte) = (at(start), at(start + line.len()));
    }
    Some(said.into_iter().collect())
}

/// How severe a severity is, which is not the order the numbers are in.
///
/// `SEVERITY_HINT` is 4 and the *least* severe of the four, so comparing the
/// raw values makes a hint outrank an error.
const fn severity_rank(severity: i32) -> u8 {
    match severity {
        3 => 3, // error
        2 => 2, // warning
        1 => 1, // information
        _ => 0, // hint, and anything unrecognised
    }
}

/// Fold diagnostics that several engines reported for the same thing into one.
///
/// Two engines agreeing is the common case for spelling -- Harper, Hunspell
/// and `LanguageTool` all normalise a misspelling to `spelling.typo` -- and
/// what used to happen was that the later ones were dropped outright. Dropping
/// lost three things: the higher severity (`LanguageTool` calls a misspelling
/// an error, Harper a warning, and Harper registers first, so the error went),
/// every suggestion the loser had, and any severity override keyed on the
/// loser's native rule id.
///
/// Identity is still the exact `(start, end, unified_id)` triple. Engines
/// tokenise independently, so spans that differ by a byte are left as separate
/// diagnostics rather than guessed at.
///
/// `style.unknown` and `grammar.unknown` say only that a rule has no category,
/// not what it found, so under those the engine's own rule id counts too. Two
/// Vale rules on one word are two findings. `spelling.unknown` is one problem
/// whoever reports it.
///
/// Idempotent, so it runs again over a whole document once a check's foreign
/// findings ([`crate::foreign`]) have joined the engines' already merged ones.
#[must_use]
pub fn merge_duplicates(diagnostics: Vec<Diagnostic>) -> Vec<Diagnostic> {
    let mut merged: Vec<Diagnostic> = Vec::with_capacity(diagnostics.len());
    // One list of suggestions per contributing engine, per surviving slot.
    let mut contributions: Vec<Vec<Vec<String>>> = Vec::new();
    let mut index: HashMap<(u32, u32, String, Option<String>), usize> = HashMap::new();

    for mut diagnostic in diagnostics {
        let key = (
            diagnostic.start_byte,
            diagnostic.end_byte,
            diagnostic.unified_id.clone(),
            matches!(
                diagnostic.unified_id.as_str(),
                "style.unknown" | "grammar.unknown"
            )
            .then(|| diagnostic.rule_id.clone()),
        );
        let suggestions = std::mem::take(&mut diagnostic.suggestions);
        if let Some(&slot) = index.get(&key) {
            if severity_rank(diagnostic.severity) > severity_rank(merged[slot].severity) {
                merged[slot].severity = diagnostic.severity;
            }
            contributions[slot].push(suggestions);
        } else {
            index.insert(key, merged.len());
            merged.push(diagnostic);
            contributions.push(vec![suggestions]);
        }
    }

    for (slot, from_each_engine) in merged.iter_mut().zip(contributions) {
        slot.suggestions = interleave_suggestions(&from_each_engine);
    }
    merged
}

/// Take one suggestion from each engine in turn, best first.
///
/// Concatenating instead would be worse than dropping: `LanguageTool` alone
/// answers a French misspelling with eighty replacements, which would bury
/// every other engine's first guess under one engine's tail -- and the tail is
/// what fills a nine-slot `SpeedFix` panel or pushes "add to dictionary" off the
/// bottom of the lightbulb. Round-robin puts each engine's best pick at the
/// top and keeps each engine's own ranking within its own picks.
fn interleave_suggestions(from_each_engine: &[Vec<String>]) -> Vec<String> {
    let deepest = from_each_engine.iter().map(Vec::len).max().unwrap_or(0);
    let mut out = Vec::new();
    let mut seen: std::collections::HashSet<&str> = std::collections::HashSet::new();
    for round in 0..deepest {
        for engine in from_each_engine {
            if let Some(suggestion) = engine.get(round)
                && seen.insert(suggestion.as_str())
            {
                out.push(suggestion.clone());
            }
        }
    }
    out
}

/// The findings whose span does not end before it starts.
///
/// Offsets come from the engine as they are, a user's own script included.
/// Everything past here slices the text by them, which panics on such a span.
fn drop_reversed_spans(engine: &str, mut found: Vec<Diagnostic>) -> Vec<Diagnostic> {
    let reported = found.len();
    found.retain(|d| d.start_byte <= d.end_byte);
    if found.len() < reported {
        warn!(
            engine,
            dropped = reported - found.len(),
            "Findings that end before they start were left out"
        );
    }
    found
}

/// Normalise each answer of an engine called `provider` and fold it into the per-text results.
///
/// A free function because the caller holds `&mut self.engines` for the length
/// of the engine loop, so a method on `self` would not borrow-check; it needs
/// the normaliser and the config, which are disjoint fields.
fn adopt_results(
    normalizer: &RuleNormalizer,
    config: &Config,
    provider: &str,
    per_text: &mut [Vec<Diagnostic>],
    results: Vec<Result<Vec<Diagnostic>>>,
) {
    for (slot, result) in per_text.iter_mut().zip(results) {
        let Ok(mut diagnostics) = result else {
            continue;
        };

        for d in &mut diagnostics {
            d.unified_id = normalizer.normalize(provider, &d.rule_id);
            assign_severity(config, d);
        }

        diagnostics.retain(|d| d.severity != -1);
        slot.extend(diagnostics);
    }
}

/// Give a diagnostic whose `unified_id` is set the severity it is shown at:
/// its category's, then the user's `rules:` override (`-1` marks it for
/// removal). The same for an engine's finding and a foreign one.
///
/// The category decides the severity, not the engine -- otherwise the same
/// misspelling is an error from `LanguageTool` and a warning from Harper, and
/// the colour of a squiggle says which engine noticed it instead of how
/// serious it is.
pub fn assign_severity(config: &Config, d: &mut Diagnostic) {
    if let Some(severity) = crate::rules::default_severity(&d.unified_id) {
        d.severity = severity;
    }
    // Applied after, so a configured override beats the default.
    if let Some(severity) = rule_override_severity(config, &d.rule_id, &d.unified_id) {
        d.severity = severity;
    }
}

/// Resolve a configured severity override for a diagnostic.
///
/// Overrides may be keyed by the **native** rule id shown on the diagnostic
/// (e.g. `languagetool.ARROWS`, what the "Deactivate rule" action writes) or by
/// the **unified** category id (e.g. `typography.capitalization`). The native id
/// is matched first. Returns the new severity (`-1` marks the diagnostic for
/// removal), or `None` when there is no applicable override.
fn rule_override_severity(config: &Config, rule_id: &str, unified_id: &str) -> Option<i32> {
    let rule_config = config
        .rules
        .get(rule_id)
        .or_else(|| config.rules.get(unified_id))?;
    crate::rules::severity_named(rule_config.severity.as_ref()?)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;
    use crate::config::RuleConfig;

    fn config_with_rule(key: &str, severity: &str) -> Config {
        let mut config = Config::default();
        config.rules.insert(
            key.to_string(),
            RuleConfig {
                severity: Some(severity.to_string()),
            },
        );
        config
    }

    type EngineSwitch = fn(&mut Config) -> &mut bool;

    const ENGINE_SWITCHES: [(&str, EngineSwitch); 5] = [
        ("harper", |c| &mut c.engines.harper.enabled),
        ("languagetool", |c| &mut c.engines.languagetool.enabled),
        ("vale", |c| &mut c.engines.vale.enabled),
        ("proselint", |c| &mut c.engines.proselint.enabled),
        ("hunspell", |c| &mut c.engines.hunspell.enabled),
    ];

    /// The engines started when only those in `enabled` are switched on.
    fn engines_started(enabled: &[&str], high_performance_mode: bool) -> Vec<&'static str> {
        let mut config = Config::default();
        config.performance.high_performance_mode = high_performance_mode;
        for (name, switch) in ENGINE_SWITCHES {
            *switch(&mut config) = enabled.contains(&name);
        }
        let orchestrator = Orchestrator::new(config);
        orchestrator.engines.iter().map(|e| e.name()).collect()
    }

    #[test]
    fn each_engine_is_started_by_its_own_switch() {
        for (name, _) in ENGINE_SWITCHES {
            assert_eq!(engines_started(&[name], false), [name]);
        }
    }

    #[test]
    fn high_performance_mode_starts_harper_alone() {
        let all = ENGINE_SWITCHES.map(|(name, _)| name);
        assert_eq!(engines_started(&all, false), all);
        assert_eq!(engines_started(&all, true), ["harper"]);
    }

    #[test]
    fn override_matches_native_rule_id() {
        // The user keys the override by the native id (what diagnostics show).
        let config = config_with_rule("languagetool.ARROWS", "off");
        assert_eq!(
            rule_override_severity(&config, "languagetool.ARROWS", "style.unknown"),
            Some(-1)
        );
    }

    #[test]
    fn override_matches_unified_id() {
        let config = config_with_rule("typography.capitalization", "off");
        assert_eq!(
            rule_override_severity(
                &config,
                "languagetool.UPPERCASE_SENTENCE_START",
                "typography.capitalization"
            ),
            Some(-1)
        );
    }

    #[test]
    fn override_absent_returns_none() {
        let config = config_with_rule("languagetool.OTHER", "off");
        assert_eq!(
            rule_override_severity(&config, "languagetool.ARROWS", "style.unknown"),
            None
        );
    }

    #[test]
    fn override_maps_named_severities() {
        let config = config_with_rule("languagetool.ARROWS", "Error");
        assert_eq!(
            rule_override_severity(&config, "languagetool.ARROWS", "x"),
            Some(Severity::Error as i32)
        );
    }

    /// Reports one diagnostic per text, carrying that text as its message, so a
    /// batch's results can be matched back to the inputs that produced them.
    struct EchoEngine;

    #[async_trait::async_trait]
    impl Engine for EchoEngine {
        fn name(&self) -> &'static str {
            "external"
        }

        async fn check(&mut self, text: &str, _language_id: &str) -> Result<Vec<Diagnostic>> {
            Ok(vec![Diagnostic {
                start_byte: 0,
                end_byte: 0,
                message: text.to_string(),
                suggestions: Vec::new(),
                rule_id: "external.echo".to_string(),
                severity: Severity::Warning as i32,
                unified_id: String::new(),
                confidence: 1.0,
                ..Diagnostic::default()
            }])
        }
    }

    /// Echoes each text and counts how many reached it, so a test can tell a
    /// cache hit from a re-check.
    #[derive(Default)]
    struct CountingEngine {
        seen: Arc<AtomicUsize>,
    }

    #[async_trait::async_trait]
    impl Engine for CountingEngine {
        fn name(&self) -> &'static str {
            "external"
        }

        async fn check(&mut self, text: &str, _language_id: &str) -> Result<Vec<Diagnostic>> {
            self.seen.fetch_add(1, Ordering::SeqCst);
            Ok(vec![Diagnostic {
                start_byte: 0,
                end_byte: 0,
                message: text.to_string(),
                suggestions: Vec::new(),
                rule_id: "external.echo".to_string(),
                severity: Severity::Warning as i32,
                unified_id: String::new(),
                confidence: 1.0,
                ..Diagnostic::default()
            }])
        }
    }

    /// Reports one finding that ends before it starts, and one that does not.
    struct ReversedEngine;

    #[async_trait::async_trait]
    impl Engine for ReversedEngine {
        fn name(&self) -> &'static str {
            "reversed"
        }

        fn supported_languages(&self) -> Vec<String> {
            Vec::new()
        }

        async fn check(&mut self, text: &str, language: &str) -> Result<Vec<Diagnostic>> {
            let mut found = EchoEngine.check(text, language).await?;
            found.extend(found.clone());
            found[0].start_byte = 4;
            found[0].end_byte = 1;
            found[1].end_byte = 3;
            Ok(found)
        }
    }

    #[tokio::test]
    async fn a_finding_that_ends_before_it_starts_goes_no_further() {
        let mut orchestrator = Orchestrator::new(Config::default());
        orchestrator.engines = vec![Box::new(ReversedEngine)];
        // Twice: the second answer comes from the result cache.
        for _ in 0..2 {
            let found = orchestrator.check("alpha", "en-US").await.unwrap();
            let spans: Vec<_> = found.iter().map(|d| (d.start_byte, d.end_byte)).collect();
            assert_eq!(spans, [(0, 3)]);
        }
    }

    fn orchestrator_with_echo(config: Config) -> Orchestrator {
        let mut orchestrator = Orchestrator::new(config);
        orchestrator.engines = vec![Box::new(EchoEngine)];
        orchestrator
    }

    fn messages(batch: &[Vec<Diagnostic>]) -> Vec<Option<&str>> {
        batch
            .iter()
            .map(|d| d.first().map(|d| d.message.as_str()))
            .collect()
    }

    #[tokio::test]
    async fn check_batch_returns_one_result_per_text_in_order() {
        let mut orchestrator = orchestrator_with_echo(Config::default());
        let texts = ["alpha".to_string(), "beta".to_string(), "gamma".to_string()];
        let batch = orchestrator.check_batch(&texts, "en-US").await.unwrap();

        assert_eq!(
            messages(&batch),
            vec![Some("alpha"), Some("beta"), Some("gamma")]
        );
    }

    #[test]
    fn a_document_is_too_large_as_a_whole_or_not_at_all() {
        let mut config = Config::default();
        assert_eq!(too_large(&config, &"a".repeat(10_000)), None);
        config.performance.max_file_size = 12;
        assert_eq!(too_large(&config, "twelve bytes"), None);
        let said = too_large(&config, "\nGrößer\nals zwölf\n").unwrap();
        assert_eq!((said[0].start_byte, said[0].end_byte), (1, 9));
        assert!(said[0].message.contains("21 bytes"), "{}", said[0].message);

        let mut off = config_with_rule("languagecheck.file-too-large", "off");
        off.performance.max_file_size = 12;
        assert_eq!(too_large(&off, "more than twelve bytes"), Some(Vec::new()));
    }

    #[tokio::test]
    async fn check_is_the_single_text_case_of_check_batch() {
        let mut orchestrator = orchestrator_with_echo(Config::default());
        let diagnostics = orchestrator.check("solo", "en-US").await.unwrap();

        assert_eq!(diagnostics.len(), 1);
        assert_eq!(diagnostics[0].message, "solo");
    }

    #[tokio::test]
    async fn check_batch_marks_an_engine_healthy_when_it_answers() {
        let mut orchestrator = orchestrator_with_echo(Config::default());
        let texts = ["one".to_string(), "two".to_string()];
        orchestrator.check_batch(&texts, "en-US").await.unwrap();

        let health = orchestrator.engine_health_report();
        assert_eq!(health.len(), 1);
        assert_eq!(health[0].status, "ok");
    }

    #[tokio::test]
    async fn an_engine_switched_off_takes_its_health_along() {
        let mut config = Config::default();
        config.engines.hunspell.enabled = true;
        let mut orchestrator = Orchestrator::new(config.clone());
        // Fails under Hunspell's name.
        orchestrator.engines = vec![Box::new(FailingEngine)];
        orchestrator.check("alpha", "en-US").await.unwrap();
        let failures = |orchestrator: &Orchestrator| -> Vec<u32> {
            let report = orchestrator.engine_health_report();
            report.iter().map(|h| h.consecutive_failures).collect()
        };

        orchestrator.update_config(config.clone());
        assert_eq!(failures(&orchestrator), [1], "still running");
        config.engines.hunspell.enabled = false;
        orchestrator.update_config(config);
        assert_eq!(failures(&orchestrator), [] as [u32; 0]);
    }

    /// `(orchestrator, how many texts have reached the engine)`
    fn orchestrator_with_counter(cache_entries: usize) -> (Orchestrator, Arc<AtomicUsize>) {
        let mut config = Config::default();
        config.performance.result_cache_entries = cache_entries;
        let seen = Arc::new(AtomicUsize::new(0));
        let mut orchestrator = Orchestrator::new(config);
        orchestrator.engines = vec![Box::new(CountingEngine {
            seen: Arc::clone(&seen),
        })];
        (orchestrator, seen)
    }

    #[tokio::test]
    async fn only_the_changed_text_goes_back_to_the_engine() {
        let (mut orchestrator, seen) = orchestrator_with_counter(64);
        let first = ["alpha".to_string(), "beta".to_string(), "gamma".to_string()];
        orchestrator.check_batch(&first, "en-US").await.unwrap();
        assert_eq!(seen.load(Ordering::SeqCst), 3);

        // The edit a keystroke makes: one range differs, the rest are identical.
        let second = [
            "alpha".to_string(),
            "beta!".to_string(),
            "gamma".to_string(),
        ];
        let batch = orchestrator.check_batch(&second, "en-US").await.unwrap();
        assert_eq!(seen.load(Ordering::SeqCst), 4);
        assert_eq!(
            messages(&batch),
            vec![Some("alpha"), Some("beta!"), Some("gamma")]
        );
    }

    #[tokio::test]
    async fn the_default_cache_holds_a_document_at_the_browser_clients_cap() {
        // About 21 000 ranges: a Typst file of 2 Mi characters (a 1 MB one
        // is 10 026). Under the old default of 4096 every answer was evicted
        // before the second check asked for it.
        let (mut orchestrator, seen) =
            orchestrator_with_counter(Config::default().performance.result_cache_entries);
        let texts: Vec<String> = (0..21_000).map(|i| format!("range {i}")).collect();
        orchestrator.check_batch(&texts, "en-US").await.unwrap();
        orchestrator.check_batch(&texts, "en-US").await.unwrap();
        assert_eq!(seen.load(Ordering::SeqCst), texts.len());
    }

    #[tokio::test]
    async fn a_disabled_cache_rechecks_everything() {
        let (mut orchestrator, seen) = orchestrator_with_counter(0);
        let texts = ["alpha".to_string(), "beta".to_string()];
        orchestrator.check_batch(&texts, "en-US").await.unwrap();
        orchestrator.check_batch(&texts, "en-US").await.unwrap();
        assert_eq!(seen.load(Ordering::SeqCst), 4);
    }

    #[tokio::test]
    async fn a_config_change_drops_every_cached_answer() {
        let (mut orchestrator, seen) = orchestrator_with_counter(64);
        let texts = ["alpha".to_string()];
        orchestrator.check_batch(&texts, "en-US").await.unwrap();

        let mut config = Config::default();
        config.performance.result_cache_entries = 64;
        orchestrator.update_config(config);
        // update_config rebuilds the engines from config, so put the counting
        // one back before asking again.
        orchestrator.engines = vec![Box::new(CountingEngine {
            seen: Arc::clone(&seen),
        })];

        orchestrator.check_batch(&texts, "en-US").await.unwrap();
        assert_eq!(seen.load(Ordering::SeqCst), 2);
    }

    /// Declines every text, the way `LanguageTool` answers for a language it was
    /// never built with.
    struct DecliningEngine;

    #[async_trait::async_trait]
    impl Engine for DecliningEngine {
        fn name(&self) -> &'static str {
            "languagetool"
        }

        async fn check(&mut self, _text: &str, language_id: &str) -> Result<Vec<Diagnostic>> {
            Err(anyhow::Error::new(crate::engines::UnsupportedLanguage {
                engine: "languagetool",
                language: language_id.to_string(),
            }))
        }
    }

    /// A custom checker that named the one language it speaks, the way an
    /// `engines.external` entry with `languages: ["en"]` does.
    struct CustomEnglishEngine;

    #[async_trait::async_trait]
    impl Engine for CustomEnglishEngine {
        fn name(&self) -> &'static str {
            "external"
        }

        fn supported_languages(&self) -> Vec<String> {
            vec!["en".to_string()]
        }

        async fn check(&mut self, _text: &str, _language_id: &str) -> Result<Vec<Diagnostic>> {
            Ok(Vec::new())
        }
    }

    /// Fails every text, the way an engine with a broken dictionary does.
    struct FailingEngine;

    #[async_trait::async_trait]
    impl Engine for FailingEngine {
        fn name(&self) -> &'static str {
            "hunspell"
        }

        async fn check(&mut self, _text: &str, _language_id: &str) -> Result<Vec<Diagnostic>> {
            Err(anyhow::anyhow!(
                "he_IL.dic is not a dictionary this checker can read"
            ))
        }
    }

    /// A diagnostic over the same span, from a named engine.
    fn at(span: (u32, u32), rule: &str, severity: i32, suggestions: &[&str]) -> Diagnostic {
        Diagnostic {
            start_byte: span.0,
            end_byte: span.1,
            message: format!("from {rule}"),
            suggestions: suggestions.iter().map(|s| (*s).to_string()).collect(),
            rule_id: rule.to_string(),
            severity,
            unified_id: "spelling.typo".to_string(),
            confidence: 0.8,
            ..Diagnostic::default()
        }
    }

    const ERROR: i32 = 3;
    const WARNING: i32 = 2;
    const HINT: i32 = 4;

    #[test]
    fn two_engines_reporting_the_same_thing_become_one() {
        let merged = merge_duplicates(vec![
            at((0, 5), "harper.Spelling", WARNING, &["definitely"]),
            at((0, 5), "hunspell.spelling", WARNING, &["definitely"]),
        ]);
        assert_eq!(merged.len(), 1);
        assert_eq!(
            merged[0].rule_id, "harper.Spelling",
            "the first engine's report survives"
        );
    }

    #[test]
    fn the_merged_report_keeps_the_highest_severity() {
        // LanguageTool calls a misspelling an error and Harper a warning, and
        // Harper registers first. Dropping the later one dropped the error.
        let merged = merge_duplicates(vec![
            at((0, 5), "harper.Spelling", WARNING, &[]),
            at((0, 5), "languagetool.MORFOLOGIK_RULE_EN_US", ERROR, &[]),
        ]);
        assert_eq!(merged[0].severity, ERROR);
    }

    #[test]
    fn a_hint_does_not_outrank_an_error() {
        // SEVERITY_HINT is 4 and the least severe of the four, so comparing
        // the raw numbers gets this backwards.
        let merged = merge_duplicates(vec![
            at((0, 5), "a.rule", ERROR, &[]),
            at((0, 5), "b.rule", HINT, &[]),
        ]);
        assert_eq!(merged[0].severity, ERROR);

        let other_way = merge_duplicates(vec![
            at((0, 5), "a.rule", HINT, &[]),
            at((0, 5), "b.rule", ERROR, &[]),
        ]);
        assert_eq!(other_way[0].severity, ERROR);
    }

    #[test]
    fn suggestions_are_taken_one_from_each_engine_in_turn() {
        let merged = merge_duplicates(vec![
            at((0, 5), "harper.Spelling", WARNING, &["h1", "h2", "h3"]),
            at((0, 5), "hunspell.spelling", WARNING, &["u1", "u2"]),
            at((0, 5), "languagetool.X", WARNING, &["l1"]),
        ]);
        assert_eq!(
            merged[0].suggestions,
            vec!["h1", "u1", "l1", "h2", "u2", "h3"],
            "each engine's best pick comes before any engine's second"
        );
    }

    #[test]
    fn one_engines_long_tail_does_not_bury_the_others() {
        // The case that makes a plain union worse than dropping: LanguageTool
        // answers a French misspelling with dozens of replacements, and the
        // SpeedFix panel only has nine slots.
        let many: Vec<String> = (0..50).map(|i| format!("lt{i}")).collect();
        let many_refs: Vec<&str> = many.iter().map(String::as_str).collect();
        let merged = merge_duplicates(vec![
            at((0, 5), "languagetool.X", WARNING, &many_refs),
            at((0, 5), "hunspell.spelling", WARNING, &["u1"]),
            at((0, 5), "harper.Spelling", WARNING, &["h1"]),
        ]);
        assert_eq!(
            &merged[0].suggestions[..3],
            &["lt0", "u1", "h1"],
            "the first three slots are one per engine, not three from one"
        );
    }

    #[test]
    fn the_same_suggestion_from_two_engines_is_offered_once() {
        let merged = merge_duplicates(vec![
            at(
                (0, 5),
                "harper.Spelling",
                WARNING,
                &["definitely", "definite"],
            ),
            at(
                (0, 5),
                "hunspell.spelling",
                WARNING,
                &["definitely", "defiantly"],
            ),
        ]);
        assert_eq!(
            merged[0].suggestions,
            vec!["definitely", "definite", "defiantly"]
        );
    }

    #[test]
    fn a_different_span_is_a_different_diagnostic() {
        // Engines tokenise independently, so a span differing by one byte is
        // left alone rather than guessed at.
        let merged = merge_duplicates(vec![
            at((0, 5), "harper.Spelling", WARNING, &[]),
            at((0, 6), "hunspell.spelling", WARNING, &[]),
        ]);
        assert_eq!(merged.len(), 2);
    }

    #[test]
    fn a_different_rule_at_the_same_span_is_a_different_diagnostic() {
        let mut grammar = at((0, 5), "languagetool.X", WARNING, &[]);
        grammar.unified_id = "grammar.agreement".to_string();
        let merged = merge_duplicates(vec![at((0, 5), "harper.Spelling", WARNING, &[]), grammar]);
        assert_eq!(merged.len(), 2);
    }

    #[test]
    fn rules_without_a_category_are_not_taken_for_one_another() {
        let merged_as = |unified_id: &str, rules: [&str; 2]| {
            let found = rules.map(|rule| {
                let mut d = at((0, 5), rule, WARNING, &[]);
                d.unified_id = unified_id.to_string();
                d
            });
            merge_duplicates(found.to_vec()).len()
        };
        let two = ["vale.House.Weasel", "vale.House.Jargon"];
        assert_eq!(merged_as("style.unknown", two), 2);
        assert_eq!(merged_as("grammar.unknown", two), 2);
        assert_eq!(merged_as("style.unknown", [two[0]; 2]), 1);
        assert_eq!(merged_as("spelling.unknown", two), 1);
    }

    #[test]
    fn merging_preserves_the_order_diagnostics_arrived_in() {
        let merged = merge_duplicates(vec![
            at((10, 15), "a.rule", WARNING, &[]),
            at((0, 5), "b.rule", WARNING, &[]),
            at((10, 15), "c.rule", WARNING, &[]),
        ]);
        assert_eq!(merged.len(), 2);
        assert_eq!(merged[0].start_byte, 10, "first seen stays first");
        assert_eq!(merged[1].start_byte, 0);
    }

    #[tokio::test]
    async fn an_engine_that_fails_outright_says_so_on_the_document() {
        // Reported where the user is looking, not only in a log: prose that
        // went unchecked because a dictionary is broken must not come back
        // indistinguishable from prose that is clean.
        let mut orchestrator = Orchestrator::new(Config::default());
        orchestrator.engines = vec![Box::new(FailingEngine)];

        let batch = orchestrator
            .check_batch(&["shalom".to_string()], "he")
            .await
            .unwrap();
        assert_eq!(batch[0].len(), 1, "{:?}", batch[0]);
        assert_eq!(batch[0][0].unified_id, "languagecheck.engine-error");
        assert!(
            batch[0][0].message.contains("he_IL.dic"),
            "the report must name what broke: {}",
            batch[0][0].message
        );
    }

    /// Reads every text but those with "poison" in them.
    struct PickyEngine;

    #[async_trait::async_trait]
    impl Engine for PickyEngine {
        fn name(&self) -> &'static str {
            "external"
        }

        async fn check(&mut self, text: &str, _language_id: &str) -> Result<Vec<Diagnostic>> {
            anyhow::ensure!(!text.contains("poison"), "cannot read {text}");
            Ok(Vec::new())
        }
    }

    #[tokio::test]
    async fn only_the_passages_an_engine_failed_on_are_called_unchecked() {
        let mut orchestrator = Orchestrator::new(Config::default());
        orchestrator.engines = vec![Box::new(PickyEngine)];
        let texts = ["alpha", "poison", "beta"].map(str::to_string);
        // The second time, the texts it could read come from the cache.
        for _ in 0..2 {
            let batch = orchestrator.check_batch(&texts, "en-US").await.unwrap();
            assert_eq!(
                messages(&batch),
                [
                    None,
                    Some("This passage went unchecked: external: cannot read poison"),
                    None
                ]
            );
        }
    }

    #[tokio::test]
    async fn an_engine_that_goes_down_while_editing_is_not_healthy() {
        let mut orchestrator = Orchestrator::new(Config::default());
        orchestrator.engines = vec![Box::new(PickyEngine)];
        let failures = |orchestrator: &Orchestrator| {
            orchestrator.engine_health_report()[0].consecutive_failures
        };
        let mut texts = ["alpha", "beta", "gamma"].map(str::to_string);
        orchestrator.check_batch(&texts, "en-US").await.unwrap();
        assert_eq!(failures(&orchestrator), 0);
        // One text is edited, and it is the only one the engine is asked.
        for edits in 1..=3 {
            texts[1] = format!("poison {edits}");
            orchestrator.check_batch(&texts, "en-US").await.unwrap();
            assert_eq!(failures(&orchestrator), edits);
        }
    }

    /// Finds every `target` in a text, and fails on one with an `x` when `fails`.
    /// All of these have the same name, as all external providers do.
    struct LetterEngine {
        target: char,
        fails: bool,
    }

    #[async_trait::async_trait]
    impl Engine for LetterEngine {
        fn name(&self) -> &'static str {
            "external"
        }

        fn id(&self) -> String {
            format!("external.{}", self.target)
        }

        async fn check(&mut self, text: &str, _language_id: &str) -> Result<Vec<Diagnostic>> {
            anyhow::ensure!(!(self.fails && text.contains('x')), "cannot read {text}");
            let found = text.match_indices(self.target).map(|(start, found)| {
                let start = u32::try_from(start).unwrap();
                let end = start + u32::try_from(found.len()).unwrap();
                let mut d = at((start, end), &self.id(), WARNING, &[]);
                d.unified_id = String::new();
                d
            });
            Ok(found.collect())
        }
    }

    proptest::proptest! {
        /// The cache may save work and nothing else: over any run of edits, each check
        /// finds what it would have found with no cache.
        #[test]
        fn a_cached_check_finds_what_an_uncached_one_does(
            engines in proptest::collection::vec(("[ab]", proptest::bool::ANY), 1..4),
            edits in proptest::collection::vec(
                proptest::collection::vec("[abx]{1,2}", 1..5), 1..6),
        ) {
            let start = |entries: usize| {
                let mut config = Config::default();
                config.performance.result_cache_entries = entries;
                let mut orchestrator = Orchestrator::new(config);
                orchestrator.engines = engines
                    .iter()
                    .map(|(target, fails)| {
                        let target = target.chars().next().unwrap();
                        Box::new(LetterEngine { target, fails: *fails }) as Box<dyn Engine + Send>
                    })
                    .collect();
                orchestrator
            };
            // Three entries are few enough that answers are also evicted.
            let mut checkers = [0, 3, 64].map(start);
            let runtime = tokio::runtime::Builder::new_current_thread().build().unwrap();
            for texts in &edits {
                let units: Vec<ProseUnit> = texts
                    .iter()
                    .map(|text| ProseUnit {
                        passage: text.as_str().into(),
                        language: "en-US".to_string(),
                    })
                    .collect();
                let [uncached, small, large] = checkers.each_mut().map(|checker| {
                    let found = runtime.block_on(checker.check_units(&units)).unwrap();
                    (found, checker.answered_in_full())
                });
                proptest::prop_assert_eq!(&uncached, &small);
                proptest::prop_assert_eq!(&uncached, &large);
            }
        }
    }

    #[tokio::test]
    async fn a_failure_does_not_mask_another_engines_findings() {
        // One engine down must not hide what a working one found, so the
        // notice only appears when nothing came back at all.
        let mut orchestrator = Orchestrator::new(Config::default());
        orchestrator.engines = vec![Box::new(FailingEngine), Box::new(CountingEngine::default())];

        let batch = orchestrator
            .check_batch(&["alpha".to_string()], "en-US")
            .await
            .unwrap();
        assert!(
            !batch[0]
                .iter()
                .any(|d| d.unified_id == "languagecheck.engine-error"),
            "{:?}",
            batch[0]
        );
    }

    #[tokio::test]
    async fn a_language_the_engine_cannot_read_is_reported_not_passed() {
        let mut orchestrator = Orchestrator::new(Config::default());
        orchestrator.engines = vec![Box::new(DecliningEngine)];
        let texts = ["\u{5e9}\u{5dc}\u{5d5}\u{5dd} \u{5e2}\u{5d5}\u{5dc}\u{5dd}".to_string()];

        let batch = orchestrator.check_batch(&texts, "he").await.unwrap();
        assert_eq!(batch[0][0].unified_id, "languagecheck.no-provider");
        assert!(batch[0][0].message.contains("he"));
    }

    #[tokio::test]
    async fn a_notice_has_the_severity_the_config_gives_it() {
        for (rule, engine) in [
            (
                "languagecheck.no-provider",
                Box::new(DecliningEngine) as Box<dyn Engine + Send>,
            ),
            ("languagecheck.engine-error", Box::new(FailingEngine)),
        ] {
            let mut orchestrator = Orchestrator::new(config_with_rule(rule, "hint"));
            orchestrator.engines = vec![engine];
            let texts = ["alpha".to_string()];
            let batch = orchestrator.check_batch(&texts, "he").await.unwrap();
            assert_eq!(batch[0][0].severity, Severity::Hint as i32, "{rule}");

            let engines = std::mem::take(&mut orchestrator.engines);
            orchestrator.update_config(config_with_rule(rule, "off"));
            orchestrator.engines = engines;
            let batch = orchestrator.check_batch(&texts, "he").await.unwrap();
            assert_eq!(batch, [Vec::new()], "{rule}");
        }
    }

    #[tokio::test]
    async fn a_custom_checker_that_speaks_the_language_stops_the_notice() {
        // Someone whose only engine is their own checker, declaring `en`, is
        // covered for English -- so the passage must not be reported as
        // unchecked, and the editor must not offer them a dictionary for a
        // language they already check. Returning nothing is a clean result,
        // not an absent one.
        let mut orchestrator = Orchestrator::new(Config::default());
        orchestrator.engines = vec![Box::new(CustomEnglishEngine)];

        let batch = orchestrator
            .check_batch(&["alpha beta".to_string()], "en-US")
            .await
            .unwrap();
        assert!(
            batch[0].is_empty(),
            "a checker that speaks the language answered for it: {:?}",
            batch[0]
        );
    }

    #[tokio::test]
    async fn a_custom_checker_only_covers_what_it_declared() {
        // The same engine, asked for a language it did not name. It is still
        // installed and still useful, which is why the notice says no *enabled
        // engine reads this language* and not that nothing is installed.
        let mut orchestrator = Orchestrator::new(Config::default());
        orchestrator.engines = vec![Box::new(CustomEnglishEngine)];

        let batch = orchestrator
            .check_batch(&["\u{5e9}\u{5dc}\u{5d5}\u{5dd}".to_string()], "he")
            .await
            .unwrap();
        assert_eq!(batch[0][0].unified_id, "languagecheck.no-provider");
        assert_eq!(batch[0][0].language, "he");
    }

    #[tokio::test]
    async fn declining_a_language_does_not_mark_the_engine_unhealthy() {
        let mut orchestrator = Orchestrator::new(Config::default());
        orchestrator.engines = vec![Box::new(DecliningEngine)];
        orchestrator
            .check_batch(&["shalom".to_string()], "he")
            .await
            .unwrap();

        // A server that answers "I have no Hebrew" is a server that answered.
        assert!(
            orchestrator.engine_health_report().is_empty(),
            "health should not record a language gap as a failure"
        );
    }
}
