#![warn(clippy::pedantic, clippy::nursery)]
#![allow(
    clippy::missing_errors_doc,
    clippy::missing_panics_doc,
    clippy::cast_possible_truncation,
    clippy::significant_drop_tightening,
    clippy::too_many_lines
)]

use anyhow::Result;
use bytes::{Buf, BytesMut};
use checker::{
    CheckResponse, ConfigIssue, ErrorResponse, ExtractionExclusion, ExtractionInfo,
    ExtractionProseRange, InitializeResponse, ListConfigFilesResponse, MetadataResponse,
    ProbeConfigResponse, Request, Response, ServerIdentity, SkippedFile, response,
};
use config::{Config, NameConfig};
use hashing::{DiagnosticFingerprint, IgnoreStore};
use insights::ProseInsights;
use lang_check::dictionary::{AddError, Added, Dictionary};
use lang_check::morphology::AffixAnalyzer;
use lang_check::names::NameFilter;
use lang_check::path_filter::{OwnExcludes, PathFilter};
use lang_check::selection::RejectedBy;
use lang_check::sls::SchemaRegistry;
use lang_check::suppression::{InlineDirectives, retain_visible};
use lang_check::word_list_problem::WordListProblem;
use lang_check::workspace_state::SharedState;
use lang_check::{checker, config, hashing, insights, orchestrator, prose, workspace};
use orchestrator::Orchestrator;
use prost::Message;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tokio::fs;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::{Mutex, Notify};
use tokio::task::JoinSet;
use tracing::{debug, error, info, warn};
use workspace::{IndexOwner, IndexUnavailable, WorkspaceIndex};

// Requests are handled in concurrent tasks. What they read about the
// workspace -- config, dictionary, ignores, morphology, names, schemas, root
// -- is one snapshot (`lang_check::workspace_state`), so there is no lock
// order to keep among those. The three mutexes left are each held alone:
// the workspace index, the extraction memo, and the orchestrator (held
// across the engines). Do not take one while holding another.

/// Shared handles a background indexing task needs.
///
/// Bundled rather than passed positionally so adding a source doesn't keep widening the
/// call signature.
#[derive(Clone)]
struct IndexingContext {
    /// `None` where background work must not run the configured engines (see
    /// [`runs_in_background`]): a file is then read for its insights only.
    orchestrator: Option<Arc<Mutex<Orchestrator>>>,
    state: Arc<SharedState>,
    workspace_index: Arc<Mutex<Option<WorkspaceIndex>>>,
}

/// Whether indexing may ask the engines of `config`.
///
/// Not `LanguageTool`: a workspace's worth of requests would fill its queue and keep
/// the document on screen waiting. Nor the other engines without it, since what is
/// stored is served as the answer of all of them.
const fn runs_in_background(config: &Config) -> bool {
    !config.engines.languagetool.enabled
}

/// Whether no engine failed when it was last asked.
///
/// An answer produced while one was failing is incomplete. Stored, it would be served
/// for as long as the document and config stay the same, and the engine not asked again.
fn answered_by_all(orchestrator: &Orchestrator) -> bool {
    orchestrator
        .engine_health_report()
        .iter()
        .all(|health| health.consecutive_failures == 0)
}

/// Files read and checked at once by background indexing.
const INDEXING_CONCURRENCY: usize = 4;

fn log_indexing_outcome(outcome: Option<std::result::Result<Result<()>, tokio::task::JoinError>>) {
    match outcome {
        Some(Ok(Err(e))) => warn!("Could not index a file: {e:#}"),
        Some(Err(e)) => warn!("Error joining indexing task: {e}"),
        Some(Ok(Ok(()))) | None => {}
    }
}

async fn process_file_for_indexing(
    file_path: PathBuf,
    ctx: IndexingContext,
    lang_id: String,
) -> Result<()> {
    let IndexingContext {
        orchestrator,
        state,
        workspace_index: workspace_index_arc,
    } = ctx;
    if !file_path.is_file() {
        return Ok(());
    }
    // One state for the whole file: its extraction, filters and fingerprint
    // all describe the same config.
    let state = state.snapshot();

    let text = fs::read_to_string(&file_path).await?;
    if lang_check::orchestrator::too_large(&state.config, &text).is_some() {
        return Ok(());
    }

    // Check if file is unchanged since last indexing (cache hit)
    if let Some(file_path_str) = file_path.to_str()
        && let Some(idx) = &*workspace_index_arc.lock().await
        && idx.is_file_unchanged(file_path_str, &text)
    {
        return Ok(());
    }

    let ranges = prose::extract_with_fallback(
        &text,
        &lang_id,
        Some(file_path.as_path()),
        Some(&state.schemas),
        &state.extract_options(),
    )?;

    // Uses a dedicated indexing orchestrator — no contention with foreground
    let batch = if let Some(orchestrator) = orchestrator {
        let mut orch = orchestrator.lock().await;
        let units = prose::range_units(&ranges, &text, &orch.get_config().engines.spell_language);
        let batch = orch
            .check_units_in(
                &units,
                &lang_check::orchestrator::CheckContext::for_path(Some(file_path.as_path())),
            )
            .await;
        // Half an answer is not stored: it would be served as the whole one.
        let healthy = answered_by_all(&orch);
        drop(orch);
        batch
            .inspect_err(|e| warn!(file = %file_path.display(), "Indexing batch failed: {e}"))
            .ok()
            .filter(|_| healthy)
    } else {
        None
    };

    // Stored as the engines said it, not as it would be shown: a check
    // answered from the store filters it then, against the dictionary and
    // ignores of that moment.
    let mut found = batch.is_some().then(Vec::new);
    for (range, mut diagnostics) in ranges.iter().zip(batch.unwrap_or_default()) {
        range.adopt_diagnostics(&text, &lang_id, &mut diagnostics);
        found.get_or_insert_default().extend(diagnostics);

        tokio::task::yield_now().await;
    }

    if let Some(idx) = &*workspace_index_arc.lock().await
        && let Some(file_path_str) = file_path.to_str()
    {
        let insights = ProseInsights::analyze_ranges(&text, &ranges);
        if let Some(found) = found {
            idx.store_check(file_path_str, state.fingerprint(&text, &lang_id), &found)
                .unwrap_or_else(|e| {
                    warn!(file = file_path_str, "Error updating diagnostics: {e}");
                });
        }
        idx.update_insights(file_path_str, &insights)
            .unwrap_or_else(|e| warn!(file = file_path_str, "Error updating insights: {e}"));
        idx.update_file_hash(file_path_str, &text)
            .unwrap_or_else(|e| warn!(file = file_path_str, "Error updating file hash: {e}"));
    }

    Ok(())
}

#[tokio::main]
async fn main() -> Result<()> {
    // Initialize structured logging.  In debug builds default to `debug`;
    // in release builds default to `warn`.  The user can always override
    // via the RUST_LOG env-var (e.g. `RUST_LOG=trace`).
    let default_level = if cfg!(debug_assertions) {
        "debug"
    } else {
        "warn"
    };
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new(default_level)),
        )
        .with_writer(std::io::stderr)
        .with_target(false)
        .init();

    if std::env::args().any(|a| a == "--version" || a == "-V") {
        println!("language-check-server {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }

    // --lsp flag: start the standard LSP JSON-RPC server instead of the
    // custom protobuf protocol.
    if std::env::args().any(|a| a == "--lsp") {
        lang_check::lsp::run_lsp().await;
        return Ok(());
    }

    let stdin = tokio::io::stdin();
    let mut buffer = BytesMut::with_capacity(4096);

    let orchestrator_arc: Arc<Mutex<Orchestrator>> =
        Arc::new(Mutex::new(Orchestrator::new(Config::default())));
    // The config, dictionary, ignores, morphology, names and schemas, as one
    // value: a request reads a snapshot without waiting, and a writer
    // publishes the next one whole (see `lang_check::workspace_state`). The
    // orchestrator and the index keep a mutex each and are never held
    // together with anything else.
    let state = Arc::new(SharedState::default());
    let workspace_index_arc: Arc<Mutex<Option<WorkspaceIndex>>> = Arc::new(Mutex::new(None));
    let last_extraction_arc: Arc<Mutex<prose::memo::LastExtraction>> =
        Arc::new(Mutex::new(prose::memo::LastExtraction::default()));
    let indexing_notify = Arc::new(Notify::new());

    // Background indexing task — uses its own orchestrator to avoid mutex
    // contention with the foreground request handler.
    let indexing_handle = {
        let state = state.clone();
        let workspace_index_arc = workspace_index_arc.clone();
        let indexing_notify = indexing_notify.clone();
        // Read the foreground config to build the indexing orchestrator
        let fg_orchestrator = orchestrator_arc.clone();

        tokio::spawn(async move {
            loop {
                indexing_notify.notified().await; // Wait for notification to start indexing

                // Delay indexing to let initial foreground requests complete first
                tokio::time::sleep(Duration::from_secs(3)).await;

                let workspace_root = {
                    let idx_lock = workspace_index_arc.lock().await;
                    if let Some(idx) = idx_lock.as_ref() {
                        match idx.prune_missing() {
                            Ok(0) => {}
                            Ok(n) => {
                                debug!(files = n, "Pruned index entries for files that are gone");
                            }
                            Err(e) => warn!("Could not prune the workspace index: {e:#}"),
                        }
                    }
                    idx_lock
                        .as_ref()
                        .and_then(|idx| idx.get_root_path().map(Path::to_path_buf))
                };

                if let Some(root) = workspace_root {
                    info!(root = %root.display(), "Starting workspace indexing");

                    let config = fg_orchestrator.lock().await.get_config().clone();
                    let indexing_orchestrator = runs_in_background(&config)
                        .then(|| Arc::new(Mutex::new(Orchestrator::new(config.clone()))));

                    let mut tasks = JoinSet::new();
                    let filter = PathFilter::new(&config, &root);
                    // `include` selects and `exclude` subtracts; the editor
                    // asks the same question below.
                    let files: Vec<PathBuf> =
                        lang_check::selection::files_under(&root, Some(&filter))
                            .filter(|path| filter.checks(path))
                            .collect();
                    let schemas = state.snapshot().schemas.clone();
                    for path in files {
                        let lang_id = if lang_check::languages::has_grammar(&path, &config) {
                            lang_check::languages::detect_language(&path, &config)
                        } else if let Some(schema) = schemas.find_for(&path) {
                            schema.name.clone()
                        } else {
                            continue;
                        };
                        let task_ctx = IndexingContext {
                            orchestrator: indexing_orchestrator.clone(),
                            state: state.clone(),
                            workspace_index: workspace_index_arc.clone(),
                        };
                        // The indexing orchestrator checks one file at a
                        // time regardless; more in flight only holds more
                        // files in memory and more descriptors open.
                        if tasks.len() >= INDEXING_CONCURRENCY {
                            log_indexing_outcome(tasks.join_next().await);
                        }
                        tasks.spawn(process_file_for_indexing(path, task_ctx, lang_id));
                    }

                    while let Some(outcome) = tasks.join_next().await {
                        log_indexing_outcome(Some(outcome));
                    }
                    info!(root = %root.display(), "Finished workspace indexing");
                }
                tokio::time::sleep(Duration::from_mins(10)).await;
            }
        })
    };

    // Wrap stdout in Arc<Mutex> so spawned tasks can write responses concurrently.
    let stdout_arc = Arc::new(Mutex::new(tokio::io::stdout()));

    /// Send a length-prefixed protobuf response to stdout.
    #[allow(clippy::items_after_statements)]
    async fn send_response(
        stdout: &Arc<Mutex<tokio::io::Stdout>>,
        response: Response,
    ) -> Result<()> {
        let mut out_buffer = Vec::new();
        response.encode(&mut out_buffer)?;
        let out_length = out_buffer.len() as u32;
        let mut stdout = stdout.lock().await;
        stdout.write_all(&out_length.to_be_bytes()).await?;
        stdout.write_all(&out_buffer).await?;
        stdout.flush().await?;
        Ok(())
    }

    let mut reader = stdin;

    loop {
        // Read 4-byte length prefix
        if buffer.len() < 4 {
            let mut chunk = [0u8; 4096];
            let n = reader.read(&mut chunk).await?;
            if n == 0 {
                break;
            }
            buffer.extend_from_slice(&chunk[..n]);
        }

        if buffer.len() < 4 {
            continue;
        }

        let mut length_buf = [0u8; 4];
        length_buf.copy_from_slice(&buffer[..4]);
        let length: usize = u32::from_be_bytes(length_buf) as usize;
        // A length past any real request is not one: the stream has lost its
        // framing, and every length after it would be read from the wrong
        // place. Waiting for that many bytes held memory against a request
        // that would never arrive. Exiting is what lets the editor notice and
        // start a fresh core.
        if length > MAX_REQUEST_BYTES {
            error!(
                length,
                "Request longer than any real one; the stream is out of step, exiting"
            );
            anyhow::bail!("request framing lost: a request claimed {length} bytes");
        }

        if buffer.len() < 4 + length {
            let mut chunk = [0u8; 4096];
            let n = reader.read(&mut chunk).await?;
            if n == 0 {
                break;
            }
            buffer.extend_from_slice(&chunk[..n]);
            continue;
        }

        buffer.advance(4);
        let msg_data = buffer.split_to(length);

        let request = match Request::decode(msg_data.clone()) {
            Ok(req) => req,
            Err(e) => {
                error!("Failed to decode request: {e}");
                // Answered under the request's own id when it can still be
                // read, so the editor fails that request now instead of
                // waiting out its timeout for an answer filed under 0.
                let response = Response {
                    id: lang_check::wire::leading_request_id(&msg_data).unwrap_or(0),
                    payload: Some(response::Payload::Error(ErrorResponse {
                        message: format!("Failed to decode request: {e}"),
                        for_page: false,
                    })),
                };
                send_response(&stdout_arc, response).await?;
                continue;
            }
        };

        let request_id = request.id;
        let payload_kind = match &request.payload {
            Some(checker::request::Payload::Initialize(_)) => "Initialize",
            Some(checker::request::Payload::CheckProse(_)) => "CheckProse",
            Some(checker::request::Payload::GetMetadata(_)) => "GetMetadata",
            Some(checker::request::Payload::Ignore(_)) => "Ignore",
            Some(checker::request::Payload::AddDictionaryWord(_)) => "AddDictionaryWord",
            Some(checker::request::Payload::ProbeConfig(_)) => "ProbeConfig",
            Some(checker::request::Payload::ListConfigFiles(_)) => "ListConfigFiles",
            Some(checker::request::Payload::ReadConfig(_)) => "ReadConfig",
            Some(checker::request::Payload::WriteConfig(_)) => "WriteConfig",
            Some(checker::request::Payload::SiteDictionary(_)) => "SiteDictionary",
            Some(checker::request::Payload::WordForms(_)) => "WordForms",
            None => "Empty",
        };
        debug!(id = request_id, kind = payload_kind, "Request received");

        // Clone Arcs for the spawned task
        let orchestrator_arc = orchestrator_arc.clone();
        let state = state.clone();
        let workspace_index_arc = workspace_index_arc.clone();
        let last_extraction_arc = last_extraction_arc.clone();
        let indexing_notify = indexing_notify.clone();
        let stdout_arc_clone = stdout_arc.clone();
        let stdout_for_panic = stdout_arc.clone();

        // Spawn the handler so the main loop can immediately read the next request.
        // Heavy requests (CheckProse with LT) no longer block lightweight ones
        // (AddDictionaryWord, Ignore).
        let handler = tokio::spawn(async move {
            let handler_start = std::time::Instant::now();
            let response_payload = match request.payload {
                Some(checker::request::Payload::Initialize(req)) => {
                    // Held to the end of the arm, index included. Initializes
                    // queue here; the config is read from disk after the
                    // wait, so a queued one applies the newest file.
                    let writing = state.writer().await;
                    // Built off to the side and published whole below: until
                    // then every check reads the previous state, all of it.
                    // A part that fails to load keeps its previous value.
                    let mut next = (*writing.current()).clone();
                    let root_path = std::path::PathBuf::from(&req.workspace_root);
                    next.root = Some(root_path.clone());

                    let config = Config::load_or_warn(&root_path);
                    info!(
                        id = request_id,
                        harper = config.engines.harper.enabled,
                        languagetool = config.engines.languagetool.enabled,
                        vale = config.engines.vale.enabled,
                        proselint = config.engines.proselint.enabled,
                        hunspell = config.engines.hunspell.enabled,
                        "Initialize: engines configured"
                    );

                    // The VS Code globals combine with the workspace config rather than
                    // overriding it. `bundled` defaults to true on both sides, so we
                    // cannot tell "unset" from "explicitly on" and take the restrictive
                    // reading: either side may switch the bundled lists off. The two
                    // lists simply union, so neither source silently drops the other's
                    // entries.
                    let mut dictionaries = config.dictionaries.clone();
                    dictionaries.bundled &= req.dictionaries_bundled.unwrap_or(true);
                    dictionaries
                        .disabled
                        .extend(req.dictionaries_disabled.iter().cloned());
                    dictionaries
                        .paths
                        .extend(req.dictionaries_paths.iter().cloned());

                    // Load persisted ignore store and dictionary from workspace
                    let mut word_list_problems = Vec::new();
                    match Dictionary::for_workspace(&root_path, &config, &dictionaries) {
                        Ok((loaded, problems)) => {
                            for problem in problems {
                                warn!("{problem}");
                                word_list_problems.extend(wire_problem(&problem, &root_path));
                            }
                            info!(
                                words = loaded.len(),
                                site_words = loaded.site_len(),
                                bundled = dictionaries.bundled,
                                disabled = ?dictionaries.disabled,
                                extra_paths = dictionaries.paths.len(),
                                "Dictionary loaded"
                            );
                            next.dictionary = Arc::new(loaded);
                        }
                        Err(e) => {
                            warn!("Could not load dictionary: {e}");
                        }
                    }
                    next.morphology = config
                        .morphology
                        .enabled
                        .then(|| Arc::new(AffixAnalyzer::new(&config.engines.spell_language)));

                    // What the editor sets counts where the workspace config is silent, as
                    // for workspace.index_on_open: an explicit `false` there stands.
                    let editor_names = NameConfig {
                        enabled: req.detect_names,
                        aggressiveness: req.names_aggressiveness.as_deref().and_then(|name| {
                            name.parse().inspect_err(|e| warn!("Initialize: {e}")).ok()
                        }),
                    };
                    next.names = config.names.level(&editor_names).map(|level| {
                        info!(
                            aggressiveness = ?level,
                            language = config.engines.spell_language,
                            "Name detection enabled"
                        );
                        Arc::new(NameFilter::new(level, &config.engines.spell_language))
                    });

                    match IgnoreStore::load(&root_path) {
                        Ok(loaded_store) => next.ignores = Arc::new(loaded_store),
                        Err(e) => warn!("Could not load ignore store: {e}"),
                    }

                    // Each part below is optional to checking, so a part that
                    // does not come up is a warning in the answer and the rest
                    // carries on. A broken schema used to fail Initialize
                    // outright -- skipping the index with it -- and the editor
                    // never read the error.
                    let mut warnings = Vec::new();
                    next.schemas = match SchemaRegistry::from_workspace(&root_path) {
                        Ok(schema_registry) => {
                            info!(count = schema_registry.len(), "Loaded SLS schemas");
                            Arc::new(schema_registry)
                        }
                        Err(e) => {
                            warnings.push(format!(
                                "The SLS schemas could not be loaded, so none are in use: {e}"
                            ));
                            Arc::new(SchemaRegistry::new())
                        }
                    };

                    // The engines keep their own copy of the config, behind
                    // their own lock, because they hold mutable engine state
                    // and cannot be part of a snapshot. They change right
                    // before the state is published. A check that took its
                    // snapshot just before may still reach the engines just
                    // after, and run the new engines over ranges extracted
                    // under the old config; the editor re-checks after a
                    // config change, and that check sees both new.
                    orchestrator_arc.lock().await.update_config(config.clone());
                    next.config = Arc::new(config.clone());
                    writing.publish(next);

                    let db_path = req
                        .db_path
                        .as_deref()
                        .filter(|p| !p.is_empty())
                        .or(config.workspace.db_path.as_deref())
                        .map(PathBuf::from);
                    // Let go of this server's own handle first: a re-initialize
                    // opens the same file again, and the lock would take the
                    // old handle for another server.
                    *workspace_index_arc.lock().await = None;
                    let mut other_server = None;
                    match WorkspaceIndex::open(&root_path, db_path.as_deref()) {
                        Ok(opened) => {
                            if let Some(aside) = opened.set_aside {
                                warnings.push(format!(
                                    "The workspace index could not be read, so it was moved to {} and a new one started.",
                                    aside.display()
                                ));
                            }
                            *workspace_index_arc.lock().await = Some(opened.index);
                            let should_index = config
                                .workspace
                                .index_on_open
                                .or(req.index_on_open)
                                .unwrap_or(false);
                            if should_index {
                                info!("Workspace indexing enabled — starting background index");
                                indexing_notify.notify_one();
                            } else {
                                debug!(
                                    "Workspace indexing disabled (workspace.index_on_open = false)"
                                );
                            }
                        }
                        Err(unavailable) => {
                            warn!("Running without the workspace index: {unavailable}");
                            if let IndexUnavailable::HeldByAnotherServer { owner: Some(owner) } =
                                &unavailable
                            {
                                other_server = Some(server_identity(owner));
                            }
                            warnings.push(format!(
                                "{}, so this one runs without it: results are neither shared nor kept between sessions.",
                                capitalized(&unavailable.to_string()),
                            ));
                        }
                    }
                    Some(response::Payload::Initialize(InitializeResponse {
                        warnings,
                        other_server,
                        this_server: Some(server_identity(&IndexOwner::this_process())),
                        word_list_problems,
                    }))
                }
                Some(checker::request::Payload::CheckProse(req)) => 'check: {
                    // One state for the whole check: selection, extraction,
                    // fingerprint and filters all describe the same config.
                    let state = state.snapshot();
                    let file_path = req.file_path.as_deref().map(Path::new);
                    let canonical_lang = lang_check::languages::document_language(
                        &req.language_id,
                        file_path,
                        &state.config,
                    );

                    // `include` and `exclude` are a statement about which
                    // files this project checks, so they have to hold wherever
                    // a check is asked for. They governed the background
                    // indexer alone, which meant a file in `node_modules/**`
                    // was skipped by the indexer and checked the moment
                    // someone opened it. A document with no file (a browser
                    // site's) names its place in the workspace instead.
                    let document_path = req
                        .document_path
                        .as_deref()
                        .and_then(lang_check::selection::document_path);
                    let place = file_path.map(Path::to_path_buf).or_else(|| {
                        let root = state.root.as_ref()?;
                        document_path.as_ref().map(|d| root.join(d))
                    });
                    let checks = |path: &Path| {
                        state.selects(path)
                            || (req.set_exclude_aside && state.only_own_exclude_rejects(path))
                    };
                    if place.is_some_and(|path| !checks(&path)) {
                        debug!(id = request_id, file = ?file_path, document = ?document_path, "CheckProse: not selected by config");
                        break 'check Some(response::Payload::CheckProse(CheckResponse::default()));
                    }

                    if let Some(mut said) =
                        lang_check::orchestrator::too_large(&state.config, &req.text)
                    {
                        // Said once for a check that comes in windows.
                        said.retain(|_| req.window.is_none_or(|window| window.start_byte == 0));
                        let directives = InlineDirectives::parse(&req.text);
                        retain_visible(&mut said, &req.text, &state.suppression(&directives));
                        break 'check Some(response::Payload::CheckProse(CheckResponse {
                            diagnostics: said,
                            window: req.window,
                            ..Default::default()
                        }));
                    }

                    debug!(
                        id = request_id,
                        language = canonical_lang,
                        file = ?file_path,
                        text_len = req.text.len(),
                        "CheckProse: starting extraction"
                    );
                    let spell_language = &state.config.engines.spell_language;
                    let max_range_bytes = state.config.performance.max_range_bytes;
                    // A progressive check's windows, a reopened file and a
                    // re-check after a site's own checker answers all send
                    // text extracted a moment ago. The memo's lock is held
                    // alone, around the extraction only.
                    let inputs = prose::memo::ExtractionInputs {
                        language: canonical_lang.to_owned(),
                        path: file_path.map(Path::to_path_buf),
                        max_range_bytes,
                        latex: state.config.languages.latex.clone(),
                        typst: state.config.typst.clone(),
                        schemas: state.schemas.fingerprint(),
                    };
                    let extraction =
                        last_extraction_arc
                            .lock()
                            .await
                            .get_or_extract(&req.text, inputs, || {
                                prose::extract_reporting_syntax(
                                    &req.text,
                                    canonical_lang,
                                    file_path,
                                    Some(&state.schemas),
                                    &state.extract_options(),
                                )
                            });

                    match extraction {
                        Ok(prose::Extraction { ranges, syntax }) => {
                            debug!(
                                id = request_id,
                                ranges = ranges.len(),
                                syntax,
                                "CheckProse: extraction complete, checking ranges"
                            );

                            // Built before the check so the inspector reports the
                            // language each range was actually sent in, not the
                            // document default it might have fallen back to.
                            let units = prose::range_units(&ranges, &req.text, spell_language);
                            let mut extraction_info = ExtractionInfo {
                                prose_ranges: ranges
                                    .iter()
                                    .zip(&units)
                                    .map(|(r, unit)| ExtractionProseRange {
                                        start_byte: r.start_byte as u32,
                                        end_byte: r.end_byte as u32,
                                        exclusions: r
                                            .exclusions
                                            .iter()
                                            .map(|&(s, e)| ExtractionExclusion {
                                                start_byte: s as u32,
                                                end_byte: e as u32,
                                            })
                                            .collect(),
                                        language: unit.language.clone(),
                                        declared_language: r.language.clone().unwrap_or_default(),
                                        declared_tag_end_byte: r
                                            .language_span
                                            .and_then(|span| span.tag_end)
                                            .map(|end| end as u32),
                                    })
                                    .collect(),
                                names: Vec::new(),
                                syntax,
                                max_range_bytes: max_range_bytes as u32,
                            };

                            let mut all_diagnostics = Vec::new();
                            let mut detected_names: Vec<checker::NameSpan> = Vec::new();
                            let check_start = std::time::Instant::now();

                            // What this check depends on, computed once and used
                            // both to look the answer up and to store it.
                            let fingerprint = state.fingerprint(&req.text, canonical_lang);

                            // The extraction above still ran (or came from the
                            // last one), and has to: the inspector reports it,
                            // and the insights are computed from it. What a stored
                            // result saves is the engines, which is where a
                            // check's time actually goes -- for LanguageTool, a
                            // network round trip per range.
                            //
                            // A window's answer covers only its ranges: it is
                            // neither served from nor stored as the file's.
                            let window = req.window.map(|w| prose::window::Window {
                                start: w.start_byte as usize,
                                end: w.end_byte as usize,
                            });
                            // The ranges this check covers: those the window
                            // owns, or all of them.
                            let owned: Vec<usize> = window.map_or_else(
                                || (0..ranges.len()).collect(),
                                |w| prose::window::owned_by(&ranges, w),
                            );
                            let cached = match req.file_path.as_deref().filter(|_| window.is_none())
                            {
                                Some(path) => workspace_index_arc
                                    .lock()
                                    .await
                                    .as_ref()
                                    .and_then(|idx| idx.cached_check(path, fingerprint)),
                                None => None,
                            };

                            let served_from_cache = cached.is_some();
                            if let Some(stored) = cached {
                                debug!(
                                    id = request_id,
                                    diagnostics = stored.len(),
                                    "CheckProse: served from the stored result"
                                );
                                all_diagnostics = stored;
                            } else {
                                let owned_units: Vec<prose::ProseUnit> =
                                    owned.iter().map(|&i| units[i].clone()).collect();
                                // One batch, one lock: the engines decide internally
                                // how much of it to run concurrently.
                                let batch = {
                                    let mut orchestrator = orchestrator_arc.lock().await;
                                    orchestrator
                                        .check_units_in(
                                            &owned_units,
                                            &lang_check::orchestrator::CheckContext::for_path(
                                                file_path,
                                            ),
                                        )
                                        .await
                                };
                                debug!(
                                    id = request_id,
                                    ranges = ranges.len(),
                                    elapsed_ms = check_start.elapsed().as_millis() as u64,
                                    "CheckProse: engines done"
                                );

                                let batch = batch.unwrap_or_else(|e| {
                                    warn!(id = request_id, "CheckProse: batch failed: {e}");
                                    Vec::new()
                                });
                                for (range, mut diagnostics) in
                                    owned.iter().map(|&i| &ranges[i]).zip(batch)
                                {
                                    // Offsets become document-level here, which
                                    // is what both the cache and the
                                    // suppression pass below expect.
                                    range.adopt_diagnostics(
                                        &req.text,
                                        canonical_lang,
                                        &mut diagnostics,
                                    );
                                    all_diagnostics.extend(diagnostics);
                                }
                                debug!(
                                    id = request_id,
                                    elapsed_ms = check_start.elapsed().as_millis() as u64,
                                    ranges = ranges.len(),
                                    diagnostics = all_diagnostics.len(),
                                    "CheckProse complete"
                                );
                            }

                            let engines_healthy = answered_by_all(&*orchestrator_arc.lock().await);

                            // Stored before the suppression pass, and only
                            // when the answer was freshly computed.
                            //
                            // What goes in is what the engines said, not what
                            // survives the dictionary and the ignore store.
                            // Those are filters applied afterwards, so keeping
                            // their output would mean a word added to the
                            // dictionary invalidated every stored result --
                            // re-running the engines, a LanguageTool round trip
                            // per prose range, to reach the answer already held
                            // and discard one more of it.
                            if engines_healthy
                                && !served_from_cache
                                && window.is_none()
                                && let Some(idx) = &*workspace_index_arc.lock().await
                                && let Some(file_path) = req.file_path.clone()
                            {
                                let insights = ProseInsights::analyze_ranges(&req.text, &ranges);
                                idx.store_check(&file_path, fingerprint, &all_diagnostics)
                                    .unwrap_or_else(|e| {
                                        warn!(file = file_path, "Error updating diagnostics: {e}");
                                    });
                                idx.update_insights(&file_path, &insights)
                                    .unwrap_or_else(|e| {
                                        warn!(file = file_path, "Error updating insights: {e}");
                                    });
                            }

                            // What a host page's own checker found joins here:
                            // after the engines' answer is stored (it is not
                            // theirs, and must not change with the host's
                            // worker), before the suppression pass (so the
                            // dictionary and ignores apply to it), and merged
                            // with the engines' findings on the same span.
                            if !req.foreign.is_empty() {
                                let checked: Vec<lang_check::foreign::CheckedRange<'_>> = owned
                                    .iter()
                                    .map(|&i| lang_check::foreign::CheckedRange {
                                        range: &ranges[i],
                                        language: &units[i].language,
                                    })
                                    .collect();
                                let adopted = lang_check::foreign::adopt(
                                    &req.foreign,
                                    &req.text,
                                    &checked,
                                    &all_diagnostics,
                                    &state.config,
                                );
                                debug!(
                                    id = request_id,
                                    sent = req.foreign.len(),
                                    kept = adopted.len(),
                                    "CheckProse: foreign findings"
                                );
                                all_diagnostics.extend(adopted);
                                all_diagnostics = lang_check::orchestrator::merge_duplicates(
                                    std::mem::take(&mut all_diagnostics),
                                );
                            }

                            // One suppression pass, whichever path produced the
                            // diagnostics. A stored result has to be filtered
                            // too, or the dictionary would apply to a fresh
                            // check and not to a reused one.
                            {
                                let directives = InlineDirectives::parse(&req.text);
                                let ctx = state.suppression(&directives);
                                detected_names.extend(
                                    retain_visible(&mut all_diagnostics, &req.text, &ctx)
                                        .into_iter()
                                        .map(|n| checker::NameSpan {
                                            start_byte: n.start_byte,
                                            end_byte: n.end_byte,
                                            confidence: n.confidence,
                                            signals: n.signals,
                                        }),
                                );
                            }
                            let engine_health =
                                orchestrator_arc.lock().await.engine_health_report();

                            extraction_info.names = detected_names;
                            Some(response::Payload::CheckProse(CheckResponse {
                                served_from_cache,
                                diagnostics: all_diagnostics,
                                extraction: Some(extraction_info),
                                engine_health,
                                window: req.window,
                            }))
                        }
                        Err(e) => Some(response::Payload::Error(ErrorResponse {
                            message: format!("Extraction error: {e}"),
                            for_page: false,
                        })),
                    }
                }
                Some(checker::request::Payload::GetMetadata(_)) => {
                    let state = state.snapshot();
                    let mut extensions = state.schemas.fallback_extensions();
                    extensions.extend(
                        lang_check::languages::configured_extensions(&state.config)
                            .map(|(ext, _)| ext),
                    );
                    Some(response::Payload::GetMetadata(MetadataResponse {
                        schema_extensions: extensions,
                        name: "Rust Core".to_string(),
                        version: env!("CARGO_PKG_VERSION").to_string(),
                        supported_languages: lang_check::languages::SUPPORTED_LANGUAGE_IDS
                            .iter()
                            .map(|s| (*s).to_string())
                            .collect(),
                        spell_language: state.config.engines.spell_language.clone(),
                    }))
                }
                Some(checker::request::Payload::ProbeConfig(req)) => {
                    // The buffer on screen, not the file on disk. The editor
                    // asks about text that may never have been saved, which
                    // is the point: the answer has to arrive while the URL is
                    // still being typed, not after the mistake is committed.
                    let root = state
                        .snapshot()
                        .root
                        .clone()
                        .unwrap_or_else(|| PathBuf::from("."));
                    let root = req
                        .file_path
                        .as_deref()
                        .and_then(|p| Path::new(p).parent().map(Path::to_path_buf))
                        .unwrap_or(root);

                    let parsed = if req.text.is_empty() {
                        Config::load(&root).map_err(|e| e.to_string())
                    } else {
                        Config::parse_text(&req.text, &root, &req.format).map_err(|e| e.to_string())
                    };

                    match parsed {
                        Ok(config) => {
                            let probes = lang_check::config_probe::probe_config(&config, &root)
                                .await
                                .into_iter()
                                .map(lang_check::config_probe::Probe::into_wire)
                                .collect::<Vec<_>>();
                            // Unknown keys reached only the log before this,
                            // where nothing could draw them: serde drops what
                            // it does not recognise without a word, so a typo'd
                            // key looked exactly like a setting that had no
                            // effect.
                            let mut issues = Config::unknown_key_paths(&req.text)
                                .into_iter()
                                .map(|key| ConfigIssue {
                                    message: format!(
                                        "\"{}\" is not a setting this reads, so it has no \
                                         effect.",
                                        key.rsplit('.').next().unwrap_or(&key)
                                    ),
                                    key,
                                    severity: checker::Severity::Warning as i32,
                                })
                                .collect::<Vec<_>>();
                            issues.extend(config.issues().into_iter().map(|(key, message)| {
                                ConfigIssue {
                                    message,
                                    key,
                                    severity: checker::Severity::Warning as i32,
                                }
                            }));
                            debug!(
                                id = request_id,
                                probes = probes.len(),
                                issues = issues.len(),
                                "ProbeConfig: answered"
                            );
                            Some(response::Payload::ProbeConfig(ProbeConfigResponse {
                                probes,
                                issues,
                                parse_error: String::new(),
                                resolved_spell_language:
                                    lang_check::languages::resolve_default_spell_language(
                                        &config.engines.spell_language,
                                    ),
                            }))
                        }
                        // A config that does not parse is not an RPC failure:
                        // it is the ordinary state of a file being edited, and
                        // the editor draws it as one message rather than as a
                        // broken connection.
                        Err(message) => Some(response::Payload::ProbeConfig(ProbeConfigResponse {
                            probes: Vec::new(),
                            issues: Vec::new(),
                            parse_error: message,
                            resolved_spell_language: String::new(),
                        })),
                    }
                }
                Some(checker::request::Payload::ListConfigFiles(listing)) => {
                    let root = state
                        .snapshot()
                        .root
                        .clone()
                        .unwrap_or_else(|| PathBuf::from("."));
                    // A glob walk over the workspace: off the runtime, so a
                    // large tree does not hold up the checks queued behind it.
                    let documents = listing.documents.map(|list| list.paths);
                    match tokio::task::spawn_blocking(move || {
                        list_config_files(&root, documents.as_deref())
                    })
                    .await
                    {
                        Ok(listing) => {
                            debug!(
                                id = request_id,
                                selected = listing.selected.len(),
                                skipped = listing.skipped.len(),
                                "ListConfigFiles: answered"
                            );
                            Some(response::Payload::ListConfigFiles(listing))
                        }
                        Err(e) => Some(response::Payload::Error(ErrorResponse {
                            message: format!("Listing the config's files failed: {e}"),
                            for_page: false,
                        })),
                    }
                }
                Some(checker::request::Payload::Ignore(req)) => {
                    debug!(id = request_id, "Ignore: adding fingerprint");
                    let fingerprint = if req.text.is_empty() {
                        DiagnosticFingerprint::new(&req.message, &req.context, 0, req.context.len())
                    } else {
                        DiagnosticFingerprint::new(
                            &req.message,
                            &req.text,
                            req.start_byte as usize,
                            req.end_byte as usize,
                        )
                    };
                    state
                        .update(|next| Arc::make_mut(&mut next.ignores).ignore(&fingerprint))
                        .await;

                    Some(response::Payload::Ok(checker::OkResponse {}))
                }
                Some(checker::request::Payload::AddDictionaryWord(req)) => {
                    debug!(id = request_id, word = %req.word, "AddDictionaryWord");
                    // One writer for the whole request: the branch is chosen
                    // from the state the word then goes into, and no other
                    // writer can replace that state in between. A refusal
                    // publishes nothing; an addition copies the dictionary
                    // alone and publishes it, kept even when writing it out
                    // fails, as it always was.
                    let writing = state.writer().await;
                    let mut next = (*writing.current()).clone();
                    let added = Arc::make_mut(&mut next.dictionary).add_as_configured(
                        &req.word,
                        &next.config.dictionaries.add_to,
                        next.root.as_deref(),
                    );
                    if !matches!(added, Err(AddError::Refused(_))) {
                        writing.publish(next);
                    }
                    match added {
                        Ok(Added::OnSite(source)) => {
                            // Only the page can write to the site; the core applies
                            // the word now and the page's next copy of the site's
                            // dictionary settles it.
                            info!(id = request_id, word = %req.word, site = source, "Word applied; the page writes it to the site");
                            Some(response::Payload::SiteWrite(checker::SiteWriteResponse {
                                source,
                                word: req.word.clone(),
                            }))
                        }
                        Ok(target) => {
                            info!(id = request_id, word = %req.word, ?target, "Word added to dictionary");
                            Some(response::Payload::Ok(checker::OkResponse {}))
                        }
                        Err(e) => {
                            warn!(id = request_id, word = %req.word, "Word not added: {e}");
                            Some(response::Payload::Error(ErrorResponse {
                                message: e.to_string(),
                                // Why the word did not go where the person at the
                                // editor would expect it to.
                                for_page: matches!(e, AddError::Refused(_)),
                            }))
                        }
                    }
                }
                Some(checker::request::Payload::WordForms(req)) => Some(
                    response::Payload::WordForms(word_forms(&state.snapshot().dictionary, &req)),
                ),
                Some(checker::request::Payload::ReadConfig(_)) => {
                    let root = state
                        .snapshot()
                        .root
                        .clone()
                        .unwrap_or_else(|| PathBuf::from("."));
                    match Config::read_text(&root) {
                        Ok((file_name, text)) => {
                            Some(response::Payload::ReadConfig(checker::ReadConfigResponse {
                                exists: text.is_some(),
                                text: text.unwrap_or_default(),
                                file_name: file_name.to_owned(),
                            }))
                        }
                        Err(e) => {
                            warn!(id = request_id, "ReadConfig: {e}");
                            Some(response::Payload::Error(ErrorResponse {
                                message: format!("The config could not be read: {e}"),
                                for_page: false,
                            }))
                        }
                    }
                }
                Some(checker::request::Payload::WriteConfig(req)) => {
                    let root = state
                        .snapshot()
                        .root
                        .clone()
                        .unwrap_or_else(|| PathBuf::from("."));
                    match Config::write_text(&root, &req.text) {
                        Ok(path) => {
                            info!(id = request_id, file = %path.display(), "WriteConfig: written");
                            Some(response::Payload::Ok(checker::OkResponse {}))
                        }
                        Err(e) => {
                            warn!(id = request_id, "WriteConfig: {e}");
                            Some(response::Payload::Error(ErrorResponse {
                                message: format!("The config could not be written: {e}"),
                                for_page: false,
                            }))
                        }
                    }
                }
                Some(checker::request::Payload::SiteDictionary(req)) => 'site: {
                    // A writer: the site's words replace the previous ones in
                    // a copy of the dictionary, published whole, so a check
                    // never sees half of one site list and half of the next.
                    let writing = state.writer().await;
                    let current = writing.current();
                    // Kept in the workspace, so not before there is one: the
                    // fallback other requests use (the working directory) is
                    // the web host's root, shared by every workspace.
                    let Some(root) = current.root.clone() else {
                        break 'site Some(response::Payload::Error(ErrorResponse {
                            message: "No workspace yet: send Initialize first".to_string(),
                            for_page: false,
                        }));
                    };
                    match lang_check::site_dictionary::SiteWords::coerce(
                        &req.source,
                        &req.words,
                        lang_check::site_dictionary::now(),
                    ) {
                        None => Some(response::Payload::Error(ErrorResponse {
                            message: format!("{:?} is not a site's name", req.source),
                            for_page: false,
                        })),
                        Some(site) => {
                            // Used now either way; kept only if the workspace
                            // takes the file. When it does not, the page is told
                            // (it then sends the list again on its next read),
                            // or a restart would quietly drop the words.
                            let kept = site.store(&root);
                            let mut next = (*current).clone();
                            Arc::make_mut(&mut next.dictionary).set_site_words(&site.words);
                            writing.publish(next);
                            info!(
                                id = request_id,
                                source = site.source,
                                words = site.words.len(),
                                dropped = site.dropped,
                                "SiteDictionary: in use"
                            );
                            match kept {
                                Ok(_) => Some(response::Payload::Ok(checker::OkResponse {})),
                                Err(e) => {
                                    warn!(id = request_id, "SiteDictionary: not kept: {e}");
                                    Some(response::Payload::Error(ErrorResponse {
                                        message: format!(
                                            "The site's dictionary is in use but could not be kept: {e}"
                                        ),
                                        for_page: false,
                                    }))
                                }
                            }
                        }
                    }
                }
                None => Some(response::Payload::Error(ErrorResponse {
                    message: "Empty payload".to_string(),
                    for_page: false,
                })),
            };

            let elapsed = handler_start.elapsed().as_millis() as u64;
            debug!(
                id = request_id,
                kind = payload_kind,
                elapsed_ms = elapsed,
                "Response ready"
            );

            let response = Response {
                id: request_id,
                payload: response_payload,
            };
            if let Err(e) = send_response(&stdout_arc_clone, response).await {
                error!(id = request_id, "Failed to send response: {e}");
            }
        });
        // A handler that panics never answers, and the editor waited out its
        // whole timeout -- holding one of its few check slots -- for an answer
        // that was never coming. Answered here instead, as an error.
        tokio::spawn(async move {
            if let Err(e) = handler.await
                && e.is_panic()
            {
                error!(
                    id = request_id,
                    kind = payload_kind,
                    "Request handler panicked: {e}"
                );
                let response = Response {
                    id: request_id,
                    payload: Some(response::Payload::Error(ErrorResponse {
                        message: format!("The core failed while handling this request: {e}"),
                        for_page: false,
                    })),
                };
                if let Err(e) = send_response(&stdout_for_panic, response).await {
                    error!(id = request_id, "Failed to report the panic: {e}");
                }
            }
        });
    }

    indexing_handle.abort();

    Ok(())
}

/// Which config is in force under `root`, and which files it selects.
///
/// The same answer `language-check config files --skipped` prints, from the
/// same function, so the editor and the CLI cannot disagree about a file.
/// `documents`, when given, are sorted in place of the files under `root`:
/// a browser site's, whose project is on the site.
fn list_config_files(root: &Path, documents: Option<&[String]>) -> ListConfigFilesResponse {
    let (config, load_error) = match Config::load(root) {
        Ok(config) => (config, String::new()),
        Err(e) => (Config::default(), e.to_string()),
    };
    let selection = documents.map_or_else(
        || lang_check::selection::select_files(&config, root, root, true),
        |documents| {
            lang_check::selection::select_documents(
                &config,
                root,
                documents.iter().map(String::as_str),
                true,
            )
        },
    );
    let relative = |p: &Path| -> String {
        p.strip_prefix(root)
            .unwrap_or(p)
            .to_string_lossy()
            .replace('\\', "/")
    };
    let own_excludes = OwnExcludes::new(&config, root);
    let skipped = (selection.rejected.iter())
        .map(|(path, by)| SkippedFile {
            path: relative(path),
            rejected_by: by.key().to_string(),
            exclude_pattern: (*by == RejectedBy::Exclude)
                .then(|| own_excludes.covering(path))
                .flatten()
                .unwrap_or_default()
                .to_string(),
        })
        .collect();
    ListConfigFilesResponse {
        config_path: Config::file_in(root).map_or_default(|p| p.to_string_lossy().into_owned()),
        selected: selection.selected.iter().map(|p| relative(p)).collect(),
        skipped,
        include: config.include,
        exclude: config.exclude,
        file_types: config.file_types,
        load_error,
    }
}

fn server_identity(owner: &IndexOwner) -> ServerIdentity {
    ServerIdentity {
        pid: owner.pid,
        version: owner.version.clone(),
        executable: owner.executable.clone(),
    }
}

/// The forms of each line of `request`, no more for a line than [`MAX_FORMS`].
fn word_forms(
    dictionary: &Dictionary,
    request: &checker::WordFormsRequest,
) -> checker::WordFormsResponse {
    let file = Path::new(&request.file_path);
    let max = usize::try_from(request.max_forms)
        .unwrap_or(MAX_FORMS)
        .min(MAX_FORMS);
    let lines = request
        .lines
        .iter()
        .map(|line| {
            let (forms, more) = dictionary.word_forms(file, line, max);
            checker::LineForms { forms, more }
        })
        .collect();
    checker::WordFormsResponse { lines }
}

/// The most forms answered for one line, whatever is asked: a hint is one line long.
const MAX_FORMS: usize = 10;

/// `problem` as the editor marks it, or `None` when there is no file to mark: then the
/// config names one that is not there, and is marked itself.
fn wire_problem(problem: &WordListProblem, root: &Path) -> Option<checker::WordListProblem> {
    Some(checker::WordListProblem {
        file: problem.file_from(root)?,
        lines: problem
            .lines
            .iter()
            .filter_map(|&line| u32::try_from(line).ok())
            .collect(),
        message: format!("{}.", capitalized(&problem.message)),
        install_language: problem.installable.clone().unwrap_or_default(),
    })
}

/// A sentence built from an error message that starts in lower case.
fn capitalized(text: &str) -> String {
    let mut chars = text.chars();
    chars.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(chars).collect()
    })
}

/// The longest request the server will wait for. A document is the largest
/// thing a request carries, and the editor sends nothing near this.
const MAX_REQUEST_BYTES: usize = 256 * 1024 * 1024;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_the_config_in_force_and_what_it_selects() {
        let dir = tempfile::tempdir().unwrap();
        for file in ["docs/a.md", "docs/drafts/b.md", "notes.md"] {
            let path = dir.path().join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, "Some prose.\n").unwrap();
        }
        let config = dir.path().join(".languagecheck.yml");
        std::fs::write(
            &config,
            "include: [\"docs/**\"]\nexclude: [\"docs/drafts/**\"]\n",
        )
        .unwrap();

        let listing = list_config_files(dir.path(), None);

        assert_eq!(listing.config_path, config.to_string_lossy());
        assert_eq!(listing.load_error, "");
        assert_eq!(listing.include, ["docs/**"]);
        assert!(listing.exclude.contains(&"docs/drafts/**".to_string()));
        assert_eq!(listing.selected, ["docs/a.md"]);
        let skipped: Vec<(&str, &str)> = listing
            .skipped
            .iter()
            .map(|s| (s.path.as_str(), s.rejected_by.as_str()))
            .collect();
        assert_eq!(
            skipped,
            [("docs/drafts/b.md", "exclude"), ("notes.md", "include")]
        );
    }

    #[test]
    fn a_skipped_file_names_the_configs_own_exclude_and_no_built_in_one() {
        let dir = tempfile::tempdir().unwrap();
        for folder in ["drafts", "node_modules/p", "notes/drafts"] {
            std::fs::create_dir_all(dir.path().join(folder)).unwrap();
            std::fs::write(dir.path().join(folder).join("a.md"), "Text.").unwrap();
        }
        std::fs::write(
            dir.path().join(".languagecheck.yaml"),
            "exclude:\n  - '**/drafts'\n  - '**/*.md'\ninclude: [drafts, node_modules]\n",
        )
        .unwrap();

        let listing = list_config_files(dir.path(), None);

        let skipped: Vec<(&str, &str, &str)> = (listing.skipped.iter())
            .map(|s| {
                (
                    s.path.as_str(),
                    s.rejected_by.as_str(),
                    s.exclude_pattern.as_str(),
                )
            })
            .collect();
        assert_eq!(
            skipped,
            [
                ("drafts/a.md", "exclude", "**/drafts"),
                ("node_modules/p/a.md", "exclude", ""),
                ("notes/drafts/a.md", "include", ""),
            ]
        );
    }

    #[test]
    fn a_workspace_without_a_config_lists_under_the_defaults() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.md"), "Some prose.\n").unwrap();

        let listing = list_config_files(dir.path(), None);

        assert_eq!(listing.config_path, "");
        assert_eq!(listing.selected, ["a.md"]);
    }

    #[test]
    fn an_unreadable_config_is_reported_and_the_defaults_listed() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.md"), "Some prose.\n").unwrap();
        std::fs::write(
            dir.path().join(".languagecheck.yaml"),
            "include: [unclosed\n",
        )
        .unwrap();

        let listing = list_config_files(dir.path(), None);

        assert!(listing.config_path.ends_with(".languagecheck.yaml"));
        assert_ne!(listing.load_error, "");
        assert_eq!(listing.selected, ["a.md"]);
    }
}
