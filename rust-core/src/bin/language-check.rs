#![warn(clippy::pedantic, clippy::nursery)]
#![allow(
    clippy::missing_errors_doc,
    clippy::missing_panics_doc,
    clippy::cast_possible_truncation,
    clippy::significant_drop_tightening
)]

use anyhow::{Context, Result};
use clap::{Parser, Subcommand, ValueEnum};
use config::{Config, NameConfig};
use console::style;
use indicatif::{ProgressBar, ProgressStyle};
use lang_check::dictionary::{AddError, Added, Dictionary};
use lang_check::hashing::IgnoreStore;
use lang_check::ignore_tracking::IgnoreTracker;
use lang_check::morphology::AffixAnalyzer;
use lang_check::names::NameFilter;
use lang_check::near_words::is_near;
use lang_check::orchestrator::{CheckContext, bad_directives, too_large};
use lang_check::packs::{self, PackRegistry, catalogue};
use lang_check::path_filter::PathFilter;
use lang_check::selection::{files_under, select_files, under_root};
use lang_check::sls::SchemaRegistry;
use lang_check::suppression::{InlineDirectives, SuppressionContext, retain_visible};
use lang_check::text_util::{
    inserted_text, line_start, list_lines, safe_prefix, safe_slice, snap_range,
};
use lang_check::unknown_words::{UnknownWord, UnknownWords};
use lang_check::word_list_problem::WordListProblem;
use lang_check::{checker::Diagnostic, checker::Severity, config, orchestrator, prose, rules};
use orchestrator::Orchestrator;
use serde::Serialize;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::{Mutex, MutexGuard, PoisonError};

/// What a shell reports for a program stopped by SIGPIPE: 128 and the signal's number.
const OUTPUT_CLOSED: i32 = 141;

/// Write to standard output, and stop the run without a word when nobody reads it any more.
///
/// `language-check check . | head` closes the pipe early, on which the standard `println!`
/// panics. The exit status is not 0: the run did not get to its end.
fn print_out(text: std::fmt::Arguments<'_>) {
    use std::io::Write;
    if let Err(error) = std::io::stdout().write_fmt(text) {
        if error.kind() == std::io::ErrorKind::BrokenPipe {
            std::process::exit(OUTPUT_CLOSED);
        }
        panic!("failed printing to stdout: {error}");
    }
}

/// In place of the standard macros; see [`print_out`].
macro_rules! print {
    ($($arg:tt)*) => { print_out(format_args!($($arg)*)) };
}
macro_rules! println {
    () => { print_out(format_args!("\n")) };
    ($($arg:tt)*) => { print_out(format_args!("{}\n", format_args!($($arg)*))) };
}

#[derive(Parser)]
#[command(name = "language-check", version)]
#[command(about = "Standalone CLI for the Ultimate Language Checker", long_about = None)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Check a file or directory for language issues
    Check {
        /// Path to file or directory
        path: PathBuf,
        /// Language ID (auto-detected from extension if omitted)
        #[arg(short, long)]
        lang: Option<String>,
        /// Output format
        #[arg(short, long, default_value = "pretty")]
        format: OutputFormat,
        /// Exit non-zero when a finding at this severity or worse is reported
        #[arg(long, default_value = "never")]
        fail_on: FailOn,
    },
    /// Fix a file by applying high-confidence suggestions
    Fix {
        /// Path to file
        path: PathBuf,
        /// Language ID (auto-detected from extension if omitted)
        #[arg(short, long)]
        lang: Option<String>,
    },
    /// List all available grammar rules across providers
    ListRules {
        /// Filter by unified category prefix (e.g. "spelling", "grammar.article")
        #[arg(short, long)]
        filter: Option<String>,
        /// Filter by provider name (e.g. "harper", "languagetool")
        #[arg(short, long)]
        provider: Option<String>,
        /// Output format
        #[arg(long, default_value = "pretty")]
        format: OutputFormat,
    },
    /// Inspect or generate configuration
    Config {
        #[command(subcommand)]
        action: ConfigAction,
    },
    /// Manage Hunspell dictionary packs
    Packs {
        #[command(subcommand)]
        action: PackAction,
    },
    /// List the words no dictionary knows, and add words to yours
    Dictionary {
        #[command(subcommand)]
        action: DictionaryAction,
    },
}

#[derive(Clone, Subcommand)]
enum DictionaryAction {
    /// List the unknown words of a file or directory, most frequent first
    Unknown {
        /// Path to file or directory
        path: PathBuf,
        /// Language ID (auto-detected from extension if omitted)
        #[arg(short, long)]
        lang: Option<String>,
        /// Only words that occur at least this often
        #[arg(long, default_value_t = 1, value_parser = clap::value_parser!(u32).range(1..))]
        min_count: u32,
        /// Output format
        #[arg(short, long, default_value = "pretty")]
        format: OutputFormat,
        /// Print words only, one per line, for editing or for `dictionary add -`
        #[arg(long, conflicts_with = "format")]
        bare: bool,
    },
    /// Add words to the dictionary this workspace adds to
    Add {
        /// The words, or `-` to read them from standard input, one per line
        #[arg(required = true)]
        words: Vec<String>,
    },
}

#[derive(Clone, Subcommand)]
enum PackAction {
    /// Show which packs are installed and where they were found
    List,
    /// Show which languages have a published download
    Available,
    /// Download and install a pack
    Install {
        /// BCP-47 tag, e.g. `he`
        language: String,
        /// Install here instead of the user data directory
        #[arg(long)]
        dir: Option<PathBuf>,
    },
    /// Check an installed pack without installing anything
    Verify {
        /// BCP-47 tag, e.g. `he`
        language: String,
    },
}

#[derive(Clone, Subcommand)]
enum ConfigAction {
    /// Show the current effective configuration
    Show,
    /// Generate a default .languagecheck.yaml in the current directory
    Init,
    /// Print the JSON Schema for .languagecheck.yaml, for editor completion
    Schema,
    /// List the files this config selects for checking
    Files {
        /// Also list the files that were skipped, and which pattern did it
        #[arg(long)]
        skipped: bool,
        /// Print paths only, one per line, for piping into another command
        #[arg(long)]
        bare: bool,
        /// Where to look. Defaults to the workspace root.
        #[arg(default_value = ".")]
        path: PathBuf,
    },
}

/// What a run accumulated, across every file it visited.
///
/// The severities are collected whatever the output format, because
/// `--fail-on` has to answer the same way for `--format pretty` as for
/// `--format json`.
#[derive(Default)]
struct Report {
    json: Vec<JsonDiagnostic>,
    severities: Vec<String>,
}

/// The name a severity goes out under, in the JSON and at the gate.
///
/// One mapping rather than two. It was written out as numbers in two places
/// and one of them had `1 => "error"` and `3 => "information"`, where the enum
/// is `SEVERITY_INFORMATION` = 1 and `SEVERITY_ERROR` = 3 -- so every error came
/// out labelled information and every information an error.
fn severity_name(severity: i32) -> &'static str {
    match Severity::try_from(severity) {
        Ok(Severity::Error) => "error",
        Ok(Severity::Warning) => "warning",
        Ok(Severity::Information) => "information",
        Ok(Severity::Hint) => "hint",
        Ok(Severity::Unspecified) | Err(_) => "unknown",
    }
}

#[derive(Clone, ValueEnum)]
enum OutputFormat {
    Pretty,
    Json,
}

/// How bad a finding has to be before the run is called a failure.
///
/// `never` is the default, because someone running this at a terminal is
/// reading the output and a non-zero exit there breaks a `&&` chain for no
/// reason. CI passes `warning`, which is where the categories that mean "this
/// text is wrong" sit.
#[derive(Clone, Copy, PartialEq, Eq, ValueEnum)]
enum FailOn {
    Never,
    Error,
    Warning,
    Information,
    Hint,
}

impl FailOn {
    /// Whether `severity`, as the JSON spells it, reaches this threshold.
    fn reached_by(self, severity: &str) -> bool {
        let rank = |s: &str| match s {
            "error" => 4,
            "warning" => 3,
            "information" => 2,
            "hint" => 1,
            _ => 0,
        };
        let threshold = match self {
            Self::Never => return false,
            Self::Error => 4,
            Self::Warning => 3,
            Self::Information => 2,
            Self::Hint => 1,
        };
        rank(severity) >= threshold
    }
}

#[derive(Serialize)]
struct JsonDiagnostic {
    file: String,
    line: usize,
    column: usize,
    rule_id: String,
    unified_id: String,
    message: String,
    severity: String,
    /// The text the finding is about.
    text: String,
    /// Where that text ends: the position just after its last character.
    end_line: usize,
    end_column: usize,
    suggestions: Vec<String>,
}

impl JsonDiagnostic {
    fn from_diagnostic(d: &Diagnostic, file: &str, text: &str) -> Self {
        let (start, end) = snap_range(text, d.start_byte as usize, d.end_byte as usize);
        let (line, column) = get_line_col(text, start);
        let (end_line, end_column) = get_line_col(text, end);
        // Matched on the enum, not on the numbers. Written out by hand these
        // were `1 => "error"` and `3 => "information"`, which is the enum
        // backwards -- SEVERITY_INFORMATION is 1 and SEVERITY_ERROR is 3 --
        // so every error in `--format json` was labelled information and
        // every information an error. The LSP path got it right, so a Neovim
        // user saw the correct severity and anyone parsing this JSON in CI did
        // not.
        let severity = severity_name(d.severity);
        Self {
            file: file.to_string(),
            line,
            column,
            rule_id: d.rule_id.clone(),
            unified_id: d.unified_id.clone(),
            message: d.message.clone(),
            severity: severity.to_string(),
            text: safe_slice(text, start, end).to_string(),
            end_line,
            end_column,
            suggestions: d.suggestions.clone(),
        }
    }
}

/// Exits 2 when the run could not happen, as clap does for a bad argument.
///
/// 1 is taken by `--fail-on`: a gate that cannot tell "found problems" from
/// "could not look" is not a gate.
#[tokio::main]
async fn main() -> ExitCode {
    match run(Cli::parse()).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("Error: {error:?}");
            ExitCode::from(2)
        }
    }
}

async fn run(cli: Cli) -> Result<()> {
    let current_dir = std::env::current_dir()?;
    // Config loading reports deprecated and unrecognised keys through `warn!`, which needs a
    // subscriber to go anywhere. It writes to stderr, so `--format json` on stdout stays clean.
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("warn")),
        )
        .with_writer(std::io::stderr)
        .with_target(false)
        .without_time()
        .init();
    let config = Config::load(&current_dir).unwrap_or_else(|e| {
        eprintln!("lang-check: ignoring unreadable .languagecheck.yaml, using defaults: {e}");
        Config::default()
    });

    match cli.command {
        Commands::Check {
            path,
            lang,
            format,
            fail_on,
        } => {
            let schema_registry = SchemaRegistry::from_workspace(&current_dir)?;
            let pinned = lang.map(|l| lang_check::languages::resolve_language_id(&l).to_string());
            let suppression = CliSuppression::load(&current_dir, &config);
            let reported = check_path(
                path,
                pinned,
                &format,
                config,
                &schema_registry,
                &suppression,
            )
            .await?;
            if reported.iter().any(|severity| fail_on.reached_by(severity)) {
                std::process::exit(1);
            }
        }
        Commands::Fix { path, lang } => {
            let schema_registry = SchemaRegistry::from_workspace(&current_dir)?;
            let lang = lang.map_or_else(
                || lang_check::languages::detect_language(&path, &config),
                |l| lang_check::languages::resolve_language_id(&l).to_string(),
            );
            let suppression = CliSuppression::load(&current_dir, &config);
            fix_path(path, lang, config, &schema_registry, &suppression).await?;
        }
        Commands::ListRules {
            filter,
            provider,
            format,
        } => {
            list_rules(filter.as_deref(), provider.as_deref(), &format);
        }
        Commands::Config { action } => {
            handle_config(action)?;
        }
        Commands::Packs { action } => {
            handle_packs(action, &config).await?;
        }
        Commands::Dictionary { action } => {
            handle_dictionary(action, &current_dir, config).await?;
        }
    }

    Ok(())
}

async fn handle_dictionary(
    action: DictionaryAction,
    current_dir: &Path,
    config: Config,
) -> Result<()> {
    match action {
        DictionaryAction::Unknown {
            path,
            lang,
            min_count,
            format,
            bare,
        } => {
            let schema_registry = SchemaRegistry::from_workspace(current_dir)?;
            let suppression = CliSuppression::load(current_dir, &config);
            let words = unknown_words(&path, lang, config, &schema_registry, &suppression).await?;
            print_unknown_words(words, min_count, &format, bare)
        }
        DictionaryAction::Add { words } => add_words(&words_to_add(words)?, current_dir, &config),
    }
}

/// The ignored findings, followed over what `fix` changes.
struct FollowedIgnores {
    store: IgnoreStore,
    tracker: IgnoreTracker,
}

/// Suppression sources shared by every file the CLI visits.
///
/// Bundled so the per-file functions take one parameter instead of two, and so the
/// `SuppressionContext` is built in exactly one place.
struct CliSuppression {
    ignores: Mutex<FollowedIgnores>,
    dictionary: Dictionary,
    morphology: Option<AffixAnalyzer>,
    names: Option<NameFilter>,
    identifiers: bool,
}

impl CliSuppression {
    /// Load what the workspace suppresses, so that the CLI finds what the editor shows:
    /// the findings ignored there, the dictionary and, if opted in, the name filter.
    ///
    /// A load failure is non-fatal.
    fn load(workspace_root: &std::path::Path, config: &Config) -> Self {
        let (dictionary, problems) =
            Dictionary::for_workspace(workspace_root, config, &config.dictionaries).unwrap_or_else(
                |e| {
                    let problem = format!("Could not load dictionary: {e}");
                    (
                        Dictionary::default(),
                        vec![WordListProblem::without_file(problem)],
                    )
                },
            );
        for problem in problems {
            eprintln!("{} {problem}", style("warning:").yellow());
        }
        let ignores = IgnoreStore::load(workspace_root).unwrap_or_else(|e| {
            eprintln!(
                "{} Could not read the ignored findings, so all of them are reported: {e}",
                style("warning:").yellow()
            );
            IgnoreStore::new()
        });

        Self {
            ignores: Mutex::new(FollowedIgnores {
                store: ignores,
                tracker: IgnoreTracker::default(),
            }),
            dictionary,
            morphology: config.affix_analyzer(),
            names: config.name_filter(&NameConfig::default()),
            identifiers: config.identifiers.enabled,
        }
    }

    fn followed(&self) -> MutexGuard<'_, FollowedIgnores> {
        self.ignores.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The ignores that apply to `text`, where `found` was found before anything was
    /// hidden. What `fix` changes beside an ignored finding does not bring it back.
    fn ignores_for(&self, path: &Path, text: &str, found: &[Diagnostic]) -> IgnoreStore {
        let mut ignores = self.followed();
        let FollowedIgnores { store, tracker } = &mut *ignores;
        let document = path.to_string_lossy();
        let carried = tracker.follow(&document, text, found, &(0..text.len()), store);
        if !carried.is_empty() {
            store.carry(&carried);
        }
        store.clone()
    }

    const fn context<'a>(
        &'a self,
        directives: &'a InlineDirectives,
        ignores: &'a IgnoreStore,
    ) -> SuppressionContext<'a> {
        // Without `..`, so that a source added later is not forgotten here.
        SuppressionContext {
            ignore: Some(ignores),
            dictionary: Some(&self.dictionary),
            morphology: self.morphology.as_ref(),
            names: self.names.as_ref(),
            directives: Some(directives),
            identifiers: self.identifiers,
        }
    }
}

/// Whether a directory run takes `file` for its extension.
///
/// Without `--lang`, every extension the grammars know. The language used to
/// come from `detect_language` on the *directory*, which has no extension and
/// fell back to Markdown -- so checking a project walked its `.md` files and
/// silently skipped every `.html`, `.tex` and `.typ` in it, reporting a clean
/// result for files it never opened.
fn is_of_language(file: &Path, pinned_lang: Option<&str>, config: &Config) -> bool {
    let Some(lang) = pinned_lang else {
        return lang_check::languages::has_grammar(file, config);
    };
    let mut known = lang_check::languages::extensions_for_language(lang, config);
    if known.is_empty() {
        known.push(lang.to_string());
    }
    file.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| known.iter().any(|k| k.eq_ignore_ascii_case(extension)))
}

/// The files under `path` this config checks, `path` itself when it is a file.
///
/// `exclude` is a statement about which files this project checks, so it
/// holds here too. It governed the background indexer alone, which meant
/// `language-check check .` walked straight into `node_modules/**`.
///
/// Matched against the directory the config was read from, which is where
/// the patterns are written relative to. The file's own parent would make
/// `drafts/**` fail to match `drafts/d.md`, since the path it saw would be
/// just `d.md`.
fn files_to_check(path: &Path, pinned_lang: Option<&str>, config: &Config) -> Vec<PathBuf> {
    let workspace_root = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let filter = PathFilter::new(config, &workspace_root);
    let path = under_root(path, &workspace_root);
    let mut files: Vec<PathBuf> = if path.is_file() {
        vec![path.strip_prefix(".").unwrap_or(&path).to_path_buf()]
    } else {
        files_under(&path, Some(&filter))
            .filter(|file| is_of_language(file, pinned_lang, config))
            .collect()
    };
    files.retain(|file| filter.checks(file));
    files.sort_unstable();
    files
}

/// The language to read `file` as: the one `--lang` pinned, or its own.
///
/// A file's own extension decides its language. For a single file the
/// detection is the same answer `--lang` would give when omitted; for a
/// directory it is the only correct one, because a directory has no
/// extension of its own.
fn language_of(file: &Path, pinned_lang: Option<&str>, config: &Config) -> String {
    pinned_lang.map_or_else(
        || lang_check::languages::detect_language(file, config),
        str::to_string,
    )
}

/// A progress bar over `files`, drawn on stderr, and only when `shown` and there are several.
fn progress_bar(files: &[PathBuf], shown: bool) -> ProgressBar {
    if files.len() < 2 || !shown {
        return ProgressBar::hidden();
    }
    let bar = ProgressBar::new(files.len() as u64);
    bar.set_style(
        ProgressStyle::default_bar()
            .template("{spinner:.green} [{bar:40.cyan/blue}] {pos}/{len} files ({eta})")
            .expect("valid template")
            .progress_chars("#>-"),
    );
    bar
}

/// A mistyped path must not pass for a clean one.
fn ensure_exists(path: &Path) -> Result<()> {
    anyhow::ensure!(path.exists(), "{} does not exist", path.display());
    Ok(())
}

/// Say that nothing under `path` is checked, which looks like a clean result otherwise.
fn warn_no_files(path: &Path) {
    eprintln!(
        "{} no files to check at {}: none of a known type, or the config's include, exclude or \
         file_types leaves them all out. `language-check config files --skipped` says which.",
        style("warning:").yellow(),
        path.display()
    );
}

async fn check_path(
    path: PathBuf,
    // The language `--lang` pinned, or None to take each file's own.
    pinned_lang: Option<String>,
    format: &OutputFormat,
    config: Config,
    schema_registry: &SchemaRegistry,
    suppression: &CliSuppression,
) -> Result<Vec<String>> {
    ensure_exists(&path)?;
    let mut orchestrator = Orchestrator::new(config.clone());
    let mut report = Report::default();
    let pretty = matches!(format, OutputFormat::Pretty);

    let files = files_to_check(&path, pinned_lang.as_deref(), &config);
    if files.is_empty() && path.is_file() {
        if pretty {
            println!("{}", why_not_checked(&path));
        } else {
            eprintln!("{}", why_not_checked(&path));
            println!("[]");
        }
        return Ok(report.severities);
    }
    if files.is_empty() {
        warn_no_files(&path);
    }

    let bar = progress_bar(&files, pretty);
    for file in &files {
        check_file(
            file,
            &mut orchestrator,
            &language_of(file, pinned_lang.as_deref(), &config),
            suppression,
            format,
            &mut report,
            schema_registry,
        )
        .await?;
        bar.inc(1);
    }
    bar.finish_and_clear();

    if matches!(format, OutputFormat::Json) {
        println!("{}", serde_json::to_string_pretty(&report.json)?);
    }

    Ok(report.severities)
}

/// Why the config leaves the file at `path` alone.
fn why_not_checked(path: &Path) -> String {
    if Config::is_config_file(path) {
        format!("{} is a config file, never checked.", path.display())
    } else {
        format!("{} is excluded by the config.", path.display())
    }
}

/// The prose of the file at `path`, whose content is `text`, and the findings to show in it.
async fn visible_findings(
    path: &Path,
    text: &str,
    orchestrator: &mut Orchestrator,
    lang: &str,
    suppression: &CliSuppression,
    schema_registry: &SchemaRegistry,
) -> Result<(Vec<prose::ProseRange>, Vec<Diagnostic>)> {
    if let Some(mut said) = too_large(orchestrator.get_config(), text) {
        let directives = InlineDirectives::parse(text);
        let ignores = suppression.followed().store.clone();
        retain_visible(&mut said, text, &suppression.context(&directives, &ignores));
        return Ok((Vec::new(), said));
    }
    let ranges = prose::extract_with_fallback(
        text,
        lang,
        Some(path),
        Some(schema_registry),
        &prose::ExtractOptions::from_config(orchestrator.get_config()),
    )?;
    let units = prose::range_units(
        &ranges,
        text,
        &orchestrator.get_config().engines.spell_language,
    );
    let batch = orchestrator
        .check_units_in(&units, &CheckContext::for_path(Some(path)))
        .await?;
    let directives = InlineDirectives::parse(text);

    let mut by_engines = Vec::new();
    for (range, mut diagnostics) in ranges.iter().zip(batch) {
        range.adopt_diagnostics(text, lang, &mut diagnostics);
        by_engines.extend(diagnostics);
    }
    let ignores = suppression.ignores_for(path, text, &by_engines);
    retain_visible(
        &mut by_engines,
        text,
        &suppression.context(&directives, &ignores),
    );

    let mut found = bad_directives(orchestrator.get_config(), text);
    retain_visible(
        &mut found,
        text,
        &suppression.context(&InlineDirectives::default(), &ignores),
    );
    found.extend(by_engines);
    Ok((ranges, found))
}

async fn check_file(
    path: &Path,
    orchestrator: &mut Orchestrator,
    lang: &str,
    suppression: &CliSuppression,
    format: &OutputFormat,
    report: &mut Report,
    schema_registry: &SchemaRegistry,
) -> Result<()> {
    let text = fs::read_to_string(path)?;
    let file_str = path.to_string_lossy();

    if matches!(format, OutputFormat::Pretty) {
        println!("Checking {}...", style(&*file_str).cyan());
    }

    let (_, found) = visible_findings(
        path,
        &text,
        orchestrator,
        lang,
        suppression,
        schema_registry,
    )
    .await
    .with_context(|| format!("Could not check {file_str}"))?;

    for d in &found {
        report
            .severities
            .push(severity_name(d.severity).to_string());
        match format {
            OutputFormat::Pretty => {
                let (line, col) = get_line_col(&text, d.start_byte as usize);
                println!(
                    "  [{line}:{col}] {}: {} ({})",
                    style(&d.unified_id).yellow(),
                    d.message,
                    style(&d.rule_id).dim()
                );
                if !d.suggestions.is_empty() {
                    println!(
                        "    Suggestions: {}",
                        style(d.suggestions.join(", ")).green()
                    );
                }
            }
            OutputFormat::Json => {
                report
                    .json
                    .push(JsonDiagnostic::from_diagnostic(d, &file_str, &text));
            }
        }
    }

    if matches!(format, OutputFormat::Pretty) && found.is_empty() {
        println!("  {}", style("No issues found.").green());
    }

    Ok(())
}

/// The words no engine or dictionary knows in the files under `path`.
async fn unknown_words(
    path: &Path,
    lang: Option<String>,
    config: Config,
    schema_registry: &SchemaRegistry,
    suppression: &CliSuppression,
) -> Result<Vec<UnknownWord>> {
    ensure_exists(path)?;
    let pinned = lang.map(|l| lang_check::languages::resolve_language_id(&l).to_string());
    let files = files_to_check(path, pinned.as_deref(), &config);
    if files.is_empty() {
        warn_no_files(path);
    }

    let mut orchestrator = Orchestrator::new(config.clone());
    let mut words = UnknownWords::default();
    let bar = progress_bar(&files, true);
    for file in &files {
        let text = fs::read_to_string(file)?;
        let lang = language_of(file, pinned.as_deref(), &config);
        let (_, found) = visible_findings(
            file,
            &text,
            &mut orchestrator,
            &lang,
            suppression,
            schema_registry,
        )
        .await?;
        words.add_file(&file.to_string_lossy(), &text, &found);
        bar.inc(1);
    }
    bar.finish_and_clear();
    Ok(words.into_sorted())
}

fn print_unknown_words(
    mut words: Vec<UnknownWord>,
    min_count: u32,
    format: &OutputFormat,
    bare: bool,
) -> Result<()> {
    let all = words.len();
    words.retain(|word| word.count >= min_count as usize);
    if bare {
        for word in &words {
            println!("{}", word.word);
        }
        return Ok(());
    }
    if matches!(format, OutputFormat::Json) {
        println!("{}", serde_json::to_string_pretty(&words)?);
        return Ok(());
    }

    for word in &words {
        let files = match word.files.as_slice() {
            [only] => only.clone(),
            several => format!("{} files", several.len()),
        };
        print!("{:>6}  {}  {}", word.count, word.word, style(files).dim());
        if word.suggestions.is_empty() {
            println!();
        } else {
            println!("  {}", style(word.suggestions.join(", ")).green());
        }
    }
    if words.len() == all {
        println!("{all} unknown word(s).");
    } else {
        println!(
            "{} of {all} unknown word(s) occur at least {min_count} times.",
            words.len()
        );
    }
    Ok(())
}

/// The words `dictionary add` was given: its arguments, or the lines of stdin for `-`.
///
/// Blank lines and `#` comments are passed over, as in a dictionary file.
fn words_to_add(words: Vec<String>) -> Result<Vec<String>> {
    if !words.iter().any(|word| word == "-") {
        return Ok(words);
    }
    anyhow::ensure!(
        words.len() == 1,
        "`-` reads the words from standard input and cannot be combined with other words"
    );
    let words: Vec<String> = list_lines(&std::io::read_to_string(std::io::stdin())?)
        .map(|(_, line)| line.to_string())
        .collect();
    anyhow::ensure!(!words.is_empty(), "no words on standard input");
    Ok(words)
}

/// Adds `words` where the config says, all that can be, and fails when one could not.
/// Why `word` in `dictionary.txt` could never match a word of a text.
fn why_never_matches(word: &str) -> Option<&'static str> {
    if word.starts_with('*') {
        Some(
            "begins with `*`, which rules a word out only in .languagecheck/dictionary.<language>.txt",
        )
    } else if !word.contains(char::is_alphabetic) {
        Some("has no letter, so it is never reported as misspelled")
    } else if word.ends_with([',', ';', ':', '!', '?']) {
        Some("ends in a punctuation mark, which is no part of a word")
    } else {
        None
    }
}

fn add_words(words: &[String], root: &Path, config: &Config) -> Result<()> {
    // Not through `CliSuppression`, which goes on with an empty dictionary when the
    // workspace's cannot be read: words added to that one would be written nowhere.
    let (mut dictionary, problems) = Dictionary::for_workspace(root, config, &config.dictionaries)?;
    for problem in problems {
        eprintln!("{} {problem}", style("warning:").yellow());
    }

    let mut added = 0;
    let mut refused = 0;
    // Told at the end: a reader that has gone ends the run.
    let mut accepted = Vec::new();
    for word in words {
        if let Some(reason) = why_never_matches(word) {
            refused += 1;
            eprintln!("{} {word:?} {reason}", style("error:").red());
            continue;
        }
        if word.contains('/') {
            eprintln!(
                "{} {word:?} has a `/`, and a model word after one works only in .languagecheck/dictionary.<language>.txt; here it matches as written, if at all",
                style("warning:").yellow()
            );
        }
        if dictionary.contains(word) {
            accepted.push(word);
            continue;
        }
        match dictionary.add_as_configured(word, &config.dictionaries.add_to, Some(root)) {
            Ok(Added::Own | Added::Wordlist(_)) => added += 1,
            Ok(Added::OnSite(site)) => anyhow::bail!(
                "This workspace adds words to the dictionary of {site} (dictionaries.add_to: site), which only the browser extension can write to."
            ),
            // The config rules every word out, not this one.
            Err(e @ AddError::Refused(_)) => return Err(e.into()),
            Err(e) => {
                refused += 1;
                eprintln!("{} {e}", style("error:").red());
            }
        }
    }

    let target = config
        .dictionaries
        .add_to
        .path()
        .unwrap_or(".languagecheck/dictionary.txt");
    for word in accepted {
        println!("{word} is accepted already.");
    }
    println!("Added {added} word(s) to {target}.");
    anyhow::ensure!(refused == 0, "{refused} word(s) could not be added");
    Ok(())
}

async fn fix_path(
    path: PathBuf,
    lang: String,
    config: Config,
    schema_registry: &SchemaRegistry,
    suppression: &CliSuppression,
) -> Result<()> {
    ensure_exists(&path)?;
    anyhow::ensure!(
        path.is_file(),
        "{} is not a file: `fix` takes one file at a time",
        path.display()
    );
    if files_to_check(&path, Some(&lang), &config).is_empty() {
        println!("{}", why_not_checked(&path));
        return Ok(());
    }
    let mut orchestrator = Orchestrator::new(config);
    fix_file(
        &path,
        &mut orchestrator,
        &lang,
        schema_registry,
        suppression,
    )
    .await
}

/// The span a fix may replace, or `None` when it has to be left alone.
///
/// Engine-reported offsets are not trusted to sit on a char boundary — `suppression.rs` and
/// `lsp.rs` route the same values through `safe_slice` for exactly this reason. Here they also
/// drive a `replace_range`, which panics on a split char or a reversed span, so one bad finding
/// would abort the whole `fix` run. A span that snapping would move is therefore refused, and so
/// is one that reaches past `rewritten_from`, into what another engine's fix has replaced.
fn replaceable_span(
    text: &str,
    start: usize,
    end: usize,
    rewritten_from: usize,
) -> Option<(usize, usize)> {
    let (lo, hi) = snap_range(text, start, end);
    let snapping_moved_it = lo != start || hi != end;
    (!snapping_moved_it && lo <= hi && hi <= rewritten_from).then_some((lo, hi))
}

async fn fix_file(
    path: &PathBuf,
    orchestrator: &mut Orchestrator,
    lang: &str,
    schema_registry: &SchemaRegistry,
    suppression: &CliSuppression,
) -> Result<()> {
    let mut text = fs::read_to_string(path)?;
    println!("Fixing {}...", style(path.to_string_lossy()).cyan());
    if let Some(said) = too_large(orchestrator.get_config(), &text) {
        for notice in said {
            println!("  {}", notice.message);
        }
        return Ok(());
    }

    let mut total_fixes = 0;
    let mut skipped = 0;
    for _ in 0..MAX_PASSES {
        let (ranges, found) = visible_findings(
            path,
            &text,
            orchestrator,
            lang,
            suppression,
            schema_registry,
        )
        .await?;
        let pass = apply_fixes(&mut text, &ranges, found, &suppression.dictionary);
        total_fixes += pass.applied;
        skipped = pass.skipped;
        if pass.waiting == 0 {
            break;
        }
    }

    // Apply user-defined auto-fix rules
    let (fixed_text, auto_fix_count) = orchestrator.get_config().apply_auto_fixes(&text);
    if auto_fix_count > 0 {
        text = fixed_text;
        total_fixes += auto_fix_count;
    }

    // Written before it is reported: a reader that has gone ends the run.
    if total_fixes > 0 {
        fs::write(path, &text)?;
        // The last changes were not followed by a check.
        suppression.ignores_for(path, &text, &[]);
    }

    if skipped > 0 {
        println!(
            "  {} {} (outside prose, or overlapping another fix)",
            style("Skipped").dim(),
            skipped
        );
    }

    if auto_fix_count > 0 {
        println!(
            "  Applied {} user-defined auto-fix replacements.",
            style(auto_fix_count).green()
        );
    }
    if total_fixes > 0 {
        println!("  Applied {} total fixes.", style(total_fixes).green());
    } else {
        println!("  No fixes applied.");
    }

    Ok(())
}

/// How often `fix` checks a file again for the fixes it held back. Two passes do for any
/// run of misspelled words; the limit is for engines whose advice goes in a circle.
const MAX_PASSES: usize = 5;

/// What one pass over a file did.
#[derive(Default)]
struct Pass {
    applied: usize,
    /// Outside prose, or overlapping another fix.
    skipped: usize,
    /// Beside a word that was just replaced.
    waiting: usize,
}

/// `replacement` without the article it begins with, when the text before has it already:
/// `lot` for the `alot` of `a alot`, which is offered `a lot`.
fn without_repeating<'a>(before: &str, original: &str, replacement: &'a str) -> &'a str {
    let Some((first, rest)) = replacement.split_once(' ') else {
        return replacement;
    };
    let previous = before.trim_end();
    let word = previous
        .rsplit(char::is_whitespace)
        .next()
        .unwrap_or_default();
    let is_repeated = previous.len() < before.len()
        && word.eq_ignore_ascii_case(first)
        && !original.contains(char::is_whitespace);
    if is_repeated { rest } else { replacement }
}

/// Replaces each finding in `text` the engine is sure of with its first suggestion.
///
/// Not two neighbours at once: `a` to `an` is right before `alot`, and not before the
/// `a lot` that it becomes. The other one waits for the next check.
fn apply_fixes(
    text: &mut String,
    ranges: &[prose::ProseRange],
    mut found: Vec<Diagnostic>,
    dictionary: &Dictionary,
) -> Pass {
    found.sort_by_key(|d| std::cmp::Reverse(d.start_byte));
    let mut pass = Pass::default();
    // Where the text already rewritten begins. Fixes run from the end of the
    // file to its start, so every span before this is still where it was.
    let mut rewritten_from = text.len();
    for d in found {
        if d.confidence < 0.8 || d.suggestions.is_empty() {
            continue;
        }

        // An insertion goes in after the finding and leaves it as it is.
        let inserted = inserted_text(&d.suggestions[0]);
        let end = d.end_byte as usize;
        let start = inserted.map_or(d.start_byte as usize, |_| end);

        // Context-aware validation: verify the fix range is still within a prose range
        // (guards against offset drift from prior replacements in this pass)
        let in_prose = ranges
            .iter()
            .any(|r| start >= r.start_byte && end <= r.end_byte);
        let span = replaceable_span(text, start, end, rewritten_from).filter(|_| in_prose);
        let Some((lo, hi)) = span else {
            pass.skipped += 1;
            continue;
        };

        // Validate replacement doesn't alter the text in unexpected ways
        // (e.g. replacing across a boundary that now spans multiple words)
        let original = &text[lo..hi];
        let replacement = inserted.unwrap_or(&d.suggestions[0]);
        if original == replacement {
            continue;
        }
        // The rest of a compound can say which word is meant: `Zorblat-Fiz`.
        let is_own = || {
            let own = dictionary.near_in_compound(text, lo, hi);
            own.is_some_and(|own| own.iter().any(|word| word == replacement))
        };
        // `LanguageTool` reads `rock'n'rol` as three words, and has `ROL` for the last.
        let is_initialism_in_a_word =
            text[..lo].ends_with(['\'', '\u{2019}']) && original.to_uppercase() == replacement;
        let is_guess = is_initialism_in_a_word || (!is_near(original, replacement) && !is_own());
        if d.unified_id == "spelling.typo" && is_guess {
            continue;
        }
        // A run of blanks may be what lines a table up, or sets an option apart from its
        // description. Reported, but not for a program to take out.
        if !original.is_empty() && original.trim().is_empty() {
            continue;
        }

        if pass.applied > 0 && text[hi..rewritten_from].trim().is_empty() {
            pass.waiting += 1;
            continue;
        }

        let replacement = without_repeating(&text[..lo], original, replacement);
        text.replace_range(lo..hi, replacement);
        rewritten_from = lo;
        pass.applied += 1;
    }
    pass
}

fn list_rules(filter: Option<&str>, provider: Option<&str>, format: &OutputFormat) {
    let normalizer = rules::RuleNormalizer::new();
    let mut mappings = normalizer.all_mappings();

    if let Some(p) = provider {
        mappings.retain(|(prov, _, _)| prov == p);
    }
    if let Some(f) = filter {
        mappings.retain(|(_, _, unified)| unified.starts_with(f));
    }

    match format {
        OutputFormat::Pretty => {
            println!(
                "{:<16} {:<50} {}",
                style("PROVIDER").bold(),
                style("NATIVE RULE ID").bold(),
                style("UNIFIED ID").bold()
            );
            println!("{}", "-".repeat(90));
            for (prov, native, unified) in &mappings {
                println!(
                    "{:<16} {:<50} {}",
                    style(prov).cyan(),
                    native,
                    style(unified).yellow()
                );
            }
            println!("\n{} rules total.", style(mappings.len()).green());
        }
        OutputFormat::Json => {
            let json: Vec<_> = mappings
                .iter()
                .map(
                    |(p, n, u)| serde_json::json!({"provider": p, "native_id": n, "unified_id": u}),
                )
                .collect();
            println!("{}", serde_json::to_string_pretty(&json).unwrap());
        }
    }
}

/// `language-check packs …`
///
/// Exists so a pack can be installed and checked without an editor in the
/// loop -- for CI, for a headless machine, and for finding out why a language
/// is going unchecked.
async fn handle_packs(action: PackAction, config: &Config) -> Result<()> {
    let registry = PackRegistry::for_hunspell(&config.engines.hunspell);

    match action {
        PackAction::List => {
            let installed = registry.installed();
            if installed.is_empty() {
                println!("No Hunspell packs found.");
                println!("Searched:");
                for dir in registry.search_paths() {
                    println!("  {}", dir.display());
                }
                return Ok(());
            }
            for pack in installed {
                println!(
                    "{:<10} {:<10} {}",
                    pack.stem,
                    pack.source.to_string(),
                    pack.aff.parent().unwrap_or(&pack.aff).display()
                );
            }
        }
        PackAction::Available => {
            for pack in catalogue::CATALOGUE {
                let state = if registry.resolve(pack.language).is_ok() {
                    "installed"
                } else {
                    "available"
                };
                println!(
                    "{:<6} {:<10} {:<16} {}",
                    pack.language, state, pack.licence, pack.provenance
                );
            }
        }
        PackAction::Install { language, dir } => {
            let Some(pack) = catalogue::find(&language) else {
                anyhow::bail!(
                    "no download is published for \"{language}\"; install a pack yourself and \
                     name it under engines.hunspell.dictionary_paths"
                );
            };
            let target = dir
                .or_else(packs::managed_dir)
                .ok_or_else(|| anyhow::anyhow!("could not determine the user data directory"))?;

            // Said before anything is fetched: these are someone else's terms
            // on someone else's work.
            println!("{} — {}, {}", pack.stem, pack.licence, pack.provenance);
            println!("Installing into {}", target.display());

            // `waiting:` is what the VS Code extension shows as progress.
            let report = packs::install::install(pack, &target, |waiting| {
                eprintln!("waiting: {waiting}");
            })
            .await
            .map_err(|e| anyhow::anyhow!("{e}"))?;
            println!("Installed {} entries.", report.entries);
            for warning in &report.warnings {
                eprintln!("{} {warning}", style("warning:").yellow());
            }
        }
        PackAction::Verify { language } => {
            let pack = registry
                .resolve(&language)
                .map_err(|e| anyhow::anyhow!("{e}"))?;
            println!("{} ({}) at {}", pack.stem, pack.source, pack.aff.display());
            let report = packs::validate(&pack).map_err(|e| anyhow::anyhow!("{e}"))?;
            println!("{} entries, readable and parseable.", report.entries);
            for warning in &report.warnings {
                eprintln!("{} {warning}", style("warning:").yellow());
            }
        }
    }
    Ok(())
}

fn handle_config(action: ConfigAction) -> Result<()> {
    match action {
        ConfigAction::Show => {
            let config = Config::load(&std::env::current_dir()?).unwrap_or_else(|e| {
                eprintln!(
                    "lang-check: ignoring unreadable .languagecheck.yaml, using defaults: {e}"
                );
                Config::default()
            });
            println!("{}", serde_yaml::to_string(&config)?);
        }
        ConfigAction::Schema => {
            println!("{}", serde_json::to_string_pretty(&Config::json_schema())?);
        }
        ConfigAction::Files {
            skipped,
            bare,
            path,
        } => {
            list_selected_files(&path, skipped, bare)?;
        }
        ConfigAction::Init => {
            let yaml_path = std::env::current_dir()?.join(".languagecheck.yaml");
            let json_path = std::env::current_dir()?.join(".languagecheck.json");
            if yaml_path.exists() || json_path.exists() {
                let existing = if yaml_path.exists() {
                    ".languagecheck.yaml"
                } else {
                    ".languagecheck.json"
                };
                println!(
                    "{} {} already exists.",
                    style("Warning:").yellow(),
                    existing
                );
                return Ok(());
            }
            let config = Config::default();
            fs::write(&yaml_path, serde_yaml::to_string(&config)?)?;
            println!(
                "Created {} with default configuration.",
                style(".languagecheck.yaml").green()
            );
        }
    }
    Ok(())
}

/// Show which files the config selects, and which list rejected the rest.
///
/// `include` and `exclude` decide what this project checks, and until you can
/// see the answer the only way to find out is to run a check and count. A
/// pattern that matches nothing, and one that swallows a directory nobody
/// meant to drop, both look exactly like a checker that is working.
fn list_selected_files(target: &Path, show_skipped: bool, bare: bool) -> Result<()> {
    let root = std::env::current_dir()?;
    let config = Config::load(&root).unwrap_or_else(|e| {
        eprintln!("lang-check: ignoring unreadable .languagecheck.yaml, using defaults: {e}");
        Config::default()
    });

    let search_from = if target == Path::new(".") {
        root.clone()
    } else {
        root.join(under_root(target, &root))
    };
    let selection = select_files(&config, &root, &search_from, show_skipped);

    let relative = |p: &Path| -> String {
        p.strip_prefix(&root)
            .unwrap_or(p)
            .to_string_lossy()
            .into_owned()
    };

    if bare {
        for file in &selection.selected {
            println!("{}", relative(file));
        }
        return Ok(());
    }

    match Config::file_in(&root) {
        Some(file) => println!("{} {}", style("config:").bold(), relative(&file)),
        None => println!("{} none, so the defaults", style("config:").bold()),
    }
    if config.include.is_empty() {
        println!(
            "{} every file the grammars recognise",
            style("include:").bold()
        );
    } else {
        println!("{} {}", style("include:").bold(), config.include.join(", "));
    }
    if !config.file_types.is_empty() {
        println!(
            "{} {}",
            style("file_types:").bold(),
            config.file_types.join(", ")
        );
    }
    println!(
        "{} {} pattern(s)\n",
        style("exclude:").bold(),
        config.exclude.len()
    );

    for file in &selection.selected {
        println!("  {} {}", style("+").green(), relative(file));
    }
    for (file, by) in &selection.rejected {
        println!(
            "  {} {} {}",
            style("-").red(),
            relative(file),
            style(format!("({})", by.key())).dim()
        );
    }
    println!(
        "\n{} file(s) selected{}",
        style(selection.selected.len()).bold(),
        if show_skipped {
            format!(", {} skipped", selection.rejected.len())
        } else {
            String::new()
        }
    );
    Ok(())
}

/// The line and column of an offset, both from 1, the column in characters.
///
/// Engines give the offsets, so one may be inside a character: that is its place.
fn get_line_col(text: &str, byte_offset: usize) -> (usize, usize) {
    let before = safe_prefix(text, byte_offset);
    let line = before.matches('\n').count() + 1;
    let column = before[line_start(before, before.len())..].chars().count() + 1;
    (line, column)
}

#[cfg(test)]
mod place_tests {
    use super::get_line_col;

    #[test]
    fn a_place_is_a_line_and_a_character() {
        let text = "é b\nç d\n";
        for (offset, place) in [
            (0, (1, 1)),
            // Inside the `é`: once the end of the file.
            (1, (1, 1)),
            (2, (1, 2)),
            (4, (1, 4)),
            (5, (2, 1)),
            (6, (2, 1)),
            (8, (2, 3)),
            (10, (3, 1)),
            (99, (3, 1)),
        ] {
            assert_eq!(get_line_col(text, offset), place, "at {offset}");
        }
    }
}

/// The documentation against the CLI it describes.
#[cfg(test)]
#[path = "support/pages.rs"]
mod pages;

#[cfg(test)]
mod fixing {
    use super::{Diagnostic, Dictionary, apply_fixes, prose};

    /// `text` after a sure spelling finding on `word`, which is offered `right`.
    fn fixed(text: &str, word: &str, right: &str) -> String {
        let start = text.find(word).unwrap();
        let range = prose::ProseRange {
            start_byte: 0,
            end_byte: text.len(),
            ..prose::ProseRange::default()
        };
        let finding = Diagnostic {
            start_byte: u32::try_from(start).unwrap(),
            end_byte: u32::try_from(start + word.len()).unwrap(),
            suggestions: vec![right.to_string()],
            unified_id: "spelling.typo".to_string(),
            confidence: 0.9,
            ..Default::default()
        };
        let mut text = text.to_string();
        apply_fixes(&mut text, &[range], vec![finding], &Dictionary::default());
        text
    }

    #[test]
    fn the_end_of_a_word_does_not_become_an_initialism() {
        assert_eq!(fixed("Some rock'n'rol.", "rol", "ROL"), "Some rock'n'rol.");
        assert_eq!(fixed("The nasa plan.", "nasa", "NASA"), "The NASA plan.");
        assert_eq!(
            fixed("Dans l'europe.", "europe", "Europe"),
            "Dans l'Europe."
        );
    }
}

#[cfg(test)]
mod documentation {
    use super::{Cli, pages};
    use clap::error::ErrorKind;
    use clap::{Arg, Command, CommandFactory, Parser};
    use std::collections::{BTreeMap, BTreeSet};
    use std::path::Path;

    const REFERENCE: &str = "docs/reference/cli.md";

    fn read(path: &str) -> String {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        std::fs::read_to_string(root.join(path)).expect("the page is in the repository")
    }

    /// Every command that does something, by its full name (`dictionary add`).
    fn commands() -> BTreeMap<String, Command> {
        fn walk(command: &Command, prefix: &str, found: &mut BTreeMap<String, Command>) {
            for sub in command.get_subcommands().filter(|c| c.get_name() != "help") {
                let name = format!("{prefix}{}", sub.get_name());
                if sub.has_subcommands() {
                    walk(sub, &format!("{name} "), found);
                } else {
                    found.insert(name, sub.clone());
                }
            }
        }
        let mut cli = Cli::command();
        cli.build();
        let mut found = BTreeMap::new();
        walk(&cli, "", &mut found);
        found
    }

    /// The page's sections about a command: those headed by a name in backticks.
    fn sections(page: &str) -> BTreeMap<String, String> {
        page.split("\n## ")
            .flat_map(|part| part.split("\n### ").skip(1))
            .filter_map(|section| {
                let (heading, body) = section.split_once('\n')?;
                let name = heading.strip_prefix('`')?.strip_suffix('`')?;
                Some((name.to_string(), body.to_string()))
            })
            .collect()
    }

    /// The table rows of `section` about an option, by the option's long name.
    fn option_rows(section: &str) -> BTreeMap<String, String> {
        section
            .lines()
            .filter_map(|line| {
                let cell = line.strip_prefix("| ")?.split(" | ").next()?;
                let name = cell.split("--").nth(1)?;
                let end = name.find([' ', '`']).unwrap_or(name.len());
                Some((name[..end].to_string(), line.to_string()))
            })
            .collect()
    }

    /// What the CLI's help says about `arg` and `row` does not.
    fn missing_from(row: &str, arg: &Arg) -> Vec<String> {
        let mut missing = Vec::new();
        if let Some(short) = arg.get_short() {
            missing.push(format!("`-{short}`"));
        }
        if arg.get_action().takes_values() {
            let choices = arg.get_possible_values();
            missing.extend(choices.iter().map(|v| format!("`{}`", v.get_name())));
        }
        missing.retain(|fact| !row.contains(fact));

        let default_cell = row.trim_end_matches('|').trim_end();
        if let (true, [default]) = (arg.get_action().takes_values(), arg.get_default_values()) {
            let default = format!("| `{}`", default.to_string_lossy());
            if !default_cell.ends_with(&default) {
                missing.push(format!("the default, {default}"));
            }
        }
        missing
    }

    #[test]
    fn the_reference_has_a_section_for_each_command_and_no_other() {
        let documented: BTreeSet<_> = sections(&read(REFERENCE)).into_keys().collect();
        let real: BTreeSet<_> = commands().into_keys().collect();
        assert_eq!(
            documented, real,
            "the commands of {REFERENCE}, and the CLI's"
        );
    }

    #[test]
    fn each_section_has_the_commands_usage_and_options() {
        let sections = sections(&read(REFERENCE));
        for (name, mut command) in commands() {
            let section = &sections[&name];
            let usage = command.render_usage().to_string();
            let usage = usage.trim_start_matches("Usage: ");
            assert!(
                section.lines().any(|line| line == usage),
                "`{name}` has to show its usage: {usage}"
            );

            let rows = option_rows(section);
            let options: BTreeMap<_, _> = command
                .get_arguments()
                .filter_map(|arg| Some((arg.get_long()?.to_string(), arg)))
                .filter(|(long, _)| long != "help")
                .collect();
            assert_eq!(
                rows.keys().collect::<Vec<_>>(),
                options.keys().collect::<Vec<_>>(),
                "the options of `{name}` in {REFERENCE}, and the CLI's"
            );
            for (long, arg) in options {
                let missing = missing_from(&rows[&long], arg);
                assert!(missing.is_empty(), "`{name} --{long}` lacks {missing:?}");
            }
        }
    }

    /// `command` up to what the shell takes for itself. A table writes a bar as `\\|`.
    fn before_the_shell(command: &str) -> String {
        let shell = ["<", ">", "|", "\\|", "#", "&&", "||"];
        let words = command.split_whitespace();
        words
            .take_while(|word| !shell.contains(word))
            .collect::<Vec<_>>()
            .join(" ")
    }

    /// The commands for this program in a page's shell blocks. One may stand after a pipe
    /// (`echo text | language-check ...`), and ends where the shell takes over.
    fn examples(page: &str) -> Vec<(usize, String)> {
        let mut found = Vec::new();
        for (line, block) in pages::code_blocks(page, &["bash", "sh", "console", "text", ""]) {
            for (offset, command) in block.lines().enumerate() {
                for part in command.split(" | ") {
                    let part = part.trim().trim_start_matches("$ ");
                    let part = part.trim_start_matches("./target/release/");
                    if part.starts_with("language-check ") {
                        found.push((line + offset + 1, before_the_shell(part)));
                    }
                }
            }
        }
        found
    }

    /// The commands for this program named in a page's text, as code between backticks.
    fn mentions(page: &str) -> Vec<(usize, String)> {
        page.lines()
            .enumerate()
            .flat_map(|(index, line)| {
                line.split('`')
                    .skip(1)
                    .step_by(2)
                    .filter(|code| code.starts_with("language-check "))
                    .map(move |code| (index + 1, before_the_shell(code)))
            })
            .collect()
    }

    fn first_line(error: &clap::Error) -> String {
        error
            .to_string()
            .lines()
            .next()
            .unwrap_or_default()
            .to_string()
    }

    #[test]
    fn every_example_is_a_command_line_the_cli_takes() {
        let usages: BTreeSet<_> = commands()
            .into_values()
            .chain([Cli::command()])
            .map(|mut c| c.render_usage().to_string())
            .collect();
        let mut wrong = Vec::new();
        let (mut run, mut named) = (0, 0);
        for (page, text) in pages::english_pages() {
            for (line, example) in examples(&text) {
                if usages.contains(&format!("Usage: {example}")) {
                    continue;
                }
                run += 1;
                if let Err(error) = Cli::try_parse_from(example.split_whitespace()) {
                    wrong.push(format!(
                        "{page}:{line}: {example}\n    {}",
                        first_line(&error)
                    ));
                }
            }
            for (line, mention) in mentions(&text) {
                named += 1;
                // `language-check fix` names the command and leaves out its path.
                let whole = [
                    ErrorKind::DisplayVersion,
                    ErrorKind::MissingRequiredArgument,
                    ErrorKind::MissingSubcommand,
                    ErrorKind::DisplayHelpOnMissingArgumentOrSubcommand,
                ];
                match Cli::try_parse_from(mention.split_whitespace()) {
                    Err(error) if !whole.contains(&error.kind()) => {
                        wrong.push(format!(
                            "{page}:{line}: {mention}\n    {}",
                            first_line(&error)
                        ));
                    }
                    _ => {}
                }
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
        assert!(
            run > 10 && named > 10,
            "found only {run} examples and {named} mentions"
        );
    }
}
