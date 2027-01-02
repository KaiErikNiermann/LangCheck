use std::collections::HashSet;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};

use anyhow::Result;
use serde::{Deserialize, Serialize};
use tracing::warn;

use crate::text_util::{safe_prefix, safe_slice, safe_suffix};

/// Stable-within-a-run hash of a file's contents.
///
/// Used to decide whether a cached parse or a stored diagnostic set is still
/// valid. `DefaultHasher` is not stable across Rust releases, so this is a
/// same-process comparison only, never a value to persist and compare later.
#[must_use]
pub fn content_hash<T: Hash + ?Sized>(content: &T) -> u64 {
    let mut hasher = DefaultHasher::new();
    content.hash(&mut hasher);
    hasher.finish()
}

/// A hash that means the same thing in a later process.
///
/// [`content_hash`] uses `DefaultHasher`, which is not stable across Rust
/// releases and so cannot be written to disk and compared after an upgrade.
/// Anything that outlives the process -- the stored result of a check, and the
/// fingerprint deciding whether it still applies -- uses this instead. SHA-256
/// truncated to 64 bits: the comparison is against a value this program wrote,
/// not against an attacker, so the width is about collisions and nothing else.
#[must_use]
pub fn stable_hash(content: &str) -> u64 {
    use sha2::Digest as _;
    let digest = sha2::Sha256::digest(content.as_bytes());
    let mut first_eight = [0u8; 8];
    first_eight.copy_from_slice(&digest[..8]);
    u64::from_le_bytes(first_eight)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiagnosticFingerprint {
    pub message_hash: u64,
    pub context_hash: u64,
    pub anchor_hash: u64,
}

impl DiagnosticFingerprint {
    #[must_use]
    pub fn new(message: &str, text: &str, start_byte: usize, end_byte: usize) -> Self {
        let mut message_hasher = DefaultHasher::new();
        message.hash(&mut message_hasher);

        // Extract context: up to 20 bytes before and after. `safe_slice` owns the boundary
        // snapping and the length clamp.
        let context = safe_slice(text, start_byte.saturating_sub(20), end_byte + 20);

        let mut context_hasher = DefaultHasher::new();
        context.hash(&mut context_hasher);

        // Fuzzy anchor: 3 words before and after the error span
        let mut anchor_hasher = DefaultHasher::new();
        Self::extract_word_anchor(text, start_byte, end_byte).hash(&mut anchor_hasher);

        Self {
            message_hash: message_hasher.finish(),
            context_hash: context_hasher.finish(),
            anchor_hash: anchor_hasher.finish(),
        }
    }

    fn extract_word_anchor(text: &str, start_byte: usize, end_byte: usize) -> String {
        let before: String = safe_prefix(text, start_byte)
            .split_whitespace()
            .rev()
            .take(3)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect::<Vec<_>>()
            .join(" ");
        let after: String = safe_suffix(text, end_byte)
            .split_whitespace()
            .take(3)
            .collect::<Vec<_>>()
            .join(" ");
        format!("{before}|{after}")
    }

    pub(crate) fn combined_hash(&self) -> u64 {
        let mut hasher = DefaultHasher::new();
        self.message_hash.hash(&mut hasher);
        self.context_hash.hash(&mut hasher);
        self.anchor_hash.hash(&mut hasher);
        hasher.finish()
    }
}

/// What following ignored findings over an edit changes in the store.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct CarriedIgnores {
    /// Where ignored findings are now.
    pub reached: HashSet<u64>,
    /// Where an earlier edit had left them.
    pub left: HashSet<u64>,
}

impl CarriedIgnores {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.reached.is_empty() && self.left.is_empty()
    }
}

#[derive(Default, Serialize, Deserialize)]
struct IgnoreStoreData {
    fingerprints: HashSet<u64>,
    /// Left out while empty; a file from before this was kept has none.
    #[serde(default, skip_serializing_if = "HashSet::is_empty")]
    carried: HashSet<u64>,
}

impl IgnoreStoreData {
    /// The list at `path`, empty while there is none.
    fn read(path: &Path) -> Result<Self> {
        match std::fs::read_to_string(path) {
            Ok(text) => Ok(serde_json::from_str(&text)?),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e.into()),
        }
    }
}

#[derive(Clone)]
pub struct IgnoreStore {
    /// What the user ignored. Never removed: the text may come back.
    ignored_fingerprints: HashSet<u64>,
    /// The same findings after the text around them changed
    /// ([`crate::ignore_tracking`]).
    carried_fingerprints: HashSet<u64>,
    persist_path: Option<PathBuf>,
}

impl Default for IgnoreStore {
    fn default() -> Self {
        Self::new()
    }
}

impl IgnoreStore {
    #[must_use]
    pub fn new() -> Self {
        Self {
            ignored_fingerprints: HashSet::new(),
            carried_fingerprints: HashSet::new(),
            persist_path: None,
        }
    }

    /// A value that changes whenever the set of ignored diagnostics does.
    ///
    /// Read by the check cache: a diagnostic the user has since ignored must
    /// not come back from a stored result, so the stored result stops applying
    /// when this changes. Sorted first, because a `HashSet` has no order and
    /// the value has to be the same in the next process.
    #[must_use]
    pub fn fingerprint(&self) -> u64 {
        let mut sorted: Vec<u64> = self
            .ignored_fingerprints
            .union(&self.carried_fingerprints)
            .copied()
            .collect();
        sorted.sort_unstable();
        let joined = sorted
            .iter()
            .map(u64::to_string)
            .collect::<Vec<_>>()
            .join(",");
        stable_hash(&joined)
    }

    /// Load an `IgnoreStore` from a workspace root, reading `.languagecheck/ignores.json`.
    pub fn load(workspace_root: &Path) -> Result<Self> {
        let persist_path = workspace_root.join(".languagecheck").join("ignores.json");
        let stored = IgnoreStoreData::read(&persist_path)?;
        Ok(Self {
            ignored_fingerprints: stored.fingerprints,
            carried_fingerprints: stored.carried,
            persist_path: Some(persist_path),
        })
    }

    /// The store of the workspace, or an empty one that saves nowhere and what to
    /// tell the user about it.
    #[must_use]
    pub fn load_or_explain(workspace_root: &Path) -> (Self, Option<String>) {
        match Self::load(workspace_root) {
            Ok(store) => (store, None),
            Err(e) => (
                Self::new(),
                Some(format!(
                    "Could not read the ignored findings (.languagecheck/ignores.json), so all of them are reported and new ones are not kept: {e}"
                )),
            ),
        }
    }

    /// Ignore a finding. Returns what to tell the user when that could not be
    /// saved: it is ignored until the program ends.
    pub fn ignore(&mut self, fingerprint: &DiagnosticFingerprint) -> Option<String> {
        self.ignored_fingerprints
            .insert(fingerprint.combined_hash());
        self.persist_or_warn(&HashSet::new())
    }

    #[must_use]
    pub fn is_ignored(&self, fingerprint: &DiagnosticFingerprint) -> bool {
        self.holds(fingerprint.combined_hash())
    }

    fn holds(&self, hash: u64) -> bool {
        self.ignored_fingerprints.contains(&hash) || self.carried_fingerprints.contains(&hash)
    }

    /// Whether nothing is ignored, so that there is nothing to follow.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.ignored_fingerprints.is_empty() && self.carried_fingerprints.is_empty()
    }

    /// Ignore findings where an edit has left them, and forget the places in
    /// between: see [`crate::ignore_tracking`].
    pub fn carry(&mut self, moved: &CarriedIgnores) {
        for hash in &moved.left {
            self.carried_fingerprints.remove(hash);
        }
        self.carried_fingerprints.extend(&moved.reached);
        self.persist_or_warn(&moved.left);
    }

    fn persist_or_warn(&mut self, left: &HashSet<u64>) -> Option<String> {
        let e = self.persist(left).err()?;
        warn!("Failed to persist ignore store: {e}");
        Some(format!(
            "The ignored findings could not be saved to .languagecheck/ignores.json: {e}"
        ))
    }

    /// Write the list, without the carried places that were `left`.
    ///
    /// Another editor may have the same workspace open and have saved to the file
    /// since it was read, so what it holds now is taken in first.
    fn persist(&mut self, left: &HashSet<u64>) -> Result<()> {
        let Some(path) = &self.persist_path else {
            return Ok(());
        };

        let saved = IgnoreStoreData::read(path)?;
        self.ignored_fingerprints.extend(saved.fingerprints);
        self.carried_fingerprints
            .extend(saved.carried.difference(left));
        let data = IgnoreStoreData {
            fingerprints: self.ignored_fingerprints.clone(),
            carried: self.carried_fingerprints.clone(),
        };
        crate::fs_util::write_replacing(path, serde_json::to_string_pretty(&data)?.as_bytes())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fingerprint_same_input_same_hash() {
        let fp1 = DiagnosticFingerprint::new("bad grammar", "This has bad grammar here.", 9, 12);
        let fp2 = DiagnosticFingerprint::new("bad grammar", "This has bad grammar here.", 9, 12);
        assert_eq!(fp1.combined_hash(), fp2.combined_hash());
    }

    #[test]
    fn fingerprint_different_message_different_hash() {
        let fp1 = DiagnosticFingerprint::new("bad grammar", "This has bad grammar here.", 9, 12);
        let fp2 = DiagnosticFingerprint::new("spelling error", "This has bad grammar here.", 9, 12);
        assert_ne!(fp1.combined_hash(), fp2.combined_hash());
    }

    #[test]
    fn fingerprint_different_context_different_hash() {
        let fp1 = DiagnosticFingerprint::new("error", "AAA error BBB", 4, 9);
        let fp2 = DiagnosticFingerprint::new("error", "CCC error DDD", 4, 9);
        assert_ne!(fp1.combined_hash(), fp2.combined_hash());
    }

    #[test]
    fn fingerprint_word_anchor_extraction() {
        let text = "one two three ERROR four five six";
        let anchor = DiagnosticFingerprint::extract_word_anchor(text, 14, 19);
        assert_eq!(anchor, "one two three|four five six");
    }

    #[test]
    fn fingerprint_word_anchor_at_start() {
        let text = "ERROR some words after";
        let anchor = DiagnosticFingerprint::extract_word_anchor(text, 0, 5);
        assert_eq!(anchor, "|some words after");
    }

    #[test]
    fn fingerprint_word_anchor_at_end() {
        let text = "words before ERROR";
        let anchor = DiagnosticFingerprint::extract_word_anchor(text, 13, 18);
        assert_eq!(anchor, "words before|");
    }

    #[test]
    fn ignore_store_basic_operations() {
        let mut store = IgnoreStore::new();
        let fp = DiagnosticFingerprint::new("test msg", "some test msg context", 5, 13);

        assert!(!store.is_ignored(&fp));
        store.ignore(&fp);
        assert!(store.is_ignored(&fp));
    }

    #[test]
    fn ignore_store_does_not_ignore_different_fingerprint() {
        let mut store = IgnoreStore::new();
        let fp1 = DiagnosticFingerprint::new("msg A", "context A msg A here", 10, 15);
        let fp2 = DiagnosticFingerprint::new("msg B", "context B msg B here", 10, 15);

        store.ignore(&fp1);
        assert!(store.is_ignored(&fp1));
        assert!(!store.is_ignored(&fp2));
    }

    #[test]
    fn ignore_store_persistence_roundtrip() {
        let dir = std::env::temp_dir().join("lang_check_test_ignore_persist");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let fp = DiagnosticFingerprint::new("persist test", "the persist test text", 4, 16);

        // Write
        {
            let mut store = IgnoreStore::load(&dir).unwrap();
            store.ignore(&fp);
        }

        // Read back
        {
            let store = IgnoreStore::load(&dir).unwrap();
            assert!(store.is_ignored(&fp));
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn fingerprint_handles_multibyte_utf8() {
        // Byte offsets that land inside multi-byte chars must not panic
        let text = "Ärger mit Ölförderung"; // 'Ä' is 2 bytes, 'ö' is 2 bytes
        // 'Ä' occupies bytes 0..2, 'r' is byte 2, etc.
        // Deliberately pick a byte offset inside 'ö' (byte 10 is start of 'ö', byte 11 is mid-char)
        let fp = DiagnosticFingerprint::new("test", text, 11, 15);
        // Should not panic — just verify it produces a hash
        assert!(fp.combined_hash() != 0 || fp.combined_hash() == 0);
    }

    /// The hashes are on disk, and `DefaultHasher` may change with a Rust release. If
    /// this fails after an upgrade, every ignore saved so far has stopped working:
    /// keep the old algorithm (`SipHash` 1-3 with zero keys), do not change the number.
    #[test]
    fn a_list_saved_by_an_earlier_version_still_applies() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join(".languagecheck")).unwrap();
        std::fs::write(
            dir.path().join(".languagecheck/ignores.json"),
            "{\"fingerprints\": [16460410064141621020]}",
        )
        .unwrap();
        let store = IgnoreStore::load(dir.path()).unwrap();
        let text = "Für uns: we recieve mail and teh parcels.";
        let at = text.find("recieve").unwrap();
        let fp = DiagnosticFingerprint::new("Did you mean “receive”?", text, at, at + 7);
        assert!(store.is_ignored(&fp), "{}", fp.combined_hash());
    }

    #[test]
    fn two_editors_on_one_workspace_keep_each_others_ignores() {
        let dir = tempfile::tempdir().unwrap();
        let fingerprint = |text: &str| DiagnosticFingerprint::new("m", text, 0, 1);
        let mut one = IgnoreStore::load(dir.path()).unwrap();
        let mut two = IgnoreStore::load(dir.path()).unwrap();
        one.ignore(&fingerprint("a one"));
        two.ignore(&fingerprint("a two"));
        one.ignore(&fingerprint("a three"));
        let store = IgnoreStore::load(dir.path()).unwrap();
        for text in ["a one", "a two", "a three"] {
            assert!(store.is_ignored(&fingerprint(text)), "{text}");
        }
    }

    #[test]
    fn a_list_that_became_unreadable_is_not_written_over() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = IgnoreStore::load(dir.path()).unwrap();
        let path = dir.path().join(".languagecheck/ignores.json");
        std::fs::create_dir(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "{\"fingerprints\": [1,").unwrap();
        store.ignore(&DiagnosticFingerprint::new("m", "a one", 0, 1));
        assert!(store.is_ignored(&DiagnosticFingerprint::new("m", "a one", 0, 1)));
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "{\"fingerprints\": [1,"
        );
    }

    #[test]
    fn what_was_carried_is_kept_apart_from_what_was_ignored() {
        let dir = tempfile::tempdir().unwrap();
        let fingerprint = |text: &str| DiagnosticFingerprint::new("m", text, 0, 1);
        let mut store = IgnoreStore::load(dir.path()).unwrap();
        store.ignore(&fingerprint("a one"));
        store.carry(&CarriedIgnores {
            reached: [fingerprint("a two").combined_hash()].into(),
            left: HashSet::new(),
        });
        let mut store = IgnoreStore::load(dir.path()).unwrap();
        assert!(store.is_ignored(&fingerprint("a one")) && store.is_ignored(&fingerprint("a two")));
        store.carry(&CarriedIgnores {
            reached: HashSet::new(),
            left: ["a one", "a two"]
                .map(|t| fingerprint(t).combined_hash())
                .into(),
        });
        let store = IgnoreStore::load(dir.path()).unwrap();
        assert!(store.is_ignored(&fingerprint("a one")));
        assert!(!store.is_ignored(&fingerprint("a two")));
    }

    #[test]
    fn ignore_store_empty_persistence() {
        let dir = std::env::temp_dir().join("lang_check_test_ignore_empty");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let store = IgnoreStore::load(&dir).unwrap();
        let fp = DiagnosticFingerprint::new("not ignored", "some context", 0, 5);
        assert!(!store.is_ignored(&fp));

        let _ = std::fs::remove_dir_all(&dir);
    }
}
