//! LSP JSON-RPC backend for language-check-server.
//!
//! Reuses the existing orchestrator, prose extraction, config, dictionary, and
//! ignore-store logic.  Activated with `language-check-server --lsp`.

#![allow(clippy::cast_possible_truncation)]

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use dashmap::DashMap;
use tokio::sync::Mutex;
use tower_lsp::jsonrpc::Result;
use tower_lsp::lsp_types::{
    CodeAction, CodeActionKind, CodeActionOrCommand, CodeActionParams,
    CodeActionProviderCapability, CodeActionResponse, Command, Diagnostic, DiagnosticSeverity,
    DidChangeConfigurationParams, DidChangeTextDocumentParams, DidChangeWatchedFilesParams,
    DidCloseTextDocumentParams, DidOpenTextDocumentParams, DidSaveTextDocumentParams,
    ExecuteCommandOptions, ExecuteCommandParams, InitializeParams, InitializeResult,
    InitializedParams, MessageType, NumberOrString, Position, Range, Registration,
    ServerCapabilities, ServerInfo, TextDocumentItem, TextDocumentSyncCapability,
    TextDocumentSyncKind, TextEdit, Url, WorkspaceEdit,
};
use tower_lsp::{Client, LanguageServer, LspService, Server};
use tracing::{debug, info, warn};

use crate::checker;
use crate::config::{AddTarget, AddTargetName, Config, NameConfig};
use crate::dictionary::{AddError, Dictionary};
use crate::hashing::{DiagnosticFingerprint, IgnoreStore};
use crate::orchestrator::Orchestrator;
use crate::prose::{self, is_spelling_category};
use crate::sls::SchemaRegistry;
use crate::suppression::{InlineDirectives, retain_visible};
use crate::text_util::{inserted_text, line_start, safe_prefix, safe_slice};
use crate::workspace_state::SharedState;

// ── LSP settings ────────────────────────────────────────────────────────────

/// Settings received via `workspace/didChangeConfiguration`.
#[derive(Debug, Default, serde::Deserialize)]
#[serde(default)]
struct LspSettings {
    #[serde(alias = "langCheck")]
    lang_check: Option<LangCheckSettings>,
}

/// The settings in what a client sent, and the keys among them that are none.
///
/// A client sends the settings of other servers along, so only what is under `langCheck`
/// is looked at. The error names the setting that cannot be read.
fn read_settings(
    given: &serde_json::Value,
) -> std::result::Result<(LangCheckSettings, Vec<String>), String> {
    if given.is_null() {
        return Ok((LangCheckSettings::default(), Vec::new()));
    }
    // An optional table shows up in a path as a `?` of its own.
    let named = |path: String| path.replace(".?", "");
    let mut unknown = Vec::new();
    let mut track = serde_path_to_error::Track::new();
    let read: std::result::Result<LspSettings, _> = serde_ignored::deserialize(
        serde_path_to_error::Deserializer::new(given, &mut track),
        |path| unknown.push(named(path.to_string())),
    );
    let settings = read.map_err(|e| format!("{}: {e}", named(track.path().to_string())))?;
    unknown.retain(|key| key.starts_with("langCheck.") || key.starts_with("lang_check."));
    Ok((settings.lang_check.unwrap_or_default(), unknown))
}

#[derive(Debug, Default, Clone, serde::Deserialize)]
#[serde(default)]
struct LangCheckSettings {
    engines: Option<EngineSettings>,
    performance: Option<PerformanceSettings>,
    names: Option<NameSettings>,
    dictionaries: Option<DictionarySettings>,
}

#[derive(Debug, Default, Clone, serde::Deserialize)]
#[serde(default)]
struct DictionarySettings {
    bundled: Option<bool>,
    disabled: Option<Vec<String>>,
    paths: Option<Vec<String>>,
}

#[derive(Debug, Default, Clone, serde::Deserialize)]
#[serde(default)]
struct NameSettings {
    enabled: Option<bool>,
    aggressiveness: Option<crate::names::Aggressiveness>,
}

#[derive(Debug, Default, Clone, serde::Deserialize)]
#[serde(default)]
struct EngineSettings {
    harper: Option<bool>,
    languagetool: Option<bool>,
    languagetool_url: Option<String>,
    vale: Option<bool>,
    proselint: Option<bool>,
    hunspell: Option<bool>,
    spell_language: Option<String>,
}

#[derive(Debug, Default, Clone, serde::Deserialize)]
#[serde(default)]
struct PerformanceSettings {
    high_performance_mode: Option<bool>,
    debounce_ms: Option<u64>,
    max_file_size: Option<usize>,
}

/// Put `given` in `slot`, if the client gave one.
fn set<T>(slot: &mut T, given: Option<T>) {
    if let Some(value) = given {
        *slot = value;
    }
}

/// The files the client is asked to report changes to. The word lists a config names are
/// looked at with every check.
const WATCHED: &[&str] = &[
    "**/.languagecheck.{yaml,yml,json}",
    "**/.languagecheck/dictionary*.txt",
    "**/.langcheck/schemas/*",
];

// ── Document store ──────────────────────────────────────────────────────────

/// A document as it was sent last.
#[derive(Debug, Clone)]
struct Document {
    text: String,
    language: String,
    /// Which edit it is of, of all there were: a check that waited runs only when no
    /// later one came.
    edit: u64,
}

/// The open documents by their URI.
type DocumentStore = DashMap<String, Document>;

// ── Backend ─────────────────────────────────────────────────────────────────

/// What the state was made from, for making it anew.
#[derive(Default)]
struct Session {
    root: Option<PathBuf>,
    trusted: bool,
    /// The client's settings, which go on top of the config.
    settings: LangCheckSettings,
    /// The config, the word lists and the schemas as they were read last, see
    /// [`crate::file_stamp::of_workspace`].
    files: u64,
}

/// A clone is the same server: what it holds is shared.
#[derive(Clone)]
pub struct Backend {
    client: Client,
    orchestrator: Arc<Mutex<Orchestrator>>,
    /// The config, dictionary, ignores, morphology, names, schemas and root,
    /// as one value (see [`crate::workspace_state`]).
    state: Arc<SharedState>,
    documents: Arc<DocumentStore>,
    edits: Arc<AtomicU64>,
    session: Arc<Mutex<Session>>,
    /// Whether the client can be asked to report changes to files.
    watches_files: Arc<AtomicBool>,
    /// A warning held from `initialize` until `initialized`, when the client
    /// is ready to show it.
    pending_warning: Arc<Mutex<Option<String>>>,
}

/// Whether the client said the workspace is trusted, through
/// `initializationOptions.trustWorkspace`. Anything else, including no
/// options at all, means it is not.
fn trusts_workspace(options: Option<&serde_json::Value>) -> bool {
    options
        .and_then(|o| o.get("trustWorkspace"))
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false)
}

/// The workspace's config, with the keys that run or load code dropped
/// unless the workspace is trusted, and a warning naming what was dropped.
///
/// An LSP client such as Neovim starts the server for any file it opens,
/// cloned repositories included, and has no workspace-trust gate of its own
/// in front of the server, so the gate is here.
fn workspace_config(root: &Path, trusted: bool) -> (Config, Option<String>) {
    let mut config = Config::load_or_warn(root);
    if trusted {
        return (config, None);
    }
    let dropped = config.drop_code();
    let warning = (!dropped.is_empty()).then(|| {
        format!(
            "lang-check ignored {} in the config of {}: it runs code, and this workspace is \
             not trusted. Pass initializationOptions.trustWorkspace = true for it to allow it.",
            dropped.join(" and "),
            root.display()
        )
    });
    (config, warning)
}

impl Backend {
    fn new(client: Client) -> Self {
        Self {
            client,
            orchestrator: Arc::new(Mutex::new(Orchestrator::new(Config::default()))),
            state: Arc::default(),
            documents: Arc::default(),
            edits: Arc::default(),
            session: Arc::default(),
            watches_files: Arc::default(),
            pending_warning: Arc::default(),
        }
    }

    /// Make the state from the files of the workspace and the client's settings, after
    /// `change` to what is known of them.
    ///
    /// Always from both: applied on top of what the last settings left, a word list taken
    /// out of them would stay.
    async fn load(&self, change: impl FnOnce(&mut Session) + Send) {
        let mut session = self.session.lock().await;
        change(&mut session);
        if let Some(root) = &session.root {
            self.init_workspace(root, session.trusted).await;
        } else {
            let writing = self.state.writer().await;
            let mut next = (*writing.current()).clone();
            next.config = Arc::new(Config::default());
            writing.publish(next);
        }
        self.apply_settings(&session.settings).await;
        session.files = self.workspace_files(&session);
        drop(session);
    }

    fn workspace_files(&self, session: &Session) -> u64 {
        session.root.as_deref().map_or(0, |root| {
            crate::file_stamp::of_workspace(root, &self.state.snapshot().config)
        })
    }

    /// Read the config, the word lists and the schemas again if one has changed, and say
    /// whether so. Not every client reports changes to files, so it is looked for at every
    /// check too.
    async fn follow_workspace_files(&self) -> bool {
        let changed = {
            let session = self.session.lock().await;
            session.files != self.workspace_files(&session)
        };
        if changed {
            info!("LSP: the workspace's config or word lists changed, reading them again");
            self.load(|_| {}).await;
        }
        changed
    }

    /// Check a document that was opened, edited or saved, and every open one if what they
    /// are checked against has changed.
    async fn check_document(&self, uri: &Url, text: &str, lang_id: &str) {
        if self.follow_workspace_files().await {
            self.rediagnose_all().await;
        } else {
            self.diagnose(uri, text, lang_id).await;
        }
    }

    /// Initialise all state from the workspace root (config, dictionary, …).
    async fn init_workspace(&self, root: &Path, trusted: bool) {
        // Built off to the side and published whole: a document diagnosed
        // meanwhile sees the previous state, all of it. A part that fails to
        // load keeps its previous value.
        let writing = self.state.writer().await;
        let mut next = (*writing.current()).clone();
        let (config, warning) = workspace_config(root, trusted);
        let (ignores, problem) = IgnoreStore::load_or_explain(root);
        next.ignores = Arc::new(ignores);
        let warnings: Vec<String> = warning.into_iter().chain(problem).collect();
        if !warnings.is_empty() {
            let warning = warnings.join("\n");
            warn!("{warning}");
            *self.pending_warning.lock().await = Some(warning);
        }

        if let Some(dictionary) = load_dictionary(root, &config) {
            next.dictionary = Arc::new(dictionary);
        }
        next.morphology = config.affix_analyzer().map(Arc::new);
        next.names = config.name_filter(&NameConfig::default()).map(Arc::new);
        info!(enabled = next.names.is_some(), "LSP: name detection");
        match SchemaRegistry::from_workspace(root) {
            Ok(schemas) => next.schemas = Arc::new(schemas),
            Err(e) => warn!("Could not load the SLS schemas: {e}"),
        }
        next.root = Some(root.to_path_buf());

        self.orchestrator.lock().await.update_config(config.clone());
        next.config = Arc::new(config);
        writing.publish(next);
    }

    /// Say `problem` in the log and to the person at the editor.
    async fn warn_client(&self, problem: String) {
        warn!("{problem}");
        self.client
            .show_message(MessageType::WARNING, problem)
            .await;
    }

    /// Apply LSP settings on top of the workspace config.
    // `writing` is held to the `publish` at the end on purpose: let go any
    // earlier and another writer could start from the state this one is about
    // to replace, and one of the two changes would be lost. The nursery lint
    // misreads its last use.
    #[allow(clippy::significant_drop_tightening)]
    async fn apply_settings(&self, settings: &LangCheckSettings) {
        let writing = self.state.writer().await;
        let mut next = (*writing.current()).clone();
        let mut config = (*next.config).clone();
        // Taken apart without `..`, so that a setting added to one of these and not
        // applied here does not compile.
        if let Some(given) = settings.engines.clone() {
            let EngineSettings {
                harper,
                languagetool,
                languagetool_url,
                vale,
                proselint,
                hunspell,
                spell_language,
            } = given;
            let engines = &mut config.engines;
            set(&mut engines.harper.enabled, harper);
            set(&mut engines.languagetool.enabled, languagetool);
            set(&mut engines.languagetool.url, languagetool_url);
            set(&mut engines.vale.enabled, vale);
            set(&mut engines.proselint.enabled, proselint);
            set(&mut engines.hunspell.enabled, hunspell);
            set(&mut engines.spell_language, spell_language);
        }
        if let Some(given) = settings.names.clone() {
            let NameSettings {
                enabled,
                aggressiveness,
            } = given;
            let names = &mut config.names;
            names.enabled = enabled.or(names.enabled);
            names.aggressiveness = aggressiveness.or(names.aggressiveness);
        }
        if let Some(given) = settings.performance.clone() {
            let PerformanceSettings {
                high_performance_mode,
                debounce_ms,
                max_file_size,
            } = given;
            let performance = &mut config.performance;
            set(
                &mut performance.high_performance_mode,
                high_performance_mode,
            );
            set(&mut performance.debounce_ms, debounce_ms);
            set(&mut performance.max_file_size, max_file_size);
        }
        if let Some(ref dicts) = settings.dictionaries {
            // Added to the workspace's own, as the VS Code extension's are: either side may
            // switch lists off, and neither drops the other's.
            config.dictionaries.bundled &= dicts.bundled.unwrap_or(true);
            let own = &mut config.dictionaries;
            own.disabled
                .extend(dicts.disabled.iter().flatten().cloned());
            own.paths.extend(dicts.paths.iter().flatten().cloned());
        }
        next.morphology = config.affix_analyzer().map(Arc::new);
        next.names = config.name_filter(&NameConfig::default()).map(Arc::new);
        // The wordlists loaded, and the forms accepted for them, are the language's.
        let respelled = config.engines.spell_language != next.config.engines.spell_language;
        if (settings.dictionaries.is_some() || respelled)
            && let Some(root) = next.root.clone()
            && let Some(dictionary) = load_dictionary(&root, &config)
        {
            next.dictionary = Arc::new(dictionary);
        }
        self.orchestrator.lock().await.update_config(config.clone());
        next.config = Arc::new(config);
        writing.publish(next);
        info!("LSP: config updated via didChangeConfiguration");
    }

    /// Adds `word` where `dictionaries.add_to` says, or says why not.
    async fn add_dictionary_word(&self, word: &str) -> std::result::Result<(), AddError> {
        let writing = self.state.writer().await;
        let mut next = (*writing.current()).clone();
        let add_to = &next.config.dictionaries.add_to;
        if *add_to == AddTarget::Named(AddTargetName::Site) {
            // Only the site's own page can write there, and an editor has none.
            return Err(AddError::Refused(
                "Words are added to the site's dictionary (dictionaries.add_to: site), which works only in the browser extension.",
            ));
        }
        let added = Arc::make_mut(&mut next.dictionary).add_as_configured(
            word,
            add_to,
            next.root.as_deref(),
        );
        if !matches!(added, Err(AddError::Refused(_))) {
            writing.publish(next);
        }
        drop(writing);
        added.map(|_| ())
    }

    /// Re-diagnose all currently open documents.
    async fn rediagnose_all(&self) {
        let entries: Vec<(String, Document)> = self
            .documents
            .iter()
            .map(|r| (r.key().clone(), r.value().clone()))
            .collect();
        for (uri_str, Document { text, language, .. }) in entries {
            if let Ok(uri) = Url::parse(&uri_str) {
                self.diagnose(&uri, &text, &language).await;
            }
        }
    }

    /// Keep `text` as what `uri` holds now.
    fn hold(&self, uri: &Url, text: String, language: String) -> Document {
        let edit = self.edits.fetch_add(1, Ordering::Relaxed);
        let document = Document {
            text,
            language,
            edit,
        };
        self.documents.insert(uri.to_string(), document.clone());
        document
    }

    /// Check `document` once `performance.debounce_ms` have passed without another edit.
    ///
    /// Not waited for: the messages of the client are handled a few at a time, and one
    /// that slept would keep the others.
    async fn check_when_typing_pauses(&self, uri: Url, document: Document) {
        let pause = self.state.snapshot().config.performance.debounce_ms;
        if pause == 0 {
            self.check_document(&uri, &document.text, &document.language)
                .await;
            return;
        }
        let server = self.clone();
        tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(pause)).await;
            let latest = server.documents.get(uri.as_str()).map(|held| held.edit);
            if latest == Some(document.edit) {
                server
                    .check_document(&uri, &document.text, &document.language)
                    .await;
            }
        });
    }

    /// Run diagnostics on a document and publish them.
    async fn diagnose(&self, uri: &Url, text: &str, lang_id: &str) {
        // One state for the whole document: extraction and filters describe
        // the same config.
        let state = self.state.snapshot();
        let path = uri.to_file_path().ok();
        let canonical =
            crate::languages::document_language(lang_id, path.as_deref(), &state.config);
        if path.as_deref().is_some_and(|path| !state.selects(path)) {
            // Said, not left out: the config may have excluded it since.
            self.client
                .publish_diagnostics(uri.clone(), Vec::new(), None)
                .await;
            return;
        }

        let directives = InlineDirectives::parse(text);
        if let Some(mut said) = crate::orchestrator::too_large(&state.config, text) {
            retain_visible(&mut said, text, &state.suppression(&directives));
            let said = said.iter().map(|d| to_lsp_diagnostic(text, d)).collect();
            self.client
                .publish_diagnostics(uri.clone(), said, None)
                .await;
            return;
        }

        let extraction = prose::extract_with_fallback(
            text,
            canonical,
            path.as_deref(),
            Some(&state.schemas),
            &state.extract_options(),
        );

        let ranges = match extraction {
            Ok(r) => r,
            Err(e) => {
                warn!(uri = %uri, "Extraction error: {e}");
                return;
            }
        };

        let mut bad_directives = crate::orchestrator::bad_directives(&state.config, text);
        let none = InlineDirectives::default();
        retain_visible(&mut bad_directives, text, &state.suppression(&none));
        let mut all_diagnostics: Vec<Diagnostic> = bad_directives
            .iter()
            .map(|d| to_lsp_diagnostic(text, d))
            .collect();

        let batch = {
            let mut orch = self.orchestrator.lock().await;
            let units =
                crate::prose::range_units(&ranges, text, &orch.get_config().engines.spell_language);
            orch.check_units_in(
                &units,
                &crate::orchestrator::CheckContext::for_path(path.as_deref()),
            )
            .await
        };

        let batch = batch.unwrap_or_else(|e| {
            warn!(uri = %uri, "Check error: {e}");
            Vec::new()
        });
        let mut found = Vec::new();
        for (range, mut diags) in ranges.iter().zip(batch) {
            range.adopt_diagnostics(text, canonical, &mut diags);
            found.extend(diags);
        }
        let ignores = self
            .state
            .ignores_for(uri.as_str(), text, &found, &(0..text.len()))
            .await;
        let context = state.suppression(&directives).with_ignore(&ignores);
        retain_visible(&mut found, text, &context);
        all_diagnostics.extend(found.iter().map(|d| to_lsp_diagnostic(text, d)));

        self.client
            .publish_diagnostics(uri.clone(), all_diagnostics, None)
            .await;
    }
}

/// What `langCheck.ignoreDiagnostic` is asked about: a finding as it was published.
#[derive(serde::Deserialize)]
struct FindingToIgnore {
    uri: Url,
    message: String,
    range: Range,
}

impl Backend {
    async fn ignore(&self, finding: &FindingToIgnore) {
        let Some(text) = self
            .documents
            .get(finding.uri.as_str())
            .map(|document| document.text.clone())
        else {
            return;
        };
        let Range { start, end } = finding.range;
        if let (Some(start), Some(end)) =
            (position_to_byte(&text, start), position_to_byte(&text, end))
        {
            let fingerprint = DiagnosticFingerprint::new(&finding.message, &text, start, end);
            let problem = self
                .state
                .update(|next| Arc::make_mut(&mut next.ignores).ignore(&fingerprint))
                .await;
            if let Some(problem) = problem {
                self.warn_client(problem).await;
            }
        }
    }
}

// ── LanguageServer impl ─────────────────────────────────────────────────────

#[tower_lsp::async_trait]
impl LanguageServer for Backend {
    async fn initialize(&self, params: InitializeParams) -> Result<InitializeResult> {
        let trusted = trusts_workspace(params.initialization_options.as_ref());
        // `rootUri` is deprecated, and a client may send its folders alone.
        #[allow(deprecated)]
        let root = params.root_uri.or_else(|| {
            let folders = params.workspace_folders?;
            Some(folders.into_iter().next()?.uri)
        });
        let watches = params
            .capabilities
            .workspace
            .and_then(|workspace| workspace.did_change_watched_files)
            .and_then(|files| files.dynamic_registration)
            .unwrap_or(false);
        self.watches_files.store(watches, Ordering::Relaxed);
        if let Some(path) = root.and_then(|uri| uri.to_file_path().ok()) {
            self.load(|session| {
                session.root = Some(path);
                session.trusted = trusted;
            })
            .await;
        }

        Ok(InitializeResult {
            capabilities: ServerCapabilities {
                text_document_sync: Some(TextDocumentSyncCapability::Kind(
                    TextDocumentSyncKind::FULL,
                )),
                code_action_provider: Some(CodeActionProviderCapability::Simple(true)),
                execute_command_provider: Some(ExecuteCommandOptions {
                    commands: vec![
                        "langCheck.addDictionaryWord".into(),
                        "langCheck.ignoreDiagnostic".into(),
                    ],
                    ..Default::default()
                }),
                ..Default::default()
            },
            server_info: Some(ServerInfo {
                name: "language-check-server".into(),
                version: Some(env!("CARGO_PKG_VERSION").into()),
            }),
        })
    }

    async fn initialized(&self, _: InitializedParams) {
        info!("LSP client initialized");
        if self.watches_files.load(Ordering::Relaxed) {
            let watchers: Vec<_> = WATCHED
                .iter()
                .map(|glob| serde_json::json!({ "globPattern": glob }))
                .collect();
            let registration = Registration {
                id: "lang-check-files".into(),
                method: "workspace/didChangeWatchedFiles".into(),
                register_options: Some(serde_json::json!({ "watchers": watchers })),
            };
            if let Err(e) = self.client.register_capability(vec![registration]).await {
                debug!("The client does not report changes to files: {e}");
            }
        }
        let warning = self.pending_warning.lock().await.take();
        if let Some(warning) = warning {
            self.client
                .show_message(MessageType::WARNING, warning)
                .await;
        }
    }

    async fn shutdown(&self) -> Result<()> {
        Ok(())
    }

    async fn did_open(&self, params: DidOpenTextDocumentParams) {
        let TextDocumentItem {
            uri,
            text,
            language_id,
            ..
        } = params.text_document;
        let document = self.hold(&uri, text, language_id);
        self.check_document(&uri, &document.text, &document.language)
            .await;
    }

    async fn did_change(&self, params: DidChangeTextDocumentParams) {
        let uri = params.text_document.uri;
        if let Some(change) = params.content_changes.into_iter().last() {
            // The client named the language at open; a guess from the
            // extension is only for a change to a document never opened.
            let language = self
                .documents
                .get(uri.as_str())
                .map_or_else(|| guess_lang_id(&uri), |held| held.language.clone());
            let document = self.hold(&uri, change.text, language);
            self.check_when_typing_pauses(uri, document).await;
        }
    }

    async fn did_save(&self, params: DidSaveTextDocumentParams) {
        let uri = params.text_document.uri;
        let held = self.documents.get(uri.as_str()).map(|r| r.value().clone());
        if let Some(document) = held {
            // Held anew, so that a check still waiting for a pause does not follow.
            let document = self.hold(&uri, document.text, document.language);
            self.check_document(&uri, &document.text, &document.language)
                .await;
        }
    }

    async fn did_close(&self, params: DidCloseTextDocumentParams) {
        self.documents.remove(&params.text_document.uri.to_string());
    }

    async fn did_change_configuration(&self, params: DidChangeConfigurationParams) {
        let (settings, unknown) = match read_settings(&params.settings) {
            Ok(read) => read,
            Err(problem) => {
                self.warn_client(format!(
                    "The settings could not be read, so the previous ones stay in use. {problem}"
                ))
                .await;
                return;
            }
        };
        if !unknown.is_empty() {
            self.warn_client(format!(
                "These settings are not known and do nothing: {}",
                unknown.join(", ")
            ))
            .await;
        }
        self.load(|session| session.settings = settings).await;
        self.rediagnose_all().await;
    }

    async fn did_change_watched_files(&self, _: DidChangeWatchedFilesParams) {
        if self.follow_workspace_files().await {
            self.rediagnose_all().await;
        }
    }

    async fn code_action(&self, params: CodeActionParams) -> Result<Option<CodeActionResponse>> {
        let uri = &params.text_document.uri;
        let mut actions: Vec<CodeActionOrCommand> = Vec::new();

        for diag in &params.context.diagnostics {
            if diag.source.as_deref() != Some("language-check") {
                continue;
            }

            let Some(data) = &diag.data else { continue };
            let Some(obj) = data.as_object() else {
                continue;
            };

            // Apply suggestion actions
            if let Some(suggestions) = obj.get("suggestions").and_then(|v| v.as_array()) {
                for s in suggestions {
                    if let Some(suggestion) = s.as_str() {
                        let inserted = inserted_text(suggestion);
                        let edit = TextEdit {
                            range: inserted.map_or(diag.range, |_| Range {
                                start: diag.range.end,
                                end: diag.range.end,
                            }),
                            new_text: inserted.unwrap_or(suggestion).to_string(),
                        };
                        let mut changes = HashMap::new();
                        changes.insert(uri.clone(), vec![edit]);
                        actions.push(CodeActionOrCommand::CodeAction(CodeAction {
                            title: inserted.map_or_else(
                                || format!("Replace with \"{suggestion}\""),
                                |_| suggestion.to_string(),
                            ),
                            kind: Some(CodeActionKind::QUICKFIX),
                            diagnostics: Some(vec![diag.clone()]),
                            edit: Some(WorkspaceEdit {
                                changes: Some(changes),
                                ..Default::default()
                            }),
                            ..Default::default()
                        }));
                    }
                }
            }

            // Add to dictionary, for whatever the core sorted under spelling.
            // The native id does not say: engines name their spelling rules
            // `harper.Spelling`, `GERMAN_SPELLER_RULE` or `HUNSPELL_RULE`.
            if obj
                .get("unified_id")
                .and_then(|v| v.as_str())
                .is_some_and(is_spelling_category)
                && let Some(doc) = self.documents.get(&uri.to_string())
            {
                let word = extract_word_at_range(&doc.text, diag.range).unwrap_or_default();
                if !word.is_empty() {
                    actions.push(CodeActionOrCommand::CodeAction(CodeAction {
                        title: format!("Add \"{word}\" to dictionary"),
                        kind: Some(CodeActionKind::QUICKFIX),
                        diagnostics: Some(vec![diag.clone()]),
                        command: Some(Command {
                            title: "Add to dictionary".into(),
                            command: "langCheck.addDictionaryWord".into(),
                            arguments: Some(vec![serde_json::json!(word)]),
                        }),
                        ..Default::default()
                    }));
                }
            }

            actions.push(CodeActionOrCommand::CodeAction(CodeAction {
                title: "Ignore this issue".into(),
                kind: Some(CodeActionKind::QUICKFIX),
                diagnostics: Some(vec![diag.clone()]),
                command: Some(Command {
                    title: "Ignore this issue".into(),
                    command: "langCheck.ignoreDiagnostic".into(),
                    arguments: Some(vec![serde_json::json!({
                        "uri": uri, "message": diag.message, "range": diag.range,
                    })]),
                }),
                ..Default::default()
            }));
        }

        if actions.is_empty() {
            Ok(None)
        } else {
            Ok(Some(actions))
        }
    }

    async fn execute_command(
        &self,
        params: ExecuteCommandParams,
    ) -> Result<Option<serde_json::Value>> {
        match params.command.as_str() {
            "langCheck.addDictionaryWord" => {
                if let Some(word_val) = params.arguments.first()
                    && let Some(word) = word_val.as_str()
                {
                    debug!(word, "Adding to dictionary");
                    if let Err(e) = self.add_dictionary_word(word).await {
                        warn!(word, "Word not added: {e}");
                        self.client
                            .show_message(MessageType::WARNING, e.to_string())
                            .await;
                    }
                    self.rediagnose_all().await;
                }
            }
            "langCheck.ignoreDiagnostic" => {
                let asked = params
                    .arguments
                    .into_iter()
                    .next()
                    .map(serde_json::from_value);
                if let Some(Ok(asked)) = asked {
                    self.ignore(&asked).await;
                    self.rediagnose_all().await;
                } else {
                    warn!("langCheck.ignoreDiagnostic without a finding to ignore");
                }
            }
            _ => {}
        }
        Ok(None)
    }
}

// ── Helpers ─────────────────────────────────────────────────────────────────

/// The dictionary `config` describes for the workspace at `root`, or `None`
/// (logged) when the workspace's own word list cannot be read.
///
/// Shared by workspace init and `didChangeConfiguration` so a toggled set
/// takes effect without an editor restart, and so the two paths cannot drift.
fn load_dictionary(root: &Path, config: &Config) -> Option<Dictionary> {
    match Dictionary::for_workspace(root, config, &config.dictionaries) {
        Ok((dictionary, problems)) => {
            for problem in problems {
                warn!("{problem}");
            }
            Some(dictionary)
        }
        Err(e) => {
            warn!("Could not load dictionary: {e}");
            None
        }
    }
}

/// Convert an internal Diagnostic to an LSP Diagnostic.
fn to_lsp_diagnostic(text: &str, d: &checker::Diagnostic) -> Diagnostic {
    let range = byte_range_to_lsp(text, d.start_byte as usize, d.end_byte as usize);
    let severity = match d.severity {
        3 => Some(DiagnosticSeverity::ERROR),
        2 => Some(DiagnosticSeverity::WARNING),
        4 => Some(DiagnosticSeverity::HINT),
        // SEVERITY_UNSPECIFIED (0) and SEVERITY_INFORMATION (1)
        _ => Some(DiagnosticSeverity::INFORMATION),
    };

    let data = serde_json::json!({
        "suggestions": d.suggestions,
        "rule_id": d.rule_id,
        "unified_id": d.unified_id,
    });

    Diagnostic {
        range,
        severity,
        source: Some("language-check".into()),
        code: Some(NumberOrString::String(d.unified_id.clone())),
        message: d.message.clone(),
        data: Some(data),
        ..Default::default()
    }
}

/// Convert byte offsets to an LSP Range (line/character).
fn byte_range_to_lsp(text: &str, start: usize, end: usize) -> Range {
    Range {
        start: byte_to_position(text, start),
        end: byte_to_position(text, end),
    }
}

fn byte_to_position(text: &str, byte_offset: usize) -> Position {
    // Offsets come from engines, external ones included; one inside a
    // multi-byte character must not panic the handler.
    let prefix = safe_prefix(text, byte_offset);
    let line = prefix.matches('\n').count() as u32;
    // LSP characters are UTF-16 code units unless another encoding was
    // negotiated, and this server negotiates none.
    let character = prefix[line_start(prefix, prefix.len())..]
        .encode_utf16()
        .count() as u32;
    Position { line, character }
}

/// Guess a language ID from a file URI extension.
fn guess_lang_id(uri: &Url) -> String {
    let path = uri.path();
    let ext = path.rsplit('.').next().unwrap_or("");
    match ext {
        "html" | "htm" | "xhtml" => "html",
        "tex" | "latex" | "ltx" => "latex",
        "typ" => "typst",
        "rst" => "rst",
        "org" => "org",
        "bib" => "bibtex",
        "Rnw" | "rnw" | "Snw" | "snw" => "sweave",
        "tree" => "forester",
        // md, mdx, markdown, and everything else defaults to markdown
        _ => "markdown",
    }
    .to_string()
}

/// Extract the word at a given LSP range from a document.
fn extract_word_at_range(text: &str, range: Range) -> Option<String> {
    let start = position_to_byte(text, range.start)?;
    let end = position_to_byte(text, range.end)?;
    Some(safe_slice(text, start, end).to_string())
}

fn position_to_byte(text: &str, pos: Position) -> Option<usize> {
    let line_start = if pos.line == 0 {
        0
    } else {
        text.match_indices('\n').nth(pos.line as usize - 1)?.0 + 1
    };
    let line = &text[line_start..];
    let line = &line[..line.find('\n').unwrap_or(line.len())];
    // `character` counts UTF-16 code units; past the end clamps to the line end.
    let mut units = 0usize;
    for (off, ch) in line.char_indices() {
        if units >= pos.character as usize {
            return Some(line_start + off);
        }
        units += ch.len_utf16();
    }
    Some(line_start + line.len())
}

// ── Entry point ─────────────────────────────────────────────────────────────

/// Run the LSP server on stdin/stdout.
pub async fn run_lsp() {
    let stdin = tokio::io::stdin();
    let stdout = tokio::io::stdout();

    let (service, socket) = LspService::new(Backend::new);
    Server::new(stdin, stdout, socket).serve(service).await;
}

#[cfg(test)]
mod tests {
    use super::*;
    use tower_lsp::lsp_types::{
        TextDocumentContentChangeEvent, TextDocumentItem, VersionedTextDocumentIdentifier,
    };

    const CODE_CONFIG: &str = "engines:\n  external:\n    - name: x\n      command: /bin/sh\n      extensions: [md]\n  wasm_plugins:\n    - name: p\n      path: p.wasm\n";

    #[test]
    fn only_an_explicit_true_trusts_the_workspace() {
        assert!(trusts_workspace(Some(
            &serde_json::json!({"trustWorkspace": true})
        )));
        assert!(!trusts_workspace(Some(
            &serde_json::json!({"trustWorkspace": false})
        )));
        assert!(!trusts_workspace(Some(
            &serde_json::json!({"trustWorkspace": "yes"})
        )));
        assert!(!trusts_workspace(Some(&serde_json::json!({}))));
        assert!(!trusts_workspace(None));
    }

    #[test]
    fn an_untrusted_workspace_config_runs_no_code() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(".languagecheck.yaml"), CODE_CONFIG).unwrap();
        let (config, warning) = workspace_config(dir.path(), false);
        assert_eq!(config.engines.external.len(), 0);
        assert_eq!(config.engines.wasm_plugins.len(), 0);
        let warning = warning.unwrap();
        assert!(
            warning.contains("engines.external and engines.wasm_plugins"),
            "{warning}"
        );
    }

    #[test]
    fn a_trusted_workspace_config_keeps_its_engines() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(".languagecheck.yaml"), CODE_CONFIG).unwrap();
        let (config, warning) = workspace_config(dir.path(), true);
        assert_eq!(config.engines.external.len(), 1);
        assert_eq!(config.engines.wasm_plugins.len(), 1);
        assert_eq!(warning, None);
    }

    #[test]
    fn a_workspace_without_code_gets_no_warning() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join(".languagecheck.yaml"),
            "engines:\n  harper:\n    enabled: true\n",
        )
        .unwrap();
        assert_eq!(workspace_config(dir.path(), false).1, None);
    }

    fn pos(line: u32, character: u32) -> Position {
        Position { line, character }
    }

    #[test]
    fn byte_to_position_snaps_an_offset_inside_a_character() {
        // Byte 1 is the continuation byte of `é`.
        assert_eq!(byte_to_position("é", 1), pos(0, 0));
    }

    #[test]
    fn positions_count_utf16_code_units() {
        // `😀` is four bytes, one char, and two UTF-16 code units.
        let text = "a😀b\n😀c";
        let b = text.find('b').unwrap();
        let c = text.find('c').unwrap();
        assert_eq!(byte_to_position(text, b), pos(0, 3));
        assert_eq!(byte_to_position(text, c), pos(1, 2));
        assert_eq!(position_to_byte(text, pos(0, 3)), Some(b));
        assert_eq!(position_to_byte(text, pos(1, 2)), Some(c));
    }

    #[test]
    fn position_to_byte_clamps_to_the_line_and_rejects_missing_lines() {
        let text = "ab\ncd";
        assert_eq!(position_to_byte(text, pos(0, 99)), Some(2));
        assert_eq!(position_to_byte(text, pos(1, 99)), Some(5));
        assert_eq!(position_to_byte(text, pos(2, 0)), None);
    }

    #[tokio::test]
    async fn did_change_keeps_the_language_id_the_document_was_opened_with() {
        let (service, _socket) = LspService::new(Backend::new);
        let backend = service.inner();
        // An extension the guess knows nothing about, and would call markdown.
        let uri = Url::parse("file:///notes/a.txt").unwrap();
        backend
            .did_open(DidOpenTextDocumentParams {
                text_document: TextDocumentItem::new(
                    uri.clone(),
                    "rst".into(),
                    1,
                    "Title\n=====\n".into(),
                ),
            })
            .await;
        backend
            .did_change(DidChangeTextDocumentParams {
                text_document: VersionedTextDocumentIdentifier::new(uri.clone(), 2),
                content_changes: vec![TextDocumentContentChangeEvent {
                    range: None,
                    range_length: None,
                    text: "Other\n=====\n".into(),
                }],
            })
            .await;
        assert_eq!(backend.documents.get(uri.as_str()).unwrap().language, "rst");
    }

    /// The titles offered on `word`, found by `rule_id` and sorted into `unified_id`.
    async fn titles_for(word: &str, rule_id: &str, unified_id: &str) -> Vec<String> {
        let (service, _socket) = LspService::new(Backend::new);
        let backend = service.inner();
        let uri = Url::parse("file:///notes/a.md").unwrap();
        backend.hold(&uri, word.to_string(), "markdown".to_string());
        let found = to_lsp_diagnostic(
            word,
            &checker::Diagnostic {
                end_byte: word.len() as u32,
                rule_id: rule_id.to_string(),
                unified_id: unified_id.to_string(),
                ..Default::default()
            },
        );
        let params = serde_json::from_value(serde_json::json!({
            "textDocument": { "uri": uri },
            "range": found.range,
            "context": { "diagnostics": [found] },
        }))
        .unwrap();
        let actions = backend.code_action(params).await.unwrap();
        actions
            .unwrap_or_default()
            .into_iter()
            .map(|action| match action {
                CodeActionOrCommand::CodeAction(action) => action.title,
                CodeActionOrCommand::Command(command) => command.title,
            })
            .collect()
    }

    #[tokio::test]
    async fn every_engines_misspelling_can_go_in_the_dictionary() {
        for rule_id in [
            "harper.Spelling",
            "hunspell.spelling",
            "languagetool.MORFOLOGIK_RULE_EN_US",
            "languagetool.GERMAN_SPELLER_RULE",
            "languagetool.FR_SPELLING_RULE",
            "languagetool.HUNSPELL_RULE",
        ] {
            assert_eq!(
                titles_for("Größenwahnn", rule_id, "spelling.typo").await,
                ["Add \"Größenwahnn\" to dictionary", "Ignore this issue"],
                "{rule_id}"
            );
        }
    }

    #[tokio::test]
    async fn a_grammar_finding_cannot_go_in_the_dictionary() {
        assert_eq!(
            titles_for(
                "und und",
                "languagetool.GERMAN_WORD_REPEAT_RULE",
                "style.unknown"
            )
            .await,
            ["Ignore this issue"]
        );
    }
}
