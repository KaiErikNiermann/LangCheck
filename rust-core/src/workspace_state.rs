//! What the server knows about the workspace, published as one value.
//!
//! A check reads the config, the dictionary, the ignore store, the morphology,
//! the name filter and the schemas. These used to sit behind a mutex each, and
//! a handler took the ones it needed one after another. Two handlers taking
//! the same pair in opposite orders deadlocked the server, and a check running
//! beside an Initialize could read the old config next to the new dictionary.
//!
//! Here they are one immutable [`WorkspaceState`]. A reader takes a snapshot,
//! an `Arc`, without waiting on anyone and keeps it for the whole request.
//! A writer -- Initialize, or a request that adds a word or ignores a finding
//! -- builds the next state off to the side and publishes it in one store, so
//! every reader sees either the state before or the state after, never a mix.
//! Writers queue on one lock, so two of them cannot each start from the same
//! state and drop the other's change.

use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use arc_swap::ArcSwap;
use tokio::sync::{Mutex, MutexGuard};

use crate::checker::Diagnostic;
use crate::config::Config;
use crate::dictionary::Dictionary;
use crate::hashing::IgnoreStore;
use crate::ignore_tracking::IgnoreTracker;
use crate::morphology::AffixAnalyzer;
use crate::names::NameFilter;
use crate::path_filter::{OwnExcludes, PathFilter};
use crate::prose::ExtractOptions;
use crate::selection::RejectedBy;
use crate::sls::SchemaRegistry;
use crate::suppression::{InlineDirectives, SuppressionContext};

/// Everything a check reads about the workspace, at one moment.
///
/// Each part is behind an `Arc`, so the next state shares whatever did not
/// change with this one, and a request that changes one part copies only it.
#[derive(Clone, Default)]
pub struct WorkspaceState {
    /// The workspace root. `exclude` patterns are written relative to it, and
    /// a check request carries an absolute path.
    pub root: Option<PathBuf>,
    pub config: Arc<Config>,
    pub dictionary: Arc<Dictionary>,
    pub ignores: Arc<IgnoreStore>,
    pub morphology: Option<Arc<AffixAnalyzer>>,
    pub names: Option<Arc<NameFilter>>,
    pub schemas: Arc<SchemaRegistry>,
}

impl WorkspaceState {
    /// Whether the config's `include`, `exclude` and `file_types` leave the file at
    /// `path` to be checked. Everything is, before a workspace is known.
    #[must_use]
    pub fn selects(&self, path: &Path) -> bool {
        self.root
            .as_ref()
            .is_none_or(|root| self.config.checks(path, root))
    }

    /// The config key that turns the file at `path` away, if one does.
    ///
    /// None does for a config file: it is never checked, whatever they say.
    #[must_use]
    pub fn rejected_by(&self, path: &Path) -> Option<RejectedBy> {
        let root = self
            .root
            .as_ref()
            .filter(|_| !Config::is_config_file(path))?;
        PathFilter::new(&self.config, root).rejected_by(path)
    }

    /// Whether the config's own `exclude` is all that keeps the file at `path`
    /// from being checked. A check asked for by hand can set that aside.
    #[must_use]
    pub fn only_own_exclude_rejects(&self, path: &Path) -> bool {
        self.rejected_by(path) == Some(RejectedBy::Exclude)
            && self.root.as_ref().is_some_and(|root| {
                OwnExcludes::new(&self.config, root)
                    .covering(path)
                    .is_some()
            })
    }

    /// What a check of `text`, read as `language`, depends on, for looking a stored
    /// result up.
    #[must_use]
    pub fn fingerprint(&self, text: &str, language: &str) -> u64 {
        crate::workspace::check_fingerprint(
            text,
            language,
            &self.config,
            &self.dictionary,
            &self.ignores,
            self.names.is_some(),
            self.schemas.fingerprint(),
        )
    }

    /// What the config changes about how a document is read.
    #[must_use]
    pub fn extract_options(&self) -> ExtractOptions<'_> {
        ExtractOptions::from_config(&self.config)
    }

    /// The workspace's folder, or the working directory while there is none.
    #[must_use]
    pub fn root_or_here(&self) -> PathBuf {
        self.root.clone().unwrap_or_else(|| PathBuf::from("."))
    }

    /// The filters a check's diagnostics pass through, for a document whose
    /// inline directives are `directives`.
    #[must_use]
    pub fn suppression<'a>(&'a self, directives: &'a InlineDirectives) -> SuppressionContext<'a> {
        // Without `..`, so that a source added later is not forgotten here.
        SuppressionContext {
            ignore: Some(&self.ignores),
            dictionary: Some(&self.dictionary),
            morphology: self.morphology.as_deref(),
            names: self.names.as_deref(),
            directives: Some(directives),
            identifiers: self.config.identifiers.enabled,
        }
    }
}

/// The current [`WorkspaceState`], and the lock its writers queue on.
#[derive(Default)]
pub struct SharedState {
    current: ArcSwap<WorkspaceState>,
    writer: Mutex<()>,
    /// Taken before `writer`, never while it is held.
    ignored: Mutex<IgnoreTracker>,
}

/// Held while a writer builds the next state. Only [`SharedState::writer`]
/// makes one, so publishing without having queued does not compile.
pub struct Writing<'a> {
    shared: &'a SharedState,
    _queued: MutexGuard<'a, ()>,
}

impl SharedState {
    /// The state as it is now. Never waits; hold it for as long as needed.
    #[must_use]
    pub fn snapshot(&self) -> Arc<WorkspaceState> {
        self.current.load_full()
    }

    /// Wait for the other writers, then start building the next state.
    pub async fn writer(&self) -> Writing<'_> {
        Writing {
            shared: self,
            _queued: self.writer.lock().await,
        }
    }

    /// Change the state in one step: queue as a writer, apply `change` to a
    /// copy of the current state, publish the copy, and return what `change`
    /// returned.
    pub async fn update<R>(&self, change: impl FnOnce(&mut WorkspaceState) -> R) -> R {
        let writing = self.writer().await;
        let mut next = (*writing.current()).clone();
        let result = change(&mut next);
        writing.publish(next);
        result
    }

    /// The ignores that apply to a check of `text` which found `found`, before
    /// anything was hidden: those saved, and those an edit since the last check of
    /// `document` has moved. `covered` is the part of `text` that was checked.
    // The tracker is held until what it moved is published: a check in between would
    // find neither the old place nor the new one.
    #[allow(clippy::significant_drop_tightening)]
    pub async fn ignores_for(
        &self,
        document: &str,
        text: &str,
        found: &[Diagnostic],
        covered: &Range<usize>,
    ) -> Arc<IgnoreStore> {
        let mut tracker = self.ignored.lock().await;
        let ignores = self.snapshot().ignores.clone();
        let carried = tracker.follow(document, text, found, covered, &ignores);
        if carried.is_empty() {
            return ignores;
        }
        self.update(|next| {
            Arc::make_mut(&mut next.ignores).carry(&carried);
            next.ignores.clone()
        })
        .await
    }
}

impl Writing<'_> {
    /// The state this writer starts from. No other writer can replace it
    /// while this one is held.
    #[must_use]
    pub fn current(&self) -> Arc<WorkspaceState> {
        self.shared.snapshot()
    }

    /// Make `next` the state every later snapshot sees.
    pub fn publish(&self, next: WorkspaceState) {
        self.shared.current.store(Arc::new(next));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_snapshot_keeps_the_state_it_was_taken_from() {
        let shared = SharedState::default();
        let before = shared.snapshot();
        shared
            .update(|state| state.root = Some(PathBuf::from("/w")))
            .await;
        assert_eq!(before.root, None);
        assert_eq!(shared.snapshot().root, Some(PathBuf::from("/w")));
    }

    #[tokio::test]
    async fn concurrent_updates_each_keep_the_others_change() {
        let shared = Arc::new(SharedState::default());
        let mut tasks = tokio::task::JoinSet::new();
        for i in 0..64 {
            let shared = shared.clone();
            tasks.spawn(async move {
                shared
                    .update(|state| {
                        let mut ignores = (*state.ignores).clone();
                        ignores.ignore(&crate::hashing::DiagnosticFingerprint::new(
                            &format!("message {i}"),
                            "context",
                            0,
                            7,
                        ));
                        state.ignores = Arc::new(ignores);
                    })
                    .await;
            });
        }
        while tasks.join_next().await.is_some() {}
        // A writer that started from a stale copy would have dropped someone
        // else's ignore: the fingerprint counts every one that survived.
        let mut expected = IgnoreStore::new();
        for i in 0..64 {
            expected.ignore(&crate::hashing::DiagnosticFingerprint::new(
                &format!("message {i}"),
                "context",
                0,
                7,
            ));
        }
        assert_eq!(
            shared.snapshot().ignores.fingerprint(),
            expected.fingerprint()
        );
    }
}
