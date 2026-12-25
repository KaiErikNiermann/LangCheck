//! The English pages of the documentation, for the tests that hold them to the code.

use std::path::{Path, PathBuf};

/// Every page a reader is meant to follow, by its path in the repository.
///
/// Empty when built from the published crate, which has no pages.
pub fn english_pages() -> Vec<(String, String)> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    if !root.join("docs").exists() {
        return Vec::new();
    }
    let mut paths: Vec<PathBuf> = [
        "README.md",
        "CONTRIBUTING.md",
        "extension/README.md",
        "web/README.md",
        "editors/nvim/README.md",
        "plugins/wordiness-check/README.md",
        "examples/README.md",
    ]
    .iter()
    .map(|page| root.join(page))
    .collect();
    for directory in [
        "docs",
        "docs/guide",
        "docs/reference",
        "docs/advanced",
        "docs/web",
    ] {
        let entries = std::fs::read_dir(root.join(directory)).expect("a directory of pages");
        paths.extend(
            entries
                .map(|entry| entry.expect("a readable entry").path())
                .filter(|path| path.extension().is_some_and(|ext| ext == "md")),
        );
    }
    paths.sort();
    paths
        .into_iter()
        .map(|path| {
            let text = std::fs::read_to_string(&path)
                .unwrap_or_else(|e| panic!("{}: {e}", path.display()));
            let name = path.strip_prefix(&root).expect("under the root");
            (name.to_string_lossy().replace('\\', "/"), text)
        })
        .collect()
}

/// The fenced blocks of `page` in one of `languages`, each with its line number.
#[allow(dead_code)] // Not every binary that takes this module needs it.
pub fn code_blocks(page: &str, languages: &[&str]) -> Vec<(usize, String)> {
    let mut blocks = Vec::new();
    let mut open: Option<(usize, String, bool)> = None;
    for (index, line) in page.lines().enumerate() {
        let trimmed = line.trim_start();
        match &mut open {
            Some((_, body, wanted)) => {
                if trimmed.starts_with("```") {
                    if *wanted {
                        blocks.extend(open.take().map(|(at, body, _)| (at, body)));
                    }
                    open = None;
                } else {
                    body.push_str(line);
                    body.push('\n');
                }
            }
            None => {
                if let Some(language) = trimmed.strip_prefix("```") {
                    let wanted = languages.contains(&language.trim());
                    open = Some((index + 1, String::new(), wanted));
                }
            }
        }
    }
    blocks
}
