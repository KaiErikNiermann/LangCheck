//! What would have happened to ignored findings over the history of real documents?
//!
//! ```text
//! ignore_history <folder> <cache file> [commits]   every edit in the git history
//! ignore_history <folder> <cache file> saved       what its ignores.json still hides
//! ```
//!
//! Checks with the config and the word list of the folder, which is only read. Every
//! finding of the older version is ignored on its own, then looked for in the newer
//! one. Where it really went is not known here, so an ignore that hides more than
//! one finding, or hides one that stands elsewhere, is printed for reading.

// The other half of it is used by `tests/ignore_survival.rs`.
#[allow(dead_code)]
#[path = "../tests/common/ignore_eval.rs"]
mod ignore_eval;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result};
use ignore_eval::{Followed, Policy, SavedOnly, fingerprint, span};
use lang_check::checker::Diagnostic;
use lang_check::config::Config;
use lang_check::dictionary::Dictionary;
use lang_check::hashing::{IgnoreStore, stable_hash};
use lang_check::orchestrator::{CheckContext, Orchestrator};
use lang_check::prose::{ExtractOptions, extract_with_fallback, range_units};
use lang_check::sls::SchemaRegistry;
use lang_check::suppression::{InlineDirectives, SuppressionContext, retain_visible};

/// What is kept of a finding: its bytes, message and rule.
type Stored = (u32, u32, String, String);

struct Checker {
    folder: PathBuf,
    orchestrator: Orchestrator,
    schemas: SchemaRegistry,
    dictionary: Dictionary,
    cache_file: PathBuf,
    cache: BTreeMap<String, Vec<Stored>>,
    unsaved: usize,
}

impl Checker {
    fn new(folder: &Path, cache_file: &Path) -> Result<Self> {
        let config = Config::load(folder)?;
        let (dictionary, _) = Dictionary::for_workspace(folder, &config, &config.dictionaries)?;
        let cache = std::fs::read_to_string(cache_file)
            .ok()
            .map_or_else(|| Ok(BTreeMap::new()), |text| serde_json::from_str(&text))?;
        Ok(Self {
            folder: folder.to_path_buf(),
            schemas: SchemaRegistry::from_workspace(folder)?,
            dictionary,
            orchestrator: Orchestrator::new(config),
            cache_file: cache_file.to_path_buf(),
            cache,
            unsaved: 0,
        })
    }

    /// The findings a user of the folder sees in `text`, with nothing ignored.
    async fn findings(&mut self, file: &str, text: &str) -> Result<Vec<Diagnostic>> {
        let key = format!("{file}:{}", stable_hash(text));
        if !self.cache.contains_key(&key) {
            let found = self.check(file, text).await?;
            self.cache.insert(key.clone(), found);
            self.unsaved += 1;
            if self.unsaved >= 20 {
                self.save()?;
            }
        }
        Ok(self.cache[&key]
            .iter()
            .map(|(start_byte, end_byte, message, rule_id)| Diagnostic {
                start_byte: *start_byte,
                end_byte: *end_byte,
                message: message.clone(),
                rule_id: rule_id.clone(),
                ..Diagnostic::default()
            })
            .collect())
    }

    fn save(&mut self) -> Result<()> {
        std::fs::write(&self.cache_file, serde_json::to_string(&self.cache)?)?;
        self.unsaved = 0;
        Ok(())
    }

    async fn check(&mut self, file: &str, text: &str) -> Result<Vec<Stored>> {
        let path = self.folder.join(file);
        let config = self.orchestrator.get_config().clone();
        let language = lang_check::languages::detect_language(&path, &config);
        let ranges = extract_with_fallback(
            text,
            &language,
            Some(&path),
            Some(&self.schemas),
            &ExtractOptions::from_config(&config),
        )?;
        let units = range_units(&ranges, text, &config.engines.spell_language);
        let batch = self
            .orchestrator
            .check_units_in(&units, &CheckContext::for_path(Some(&path)))
            .await?;
        let directives = InlineDirectives::parse(text);
        let context = SuppressionContext::new()
            .with_dictionary(&self.dictionary)
            .with_directives(&directives)
            .with_identifiers(config.identifiers.enabled);
        let mut all = Vec::new();
        for (range, mut found) in ranges.iter().zip(batch) {
            range.adopt_diagnostics(text, &language, &mut found);
            retain_visible(&mut found, text, &context);
            all.extend(
                found
                    .into_iter()
                    .filter(|d| !d.rule_id.starts_with("languagecheck."))
                    .map(|d| (d.start_byte, d.end_byte, d.message, d.rule_id)),
            );
        }
        Ok(all)
    }
}

fn git(folder: &Path, args: &[&str]) -> Result<String> {
    let output = Command::new("git")
        .arg("-C")
        .arg(folder)
        .args(args)
        .output()?;
    anyhow::ensure!(output.status.success(), "git {args:?} failed");
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// Each change to one checked file: commit, file, and the text before and after.
fn changes(folder: &Path, commits: &str) -> Result<Vec<(String, String, String, String)>> {
    let config = Config::load(folder)?;
    let log = git(
        folder,
        &[
            "log",
            "--no-merges",
            "--diff-filter=M",
            "--name-only",
            "--format=@%h",
            "-n",
            commits,
        ],
    )?;
    let mut commit = "";
    let mut changes = Vec::new();
    for line in log.lines().filter(|line| !line.is_empty()) {
        if let Some(hash) = line.strip_prefix('@') {
            commit = hash;
        } else if config.checks(&folder.join(line), folder) {
            let show = |revision: &str| git(folder, &["show", &format!("{revision}:{line}")]);
            if let (Ok(old), Ok(new)) = (show(&format!("{commit}~")), show(commit)) {
                changes.push((commit.to_string(), line.to_string(), old, new));
            }
        }
    }
    Ok(changes)
}

fn around(text: &str, d: &Diagnostic) -> String {
    let at = span(d);
    let from = text.floor_char_boundary(at.start.saturating_sub(40));
    let to = text.ceil_char_boundary((at.end + 40).min(text.len()));
    format!(
        "{}[[{}]]{}",
        &text[from..at.start],
        &text[at.clone()],
        &text[at.end..to]
    )
    .replace('\n', "⏎")
}

#[derive(Default)]
struct Count {
    hidden: usize,
    several: usize,
}

async fn history(folder: &Path, checker: &mut Checker, commits: &str) -> Result<()> {
    let (mut edits, mut ignored, mut still_there) = (0, 0, 0);
    let mut saved = Count::default();
    let mut followed = Count::default();
    for (commit, file, old, new) in changes(folder, commits)? {
        let found = checker.findings(&file, &old).await?;
        let found_after = checker.findings(&file, &new).await?;
        edits += 1;
        for finding in &found {
            ignored += 1;
            let words = &old[span(finding)];
            still_there += usize::from(
                found_after
                    .iter()
                    .any(|d| d.message == finding.message && &new[span(d)] == words),
            );
            let run = |policy: &mut dyn Policy| {
                let mut store = IgnoreStore::new();
                policy.hidden(&old, &found, &mut store);
                store.ignore(&fingerprint(&old, finding));
                policy.hidden(&new, &found_after, &mut store)
            };
            let by_saved = run(&mut SavedOnly);
            let by_following = run(&mut Followed::default());
            for (count, hidden) in [(&mut saved, &by_saved), (&mut followed, &by_following)] {
                count.hidden += usize::from(!hidden.is_empty());
                count.several += usize::from(hidden.len() > 1);
            }
            for lost in by_saved.iter().filter(|i| !by_following.contains(i)) {
                println!(
                    "LOST {commit} {file}: {}",
                    around(&new, &found_after[*lost])
                );
            }
            for i in by_following.iter().filter(|i| !by_saved.contains(i)) {
                println!(
                    "GAINED {commit} {file} {}\n  old {}\n  new {}",
                    finding.rule_id,
                    around(&old, finding),
                    around(&new, &found_after[*i])
                );
            }
        }
    }
    println!(
        "edits {edits}, findings ignored {ignored}, the same words still reported {still_there}"
    );
    println!(
        "saved only: hidden {}, several {}",
        saved.hidden, saved.several
    );
    println!(
        "followed:   hidden {}, several {}",
        followed.hidden, followed.several
    );
    Ok(())
}

/// How many ignores of the folder's own list still hide something in it.
async fn saved(folder: &Path, checker: &mut Checker) -> Result<()> {
    let store = IgnoreStore::load(folder)?;
    let list = std::fs::read_to_string(folder.join(".languagecheck/ignores.json"))?;
    let list: HashMap<String, Vec<u64>> = serde_json::from_str(&list)?;
    let (mut findings, mut hidden, mut used) = (0, 0, HashSet::new());
    for file in checked_files(folder)? {
        // A file that is not text has no findings.
        let Ok(text) = std::fs::read_to_string(folder.join(&file)) else {
            continue;
        };
        for d in checker.findings(&file, &text).await? {
            findings += 1;
            let at = fingerprint(&text, &d);
            if store.is_ignored(&at) {
                hidden += 1;
                used.insert((at.message_hash, at.context_hash, at.anchor_hash));
            }
        }
    }
    println!(
        "{} saved, {} still hide something ({hidden} of {findings} findings)",
        list["fingerprints"].len(),
        used.len()
    );
    Ok(())
}

/// The files of the folder that are checked.
fn checked_files(folder: &Path) -> Result<Vec<String>> {
    let config = Config::load(folder)?;
    Ok(walkdir::WalkDir::new(folder)
        .into_iter()
        .filter_entry(|entry| entry.file_name() != ".git")
        .filter_map(Result::ok)
        .filter(|entry| entry.file_type().is_file() && config.checks(entry.path(), folder))
        .filter_map(|entry| {
            let file = entry.path().strip_prefix(folder).ok()?;
            Some(file.to_str()?.to_string())
        })
        .collect())
}

#[tokio::main]
async fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [folder, cache, rest @ ..] = args.as_slice() else {
        anyhow::bail!("usage: ignore_history <folder> <cache file> [commits | saved]");
    };
    let folder = Path::new(folder);
    let mut checker = Checker::new(folder, Path::new(cache)).context("loading the folder")?;
    let result = match rest.first().map(String::as_str) {
        Some("saved") => saved(folder, &mut checker).await,
        commits => history(folder, &mut checker, commits.unwrap_or("1000")).await,
    };
    checker.save()?;
    result
}
