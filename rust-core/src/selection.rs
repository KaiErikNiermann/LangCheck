//! Which files a config selects for checking, and why the rest were skipped.
//!
//! `include`, `exclude` and `file_types` decide what a project checks, and
//! until the answer is visible the only way to find out is to run a check and
//! count. A pattern that matches nothing and one that swallows a directory
//! nobody meant to drop both look exactly like a checker that is working.
//! The CLI's `config files` and the editor's Inspector both answer from here,
//! so they cannot disagree.

use std::path::{Component, Path, PathBuf};

use walkdir::{DirEntry, WalkDir};

use crate::config::Config;
use crate::languages::has_grammar;
use crate::path_filter::PathFilter;

/// The config list that turned a file away.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum RejectedBy {
    /// Its extension is not in `file_types`.
    FileTypes,
    /// `include` is set and does not match it.
    Include,
    /// `exclude` matches it.
    Exclude,
}

impl RejectedBy {
    /// The config key, as a user writes it.
    #[must_use]
    pub const fn key(self) -> &'static str {
        match self {
            Self::FileTypes => "file_types",
            Self::Include => "include",
            Self::Exclude => "exclude",
        }
    }
}

/// What a config selects, and what it turned away.
#[derive(Debug, Default)]
pub struct Selection {
    pub selected: Vec<PathBuf>,
    /// Each rejected path with the list that rejected it. Empty unless asked
    /// for, since there can be very many.
    pub rejected: Vec<(PathBuf, RejectedBy)>,
}

/// Walk the same patterns the indexer walks and sort the results by verdict.
///
/// The grammars decide which extensions are candidates, so this answers for
/// what the editor and CI will visit and not for every file on disk. Paths
/// come back under `search_from`, as it was written.
#[must_use]
pub fn select_files(
    config: &Config,
    root: &Path,
    search_from: &Path,
    with_rejected: bool,
) -> Selection {
    let filter = PathFilter::new(config, root);
    let mut selection = Selection::default();
    for found in files_under(search_from, (!with_rejected).then_some(&filter)) {
        if has_grammar(&found, config) {
            selection.sort_in(&filter, found, with_rejected);
        }
    }
    selection.finish()
}

/// What is in `folder` and below, links followed, less the folders `skip`
/// excludes as a whole.
///
/// A link back to a folder it is in is an error, not a folder: there is no end
/// to it.
pub fn walk<'a>(
    folder: &Path,
    skip: Option<&'a PathFilter<'a>>,
) -> impl Iterator<Item = Result<DirEntry, walkdir::Error>> + 'a {
    WalkDir::new(folder)
        .follow_links(true)
        .into_iter()
        .filter_entry(move |entry| {
            entry.depth() == 0
                || !entry.file_type().is_dir()
                || !skip.is_some_and(|filter| filter.excludes_folder(entry.path()))
        })
}

/// The files that [`walk`] comes by.
pub fn files_under<'a>(
    folder: &Path,
    skip: Option<&'a PathFilter<'a>>,
) -> impl Iterator<Item = PathBuf> + 'a {
    walk(folder, skip)
        .flatten()
        .filter(|entry| entry.file_type().is_file())
        .map(|entry| {
            let path = entry.into_path();
            // `check .` names its files as `check docs` does.
            path.strip_prefix(".").map(PathBuf::from).unwrap_or(path)
        })
}

/// `path` as a place under `root`, where it is one written in another way: with
/// a `..`, or through a link to `root`. Patterns are compared with that place.
#[must_use]
pub fn under_root(path: &Path, root: &Path) -> PathBuf {
    let goes_up = path.components().any(|part| part == Component::ParentDir);
    if goes_up || (path.is_absolute() && !path.starts_with(root)) {
        let real = path.canonicalize().ok().zip(root.canonicalize().ok());
        if let Some(inside) = real
            .as_ref()
            .and_then(|(path, root)| path.strip_prefix(root).ok())
        {
            return Path::new(".").join(inside);
        }
    }
    path.to_path_buf()
}

/// Sort documents with no files on disk, as `select_files` sorts files.
///
/// A browser site's project is on the site, so its documents arrive as a
/// list rather than from a walk.
/// Each path is workspace-relative (`document_path` vets it); one whose
/// extension no grammar claims is left out, as the walk never finds it.
/// Paths come back under `root`.
#[must_use]
pub fn select_documents<'a>(
    config: &Config,
    root: &Path,
    documents: impl IntoIterator<Item = &'a str>,
    with_rejected: bool,
) -> Selection {
    let filter = PathFilter::new(config, root);
    let mut selection = Selection::default();
    for relative in documents.into_iter().filter_map(document_path) {
        if has_grammar(&relative, config) {
            selection.sort_in(&filter, root.join(relative), with_rejected);
        }
    }
    selection.finish()
}

/// `raw` as a path inside a workspace, or `None`.
///
/// It must be relative and `/`-separated, every segment a plain name, so
/// `None` for anything that could leave the workspace or name it in another
/// way (`..`, `.`, an absolute path, a backslash, an empty segment, a
/// drive-like segment, a control character), and for anything over 1024
/// bytes. A colon elsewhere is a name's own (a Notion page "Week 1: Logic").
#[must_use]
pub fn document_path(raw: &str) -> Option<PathBuf> {
    let sound = !raw.is_empty()
        && raw.len() <= MAX_DOCUMENT_PATH_BYTES
        && !raw.contains('\\')
        && !raw.chars().any(char::is_control)
        // One plain name per segment: no `.` or `..`, and on Windows no
        // drive letter (`C:`), which the platform reads as a prefix.
        && raw.split('/').all(|segment| {
            let mut parts = Path::new(segment).components();
            !is_drive_like(segment)
                && matches!(parts.next(), Some(Component::Normal(_)))
                && parts.next().is_none()
        });
    sound.then(|| raw.split('/').collect())
}

/// Whether `segment` starts as Windows writes a drive (`C:`, `C:notes`).
/// Refused on every platform, so a page's path means the same everywhere
/// (the extension's `isDocumentPath` refuses it too).
const fn is_drive_like(segment: &str) -> bool {
    let bytes = segment.as_bytes();
    bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':'
}

/// The longest `document_path` taken, in bytes.
pub const MAX_DOCUMENT_PATH_BYTES: usize = 1024;

impl Selection {
    /// Put `path` with the files `config` checks, or with those it turned
    /// away (when they are wanted), naming the list that did it.
    fn sort_in(&mut self, filter: &PathFilter, path: PathBuf, with_rejected: bool) {
        if Config::is_config_file(&path) {
            // No list turned it away, so there is no key to name.
            return;
        }
        match filter.rejected_by(&path) {
            None => self.selected.push(path),
            Some(by) if with_rejected => self.rejected.push((path, by)),
            Some(_) => {}
        }
    }

    fn finish(mut self) -> Self {
        self.selected.sort();
        self.selected.dedup();
        self.rejected.sort();
        self.rejected.dedup();
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn workspace(files: &[&str], config: &str) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        for file in files {
            let path = dir.path().join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, "Some prose.\n").unwrap();
        }
        std::fs::write(dir.path().join(".languagecheck.yaml"), config).unwrap();
        dir
    }

    fn relative(root: &Path, paths: impl IntoIterator<Item = PathBuf>) -> Vec<String> {
        paths
            .into_iter()
            .map(|p| {
                p.strip_prefix(root)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/")
            })
            .collect()
    }

    #[test]
    fn a_config_file_is_neither_selected_nor_reported_as_rejected() {
        let dir = workspace(
            &["a.md"],
            "languages:\n  extensions:\n    markdown: [yaml]\n",
        );
        let config = Config::load(dir.path()).unwrap();
        let selection = select_files(&config, dir.path(), dir.path(), true);
        assert_eq!(relative(dir.path(), selection.selected), ["a.md"]);
        assert!(selection.rejected.is_empty(), "{:?}", selection.rejected);
    }

    #[test]
    fn include_selects_and_exclude_subtracts() {
        let dir = workspace(
            &["docs/a.md", "docs/drafts/b.md", "notes.md", "page.html"],
            "include: [\"docs/**\"]\nexclude: [\"docs/drafts/**\"]\n",
        );
        let config = Config::load(dir.path()).unwrap();
        let selection = select_files(&config, dir.path(), dir.path(), true);

        assert_eq!(relative(dir.path(), selection.selected), ["docs/a.md"]);
        let rejected: Vec<(String, RejectedBy)> = selection
            .rejected
            .into_iter()
            .map(|(p, by)| (relative(dir.path(), [p]).remove(0), by))
            .collect();
        assert!(rejected.contains(&("docs/drafts/b.md".into(), RejectedBy::Exclude)));
        assert!(rejected.contains(&("notes.md".into(), RejectedBy::Include)));
        assert!(rejected.contains(&("page.html".into(), RejectedBy::Include)));
    }

    #[test]
    fn file_types_is_named_before_include() {
        let dir = workspace(&["a.md", "b.html"], "file_types: [md]\n");
        let config = Config::load(dir.path()).unwrap();
        let selection = select_files(&config, dir.path(), dir.path(), true);

        assert_eq!(relative(dir.path(), selection.selected), ["a.md"]);
        assert_eq!(selection.rejected.len(), 1);
        assert_eq!(selection.rejected[0].1, RejectedBy::FileTypes);
    }

    #[test]
    fn an_extension_is_known_in_any_case() {
        let dir = workspace(&["README.MD", "a.Tex", "b.txt"], "");
        let config = Config::load(dir.path()).unwrap();
        let selection = select_files(&config, dir.path(), dir.path(), false);
        assert_eq!(
            relative(dir.path(), selection.selected),
            ["README.MD", "a.Tex"]
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_link_to_a_folder_above_ends_the_walk() {
        use std::os::unix::fs::symlink;
        let dir = workspace(&["docs/a.md", "notes/b.md"], "");
        symlink("..", dir.path().join("docs/up")).unwrap();
        symlink("../notes", dir.path().join("docs/notes")).unwrap();
        symlink("nowhere", dir.path().join("docs/broken.md")).unwrap();
        let config = Config::load(dir.path()).unwrap();
        for with_rejected in [false, true] {
            let selection = select_files(&config, dir.path(), dir.path(), with_rejected);
            assert_eq!(
                relative(dir.path(), selection.selected),
                ["docs/a.md", "docs/notes/b.md", "notes/b.md"]
            );
        }
    }

    #[test]
    fn a_path_is_named_from_the_root_however_it_is_written() {
        let dir = workspace(&["docs/a.md", "notes/b.md"], "");
        let root = dir.path();
        for path in ["docs/../docs", "notes/../docs/."] {
            assert_eq!(
                under_root(&root.join(path), root),
                Path::new("./docs"),
                "{path}"
            );
        }
        // What is there already, or outside, stays as it was written.
        for path in [Path::new("docs"), &root.join("docs"), root, Path::new("..")] {
            assert_eq!(under_root(path, root), path);
        }
    }

    #[test]
    fn rejected_is_left_empty_unless_asked_for() {
        let dir = workspace(&["a.md", "b.md"], "exclude: [\"b.md\"]\n");
        let config = Config::load(dir.path()).unwrap();
        let selection = select_files(&config, dir.path(), dir.path(), false);

        assert_eq!(relative(dir.path(), selection.selected), ["a.md"]);
        assert_eq!(selection.rejected, Vec::<(PathBuf, RejectedBy)>::new());
    }

    #[test]
    fn documents_without_files_are_sorted_as_the_walk_sorts_files() {
        let dir = workspace(&[], "exclude: [\"chapters/drafts/**\", \"Journal/**\"]\n");
        let config = Config::load(dir.path()).unwrap();
        let selection = select_documents(
            &config,
            dir.path(),
            [
                "main.tex",
                "chapters/drafts/old.tex",
                "figures/plot.png",
                "Journal/Monday.md",
                "../outside.md",
                "/etc/hosts.md",
            ],
            true,
        );

        assert_eq!(relative(dir.path(), selection.selected), ["main.tex"]);
        let rejected: Vec<(String, RejectedBy)> = selection
            .rejected
            .into_iter()
            .map(|(p, by)| (relative(dir.path(), [p]).remove(0), by))
            .collect();
        // The image is no grammar's, so it is not listed at all, as on disk.
        assert_eq!(
            rejected,
            [
                ("Journal/Monday.md".into(), RejectedBy::Exclude),
                ("chapters/drafts/old.tex".into(), RejectedBy::Exclude),
            ]
        );
    }

    #[test]
    fn an_escaped_title_excludes_that_document_alone() {
        // What "Exclude Current File" writes for a title with glob characters
        // in it (globEscape in extension/src/config/edits.ts).
        let dir = workspace(&[], "exclude: [\"Notes/[[]draft[]] [*].md\"]\n");
        let config = Config::load(dir.path()).unwrap();
        let selection = select_documents(
            &config,
            dir.path(),
            ["Notes/[draft] *.md", "Notes/d plan.md"],
            true,
        );
        assert_eq!(
            relative(dir.path(), selection.selected),
            ["Notes/d plan.md"]
        );
        assert_eq!(selection.rejected.len(), 1);
    }

    #[test]
    fn a_document_path_never_leaves_the_workspace() {
        for bad in [
            "",
            "/abs.md",
            "../up.md",
            "a/../b.md",
            "./a.md",
            "a//b.md",
            "a/",
            "a\\b.md",
            "a\nb.md",
            "C:notes.md",
            "dir/c:x.md",
        ] {
            assert_eq!(document_path(bad), None, "{bad:?}");
        }
        assert_eq!(
            document_path(&"a".repeat(MAX_DOCUMENT_PATH_BYTES + 1)),
            None
        );
        assert_eq!(
            document_path("University Courses/Logical Verification.md"),
            Some(PathBuf::from("University Courses").join("Logical Verification.md"))
        );
    }
}
